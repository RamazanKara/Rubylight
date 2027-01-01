//! One arrival history across the two sockets. Sampling is chosen when a report goes out,
//! so reordering before then does not count as loss.

use rubylight_native::wire::{
    datagram::{Clock, FIRST_DATAGRAM, MAX_CLOCKS_PER_SECOND, MIN_DATAGRAM},
    feedback::{
        Feedback, INTERVAL_US, MAX_ENTRIES, MAX_MISSING, MAX_OFFSET, MAX_STRIDE, NOT_RECEIVED,
        SKIPPED, TICK_US, TrackState,
    },
};

// Covers a full report even at the largest stride. A stall costs at most this much history.
const HISTORY: usize = MAX_ENTRIES * MAX_STRIDE as usize;
const EMPTY: u64 = u64::MAX;

pub(super) struct Arrivals {
    times: Box<[u64]>,
    base: u64,
    end: u64,
    next: u64,
    skipped: bool,
    report: Feedback,
}

impl Default for Arrivals {
    fn default() -> Self {
        Self {
            times: vec![EMPTY; HISTORY].into_boxed_slice(),
            base: 0,
            end: 0,
            next: 0,
            skipped: false,
            report: Feedback {
                entries: Vec::with_capacity(MAX_ENTRIES),
                missing: Vec::with_capacity(MAX_MISSING),
                tracks: Vec::with_capacity(2),
                ..Feedback::default()
            },
        }
    }
}

impl Arrivals {
    pub fn packet(&mut self, sequence: u64, now: u64) {
        if sequence < self.base {
            self.report.late = self.report.late.saturating_add(1);
            return;
        }
        let end = sequence + 1;
        if end - self.base > HISTORY as u64 {
            self.base = end - HISTORY as u64;
            self.skipped = true;
        }
        for hole in self.end.max(self.base)..sequence {
            self.times[(hole % HISTORY as u64) as usize] = EMPTY;
        }
        self.end = self.end.max(end);
        self.times[(sequence % HISTORY as u64) as usize] = now;
    }

    pub fn due(&self, now: u64) -> bool {
        now >= self.next || self.end - self.base >= HISTORY as u64
    }

    pub fn start(&mut self, video: TrackState, audio: Option<TrackState>) -> &mut Feedback {
        let report = &mut self.report;
        report.entries.clear();
        report.missing.clear();
        report.tracks.clear();
        report.tracks.push(video);
        report.tracks.extend(audio);
        report
    }

    pub fn write(&mut self, now: u64, out: &mut Vec<u8>) -> u8 {
        let report = &mut self.report;
        let room = ((FIRST_DATAGRAM - MIN_DATAGRAM - report.encoded_len()) / 2).min(MAX_ENTRIES);
        let count = (self.end - self.base) as usize;
        report.stride = count.div_ceil(room).clamp(1, MAX_STRIDE as usize) as u16;
        let stride = usize::from(report.stride);
        let entries = count.div_ceil(stride).min(room);
        report.base = self.base;
        let time =
            |i: usize| self.times[((self.base + (i * stride) as u64) % HISTORY as u64) as usize];
        let first = (0..entries)
            .map(time)
            .min()
            .filter(|&t| t != EMPTY)
            .unwrap_or(now);
        report.base_arrival_us = first as u32;
        for i in 0..entries {
            let at = time(i);
            report.entries.push(if at == EMPTY {
                NOT_RECEIVED
            } else {
                ((at - first) / TICK_US).min(u64::from(MAX_OFFSET)) as u16
            });
        }
        let flags = if self.skipped { SKIPPED } else { 0 };
        assert!(report.encode_into(out));
        // A partial last stride covers only numbers that could have arrived by now.
        self.base = self.end.min(self.base + (entries * stride) as u64);
        self.skipped = false;
        report.report = report.report.wrapping_add(1);
        report.late = 0;
        self.next = if self.base < self.end {
            now
        } else {
            now + INTERVAL_US
        };
        flags
    }
}

/// The lowest-RTT exchange of the last few seconds. Both stamps use monotonic clocks.
/// Keep the signed difference wide even for a host that reports nonsense.
#[derive(Default)]
pub struct ClockSync {
    pending: Option<(u64, u64)>,
    available: [u64; MAX_CLOCKS_PER_SECOND as usize],
    next: u64,
    sample: Option<(u64, u64, i128)>,
}

impl ClockSync {
    pub fn ask(&mut self, now: u64) -> Option<Clock> {
        if now < self.next {
            return None;
        }
        self.next = now.saturating_add(1_000_000 / u64::from(MAX_CLOCKS_PER_SECOND));
        self.question(now, now)
    }

    /// Let the app schedule the questions while it tracks capture latency.
    /// Android echoes CLOCK_MONOTONIC since boot. Measure the exchange on
    /// the session timeline, even when the app has a different time origin.
    pub(crate) fn probe(&mut self, now: u64, client_us: u64) -> Option<Clock> {
        use rubylight_protocol::capture_latency::{REPLY_TIMEOUT_US, STEADY_PERIOD_US};
        self.next = now.saturating_add(STEADY_PERIOD_US + REPLY_TIMEOUT_US);
        self.question(now, client_us)
    }

    fn question(&mut self, now: u64, client_us: u64) -> Option<Clock> {
        // Cold app probes can be just 200 ms apart. Both callers share the
        // four slots and each slot takes one second to become available.
        let slot = self.available.iter_mut().find(|t| **t <= now)?;
        *slot = now.saturating_add(1_000_000);
        self.pending = Some((client_us, now));
        Some(Clock {
            asked_us: client_us,
            ..Default::default()
        })
    }

    pub fn answer(&mut self, clock: Clock, now: u64) -> bool {
        let Some((_, sent)) = self.pending.filter(|(stamp, _)| *stamp == clock.asked_us) else {
            return false;
        };
        let Some(service) = clock.answered_us.checked_sub(clock.received_us) else {
            return false;
        };
        let Some(rtt) = now.checked_sub(sent).and_then(|n| n.checked_sub(service)) else {
            return false;
        };
        self.pending = None;
        if self
            .sample
            .is_none_or(|(at, best, _)| now.saturating_sub(at) >= 2_000_000 || rtt <= best)
        {
            let offset = (i128::from(clock.received_us) - i128::from(sent)
                + i128::from(clock.answered_us)
                - i128::from(now))
                / 2;
            self.sample = Some((now, rtt, offset));
        }
        true
    }

    pub fn rtt_us(&self) -> Option<u64> {
        self.sample.map(|(_, rtt, _)| rtt)
    }

    pub fn host_us(&self, now: u64) -> Option<u64> {
        (i128::from(now) + self.sample?.2).try_into().ok()
    }

    pub fn sound_us(&self, now: u64, captured: u32) -> Option<u64> {
        let host = self.host_us(now)?;
        host.checked_add_signed(i64::from(captured.wrapping_sub(host as u32) as i32))
    }
}
