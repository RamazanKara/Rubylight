//! An optional absolute deadline on a pairing. Absence alone means permanent.
//! Older hosts see a switched-off pairing, even before its deadline.
use super::Client;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const WINDOW: &str = "access_window";
pub const FOUR_HOURS: u32 = 14_400;
pub const DAY: u32 = 86_400;
pub const WEEK: u32 = 604_800;

/// Count shutdown and sleep on the wall clock. A rollback cannot buy time in
/// this process. A saved high-water mark protects the next process too.
pub fn now() -> u64 {
    clock(observed)
}

fn millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn clock(read: fn(&AtomicU64, u64, u64) -> u64) -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    static BASE_MS: AtomicU64 = AtomicU64::new(0);
    let Ok(wall) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return u64::MAX;
    };
    let elapsed = millis(START.get_or_init(Instant::now).elapsed());
    read(&BASE_MS, millis(wall), elapsed) / 1000
}

// An explicit owner grant trusts the PC clock again after a correction.
// Other windows still have to pass their own persisted start and seen checks.
fn owner_time(anchor: &AtomicU64, wall_ms: u64, elapsed: u64) -> u64 {
    anchor.store(wall_ms.saturating_sub(elapsed), Ordering::Relaxed);
    wall_ms
}

pub(super) fn owner_window(seconds: u32) -> Value {
    window(seconds, clock(owner_time))
}

fn observed(anchor: &AtomicU64, wall_ms: u64, elapsed: u64) -> u64 {
    let base = wall_ms.saturating_sub(elapsed);
    // Keep forward jumps (including sleep on systems whose Instant pauses).
    let high = anchor.load(Ordering::Relaxed);
    let floor = if base > high {
        anchor.fetch_max(base, Ordering::Relaxed).max(base)
    } else {
        high
    };
    floor.saturating_add(elapsed)
}

pub(super) fn window(seconds: u32, start: u64) -> Value {
    json!({"start":start,"end":start.saturating_add(u64::from(seconds)),
           "seconds":seconds,"seen":start})
}

/// A damaged time, including a future start or a rollback behind a previously
/// saved observation, never turns into a permanent grant.
fn deadline(window: &Value, time: u64) -> Option<u64> {
    if window.get("ended").is_some() {
        return None;
    }
    let seconds = u32::try_from(window.get("seconds")?.as_u64()?).ok()?;
    let start = window.get("start")?.as_u64()?;
    let end = window.get("end")?.as_u64()?;
    let seen = window.get("seen")?.as_u64()?;
    (matches!(seconds, FOUR_HOURS | DAY | WEEK)
        && start.checked_add(u64::from(seconds))? == end
        && start <= seen
        && seen <= time
        && seen < end)
        .then_some(end)
}

impl Client {
    /// None for permanent access, zero for damaged or retired access.
    pub fn access_end(&self) -> Option<u64> {
        self.extra
            .get(WINDOW)
            .map(|w| deadline(w, now()).unwrap_or_default())
    }

    pub fn access_ended(&self) -> bool {
        self.access_end().is_some_and(|end| now() >= end)
    }

    pub fn active(&self) -> bool {
        self.enabled && !self.access_ended()
    }

    /// Update a prepared launch without reviving an already expired one.
    pub fn refresh_access(&mut self, current: &Self) {
        if self.access_ended() {
            return;
        }
        if let Some(w) = current.extra.get(WINDOW) {
            self.extra.insert(WINDOW.into(), w.clone());
        } else {
            self.extra.remove(WINDOW);
        }
    }

    pub fn set_access_duration(&mut self, seconds: Option<u32>) {
        if let Some(seconds) = seconds {
            self.extra.insert(WINDOW.into(), owner_window(seconds));
        } else {
            self.extra.remove(WINDOW);
        }
    }

    /// Retire even an unreadable grant. Keep the chosen period so the owner
    /// can repeat it. There is no timer to run once the marker is saved.
    pub fn access_pending(&self) -> bool {
        self.extra
            .get(WINDOW)
            .is_some_and(|w| w.get("ended") != Some(&Value::Bool(true)))
    }

    pub fn access_checkpoint_due(&self, time: u64) -> bool {
        self.extra.get(WINDOW).is_some_and(|w| {
            self.access_pending()
                && (deadline(w, time).is_none_or(|end| time >= end)
                    || time.saturating_sub(w["seen"].as_u64().unwrap_or_default()) >= 60)
        })
    }

    /// True if the caller needs to save the pairing. Between checkpoints
    /// authorization always checks the deadline itself.
    pub fn checkpoint_access(&mut self, time: u64) -> bool {
        if !self.access_checkpoint_due(time) {
            return false;
        }
        let w = self.extra.get_mut(WINDOW).unwrap();
        if deadline(w, time).is_none_or(|end| time >= end) {
            if !w.is_object() {
                *w = json!({});
            }
            w["ended"] = true.into();
            w["seen"] = Value::Null;
        } else {
            w["seen"] = time.into();
        }
        true
    }

    pub(super) fn for_disk(&self) -> serde_json::Result<Value> {
        let mut v = serde_json::to_value(self)?;
        if let Some(w) = v.get_mut(WINDOW) {
            if w.is_object() {
                w["enabled"] = self.enabled.into();
            }
            v["enabled"] = false.into();
        }
        Ok(v)
    }

    pub(super) fn restore_access(&mut self) {
        if let Some(w) = self.extra.get_mut(WINDOW) {
            self.enabled = !self.enabled
                && w.as_object_mut().and_then(|w| w.remove("enabled")) == Some(Value::Bool(true));
            if !self.enabled && !w.is_object() {
                *w = Value::Null;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_ends_on_elapsed_time_after_sleep_and_a_clock_rollback() {
        let clock = AtomicU64::new(0);
        assert_eq!(observed(&clock, 10_000, 0), 10_000);
        // Nearly an hour passed while the machine's monotonic clock stood still.
        assert_eq!(observed(&clock, 3_610_000, 100), 3_610_000);
        assert_eq!(observed(&clock, 12_000, 200), 3_610_100);
        assert_eq!(observed(&clock, 12_000, 500), 3_610_400);
    }

    #[test]
    fn access_ends_owner_can_reset_a_bad_clock_without_opening_a_future_grant() {
        let clock = AtomicU64::new(0);
        let spike = observed(&clock, 2_100_000_000_000, 0) / 1000;
        let old = window(WEEK, spike);
        let start = owner_time(&clock, 1_800_000_000_000, 1000) / 1000;
        assert_eq!(start, 1_800_000_000);
        let now = observed(&clock, 1_700_000_000_000, 2000) / 1000;
        assert_eq!(now, start + 1);
        assert_eq!(deadline(&old, now), None);
        assert_eq!(
            deadline(&window(DAY, start), now),
            Some(start + u64::from(DAY))
        );
        assert_eq!(millis(std::time::Duration::MAX), u64::MAX);
    }

    #[test]
    fn access_ends_at_wall_time_and_does_not_reopen_on_rollback() {
        for seconds in [FOUR_HOURS, DAY, WEEK] {
            let mut w = window(seconds, 10);
            let end = 10 + u64::from(seconds);
            assert_eq!(deadline(&w, 10), Some(end));
            assert_eq!(deadline(&w, end - 1), Some(end));
            w["seen"] = 100.into();
            assert_eq!(deadline(&w, 99), None);
            w["end"] = (end + 1).into();
            assert_eq!(deadline(&w, 100), None);
        }
        assert_eq!(deadline(&window(60, 10), 10), None);
        assert_eq!(deadline(&window(WEEK, u64::MAX), u64::MAX), None);
    }
}
