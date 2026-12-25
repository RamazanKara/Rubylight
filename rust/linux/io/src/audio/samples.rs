//! Captured samples on their way to the encoder.

/// PCM queued across PipeWire buffers: the Windows host's own bounding and drift rules.
pub(super) struct CaptureSamples {
    pub(super) resampler: butterpollo_media_policy::audio::Resampler,
    pub(super) output_rate: u32,
    pub(super) mix: butterpollo_media_policy::audio::SpeakerMix,
    pub(super) input: Vec<f32>,
    pub(super) output: Vec<f32>,
    /// Frames, at the resampler's input rate, this host discarded from the queue since
    /// they were last taken: audio PipeWire delivered and nothing sent.
    pub(super) trimmed: u64,
}
impl CaptureSamples {
    /// The audio discarded since the last call, as 48 kHz samples of a device running at `rate`.
    pub(super) fn take_trimmed(&mut self, rate: u32) -> u64 {
        std::mem::take(&mut self.trimmed) * 48_000 / u64::from(rate)
    }
    /// The audio queued and not yet read, as 48 kHz samples of a device running at `rate`.
    pub(super) fn queued(&self, rate: u32) -> u64 {
        self.resampler.queued() as u64 * 48_000 / u64::from(rate)
    }
    pub(super) fn push_packet(&mut self, samples: &[f32]) {
        self.input.resize(samples.len(), 0.);
        for (d, v) in self.input.iter_mut().zip(samples) {
            *d = clamp_sample(*v);
        }
        let mixed = self.mix.apply(&self.input, &mut self.output);
        self.trimmed += self.resampler.push_slice_clamped(mixed) as u64;
    }
    /// One packet of `frames` into `out` (emptied first), when that much is queued.
    ///
    /// The node that drives the packets is drained each time, so what is queued in between is only
    /// the rest of a graph cycle and says nothing about its clock. A node read at that one's pace
    /// (`paced`) may run apart from it, and its queue shows by how much.
    pub(super) fn read_into(&mut self, frames: usize, out: &mut Vec<f32>, paced: bool) -> bool {
        // Steady state queues under one graph cycle plus a packet;
        // keep two full packets once a stall left more than 30 ms. Round up
        // so non-integer-ms packet sizes (e.g. 44.1 kHz 5 ms = 221 frames or
        // 24-bit Hi-Res PCM) never trim below two full packets.
        let rate = u64::from(self.output_rate.max(1));
        let limit_ms = (frames as u64).saturating_mul(3000).div_ceil(rate).max(30) as u32;
        let target_ms = (frames as u64).saturating_mul(2000).div_ceil(rate).max(1) as u32;
        let trimmed_frames = self.resampler.bound(limit_ms, target_ms);
        if trimmed_frames > 0 {
            self.trimmed += trimmed_frames as u64;
            tracing::debug!("audio capture backlog dropped");
        }
        let read = self.resampler.read_into(frames, out);
        if read && paced {
            self.resampler.step_drift(target_ms);
        }
        read
    }
}
#[inline]
fn clamp_sample(v: f32) -> f32 {
    // Mask non-finite lanes to +0.0 branchlessly so LLVM can auto-vectorize
    // float capture while preserving exact NaN/Inf -> +0.0 and -0.0 semantics.
    let finite = (v.to_bits() & 0x7FFF_FFFF) < 0x7F80_0000;
    let clamped = v.clamp(-1.0, 1.0);
    f32::from_bits(clamped.to_bits() & (finite as u32).wrapping_neg())
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_media_policy::audio::{Resampler, SpeakerMix, mix_matrix};

    fn capture(channels: usize) -> CaptureSamples {
        let matrix = mix_matrix(channels, 0, channels).unwrap();
        CaptureSamples {
            resampler: Resampler::with_output_rate(48_000, 48_000, channels).unwrap(),
            output_rate: 48_000,
            mix: SpeakerMix::new(matrix, 48_000),
            input: Vec::new(),
            output: Vec::new(),
            trimmed: 0,
        }
    }

    #[test]
    fn stream_capture_follows_the_graph_clock_across_bursts_and_skew() {
        for quantum in [128, 256, 480, 1024] {
            for (channels, packet) in [(8, 50), (2, 240)] {
                // A clock 100 ppm slow, exact and 100 ppm fast.
                for scale in [9_999, 10_000, 10_001] {
                    let supplied = |cycle: usize| cycle * quantum * scale / 10_000;
                    let input: Vec<_> = (0..supplied(60) * channels)
                        .map(|i| (i % 1021) as f32 / 512. - 1.)
                        .collect();
                    let (mut samples, mut out, mut sent) = (capture(channels), Vec::new(), 0);
                    for cycle in 1usize..=60 {
                        samples.push_packet(
                            &input[supplied(cycle - 1) * channels..supplied(cycle) * channels],
                        );
                        while samples.read_into(packet, &mut out, false) {
                            assert!(out == input[sent * channels..(sent + packet) * channels]);
                            sent += packet;
                        }
                        assert_eq!(sent + samples.resampler.queued(), supplied(cycle));
                    }
                    assert_eq!((samples.trimmed, samples.resampler.drift_ppm()), (0, 0.));
                }
            }
        }
    }

    #[test]
    fn a_node_read_at_another_ones_pace_is_steered_before_it_has_to_drop_sound() {
        let (mut samples, mut out) = (capture(2), Vec::new());
        // Always 20 ms ahead of the packets, where 10 ms are wanted.
        samples.push_packet(&[0.25; 960 * 2]);
        for _ in 0..200 {
            samples.push_packet(&[0.25; 240 * 2]);
            assert!(samples.read_into(240, &mut out, true));
        }
        assert!(samples.resampler.drift_ppm() > 0.);
        assert_eq!(samples.trimmed, 0);
    }
}
