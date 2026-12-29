//! A background game's whole start, from the private pad to the first sound of its stream. The
//! state machine, the pad's proof and every check that the game's worker makes are the real ones.
//! Only Windows, the game and the virtual speakers are stand-ins.
use crate::workstation::game_audio::{Playback, Route};
use butterpollo_session::workstation::game::{
    controllers::Owner,
    pad::{Maker, PrivatePad, Rumble, Seat, State, Witness},
    play::{Desk, Game, Lease, Plays, Sound, Stage, Want},
    refusal::Refusal,
};
use butterpollo_session::workstation::{readback::Readback, supervisor::RefusalReason};
use butterpollo_win_io::workstation::controllers::WorkerDevices;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const SESSION: u32 = 7;
const APP: u32 = 3;

/// What the game's Windows session sees.
#[derive(Default)]
struct Pc {
    controllers: Vec<Owner>,
    pad: State,
}

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Pc>>);

impl Seen {
    fn pc(&self) -> MutexGuard<'_, Pc> {
        self.0.lock().unwrap()
    }
}

struct Plugged(Seen);

impl PrivatePad for Plugged {
    fn set(&mut self, state: State) -> bool {
        self.0.pc().pad = state;
        true
    }
    fn rumble(&mut self) -> Option<Rumble> {
        None
    }
}

impl Drop for Plugged {
    fn drop(&mut self) {
        let mut pc = self.0.pc();
        pc.controllers
            .retain(|owner| *owner != Owner::Session(SESSION));
    }
}

impl Maker for Seen {
    fn plug(&mut self, session: u32) -> Result<Box<dyn PrivatePad>, Refusal> {
        self.pc().controllers.push(Owner::Session(session));
        Ok(Box::new(Plugged(self.clone())))
    }
}

impl Witness for Seen {
    fn watch(&mut self, at: Stage) -> Result<u64, Refusal> {
        Ok(at.play)
    }
    fn reads(&mut self, _: Stage, state: State) -> Result<bool, Refusal> {
        Ok(self.pc().pad == state)
    }
    fn unchanged(&mut self, _: u64) -> bool {
        true
    }
}

/// What Windows says about the session's speakers, and how often it was asked in full.
#[derive(Default)]
struct Windows {
    readback: Readback,
    reads: Cell<u32>,
    reported: Cell<bool>,
    gone: Cell<bool>,
}

impl Windows {
    fn check(&self) -> anyhow::Result<()> {
        let unchanged = || {
            anyhow::ensure!(!self.reported.get(), "a change was reported");
            Ok(())
        };
        self.readback.check(unchanged, || {
            self.reads.set(self.reads.get() + 1);
            anyhow::ensure!(!self.gone.get(), "other speakers");
            Ok(())
        })
    }
}

type Up = (Rc<WorkerDevices>, Rc<Route>);

/// The game's worker, as `supervisor::helper` puts it together: one look at the controllers and
/// one at the speakers, shared by its own checks and the sound's.
#[derive(Clone, Default)]
struct Worker {
    seen: Seen,
    up: Rc<RefCell<Option<Up>>>,
    windows: Rc<Windows>,
    started: Rc<Cell<bool>>,
    /// The game has Rubylight's own XInput library beside it.
    library: Rc<Cell<bool>>,
}

impl Worker {
    fn start(&self) -> Result<(), RefusalReason> {
        let seen = self.seen.clone();
        let pads = move || seen.pc().controllers.clone();
        let devices = if self.library.get() {
            WorkerDevices::with_library_pads(SESSION, pads)
        } else {
            WorkerDevices::with_pads(SESSION, pads)
        }
        .map_err(|exposure| exposure.reason())?;
        let devices = Rc::new(devices);
        let windows = self.windows.clone();
        let route = Route::new(APP, devices.clone(), Box::new(move || windows.check()))
            .map_err(|_| RefusalReason::ChildAudio)?;
        *self.up.borrow_mut() = Some((devices, Rc::new(route)));
        Ok(())
    }

    fn route(&self) -> Rc<Route> {
        self.up.borrow().as_ref().unwrap().1.clone()
    }

    fn holds(&self) -> bool {
        let up = self.up.borrow();
        up.as_ref()
            .is_some_and(|(devices, _)| devices.recheck().is_ok())
    }
}

impl Desk for Worker {
    fn open(
        &mut self,
        _: u64,
        _: &Want,
        _: Instant,
        seat: &mut dyn FnMut(u32) -> Result<(), Refusal>,
    ) -> Result<u32, Refusal> {
        seat(SESSION)?;
        self.start()
            .map_err(|reason| Refusal::opening(&reason.into_error()))?;
        Ok(SESSION)
    }
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        self.holds()
            .then(|| Lease::new(at, 1))
            .ok_or(Refusal::Picture)
    }
    fn current(&mut self, _: Lease) -> bool {
        self.holds()
    }
    fn start_game(&mut self, _: Stage, _: Instant, go: &dyn Fn() -> bool) -> Result<(), Refusal> {
        self.route()
            .check_devices(APP.into())
            .map_err(|_| Refusal::Start)?;
        self.started.set(go());
        Ok(())
    }
    fn game(&mut self, _: Stage) -> Game {
        Game::Running
    }
    fn close(&mut self, _: u64) -> bool {
        *self.up.borrow_mut() = None;
        self.started.set(false);
        true
    }
}

impl Sound for Worker {
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        self.route()
            .check(APP.into())
            .map(|()| Lease::new(at, 1))
            .map_err(|_| Refusal::Sound)
    }
    fn current(&mut self, _: Lease) -> bool {
        self.route().check(APP.into()).is_ok()
    }
}

fn pc(controllers: &[Owner]) -> (Worker, Plays<Worker, Worker, Seat<Seen, Seen>>) {
    let worker = Worker::default();
    worker.seen.pc().controllers = controllers.to_vec();
    let seat = Seat::new(worker.seen.clone(), worker.seen.clone());
    let plays = Plays::new(worker.clone(), worker.clone(), seat);
    (worker, plays)
}

fn launch(plays: &mut Plays<Worker, Worker, Seat<Seen, Seen>>) -> Result<(), Refusal> {
    let want = Want {
        device: "tablet".into(),
        app: APP,
    };
    plays.launch(want, "one", &|| true)
}

#[test]
fn a_game_starts_and_sounds_with_its_own_pad_in_the_session() {
    // The pad of another session is there too, and refuses this one.
    for others in [&[][..], &[Owner::Hidden]] {
        let (worker, mut plays) = pc(others);
        launch(&mut plays).unwrap();
        assert!(worker.started.get());
        plays.attach("one").unwrap();
        let sound = Playback::new(worker.route()).unwrap();
        sound.recheck().unwrap();
        plays.tick();
        assert!(plays.quit("tablet") && !plays.busy());
        assert_eq!(worker.seen.pc().controllers, others);
        assert!(worker.up.borrow().is_none());
    }
}

#[test]
fn a_controller_at_the_pc_or_lost_speakers_keep_the_game_closed() {
    let (worker, mut plays) = pc(&[Owner::Foreign]);
    assert_eq!(launch(&mut plays), Err(Refusal::PcController));
    assert!(!worker.started.get() && !plays.busy());

    let (worker, mut plays) = pc(&[]);
    worker.windows.gone.set(true);
    assert_eq!(launch(&mut plays), Err(Refusal::Sound));
    assert!(!worker.started.get() && !plays.busy());
}

#[test]
fn a_controller_that_arrives_later_silences_the_game() {
    let (worker, mut plays) = pc(&[]);
    launch(&mut plays).unwrap();
    plays.attach("one").unwrap();
    worker.seen.pc().controllers.push(Owner::Foreign);
    assert!(Playback::new(worker.route()).is_err());
    plays.tick();
    assert!(!worker.started.get() && !plays.busy());
}

#[test]
fn a_game_with_the_library_starts_and_stays_beside_a_controller_at_the_pc() {
    let (worker, mut plays) = pc(&[Owner::Foreign]);
    worker.library.set(true);
    launch(&mut plays).unwrap();
    plays.attach("one").unwrap();
    // Somebody plugs in a second one, and a stream at the PC brings a pad of its own.
    worker.seen.pc().controllers.push(Owner::Foreign);
    worker.seen.pc().controllers.push(Owner::Hidden);
    assert!(worker.holds());
    plays.tick();
    assert!(worker.started.get() && plays.busy());
    // The game's own pad still has to stay.
    let own = Owner::Session(SESSION);
    worker.seen.pc().controllers.retain(|owner| *owner != own);
    assert!(!worker.holds());
}

/// A picture and its sound make a dozen checks. Asking Windows in full each time took longer than
/// the picture has.
#[test]
fn many_checks_ask_windows_once_in_100_ms_and_lost_speakers_end_the_sound_for_good() {
    let started = || {
        let (worker, mut plays) = pc(&[]);
        launch(&mut plays).unwrap();
        plays.attach("one").unwrap();
        let sound = Playback::new(worker.route()).unwrap();
        (worker, plays, sound)
    };
    let (worker, _plays, sound) = started();
    let (began, before, mut checks) = (Instant::now(), worker.windows.reads.get(), 0);
    // On a full PC the 450 ms alone hold too few checks to tell anything.
    while began.elapsed() < Duration::from_millis(450) || checks <= 20 {
        sound.recheck().unwrap();
        checks += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    let reads = u128::from(worker.windows.reads.get() - before);
    let due = began.elapsed().as_millis() / 100 + 1;
    assert!((2..=due).contains(&reads), "{checks} {reads}");

    // A change Windows reports counts at once.
    worker.windows.reported.set(true);
    assert!(sound.recheck().is_err());
    worker.windows.reported.set(false);
    assert!(sound.recheck().is_err(), "a lost route came back");

    // One that Windows doesn't report counts at the next full look.
    let (worker, _plays, sound) = started();
    worker.windows.gone.set(true);
    let gone = Instant::now();
    while sound.recheck().is_ok() {
        assert!(gone.elapsed() < Duration::from_secs(5), "never noticed");
        std::thread::sleep(Duration::from_millis(1));
    }
    worker.windows.gone.set(false);
    assert!(sound.recheck().is_err(), "a lost route came back");
}
