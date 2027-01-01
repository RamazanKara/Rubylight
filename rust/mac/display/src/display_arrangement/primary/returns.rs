//! A display's returns belong to the stream, independent of login and sleep timing.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Three repairs after the initial layout. Some adapters get a new id on every reconnect,
/// so also bound the number of repairs for the whole layout.
const PER_DISPLAY: u8 = 3;
const TOTAL: u8 = 2 * PER_DISPLAY;

#[derive(Default)]
pub(super) struct Away {
    attempts: BTreeMap<u32, u8>,
    repairs: u8,
    stopped: bool,
    pub(super) kept_on: Arc<AtomicBool>,
}

impl Away {
    pub(super) fn kept(&self, id: u32) -> bool {
        self.stopped || self.attempts.get(&id).is_some_and(|&n| n > PER_DISPLAY)
    }

    /// Charge only the displays that returned with their own desktop, once per repair,
    /// never for a poll, a colour profile, or another screen's return. Whether any just
    /// exhausted its allowance and must be released from the old helper.
    pub(super) fn returning(&mut self, desktops: &[u32]) -> bool {
        let mut release = false;
        for &id in desktops {
            if self.kept(id) {
                continue;
            }
            if self.repairs == TOTAL {
                self.stopped = true;
                release = true;
                break;
            }
            let count = self.attempts.entry(id).or_default();
            *count += 1;
            release |= *count > PER_DISPLAY;
        }
        if release {
            self.kept_on.store(true, Ordering::Release);
        }
        if desktops.iter().any(|&id| !self.kept(id)) {
            self.repairs += 1;
        }
        release
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Logins, SETTLE};
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn regular_returns_stop_even_after_quiet_intervals() {
        for seconds in [12, 30] {
            let start = Instant::now();
            let mut logins = Logins {
                until: start + SETTLE,
            };
            let mut away = Away::default();
            let mut releases = 0;
            for turn in 1..=25 {
                let now = start + Duration::from_secs(turn * seconds);
                assert!(!logins.settling(false, now));
                assert!(!away.returning(&[]));
                releases += u8::from(away.returning(&[1]));
                assert_eq!(away.kept(1), turn > 3);
            }
            assert_eq!((away.repairs, releases), (3, 1));
            assert!(away.kept_on.load(Ordering::Acquire));
        }
    }

    #[test]
    fn a_single_return_after_an_hour_is_repaired() {
        let start = Instant::now();
        let mut logins = Logins {
            until: start + SETTLE,
        };
        assert!(!logins.settling(false, start + Duration::from_secs(3600)));
        let mut away = Away::default();
        assert!(!away.returning(&[1]));
        assert!(!away.kept(1));
        assert_eq!(away.repairs, 1);
    }

    #[test]
    fn a_second_display_gets_its_own_attempts_even_during_login() {
        let now = Instant::now();
        let mut logins = Logins { until: now };
        let mut away = Away::default();
        for _ in 0..3 {
            assert!(!away.returning(&[1]));
        }
        assert!(logins.settling(true, now));
        assert!(away.returning(&[1, 2]));
        assert!(away.kept(1) && !away.kept(2));
        assert!(logins.settling(false, now + Duration::from_secs(2)));
        assert!(!away.returning(&[1, 2]));
        assert!(away.kept(1) && !away.kept(2));
        assert_eq!(away.repairs, 5);
    }

    #[test]
    fn changing_ids_cannot_restart_repairs_forever() {
        let mut away = Away::default();
        for id in 1..=100 {
            assert_eq!(away.returning(&[id]), id == u32::from(TOTAL) + 1);
        }
        assert_eq!(away.repairs, TOTAL);
        assert!(away.kept(101));
    }
}
