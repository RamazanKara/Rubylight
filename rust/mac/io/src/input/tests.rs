//! Behavioral tests for the macOS `CGEvent` input backend without posting live events, plus one
//! ignored live pointer round-trip test for the coordinator.

use super::{
    Injector, capabilities_with,
    display_rect::{FIRST_POSITION_WAIT, OutputInfo, parse_display_id, resolve_output_geometry},
    keymap::{
        KVK_ANSI_0, KVK_ANSI_A, KVK_ANSI_KEYPAD_5, KVK_ANSI_KEYPAD_CLEAR, KVK_ANSI_KEYPAD_ENTER,
        KVK_ANSI_MINUS, KVK_ANSI_Z, KVK_CAPS_LOCK, KVK_COMMAND, KVK_CONTEXTUAL_MENU, KVK_CONTROL,
        KVK_DELETE, KVK_ESCAPE, KVK_F1, KVK_F12, KVK_F13, KVK_F14, KVK_F15, KVK_F20,
        KVK_FORWARD_DELETE, KVK_HELP, KVK_HOME, KVK_ISO_SECTION, KVK_JIS_EISU, KVK_JIS_KANA,
        KVK_JIS_KEYPAD_COMMA, KVK_JIS_UNDERSCORE, KVK_JIS_YEN, KVK_LEFT_ARROW, KVK_MUTE,
        KVK_OPTION, KVK_PAGE_UP, KVK_RETURN, KVK_RIGHT_COMMAND, KVK_RIGHT_CONTROL,
        KVK_RIGHT_OPTION, KVK_RIGHT_SHIFT, KVK_SHIFT, KVK_SPACE, KVK_UP_ARROW, KVK_VOLUME_DOWN,
        KVK_VOLUME_UP, NX_DEVICE_LALT_MASK, NX_DEVICE_LCMD_MASK, NX_DEVICE_LCTL_MASK,
        NX_DEVICE_LSHIFT_MASK, NX_DEVICE_RALT_MASK, NX_DEVICE_RCMD_MASK, NX_DEVICE_RCTL_MASK,
        NX_DEVICE_RSHIFT_MASK, mac_keycode, vk_to_mac,
    },
    pointing_fallback,
    sink::{CgEventSink, EventSink, MouseMoveKind, PostedEvent, system_double_click_interval},
};
use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_input_policy::input::Input as Event;
use butterpollo_session::input_dispatch::{Key, Rect};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGEventType};
use std::{
    cell::Cell,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Serializes tests that drive `Injector` so `input_dispatch`'s process-global `HELD` map
/// never interferes across concurrent test threads.
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn lock_tests() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct MockSinkState {
    events: Vec<PostedEvent>,
    cursor: Option<(f64, f64)>,
    /// When true, `post(MouseMove)` leaves `cursor` pinned to simulate a game capturing the mouse
    /// (`CGAssociateMouseAndMouseCursorPosition(false)`) or WindowServer lag.
    pin_cursor: bool,
    visible: bool,
    /// Somebody uses the Mac's own mouse.
    person: bool,
}

#[derive(Clone)]
struct MockSink {
    shared: Arc<Mutex<MockSinkState>>,
}

impl MockSink {
    fn new(cursor: (f64, f64)) -> Self {
        Self {
            shared: Arc::new(Mutex::new(MockSinkState {
                events: Vec::new(),
                cursor: Some(cursor),
                pin_cursor: false,
                visible: true,
                person: false,
            })),
        }
    }

    fn take_events(&self) -> Vec<PostedEvent> {
        std::mem::take(&mut self.shared.lock().unwrap().events)
    }

    fn set_cursor(&self, pos: (f64, f64)) {
        self.shared.lock().unwrap().cursor = Some(pos);
    }

    fn set_pinned(&self, pinned: bool) {
        self.shared.lock().unwrap().pin_cursor = pinned;
    }

    fn set_visible(&self, visible: bool) {
        self.shared.lock().unwrap().visible = visible;
    }
}

impl EventSink for MockSink {
    fn post(&mut self, event: &PostedEvent) -> Result<()> {
        let mut state = self.shared.lock().unwrap();
        if let PostedEvent::MouseMove { position, .. } = *event
            && !state.pin_cursor
        {
            state.cursor = Some(position);
        }
        state.events.push(event.clone());
        Ok(())
    }

    fn cursor_location(&self) -> Option<(f64, f64)> {
        self.shared.lock().unwrap().cursor
    }

    fn person_at_the_mac(&self) -> bool {
        self.shared.lock().unwrap().person
    }

    fn cursor_visible(&self) -> bool {
        self.shared.lock().unwrap().visible
    }

    fn initial_caps_lock(&self) -> bool {
        false
    }
}

thread_local! {
    static TEST_NOW: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn test_clock() -> Instant {
    TEST_NOW.with(|cell| cell.get().unwrap_or_else(Instant::now))
}

fn set_test_clock(now: Instant) {
    TEST_NOW.with(|cell| cell.set(Some(now)));
}

fn clear_test_clock() {
    TEST_NOW.with(|cell| cell.set(None));
}

fn dual_displays() -> Result<Vec<OutputInfo>> {
    Ok(vec![
        OutputInfo {
            id: 1,
            primary: true,
            // 1920x1080 logical points (e.g. 2x HiDPI 3840x2160 physical).
            rect: Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
        },
        OutputInfo {
            id: 2,
            primary: false,
            // Secondary monitor to the left of primary (negative X origin).
            rect: Rect {
                left: -1440,
                top: 100,
                right: 0,
                bottom: 1000,
            },
        },
    ])
}

fn retina_16_10_display() -> Result<Vec<OutputInfo>> {
    Ok(vec![OutputInfo {
        id: 10,
        primary: true,
        // MacBook Pro 14" logical points (3024x1964 pixels at 2x).
        rect: Rect {
            left: 0,
            top: 0,
            right: 1512,
            bottom: 982,
        },
    }])
}

fn wait_for_lookup(injector: &mut Injector) {
    injector.display_queue.exec_sync(|| {});
    injector.settle_lookup();
}

#[test]
fn resize_never_waits_and_ignores_stale_replies() {
    let _guard = lock_tests();
    let mut injector = make_injector(
        "display-1",
        "",
        MockSink::new((1., 1.)),
        dual_displays,
        Duration::ZERO,
    );
    let (release, paused) = std::sync::mpsc::channel();
    injector.display_queue.exec_async(move || {
        let _ = paused.recv_timeout(Duration::from_secs(5));
    });
    injector.set_output("display-2");
    injector.hold_positions(true);
    injector.hold_positions(false);
    assert!(injector.display_warned.is_none());
    let start = Instant::now();
    assert!(injector.display().is_none());
    assert!(start.elapsed() < FIRST_POSITION_WAIT);
    assert!(injector.display_warned.is_none());
    injector.lookup.as_mut().unwrap().started -= FIRST_POSITION_WAIT;
    assert!(injector.display().is_none());
    assert!(injector.display_warned.is_some());
    let start = Instant::now();
    for _ in 0..10 {
        assert!(injector.display().is_none());
    }
    assert!(start.elapsed() < FIRST_POSITION_WAIT * 5);
    injector.set_output("display-1");
    assert!(injector.display().is_none());
    release.send(()).unwrap();
    wait_for_lookup(&mut injector);
    assert_eq!(injector.display().unwrap().left, 0);
}

/// A delayed display reply must neither block the caller nor lose the click.
#[test]
fn first_click_after_resize_uses_the_new_display_bounds() {
    let _guard = lock_tests();
    for _ in 0..20 {
        let sink = MockSink::new((1., 1.));
        let mut injector =
            make_injector("display-1", "", sink.clone(), dual_displays, Duration::ZERO);
        injector.hold_positions(true);
        injector.set_output("display-2");
        let (release, paused) = std::sync::mpsc::channel();
        injector.display_queue.exec_async(move || {
            let _ = paused.recv_timeout(Duration::from_secs(3));
        });
        injector.hold_positions(false);
        let errors = injector.apply_all(&[
            Event::Absolute {
                x: 0,
                y: 0,
                width: 1440,
                height: 900,
            },
            Event::MouseButton {
                button: 1,
                down: true,
            },
            Event::MouseButton {
                button: 1,
                down: false,
            },
        ]);
        assert!(sink.take_events().is_empty());
        release.send(()).unwrap();
        wait_for_lookup(&mut injector);
        if injector.lookup.as_ref().unwrap().started.elapsed() >= FIRST_POSITION_WAIT {
            continue;
        }
        assert!(errors.is_empty(), "{errors:?}");
        assert!(
            sink.take_events()
                .iter()
                .any(|e| matches!(e, PostedEvent::MouseButton {
            down: true, position, ..
        } if *position == (-1440., 100.)))
        );
        return;
    }
    panic!("the look at the displays was never in time");
}

#[test]
fn first_click_is_discarded_on_revocation_or_timeout() {
    let _guard = lock_tests();
    for revoke in [false, true] {
        let sink = MockSink::new((1., 1.));
        let mut injector =
            make_injector("display-1", "", sink.clone(), dual_displays, Duration::ZERO);
        injector.hold_positions(true);
        let (release, paused) = std::sync::mpsc::channel();
        injector.display_queue.exec_async(move || {
            let _ = paused.recv_timeout(Duration::from_secs(3));
        });
        injector.hold_positions(false);
        injector
            .apply(&Event::Absolute {
                x: 1,
                y: 1,
                width: 10,
                height: 10,
            })
            .unwrap();
        injector
            .apply(&Event::MouseButton {
                button: 1,
                down: true,
            })
            .unwrap();
        if revoke {
            injector.revoke_all();
        } else {
            injector.lookup.as_mut().unwrap().started -= FIRST_POSITION_WAIT;
        }
        release.send(()).unwrap();
        wait_for_lookup(&mut injector);
        assert!(sink.take_events().is_empty());
    }
}

#[test]
fn first_click_keeps_desktop_order_and_relative_clicks_never_wait() {
    let _guard = lock_tests();
    let sink = MockSink::new((1., 1.));
    let mut injector = make_injector("display-1", "", sink.clone(), dual_displays, Duration::ZERO);
    let (release, paused) = std::sync::mpsc::channel();
    injector.hold_positions(true);
    injector.display_queue.exec_async(move || {
        let _ = paused.recv_timeout(Duration::from_secs(3));
    });
    injector.hold_positions(false);
    let press = Event::MouseButton {
        button: 2,
        down: true,
    };
    let up = Event::MouseButton {
        button: 2,
        down: false,
    };
    let movement = Event::Relative { x: 1, y: 1 };
    assert!(
        injector
            .apply_all(&[movement.clone(), press.clone(), up.clone()])
            .is_empty()
    );
    assert!(
        sink.take_events()
            .iter()
            .any(|e| matches!(e, PostedEvent::MouseButton { down: true, .. }))
    );
    let aim = Event::Absolute {
        x: 3,
        y: 2,
        width: 10,
        height: 10,
    };
    let scroll = Event::Scroll {
        amount: 120,
        horizontal: false,
    };
    let sequence = [
        aim,
        press,
        up,
        scroll,
        key_event(0x41, true),
        key_event(0x41, false),
        movement,
    ];
    assert!(injector.apply_all(&sequence[..2]).is_empty());
    assert!(injector.apply_all(&sequence[2..]).is_empty());
    assert!(sink.take_events().is_empty());
    release.send(()).unwrap();
    wait_for_lookup(&mut injector);
    let events = sink.take_events();
    assert!(
        matches!(events.first(), Some(PostedEvent::MouseMove { .. })),
        "{events:?}"
    );
    assert!(
        matches!(
            events.get(1),
            Some(PostedEvent::MouseButton { down: true, .. })
        ),
        "{events:?}"
    );
    assert!(
        matches!(events.last(), Some(PostedEvent::MouseMove { .. })),
        "{events:?}"
    );
}

fn make_injector(
    output: &str,
    config_text: &str,
    sink: MockSink,
    enumerate: super::display_rect::DisplayEnumerator,
    double_click: Duration,
) -> Injector {
    let config = Config::parse(config_text).unwrap();
    let mut injector = Injector::open_with(
        output,
        "disabled",
        &config,
        Default::default(),
        || true,
        move || Ok(Box::new(sink)),
        enumerate,
        double_click,
        test_clock,
        Duration::ZERO,
    )
    .unwrap();
    wait_for_lookup(&mut injector);
    injector
}

fn key_event(key: u16, down: bool) -> Event {
    Event::Keyboard {
        key,
        modifiers: 0,
        flags: 0,
        down,
    }
}

#[test]
fn opening_without_permission_fails_with_one_plain_sentence_and_never_opens_sink() {
    let _guard = lock_tests();
    let sink_opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opened_flag = sink_opened.clone();
    let err = match Injector::open_with(
        "",
        "disabled",
        &Config::default(),
        Default::default(),
        || false,
        move || {
            opened_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(Box::new(MockSink::new((0.0, 0.0))))
        },
        dual_displays,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
    ) {
        Ok(_) => panic!("opening without Accessibility permission must fail"),
        Err(err) => err,
    };
    assert!(!sink_opened.load(std::sync::atomic::Ordering::SeqCst));
    let msg = format!("{err:#}");
    assert_eq!(msg, crate::permission::ACCESSIBILITY);
    assert!(msg.contains("System Settings, Privacy & Security, Accessibility"));
}

#[test]
fn capabilities_and_pointing_fallback_tell_the_truth() {
    let config = Config::parse("mouse=true\nnative_pen_touch=true\nnative_touchpad=true").unwrap();
    // Nothing native for touch, pen or touchpad; controller motion and touch with the helper.
    assert_eq!(capabilities_with(&config, || false), 0);
    assert_eq!(capabilities_with(&config, || true), 2);
    let off = Config::parse("controller=false").unwrap();
    assert_eq!(
        capabilities_with(&off, || panic!(
            "disabled controllers must not run codesign"
        )),
        0
    );
    let fallback = pointing_fallback();
    assert!(fallback.contains("mouse mode"));
    assert!(!fallback.contains("Experimental"));
    assert!(!fallback.contains("Pointer input isn't available"));
}

#[test]
fn relative_mouse_clamps_to_streamed_display_and_preserves_raw_deltas() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((1910.0, 500.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    // Moving past the right edge clamps cursor to 1919.0 while keeping the full raw delta +25.
    injector.apply(&Event::Relative { x: 25, y: -10 }).unwrap();
    let events = sink.take_events();
    assert_eq!(
        events,
        vec![PostedEvent::MouseMove {
            kind: MouseMoveKind::Moved,
            button: 0,
            position: (1919.0, 490.0),
            delta: (25, -10),
            click_state: 0,
            flags: 0,
        }]
    );

    // Simulate a game capturing/disassociating the pointer (cursor stays pinned at (960, 540)).
    let now = Instant::now();
    set_test_clock(now);
    sink.set_cursor((960.0, 540.0));
    sink.set_pinned(true);
    injector.apply(&Event::Relative { x: 14, y: -7 }).unwrap();
    // Advance past the 20 ms lag window so the backend re-syncs to the game's pinned cursor.
    set_test_clock(now + Duration::from_millis(30));
    injector.apply(&Event::Relative { x: -9, y: 12 }).unwrap();
    let events = sink.take_events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0],
        PostedEvent::MouseMove {
            kind: MouseMoveKind::Moved,
            button: 0,
            position: (974.0, 533.0),
            delta: (14, -7),
            click_state: 0,
            flags: 0,
        }
    );
    assert_eq!(
        events[1],
        PostedEvent::MouseMove {
            kind: MouseMoveKind::Moved,
            button: 0,
            position: (951.0, 552.0),
            delta: (-9, 12),
            click_state: 0,
            flags: 0,
        }
    );

    // At 1000 Hz (1 ms apart) while WindowServer hasn't updated cursor_location yet,
    // deltas accumulate smoothly instead of snapping back to the stale location.
    let burst = now + Duration::from_millis(100);
    set_test_clock(burst);
    sink.set_cursor((500.0, 500.0));
    sink.set_pinned(true);
    injector.apply(&Event::Relative { x: 5, y: 0 }).unwrap();
    set_test_clock(burst + Duration::from_millis(1));
    injector.apply(&Event::Relative { x: 6, y: 0 }).unwrap();
    // WindowServer catches up to the first posted position (505, 500) while we
    // already posted (511, 500): must NOT snap back to 505 and drop the +6 move!
    sink.set_cursor((505.0, 500.0));
    set_test_clock(burst + Duration::from_millis(2));
    injector.apply(&Event::Relative { x: 7, y: 0 }).unwrap();
    // External warp to an unrelated coordinate (960, 540) is adopted immediately.
    sink.set_cursor((960.0, 540.0));
    set_test_clock(burst + Duration::from_millis(3));
    injector.apply(&Event::Relative { x: 4, y: 0 }).unwrap();
    let events = sink.take_events();
    assert_eq!(events.len(), 4);
    match (&events[0], &events[1], &events[2], &events[3]) {
        (
            PostedEvent::MouseMove {
                position: p0,
                delta: d0,
                ..
            },
            PostedEvent::MouseMove {
                position: p1,
                delta: d1,
                ..
            },
            PostedEvent::MouseMove {
                position: p2,
                delta: d2,
                ..
            },
            PostedEvent::MouseMove {
                position: p3,
                delta: d3,
                ..
            },
        ) => {
            assert_eq!((*p0, *d0), ((505.0, 500.0), (5, 0)));
            assert_eq!((*p1, *d1), ((511.0, 500.0), (6, 0)));
            assert_eq!((*p2, *d2), ((518.0, 500.0), (7, 0)));
            assert_eq!((*p3, *d3), ((964.0, 540.0), (4, 0)));
        }
        other => panic!("unexpected events: {other:?}"),
    }

    // Absolute-then-relative (e.g. FirstPointer::bring centering the pointer)
    // must not snap back to the pre-move display while WindowServer catches up.
    let sink_abs = MockSink::new((-500.0, 300.0));
    sink_abs.set_pinned(true);
    let mut injector_abs = make_injector(
        "display-1",
        "",
        sink_abs.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    let t_abs = burst + Duration::from_millis(200);
    set_test_clock(t_abs);
    let abs_errors = injector_abs.apply_all(&[
        Event::Absolute {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        },
        Event::Relative { x: 10, y: 0 },
    ]);
    assert!(abs_errors.is_empty(), "{abs_errors:?}");
    set_test_clock(t_abs + Duration::from_millis(2));
    injector_abs
        .apply(&Event::Relative { x: 10, y: 0 })
        .unwrap();
    let abs_events = sink_abs.take_events();
    assert_eq!(abs_events.len(), 3);
    match (&abs_events[0], &abs_events[1], &abs_events[2]) {
        (
            PostedEvent::MouseMove { position: p0, .. },
            PostedEvent::MouseMove { position: p1, .. },
            PostedEvent::MouseMove { position: p2, .. },
        ) => {
            assert_eq!(*p1, (p0.0 + 10.0, p0.1));
            assert_eq!(*p2, (p0.0 + 20.0, p0.1));
        }
        other => panic!("unexpected events: {other:?}"),
    }
    clear_test_clock();
}

#[test]
fn absolute_then_click_lands_at_new_target_after_prior_move() {
    let _guard = lock_tests();
    let now = Instant::now();
    set_test_clock(now);

    let sink = MockSink::new((100.0, 100.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    injector.set_stream_size(1920, 1080);

    // Populate `posted_trail` with a prior relative move.
    injector.apply(&Event::Relative { x: 10, y: 5 }).unwrap();
    let _ = sink.take_events();

    // Local cursor moves elsewhere and WindowServer lags behind the next absolute move.
    sink.set_cursor((300.0, 400.0));
    sink.set_pinned(true);

    set_test_clock(now + Duration::from_millis(50));
    injector
        .apply(&Event::Absolute {
            x: 960,
            y: 540,
            width: 1920,
            height: 1080,
        })
        .unwrap();

    set_test_clock(now + Duration::from_millis(52));
    injector
        .apply(&Event::MouseButton {
            button: 1,
            down: true,
        })
        .unwrap();

    let events = sink.take_events();
    assert_eq!(events.len(), 2, "{events:?}");
    match (&events[0], &events[1]) {
        (
            PostedEvent::MouseMove {
                position: moved, ..
            },
            PostedEvent::MouseButton {
                position: clicked,
                down: true,
                ..
            },
        ) => {
            assert_eq!(
                *clicked, *moved,
                "click must land at the absolute target, not stale cursor"
            );
            assert!((clicked.0 - 960.0).abs() <= 1.0 && (clicked.1 - 540.0).abs() <= 1.0);
        }
        other => panic!("unexpected events: {other:?}"),
    }
    clear_test_clock();
}

#[test]
fn geometry_change_clears_posted_trail_and_game_warp_resyncs() {
    let _guard = lock_tests();
    let now = Instant::now();
    set_test_clock(now);

    // 1. Game warping cursor back to center on every move must not run away.
    let sink = MockSink::new((960.0, 540.0));
    sink.set_pinned(true);
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    for step in 0..10u64 {
        set_test_clock(now + Duration::from_millis(step * 2));
        injector.apply(&Event::Relative { x: 10, y: 0 }).unwrap();
    }
    let events = sink.take_events();
    let max_x = events
        .iter()
        .filter_map(|e| match e {
            PostedEvent::MouseMove { position, .. } => Some(position.0),
            _ => None,
        })
        .fold(0.0f64, f64::max);
    assert!(
        max_x <= 1010.0,
        "game-centered pointer must resync instead of running away: max_x={max_x}, events={events:?}"
    );

    // 2. Display geometry change clears stale trail so new display coordinates adopt immediately.
    let t_geom = now + Duration::from_millis(100);
    set_test_clock(t_geom);
    let sink2 = MockSink::new((500.0, 500.0));
    sink2.set_pinned(true);
    let mut injector2 = make_injector(
        "display-1",
        "",
        sink2.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    injector2.apply(&Event::Relative { x: 10, y: 0 }).unwrap();
    let _ = sink2.take_events();
    // Geometry updates to a new rect; stale (500, 500) must no longer suppress live resync.
    injector2.backend.set_geometry(
        Rect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        },
        Rect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        },
    );
    set_test_clock(t_geom + Duration::from_millis(2));
    injector2.apply(&Event::Relative { x: 5, y: 0 }).unwrap();
    let geom_events = sink2.take_events();
    assert_eq!(geom_events.len(), 1);
    match &geom_events[0] {
        PostedEvent::MouseMove { position, .. } => {
            assert_eq!(
                *position,
                (505.0, 500.0),
                "geometry change must clear stale posted_trail"
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }
    clear_test_clock();
}

#[test]
fn absolute_mouse_maps_hidpi_pixels_to_display_points_and_handles_negative_origin_and_letterbox() {
    let _guard = lock_tests();
    clear_test_clock();

    // 1. HiDPI Retina display: 3840x2160 stream pixels onto 1920x1080 CoreGraphics points.
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    injector.set_stream_size(3840, 2160);
    injector
        .apply(&Event::Absolute {
            x: 1920,
            y: 1080,
            width: 3840,
            height: 2160,
        })
        .unwrap();
    injector
        .apply(&Event::Absolute {
            x: 3840,
            y: 2160,
            width: 3840,
            height: 2160,
        })
        .unwrap();
    let events = sink.take_events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0],
        PostedEvent::MouseMove {
            kind: MouseMoveKind::Moved,
            button: 0,
            position: (960.0, 540.0),
            delta: (0, 0),
            click_state: 0,
            flags: 0,
        }
    );
    assert_eq!(
        events[1],
        PostedEvent::MouseMove {
            kind: MouseMoveKind::Moved,
            button: 0,
            position: (1919.0, 1079.0),
            delta: (0, 0),
            click_state: 0,
            flags: 0,
        }
    );

    // 2. Secondary display with negative origin (`display-2`: -1440..0, 100..1000).
    let sink2 = MockSink::new((0.0, 0.0));
    let mut injector2 = make_injector(
        "display-2",
        "",
        sink2.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    injector2
        .apply(&Event::Absolute {
            x: 0,
            y: 0,
            width: 1440,
            height: 900,
        })
        .unwrap();
    injector2
        .apply(&Event::Absolute {
            x: 1440,
            y: 900,
            width: 1440,
            height: 900,
        })
        .unwrap();
    let events2 = sink2.take_events();
    assert_eq!(
        events2,
        vec![
            PostedEvent::MouseMove {
                kind: MouseMoveKind::Moved,
                button: 0,
                position: (-1440.0, 100.0),
                delta: (0, 0),
                click_state: 0,
                flags: 0,
            },
            PostedEvent::MouseMove {
                kind: MouseMoveKind::Moved,
                button: 0,
                position: (-1.0, 999.0),
                delta: (0, 0),
                click_state: 0,
                flags: 0,
            },
        ]
    );

    // 3. Letterboxed 16:10 Retina display (1512x982 pts) inside a 16:9 1920x1080 stream:
    // clicking in the left black pillarbox bar clamps to x = 0 on the display.
    let sink3 = MockSink::new((0.0, 0.0));
    let mut injector3 = make_injector(
        "display-10",
        "",
        sink3.clone(),
        retina_16_10_display,
        Duration::from_millis(500),
    );
    injector3.set_stream_size(1920, 1080);
    injector3
        .apply(&Event::Absolute {
            x: 10,
            y: 540,
            width: 1920,
            height: 1080,
        })
        .unwrap();
    let events3 = sink3.take_events();
    assert_eq!(
        events3,
        vec![PostedEvent::MouseMove {
            kind: MouseMoveKind::Moved,
            button: 0,
            position: (0.0, 491.0),
            delta: (0, 0),
            click_state: 0,
            flags: 0,
        }]
    );
}

#[test]
fn all_five_mouse_buttons_emit_proper_drag_and_button_numbers() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((200.0, 200.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    // Verify Moonlight button -> CG button mapping and drag event kind for all 5 buttons.
    for (ml_btn, cg_btn, drag_kind) in [
        (1u8, 0u32, MouseMoveKind::LeftDragged),
        (3, 1, MouseMoveKind::RightDragged),
        (2, 2, MouseMoveKind::OtherDragged),
        (4, 3, MouseMoveKind::OtherDragged),
        (5, 4, MouseMoveKind::OtherDragged),
    ] {
        let errors = injector.apply_all(&[
            Event::MouseButton {
                button: ml_btn,
                down: true,
            },
            Event::Relative { x: 10, y: 0 },
            Event::MouseButton {
                button: ml_btn,
                down: false,
            },
        ]);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        let events = sink.take_events();
        assert_eq!(events.len(), 3, "button {ml_btn}");
        let down_num = match &events[0] {
            PostedEvent::MouseButton {
                button,
                down,
                click_state,
                event_number,
                ..
            } => {
                assert_eq!(*button, cg_btn);
                assert!(*down);
                assert_eq!(*click_state, 1);
                *event_number
            }
            other => panic!("expected MouseButton down, got {other:?}"),
        };
        match &events[1] {
            PostedEvent::MouseMove {
                kind,
                button,
                delta,
                click_state,
                ..
            } => {
                assert_eq!(*kind, drag_kind);
                assert_eq!(*button, cg_btn);
                assert_eq!(*delta, (10, 0));
                assert_eq!(*click_state, 1);
            }
            other => panic!("expected MouseMove drag, got {other:?}"),
        }
        match &events[2] {
            PostedEvent::MouseButton {
                button,
                down,
                click_state,
                event_number,
                ..
            } => {
                assert_eq!(*button, cg_btn);
                assert!(!*down);
                assert_eq!(*click_state, 1);
                assert_eq!(*event_number, down_num);
            }
            other => panic!("expected MouseButton up, got {other:?}"),
        }
    }

    // Holding Right + Left prioritizes LeftDragged, then releasing Left reverts to RightDragged.
    assert!(
        injector
            .apply_all(&[
                Event::MouseButton {
                    button: 3,
                    down: true,
                },
                Event::MouseButton {
                    button: 1,
                    down: true,
                },
                Event::Relative { x: 2, y: 0 },
                Event::MouseButton {
                    button: 1,
                    down: false,
                },
                Event::Relative { x: 2, y: 0 },
                Event::MouseButton {
                    button: 3,
                    down: false,
                },
                Event::Relative { x: 2, y: 0 },
            ])
            .is_empty()
    );
    let moves: Vec<_> = sink
        .take_events()
        .into_iter()
        .filter_map(|e| match e {
            PostedEvent::MouseMove { kind, button, .. } => Some((kind, button)),
            _ => None,
        })
        .collect();
    assert_eq!(
        moves,
        vec![
            (MouseMoveKind::LeftDragged, 0),
            (MouseMoveKind::RightDragged, 1),
            (MouseMoveKind::Moved, 0),
        ]
    );
}

#[test]
fn click_counts_increment_within_double_click_interval_and_reset_on_timeout_slop_or_button_change()
{
    let _guard = lock_tests();
    let t0 = Instant::now();
    set_test_clock(t0);
    let sink = MockSink::new((300.0, 300.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(400),
    );

    let click_at = |inj: &mut Injector, button: u8, at: Instant| {
        set_test_clock(at);
        assert!(
            inj.apply_all(&[
                Event::MouseButton { button, down: true },
                Event::MouseButton {
                    button,
                    down: false,
                },
            ])
            .is_empty()
        );
    };

    // Click 1, 2, 3 within 400 ms -> click_state 1, 2, 3 (matching on down and up).
    click_at(&mut injector, 1, t0);
    click_at(&mut injector, 1, t0 + Duration::from_millis(150));
    click_at(&mut injector, 1, t0 + Duration::from_millis(300));
    // Wait past 400 ms -> resets to 1.
    click_at(&mut injector, 1, t0 + Duration::from_millis(800));
    // Move past 5 pt slop -> resets to 1 even within 400 ms.
    set_test_clock(t0 + Duration::from_millis(850));
    injector.apply(&Event::Relative { x: 20, y: 0 }).unwrap();
    click_at(&mut injector, 1, t0 + Duration::from_millis(900));
    // Different button within 400 ms -> resets to 1.
    click_at(&mut injector, 3, t0 + Duration::from_millis(950));

    let states: Vec<(u32, bool, i64)> = sink
        .take_events()
        .into_iter()
        .filter_map(|e| match e {
            PostedEvent::MouseButton {
                button,
                down,
                click_state,
                ..
            } => Some((button, down, click_state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        vec![
            (0, true, 1),
            (0, false, 1),
            (0, true, 2),
            (0, false, 2),
            (0, true, 3),
            (0, false, 3),
            (0, true, 1),
            (0, false, 1),
            (0, true, 1),
            (0, false, 1),
            (1, true, 1),
            (1, false, 1),
        ]
    );
    clear_test_clock();
}

#[test]
fn scroll_wheel_handles_vertical_horizontal_signs_high_res_and_discrete_lines() {
    let _guard = lock_tests();
    clear_test_clock();

    // High-resolution continuous pixel scrolling (default).
    let sink = MockSink::new((100.0, 100.0));
    let mut injector = make_injector(
        "display-1",
        "high_resolution_scrolling=true",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    // Hold Command while scrolling to verify flags propagate to scroll events.
    injector.apply(&key_event(0x5B, true)).unwrap();
    let _ = sink.take_events();
    assert!(
        injector
            .apply_all(&[
                // Two small 2-unit ticks accumulate to 4 units = 1 pixel (30 px per 120 units).
                Event::Scroll {
                    amount: 2,
                    horizontal: false,
                },
                Event::Scroll {
                    amount: 2,
                    horizontal: false,
                },
                // Full downward notch = -30 px.
                Event::Scroll {
                    amount: -120,
                    horizontal: false,
                },
                // Horizontal right (+120 in Moonlight/Windows) -> negative in CoreGraphics (-30).
                Event::Scroll {
                    amount: 120,
                    horizontal: true,
                },
                // Horizontal left (-60 in Moonlight/Windows) -> positive in CoreGraphics (+15).
                Event::Scroll {
                    amount: -60,
                    horizontal: true,
                },
            ])
            .is_empty()
    );
    let cmd_flags = CGEventFlags::MaskCommand.bits() | NX_DEVICE_LCMD_MASK;
    assert_eq!(
        sink.take_events(),
        vec![
            PostedEvent::Scroll {
                continuous: true,
                vertical: 1,
                horizontal: 0,
                flags: cmd_flags,
            },
            PostedEvent::Scroll {
                continuous: true,
                vertical: -30,
                horizontal: 0,
                flags: cmd_flags,
            },
            PostedEvent::Scroll {
                continuous: true,
                vertical: 0,
                horizontal: -30,
                flags: cmd_flags,
            },
            PostedEvent::Scroll {
                continuous: true,
                vertical: 0,
                horizontal: 15,
                flags: cmd_flags,
            },
        ]
    );
    injector.release_all();

    // Discrete line scrolling (`high_resolution_scrolling=false`).
    let sink2 = MockSink::new((100.0, 100.0));
    let mut injector2 = make_injector(
        "display-1",
        "high_resolution_scrolling=false",
        sink2.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    assert!(
        injector2
            .apply_all(&[
                Event::Scroll {
                    amount: 60,
                    horizontal: false,
                },
                Event::Scroll {
                    amount: 60,
                    horizontal: false,
                },
                Event::Scroll {
                    amount: 120,
                    horizontal: true,
                },
            ])
            .is_empty()
    );
    assert_eq!(
        sink2.take_events(),
        vec![
            PostedEvent::Scroll {
                continuous: false,
                vertical: 3,
                horizontal: 0,
                flags: 0,
            },
            PostedEvent::Scroll {
                continuous: false,
                vertical: 0,
                horizontal: -3,
                flags: 0,
            },
        ]
    );
}

#[test]
fn non_normalized_keys_and_synthetic_modifiers_work_end_to_end() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "always_send_scancodes=false",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    // Non-normalized key (flags=1) with always_send_scancodes=false uses Key::Virtual -> vk_to_mac,
    // and client-reported Shift modifier bit wraps the press with FlagsChanged down/up.
    let lshift = CGEventFlags::MaskShift.bits() | NX_DEVICE_LSHIFT_MASK;
    assert!(
        injector
            .apply_all(&[
                Event::Keyboard {
                    key: 0x41,
                    modifiers: 0x01,
                    flags: 1,
                    down: true,
                },
                Event::Keyboard {
                    key: 0x41,
                    modifiers: 0x01,
                    flags: 1,
                    down: false,
                },
            ])
            .is_empty()
    );
    assert_eq!(
        sink.take_events(),
        vec![
            PostedEvent::FlagsChanged {
                keycode: KVK_SHIFT,
                down: true,
                flags: lshift,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: true,
                autorepeat: false,
                flags: lshift,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_SHIFT,
                down: false,
                flags: 0,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: false,
                autorepeat: false,
                flags: 0,
            },
        ]
    );
}

#[test]
fn windows_virtual_keys_map_to_macos_keycodes_by_position() {
    let cases: &[(u16, bool, u16)] = &[
        (0x08, false, KVK_DELETE),
        (0x09, false, 0x30), // Tab
        (0x0D, false, KVK_RETURN),
        (0x0D, true, KVK_ANSI_KEYPAD_ENTER),
        (0x10, false, KVK_SHIFT),
        (0xA0, false, KVK_SHIFT),
        (0xA1, false, KVK_RIGHT_SHIFT),
        (0x11, false, KVK_CONTROL),
        (0xA2, false, KVK_CONTROL),
        (0xA3, true, KVK_RIGHT_CONTROL),
        (0x12, false, KVK_OPTION),
        (0xA4, false, KVK_OPTION),
        (0xA5, true, KVK_RIGHT_OPTION),
        (0x13, false, KVK_F15), // Pause
        (0x14, false, KVK_CAPS_LOCK),
        (0x1B, false, KVK_ESCAPE),
        (0x20, false, KVK_SPACE),
        (0x21, true, KVK_PAGE_UP),
        (0x24, true, KVK_HOME),
        (0x25, true, KVK_LEFT_ARROW),
        (0x26, true, KVK_UP_ARROW),
        (0x2C, true, KVK_F13),  // PrintScreen
        (0x2D, true, KVK_HELP), // Insert
        (0x2E, true, KVK_FORWARD_DELETE),
        (0x30, false, KVK_ANSI_0),
        (0x41, false, KVK_ANSI_A),
        (0x5A, false, KVK_ANSI_Z),
        (0x5B, true, KVK_COMMAND),       // LWin -> LCommand
        (0x5C, true, KVK_RIGHT_COMMAND), // RWin -> RCommand
        (0x5D, true, KVK_CONTEXTUAL_MENU),
        (0x65, false, KVK_ANSI_KEYPAD_5),
        (0x70, false, KVK_F1),
        (0x7B, false, KVK_F12),
        (0x7C, false, KVK_F13),
        (0x83, false, KVK_F20),
        (0x90, true, KVK_ANSI_KEYPAD_CLEAR),
        (0x91, false, KVK_F14), // Scroll Lock
        (0xAD, true, KVK_MUTE),
        (0xAE, true, KVK_VOLUME_DOWN),
        (0xAF, true, KVK_VOLUME_UP),
        (0xBD, false, KVK_ANSI_MINUS),
        (0xC1, false, KVK_JIS_UNDERSCORE),
        (0xC2, false, KVK_JIS_KEYPAD_COMMA),
        (0xE2, false, KVK_ISO_SECTION),
        (0x15, false, KVK_JIS_KANA),
        (0x19, false, KVK_JIS_EISU),
    ];
    for &(vk, ext, expected) in cases {
        assert_eq!(
            vk_to_mac(vk, ext),
            Some(expected),
            "VK 0x{vk:02X} ext={ext}"
        );
    }
    // Every US letter and digit maps via both `Key::Virtual` and `Key::Scan(SCANCODES[vk])`.
    for vk in (0x30u16..=0x39).chain(0x41..=0x5A) {
        let scan = u16::from(crate::keylayout::SCANCODES[usize::from(vk)]);
        assert_eq!(
            mac_keycode(Key::Scan(scan), false),
            mac_keycode(Key::Virtual(vk), false),
            "VK 0x{vk:02X} scan 0x{scan:02X}"
        );
    }
    assert_eq!(mac_keycode(Key::Scan(0x7D), false), Some(KVK_JIS_YEN));
}

#[test]
fn modifiers_emit_flags_changed_distinguish_left_right_and_carry_onto_all_events() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((100.0, 100.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    let lshift = CGEventFlags::MaskShift.bits() | NX_DEVICE_LSHIFT_MASK;
    let both_shift = CGEventFlags::MaskShift.bits() | NX_DEVICE_LSHIFT_MASK | NX_DEVICE_RSHIFT_MASK;
    let rshift = CGEventFlags::MaskShift.bits() | NX_DEVICE_RSHIFT_MASK;

    // Overlapping Left + Right Shift keeps MaskShift until both are released.
    assert!(
        injector
            .apply_all(&[
                key_event(0xA0, true),  // LShift down
                key_event(0xA1, true),  // RShift down
                key_event(0x41, true),  // 'A' down
                key_event(0x41, false), // 'A' up
                key_event(0xA0, false), // LShift up (RShift still held!)
                Event::MouseButton {
                    button: 1,
                    down: true,
                },
                Event::MouseButton {
                    button: 1,
                    down: false,
                },
                key_event(0xA1, false), // RShift up
            ])
            .is_empty()
    );
    let events = sink.take_events();
    assert_eq!(
        events,
        vec![
            PostedEvent::FlagsChanged {
                keycode: KVK_SHIFT,
                down: true,
                flags: lshift,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_RIGHT_SHIFT,
                down: true,
                flags: both_shift,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: true,
                autorepeat: false,
                flags: both_shift,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: false,
                autorepeat: false,
                flags: both_shift,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_SHIFT,
                down: false,
                flags: rshift,
            },
            PostedEvent::MouseButton {
                button: 0,
                down: true,
                position: (100.0, 100.0),
                click_state: 1,
                event_number: 1,
                flags: rshift,
            },
            PostedEvent::MouseButton {
                button: 0,
                down: false,
                position: (100.0, 100.0),
                click_state: 1,
                event_number: 1,
                flags: rshift,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_RIGHT_SHIFT,
                down: false,
                flags: 0,
            },
        ]
    );

    // Win -> Command, Alt -> Option, Ctrl -> Control (both left and right).
    for (vk, expected_code, expected_flags) in [
        (
            0x5B,
            KVK_COMMAND,
            CGEventFlags::MaskCommand.bits() | NX_DEVICE_LCMD_MASK,
        ),
        (
            0x5C,
            KVK_RIGHT_COMMAND,
            CGEventFlags::MaskCommand.bits() | NX_DEVICE_RCMD_MASK,
        ),
        (
            0xA4,
            KVK_OPTION,
            CGEventFlags::MaskAlternate.bits() | NX_DEVICE_LALT_MASK,
        ),
        (
            0xA5,
            KVK_RIGHT_OPTION,
            CGEventFlags::MaskAlternate.bits() | NX_DEVICE_RALT_MASK,
        ),
        (
            0xA2,
            KVK_CONTROL,
            CGEventFlags::MaskControl.bits() | NX_DEVICE_LCTL_MASK,
        ),
        (
            0xA3,
            KVK_RIGHT_CONTROL,
            CGEventFlags::MaskControl.bits() | NX_DEVICE_RCTL_MASK,
        ),
    ] {
        assert!(
            injector
                .apply_all(&[key_event(vk, true), key_event(vk, false)])
                .is_empty()
        );
        assert_eq!(
            sink.take_events(),
            vec![
                PostedEvent::FlagsChanged {
                    keycode: expected_code,
                    down: true,
                    flags: expected_flags,
                },
                PostedEvent::FlagsChanged {
                    keycode: expected_code,
                    down: false,
                    flags: 0,
                },
            ],
            "VK 0x{vk:02X}"
        );
    }

    // Arrow key carries MaskNumericPad | MaskSecondaryFn; F1 carries MaskSecondaryFn.
    assert!(
        injector
            .apply_all(&[
                key_event(0x25, true),
                key_event(0x25, false),
                key_event(0x70, true),
                key_event(0x70, false),
            ])
            .is_empty()
    );
    let nav = sink.take_events();
    let arrow_flags = CGEventFlags::MaskNumericPad.bits() | CGEventFlags::MaskSecondaryFn.bits();
    assert_eq!(
        nav[0],
        PostedEvent::Key {
            keycode: KVK_LEFT_ARROW,
            down: true,
            autorepeat: false,
            flags: arrow_flags,
        }
    );
    assert_eq!(
        nav[2],
        PostedEvent::Key {
            keycode: KVK_F1,
            down: true,
            autorepeat: false,
            flags: CGEventFlags::MaskSecondaryFn.bits(),
        }
    );
}

#[test]
fn caps_lock_toggles_on_press_only_and_sets_alpha_shift_flag() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    let alpha = CGEventFlags::MaskAlphaShift.bits();

    assert!(
        injector
            .apply_all(&[
                key_event(0x14, true),  // CapsLock down -> ON
                key_event(0x14, false), // CapsLock up -> stays ON
                key_event(0x41, true),  // 'A' sees MaskAlphaShift
                key_event(0x41, false),
                key_event(0x14, true),  // CapsLock down -> OFF
                key_event(0x14, false), // CapsLock up -> stays OFF
                key_event(0x41, true),  // 'A' sees flags = 0
                key_event(0x41, false),
            ])
            .is_empty()
    );
    assert_eq!(
        sink.take_events(),
        vec![
            PostedEvent::FlagsChanged {
                keycode: KVK_CAPS_LOCK,
                down: true,
                flags: alpha,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_CAPS_LOCK,
                down: false,
                flags: alpha,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: true,
                autorepeat: false,
                flags: alpha,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: false,
                autorepeat: false,
                flags: alpha,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_CAPS_LOCK,
                down: true,
                flags: 0,
            },
            PostedEvent::FlagsChanged {
                keycode: KVK_CAPS_LOCK,
                down: false,
                flags: 0,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: true,
                autorepeat: false,
                flags: 0,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: false,
                autorepeat: false,
                flags: 0,
            },
        ]
    );
}

#[test]
fn a_held_caps_lock_switches_once() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "key_repeat_delay=15\nkey_repeat_frequency=100",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    injector.apply(&key_event(0x14, true)).unwrap();
    assert!(injector.next_due().is_none(), "nothing repeats");
    // A client that repeats the key itself.
    injector.apply(&key_event(0x14, true)).unwrap();
    injector.apply(&key_event(0x14, false)).unwrap();
    let flags = CGEventFlags::MaskAlphaShift.bits();
    let event = |down| PostedEvent::FlagsChanged {
        keycode: KVK_CAPS_LOCK,
        down,
        flags,
    };
    assert_eq!(sink.take_events(), vec![event(true), event(false)]);
}

#[test]
fn key_repeat_fires_with_autorepeat_flag_and_cancels_on_suspend_or_release() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "key_repeat_delay=15\nkey_repeat_frequency=100",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    injector.apply(&key_event(0x41, true)).unwrap();
    assert!(injector.next_due().is_some());
    std::thread::sleep(Duration::from_millis(25));
    injector.due().unwrap();

    let events = sink.take_events();
    assert_eq!(
        events,
        vec![
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: true,
                autorepeat: false,
                flags: 0,
            },
            PostedEvent::Key {
                keycode: KVK_ANSI_A,
                down: true,
                autorepeat: true,
                flags: 0,
            },
        ]
    );

    // Quick Suspend (`flush_suspended`) clears pending repeats so `next_due()` never spins.
    injector.flush_suspended().unwrap();
    assert!(injector.next_due().is_none());
    injector.due().unwrap();
    assert!(sink.take_events().is_empty());

    // Releasing the key emits KeyUp.
    injector.apply(&key_event(0x41, false)).unwrap();
    assert_eq!(
        sink.take_events(),
        vec![PostedEvent::Key {
            keycode: KVK_ANSI_A,
            down: false,
            autorepeat: false,
            flags: 0,
        }]
    );
}

#[test]
fn unicode_text_delivers_bmp_and_surrogate_pair_characters() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    injector.apply(&Event::Text("é🚀".into())).unwrap();
    assert_eq!(
        sink.take_events(),
        vec![
            PostedEvent::Unicode {
                units: [0x00E9, 0],
                len: 1,
                down: true,
            },
            PostedEvent::Unicode {
                units: [0x00E9, 0],
                len: 1,
                down: false,
            },
            PostedEvent::Unicode {
                units: [0xD83D, 0xDE80],
                len: 2,
                down: true,
            },
            PostedEvent::Unicode {
                units: [0xD83D, 0xDE80],
                len: 2,
                down: false,
            },
        ]
    );
}

#[test]
fn releasing_on_stream_end_and_drop_releases_all_keys_modifiers_and_buttons() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((100.0, 100.0));
    {
        let mut injector = make_injector(
            "display-1",
            "",
            sink.clone(),
            dual_displays,
            Duration::from_millis(500),
        );
        assert!(
            injector
                .apply_all(&[
                    key_event(0x5B, true), // Command
                    key_event(0x41, true), // A
                    Event::MouseButton {
                        button: 1,
                        down: true,
                    },
                    Event::MouseButton {
                        button: 4,
                        down: true,
                    },
                ])
                .is_empty()
        );
        let _ = sink.take_events();
        // Dropping `injector` must release every held key, modifier, and button.
    }
    let released = sink.take_events();
    assert!(released.iter().any(|e| matches!(
        e,
        PostedEvent::Key {
            keycode: KVK_ANSI_A,
            down: false,
            ..
        }
    )));
    assert!(released.iter().any(|e| matches!(
        e,
        PostedEvent::FlagsChanged {
            keycode: KVK_COMMAND,
            down: false,
            flags: 0,
        }
    )));
    assert!(released.iter().any(|e| matches!(
        e,
        PostedEvent::MouseButton {
            button: 0,
            down: false,
            ..
        }
    )));
    assert!(released.iter().any(|e| matches!(
        e,
        PostedEvent::MouseButton {
            button: 3,
            down: false,
            ..
        }
    )));

    // `release_mouse` releases only mouse buttons while preserving held keys and modifiers.
    let sink2 = MockSink::new((100.0, 100.0));
    let mut injector2 = make_injector(
        "display-1",
        "",
        sink2.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    assert!(
        injector2
            .apply_all(&[
                key_event(0xA0, true),
                key_event(0x41, true),
                Event::MouseButton {
                    button: 1,
                    down: true,
                },
            ])
            .is_empty()
    );
    let _ = sink2.take_events();
    injector2.release_mouse();
    let after_mouse_release = sink2.take_events();
    assert_eq!(after_mouse_release.len(), 1);
    assert!(matches!(
        after_mouse_release[0],
        PostedEvent::MouseButton {
            button: 0,
            down: false,
            ..
        }
    ));
    // Releasing keyboard + mouse releases both the held key and Left Shift modifier.
    injector2.release_keyboard_mouse();
    let after_kbd_release = sink2.take_events();
    assert!(after_kbd_release.iter().any(|e| matches!(
        e,
        PostedEvent::Key {
            keycode: KVK_ANSI_A,
            down: false,
            ..
        }
    )));
    assert!(after_kbd_release.iter().any(|e| matches!(
        e,
        PostedEvent::FlagsChanged {
            keycode: KVK_SHIFT,
            down: false,
            flags: 0,
        }
    )));
}

#[test]
fn os_cursor_and_pointer_in_stream_follow_display_geometry_and_visibility() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((960.0, 540.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    injector.set_stream_size(3840, 2160);

    let pt = injector.pointer_in_stream().unwrap();
    assert!((pt.0 - 0.5).abs() < 1e-3 && (pt.1 - 0.5).abs() < 1e-3);

    let reading = injector.os_cursor().unwrap();
    assert!(reading.showing);
    let pos = reading.position.unwrap();
    assert!((pos.0 - 0.5).abs() < 1e-3 && (pos.1 - 0.5).abs() < 1e-3);
    assert_eq!(reading.clip, None);

    // Hidden cursor still reports showing=false.
    sink.set_visible(false);
    assert!(!injector.os_cursor().unwrap().showing);

    // Cursor moved onto secondary display (-500, 500) is off display-1 -> None.
    sink.set_cursor((-500.0, 500.0));
    assert_eq!(injector.pointer_in_stream(), None);
    assert_eq!(injector.os_cursor().unwrap().position, None);
    assert_eq!(injector.pointer_elsewhere(), Some(true));
    sink.shared.lock().unwrap().person = true;
    assert_eq!(injector.pointer_elsewhere(), None, "it is in use there");

    // While resizing (`hold_positions(true)`), `os_cursor` returns None.
    sink.set_cursor((960.0, 540.0));
    injector.hold_positions(true);
    assert_eq!(injector.os_cursor(), None);
    assert_eq!(injector.pointer_elsewhere(), None);
    injector.hold_positions(false);
    wait_for_lookup(&mut injector);
    assert!(injector.os_cursor().is_some());
    assert_eq!(injector.pointer_elsewhere(), Some(false), "whoever uses it");
}

#[test]
fn set_output_switches_display_mapping_and_clamping_while_streaming() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((500.0, 500.0));
    let mut injector = make_injector(
        "display-1",
        "",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    // Switch live to display-2 (-1440..0, 100..1000).
    injector.set_output("display-2");
    wait_for_lookup(&mut injector);

    // Relative motion immediately clamps into display-2's bounds.
    injector.apply(&Event::Relative { x: 1, y: 0 }).unwrap();
    match &sink.take_events()[0] {
        PostedEvent::MouseMove { position, .. } => {
            assert_eq!(*position, (-1.0, 500.0));
        }
        other => panic!("expected clamped relative move, got {other:?}"),
    }

    // Absolute move maps onto display-2.
    injector
        .apply(&Event::Absolute {
            x: 0,
            y: 0,
            width: 1440,
            height: 900,
        })
        .unwrap();
    match &sink.take_events()[0] {
        PostedEvent::MouseMove { position, .. } => {
            assert_eq!(*position, (-1440.0, 100.0));
        }
        other => panic!("expected absolute move on display-2, got {other:?}"),
    }

    // Display id parsing accepts `display-<id>`, `cg:<id>`, and bare `<id>`.
    assert_eq!(parse_display_id("display-42"), Some(42));
    assert_eq!(parse_display_id("cg:42"), Some(42));
    assert_eq!(parse_display_id("42"), Some(42));
    let geom = resolve_output_geometry("", dual_displays).unwrap();
    assert_eq!(
        (
            geom.display.left,
            geom.display.top,
            geom.display.right,
            geom.display.bottom
        ),
        (0, 0, 1920, 1080)
    );
    assert_eq!(
        (
            geom.screen.left,
            geom.screen.top,
            geom.screen.right,
            geom.screen.bottom
        ),
        (-1440, 0, 1920, 1080)
    );
}

#[test]
fn touch_and_pen_refuse_plainly_unless_shared_touch_profile_translates_to_mouse() {
    let _guard = lock_tests();
    clear_test_clock();
    let sink = MockSink::new((0.0, 0.0));
    let mut injector = make_injector(
        "display-1",
        "touch_mode=client",
        sink.clone(),
        dual_displays,
        Duration::from_millis(500),
    );

    let touch = Event::Touch {
        event: 1,
        id: 1,
        x: 0.5,
        y: 0.5,
        pressure: 0.5,
        major: 0.0,
        minor: 0.0,
        rotation: u16::MAX,
    };
    let pen = Event::Pen {
        event: 1,
        tool: 1,
        buttons: 0,
        x: 0.5,
        y: 0.5,
        pressure: 0.5,
        rotation: u16::MAX,
        tilt: u8::MAX,
        roll: u16::MAX,
    };
    let touch_err = injector.apply(&touch).unwrap_err().to_string();
    let pen_err = injector.apply(&pen).unwrap_err().to_string();
    assert!(touch_err.contains("Native touch input isn't available on macOS"));
    assert!(pen_err.contains("Native pen input isn't available on macOS"));
    assert!(sink.take_events().is_empty());

    // With shared `touch_mode=mouse`, single-finger touch translates to mouse move + left down/up.
    let sink2 = MockSink::new((0.0, 0.0));
    let mut injector2 = make_injector(
        "display-1",
        "touch_mode=mouse",
        sink2.clone(),
        dual_displays,
        Duration::from_millis(500),
    );
    let touch_up = Event::Touch {
        event: 2,
        id: 1,
        x: 0.5,
        y: 0.5,
        pressure: 0.0,
        major: 0.0,
        minor: 0.0,
        rotation: u16::MAX,
    };
    assert!(injector2.apply_all(&[touch, touch_up]).is_empty());
    let events = sink2.take_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PostedEvent::MouseMove { .. }))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        PostedEvent::MouseButton {
            button: 0,
            down: true,
            ..
        }
    )));
    // Wait for deferred absolute left-button release (2 ms) and verify it releases cleanly.
    std::thread::sleep(Duration::from_millis(5));
    injector2.flush_suspended().unwrap();
    assert!(sink2.take_events().iter().any(|e| matches!(
        e,
        PostedEvent::MouseButton {
            button: 0,
            down: false,
            ..
        }
    )));
}

#[test]
fn cg_event_builder_populates_coregraphics_fields_without_posting() {
    // Constructs real `CGEvent` objects in memory and reads every field back; NEVER calls post().
    let sink = CgEventSink::open().expect("CGEventSource::new(Private) must succeed");

    for down in [true, false] {
        let media = sink
            .build_cg_event(&PostedEvent::Media { key: 16, down })
            .unwrap();
        assert_eq!(CGEvent::r#type(Some(&media)).0, 14);
    }

    // 1. Relative MouseMove with raw delta fields and flags.
    let flags = CGEventFlags::MaskCommand.bits() | NX_DEVICE_LCMD_MASK;
    let mv = sink
        .build_cg_event(&PostedEvent::MouseMove {
            kind: MouseMoveKind::LeftDragged,
            button: 0,
            position: (320.0, 240.0),
            delta: (17, -9),
            click_state: 2,
            flags,
        })
        .unwrap();
    assert_eq!(CGEvent::r#type(Some(&mv)), CGEventType::LeftMouseDragged);
    let loc = CGEvent::location(Some(&mv));
    assert_eq!((loc.x, loc.y), (320.0, 240.0));
    assert_eq!(
        CGEvent::integer_value_field(Some(&mv), CGEventField::MouseEventDeltaX),
        17
    );
    assert_eq!(
        CGEvent::integer_value_field(Some(&mv), CGEventField::MouseEventDeltaY),
        -9
    );
    assert_eq!(
        CGEvent::double_value_field(Some(&mv), CGEventField::EventUnacceleratedPointerMovementX),
        17.0
    );
    assert_eq!(
        CGEvent::double_value_field(Some(&mv), CGEventField::EventUnacceleratedPointerMovementY),
        -9.0
    );
    assert_eq!(
        CGEvent::integer_value_field(Some(&mv), CGEventField::MouseEventClickState),
        2
    );
    assert_eq!(CGEvent::flags(Some(&mv)).bits(), flags);

    // 2. Back button (CG button 3) -> OtherMouseDown with MouseEventButtonNumber = 3.
    let back = sink
        .build_cg_event(&PostedEvent::MouseButton {
            button: 3,
            down: true,
            position: (100.0, 200.0),
            click_state: 1,
            event_number: 42,
            flags: 0,
        })
        .unwrap();
    assert_eq!(CGEvent::r#type(Some(&back)), CGEventType::OtherMouseDown);
    assert_eq!(
        CGEvent::integer_value_field(Some(&back), CGEventField::MouseEventButtonNumber),
        3
    );
    assert_eq!(
        CGEvent::integer_value_field(Some(&back), CGEventField::MouseEventNumber),
        42
    );

    // 3. Continuous horizontal scroll wheel.
    let scroll = sink
        .build_cg_event(&PostedEvent::Scroll {
            continuous: true,
            vertical: 0,
            horizontal: -30,
            flags: 0,
        })
        .unwrap();
    assert_eq!(CGEvent::r#type(Some(&scroll)), CGEventType::ScrollWheel);
    assert_ne!(
        CGEvent::integer_value_field(Some(&scroll), CGEventField::ScrollWheelEventIsContinuous),
        0
    );
    assert_eq!(
        CGEvent::integer_value_field(Some(&scroll), CGEventField::ScrollWheelEventPointDeltaAxis2),
        -30
    );

    // 4. Autorepeat KeyDown.
    let key = sink
        .build_cg_event(&PostedEvent::Key {
            keycode: KVK_ANSI_A,
            down: true,
            autorepeat: true,
            flags: CGEventFlags::MaskShift.bits() | NX_DEVICE_LSHIFT_MASK,
        })
        .unwrap();
    assert_eq!(CGEvent::r#type(Some(&key)), CGEventType::KeyDown);
    assert_eq!(
        CGEvent::integer_value_field(Some(&key), CGEventField::KeyboardEventKeycode),
        i64::from(KVK_ANSI_A)
    );
    assert_eq!(
        CGEvent::integer_value_field(Some(&key), CGEventField::KeyboardEventAutorepeat),
        1
    );

    // 5. Modifier-only FlagsChanged.
    let fc = sink
        .build_cg_event(&PostedEvent::FlagsChanged {
            keycode: KVK_RIGHT_OPTION,
            down: true,
            flags: CGEventFlags::MaskAlternate.bits() | NX_DEVICE_RALT_MASK,
        })
        .unwrap();
    assert_eq!(CGEvent::r#type(Some(&fc)), CGEventType::FlagsChanged);
    assert_eq!(
        CGEvent::integer_value_field(Some(&fc), CGEventField::KeyboardEventKeycode),
        i64::from(KVK_RIGHT_OPTION)
    );
    assert_eq!(
        CGEvent::flags(Some(&fc)).bits(),
        CGEventFlags::MaskAlternate.bits() | NX_DEVICE_RALT_MASK
    );

    // 6. Unicode surrogate pair round-trips via CGEventKeyboardGetUnicodeString.
    let uni = sink
        .build_cg_event(&PostedEvent::Unicode {
            units: [0xD83D, 0xDE80],
            len: 2,
            down: true,
        })
        .unwrap();
    let mut actual_len = 0;
    let mut out = [0u16; 4];
    // SAFETY: `actual_len` and `out` are valid stack buffers matching `out.len()`.
    unsafe {
        CGEvent::keyboard_get_unicode_string(
            Some(&uni),
            out.len() as _,
            &mut actual_len,
            out.as_mut_ptr(),
        );
    }
    assert_eq!(actual_len, 2);
    assert_eq!(&out[..2], &[0xD83D, 0xDE80]);

    // 7. System double-click interval is read cleanly without prompting.
    let interval = system_double_click_interval();
    assert!((Duration::from_millis(50)..=Duration::from_secs(5)).contains(&interval));
}

#[test]
#[ignore = "posts live CGEvent pointer moves on this Mac; run manually by coordinator"]
fn live_move_pointer_and_restore() {
    assert!(
        crate::permission::post_events(),
        "{}",
        crate::permission::ACCESSIBILITY
    );
    let read_cursor = || {
        let ev = CGEvent::new(None).expect("CGEvent::new(None)");
        let pt = CGEvent::location(Some(&ev));
        (pt.x, pt.y)
    };
    let before = read_cursor();
    let outputs = super::display_rect::live_outputs().expect("live CoreGraphics displays");
    let target = outputs
        .iter()
        .find(|o| {
            before.0 >= f64::from(o.rect.left)
                && before.0 < f64::from(o.rect.right)
                && before.1 >= f64::from(o.rect.top)
                && before.1 < f64::from(o.rect.bottom)
        })
        .map(|o| format!("display-{}", o.id))
        .unwrap_or_default();
    let mut injector = Injector::new(&target, "disabled").expect("Injector::new");
    wait_for_lookup(&mut injector);
    let rect = injector.rect.expect("target display rectangle");
    let dx: i16 = if before.0 + 16.0 < f64::from(rect.right - 1) {
        12
    } else {
        -12
    };
    let dy: i16 = if before.1 + 16.0 < f64::from(rect.bottom - 1) {
        8
    } else {
        -8
    };
    injector.apply(&Event::Relative { x: dx, y: dy }).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    let moved = read_cursor();
    // Always restore the user's pointer to its exact original position before asserting.
    let _ = objc2_core_graphics::CGWarpMouseCursorPosition(objc2_core_foundation::CGPoint::new(
        before.0, before.1,
    ));
    std::thread::sleep(Duration::from_millis(30));
    let after = read_cursor();

    assert!(
        (moved.0 - before.0).abs() >= 1.0 || (moved.1 - before.1).abs() >= 1.0,
        "pointer did not move: before={before:?} moved={moved:?}"
    );
    assert!(
        (after.0 - before.0).abs() <= 2.0 && (after.1 - before.1).abs() <= 2.0,
        "pointer did not restore: before={before:?} after={after:?}"
    );
}

#[test]
fn only_letting_go_is_a_release() {
    let modifier = |keycode, down, flags| PostedEvent::FlagsChanged {
        keycode,
        down,
        flags,
    };
    let control = CGEventFlags::MaskControl.bits();
    // Shift let go while Control stays held, and Caps Lock, which holds nothing.
    assert!(modifier(KVK_SHIFT, false, control).is_release());
    assert!(!modifier(KVK_CAPS_LOCK, true, 0).is_release());
    assert!(!modifier(KVK_SHIFT, true, control).is_release());
}

#[test]
fn transport_keys_release_on_disconnect() {
    for (vk, key) in [(0xb0, 17), (0xb1, 18), (0xb3, 16)] {
        assert!(PostedEvent::Media { key, down: false }.is_release());
        assert!(!PostedEvent::Media { key, down: true }.is_release());
        let sink = MockSink::new((100.0, 100.0));
        let mut injector = make_injector(
            "display-1",
            "",
            sink.clone(),
            dual_displays,
            Duration::from_millis(500),
        );
        injector.apply(&key_event(vk, true)).unwrap();
        injector.release_all();
        assert_eq!(
            sink.take_events(),
            vec![
                PostedEvent::Media { key, down: true },
                PostedEvent::Media { key, down: false }
            ]
        );
    }
}

#[test]
fn volume_keys_reach_the_mac_unless_a_stream_keeps_it_quiet() {
    use butterpollo_session::input_dispatch::Record;
    let press = |code, extended, down| Record::Key {
        code,
        extended,
        down,
    };
    let media = |key, down| PostedEvent::Media { key, down };
    for (vk, scan, key) in [(0xaf, 0x30, 0), (0xae, 0x2e, 1), (0xad, 0x20, 7)] {
        for (code, extended) in [(Key::Virtual(vk), false), (Key::Scan(scan), true)] {
            let held = [true, true, false].map(|down| press(code, extended, down));
            let posted = |quiet| {
                let sink = MockSink::new((0.0, 0.0));
                let backend = super::backend::Backend::new(
                    Box::new(sink.clone()),
                    true,
                    Duration::from_millis(500),
                    Instant::now,
                    quiet,
                );
                assert!(backend.inject(&held).1.is_ok());
                sink.take_events()
            };
            // Held, the volume goes on, and mute switches once.
            let mut heard = vec![media(key, true); if key == 7 { 1 } else { 2 }];
            heard.push(media(key, false));
            assert_eq!(posted(|| false), heard, "{code:?}");
            assert_eq!(posted(|| true), [media(key, false)], "{code:?}");
        }
    }
}

/// What the two keys type in Apple's layouts, read with `UCKeyTranslate`; an ANSI and an ISO
/// keyboard type get the same.
#[test]
fn the_keys_beside_1_and_left_shift_follow_the_macs_layout() {
    let _guard = lock_tests();
    let (grave, section) = (super::keymap::KVK_ANSI_GRAVE, KVK_ISO_SECTION);
    // (layout, beside the left Shift, beside the 1, made for that extra key)
    for (layout, shift, one, iso) in [
        ("US and British", '`', '§', false),
        ("German", '<', '^', true),
        ("French", '<', '@', true),
        ("Spanish", '<', 'º', true),
        ("Swedish", '<', '§', true),
        ("Czech", '\\', '<', true),
        ("Hungarian", 'í', '0', true),
        ("Polish Pro", '`', '§', false),
        ("Korean", '₩', '§', false),
        ("Hebrew", ';', '\0', false),
    ] {
        super::layout_told(&format!("{} {}", shift as u32, one as u32));
        let sink = MockSink::new((0.0, 0.0));
        let mut injector = make_injector(
            "display-1",
            "",
            sink.clone(),
            dual_displays,
            Duration::from_millis(500),
        );
        let mut typed = |vk| {
            injector.apply(&key_event(vk, true)).unwrap();
            injector.apply(&key_event(vk, false)).unwrap();
            let PostedEvent::Key { keycode, .. } = sink.take_events()[0] else {
                panic!("no key")
            };
            keycode
        };
        let expected = if iso {
            (section, grave)
        } else {
            (grave, section)
        };
        assert_eq!((typed(0xc0), typed(0xe2)), expected, "{layout}");
    }
    super::layout_told("96 167");
}
