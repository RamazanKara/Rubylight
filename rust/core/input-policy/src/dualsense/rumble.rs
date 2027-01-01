//! Approximate DualSense actuator audio on a pad with ordinary strong and weak motors.
//! Keep the stereo lanes independent until measuring energy, so opposing strikes cannot cancel.
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(48);
// A one-pole split near 150 Hz at the USB endpoint's fixed 48 kHz rate.
const SPLIT: f32 = 0.01945;

#[derive(Default)]
pub(super) struct Rumble {
    bass: [f32; 2],
    peak: [f32; 2],
    energy: [f32; 2],
    frames: u32,
    last: Option<Instant>,
    held: [u16; 2],
    until: Option<Instant>,
    sent: [u8; 4],
}

impl Rumble {
    pub fn active(&self) -> bool {
        self.sent != [0; 4]
    }

    pub fn clear(&mut self) {
        // Preserve the last output until the next feedback poll can stop it.
        *self = Self {
            sent: self.sent,
            ..Self::default()
        };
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
            for (bass, bytes) in self.bass.iter_mut().zip(frame[4..].as_chunks::<2>().0) {
                let sample = f32::from(i16::from_le_bytes(*bytes));
                *bass += SPLIT * (sample - *bass);
                for (i, band) in [*bass, sample - *bass].into_iter().enumerate() {
                    self.peak[i] = self.peak[i].max(band.abs());
                    self.energy[i] += band * band;
                }
            }
        }
        self.last = Some(now);
    }

    /// One feedback interval. Use both the peak (short impacts) and RMS (sustained effects).
    /// Hold a strike through short gaps, but let a louder strike start immediately.
    pub fn poll(&mut self, now: Instant, enabled: bool, hid: bool) -> (bool, Option<[u8; 4]>) {
        if self.last.is_none() && self.sent == [0; 4] {
            return (false, None);
        }
        let fresh = self
            .last
            .is_some_and(|last| now.duration_since(last) < HOLD);
        let mut levels = [0; 2];
        if fresh && self.frames != 0 {
            for (i, level) in levels.iter_mut().enumerate() {
                let rms = (self.energy[i] / (2. * self.frames as f32)).sqrt();
                let strength = self.peak[i].max(2. * rms);
                // Ignore the bottom ~1.5% and quantize changes to reduce reliable traffic.
                if strength > 512. {
                    *level = ((strength * 2.5) as u16) & 0xfc00;
                }
            }
        }
        self.frames = 0;
        self.peak = [0.; 2];
        self.energy = [0.; 2];
        let heard = levels != [0; 2];
        if hid || !enabled || !fresh {
            self.clear();
        } else if self.until.is_none_or(|end| now >= end) {
            self.held = levels;
            self.until = self.last.filter(|_| heard).map(|t| t + HOLD);
        } else if heard {
            self.held = [self.held[0].max(levels[0]), self.held[1].max(levels[1])];
        }
        let [low, high] = self.held.map(u16::to_le_bytes);
        let output = [low[0], low[1], high[0], high[1]];
        let changed = std::mem::replace(&mut self.sent, output) != output;
        (heard, (changed && !hid).then_some(output))
    }
}
