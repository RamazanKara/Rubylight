//! When the pads ask for the sign-in screen: the touch keyboard behind the lock screen starts
//! with the first controller.

use super::*;

/// How often this test's pads asked for the sign-in screen.
fn asked() -> u32 {
    crate::input::lock_curtain::tests::ASKED.with(std::cell::Cell::get)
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
