//! Keybinding ownership, pass batching, modifier wrapping, and mixed-route button isolation tests.

use super::*;

#[test]
fn overlapping_keybindings_keep_the_destination_held_and_repeating() {
    let mut injector = recording();
    for source in [0x70, 0x71, 0x72] {
        injector.policy.keybindings.insert(source, 0x46);
    }
    injector.apply(&key(0x70, true)).unwrap();
    assert_eq!(calls(), [vec![injector.key_scan(0x46, true, 0)]]);
    let repeat = injector.repeat;
    let second = Event::Keyboard {
        key: 0x71,
        modifiers: 0,
        flags: 1,
        down: true,
    };
    assert!(injector.apply_all(&[second.clone(), second]).is_empty());
    // An unpressed source must not release another source's destination.
    injector.apply(&key(0x72, false)).unwrap();
    injector.apply(&key(0x70, false)).unwrap();
    assert!(calls().is_empty());
    assert_eq!(injector.key_sources, BTreeMap::from([(0x71, 0x46)]));
    assert_eq!(injector.key_flags.get(&0x46), Some(&0));
    assert_eq!(HELD.lock().unwrap().get(&(true, 0x46)), Some(&1));
    assert_eq!(injector.repeat, repeat);
    injector.repeat.as_mut().unwrap().3 = std::time::Instant::now();
    injector.due().unwrap();
    assert_eq!(calls(), [vec![injector.key_scan(0x46, true, 0)]]);
    injector.apply(&key(0x71, false)).unwrap();
    assert_eq!(calls(), [vec![injector.key_scan(0x46, false, 0)]]);
    assert!(injector.keys.is_empty() && injector.key_sources.is_empty());
    assert!(injector.repeat.is_none());
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x46)));
}

#[test]
fn mapped_sources_share_one_owner_with_other_clients_and_disconnect_cleanup() {
    let mut first = recording();
    first
        .policy
        .keybindings
        .extend([(0x73, 0x47), (0x74, 0x47)]);
    let mut second = recording();
    assert!(
        first
            .apply_all(&[key(0x73, true), key(0x74, true)])
            .is_empty()
    );
    second.apply(&key(0x47, true)).unwrap();
    assert_eq!(calls(), [vec![first.key_scan(0x47, true, 0)]]);
    assert_eq!(HELD.lock().unwrap().get(&(true, 0x47)), Some(&2));
    first.release_all();
    first.release_all();
    assert!(calls().is_empty());
    assert!(first.keys.is_empty() && first.key_sources.is_empty());
    assert_eq!(HELD.lock().unwrap().get(&(true, 0x47)), Some(&1));
    second.apply(&key(0x47, false)).unwrap();
    assert_eq!(calls(), [vec![second.key_scan(0x47, false, 0)]]);
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x47)));
}

#[test]
fn mapped_key_sources_are_forgotten_when_windows_refuses_input() {
    let mut injector = recording();
    injector
        .policy
        .keybindings
        .extend([(0x75, 0x48), (0x76, 0x48)]);
    TAKES.set(0);
    assert!(injector.apply(&key(0x75, true)).is_err());
    assert!(injector.keys.is_empty() && injector.key_sources.is_empty());
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x48)));
    TAKES.set(usize::MAX);
    assert!(
        injector
            .apply_all(&[key(0x75, true), key(0x76, true)])
            .is_empty()
    );
    assert_eq!(injector.key_sources.len(), 2);
    injector.apply(&key(0x75, false)).unwrap();
    TAKES.set(0);
    assert!(injector.apply(&key(0x76, false)).is_err());
    assert!(injector.keys.is_empty() && injector.key_sources.is_empty());
    assert!(injector.repeat.is_none());
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x48)));
    TAKES.set(usize::MAX);
}

#[test]
fn remapped_enter_keys_retain_their_sources_when_release_loses_extension() {
    let mut injector = recording();
    injector.policy.keybindings.insert(0x0d, 0x49);
    injector.apply(&key(0x0d, true)).unwrap();
    injector
        .apply(&Event::Keyboard {
            key: 0x0d,
            modifiers: 0x10,
            flags: 0,
            down: true,
        })
        .unwrap();
    assert_eq!(injector.key_sources.len(), 2);
    assert_eq!(calls(), [vec![injector.key_scan(0x49, true, 0)]]);
    injector.apply(&key(0x0d, false)).unwrap();
    assert!(calls().is_empty());
    assert_eq!(injector.key_sources.len(), 1);
    injector.apply(&key(0x0d, false)).unwrap();
    assert_eq!(calls(), [vec![injector.key_scan(0x49, false, 0)]]);
    assert!(injector.keys.is_empty() && injector.key_sources.is_empty());
}

#[test]
fn a_pass_of_moves_keys_buttons_and_text_is_one_call_in_order() {
    let mut injector = recording();
    let events = [
        Event::Relative { x: 1, y: 2 },
        key(0x42, true),
        click(2, true),
        Event::Scroll {
            amount: 120,
            horizontal: false,
        },
        Event::Text("hi".into()),
    ];
    assert!(injector.apply_all(&events).is_empty());
    assert_eq!(
        calls(),
        [vec![
            Record::Relative { x: 1, y: 2 },
            injector.key_scan(0x42, true, 0),
            Injector::button(2, true),
            Record::Scroll {
                amount: 120,
                horizontal: false
            },
            Injector::key(u16::from(b'h'), true, true),
            Injector::key(u16::from(b'h'), false, true),
            Injector::key(u16::from(b'i'), true, true),
            Injector::key(u16::from(b'i'), false, true),
        ]]
    );
    assert!(injector.keys.contains(&0x42) && injector.buttons.contains(&2));
    // Their releases in the next pass also share a call.
    assert!(
        injector
            .apply_all(&[key(0x42, false), click(2, false)])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [vec![
            injector.key_scan(0x42, false, 0),
            Injector::button(2, false),
        ]]
    );
    assert!(injector.keys.is_empty() && injector.buttons.is_empty());
    let held = HELD.lock().unwrap();
    assert!(!held.contains_key(&(true, 0x42)) && !held.contains_key(&(false, 2)));
}

#[test]
fn a_press_and_its_release_in_one_pass_both_go_out_in_order() {
    let mut injector = recording();
    // A release goes out only for a key the client holds, and a press
    // is held once Windows took it: the press is sent first.
    let events = [
        key(0x43, true),
        key(0x43, false),
        click(3, true),
        click(3, false),
    ];
    assert!(injector.apply_all(&events).is_empty());
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x43, true, 0)],
            vec![injector.key_scan(0x43, false, 0), Injector::button(3, true)],
            vec![Injector::button(3, false)],
        ]
    );
    assert!(injector.keys.is_empty() && injector.buttons.is_empty());
    assert!(injector.repeat.is_none());
}

/// A burst of mouse and keyboard events through one pass: the press splits it,
/// and every event reaches Windows exactly once, in the order it arrived.
#[test]
fn a_burst_of_mixed_mouse_and_keys_keeps_every_event_in_order() {
    let mut injector = recording();
    let events = [
        Event::Relative { x: 1, y: 2 },
        key(0x5c, true),
        Event::Relative { x: 3, y: 1 },
        click(9, true),
        Event::Scroll {
            amount: 120,
            horizontal: false,
        },
        key(0x5c, false),
        click(9, false),
        Event::Relative { x: 5, y: 0 },
    ];
    assert!(injector.apply_all(&events).is_empty());
    assert_eq!(
        calls(),
        [
            vec![
                Record::Relative { x: 1, y: 2 },
                injector.key_scan(0x5c, true, 0),
                Record::Relative { x: 3, y: 1 },
                Injector::button(9, true),
                Record::Scroll {
                    amount: 120,
                    horizontal: false
                },
            ],
            vec![
                injector.key_scan(0x5c, false, 0),
                Injector::button(9, false),
                Record::Relative { x: 5, y: 0 },
            ]
        ]
    );
    assert!(injector.keys.is_empty() && injector.buttons.is_empty());
    let held = HELD.lock().unwrap();
    assert!(!held.contains_key(&(true, 0x5c)) && !held.contains_key(&(false, 9)));
}

/// A key Moonlight reports with a modifier no one holds is pressed inside that
/// modifier only; the disconnect release frees it exactly like a plain key's.
#[test]
fn keys_pressed_inside_reported_modifiers_release_on_disconnect_like_plain_ones() {
    let _controls = shared_controls();
    let mut injector = recording();
    let with_ctrl = Event::Keyboard {
        key: 0x5e,
        modifiers: 0x02,
        flags: 0,
        down: true,
    };
    injector.apply(&with_ctrl).unwrap();
    injector.apply(&key(0x5f, true)).unwrap();
    assert_eq!(
        calls(),
        [
            Injector::with_modifiers(
                injector.key_scan(0x5e, true, 0),
                0x02,
                injector.policy.always_send_scancodes,
                <[_]>::to_vec,
            ),
            vec![injector.key_scan(0x5f, true, 0)],
        ]
    );
    {
        let held = HELD.lock().unwrap();
        assert_eq!(held.get(&(true, 0x5e)), Some(&1));
        assert_eq!(held.get(&(true, 0x5f)), Some(&1));
        // The synthetic Ctrl was never held as a key.
        assert!(!held.contains_key(&(true, 0x11)));
    }
    // Disconnect: both keys release, and nothing stays held.
    injector.release_all();
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x5e, false, 0)],
            vec![injector.key_scan(0x5f, false, 0)],
        ]
    );
    assert!(injector.keys.is_empty() && injector.key_sources.is_empty());
    let held = HELD.lock().unwrap();
    assert!(!held.contains_key(&(true, 0x5e)));
    assert!(!held.contains_key(&(true, 0x5f)));
}

#[test]
fn control_silence_releases_keys_and_allows_them_to_be_pressed_again() {
    let mut injector = recording();
    assert!(
        injector
            .apply_all(&[key(0x57, true), click(5, true)])
            .is_empty()
    );
    calls();
    injector.release_all();
    assert!(injector.keys.is_empty() && injector.buttons.is_empty());
    assert!(injector.repeat.is_none());
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x57, false, 0)],
            vec![Injector::button(5, false)],
        ]
    );
    injector.release_all();
    injector.due().unwrap();
    assert!(calls().is_empty());
    assert!(
        injector
            .apply_all(&[key(0x57, true), click(5, true)])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [vec![
            injector.key_scan(0x57, true, 0),
            Injector::button(5, true),
        ]]
    );
    injector.release_all();
}

#[test]
fn presses_windows_refuses_are_not_held_and_refused_releases_are_forgotten() {
    let mut injector = recording();
    TAKES.set(1);
    let errors = injector.apply_all(&[
        Event::Relative { x: 0, y: 0 },
        key(0x44, true),
        click(4, true),
    ]);
    assert_eq!(errors.len(), 2);
    assert!(injector.keys.is_empty() && injector.buttons.is_empty());
    assert!(injector.repeat.is_none());
    {
        let held = HELD.lock().unwrap();
        assert!(!held.contains_key(&(true, 0x44)) && !held.contains_key(&(false, 4)));
    }
    TAKES.set(usize::MAX);
    assert!(injector.apply_all(&[key(0x45, true)]).is_empty());
    assert!(injector.keys.contains(&0x45));
    TAKES.set(0);
    assert_eq!(injector.apply_all(&[key(0x45, false)]).len(), 1);
    assert!(injector.keys.is_empty() && injector.repeat.is_none());
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x45)));
    assert_eq!(calls().len(), 3);
}

#[test]
fn mixed_mode_and_virtual_mouse_button_ownership_stay_isolated() {
    let _controls = shared_controls();
    let mut native = recording();
    let mut device = recording();
    device.0.virtual_mouse = true;
    device.apply(&click(1, true)).unwrap();
    native.apply(&click(1, true)).unwrap();
    assert_eq!(calls(), [vec![Injector::button(1, true)]]);
    assert_eq!(held(false, 1), Some(1));
    assert_eq!(held(false, 1 | VIRTUAL_BUTTON_FLAG), Some(1));

    // Losing the virtual device cannot release the injected button.
    device.0.virtual_mouse = false;
    device.apply(&click(1, false)).unwrap();
    assert!(calls().is_empty());
    assert_eq!(held(false, 1 | VIRTUAL_BUTTON_FLAG), None);
    assert_eq!(held(false, 1), Some(1));
    native.apply(&click(1, false)).unwrap();
    assert_eq!(calls(), [vec![Injector::button(1, false)]]);
    assert_eq!(held(false, 1), None);
}

fn held(keyboard: bool, code: u32) -> Option<usize> {
    HELD.lock().unwrap().get(&(keyboard, code)).copied()
}

#[test]
fn due_flushes_deferred_virtual_and_injected_left_releases_on_their_own_routes() {
    let _controls = shared_controls();
    for virtual_mouse in [true, false] {
        let mut i = recording();
        i.0.virtual_mouse = virtual_mouse;
        i.absolute = true;
        i.policy.left_release_delay = Duration::from_secs(60);
        let id = if virtual_mouse {
            1 | VIRTUAL_BUTTON_FLAG
        } else {
            1
        };
        let expected = |down| {
            if virtual_mouse {
                vec![]
            } else {
                vec![Injector::button(1, down)]
            }
        };
        assert!(i.apply_all(&[click(1, true), click(1, false)]).is_empty());
        assert_eq!(calls().concat(), expected(true));
        assert_eq!(i.left_release_virtual, virtual_mouse);
        assert_eq!(held(false, id), Some(1));

        // A key repeat before expiry must leave the deferred route intact.
        i.apply(&key(0x52, true)).unwrap();
        calls();
        i.repeat.as_mut().unwrap().3 = Instant::now();
        i.due().unwrap();
        assert_eq!(calls(), [vec![i.key_scan(0x52, true, 0)]]);
        assert_eq!(i.left_release_virtual, virtual_mouse);
        i.apply(&key(0x52, false)).unwrap();
        calls();

        *i.left_release.as_mut().unwrap() = Instant::now();
        i.due().unwrap();
        assert!(i.left_release.is_none() && !i.left_release_virtual);
        assert_eq!(calls().concat(), expected(false));
        assert_eq!(held(false, id), None);

        // A fresh click must not be suppressed by a leaked owner.
        i.absolute = false;
        i.apply(&click(1, true)).unwrap();
        assert_eq!(held(false, id), Some(1));
        assert_eq!(calls().concat(), expected(true));
        i.apply(&click(1, false)).unwrap();
        assert_eq!(calls().concat(), expected(false));
        assert_eq!(held(false, id), None);
    }
}

#[test]
fn failed_virtual_mouse_press_stops_batch_without_sticking_trailing_keys() {
    let mut i = recording();
    i.0.virtual_mouse = true;
    i.0.reject_virtual = true;
    let id = 4 | VIRTUAL_BUTTON_FLAG;
    for (prefix, vk) in [(false, 0x5a), (true, 0x59)] {
        let events = [
            Event::Relative { x: 5, y: -3 },
            click(4, true),
            key(vk, true),
        ];
        let errors = i.apply_all(&events[usize::from(!prefix)..]);
        assert_eq!(errors.len(), 2);
        if prefix {
            assert_eq!(calls(), [vec![Record::Relative { x: 5, y: -3 }]]);
        } else {
            assert!(calls().is_empty());
        }
        assert!(i.buttons.is_empty() && i.virtual_buttons.is_empty());
        assert!(i.keys.is_empty() && i.key_sources.is_empty());
        assert_eq!(held(false, id), None);
        assert_eq!(held(true, u32::from(vk)), None);
    }

    // A detached virtual mouse still accepts button up, so the trailing key proceeds.
    i.0.reject_virtual = false;
    i.apply(&click(4, true)).unwrap();
    i.0.virtual_mouse = false;
    i.0.reject_virtual = true;
    assert!(i.apply_all(&[click(4, false), key(0x5b, true)]).is_empty());
    assert_eq!(calls(), [vec![i.key_scan(0x5b, true, 0)]]);
    assert_eq!(held(false, id), None);
    assert!(i.keys.contains(&0x5b));
    i.release_all();
    assert_eq!(calls(), [vec![i.key_scan(0x5b, false, 0)]]);
    assert_eq!(held(true, 0x5b), None);
}

#[test]
fn a_refused_press_does_not_swallow_the_releases_behind_it() {
    let mut i = recording();
    i.0.virtual_mouse = true;
    i.0.reject_virtual = true;
    // A key held through SendInput, and a virtual mouse that goes away before the next click.
    i.apply(&key(0x58, true)).unwrap();
    calls();
    let errors = i.apply_all(&[
        click(5, true),
        Event::Relative { x: 1, y: 1 },
        key(0x58, false),
    ]);
    assert_eq!(errors.len(), 2, "the click and the move are lost");
    assert_eq!(calls(), [vec![i.key_scan(0x58, false, 0)]]);
    assert_eq!(held(true, 0x58), None);

    // The other way round: a refused key does not keep a button down, and its route stays.
    i.0.reject_virtual = false;
    for virtual_mouse in [false, true] {
        i.0.virtual_mouse = virtual_mouse;
        i.apply(&click(5, true)).unwrap();
        calls();
        TAKES.set(0);
        let errors = i.apply_all(&[key(0x58, true), click(5, false)]);
        TAKES.set(usize::MAX);
        let sent = calls();
        if virtual_mouse {
            assert_eq!(
                (errors.len(), sent.len()),
                (1, 1),
                "let go by the virtual mouse"
            );
        } else {
            assert_eq!(errors.len(), 2, "refused again on its own");
            assert_eq!(sent[1], [Injector::button(5, false)]);
        }
        assert!(i.buttons.is_empty() && i.virtual_buttons.is_empty());
        assert_eq!(held(true, 0x58), None);
    }
}

#[test]
fn xbox_moonlight_zero_gap_fkey_tap_holds_for_minimum_pulse_and_preserves_chords() {
    let mut injector = recording();
    injector.synthetic_tap_hold = DEFAULT_SYNTHETIC_TAP_HOLD;

    // 1. Xbox Moonlight KeyboardControl::Click sends KeyDown(F1) + KeyUp(F1) back-to-back
    // with 0 ms delay in the same ENet pass. KeyDown goes out immediately; KeyUp is deferred
    // so frame-polled games/overlays see the press, then released by due().
    assert!(
        injector
            .apply_all(&[key(0x70, true), key(0x70, false)])
            .is_empty()
    );
    assert_eq!(calls(), [vec![injector.key_scan(0x70, true, 0)]]);
    assert!(injector.keys.contains(&0x70));
    assert!(injector.next_due().is_some());
    assert!(injector.repeat.is_none());

    // Advance deadline and verify due() releases F1 cleanly.
    injector.deferred_key_releases[0].due = Instant::now() - Duration::from_millis(1);
    injector.due().unwrap();
    assert_eq!(calls(), [vec![injector.key_scan(0x70, false, 0)]]);
    assert!(injector.keys.is_empty());
    assert!(injector.deferred_key_releases.is_empty());
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x70)));

    // 2. Xbox Moonlight toggled Alt + F4: Alt down, then [F4 down, F4 up, Alt up] in 0 ms.
    // Both F4 up and Alt up wait together and fire in FIFO order (F4 up first, Alt up second).
    injector.apply(&key(0x12, true)).unwrap();
    let _ = calls(); // consume LAlt down
    assert!(
        injector
            .apply_all(&[
                Event::Keyboard {
                    key: 0x73,
                    modifiers: 4,
                    flags: 0,
                    down: true,
                },
                Event::Keyboard {
                    key: 0x73,
                    modifiers: 4,
                    flags: 0,
                    down: false,
                },
                key(0x12, false),
            ])
            .is_empty()
    );
    assert_eq!(calls(), [vec![injector.key_scan(0x73, true, 0)]]);
    assert_eq!(injector.deferred_key_releases.len(), 2);
    for entry in &mut injector.deferred_key_releases {
        entry.due = Instant::now() - Duration::from_millis(1);
    }
    injector.due().unwrap();
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x73, false, 0)],
            vec![injector.key_scan(0xa4, false, 0)],
        ]
    );
    assert!(injector.keys.is_empty());

    // 3. Rapid double-tap of F5 before 12 ms flushes the first release before re-pressing.
    assert!(
        injector
            .apply_all(&[
                key(0x74, true),
                key(0x74, false),
                key(0x74, true),
                key(0x74, false),
            ])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x74, true, 0)],
            vec![injector.key_scan(0x74, false, 0)],
            vec![injector.key_scan(0x74, true, 0)],
        ]
    );
    assert_eq!(injector.deferred_key_releases.len(), 1);
    // Disconnect/release_all immediately releases deferred keys so nothing sticks.
    injector.release_all();
    assert_eq!(calls(), [vec![injector.key_scan(0x74, false, 0)]]);
    assert!(injector.keys.is_empty());
    assert!(injector.deferred_key_releases.is_empty());
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0x74)));

    // 4. Normal physical key held >= 5 ms releases immediately with zero added latency.
    injector.apply(&key(0x75, true)).unwrap();
    let _ = calls();
    injector
        .key_pressed_at
        .insert(0x75, Instant::now() - Duration::from_millis(20));
    injector.apply(&key(0x75, false)).unwrap();
    assert_eq!(calls(), [vec![injector.key_scan(0x75, false, 0)]]);
    assert!(injector.deferred_key_releases.is_empty());
    assert!(injector.keys.is_empty());
}

#[test]
fn lifo_rollover_deferred_key_releases_drain_all_due_without_spinning() {
    let _controls = shared_controls();
    let mut injector = recording();
    injector.synthetic_tap_hold = DEFAULT_SYNTHETIC_TAP_HOLD;

    // Simulate fast LIFO rollover inside 5 ms: F11 down -> F12 down -> F12 up -> F11 up.
    // F12 is pushed first with a later `due` than F11; trailing RShift must track max(due).
    assert!(
        injector
            .apply_all(&[
                key(0xa1, true),
                key(0x7a, true),
                key(0x7b, true),
                key(0x7b, false),
                key(0x7a, false),
                key(0xa1, false),
            ])
            .is_empty()
    );
    let _ = calls();
    assert_eq!(injector.deferred_key_releases.len(), 3);
    let past = Instant::now() - Duration::from_millis(2);
    let future = Instant::now() + Duration::from_secs(5);
    // Out-of-order queue: front (F12) is in the future, middle (F11) is already due,
    // and trailing modifier (RShift) is anchored to the latest due (future, not back/F11).
    injector.deferred_key_releases[0].due = future;
    injector.deferred_key_releases[1].due = past;
    injector.deferred_key_releases[2].due = future;

    assert_eq!(injector.next_due(), Some(past));
    injector.due().unwrap();

    // F11 released immediately even though F12 at front() is still pending; RShift stayed held.
    assert_eq!(calls(), [vec![injector.key_scan(0x7a, false, 0)]]);
    assert_eq!(injector.deferred_key_releases.len(), 2);
    assert_eq!(
        injector.next_due(),
        Some(future),
        "next_due must advance past the drained middle entry instead of busy-spinning"
    );
    assert!(injector.keys.contains(&0x7b) && injector.keys.contains(&0xa1));
    assert!(!injector.keys.contains(&0x7a));

    // When F12 and RShift become due, both drain in order (F12 before RShift).
    for entry in &mut injector.deferred_key_releases {
        entry.due = Instant::now() - Duration::from_millis(1);
    }
    injector.due().unwrap();
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x7b, false, 0)],
            vec![injector.key_scan(0xa1, false, 0)],
        ]
    );
    assert!(injector.deferred_key_releases.is_empty());
    assert!(injector.keys.is_empty());

    // Also verify deferred_key_release_due picks max(due) rather than back().due when
    // an out-of-order earlier entry sits at back().
    let mut mod_injector = recording();
    mod_injector.synthetic_tap_hold = DEFAULT_SYNTHETIC_TAP_HOLD;
    mod_injector
        .deferred_key_releases
        .push_back(DeferredKeyRelease {
            key: 0x7c,
            flags: 0,
            due: future,
        });
    mod_injector
        .deferred_key_releases
        .push_back(DeferredKeyRelease {
            key: 0x7d,
            flags: 0,
            due: past,
        });
    assert_eq!(
        mod_injector.deferred_key_release_due(0xa1, Instant::now()),
        Some(future)
    );
}

#[test]
fn deferred_synthetic_modifier_tap_flushes_before_subsequent_keypress_and_click() {
    let _controls = shared_controls();
    let mut injector = recording();
    injector.synthetic_tap_hold = DEFAULT_SYNTHETIC_TAP_HOLD;

    // 1. OSK / macro sends ShiftDown -> F13Down -> F13Up -> ShiftUp -> F14Down ("Ab" not "AB")
    // within 5 ms across a single pass or consecutive passes.
    assert!(
        injector
            .apply_all(&[
                key(0x10, true),
                key(0x7c, true),
                key(0x7c, false),
                key(0x10, false),
            ])
            .is_empty()
    );
    let _ = calls();
    assert_eq!(injector.deferred_key_releases.len(), 2);
    assert!(injector.keys.contains(&0xa0));

    // A different key (F14) arrives before 12 ms: F13Up and ShiftUp must flush BEFORE F14Down.
    injector.apply(&key(0x7d, true)).unwrap();
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x7c, false, 0)],
            vec![injector.key_scan(0xa0, false, 0)],
            vec![injector.key_scan(0x7d, true, 0)],
        ]
    );
    assert!(!injector.keys.contains(&0xa0));
    assert!(!HELD.lock().unwrap().contains_key(&(true, 0xa0)));
    injector.release_all();
    let _ = calls();

    // 2. Ctrl tap followed immediately by a different key in the SAME batch flushes CtrlUp first.
    assert!(
        injector
            .apply_all(&[
                key(0x11, true),
                key(0x84, true),
                key(0x84, false),
                key(0x11, false),
                key(0x85, true),
            ])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0xa2, true, 0)],
            vec![injector.key_scan(0x84, true, 0)],
            vec![injector.key_scan(0x84, false, 0)],
            vec![injector.key_scan(0xa2, false, 0)],
            vec![injector.key_scan(0x85, true, 0)],
        ]
    );
    assert!(!injector.keys.contains(&0xa2));
    injector.release_all();
    let _ = calls();

    // 3. Deferred Shift tap followed by a mouse click flushes ShiftUp before MouseButton down.
    assert!(
        injector
            .apply_all(&[
                key(0x10, true),
                key(0x80, true),
                key(0x80, false),
                key(0x10, false),
                click(6, true),
            ])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0xa0, true, 0)],
            vec![injector.key_scan(0x80, true, 0)],
            vec![injector.key_scan(0x80, false, 0)],
            vec![injector.key_scan(0xa0, false, 0)],
            vec![Injector::button(6, true)],
        ]
    );
    injector.release_all();
    let _ = calls();
}

#[test]
fn deferred_release_flush_preserves_pending_event_order() {
    let _controls = shared_controls();
    let mut injector = recording();
    injector.synthetic_tap_hold = DEFAULT_SYNTHETIC_TAP_HOLD;

    // 1. Defer F18 release, then send [Relative, F18 down] in one batch:
    // `Relative` is in `self.pending` without a keyboard press; F18 up must NOT jump ahead of it.
    assert!(
        injector
            .apply_all(&[key(0x81, true), key(0x81, false)])
            .is_empty()
    );
    let _ = calls();
    assert!(
        injector
            .apply_all(&[Event::Relative { x: 7, y: -3 }, key(0x81, true)])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [
            vec![Record::Relative { x: 7, y: -3 }],
            vec![injector.key_scan(0x81, false, 0)],
            vec![injector.key_scan(0x81, true, 0)],
        ]
    );
    injector.release_all();
    let _ = calls();

    // 2. Non-deferred KeyUp(F19) in `self.pending` before KeyDown(F18) when [F20 up, RShift up]
    // are deferred: F19 up must flush BEFORE the deferred releases and F18 down.
    injector.apply(&key(0x82, true)).unwrap();
    injector
        .key_pressed_at
        .insert(0x82, Instant::now() - Duration::from_millis(20));
    let _ = calls();
    assert!(
        injector
            .apply_all(&[
                key(0xa1, true),
                key(0x83, true),
                key(0x83, false),
                key(0xa1, false),
            ])
            .is_empty()
    );
    let _ = calls();
    assert!(
        injector
            .apply_all(&[key(0x82, false), key(0x81, true)])
            .is_empty()
    );
    assert_eq!(
        calls(),
        [
            vec![injector.key_scan(0x82, false, 0)],
            vec![injector.key_scan(0x83, false, 0)],
            vec![injector.key_scan(0xa1, false, 0)],
            vec![injector.key_scan(0x81, true, 0)],
        ]
    );
    injector.release_all();
    let _ = calls();
}

#[test]
fn stage_routes_synthetic_modifier_group_to_injection_only_for_non_vhf_target() {
    let _controls = shared_controls();
    let mut injector = recording();
    injector.policy.always_send_scancodes = false;
    let order = SEND_ORDER.lock().unwrap();

    // A layout-dependent A has no HID usage. Layout-independent F24 does.
    for (key, route) in [(0x41, MouseRoute::Injection), (0x87, MouseRoute::Auto)] {
        let event = Event::Keyboard {
            key,
            modifiers: keyboard_mouse::MODIFIER_SHIFT,
            flags: 1,
            down: true,
        };
        injector.stage(&event, &order).unwrap();
        assert_eq!(injector.pending.routes, [route; 3]);
        injector.pending.inputs.clear();
        injector.pending.routes.clear();
        injector.pending.events.clear();
        HELD.lock().unwrap().remove(&(true, u32::from(key)));
    }
    drop(order);

    // The repeat uses the same route, scoped to this chord.
    injector.repeat = Some((
        0x41,
        1,
        keyboard_mouse::MODIFIER_SHIFT,
        Instant::now() - Duration::from_millis(1),
    ));
    injector.due().unwrap();
    assert_eq!(injector.0.forced.get(), Some(MouseRoute::Injection));
    let repeat_calls = calls();
    assert_eq!(repeat_calls.len(), 1);
    assert_eq!(repeat_calls[0].len(), 3);
    injector.apply(&Event::Relative { x: 1, y: 0 }).unwrap();
    assert_eq!(injector.0.forced.get(), None);
}
