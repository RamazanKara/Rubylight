//! Bitrates and the cap on one picture.
use super::{pictures::*, *};

/// Encodes at the stream's own pace, as the rate control counts by time.
pub fn paced(
    encoder: &mut Encoder,
    images: &[GpuImage],
    fps: u32,
    count: u32,
    idr: impl Fn(u32) -> bool,
) -> Vec<Encoded> {
    let timer = crate::timing::Timer::new().unwrap();
    let (began, mut out) = (Instant::now(), Vec::new());
    for turn in 0..count {
        timer.until_precise(began + Duration::from_secs(1) * turn / fps);
        // The host offers a picture again that found the encoder full.
        loop {
            let before = encoder.last_submitted();
            let image = &images[turn as usize % images.len()];
            out.extend(encoder.encode_gpu(image, idr(turn), 0).unwrap());
            if encoder.last_submitted() != before {
                break;
            }
            let event = encoder.output_event().unwrap();
            let until = Instant::now() + Duration::from_millis(5);
            timer.until_or_signal(until, event).unwrap();
        }
    }
    out.extend(encoder.finish().unwrap());
    out
}

pub fn there_and_back(width: u32, height: u32) -> Vec<GpuImage> {
    let turns = [0, 1, 2, 3, 4, 5, 4, 3, 2, 1];
    turns
        .map(|turn| upload(&busy(width, height, turn, 0)))
        .into()
}

fn mbps(out: &[Encoded], fps: u32) -> f64 {
    let bytes: usize = out.iter().map(|picture| picture.bytes.len()).sum();
    bytes as f64 * 8. * f64::from(fps) / out.len() as f64 / 1e6
}

#[test]
fn a_new_bitrate_holds_at_once_and_without_a_keyframe() {
    let _alone = alone();
    let images = there_and_back(1280, 720);
    for codec in [0, 1] {
        let mut encoder = Encoder::new_gpu(&stream(codec, 1280, 720), &images[0]).unwrap();
        encoder.set_frame_cap(120_000, 0);
        // The encoder climbs to its bitrate over the first second, on a virtual Mac over two or
        // three. What it settles at counts.
        let fast = paced(&mut encoder, &images, 60, 240, |_| false);
        let climb: Vec<_> = (fast.chunks(30).map(|part| mbps(part, 60).round())).collect();
        encoder.encode_gpu(&images[0], false, 6_000).unwrap();
        let slow = paced(&mut encoder, &images, 60, 60, |_| false);
        assert!(slow.iter().all(|picture| !picture.idr));
        let (fast, slow) = (mbps(&fast[180..], 60), mbps(&slow[10..], 60));
        assert!(
            (15. ..24.).contains(&fast),
            "codec {codec}: {fast:.1} of 20 Mbps, each half second {climb:?}"
        );
        assert!(
            (4. ..7.5).contains(&slow),
            "codec {codec}: {slow:.1} of 6 Mbps"
        );
    }
}

#[test]
fn keyframes_and_scene_cuts_keep_to_the_cap() {
    let _alone = alone();
    let (width, height) = (1920, 1080);
    let images = there_and_back(width, height);
    let cut: Vec<_> = (0..4)
        .map(|turn| upload(&busy(width, height, turn, 7)))
        .collect();
    let share = 20_000_000 / 8 / 60;
    for codec in [0, 1] {
        for shares in [2, 4, 8] {
            let cap = share * shares;
            let mut encoder = Encoder::new_gpu(&stream(codec, width, height), &images[0]).unwrap();
            assert_eq!(encoder.set_frame_cap(cap, 0), Some(cap));
            let mut out = paced(&mut encoder, &images, 60, 30, |turn| turn == 20);
            out.extend(paced(&mut encoder, &cut, 60, 20, |_| false));
            for (turn, picture) in out.iter().enumerate() {
                let most = if picture.idr { cap * 5 / 4 } else { cap * 2 };
                assert!(
                    picture.bytes.len() as u64 <= most,
                    "codec {codec} picture {turn}: {} over {most}, keyframe {}",
                    picture.bytes.len(),
                    picture.idr
                );
                assert_eq!(picture.frame_cap_target, Some(cap));
            }
            assert!(out[0].idr && out[20].idr);
        }
    }
}

/// Few bits for each pixel. A coarse keyframe once led to one large picture, that to another
/// keyframe, and so on: half the bitrate went into pictures nobody saw.
#[test]
fn a_low_bitrate_does_not_make_picture_after_picture_again() {
    let _alone = alone();
    let images = there_and_back(2560, 1440);
    let share = 20_000_000 / 8 / 60;
    for codec in [0, 1] {
        let mut encoder = Encoder::new_gpu(&stream(codec, 2560, 1440), &images[0]).unwrap();
        encoder.set_frame_cap(share * 4, 0);
        let out = paced(&mut encoder, &images, 60, 120, |turn| turn == 60);
        let keyframes = out.iter().filter(|picture| picture.idr).count();
        assert!(keyframes <= 4, "codec {codec}: {keyframes} keyframes");
        // The first, the one asked for, and one scene cut at most a half second.
        let again = encoder.reencoded_cuts();
        assert!(again <= 5, "codec {codec}: {again} pictures made again");
    }
}

#[test]
fn low_rate_keeps_the_pictures_after_a_keyframe() {
    let _alone = alone();
    for (width, height, fps) in [(1728, 1080, 144), (1280, 720, 120), (1920, 1080, 120)] {
        let images = there_and_back(width, height);
        for codec in [0, 1] {
            let config = Negotiated {
                fps,
                bitrate_kbps: 10_000,
                ..stream(codec, width, height)
            };
            let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
            encoder.set_frame_cap(5_000_000 / fps as u64, 0);
            let out = paced(&mut encoder, &images, fps, 48, |i| i % 16 == 0);
            assert_eq!(out.len(), 48, "{width}x{height}@{fps} codec {codec}");
        }
    }
}

/// Another tab after a rest, in 10 bits and so under the ordinary control, which has no limit for one
/// picture. Without a cap from the host nothing is held back.
#[test]
fn another_page_after_a_rest_takes_less_of_the_ordinary_control() {
    let _alone = alone();
    let (width, height) = (2560, 1664);
    // Scaled up, as fine as photos and text at 200%.
    let page = |scene| upload(&busy(width / 2, height / 2, 0, scene));
    let (old, new) = (page(0), page(7));
    let config = Negotiated {
        bitrate_kbps: 41_000,
        sdr_10bit: true,
        ..stream(1, width, height)
    };
    let after_rest = |cap: Option<u64>| {
        let mut encoder = Encoder::new_gpu(&config, &old).unwrap();
        if let Some(cap) = cap {
            assert_eq!(encoder.set_frame_cap(cap, 0), Some(cap));
        }
        let first = std::slice::from_ref(&old);
        paced(&mut encoder, first, 60, 1, |_| false);
        encoder.set_repeat(true);
        paced(&mut encoder, first, 60, 60, |_| false);
        encoder.set_repeat(false);
        let out = encode(&mut encoder, &new, false);
        assert_eq!(out[0].frame_cap_target, cap);
        assert!(!out[0].bytes.is_empty());
        out[0].bytes.len()
    };
    let (free, held) = (after_rest(None), after_rest(Some(390_000)));
    println!("{held} bytes, {free} without a cap");
    if crate::host_diag::virtual_machine() {
        // The virtual encoder can still overshoot after one second at rest.
        // A change in the encoder plan must never relax the hardware test.
        println!("Skipping the 10% saving check on a virtual Mac. Allowing at most 10% growth.");
        assert!(held * 10 <= free * 11, "{held} bytes, {free} without a cap");
    } else {
        assert!(held * 10 < free * 9, "{held} bytes, {free} without a cap");
    }
}
