//! A headless gamescope belongs to one running app. Keep its reservation from before display
//! preparation through the last stream, so a failed game can never expose the login desktop.
use anyhow::{Result, ensure};
use std::{
    os::fd::{AsRawFd, OwnedFd},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, PoisonError, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

mod curtain;
pub use curtain::{Curtain, Stage};

static ACTIVE: Mutex<Weak<Lease>> = Mutex::new(Weak::new());
// Desktop input checks this on every batch. Count leases because a replacement can
// already be published while the last lease's destructor is still running.
static RESERVATIONS: AtomicUsize = AtomicUsize::new(0);

/// A reserved capture target, never a connector on the login desktop.
pub const OUTPUT: &str = "rubylight:gamescope";

struct Lease {
    app_id: u32,
    ready: OnceLock<Ready>,
    // Audio is provided by linux-io, which depends on this crate. Keep the device
    // alive with the game through pauses and reconnects, without a second registry.
    audio: OnceLock<Arc<dyn std::any::Any + Send + Sync>>,
}

struct Ready {
    compositor: OwnedFd,
    video: Video,
    input: PathBuf,
    mode: (u32, u32, u32),
    stage: Option<Stage>,
}

/// PipeWire can reuse a numeric node ID. Its serial identifies the object on one server,
/// and the server's cookie distinguishes that instance even when the daemon restarts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Video {
    pub node: u32,
    pub serial: u64,
    pub cookie: u32,
    pub pid: u32,
}

/// Held by the game and by every launch that can open its picture or input.
#[derive(Clone)]
pub struct Reservation(Arc<Lease>);

/// The compositor's PipeWire stream and libei socket. Both expire with the process, even if
/// another process later starts with the same pid, node id or socket name.
#[derive(Clone)]
pub struct Session {
    pub app_id: u32,
    pub video: Video,
    pub input: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub stage: Option<Stage>,
    lease: Reservation,
}

fn active() -> Option<Arc<Lease>> {
    ACTIVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade()
}

impl Drop for Lease {
    fn drop(&mut self) {
        RESERVATIONS.fetch_sub(1, Ordering::Release);
    }
}

pub fn reserved() -> bool {
    RESERVATIONS.load(Ordering::Acquire) != 0
}

/// Only a fresh launch reserves a display. A resume or guest must hold the running
/// process's reservation, even when the new game would have the same app id.
pub fn reserve(app_id: u32) -> Result<Reservation> {
    let mut slot = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    ensure!(
        slot.strong_count() == 0,
        "Another gamescope session is still open"
    );
    let lease = Arc::new(Lease {
        app_id,
        ready: OnceLock::new(),
        audio: OnceLock::new(),
    });
    RESERVATIONS.fetch_add(1, Ordering::Release);
    *slot = Arc::downgrade(&lease);
    Ok(Reservation(lease))
}

impl Reservation {
    pub fn check(&self) -> Result<()> {
        self.0.ready()?.check()
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn audio<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.0.audio.get()?.clone().downcast().ok()
    }

    pub fn bind_audio(&self, sink: Arc<dyn std::any::Any + Send + Sync>) -> Result<()> {
        ensure!(
            self.0.ready.get().is_none() && self.0.audio.set(sink).is_ok(),
            "The game is already running. Restart it to select a private audio device."
        );
        Ok(())
    }

    /// Only the app requested before display preparation may start a compositor.
    pub fn pending(app_id: u32) -> Result<Self> {
        let Some(lease) = active() else {
            anyhow::bail!("Start this gamescope app from a streaming device");
        };
        ensure!(
            lease.app_id == app_id && lease.ready.get().is_none(),
            "This gamescope launch has no reservation"
        );
        Ok(Self(lease))
    }

    /// Publish once, after both endpoints are known. A restarted compositor needs a new launch.
    pub fn publish(
        &self,
        compositor: OwnedFd,
        video: Video,
        input: PathBuf,
        mode: (u32, u32, u32),
        stage: Option<Stage>,
    ) -> Result<()> {
        ensure!(
            video.pid > 0 && video.serial > 0 && !matches!(video.node, 0 | u32::MAX),
            "The game's PipeWire stream has no verified identity"
        );
        let ready = Ready {
            compositor,
            video,
            input,
            mode,
            stage,
        };
        ready.check()?;
        ensure!(
            self.0.ready.set(ready).is_ok(),
            "The game already has a compositor"
        );
        Ok(())
    }
}

impl Lease {
    fn ready(&self) -> Result<&Ready> {
        self.ready
            .get()
            .ok_or_else(|| anyhow::anyhow!("Gamescope is still starting"))
    }
}
impl Ready {
    fn check(&self) -> Result<()> {
        let mut fd = libc::pollfd {
            fd: self.compositor.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: the one descriptor stays open for this non-blocking poll.
        let ready = unsafe { libc::poll(&mut fd, 1, 0) };
        ensure!(ready == 0, "The game's compositor has stopped");
        Ok(())
    }
}

impl Session {
    pub fn alive(&self) -> bool {
        self.lease.check().is_ok()
    }
}

/// Only `Ok(None)` allows a normal desktop. A pending or dead compositor fails closed.
pub fn current() -> Result<Option<Session>> {
    let Some(lease) = active() else {
        return Ok(None);
    };
    let ready = lease.ready()?;
    ready.check()?;
    let (width, height, fps) = ready.mode;
    Ok(Some(Session {
        app_id: lease.app_id,
        video: ready.video,
        input: ready.input.clone(),
        width,
        height,
        fps,
        stage: ready.stage.clone(),
        lease: Reservation(lease),
    }))
}

#[test]
fn only_the_reserved_app_has_the_compositors_picture_even_if_it_dies() {
    let launch = reserve(9).unwrap();
    assert!(reserved() && current().is_err() && Reservation::pending(10).is_err());
    // A pidfd goes readable when its process exits, just as a pipe does when its writer closes.
    let (reader, writer) = std::io::pipe().unwrap();
    let game = Reservation::pending(9).unwrap();
    let video = Video {
        node: 8,
        serial: 93,
        cookie: 17,
        pid: 70,
    };
    let stage = Stage {
        display: ":7".into(),
        steam: false,
    };
    game.publish(
        reader.into(),
        video,
        "gamescope-0-ei".into(),
        (1920, 1080, 120),
        Some(stage.clone()),
    )
    .unwrap();
    drop(launch);
    let resume = game.clone();
    assert!(game.same(&resume) && resume.check().is_ok());
    assert!(reserve(9).is_err() && reserve(10).is_err());
    let session = current().unwrap().unwrap();
    assert_eq!((session.video, session.fps), (video, 120));
    assert_eq!(session.stage, Some(stage));
    drop(writer);
    drop(game);
    assert!(!session.alive() && resume.check().is_err() && current().is_err());
    drop((session, resume));
    assert!(!reserved() && current().unwrap().is_none());
}
