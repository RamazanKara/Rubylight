//! Unit tests for [`Gamepads`] release, device-removal recovery, refresh, and shared helpers.

use super::*;
use std::collections::VecDeque;

#[cfg_attr(target_os = "linux", path = "tests/feedback_touch.rs")]
mod feedback_touch;
#[cfg(windows)]
#[cfg_attr(target_os = "linux", path = "tests/past_xinput.rs")]
mod past_xinput;
#[cfg(windows)]
#[cfg_attr(target_os = "linux", path = "tests/sign_in.rs")]
mod sign_in;
#[cfg_attr(target_os = "linux", path = "tests/steam_profiles.rs")]
mod steam_profiles;
#[cfg(windows)]
#[cfg_attr(target_os = "linux", path = "tests/unseen_pads.rs")]
mod unseen_pads;

#[test]
fn two_clients_controller_zero_pads_have_distinct_usb_serials() {
    use attached::Slot as _;
    let (a, b) = (Slot::reserve().unwrap(), Slot::reserve().unwrap());
    assert_ne!(a.serial(), b.serial());
    assert_eq!(a.serial(), format!("BUTTERPOLLO{}", a.id()));
    assert!(a.serial().len() <= 16); // Switch 2 flash limit.
}

fn touch(id: u8, touchpad: u8, event: u8, pointer: u32) -> Event {
    Event::ControllerTouch {
        id,
        touchpad,
        event,
        pointer,
        x: 0.25,
        y: 0.5,
        pressure: 1.0,
    }
}

#[test]
fn release_skips_a_pad_that_holds_nothing_and_stays_loud_for_one_that_does() {
    // A backend without a driver handle: every report to it fails.
    let mut pads = Gamepads::open_options(
        butterpollo_input_policy::input_policy::USBIP_DUALSENSE,
        butterpollo_input_policy::input_policy::Policy::resolve(&Default::default()).unwrap(),
        Default::default(),
    )
    .unwrap();
    pads.profile = 0;
    // Plugged by a launch's controller preparation, then released at park.
    pads.active.insert(0, 15);
    pads.profiles.insert(0, 1);
    pads.release_all().unwrap();
    assert_eq!(pads.active.get(&0), Some(&15), "still plugged");

    let neutral = Event::Controller {
        id: 0,
        active: 1,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    };
    pads.states.insert(0, (neutral, Default::default()));
    assert!(
        pads.release_all().is_err(),
        "a pad with a state is released"
    );
    pads.states.clear();
    pads.pointers.insert((0, 17), 0);
    assert!(
        pads.release_all().is_err(),
        "a pad with a touch is released"
    );
    pads.pointers.clear();
    // An HTPC keyboard-only Guide press (`guide_override = Some(0)`) with no prior controller
    // state must NOT be skipped as untouched on disconnect, or Guide stays stuck down.
    pads.guide_override = Some(0);
    assert!(
        pads.release_all().is_err(),
        "a pad holding keyboard-driven Guide override must be released"
    );
    assert_eq!(pads.guide_override, None);
    // Drop would unplug through the missing handle and strand slot 15.
    pads.active.clear();
}

/// A Steam Controller's left grip touch and a Switch 2 Pro Controller's C
/// button share a flag; only the Steam Controller's pad may see it
/// (nightjar#125: the host masked the grip away for every pad).
#[test]
fn the_steam_controllers_left_grip_bit_reaches_its_own_pad() {
    use butterpollo_input_policy::input_policy::VHF_STEAM_CONTROLLER;
    use butterpollo_input_policy::switch2::BUTTON_C;
    assert_eq!(BUTTON_C, 0x0040_0000);
    assert_eq!(
        profile_button_word(Some(VHF_STEAM_CONTROLLER), BUTTON_C | 0x1000),
        BUTTON_C | 0x1000
    );
    // Every other pad has no grip sense, and its C press is not a button there.
    for profile in [None, Some(4), Some(6)] {
        assert_eq!(profile_button_word(profile, BUTTON_C | 0x1000), 0x1000);
    }
}

/// Windows retires the virtual pads when it leaves D0; the driver answers every
/// request with ERROR_DEVICE_REMOVED until its slot is created again, and no
/// other driver error is a reason to create one. The driver refusing the
/// handle itself (#138) closes the pads instead, which only its answer marks.
#[test]
fn only_the_drivers_device_removed_error_creates_the_pad_again() {
    use gamepad_backend::driver_lost;
    let removed = device_removed_error();
    assert!(device_removed(&removed));
    assert!(!driver_lost(&removed));
    assert!(device_removed(
        &removed.context("the gamepad driver could not report feedback")
    ));
    let refused = refused_error();
    assert!(!device_removed(&refused));
    assert!(driver_lost(&refused));
    #[cfg(windows)]
    assert!(format!("{refused:#}").contains("0x80070006"), "{refused:#}");
    let refused = refused.context("the gamepad driver could not plug a vhf_ds5 controller");
    assert!(driver_lost(&refused), "through added context");
    assert!(!device_removed(&refused));
    // A bare E_HANDLE, not from the driver, is neither.
    #[cfg(windows)]
    {
        let bare = anyhow::Error::new(windows::core::Error::from_hresult(E_HANDLE));
        assert!(!device_removed(&bare));
        assert!(!driver_lost(&bare));
    }
    assert!(!driver_lost(&gamepad_backend::driver_error(
        gamepad_backend::fake::removed()
    )));
    assert!(!device_removed(&anyhow::anyhow!("injected failure")));
    assert!(!driver_lost(&anyhow::anyhow!("injected failure")));
}

fn refused_error() -> anyhow::Error {
    gamepad_backend::fake::refused()
}

/// #138: a state the driver refuses the handle for marks the pads lost for
/// the gamepad thread to close; the pad is not created again in place.
#[test]
fn a_refused_handle_marks_the_pads_lost_without_creating_the_pad_again() {
    use butterpollo_session::gamepad_thread::Pads;
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    script(&mut pads).submits.push_back(Err(refused_error()));
    let error = Pads::apply(&mut pads, &state(0, 1)).unwrap_err();
    assert!(gamepad_backend::driver_lost(&error));
    assert!(Pads::lost(&pads));
    assert_eq!(script(&mut pads).calls, ["submit 2"], "no plug, no retry");
    assert!(!pads.recreated_at.contains_key(&0));
    // Slot 2 was never reserved here: closing must not free it.
    pads.active.clear();
    // Any other failure leaves the pads open.
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .submits
        .push_back(Err(anyhow::anyhow!("injected failure")));
    assert!(Pads::apply(&mut pads, &state(0, 1)).is_err());
    assert!(!Pads::lost(&pads));
    pads.active.clear();
}

/// #138: the refusal showed first in the feedback poll, 118 times a second.
/// One poll marks the pads lost, and none is a pad to create again.
#[test]
fn a_feedback_poll_refused_the_handle_marks_the_pads_lost() {
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .feedback
        .insert(2, VecDeque::from([Err(refused_error())]));
    assert!(pads.feedback().is_empty());
    assert!(pads.lost());
    assert_eq!(script(&mut pads).calls, ["feedback 2"], "no plug");
    pads.active.clear();
}

/// Lost pads are closed without unplug requests on the refused handle, and
/// their slots are free for the pads opened next rather than stranded.
#[test]
fn lost_pads_free_their_slots_without_unplugging() {
    let slot = Slot::reserve().unwrap();
    let global = slot.id();
    std::mem::forget(slot);
    let mut pads = scripted_pads();
    pads.active.insert(0, global);
    script(&mut pads)
        .unplugs
        .push_back(Err(anyhow::anyhow!("unplug sent on a refused handle")));
    pads.lost = true;
    drop(pads);
    assert!(!STRANDED.lock().unwrap().contains(&global));
    assert!(!SLOTS.lock().unwrap()[global as usize]);
}

/// A re-creation the driver refuses keeps the pad, so its next input tries
/// again, and a pad that is not plugged has nothing to create.
#[test]
fn a_recreate_without_the_driver_keeps_the_pad_for_the_next_attempt() {
    let mut pads = broken_pads();
    assert!(pads.recreate(0).is_ok(), "no pad, nothing to create");
    pads.active.insert(0, 15);
    pads.profiles.insert(0, 4);
    assert!(
        pads.recreate(0).is_err(),
        "the broken driver reports its error"
    );
    assert_eq!(pads.active.get(&0), Some(&15));
    assert_eq!(pads.profiles.get(&0), Some(&4));
    // A ViGEmBus pad goes through the same plug: the client replaces the
    // target in the same slot if its bus ever reports the device gone.
    #[cfg(windows)]
    {
        pads.backend = gamepad_backend::Backend::Vigem(vigem::Client::detached().unwrap());
    }
    pads.profiles
        .insert(0, butterpollo_input_policy::input_policy::VIGEM_X360);
    assert!(pads.recreate(0).is_err());
    assert_eq!(pads.active.get(&0), Some(&15));
    pads.active.clear();
}

/// Windows leaves D0: the VHF driver answers input with ERROR_DEVICE_REMOVED
/// until its slot is created again. The same slot is plugged, the state is
/// retried, and no second pad is made.
#[test]
fn a_device_removed_submit_creates_the_same_pad_again_and_retries_it() {
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .submits
        .push_back(Err(device_removed_error()));
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(
        script(&mut pads).calls,
        ["submit 2", "plug 2", "submit 2"],
        "the same slot is created again and the state retried once"
    );
    assert_eq!(pads.active.get(&0), Some(&2), "one pad, in its slot");
    assert_eq!(pads.active.len(), 1);
    assert_eq!(pads.profiles.get(&0), Some(&4));
    assert!(pads.recreated_at.contains_key(&0));

    // A driver that is still gone waits: no second plug within the second.
    script(&mut pads)
        .submits
        .push_back(Err(device_removed_error()));
    assert!(pads.apply(&state(0, 1)).is_err());
    assert_eq!(
        script(&mut pads)
            .calls
            .iter()
            .filter(|call| call.starts_with("plug"))
            .count(),
        1,
        "throttled"
    );
    pads.active.clear();
}

/// The one-second retry belongs to the pad, not to every pad a client has: a
/// second controller that is lost while the first waits is created again at
/// once.
#[test]
fn a_recreate_waits_a_second_for_that_pad_and_not_for_the_others() {
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.active.insert(1, 3);
    pads.profiles.insert(0, 4);
    pads.profiles.insert(1, 4);
    for id in [0, 1] {
        script(&mut pads)
            .submits
            .push_back(Err(device_removed_error()));
        pads.apply(&state(id, 0b11)).unwrap();
    }
    assert_eq!(
        script(&mut pads).calls,
        [
            "submit 2", "plug 2", "submit 2", "submit 3", "plug 3", "submit 3"
        ]
    );
    let now = Instant::now();
    assert!(pads.recreate_due(4, now));
    assert!(!pads.recreate_due(4, now + RECREATE_RETRY / 2));
    assert!(
        pads.recreate_due(4, now + RECREATE_RETRY),
        "asked again after the second"
    );
    pads.active.clear();
}

/// A game's rumble poll can find the pad gone before the player touches
/// anything; the slot is created again before the next controller state.
#[test]
fn a_feedback_poll_that_finds_the_device_gone_creates_the_pad_again() {
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .feedback
        .insert(2, VecDeque::from([Err(device_removed_error())]));
    assert!(pads.feedback().is_empty());
    assert_eq!(script(&mut pads).calls, ["feedback 2", "plug 2"]);
    assert_eq!(pads.active.get(&0), Some(&2));
    // The poll is throttled like the input path while the driver stays gone.
    script(&mut pads)
        .feedback
        .insert(2, VecDeque::from([Err(device_removed_error())]));
    assert!(pads.feedback().is_empty());
    assert_eq!(
        script(&mut pads)
            .calls
            .iter()
            .filter(|call| call.starts_with("plug"))
            .count(),
        1,
        "no plug within the second"
    );
    pads.active.clear();
}

/// A pad the client removed whose unplug the driver refused is never created
/// again by a feedback poll; a sleep that takes the device lets the deferred
/// unplug finish instead.
#[test]
fn a_feedback_poll_never_brings_back_a_pad_the_client_removed() {
    let slot = Slot::reserve().unwrap();
    let global = slot.id();
    std::mem::forget(slot);
    let mut pads = scripted_pads();
    pads.active.insert(0, global);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .unplugs
        .push_back(Err(anyhow::anyhow!("the driver is busy")));
    // The client's mask no longer has the controller: its removal is deferred.
    pads.apply(&state(0, 0)).unwrap();
    assert_eq!(pads.active.get(&0), Some(&global));
    assert!(pads.dropped.contains(&0));
    // The poll finds the device gone and the unplug now works: it is never
    // plugged again.
    script(&mut pads).feedback.insert(
        u32::from(global),
        VecDeque::from([Err(device_removed_error())]),
    );
    assert!(pads.feedback().is_empty());
    assert!(!pads.active.contains_key(&0), "the pad is gone");
    assert!(!pads.dropped.contains(&0));
    assert!(
        !SLOTS.lock().unwrap()[global as usize],
        "its slot is free again"
    );
    assert_eq!(
        script(&mut pads).calls,
        [
            format!("unplug {global}"),
            format!("feedback {global}"),
            format!("unplug {global}")
        ]
    );
}

#[test]
fn unchanged_controller_mask_retries_unplug_and_cleans_late_state() {
    let mut pads = scripted_pads();
    let slot = Slot::reserve().unwrap();
    let global = slot.id();
    std::mem::forget(slot);
    pads.active.insert(0, global);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .unplugs
        .push_back(Err(anyhow::anyhow!("driver busy")));
    pads.apply(&state(0, 0)).unwrap();
    assert!(pads.dropped.contains(&0));
    pads.apply(&state(0, 0)).unwrap();
    assert!(pads.active.is_empty());
    assert_eq!(
        script(&mut pads).calls,
        [format!("unplug {global}"), format!("unplug {global}")]
    );
    pads.apply(&Event::Motion {
        id: 0,
        kind: 2,
        xyz: [1., 0., 0.],
    })
    .unwrap();
    assert_eq!(pads.motion_seen, 1);
    pads.apply(&state(0, 0)).unwrap();
    assert_eq!(pads.motion_seen, 0);
    pads.remember(PadMemory {
        steam_at_arrival: BTreeMap::from([(0, true)]),
        steam_fallbacks: BTreeSet::from([0]),
        past_xinput: BTreeSet::from([0]),
        batteries: BTreeMap::from([(0, (2, 40))]),
    });
    pads.apply(&state(0, 0)).unwrap();
    assert_eq!(pads.memory(), PadMemory::default());
}

/// A client that sends the controller active again says the removal is over:
/// the pad must not be forgotten as removed by the next feedback poll.
#[test]
fn a_state_that_turns_a_pad_back_on_clears_its_deferred_removal() {
    let mut pads = scripted_pads();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    script(&mut pads)
        .unplugs
        .push_back(Err(anyhow::anyhow!("the driver is busy")));
    // The client's mask no longer has the controller: its removal is deferred.
    pads.apply(&state(0, 0)).unwrap();
    assert!(pads.dropped.contains(&0));
    // The next state has it back before the poll.
    pads.apply(&state(0, 1)).unwrap();
    assert!(
        !pads.dropped.contains(&0),
        "a pad the client turns on again is not being removed"
    );
    script(&mut pads).calls.clear();
    script(&mut pads)
        .feedback
        .insert(2, VecDeque::from([Err(device_removed_error())]));
    assert!(pads.feedback().is_empty());
    assert_eq!(
        script(&mut pads).calls,
        ["feedback 2", "plug 2"],
        "the poll re-creates the active pad instead of forgetting it"
    );
    pads.active.clear();
}

/// A back-button timeout due on two pads: one pad's failed submit must not
/// skip the other's update, and the last error is reported.
#[test]
fn refresh_updates_every_pad_and_returns_the_last_failure() {
    let mut pads = scripted_pads();
    pads.policy.back_button_timeout = Some(Duration::ZERO);
    for id in [0u16, 1] {
        pads.active.insert(id, id + 2);
        pads.profiles.insert(id, 4);
        pads.apply(&Event::Controller {
            id,
            active: 0b11,
            buttons: 0x20,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4],
        })
        .unwrap();
    }
    // The timeout has passed: both pads' back buttons are due.
    std::thread::sleep(Duration::from_millis(150));
    script(&mut pads).calls.clear();
    script(&mut pads).submits = VecDeque::from([
        Err(anyhow::anyhow!("first pad failed")),
        Err(anyhow::anyhow!("second pad failed")),
    ]);
    let error = pads.refresh().unwrap_err();
    assert!(format!("{error:#}").contains("second pad failed"));
    assert_eq!(
        script(&mut pads).calls,
        ["submit 2", "submit 3"],
        "the second pad was updated after the first failed"
    );
    pads.active.clear();
}

/// The back-button update takes the same device-removed path as a controller
/// state: the slot is created again and the update retried.
#[test]
fn refresh_recreates_a_pad_whose_driver_device_was_removed() {
    let mut pads = scripted_pads();
    pads.policy.back_button_timeout = Some(Duration::ZERO);
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x20,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    script(&mut pads).calls.clear();
    script(&mut pads).submits = VecDeque::from([Err(device_removed_error()), Ok(())]);
    pads.refresh().unwrap();
    assert_eq!(
        script(&mut pads).calls,
        ["submit 2", "plug 2", "submit 2"],
        "the slot was created again and the update retried"
    );
    pads.active.clear();
}

/// A multi-button `guide_button_chord` (`lb+rb+start+select`) triggers Guide
/// through `Gamepads` and suppresses all four chord buttons until release.
#[test]
fn custom_guide_button_chord_emulates_guide_on_gamepads() {
    let mut pads = scripted_pads();
    pads.policy.back_button_timeout = Some(Duration::ZERO);
    pads.policy.guide_button_chord =
        butterpollo_input_policy::input_policy::GuideButtonChord::parse("lb+rb+start+select")
            .unwrap();
    pads.active.insert(0, 2);
    pads.profiles.insert(0, 4);

    // Partial chord passes through without pressing Guide.
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x0100 | 0x0200 | 0x0010,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert_eq!(script(&mut pads).last_buttons, Some(0x0310));

    // Full chord fires Guide (0x0400) immediately and suppresses LB+RB+Start+Select.
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x0100 | 0x0200 | 0x0010 | 0x0020,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert_eq!(script(&mut pads).last_buttons, Some(0x0400));

    // Staggered release keeps remaining chord buttons suppressed until all four lift.
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x0010 | 0x0020,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert_eq!(script(&mut pads).last_buttons, Some(0x0400));

    // A physical paddle trigger (`r4`) still fires Guide even when `back_grip_r4` is mapped to A:
    // short press emits A, while firing suppresses R4 so A is not pressed alongside Guide.
    // Clear prior controller state so the 100 ms Guide pulse from the earlier scenario does not
    // carry over into these independent assertions.
    pads.states.clear();
    pads.policy.back_grips[0] =
        butterpollo_input_policy::input_policy::grip_target("back_grip_r4", "a");
    pads.policy.guide_button_chord =
        butterpollo_input_policy::input_policy::GuideButtonChord::parse("r4").unwrap();
    pads.policy.back_button_timeout = Some(Duration::from_millis(500));
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: butterpollo_input_policy::input_policy::PADDLES[0],
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert_eq!(script(&mut pads).last_buttons, Some(0x1000));

    pads.states.clear();
    pads.policy.back_button_timeout = Some(Duration::ZERO);
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: butterpollo_input_policy::input_policy::PADDLES[0],
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert_eq!(script(&mut pads).last_buttons, Some(0x0400));

    // Direct USB pads (`initial_usb_state`) apply Guide chord emulation while keeping native grips.
    pads.states.clear();
    pads.policy.back_button_timeout = Some(Duration::from_millis(500));
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: butterpollo_input_policy::input_policy::PADDLES[0],
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert!(matches!(
        pads.initial_usb_state(0),
        Some(Event::Controller { buttons, .. })
            if buttons == butterpollo_input_policy::input_policy::PADDLES[0]
    ));
    pads.policy.back_button_timeout = Some(Duration::ZERO);
    assert!(matches!(
        pads.initial_usb_state(0),
        Some(Event::Controller { buttons, .. }) if buttons == 0x0400
    ));
    pads.active.clear();
}

impl Gamepads {
    /// Every controller gets a pad that works without focus from `client`.
    #[cfg(windows)]
    pub(in crate::input) fn on_xinput(client: xinput_pad::Client) -> Self {
        use butterpollo_input_policy::input_policy::XINPUT_X360;
        let mut pads = broken_pads();
        pads.profile = XINPUT_X360;
        pads.available = 1 << (XINPUT_X360 - 1);
        pads.backend = gamepad_backend::Backend::Xinput(client);
        pads
    }
}

/// A driver whose answers a test scripts, for the paths that only a real
/// sleep can otherwise reach.
pub(super) fn scripted_pads() -> Gamepads {
    let mut pads = broken_pads();
    pads.profile = butterpollo_input_policy::input_policy::VHF_XBOX_SERIES;
    pads.available = 1 << (butterpollo_input_policy::input_policy::VHF_XBOX_SERIES - 1);
    pads.backend = gamepad_backend::Backend::Fake(Default::default());
    pads
}

fn script(pads: &mut Gamepads) -> &mut gamepad_backend::fake::Driver {
    match &mut pads.backend {
        gamepad_backend::Backend::Fake(driver) => driver,
        _ => unreachable!("scripted pads"),
    }
}

fn state(id: u16, active: u16) -> Event {
    Event::Controller {
        id,
        active,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    }
}

#[test]
fn vhf_playstation_reports_start_at_plug_and_follow_the_last_input_until_unplug() {
    use butterpollo_input_policy::input_policy::{VHF_DS4, VHF_DUALSENSE};
    let tick = Duration::from_millis(4);
    for profile in [VHF_DS4, VHF_DUALSENSE] {
        let mut pads = scripted_pads();
        pads.profile = profile;
        pads.available |= 1 << (profile - 1);
        pads.ensure_and_seed(0).unwrap();
        let slot = pads.active[&0];
        let submit = format!("submit {slot}");
        assert_eq!(
            script(&mut pads).calls,
            [format!("plug {slot}"), submit.clone()]
        );
        let start = pads.ps_reports[&0].1;
        script(&mut pads).calls.clear();
        pads.refresh_ps(start + Duration::from_millis(3)).unwrap();
        assert!(script(&mut pads).calls.is_empty());
        pads.refresh_ps(start + tick).unwrap();
        assert_eq!(script(&mut pads).calls, [submit]);

        // Age the previous send so only a new press can defer the next poll.
        pads.ps_reports.get_mut(&0).unwrap().1 = start - tick;
        pads.submit_state(0, 0x1000, 7, 9, &[1, 2, 3, 4]).unwrap();
        let (held, pressed) = pads.ps_reports[&0];
        assert!(pressed >= start);
        assert_eq!(held.sticks, [1, 2, 3, 4]);
        assert_eq!((held.left_trigger, held.right_trigger), (7, 9));
        script(&mut pads).calls.clear();
        pads.refresh_ps(pressed + Duration::from_millis(3)).unwrap();
        assert!(script(&mut pads).calls.is_empty());
        script(&mut pads).last_buttons = None;
        pads.refresh_ps(pressed + tick).unwrap();
        assert_eq!(script(&mut pads).last_buttons, Some(0x1000));

        pads.apply(&state(0, 0)).unwrap();
        assert!(pads.ps_reports.is_empty());
        script(&mut pads).calls.clear();
        pads.refresh_ps(pressed + tick * 2).unwrap();
        assert!(script(&mut pads).calls.is_empty());
    }
}

#[test]
fn vhf_playstation_stops_on_refusal_and_never_replays_into_an_xbox_pad() {
    use butterpollo_input_policy::input_policy::{VHF_DUALSENSE, VHF_XBOX_SERIES};
    let mut pads = scripted_pads();
    pads.profile = VHF_DUALSENSE;
    pads.available |= 1 << (VHF_DUALSENSE - 1);
    pads.apply(&state(0, 1)).unwrap();
    script(&mut pads)
        .submits
        .push_back(Err(anyhow::anyhow!("refused")));
    assert!(
        pads.refresh_ps(Instant::now() + Duration::from_millis(4))
            .is_err()
    );
    assert!(pads.ps_reports.is_empty());
    pads.apply(&state(0, 1)).unwrap();
    assert!(pads.ps_reports.contains_key(&0));
    pads.profile = VHF_XBOX_SERIES;
    pads.ensure_and_seed(0).unwrap();
    assert!(pads.ps_reports.is_empty());
    script(&mut pads).calls.clear();
    pads.refresh_ps(Instant::now() + Duration::from_secs(1))
        .unwrap();
    assert!(script(&mut pads).calls.is_empty());
}

#[test]
fn prepared_vhf_xbox_counts_the_actual_profiles_for_this_launch() {
    use butterpollo_input_policy::input_policy::VHF_DUALSENSE;
    let pads = GamepadThread::spawn_reported(
        || {
            let mut pads = scripted_pads();
            pads.profile = 0;
            pads.policy.auto_dualsense_features = true;
            pads.available |= 1 << (VHF_DUALSENSE - 1);
            Ok(pads)
        },
        Default::default(),
    )
    .unwrap();
    let arrival = |id, capabilities| Event::Arrival {
        id,
        kind: 1,
        capabilities,
        buttons: 0,
    };
    // Same client type, but Automatic gives the controller with motion a DualSense.
    pads.send(arrival(0, 0));
    pads.send(arrival(4, 0x10));
    pads.send(arrival(15, 0));
    assert!(pads.wait_ready(0x8011, Duration::from_secs(2)));
    assert_eq!(pads.prepared_vhf_xbox(0x8011), 2);
    assert_eq!(pads.prepared_vhf_xbox(0x8010), 1);
    assert_eq!(pads.prepared_vhf_xbox(0x0010), 0);

    // On reuse a new arrival can replace an Xbox pad at the same slot.
    pads.park();
    pads.activate();
    pads.send(arrival(15, 0x10));
    assert!(pads.wait_ready(0x8000, Duration::from_secs(2)));
    assert_eq!(pads.prepared_vhf_xbox(0x8000), 0);
    assert_eq!(pads.prepared_vhf_xbox(0x8011), 1);

    pads.send(state(0, 0));
    let deadline = Instant::now() + Duration::from_secs(2);
    while pads.plugged_pads() != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pads.prepared_vhf_xbox(0x8011), 0);
}

#[test]
fn prepared_vhf_xbox_includes_xbox_one_and_the_xinput_pad_and_excludes_vigem() {
    use butterpollo_input_policy::input_policy::{VHF_XBOX_ONE, VIGEM_X360, XINPUT_X360};
    let mut pads = broken_pads();
    pads.profiles.insert(0, VHF_XBOX_ONE);
    pads.profiles.insert(1, VIGEM_X360);
    pads.profiles.insert(2, XINPUT_X360);
    assert_eq!(pads.vhf_xbox_pads(), 0b101);
}

#[test]
fn forced_dualsense_remembers_only_the_latest_state_while_attaching() {
    let mut pads = scripted_pads();
    pads.profile = butterpollo_input_policy::input_policy::USBIP_DUALSENSE;
    pads.attaching.insert((attach::AttachKind::DualSense, 0), 1);
    pads.apply(&state(0, 1)).unwrap();
    let held = Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x1000,
        left_trigger: 55,
        right_trigger: 32,
        sticks: [12, -34, 56, -78],
    };
    pads.apply(&held).unwrap();
    assert!(pads.active.is_empty());
    assert_eq!(pads.initial_dualsense_state(0), Some(held));
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(pads.initial_dualsense_state(0), Some(state(0, 1)));
    pads.release_all().unwrap();
    assert!(pads.initial_dualsense_state(0).is_none());
    pads.apply(&state(0, 1)).unwrap();
    pads.apply(&state(0, 0)).unwrap();
    assert!(pads.initial_dualsense_state(0).is_none());
    assert!(pads.attaching.is_empty());
}

/// The two types only USB/IP has. A launch starts its game once nothing is unstarted.
#[test]
fn a_forced_usb_pad_is_unstarted_until_it_is_attached_and_failed_when_it_is_not() {
    use butterpollo_input_policy::input_policy::{USBIP_DUALSENSE, USBIP_SWITCH2};
    use butterpollo_session::gamepad_thread::testing::arrival;
    for profile in [USBIP_DUALSENSE, USBIP_SWITCH2] {
        let mut pads = scripted_pads();
        pads.profile = profile;
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let gate = std::sync::Mutex::new(gate);
        pads.test_attach_hook = Some(std::sync::Arc::new(move |_, _| {
            let _ = gate.lock().unwrap().recv();
            Ok(())
        }));
        pads.apply(&arrival(3, 2, 0)).unwrap();
        assert_eq!((pads.unstarted(), pads.failed()), (0b1000, 0), "{profile}");
        go.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !pads.attach_ready() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(pads.finish_attaches().is_err(), "the hook attaches nothing");
        assert_eq!(
            (pads.unstarted(), pads.failed()),
            (0b1000, 0b1000),
            "{profile}"
        );
    }
    // Any other type is there at once.
    let mut pads = scripted_pads();
    pads.apply(&arrival(3, 1, 0)).unwrap();
    assert_eq!((pads.unstarted(), pads.failed()), (0, 0));
}

#[test]
fn forced_dualsense_still_reports_a_failed_attach() {
    let mut pads = scripted_pads();
    pads.profile = butterpollo_input_policy::input_policy::USBIP_DUALSENSE;
    pads.test_attach_hook = Some(std::sync::Arc::new(|_, _| anyhow::bail!("attach failed")));
    pads.apply(&state(0, 1)).unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while !pads.attach_ready() && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(pads.finish_attaches().is_err());
    assert!(pads.apply(&state(0, 1)).is_err());
    assert!(pads.initial_dualsense_state(0).is_none());
}

#[test]
fn a_late_switch2_identity_starts_usbip_attach_and_respects_previous_failure() {
    use rubylight_protocol::controller_identity::{ControllerIdentity, NINTENDO, SWITCH2_PRO};
    use std::sync::{Arc, Mutex};
    let late_identity = Event::ControllerIdentity(ControllerIdentity {
        controller: 0,
        vendor: NINTENDO,
        product: SWITCH2_PRO,
    });
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&calls);
    let mut pads = scripted_pads();
    pads.profile = 0;
    pads.test_attach_hook = Some(Arc::new(move |kind, id| {
        assert_eq!(kind, attach::AttachKind::Switch2);
        seen.lock().unwrap().push(id);
        anyhow::bail!("no usbip in test")
    }));
    // Arrival came first, without identity, so the slot has a temporary VHF pad.
    pads.apply(&Event::Arrival {
        id: 0,
        kind: 3,
        capabilities: 0x30,
        buttons: 0,
    })
    .unwrap();
    assert!(pads.active.contains_key(&0));
    assert!(
        !pads
            .attaching
            .contains_key(&(attach::AttachKind::Switch2, 0))
    );

    // The late Switch 2 identity starts the USBIP attach and keeps one pad for the slot.
    pads.apply(&late_identity).unwrap();
    assert!(
        pads.attaching
            .contains_key(&(attach::AttachKind::Switch2, 0))
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pads.attach_ready() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    pads.finish_attaches().unwrap();
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(*calls.lock().unwrap(), [0], "one attach, no second one");
    assert!(pads.switch2_failed.contains(&0));
    assert!(pads.active.contains_key(&0), "the VHF fallback stayed");

    // A slot whose attach already failed does not retry it on another late identity.
    let retries = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&retries);
    let mut failed = scripted_pads();
    failed.profile = 0;
    failed.test_attach_hook = Some(Arc::new(move |_, id| {
        seen.lock().unwrap().push(id);
        anyhow::bail!("must not attach")
    }));
    failed
        .apply(&Event::Arrival {
            id: 0,
            kind: 3,
            capabilities: 0x30,
            buttons: 0,
        })
        .unwrap();
    failed.switch2_failed.insert(0);
    failed.apply(&late_identity).unwrap();
    assert!(retries.lock().unwrap().is_empty());
    assert!(
        !failed
            .attaching
            .contains_key(&(attach::AttachKind::Switch2, 0))
    );
    assert!(failed.active.contains_key(&0));
}

#[test]
fn retire_vhf_for_usbip_preserves_held_controls_and_guide_for_usb_pad_seeding() {
    let mut pads = scripted_pads();
    pads.profile = 0;
    // Temporary VHF pad receives held controls while USB/IP DualSense / Switch 2 attaches.
    let held = Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x3010,
        left_trigger: 120,
        right_trigger: 200,
        sticks: [1200, -3400, 5600, -7800],
    };
    pads.apply(&held).unwrap();
    assert!(pads.active.contains_key(&0));

    // Retiring the temporary VHF pad for USB/IP handoff must NOT wipe `self.states`
    // before `initial_dualsense_state` / `initial_usb_state` seeds the USB/IP pad.
    pads.retire_vhf_for_usbip(0);
    assert!(!pads.active.contains_key(&0));
    assert_eq!(pads.initial_dualsense_state(0), Some(held.clone()));
    assert_eq!(pads.initial_usb_state(0), Some(held));

    // Active `guide_override` merges onto the preserved held controls (never zeroed).
    pads.guide_override = Some(0);
    let expected_guide = Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x3010 | butterpollo_input_policy::guide_hotkey::GUIDE_BUTTON_BIT,
        left_trigger: 120,
        right_trigger: 200,
        sticks: [1200, -3400, 5600, -7800],
    };
    assert_eq!(
        pads.initial_dualsense_state(0),
        Some(expected_guide.clone())
    );
    assert_eq!(pads.initial_usb_state(0), Some(expected_guide));
}

#[test]
fn finish_attaches_deck_handoff_retires_vhf_and_preserves_held_state() {
    let mut pads = scripted_pads();
    pads.profile = 0;
    let held = Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x5000,
        left_trigger: 77,
        right_trigger: 144,
        sticks: [42, -84, 168, -336],
    };
    pads.apply(&held).unwrap();
    assert!(pads.active.contains_key(&0));

    let slot = Slot::reserve().unwrap();
    let deck = UsbDeck::stub(slot);
    pads.attaching.insert((attach::AttachKind::Deck, 0), 1);
    pads.attaches
        .lock()
        .unwrap()
        .push_back(attach::CompletedAttach {
            kind: attach::AttachKind::Deck,
            id: 0,
            generation: 1,
            outcome: attach::AttachOutcome::Deck(Ok(deck)),
        });
    pads.attach_pending
        .store(true, std::sync::atomic::Ordering::Release);
    pads.finish_attaches().unwrap();

    assert!(!pads.active.contains_key(&0));
    assert!(pads.decks.contains_key(&0));
    assert_eq!(pads.initial_usb_state(0), Some(held));

    // Disconnecting the controller clears its preserved state and detaches cleanly.
    pads.apply(&state(0, 0)).unwrap();
    assert!(pads.initial_usb_state(0).is_none());
    pads.wait_detach(None);
}

/// Its connection to usbip-win2 breaks mid-stream: Windows unplugged the pad, and the controller
/// did nothing until the driver attached it again half a minute later.
#[test]
fn a_usb_pad_that_lost_its_connection_is_attached_again_and_then_replaced() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut pads = scripted_pads();
    pads.profile = 0;
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    pads.test_attach_hook = Some({
        let asked = std::sync::Arc::clone(&asked);
        std::sync::Arc::new(move |kind: attach::AttachKind, id: u16| {
            assert_eq!((kind, id), (attach::AttachKind::Deck, 0));
            asked.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("no usbip-win2 in a test")
        })
    });
    let deck = butterpollo_input_policy::input_policy::CTYPE_STEAM;
    pads.arrivals.insert(0, (deck, 0x608));
    pads.arrivals.insert(1, (deck, 0x608));
    let held = Event::Controller {
        id: 0,
        active: 3,
        buttons: 0x1000,
        left_trigger: 9,
        right_trigger: 0,
        sticks: [1, 2, 3, 4],
    };
    pads.states.insert(0, (held.clone(), Default::default()));
    let unlinked = || UsbDeck::unlinked(Slot::reserve().unwrap());
    pads.decks.insert(0, unlinked());
    pads.decks
        .insert(1, UsbDeck::stub(Slot::reserve().unwrap()));

    let start = Instant::now();
    let check = |n: u32| start + attach::USB_CHECK * n;
    pads.replace_unlinked_usb_pads(check(0)).unwrap();
    pads.replace_unlinked_usb_pads(check(1) - Duration::from_millis(1))
        .unwrap();
    assert!(pads.decks.contains_key(&0), "one look is not enough");
    pads.replace_unlinked_usb_pads(check(1)).unwrap();
    assert!(!pads.decks.contains_key(&0));
    assert!(
        pads.active.contains_key(&0),
        "plays on a virtual pad meanwhile"
    );
    assert_eq!(pads.initial_usb_state(0), Some(held));
    let stops = |pads: &mut Gamepads| {
        let mut reports = pads.feedback();
        reports.retain(|report| *report == (0, 4, vec![0; 8]));
        reports.len()
    };
    assert_eq!((stops(&mut pads), stops(&mut pads)), (1, 0), "rumble stops");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pads.attach_ready() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1, "asked to attach it again");
    pads.finish_attaches().unwrap();

    let lose_again = |pads: &mut Gamepads, at: u32| {
        pads.deck_failed.clear();
        pads.retire_vhf_for_usbip(0);
        pads.decks.insert(0, unlinked());
        pads.replace_unlinked_usb_pads(check(at - 1)).unwrap();
        pads.replace_unlinked_usb_pads(check(at)).unwrap();
        assert!(!pads.decks.contains_key(&0) && pads.active.contains_key(&0));
    };
    // Attached again, and lost again much later: that is no reason to give it up.
    let span = butterpollo_session::gamepad_thread::LOST_SPAN.as_secs() as u32;
    lose_again(&mut pads, 1 + span);
    assert!(pads.deck_failed.is_empty());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pads.attach_ready() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(asked.load(Ordering::SeqCst), 2, "attached again as before");
    pads.finish_attaches().unwrap();
    // Soon after: like a failed attach until the controller arrives again.
    lose_again(&mut pads, 2 * span);
    assert!(pads.deck_failed.contains(&0));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    assert!(pads.decks.contains_key(&1), "a linked pad is left alone");
    pads.wait_detach(None);
}

/// usbip.exe may take 15 seconds, likeliest just after it lost a pad. The client's other
/// controllers stood still meanwhile.
#[test]
fn a_lost_usb_pad_is_replaced_without_waiting_for_its_detach() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut pads = scripted_pads();
    pads.profile = 0;
    pads.test_attach_hook = Some(std::sync::Arc::new(|_, _| {
        anyhow::bail!("no usbip-win2 in a test")
    }));
    let deck = butterpollo_input_policy::input_policy::CTYPE_STEAM;
    pads.arrivals.insert(0, (deck, 0x608));
    let detached = std::sync::Arc::new(AtomicBool::new(false));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let lost = UsbDeck::unlinked(Slot::reserve().unwrap()).on_detach({
        let detached = std::sync::Arc::clone(&detached);
        move || {
            let _ = released.recv_timeout(Duration::from_secs(10));
            detached.store(true, Ordering::SeqCst);
        }
    });
    pads.decks.insert(0, lost);

    let start = Instant::now();
    pads.replace_unlinked_usb_pads(start).unwrap();
    pads.replace_unlinked_usb_pads(start + attach::USB_CHECK)
        .unwrap();
    assert!(!pads.decks.contains_key(&0) && pads.active.contains_key(&0));
    pads.apply(&state(0, 1)).unwrap();
    assert!(
        !detached.load(Ordering::SeqCst),
        "neither the new pad nor the next input waited for it"
    );
    drop(release);
    pads.wait_detach(None);
    assert!(detached.load(Ordering::SeqCst), "teardown does wait");
}

/// Clients report the battery after the arrival and then only when it changes. A pad made after
/// that report, over USB/IP or once the driver was gone, showed a full one.
#[test]
fn a_pad_made_later_shows_the_battery_the_client_reported() {
    use butterpollo_input_policy::input_policy::VHF_DS4;
    let ds4_pads = || {
        let mut pads = scripted_pads();
        pads.profile = VHF_DS4;
        pads.available |= 1 << (VHF_DS4 - 1);
        pads
    };
    let arrival = Event::Arrival {
        id: 0,
        kind: 2,
        capabilities: 0,
        buttons: 0,
    };
    let levels = |pads: &mut Gamepads| -> Vec<(u8, u8)> {
        let calls = std::mem::take(&mut script(pads).battery_calls);
        calls
            .into_iter()
            .map(|(_, state, level)| (state, level))
            .collect()
    };
    let mut pads = ds4_pads();
    pads.apply(&arrival).unwrap();
    assert!(levels(&mut pads).is_empty());
    pads.apply(&Event::Battery {
        id: 0,
        state: 2,
        percent: 40,
    })
    .unwrap();
    assert_eq!(levels(&mut pads), [(2, 40)]);
    // After sleep the driver's pad is made again.
    pads.recreate(0).unwrap();
    assert_eq!(levels(&mut pads), [(2, 40)]);

    // The driver refused its handle: other pads take over.
    let mut reopened = ds4_pads();
    reopened.remember(pads.memory());
    reopened.apply(&arrival).unwrap();
    assert_eq!(levels(&mut reopened), [(2, 40)]);
    // The next controller in the slot does not inherit it.
    reopened.apply(&state(0, 0)).unwrap();
    reopened.apply(&arrival).unwrap();
    assert!(levels(&mut reopened).is_empty());

    // A DualSense finishes attaching over USB/IP.
    let pad = UsbDualSense::unlinked(Slot::reserve().unwrap());
    assert_eq!(pad.battery(), 0x2a, "a new one is full");
    pads.attaching.insert((attach::AttachKind::DualSense, 0), 1);
    pads.attaches
        .lock()
        .unwrap()
        .push_back(attach::CompletedAttach {
            kind: attach::AttachKind::DualSense,
            id: 0,
            generation: 1,
            outcome: attach::AttachOutcome::DualSense(Ok(pad)),
        });
    pads.attach_pending
        .store(true, std::sync::atomic::Ordering::Release);
    pads.finish_attaches().unwrap();
    assert_eq!(pads.dualsenses[&0].battery(), 0x04);
}

#[test]
fn profile_switch_unplug_failure_keeps_profiles_synced_with_active() {
    let mut driver = gamepad_backend::fake::Driver::default();
    driver
        .unplugs
        .push_back(Err(anyhow::anyhow!("transient unplug failure")));
    let mut pads = scripted_pads();
    pads.profile = 0;
    pads.available |= 1 << (butterpollo_input_policy::input_policy::VHF_DUALSENSE - 1);
    pads.backend = gamepad_backend::Backend::Fake(driver);
    pads.active.insert(0, 2);
    pads.profiles
        .insert(0, butterpollo_input_policy::input_policy::VHF_XBOX_SERIES);
    // Arrival announces Steam Deck/PlayStation capabilities that want a different profile.
    pads.arrivals.insert(0, (2, 0));
    let err = pads.ensure(0).unwrap_err();
    assert!(format!("{err:#}").contains("transient unplug failure"));
    assert_eq!(pads.active.get(&0), Some(&2));
    assert_eq!(
        pads.profiles.get(&0),
        Some(&butterpollo_input_policy::input_policy::VHF_XBOX_SERIES),
        "failed unplug during profile switch must not drop profiles entry while active remains"
    );
    pads.active.clear();
}

#[test]
fn usbip_disconnect_clears_guide_override() {
    let mut pads = scripted_pads();
    pads.profile = 0;
    let slot = Slot::reserve().unwrap();
    let deck = UsbDeck::stub(slot);
    pads.decks.insert(0, deck);
    pads.guide_override = Some(0);

    // Disconnecting controller 0 (e.g. last USB/IP pad leaving) clears `guide_override`.
    pads.apply(&state(0, 0)).unwrap();
    assert!(pads.decks.is_empty());
    assert_eq!(pads.guide_override, None);
    pads.wait_detach(None);

    // Disconnecting USB/IP pad 0 while pad 1 remains active also clears `guide_override`.
    let slot = Slot::reserve().unwrap();
    pads.decks.insert(0, UsbDeck::stub(slot));
    pads.active.insert(1, 3);
    pads.profiles
        .insert(1, butterpollo_input_policy::input_policy::VHF_XBOX_SERIES);
    pads.guide_override = Some(0);
    pads.apply(&state(1, 0b10)).unwrap();
    assert!(pads.decks.is_empty());
    assert_eq!(pads.guide_override, None);
    pads.active.clear();
    pads.wait_detach(None);
}

fn device_removed_error() -> anyhow::Error {
    gamepad_backend::fake::removed().into()
}

/// Gamepads whose driver handle is missing: every plug and unplug fails.
fn broken_pads() -> Gamepads {
    let mut pads = Gamepads::open_options(
        butterpollo_input_policy::input_policy::USBIP_DUALSENSE,
        butterpollo_input_policy::input_policy::Policy::resolve(&Default::default()).unwrap(),
        Default::default(),
    )
    .unwrap();
    pads.profile = 0;
    pads
}

#[test]
fn converted_rumble_stops_on_detach_even_when_the_last_pad_leaves() {
    use butterpollo_session::gamepad_thread::Pads;
    let mut pads = scripted_pads();
    let pad = UsbDualSense::unlinked(Slot::reserve().unwrap());
    pad.actuator_hit();
    pads.dualsenses.insert(0, pad);
    let buzz = pads.feedback();
    assert_eq!(buzz.len(), 1);
    assert_eq!(buzz[0].1, 0x010b);
    assert_ne!(buzz[0].2, [0; 4]);
    pads.reconcile_controllers(0).unwrap();
    assert!(pads.plugged() && pads.feedback_ready());
    assert_eq!(pads.feedback(), [(0, 0x010b, vec![0; 4])]);
    assert!(!pads.plugged());
    assert!(pads.feedback().is_empty());
}

fn wait_for_vhid_attach(pads: &mut Gamepads, id: u16) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        pads.finish_attaches().unwrap();
        if pads.vhid_pads.contains_key(&id) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for async rubylight_vhid attach on slot {id}");
}

#[test]
fn vhid_fake_driver_handles_dualsense_edge_and_steam_deck_when_opted_in() {
    use butterpollo_session::gamepad_thread::Pads;
    use rubylight_protocol::controller_identity::ControllerIdentity;
    use rubylight_vgamepad_proto::vhid_pad::{
        EDGE_BTN_BACK_RIGHT, EDGE_BTN_FN_LEFT, GetFeatureAction, HID_FEATURE_REPORT_CHANNEL_PROOF,
        PadKind,
    };

    let fake = vhid_pad::fake::FakeVhidDriver::new();
    let mut pads = scripted_pads();
    pads.profile = 0;
    pads.policy.native_hid_pads = true;
    pads.available |= 1 << (butterpollo_input_policy::input_policy::VHF_DUALSENSE - 1);
    pads.steam_running = || true;
    pads.vhid_opener = Some(fake.opener());
    pads.vhid_test_usbip_present = Some(false);

    // 1. DualSense Edge (054C:0DF2) spawns async attach and retires temporary VHF cleanly.
    pads.apply(&Event::ControllerIdentity(ControllerIdentity {
        controller: 0,
        vendor: 0x054C,
        product: 0x0DF2,
    }))
    .unwrap();
    pads.apply(&Event::Arrival {
        id: 0,
        kind: 2, // PlayStation
        capabilities: 0x37,
        buttons: 0xFFFF_FFFF,
    })
    .unwrap();
    wait_for_vhid_attach(&mut pads, 0);
    assert!(pads.plugged());
    assert_eq!(pads.vhid_pads[&0].kind(), PadKind::DualSenseEdge);
    assert!(
        pads.active.is_empty(),
        "temporary VHF pad must be retired on swap"
    );

    // Send buttons + Edge R4 (0x01_0000) and L5 (0x08_0000) paddles + triggers.
    pads.apply(&Event::Controller {
        id: 0,
        active: 1,
        buttons: 0x1000 | 0x01_0000 | 0x08_0000,
        left_trigger: 120,
        right_trigger: 240,
        sticks: [10_000, -10_000, 0, 0],
    })
    .unwrap();
    let opened = fake.opened();
    assert_eq!(opened.len(), 1);
    let ds_ctrl = &opened[0];
    assert!(ds_ctrl.mailbox.starts_with("Global\\rlvhid-boot-"));
    let report = ds_ctrl.last_input();
    assert_eq!(report[0], 0x01);
    assert_eq!(report[5], 120);
    assert_eq!(report[6], 240);
    assert_ne!(report[8] & 0x20, 0, "Cross/A set");
    assert_ne!(
        report[10] & EDGE_BTN_BACK_RIGHT,
        0,
        "Edge R4 paddle preserved"
    );
    assert_ne!(report[10] & EDGE_BTN_FN_LEFT, 0, "Edge L5 Fn preserved");

    // Post-adoption feature 0x84 proof writes are denied and reads return zeroed ds5_profile stub (never RLCP).
    let mut probe_84 = [0u8; 64];
    probe_84[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
    assert_eq!(
        ds_ctrl.inject_set_feature(&probe_84),
        rubylight_vgamepad_proto::vhid_pad::SetFeatureAction::DeniedProof
    );
    match ds_ctrl.query_get_feature(HID_FEATURE_REPORT_CHANNEL_PROOF) {
        GetFeatureAction::Reply { len: 64, reply } => {
            assert_eq!(reply[0], HID_FEATURE_REPORT_CHANNEL_PROOF);
            assert!(reply[1..].iter().all(|&b| b == 0));
        }
        other => panic!("expected zeroed ds5_profile 0x84 reply after adoption, got {other:?}"),
    }

    // Game output report (rumble + RGB lightbar + right trigger effect) flows back via Pads::feedback.
    let mut out = [0u8; 48];
    out[0] = 0x02;
    out[1] = 0x01 | 0x04; // rumble + R2 trigger
    out[2] = 0x04; // lightbar
    out[3] = 0xAA; // high motor
    out[4] = 0x55; // low motor
    out[11] = 0x02; // R2 weapon trigger mode
    out[45..48].copy_from_slice(&[0x11, 0x22, 0x33]);
    ds_ctrl.inject_game_output(&out);
    let fb = pads.feedback();
    assert!(
        fb.iter()
            .any(|(id, k, d)| *id == 0 && *k == 0x010b && d == &[0, 0x55, 0, 0xAA])
    );
    assert!(
        fb.iter()
            .any(|(id, k, d)| *id == 0 && *k == 0x5502 && d == &[0x11, 0x22, 0x33])
    );
    assert!(
        fb.iter()
            .any(|(id, k, d)| *id == 0 && *k == 0x5503 && d[0] == 4 && d[2] == 0x02)
    );

    // 2. Steam Deck (28DE:1205) attaches asynchronously through rubylight_vhid when opted in.
    pads.apply(&Event::ControllerIdentity(ControllerIdentity {
        controller: 1,
        vendor: 0x28DE,
        product: 0x1205,
    }))
    .unwrap();
    pads.apply(&Event::Arrival {
        id: 1,
        kind: 4, // CTYPE_STEAM
        capabilities: 0x0130,
        buttons: 0xFFFF_FFFF,
    })
    .unwrap();
    wait_for_vhid_attach(&mut pads, 1);
    assert_eq!(pads.vhid_pads[&1].kind(), PadKind::SteamDeck);
    assert_ne!(pads.steam_pads() & (1 << 1), 0);
    assert_eq!(pads.motion_rate_hz(1), VHF_STEAM_MOTION_RATE_HZ);

    let deck_ctrl = &fake.opened()[1];
    // 65-byte Steam rumble SET_FEATURE 0xEB flows through FeatureState + rate limiter.
    let mut deck_rumble = [0u8; 65];
    deck_rumble[1..10].copy_from_slice(&[0xEB, 0x07, 0x00, 0x00, 0x00, 0x34, 0x12, 0x78, 0x56]);
    deck_ctrl.inject_set_feature(&deck_rumble);
    let fb = pads.feedback();
    assert!(
        fb.iter()
            .any(|(id, k, d)| *id == 1 && *k == 0x010b && d == &[0x34, 0x12, 0x78, 0x56])
    );

    // 3. Surprise removal / WUDFHost exit cleans up vhid_pads, sends stop-rumble, and falls back.
    ds_ctrl.simulate_surprise_removal();
    let stop = pads.feedback();
    assert!(
        stop.iter()
            .any(|(id, k, d)| *id == 0 && *k == 4 && d == &[0; 8])
    );
    assert!(!pads.vhid_pads.contains_key(&0));
    pads.apply(&Event::Controller {
        id: 0,
        active: 0b11,
        buttons: 0x1000,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    })
    .unwrap();
    assert!(
        pads.active.contains_key(&0),
        "fell back cleanly to VHF after surprise removal"
    );
    pads.active.clear();
    pads.wait_detach(None);
}

#[test]
fn vhid_never_silently_switches_existing_vhf_or_usbip_players() {
    use rubylight_protocol::controller_identity::ControllerIdentity;

    // 1. Existing VHF DualSense player without opt-in (`native_hid_pads == false` default)
    //    stays on VHF even when rubylight_vhid is staged and usbip-win2 is absent.
    let fake_vhf = vhid_pad::fake::FakeVhidDriver::new();
    let mut pads_vhf = scripted_pads();
    pads_vhf.profile = 0;
    assert!(
        !pads_vhf.policy.native_hid_pads,
        "default must not opt in silently"
    );
    pads_vhf.available |= 1 << (butterpollo_input_policy::input_policy::VHF_DUALSENSE - 1);
    pads_vhf.steam_running = || true;
    pads_vhf.vhid_opener = Some(fake_vhf.opener());
    pads_vhf.vhid_test_usbip_present = Some(false);

    pads_vhf
        .apply(&Event::Arrival {
            id: 0,
            kind: 2,
            capabilities: 0x37,
            buttons: 0xFFFF_FFFF,
        })
        .unwrap();
    pads_vhf.finish_attaches().unwrap();
    assert!(
        pads_vhf.vhid_pads.is_empty() && fake_vhf.opened().is_empty(),
        "DualSense must stay on VHF unless native_hid_pads is chosen"
    );
    assert!(
        pads_vhf.active.contains_key(&0),
        "VHF DualSense plugged as before"
    );
    pads_vhf.active.clear();

    // 2. Existing usbip-win2 host stays on usbip-win2 even if native_hid_pads is opted in.
    let fake_usbip = vhid_pad::fake::FakeVhidDriver::new();
    let mut pads = scripted_pads();
    pads.profile = 0;
    pads.policy.native_hid_pads = true;
    pads.available |= 1 << (butterpollo_input_policy::input_policy::VHF_DUALSENSE - 1);
    pads.steam_running = || true;
    pads.vhid_opener = Some(fake_usbip.opener());
    pads.vhid_test_usbip_present = Some(true);
    pads.test_attach_hook = Some(std::sync::Arc::new(|_, _| Ok(())));

    pads.apply(&Event::ControllerIdentity(ControllerIdentity {
        controller: 0,
        vendor: 0x28DE,
        product: 0x1205,
    }))
    .unwrap();
    pads.apply(&Event::Arrival {
        id: 0,
        kind: 4,
        capabilities: 0x0130,
        buttons: 0xFFFF_FFFF,
    })
    .unwrap();
    assert!(
        pads.vhid_pads.is_empty() && fake_usbip.opened().is_empty(),
        "Steam Deck must stay on usbip-win2 when usbip-win2 is installed"
    );

    pads.apply(&Event::Arrival {
        id: 1,
        kind: 2,
        capabilities: 0x8037,
        buttons: 0xFFFF_FFFF,
    })
    .unwrap();
    assert!(
        pads.vhid_pads.is_empty() && fake_usbip.opened().is_empty(),
        "DualSense must stay on usbip-win2 when usbip-win2 is installed"
    );
    pads.active.clear();
    pads.wait_detach(None);
}
