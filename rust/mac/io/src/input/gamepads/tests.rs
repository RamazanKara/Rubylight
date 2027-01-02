//! The controllers' bookkeeping with pads that are not USB devices.
use super::*;
use std::sync::{
    atomic::AtomicUsize,
    mpsc::{self, Receiver, Sender},
};

#[derive(Default)]
struct Seen {
    events: Mutex<Vec<Event>>,
    capabilities: Mutex<Vec<u16>>,
    feedback: Mutex<Vec<(u16, Vec<u8>)>>,
    unlinked: AtomicBool,
    removed: AtomicBool,
}
struct Fake(Arc<Seen>);
impl Pad for Fake {
    fn apply(&self, event: &Event) {
        self.0.events.lock().unwrap().push(event.clone());
    }
    fn capabilities(&self, capabilities: u16) {
        self.0.capabilities.lock().unwrap().push(capabilities);
    }
    fn feedback(&self) -> Vec<(u16, Vec<u8>)> {
        std::mem::take(&mut self.0.feedback.lock().unwrap())
    }
    fn linked(&self) -> bool {
        !self.0.unlinked.load(Ordering::Acquire)
    }
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.0.removed.store(true, Ordering::Release);
    }
}

/// What a test decides for each attachment: the pad, or why it failed.
type Answer = Result<Arc<Seen>, &'static str>;
struct Bench {
    pads: Gamepads,
    /// Each attachment as it starts: controller and arrival capabilities.
    asked: Receiver<(u16, u16)>,
    answer: Sender<Answer>,
    attempts: Arc<AtomicUsize>,
    warnings: Arc<Warnings>,
}

fn policy() -> Policy {
    Policy::resolve(&butterpollo_config::config::Config::default()).unwrap()
}

fn bench() -> Bench {
    let (ask, asked) = mpsc::channel();
    let (answer, answers) = mpsc::channel::<Answer>();
    let (ask, answers) = (Mutex::new(ask), Mutex::new(answers));
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = attempts.clone();
    let warnings = Arc::new(Warnings::default());
    let plug = move |id, capabilities, _cancel: Arc<AtomicBool>| -> Result<Box<dyn Pad>> {
        counted.fetch_add(1, Ordering::AcqRel);
        ask.lock().unwrap().send((id, capabilities)).unwrap();
        match answers.lock().unwrap().recv().unwrap() {
            Ok(seen) => Ok(Box::new(Fake(seen))),
            Err(why) => anyhow::bail!(why),
        }
    };
    let mut pads = Gamepads::with_plug(Arc::new(plug), policy(), warnings.clone());
    pads.unlinked_after = Duration::from_millis(30);
    Bench {
        pads,
        asked,
        answer,
        attempts,
        warnings,
    }
}

fn state(id: u16, active: u16, buttons: u32) -> Event {
    Event::Controller {
        id,
        active,
        buttons,
        left_trigger: 7,
        right_trigger: 0,
        sticks: [0; 4],
    }
}
fn arrival(id: u8, capabilities: u16) -> Event {
    Event::Arrival {
        id,
        kind: 1,
        capabilities,
        buttons: 0,
    }
}
const WAIT: Duration = Duration::from_secs(5);
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
impl Bench {
    /// Lets the attachment under way end with `answer` and takes it in.
    fn finish(&mut self, answer: Answer) {
        self.answer.send(answer).unwrap();
        until("the attachment finishes", || self.pads.attach_ready());
        self.pads.refresh().unwrap();
    }
    fn warning(&self) -> bool {
        self.warnings
            .snapshot()
            .iter()
            .any(|warning| warning.code == START_FAILED)
    }
}

#[test]
fn a_pad_attaches_aside_and_then_takes_the_newest_state() {
    let mut b = bench();
    b.pads.apply(&arrival(0, 0x32)).unwrap();
    assert_eq!(b.asked.recv_timeout(WAIT).unwrap(), (0, 0x32));
    // Still attaching: input returns at once and nothing is plugged twice.
    b.pads.apply(&state(0, 1, 0x1000)).unwrap();
    b.pads.apply(&state(0, 1, 0x2000)).unwrap();
    assert_eq!(b.pads.unstarted(), 1);
    assert!(b.pads.plugged() && !b.pads.attach_ready());
    let seen = Arc::new(Seen::default());
    b.finish(Ok(seen.clone()));
    assert_eq!(b.pads.unstarted(), 0);
    assert_eq!(*seen.events.lock().unwrap(), [state(0, 1, 0x2000)]);
    // The client is asked for the motion it announced, once.
    assert_eq!(b.pads.motion_requests(), [(0, 0x32)]);
    assert!(b.pads.motion_requests().is_empty());
    b.pads.apply(&state(0, 1, 0)).unwrap();
    let motion = Event::Motion {
        id: 0,
        kind: 2,
        xyz: [1.0, 2.0, 3.0],
    };
    b.pads.apply(&motion).unwrap();
    assert_eq!(seen.events.lock().unwrap()[1..], [state(0, 1, 0), motion]);
    assert_eq!(b.attempts.load(Ordering::Acquire), 1);
}

/// A client tells the battery level once, right after the arrival, and again when it changes.
#[test]
fn a_battery_level_waits_for_its_pad_and_leaves_with_the_controller() {
    let battery = |percent| Event::Battery {
        id: 0,
        state: 1,
        percent,
    };
    let mut b = bench();
    b.pads.apply(&arrival(0, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    b.pads.apply(&battery(60)).unwrap();
    b.pads.apply(&battery(40)).unwrap();
    let seen = Arc::new(Seen::default());
    b.finish(Ok(seen.clone()));
    assert_eq!(*seen.events.lock().unwrap(), [battery(40)]);
    // The next controller there is another one, also if a level comes in between.
    b.pads.apply(&state(1, 0, 0)).unwrap();
    b.pads.apply(&battery(30)).unwrap();
    b.pads.apply(&arrival(0, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    let next = Arc::new(Seen::default());
    b.finish(Ok(next.clone()));
    assert!(next.events.lock().unwrap().is_empty());
}

#[test]
fn two_controllers_keep_their_own_pads_and_feedback() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    let first = Arc::new(Seen::default());
    b.finish(Ok(first.clone()));
    b.pads.apply(&state(1, 3, 0x10)).unwrap();
    assert_eq!(b.asked.recv_timeout(WAIT).unwrap(), (1, 0));
    // The first plays on while the second attaches.
    b.pads.apply(&state(0, 3, 0x20)).unwrap();
    assert_eq!(
        first.events.lock().unwrap().last(),
        Some(&state(0, 3, 0x20))
    );
    let second = Arc::new(Seen::default());
    b.finish(Ok(second.clone()));
    assert_eq!(*second.events.lock().unwrap(), [state(1, 3, 0x10)]);
    second
        .feedback
        .lock()
        .unwrap()
        .push((0x010b, vec![1, 2, 3, 4]));
    assert_eq!(b.pads.feedback(), [(1, 0x010b, vec![1, 2, 3, 4])]);
    // The first leaves: only its pad is removed.
    b.pads.apply(&state(1, 2, 0)).unwrap();
    until("the first pad leaves", || {
        first.removed.load(Ordering::Acquire)
    });
    assert!(!second.removed.load(Ordering::Acquire));
    assert!(b.pads.plugged());
    drop(b.pads);
    until("the second pad leaves with the pads", || {
        second.removed.load(Ordering::Acquire)
    });
}

#[test]
fn a_pad_that_arrives_after_its_controller_left_is_removed() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    // The controller is gone before macOS has its pad.
    b.pads.apply(&state(1, 0, 0)).unwrap();
    assert!(!b.pads.plugged());
    let late = Arc::new(Seen::default());
    b.answer.send(Ok(late.clone())).unwrap();
    until("the late pad leaves", || {
        late.removed.load(Ordering::Acquire)
    });
    assert!(!b.pads.attach_ready());
}

#[test]
fn pads_still_attaching_at_the_end_are_removed_when_they_come() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    drop(b.pads);
    let late = Arc::new(Seen::default());
    b.answer.send(Ok(late.clone())).unwrap();
    until("the late pad leaves", || {
        late.removed.load(Ordering::Acquire)
    });
}

#[test]
fn a_failed_attachment_says_so_and_is_tried_again_when_the_controller_arrives() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    b.finish(Err("the USB helper took too long to attach the device"));
    assert!(b.warning());
    assert!(!b.pads.plugged());
    // A launch neither waits for it nor takes it for ready.
    assert_eq!((b.pads.unstarted(), b.pads.failed()), (1, 1));
    // Its input does not start an attachment every packet.
    b.pads.apply(&state(0, 1, 0x1000)).unwrap();
    assert_eq!(b.attempts.load(Ordering::Acquire), 1);
    b.pads.apply(&arrival(0, 0)).unwrap();
    assert_eq!((b.pads.unstarted(), b.pads.failed()), (1, 0));
    b.asked.recv_timeout(WAIT).unwrap();
    let seen = Arc::new(Seen::default());
    b.finish(Ok(seen.clone()));
    assert_eq!((b.pads.unstarted(), b.pads.failed()), (0, 0));
    assert!(!b.warning());
    assert_eq!(*seen.events.lock().unwrap(), [state(0, 1, 0x1000)]);
}

#[test]
fn a_controller_that_left_after_a_failure_leaves_nothing_for_the_next() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0x1000)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    b.finish(Err("the USB helper took too long to attach the device"));
    assert!(b.warning());
    // It arrives again, and leaves before that attempt ends.
    b.pads.apply(&arrival(0, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    b.pads.apply(&state(0, 0, 0)).unwrap();
    assert!(!b.warning());
    b.answer.send(Err("nobody waits for it")).unwrap();
    b.pads.apply(&arrival(0, 0)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    let seen = Arc::new(Seen::default());
    b.finish(Ok(seen.clone()));
    assert!(seen.events.lock().unwrap().is_empty());
}

#[test]
fn a_pad_macos_dropped_is_attached_again_with_its_state() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0x40)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    let first = Arc::new(Seen::default());
    b.finish(Ok(first.clone()));
    // A blink shorter than the wait changes nothing.
    first.unlinked.store(true, Ordering::Release);
    b.pads.refresh().unwrap();
    first.unlinked.store(false, Ordering::Release);
    b.pads.refresh().unwrap();
    std::thread::sleep(Duration::from_millis(40));
    b.pads.refresh().unwrap();
    assert_eq!(b.attempts.load(Ordering::Acquire), 1);
    // The helper ended, or the Mac slept.
    first.unlinked.store(true, Ordering::Release);
    b.pads.refresh().unwrap();
    std::thread::sleep(Duration::from_millis(40));
    b.pads.refresh().unwrap();
    until("the dropped pad leaves", || {
        first.removed.load(Ordering::Acquire)
    });
    b.asked.recv_timeout(WAIT).unwrap();
    let second = Arc::new(Seen::default());
    b.finish(Ok(second.clone()));
    assert_eq!(*second.events.lock().unwrap(), [state(0, 1, 0x40)]);
}

#[test]
fn the_guide_hotkey_and_release_reach_the_pad() {
    let mut b = bench();
    b.pads.apply(&state(0, 1, 0x1000)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    let seen = Arc::new(Seen::default());
    b.finish(Ok(seen.clone()));
    let last = || seen.events.lock().unwrap().last().cloned().unwrap();
    b.pads.set_guide_override(true).unwrap();
    assert_eq!(last(), state(0, 1, 0x1000 | GUIDE_BUTTON_BIT));
    b.pads.set_guide_override(false).unwrap();
    assert_eq!(last(), state(0, 1, 0x1000));
    b.pads.release_all().unwrap();
    assert!(seen.events.lock().unwrap().contains(&neutral(0, 0)));
}

/// The pad repeats its last turn and its fingers in every report until it hears otherwise.
#[test]
fn letting_go_of_everything_stops_the_turn_and_lifts_the_fingers() {
    let mut b = bench();
    b.pads.apply(&arrival(0, 0x32)).unwrap();
    b.asked.recv_timeout(WAIT).unwrap();
    let seen = Arc::new(Seen::default());
    b.finish(Ok(seen.clone()));
    let turn = |xyz| Event::Motion {
        id: 0,
        kind: 2,
        xyz,
    };
    let finger = |event, x| Event::ControllerTouch {
        id: 0,
        event,
        touchpad: 0,
        pointer: 0,
        x,
        y: 0.0,
        pressure: 0.0,
    };
    b.pads.apply(&turn([0.0, 90.0, 0.0])).unwrap();
    b.pads.apply(&finger(1, 0.5)).unwrap();
    seen.events.lock().unwrap().clear();
    b.pads.release_all().unwrap();
    assert_eq!(
        *seen.events.lock().unwrap(),
        [neutral(0, 0), turn([0.0; 3]), finger(7, 0.0)]
    );
}

#[test]
fn the_wait_ends_at_a_wake_or_its_time() {
    let signal = Gamepads::signal().unwrap();
    let began = Instant::now();
    Gamepads::wait(&signal, &mut [], Some(Duration::from_millis(20))).unwrap();
    assert!(began.elapsed() >= Duration::from_millis(20));
    Gamepads::notify(&signal).unwrap();
    let began = Instant::now();
    Gamepads::wait(&signal, &mut [], None).unwrap();
    assert!(began.elapsed() < WAIT);
}

/// The whole path with the real helper app: needs MacUSBIP installed, attaches a pad to this
/// Mac for a few seconds, and sends it no buttons. Run it alone, by hand.
#[test]
#[ignore = "attaches a real virtual controller to this Mac through MacUSBIP"]
fn live_a_dualsense_attaches_plays_and_leaves() {
    let listed = |serial: &str| {
        let output = std::process::Command::new("/usr/sbin/ioreg")
            .args(["-p", "IOUSB", "-l", "-w0"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).contains(serial)
    };
    let count = |n: usize| {
        let output = std::process::Command::new("/usr/sbin/ioreg")
            .args(["-p", "IOUSB", "-w0"])
            .output()
            .unwrap();
        let found = String::from_utf8_lossy(&output.stdout)
            .matches("DualSense Wireless Controller")
            .count();
        found == n
    };
    let warnings = Arc::new(Warnings::default());
    let mut pads = Gamepads::open_with(policy(), warnings).expect("MacUSBIP installed");
    let began = Instant::now();
    pads.apply(&arrival(0, 0x32)).unwrap();
    pads.apply(&arrival(1, 0)).unwrap();
    // Input for a pad still attaching returns at once.
    pads.apply(&state(0, 3, 0)).unwrap();
    assert!(began.elapsed() < Duration::from_millis(200));
    until("both pads attach", || {
        pads.refresh().unwrap();
        pads.unstarted() == 0
    });
    eprintln!("LIVE two pads attached in {:?}", began.elapsed());
    assert_eq!(pads.pads.len(), 2, "both pads attached");
    until("macOS lists both", || count(2));
    assert!(listed("025942555200"));
    // Left trigger only: nothing in the session reads it as a press.
    pads.apply(&state(0, 3, 0)).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    // The second controller leaves, the first stays.
    let began = Instant::now();
    pads.apply(&state(0, 1, 0)).unwrap();
    until("one pad leaves", || count(1));
    eprintln!("LIVE one pad removed in {:?}", began.elapsed());
    let began = Instant::now();
    drop(pads);
    until("the last pad leaves", || count(0));
    eprintln!("LIVE last pad removed in {:?}", began.elapsed());
    super::super::usb_helper::remove_all(Duration::from_secs(5));
}
