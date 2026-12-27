//! The software encoder behind the stream's interface: real libx264 output, no GPU.
use super::*;
use crate::capture::Pixel;
use std::time::Duration;

fn software_settings() -> Config {
    Config::parse("encoder = software\n").unwrap()
}
fn stream(codec: u8) -> Negotiated {
    Negotiated {
        width: 640,
        height: 368,
        codec,
        bitrate_kbps: 4000,
        references: 0,
        slices: 1,
        ..Negotiated::default()
    }
}
#[test]
fn only_strix_halo_refuses_av1() {
    assert!(resets_the_gpu("amf", 0x1586, 2));
    assert!(!resets_the_gpu("amf", 0x1586, 1));
    assert!(!resets_the_gpu("amf", 0x1900, 2));
    assert!(!resets_the_gpu("software", 0x1586, 2));
}

/// A picture that differs from the others, as a moving game does.
fn picture(device: &Device, turn: u8) -> GpuImage {
    let (width, height) = (640u32, 368u32);
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let shade = (x / 8 + y / 8) as u8 ^ turn.wrapping_mul(7);
            bytes.extend_from_slice(&[shade, shade.wrapping_add(80), turn, 255]);
        }
    }
    let image = Image {
        width,
        height,
        stride: width as usize * 4,
        bytes,
        captured: Instant::now(),
        pixel: Pixel::Bgra8,
    };
    GpuImage::upload(device, &image).unwrap()
}
/// The unit types of the NAL units in an Annex B H.264 stream.
fn units(bytes: &[u8]) -> Vec<u8> {
    bytes
        .windows(4)
        .filter(|four| four[..3] == [0, 0, 1])
        .map(|four| four[3] & 0x1f)
        .collect()
}

#[test]
fn pictures_come_back_whole_in_order_and_start_with_a_keyframe() {
    let device = Device::none();
    let settings = software_settings();
    let mut encoder =
        Encoder::new_gpu_options(&stream(0), &picture(&device, 0), &settings).unwrap();
    assert_eq!(encoder.backend(), "software");
    let mut out = Vec::new();
    for turn in 0..8 {
        out.extend(
            encoder
                .encode_gpu(&picture(&device, turn), false, 0)
                .unwrap(),
        );
        // A slow CPU is no stalled driver: the stream must not start over with the same picture.
        assert!(encoder.input_pending() || encoder.backlog() == 0);
        out.extend(encoder.finish().unwrap());
        assert_eq!(encoder.backlog(), 0);
        assert!(!encoder.input_pending());
    }
    assert_eq!(out.len(), 8);
    assert!(out[0].idr && out[1..].iter().all(|frame| !frame.idr));
    assert!(out.iter().all(|frame| matches!(frame.unit, Unit::Whole)));
    let first = units(&out[0].bytes);
    assert!(first.contains(&7) && first.contains(&8) && first.contains(&5));
    assert!(units(&out[1].bytes).contains(&1));
}

#[test]
fn the_event_tells_of_output_and_rests_once_it_is_taken() {
    let device = Device::none();
    let mut encoder =
        Encoder::new_gpu_options(&stream(0), &picture(&device, 0), &software_settings()).unwrap();
    let timer = crate::timing::Timer::new().unwrap();
    for turn in 0..3 {
        let mut out = encoder
            .encode_gpu(&picture(&device, turn), false, 0)
            .unwrap();
        while out.is_empty() {
            let event = encoder.output_event().unwrap();
            assert!(
                timer
                    .until_or_signal(Instant::now() + Duration::from_secs(5), event)
                    .unwrap(),
                "no output within five seconds"
            );
            out = encoder.poll().unwrap();
        }
        assert!(!encoder.pending());
        let event = encoder.output_event().unwrap();
        assert!(
            !timer
                .until_or_signal(Instant::now() + Duration::from_millis(20), event)
                .unwrap()
        );
    }
}

#[test]
fn a_lost_picture_is_repaired_without_a_keyframe_while_an_older_one_is_known() {
    for (width, height) in [(640, 368), (3840, 2160)] {
        let config = Negotiated {
            width,
            height,
            bitrate_kbps: 40_000,
            ..stream(0)
        };
        repair(&config);
    }
    let device = Device::none();
    let limited = Negotiated {
        references: 1,
        ..stream(0)
    };
    let restricted =
        Encoder::new_gpu_options(&limited, &picture(&device, 0), &software_settings()).unwrap();
    assert!(!restricted.supports_invalidation());
}

fn repair(config: &Negotiated) {
    let device = Device::none();
    let mut encoder =
        Encoder::new_gpu_options(config, &picture(&device, 0), &software_settings()).unwrap();
    assert_eq!(encoder.slice_delivery() > 0, config.width == 3840);
    assert!(encoder.supports_invalidation());
    for turn in 0..6 {
        encoder
            .encode_gpu(&picture(&device, turn), false, 0)
            .unwrap();
        encoder.finish().unwrap();
    }
    // Pictures are numbered from one: the client lost the last.
    assert!(encoder.invalidate_ref_frames(6, 6));
    // A quick encoder gives the picture with the call that takes it.
    let mut repaired = encoder.encode_gpu(&picture(&device, 6), false, 0).unwrap();
    repaired.extend(encoder.finish().unwrap());
    assert_eq!(repaired.len(), 1);
    assert!(matches!(repaired[0].unit, Unit::Whole));
    assert!(repaired[0].idr != repaired[0].after_invalidation);
    // Everything it could refer to is lost: the host asks for a keyframe instead.
    assert!(!encoder.invalidate_ref_frames(1, 7));
    let mut key = encoder.encode_gpu(&picture(&device, 7), true, 0).unwrap();
    key.extend(encoder.finish().unwrap());
    assert!(key[0].idr);
}

#[test]
fn hevc_and_av1_encode_in_software_too() {
    let device = Device::none();
    for codec in [1, 2] {
        let mut encoder =
            Encoder::new_gpu_options(&stream(codec), &picture(&device, 0), &software_settings())
                .unwrap();
        let mut out = encoder.encode_gpu(&picture(&device, 0), true, 0).unwrap();
        out.extend(encoder.finish().unwrap());
        assert_eq!(out.len(), 1, "codec {codec}");
        assert!(out[0].idr && !out[0].bytes.is_empty());
    }
}

#[test]
fn automatic_never_falls_back_to_the_cpu() {
    let device = Device::none();
    let refused = Encoder::new_gpu_options(&stream(0), &picture(&device, 0), &Config::default());
    assert!(refused.is_err());
}

#[test]
fn the_vbv_is_one_picture_and_what_the_setting_adds() {
    assert_eq!(vbv(12_000, 60_000, 0), 200);
    assert_eq!(vbv(12_000, 60_000, 50), 300);
}

#[test]
fn nvenc_takes_its_settings_and_the_stream_preset() {
    let choices = |backend, config: &str| {
        nvenc_choices(backend, &Config::parse(config).unwrap(), &stream(1)).unwrap()
    };
    let p = |n: u32| Some(format!("p{n}"));
    // What the encoder took before it read them
    let usual = (p(1), native::Nvenc::default());
    assert_eq!(choices("nvenc", ""), usual);
    let fast = native::Nvenc {
        multipass: 0,
        split: 1,
    };
    assert_eq!(
        choices("nvenc", "stream_preset = lowest_latency\n"),
        (p(1), fast)
    );
    let chosen = "nvenc_preset = 3\nnvenc_twopass = full_res\nnvenc_split_encode = disabled\n";
    let slow = native::Nvenc {
        multipass: 2,
        split: 15,
    };
    assert_eq!(choices("nvenc", chosen), (p(3), slow));
    let none = (None, native::Nvenc::default());
    assert_eq!(choices("amf", chosen), none);
}

#[test]
fn x264_focus_measures_the_encoded_bitstream() {
    use encoder_focus::Support;
    let stream = Negotiated {
        width: 640,
        height: 480,
        fps: 30,
        bitrate_kbps: 2000,
        ..Negotiated::default()
    };
    let mut encoder = open(
        &stream,
        &Device::none(),
        None,
        &software_settings(),
        &recorded_warnings(),
    )
    .unwrap();
    let measured = encoder.probe_focus().unwrap();
    assert!(matches!(measured, Support::Verified { .. }), "{measured:?}");
}

#[test]
fn x264_focus_tracks_mixed_motion_and_switches_live_without_a_keyframe() {
    use crate::compute::FocusSettings;
    use encoder_focus::Mode;
    // Partial macroblocks along both edges, including the native 4:4:4 planes.
    for yuv444 in [false, true] {
        let stream = Negotiated {
            width: 636,
            height: 366,
            yuv444,
            ..stream(0)
        };
        let mut encoder = open(
            &stream,
            &Device::none(),
            None,
            &software_settings(),
            &recorded_warnings(),
        )
        .unwrap();
        let mut image = Image {
            width: stream.width,
            height: stream.height,
            stride: stream.width as usize * 4,
            pixel: Pixel::Bgra8,
            bytes: vec![80; (stream.width * stream.height * 4) as usize],
            captured: Instant::now(),
        };
        encoder.set_focus_verify(Some(1));
        for n in 0..8 {
            encoder
                .set_focus((n < 7).then_some(FocusSettings {
                    mode: if n < 6 { Mode::Static } else { Mode::Centre },
                    levels: Default::default(),
                    cursor: Some((0, 0)),
                }))
                .unwrap();
            for row in image.bytes.chunks_exact_mut(image.stride) {
                if n > 1 {
                    row[..image.stride / 2].fill(n * 20);
                }
            }
            let frames = encoder.encode(&image, n == 4, 0).unwrap();
            assert_eq!(frames[0].idr, n == 0 || n == 4);
        }
        let stats = encoder.focus_stats().unwrap();
        assert_eq!(
            (stats.skipped_recovery, stats.uniform, stats.maps),
            (2, 1, 4)
        );
        assert!(stats.qp_delta.is_some());
    }
}

#[test]
fn an_encoder_that_hangs_holds_nobody_up() {
    let (never, wait) = mpsc::channel::<()>();
    let hangs = Starting(aside(move || bail!("{:?}", wait.recv())).unwrap());
    assert!(hangs.finished().is_none());
    drop(never);
    assert!(
        hangs
            .0
            .recv_timeout(Duration::from_secs(20))
            .unwrap()
            .is_err()
    );
    // Its thread is gone.
    assert!(hangs.finished().unwrap().is_err());

    let device = Device::none();
    let starting = Encoder::start(&stream(0), &picture(&device, 0), &software_settings()).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    let encoder = loop {
        if let Some(encoder) = starting.finished() {
            break encoder.unwrap();
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(encoder.backend(), "software");
}
