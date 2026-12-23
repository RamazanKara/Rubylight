//! The Windows session of a background game: the supervised child session
//! that Workstation Mode uses, opened for one game and closed with it. Every
//! start gets a coordinator of its own, so Work can never attach to a game
//! and a game never reaches Work.

use super::{
    Game, GameWindow,
    play::{self, Desk, Lease, Pass, Sound, Stage, Want},
    refusal::Refusal,
};
use crate::{
    nucleus::mode::Mode,
    session::Session,
    workstation::{
        AccessPath, Attachment, LockPolicy, Permissions, PresentationId, Role,
        child::{ChildProvider, ChildSessions, ChildWorker},
        presentation::{bridge::AccessUnit, feed::WindowSource},
        provider::{
            AttachRequest, Coordinator, CoordinatorError, CoordinatorPhase, DeviceSession,
            ProviderError, ProviderSession, StartRequest, WorkstationProvider,
        },
        supervisor::{
            AccountKey, Launcher, Provision, RefusalReason, SupervisedDesktop, VideoLauncher,
            WorkerStamp,
        },
    },
};
use butterpollo_media_policy::rtsp::Negotiated;
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};

/// How long a started game may take to show its window.
const WINDOW: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(200);

/// The approved game as its worker sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Gone,
    /// It runs and has no window yet.
    Starting,
    Ready,
}

/// What the desk needs from the platform. Everything here names the one
/// approved game by its library ID, never by a path or a process.
/// Only the log hears the name of its program.
pub trait Stand: 'static {
    type Launcher: VideoLauncher<Handle: Send> + Send + 'static;
    type Worker: ChildWorker + Send + 'static;
    /// Pin `want`'s game and prepare its provider. Opens no session, but
    /// notes for a restart that one is about to be opened.
    fn provide(
        &mut self,
        play: u64,
        want: &Want,
    ) -> Result<(Self::Launcher, Self::Worker), Refusal>;
    /// The session is verified and still empty. Size its display.
    fn ready(&mut self, session: &ProviderSession) -> Result<(), ProviderError>;
    fn look(&mut self, session: &ProviderSession, app: u32) -> Result<Seen, ProviderError>;
    /// The file name of the game's program, for the log alone.
    fn program(&self) -> String;
    /// Set what the worker encodes from its next stream on.
    fn format(
        &mut self,
        session: &ProviderSession,
        app: u32,
        negotiated: &Negotiated,
    ) -> Result<(), ProviderError>;
    /// Whether Windows confirms that nothing of this start is left.
    fn gone(&mut self, play: u64) -> bool;
}

/// One stream's encrypted packets, each checked by the worker again. An
/// error ends the stream; the state machine finds out why.
pub trait Reel {
    fn due(&self) -> Option<Instant>;
    fn picture(&mut self, now: Instant, out: &mut Vec<Vec<u8>>) -> Result<(), Refusal>;
    fn sound(&mut self, out: &mut Vec<Vec<u8>>) -> Result<(), Refusal>;
}

type Host<S> = Coordinator<
    ChildProvider<SupervisedDesktop<Seated<<S as Stand>::Launcher>>, <S as Stand>::Worker>,
>;

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Ask {
    /// The number of the new session, and where the answer goes.
    Seat(u32, mpsc::Sender<bool>),
    Done,
}

/// Says that a start is over, however it ended.
struct Done(mpsc::Sender<Ask>);

impl Drop for Done {
    fn drop(&mut self) {
        let _ = self.0.send(Ask::Done);
    }
}

/// Asks for the seat between the sign-in and the worker's start: the worker
/// must find the private pad when it first looks at its controllers.
struct Seated<L> {
    launcher: L,
    ask: Option<mpsc::Sender<Ask>>,
}

impl<L: Launcher> Launcher for Seated<L> {
    type Handle = L::Handle;
    fn owner(&mut self) -> Result<(L::Handle, u32), ProviderError> {
        self.launcher.owner()
    }
    fn worker(
        &mut self,
        owner: &L::Handle,
        pair: ChildSessions,
    ) -> Result<(L::Handle, WorkerStamp), ProviderError> {
        let ask = self.ask.take().ok_or(ProviderError::Unavailable)?;
        let (answer, seated) = mpsc::channel();
        ask.send(Ask::Seat(pair.child, answer))
            .map_err(|_| ProviderError::Unavailable)?;
        if !seated.recv().unwrap_or(false) {
            return Err(ProviderError::Unavailable);
        }
        self.launcher.worker(owner, pair)
    }
    fn verify(
        &self,
        owner: &L::Handle,
        worker: &L::Handle,
        pair: ChildSessions,
        stamp: WorkerStamp,
    ) -> Result<AccountKey, ProviderError> {
        self.launcher.verify(owner, worker, pair, stamp)
    }
    fn verify_closed(&self, owner: &L::Handle) -> Result<(), ProviderError> {
        self.launcher.verify_closed(owner)
    }
    fn application_ids(&self) -> Vec<u64> {
        self.launcher.application_ids()
    }
    fn provision(&self, worker: &L::Handle, id: u64) -> Result<Provision, ProviderError> {
        self.launcher.provision(worker, id)
    }
    fn forget_application(&mut self, id: u64) {
        self.launcher.forget_application(id);
    }
    fn finish_applications(&mut self) {
        self.launcher.finish_applications();
    }
}

impl<L: VideoLauncher> VideoLauncher for Seated<L> {
    type Media = L::Media;
    fn prepare_media(&self, worker: &L::Handle) -> Result<(L::Media, String), ProviderError> {
        self.launcher.prepare_media(worker)
    }
    fn verify_media(&self, worker: &L::Handle, media: &L::Media) -> Result<(), ProviderError> {
        self.launcher.verify_media(worker, media)
    }
}

/// Whether the routes are in order: found so a moment ago, or by a look taken now.
#[derive(Clone, Copy)]
enum When {
    Lately,
    Now,
}

struct Watch {
    play: u64,
    check: Box<dyn FnMut(When) -> bool + Send>,
}

/// Whether the open session's own display, speakers, input desktop and
/// devices are still the proven ones, on both of its sides. Once lost, they
/// stay lost for that start.
#[derive(Clone, Default)]
pub struct Routes(Arc<Mutex<Option<Watch>>>);

impl Routes {
    fn begin(&self, play: u64, check: Box<dyn FnMut(When) -> bool + Send>) {
        *locked(&self.0) = Some(Watch { play, check });
    }

    fn end(&self) {
        *locked(&self.0) = None;
    }

    pub fn hold(&self, play: u64) -> bool {
        self.ask(play, When::Lately)
    }

    fn ask(&self, play: u64, when: When) -> bool {
        let mut slot = locked(&self.0);
        let Some(watch) = slot.as_mut().filter(|watch| watch.play == play) else {
            return false;
        };
        let holds = (watch.check)(when);
        if !holds {
            *slot = None;
        }
        holds
    }

    /// Like `hold`, from a look taken now.
    fn proven(&self, at: Stage, refusal: Refusal) -> Result<Lease, Refusal> {
        self.ask(at.play, When::Now)
            .then(|| Lease::new(at, at.play))
            .ok_or(refusal)
    }
}

/// The game's sound. Each look at the routes covers the speakers inside the
/// session and the virtual ones that receive them at the PC.
pub struct Speakers(Routes);

impl Sound for Speakers {
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        self.0.proven(at, Refusal::Sound)
    }
    fn current(&mut self, lease: Lease) -> bool {
        self.0.hold(lease.id())
    }
}

struct Open<S: Stand> {
    play: u64,
    app: u32,
    host: Arc<Mutex<Host<S>>>,
    game: Game,
    device: DeviceSession,
    /// Who the coordinator answers, once the session is verified.
    owner: Option<(Attachment, ProviderSession)>,
    /// No stream has used this attachment yet.
    fresh: bool,
}

pub struct SessionDesk<S: Stand> {
    stand: S,
    open: Option<Open<S>>,
    routes: Routes,
}

fn refused(error: &CoordinatorError) -> Refusal {
    tracing::warn!(?error, "no Windows session for the background game");
    match error {
        CoordinatorError::Provider(error) => match RefusalReason::from_error(error) {
            Some(RefusalReason::OwnerPlayback | RefusalReason::ChildAudio) => Refusal::Sound,
            _ => Refusal::Session,
        },
        CoordinatorError::Isolation(_) | CoordinatorError::InvalidFirstFrame => Refusal::Picture,
        _ => Refusal::Session,
    }
}

/// End the session behind `host`. True once nothing of it is left. A pending
/// clean-up can be about a lost stream alone, and leave the session open.
fn signed_out<P: WorkstationProvider>(host: &mut Coordinator<P>) -> bool {
    if host.has_pending_cleanup() && host.retry_cleanup().is_err() {
        return false;
    }
    match host.phase() {
        CoordinatorPhase::Idle | CoordinatorPhase::Ended => true,
        _ => host
            .workstation()
            .map(|session| session.generation())
            .is_some_and(|generation| host.end_locally(generation).is_ok()),
    }
}

impl<S: Stand> SessionDesk<S> {
    pub fn new(stand: S) -> Self {
        Self {
            stand,
            open: None,
            routes: Routes::default(),
        }
    }

    pub fn stand(&mut self) -> &mut S {
        &mut self.stand
    }

    pub fn routes(&self) -> Routes {
        self.routes.clone()
    }

    pub fn speakers(&self) -> Speakers {
        Speakers(self.routes())
    }

    /// Open the running game's window for one stream. `packet_size` is the
    /// negotiated one, or less where the network needs it.
    pub fn stream<P: 'static, A: 'static>(
        &mut self,
        at: Stage,
        session: &Arc<Session<P, A>>,
        packet_size: usize,
        pass: Pass,
    ) -> Result<Box<dyn Reel>, Refusal> {
        let open = self
            .open
            .as_ref()
            .filter(|open| open.play == at.play)
            .ok_or(Refusal::Session)?;
        let (owner, provider) = open.owner.as_ref().ok_or(Refusal::Session)?;
        self.stand
            .format(provider, open.app, &session.config)
            .map_err(|_| Refusal::Picture)?;
        let window = open
            .game
            .open(
                &mut *locked(&open.host),
                owner,
                session,
                packet_size,
                move || pass.holds(),
            )
            .map_err(|error| {
                tracing::warn!(?error, "the background game's window did not open");
                Refusal::Picture
            })?;
        Ok(Box::new(Film::<S, _, P, A> {
            host: open.host.clone(),
            window,
            program: Some(self.stand.program()),
            listen: Instant::now(),
        }))
    }
}

impl<S: Stand> Desk for SessionDesk<S> {
    fn open(
        &mut self,
        play: u64,
        want: &Want,
        _: Instant,
        seat: &mut dyn FnMut(u32) -> Result<(), Refusal>,
    ) -> Result<u32, Refusal> {
        if self.open.is_some() {
            return Err(Refusal::Closing);
        }
        let game =
            Game::select(Mode::Workstation, &want.device, want.app).ok_or(Refusal::NoExecutable)?;
        let (launcher, worker) = self.stand.provide(play, want)?;
        let (ask, asked) = mpsc::channel();
        let launcher = Seated {
            launcher,
            ask: Some(ask.clone()),
        };
        let desktop = SupervisedDesktop::new(launcher, false);
        let mut host = Coordinator::new(ChildProvider::new(desktop, worker));
        let device = DeviceSession::new(&want.device, true, true);
        let presentation = PresentationId::new();
        // Exactly what one game window needs. No clipboard, files, terminal
        // or peripherals.
        let attempt = host
            .begin_start(StartRequest {
                device: device.clone(),
                role: Role::Control,
                path: AccessPath::Lan,
                presentation,
                grant: Permissions {
                    viewer: Some(presentation),
                    control: true,
                    ..Default::default()
                },
                lock_policy: LockPolicy::Continue,
            })
            .map_err(|error| refused(&error))?;
        let host = Arc::new(Mutex::new(host));
        // From here on `close` has something to end.
        let open = self.open.insert(Open {
            play,
            app: want.app,
            host: host.clone(),
            game,
            device,
            owner: None,
            fresh: true,
        });
        // The start runs beside this thread, because the seat it asks for
        // half way belongs to the caller.
        let (started, seated) = std::thread::scope(|scope| {
            let host = &host;
            let start = scope.spawn(move || {
                let _done = Done(ask);
                locked(host).complete_start(attempt)
            });
            let mut seated = Ok(());
            while let Ok(Ask::Seat(session, answer)) = asked.recv() {
                seated = seat(session);
                let _ = answer.send(seated.is_ok());
            }
            (start.join(), seated)
        });
        seated?;
        let live = started
            .map_err(|_| Refusal::Session)?
            .map_err(|error| refused(&error))?;
        let session = locked(&host)
            .owned_session()
            .cloned()
            .ok_or(Refusal::Session)?;
        let number = session.identity.session_id;
        self.stand.ready(&session).map_err(|_| Refusal::Session)?;
        open.owner = Some((live.attachment, session));
        let lately = {
            let mut host = locked(&host);
            host.watch_isolation().map_err(|error| refused(&error))?;
            host.lately_isolated()
        };
        self.routes.begin(
            play,
            Box::new(move |when| match when {
                // Input asks before every event, and mostly needs no lock.
                When::Lately => lately() || locked(&host).recent_isolation().is_ok(),
                When::Now => locked(&host).recheck_isolation().is_ok(),
            }),
        );
        Ok(number)
    }

    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        let open = self
            .open
            .as_mut()
            .filter(|open| open.play == at.play)
            .ok_or(Refusal::Session)?;
        if !std::mem::take(&mut open.fresh) {
            // The returning device attaches anew. Nothing its last stream
            // held is good for this one.
            let (owner, _) = open.owner.as_mut().ok_or(Refusal::Session)?;
            let mut host = locked(&open.host);
            let request = AttachRequest {
                device: open.device.clone(),
                role: Role::Control,
                path: AccessPath::Lan,
                presentation: owner.presentation,
            };
            let live = host
                .detach()
                .and_then(|_| host.resume(request))
                .map_err(|error| refused(&error))?;
            *owner = live.attachment;
        }
        self.routes.proven(at, Refusal::Picture)
    }

    fn current(&mut self, lease: Lease) -> bool {
        self.routes.hold(lease.id())
    }

    fn start_game(
        &mut self,
        at: Stage,
        until: Instant,
        go: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        let open = self
            .open
            .as_ref()
            .filter(|open| open.play == at.play)
            .ok_or(Refusal::Session)?;
        let (owner, session) = open.owner.as_ref().ok_or(Refusal::Session)?;
        open.game
            .launch(&mut *locked(&open.host), owner, go)
            .map_err(|error| {
                tracing::warn!(?error, "the background game did not start");
                if go() {
                    Refusal::Start
                } else {
                    Refusal::Cancelled
                }
            })?;
        let until = until.min(Instant::now() + WINDOW);
        loop {
            match self.stand.look(session, open.app) {
                Ok(Seen::Ready) => return Ok(()),
                Ok(Seen::Gone) => return Err(Refusal::Exited),
                Ok(Seen::Starting) => {}
                Err(_) => return Err(Refusal::Session),
            }
            if !go() {
                return Err(Refusal::Cancelled);
            }
            if Instant::now() >= until {
                return Err(Refusal::NoWindow);
            }
            std::thread::sleep(LOOK);
        }
    }

    fn game(&mut self, at: Stage) -> play::Game {
        let session = self
            .open
            .as_ref()
            .filter(|open| open.play == at.play)
            .and_then(|open| Some((&open.owner.as_ref()?.1, open.app)));
        let Some((session, app)) = session else {
            return play::Game::Lost;
        };
        match self.stand.look(session, app) {
            Ok(Seen::Gone) => play::Game::Exited,
            Ok(Seen::Starting | Seen::Ready) => play::Game::Running,
            Err(_) => play::Game::Lost,
        }
    }

    fn close(&mut self, play: u64) -> bool {
        self.routes.end();
        if let Some(open) = &self.open {
            if !signed_out(&mut locked(&open.host)) {
                return false;
            }
            self.open = None;
        }
        self.stand.gone(play)
    }
}

/// One stream of the game's window.
struct Film<S: Stand, W: WindowSource, P, A> {
    host: Arc<Mutex<Host<S>>>,
    window: GameWindow<W, P, A>,
    /// The game's program, until the log has heard of its late sound.
    program: Option<String>,
    /// Asking the worker for sound costs a round trip.
    listen: Instant,
}

impl<S: Stand, W: WindowSource<Encoded = AccessUnit>, P, A> Reel for Film<S, W, P, A> {
    fn due(&self) -> Option<Instant> {
        self.window.next_due().ok()
    }

    fn picture(&mut self, now: Instant, out: &mut Vec<Vec<u8>>) -> Result<(), Refusal> {
        self.window
            .poll(&mut *locked(&self.host), now, |packets| {
                out.extend_from_slice(packets);
                true
            })
            .map(drop)
            .map_err(|_| Refusal::Picture)
    }

    fn sound(&mut self, out: &mut Vec<Vec<u8>>) -> Result<(), Refusal> {
        let now = Instant::now();
        if now < self.listen {
            return Ok(());
        }
        let sent = self
            .window
            .poll_audio(&mut *locked(&self.host), |packets| {
                out.extend_from_slice(packets);
                true
            })
            .map_err(|_| Refusal::Sound)?;
        if let Some(late) = self.window.late_sound()
            && let Some(program) = self.program.take()
        {
            tracing::info!(
                program,
                late_ms = late.as_millis() as u64,
                "late sound of the background game was left out, told once per stream"
            );
        }
        // A packet lasts at least 5 ms. Behind it may be the next one.
        self.listen = now + Duration::from_millis(if sent { 1 } else { 2 });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
