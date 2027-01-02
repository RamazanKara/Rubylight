//! The unprivileged Work worker. All user-facing state, media and approved
//! launches are bound to one X server and one set of private native services.
use super::{sandbox::Hello, *};
use crate::{
    process::{self, PinnedProcess},
    workstation::{
        audio::Audio,
        clipboard::Bridge,
        identity::{ChildDisplayPin, WindowInput},
    },
};
use butterpollo_session::audio_scope::Identity;
use butterpollo_session::workstation::{
    presentation::bridge::{Binding, WatchedPort, Worker},
    retained::RetainedDesktop,
    supervisor::{
        Command, Endpoint, HelperPlatform, LaunchQueue, LaunchReply, LaunchRequest, Provision,
        Role, WorkerHandler,
        rpc::{self, Envelope, media_wire as wire},
    },
};
use rubylight_linux_desktop::x11::PrivateDisplay;
use rustix::event::{PollFd, PollFlags, poll};
use std::{
    cell::{Cell, RefCell},
    os::fd::{AsFd, OwnedFd},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;
mod calls;
mod video;
use calls::Services;
use video::Video;

struct Platform {
    pair: ChildSessions,
    display: u32,
    size: (u32, u32),
    manager: u32,
    playback: bool,
    microphone: bool,
    clipboard_fence: Arc<dyn Fn() -> bool + Send + Sync>,
}

/// Fixed lease numbers are minted only after the actual route has opened.
/// Losing any of those routes retires this worker. None is rediscovered.
struct Routes {
    identity: WorkerIdentity,
    retired: Arc<AtomicBool>,
    display: RefCell<ChildDisplayPin>,
    input: WindowInput,
    audio: RefCell<Audio>,
    clipboard: RefCell<Bridge>,
    leases: [u64; 5],
}

/// Which extra to go on without. The microphone names itself, and everything else of the sound
/// server belongs to the sound first.
fn audio_refusal(error: anyhow::Error, playback: bool, microphone: bool) -> anyhow::Error {
    use butterpollo_session::workstation::supervisor::RefusalReason::{self, *};
    if error.downcast_ref::<RefusalReason>().is_some() {
        return error;
    }
    error.context(if playback {
        ChildAudio
    } else if microphone {
        ChildMicrophone
    } else {
        WorkerCheck
    })
}

impl Routes {
    fn open(platform: &Platform) -> Result<Self> {
        use butterpollo_session::workstation::supervisor::RefusalReason;
        let display = PrivateDisplay::pin(platform.display).context(RefusalReason::ChildDesktop)?;
        ensure!(display.size() == platform.size);
        let manager = PinnedProcess::open(Identity {
            pid: platform.manager,
            started: process::creation_time(platform.manager),
        })?;
        let retired = Arc::new(AtomicBool::new(false));
        let identity = WorkerIdentity::new(display, retired.clone()).managed_by(manager);
        let display = ChildDisplayPin::desktop(&identity)?;
        let input = identity.desktop_input()?;
        let audio = Audio::open(platform.playback, platform.microphone)
            .map_err(|error| audio_refusal(error, platform.playback, platform.microphone))?;
        let clipboard = Bridge::new(&identity, platform.clipboard_fence.clone())
            .context(RefusalReason::ClipboardPrivacy)?;
        // The device boundary is the new mount namespace. There are no
        // physical nodes and there is no device-forwarding endpoint here.
        let lease = || Uuid::new_v4().as_u64_pair().1;
        let leases = [
            lease(),
            audio.lease(),
            lease(),
            clipboard.lease(),
            super::sandbox::device_lease()?,
        ];
        ensure!(!leases.contains(&0));
        let current = Self {
            identity,
            retired,
            display: RefCell::new(display),
            input,
            leases,
            audio: RefCell::new(audio),
            clipboard: RefCell::new(clipboard),
        };
        current.check()?;
        Ok(current)
    }
    fn check(&self) -> Result<()> {
        self.display.borrow().check_desktop(&self.identity)?;
        ensure!(self.input.current());
        self.clipboard.borrow().check()?;
        self.audio.borrow().check()
    }
    fn observe(&self) -> Result<()> {
        self.check()?;
        ensure!(
            self.leases[4] == sandbox::device_lease()?
                && self.leases[1] == self.audio.borrow().lease()
                && self.leases[3] == self.clipboard.borrow().lease()
        );
        Ok(())
    }
}
impl Drop for Routes {
    fn drop(&mut self) {
        self.retired.store(true, Ordering::Release);
    }
}
impl HelperPlatform for Platform {
    type Worker = Rc<Routes>;
    type Peer = std::convert::Infallible;
    fn owner(&self, _parent: u32, _prompt: bool) -> ProviderResult<RetainedDesktop> {
        Err(ProviderError::Unavailable)
    }
    fn pin(
        &self,
        _pair: ChildSessions,
        _pid: u32,
        _created: u64,
    ) -> ProviderResult<(Self::Peer, u64)> {
        Err(ProviderError::Unavailable)
    }
    fn check_peer(&self, peer: &Self::Peer) -> ProviderResult<()> {
        match *peer {}
    }
    fn enter(&self, pair: ChildSessions) -> ProviderResult<Self::Worker> {
        if self.pair != pair {
            return Err(ProviderError::Unavailable);
        }
        private(Routes::open(self)).map(Rc::new)
    }
    fn check_worker(&self, worker: &Self::Worker) -> ProviderResult<()> {
        private(worker.observe())
    }
    fn check_worker_identity(&self, worker: &Self::Worker) -> ProviderResult<()> {
        private(worker.check())
    }
}

fn channel(control: &WorkstationMedia, kind: &str) -> Result<WorkstationMedia> {
    let (name, fd, _) = control.accept::<String>(Instant::now() + Duration::from_secs(3))?;
    ensure!(name == kind);
    WorkstationMedia::take(fd.context("missing Work socket")?)
}

pub(super) fn run<F: WindowFactory>(mut factory: F, display: u32, manager: u32) -> Result<()> {
    let control = WorkstationMedia::stdin()?;
    Hello::start(&control)?;
    let (setup, fence, _) = control.accept::<Setup>(Instant::now() + Duration::from_secs(8))?;
    sandbox::protect()?;
    let mut services = Services::new(
        &control,
        WorkstationMedia::take(fence.context("missing Work fence")?)?,
    )?;
    let host = channel(&control, "trouble")?;
    factory.on_trouble(Rc::new(move |trouble| {
        // Work goes on, whether the host hears of it or not.
        let _ = host.write(&trouble, Instant::now() + Duration::from_secs(1));
    }));
    let size = setup.video.desktop_size();
    factory.configure_video(setup.video)?;
    let mut video = Video::new(factory);
    let platform = Platform {
        pair: ChildSessions {
            parent: setup.parent,
            child: setup.child,
        },
        display,
        size,
        manager,
        playback: setup.playback,
        microphone: setup.microphone,
        clipboard_fence: services.clipboard_fence(),
    };
    let mut endpoint = Endpoint::new(Role::Worker, platform);
    let _watch = services.watch();
    let mut heartbeat = Instant::now();
    loop {
        // Sleep on the actual channels. An idle desktop has no picture timer.
        let ready = services.wait(
            &control,
            &video,
            heartbeat.saturating_duration_since(Instant::now()),
        )?;
        // Cancel pending app launches and held input before any control
        // request from the same poll, even if the worker has been busy.
        if ready & 16 != 0 {
            let (worker, _) = endpoint
                .bound_worker()
                .context("Work interrupted during sign-in")?;
            services.revoke(worker, &mut video)?;
        }
        if ready & 1 != 0 {
            let until = Instant::now() + Duration::from_secs(12);
            let ((epoch, request), fd, _) = control.accept::<(u64, Request)>(until)?;
            let _stale = services.stale_control(epoch);
            ensure!(
                matches!(
                    request.command(),
                    Command::BindVideo { .. } | Command::ProvisionApplication { .. }
                ) == fd.is_some()
            );
            video.file = fd;
            let response = checked(endpoint.answer_with_worker(request, Some(&mut video)))?;
            video.file = None;
            control.write(&response, until)?;
            if endpoint.finished() {
                break;
            }
            ensure!(!endpoint.lost());
        }
        let Some((worker, generation)) = endpoint.bound_worker() else {
            ensure!(ready & !1 == 0);
            heartbeat = Instant::now() + Duration::from_secs(1);
            continue;
        };
        let tick = Instant::now() >= heartbeat;
        if tick {
            worker.identity.reap();
            video.pending.expire();
            video.factory.check_input()?;
            heartbeat = Instant::now() + Duration::from_millis(50);
        }
        services.pump(ready, tick, generation, worker, &mut video)?;
    }
    video.release(true, true)?;
    video.factory.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::audio_refusal;
    use butterpollo_session::workstation::supervisor::RefusalReason::{self, *};

    #[test]
    fn a_microphone_that_fails_takes_no_sound_with_it() {
        let why = |error: anyhow::Error, playback, microphone| {
            *audio_refusal(error, playback, microphone)
                .downcast_ref::<RefusalReason>()
                .unwrap()
        };
        let failed = || anyhow::anyhow!("no node");
        let mic = || failed().context(ChildMicrophone);
        assert_eq!(why(mic(), true, true), ChildMicrophone);
        assert_eq!(why(failed(), true, true), ChildAudio);
        assert_eq!(why(failed(), true, false), ChildAudio);
        assert_eq!(why(failed(), false, true), ChildMicrophone);
        assert_eq!(why(failed(), false, false), WorkerCheck);
    }
}
