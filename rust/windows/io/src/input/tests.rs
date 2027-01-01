//! Delivery to Windows input records, touch frames and local display mappings.
use super::*;

mod display_layout;

#[test]
fn input_starts_before_the_stream_display_exists_and_ignores_absolute_input() {
    // Keyboard and controller input, including a controller's one-time
    // arrival, needs an injector before the stream's display exists.
    let mut injector = Injector::new(r"\\.\DISPLAY99", "vhf").unwrap();
    // Nothing below may reach Windows: there is no display to map onto.
    assert!(injector.rect.is_none());
    for event in [
        Event::Absolute {
            x: 10,
            y: 20,
            width: 100,
            height: 100,
        },
        Event::Touch {
            event: 1,
            id: 7,
            x: 0.5,
            y: 0.5,
            pressure: 0.5,
            major: 0.1,
            minor: 0.1,
            rotation: u16::MAX,
        },
        Event::Pen {
            event: 1,
            tool: 1,
            buttons: 0,
            x: 0.5,
            y: 0.5,
            pressure: 0.5,
            rotation: u16::MAX,
            tilt: u8::MAX,
            roll: u16::MAX,
        },
    ] {
        injector.apply(&event).unwrap();
    }
    assert!(injector.input.absolute);
    assert!(injector.touches.is_empty());
    assert!(injector.touch_device.is_none() && injector.pen_device.is_none());
    assert_eq!(injector.pen.pointerInfo.pointerFlags, POINTER_FLAG_NONE);
    // The session's display is followed while it is still missing.
    injector.set_output(r"\\.\DISPLAY98");
    assert!(injector.rect.is_none());
    assert_eq!(injector.output, r"\\.\DISPLAY98");
    assert_eq!(injector.lookup.as_ref().unwrap().output, r"\\.\DISPLAY98");
}

thread_local! {
    static CALLS: std::cell::RefCell<Vec<Vec<INPUT>>> = const { std::cell::RefCell::new(Vec::new()) };
}
/// SendInput's stand-in: nothing reaches the desktop.
fn record(inputs: &[INPUT]) -> usize {
    CALLS.with_borrow_mut(|calls| calls.push(inputs.to_vec()));
    inputs.len()
}
fn recording() -> Injector {
    let mut injector = Injector::new(r"\\.\DISPLAY99", "vhf").unwrap();
    injector.inject = record;
    injector
}
fn calls() -> Vec<Vec<INPUT>> {
    CALLS.take()
}

#[test]
fn desktop_permission_delivers_a_button_pair_after_the_dialog_closes() {
    use crate::workstation::approval::*;
    let device = recording();
    let dialog = try_local_approval().unwrap();
    let closing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(try_console_input().is_none());
        drop(dialog);
    });
    for down in [true, false] {
        assert_eq!(device.deliver(&[Injector::button(1, down)], &[], None), 1);
    }
    closing.join().unwrap();
    assert_eq!(calls().len(), 2);
}

fn mouse_calls() -> Vec<Vec<(i32, i32, u32, MOUSE_EVENT_FLAGS)>> {
    calls()
        .into_iter()
        .map(|batch| {
            batch
                .into_iter()
                .map(|input| {
                    assert_eq!(input.r#type, INPUT_MOUSE);
                    // SAFETY: the record's type identifies the initialized union member.
                    let mouse = unsafe { input.Anonymous.mi };
                    (mouse.dx, mouse.dy, mouse.mouseData, mouse.dwFlags)
                })
                .collect()
        })
        .collect()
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
thread_local! {
    /// Touch frames sent: each contact's x and flags.
    static FRAMES: std::cell::RefCell<Vec<Vec<(i32, POINTER_FLAGS)>>> = const { std::cell::RefCell::new(Vec::new()) };
}
/// `inject_pointer`'s stand-in: nothing reaches the desktop.
unsafe fn record_touch(_: HSYNTHETICPOINTERDEVICE, frame: &[POINTER_TYPE_INFO]) -> Result<()> {
    let frame = frame
        .iter()
        // SAFETY: The injector sends touch frames only.
        .map(|contact| unsafe { contact.Anonymous.touchInfo.pointerInfo })
        .map(|info| (info.ptPixelLocation.x, info.pointerFlags))
        .collect();
    FRAMES.with_borrow_mut(|frames| frames.push(frame));
    Ok(())
}
fn frames() -> Vec<Vec<(i32, POINTER_FLAGS)>> {
    FRAMES.take()
}
fn finger(event: u8, id: u32, x: f32) -> Event {
    Event::Touch {
        event,
        id,
        x,
        y: 0.5,
        pressure: 0.5,
        major: 0.,
        minor: 0.,
        rotation: u16::MAX,
    }
}
#[test]
fn touch_moves_wait_for_the_end_of_the_pass_or_the_next_other_event() {
    let mut injector = recording();
    injector.lookup = None;
    injector.rect = Some(RECT {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 1000,
    });
    injector.inject_touch = record_touch;
    injector.touch_device = Some(HSYNTHETICPOINTERDEVICE::default());
    assert!(
        injector
            .apply_all(&[finger(1, 1, 0.2), finger(1, 2, 0.6)])
            .is_empty()
    );
    let down = frames();
    assert_eq!(down.len(), 2);
    let a = down[0][0].0;
    // Moves in turn are one frame, sent at the end of the pass, with each finger
    // where it was last: A moved 0.2 and B 0.2 of the 999-pixel span.
    assert!(
        injector
            .apply_all(&[
                finger(3, 1, 0.3),
                finger(3, 2, 0.7),
                finger(3, 1, 0.4),
                finger(3, 2, 0.8),
            ])
            .is_empty()
    );
    let moved = frames();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].len(), 2);
    assert!((199..=200).contains(&(moved[0][0].0 - a)), "{moved:?}");
    assert!(
        (399..=400).contains(&(moved[0][1].0 - moved[0][0].0)),
        "{moved:?}"
    );
    // Mouse input sends the moves before it.
    assert!(
        injector
            .apply_all(&[
                finger(3, 1, 0.5),
                Event::Relative { x: 1, y: 0 },
                finger(3, 1, 0.6)
            ])
            .is_empty()
    );
    assert_eq!(frames().len(), 2);
    assert_eq!(calls().len(), 1);
    // So does a lift, whose frame holds the other finger where it moved.
    assert!(
        injector
            .apply_all(&[finger(3, 1, 0.7), finger(2, 2, 0.8)])
            .is_empty()
    );
    let lifted = frames();
    assert_eq!(lifted.len(), 2);
    assert!(
        lifted[0]
            .iter()
            .all(|(_, flags)| flags.contains(POINTER_FLAG_UPDATE))
    );
    assert_eq!(lifted[1][0], lifted[0][0]);
    assert!(lifted[1][1].1.contains(POINTER_FLAG_UP));
    // The fake device is never destroyed.
    injector.touch_device = None;
    injector.touches.clear();
}

/// The text field watcher hears where a tap was (Rubylight#338), from the desktop's own corner
/// and not from the leftmost monitor's, and nothing of a scroll or of two fingers.
#[test]
fn a_tap_is_told_with_its_place_on_the_desktop() {
    thread_local!(static TAPS: std::cell::RefCell<Vec<[i32; 2]>> = const { std::cell::RefCell::new(Vec::new()) });
    let mut injector = recording();
    injector.input.tapped = |at| TAPS.with_borrow_mut(|taps| taps.push(at));
    injector.lookup = None;
    injector.rect = Some(RECT {
        left: -1000,
        top: 0,
        right: 0,
        bottom: 1001,
    });
    injector.virtual_screen = Some(RECT {
        left: -1000,
        top: -200,
        right: 1920,
        bottom: 1080,
    });
    injector.inject_touch = record_touch;
    injector.touch_device = Some(HSYNTHETICPOINTERDEVICE::default());
    let mut pass = |events: &[Event]| {
        assert!(injector.apply_all(events).is_empty());
        TAPS.take()
    };
    let tap = pass(&[finger(1, 1, 0.5), finger(2, 1, 0.5)]);
    assert!(matches!(tap[..], [[-501..=-500, 500]]), "{tap:?}");
    assert_eq!(
        pass(&[finger(1, 1, 0.2), finger(3, 1, 0.6), finger(2, 1, 0.6)]),
        Vec::<[i32; 2]>::new(),
        "a scroll"
    );
    assert_eq!(
        pass(&[
            finger(1, 1, 0.2),
            finger(1, 2, 0.3),
            finger(2, 2, 0.3),
            finger(2, 1, 0.2)
        ]),
        Vec::<[i32; 2]>::new(),
        "two fingers"
    );
    assert_eq!(pass(&[click(1, true)]).len(), 0);
    assert_eq!(pass(&[click(1, false)]).len(), 1, "a click");
    assert_eq!(pass(&[click(3, true), click(3, false)]).len(), 0);
    assert_eq!(pass(&[finger(1, 3, 0.5), finger(7, 3, 0.5)]).len(), 0);
    assert!(
        !injector
            .input
            .tap
            .up([-500, 500], std::time::Instant::now(), 0),
        "every contact was taken back"
    );
    calls();
    frames();
    // The fake device is never destroyed.
    injector.touch_device = None;
    injector.touches.clear();
}
#[test]
fn switch_profiles_advertise_controller_motion_capability_bit_for_stock_moonlight() {
    for profile in [
        "vhf",
        "vhf_ds4",
        "vhf_dualsense",
        "vhf_switch",
        "usbip_switch2",
    ] {
        let cfg =
            butterpollo_config::config::Config::parse(&format!("gamepad={profile}\n")).unwrap();
        assert_ne!(
            capabilities(&cfg) & 2,
            0,
            "gamepad={profile} must set LI_FF_CONTROLLER_TOUCH_EVENTS (0x02) so stock Moonlight sends gyro/accel"
        );
    }
    let off = butterpollo_config::config::Config::parse("gamepad=disabled\n").unwrap();
    assert_eq!(capabilities(&off) & 2, 0);
    let ctrl_off = butterpollo_config::config::Config::parse("controller=false\n").unwrap();
    assert_eq!(capabilities(&ctrl_off) & 2, 0);
}

#[test]
fn legacy_numlock_sets_extended_key_flag_for_stock_clients() {
    let mut injector = recording();
    injector.apply(&key(0x90, true)).unwrap();
    let sent = calls();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].len(), 1);
    // SAFETY: `sent[0][0]` is a keyboard INPUT recorded by `Injector::apply(&Event::Keyboard)`.
    let flags = unsafe { sent[0][0].Anonymous.ki.dwFlags };
    assert!(
        flags.contains(KEYEVENTF_EXTENDEDKEY),
        "VK_NUMLOCK without MODIFIER_EXTENDED must still set KEYEVENTF_EXTENDEDKEY"
    );
    injector.apply(&key(0x90, false)).unwrap();
    calls();
}

#[test]
fn unicode_text_surrogate_pairs_emit_both_downs_before_both_ups() {
    let mut injector = recording();
    calls();
    injector.apply(&Event::Text("😀".into())).unwrap();
    let sent = calls();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].len(), 4);
    let expected: Vec<u16> = "😀".encode_utf16().collect();
    assert_eq!(expected.len(), 2);
    // SAFETY: `Event::Text` emits exclusively keyboard INPUT structs.
    let items: Vec<(u16, bool)> = sent[0]
        .iter()
        .map(|i| unsafe {
            (
                i.Anonymous.ki.wScan,
                i.Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP),
            )
        })
        .collect();
    assert_eq!(
        items,
        vec![
            (expected[0], false),
            (expected[1], false),
            (expected[0], true),
            (expected[1], true),
        ]
    );
}
