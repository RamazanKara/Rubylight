//! Lifetime of the X server, window manager and limited worker in a new PID
//! namespace. Only this process may close this desktop. A dropped client
//! connection never reaches this channel.
use super::{
    WorkstationMedia,
    display::{Display, Look, Program, authority},
    private,
    sandbox::{Hello, WORKER},
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_session::workstation::supervisor::{Command, Request, Responder, Role, Status};
use std::{
    fs,
    os::fd::{AsRawFd, OwnedFd},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ChangeWindowAttributesAux, ConnectionExt},
};

const CONFIG: &str = "/run/work/openbox.xml";

struct Desktop {
    worker: Program,
    manager: Program,
    display: Display,
}
impl Desktop {
    /// Also why the graphics card at `card` doesn't draw this desktop, if it should and can't.
    fn open(socket: OwnedFd, look: Look, card: Option<&Path>) -> Result<(Self, Option<String>)> {
        authority()?;
        let on_processor = || -> Result<_> {
            let display = Display::in_memory(look)?;
            let manager = Self::furnish(&display)?;
            Ok((display, manager))
        };
        let ((display, manager), trouble) =
            match card.map(|node| Display::on_card(node, look, Self::furnish)) {
                Some(Ok(both)) => (both, None),
                Some(Err(error)) => (on_processor()?, Some(super::card::words(&error))),
                None => (on_processor()?, None),
            };
        let worker = Program::start(
            "/proc/self/exe",
            &[WORKER, &display.id().to_string(), &manager.id().to_string()],
            Stdio::from(WorkstationMedia::take(socket)?.into_fd()),
            display.draws_on_card(),
        )?;
        let desktop = Self {
            worker,
            manager,
            display,
        };
        Ok((desktop, trouble))
    }
    /// The window manager and the background.
    fn furnish(display: &Display) -> Result<Program> {
        // Never load a user's Openbox startup programs or keyboard shortcuts.
        fs::write(
            CONFIG,
            r#"<openbox_config xmlns="http://openbox.org/3.4/rc"><desktops><number>1</number></desktops><focus><focusNew>yes</focusNew></focus></openbox_config>"#,
        )?;
        let mut manager = Program::start(
            "/usr/bin/openbox",
            &["--sm-disable", "--config-file", CONFIG],
            Stdio::null(),
            display.draws_on_card(),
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
        Ok(manager)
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
        ensure!(pid == self.worker.id());
        self.check()
    }
}

pub(super) fn run() -> Result<()> {
    let pipe = WorkstationMedia::stdin()?;
    Hello::start(&pipe)?;
    let ((console, session, size, fps, card), mut worker, _) =
        pipe.accept::<(u32, u32, (u32, u32), u32, Option<PathBuf>)>(
            Instant::now() + Duration::from_secs(8),
        )?;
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
                        let opened = Desktop::open(
                            worker.take().context("missing worker channel")?,
                            Look { size, fps },
                            card.as_deref(),
                        );
                        // The host reads this before the reply, whatever that is.
                        let trouble = opened
                            .as_ref()
                            .ok()
                            .and_then(|(_, trouble)| trouble.clone());
                        pipe.write(&trouble, Instant::now() + Duration::from_secs(2))?;
                        desktop = Some(opened?.0);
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
                        // The host reads this before the reply too.
                        let broke = desktop
                            .as_mut()
                            .and_then(|desktop| desktop.display.answers().err())
                            .map(|error| super::card::words(&error));
                        pipe.write(&broke, Instant::now() + Duration::from_secs(2))?;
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
