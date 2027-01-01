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
fn the_pc_owner_chooses_the_gpu_priority() {
    use native::GpuPriority::{Automatic, High, Normal};
    for (saved, priority) in [
        ("", Automatic),
        ("stream_gpu_priority = auto\n", Automatic),
        ("stream_gpu_priority = normal\n", Normal),
        ("stream_gpu_priority = high\n", High),
    ] {
        assert_eq!(gpu_priority(&Config::parse(saved).unwrap()), priority);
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
pub(super) fn picture(device: &Device, turn: u8) -> GpuImage {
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
fn only_intels_first_picture_of_a_size_may_take_longer_than_a_stalled_encoder() {
    for (backend, slowly) in [("qsv", true), ("amf", false), ("nvenc", false)] {
        assert_eq!(sets_up_slowly(backend), slowly, "{backend}");
    }
    let device = Device::none();
    let mut encoder =
        Encoder::new_gpu_options(&stream(0), &picture(&device, 0), &software_settings()).unwrap();
    encoder.backend = "qsv";
    for (turn, first) in [(0, true), (1, false)] {
        encoder
            .encode_gpu(&picture(&device, turn), first, 0)
            .unwrap();
        let mut seen = false;
        // Opening x264 for the first picture takes long enough to be seen.
        while encoder.backlog() > 0 {
            seen |= encoder.worker.setting_up() && encoder.input_pending();
        }
        encoder.finish().unwrap();
        assert_eq!(seen, first);
        assert!(!encoder.input_pending());
    }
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

/// Encodes one picture at `kbps`. Returns whether it is a keyframe, and the encoder's bitrate.
fn step(encoder: &mut Encoder, turn: u8, kbps: u32) -> (bool, u32) {
    let device = encoder.probe.clone().unwrap_or_else(Device::none);
    let mut out = encoder
        .encode_gpu(&picture(&device, turn), false, kbps)
        .unwrap();
    out.extend(encoder.finish().unwrap());
    // The encoder's thread hands the picture over first, and then says so.
    let until = Instant::now() + Duration::from_secs(5);
    let actual = loop {
        match encoder.settled(kbps) {
            Some(Settled::Refused(actual)) => break actual,
            Some(_) => break kbps,
            None => assert!(Instant::now() < until, "no rate after a picture"),
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    (out[0].idr, actual)
}

#[test]
fn x264_takes_a_small_bitrate_step_without_a_keyframe() {
    let device = Device::none();
    let mut encoder =
        Encoder::new_gpu_options(&stream(0), &picture(&device, 0), &software_settings()).unwrap();
    assert_eq!(step(&mut encoder, 0, 4000), (true, 4000));
    for (turn, kbps) in [(1, 3800), (2, 2000), (3, 6000)] {
        assert_eq!(step(&mut encoder, turn, kbps), (false, kbps));
    }
}

/// `cargo test --release -p rubylight-linux-graphics vaapi_ -- --ignored`
#[test]
#[ignore = "encodes on this PC's AMD or Intel GPU"]
fn vaapi_takes_a_small_bitrate_step_with_the_packages_ffmpeg() {
    let live = option_env!("RUBYLIGHT_CODECS").is_some();
    for codec in 0..3 {
        let mut encoder = Encoder::new_options(&stream(codec), "", &Config::default()).unwrap();
        assert!(["amf", "qsv"].contains(&encoder.backend()));
        assert_eq!(step(&mut encoder, 0, 4000), (true, 4000));
        let small = if live { 3800 } else { 4000 };
        assert_eq!(step(&mut encoder, 1, 3800), (false, small), "codec {codec}");
        assert_eq!(step(&mut encoder, 2, 2000), (!live, 2000), "codec {codec}");
    }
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

/// Only a constant rate makes AMD's HEVC encoder keep to the buffer (#511).
#[test]
fn amd_holds_hevc_to_one_picture_and_everything_else_stays() {
    let options = |backend, codec, quantizer| rate_control(backend, codec, quantizer);
    assert_eq!(options("amf", 1, None).unwrap(), "rc_mode=CBR");
    assert_eq!(options("amf", 1, Some(18)).unwrap(), "rc_mode=CBR:qmin=18");
    assert_eq!(options("amf", 0, Some(18)).unwrap(), "rc_mode=VBR");
    assert_eq!(options("amf", 2, Some(18)).unwrap(), "rc_mode=VBR");
    for backend in ["qsv", "nvenc", "software", "pyrowave"] {
        for codec in 0..4 {
            assert_eq!(options(backend, codec, Some(18)), None, "{backend}");
        }
    }
    // The report's stream, 4K at 120 Hz, and a slow link: always one picture's share.
    let increase = vbv_increase(&Config::default(), false, 1);
    for (kbps, rate, kbits) in [
        (79_738, 60_000, 1328),
        (200_000, 120_000, 1666),
        (5_000, 60_000, 83),
    ] {
        assert_eq!(vbv(kbps, rate, increase), kbits);
    }
}

/// Coarse enough for the first moving picture, fine enough for still text (#511).
#[test]
fn the_lowest_quantizer_follows_the_bits_of_a_point() {
    let lowest = |mbps: u32, fps: u32, width: u64, height: u64, hdr| {
        lowest_quantizer(mbps * 1000, fps * 1000, width * height, hdr)
    };
    // The report's stream, 1080p60 in packed 4:4:4, and ordinary ones
    for (mbps, fps, width, height) in [
        (80, 60, 1920, 2160),
        (40, 60, 1920, 1080),
        (150, 60, 1920, 1080),
        (5, 60, 1920, 1080),
        (150, 120, 3840, 2160),
        (500, 120, 3840, 2160),
    ] {
        assert_eq!(lowest(mbps, fps, width, height, false), Some(18));
        assert_eq!(lowest(mbps, fps, width, height, true), Some(12), "HDR");
    }
    // A fast link gets finer pictures, and then all it can carry.
    assert_eq!(lowest(300, 60, 1920, 1080, false), Some(14));
    assert_eq!(lowest(300, 60, 1920, 1080, true), Some(12));
    assert_eq!(lowest(500, 60, 1920, 1080, false), None);
    assert_eq!(lowest(500, 60, 1920, 1080, true), None);
}

#[test]
fn software_hevc_allows_two_frames_unless_the_preset_or_user_sets_a_buffer() {
    let config = software_settings();
    assert_eq!(vbv_increase(&config, true, 1), 100);
    assert_eq!(vbv_increase(&config, false, 1), 0);
    assert_eq!(vbv_increase(&config, true, 0), 50);
    assert_eq!(vbv_increase(&config, true, 2), 0);
    for (settings, expected) in [
        ("stream_preset = lowest_latency", 0),
        ("stream_preset = reference", 400),
        ("stream_preset = workstation", 100),
        ("nvenc_vbv_increase = 0", 0),
        ("stream_preset = balanced\nnvenc_vbv_increase = 25", 25),
    ] {
        let mut config = Config::parse(settings).unwrap();
        butterpollo_media_policy::stream_preset::fill(&mut config);
        assert_eq!(vbv_increase(&config, true, 1), expected, "{settings}");
    }
}

#[test]
fn only_lowest_latency_overrides_the_software_av1_default() {
    for name in ["", "balanced", "reference", "workstation"] {
        let config = Config::parse(&format!("stream_preset = {name}")).unwrap();
        assert_eq!(software_preset(&config, 2, 1920 * 1080 * 60), None);
    }
    let fast = Config::parse("stream_preset = lowest_latency").unwrap();
    assert_eq!(software_preset(&fast, 2, 1920 * 1080 * 60), Some("10"));
    assert_eq!(software_preset(&fast, 1, 1920 * 1080 * 60), None);
    assert_eq!(software_preset(&fast, 0, 3840 * 2160 * 60), None);
    assert_eq!(
        software_preset(&fast, 0, 3840 * 2160 * 120),
        Some("ultrafast")
    );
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
        spatial_aq: false,
    };
    assert_eq!(
        choices("nvenc", "stream_preset = lowest_latency\n"),
        (p(1), fast)
    );
    let chosen = "nvenc_preset = 3\nnvenc_twopass = full_res\nnvenc_split_encode = disabled\nnvenc_spatial_aq = false\n";
    let slow = native::Nvenc {
        multipass: 2,
        split: 15,
        spatial_aq: false,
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
        encoding_threads(),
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
            encoding_threads(),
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
    // Its thread goes right after the answer, which can take a moment on a busy PC.
    let until = Instant::now() + Duration::from_secs(20);
    let gone = loop {
        if let Some(gone) = hangs.finished() {
            break gone;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(1));
    };
    assert!(gone.is_err());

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

#[test]
fn nvenc_pipeline_requires_opt_in_and_never_overrides_lowest_latency() {
    let balanced = Config::parse("stream_preset = balanced").unwrap();
    let lowest = Config::parse("stream_preset = lowest_latency").unwrap();
    assert!(pipeline_enabled("nvenc", true, &balanced, true));
    assert!(!pipeline_enabled("nvenc", true, &lowest, true));
    assert!(!pipeline_enabled("nvenc", true, &balanced, false));
    assert!(!pipeline_enabled("nvenc", false, &balanced, true));
    assert!(!pipeline_enabled("amf", true, &balanced, true));
}

#[test]
fn finish_collects_all_queued_pictures() {
    let device = Device::none();
    let image = picture(&device, 0);
    let mut encoder = Encoder::new_gpu_options(&stream(0), &image, &software_settings()).unwrap();
    let mut output = Vec::new();
    for _ in 0..3 {
        encoder
            .encode_gpu_into(&image, false, 0, &mut output)
            .unwrap();
    }
    output.extend(encoder.finish().unwrap());
    assert_eq!(output.len(), 3);
    assert_eq!(encoder.backlog(), 0);
}

#[test]
fn repeated_pixels_match_fresh_conversions_through_cursor_menu_and_rate_changes() {
    fn run(codec: u8, repeat: bool) -> Vec<Vec<u8>> {
        let device = Device::none();
        let mut image = picture(&device, 1);
        // A sliced x264 encoder can spend a different number of bits on
        // identical pixels depending on which slice finishes first.
        let mut enc = open(
            &stream(codec),
            &device,
            Some(&image),
            &software_settings(),
            &recorded_warnings(),
            1,
        )
        .unwrap();
        let mut out = Vec::new();
        for n in 0..18 {
            match n {
                2 => {
                    image.cursor = Some(crate::cursor::Cursor {
                        width: 16,
                        height: 16,
                        position: [10, 10],
                        hotspot: [0; 2],
                        sdr_white_nits: None,
                        pixels: vec![255; 16 * 16 * 4].into(),
                    })
                }
                4 => image.cursor.as_mut().unwrap().position[0] += 50,
                6 | 8 => enc.set_overlay(Some(Overlay::new(
                    n,
                    [0; 2],
                    [64; 2],
                    1,
                    vec![n as u8 * 30; 64 * 64 * 4].into(),
                ))),
                10 => enc.set_overlay(None),
                14 => image = picture(&device, 2),
                _ => {}
            }
            enc.set_repeat(repeat && n > 0);
            let mut pieces = enc
                .encode_gpu(&image, n == 16, if n == 12 { 7000 } else { 0 })
                .unwrap();
            pieces.extend(enc.finish().unwrap());
            assert_eq!(pieces.len(), 1);
            if n == 16 {
                assert!(pieces[0].idr);
            }
            out.push(pieces[0].bytes.to_vec());
        }
        out
    }
    for codec in [0, 1] {
        let fresh = run(codec, false);
        for (index, (bytes, reference)) in run(codec, true).iter().zip(fresh).enumerate() {
            assert!(bytes == &reference, "codec {codec}, picture {index}");
        }
    }
}

#[test]
fn hevc_rollover_uses_the_first_eligible_repeat_in_a_long_stream() {
    let device = Device::none();
    let mut config = stream(1);
    config.width = 96;
    config.height = 96;
    let image = GpuImage::upload(
        &device,
        &Image {
            width: 96,
            height: 96,
            stride: 96 * 4,
            bytes: vec![127; 96 * 96 * 4],
            captured: Instant::now(),
            pixel: Pixel::Bgra8,
        },
    )
    .unwrap();
    let mut enc = Encoder::new_gpu_options(&config, &image, &software_settings()).unwrap();
    let mut keys = Vec::new();
    for index in 0..=30_000 {
        enc.set_repeat(index >= 29_399);
        let mut out = enc.encode_gpu(&image, false, 0).unwrap();
        out.extend(enc.finish().unwrap());
        assert_eq!(out.len(), 1);
        if out[0].idr {
            // A real IDR (types 19/20) resets the decoder's signed picture counter.
            assert!(
                out[0]
                    .bytes
                    .windows(4)
                    .any(|unit| unit[..3] == [0, 0, 1] && matches!((unit[3] >> 1) & 63, 19 | 20))
            );
            keys.push(index);
        }
    }
    assert_eq!(keys, [0, 29_400]);
}

#[test]
fn amd_checks_the_import_without_starting_a_small_encoder() {
    for backend in ["amf", "nvenc", "qsv"] {
        let mut actions = Vec::new();
        check_import(
            backend,
            &mut actions,
            |log| {
                log.push("convert");
                Ok(())
            },
            |log| {
                log.push("encode");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            actions,
            [if backend == "amf" {
                "convert"
            } else {
                "encode"
            }]
        );
    }
    for reason in ["format", "modifier", "import", "conversion", "fence"] {
        let err = check_import(
            "amf",
            &mut (),
            |_| anyhow::bail!("{reason}"),
            |_| panic!("unexpected encode"),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), reason);
    }
}
