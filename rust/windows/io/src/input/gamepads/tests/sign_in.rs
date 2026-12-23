//! When the pads ask for the sign-in screen: the touch keyboard behind the lock screen starts
//! with the first controller.

use super::*;
use crate::input::keyboard_scale::{
    self,
    tests::{Pc, pc},
};

/// How often this test's pads asked for the sign-in screen.
fn asked() -> u32 {
    crate::input::lock_curtain::tests::ASKED.with(std::cell::Cell::get)
}

/// What the driver was asked for `slot` since the last call, without the slot.
fn asked_of_the_driver(pads: &mut Gamepads, slot: u16) -> Vec<String> {
    std::mem::take(&mut script(pads).calls)
        .iter()
        .filter_map(|call| call.strip_suffix(&format!(" {slot}")).map(str::to_owned))
        .collect()
}

#[test]
fn the_first_controller_asks_for_the_sign_in_screen_before_it_plugs_in() {
    let _stranded = stranded_slots();
    let mut pads = scripted_pads();
    assert_eq!(asked(), 0);
    pads.apply(&state(0, 1)).unwrap();
    assert!(pads.active.contains_key(&0));
    assert_eq!(asked(), 1);
    // Neither its next input nor a second controller.
    pads.apply(&state(0, 1)).unwrap();
    pads.apply(&state(1, 3)).unwrap();
    assert!(pads.active.contains_key(&1));
    assert_eq!(asked(), 1);
}

#[test]
fn it_is_asked_for_again_only_once_every_controller_has_left() {
    let _stranded = stranded_slots();
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    pads.apply(&state(1, 3)).unwrap();
    pads.apply(&state(0, 2)).unwrap();
    pads.apply(&state(0, 3)).unwrap();
    assert_eq!(asked(), 1, "the other controller stayed");
    pads.apply(&state(0, 0)).unwrap();
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(asked(), 2);
}

/// Every input of a DualSense over USB/IP asked Windows what is in front, and once the PC was
/// locked, a drifting stick lifted the curtain.
#[test]
fn the_input_of_a_dualsense_over_usbip_never_asks_again() {
    let mut pads = scripted_pads();
    pads.profile = butterpollo_input_policy::input_policy::USBIP_DUALSENSE;
    pads.test_attach_hook = Some(std::sync::Arc::new(|_, _| anyhow::bail!("attach failed")));
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(asked(), 1, "before it attaches");
    pads.apply(&state(0, 1)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pads.attach_ready() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(pads.finish_attaches().is_err());
    assert!(
        pads.apply(&state(0, 1)).is_err(),
        "it could not be attached"
    );
    assert_eq!(asked(), 1);
    let pad = dualsense_pad::DualSensePad::unlinked(Slot::reserve().unwrap());
    pads.dualsenses.insert(0, pad);
    pads.apply(&state(0, 1)).unwrap();
    assert!(pads.active.is_empty());
    assert_eq!(asked(), 1, "attached");
}

/// Most streams start on an unlocked PC. There no controller waits for the displays or is
/// unplugged, no thread starts, and the PC's processes are not even listed.
#[test]
fn on_an_unlocked_pc_nothing_is_done_for_the_sign_in_screens_keyboard() {
    let _stranded = stranded_slots();
    for in_front in [false, true] {
        pc(|pc| *pc = Pc::with_a_stale_keyboard(false, in_front));
        let mut pads = scripted_pads();
        pads.apply(&state(0, 1)).unwrap();
        let slot = pads.active[&0];
        assert_eq!(asked_of_the_driver(&mut pads, slot), ["plug", "submit"]);
        pads.refresh_sign_in_keyboard();
        keyboard_scale::tests::sign_in_came_to_the_front();
        pads.refresh_due_keyboard();
        assert!(!keyboard_scale::take_due(), "dropped");
        assert!(asked_of_the_driver(&mut pads, slot).is_empty());
        assert_eq!(pc(|pc| (pc.looks, pc.watches)), Some((0, 0)));
        assert_eq!(pc(|pc| pc.keyboards.len()), Some(1));
    }
}

#[test]
fn at_the_sign_in_screen_a_keyboard_of_another_scale_is_ended_before_the_first_controller() {
    let _stranded = stranded_slots();
    pc(|pc| *pc = Pc::with_a_stale_keyboard(true, true));
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    assert!(pads.active.contains_key(&0));
    assert_eq!(pc(|pc| pc.keyboards.len()), Some(0));
    // Its slot would count as another device's controller.
    drop(pads);
    // With a lock picture in front that does not lift, it stays, and is replaced later.
    pc(|pc| *pc = Pc::with_a_stale_keyboard(true, false));
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(pc(|pc| (pc.keyboards.len(), pc.watches)), Some((1, 1)));
}

/// With pads kept from an earlier stream, all of them go before the first one comes back.
#[test]
fn kept_controllers_are_plugged_in_again_for_a_fresh_keyboard() {
    let _stranded = stranded_slots();
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    pads.apply(&state(1, 3)).unwrap();
    let (a, b) = (pads.active[&0], pads.active[&1]);
    script(&mut pads).calls.clear();
    pc(|pc| *pc = Pc::with_a_stale_keyboard(true, true));
    pads.refresh_sign_in_keyboard();
    assert_eq!(pc(|pc| pc.keyboards.len()), Some(0));
    assert_eq!(
        script(&mut pads).calls,
        [
            format!("unplug {a}"),
            format!("unplug {b}"),
            format!("plug {a}"),
            format!("plug {b}")
        ]
    );
}

/// Windows starts the keyboard only with the PC's first controller: while another one stays, none
/// would come in place of the one that was ended.
#[test]
fn a_keyboard_stays_while_another_controller_stays_plugged_in() {
    let _stranded = stranded_slots();
    let stale = || pc(|pc| *pc = Pc::with_a_stale_keyboard(true, true));
    let ended = || pc(|pc| pc.keyboards.is_empty()).unwrap();
    // Another device's pad, before this one's first.
    let other = Slot::reserve().unwrap();
    stale();
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    assert!(!ended());
    script(&mut pads).calls.clear();
    let look = |pads: &mut Gamepads| {
        pads.refresh_sign_in_keyboard();
        keyboard_scale::tests::sign_in_came_to_the_front();
        pads.refresh_due_keyboard();
    };
    look(&mut pads);
    assert!(!ended());
    drop(other);
    // This device's own DualSense over USB/IP.
    let pad = dualsense_pad::DualSensePad::unlinked(Slot::reserve().unwrap());
    pads.dualsenses.insert(1, pad);
    look(&mut pads);
    assert!(!ended());
    pads.dualsenses.clear();
    // One that is being attached, and one the driver would not let go.
    pads.attaching.insert((attach::AttachKind::DualSense, 1), 1);
    look(&mut pads);
    pads.attaching.clear();
    pads.dropped.insert(0);
    look(&mut pads);
    pads.dropped.clear();
    assert!(!ended());
    assert!(script(&mut pads).calls.is_empty(), "nothing is unplugged");
    look(&mut pads);
    assert!(ended());
}

/// A pad that did not come back stayed listed without existing, and no later input plugged it in.
#[test]
fn a_controller_that_did_not_come_back_is_plugged_in_at_its_next_input() {
    let _stranded = stranded_slots();
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    pads.apply(&state(1, 3)).unwrap();
    let (stays, fails) = (pads.active[&0], pads.active[&1]);
    // A pad that shows a battery gets it back.
    pads.profiles.insert(0, 5);
    pads.batteries.insert(0, (1, 50));
    let driver = script(&mut pads);
    driver.calls.clear();
    driver.plugs = VecDeque::from([Ok(()), Err(anyhow::anyhow!("refused"))]);
    pc(|pc| *pc = Pc::with_a_stale_keyboard(true, true));
    pads.refresh_sign_in_keyboard();
    assert_eq!(script(&mut pads).battery_calls, [(u32::from(stays), 1, 50)]);
    assert!(pads.active.contains_key(&0));
    assert!(!pads.active.contains_key(&1) && !pads.profiles.contains_key(&1));
    assert!(!SLOTS.lock().unwrap()[usize::from(fails)], "free again");

    script(&mut pads).calls.clear();
    pads.apply(&state(1, 3)).unwrap();
    let slot = pads.active[&1];
    assert_eq!(asked_of_the_driver(&mut pads, slot), ["plug", "submit"]);
}

/// One the driver would not unplug is still there: nothing is plugged in over it.
#[test]
fn a_controller_that_would_not_go_is_left_as_it_is() {
    let _stranded = stranded_slots();
    let mut pads = scripted_pads();
    pads.apply(&state(0, 1)).unwrap();
    let slot = pads.active[&0];
    let driver = script(&mut pads);
    driver.calls.clear();
    driver.unplugs = VecDeque::from([Err(anyhow::anyhow!("busy"))]);
    pc(|pc| *pc = Pc::with_a_stale_keyboard(true, true));
    pads.refresh_sign_in_keyboard();
    assert_eq!(asked_of_the_driver(&mut pads, slot), ["unplug"]);
    assert_eq!(pads.active.get(&0), Some(&slot));
}
