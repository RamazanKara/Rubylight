//! One try of the graphics card check ([`butterpollo_media_policy::graphics_check`]): made-up
//! moving pictures through the encoder a stream would use, with a keyframe asked for, the bitrate
//! halved and a loss reported on the way. Runs only in the child process of
//! [`crate::codec_probe::check_with`], never in the host.

use crate::{
    capture::{Device, GpuImage, GpuPool, Pixel},
    device_loss::DeviceLost,
    encoder::{Encoded, Encoder, Unit},
};
use anyhow::{Context, Result};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    graphics_check::{Case, HALF_RATE_AT, KEYFRAME_AT, LOSS_AT, Measured, PICTURES, shortened},
    recorded_warnings,
    rtsp::Negotiated,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Different pictures, shown in turn; as many as the capture's pool holds.
const SCENES: usize = 4;
/// How long the encoder may take to give back what it still has.
const LAST_PICTURES: Duration = Duration::from_secs(3);
/// Warnings one answer carries, and the length of each: it is a single pipe message.
const WARNINGS: usize = 3;
const WARNING_CHARS: usize = 120;

/// Encodes `case` on the GPU a stream to `output` would use. A GPU that Windows reset meanwhile
/// is an error that carries [`DeviceLost`].
pub(crate) fn measure(case: Case, output: &str, config: &Config) -> Result<Measured> {
    let gpu = Device::for_probe(
        output,
        config.get("adapter_name", ""),
        config.get("adapter_pnp_id", ""),
        config.get("capture", "auto"),
    )?;
    let device = gpu.device.clone();
    let result = measure_on(gpu, case, config);
    match (DeviceLost::d3d11(&device), result) {
        (Some(lost), Ok(_)) => Err(lost.into()),
        (Some(lost), Err(error)) => Err(error.context(lost)),
        (None, result) => result,
    }
}

fn measure_on(gpu: Device, case: Case, config: &Config) -> Result<Measured> {
    let stream = Negotiated {
        width: case.width,
        height: case.height,
        fps: case.fps,
        bitrate_kbps: case.bitrate_kbps,
        codec: case.codec,
        hdr: case.hdr,
        yuv444: case.yuv444,
        ..Default::default()
    };
    let pictures = pictures(&gpu, case.width, case.height)?;
    let warnings = recorded_warnings();
    let opening = Instant::now();
    let mut encoder =
        Encoder::new_gpu_reported_with_compute(&stream, &pictures[0], config, &warnings, true)?;
    encoder.set_next_frame(1);
    let mut run = Run {
        measured: Measured {
            backend: encoder.backend().to_owned(),
            adapter: encoder.adapter().unwrap_or(&gpu.display.adapter).to_owned(),
            opened_us: micros(opening.elapsed()),
            ..Default::default()
        },
        waiting: VecDeque::new(),
        bytes: 0,
        keyframes: Vec::new(),
    };

    let interval = Duration::from_secs(1) / case.fps.max(1);
    let mut next = Instant::now();
    let mut keyframe_at = None;
    let mut repair_offered = false;
    let mut repaired_at = None;
    for picture in 0..PICTURES {
        loop {
            let returned = encoder.poll()?;
            run.take(returned);
            if Instant::now() >= next {
                break;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        next += interval;
        if encoder.backlog() >= encoder.backlog_limit() {
            run.measured.skipped += 1;
            continue;
        }
        // Frames are numbered from 1, as on the wire.
        let sent = run.measured.sent as u64;
        if keyframe_at.is_none() && picture >= KEYFRAME_AT {
            keyframe_at = Some(run.measured.sent);
        }
        if repaired_at.is_none() && picture >= LOSS_AT && encoder.supports_invalidation() {
            // An encoder that finds a keyframe smaller than a repair from the picture it kept
            // says no, and a stream then gets that keyframe. It keeps a new one every few
            // pictures, so it is asked again until the lost picture comes right after one.
            repair_offered = true;
            if encoder.invalidate_ref_frames(sent, sent) {
                repaired_at = Some(run.measured.sent);
            }
        }
        let keyframe = picture == 0 || keyframe_at == Some(run.measured.sent);
        let bitrate = if picture < HALF_RATE_AT {
            case.bitrate_kbps
        } else {
            case.bitrate_kbps / 2
        };
        let before = encoder.last_submitted();
        run.waiting.push_back(Instant::now());
        run.measured.sent += 1;
        let returned = encoder.encode_gpu(&pictures[picture % SCENES], keyframe, bitrate)?;
        // A picture its full queue would not take leaves the stamp as it was.
        if encoder.last_submitted() == before {
            run.waiting.pop_back();
            run.measured.sent -= 1;
            run.measured.skipped += 1;
        }
        run.take(returned);
    }
    let end = Instant::now() + LAST_PICTURES;
    while !run.waiting.is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
        let returned = encoder.poll()?;
        run.take(returned);
    }

    let mut measured = run.measured;
    let came_as_keyframe = |at: usize| run.keyframes.get(at).copied();
    measured.keyframe = keyframe_at.and_then(came_as_keyframe);
    measured.repaired = match repaired_at {
        Some(at) => came_as_keyframe(at).map(|keyframe| !keyframe),
        None => repair_offered.then_some(false),
    };
    measured.compute = encoder.converts_on_compute();
    measured.slices = encoder.slice_delivery();
    let warnings = warnings.snapshot().into_iter().map(|found| found.message);
    measured.warnings = bounded(warnings.collect());
    Ok(measured)
}

/// `warnings` as they fit into one message.
pub(crate) fn bounded(warnings: Vec<String>) -> Vec<String> {
    let cut = |text: String| shortened(&text, WARNING_CHARS);
    warnings.into_iter().take(WARNINGS).map(cut).collect()
}

fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

/// What came back so far.
struct Run {
    measured: Measured,
    /// When each picture still in the encoder was handed over.
    waiting: VecDeque<Instant>,
    /// Of the picture whose parts are coming.
    bytes: usize,
    /// Whether each returned picture was a keyframe.
    keyframes: Vec<bool>,
}

impl Run {
    fn take(&mut self, returned: Vec<Encoded>) {
        for part in returned {
            self.bytes += part.bytes.len();
            if matches!(part.unit, Unit::Slice { .. }) {
                continue;
            }
            let bytes = std::mem::take(&mut self.bytes);
            let Some(handed) = self.waiting.pop_front() else {
                continue;
            };
            let done = part.ready_at.unwrap_or_else(Instant::now);
            let took = micros(done.saturating_duration_since(handed));
            if self.measured.returned == 0 {
                self.measured.first_us = took;
            } else {
                let took = u32::try_from(took).unwrap_or(u32::MAX);
                self.measured.times_us.push(took);
            }
            let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
            self.measured.sizes.push(bytes);
            self.measured.returned += 1;
            self.keyframes.push(part.idr);
        }
    }
}

/// Moving pictures in textures like a capture's, which the encoder may read on its own queue.
fn pictures(gpu: &Device, width: u32, height: u32) -> Result<Vec<GpuImage>> {
    let mut pool = GpuPool::shared();
    let mut pictures = Vec::with_capacity(SCENES);
    for scene in 0..SCENES {
        let texture = pool
            .acquire_texture(gpu, width, height, DXGI_FORMAT_B8G8R8A8_UNORM)?
            .context("no picture for the graphics card check")?;
        let pixels = scene_pixels(scene, width as usize, height as usize);
        // SAFETY: the texture is live and of `width` by `height` BGRA pixels; `pixels` holds
        // `height` rows of `width * 4` bytes and outlives the call, which copies them.
        unsafe {
            gpu.context
                .UpdateSubresource(&*texture, 0, None, pixels.as_ptr().cast(), width * 4, 0);
        }
        pictures.push(GpuImage::from_texture(
            gpu.clone(),
            texture,
            width,
            height,
            Pixel::Bgra8,
            None,
        ));
    }
    // Another queue reads them next, which waits for no upload.
    crate::gpu_color::finished(gpu, Duration::from_secs(5))?;
    Ok(pictures)
}

/// A soft gradient that moves by eight pixels a scene, for the motion search, with a band of
/// grain in it, and nobody's screen. Each scene has a grain of its own, which no picture before it
/// foretells: only that uses up the bitrate, and shows whether the encoder follows a lower one.
fn scene_pixels(scene: usize, width: usize, height: usize) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let detailed = y >= height * 2 / 5 && y < height * 3 / 5;
        for x in 0..width {
            let grain = if detailed { grain(scene, x, y) } else { 0 };
            let x = x + scene * 8;
            let blue = (x / 8 + grain) as u8;
            let green = (y / 6 + grain) as u8;
            let red = ((x + y) / 16 + grain) as u8;
            pixels.extend([blue, green, red, 255]);
        }
    }
    pixels
}

/// 0 to 63, without a pattern an encoder could find.
fn grain(scene: usize, x: usize, y: usize) -> usize {
    let at = ((scene << 28) ^ (y << 14) ^ x) as u32;
    let mixed = (at ^ (at >> 16)).wrapping_mul(0x9E37_79B1);
    let mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x85EB_CA77);
    (mixed >> 26) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(unit: Unit, idr: bool) -> Encoded {
        Encoded {
            bytes: vec![0; 10],
            framing: None,
            unit,
            idr,
            after_invalidation: false,
            ltr_marked: false,
            frame_cap_bytes: None,
            reencoded: false,
            frame_cap_target: None,
            latency: None,
            ready_at: None,
            presentation: None,
        }
    }

    #[test]
    fn a_picture_in_parts_counts_once_with_all_its_bytes() {
        let now = Instant::now();
        let mut run = Run {
            measured: Measured::default(),
            waiting: [now, now].into(),
            bytes: 0,
            keyframes: Vec::new(),
        };
        run.take(vec![part(Unit::Whole, true)]);
        run.take(vec![part(Unit::Slice { index: 0 }, false)]);
        assert_eq!(run.measured.returned, 1);
        run.take(vec![part(Unit::Last { index: 1 }, false)]);
        assert_eq!(run.measured.returned, 2);
        assert_eq!(run.measured.sizes, [10, 20]);
        assert_eq!(run.keyframes, [true, false]);
        assert_eq!(run.measured.times_us.len(), 1, "the first one stands alone");
        assert!(run.waiting.is_empty());
    }

    /// Every stream the check tries, on this PC's real driver.
    #[test]
    #[ignore = "needs a hardware encoder and takes about a minute"]
    fn hardware_graphics_check() {
        use butterpollo_media_policy::graphics_check::{Outcome, Report, cases};
        let _com = crate::capture::ComGuard::new().unwrap();
        let mut report = Report::default();
        for case in cases(u32::MAX) {
            // Said before and after each: a stream that never ends is the last line.
            println!("{} ...", case.label());
            let started = Instant::now();
            let outcome = match measure(case, "", &Config::default()) {
                Ok(measured) => Outcome::Measured(Box::new(measured)),
                Err(error) if DeviceLost::from_error(&error).is_some() => {
                    Outcome::Broke(format!("{error:#}"))
                }
                Err(error) => Outcome::Refused(format!("{error:#}")),
            };
            let said = match &outcome {
                Outcome::Measured(found) => {
                    format!("{} of {} pictures", found.returned, found.sent)
                }
                other => format!("{other:?}"),
            };
            println!("  {:.1} s: {said}", started.elapsed().as_secs_f32());
            let goes_on = outcome.goes_on();
            report.tries.push((case, outcome));
            if !goes_on {
                break;
            }
        }
        let text = report.text(&str::to_owned);
        println!("{text}");
        assert!(report.tries.last().unwrap().1.goes_on(), "{text}");
        for (case, outcome) in &report.tries {
            let Outcome::Measured(found) = outcome else {
                continue;
            };
            let (full, half) = found.rates(case.fps).expect("rates of a whole try");
            let asked = u64::from(case.bitrate_kbps);
            assert!(full * 10 >= asked * 6, "the pictures are too easy\n{text}");
            assert!(half * 10 <= full * 7, "the lower bitrate counts\n{text}");
            assert_ne!(found.repaired, Some(false), "a lost picture\n{text}");
        }
        let h264 = &report.tries[0].1;
        assert!(matches!(h264, Outcome::Measured(_)), "{text}");
    }

    #[test]
    fn scenes_differ_and_fill_the_picture() {
        let first = scene_pixels(0, 64, 40);
        assert_eq!(first.len(), 64 * 40 * 4);
        let second = scene_pixels(1, 64, 40);
        assert_ne!(first, second);
        // The gradient moves on by eight pixels; the grain in rows 16 to 23 does not come along.
        let moved = |row: usize| {
            let (from, to) = (row * 64 * 4, (row + 1) * 64 * 4);
            first[from + 8 * 4..to] == second[from..to - 8 * 4]
        };
        assert!(moved(4) && !moved(18));
    }
}
