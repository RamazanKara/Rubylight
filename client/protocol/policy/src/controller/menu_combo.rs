//! The stream menu combo while the stream menu is open: the chosen buttons held together close the
//! menu, as they opened it, without the menu acting on the buttons pressed on the way.
//!
//! Every combo a player can choose holds both shoulders, and LB and RB are tile buttons in the
//! menu. So with a combo set, a shoulder's press waits for its release (it runs then, unless the
//! other shoulder joined it), every button pressed while both shoulders are down is the combo's,
//! and the combo's last button closes the menu. With no combo (Unset) every button passes as before.
//! Masks are in the caller's bit space (Android's `button` flags, desktop's `1 << SDL_GamepadButton`);
//! `shoulders` is LB | RB in that space.

/// What the menu does with one button change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The menu takes the button as it always has.
    Pass,
    /// The menu ignores the button: it is part of a combo, or the release of a press it ignored.
    Swallow,
    /// A shoulder held back on its press was let go alone: press and release it now.
    Replay,
    /// The combo is complete: close the menu.
    Close,
}

/// The menu's view of the held buttons, from the menu opening until it closes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    held: u32,
    /// Buttons whose press the menu did not see, so their release is not its either.
    swallowed: u32,
    /// Shoulders held back on their press, run on release unless a combo began meanwhile.
    deferred: u32,
    /// Both shoulders have been down together since the buttons were last all up.
    chorded: bool,
}

impl Gate {
    /// The gate as four ints for a caller that keeps it across JNI (Android's stream menu sheet).
    pub fn pack(&self) -> [u32; 4] {
        [self.held, self.swallowed, self.deferred, u32::from(self.chorded)]
    }

    /// The gate [`Self::pack`] gave.
    pub fn unpack(raw: [u32; 4]) -> Self {
        Self { held: raw[0], swallowed: raw[1], deferred: raw[2], chorded: raw[3] != 0 }
    }

    /// Whether a release of `bit` is one the menu did not see pressed (for key repeats).
    pub fn swallows(&self, bit: u32) -> bool {
        self.swallowed & bit != 0
    }

    /// One button (`bit`) going down or up, with the chosen combo's mask (0: Unset).
    pub fn step(&mut self, bit: u32, down: bool, combo: u32, shoulders: u32) -> Step {
        if down {
            self.held |= bit;
            if combo == 0 {
                return Step::Pass;
            }
            if self.held & shoulders == shoulders {
                self.chorded = true;
            }
            if self.held == combo {
                self.swallowed |= self.held;
                self.deferred = 0;
                return Step::Close;
            }
            if self.chorded || bit & shoulders != 0 {
                self.swallowed |= bit;
                if bit & shoulders != 0 && !self.chorded {
                    self.deferred |= bit;
                }
                if self.chorded {
                    self.deferred = 0;
                }
                return Step::Swallow;
            }
            Step::Pass
        } else {
            // With a combo set, a release the gate never saw pressed is the end of the chord that
            // opened the menu, not the menu's.
            if combo != 0 && self.held & bit == 0 {
                return Step::Swallow;
            }
            self.held &= !bit;
            let step = if self.deferred & bit != 0 {
                Step::Replay
            } else if self.swallowed & bit != 0 {
                Step::Swallow
            } else {
                Step::Pass
            };
            self.deferred &= !bit;
            self.swallowed &= !bit;
            if self.held == 0 {
                self.chorded = false;
            }
            step
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad_constants::button::{A, B, LB, RB, X, Y};

    const SHOULDERS: u32 = LB | RB;

    fn run(gate: &mut Gate, combo: u32, presses: &[(u32, bool)]) -> Vec<Step> {
        presses.iter().map(|&(bit, down)| gate.step(bit, down, combo, SHOULDERS)).collect()
    }

    #[test]
    fn packing_keeps_the_gate() {
        let mut gate = Gate::default();
        run(&mut gate, LB | RB | A | B, &[(LB, true), (RB, true)]);
        assert_eq!(Gate::unpack(gate.pack()), gate);
        assert!(gate.swallows(LB) && !gate.swallows(A));
    }

    #[test]
    fn unset_passes_every_button() {
        let mut gate = Gate::default();
        let steps = run(&mut gate, 0, &[(LB, true), (RB, true), (X, true), (Y, true), (Y, false), (LB, false)]);
        assert!(steps.iter().all(|s| *s == Step::Pass), "{steps:?}");
    }

    #[test]
    fn the_combo_closes_the_menu_and_nothing_on_the_way_acts() {
        let combo = LB | RB | X | Y;
        let mut gate = Gate::default();
        let steps = run(&mut gate, combo, &[(LB, true), (RB, true), (X, true), (Y, true), (X, false), (Y, false), (RB, false), (LB, false)]);
        assert_eq!(steps[..4], [Step::Swallow, Step::Swallow, Step::Swallow, Step::Close]);
        assert!(steps[4..].iter().all(|s| *s == Step::Swallow), "{steps:?}");
        assert_eq!(gate, Gate::default());
    }

    #[test]
    fn a_shoulder_alone_runs_on_release_and_other_buttons_pass() {
        let combo = LB | RB | A | B;
        let mut gate = Gate::default();
        assert_eq!(run(&mut gate, combo, &[(LB, true), (LB, false)]), [Step::Swallow, Step::Replay]);
        assert_eq!(run(&mut gate, combo, &[(X, true), (X, false), (A, true), (A, false)]), [Step::Pass; 4]);
        // A shoulder over a face button still waits; the face button's release is the menu's.
        assert_eq!(run(&mut gate, combo, &[(A, true), (RB, true), (A, false), (RB, false)]), [Step::Pass, Step::Swallow, Step::Pass, Step::Replay]);
    }

    #[test]
    fn both_shoulders_without_finishing_run_nothing() {
        let combo = LB | RB | A | B;
        let mut gate = Gate::default();
        let steps = run(&mut gate, combo, &[(LB, true), (RB, true), (X, true), (X, false), (RB, false), (LB, false)]);
        assert!(steps.iter().all(|s| *s == Step::Swallow), "{steps:?}");
        // Afterwards a shoulder alone runs again.
        assert_eq!(run(&mut gate, combo, &[(RB, true), (RB, false)]), [Step::Swallow, Step::Replay]);
    }

    #[test]
    fn the_buttons_that_opened_the_menu_are_not_its() {
        let combo = LB | RB | A | B;
        let mut gate = Gate::default();
        let steps = run(&mut gate, combo, &[(A, false), (B, false), (LB, false), (RB, false)]);
        assert!(steps.iter().all(|s| *s == Step::Swallow), "{steps:?}");
        assert_eq!(run(&mut gate, combo, &[(A, true), (A, false)]), [Step::Pass, Step::Pass]);
    }
}
