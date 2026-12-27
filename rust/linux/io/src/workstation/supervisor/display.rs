//! The private desktop's X server: Xwayland where the graphics card draws, else Xvfb, which draws
//! on the processor.
use super::screen::SCREEN;
use anyhow::{Context, Result, ensure};
use rubylight_linux_desktop::x11::PrivateDisplay;
use rustix::process::{Signal, pidfd_send_signal};
use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::OwnedFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::Path,
    process::{self, Child, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::xproto::ConnectionExt,
};

const AUTH: &str = "/run/work/Xauthority";
const NUMBER: &str = ":19";
/// Makes programs draw on the processor. The sandbox sets it for all of them.
const NO_CARD: &str = "LIBGL_ALWAYS_SOFTWARE";

/// A single private MIT-MAGIC-COOKIE-1 record for this display number.
pub(super) fn authority() -> Result<()> {
    let mut cookie = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut cookie)?;
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(AUTH)?;
    file.write_all(&u16::MAX.to_be_bytes())?;
    for field in [b"".as_slice(), b"19", b"MIT-MAGIC-COOKIE-1", &cookie] {
        file.write_all(&(field.len() as u16).to_be_bytes())?;
        file.write_all(field)?;
    }
    Ok(())
}

pub(super) struct Program(Child);
impl Program {
    pub fn start(name: &str, args: &[&str], input: Stdio, on_card: bool) -> Result<Self> {
        Self::spawn(process::Command::new(name).args(args).stdin(input), on_card)
    }
    fn spawn(command: &mut process::Command, on_card: bool) -> Result<Self> {
        if on_card {
            command.env_remove(NO_CARD);
        }
        Ok(Self(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("cannot start {}", command.get_program().display()))?,
        ))
    }
    pub fn id(&self) -> u32 {
        self.0.id()
    }
    fn handle(&self) -> Result<OwnedFd> {
        Ok(crate::process::pidfd(self.id())?)
    }
    pub fn check(&mut self) -> Result<()> {
        ensure!(
            self.0.try_wait()?.is_none(),
            "private Work component exited"
        );
        Ok(())
    }
    pub fn wait_ready(&mut self, ready: impl Fn() -> bool) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            self.check()?;
            if ready() {
                return Ok(());
            }
            ensure!(Instant::now() < until, "private display startup timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Does `work` with `programs`, and ends them where it takes longer than `limit`. An X server
/// takes a connection before its driver is ready, so whoever asks it something could wait forever.
fn within<T>(
    limit: Duration,
    programs: Vec<OwnedFd>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    std::thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        let late = scope.spawn(move || {
            let late = wait.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout);
            for program in programs.iter().filter(|_| late) {
                let _ = pidfd_send_signal(program, Signal::KILL);
            }
            late
        });
        let result = work();
        drop(done);
        let late = late.join().unwrap_or(true);
        ensure!(!late, "the graphics driver gave no answer");
        result
    })
}

/// How a new desktop looks.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub size: (u32, u32),
    pub fps: u32,
}

pub(super) struct Display {
    server: Program,
    /// What Xwayland draws on. It goes after the server.
    screen: Option<Program>,
}

/// The host waits twelve seconds for a desktop. Half of it is left for one without the card.
const PATIENCE: Duration = Duration::from_secs(5);
/// For a server that has long been running.
const ANSWER: Duration = Duration::from_secs(2);
/// How long the driver may keep the X server of an open desktop from everything else. The host
/// gives up on a picture after ten seconds.
const STALL: Duration = Duration::from_secs(8);

impl Display {
    /// Also does `then` with it. Fails where the driver, its settings or Xwayland don't let the
    /// card at `node` draw, or where all of it together takes too long.
    pub fn on_card<T>(
        node: &Path,
        look: Look,
        then: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<(Self, T)> {
        const XWAYLAND: &str = "/usr/bin/Xwayland";
        ensure!(Path::new(XWAYLAND).exists(), "Xwayland isn't installed");
        let (ours, theirs) = UnixStream::pair()?;
        let screen = Program::spawn(
            process::Command::new("/proc/self/exe")
                .arg(SCREEN)
                .arg(node)
                .arg(look.fps.to_string())
                .stdin(OwnedFd::from(ours)),
            true,
        )?;
        let (width, height) = look.size;
        let mut server = Program::spawn(
            process::Command::new(XWAYLAND)
                .args([NUMBER, "-geometry", &format!("{width}x{height}")])
                .args(SERVER)
                // The other end of the screen's socket.
                .env("WAYLAND_SOCKET", "0")
                .stdin(OwnedFd::from(theirs)),
            true,
        )?;
        let id = server.id();
        let both = vec![screen.handle()?, server.handle()?];
        within(PATIENCE, both, || {
            // An older one doesn't know the arguments and ends at once.
            server
                .wait_ready(answers)
                .context("Xwayland doesn't start. It must be version 23.1 or later")?;
            // Without a driver it can use, Xwayland starts all the same and draws on the
            // processor.
            let (x, _) = x11rb::connect(None)?;
            ensure!(
                x.extension_information("DRI3")?.is_some(),
                "Xwayland can't draw with this graphics card's driver"
            );
            PrivateDisplay::initialize(id, look.size, look.fps)?;
            let display = Self {
                server,
                screen: Some(screen),
            };
            let done = then(&display)?;
            display.watch()?;
            Ok((display, done))
        })
    }

    /// Xvfb fixes the RandR ceiling at boot. Set the initial landscape mode before any manager,
    /// client or display pin can observe it.
    pub fn in_memory(look: Look) -> Result<Self> {
        let edge = PrivateDisplay::MAX_EDGE;
        let mut server = Program::spawn(
            process::Command::new("/usr/bin/Xvfb")
                .args([NUMBER, "-screen", "0", &format!("{edge}x{edge}x24")])
                .args(SERVER)
                .stdin(Stdio::null()),
            false,
        )?;
        server.wait_ready(answers)?;
        PrivateDisplay::initialize(server.id(), look.size, look.fps)?;
        Ok(Self {
            server,
            screen: None,
        })
    }

    pub fn id(&self) -> u32 {
        self.server.id()
    }
    pub fn draws_on_card(&self) -> bool {
        self.screen.is_some()
    }
    pub fn check(&mut self) -> Result<()> {
        if let Some(screen) = &mut self.screen {
            screen.check()?;
        }
        self.server.check()
    }
    /// Ends an X server that its driver keeps from answering. Whoever waits for it, such as the
    /// capture of a picture, would wait for ever.
    fn watch(&self) -> Result<()> {
        let (x, _) = x11rb::connect(None)?;
        let server = self.server.handle()?;
        std::thread::Builder::new()
            .name("work-display".into())
            .spawn(move || {
                end_if_stuck(server, STALL, || {
                    x.get_input_focus()?.reply()?;
                    // Some news goes to every connection.
                    while x.poll_for_event()?.is_some() {}
                    Ok(())
                })
            })?;
        Ok(())
    }
    /// Like [`Self::check`], and the server still answers.
    pub fn answers(&mut self) -> Result<()> {
        self.check()?;
        within(ANSWER, vec![self.server.handle()?], || {
            ensure!(answers(), "the desktop's X server doesn't answer");
            Ok(())
        })
    }
}

/// For either server: only programs with the cookie, and only on this PC.
const SERVER: [&str; 7] = [
    "-auth",
    AUTH,
    "-nolisten",
    "tcp",
    "-nolisten",
    "inet6",
    "-noreset",
];

/// Asks until the server is gone or didn't answer in time, which ends it.
fn end_if_stuck(server: OwnedFd, limit: Duration, mut ask: impl FnMut() -> Result<()>) {
    while let Ok(server) = server.try_clone()
        && within(limit, vec![server], &mut ask).is_ok()
    {
        std::thread::sleep(limit / 8);
    }
}

fn answers() -> bool {
    x11rb::connect(None).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As an X server whose driver hangs: it takes the connection and never says a word.
    #[test]
    fn a_driver_that_hangs_costs_its_time_and_not_the_desktop() {
        let mut server = Program::start("/usr/bin/sleep", &["60"], Stdio::null(), true).unwrap();
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        // Closes with the server, as its socket does.
        let end = server.handle().unwrap();
        std::thread::spawn(move || {
            crate::process::wait_fd(&end, Duration::from_secs(30));
            drop(theirs);
        });
        let began = Instant::now();
        let result = within(
            Duration::from_millis(50),
            vec![server.handle().unwrap()],
            || Ok(ours.read_exact(&mut [0])?),
        );
        assert!(result.unwrap_err().to_string().contains("no answer"));
        assert!(began.elapsed() < Duration::from_secs(10));
        assert!(server.0.wait().unwrap().code().is_none(), "it was ended");
    }

    #[test]
    fn only_a_server_that_stops_answering_is_ended() {
        let mut server = Program::start("/usr/bin/sleep", &["60"], Stdio::null(), true).unwrap();
        let limit = Duration::from_millis(200);
        // The connection went. That is no proof of a stuck driver.
        end_if_stuck(server.handle().unwrap(), limit, || anyhow::bail!("closed"));
        server.check().unwrap();

        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        // Two answers and the start of a third one, as when an event comes before it.
        theirs.write_all(&[0; 5]).unwrap();
        let end = server.handle().unwrap();
        std::thread::spawn(move || {
            crate::process::wait_fd(&end, Duration::from_secs(30));
            drop(theirs);
        });
        let mut asked = 0;
        end_if_stuck(server.handle().unwrap(), limit, || {
            asked += 1;
            Ok(ours.read_exact(&mut [0; 2])?)
        });
        assert!(server.0.wait().unwrap().code().is_none(), "it was ended");
        assert_eq!(asked, 3);
    }

    #[test]
    fn work_that_is_done_in_time_leaves_its_programs_alone() {
        let mut server = Program::start("/usr/bin/sleep", &["60"], Stdio::null(), true).unwrap();
        let limit = Duration::from_secs(20);
        let handle = || vec![server.handle().unwrap()];
        assert_eq!(within(limit, handle(), || Ok(7)).unwrap(), 7);
        let failed = within(limit, handle(), || -> Result<()> { anyhow::bail!("no") });
        assert_eq!(failed.unwrap_err().to_string(), "no");
        server.check().unwrap();
    }
}
