//! Measurements for a release build, printed. Run one with
//! `cargo test --release -p rubylight-mac-graphics --lib -- --ignored --nocapture measure_`.
#![allow(clippy::print_stdout)]
use super::{size::there_and_back, *};

struct Run {
    codec: u8,
    size: (u32, u32),
    fps: u32,
    kbps: u32,
}

/// Captured pictures as the stream has them: already in memory that the GPU reads.
fn surfaces(width: u32, height: u32) -> Vec<GpuImage> {
    let plan = Plan::new(&stream(1, width, height), &Config::default()).unwrap();
    let mut converter = convert::Converter::new(plan).unwrap();
    there_and_back(width, height)
        .iter()
        .map(|image| {
            let now = Instant::now();
            let buffer = converter.upload(image).unwrap();
            GpuImage::from_pixel_buffer(Device::none(), buffer, now, now).unwrap()
        })
        .collect()
}

fn measure(run: &Run, images: &[GpuImage], seconds: u32) {
    let &Run {
        codec,
        size: (width, height),
        fps,
        kbps,
    } = run;
    let config = Negotiated {
        fps,
        bitrate_kbps: kbps,
        ..stream(codec, width, height)
    };
    let share = u64::from(kbps) * 125 / u64::from(fps);
    let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
    encoder.set_frame_cap(share * 4, 0);
    let count = fps * seconds;
    let timer = crate::timing::Timer::new().unwrap();
    let began = Instant::now();
    let (mut out, mut due_at, mut skipped, mut key_sent) = (Vec::new(), Vec::new(), 0, false);
    for turn in 0..count {
        let due = began + Duration::from_secs(1) * turn / fps;
        let newer = due + Duration::from_secs(1) / fps;
        // The host claims a picture when there is room for it, and by then takes the newest.
        while Instant::now() < due
            || encoder.backlog() >= encoder.backlog_limit() && Instant::now() < newer
        {
            out.extend(encoder.poll().unwrap());
            let until = if Instant::now() < due { due } else { newer };
            let event = encoder.output_event().unwrap();
            if encoder.backlog() >= encoder.backlog_limit() || Instant::now() < due {
                timer.until_or_signal(until, event).unwrap();
            }
        }
        if encoder.backlog() >= encoder.backlog_limit() {
            skipped += 1;
            continue;
        }
        let image = &images[turn as usize % images.len()];
        let key = !key_sent && turn >= count * 3 / 4;
        key_sent |= key;
        let before = encoder.last_submitted();
        out.extend(encoder.encode_gpu(image, key, 0).unwrap());
        assert_ne!(encoder.last_submitted(), before);
        due_at.push(due);
    }
    out.extend(encoder.finish().unwrap());
    // A picture the encoder left out has no output, and nothing tells which one it was.
    let left_out = due_at.len() - out.len();
    for index in 0..seconds {
        let group = out.iter().filter(|picture| {
            let at = picture
                .ready_at
                .unwrap()
                .saturating_duration_since(began)
                .as_secs();
            at.min(u64::from(seconds - 1)) == u64::from(index)
        });
        println!(
            "second {}: {:.2} Mbps",
            index + 1,
            group.map(|p| p.bytes.len()).sum::<usize>() as f64 / 125000.
        );
    }
    let since_due: Vec<_> = (left_out == 0)
        .then(|| out.iter().zip(&due_at))
        .into_iter()
        .flatten()
        .map(|(picture, &due)| (picture.ready_at.unwrap() - due).as_secs_f64() * 1e3)
        .collect();
    let millis = |picture: &Encoded| picture.latency.unwrap().as_secs_f64() * 1e3;
    // The first pictures wait for the media engine to wake.
    let sorted = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times
    };
    let times = sorted(out[10..].iter().map(millis).collect());
    let waited = sorted(since_due.into_iter().skip(10).collect());
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    let steady = &out[fps as usize / 2..];
    let bytes: usize = steady.iter().map(|picture| picture.bytes.len()).sum();
    let shares = |bytes: usize| bytes as f64 / share as f64;
    // The first keyframe comes before anything is known of the content.
    let largest = |idr: bool| {
        let sizes = out[1..].iter().filter(|picture| picture.idr == idr);
        shares(sizes.map(|picture| picture.bytes.len()).max().unwrap_or(0))
    };
    println!(
        "{} {width}x{height}@{fps} {:>3} Mbps {:?}: first {:.1} ms, median {:.2}, p99 {:.2}, worst {:.2} ms, since due {:.2} | {:.1} Mbps, keyframe first {:.1}x, later {:.1}x, largest other {:.1}x, again {} | {} of {count} out, {skipped} skipped, {left_out} left out",
        ["H.264", "HEVC "][codec as usize],
        kbps / 1000,
        encoder.plan.control,
        millis(&out[0]),
        at(0.5),
        at(0.99),
        at(1.),
        waited.get(waited.len() / 2).copied().unwrap_or(f64::NAN),
        bytes as f64 * 8. * f64::from(fps) / steady.len() as f64 / 1e6,
        shares(out[0].bytes.len()),
        largest(true),
        largest(false),
        encoder.reencoded_cuts(),
        out.len(),
    );
}

fn matrix(size: (u32, u32)) {
    let _alone = alone();
    let images = surfaces(size.0, size.1);
    for fps in [60, 120] {
        for kbps in [20_000, 50_000, 150_000] {
            for codec in [0, 1] {
                measure(
                    &Run {
                        codec,
                        size,
                        fps,
                        kbps,
                    },
                    &images,
                    // Long enough to see macOS slow the media engine down.
                    5,
                );
            }
        }
    }
}

/// Few bits for each pixel: here a limit on single pictures is hardest to keep.
#[test]
#[ignore = "a measurement: run it in a release build on an idle Mac"]
fn measure_low_bitrate() {
    let _alone = alone();
    for (size, fps) in [((1920, 1080), 120), ((2560, 1440), 60)] {
        let images = surfaces(size.0, size.1);
        for codec in [0, 1] {
            measure(
                &Run {
                    codec,
                    size,
                    fps,
                    kbps: 20_000,
                },
                &images,
                2,
            );
        }
    }
}

#[test]
#[ignore = "a measurement: run it in a release build on an idle Mac"]
fn measure_1080p() {
    matrix((1920, 1080));
}

#[test]
#[ignore = "a measurement: run it in a release build on an idle Mac"]
fn measure_1440p() {
    matrix((2560, 1440));
}

#[test]
#[ignore = "a measurement: run it in a release build on an idle Mac"]
fn measure_2160p() {
    matrix((3840, 2160));
}

/// A still screen, on which the host sends two pictures a second, and then motion again.
#[test]
#[ignore = "a measurement: run it in a release build on an idle Mac"]
fn measure_after_stillness() {
    let _alone = alone();
    let images = surfaces(3456, 2170);
    let config = Negotiated {
        fps: 120,
        bitrate_kbps: 80_000,
        ..stream(1, 3456, 2170)
    };
    let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
    let still: Vec<_> = (0..44).map(|_| images[0].clone()).collect();
    size::paced(&mut encoder, &images, 120, 120, |_| false);
    size::paced(&mut encoder, &still, 2, 44, |_| false);
    for second in 1..=4 {
        let began = Instant::now();
        let out = size::paced(&mut encoder, &images, 120, 120, |_| false);
        let mut took: Vec<_> = out.iter().filter_map(|picture| picture.latency).collect();
        took.sort();
        assert_eq!(out.len(), 120);
        assert!(
            out.iter().map(|p| p.bytes.len()).sum::<usize>() <= 12_500_000,
            "over 100 Mbps in second {second}"
        );
        println!(
            "second {second}: {:.2} Mbps, {} pictures in {:.2} s, half within {:.1} ms",
            out.iter().map(|p| p.bytes.len()).sum::<usize>() as f64 / 125000.,
            out.len(),
            began.elapsed().as_secs_f64(),
            took[took.len() / 2].as_secs_f64() * 1000.
        );
    }
}

#[test]
#[ignore = "release measurement on an idle Mac"]
fn measure_motion() {
    let _alone = alone();
    for (size, fps) in [
        ((1920, 1080), 120),
        ((2560, 1440), 120),
        ((3456, 2170), 120),
        ((3840, 2160), 60),
    ] {
        let images = surfaces(size.0, size.1);
        for kbps in [10_000, 20_000, 80_000] {
            if kbps == 20_000 && size.0 != 1920 {
                continue;
            }
            for codec in [1, 0] {
                measure(
                    &Run {
                        codec,
                        size,
                        fps,
                        kbps,
                    },
                    &images,
                    3,
                );
            }
        }
    }
}

/// A page of covers that moves by a row, rests, and moves on, as when choosing a film.
#[test]
#[ignore = "a measurement"]
fn measure_scrolling() {
    let _alone = alone();
    for (width, height, fps) in [(3840, 2160, 60), (2560, 1440, 60), (1920, 1080, 60)] {
        scrolling(width, height, fps);
    }
}

fn scrolling(width: u32, height: u32, fps: u32) {
    let hash = |a: i64, b: i64, c: i64| {
        let mut h = (a.wrapping_mul(0x9E37_79B1)
            ^ b.wrapping_mul(0x85EB_CA77)
            ^ c.wrapping_mul(0xC2B2_AE3D)) as u64;
        h = (h ^ (h >> 15)).wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((h >> 40) & 255) as f32
    };
    let noise = |x: f32, y: f32, c: i64| {
        let (i, j) = (x.floor(), y.floor());
        let (u, v) = (x - i, y - j);
        let (i, j) = (i as i64, j as i64);
        let top = hash(i, j, c) * (1. - u) + hash(i + 1, j, c) * u;
        let low = hash(i, j + 1, c) * (1. - u) + hash(i + 1, j + 1, c) * u;
        top * (1. - v) + low * v
    };
    let page = |offset: u32| {
        pictures::image(width, height, |x, y| {
            let (x, y) = (x * 3840 / width, y * 2160 / height + offset);
            let (column, row) = (x / 1208, y / 814);
            let (cx, cy) = (x % 1208, y % 814);
            if cx < 1140 && cy < 642 {
                let card = i64::from(column + row * 3);
                let (fx, fy) = (cx as f32, cy as f32);
                let v = noise(fx / 160., fy / 160., card) * 0.5
                    + noise(fx / 31., fy / 31., card + 50) * 0.3
                    + noise(fx / 5., fy / 5., card + 90) * 0.2;
                [
                    v as u8,
                    (v * 0.8) as u8 + (card * 13 % 50) as u8,
                    (255. - v) as u8,
                ]
            } else if cx < 900 && cy > 670 && cy < 730 && (x / 9 + cy / 11).is_multiple_of(3) {
                [220; 3]
            } else {
                [15; 3]
            }
        })
    };
    let plan = Plan::new(&stream(1, width, height), &Config::default()).unwrap();
    let mut converter = convert::Converter::new(plan).unwrap();
    let mut images = Vec::new();
    for step in 0..4u32 {
        for turn in 1..=15u32 {
            let left = 1. - turn as f32 / 15.;
            let part = 1. - left * left;
            let now = Instant::now();
            let buffer = converter
                .upload(&pictures::upload(&page(step * 814 + (part * 814.) as u32)))
                .unwrap();
            images.push(GpuImage::from_pixel_buffer(Device::none(), buffer, now, now).unwrap());
        }
    }
    let config = Negotiated {
        fps,
        bitrate_kbps: 30_988,
        ..stream(1, width, height)
    };
    let mut encoder = Encoder::new_gpu(&config, &images[0]).unwrap();
    // Twice what 93 Mbps carry in the time of a picture, less the repairs, as the host works out.
    encoder.set_frame_cap(290_000, 0);
    let mut out = Vec::new();
    let mut late = 0;
    let mut wire = 0f64;
    let mut waits = Vec::new();
    let began = Instant::now();
    let mut due = began;
    let mut show = |encoder: &mut Encoder, image: &GpuImage, wait: f64| {
        let start = due;
        while Instant::now() < start {
            std::thread::sleep(Duration::from_micros(300));
        }
        due += Duration::from_secs_f64(wait);
        // The host passes over a picture while the last one is still being sent.
        let now = began.elapsed().as_secs_f64();
        if encoder.backlog() > 0 || wire - now > 1. / 60. {
            late += 1;
        } else {
            encoder.encode_gpu(image, false, 0).unwrap();
        }
        while Instant::now() < due {
            for made in encoder.poll().unwrap() {
                let now = began.elapsed().as_secs_f64();
                wire = wire.max(now) + made.bytes.len() as f64 * 1.29 * 8. / 92_964_000.;
                waits.push((wire - now) * 1e3 + made.latency.unwrap().as_secs_f64() * 1e3);
                out.push((
                    made.bytes.len() / 1024,
                    made.latency.unwrap().as_secs_f64() * 1e3,
                    made.idr,
                ));
            }
            std::thread::sleep(Duration::from_micros(300));
        }
    };
    for _ in 0..4 {
        for step in 0..4 {
            for turn in 0..15 {
                show(&mut encoder, &images[step * 15 + turn], 1. / 60.);
            }
            for _ in 0..3 {
                show(&mut encoder, &images[step * 15 + 14], 0.4);
            }
        }
    }
    let mut sizes: Vec<_> = out.iter().map(|o| o.0).collect();
    sizes.sort_unstable();
    waits.sort_by(f64::total_cmp);
    let at = |part: f64| ((sizes.len() - 1) as f64 * part) as usize;
    println!(
        "{height}p {:?}: {} out, {late} passed over of 240 moving, KB median {} p90 {} max {}, over 200 KB {}, encode+send ms median {:.0} p95 {:.0} max {:.0}, remade {}",
        encoder.plan.control,
        out.len(),
        sizes[at(0.5)],
        sizes[at(0.9)],
        sizes[at(1.)],
        sizes.iter().filter(|&&s| s > 200).count(),
        waits[at(0.5)],
        waits[at(0.95)],
        waits[at(1.)],
        encoder.reencoded_cuts()
    );
}

/// How clear the picture is after all of it changed at once: a window of small text behind another,
/// and a cut between two moving scenes. In dB against what went in, by pictures since the change.
#[test]
#[ignore = "a measurement"]
fn measure_clarity() {
    let _alone = alone();
    let text = |width: u32, height: u32, page: u32| {
        pictures::image(width, height, |x, y| {
            let (column, row) = (x / 12, y / 24);
            let (dot, line) = (x % 12 / 2, y % 24 / 2);
            let glyph = (column * 31 + row * 977 + page * 7919).wrapping_mul(2_654_435_761) >> 27;
            let mixed = (glyph * 64 + line * 8 + dot).wrapping_mul(1_274_126_177)
                ^ glyph.wrapping_mul(83_492_791);
            let ink = dot < 5 && (2..9).contains(&line) && glyph > 4 && (mixed >> 13) & 1 == 1;
            if ink { [30, 30, 30] } else { [250, 250, 250] }
        })
    };
    for (width, height) in [(3840u32, 2160u32), (2560, 1440), (1920, 1080)] {
        for scene in ["text", "video"] {
            let sources: Vec<_> = if scene == "text" {
                (0..2).map(|page| text(width, height, page)).collect()
            } else {
                (0..12)
                    .map(|turn| pictures::busy(width, height, turn % 6, turn / 6))
                    .collect()
            };
            let images: Vec<_> = sources.iter().map(pictures::upload).collect();
            let half = sources.len() / 2;
            let pick = |turn: usize| (turn / 60 % 2) * half + turn % half;
            let shown: Vec<_> = (0..240).map(|turn| images[pick(turn)].clone()).collect();
            let config = Negotiated {
                fps: 60,
                bitrate_kbps: 30_988,
                ..stream(1, width, height)
            };
            let mut encoder = Encoder::new_gpu(&config, &shown[0]).unwrap();
            encoder.set_frame_cap(290_000, 0);
            let out = super::size::paced(&mut encoder, &shown, 60, 240, |_| false);
            assert_eq!(out.len(), 240);
            let mut decoder = decode::Decoder::default();
            let mut told = [(0., 0); 6];
            for (turn, made) in out.iter().enumerate() {
                let picture = decoder.decode(1, false, &made.bytes);
                let since = turn % 60;
                let Some(at) = [0, 1, 3, 10, 30, 59]
                    .iter()
                    .position(|&point| point == since)
                    .filter(|_| turn >= 60)
                else {
                    continue;
                };
                let wrong: f64 = sources[pick(turn)]
                    .bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(&picture.luma)
                    .step_by(7)
                    .map(|(from, &to)| {
                        (16. + 0.1826 * f64::from(from[2])
                            + 0.6142 * f64::from(from[1])
                            + 0.0620 * f64::from(from[0])
                            - f64::from(to))
                        .powi(2)
                    })
                    .sum();
                let count = f64::from(width * height) / 7.;
                told[at].0 += 10. * (255. * 255. / (wrong / count)).log10() / 3.;
                told[at].1 = told[at].1.max(made.bytes.len() / 1024);
            }
            let text: Vec<_> = [0, 1, 3, 10, 30, 59]
                .iter()
                .zip(told)
                .map(|(at, (db, kb))| format!("+{at}: {db:.1} dB {kb} KB"))
                .collect();
            println!(
                "{height}p {scene}: {} | remade {}",
                text.join(", "),
                encoder.reencoded_cuts()
            );
        }
    }
}
