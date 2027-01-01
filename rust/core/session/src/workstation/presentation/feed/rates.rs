//! Count work at its actual boundaries. WGC notifies asynchronously and can
//! offer multiple pictures before the worker takes the freshest one.

use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

pub(super) struct Rates {
    since: Instant,
    last_windows: Option<u64>,
    pub(super) captured: u64,
    pub(super) encoded: u64,
    pub(super) sent: u64,
}

struct Report {
    windows: Option<f64>,
    captured: f64,
    encoded: f64,
    sent: f64,
}

impl Rates {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            since: now,
            last_windows: Some(0),
            captured: 0,
            encoded: 0,
            sent: 0,
        }
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= Duration::from_secs(60)
    }

    fn take(&mut self, now: Instant, windows: Option<u64>) -> Report {
        let seconds = (now - self.since).as_secs_f64();
        let per_second = |count: u64| count as f64 / seconds;
        let delta = self
            .last_windows
            .zip(windows)
            .and_then(|(old, new)| new.checked_sub(old));
        self.last_windows = windows;
        self.since = now;
        Report {
            windows: delta.map(per_second),
            captured: per_second(std::mem::take(&mut self.captured)),
            encoded: per_second(std::mem::take(&mut self.encoded)),
            sent: per_second(std::mem::take(&mut self.sent)),
        }
    }

    pub(super) fn report(&mut self, now: Instant, windows: Option<u64>, target: u32) {
        let elapsed_ms = (now - self.since).as_millis() as u64;
        let sample = self.take(now, windows);
        let updates = sample
            .windows
            .map_or_else(|| "unknown".to_owned(), |v| format!("{v:.1}"));
        tracing::info!(
            elapsed_ms,
            target_fps = target,
            "Work desktop fps · WGC notifications={} captured={:.1} encoded={:.1} sent={:.1}",
            updates,
            sample.captured,
            sample.encoded,
            sample.sent
        );
    }
}
