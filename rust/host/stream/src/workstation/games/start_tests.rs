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
use butterpollo_win_io::workstation::controllers::WorkerDevices;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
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

type Up = (Rc<WorkerDevices>, Rc<Route>);

/// The game's worker, as `supervisor::helper` puts it together: one look at the controllers,
/// shared by its own checks and the sound's.
#[derive(Clone, Default)]
struct Worker {
    seen: Seen,
    up: Rc<RefCell<Option<Up>>>,
    speakers: Rc<Cell<bool>>,
    started: Rc<Cell<bool>>,
}

impl Worker {
    fn start(&self) -> anyhow::Result<()> {
        let seen = self.seen.clone();
        let devices = WorkerDevices::with_pads(SESSION, move || seen.pc().controllers.clone())
            .map_err(|exposure| anyhow::anyhow!("controllers: {exposure:?}"))?;
        let devices = Rc::new(devices);
        let speakers = self.speakers.clone();
        let route = Route::over(
            APP,
            devices.clone(),
            Box::new(|| Ok(())),
            Box::new(move || speakers.get()),
        )?;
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
        self.start().map_err(|_| Refusal::Session)?;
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
    worker.speakers.set(true);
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
    assert_eq!(launch(&mut plays), Err(Refusal::Session));
    assert!(!worker.started.get() && !plays.busy());

    let (worker, mut plays) = pc(&[]);
    worker.speakers.set(false);
    assert_eq!(launch(&mut plays), Err(Refusal::Session));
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
