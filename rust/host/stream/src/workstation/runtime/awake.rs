//! Keeps the PC from falling asleep by itself while somebody works on it from a device.
//!
//! Windows sees nobody at the PC then, because Work's input goes to its windows as messages.
//! Only a device that has Work in front counts, not a Work that is merely open. On battery
//! Windows' own rules apply, and sleep that a person asks for always works.

use crate::wake::PowerSystem;
use std::time::{Duration, Instant};

/// As `powercfg /requests` shows it.
const REASON: &str = "Somebody uses the second desktop on this PC from a device";
/// For how long somebody was only in between: another window, a short look elsewhere.
const AFTER: Duration = Duration::from_secs(60);
/// A browser doesn't say whether Work is in front, only when its user last did something.
const AFTER_BROWSER: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(super) struct StayAwake {
    held: Option<Box<dyn Send>>,
    refused: bool,
}

/// Whether somebody works on it now. `front` is when a device last had Work in front,
/// `browser` when somebody last did something in a browser.
pub(super) fn in_use(front: Option<Instant>, browser: Option<Instant>, now: Instant) -> bool {
    let within =
        |at: Option<Instant>, time| at.is_some_and(|at| now.saturating_duration_since(at) < time);
    within(front, AFTER) || within(browser, AFTER_BROWSER)
}

impl StayAwake {
    pub fn tick(&mut self, in_use: bool, power: &dyn PowerSystem) {
        if !in_use || power.on_battery() {
            self.refused = false;
            if self.held.take().is_some() {
                tracing::info!("nobody uses Work from a device: Windows may let this PC sleep");
            }
        } else if self.held.is_none() && !self.refused {
            match power.hold_awake(REASON) {
                Ok(request) => {
                    tracing::info!("Work is used from a device: this PC stays awake");
                    self.held = Some(request);
                }
                Err(error) => {
                    self.refused = true;
                    tracing::warn!(error = %format!("{error:#}"), "this PC may fall asleep while Work is used");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wake::fake::Fake;
    use std::sync::atomic::Ordering;

    #[test]
    fn only_a_device_with_work_in_front_counts() {
        let now = Instant::now() + Duration::from_secs(3600);
        let ago = |seconds| Some(now - Duration::from_secs(seconds));
        for (front, browser, wanted) in [
            (None, None, false),
            (ago(0), None, true),
            (ago(59), None, true),
            (ago(60), None, false),
            (None, ago(599), true),
            (None, ago(600), false),
            (ago(600), ago(60), true),
        ] {
            assert_eq!(in_use(front, browser, now), wanted, "{front:?} {browser:?}");
        }
    }

    #[test]
    fn the_pc_stays_awake_for_as_long_as_work_is_used_and_never_on_battery() {
        let pc = Fake::new();
        let held = || pc.held.load(Ordering::SeqCst);
        let mut awake = StayAwake::default();
        awake.tick(false, &*pc);
        assert_eq!(held(), 0);
        for _ in 0..3 {
            awake.tick(true, &*pc);
            assert_eq!(held(), 1);
        }
        pc.battery.store(true, Ordering::SeqCst);
        awake.tick(true, &*pc);
        assert_eq!(held(), 0);
        pc.battery.store(false, Ordering::SeqCst);
        awake.tick(true, &*pc);
        assert_eq!(held(), 1);
        awake.tick(false, &*pc);
        assert_eq!(held(), 0);
        assert_eq!(pc.holds.load(Ordering::SeqCst), 2);
    }
}
