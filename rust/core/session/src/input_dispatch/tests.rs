//! Exercise ordering and ownership without a window system or any devices.

use super::*;
use crate::gamepad_thread::testing::Fake;
use std::cell::Cell;

mod batching_held;
mod coordinates;

pub(super) type Injector = Dispatch<Recorder>;
type InputState = State<Record, u32, Fake>;

pub(super) struct Recorder {
    input: InputState,
    pub(super) inject: fn(&[Record]) -> usize,
    rect: Option<Rect>,
    stream: Option<Size>,
    forced: Cell<Option<MouseRoute>>,
    virtual_mouse: bool,
    reject_virtual: bool,
}

impl Target for Recorder {
    type Native = Record;
    type Layout = u32;
    type Driver = Fake;
    fn state(&self) -> &InputState {
        &self.input
    }
    fn state_mut(&mut self) -> &mut InputState {
        &mut self.input
    }
    fn record(record: Record) -> Record {
        record
    }
    fn scancode(vk: u16, _: Option<&u32>) -> u16 {
        u16::from(SCANCODES[usize::from(vk)])
    }
    fn klid(layout: &u32) -> u32 {
        *layout
    }
    fn key_route(input: &Record) -> Option<KeyboardRoute> {
        let Record::Key { code, extended, .. } = *input else {
            return None;
        };
        let (vk, scan) = match code {
            Key::Virtual(vk) => (vk, 0),
            Key::Scan(scan) => (0, scan),
        };
        butterpollo_input_policy::hid_keymap::resolve(vk, scan, extended).map(KeyboardRoute::Hid)
    }
    fn virtual_mouse_ready(&self) -> bool {
        self.virtual_mouse
    }
    fn virtual_keyboard_ready(&self) -> bool {
        false
    }
    fn delivery(
        &self,
        inputs: &[Record],
        routes: &[MouseRoute],
        forced: Option<MouseRoute>,
    ) -> (usize, Option<String>) {
        self.forced.set(forced);
        // A missing virtual mouse refuses new presses and accepts releases
        // without injecting them on the fallback route.
        let mut start = 0;
        for (i, input) in inputs.iter().enumerate() {
            let route = forced.or_else(|| routes.get(i).copied());
            if route == Some(MouseRoute::Virtual) {
                if start < i {
                    let sent = (self.inject)(&inputs[start..i]);
                    if sent < i - start {
                        return (start + sent, Some("refused".into()));
                    }
                }
                if self.reject_virtual && matches!(input, Record::Button { down: true, .. }) {
                    return (i, Some("absent mouse".into()));
                }
                start = i + 1;
            }
        }
        let sent = if start < inputs.len() {
            start + (self.inject)(&inputs[start..])
        } else {
            start
        };
        (sent, (sent < inputs.len()).then(|| "refused".into()))
    }
    fn qpc() -> i64 {
        0
    }
    fn stream(&self) -> Option<Size> {
        self.stream
    }
    fn rect(&self) -> Option<Rect> {
        self.rect
    }
    fn resizing(&self) -> bool {
        false
    }
    fn mapping(&mut self) -> Option<Mapping> {
        self.rect.map(|display| Mapping {
            display,
            screen: display,
            picture: display.picture(self.stream),
        })
    }
    fn click_at(&self) -> Option<[i32; 2]> {
        None
    }
    fn pointer_event(&mut self, _: &Event) -> Result<()> {
        panic!("unexpected native contact")
    }
    fn flush_touch_moves(&mut self) -> Result<()> {
        Ok(())
    }
    fn release_devices(&mut self, _: bool, _: &mut impl FnMut(&str, Result<()>)) {}
}

pub(super) fn recording() -> Injector {
    let policy = Policy::resolve(&Default::default()).unwrap();
    Dispatch(Recorder {
        input: State::new(
            policy,
            butterpollo_input_policy::input_policy::VHF_AUTO,
            Default::default(),
            |_| {},
            Duration::ZERO,
        ),
        inject: record,
        rect: None,
        stream: None,
        forced: Cell::new(None),
        virtual_mouse: false,
        reject_virtual: false,
    })
}
/// Tests for the primary button, button 5 and modifiers share process-wide held state.
fn shared_controls() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
thread_local! {
    static CALLS: std::cell::RefCell<Vec<Vec<Record>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Number of records accepted on each write.
    static TAKES: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}
fn record(inputs: &[Record]) -> usize {
    CALLS.with_borrow_mut(|calls| calls.push(inputs.to_vec()));
    TAKES.get().min(inputs.len())
}
fn calls() -> Vec<Vec<Record>> {
    CALLS.take()
}
fn key(key: u16, down: bool) -> Event {
    Event::Keyboard {
        key,
        modifiers: 0,
        flags: 0,
        down,
    }
}
fn click(button: u8, down: bool) -> Event {
    Event::MouseButton { button, down }
}
#[test]
fn control_wait_tracks_release_and_repeat_deadlines() {
    let _controls = shared_controls();
    let mut injector = recording();
    assert_eq!(injector.next_due(), None);
    injector.apply(&key(0x51, true)).unwrap();
    let repeat = injector.repeat.unwrap().3;
    assert_eq!(injector.next_due(), Some(repeat));
    let release = Instant::now() + Duration::from_millis(10);
    injector.left_release = Some(release);
    assert_eq!(injector.next_due(), Some(release.min(repeat)));
    injector.apply(&key(0x51, false)).unwrap();
    assert_eq!(injector.next_due(), Some(release));
    injector.release_all();
    assert_eq!(injector.next_due(), None);
    calls();
}
#[test]
fn rumble_feedback_obeys_forward_rumble_and_client_haptics() {
    let mut injector = recording();
    for forward in [false, true] {
        injector.set_forward_rumble(forward);
        for haptics in [false, true] {
            injector.apply(&Event::Haptics(haptics)).unwrap();
            for kind in [0x010b, 0x5500, 0x5503, 0x5504, 0x5601] {
                assert_eq!(injector.feedback_allowed(kind), forward && haptics);
            }
            assert!(injector.feedback_allowed(0x5502));
            assert!(injector.feedback_allowed(0x5505), "Steam settings");
        }
    }
}
#[test]
fn a_trackpad_touch_profile_sends_touches_as_mouse_input() {
    let _controls = shared_controls();
    use butterpollo_config::config::TouchMode;
    use butterpollo_input_policy::touch_profile::Settings;
    let touch = |event, x| Event::Touch {
        event,
        id: 4,
        x,
        y: 0.5,
        pressure: 1.0,
        major: 0.0,
        minor: 0.0,
        rotation: u16::MAX,
    };
    let mut injector = recording();
    injector.0.stream = Some((1000, 500));
    injector.policy.touch = Settings {
        mode: TouchMode::Trackpad,
        sensitivity: 100,
        gestures: true,
    };
    // A swipe of 0.125 of the stream's 1000 pixels moves the mouse, a tap clicks.
    let events = [touch(1, 0.25), touch(3, 0.375), touch(2, 0.375)];
    assert!(injector.apply_all(&events).is_empty());
    assert_eq!(calls(), [vec![Record::Relative { x: 125, y: 0 }]]);
    assert!(
        injector
            .apply_all(&[touch(1, 0.375), touch(2, 0.375)])
            .is_empty()
    );
    assert_eq!(
        calls().concat(),
        [
            vec![Injector::button(1, true)],
            vec![Injector::button(1, false)]
        ]
        .concat()
    );
    // With native touch off the device emulates the mouse itself: no touch comes here.
    injector.policy.native_pen_touch = false;
    assert!(!injector.policy.allows(&touch(1, 0.25)));
}
#[test]
fn relative_mouse_releases_a_deferred_absolute_click_before_moving() {
    let _controls = shared_controls();
    for batched in [false, true] {
        let mut injector = recording();
        injector.0.rect = Some(Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        });
        let absolute = Event::Absolute {
            x: 50,
            y: 50,
            width: 100,
            height: 100,
        };
        let relative = Event::Relative { x: 3, y: 2 };
        injector.apply(&absolute).unwrap();
        let [at]: [Record; 1] = calls().concat().try_into().unwrap();
        let events = [
            absolute.clone(),
            click(1, true),
            click(1, false),
            absolute.clone(),
            relative.clone(),
            click(1, true),
            absolute,
            click(1, false),
        ];
        if batched {
            assert!(injector.apply_all(&events).is_empty());
        } else {
            for event in &events {
                injector.apply(event).unwrap();
            }
        }
        // A second absolute release must not overwrite ownership retained by the first.
        *injector.left_release.as_mut().unwrap() = std::time::Instant::now();
        injector.due().unwrap();
        let first = calls().concat();
        injector.release_pointers().unwrap();
        let cleanup = calls();
        let retained = HELD.lock().unwrap().get(&(false, 1)).copied();
        injector.apply(&relative).unwrap();
        calls();
        injector.apply(&click(1, true)).unwrap();
        injector.apply(&click(1, false)).unwrap();
        let subsequent = calls().concat();
        let down = Injector::button(1, true);
        let up = Injector::button(1, false);
        let motion = Record::Relative { x: 3, y: 2 };
        assert_eq!(
            first,
            [at, down, at, up, motion, down, at, up],
            "batched={batched}"
        );
        assert!(cleanup.is_empty());
        assert_eq!(retained, None);
        assert_eq!(subsequent, [down, up]);
        assert!(!HELD.lock().unwrap().contains_key(&(false, 1)));
    }

    let relative = Event::Relative { x: 3, y: 2 };
    let movement = Record::Relative { x: 3, y: 2 };
    let mut first = recording();
    let mut second = recording();
    first.absolute = true;
    first.apply(&click(1, true)).unwrap();
    first.apply(&click(1, false)).unwrap();
    assert!(first.left_release.is_some());
    second.apply(&click(1, true)).unwrap();
    calls();
    first.apply(&relative).unwrap();
    assert!(first.left_release.is_none());
    assert_eq!(calls(), [vec![movement]]);
    assert_eq!(HELD.lock().unwrap().get(&(false, 1)), Some(&1));
    first.release_pointers().unwrap();
    assert!(calls().is_empty());
    second.apply(&click(1, false)).unwrap();
    assert_eq!(calls(), [vec![Injector::button(1, false)]]);
    assert!(!HELD.lock().unwrap().contains_key(&(false, 1)));

    first.absolute = true;
    first.apply(&click(1, true)).unwrap();
    first.apply(&click(1, false)).unwrap();
    calls();
    TAKES.set(0);
    let errors = first.apply_all(std::slice::from_ref(&relative));
    TAKES.set(usize::MAX);
    assert_eq!(errors.len(), 2);
    assert_eq!(calls(), [vec![Injector::button(1, false)], vec![movement],]);
    assert!(!first.absolute && first.left_release.is_none());
    assert!(!HELD.lock().unwrap().contains_key(&(false, 1)));
    first.apply(&click(1, true)).unwrap();
    first.apply(&click(1, false)).unwrap();
    assert_eq!(
        calls(),
        [
            vec![Injector::button(1, true)],
            vec![Injector::button(1, false)],
        ]
    );
    assert!(!HELD.lock().unwrap().contains_key(&(false, 1)));

    // Here, as the shared left button's other checks: with
    // absolute_left_release_delay = 0 an absolute click releases at once.
    first.policy.left_release_delay = Duration::ZERO;
    first.apply(&absolute_move()).unwrap();
    calls();
    first.apply(&click(1, true)).unwrap();
    first.apply(&click(1, false)).unwrap();
    assert!(first.absolute && first.left_release.is_none());
    assert_eq!(
        calls(),
        [
            vec![Injector::button(1, true)],
            vec![Injector::button(1, false)],
        ]
    );
    assert!(!HELD.lock().unwrap().contains_key(&(false, 1)));
}
/// An absolute move, which sets absolute mode even before the display exists.
fn absolute_move() -> Event {
    Event::Absolute {
        x: 50,
        y: 50,
        width: 100,
        height: 100,
    }
}
// HELD is shared by every injector: each test below uses its own keys
// and buttons.

thread_local! {
    /// Whether HELD was free while the stand-in below sent.
    static HELD_FREE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}
/// SendInput's stand-in that notes whether HELD was free meanwhile. Another
/// test's thread holds it only briefly, so a few tries tell it from this one.
fn record_held_free(inputs: &[Record]) -> usize {
    let free = (0..200).any(|_| {
        let free = HELD.try_lock().is_ok();
        if !free {
            std::thread::sleep(Duration::from_millis(1));
        }
        free
    });
    HELD_FREE.set(Some(free));
    record(inputs)
}
#[test]
fn a_delayed_release_is_sent_after_the_shared_key_lock_is_released() {
    let mut injector = recording();
    injector.apply(&click(6, true)).unwrap();
    calls();
    injector.0.inject = record_held_free;
    injector
        .held(false, 6, false, true, Injector::button(6, false))
        .unwrap();
    assert_eq!(HELD_FREE.get(), Some(true));
    assert_eq!(calls(), [vec![Injector::button(6, false)]]);
    assert!(!HELD.lock().unwrap().contains_key(&(false, 6)));
    // A press Windows refuses is still not held.
    TAKES.set(0);
    assert!(
        injector
            .held(false, 6, true, false, Injector::button(6, true))
            .is_err()
    );
    TAKES.set(usize::MAX);
    assert!(!HELD.lock().unwrap().contains_key(&(false, 6)));
    injector.buttons.remove(&6);
    calls();
}

/// What the stand-ins below sent, across the test's two threads.
static SENDS: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
static HELD_SENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A delayed release's SendInput that takes its time.
fn slow_held_send(inputs: &[Record]) -> usize {
    HELD_SENDING.store(true, std::sync::atomic::Ordering::Release);
    std::thread::sleep(Duration::from_millis(100));
    SENDS.lock().unwrap().push("held");
    inputs.len()
}
fn pass_send(inputs: &[Record]) -> usize {
    SENDS.lock().unwrap().push("pass");
    inputs.len()
}
#[test]
fn another_injectors_pass_is_sent_after_a_delayed_release_it_followed() {
    let mut injector = recording();
    injector.apply(&click(7, true)).unwrap();
    calls();
    injector.0.inject = slow_held_send;
    let other = std::thread::spawn(|| {
        let mut other = recording();
        other.0.inject = pass_send;
        while !HELD_SENDING.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            other
                .apply_all(&[Event::Relative { x: 1, y: 0 }])
                .is_empty()
        );
    });
    injector
        .held(false, 7, false, true, Injector::button(7, false))
        .unwrap();
    other.join().unwrap();
    assert_eq!(*SENDS.lock().unwrap(), ["held", "pass"]);
    injector.buttons.remove(&7);
}

#[test]
fn release_mouse_keeps_held_keys_while_release_keyboard_mouse_releases_both() {
    let _controls = shared_controls();
    let mut injector = recording();
    injector.apply(&key(0x4B, true)).unwrap();
    injector.apply(&click(1, true)).unwrap();
    calls();
    assert!(!injector.keys.is_empty());
    assert!(injector.buttons.contains(&1));

    // Pointer handoff releases mouse buttons without touching held movement keys.
    injector.release_mouse();
    let mouse_only = calls();
    assert_eq!(mouse_only, [vec![Injector::button(1, false)]]);
    assert!(!injector.keys.is_empty());
    assert!(injector.buttons.is_empty());
    assert!(injector.repeat.is_some());
    assert!(!HELD.lock().unwrap().contains_key(&(false, 1)));

    // Permission revocation releases the remaining held keyboard keys as well.
    injector.release_keyboard_mouse();
    let kbm_calls = calls();
    assert_eq!(kbm_calls.len(), 1);
    assert!(injector.keys.is_empty());
    assert!(injector.repeat.is_none());
}

#[test]
fn right_click_hold_during_left_release_window_stays_pressed_until_released() {
    let _controls = shared_controls();
    let mut injector = recording();
    injector.absolute = true;
    injector.policy.left_release_delay = Duration::from_secs(60);
    // Press and release Left in absolute mode to enter the deferred left_release window.
    injector.apply(&click(1, true)).unwrap();
    injector.apply(&click(1, false)).unwrap();
    assert!(injector.left_release.is_some());
    calls();

    // Right press during left_release window emits RIGHTDOWN (no premature RIGHTUP) and keeps
    // left_release pending so touch long-press never opens a link before the context menu.
    injector.apply(&click(3, true)).unwrap();
    let pressed = calls();
    assert_eq!(pressed, [vec![Injector::button(3, true)]]);
    assert!(injector.buttons.contains(&3));
    assert!(injector.left_release.is_some());

    // Expiring left_release emits LEFTUP cleanly while button 3 remains held.
    *injector.left_release.as_mut().unwrap() = Instant::now();
    injector.due().unwrap();
    assert_eq!(calls(), [vec![Injector::button(1, false)]]);
    assert!(injector.buttons.contains(&3));

    // Actual right release emits RIGHTUP later.
    injector.apply(&click(3, false)).unwrap();
    let released = calls();
    assert_eq!(released, [vec![Injector::button(3, false)]]);
    assert!(!injector.buttons.contains(&3));
}

#[test]
fn making_an_injector_starts_no_controller_thread_until_a_controller_needs_one() {
    let mut injector = recording();
    assert!(injector.gamepads.is_none());
    // Nothing that only follows the controllers starts their thread either.
    injector.apply(&Event::Haptics(false)).unwrap();
    injector.set_feedback_waker(std::sync::Arc::new(
        std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
    ));
    injector.controller_audio(0, 0, &[]);
    assert!(!injector.controller_audio_ready(0));
    assert_eq!(injector.gamepad_reports().count(), 0);
    injector.release_all();
    injector.detach_gamepads();
    assert!(injector.gamepads.is_none());
    assert!(!injector.haptics);
}

use butterpollo_input_policy::guide_hotkey::GuideHotkey;
#[test]
fn guide_hotkey_preinitializes_gamepads_before_send_order() {
    let mut injector = recording();
    injector.policy.controller = true;
    injector.client_controller_allowed = true;
    injector.policy.guide_button_hotkey = Some(GuideHotkey {
        key: 0x7C, // F13
        modifiers: 0,
    });
    injector.0.inject = |_| 0;

    // Unrelated key does not spawn GamepadThread.
    injector.ensure_gamepads_for_guide(&[Event::Keyboard {
        key: 0x41,
        down: true,
        flags: 0,
        modifiers: 0,
    }]);
    assert!(injector.gamepads.is_none());

    // Matching guide hotkey initializes GamepadThread outside SEND_ORDER.
    let errors = injector.apply_all(&[Event::Keyboard {
        key: 0x7C,
        down: true,
        flags: 0,
        modifiers: 0,
    }]);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(injector.gamepads.is_some());
    assert!(injector.guide_hotkey.is_pressed());
}

#[cfg(windows)]
#[test]
fn desktop_guide_does_not_hold_the_controller_across_reconnect() {
    let mut owner = recording();
    let mut worker = recording();
    let pads = owner.gamepads().unwrap();
    let count = Arc::strong_count(pads);
    worker.share_for_guide(Arc::downgrade(pads));
    worker.set_guide(true);
    worker.set_guide(false);
    assert_eq!(Arc::strong_count(pads), count);
    owner.detach_gamepads();
    worker.set_guide(false);
    assert!(worker.gamepads.is_none());
}

#[cfg(windows)]
#[test]
fn guide_pressed_during_controller_open_does_not_create_an_extra_pad() {
    let mut worker = recording();
    worker.policy.controller = true;
    worker.policy.guide_button_hotkey = Some(GuideHotkey {
        key: 0x7c,
        modifiers: 0,
    });
    worker.share_for_guide(std::sync::Weak::new());
    let key = |down| Event::Keyboard {
        key: 0x7c,
        down,
        flags: 0,
        modifiers: 0,
    };
    worker.apply(&key(true)).unwrap();
    assert!(worker.guide_hotkey.is_pressed());
    assert!(worker.gamepads.is_none());
    // Also cover adopting a transport after a previously lazy acquisition.
    let mut owner = recording();
    let _ = worker.gamepads().unwrap();
    worker.share_for_guide(Arc::downgrade(owner.gamepads().unwrap()));
    worker.apply(&key(false)).unwrap();
    assert!(!worker.guide_hotkey.is_pressed());
    assert!(worker.gamepads.is_none());
}
