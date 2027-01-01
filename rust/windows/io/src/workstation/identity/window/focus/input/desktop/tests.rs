//! No system input in tests, even when a test process has a real desktop.

use super::*;

#[test]
fn a_monitor_uses_its_own_pixels_including_both_edges() {
    for size in [720, 1080, 1920, 2560, 3840] {
        for pixel in 0..size {
            let at = absolute(pixel, size).unwrap();
            assert_eq!(at as u32 * size / 65_536, pixel);
        }
        assert!(absolute(size, size).is_err());
    }
    assert!(absolute(0, 0).is_err());
    assert!(absolute(u32::MAX, 1920).is_err());
}

#[test]
fn unrelated_keys_and_buttons_are_never_released() {
    let mut held = HeldInput::default();
    let shift = Event::Key {
        code: 0xe1,
        down: true,
    };
    let right = Event::Button {
        x: 1800,
        y: 999,
        button: 3,
        down: true,
    };
    for event in [shift, shift, right] {
        held.accept(event);
    }
    assert!(
        held.take_releases()
            == [
                Event::Button {
                    x: 1800,
                    y: 999,
                    button: 3,
                    down: false
                },
                Event::Key {
                    code: 0xe1,
                    down: false
                },
            ]
    );
    assert!(held.take_releases().is_empty());
    held.accept(right);
    held.accept(Event::Button {
        x: 0,
        y: 0,
        button: 3,
        down: false,
    });
    assert!(held.take_releases().is_empty());
}

#[test]
fn focus_changes_do_not_change_the_pinned_worker_or_allow_console_input() {
    let (worker, _) = WorkerIdentity::of_this_test().unwrap();
    assert!(check_child(&worker).is_err());
}

#[test]
fn the_wheel_and_extra_buttons_do_not_share_a_data_field() {
    let size = (1920, 1080);
    let inputs = plan(
        Event::Wheel {
            x: 1,
            y: 2,
            dx: 120,
            dy: -240,
        },
        size,
    )
    .unwrap();
    assert_eq!(inputs.len(), 3);
    // SAFETY: all three entries of this wheel sequence are mouse inputs.
    unsafe {
        assert_eq!(inputs[1].Anonymous.mi.mouseData as i32, -240);
        assert_eq!(inputs[2].Anonymous.mi.mouseData, 120);
    }
    assert!(plan(Event::Move { x: 1920, y: 5 }, size).is_err());
    let right = plan(
        Event::Button {
            x: 150,
            y: 9,
            button: 3,
            down: true,
        },
        size,
    )
    .unwrap();
    assert_eq!(right[1].r#type, INPUT_MOUSE);
    // SAFETY: the button transition above is a mouse record.
    let flags = unsafe { right[1].Anonymous.mi.dwFlags };
    assert_eq!(flags, MOUSEEVENTF_RIGHTDOWN);
}

#[test]
fn whole_desktop_rechecks_a_held_pen_without_another_packet() {
    struct Pen(bool);
    impl Endpoint for Pen {
        fn recheck_input(&mut self) -> Result<bool, ProviderError> {
            Ok(self.0)
        }
        fn deliver(&mut self, _: Event) -> Result<bool, ProviderError> {
            panic!("an idle check must not move the pen")
        }
    }
    let mut held = Pen(true);
    assert!(recheck(Ok(()), Some(&mut held)).unwrap());
    held.0 = false; // Its window lost focus. The child display itself is still valid.
    assert!(!recheck(Ok(()), Some(&mut held)).unwrap());
    assert!(recheck(Ok(()), None::<&mut Pen>).unwrap());
}
