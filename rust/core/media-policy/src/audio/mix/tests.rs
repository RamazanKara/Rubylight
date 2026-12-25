use super::super::mix_matrix;
use super::*;

const SEVEN_ONE: u32 = 0x63f;
const FIVE_ONE: u32 = 0x3f;
const FIVE_ONE_SIDE: u32 = 0x60f;
const SEVEN_ONE_FOUR: u32 = rubylight_protocol::audio_ext::CHANNEL_MASK_714;
/// 5 ms at 48 kHz.
const PACKET: usize = 240;

fn mix(channels: usize, mask: u32, outputs: usize) -> SpeakerMix {
    SpeakerMix::new(mix_matrix(channels, mask, outputs).unwrap(), 48_000)
}

fn mixed(mix: &mut SpeakerMix, input: &[f32]) -> Vec<f32> {
    let mut output = Vec::new();
    let mut heard = Vec::new();
    for packet in input.chunks(PACKET * mix.inputs) {
        heard.extend_from_slice(mix.apply(packet, &mut output));
    }
    heard
}

/// `frames` of `channels`, with a sample from `at(frame, channel)`.
fn frames(frames: usize, channels: usize, at: impl Fn(usize, usize) -> f32) -> Vec<f32> {
    (0..frames * channels)
        .map(|i| at(i / channels, i % channels))
        .collect()
}

fn sine(hz: f64, frame: usize) -> f32 {
    (std::f64::consts::TAU * hz * frame as f64 / 48_000.).sin() as f32
}

fn rms_db(samples: impl Iterator<Item = f32>) -> f64 {
    let (count, sum) = samples.fold((0, 0.), |(n, sum), v| (n + 1, sum + f64::from(v).powi(2)));
    10. * (sum / f64::from(count)).log10()
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|v| v.to_bits()).collect()
}

#[test]
fn a_stereo_game_on_a_surround_output_reaches_every_client_at_its_own_level() {
    for (channels, mask) in [
        (8, SEVEN_ONE),
        (6, FIVE_ONE),
        (6, FIVE_ONE_SIDE),
        (12, SEVEN_ONE_FOUR),
    ] {
        for outputs in [2, 6, 8] {
            // Full scale, the same and different on both sides.
            for right in [440., 550.] {
                let input = frames(48_000, channels, |frame, channel| match channel {
                    0 => sine(440., frame),
                    1 => sine(right, frame),
                    _ => 0.,
                });
                let heard = mixed(&mut mix(channels, mask, outputs), &input);
                for side in 0..2 {
                    let level = rms_db(heard.iter().skip(side).step_by(outputs).copied());
                    let own = rms_db(input.iter().skip(side).step_by(channels).copied());
                    assert!(
                        (level - own).abs() < 0.1,
                        "{channels} ({mask:#x}) to {outputs}: {} dB",
                        level - own
                    );
                }
            }
        }
    }
}

#[test]
fn center_and_surround_keep_their_level_beside_the_fronts() {
    // What each channel alone reaches a client at, in the loudest of its channels.
    let level = |channels, mask, outputs, channel| {
        let input = frames(4800, channels, |frame, c| {
            if c == channel { sine(500., frame) } else { 0. }
        });
        let heard = mixed(&mut mix(channels, mask, outputs), &input);
        let own = rms_db(input.iter().skip(channel).step_by(channels).copied());
        (0..outputs)
            .map(|o| rms_db(heard.iter().skip(o).step_by(outputs).copied()) - own)
            .fold(f64::NEG_INFINITY, f64::max)
    };
    for (channels, mask, outputs, wanted) in [
        (
            8,
            SEVEN_ONE,
            2,
            vec![0., 0., -3., f64::NEG_INFINITY, -3., -3., -3., -3.],
        ),
        (
            6,
            FIVE_ONE,
            2,
            vec![0., 0., -3., f64::NEG_INFINITY, -3., -3.],
        ),
        (8, SEVEN_ONE, 6, vec![0., 0., 0., 0., -3., -3., -3., -3.]),
        (
            12,
            SEVEN_ONE_FOUR,
            8,
            vec![0., 0., 0., 0., 0., 0., 0., 0., -3., -3., -3., -3.],
        ),
    ] {
        for (channel, wanted) in wanted.into_iter().enumerate() {
            let got = level(channels, mask, outputs, channel);
            assert!(
                got == wanted || (got - wanted).abs() < 0.05,
                "{channels} to {outputs}, channel {channel}: {got} dB, not {wanted}"
            );
        }
    }
}

#[test]
fn the_loudest_sound_in_every_channel_stays_within_full_scale() {
    let signals: [fn(usize) -> f32; 4] = [
        |frame| sine(55., frame),
        |frame| sine(997., frame),
        |frame| if frame / 100 % 2 == 0 { 1. } else { -1. },
        |frame| if frame.is_multiple_of(700) { -1. } else { 0.3 },
    ];
    for (channels, mask) in [
        (8, SEVEN_ONE),
        (6, FIVE_ONE),
        (6, FIVE_ONE_SIDE),
        (12, SEVEN_ONE_FOUR),
        // With speakers no client has: front left and right of center, and back center.
        (9, 0x1ff),
    ] {
        for outputs in [2, 6, 8, 12] {
            for signal in signals {
                let input = frames(9600, channels, |frame, _| signal(frame));
                let heard = mixed(&mut mix(channels, mask, outputs), &input);
                let peak = heard.iter().fold(0f32, |peak, v| peak.max(v.abs()));
                assert!(
                    (0.99..=1.).contains(&peak),
                    "{channels} to {outputs}: {peak}"
                );
            }
        }
    }
}

#[test]
fn nothing_is_limited_where_the_gains_cannot_exceed_full_scale() {
    for (channels, mask, outputs) in [
        (2, 3, 2),
        (6, FIVE_ONE, 6),
        (8, SEVEN_ONE, 8),
        (12, SEVEN_ONE_FOUR, 12),
        (1, 4, 2),
        (2, 3, 6),
        (2, 3, 12),
        (6, FIVE_ONE, 8),
        (8, SEVEN_ONE, 12),
    ] {
        assert!(
            mix(channels, mask, outputs).limiter.is_none(),
            "{channels} to {outputs}"
        );
    }
    assert!(mix(8, SEVEN_ONE, 2).limiter.is_some());
    assert!(mix(8, SEVEN_ONE, 6).limiter.is_some());
    // An identity hands the very samples on, without a copy.
    let input = frames(PACKET, 2, |frame, _| sine(300., frame));
    let mut output = Vec::new();
    assert!(std::ptr::eq(
        mix(2, 3, 2).apply(&input, &mut output),
        &input[..]
    ));
    assert_eq!(output.capacity(), 0);
}

#[test]
fn samples_within_full_scale_pass_the_limiter_bit_for_bit() {
    let mut limiter = Limiter::new(48_000);
    let mut input = frames(4800, 2, |frame, c| sine(100. + 37. * c as f64, frame));
    input[..6].copy_from_slice(&[
        1.,
        -1.,
        -0.,
        1e-40,
        f32::MIN_POSITIVE,
        1. - f32::EPSILON / 2.,
    ]);
    for packet in input.chunks(PACKET * 2) {
        let mut samples = packet.to_vec();
        limiter.process(&mut samples, 2);
        assert_eq!(bits(&samples), bits(packet));
    }
    assert_eq!(limiter, Limiter::new(48_000));
    // So do the frames of a packet before its first peak.
    let mut samples = frames(PACKET, 2, |frame, _| if frame < 200 { 0.7 } else { 1.4 });
    limiter.process(&mut samples, 2);
    assert!(samples[..400].iter().all(|v| *v == 0.7));
    assert!(samples[400..].iter().all(|v| (*v - 1.).abs() < 1e-6));
}

#[test]
fn one_gain_serves_all_channels_and_returns_to_unity() {
    for rate in [44_100, 48_000, 192_000] {
        let mut limiter = Limiter::new(rate);
        // One frame at twice full scale on the left only.
        let mut hit = [2., 0.5];
        limiter.process(&mut hit, 2);
        assert_eq!(hit, [1., 0.25]);
        let (mut last, mut settled) = (0.5, None);
        for frame in 0..rate * 2 {
            let mut quiet = [0.5, -0.5];
            limiter.process(&mut quiet, 2);
            assert_eq!(quiet[0], -quiet[1]);
            let gain = quiet[0] * 2.;
            // Held for 20 ms, then rising without a step that could be heard.
            assert!(
                gain >= last && gain - last < 2e-4,
                "{frame}: {last} to {gain}"
            );
            assert!(gain == 0.5 || frame >= rate / 50 - 1);
            if gain == 1. {
                settled.get_or_insert(frame);
            }
            last = gain;
        }
        let ms = settled.unwrap() * 1000 / rate;
        assert!((1000..1500).contains(&ms), "{ms} ms at {rate} Hz");
        let mut samples = [0.123, -0.987];
        limiter.process(&mut samples, 2);
        assert_eq!(samples, [0.123, -0.987]);
    }
}

#[test]
fn a_steady_bass_note_keeps_one_gain() {
    // A gain that rises between the waves of a low note distorts it.
    let mut limiter = Limiter::new(48_000);
    let mut samples = frames(48_000, 2, |frame, _| 2. * sine(31.3, frame));
    for packet in samples.chunks_mut(PACKET * 2) {
        limiter.process(packet, 2);
    }
    for (frame, sample) in samples.iter().step_by(2).enumerate().skip(4800) {
        assert!((sample - sine(31.3, frame)).abs() < 1e-3, "{frame}");
    }
}

#[test]
fn nan_and_infinity_become_silence_and_leave_the_rest_alone() {
    let mut limiter = Limiter::new(48_000);
    let mut samples = [f32::NAN, 0.5, f32::INFINITY, -0.5, 0.25, f32::NEG_INFINITY];
    limiter.process(&mut samples, 2);
    assert_eq!(samples, [0., 0.5, 0., -0.5, 0.25, 0.]);
    assert_eq!(limiter, Limiter::new(48_000));
    // The largest finite sample is limited like any other, and the gain comes back.
    let mut samples = [f32::MAX, f32::MIN, 0.5, 0.5];
    limiter.process(&mut samples, 2);
    assert!(samples.iter().all(|v| v.abs() <= 1.));
    let mut quiet = vec![0.5; 2 * 48_000 * 2];
    limiter.process(&mut quiet, 2);
    assert!(quiet.iter().all(|v| (0. ..=0.5).contains(v)));
    assert_eq!(quiet.last(), Some(&0.5));
}

/// `cargo test --release -p butterpollo-media-policy --lib audio::mix -- --ignored --nocapture`
#[test]
#[ignore = "benchmark; run in release with --ignored --nocapture"]
fn bench() {
    /// The mix before the limiter: the same sum per row, clamped.
    fn clamped(matrix: &[f32], inputs: usize, input: &[f32], output: &mut Vec<f32>) {
        let outputs = matrix.len() / inputs;
        output.resize(input.len() / inputs * outputs, 0.);
        for (src, dst) in input
            .chunks_exact(inputs)
            .zip(output.chunks_exact_mut(outputs))
        {
            for (dest, row) in dst.iter_mut().zip(matrix.chunks_exact(inputs)) {
                let sum: f32 = src.iter().zip(row).map(|(v, gain)| v * gain).sum();
                *dest = if sum.is_finite() {
                    sum.clamp(-1., 1.)
                } else {
                    0.
                };
            }
        }
    }
    let median = |mut packet: Box<dyn FnMut(usize)>| {
        let mut times: Vec<_> = (0..20_000)
            .map(|i| {
                let start = std::time::Instant::now();
                packet(i);
                start.elapsed().as_nanos()
            })
            .collect();
        times.sort_unstable();
        times[times.len() / 2]
    };
    for (channels, mask, outputs) in [
        (6, FIVE_ONE, 2),
        (8, SEVEN_ONE, 2),
        (8, SEVEN_ONE, 6),
        (12, SEVEN_ONE_FOUR, 8),
    ] {
        for (name, loudness) in [("quiet", 0.2), ("limited", 1.)] {
            let source: Vec<Vec<f32>> = (0..32)
                .map(|packet| {
                    frames(PACKET, channels, |frame, channel| {
                        loudness * sine(90. + channel as f64, packet * PACKET + frame)
                    })
                })
                .collect();
            let matrix = mix_matrix(channels, mask, outputs).unwrap().concat();
            let (input, mut output) = (source.clone(), Vec::new());
            let before = median(Box::new(move |i| {
                clamped(&matrix, channels, &input[i % 32], &mut output);
                std::hint::black_box(&output);
            }));
            let (mut mix, mut output) = (mix(channels, mask, outputs), Vec::new());
            let after = median(Box::new(move |i| {
                std::hint::black_box(mix.apply(&source[i % 32], &mut output));
            }));
            println!("{channels} to {outputs}, {name}: {before} ns before, {after} ns after");
        }
    }
}
