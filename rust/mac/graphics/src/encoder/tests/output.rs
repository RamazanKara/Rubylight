//! What the client sees: colours, shapes, order, and the couch menu.
use super::{decode::Decoder, pictures::*, *};
use butterpollo_media_policy::display_policy;

/// What Nightjar announces with HDR on: always BT.2020, and ten bits only where the codec has them.
fn asked_with_hdr_on(codec: u8, ten_bit: bool, full_range: bool) -> Negotiated {
    let announce = format!(
        "v=0\r\no=android 0 14 IN IPv4 127.0.0.1\r\ns=NVIDIA Streaming Client\r\n\
         a=x-nv-video[0].clientViewportWd:640 \r\n\
         a=x-nv-video[0].clientViewportHt:368 \r\n\
         a=x-nv-video[0].maxFPS:60 \r\n\
         a=x-nv-video[0].packetSize:1024 \r\n\
         a=x-nv-vqos[0].bw.maximumBitrateKbps:20000 \r\n\
         a=x-nv-vqos[0].bitStreamFormat:{codec} \r\n\
         a=x-nv-video[0].dynamicRangeMode:{} \r\n\
         a=x-nv-video[0].encoderCscMode:{} \r\n",
        u8::from(ten_bit),
        4 + u8::from(full_range),
    );
    Negotiated::from_sdp(announce.as_bytes()).unwrap()
}

/// Issue #490: a virtual display on a Mac has no HDR, and the stream has to start all the same.
#[test]
fn hdr_asked_for_without_an_hdr_picture_streams_the_colours_of_an_sdr_stream() {
    use butterpollo_media_policy::{hdr::restore_hdr, stream_policy::stream_sdr_10bit};
    let _alone = alone();
    let image = upload(&bars(640, 368));
    for (codec, ten_bit) in [(1, true), (1, false), (0, false)] {
        for full_range in [false, true] {
            let asked = asked_with_hdr_on(codec, ten_bit, full_range);
            assert_eq!((asked.hdr, asked.csc_mode >> 1), (ten_bit, 2));
            let mut sdr = asked.clone();
            if ten_bit {
                // What the host does once the first picture shows that the display has no HDR.
                stream_sdr_10bit(&mut sdr);
            }
            let off = Negotiated {
                csc_mode: 2 + u8::from(full_range),
                sdr_10bit: ten_bit,
                ..stream(codec, 640, 368)
            };
            let [with, without] = [&sdr, &off].map(|config| {
                let mut encoder = Encoder::new_gpu(config, &image).unwrap();
                let out = encode(&mut encoder, &image, true);
                let colour = nal::units(&out[0].bytes)
                    .find_map(|unit| {
                        if codec == 0 {
                            nal::h264_sps(unit).map(|sps| sps.colour)
                        } else {
                            nal::hevc_sps(unit).map(|sps| sps.colour)
                        }
                    })
                    .unwrap();
                assert_eq!(colour.description, Some((1, 1, 1)));
                assert_eq!(colour.full_range, full_range);
                Decoder::default().decode(codec, full_range, &out[0].bytes)
            });
            for (bar, colour) in BARS.into_iter().enumerate() {
                let [with, without] = [&with, &without].map(|p| p.at(bar * 80 + 40, 180));
                assert_eq!(with, without, "codec {codec} {ten_bit} {full_range}");
                for (got, want) in with.into_iter().zip(expected(colour, off.csc_mode)) {
                    assert!(
                        (f64::from(got) - want).abs() <= 3.,
                        "{colour:?}: {got} {want}"
                    );
                }
            }
            // A display that gets its HDR back finds the request as it was.
            restore_hdr(&mut sdr, &asked);
            let plan = Plan::new(&sdr, &Config::default()).unwrap();
            assert_eq!(plan.matrix == plan::Matrix::Pq, ten_bit);
        }
    }
}

/// What a standard's definition makes of a colour, written out on its own here.
fn expected([red, green, blue]: [u8; 3], csc_mode: u8) -> [f64; 3] {
    let (kr, kb) = match csc_mode >> 1 {
        0 => (0.299, 0.114),
        2 => (0.2627, 0.0593),
        _ => (0.2126, 0.0722),
    };
    let [r, g, b] = [red, green, blue].map(|value| f64::from(value) / 255.);
    let y = kr * r + (1. - kr - kb) * g + kb * b;
    let (cb, cr) = ((b - y) / (2. - 2. * kb), (r - y) / (2. - 2. * kr));
    if csc_mode & 1 == 1 {
        [y * 255., 128. + cb * 255., 128. + cr * 255.]
    } else {
        [16. + y * 219., 128. + cb * 224., 128. + cr * 224.]
    }
}

#[test]
fn colour_bars_keep_their_matrix_and_range_through_the_decoder() {
    let _alone = alone();
    let image = upload(&bars(640, 368));
    for codec in [0, 1] {
        for csc_mode in 0..4 {
            let config = Negotiated {
                csc_mode,
                ..stream(codec, 640, 368)
            };
            let mut encoder = Encoder::new_gpu(&config, &image).unwrap();
            let out = encode(&mut encoder, &image, true);
            let full_range = csc_mode & 1 == 1;
            let picture = Decoder::default().decode(codec, full_range, &out[0].bytes);
            assert_eq!((picture.width, picture.height), (640, 368));
            for (bar, colour) in BARS.into_iter().enumerate() {
                let got = picture.at(bar * 80 + 40, 180);
                for (got, want) in got.into_iter().zip(expected(colour, csc_mode)) {
                    assert!(
                        (f64::from(got) - want).abs() <= 2.5,
                        "codec {codec} csc {csc_mode} {colour:?}: {got} is not {want:.1}"
                    );
                }
            }
            // The client reads the same from the stream's own header.
            let sps = nal::units(&out[0].bytes);
            let colour = if codec == 0 {
                sps.filter_map(nal::h264_sps).next().unwrap().colour
            } else {
                sps.filter_map(nal::hevc_sps).next().unwrap().colour
            };
            assert_eq!(
                colour.full_range, full_range,
                "codec {codec} csc {csc_mode}"
            );
            let matrix = if csc_mode >> 1 == 0 { 6 } else { 1 };
            assert_eq!(colour.description, Some((matrix, 1, matrix)));
        }
    }
}

#[test]
fn detailed_pictures_come_back_as_they_went_in() {
    let _alone = alone();
    for codec in [0, 1] {
        let config = Negotiated {
            bitrate_kbps: 80_000,
            ..stream(codec, 1280, 720)
        };
        let mut decoder = Decoder::default();
        let mut encoder = Encoder::new_gpu(&config, &upload(&bars(1280, 720))).unwrap();
        for turn in 0..6 {
            let source = busy(1280, 720, turn, 0);
            let out = encode(&mut encoder, &upload(&source), false);
            assert_eq!(out.len(), 1);
            let picture = decoder.decode(codec, false, &out[0].bytes);
            let wrong: f64 = source
                .bytes
                .as_chunks::<4>()
                .0
                .iter()
                .zip(&picture.luma)
                .map(|(from, &to)| {
                    (expected([from[2], from[1], from[0]], 2)[0] - f64::from(to)).powi(2)
                })
                .sum();
            let psnr = 10. * (255. * 255. / (wrong / f64::from(1280 * 720))).log10();
            assert!(psnr > 32., "codec {codec} picture {turn}: {psnr:.1} dB");
        }
    }
}

#[test]
fn one_picture_in_gives_that_picture_out_in_order() {
    let _alone = alone();
    // Both ways to control the rate: 720p60 and 1440p120.
    for (width, height, fps) in [(1280, 720, 60), (2560, 1440, 120)] {
        for codec in [0, 1] {
            let config = Negotiated {
                fps,
                ..stream(codec, width, height)
            };
            let mut decoder = Decoder::default();
            let first = upload(&numbered(width, height, 0));
            let mut encoder = Encoder::new_gpu(&config, &first).unwrap();
            for number in 1..12u8 {
                let image = upload(&numbered(width, height, number));
                let submitted = Instant::now();
                let out = encode(&mut encoder, &image, false);
                assert_eq!(out.len(), 1, "codec {codec} {width}x{height}");
                assert_eq!(decoder.decode(codec, false, &out[0].bytes).number(), number);
                assert_eq!(out[0].idr, number == 1);
                assert!(matches!(out[0].unit, Unit::Whole));
                assert_eq!(out[0].presentation, Some(image.captured));
                assert!(out[0].latency.unwrap() <= submitted.elapsed());
                assert_eq!(encoder.backlog(), 0);
                assert!(!encoder.pending());
            }
        }
    }
}

#[test]
fn other_shapes_are_scaled_where_the_host_expects_the_picture() {
    let _alone = alone();
    let target = (1280, 720);
    for source in [
        (1920, 1080),
        (1920, 1200),
        (640, 480),
        (2560, 1080),
        (720, 1280),
    ] {
        let image = upload(&image(source.0, source.1, |_, _| [255, 255, 255]));
        let mut encoder = Encoder::new_gpu(&stream(1, target.0, target.1), &image).unwrap();
        let out = encode(&mut encoder, &image, true);
        let picture = Decoder::default().decode(1, false, &out[0].bytes);
        let (left, top, width, height) = display_policy::letterbox(source, target);
        // A few pixels in and out of each edge: filters and the codec soften it.
        let edges = [
            (left, true),
            (left + width, true),
            (top, false),
            (top + height, false),
        ];
        for (edge, across) in edges {
            let limit = if across { target.0 } else { target.1 };
            for (at, inside) in [
                (edge.wrapping_sub(6), edge > limit / 2),
                (edge + 5, edge < limit / 2),
            ] {
                if at >= limit {
                    continue;
                }
                let (x, y) = if across {
                    (at, target.1 / 2)
                } else {
                    (target.0 / 2, at)
                };
                let luma = picture.at(x as usize, y as usize)[0];
                assert!(
                    if inside { luma > 220 } else { luma < 32 },
                    "{source:?}: {luma} at {x},{y}, expected inside: {inside}"
                );
            }
        }
    }
}

#[test]
fn the_couch_menu_is_drawn_over_the_picture_and_goes_again() {
    let _alone = alone();
    let image = upload(&image(1280, 720, |_, _| [128, 128, 128]));
    let mut encoder = Encoder::new_gpu(&stream(1, 1280, 720), &image).unwrap();
    let mut decoder = Decoder::default();
    let grey = expected([128; 3], 2)[0];
    let near = |got: u8, want: f64| (f64::from(got) - want).abs() < 6.;
    let rgba: Vec<u8> = (0..160 * 80).flat_map(|_| [200, 30, 60, 255]).collect();
    let panel = Overlay::new(1, [320, 160], [320, 160], 2, rgba.into());
    encoder.set_overlay(Some(panel));
    assert!(encoder.has_overlay());
    let out = encode(&mut encoder, &image, true);
    let picture = decoder.decode(1, false, &out[0].bytes);
    for (got, want) in picture
        .at(480, 240)
        .into_iter()
        .zip(expected([200, 30, 60], 2))
    {
        assert!(near(got, want), "{got} is not {want}");
    }
    for (x, y) in [(300, 240), (660, 240), (480, 140), (480, 340)] {
        assert!(near(picture.at(x, y)[0], grey), "{x},{y}");
    }
    encoder.set_overlay(None);
    for _ in 0..4 {
        let out = encode(&mut encoder, &image, false);
        decoder.decode(1, false, &out[0].bytes);
    }
    let out = encode(&mut encoder, &image, true);
    assert!(near(
        decoder.decode(1, false, &out[0].bytes).at(480, 240)[0],
        grey
    ));
    // One that does not fit the stream is an error, not a picture without it.
    let wrong = Overlay::new(2, [1264, 0], [32, 16], 1, vec![0; 32 * 16 * 4].into());
    encoder.set_overlay(Some(wrong));
    let failed = encoder
        .encode_gpu(&image, false, 0)
        .and_then(|_| encoder.finish());
    assert!(failed.err().unwrap().to_string().contains("couch menu"));
}

#[test]
fn formats_the_mac_has_no_encoder_for_are_refused_in_words() {
    let plan = |change: fn(&mut Negotiated)| {
        let mut config = stream(1, 1920, 1080);
        change(&mut config);
        Plan::new(&config, &Config::default())
    };
    assert!(plan(|_| {}).is_ok());
    for change in [
        (|c| (c.codec, c.yuv444) = (2, true)) as fn(&mut Negotiated),
        |c| c.codec = 3,
        |c| (c.codec, c.hdr) = (0, true),
        |c| (c.codec, c.sdr_10bit) = (0, true),
        |c| (c.codec, c.yuv444) = (0, true),
        |c| c.chroma_packing = 1,
    ] {
        let error = plan(change).unwrap_err();
        assert!(error.downcast_ref::<NotOnThisGpu>().is_some(), "{error}");
    }
    let large = plan(|c| (c.codec, c.width) = (0, 5120)).unwrap_err();
    assert_eq!(large.downcast_ref::<SizeTooLarge>().unwrap().width, 5120);
    let config = Config::parse("encoder = nvenc\n").unwrap();
    let error = Plan::new(&stream(0, 1280, 720), &config).unwrap_err();
    assert!(error.to_string().contains("VideoToolbox"));
}

#[test]
fn keeping_the_encoder_fast_costs_no_picture_and_no_level_beyond_5_2() {
    let _alone = alone();
    // At the 20 Mbps of `stream`. With less, pictures after a keyframe can be left out.
    for (width, height, fps, level) in [
        (2560, 1440, 120, 52),
        (3440, 1440, 60, 52),
        (1920, 1200, 120, 52),
        (1920, 1080, 60, 42),
        (1728, 1080, 144, 52),
        (1728, 1080, 60, 42),
        (1280, 720, 120, 42),
    ] {
        let image = pictures::upload(&pictures::bars(width, height));
        for codec in [0, 1] {
            let config = Negotiated {
                fps,
                ..stream(codec, width, height)
            };
            let mut encoder = Encoder::new_gpu(&config, &image).unwrap();
            let mut levels = Vec::new();
            for turn in 0..8 {
                let out = encode(&mut encoder, &image, turn % 4 == 0);
                assert_eq!(out.len(), 1, "{width}x{height}@{fps} {codec} {turn}");
                let sets = nal::units(&out[0].bytes).filter(|u| nal::h264_type(u) == Some(7));
                levels.extend(sets.map(|set| set[3]));
            }
            if codec == 0 {
                assert_eq!(levels, [level; 2], "{width}x{height}@{fps}");
            }
        }
    }
}

#[test]
fn only_streams_that_macos_would_slow_down_are_hurried() {
    let told = |codec, width, height, fps, fast| {
        let config = Negotiated {
            fps,
            ..stream(codec, width, height)
        };
        let plan = Plan::new(&config, &Config::default()).unwrap();
        plan.hurried_fps(fast)
    };
    let hurried = |codec, width, height, fps| told(codec, width, height, fps, true);
    // Twice the rate put it off by three seconds only.
    assert!(hurried(1, 2560, 1440, 120).is_some_and(|fps| fps >= 10_000.));
    assert!(hurried(0, 2560, 1440, 120).is_some_and(|fps| fps >= 10_000.));
    assert!(hurried(1, 1920, 1080, 120).is_some_and(|fps| fps >= 10_000.));
    assert!(hurried(0, 1728, 1080, 144).is_some_and(|fps| fps >= 10_000.));
    // Low-latency control takes no picture at such a rate.
    assert_eq!(hurried(1, 1728, 1080, 120), Some(240.));
    assert_eq!(hurried(1, 1728, 1080, 60), Some(120.));
    assert_eq!(hurried(0, 1728, 1080, 60), None);
    assert_eq!(hurried(0, 1728, 1080, 120), Some(240.));
    assert_eq!(hurried(0, 1280, 720, 120), None);
    assert_eq!(hurried(1, 1280, 720, 120), Some(240.));
    let capped = hurried(0, 1728, 1080, 126).unwrap();
    assert!((240. ..250.).contains(&capped), "{capped}");
    // Where macOS refuses the high rate.
    assert_eq!(told(1, 2560, 1440, 120, false), Some(240.));
    assert_eq!(told(1, 1728, 1080, 60, false), Some(120.));
}

#[test]
fn low_latency_control_is_kept_to_what_it_can_carry() {
    let control = |width, height, fps| {
        let config = Negotiated {
            fps,
            ..stream(1, width, height)
        };
        Plan::new(&config, &Config::default()).unwrap().control
    };
    assert_eq!(control(1920, 1080, 120), Control::Streaming);
    assert_eq!(control(2560, 1440, 60), Control::Bounded);
    assert_eq!(control(2560, 1440, 120), Control::Streaming);
    assert_eq!(control(3840, 2160, 60), Control::Bounded);
    assert_eq!(control(3840, 2160, 120), Control::Streaming);
}

/// What low-latency control was not measured with stays as it was: 4K in H.264 and AV1, 10 bits
/// and 4:4:4.
#[test]
fn only_plain_hevc_gets_low_latency_control_at_4k() {
    let plan = |codec, sdr_10bit, yuv444, hdr| {
        let config = Negotiated {
            sdr_10bit,
            yuv444,
            hdr,
            ..stream(codec, 3840, 2160)
        };
        Plan::new(&config, &Config::default()).unwrap()
    };
    assert!(plan(1, false, false, false).throughput());
    for (codec, ten_bit, yuv444, hdr) in [
        (0, false, false, false),
        (2, false, false, false),
        (1, true, false, false),
        (1, false, true, false),
        (1, true, false, true),
    ] {
        let plan = plan(codec, ten_bit, yuv444, hdr);
        assert_eq!(plan.control, Control::Streaming);
        assert!(!plan.throughput());
    }
}

/// Low-latency control took over 16 ms for a 4K picture where macOS refused the faster mode.
#[test]
fn without_the_faster_mode_4k_keeps_the_ordinary_control() {
    let plan = |width, height| Plan::new(&stream(1, width, height), &Config::default()).unwrap();
    let refused = |plan: &Plan| {
        anyhow::ensure!(!plan.throughput(), "no such setting");
        Ok(plan.control)
    };
    let (used, opened) = session_for(plan(3840, 2160), refused).unwrap();
    assert_eq!(
        (used.control, opened),
        (Control::Streaming, Control::Streaming)
    );
    let (used, opened) = session_for(plan(2560, 1440), refused).unwrap();
    assert_eq!((used.control, opened), (Control::Bounded, Control::Bounded));
    // Any other failure stays one, and is not tried a second time.
    let tries = std::cell::Cell::new(0);
    let fails = |_: &Plan| -> Result<()> {
        tries.set(tries.get() + 1);
        anyhow::bail!("no encoder")
    };
    assert!(session_for(plan(2560, 1440), fails).is_err());
    assert_eq!(tries.get(), 1);
}

#[test]
fn hevc_profiles_round_trip_colour_and_signal_the_requested_depth() {
    let _alone = alone();
    let image = upload(&bars(640, 368));
    for (ten_bit, yuv444, hdr) in [
        (true, false, false),
        (true, false, true),
        (false, true, false),
        (true, true, false),
        (true, true, true),
    ] {
        for full in [false, true] {
            let config = Negotiated {
                sdr_10bit: ten_bit && !hdr,
                yuv444,
                hdr,
                csc_mode: 2 + u8::from(full),
                ..stream(1, 640, 368)
            };
            let mut encoder = Encoder::new_gpu(&config, &image).unwrap();
            let out = encode(&mut encoder, &image, true);
            let bytes = &out[0].bytes;
            let sps = nal::units(bytes).find_map(nal::hevc_sps).unwrap();
            assert_eq!(sps.chroma_format_idc, if yuv444 { 3 } else { 1 });
            assert_eq!(
                (sps.bit_depth_luma, sps.bit_depth_chroma),
                (config.bit_depth(), config.bit_depth())
            );
            assert_eq!(sps.colour.full_range, full);
            assert_eq!(
                sps.colour.description,
                Some(if hdr { (9, 16, 9) } else { (1, 1, 1) })
            );
            use butterpollo_media_policy::hdr_static_sei::{
                HEVC_SEI_MASTERING_DISPLAY, hevc_has_prefix_sei,
            };
            assert_eq!(hevc_has_prefix_sei(bytes, HEVC_SEI_MASTERING_DISPLAY), hdr);
            let picture = Decoder::default().decode(1, full, bytes);
            for (bar, colour) in BARS.into_iter().enumerate() {
                let got = picture.at(bar * 80 + 40, 180);
                // The synthetic channels are code values, already PQ for HDR.
                let mode = if hdr {
                    4 + u8::from(full)
                } else {
                    config.csc_mode
                };
                for (got, want) in got.into_iter().zip(expected(colour, mode)) {
                    assert!(
                        (f64::from(got) - want).abs() <= 3.,
                        "{ten_bit} {yuv444} {hdr} {full} {colour:?}: {got} vs {want}"
                    );
                }
            }
        }
    }
}

#[test]
#[allow(clippy::print_stdout)]
fn av1_requires_hardware_and_a_streamable_keyframe() {
    let _alone = alone();
    let config = stream(2, 640, 480);
    assert_eq!(
        Plan::new(&config, &Config::default()).unwrap().control,
        Control::Streaming
    );
    let image = bars(640, 480);
    match Encoder::new(&config, "").and_then(|mut encoder| encoder.encode(&image, true, 0)) {
        Ok(out) => assert!(out.first().is_some_and(|p| p.idr && !p.bytes.is_empty())),
        Err(error) => println!("AV1 unavailable: {error:#}"),
    }
}

#[test]
#[allow(clippy::print_stdout)]
fn rates_are_measured_once_and_never_while_busy() {
    let _alone = alone();
    let temp = tempfile::tempdir().unwrap();
    for codec in [0, 1] {
        let config = stream(codec, 640, 480);
        let encoder = Encoder::new(&config, "").unwrap();
        assert_eq!(encoder.measured_throughput(temp.path(), &|| true), None);
        let began = Instant::now();
        let rate = encoder.measured_throughput(temp.path(), &|| false);
        println!(
            "codec {codec}: {rate:?} macroblocks/s in {:?}",
            began.elapsed()
        );
        if !cfg!(debug_assertions) {
            assert!((1..=1_440_000).contains(&rate.unwrap()));
        }
        assert_eq!(encoder.measured_throughput(temp.path(), &|| true), rate);
    }
}

#[test]
fn native_capture_requires_video_range_sdr_and_matching_chroma() {
    let config = Config::default();
    let mut negotiated = stream(1, 640, 368);
    let hd = native_capture(&negotiated, &config).unwrap();
    assert_eq!(hd.size, (640, 368));
    negotiated.csc_mode = 0;
    assert!(native_capture(&negotiated, &config).is_none());
    negotiated.csc_mode = 3;
    assert!(native_capture(&negotiated, &config).is_none());
    negotiated.csc_mode = 2;
    negotiated.yuv444 = true;
    assert!(native_capture(&negotiated, &config).is_none());
    negotiated.yuv444 = false;
    negotiated.sdr_10bit = true;
    assert!(native_capture(&negotiated, &config).is_none());
    negotiated.sdr_10bit = false;
    negotiated.hdr = true;
    negotiated.csc_mode = 4;
    assert!(native_capture(&negotiated, &config).is_none());
}

#[test]
fn native_video_surfaces_are_shared_read_only_and_read_back_as_bgra() {
    let _alone = alone();
    let config = stream(1, 640, 368);
    let plan = Plan::new(&config, &Config::default()).unwrap();
    let mut converter = convert::Converter::new(plan).unwrap();
    let buffer = converter
        .convert(&upload(&bars(640, 368)), None)
        .unwrap()
        .picture;
    let mut device = Device::none();
    device.yuv = plan.native_capture();
    let now = Instant::now();
    let captured = GpuImage::from_pixel_buffer(device.clone(), buffer.clone(), now, now).unwrap();
    let direct = converter.convert(&captured, None).unwrap();
    assert!(std::ptr::eq(&*direct.picture, &*buffer));
    let before = captured.readback().unwrap();
    for (i, rgb) in BARS.iter().enumerate() {
        let at = (i * 80 + 40) * 4;
        for (got, want) in before.bytes[at..at + 3].iter().rev().zip(rgb) {
            assert!(got.abs_diff(*want) <= 5, "bar {i}, {got} vs {want}");
        }
    }
    let menu = Overlay::new(1, [0, 0], [32, 16], 1, vec![255; 32 * 16 * 4].into());
    let drawn = converter.convert(&captured, Some(&menu)).unwrap();
    assert!(!std::ptr::eq(&*drawn.picture, &*buffer));
    assert_eq!(before.bytes, captured.readback().unwrap().bytes);
    let mut other = plan;
    other.width = 320;
    let mut scaled = convert::Converter::new(other).unwrap();
    let smaller = scaled.convert(&captured, None).unwrap();
    assert!(!std::ptr::eq(&*smaller.picture, &*buffer));
    // Hold one encoder input while the producer recycles other surfaces.
    drop(captured);
    drop(buffer);
    for n in 0..10 {
        let next = converter
            .convert(&upload(&numbered(640, 368, n)), None)
            .unwrap();
        assert!(!std::ptr::eq(&*next.picture, &*direct.picture));
    }
}

#[test]
fn native_capture_rejects_missing_colour_attachments() {
    use objc2_core_video::*;
    let _alone = alone();
    let plan = Plan::new(&stream(1, 640, 368), &Config::default()).unwrap();
    let mut converter = convert::Converter::new(plan).unwrap();
    let mut device = Device::none();
    device.yuv = plan.native_capture();
    let now = Instant::now();
    // SAFETY: The keys are constants. These private test buffers have not
    // been submitted or shared with a reader.
    unsafe {
        for key in [
            kCVImageBufferColorPrimariesKey,
            kCVImageBufferTransferFunctionKey,
            kCVImageBufferYCbCrMatrixKey,
        ] {
            let buffer = converter
                .convert(&upload(&bars(640, 368)), None)
                .unwrap()
                .picture;
            buffer.remove_attachment(key);
            assert!(GpuImage::from_pixel_buffer(device.clone(), buffer, now, now).is_err());
        }
    }
}

#[test]
fn two_viewers_copy_when_a_third_keeps_three_capture_surfaces() {
    let _alone = alone();
    let config = stream(1, 640, 368);
    let plan = Plan::new(&config, &Config::default()).unwrap();
    let mut device = Device::none();
    device.yuv = plan.native_capture();
    let mut source = convert::Converter::new(plan).unwrap();
    let mut fresh = |index| {
        let input = source
            .convert(&upload(&numbered(640, 368, index)), None)
            .unwrap();
        let now = Instant::now();
        GpuImage::from_pixel_buffer(device.clone(), input.picture, now, now).unwrap()
    };
    let mut stalled = convert::Converter::new(plan).unwrap();
    let mut held: Vec<_> = (0..3)
        .map(|i| stalled.convert(&fresh(i), None).unwrap())
        .collect();
    assert!(held.iter().all(|input| input.loan.is_some()));
    let initial = fresh(3);
    let mut first = Encoder::new_gpu(&config, &initial).unwrap();
    let mut second = Encoder::new_gpu(&config, &initial).unwrap();
    for index in 4..12 {
        let frame = fresh(index);
        let copy = stalled.convert(&frame, None).unwrap();
        assert!(copy.loan.is_none());
        assert!(!std::ptr::eq(&*copy.picture, frame.pixel_buffer().unwrap()));
        for encoder in [&mut first, &mut second] {
            assert_eq!(encode(encoder, &frame, index == 4).len(), 1);
        }
    }
    drop(held.pop());
    // Each answer returns its slot for the next viewer.
    for encoder in [&mut first, &mut second] {
        assert_eq!(encode(encoder, &fresh(12), false).len(), 1);
        assert!(stalled.convert(&fresh(13), None).unwrap().loan.is_some());
    }
    held[0].loan.as_ref().unwrap().finish(true);
    drop(held);
    assert!(stalled.convert(&fresh(14), None).unwrap().loan.is_none());
    assert!(Device::none().surfaces.lend().is_some());
}
