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
