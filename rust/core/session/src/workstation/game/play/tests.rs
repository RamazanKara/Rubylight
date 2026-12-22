//! The life of a background game with a fake session, sound route and pad.
//! `every_order_of_events` walks all short sequences and checks after each
//! event that nothing was opened, shared or left behind.
use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Mutex,
};

const TABLET: &str = "tablet";
const PHONE: &str = "phone";
const GAME: u32 = 45;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Did {
    Open,
    Plug,
    Look,
    Picture,
    Sound,
    Pad,
    Start,
    Release,
    Unplug,
    Close,
}

/// The PC as the fakes see it.
struct Pc {
    did: Vec<Did>,
    session: Option<(u64, u32)>,
    pad: Option<Stage>,
    held: bool,
    game: Option<u64>,
    starts: Vec<u64>,
    /// Lease numbers. A change retires every lease issued before it.
    worker: u64,
    speakers: u64,
    controllers: u64,
    worker_up: bool,
    pc_pad: bool,
    closes: bool,
    /// Fail this step, as the platform would.
    fail: Option<(Did, Refusal)>,
    /// Do this right after a step, as another thread would.
    during: Option<(Did, Change)>,
    gate: Option<Gate>,
    allowed: bool,
    forge: Option<fn(Stage) -> Stage>,
    skip_seat: bool,
    /// This many looks at the game fail, though its session is fine.
    blind: u32,
}

type World = Rc<RefCell<Pc>>;
/// Something that happens to the PC meanwhile.
type Change = fn(&mut Pc);

impl Pc {
    fn step(&mut self, did: Did) -> Result<(), Refusal> {
        self.did.push(did);
        if let Some((at, run)) = self.during
            && at == did
        {
            self.during = None;
            run(self);
        }
        match self.fail {
            Some((at, refusal)) if at == did => Err(refusal),
            _ => Ok(()),
        }
    }

    fn lease(&self, at: Stage, id: u64) -> Lease {
        Lease::new(self.forge.map_or(at, |forge| forge(at)), id)
    }

    fn at(&self, at: Stage) -> bool {
        self.session == Some((at.play, at.session))
    }
}

struct FakeDesk(World);
struct FakeSound(World);
struct FakePads(World);

impl Desk for FakeDesk {
    fn open(
        &mut self,
        play: u64,
        _: &Want,
        _: Instant,
        seat: &mut dyn FnMut(u32) -> Result<(), Refusal>,
    ) -> Result<u32, Refusal> {
        self.0.borrow_mut().step(Did::Open)?;
        // Windows hands out the same number again.
        let session = 7;
        {
            let mut pc = self.0.borrow_mut();
            assert_eq!(pc.session, None, "one child session per PC");
            assert_eq!(pc.pad, None, "a pad outlived its session");
            pc.session = Some((play, session));
            pc.worker_up = true;
        }
        if !self.0.borrow().skip_seat {
            seat(session)?;
        }
        self.0.borrow_mut().step(Did::Look)?;
        Ok(session)
    }
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        let mut pc = self.0.borrow_mut();
        pc.step(Did::Picture)?;
        assert!(pc.at(at));
        if !pc.worker_up {
            return Err(Refusal::Picture);
        }
        Ok(pc.lease(at, pc.worker))
    }
    fn current(&mut self, lease: Lease) -> bool {
        let pc = self.0.borrow();
        pc.worker_up && lease.id() == pc.worker
    }
    fn start_game(&mut self, at: Stage, _: Instant, go: &dyn Fn() -> bool) -> Result<(), Refusal> {
        assert!(self.0.borrow().at(at));
        if !go() {
            return Err(Refusal::Cancelled);
        }
        let mut pc = self.0.borrow_mut();
        assert_eq!(pc.pad, Some(at), "no game without its own pad");
        assert!(!pc.pc_pad, "the game would read the PC's controller");
        pc.game = Some(at.play);
        pc.starts.push(at.play);
        pc.step(Did::Start)
    }
    fn game(&mut self, at: Stage) -> Game {
        let mut pc = self.0.borrow_mut();
        if pc.blind > 0 {
            pc.blind -= 1;
            return Game::Lost;
        }
        if !pc.worker_up || !pc.at(at) {
            Game::Lost
        } else if pc.game != Some(at.play) {
            Game::Exited
        } else {
            Game::Running
        }
    }
    fn close(&mut self, play: u64) -> bool {
        let mut pc = self.0.borrow_mut();
        pc.did.push(Did::Close);
        assert_eq!(pc.pad, None, "the pad must go before its session");
        if !pc.closes {
            return false;
        }
        assert!(pc.session.is_none_or(|(open, _)| open == play));
        pc.session = None;
        pc.game = None;
        true
    }
}

impl Sound for FakeSound {
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        let mut pc = self.0.borrow_mut();
        pc.step(Did::Sound)?;
        Ok(pc.lease(at, pc.speakers))
    }
    fn current(&mut self, lease: Lease) -> bool {
        lease.id() == self.0.borrow().speakers
    }
}

impl Pads for FakePads {
    fn plug(&mut self, at: Stage) -> Result<(), Refusal> {
        let mut pc = self.0.borrow_mut();
        pc.step(Did::Plug)?;
        assert_eq!(pc.pad.replace(at), None);
        Ok(())
    }
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        let mut pc = self.0.borrow_mut();
        pc.step(Did::Pad)?;
        assert_eq!(pc.pad, Some(at));
        if pc.pc_pad {
            return Err(Refusal::PcController);
        }
        Ok(pc.lease(at, pc.controllers))
    }
    fn current(&mut self, lease: Lease) -> bool {
        lease.id() == self.0.borrow().controllers
    }
    fn release(&mut self) {
        let mut pc = self.0.borrow_mut();
        pc.did.push(Did::Release);
        pc.held = false;
    }
    fn unplug(&mut self) {
        let mut pc = self.0.borrow_mut();
        pc.did.push(Did::Unplug);
        pc.held = false;
        pc.pad = None;
    }
}

struct Test {
    pc: World,
    plays: Plays<FakeDesk, FakeSound, FakePads>,
    now: Arc<Mutex<Instant>>,
}

fn want(device: &str, app: u32) -> Want {
    Want {
        device: device.into(),
        app,
    }
}

impl Test {
    fn new() -> Self {
        let pc = Rc::new(RefCell::new(Pc {
            did: vec![],
            session: None,
            pad: None,
            held: false,
            game: None,
            starts: vec![],
            worker: 1,
            speakers: 1,
            controllers: 1,
            worker_up: true,
            pc_pad: false,
            closes: true,
            fail: None,
            during: None,
            gate: None,
            allowed: true,
            forge: None,
            skip_seat: false,
            blind: 0,
        }));
        let now = Arc::new(Mutex::new(Instant::now()));
        let clock = now.clone();
        let plays = Plays::with_clock(
            FakeDesk(pc.clone()),
            FakeSound(pc.clone()),
            FakePads(pc.clone()),
            Box::new(move || *clock.lock().unwrap()),
        );
        pc.borrow_mut().gate = Some(plays.gate());
        Self { pc, plays, now }
    }

    fn pass_time(&self, time: Duration) {
        *self.now.lock().unwrap() += time;
    }

    fn launch(&mut self, device: &str, app: u32, id: &str) -> Result<(), Refusal> {
        let pc = self.pc.clone();
        self.plays
            .launch(want(device, app), id, &move || pc.borrow().allowed)
    }

    fn playing(id: &str) -> (Self, Pass) {
        let mut test = Self::new();
        test.launch(TABLET, GAME, id).unwrap();
        let (_, pass) = test.plays.attach(id).unwrap();
        assert!(pass.holds());
        test.pc.borrow_mut().held = true;
        (test, pass)
    }

    fn step(&self) -> Option<Step> {
        self.plays.status().map(|now| now.step)
    }

    fn nothing_left(&self) {
        let pc = self.pc.borrow();
        assert_eq!((pc.session, pc.pad, pc.game), (None, None, None));
        assert!(!pc.held);
        assert!(!self.plays.busy());
    }
}

#[test]
fn the_game_starts_only_after_all_three_proofs() {
    let (test, _) = Test::playing("one");
    assert_eq!(
        test.pc.borrow().did,
        [
            Did::Open,
            Did::Plug,
            Did::Look,
            Did::Picture,
            Did::Sound,
            Did::Pad,
            Did::Start
        ]
    );
}

#[test]
fn a_failure_at_any_step_undoes_everything_and_says_why() {
    for (did, refusal) in [
        (Did::Open, Refusal::Session),
        (Did::Plug, Refusal::NoPrivatePad),
        (Did::Look, Refusal::Session),
        (Did::Picture, Refusal::Picture),
        (Did::Sound, Refusal::Sound),
        (Did::Pad, Refusal::Controllers),
        (Did::Start, Refusal::NoWindow),
    ] {
        let mut test = Test::new();
        test.pc.borrow_mut().fail = Some((did, refusal));
        assert_eq!(test.launch(TABLET, GAME, "one"), Err(refusal));
        test.nothing_left();
        assert_eq!(
            test.pc.borrow().starts.len(),
            usize::from(did == Did::Start)
        );
        assert!(test.plays.attach("one").is_err());
        // The next try isn't hindered by the last one.
        test.pc.borrow_mut().fail = None;
        test.launch(TABLET, GAME, "two").unwrap();
    }
}

#[test]
fn a_loss_or_a_cancelled_start_during_any_step_never_reaches_the_game() {
    let losses: [(Change, &[Did]); 5] = [
        (|pc| pc.worker += 1, &[Did::Sound, Did::Pad]),
        (|pc| pc.speakers += 1, &[Did::Pad]),
        (
            |pc| pc.worker_up = false,
            &[Did::Look, Did::Sound, Did::Pad],
        ),
        (
            |pc| pc.gate.as_ref().unwrap().stop(),
            &[
                Did::Open,
                Did::Plug,
                Did::Look,
                Did::Picture,
                Did::Sound,
                Did::Pad,
            ],
        ),
        (
            |pc| pc.allowed = false,
            &[
                Did::Open,
                Did::Plug,
                Did::Look,
                Did::Picture,
                Did::Sound,
                Did::Pad,
            ],
        ),
    ];
    for (loss, steps) in losses {
        for &step in steps {
            let mut test = Test::new();
            test.pc.borrow_mut().during = Some((step, loss));
            assert!(test.launch(TABLET, GAME, "one").is_err(), "{step:?}");
            assert!(test.pc.borrow().starts.is_empty(), "{step:?}");
            test.nothing_left();
        }
    }
}

#[test]
fn a_loss_while_the_game_starts_closes_it_again() {
    let losses: [fn(&mut Pc); 5] = [
        |pc| pc.worker += 1,
        |pc| pc.speakers += 1,
        |pc| pc.controllers += 1,
        |pc| pc.gate.as_ref().unwrap().stop(),
        |pc| pc.allowed = false,
    ];
    for loss in losses {
        let mut test = Test::new();
        test.pc.borrow_mut().during = Some((Did::Start, loss));
        assert!(test.launch(TABLET, GAME, "one").is_err());
        test.nothing_left();
    }
}

#[test]
fn evidence_of_another_start_or_session_counts_as_none() {
    let forgeries: [fn(Stage) -> Stage; 3] = [
        |at| Stage {
            play: at.play + 1,
            ..at
        },
        |at| Stage { session: 1, ..at },
        |at| Stage { session: 0, ..at },
    ];
    for forge in forgeries {
        let mut test = Test::new();
        test.pc.borrow_mut().forge = Some(forge);
        assert_eq!(test.launch(TABLET, GAME, "one"), Err(Refusal::Picture));
        assert!(test.pc.borrow().starts.is_empty());
        test.nothing_left();
    }
    let changes: [fn(&mut Pc); 4] = [
        |pc| pc.worker = 0,
        |pc| pc.speakers = 0,
        |pc| pc.controllers = 0,
        |pc| pc.skip_seat = true,
    ];
    for change in changes {
        let mut test = Test::new();
        change(&mut test.pc.borrow_mut());
        assert!(test.launch(TABLET, GAME, "one").is_err());
        assert!(test.pc.borrow().starts.is_empty());
        test.nothing_left();
    }
}

#[test]
fn a_slow_start_is_given_up_before_the_game_runs() {
    let mut test = Test::new();
    let now = test.now.clone();
    // The session takes longer than the client waits.
    let late = Cell::new(false);
    let pc = test.pc.clone();
    assert_eq!(
        test.plays.launch(want(TABLET, GAME), "one", &move || {
            if pc.borrow().did.last() == Some(&Did::Pad) && !late.replace(true) {
                *now.lock().unwrap() += START;
            }
            true
        }),
        Err(Refusal::TooSlow)
    );
    assert!(test.pc.borrow().starts.is_empty());
    test.nothing_left();
}

#[test]
fn a_device_returns_to_its_running_game_with_new_proofs() {
    let (mut test, old) = Test::playing("one");
    assert_eq!(test.plays.detach("one"), End::Left);
    assert!(!old.holds());
    assert_eq!(test.step(), Some(Step::Paused));
    assert!(!test.pc.borrow().held, "held buttons are let go");
    assert_eq!(test.pc.borrow().pad.map(|at| at.play), Some(1));
    test.pc.borrow_mut().did.clear();
    test.pass_time(PAUSE - Duration::from_secs(1));
    test.launch(TABLET, GAME, "two").unwrap();
    for proof in [Did::Picture, Did::Sound, Did::Pad] {
        assert!(test.pc.borrow().did.contains(&proof));
    }
    assert!(test.plays.attach("one").is_err(), "an old launch is over");
    let (at, pass) = test.plays.attach("two").unwrap();
    assert!(at.play == 1 && pass.holds() && !old.holds());
    assert!(test.plays.attach("two").is_err(), "one stream per launch");
    assert_eq!(test.pc.borrow().starts, [1], "never a second copy");
    // The first stream's thread ends late and must not end the new one.
    test.plays.detach("one");
    assert!(pass.holds());
}

#[test]
fn a_new_launch_from_the_same_device_replaces_its_stream() {
    let (mut test, old) = Test::playing("one");
    test.launch(TABLET, GAME, "two").unwrap();
    assert!(!old.holds() && !test.pc.borrow().held);
    let (_, new) = test.plays.attach("two").unwrap();
    assert_eq!(test.plays.detach("one"), End::Left);
    assert!(new.holds());
}

#[test]
fn nobody_else_gets_the_game_or_its_place() {
    let (mut test, pass) = Test::playing("one");
    assert_eq!(
        test.launch(PHONE, GAME, "two"),
        Err(Refusal::OtherPlayer),
        "not even for the same game"
    );
    assert_eq!(test.launch(TABLET, 46, "two"), Err(Refusal::OtherGame));
    assert!(!test.plays.quit(PHONE));
    assert!(pass.holds());
    test.plays.detach("one");
    assert_eq!(test.launch(PHONE, GAME, "two"), Err(Refusal::OtherPlayer));
    assert!(test.plays.quit(TABLET));
    test.nothing_left();
    test.launch(PHONE, GAME, "two").unwrap();
}

#[test]
fn a_controller_at_the_pc_pauses_the_game_until_it_is_gone() {
    let (mut test, pass) = Test::playing("one");
    {
        let mut pc = test.pc.borrow_mut();
        pc.controllers += 1;
        pc.pc_pad = true;
    }
    test.plays.tick();
    assert!(!pass.holds() && !test.pc.borrow().held);
    assert_eq!(test.plays.detach("one"), End::ControllersChanged);
    assert_eq!(test.step(), Some(Step::Paused));
    test.pass_time(Duration::from_secs(300));
    assert_eq!(test.launch(TABLET, GAME, "two"), Err(Refusal::PcController));
    assert_eq!(test.step(), Some(Step::Paused));
    test.pc.borrow_mut().pc_pad = false;
    test.launch(TABLET, GAME, "three").unwrap();
    test.plays.attach("three").unwrap();
    assert_eq!(test.pc.borrow().starts, [1]);
}

#[test]
fn failed_returns_do_not_keep_a_game_open_forever() {
    let (mut test, _) = Test::playing("one");
    test.plays.detach("one");
    test.pc.borrow_mut().pc_pad = true;
    for _ in 0..3 {
        test.pass_time(PAUSE / 3);
        let _ = test.launch(TABLET, GAME, "again");
        if !test.plays.busy() {
            break;
        }
    }
    test.plays.tick();
    test.nothing_left();
}

#[test]
fn lost_sound_or_worker_closes_the_game_whether_or_not_somebody_plays() {
    let losses: [(Change, End); 3] = [
        (|pc| pc.speakers += 1, End::SoundLost),
        (|pc| pc.worker_up = false, End::SessionLost),
        (|pc| pc.game = None, End::GameClosed),
    ];
    for (loss, end) in losses {
        let (mut test, pass) = Test::playing("one");
        loss(&mut test.pc.borrow_mut());
        assert_eq!(test.plays.detach("one"), end);
        assert!(!pass.holds());
        test.nothing_left();

        let (mut test, _) = Test::playing("one");
        test.plays.detach("one");
        loss(&mut test.pc.borrow_mut());
        test.plays.tick();
        // Nobody watches: a lost worker gets one second look.
        test.plays.tick();
        test.nothing_left();
    }
}

#[test]
fn one_failed_look_does_not_close_the_game() {
    let (mut test, pass) = Test::playing("one");
    for _ in 0..3 {
        test.pc.borrow_mut().blind = 1;
        test.plays.tick();
        assert_eq!(test.step(), Some(Step::Playing));
        test.plays.tick();
        assert!(pass.holds() && test.pc.borrow().game == Some(1));
    }
    test.pc.borrow_mut().blind = 2;
    test.plays.tick();
    test.plays.tick();
    assert_eq!(test.plays.detach("one"), End::SessionLost);
    test.nothing_left();
}

#[test]
fn a_stop_before_the_start_counts_as_one_during_it() {
    let mut test = Test::new();
    let since = test.plays.gate().since();
    // The device's old stream ends, which stops nothing.
    test.plays.gate().shut();
    assert!(since.holds());
    test.plays.gate().stop();
    let held = since.clone();
    let start = test
        .plays
        .launch(want(TABLET, GAME), "one", &move || held.holds());
    assert_eq!(start, Err(Refusal::NotAllowed));
    assert!(!since.holds() && test.plays.gate().since().holds());
    assert!(test.pc.borrow().starts.is_empty());
    test.nothing_left();
}

#[test]
fn an_emergency_stop_ends_delivery_at_once_and_keeps_the_game() {
    let (mut test, pass) = Test::playing("one");
    test.plays.gate().stop();
    assert!(!pass.holds(), "without waiting for the state machine");
    assert_eq!(test.plays.detach("one"), End::Interrupted);
    assert_eq!(test.step(), Some(Step::Paused));
    assert_eq!(test.pc.borrow().game, Some(1));
}

#[test]
fn a_launch_nobody_connects_to_pauses_and_then_closes() {
    let mut test = Test::new();
    test.launch(TABLET, GAME, "one").unwrap();
    test.pass_time(CONNECT);
    assert!(test.plays.attach("one").is_err());
    assert_eq!(test.step(), Some(Step::Paused));
    test.pass_time(PAUSE);
    test.plays.tick();
    test.nothing_left();
}

#[test]
fn an_unconfirmed_end_blocks_every_start_until_it_is_confirmed() {
    let (mut test, _) = Test::playing("one");
    test.pc.borrow_mut().closes = false;
    test.plays.stop(End::Quit);
    assert_eq!(test.step(), Some(Step::Closing));
    assert_eq!(test.pc.borrow().pad, None);
    let stuck = |test: &Test| test.plays.status().is_some_and(|now| now.stuck);
    assert!(!stuck(&test), "a sign-out takes its time");
    test.pass_time(STUCK);
    test.plays.tick();
    assert!(stuck(&test), "nobody learns that it needs help");
    for device in [TABLET, PHONE] {
        assert_eq!(test.launch(device, GAME, "two"), Err(Refusal::Closing));
    }
    test.pc.borrow_mut().closes = true;
    test.launch(PHONE, GAME, "three").unwrap();
    assert_eq!(test.pc.borrow().starts, [1, 2]);
}

/// Everything that can happen, in every order, four deep.
#[test]
fn every_order_of_events_keeps_the_game_private() {
    type Event = (&'static str, fn(&mut Test, usize));
    fn launch(test: &mut Test, device: &str, app: u32, n: usize) {
        let _ = test.launch(device, app, &format!("{device}{n}"));
    }
    const EVENTS: &[Event] = &[
        ("tablet launches", |t, n| launch(t, TABLET, GAME, n)),
        ("tablet launches another", |t, n| launch(t, TABLET, 46, n)),
        ("phone launches", |t, n| launch(t, PHONE, GAME, n)),
        ("last launch connects", |t, n| {
            for device in [TABLET, PHONE] {
                for n in 0..n {
                    if t.plays.attach(&format!("{device}{n}")).is_ok() {
                        t.pc.borrow_mut().held = true;
                    }
                }
            }
        }),
        ("streams end", |t, n| {
            t.plays.detach("first");
            for device in [TABLET, PHONE] {
                for n in 0..n {
                    t.plays.detach(&format!("{device}{n}"));
                }
            }
        }),
        ("tablet quits", |t, _| {
            t.plays.quit(TABLET);
        }),
        ("controller comes", |t, _| {
            let mut pc = t.pc.borrow_mut();
            pc.controllers += 1;
            pc.pc_pad = true;
        }),
        ("controller goes", |t, _| {
            let mut pc = t.pc.borrow_mut();
            pc.controllers += 1;
            pc.pc_pad = false;
        }),
        ("sound changes", |t, _| t.pc.borrow_mut().speakers += 1),
        ("worker dies", |t, _| t.pc.borrow_mut().worker_up = false),
        ("game exits", |t, _| t.pc.borrow_mut().game = None),
        ("emergency stop", |t, _| t.plays.gate().stop()),
        ("time passes", |t, _| t.pass_time(PAUSE)),
        ("sign-out hangs", |t, _| t.pc.borrow_mut().closes = false),
        ("sign-out works", |t, _| t.pc.borrow_mut().closes = true),
        ("permission goes", |t, _| t.pc.borrow_mut().allowed = false),
    ];
    const DEPTH: u32 = 4;
    for mut code in 0..EVENTS.len().pow(DEPTH) {
        let mut test = Test::new();
        // Start in the middle, so four events reach far enough.
        test.launch(TABLET, GAME, "first").unwrap();
        test.plays.attach("first").unwrap();
        test.pc.borrow_mut().held = true;
        let mut story = vec![];
        for n in 0..DEPTH as usize {
            let (name, event) = EVENTS[code % EVENTS.len()];
            code /= EVENTS.len();
            story.push(name);
            event(&mut test, n);
            test.plays.tick();
            let pc = test.pc.borrow();
            let open = match &test.plays.state {
                State::Open(play) => Some(play),
                _ => None,
            };
            // Whoever may deliver has current proofs for the open session.
            if let Some(play) = open
                && play.pass.holds()
                && let Some(proof) = play.proof
            {
                assert!(
                    pc.worker_up
                        && pc.at(play.at)
                        && pc.pad == Some(play.at)
                        && !pc.pc_pad
                        && proof.picture.id() == pc.worker
                        && proof.sound.id() == pc.speakers
                        && proof.pad.id() == pc.controllers,
                    "{story:?}"
                );
            } else {
                assert!(!pc.held, "input without a stream: {story:?}");
            }
            // A running game has its session, pad and sound to itself.
            if pc.game.is_some() && open.is_none() {
                assert!(!pc.closes, "a game nobody owns: {story:?}");
            }
            if let Some(play) = open {
                assert_eq!(play.sound.id(), pc.speakers, "{story:?}");
                assert_eq!(pc.game, Some(play.at.play), "{story:?}");
            }
            if !test.plays.busy() {
                assert_eq!(
                    (pc.session, pc.pad, pc.game),
                    (None, None, None),
                    "{story:?}"
                );
            }
            let mut starts = pc.starts.clone();
            starts.dedup();
            assert_eq!(starts, pc.starts, "two copies of one start: {story:?}");
        }
    }
}
