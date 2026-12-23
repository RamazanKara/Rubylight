//! The Windows side of background games. Each game gets a supervised child
//! session of its own. The services behind it are those of a Work session,
//! but its worker only observes, shows the game, reads the pad and lets go.

use super::{
    PrivateGames, Refusal,
    adapter::{self, Adapter, Order, Screen},
};
use crate::{
    state::{Host, Session, Shared},
    workstation::{
        recovery::{Recovery, RecoveryJournalV2},
        services::{self, WindowsServices},
        worker::{Action, Resources, Services, Worker},
    },
};
use butterpollo_media_policy::{
    rtsp::{Negotiated, WebRtcCodec},
    workstation::app_video::AppVideo,
};
use butterpollo_session::workstation::{
    IsolationEvidence,
    game::{
        desk::{Reel, Routes, Seen, SessionDesk, Stand},
        pad::{Seat, State, Witness},
        play::{Pads, Pass, Plays, Stage, Want},
    },
    provider::{ProviderError, ProviderSession},
    supervisor::{Launcher, VideoLauncher},
};
use butterpollo_win_io::{
    input::PrivatePads,
    workstation::{
        identity::ApprovedExecutable,
        supervisor::{
            game_launcher,
            service::{Answer, Operation, WorkerLink},
        },
    },
};
use rubylight_native_api::workstation as wire;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

/// Every game has a coordinator of its own, whose first session this is.
const GENERATION: u64 = 1;
/// How long a new pad state may take to reach XInput in the game's session.
const ARRIVES: Duration = Duration::from_millis(500);

/// The worker of the open session, for questions beside the coordinator.
type Link = Arc<Mutex<Option<(WorkerLink, ProviderSession)>>>;

fn ask(worker: &Link, operation: Operation) -> Result<Answer, ProviderError> {
    let open = worker
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let (link, session) = open.ok_or(ProviderError::Unavailable)?;
    link.call(&session, operation, &|| true)
        .map_err(|_| ProviderError::Unavailable)
}

fn journal(profile: &Path) -> PathBuf {
    profile.join("background-game")
}

/// Whether a game of an earlier run of this host still has its Windows
/// session. `desk` answers for Windows. Nobody may adopt or end that session
/// from a file: only the person who signs out can tell what is in it.
pub(in crate::workstation) fn left_behind(
    profile: &Path,
    desk: &impl Recovery,
) -> anyhow::Result<bool> {
    let folder = journal(profile);
    if !folder.exists() {
        return Ok(false);
    }
    let mut journal = match RecoveryJournalV2::open(&folder) {
        Ok(journal) => journal,
        Err(error) => {
            // It only ever notes the one Windows session, so without one a
            // damaged journal has nothing left to say.
            desk.restore_if_owned(&services::desktop(GENERATION))?;
            tracing::warn!(%error, "the background game's damaged recovery journal is set aside");
            let aside = folder.with_extension("damaged");
            let _ = std::fs::remove_dir_all(&aside);
            std::fs::rename(&folder, aside)?;
            return Ok(false);
        }
    };
    let noted = journal.checkpoint() > 0;
    Ok(noted && journal.unwind(0, desk).is_err())
}

struct Windows<F> {
    host: Weak<Host>,
    /// Which account and provider the setup check verified. Each session
    /// still has to prove its own routes.
    proof: IsolationEvidence,
    /// Notes the open session for the next start of the host.
    journal: PathBuf,
    launcher: F,
    order: Option<Order>,
    open: Option<(Arc<WindowsServices>, Arc<Resources>)>,
    worker: Link,
}

impl<F, L> Stand for Windows<F>
where
    F: FnMut(u32, &Order, WorkerLink) -> Result<L, Refusal> + Send + 'static,
    L: VideoLauncher + Launcher<Handle: Send> + Send + 'static,
{
    type Launcher = L;
    type Worker = Worker;

    fn provide(&mut self, _: u64, want: &Want) -> Result<(L, Worker), Refusal> {
        if self.open.is_some() {
            return Err(Refusal::Closing);
        }
        let refused = |_| Refusal::Session;
        let order = self.order.as_ref().ok_or(Refusal::NoExecutable)?;
        let verified = self.proof.verify().map_err(|_| Refusal::Session)?;
        // Only until the stream has agreed on its own format.
        let video = AppVideo::project(&start_format(), &order.config).map_err(refused)?;
        let services = Arc::new(services::for_game(self.host.clone(), want.app, video));
        let changes = services
            .plan(GENERATION, &Action::Start)
            .map_err(|_| Refusal::Session)?;
        std::fs::create_dir_all(&self.journal).map_err(|_| Refusal::Session)?;
        let mut journal = RecoveryJournalV2::open(&self.journal).map_err(refused)?;
        // Refuses while an earlier session may still be there.
        journal.unwind(0, &*services).map_err(refused)?;
        let launcher = (self.launcher)(want.app, order, services.worker.clone())?;
        journal.prepare(GENERATION, changes).map_err(refused)?;
        let resources = Arc::new(Resources {
            services: services.clone(),
            journal: Mutex::new(journal),
        });
        self.open = Some((services, resources.clone()));
        Ok((launcher, Worker::new(resources, verified)))
    }

    fn ready(&mut self, session: &ProviderSession) -> Result<(), ProviderError> {
        let (services, _) = self.open.as_ref().ok_or(ProviderError::Unavailable)?;
        let order = self.order.as_ref().ok_or(ProviderError::Unavailable)?;
        *self.worker.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((services.worker.clone(), session.clone()));
        let preferred = wire::ClientDisplay {
            width: order.size.0,
            height: order.size.1,
            // The session's display has no rate or HDR to set.
            refresh_millihz: 0,
            hdr: false,
        };
        let resize = Action::Displays(wire::DisplaysOperation::MatchClient { preferred });
        if services.execute(session, &resize, &|| true).is_err() {
            // The picture is scaled then. Whether the session still holds is
            // decided by the proofs that follow.
            tracing::warn!("the background game's display kept its size");
        }
        Ok(())
    }

    fn look(&mut self, _: &ProviderSession, app: u32) -> Result<Seen, ProviderError> {
        let Answer::Inventory { processes, .. } = ask(&self.worker, Operation::Inventory)? else {
            return Err(ProviderError::Unavailable);
        };
        let game = processes
            .iter()
            .find(|process| process.app == u64::from(app));
        Ok(match game {
            None => Seen::Gone,
            Some(process) if process.size.is_none() => Seen::Starting,
            Some(_) => Seen::Ready,
        })
    }

    fn program(&self) -> String {
        let exe = self.order.as_ref().map_or("", |order| &order.exe);
        crate::nucleus::file_name(exe).to_owned()
    }

    fn format(
        &mut self,
        _: &ProviderSession,
        app: u32,
        negotiated: &Negotiated,
    ) -> Result<(), ProviderError> {
        let order = self.order.as_ref().ok_or(ProviderError::Unavailable)?;
        let video =
            AppVideo::project(negotiated, &order.config).map_err(|_| ProviderError::Unavailable)?;
        let video = Box::new(video);
        match ask(&self.worker, Operation::GameVideo { app, video })? {
            Answer::Done => Ok(()),
            _ => Err(ProviderError::Unavailable),
        }
    }

    fn gone(&mut self, _: u64) -> bool {
        *self.worker.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let Some((_, resources)) = &self.open else {
            return true;
        };
        if resources.recover().is_err() {
            return false;
        }
        self.open = None;
        true
    }
}

fn start_format() -> Negotiated {
    Negotiated::webrtc(1280, 720, 30, WebRtcCodec::H264, false, 8000, 2)
}

impl<F, L> Screen for SessionDesk<Windows<F>>
where
    F: FnMut(u32, &Order, WorkerLink) -> Result<L, Refusal> + Send + 'static,
    L: VideoLauncher + Launcher<Handle: Send> + Send + 'static,
{
    fn order(&mut self, order: Order) {
        self.stand().order = Some(order);
    }

    fn stream(
        &mut self,
        at: Stage,
        session: &Arc<Session>,
        pass: Pass,
    ) -> Result<Box<dyn Reel>, Refusal> {
        let packet_size = crate::video_send::tunnel_capped_packet_size(
            session.config.packet_size,
            true,
            session.launch.peer,
        );
        SessionDesk::stream(self, at, session, packet_size, pass)
    }
}

/// The game's worker reads the pad the way the game will.
struct Reader {
    routes: Routes,
    worker: Link,
}

impl Witness for Reader {
    fn watch(&mut self, at: Stage) -> Result<u64, Refusal> {
        // The worker checked its controllers before anything else, and ends
        // on the first change. Its routes hold only as long.
        self.routes
            .hold(at.play)
            .then_some(at.play)
            .ok_or(Refusal::Controllers)
    }

    fn reads(&mut self, _: Stage, state: State) -> Result<bool, Refusal> {
        let until = Instant::now() + ARRIVES;
        loop {
            let answer = ask(&self.worker, Operation::GamePad).map_err(|_| Refusal::Controllers)?;
            if matches!(answer, Answer::Pad(Some(now)) if now == state) {
                return Ok(true);
            }
            if Instant::now() >= until {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn unchanged(&mut self, watch: u64) -> bool {
        self.routes.hold(watch)
    }
}

/// Background games for this host. `None` while its gamepad driver can't
/// make a pad that one Windows session keeps to itself: every launch is
/// refused then, exactly as without the switch.
pub(in crate::workstation) fn provide(
    h: &Shared,
    proof: &IsolationEvidence,
) -> Option<Arc<dyn PrivateGames>> {
    let worker = Link::default();
    let desk = SessionDesk::new(Windows {
        host: Arc::downgrade(h),
        proof: proof.clone(),
        journal: journal(&h.directory),
        launcher: |app: u32, order: &Order, link: WorkerLink| {
            let image =
                ApprovedExecutable::pin(order.exe.as_ref()).map_err(|_| Refusal::NoExecutable)?;
            game_launcher(app, image, (&start_format(), &order.config), link)
                .map_err(|_| Refusal::Session)
        },
        order: None,
        open: None,
        worker: worker.clone(),
    });
    let reader = Reader {
        routes: desk.routes(),
        worker,
    };
    let seat = Seat::new(PrivatePads, reader);
    if let Err(refusal) = seat.available() {
        tracing::info!(%refusal, "background games stay off");
        return None;
    }
    let (port, speakers) = (seat.port(), desk.speakers());
    let plays = Plays::new(desk, speakers, seat);
    Some(Adapter::new(plays, port, Box::new(adapter::vet)))
}
