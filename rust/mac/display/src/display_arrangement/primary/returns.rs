//! Count displays undoing successful repairs, separately from login and host changes.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(600);
const LIMIT: usize = 3;

#[derive(Default)]
pub(super) struct Away {
    repairs: BTreeMap<String, Vec<Instant>>,
    released: BTreeSet<String>,
    pub(super) established: bool,
    pub(super) kept_on: Arc<AtomicBool>,
}

impl Away {
    /// CoreGraphics can assign the very same monitor a different number after hotplug.
    pub(super) fn kept(&self, id: u32) -> bool {
        !self.released.is_empty()
            && !super::is_virtual(id)
            && crate::cg::id_of(id).is_some_and(|key| self.released.contains(&key))
    }

    /// Decide before changing anything. Charge the remaining monitors only once the
    /// helper has actually put them away. An exhausted monitor stays released for this lease.
    pub(super) fn returning(
        &mut self,
        keys: &mut BTreeSet<String>,
        now: Instant,
        host_changed: bool,
    ) -> bool {
        if !self.established || host_changed {
            keys.clear();
            return false;
        }
        let mut release = false;
        self.repairs.retain(|_, times| {
            times.retain(|&at| now.saturating_duration_since(at) < WINDOW);
            !times.is_empty()
        });
        keys.retain(|key| {
            if self
                .repairs
                .get(key)
                .is_some_and(|times| times.len() >= LIMIT)
            {
                release |= self.released.insert(key.clone());
            }
            !self.released.contains(key)
        });
        if release {
            self.kept_on.store(true, Ordering::Release);
        }
        release
    }

    pub(super) fn repaired(&mut self, keys: BTreeSet<String>, at: Instant) {
        self.established = true;
        for key in keys {
            self.repairs.entry(key).or_default().push(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Logins, SETTLE};
    use super::*;

    fn attempt(away: &mut Away, display: &str, now: Instant, host: bool, success: bool) -> bool {
        let mut keys = BTreeSet::from([display.to_owned()]);
        let release = away.returning(&mut keys, now, host);
        if success {
            away.repaired(keys, now);
        }
        release
    }

    #[test]
    fn regular_returns_stop_even_after_quiet_intervals() {
        for seconds in [12, 30, 60] {
            let start = Instant::now();
            let mut away = Away::default();
            away.repaired(BTreeSet::new(), start);
            for turn in 1..=25 {
                let now = start + Duration::from_secs(turn * seconds);
                assert_eq!(attempt(&mut away, "tv", now, false, true), turn == 4);
                assert_eq!(away.released.contains("tv"), turn > 3);
            }
            assert!(away.kept_on.load(Ordering::Acquire));
        }
    }

    #[test]
    fn ordinary_returns_hours_apart_do_not_release_the_monitor() {
        let start = Instant::now();
        let mut away = Away::default();
        away.repaired(BTreeSet::new(), start);
        for hour in 1..=10 {
            let now = start + Duration::from_secs(hour * 3600);
            assert!(!attempt(&mut away, "tv", now, false, true));
            assert_eq!(away.repairs["tv"], [now]);
        }
    }

    #[test]
    fn failed_initial_and_locked_attempts_and_host_changes_are_free() {
        let now = Instant::now();
        let mut away = Away::default();
        for _ in 0..10 {
            assert!(!attempt(&mut away, "tv", now, false, false));
        }
        assert!(!away.established);
        assert!(!attempt(&mut away, "tv", now, false, true));
        for _ in 0..10 {
            assert!(!attempt(&mut away, "tv", now, false, false));
            assert!(!attempt(&mut away, "tv", now, true, true));
        }
        assert!(away.repairs.is_empty());
    }

    #[test]
    fn a_second_display_gets_its_own_attempts_even_during_login() {
        let now = Instant::now();
        let mut logins = Logins { until: now };
        let mut away = Away::default();
        away.repaired(BTreeSet::new(), now);
        for _ in 0..3 {
            assert!(!attempt(&mut away, "tv", now, false, true));
        }
        assert!(logins.settling(true, now));
        let mut keys = BTreeSet::from(["tv".into(), "second".into()]);
        assert!(away.returning(&mut keys, now, false));
        assert_eq!(keys, BTreeSet::from(["second".into()]));
        away.repaired(keys, now);
        assert!(logins.settling(false, now + SETTLE / 2));
        for i in 0..20 {
            assert!(!attempt(&mut away, &format!("new-{i}"), now, false, true));
        }
        assert_eq!(away.released, BTreeSet::from(["tv".into()]));
        assert!(!attempt(&mut away, "second", now, false, true));
    }
}
