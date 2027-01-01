//! Limited helper entry points. Both stay inert until the private SYSTEM
//! pipe and the first role-specific request have been authenticated.

mod beside;
mod playback;
mod services;
use super::service::{self, Answer, HelperStep, Operation, Process, Setup};
use super::{POLL, Pipe, ProviderResult, WorkstationMedia, private, process};
use crate::audio_route::workstation::{
    ChildPlaybackPin, FirstSound, Opening, PinRefusal, PlaybackCandidate,
};
use crate::process::lifetime;
use crate::workstation::{
    Readback,
    clipboard::{ClipboardPrivacyWatch, ClipboardRefusal},
    controllers::WorkerDevices,
    desktop::{self, Question, SignIn, Words, child_desktop},
    identity::{ApprovedExecutable, WorkerIdentity, WorkerPeer},
    readback_due,
};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::workstation::playback::{PlaybackGate, PlaybackInvalidator};
use butterpollo_session::workstation::{
    child::ChildSessions,
    presentation::{
        bridge::{ApprovalScope, Binding, Selection, WatchedPort, Worker},
        feed::WindowSource,
    },
    provider::ProviderError,
    retained::RetainedDesktop,
    supervisor::{
        Application, Command, Endpoint, HelperArgs, HelperPlatform, LaunchBackend, LaunchQueue,
        LaunchReply, LaunchRequest, Progress, Provision, Refusal, RefusalReason, RefusalStep,
        Request, WorkerHandler, beside::Beside,
    },
};
pub use playback::PlaybackSource;
use std::{
    cell::{Cell, OnceCell},
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// The stream layer supplies only previously approved application windows.
/// No window discovery, HWND or application path on the pipe.
pub trait WindowFactory: LaunchBackend<WorkerIdentity> {
    type Source: WindowSource<Encoded = Vec<u8>>;
    /// The words of the small window before Windows asks for the password, for a PC in
    /// `language`.
    fn password_words(language: &str) -> Words;
    fn configure_video(
        &mut self,
        video: butterpollo_media_policy::workstation::app_video::AppVideo,
    ) -> Result<()>;
    fn approve(
        &mut self,
        id: u64,
        image: ApprovedExecutable,
        video: butterpollo_media_policy::workstation::app_video::AppVideo,
    ) -> Result<()>;
    fn withdraw(&mut self, id: u64);
    /// Serve the background game `game` and nothing else, before anything is
    /// approved. `devices` is the worker's one look at its controllers, and `speakers` its one
    /// look at the session's speakers: an error means that sound may no longer stay in here.
    fn enter_game(
        &mut self,
        _game: u32,
        _devices: Rc<WorkerDevices>,
        _speakers: Box<dyn Fn() -> Result<()>>,
    ) -> Result<()> {
        anyhow::bail!("not a game's worker")
    }
    fn select(
        &mut self,
        worker: &WorkerIdentity,
        generation: u64,
        scope: ApprovalScope,
        application: Application,
    ) -> ProviderResult<Selection>;
    fn claim(
        &mut self,
        worker: &WorkerIdentity,
        selection: Selection,
    ) -> ProviderResult<Self::Source>;
    fn clear(&mut self);
    fn prove_capture(&self, worker: &WorkerIdentity, hwnd: usize, size: (u32, u32)) -> Result<()>;
    fn first(
        &mut self,
        store: Option<u64>,
        worker: &WorkerIdentity,
        generation: u64,
        allowed: &dyn Fn() -> bool,
    ) -> Result<()>;
    fn inventory(&mut self, worker: &WorkerIdentity) -> Result<Vec<Process>>;
    fn dispatch(
        &mut self,
        worker: &WorkerIdentity,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer>;
    fn release(&mut self, media: bool) -> Result<()>;
    fn check_input(&mut self) -> Result<()>;
    /// Return the currently approved running application processes that may
    /// contribute Work playback. The helper audio thread never re-resolves an
    /// approval or process; this bounded verifier performs the full process,
    /// executable and worker checks and returns only exact source identities.
    fn playback_sources(&mut self, _worker: &WorkerIdentity) -> Result<Vec<PlaybackSource>> {
        Ok(Vec::new())
    }
}

/// Return None only for normal host invocations. Never fall through to
/// launching the gaming host on a malformed invocation or a broken pipe.
pub fn run_helper(factory: impl WindowFactory) -> Option<Result<()>> {
    if reads_job(std::env::args_os().skip(1)) {
        std::process::exit(lifetime::read_job() as i32);
    }
    match HelperArgs::parse(std::env::args_os().skip(1)) {
        Ok(None) => None,
        Ok(Some(args)) => Some(
            serve(args, factory).map_err(|_| anyhow::anyhow!("workstation helper unavailable")),
        ),
        Err(_) => Some(Err(anyhow::anyhow!(
            "invalid workstation helper invocation"
        ))),
    }
}

/// The copy that the host starts to learn which job a worker is left in. It needs no pipe.
fn reads_job(mut args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.next().is_some_and(|arg| arg == lifetime::READ_JOB) && args.next().is_none()
}

/// Which sound the session of a worker may have.
#[derive(Clone)]
struct Sound {
    playback: bool,
    microphone: bool,
    invalidate: PlaybackInvalidator,
}

impl Sound {
    /// Everything as agreed right now, for the thread that asks.
    fn pin(&self, identity: &WorkerIdentity) -> Result<ChildPlaybackPin> {
        let invalidate = self.invalidate.clone();
        match (self.playback, self.microphone) {
            (true, mic) => ChildPlaybackPin::acquire_watched(identity, mic, invalidate),
            (false, true) => ChildPlaybackPin::acquire_capture_watched(identity, invalidate),
            (false, false) => ChildPlaybackPin::require_audio_off_watched(identity, invalidate),
        }
    }
}

/// Only an independently verified playback route or an audio-off worker is
/// admitted. Clipboard redirection remains disabled in either case.
struct PrivateWorker {
    identity: WorkerIdentity,
    clipboard: ClipboardPrivacyWatch,
    audio: ChildPlaybackPin,
    first_sound: Option<Opening>,
    sound: Sound,
    readback: Readback,
    audio_checked: Cell<Option<Instant>>,
    /// When the last [`Self::check_live`] that found everything in place began.
    live: Cell<Option<Instant>>,
    /// A background game's worker has a second thread for the slow questions.
    beside: OnceCell<Arc<Beside>>,
}

impl PrivateWorker {
    /// For the host's log, once.
    fn first_sound(&self) -> Option<FirstSound> {
        self.first_sound.as_ref()?.result()
    }

    fn unchanged(&self) -> bool {
        self.clipboard.unchanged() && self.audio.unchanged()
    }

    fn check_unchanged(&self) -> Result<()> {
        ensure!(self.unchanged(), "worker route changed");
        Ok(())
    }

    fn read_speakers(&self) -> Result<()> {
        self.audio.recheck()?;
        self.audio_checked.set(Some(Instant::now()));
        Ok(())
    }

    fn recheck(&self) -> Result<()> {
        // Both watches bracket their observations with live identity checks.
        self.readback.renew(
            || self.check_unchanged(),
            || {
                self.read_speakers()?;
                self.clipboard.recheck_beside_feed()
            },
        )
    }

    fn check_live(&self) -> Result<()> {
        let started = Instant::now();
        self.live.set(None);
        self.check_unchanged()?;
        self.identity.recheck()?;
        self.clipboard.maintain_feed()?;
        self.check_speakers()?;
        self.live.set(Some(started));
        Ok(())
    }

    /// Also asked around every picture and sound packet of a background game. They are the
    /// speakers this worker watches anyway, and a full look takes most of a picture's time.
    fn check_speakers(&self) -> Result<()> {
        if self.asked_beside(self.readback.last())? {
            return self.check_unchanged();
        }
        self.readback
            .check(|| self.check_unchanged(), || self.read_speakers())
    }

    /// Whether the second thread has just asked what this one would ask now. `own` is when this
    /// one last did.
    fn asked_beside(&self, own: Option<Instant>) -> Result<bool> {
        let Some(beside) = self.beside.get() else {
            return Ok(false);
        };
        beside
            .stands(own, Instant::now())
            .map_err(|_| anyhow::anyhow!("worker route changed"))
    }

    /// Bounded-period playback verification. Runs on the helper control
    /// thread, never on the audio thread or the 5 ms playback pull. The live
    /// check re-reads the audio endpoint pin whenever its shared 100 ms
    /// readback is due, maintains the clipboard privacy watcher and brackets
    /// the supervised worker identity. The verifier runs every 100 ms and the
    /// published gate expires 250 ms after the actual audio-pin check, so no
    /// batch can be released on a stale pin even if a tick is delayed.
    fn verify_playback(&self) -> Result<Instant> {
        self.check_live()?;
        Ok(self.audio_checked.get().unwrap_or_else(Instant::now))
    }
}

type PrivateFeed<S> = Worker<WatchedPort<WorkstationMedia>, S>;

/// How long the end of a game's worker waits for its stream to ask once more. Sound is due
/// every 5 ms.
const LAST_ANSWER: Duration = Duration::from_millis(250);

struct WindowsVideo<F: WindowFactory> {
    /// The one game of a background game's worker, and whether it is set up.
    game: Option<(u32, bool)>,
    /// What this worker knows about the controllers it can see. Whoever asks first looks, and
    /// everybody after that shares the look: a second one could disagree with it.
    devices: Option<Rc<WorkerDevices>>,
    host: u32,
    factory: F,
    pending: LaunchQueue<F::Prepared>,
    feeds: VecDeque<PrivateFeed<F::Source>>,
}

impl<F: WindowFactory> WindowsVideo<F> {
    fn devices(&mut self) -> ProviderResult<Rc<WorkerDevices>> {
        if let Some(devices) = &self.devices {
            return Ok(devices.clone());
        }
        let devices = WorkerDevices::acquire(self.game.is_some())
            .map_err(|exposure| exposure.reason().into_error())?;
        Ok(self.devices.insert(Rc::new(devices)).clone())
    }

    /// The worker is about to end. If a controller is why, its stream still hears so with its
    /// next request: after that the host only finds the session gone.
    fn last_answers(&mut self) {
        if (self.devices.as_ref()).is_none_or(|devices| devices.unchanged()) {
            return;
        }
        let until = Instant::now() + LAST_ANSWER;
        while !self.feeds.is_empty() && Instant::now() < until {
            // One that has answered fails as soon as the host has closed its end.
            self.feeds.retain_mut(|feed| feed.pump().is_ok());
            super::wait_for_pipe(Duration::from_micros(250));
        }
    }
}

impl<F: WindowFactory> WorkerHandler<Rc<PrivateWorker>> for WindowsVideo<F> {
    fn provision(&mut self, worker: &Rc<PrivateWorker>, approval: Provision) -> ProviderResult<()> {
        let (id, handle, fingerprint, video) = approval.into_parts();
        let recheck = || (worker.recheck()).map_err(|_| RefusalReason::WorkerCheck.into_error());
        recheck()?;
        // SAFETY: this private handler runs only on the owner- and PID-checked
        // SYSTEM pipe. Installed created a fresh duplicate into this exact
        // pinned process. Endpoint checks the generation, sequence and unused
        // approval key before handing it to this sole consumer.
        let image = unsafe { ApprovedExecutable::accept_from_host(handle, fingerprint) };
        // A game's worker is there for that one program, Work's for all the others too.
        let image = image.map_err(|error| match self.game {
            Some(_) => RefusalReason::Game.into_error(),
            None => Refusal {
                status: crate::workstation::refusal::status(&error),
                ..RefusalReason::Application.into()
            }
            .into_error(),
        })?;
        recheck()?;
        if let Some((game, entered)) = &mut self.game {
            // One game, once. Its sound needs the isolated output.
            if *entered || id != u64::from(*game) || !worker.sound.playback {
                return Err(ProviderError::Unavailable);
            }
            *entered = true;
            let game = *game;
            let devices = self.devices()?;
            let live = Rc::downgrade(worker);
            let speakers = move || {
                let worker = live.upgrade().context(RefusalStep::FeedPrivacy)?;
                ensure!(worker.clipboard.unchanged(), RefusalStep::FeedPrivacy);
                worker.check_speakers()
            };
            (self.factory)
                .enter_game(game, devices.clone(), Box::new(speakers))
                .map_err(|_| {
                    if devices.unchanged() {
                        RefusalReason::ChildAudio.into_error()
                    } else {
                        RefusalReason::Controllers.into_error()
                    }
                })?;
            return (self.factory.approve(id, image, video))
                .map_err(|_| RefusalReason::Game.into_error());
        }
        private(self.factory.approve(id, image, video))
    }

    fn withdraw(&mut self, _: &Rc<PrivateWorker>, id: u64) -> ProviderResult<()> {
        self.pending.withdraw(id);
        self.factory.withdraw(id);
        self.feeds.retain_mut(|feed| !feed.withdraw_application(id));
        Ok(())
    }

    fn launch(
        &mut self,
        worker: &Rc<PrivateWorker>,
        generation: u64,
        request: LaunchRequest,
    ) -> ProviderResult<LaunchReply> {
        self.pending
            .dispatch(&mut self.factory, &worker.identity, generation, request)
    }

    fn select(
        &mut self,
        worker: &Rc<PrivateWorker>,
        generation: u64,
        scope: ApprovalScope,
        application: Application,
    ) -> ProviderResult<Selection> {
        self.factory
            .select(&worker.identity, generation, scope, application)
    }

    fn bind(&mut self, worker: &Rc<PrivateWorker>, binding: Binding) -> ProviderResult<()> {
        if self.feeds.len() >= 32 {
            return Err(ProviderError::Unavailable);
        }
        let channel = private(WorkstationMedia::client(&binding.pipe_id(), self.host))?;
        let source = self.factory.claim(&worker.identity, binding.selection())?;
        // A feed cannot extend the lifetime of the worker or its watches.
        let live = Rc::downgrade(worker);
        let channel = WatchedPort::new(channel, move || {
            live.upgrade().is_some_and(|worker| worker.unchanged())
        })?;
        self.feeds.push_back(Worker::new(channel, binding, source)?);
        Ok(())
    }
}

fn serve<F: WindowFactory>(args: HelperArgs, factory: F) -> Result<()> {
    ensure!(
        args.host != std::process::id() && !process::is_system() && !process::elevated()?,
        "workstation helper needs a limited user"
    );
    if args.role == butterpollo_session::workstation::supervisor::Role::Owner {
        use windows::Win32::System::{Diagnostics::Debug::*, ErrorReporting::*};
        // This helper hosts Windows' sign-in control. Never initialize our crash
        // reporter here, and keep WER UI, heap collection and snapshots off.
        // SAFETY: these flags affect only this process, before loading the control.
        unsafe {
            SetErrorMode(THREAD_ERROR_MODE(GetErrorMode()) | SEM_NOGPFAULTERRORBOX);
            WerSetFlags(WER_FAULT_REPORTING(
                WER_FAULT_REPORTING_NO_UI
                    | WER_FAULT_REPORTING_FLAG_NOHEAP.0
                    | WER_FAULT_REPORTING_FLAG_NO_HEAP_ON_QUEUE
                    | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH
                    | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_HANG,
            ))?;
        }
    }
    let pipe = Arc::new(Pipe::workstation_client(&args.pipe, args.host)?);
    let served = attend(&pipe, args, factory);
    if let Err(error) = &served {
        // The host reads this once it misses an answer.
        let _ = pipe.send(&service::last_words(error));
    }
    served
}

fn attend<F: WindowFactory>(pipe: &Arc<Pipe>, args: HelperArgs, mut factory: F) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(12);
    let Setup {
        video,
        playback,
        microphone_enabled,
        pipes,
        display,
        microphone,
        game,
    } = loop {
        // Setup fields are bounded and still authenticated by the private
        // control pipe before any role-specific request is served.
        if let Some(setup) = pipe.receive::<Setup>()? {
            break setup;
        }
        ensure!(Instant::now() < until);
        std::thread::sleep(POLL);
    };
    let owner = args.role == butterpollo_session::workstation::supervisor::Role::Owner;
    ensure!(valid_setup_for_role(
        owner,
        pipes.is_some(),
        display.is_some(),
        microphone_enabled,
        microphone.is_some(),
    ));
    if !owner {
        crate::workstation::identity::detach_process_console();
    }
    // A game's session gets its size from the device that plays.
    let size = video
        .as_ref()
        .filter(|_| game.is_none())
        .map(|video| video.desktop_size());
    if !owner && let Some(video) = video {
        ensure!(pipes.is_some());
        factory.configure_video(video)?;
    }
    // Connect immediately so the host's display_owner() check succeeds; spawn
    // serve_owner once Command::Open supplies the expected generation.
    let mut microphone_pipe = microphone
        .map(|id| WorkstationMedia::client(&id, args.host))
        .transpose()?;
    let display = display
        .map(|(id, keys, image_id)| {
            crate::workstation::webauthn::attach(&keys, args.host, u128::from_le_bytes(image_id))?;
            crate::workstation::desktop::resize::DisplayServer::attach(&id, args.host)
        })
        .transpose()?;
    let playback_gate: PlaybackGate<Vec<PlaybackSource>> = PlaybackGate::new(Instant::now());
    let mut services = pipes
        .map(|ids| {
            services::Server::new(
                ids,
                args.host,
                playback,
                game.is_some(),
                playback_gate.clone(),
            )
        })
        .transpose()?;
    // Keep a failed pin as a refusal for Open. Exiting before reading the
    // request would turn this into an unexplained broken pipe at the host.
    let speakers = (owner && playback)
        .then(PlaybackCandidate::for_feed)
        .transpose()
        .map_err(|error| {
            crate::workstation::refusal::classify(&error, RefusalReason::OwnerPlayback)
        });
    // The desktop's own thread says it, while this one waits for the desktop.
    let tell = Arc::clone(pipe);
    let question = Question {
        words: F::password_words(&desktop::language()),
        tell: Arc::new(move |asking| {
            let _ = tell.send(&Progress { asking });
        }),
    };
    let mut endpoint = Endpoint::new(
        args.role,
        Windows {
            host: args.host,
            control_id: args.pipe,
            playback,
            microphone: microphone_enabled,
            speakers,
            peer_checked: Cell::new(None),
            display,
            size,
            question,
            playback_invalidator: playback_gate.invalidator(),
        },
    );
    let mut video = WindowsVideo {
        game: game.map(|game| (game, false)),
        devices: None,
        host: args.host,
        factory,
        pending: LaunchQueue::default(),
        feeds: VecDeque::new(),
    };
    let start = Instant::now();
    let mut active = false;
    let mut checked = start;
    let mut last_activity = start;
    while !endpoint.finished() {
        video.pending.expire();
        ensure!(
            active || start.elapsed() < Duration::from_secs(15),
            "workstation startup expired"
        );
        let mut busy = false;
        if let Some(request) = pipe.receive::<Request>()? {
            let is_open = matches!(request.command(), Command::Open { .. });
            let open_generation = request.generation();
            // Any control request other than the identity readback can change
            // approved applications or worker lifetime. Fence playback before
            // it runs; the bounded verifier republishes on the next loop.
            if let Some(server) = services.as_mut()
                && !matches!(request.command(), Command::Check {})
            {
                server.invalidate_playback();
            }
            let reply = endpoint
                .answer_with_worker(request, Some(&mut video))
                .map_err(|_| anyhow::anyhow!("workstation request refused"))?;
            active = true;
            busy = true;
            if is_open {
                if open_succeeded(&reply)
                    && let Some(mic_pipe) = microphone_pipe.take()
                {
                    std::thread::Builder::new()
                        .name("work-mic-input".into())
                        .spawn(move || {
                            if let Err(error) =
                                super::microphone::serve_owner(mic_pipe, open_generation)
                            {
                                crate::workstation::microphone::clear_pending();
                                tracing::warn!(%error, "Work microphone channel stopped");
                            }
                        })?;
                } else {
                    crate::workstation::microphone::clear_pending();
                    drop(microphone_pipe.take());
                }
            }
            // What a lost worker's streams still hear is said below, and its end lets go of all.
            if !endpoint.worker_bound() && !endpoint.lost() {
                video.pending.clear();
                video.feeds.clear();
                video.factory.clear();
            }
            pipe.send(&reply)?;
        }
        // The retained desktop runs its own STA heartbeat. A worker cannot
        // regain a lost desktop just because the next check looks familiar.
        if active && checked.elapsed() >= Duration::from_secs(1) {
            endpoint.heartbeat();
            checked = Instant::now();
        }
        if endpoint.lost() {
            video.last_answers();
            return Err(
                anyhow::anyhow!("workstation worker lost its session").context(HelperStep::Worker)
            );
        }
        match (services.as_mut(), endpoint.bound_worker()) {
            (Some(server), Some((worker, generation))) => {
                let heard = server.verify_playback(worker, generation, &mut video);
                let served = service::during(HelperStep::Sound, heard).and_then(|()| {
                    let served = server.pump(worker, generation, &mut video);
                    service::during(HelperStep::Request, served)
                });
                if served.is_err() {
                    video.last_answers();
                }
                busy |= served?;
            }
            (Some(server), None) => {
                server.invalidate_playback();
                server.stop_playback_all();
            }
            _ => {}
        }
        // Check the control pipe between media requests, even if every
        // window is busy. Rotate idle feeds without sleeping per window.
        for _ in 0..video.feeds.len() {
            let Some(mut feed) = video.feeds.pop_front() else {
                break;
            };
            if let Ok(served) = feed.pump() {
                video.feeds.push_back(feed);
                if served {
                    busy = true;
                    break;
                }
            }
        }
        if busy {
            last_activity = Instant::now();
        } else {
            // A burst of media requests also needs prompt desktop-owner
            // confirmations. Back off again after the burst ends.
            super::wait_for_pipe(if last_activity.elapsed() < Duration::from_millis(50) {
                Duration::from_micros(250)
            } else {
                Duration::from_millis(2)
            });
        }
    }
    Ok(())
}

fn valid_setup_for_role(
    owner: bool,
    has_pipes: bool,
    has_display: bool,
    microphone_enabled: bool,
    has_microphone_pipe: bool,
) -> bool {
    if owner {
        !has_pipes
            && (!microphone_enabled || has_display)
            && (has_microphone_pipe == microphone_enabled)
    } else {
        !has_display && !has_microphone_pipe
    }
}

fn open_succeeded(reply: &butterpollo_session::workstation::supervisor::Reply) -> bool {
    serde_json::to_value(reply).is_ok_and(|value| {
        value
            .get("status")
            .and_then(|status| status.get("status"))
            .and_then(serde_json::Value::as_str)
            == Some("connected")
    })
}

struct Windows {
    display: Option<crate::workstation::desktop::resize::DisplayPipe>,
    /// The hidden desktop's size as it opens.
    size: Option<(u32, u32)>,
    question: Question,
    host: u32,
    control_id: String,
    playback: bool,
    microphone: bool,
    speakers: Result<Option<PlaybackCandidate>, Refusal>,
    peer_checked: Cell<Option<Instant>>,
    playback_invalidator: PlaybackInvalidator,
}

impl Windows {
    fn speakers(&self) -> ProviderResult<Option<&PlaybackCandidate>> {
        self.speakers
            .as_ref()
            .map(Option::as_ref)
            .map_err(|refusal| refusal.into_error())
    }
}

fn clipboard_refusal(err: anyhow::Error) -> ProviderError {
    let detail = ClipboardRefusal::classify(&err);
    tracing::warn!(
        clipboard = detail.code(),
        "Workstation clipboard privacy check refused"
    );
    let reason = match detail {
        ClipboardRefusal::HistoryEnabled => RefusalReason::ClipboardHistory,
        ClipboardRefusal::RoamingEnabled => RefusalReason::ClipboardRoaming,
        _ => RefusalReason::ClipboardPrivacy,
    };
    Refusal {
        reason,
        step: None,
        status: Some(detail.tag()),
    }
    .into_error()
}

impl HelperPlatform for Windows {
    type Worker = Rc<PrivateWorker>;
    type Peer = WorkerPeer;

    fn owner(&self, parent: u32, prompt: bool) -> ProviderResult<RetainedDesktop> {
        if process::current_session().ok() != Some(parent) || process::console_session() != parent {
            return Err(RefusalReason::OwnerConsole.into_error());
        }
        let speakers = self.speakers()?;
        if let Some(display) = &self.display {
            return desktop::provisioned(
                prompt.then(|| self.question.clone()),
                speakers,
                self.microphone,
                display.clone(),
                self.size,
            )
            .map_err(|error| desktop::owner_refusal(&error));
        }
        if speakers.is_some() || self.microphone {
            return Err(ProviderError::Unavailable);
        }
        Ok(child_desktop(if prompt {
            SignIn::LocalWindowsPrompt
        } else {
            SignIn::Automatic
        }))
    }

    fn enter(&self, pair: ChildSessions) -> ProviderResult<Self::Worker> {
        let identity = WorkerIdentity::capture_supervised(pair, &self.control_id, self.host)
            .map_err(|_| RefusalReason::ChildDesktop.into_error())?;
        let clipboard =
            ClipboardPrivacyWatch::acquire_watched(&identity, self.playback_invalidator.clone())
                .map_err(clipboard_refusal)?;
        let sound = Sound {
            playback: self.playback,
            microphone: self.microphone,
            invalidate: self.playback_invalidator.clone(),
        };
        let audio =
            sound
                .pin(&identity)
                .map_err(|error| match error.downcast_ref::<PinRefusal>() {
                    Some(PinRefusal::CaptureCandidate) => {
                        RefusalReason::ChildMicrophone.into_error()
                    }
                    _ => RefusalReason::ChildAudio.into_error(),
                })?;
        // As early as the speakers are sure: it is of no use once a program plays something.
        let first_sound = self.playback.then(Opening::begin);
        let worker = Rc::new(PrivateWorker {
            identity,
            clipboard,
            audio,
            first_sound,
            sound,
            readback: Readback::default(),
            audio_checked: Cell::new(None),
            live: Cell::new(None),
            beside: OnceCell::new(),
        });
        worker
            .recheck()
            .map_err(|_| RefusalReason::WorkerCheck.into_error())?;
        Ok(worker)
    }

    fn pin(
        &self,
        pair: ChildSessions,
        pid: u32,
        created: u64,
    ) -> ProviderResult<(WorkerPeer, u64)> {
        let peer = private(WorkerPeer::bind(pair.parent, pair.child, pid, created))?;
        let evidence = private(peer.session_evidence())?;
        Ok((peer, evidence.target.logon_id))
    }

    fn check_worker(&self, worker: &Self::Worker) -> ProviderResult<()> {
        private(worker.recheck())
    }

    fn check_worker_identity(&self, worker: &Self::Worker) -> ProviderResult<()> {
        private(worker.check_live())
    }

    fn check_peer(&self, peer: &WorkerPeer) -> ProviderResult<()> {
        let last = self.peer_checked.take();
        if let Some(pin) = self.speakers()? {
            pin.check_feed().map_err(|error| {
                crate::workstation::refusal::classify(&error, RefusalReason::OwnerPlayback)
                    .into_error()
            })?;
        }
        let started = Instant::now();
        if readback_due(last, started) {
            private(peer.recheck())?;
            self.peer_checked.set(Some(started));
        } else {
            private(peer.check_pins())?;
            self.peer_checked.set(last);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_one_argument_makes_a_copy_that_reads_the_job() {
        let reads = |args: &[&str]| reads_job(args.iter().map(Into::into));
        assert!(reads(&[lifetime::READ_JOB]));
        for args in [
            &[][..],
            &["--workstation-worker"],
            &[lifetime::READ_JOB, "4242"],
            &["--config", lifetime::READ_JOB],
        ] {
            assert!(!reads(args), "{args:?}");
        }
        // Anything else that looks like it still never starts the host.
        for args in [
            &[lifetime::READ_JOB, "4242"][..],
            &["-v", lifetime::READ_JOB],
        ] {
            assert!(HelperArgs::parse(args.iter().map(Into::into)).is_err());
        }
    }

    #[test]
    fn setup_propagates_microphone_flag_to_worker_without_owner_pipe() {
        assert!(valid_setup_for_role(true, false, true, true, true));
        assert!(valid_setup_for_role(true, false, true, false, false));
        assert!(valid_setup_for_role(true, false, false, false, false));
        assert!(!valid_setup_for_role(true, false, true, true, false));
        assert!(!valid_setup_for_role(true, false, false, true, true));
        assert!(!valid_setup_for_role(true, true, true, false, false));

        assert!(valid_setup_for_role(false, true, false, true, false));
        assert!(valid_setup_for_role(false, true, false, false, false));
        assert!(!valid_setup_for_role(false, true, false, true, true));
        assert!(!valid_setup_for_role(false, true, true, false, false));
    }

    #[test]
    fn one_full_look_serves_all_who_ask_within_its_time_and_a_failed_one_nobody() {
        let (readback, reads) = (Readback::default(), Cell::new(0));
        let read = || {
            reads.set(reads.get() + 1);
            Ok(())
        };
        let began = Instant::now();
        readback.renew(|| Ok(()), read).unwrap();
        for _ in 0..20 {
            readback.check(|| Ok(()), read).unwrap();
        }
        assert!(reads.get() <= 1 + began.elapsed().as_millis() / 100);

        // After a reported change nothing older counts, also when it is reported no more.
        let before = reads.get();
        let changed = || anyhow::bail!("a change was reported");
        assert!(readback.check(changed, read).is_err());
        assert!(readback.check(|| Ok(()), || anyhow::bail!("lost")).is_err());
        readback.check(|| Ok(()), read).unwrap();
        assert_eq!(reads.get(), before + 1);
    }

    #[test]
    fn intervening_checks_never_renew_or_extend_route_readback() {
        let last = Instant::now();
        assert!(readback_due(None, last));
        for ms in 0..100 {
            assert!(!readback_due(Some(last), last + Duration::from_millis(ms)));
        }
        assert!(readback_due(Some(last), last + Duration::from_millis(100)));
        assert!(readback_due(Some(last), last + Duration::from_secs(1)));
        assert!(readback_due(Some(last + Duration::from_millis(1)), last));
    }

    #[test]
    fn clipboard_refusal_preserves_exact_stage_tag_across_helper_pipe() {
        for (detail, expected_reason) in [
            (
                ClipboardRefusal::HistoryEnabled,
                RefusalReason::ClipboardHistory,
            ),
            (
                ClipboardRefusal::RoamingEnabled,
                RefusalReason::ClipboardRoaming,
            ),
            (
                ClipboardRefusal::SettingsQueryUnavailable,
                RefusalReason::ClipboardPrivacy,
            ),
            (ClipboardRefusal::Runtime, RefusalReason::ClipboardPrivacy),
            (
                ClipboardRefusal::HistorySubscription,
                RefusalReason::ClipboardPrivacy,
            ),
            (
                ClipboardRefusal::RoamingSubscription,
                RefusalReason::ClipboardPrivacy,
            ),
            (ClipboardRefusal::Drift, RefusalReason::ClipboardPrivacy),
        ] {
            let err = clipboard_refusal(anyhow::Error::new(detail));
            let parsed = Refusal::from_error(&err).expect("fixed refusal envelope");
            assert_eq!(parsed.reason, expected_reason);
            assert_eq!(parsed.step, None);
            assert_eq!(
                parsed.status.and_then(ClipboardRefusal::from_tag),
                Some(detail)
            );
        }
    }
}
