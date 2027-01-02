//! Approximate DualSense actuator audio on a pad with ordinary strong and weak motors.
//! Keep the stereo lanes independent until measuring energy, so opposing strikes cannot cancel.
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(48);
const MIN_INTERVAL: Duration = Duration::from_millis(32);
const RATE_WINDOW: Duration = Duration::from_secs(1);
const MAX_PER_SEC: usize = 30;
// One-pole 20 Hz DC blocker at 48 kHz: 1 - exp(-2 * pi * 20 / 48000).
const DC_ALPHA: f32 = 0.002_614_6;
// One-pole split near 150 Hz at the USB endpoint's fixed 48 kHz rate.
const SPLIT: f32 = 0.01945;
const FLUSH_BELOW: f32 = 1e-6;

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Biquad {
    #[inline(always)]
    fn apply(&self, state: &mut [f32; 2], x: f32) -> f32 {
        let y = self.b0 * x + state[0];
        state[0] = flush(self.b1 * x - self.a1 * y + state[1]);
        state[1] = flush(self.b2 * x - self.a2 * y);
        y
    }
}

// 4th-order Butterworth 800 Hz low-pass at 48 kHz (Q = 0.5411961 and 1.3065630).
const HIGH_LP: [Biquad; 2] = [
    Biquad {
        b0: 2.497_832_3e-3,
        b1: 4.995_664_6e-3,
        b2: 2.497_832_3e-3,
        a1: -1.813_874_8,
        a2: 8.238_661e-1,
    },
    Biquad {
        b0: 2.633_700_8e-3,
        b1: 5.267_401_7e-3,
        b2: 2.633_700_8e-3,
        a1: -1.912_539_7,
        a2: 9.230_745e-1,
    },
];

#[inline(always)]
fn flush(x: f32) -> f32 {
    if x.abs() < FLUSH_BELOW { 0. } else { x }
}

pub(super) struct Rumble {
    dc: [f32; 2],
    lowpass: [[[f32; 2]; 2]; 2],
    bass: [f32; 2],
    peak: [f32; 2],
    energy: [f32; 2],
    active_frames: u32,
    frames: u32,
    last: Option<Instant>,
    held: [u16; 2],
    until: Option<Instant>,
    sent: [u8; 4],
    sent_at: Option<Instant>,
    sent_times: [Option<Instant>; MAX_PER_SEC],
    sent_next: usize,
}

impl Default for Rumble {
    fn default() -> Self {
        Self {
            dc: [0.; 2],
            lowpass: [[[0.; 2]; 2]; 2],
            bass: [0.; 2],
            peak: [0.; 2],
            energy: [0.; 2],
            active_frames: 0,
            frames: 0,
            last: None,
            held: [0; 2],
            until: None,
            sent: [0; 4],
            sent_at: None,
            sent_times: [None; MAX_PER_SEC],
            sent_next: 0,
        }
    }
}

impl Rumble {
    #[cfg(test)]
    pub(super) fn filter_nonzero(&self) -> bool {
        self.dc.iter().any(|&v| v != 0.)
            || self.bass.iter().any(|&v| v != 0.)
            || self.lowpass.iter().flatten().flatten().any(|&v| v != 0.)
    }

    pub fn active(&self) -> bool {
        self.sent != [0; 4]
    }

    pub fn clear(&mut self) {
        // Preserve the last output and rate-limit history until the next poll can stop it.
        *self = Self {
            sent: self.sent,
            sent_at: self.sent_at,
            sent_times: self.sent_times,
            sent_next: self.sent_next,
            ..Self::default()
        };
    }

    pub fn reset_sent(&mut self) {
        self.sent = [0; 4];
        self.sent_at = None;
        self.sent_times = [None; MAX_PER_SEC];
        self.sent_next = 0;
    }

    pub fn push(&mut self, data: &[u8], now: Instant) {
        if self
            .last
            .is_some_and(|last| now.duration_since(last) >= HOLD)
        {
            self.clear();
        }
        for frame in data.as_chunks::<8>().0 {
            self.frames += 1;
            let mut loud = false;
            for (ch, bytes) in frame[4..].as_chunks::<2>().0.iter().enumerate() {
                let sample = f32::from(i16::from_le_bytes(*bytes));
                self.dc[ch] = flush(self.dc[ch] + DC_ALPHA * (sample - self.dc[ch]));
                let ac = sample - self.dc[ch];
                if ac.abs() > 512. {
                    loud = true;
                }
                let lp0 = HIGH_LP[0].apply(&mut self.lowpass[ch][0], ac);
                let limited = HIGH_LP[1].apply(&mut self.lowpass[ch][1], lp0);
                self.bass[ch] = flush(self.bass[ch] + SPLIT * (limited - self.bass[ch]));
                for (i, band) in [self.bass[ch], limited - self.bass[ch]]
                    .into_iter()
                    .enumerate()
                {
                    self.peak[i] = self.peak[i].max(band.abs());
                    self.energy[i] += band * band;
                }
            }
            if loud {
                self.active_frames += 1;
            }
        }
        self.last = Some(now);
    }

    /// One feedback interval. Bound sustained levels by peak, require more than a single
    /// loud sample, hold a strike through short gaps, extend on louder strikes, and bound
    /// reliable traffic to at most 30 messages in any second.
    pub fn poll(&mut self, now: Instant, enabled: bool, hid: bool) -> (bool, Option<[u8; 4]>) {
        if self.last.is_none() && self.sent == [0; 4] {
            return (false, None);
        }
        let fresh = self
            .last
            .is_some_and(|last| now.duration_since(last) < HOLD);
        let mut levels = [0; 2];
        if fresh && self.frames != 0 && self.active_frames >= 2 {
            for (i, level) in levels.iter_mut().enumerate() {
                let rms = (self.energy[i] / (2. * self.frames as f32)).sqrt();
                let strength = self.peak[i].min(2. * rms);
                if strength > 512. {
                    *level = ((strength * 2.5) as u16) & 0xf000;
                }
            }
        }
        self.frames = 0;
        self.active_frames = 0;
        self.peak = [0.; 2];
        self.energy = [0.; 2];
        let heard = levels != [0; 2];
        if hid || !enabled || !fresh {
            self.clear();
        } else if self.until.is_none_or(|end| now >= end) {
            self.held = levels;
            self.until = self.last.filter(|_| heard).map(|t| t + HOLD);
        } else if heard && (levels[0] > self.held[0] || levels[1] > self.held[1]) {
            self.held = [self.held[0].max(levels[0]), self.held[1].max(levels[1])];
            self.until = self.last.map(|t| t + HOLD);
        }
        let [low, high] = self.held.map(u16::to_le_bytes);
        let output = [low[0], low[1], high[0], high[1]];
        if hid {
            self.sent = [0; 4];
            return (heard, None);
        }
        if output == self.sent {
            return (heard, None);
        }
        let prev = [
            u16::from_le_bytes([self.sent[0], self.sent[1]]),
            u16::from_le_bytes([self.sent[2], self.sent[3]]),
        ];
        let stop = output == [0; 4];
        let louder = (0..2).any(|i| {
            self.held[i] != 0 && (prev[i] == 0 || self.held[i] >= prev[i].saturating_mul(2))
        });
        let cooled = self
            .sent_at
            .is_none_or(|at| now.saturating_duration_since(at) >= MIN_INTERVAL);
        let recent = self
            .sent_times
            .iter()
            .filter(|t| t.is_some_and(|at| now.saturating_duration_since(at) < RATE_WINDOW))
            .count();
        // Reserve the 30th slot in any second so a stop is never held back.
        let budget = recent < if stop { MAX_PER_SEC } else { MAX_PER_SEC - 1 };
        if budget && (stop || louder || cooled) {
            self.sent = output;
            self.sent_at = Some(now);
            self.sent_times[self.sent_next] = Some(now);
            self.sent_next = (self.sent_next + 1) % MAX_PER_SEC;
            (heard, Some(output))
        } else {
            (heard, None)
        }
    }
}
