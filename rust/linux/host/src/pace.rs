//! Which frames a client gets when the app draws more than it can show: those that come when one
//! is due, so that none waits.

use std::time::{Duration, Instant};

/// Keeps a stream at its client's frame rate. It follows the app's rhythm, because a beat of its
/// own would find every frame already old.
pub(crate) struct Pace {
    interval: Duration,
    /// How far from `due` a frame may come.
    slack: Duration,
    due: Instant,
}

impl Pace {
    /// How much of its distance to the app's frames the beat moves each time.
    const PULL: u32 = 16;

    /// `None` if the client shows all that the app draws.
    pub(crate) fn new(app_fps: u32, millihz: u32, now: Instant) -> Option<Self> {
        // A rate like 59.94 is the app's own.
        (u64::from(app_fps) * 1000 > u64::from(millihz) * 21 / 20).then(|| {
            let interval = Duration::from_secs_f64(1000. / f64::from(millihz.max(1)));
            let drawn = Duration::from_secs(1) / app_fps.max(1);
            Self {
                interval,
                slack: (drawn / 2).min(interval / 4),
                due: now,
            }
        })
    }

    /// When the client can take something again.
    pub(crate) fn open(&self) -> Instant {
        self.due.checked_sub(self.slack).unwrap_or(self.due)
    }

    /// When to show a frame, unless a newer one comes first. `drawn` is how long the app takes
    /// for a frame lately: an app held to the client's rate draws no better one in time, even if
    /// this one came early.
    pub(crate) fn when(&self, captured: Instant, drawn: Duration) -> Instant {
        let last = self.due + self.slack;
        if captured < self.open() && captured + drawn <= last {
            // The next one fits better.
            last
        } else {
            self.open()
        }
    }

    /// Counts a frame that was just shown.
    pub(crate) fn shown(&mut self, captured: Instant) {
        let came = captured.max(self.open());
        self.due = if came > self.due + self.interval {
            // Starts over after a pause instead of catching up.
            came + self.interval
        } else {
            let late = came.saturating_duration_since(self.due) / Self::PULL;
            let early = self.due.saturating_duration_since(came) / Self::PULL;
            self.due + self.interval + late - early
        };
    }
}
