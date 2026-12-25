//! Lifetime of the X server, window manager and limited worker in a new PID
//! namespace. Only this process may close this desktop. A dropped client
//! connection never reaches this channel.
use super::{
    WorkstationMedia, private,
    sandbox::{Hello, WORKER},
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_session::workstation::supervisor::{Command, Request, Responder, Role, Status};
use rubylight_linux_desktop::x11::PrivateDisplay;
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::OpenOptionsExt,
    },
    process::{self, Child, Stdio},
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ChangeWindowAttributesAux, ConnectionExt},
};

const AUTH: &str = "/run/work/Xauthority";
const CONFIG: &str = "/run/work/openbox.xml";

/// A single private MIT-MAGIC-COOKIE-1 record for this display number.
fn authority() -> Result<()> {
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

struct Program(Child);
impl Program {
    fn start(name: &str, args: &[&str], input: Stdio) -> Result<Self> {
        Ok(Self(
            process::Command::new(name)
                .args(args)
                .stdin(input)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        ))
    }
    fn check(&mut self) -> Result<()> {
        ensure!(
            self.0.try_wait()?.is_none(),
            "private Work component exited"
        );
        Ok(())
    }
    fn wait_ready(&mut self, ready: impl Fn() -> bool) -> Result<()> {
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

struct Desktop {
    worker: Program,
    manager: Program,
    display: Program,
}
impl Desktop {
    fn open(socket: OwnedFd, size: (u32, u32)) -> Result<Self> {
        authority()?;
        // Xvfb fixes the RandR ceiling at boot. Set the initial landscape
        // mode before any manager, client or display pin can observe it.
        let edge = PrivateDisplay::MAX_EDGE;
        let mut display = Program::start(
            "/usr/bin/Xvfb",
            &[
                ":19",
                "-screen",
                "0",
                &format!("{edge}x{edge}x24"),
                "-auth",
                AUTH,
                "-nolisten",
                "tcp",
                "-noreset",
                "-nolisten",
                "inet6",
            ],
            Stdio::null(),
        )?;
        display.wait_ready(|| x11rb::connect(None).is_ok())?;
        PrivateDisplay::initialize(display.0.id(), size)?;
        // Never load a user's Openbox startup programs or keyboard shortcuts.
        fs::write(
            CONFIG,
            r#"<openbox_config xmlns="http://openbox.org/3.4/rc"><desktops><number>1</number></desktops><focus><focusNew>yes</focusNew></focus></openbox_config>"#,
        )?;
        let mut manager = Program::start(
            "/usr/bin/openbox",
            &["--sm-disable", "--config-file", CONFIG],
            Stdio::null(),
        )?;
        let (x, index) = x11rb::connect(None)?;
        let root = x.setup().roots[index].root;
        let ready = x.intern_atom(false, b"_NET_CLIENT_LIST")?.reply()?.atom;
        manager.wait_ready(|| {
            x.get_property(false, root, ready, AtomEnum::WINDOW, 0, 0)
                .ok()
                .and_then(|r| r.reply().ok())
                .is_some_and(|p| p.type_ == u32::from(AtomEnum::WINDOW))
        })?;
        x.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().background_pixel(0x221c27),
        )?
        .check()?;
        x.clear_area(false, root, 0, 0, 0, 0)?.check()?;
        let worker = Program::start(
            "/proc/self/exe",
            &[
                WORKER,
                &display.0.id().to_string(),
                &manager.0.id().to_string(),
            ],
            Stdio::from(WorkstationMedia::take(socket)?.into_fd()),
        )?;
        Ok(Self {
            worker,
            manager,
            display,
        })
    }
    fn check(&mut self) -> Result<()> {
        self.display.check()?;
        self.manager.check()?;
        self.worker.check()
    }
    fn pin(&mut self, fd: OwnedFd) -> Result<()> {
        // pidfd fdinfo reports the PID as seen from this namespace. The
        // host checked the corresponding outer PID against SCM_CREDENTIALS.
        self.check()?;
        let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd()))?;
        let pid = info
            .lines()
            .find_map(|s| s.strip_prefix("Pid:"))
            .context("missing pidfd")?
            .trim()
            .parse::<u32>()?;
        ensure!(pid == self.worker.0.id());
        self.check()
    }
}

pub(super) fn run() -> Result<()> {
    let pipe = WorkstationMedia::stdin()?;
    Hello::start(&pipe)?;
    let ((console, session, size), mut worker, _) =
        pipe.accept::<(u32, u32, (u32, u32))>(Instant::now() + Duration::from_secs(8))?;
    super::sandbox::protect()?;
    let logon = std::os::unix::fs::MetadataExt::ino(&fs::metadata("/proc/self/ns/pid")?);
    let mut desktop = None;
    let mut responder = Responder::new(Role::Owner);
    while !responder.finished() {
        let (request, fd, _) =
            pipe.accept::<Request>(Instant::now() + Duration::from_secs(86400))?;
        let reply = super::checked(responder.answer(request, |_, op| {
            private((|| {
                ensure!(matches!(op, Command::Pin { .. }) == fd.is_some());
                match op {
                    Command::Open {
                        parent,
                        prompt: false,
                    } if parent == console && session != console => {
                        desktop = Some(Desktop::open(
                            worker.take().context("missing worker channel")?,
                            size,
                        )?);
                        Ok(Status::Connected { child: session })
                    }
                    Command::Pin { .. } => {
                        desktop
                            .as_mut()
                            .context("missing Work desktop")?
                            .pin(fd.context("missing worker handle")?)?;
                        Ok(Status::Pinned { logon })
                    }
                    Command::Check {} => {
                        desktop.as_mut().context("missing Work desktop")?.check()?;
                        Ok(Status::Checked {})
                    }
                    Command::End {} => {
                        drop(desktop.take());
                        Ok(Status::Ended {})
                    }
                    _ => bail!("unexpected desktop request"),
                }
            })())
        }))?;
        pipe.write(&reply, Instant::now() + Duration::from_secs(2))?;
    }
    Ok(())
}
