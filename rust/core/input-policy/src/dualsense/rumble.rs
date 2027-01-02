//! Approximate DualSense actuator audio on a pad with ordinary strong and weak motors.
//! Keep the stereo lanes independent until measuring energy, so opposing strikes cannot cancel.
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(48);
// Short release tail once a pulse has already lasted at least HOLD, so real pauses stay silent.
const RELEASE: Duration = Duration::from_millis(8);
// Floor for the dominant motor of a heard pulse (matches Nightjar's handheld Strong floor, 25%).
const MIN_LEVEL: u16 = 0x4000;
// Lift quiet pulse starts and new strikes over a texture for about one short pulse, then let
// long faint textures (engine, rain, wind) settle to their true quantized level.
const LIFT: Duration = Duration::from_millis(120);
const MIN_INTERVAL: Duration = Duration::from_millis(32);
const RATE_WINDOW: Duration = Duration::from_secs(1);
const MAX_PER_SEC: usize = 30;
// Reserve slots in any second so mid-pulse level tweaks never starve pulse starts or stops.
const MID_PULSE_CAP: usize = MAX_PER_SEC - 14;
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
    lift_until: Option<Instant>,
    base: f32,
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
            lift_until: None,
            base: 0.,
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
                // Ignore pure silence so the 20 Hz DC blocker's decay does not fake a tail.
                if sample.abs() > 64. && ac.abs() > 512. {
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
        let mut strongest: Option<(usize, f32)> = None;
        let mut raw_peak: f32 = 0.;
        if fresh && self.frames != 0 && self.active_frames >= 2 {
            for (i, level) in levels.iter_mut().enumerate() {
                let rms = (self.energy[i] / (2. * self.frames as f32)).sqrt();
                let strength = self.peak[i].min(2. * rms);
                if strength > 512. {
                    raw_peak = raw_peak.max(strength);
                    *level = ((strength * 2.5) as u16) & 0xf000;
                    if *level != 0 && strongest.is_none_or(|(_, best)| strength > best) {
                        strongest = Some((i, strength));
                    }
                }
            }
        }
        self.frames = 0;
        self.active_frames = 0;
        self.peak = [0.; 2];
        self.energy = [0.; 2];
        let heard = levels != [0; 2];
        let mut drop_lift = false;
        if fresh && !hid && enabled {
            if let Some((dom_i, dom_s)) = strongest {
                let had_lift = self.lift_until.is_some();
                if self.base == 0. || dom_s >= self.base * 1.55 {
                    self.lift_until = Some(now + LIFT);
                    self.base = dom_s;
                } else if dom_s < self.base * 0.65 {
                    self.lift_until = None;
                    self.base = dom_s;
                } else {
                    let rate = if dom_s > self.base { 0.12 } else { 0.5 };
                    self.base += (dom_s - self.base) * rate;
                }
                if self.lift_until.is_some_and(|end| now < end) {
                    levels[dom_i] = levels[dom_i].max(MIN_LEVEL);
                } else {
                    self.lift_until = None;
                    drop_lift = had_lift;
                }
            } else if raw_peak > 0. {
                self.lift_until = None;
                if self.base > 0. {
                    self.base += (raw_peak - self.base) * 0.2;
                }
            } else if self.until.is_none_or(|end| now >= end) {
                self.lift_until = None;
                self.base = 0.;
            }
        }
        if hid || !enabled || !fresh {
            self.clear();
        } else if self.until.is_none_or(|end| now >= end) || drop_lift {
            let starting = self.held == [0; 2];
            self.held = levels;
            self.until = self
                .last
                .filter(|_| heard)
                .map(|t| t + if starting { HOLD } else { RELEASE });
        } else if heard {
            // Only extend by a full HOLD when a strike beats the active peak, so a hard cut-off
            // transient in the other band never swallows the pause after a pulse.
            let held_peak = self.held[0].max(self.held[1]);
            let spike = (0..2).any(|i| {
                levels[i] >= MIN_LEVEL
                    && levels[i] > held_peak
                    && (self.held[i] == 0 || levels[i] >= self.held[i].saturating_mul(2))
            });
            if spike {
                self.until = self.last.map(|t| t + HOLD);
            } else if let Some(last) = self.last {
                self.until = Some(self.until.unwrap().max(last + RELEASE));
            }
            if levels[0] > self.held[0] || levels[1] > self.held[1] {
                self.held = [self.held[0].max(levels[0]), self.held[1].max(levels[1])];
            }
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
        let onset = prev == [0; 2] && !stop;
        let louder = (0..2).any(|i| {
            self.held[i] >= MIN_LEVEL && (prev[i] == 0 || self.held[i] >= prev[i].saturating_mul(2))
        });
        let cooled = self
            .sent_at
            .is_none_or(|at| now.saturating_duration_since(at) >= MIN_INTERVAL);
        let recent = self
            .sent_times
            .iter()
            .filter(|t| t.is_some_and(|at| now.saturating_duration_since(at) < RATE_WINDOW))
            .count();
        // Reserve the 30th slot for stops and hold mid-pulse updates below the cap so rapid
        // press/release pairs keep both their starts and stops.
        let cap = if stop {
            MAX_PER_SEC
        } else if onset {
            MAX_PER_SEC - 1
        } else {
            MID_PULSE_CAP
        };
        let budget = recent < cap;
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
