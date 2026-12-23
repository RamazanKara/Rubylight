//! The full check runs beside the pictures, and still stops them all.
use super::*;
use crate::workstation::{
    presentation::{
        Surface,
        bridge::AccessUnit,
        feed::{Feed, Output, StreamFormat, WindowSource, input, video},
    },
    test_provider::SharedProvider,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, ThreadId},
};

/// About what one full check costs on a real PC.
const COST: Duration = Duration::from_millis(40);
const PICTURE: Duration = Duration::from_millis(16);

/// Who checked, and whether the next check hangs or fails.
#[derive(Default)]
struct Seen {
    checks: Mutex<Vec<ThreadId>>,
    fails: AtomicBool,
    hangs: AtomicBool,
    stuck: AtomicBool,
    /// How many hanging checks may go on although `hangs` stays.
    passes: AtomicUsize,
    dies: AtomicBool,
}

impl Seen {
    fn count(&self) -> usize {
        self.checks.lock().unwrap().len()
    }
    /// How often the pictures' own thread had to stop for a check.
    fn mine(&self) -> usize {
        let me = thread::current().id();
        let checks = self.checks.lock().unwrap();
        checks.iter().filter(|who| **who == me).count()
    }
}

struct Slow {
    inner: SharedProvider,
    seen: Arc<Seen>,
}

impl WorkstationProvider for Slow {
    fn initialize(&mut self, request: &ProviderStart) -> Result<ProviderSession, ProviderError> {
        self.inner.initialize(request)
    }
    fn observe(&mut self, session: &ProviderSession) -> Result<IsolationEvidence, ProviderError> {
        self.seen
            .checks
            .lock()
            .unwrap()
            .push(thread::current().id());
        thread::sleep(COST);
        assert!(!self.seen.dies.load(Ordering::SeqCst), "the check crashes");
        let passes = &self.seen.passes;
        let pass = || {
            let one = passes.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
            one.is_ok()
        };
        while self.seen.hangs.load(Ordering::SeqCst) && !pass() {
            self.seen.stuck.store(true, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(1));
        }
        if self.seen.fails.load(Ordering::SeqCst) {
            return Err(ProviderError::Unavailable);
        }
        self.inner.observe(session)
    }
    fn first_frame(
        &mut self,
        session: &ProviderSession,
        presentation: PresentationId,
    ) -> Result<ProviderFrame, ProviderError> {
        self.inner.first_frame(session, presentation)
    }
    fn apply_effects(&mut self, generation: u64, effects: Effects) -> Result<(), ProviderError> {
        self.inner.apply_effects(generation, effects)
    }
    fn shutdown(&mut self, generation: u64) -> Result<(), ProviderError> {
        self.inner.shutdown(generation)
    }
}

struct Pc {
    host: Coordinator<Slow>,
    owner: Attachment,
    provider: Arc<Mutex<FakeProvider>>,
    seen: Arc<Seen>,
}

fn watched() -> Pc {
    let provider = Arc::new(Mutex::new(FakeProvider::new()));
    let seen = Arc::new(Seen::default());
    let mut host = Coordinator::new(Slow {
        inner: SharedProvider(provider.clone()),
        seen: seen.clone(),
    });
    let owner = host
        .start(start_request(LockPolicy::Continue))
        .unwrap()
        .attachment;
    host.watch_isolation().unwrap();
    host.recent_isolation().unwrap();
    seen.checks.lock().unwrap().clear();
    Pc {
        host,
        owner,
        provider,
        seen,
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(5), "{what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A window that has a new picture at every look.
struct Moving(Arc<AtomicUsize>);

impl WindowSource for Moving {
    type Image = ();
    type Encoded = ();
    fn recheck(&mut self) -> Result<(), ProviderError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn acquire(&mut self) -> Result<Option<(Instant, ())>, ProviderError> {
        Ok(Some((Instant::now(), ())))
    }
    fn encode(&mut self, _: (), _: bool, _: u32) -> Result<Output<()>, ProviderError> {
        Ok(Output::Whole {
            data: (),
            independent: true,
        })
    }
    fn poll(&mut self) -> Result<Output<()>, ProviderError> {
        Ok(Output::Pending)
    }
}

#[test]
fn a_moving_window_never_waits_for_a_full_check_and_its_own_check_stays() {
    let mut pc = watched();
    let surface = Surface::open(&mut pc.host, &pc.owner, pc.owner.presentation).unwrap();
    let window = Arc::new(AtomicUsize::new(0));
    let mut feed = Feed::new(surface, Moving(window.clone()));
    let mut receiver = feed.subscribe(&mut pc.host, &pc.owner).unwrap();
    pc.seen.checks.lock().unwrap().clear();
    window.store(0, Ordering::SeqCst);

    let started = Instant::now();
    let mut sent = 0;
    for _ in 0..60 {
        if feed.advance(&mut pc.host, 6000).unwrap() {
            assert!(
                feed.deliver(&mut pc.host, &mut receiver, |_, _, ()| true)
                    .unwrap()
            );
            sent += 1;
        }
        thread::sleep(PICTURE);
    }
    let ran = started.elapsed();
    assert!(sent >= 55, "{sent}");
    assert!(window.load(Ordering::SeqCst) >= sent, "one per picture");
    // Three for every picture before: 180 checks of 40 ms.
    let limit = ran.as_millis() as usize / 100 + 2;
    let checks = pc.seen.count();
    assert!((2..=limit).contains(&checks), "{checks} in {ran:?}");
    assert_eq!(pc.seen.mine(), 0, "a picture stood still for a check");
}

/// A program that shows pictures and takes keys.
struct Program(StreamFormat);

impl WindowSource for Program {
    type Image = ();
    type Encoded = AccessUnit;
    fn stream_format(&self) -> Result<StreamFormat, ProviderError> {
        Ok(self.0)
    }
    fn recheck(&mut self) -> Result<(), ProviderError> {
        Ok(())
    }
    fn open_input(&mut self) -> Result<Option<Box<dyn input::Endpoint>>, ProviderError> {
        Ok(Some(Box::new(Keys)))
    }
    fn acquire(&mut self) -> Result<Option<(Instant, ())>, ProviderError> {
        Ok(Some((Instant::now(), ())))
    }
    fn encode(&mut self, _: (), _: bool, _: u32) -> Result<Output<AccessUnit>, ProviderError> {
        Ok(Output::Whole {
            data: AccessUnit {
                bytes: vec![1; 2000],
                idr: true,
            },
            independent: true,
        })
    }
    fn poll(&mut self) -> Result<Output<AccessUnit>, ProviderError> {
        Ok(Output::Pending)
    }
}

struct Keys;

impl input::Endpoint for Keys {
    fn recheck_input(&mut self) -> Result<bool, ProviderError> {
        Ok(true)
    }
    fn deliver(&mut self, _: input::Event) -> Result<bool, ProviderError> {
        Ok(true)
    }
}

#[test]
fn an_answer_takes_one_full_check_however_many_windows_it_has() {
    let mut pc = watched();
    let negotiated = butterpollo_media_policy::rtsp::Negotiated {
        whole_frames: true,
        ..Default::default()
    };
    let window = video::WindowFormat::from_negotiated(&negotiated, (0, 0), (1280, 720), 96);
    let format = StreamFormat::new(60_000, 6000, false)
        .and_then(|format| format.with_window(window?))
        .unwrap();
    let mut programs = [(); 3].map(|()| {
        let surface = Surface::open(&mut pc.host, &pc.owner, pc.owner.presentation).unwrap();
        Feed::paced(surface, Program(format), format)
    });
    assert_eq!(pc.seen.mine(), 0, "the last one from beside will do");

    let ask = |pc: &mut Pc, programs: &mut [Feed<Program>], revision| {
        let request = video::Request {
            challenge: [revision as u8; 16],
            selection: 1,
            presentation: 2,
            revision,
            viewer: false,
        };
        let before = pc.seen.mine();
        let mut programs: Vec<_> = programs.iter_mut().collect();
        let answer = video::subscribe(&mut pc.host, &pc.owner, request, &mut programs);
        assert_eq!(pc.seen.mine(), before + 1, "one for all of them");
        answer.unwrap().0
    };
    let mut senders = ask(&mut pc, &mut programs, 1);

    // The keyboard is in one of them. It is let go, and only then comes the check.
    let (first, sender) = (&mut programs[0], &mut senders[0]);
    until("a picture", || first.advance(&mut pc.host, 6000).unwrap());
    let sent = first.deliver_video_unlocked(&mut pc.host, sender, 1, |_, _, _| true);
    assert_eq!(sent, Ok(true));
    let (window, incarnation) = sender.window_key();
    let request = input::Request {
        window,
        incarnation,
        challenge: [3; 16],
        first_picture: 1,
    };
    sender.bind_input(&mut pc.host, first, request).unwrap();
    assert!(pc.host.window_input.is_some());
    ask(&mut pc, &mut programs, 2);
    assert!(pc.host.window_input.is_none());
}

#[test]
fn a_failed_check_stops_everything_before_anybody_asks() {
    let mut pc = watched();
    let lately = pc.host.lately_isolated();
    let taken_back = pc.host.taken_back();
    assert!(lately() && !taken_back());
    pc.seen.fails.store(true, Ordering::SeqCst);
    // Not because the last good one gets too old: that alone never takes it back.
    until("the watch finds it", taken_back);
    assert!(!lately());
    assert_eq!(
        pc.host.recent_isolation(),
        Err(CoordinatorError::Provider(ProviderError::Unavailable))
    );
    assert_eq!(pc.host.phase(), CoordinatorPhase::Blocked);
    assert!(
        pc.provider
            .lock()
            .unwrap()
            .applied
            .last()
            .unwrap()
            .1
            .stop_media
    );
    // It doesn't come back by itself, not even when the PC looks right again.
    pc.seen.fails.store(false, Ordering::SeqCst);
    assert!(pc.host.recent_isolation().is_err() && !lately());
}

#[test]
fn a_check_that_crashes_stops_everything_like_a_failed_one() {
    let mut pc = watched();
    let taken_back = pc.host.taken_back();
    pc.seen.dies.store(true, Ordering::SeqCst);
    until("its end is noticed", taken_back);
    pc.seen.dies.store(false, Ordering::SeqCst);
    assert!(pc.host.recent_isolation().is_err());
    assert_eq!(pc.host.phase(), CoordinatorPhase::Blocked);
}

#[test]
fn a_changed_boundary_stops_everything_too() {
    let mut pc = watched();
    pc.provider.lock().unwrap().audio_lease += 1;
    let mut result = Ok(());
    until("the changed speakers are noticed", || {
        result = pc.host.recent_isolation();
        result.is_err()
    });
    assert!(matches!(result, Err(CoordinatorError::Isolation(_))));
    assert_eq!(pc.host.phase(), CoordinatorPhase::Blocked);
    assert!(!pc.host.lately_isolated()());
}

#[test]
fn a_check_that_hangs_makes_the_last_good_one_too_old() {
    let mut pc = watched();
    let lately = pc.host.lately_isolated();
    pc.seen.hangs.store(true, Ordering::SeqCst);
    until("a check hangs", || pc.seen.stuck.load(Ordering::SeqCst));
    thread::sleep(Duration::from_millis(260));
    assert!(!lately(), "older than 250 ms");
    pc.seen.hangs.store(false, Ordering::SeqCst);
    pc.host.recent_isolation().unwrap();
    assert!(lately());
}

#[test]
fn a_slow_check_is_no_good_for_those_after_it() {
    let mut pc = watched();
    let lately = pc.host.lately_isolated();
    let stuck = |seen: &Seen| until("a check hangs", || seen.stuck.load(Ordering::SeqCst));
    pc.seen.hangs.store(true, Ordering::SeqCst);
    stuck(&pc.seen);
    thread::sleep(Duration::from_millis(260));
    // This one says yes in the end. The next one hangs, so its answer is the last there is.
    pc.seen.stuck.store(false, Ordering::SeqCst);
    pc.seen.passes.store(1, Ordering::SeqCst);
    stuck(&pc.seen);
    let mine = pc.seen.mine();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(PICTURE);
            pc.seen.hangs.store(false, Ordering::SeqCst);
        });
        pc.host.recent_isolation().unwrap();
    });
    assert_eq!(pc.seen.mine(), mine + 1, "what it read is too old by now");
    assert!(lately());
}

#[test]
fn a_slow_check_of_its_own_is_good_for_one_caller() {
    let mut pc = watched();
    // Without the thread every check is this caller's.
    pc.host.watch = None;
    until("the watch is gone", || {
        let checks = pc.seen.count();
        thread::sleep(Duration::from_millis(150));
        pc.seen.count() == checks
    });
    let lately = pc.host.lately_isolated();
    let slow = |pc: &mut Pc, change: bool| {
        pc.seen.hangs.store(true, Ordering::SeqCst);
        let gate = pc.host.playback_gate.clone();
        let seen = pc.seen.clone();
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(300));
                if change {
                    gate.invalidate();
                }
                seen.hangs.store(false, Ordering::SeqCst);
            });
            pc.host.check_for_all()
        })
    };
    assert_eq!(slow(&mut pc, false), Ok(false));
    assert!(!lately());
    assert!(
        slow(&mut pc, true).is_err(),
        "a change was reported meanwhile"
    );
    assert_eq!(pc.host.check_for_all(), Ok(true));
    assert!(lately());
}

#[test]
fn a_change_reported_during_a_check_needs_another_one() {
    let mut pc = watched();
    let lately = pc.host.lately_isolated();
    pc.seen.hangs.store(true, Ordering::SeqCst);
    until("a check hangs", || pc.seen.stuck.load(Ordering::SeqCst));
    pc.host.playback_gate.invalidate();
    assert!(!lately());
    pc.seen.hangs.store(false, Ordering::SeqCst);
    thread::sleep(COST);
    let before = pc.seen.mine();
    pc.host.recent_isolation().unwrap();
    assert_eq!(pc.seen.mine(), before + 1, "that check began too early");
    assert!(lately());
}

#[test]
fn the_hosts_own_looks_use_the_last_good_check_and_dont_ask_for_more() {
    let mut pc = watched();
    pc.host.still_isolated().unwrap();
    assert_eq!(pc.seen.mine(), 0, "a good check is there");
    let watcher = |seen: &Seen| seen.count() - seen.mine();
    until("nobody asks", || {
        let before = watcher(&pc.seen);
        thread::sleep(Duration::from_millis(300));
        watcher(&pc.seen) == before
    });
    let (mine, others) = (pc.seen.mine(), watcher(&pc.seen));
    for _ in 0..3 {
        pc.host.still_isolated().unwrap();
        thread::sleep(PICTURE);
    }
    assert_eq!(pc.seen.mine(), mine + 3, "an old one doesn't count");
    assert_eq!(watcher(&pc.seen), others, "the watch stays asleep");
    pc.seen.fails.store(true, Ordering::SeqCst);
    assert!(pc.host.still_isolated().is_err());
}

#[test]
fn a_second_window_shares_the_watch_and_a_recovered_session_gets_a_new_one() {
    let mut pc = watched();
    let watchers = |seen: &Seen| {
        let me = thread::current().id();
        let mut all = seen.checks.lock().unwrap().clone();
        all.retain(|who| *who != me);
        all.dedup();
        all.len()
    };
    for _ in 0..3 {
        pc.host.keep_isolation_watched().unwrap();
        thread::sleep(PICTURE * 8);
    }
    assert_eq!(watchers(&pc.seen), 1);

    let lately = pc.host.lately_isolated();
    pc.seen.fails.store(true, Ordering::SeqCst);
    until("the watch finds it", || !lately());
    assert!(
        pc.host.keep_isolation_watched().is_err(),
        "a new window doesn't hide the failed check"
    );
    pc.seen.fails.store(false, Ordering::SeqCst);
    pc.host
        .recover(AttachRequest {
            device: start_request(LockPolicy::Continue).device,
            role: Role::Control,
            path: AccessPath::Lan,
            presentation: pc.owner.presentation,
        })
        .unwrap();
    pc.host.keep_isolation_watched().unwrap();
    until("a new watch", || {
        pc.host.recent_isolation().unwrap();
        watchers(&pc.seen) == 2
    });
}

#[test]
fn nobody_asking_leaves_the_pc_in_peace_and_the_end_lets_go_of_it() {
    let mut pc = watched();
    thread::sleep(Duration::from_millis(1300));
    let checks = pc.seen.count();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(pc.seen.count(), checks);
    // The next one who asks doesn't rely on what was true back then.
    let mine = pc.seen.mine();
    pc.host.recent_isolation().unwrap();
    assert_eq!(pc.seen.mine(), mine + 1);

    let generation = pc.host.workstation().unwrap().generation();
    pc.host.end_locally(generation).unwrap();
    assert!(!pc.host.watched() && !pc.host.lately_isolated()());
    let provider = Arc::downgrade(&pc.provider);
    drop(pc.host);
    drop(pc.provider);
    until("the thread lets go", || provider.upgrade().is_none());
}
