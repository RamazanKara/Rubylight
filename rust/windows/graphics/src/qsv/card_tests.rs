//! The whole Quick Sync encoder, with real D3D11 and a stand-in for Intel's runtime that follows
//! its documentation (`session/tests/card.rs`): pictures that stay on the graphics card,
//! and every way back.

use super::*;
use crate::capture::ComGuard;
use session::tests::{
    Mode,
    card::{Api, Seen, behave, open, opened, seen},
};
use windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC;

/// Neither side is a multiple of 16, and the captured picture is scaled.
const SIZE: (u32, u32) = (326, 180);
const CAPTURE: (u32, u32) = (400, 220);

/// `gpu` as an Intel one of the name `name`: what a driver refused is remembered by name.
pub(super) fn intel(gpu: &Device, name: &str) -> Device {
    let mut gpu = gpu.clone();
    gpu.vendor = butterpollo_media_policy::encoder_gpu::INTEL_VENDOR;
    let mut display = (*gpu.display).clone();
    display.adapter = name.into();
    gpu.display = Arc::new(display);
    gpu
}

fn stream(codec: u8, hdr: bool) -> Negotiated {
    Negotiated {
        width: SIZE.0,
        height: SIZE.1,
        fps: 60,
        codec,
        hdr,
        // What `encode` asks for, so that the first picture changes no rate.
        bitrate_kbps: 10_000,
        // A client that asks for keyframes. `repairs/tests.rs` has the others.
        references: 1,
        ..Default::default()
    }
}

fn encoder(gpu: &Device, stream: &Negotiated) -> Result<Encoder> {
    Encoder::with_runtime(stream, gpu.clone(), &Config::default(), open)
}

/// A captured picture, different for every `phase`.
pub(super) fn picture(gpu: &Device, phase: u32) -> Result<GpuImage> {
    picture_of(gpu, phase, CAPTURE)
}

fn picture_of(gpu: &Device, phase: u32, (width, height): (u32, u32)) -> Result<GpuImage> {
    let bytes = (0..width * height)
        .flat_map(|i| {
            let (x, y) = (i % width + phase * 7, i / width);
            [(x * 3) as u8, (y * 5) as u8, (x ^ y) as u8, 255]
        })
        .collect();
    let image = Image {
        width,
        height,
        stride: width as usize * 4,
        bytes,
        captured: Instant::now(),
        pixel: Pixel::Bgra8,
    };
    let mut image = GpuImage::upload(gpu, &image)?;
    image.origin = u64::from(phase) + 1;
    Ok(image)
}

fn encode(encoder: &mut Encoder, image: &GpuImage) -> Result<Encoded> {
    encode_at(encoder, image, 10_000)
}

fn encode_at(encoder: &mut Encoder, image: &GpuImage, bitrate: u32) -> Result<Encoded> {
    let mut encoded = encoder.encode_gpu(image, false, bitrate)?;
    assert_eq!(encoded.len(), 1);
    Ok(encoded.remove(0))
}

/// The coded picture without what lies beyond the stream's size, and whether that is black.
fn cropped(seen: &Seen) -> (Vec<u8>, bool) {
    let (width, height) = seen.shown;
    let luma = seen.rows * 2 / 3;
    let samples = seen.row_bytes / width.next_multiple_of(16);
    let mut inside = Vec::new();
    let mut black = true;
    for (y, line) in seen.bytes.chunks_exact(seen.row_bytes).enumerate() {
        let used = y < height || (luma..luma + height / 2).contains(&y);
        let (picture, beyond) = line.split_at(if used { width * samples } else { 0 });
        inside.extend_from_slice(picture);
        black &= beyond.iter().all(|byte| *byte == 0);
    }
    (inside, black)
}

fn the_same_picture_arrives_either_way(gpu: &Device, name: &str) -> Result<()> {
    for api in [Api::Vpl, Api::Sdk28] {
        for (codec, hdr) in [(0, false), (1, false), (1, true), (2, false), (2, true)] {
            if (api != Api::Vpl && codec == 2)
                || (hdr && !crate::gpu_color::has_ten_bit_for_test(gpu))
            {
                continue;
            }
            let case = format!("{name} {api:?} {codec} {hdr}");
            let mut ways = Vec::new();
            for mode in [Mode::Plain, Mode::CardAtQuery] {
                let gpu = intel(gpu, &format!("{case} {mode:?}"));
                behave(mode, api);
                let mut encoder = encoder(&gpu, &stream(codec, hdr))?;
                let mut pictures = Vec::new();
                for phase in 0..4 {
                    let encoded = encode(&mut encoder, &picture(&gpu, phase)?)?;
                    assert_eq!(encoded.idr, phase == 0, "{case}");
                    let mut read = seen();
                    assert_eq!(read.len(), 1, "{case}: one input for each picture");
                    let read = read.remove(0);
                    assert_eq!(
                        read.memory,
                        if mode == Mode::Plain {
                            Memory::Card
                        } else {
                            Memory::Main
                        }
                    );
                    let (inside, black) = cropped(&read);
                    assert!(black, "{case}: the rows beyond the picture");
                    pictures.push(inside);
                }
                assert!(pictures.windows(2).all(|pair| pair[0] != pair[1]), "{case}");
                ways.push(pictures);
            }
            assert!(ways[0] == ways[1], "{case}: the ways differ");
        }
    }
    Ok(())
}

fn a_refusal_ends_in_main_memory(gpu: &Device, name: &str) -> Result<()> {
    for mode in [
        Mode::CardAtQuery,
        Mode::CardAtInit,
        Mode::CardShortOfMemory,
        Mode::CardAtPicture,
        Mode::CardNotRead,
    ] {
        let gpu = intel(gpu, &format!("{name} {mode:?}"));
        behave(mode, Api::Vpl);
        let mut first = encoder(&gpu, &stream(1, false))?;
        for phase in 0..3 {
            let encoded = encode(&mut first, &picture(&gpu, phase)?)?;
            // The first picture arrives, and as a keyframe.
            assert_eq!(encoded.idr, phase == 0, "{mode:?}");
        }
        let read = seen();
        assert_eq!(read.len(), 3, "{mode:?}");
        assert!(read.iter().all(|seen| seen.memory == Memory::Main));
        assert_eq!(opened(), [Memory::Card, Memory::Main], "{mode:?}");
        // What was refused stays so. A failure with a picture or too little memory may pass: it is
        // tried once more.
        let refused = matches!(mode, Mode::CardAtQuery | Mode::CardAtInit);
        for again in [!refused, false, false] {
            behave(mode, Api::Vpl);
            let mut next = encoder(&gpu, &stream(1, false))?;
            assert!(encode(&mut next, &picture(&gpu, 0)?)?.idr);
            assert_eq!(opened()[0] == Memory::Card, again, "{mode:?}");
            assert_eq!(seen()[0].memory, Memory::Main, "{mode:?}");
        }
        // Another codec has a chance of its own.
        behave(Mode::Plain, Api::Vpl);
        encode(&mut encoder(&gpu, &stream(0, false))?, &picture(&gpu, 0)?)?;
        assert_eq!(opened(), [Memory::Card]);
    }
    Ok(())
}

#[test]
fn a_driver_gets_the_same_picture_on_the_card_and_in_main_memory() -> Result<()> {
    the_same_picture_arrives_either_way(&Device::warp_for_test()?, "same")
}

#[test]
fn a_driver_that_refuses_textures_gets_main_memory() -> Result<()> {
    a_refusal_ends_in_main_memory(&Device::warp_for_test()?, "refusal")
}

#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_pictures_reach_the_stand_in_on_the_card_and_in_main_memory() -> Result<()> {
    let _com = ComGuard::new()?;
    let gpu = Device::new("")?;
    the_same_picture_arrives_either_way(&gpu, "gpu same")?;
    a_refusal_ends_in_main_memory(&gpu, "gpu refusal")
}

#[test]
fn a_lost_device_is_no_reason_to_leave_the_card() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "lost");
    behave(Mode::Lost, Api::Vpl);
    let mut encoder = encoder(&gpu, &stream(1, false))?;
    let error = encode(&mut encoder, &picture(&gpu, 0)?).err();
    assert!(error.is_some() && encoder.device_removed().is_some());
    assert_eq!(opened(), [Memory::Card]);
    assert_eq!(refused(&kind(&gpu, &encoder.coded)), None);
    Ok(())
}

#[test]
fn a_texture_the_encoder_keeps_is_not_written_again() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "holds");
    behave(Mode::HoldsInput, Api::Vpl);
    let mut encoder = encoder(&gpu, &stream(1, false))?;
    // The stand-in refuses an input that is still locked.
    for phase in 0..8 {
        encode(&mut encoder, &picture(&gpu, phase)?)?;
    }
    let inputs: Vec<_> = seen().iter().map(|seen| seen.input).collect();
    for three in inputs.windows(3) {
        assert!(three[0] != three[1] && three[1] != three[2] && three[0] != three[2]);
    }
    assert_eq!(encoder.surfaces.len(), 3, "and used again once it is free");
    Ok(())
}

#[test]
fn a_still_picture_is_encoded_again_from_the_same_texture() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "still");
    behave(Mode::Plain, Api::Vpl);
    let mut encoder = encoder(&gpu, &stream(1, false))?;
    let still = picture(&gpu, 0)?;
    encode(&mut encoder, &still)?;
    encoder.set_repeat(true);
    // Without a converter, so that a conversion would be noticed.
    let converter = encoder.converter.take();
    encode(&mut encoder, &still)?;
    assert!(encoder.converter.is_none());
    let read = seen();
    assert!(read[0] == read[1] && read[0].memory == Memory::Card);
    // A new picture is converted.
    encoder.converter = converter;
    encoder.set_repeat(false);
    encode(&mut encoder, &picture(&gpu, 1)?)?;
    assert!(seen()[0].bytes != read[0].bytes);
    Ok(())
}

#[test]
fn pictures_stay_on_the_card_when_a_new_rate_opens_the_encoder_again() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "rate");
    behave(Mode::NoResetOption, Api::Vpl);
    let mut encoder = encoder(&gpu, &stream(1, false))?;
    encode(&mut encoder, &picture(&gpu, 0)?)?;
    encoder.session.change_bitrate(5_000)?;
    assert!(encoder.encode_gpu(&picture(&gpu, 1)?, false, 5_000)?[0].idr);
    let read = seen();
    assert!(read.iter().all(|seen| seen.memory == Memory::Card));
    assert_eq!(
        read[0].input, read[1].input,
        "the texture outlives the encoder it was made for"
    );
    assert_eq!(opened(), [Memory::Card], "in the same session");
    Ok(())
}

/// Each new rate is a keyframe, also where the driver takes it as it runs. So a game slower than the
/// stream gets no higher rate for its pictures, and small decreases wait for each other.
#[test]
fn no_bitrate_is_raised_for_a_slow_game_because_each_new_one_is_a_keyframe() -> Result<()> {
    use butterpollo_media_policy::encoder_backlog::BITRATE_INCREASE_MIN_INTERVAL;
    let warp = Device::warp_for_test()?;
    for (codec, mode) in [(0, Mode::Plain), (1, Mode::Plain), (1, Mode::NoResetOption)] {
        let case = format!("{codec} {mode:?}");
        let gpu = intel(&warp, &format!("raise {case}"));
        behave(mode, Api::Vpl);
        let mut encoder = encoder(&gpu, &stream(codec, false))?;
        encode(&mut encoder, &picture(&gpu, 0)?)?;
        assert_eq!(encoder.raise_limit(), None, "{case}");
        assert!(encode_at(&mut encoder, &picture(&gpu, 1)?, 5_000)?.idr);
        assert_eq!(encoder.raise_limit(), None, "{case}");
        // A tenth less, right after that.
        let changed = encoder.session.bitrate_changed_at();
        let small = encode_at(&mut encoder, &picture(&gpu, 2)?, 4_500)?;
        if changed.elapsed() < BITRATE_INCREASE_MIN_INTERVAL {
            assert!(!small.idr, "{case}");
        }
        std::thread::sleep(BITRATE_INCREASE_MIN_INTERVAL);
        encode_at(&mut encoder, &picture(&gpu, 3)?, 4_500)?;
        assert_eq!(encoder.session.applied_bitrate(), 4_500, "{case}");
    }
    Ok(())
}

/// What `run` writes to the log about Quick Sync, a line for each event.
pub(super) fn logged(run: impl FnOnce() -> Result<()>) -> Result<Vec<String>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("quick-sync.log");
    let file = std::fs::File::create(&path)?;
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_max_level(tracing::Level::INFO)
        .with_writer(move || file.try_clone().unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, run)?;
    let log = std::fs::read_to_string(path)?;
    let about = log.lines().filter(|line| line.contains("Quick Sync"));
    Ok(about.map(str::to_owned).collect())
}

/// Wherever a driver refuses, the same encoder goes on in the old way: no picture is missing, black
/// or a delta without its keyframe, nothing is tried twice, and one line of the log says why.
fn every_refusal_goes_on_in_the_same_stream(gpu: &Device, name: &str) -> Result<()> {
    const PICTURES: u32 = 6;
    let run = |mode, api| -> Result<_> {
        let gpu = intel(gpu, &format!("{name} {mode:?} {api:?}"));
        behave(mode, api);
        let mut keyframes = Vec::new();
        let mut log = logged(|| {
            let mut encoder = encoder(&gpu, &stream(1, false))?;
            for phase in 0..PICTURES {
                // Half the rate from the third picture on, which alone would start a new sequence.
                let halved = mode == Mode::RateFails && phase >= 2;
                let rate = if halved { 5_000 } else { 10_000 };
                let encoded = encode_at(&mut encoder, &picture(&gpu, phase)?, rate)?;
                assert!(!encoded.bytes.is_empty());
                keyframes.push(encoded.idr);
            }
            Ok(())
        })?;
        let warnings = log
            .iter()
            .filter(|line| line.contains("WARN") && line.contains("main memory"))
            .cloned();
        let warnings: Vec<_> = warnings.collect();
        log.retain(|line| line.contains("is encoding"));
        Ok((seen(), keyframes, opened(), log, warnings))
    };
    let (wanted, ..) = run(Mode::Plain, Api::Vpl)?;
    let (card, main) = (Memory::Card, Memory::Main);
    for (mode, api, memory, failed) in [
        (Mode::Plain, Api::Vpl, card, None),
        (Mode::Plain, Api::Sdk28, card, None),
        (Mode::Plain, Api::Sdk13, card, None),
        (Mode::Plain, Api::NoAllocator, main, None),
        (Mode::CardAtQuery, Api::Vpl, main, None),
        (Mode::CardAtInit, Api::Vpl, main, None),
        (Mode::CardShortOfMemory, Api::Vpl, main, None),
        (Mode::CardAtPicture, Api::Vpl, main, Some(0)),
        (Mode::CardNotRead, Api::Vpl, main, Some(0)),
        (Mode::CardLater, Api::Vpl, main, Some(2)),
        (Mode::CardLater, Api::Sdk13, main, Some(2)),
        (Mode::RateFails, Api::Vpl, main, Some(2)),
    ] {
        let case = format!("{name} {mode:?} {api:?}");
        let (read, keyframes, opened, log, warnings) = run(mode, api)?;
        assert_eq!(read.len(), PICTURES as usize, "{case}");
        for (phase, (read, wanted)) in (0..).zip(read.iter().zip(&wanted)) {
            assert!(cropped(read) == cropped(wanted), "{case}: picture {phase}");
            let before = failed.is_some_and(|failed| phase < failed);
            let expected = if before { card } else { memory };
            assert_eq!(read.memory, expected, "{case}: {phase}");
        }
        let expected = (0..PICTURES).map(|phase| phase == 0 || Some(phase) == failed);
        assert_eq!(keyframes, expected.collect::<Vec<_>>(), "{case}");
        let ways = if memory == main {
            vec![card, main]
        } else {
            vec![card]
        };
        assert_eq!(opened, ways, "{case}");
        // One line for each encoder that made a picture.
        assert_eq!(
            log.len(),
            1 + usize::from(failed.is_some_and(|failed| failed > 0)),
            "{case}: {log:?}"
        );
        let last = log.last().unwrap();
        assert_eq!(
            last.contains(r#" because="-""#),
            memory == card,
            "{case}: {last}"
        );
        // Leaving the card is never silent: one warning, at that moment.
        assert_eq!(
            warnings.len(),
            usize::from(memory == main),
            "{case}: {warnings:?}"
        );
        let lasting = failed.is_none() && mode != Mode::CardShortOfMemory;
        for warning in &warnings {
            assert_eq!(
                warning.contains("until the host restarts"),
                lasting,
                "{case}: {warning}"
            );
        }
        let why = match mode {
            Mode::CardShortOfMemory => "MFX_ERR_MEMORY_ALLOC",
            Mode::CardAtPicture => "MFX_ERR_LOCK_MEMORY",
            Mode::CardNotRead => "did not read the picture",
            Mode::CardLater => "EncodeFrameAsync failed: MFX_ERR_DEVICE_FAILED",
            Mode::RateFails => "changing Quick Sync bitrate to 5000 Kbps",
            _ => continue,
        };
        assert!(warnings[0].contains(why), "{case}: {warnings:?}");
        assert_eq!(last.matches(why).count(), 1, "{case}: {last}");
    }
    Ok(())
}

#[test]
fn a_stream_goes_on_wherever_the_driver_refuses() -> Result<()> {
    every_refusal_goes_on_in_the_same_stream(&Device::warp_for_test()?, "goes on")
}

#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_stream_goes_on_wherever_the_driver_refuses() -> Result<()> {
    let _com = ComGuard::new()?;
    every_refusal_goes_on_in_the_same_stream(&Device::new("")?, "gpu goes on")
}

#[test]
fn a_requested_keyframe_is_neither_lost_nor_sent_twice_on_the_way_back() -> Result<()> {
    let warp = Device::warp_for_test()?;
    for asked in ["by the client", "for new HDR values"] {
        let gpu = intel(&warp, asked);
        behave(Mode::CardLater, Api::Vpl);
        let hdr = asked == "for new HDR values" && crate::gpu_color::has_ten_bit_for_test(&gpu);
        let mut encoder = encoder(&gpu, &stream(1, hdr))?;
        encode(&mut encoder, &picture(&gpu, 0)?)?;
        encode(&mut encoder, &picture(&gpu, 1)?)?;
        encoder.pending_hdr_idr = hdr;
        assert!(encoder.encode_gpu(&picture(&gpu, 2)?, !hdr, 10_000)?[0].idr);
        assert!(!encoder.pending_hdr_idr);
        assert!(!encode(&mut encoder, &picture(&gpu, 3)?)?.idr);
        assert_eq!(opened(), [Memory::Card, Memory::Main], "{asked}");
    }
    Ok(())
}

#[test]
fn a_driver_that_makes_no_picture_at_all_is_not_asked_in_circles() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "nothing");
    behave(Mode::Nothing, Api::Vpl);
    let mut first = encoder(&gpu, &stream(1, false))?;
    assert!(encode(&mut first, &picture(&gpu, 0)?).is_err());
    assert!(encode(&mut first, &picture(&gpu, 1)?).is_err());
    assert_eq!(opened(), [Memory::Card, Memory::Main]);
    // The host opens a new encoder after each error: the card gets a second chance and no third.
    for ways in [
        &[Memory::Card, Memory::Main][..],
        &[Memory::Main],
        &[Memory::Main],
    ] {
        behave(Mode::Nothing, Api::Vpl);
        let mut next = encoder(&gpu, &stream(1, false))?;
        assert!(encode(&mut next, &picture(&gpu, 2)?).is_err());
        assert_eq!(opened(), ways);
    }
    Ok(())
}

#[test]
fn a_picture_that_cannot_be_converted_is_not_blamed_on_the_driver() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "conversion");
    behave(Mode::Plain, Api::Vpl);
    let mut encoder = encoder(&gpu, &stream(1, false))?;
    encode(&mut encoder, &picture(&gpu, 0)?)?;
    let mut unreadable = picture(&gpu, 1)?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    let mut texture = None;
    // SAFETY: a live texture and device; the out-pointers are live for the calls.
    unsafe {
        unreadable.texture.GetDesc(&mut desc);
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut texture))?;
    }
    unreadable.texture = Arc::new(texture.unwrap());
    let error = encode(&mut encoder, &unreadable).err().unwrap();
    assert!(error.is::<Conversion>(), "{error:#}");
    assert_eq!(opened(), [Memory::Card]);
    assert!(!encode(&mut encoder, &picture(&gpu, 2)?)?.idr);
    assert_eq!(refused(&kind(&gpu, &encoder.coded)), None);
    Ok(())
}

#[test]
fn with_two_graphics_cards_the_textures_are_on_the_one_the_picture_came_from() -> Result<()> {
    let (one, other) = (
        intel(&Device::warp_for_test()?, "one of two"),
        intel(&Device::warp_for_test()?, "other of two"),
    );
    behave(Mode::Plain, Api::Vpl);
    let mut encoder_of_one = encoder(&one, &stream(1, false))?;
    encode(&mut encoder_of_one, &picture(&one, 0)?)?;
    // Another card's picture is no fault of the driver: the host opens an encoder there.
    let foreign = picture(&other, 1)?;
    assert!(!encoder_of_one.matches_capture_device(&foreign));
    assert!(encode(&mut encoder_of_one, &foreign).is_err());
    assert!(!encode(&mut encoder_of_one, &picture(&one, 1)?)?.idr);
    // The stand-in refuses a texture that is not on the device its session was bound to.
    assert!(encode(&mut encoder(&other, &stream(1, false))?, &foreign)?.idr);
    assert_eq!(opened(), [Memory::Card, Memory::Card]);
    assert!(seen().iter().all(|seen| seen.memory == Memory::Card));
    Ok(())
}

/// Sizes that fill no block, packed 4:4:4, ten bits, and a capture that changes its size in the
/// middle of the stream: on the card as in main memory.
fn every_size_arrives_either_way(gpu: &Device, name: &str) -> Result<()> {
    let ten = crate::gpu_color::has_ten_bit_for_test(gpu);
    for ((width, height), chroma_packing) in [
        ((1366, 768), 0),
        ((854, 480), 0),
        ((1920, 1080), 0),
        ((322, 178), 0),
        ((640, 360), 1),
        ((641, 361), 1),
    ] {
        for hdr in [false, true] {
            if hdr && !ten {
                continue;
            }
            let case = format!("{name} {width}x{height} {chroma_packing} {hdr}");
            let stream = Negotiated {
                width,
                height,
                chroma_packing,
                ..stream(1, hdr)
            };
            let mut ways = Vec::new();
            for mode in [Mode::Plain, Mode::CardAtQuery] {
                let gpu = intel(gpu, &format!("{case} {mode:?}"));
                behave(mode, Api::Vpl);
                let mut encoder = encoder(&gpu, &stream)?;
                for (phase, size) in (0..).zip([(400, 220), (401, 221), (220, 400), (400, 220)]) {
                    let encoded = encode(&mut encoder, &picture_of(&gpu, phase, size)?)?;
                    assert_eq!(encoded.idr, phase == 0, "{case}");
                }
                let read = seen();
                let memory = [Memory::Card, Memory::Main][ways.len()];
                assert!(read.iter().all(|seen| seen.memory == memory), "{case}");
                let coded = stream.coded_size();
                assert_eq!(read[0].shown, (coded.0 as usize, coded.1 as usize));
                let pictures: Vec<_> = read.iter().map(cropped).collect();
                assert!(pictures.iter().all(|(_, black)| *black), "{case}");
                ways.push(pictures);
            }
            assert!(ways[0] == ways[1], "{case}: the ways differ");
            assert!(ways[0][0] != ways[0][2], "{case}: another shape of picture");
        }
    }
    Ok(())
}

#[test]
fn every_size_is_the_same_on_the_card_and_in_main_memory() -> Result<()> {
    every_size_arrives_either_way(&Device::warp_for_test()?, "size")
}

#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_every_size_is_the_same_on_the_card_and_in_main_memory() -> Result<()> {
    let _com = ComGuard::new()?;
    every_size_arrives_either_way(&Device::new("")?, "gpu size")
}

#[test]
fn a_new_stream_size_and_native_444_are_as_before() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "new size");
    behave(Mode::Plain, Api::Vpl);
    // The host opens another encoder for another size, while the old one may still be there.
    let mut before = encoder(&gpu, &stream(1, false))?;
    encode(&mut before, &picture(&gpu, 0)?)?;
    let larger = Negotiated {
        width: 640,
        height: 362,
        ..stream(1, false)
    };
    let mut after = encoder(&gpu, &larger)?;
    drop(before);
    assert!(encode(&mut after, &picture(&gpu, 1)?)?.idr);
    assert_eq!(seen()[1].shown, (640, 362));
    let native = Negotiated {
        yuv444: true,
        ..stream(1, false)
    };
    assert!(encoder(&gpu, &native).is_err());
    assert_eq!(
        opened(),
        [Memory::Card, Memory::Card],
        "refused before a driver is asked"
    );
    Ok(())
}

#[test]
fn the_menu_is_in_the_picture_either_way() -> Result<()> {
    let warp = Device::warp_for_test()?;
    let mut ways = Vec::new();
    for mode in [Mode::Plain, Mode::CardAtQuery, Mode::CardLater] {
        let gpu = intel(&warp, &format!("menu {mode:?}"));
        behave(mode, Api::Vpl);
        let mut encoder = encoder(&gpu, &stream(1, false))?;
        let still = picture(&gpu, 0)?;
        encode(&mut encoder, &still)?;
        encode(&mut encoder, &still)?;
        encoder.overlay = Some(crate::overlay::Overlay::new(
            1,
            [32, 16],
            [64, 32],
            2,
            vec![200; 32 * 16 * 4].into(),
        ));
        // With CardLater this is the picture that fails.
        encode(&mut encoder, &still)?;
        let read = seen();
        assert!(read[1].bytes != read[2].bytes, "{mode:?}");
        ways.push(cropped(&read[2]));
    }
    assert!(ways[0] == ways[1] && ways[0] == ways[2]);
    Ok(())
}
