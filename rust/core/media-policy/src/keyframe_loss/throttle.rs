//! IDR request storm rate-limiter and repetitive-INFO log coalescer.

use std::time::{Duration, Instant};

/// Sliding window for detecting a client IDR request storm (`0x0302` / PLI / FIR).
pub const IDR_STORM_WINDOW: Duration = Duration::from_secs(2);
/// Client IDR requests allowed freely within [`IDR_STORM_WINDOW`] before rate-limiting engages.
pub const IDR_BURST_ALLOWANCE: usize = 8;
/// Minimum interval between honored recovery keyframes while a client IDR storm is active (2/s).
pub const IDR_STORM_MIN_INTERVAL: Duration = Duration::from_millis(500);
/// Minimum interval between WARN summaries while a client IDR storm continues.
pub const IDR_STORM_LOG_INTERVAL: Duration = Duration::from_secs(5);
/// Coalescing window for high-frequency recovery/ignored-evidence INFO logs.
pub const LOG_COALESCE_WINDOW: Duration = Duration::from_secs(5);

/// Outcome of admitting a client keyframe request through the IDR storm guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdrAdmission {
    /// Whether the host should honor this request and schedule a recovery keyframe.
    pub honor: bool,
    /// Whether the client is currently in an IDR request storm.
    pub storm: bool,
    /// Present when a storm summary should be logged at WARN and the session warning refreshed:
    /// `(honored, suppressed)` counts since the previous storm summary (or storm entry).
    pub log_summary: Option<(u64, u64)>,
}

/// Rate-limits sustained client keyframe request storms (such as a wedged decoder
/// sending `0x0302` every frame) without adding latency to normal recovery bursts.
#[derive(Clone, Debug, Default)]
pub struct IdrStormGuard {
    recent: [Option<Instant>; IDR_BURST_ALLOWANCE],
    next: usize,
    storm_active: bool,
    last_honored: Option<Instant>,
    last_warned: Option<Instant>,
    storm_honored: u64,
    storm_suppressed: u64,
}

impl IdrStormGuard {
    pub fn admit(&mut self, now: Instant) -> IdrAdmission {
        let in_window = self
            .recent
            .iter()
            .flatten()
            .filter(|at| now.saturating_duration_since(**at) < IDR_STORM_WINDOW)
            .count();
        self.recent[self.next] = Some(now);
        self.next = (self.next + 1) % IDR_BURST_ALLOWANCE;
        if in_window < IDR_BURST_ALLOWANCE
            && (!self.storm_active
                || self
                    .last_honored
                    .is_none_or(|at| now.saturating_duration_since(at) >= IDR_STORM_MIN_INTERVAL))
        {
            self.storm_active = false;
            self.storm_honored = 0;
            self.storm_suppressed = 0;
            self.last_honored = Some(now);
            return IdrAdmission {
                honor: true,
                storm: false,
                log_summary: None,
            };
        }
        let entered = !self.storm_active;
        self.storm_active = true;
        let honor = self
            .last_honored
            .is_none_or(|at| now.saturating_duration_since(at) >= IDR_STORM_MIN_INTERVAL);
        if honor {
            self.last_honored = Some(now);
            self.storm_honored = self.storm_honored.saturating_add(1);
        } else {
            self.storm_suppressed = self.storm_suppressed.saturating_add(1);
        }
        let log_summary = if entered
            || self
                .last_warned
                .is_none_or(|at| now.saturating_duration_since(at) >= IDR_STORM_LOG_INTERVAL)
        {
            self.last_warned = Some(now);
            Some((
                std::mem::take(&mut self.storm_honored),
                std::mem::take(&mut self.storm_suppressed),
            ))
        } else {
            None
        };
        IdrAdmission {
            honor,
            storm: true,
            log_summary,
        }
    }
}

/// Burst-tolerant per-session log coalescer for repetitive high-frequency INFO emitters.
///
/// Emits the first `BURST` events in `WINDOW_SECS` immediately (`Some(0)`), then suppresses
/// further INFO emissions until `WINDOW_SECS` elapses, returning `Some(suppressed)` for the
/// next summary line.
#[derive(Clone, Debug)]
pub struct LogThrottle<const WINDOW_SECS: u64, const BURST: u32> {
    window_start: Option<Instant>,
    emitted_in_window: u32,
    last_emitted: Option<Instant>,
    suppressed: u64,
}

impl<const WINDOW_SECS: u64, const BURST: u32> Default for LogThrottle<WINDOW_SECS, BURST> {
    fn default() -> Self {
        Self {
            window_start: None,
            emitted_in_window: 0,
            last_emitted: None,
            suppressed: 0,
        }
    }
}

impl<const WINDOW_SECS: u64, const BURST: u32> LogThrottle<WINDOW_SECS, BURST> {
    pub fn check(&mut self, now: Instant) -> Option<u64> {
        let window = Duration::from_secs(WINDOW_SECS);
        match self.window_start {
            Some(start) if now.saturating_duration_since(start) < window => {}
            _ => {
                self.window_start = Some(now);
                self.emitted_in_window = 0;
            }
        }
        if self.suppressed == 0 && self.emitted_in_window < BURST {
            self.emitted_in_window += 1;
            self.last_emitted = Some(now);
            return Some(0);
        }
        if self
            .last_emitted
            .is_none_or(|at| now.saturating_duration_since(at) >= window)
        {
            let suppressed = std::mem::take(&mut self.suppressed);
            self.window_start = Some(now);
            self.emitted_in_window = if suppressed > 0 { BURST } else { 1 };
            self.last_emitted = Some(now);
            return Some(suppressed);
        }
        self.suppressed = self.suppressed.saturating_add(1);
        None
    }
}
