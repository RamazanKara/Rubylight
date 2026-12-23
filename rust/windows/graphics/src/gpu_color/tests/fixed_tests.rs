//! The 4:2:0 conversion for one kind of stream and capture (`fixed_yuv420`), which Intel's streams
//! get, against the one for every kind: the same picture, whatever its size.
use super::*;
use butterpollo_media_policy::encoder_gpu::INTEL_VENDOR;
use windows::Win32::Graphics::Dxgi::*;

/// Captures and streams at the same size, enlarged, at half, a third and a twelfth, between them,
/// with bars, and with an odd number of columns or rows.
const SIZES: [([u32; 2], [u32; 2]); 12] = [
    ([96, 48], [96, 48]),
    ([98, 50], [98, 50]),
    ([96, 48], [144, 72]),
    ([96, 48], [48, 24]),
    ([96, 48], [32, 16]),
    ([96, 48], [64, 32]),
    ([96, 48], [36, 18]),
    ([96, 48], [8, 4]),
    ([96, 48], [64, 64]),
    ([95, 51], [32, 24]),
    ([95, 49], [96, 48]),
    ([137, 77], [96, 54]),
];

/// A picture with fine detail in its left half and flat colours in its right half, with values
/// outside what a screen shows and some that are no number where the format has those.
fn picture(pixel: Pixel, [width, height]: [u32; 2]) -> Image {
    let mut bytes = Vec::new();
    let mut random = 0x2545_f491_u32;
    for y in 0..height {
        for x in 0..width {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            let flat = (x / 8 * 37 + y / 8 * 91).wrapping_mul(0x9e37_79b9);
            let value = if x < width / 2 { random } else { flat };
            let channel = |index: u32| (value >> (index * 8)) as u8;
            match pixel {
                Pixel::Bgra8 => bytes.extend([channel(0), channel(1), channel(2), 255]),
                Pixel::Rgba10Pq => {
                    // Up to about 1000 nits, as games send it.
                    let code = |index| u32::from(channel(index)) * 3;
                    let packed = code(0) | code(1) << 10 | code(2) << 20 | 3 << 30;
                    bytes.extend(packed.to_le_bytes());
                }
                Pixel::RgbaF16 | Pixel::RgbaF16Pq => {
                    for index in 0..3 {
                        let light = match (x + y * width) % 97 {
                            13 => f32::NAN,
                            29 => f32::INFINITY,
                            41 => -0.25,
                            _ => (f32::from(channel(index)) / 255.).powi(3) * 13.,
                        };
                        bytes.extend(half::f16::from_f32(light).to_le_bytes());
                    }
                    bytes.extend(half::f16::ONE.to_le_bytes());
                }
            }
        }
    }
    Image {
        width,
        height,
        stride: bytes.len() / height as usize,
        bytes,
        pixel,
        captured: Instant::now(),
    }
}

/// Both planes' codes, 8 or 10 bits each.
fn codes(gpu: &Device, texture: &ID3D11Texture2D, ten_bit: bool) -> Result<Vec<u16>> {
    let bytes = plane_bytes(gpu, texture)?;
    if !ten_bit {
        return Ok(bytes.into_iter().map(u16::from).collect());
    }
    let codes = bytes.as_chunks::<2>().0.iter();
    Ok(codes.map(|code| u16::from_le_bytes(*code) >> 6).collect())
}

/// An arrow with soft edges and a text cursor that inverts what is under it.
fn pointers(gpu: &Device) -> Result<[Option<crate::cursor::Cursor>; 3]> {
    let shape = |kind: DXGI_OUTDUPL_POINTER_SHAPE_TYPE, width, height, pitch, bytes: &[u8]| {
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: kind.0 as u32,
            Width: width,
            Height: height,
            Pitch: pitch,
            ..Default::default()
        };
        let mut cursor = crate::cursor::Cursor::new(gpu, &info, bytes)?;
        cursor.position = [3, 2];
        anyhow::Ok(cursor)
    };
    let soft: Vec<u8> = (0..16 * 16)
        .flat_map(|index: u32| [200, (index % 256) as u8, 90, (index % 16 * 17) as u8])
        .collect();
    let mut arrow = shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, 16, 16, 64, &soft)?;
    arrow.sdr_white_nits = Some(240.);
    let text = shape(
        DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
        8,
        4,
        1,
        &[0b0011_0000, 0b0101_0000, 0b0011_0000, 0b0101_0000],
    )?;
    Ok([None, Some(arrow), Some(text)])
}

/// Where two pictures of `width` columns differ: the first few places, with the code `software`
/// has there, if it is known.
fn places(expected: &[u16], actual: &[u16], software: Option<&[u16]>, width: usize) -> String {
    let differ = (0..expected.len()).filter(|at| expected[*at] != actual[*at]);
    let place = |at: usize| {
        let known = software.map_or_else(String::new, |codes| format!(", software {}", codes[at]));
        let (x, y) = (at % width, at / width);
        format!("[{x}, {y}] {} for {}{known}", actual[at], expected[at])
    };
    differ.take(12).map(place).collect::<Vec<_>>().join("; ")
}

/// Captures of the format `pixel` for every kind of stream, at every size, once with the shader for
/// all and once with Intel's choice. Names every case in which they are too far apart.
fn compare(gpu: &Device, pixel: Pixel, ten_bit: bool, software: Option<&Device>) -> Result<()> {
    let mut intel = gpu.clone();
    intel.vendor = INTEL_VENDOR;
    let cursors = pointers(gpu)?;
    let software_cursors = software.map(pointers).transpose()?;
    let mut seen = std::collections::HashSet::new();
    let mut wrong = Vec::new();
    for (index, (from, to)) in SIZES.into_iter().enumerate() {
        let source = GpuImage::upload_settled(gpu, &picture(pixel, from))?;
        for (hdr, hlg, sdr_10bit, tone_map) in [
            (false, false, false, false),
            (false, false, false, true),
            (false, false, true, true),
            (true, false, false, false),
            (true, true, false, false),
        ] {
            let hdr10 = matches!(pixel, Pixel::Rgba10Pq | Pixel::RgbaF16Pq);
            if (hdr || sdr_10bit) && !ten_bit || hdr10 && !hdr && !tone_map {
                continue;
            }
            let config = butterpollo_media_policy::rtsp::Negotiated {
                width: to[0],
                height: to[1],
                codec: 1,
                hdr,
                hdr_format: if hlg {
                    rubylight_protocol::hdr::HLG
                } else {
                    Default::default()
                },
                sdr_10bit,
                sdr_tone_map: tone_map,
                ..Default::default()
            };
            let shape = (from[0], from[1], pixel);
            let mut general = Converter::new(gpu, &config, shape)?;
            let mut fixed = Converter::new(&intel, &config, shape)?;
            let entry = fixed_yuv420(INTEL_VENDOR, &fixed.values).context("a shader")?;
            assert_ne!(
                windows::core::Interface::as_raw(&general.compute),
                windows::core::Interface::as_raw(&fixed.compute),
            );
            seen.insert(entry);
            let deep = hdr || sdr_10bit;
            let convert = |converter: &mut Converter, gpu: &Device, image: &GpuImage| {
                converter.set_luminance([203., 1.25]);
                codes(gpu, converter.convert(image)?.as_ref(), deep)
            };
            // A pointer is drawn into the capture's own pixels, before any scaling: once at the
            // capture's size and once scaled is enough.
            let drawn = if matches!(index, 0 | 11) { 3 } else { 1 };
            for (which, cursor) in cursors.iter().enumerate().take(drawn) {
                let mut image = source.clone();
                image.cursor = cursor.clone();
                let expected = convert(&mut general, gpu, &image)?;
                let actual = convert(&mut fixed, gpu, &image)?;
                let name = String::from_utf8_lossy(entry);
                let name = name.trim_end_matches('\0');
                assert!(
                    expected.iter().max() > expected.iter().min(),
                    "{name}: empty"
                );
                let apart = |(a, b): (&u16, &u16)| a.abs_diff(*b);
                let far = expected.iter().zip(&actual).map(apart).max().unwrap_or(0);
                let differ = expected.iter().zip(&actual).filter(|(a, b)| a != b).count();
                // Rounding may fall the other way where a value lies between two codes.
                if far <= 1 && differ * 50 <= expected.len() {
                    continue;
                }
                let known = match (software, &software_cursors) {
                    (Some(software), Some(cursors)) => {
                        let mut image = GpuImage::upload_settled(software, &picture(pixel, from))?;
                        image.cursor = cursors[which].clone();
                        let mut general = Converter::new(software, &config, shape)?;
                        Some(convert(&mut general, software, &image)?)
                    }
                    _ => None,
                };
                wrong.push(format!(
                    "{name} {from:?} to {to:?}, pointer {which}: {differ} of {} codes differ, by up to {far}: {}",
                    expected.len(),
                    places(&expected, &actual, known.as_deref(), to[0] as usize),
                ));
            }
        }
    }
    let kind = match pixel {
        Pixel::Bgra8 => 0,
        Pixel::RgbaF16 => 1,
        Pixel::Rgba10Pq => 2,
        Pixel::RgbaF16Pq => 3,
    };
    let missing: Vec<_> = butterpollo_win_abi::shaders::fixed::ALL
        .iter()
        .filter(|shader| shader.pixel == kind && !seen.contains(shader.name.as_bytes()))
        .map(|shader| shader.name.trim_end_matches('\0'))
        .collect();
    assert!(missing.is_empty() || !ten_bit, "not compared: {missing:?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

fn compare_in_software(pixel: Pixel) -> Result<()> {
    let gpu = Device::warp_for_test()?;
    compare(&gpu, pixel, warm::tests::has_ten_bit(&gpu), None)
}

// One test for each format of the capture, so that they run beside each other.
#[test]
fn a_shader_for_one_kind_of_stream_draws_the_same_sdr_picture() -> Result<()> {
    compare_in_software(Pixel::Bgra8)
}
#[test]
fn a_shader_for_one_kind_of_stream_draws_the_same_scrgb_picture() -> Result<()> {
    compare_in_software(Pixel::RgbaF16)
}
#[test]
fn a_shader_for_one_kind_of_stream_draws_the_same_hdr10_picture() -> Result<()> {
    compare_in_software(Pixel::Rgba10Pq)
}
#[test]
fn a_shader_for_one_kind_of_stream_draws_the_same_composed_picture() -> Result<()> {
    compare_in_software(Pixel::RgbaF16Pq)
}

fn compare_on_the_card(pixel: Pixel) -> Result<()> {
    let _com = ComGuard::new()?;
    let software = Device::warp_for_test()?;
    compare(&Device::new("")?, pixel, true, Some(&software))
}

#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_shader_for_one_kind_of_stream_draws_the_same_sdr_picture() -> Result<()> {
    compare_on_the_card(Pixel::Bgra8)
}
#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_shader_for_one_kind_of_stream_draws_the_same_scrgb_picture() -> Result<()> {
    compare_on_the_card(Pixel::RgbaF16)
}
#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_shader_for_one_kind_of_stream_draws_the_same_hdr10_picture() -> Result<()> {
    compare_on_the_card(Pixel::Rgba10Pq)
}
#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_shader_for_one_kind_of_stream_draws_the_same_composed_picture() -> Result<()> {
    compare_on_the_card(Pixel::RgbaF16Pq)
}

/// Median GPU time of a conversion with the shader for every kind and with Intel's choice, A B B A.
#[test]
#[ignore = "requires an idle GPU; prints the conversion's GPU time"]
fn gpu_time_of_a_shader_for_one_kind_of_stream() -> Result<()> {
    let _com = ComGuard::new()?;
    let gpu = Device::new("")?;
    let mut intel = gpu.clone();
    intel.vendor = INTEL_VENDOR;
    for (pixel, hdr, sdr_tone_map) in [
        (Pixel::Bgra8, false, false),
        (Pixel::RgbaF16, false, true),
        (Pixel::RgbaF16, true, false),
        (Pixel::Rgba10Pq, true, false),
    ] {
        for (from, to) in [
            ([1920, 1080], [1920, 1080]),
            ([3840, 2160], [1920, 1080]),
            ([3840, 2160], [1280, 720]),
            ([2560, 1440], [1920, 1080]),
            ([1280, 720], [1920, 1080]),
        ] {
            let source = GpuImage::upload_settled(&gpu, &picture(pixel, from))?;
            let config = butterpollo_media_policy::rtsp::Negotiated {
                width: to[0],
                height: to[1],
                codec: 1,
                hdr,
                sdr_tone_map,
                ..Default::default()
            };
            let mut runs = Vec::new();
            for gpu in [&gpu, &intel, &intel, &gpu] {
                let mut converter = Converter::new(gpu, &config, (from[0], from[1], pixel))?;
                runs.push(time_conversion(gpu, || {
                    converter.convert(&source).map(drop)
                })?);
            }
            eprintln!(
                "{pixel:?} hdr {hdr} tone mapping {sdr_tone_map} {from:?} to {to:?}: every kind, own, own, every kind"
            );
            for run in runs {
                eprintln!("    {run}");
            }
        }
    }
    Ok(())
}
