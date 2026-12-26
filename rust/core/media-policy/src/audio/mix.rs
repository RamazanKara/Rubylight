//! One capture's speaker mix, and the limiter that keeps a sum of speakers within full scale.
//!
//! The gains are fixed. Dividing them by the loudest sum they could make would never clip either,
//! but it turns everything down for a case that hardly occurs: a stereo game on a 7.1 output
//! reached a stereo client 10 dB too quiet.

/// The gain waits this long after a peak before it rises: half a wave of 25 Hz. A steady bass note
/// then keeps one gain, where one that rises between its peaks distorts it.
const HOLD_SECONDS: f32 = 0.02;
const RELEASE_SECONDS: f32 = 0.15;
/// A peak within 0.4 dB of the held gain keeps it held.
const NEAR: f32 = 1.05;
/// Closer to unity than 0.001 dB is unity.
const SETTLED: f32 = 1e-4;

/// A peak limiter without look-ahead, so without delay. One gain serves all channels of a frame,
/// and nothing seems to move in the room. Samples pass bit for bit until a frame exceeds full
/// scale, and again once the gain is back at unity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limiter {
    /// How far the gain is below unity. The gain itself could not be kept: near 1 its steps back
    /// are smaller than an f32 there can take.
    reduction: f32,
    /// Frames until the gain may rise.
    held: u32,
    hold: u32,
    release: f32,
}

impl Limiter {
    /// For frames at `rate` Hz.
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(1) as f32;
        Self {
            reduction: 0.,
            held: 0,
            hold: (HOLD_SECONDS * rate) as u32,
            release: (-1. / (RELEASE_SECONDS * rate)).exp(),
        }
    }

    /// Limits whole interleaved frames of `channels` in place. NaN and infinity become silence.
    pub fn process(&mut self, samples: &mut [f32], channels: usize) {
        if self.reduction == 0. && within_full_scale(samples) {
            return;
        }
        for frame in samples.chunks_exact_mut(channels) {
            let mut peak = 0f32;
            for sample in frame.iter_mut() {
                if !sample.is_finite() {
                    *sample = 0.;
                }
                peak = peak.max(sample.abs());
            }
            let gain = self.follow(peak);
            if gain < 1. {
                for sample in frame {
                    // The product can round to just above 1.
                    *sample = (*sample * gain).clamp(-1., 1.);
                }
            }
        }
    }

    /// The gain of a frame with this peak.
    fn follow(&mut self, peak: f32) -> f32 {
        let wanted = if peak > 1. { peak.recip() } else { 1. };
        if wanted < 1. && wanted <= (1. - self.reduction) * NEAR {
            self.reduction = self.reduction.max(1. - wanted);
            self.held = self.hold;
        } else if self.held > 0 {
            self.held -= 1;
        } else if self.reduction > 0. {
            self.reduction *= self.release;
            if self.reduction < SETTLED {
                self.reduction = 0.;
            }
            self.reduction = self.reduction.max(1. - wanted);
        }
        1. - self.reduction
    }

    /// Back to unity, where silence hides the step.
    fn reset(&mut self) {
        self.reduction = 0.;
        self.held = 0;
    }
}

/// Whether every sample is finite and within [-1, 1].
fn within_full_scale(samples: &[f32]) -> bool {
    // As bits without the sign, infinity and NaN are above 1 too. Signed, as every x86-64 CPU
    // compares whole vectors of those.
    let peak = samples.iter().fold(0, |peak, v| {
        (v.to_bits() & 0x7fff_ffff).cast_signed().max(peak)
    });
    peak <= 1f32.to_bits().cast_signed()
}

/// Whether samples within full scale can add up to more in any of these rows of gains.
pub(crate) fn can_exceed<'a>(rows: impl IntoIterator<Item = &'a [f32]>) -> bool {
    rows.into_iter()
        .any(|row| row.iter().map(|gain| gain.abs()).sum::<f32>() > 1. + 1e-6)
}

/// A capture's channels mixed to the stream's by one of [`super::mix_matrix`]'s matrices.
pub struct SpeakerMix {
    /// Contiguous output rows, each with one gain per input channel.
    matrix: Vec<f32>,
    inputs: usize,
    outputs: usize,
    /// Whether the matrix only copies each channel to its own output, decided once here rather
    /// than per sample.
    identity: bool,
    /// None where the gains cannot exceed full scale.
    limiter: Option<Limiter>,
}

impl SpeakerMix {
    /// `matrix` has one row per output; the frames come at `rate` Hz.
    pub fn new(matrix: Vec<Vec<f32>>, rate: u32) -> Self {
        Self {
            inputs: matrix.first().map_or(0, Vec::len),
            outputs: matrix.len(),
            identity: super::mix_is_identity(&matrix),
            limiter: can_exceed(matrix.iter().map(Vec::as_slice)).then(|| Limiter::new(rate)),
            matrix: matrix.into_iter().flatten().collect(),
        }
    }

    pub fn inputs(&self) -> usize {
        self.inputs
    }

    pub fn outputs(&self) -> usize {
        self.outputs
    }

    /// The stream's channels of `input`, whole frames of samples within [-1, 1]. They are `input`
    /// itself where nothing needs mixing, else `output`, whose room is reused.
    pub fn apply<'a>(&mut self, input: &'a [f32], output: &'a mut Vec<f32>) -> &'a [f32] {
        if self.identity {
            return input;
        }
        output.resize(input.len() / self.inputs * self.outputs, 0.);
        for (src, dst) in input
            .chunks_exact(self.inputs)
            .zip(output.chunks_exact_mut(self.outputs))
        {
            for (dest, row) in dst.iter_mut().zip(self.matrix.chunks_exact(self.inputs)) {
                *dest = src.iter().zip(row).map(|(v, gain)| v * gain).sum();
            }
        }
        match &mut self.limiter {
            Some(limiter) => limiter.process(output, self.outputs),
            // A sum of gains up to 1 can still round to just above it.
            None => output.iter_mut().for_each(|v| *v = v.clamp(-1., 1.)),
        }
        output
    }

    /// The capture was silent for a while without delivering samples.
    pub fn silence(&mut self) {
        if let Some(limiter) = &mut self.limiter {
            limiter.reset();
        }
    }
}

#[cfg(test)]
mod tests;
