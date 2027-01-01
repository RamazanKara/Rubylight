//! Events, keyframes on request, and sessions that end.
use super::{decode::Decoder, pictures::*, *};
use crate::capture::GpuImage;
use std::sync::atomic::{AtomicBool, Ordering};

fn key_units(codec: u8) -> &'static [u8] {
    // Parameter sets before an instantaneous refresh, which a client can start from.
    if codec == 0 {
        &[7, 8, 5]
    } else {
        &[32, 33, 34]
    }
}

#[test]
fn a_keyframe_comes_with_the_very_next_picture_and_only_then() {
    let _alone = alone();
    for (width, height, fps) in [(1280, 720, 60), (2560, 1440, 120)] {
        for codec in [0, 1] {
            let config = Negotiated {
                fps,
                ..stream(codec, width, height)
            };
            let images = [0, 1].map(|turn| upload(&numbered(width, height, turn)));
            let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
            for turn in 0..14 {
                // The first is a keyframe without being asked for.
                let asked = matches!(turn, 5 | 6 | 11);
                let out = encode(&mut encoder, &images[turn % 2], asked);
                assert_eq!(
                    out[0].idr,
                    asked || turn == 0,
                    "codec {codec} picture {turn}"
                );
                let units = units(codec, &out[0].bytes);
                let refreshes = units.iter().any(|unit| {
                    if codec == 0 {
                        *unit == 5
                    } else {
                        matches!(unit, 19 | 20)
                    }
                });
                assert_eq!(refreshes, out[0].idr, "{units:?}");
                for unit in key_units(codec) {
                    assert_eq!(units.contains(unit), out[0].idr, "{units:?}");
                }
            }
        }
    }
}

#[test]
fn the_event_tells_of_output_and_rests_once_it_is_taken() {
    let _alone = alone();
    let image = upload(&bars(640, 368));
    let mut encoder = Encoder::new_gpu(&stream(1, 640, 368), &image).unwrap();
    let timer = crate::timing::Timer::new().unwrap();
    for _ in 0..3 {
        let mut out = encoder.encode_gpu(&image, false, 0).unwrap();
        while out.is_empty() {
            assert!(encoder.pending());
            let event = encoder.output_event().unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            assert!(timer.until_or_signal(until, event).unwrap(), "no output");
            out = encoder.poll().unwrap();
        }
        assert!(!encoder.pending() && encoder.backlog() == 0);
        let event = encoder.output_event().unwrap();
        let until = Instant::now() + Duration::from_millis(20);
        assert!(!timer.until_or_signal(until, event).unwrap());
    }
}

#[test]
fn a_session_that_macos_ends_is_an_error_and_a_new_encoder_goes_on() {
    let _alone = alone();
    for (width, height, fps) in [(1280, 720, 60), (2560, 1440, 120)] {
        let config = Negotiated {
            fps,
            ..stream(1, width, height)
        };
        let image = upload(&bars(width, height));
        let plan = Plan::new(&config, &Config::default()).unwrap();
        let session = session::Session::open(&plan, true).unwrap();
        let handle = session.handle();
        let mut encoder = start(plan, session, &image.gpu, false).unwrap();
        assert_eq!(encode(&mut encoder, &image, false).len(), 1);
        // SAFETY: Ends the session as macOS does; later calls answer that it is invalid.
        unsafe { handle.invalidate() };
        encoder.encode_gpu(&image, false, 0).unwrap();
        let timer = crate::timing::Timer::new().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let event = encoder.output_event().unwrap();
        assert!(
            timer.until_or_signal(until, event).unwrap(),
            "nothing told of it"
        );
        let error = encoder.poll().err().expect("a lost session gave no error");
        assert!(
            format!("{error:#}").contains("macOS ended the video encoder"),
            "{error:#}"
        );
        assert_eq!(encoder.backlog(), 0);
        assert!(
            encoder.worker.ends(),
            "queued pictures go to a session that is gone"
        );
        // It stays refused, and is not taken for a lost graphics device.
        assert!(encoder.encode_gpu(&image, false, 0).is_err());
        assert!(encoder.device_removed().is_none());
        drop(encoder);
        let mut encoder = Encoder::new_gpu(&config, &image).unwrap();
        assert!(encode(&mut encoder, &image, false)[0].idr);
    }
}

#[test]
fn a_captured_picture_is_given_back_once_it_is_encoded() {
    let _alone = alone();
    let mut converter =
        convert::Converter::new(Plan::new(&stream(1, 1280, 720), &Config::default()).unwrap())
            .unwrap();
    let buffer = converter.upload(&upload(&bars(1280, 720))).unwrap();
    let before = buffer.retain_count();
    let now = Instant::now();
    let image = GpuImage::from_pixel_buffer(Device::none(), buffer.clone(), now, now).unwrap();
    let mut encoder = Encoder::new_gpu(&stream(1, 1280, 720), &image).unwrap();
    let out = encode(&mut encoder, &image, true);
    let picture = decode::Decoder::default().decode(1, false, &out[0].bytes);
    assert!(picture.at(40, 360)[0] > 230 && picture.at(1000, 360)[0] < 80);
    drop(image);
    assert_eq!(
        buffer.retain_count(),
        before,
        "the encoder kept the capture's picture"
    );
}

/// The stream makes a new encoder for a picture this one does not accept. Refusing what it can
/// encode would do that for every picture.
#[test]
fn an_hdr_stream_keeps_its_encoder_for_captured_hdr_pictures() {
    let _alone = alone();
    let sdr = stream(1, 1280, 720);
    let hdr = Negotiated {
        hdr: true,
        ..sdr.clone()
    };
    let mut converter =
        convert::Converter::new(Plan::new(&sdr, &Config::default()).unwrap()).unwrap();
    let plain = upload(&bars(1280, 720));
    let buffer = converter.upload(&plain).unwrap();
    let now = Instant::now();
    let mut captured = GpuImage::from_pixel_buffer(Device::none(), buffer, now, now).unwrap();
    captured.pixel = Pixel::Rgba10Pq;

    let mut encoder = Encoder::new_gpu(&hdr, &captured).unwrap();
    assert!(encoder.accepts_gpu_device(&captured));
    assert_eq!(encode(&mut encoder, &captured, true).len(), 1);
    // A display that leaves HDR sends plain pictures until the stream follows it.
    assert!(encoder.accepts_gpu_device(&plain));

    let encoder = Encoder::new_gpu(&sdr, &plain).unwrap();
    assert!(encoder.accepts_gpu_device(&plain));
    assert!(!encoder.accepts_gpu_device(&captured));
}

#[test]
fn closing_with_a_picture_under_way_is_quick() {
    let _alone = alone();
    let image = upload(&bars(2560, 1440));
    for fps in [60, 120] {
        let config = Negotiated {
            fps,
            ..stream(1, 2560, 1440)
        };
        let mut encoder = Encoder::new_gpu(&config, &image).unwrap();
        encoder.encode_gpu(&image, false, 0).unwrap();
        let closing = Instant::now();
        drop(encoder);
        assert!(
            closing.elapsed() < Duration::from_millis(500),
            "{:?}",
            closing.elapsed()
        );
    }
}

#[test]
fn a_slow_moment_refuses_pictures_without_losing_count() {
    let _alone = alone();
    let image = upload(&bars(1280, 720));
    let mut encoder = Encoder::new_gpu(&stream(1, 1280, 720), &image).unwrap();
    let mut out = Vec::new();
    let mut accepted = 0;
    for _ in 0..40 {
        let before = encoder.last_submitted();
        out.extend(encoder.encode_gpu(&image, false, 0).unwrap());
        accepted += usize::from(encoder.last_submitted() != before);
        assert!(encoder.backlog() <= encoder.backlog_limit() + 1);
    }
    out.extend(encoder.finish().unwrap());
    assert!(accepted < 40);
    assert_eq!(out.len(), accepted);
}

#[test]
fn overlapping_pictures_keep_their_order_and_a_keyframe_goes_alone() {
    let _alone = alone();
    let images: Vec<_> = (0..16).map(|n| upload(&numbered(2560, 1440, n))).collect();
    let low_latency = Encoder::new_gpu(&stream(1, 2560, 1440), &images[0]).unwrap();
    assert_eq!(low_latency.recovery_backlog_limit(), 1);
    for codec in [0, 1] {
        let config = Negotiated {
            fps: 120,
            ..stream(codec, 2560, 1440)
        };
        let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
        assert_eq!(encoder.recovery_backlog_limit(), 2);
        let mut out = Vec::new();
        let mut most = 0;
        for (number, image) in images.iter().enumerate() {
            let until = Instant::now() + Duration::from_secs(5);
            while encoder.backlog() >= encoder.recovery_backlog_limit() {
                assert!(Instant::now() < until, "codec {codec} picture {number}");
                std::thread::sleep(Duration::from_micros(100));
            }
            // The first is a keyframe without being asked for.
            if matches!(number, 1 | 9) {
                assert_eq!(encoder.backlog(), 0);
            }
            out.extend(encoder.encode_gpu(image, number == 8, 0).unwrap());
            most = most.max(encoder.backlog());
        }
        out.extend(encoder.finish().unwrap());
        assert_eq!(most, 2, "codec {codec}");
        assert_eq!(out.len(), images.len());
        let mut decoder = Decoder::default();
        for (number, made) in out.iter().enumerate() {
            let shown = decoder.decode(codec, false, &made.bytes).number();
            assert_eq!(usize::from(shown), number, "codec {codec}");
            assert_eq!(made.idr, matches!(number, 0 | 8), "codec {codec} {number}");
        }
    }
}

#[test]
fn hevc_rollover_prefers_repeats_and_restarts_the_sequence() {
    use butterpollo_media_policy::ltr::hevc_rollover_frames;
    let _alone = alone();
    for (width, height, fps) in [(640, 368, 60), (2560, 1440, 120)] {
        let image = upload(&bars(width, height));
        let config = Negotiated {
            fps,
            ..stream(1, width, height)
        };
        let mut encoder = Encoder::new_gpu(&config, &image).unwrap();
        assert!(encode(&mut encoder, &image, false)[0].idr);
        for repeat in [true, false] {
            encoder
                .worker
                .set_next_poc(hevc_rollover_frames(repeat) - 1);
            encoder.set_repeat(false);
            assert!(!encode(&mut encoder, &image, false)[0].idr);
            encoder.set_repeat(repeat);
            let fresh = encode(&mut encoder, &image, false);
            assert!(fresh[0].idr);
            assert!(
                units(1, &fresh[0].bytes)
                    .iter()
                    .any(|unit| matches!(unit, 19 | 20))
            );
            let mut decoder = Decoder::default();
            decoder.decode(1, false, &fresh[0].bytes);
            let next = encode(&mut encoder, &image, false);
            assert!(!next[0].idr);
            decoder.decode(1, false, &next[0].bytes);
        }
    }
}

/// The next session that is told the high rate is a [`refusing`] one.
static REFUSES: AtomicBool = AtomicBool::new(false);

/// `plan`, or if it is `told` the high rate and a test asks for it, one that macOS refuses.
pub fn refusing(plan: Plan, told: bool) -> Plan {
    if told && REFUSES.swap(false, Ordering::Relaxed) {
        refused(plan)
    } else {
        plan
    }
}

/// Low-latency control gives the first picture at such a rate and leaves the later ones out.
fn refused(plan: Plan) -> Plan {
    Plan {
        control: Control::Bounded,
        rate_millihz: 10_000_000,
        ..plan
    }
}

/// An encoder whose first session refuses the high rate. None on a Mac without the faster mode that
/// low-latency control needs for it, such as GitHub's.
fn refusing_encoder(config: &Negotiated, image: &GpuImage) -> Option<Encoder> {
    let plan = Plan::new(config, &Config::default()).unwrap();
    if let Err(error) = session::Session::open(&refused(plan), false) {
        println!("left out: {error:#}");
        return None;
    }
    REFUSES.store(true, Ordering::Relaxed);
    Some(Encoder::new_gpu(config, image).unwrap())
}

#[test]
fn a_mac_that_gives_no_picture_at_the_high_rate_goes_on_at_the_former_one() {
    let _alone = alone();
    let config = Negotiated {
        fps: 120,
        bitrate_kbps: 50_000,
        ..stream(1, 2560, 1440)
    };
    let images = size::there_and_back(2560, 1440);
    let Some(mut encoder) = refusing_encoder(&config, &images[0]) else {
        return;
    };
    let out = size::paced(&mut encoder, &images, 120, 90, |_| false);
    let remembered = !plan::TAKES_FAST.swap(true, Ordering::Relaxed);
    assert_eq!(out.len(), 90, "no picture is lost");
    let keyframes: Vec<usize> = (0..90).filter(|&at| out[at].idr).collect();
    assert_eq!(
        keyframes,
        [0, 1],
        "the second session starts with the second picture"
    );
    assert!(remembered, "the next encoder is told the high rate again");
    let mut decoder = Decoder::default();
    for made in &out {
        decoder.decode(1, false, &made.bytes);
    }
}

#[test]
fn hevc_repairs_a_gap_from_a_picture_the_decoder_received() {
    use butterpollo_media_policy::ltr::AckedRefs;

    let _alone = alone();
    let config = Negotiated {
        bitrate_kbps: 40_000,
        ..stream(1, 1280, 720)
    };
    let plan = Plan::new(&config, &Config::default()).unwrap();
    // Some Macs lack the faster mode or the optional reference support.
    if session::Session::open(&refused(plan), false).is_err() {
        return;
    }
    let images = size::there_and_back(1280, 720);
    let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
    if !encoder.supports_invalidation() {
        return;
    }
    let mut acks = AckedRefs::default();
    let mut complete = Decoder::default();
    let mut impaired = Decoder::default();
    encoder.set_next_frame(101);
    let mut last_mark = None;
    for n in 101..=180 {
        encoder.acknowledge_references(&acks.for_repair(Instant::now()));
        let idr = match n {
            105 | 161 => {
                acks.on_loss(Instant::now());
                let repair = encoder.invalidate_ref_frames(n - 3, n - 1);
                assert_eq!(repair, n == 161);
                !repair
            }
            _ => false,
        };
        let out = encode(
            &mut encoder,
            &images[(n as usize - 101) % images.len()],
            idr,
        );
        let frame = &out[0];
        let expected = complete.decode(1, false, &frame.bytes);
        if matches!(n, 102..=104 | 158..=160) {
            continue;
        }
        let actual = impaired.decode(1, false, &frame.bytes);
        if acks.extra_flags(frame.ltr_marked, Instant::now()) != 0 {
            if let Some(last) = last_mark {
                assert!(n >= last + 10);
            }
            last_mark = Some(n);
            acks.on_ack(n as u32);
        }
        if n == 105 {
            assert!(frame.idr);
        }
        if n == 161 {
            assert!(frame.after_invalidation);
            assert!(!frame.idr);
        }
        assert!(
            actual.luma == expected.luma && actual.chroma == expected.chroma,
            "wire picture {n}"
        );
    }
}

#[test]
fn an_opening_qp_error_retries_at_the_same_rate_unless_the_session_ended() {
    let _alone = alone();
    let config = Negotiated {
        sdr_10bit: true,
        bitrate_kbps: 64_200,
        ..stream(1, 3200, 2080)
    };
    let plan = Plan::new(&config, &Config::default()).unwrap();
    if session::Session::open(&refused(plan), false).is_err() {
        return;
    }
    for gone in [false, true] {
        let mut session = session::Session::open(&plan, true).unwrap();
        session.untried -= 1;
        let mut calls = 0;
        let result = session.opening_picture(&plan, Some(611_022), 20_949, |session, _| {
            assert_eq!(session.untried, 1);
            calls += 1;
            if calls == 1 {
                failure::check(if gone { -12903 } else { -12902 }, "opening picture")?;
            }
            Ok(None)
        });
        if gone {
            assert!(result.err().unwrap().is::<failure::Gone>());
            assert_eq!(calls, 1);
        } else {
            assert!(result.is_ok());
            assert_eq!(calls, 2);
        }
    }
}
