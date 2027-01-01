//! Encodes a moving picture with the encoders on the CPU and decodes it with the `ffmpeg`
//! program, which reports what a client would see.
use super::*;
use std::{io::Write, process::Command, time::Instant};

fn settings(codec: Codec, width: u32, height: u32) -> Settings {
    Settings {
        backend: Backend::Software,
        codec,
        device: None,
        width,
        height,
        fps: (60, 1),
        bitrate_kbps: 10_000,
        vbv_kbits: 10_000 / 60 * 3 / 2,
        slices: 4,
        threads: 4,
        references: 5,
        ten_bit: false,
        yuv444: false,
        whole_frames: false,
        colour: Colour::BT709,
        hdr: None,
        preset: None,
        nvenc: Nvenc::default(),
        options: None,
    }
}
fn draw(encoder: &mut Encoder, s: &Settings, frame: usize) {
    let shift = if s.ten_bit { 2 } else { 0 };
    for (p, plane) in encoder.planes().unwrap().into_iter().enumerate() {
        for (y, row) in plane.data.chunks_mut(plane.stride).enumerate() {
            let value = |x: usize| match p {
                0 => 40 + ((x + frame * 8) / 16 * 23 + y / 16 * 37) % 160,
                _ => 100 + (x / 2 / 32 + y / 32 + p) % 40,
            };
            if s.ten_bit {
                for (x, sample) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    sample.copy_from_slice(&((value(x) << shift) as u16).to_ne_bytes());
                }
            } else {
                for (x, sample) in row.iter_mut().enumerate() {
                    *sample = value(x) as u8;
                }
            }
        }
    }
}
/// Every picture's packets, `(bytes, last, keyframe)`.
fn encode(encoder: &mut Encoder, number: usize, key: bool) -> Vec<(Vec<u8>, bool, bool)> {
    let mut packets = Vec::new();
    let keyframe = encoder
        .encode(number as i64, key, &mut |p| {
            packets.push((p.data.to_vec(), p.last, p.keyframe));
        })
        .unwrap();
    assert!(packets.iter().all(|p| p.2 == keyframe), "{number}");
    let last = packets.iter().position(|p| p.1);
    assert_eq!(last, Some(packets.len() - 1), "{number}");
    packets
}
/// The decoder's errors and how many pictures it saw.
fn decode(codec: Codec, stream: &[u8], name: &str) -> (String, usize, String) {
    let extension = ["h264", "hevc", "obu"][codec as usize];
    let path = std::env::temp_dir().join(format!("rl-{}-{name}.{extension}", std::process::id()));
    std::fs::File::create(&path)
        .unwrap()
        .write_all(stream)
        .unwrap();
    let run = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-err_detect", "explode", "-i"])
        .arg(&path)
        .args(["-f", "framemd5", "-"])
        .output()
        .expect("these tests need the ffmpeg program");
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_frames",
            "-read_intervals",
            "%+#1",
        ])
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    let pictures = String::from_utf8_lossy(&run.stdout)
        .lines()
        .filter(|l| !l.starts_with('#'))
        .count();
    (
        String::from_utf8_lossy(&run.stderr).into_owned(),
        pictures,
        String::from_utf8_lossy(&probe.stdout).into_owned(),
    )
}
fn stream(s: &Settings, frames: usize, name: &str) -> String {
    let mut encoder = Encoder::open(s).unwrap();
    let mut bytes = Vec::new();
    for i in 0..frames {
        draw(&mut encoder, s, i);
        let packets = encode(&mut encoder, i, i == frames / 2);
        assert_eq!(packets[0].2, i == 0 || i == frames / 2, "{name} {i}");
        bytes.extend(packets.into_iter().flat_map(|p| p.0));
    }
    let (errors, pictures, info) = decode(s.codec, &bytes, name);
    assert_eq!((errors.as_str(), pictures), ("", frames), "{name}");
    assert!(info.contains("has_b_frames=0"), "{name}: {info}");
    info
}

#[test]
fn h264_comes_in_slices_and_decodes() {
    let s = settings(Codec::H264, 640, 360);
    let mut encoder = Encoder::open(&s).unwrap();
    draw(&mut encoder, &s, 0);
    let packets = encode(&mut encoder, 0, false);
    assert_eq!(packets.len(), 4);
    // The parameter sets lead the first slice.
    assert_eq!(packets[0].0[4] & 31, 7);
    drop(encoder);
    stream(&s, 30, "h264");
    let whole = Settings {
        whole_frames: true,
        ..s.clone()
    };
    let mut encoder = Encoder::open(&whole).unwrap();
    draw(&mut encoder, &whole, 0);
    assert_eq!(encode(&mut encoder, 0, false).len(), 1);
    drop(encoder);
    stream(&whole, 10, "h264-whole");
}

#[test]
fn x264_reused_slices_match_whole_frame_nals_across_keyframes() {
    // Fixed QP keeps thread timing out of rate control. x264 can choose a
    // different Annex B prefix length when it emits each slice separately.
    let frames = |whole_frames| {
        let s = Settings {
            whole_frames,
            options: Some("qp=18".into()),
            ..settings(Codec::H264, 640, 360)
        };
        let mut encoder = Encoder::open(&s).unwrap();
        (0..12)
            .map(|i| {
                draw(&mut encoder, &s, i);
                let packets = encode(&mut encoder, i, i == 6);
                assert_eq!(packets.len(), if whole_frames { 1 } else { 4 });
                let bytes: Vec<_> = packets.into_iter().flat_map(|p| p.0).collect();
                (0..bytes.len())
                    .filter(|&j| !bytes[j..].starts_with(&[0, 0, 0, 1]))
                    .map(|j| bytes[j])
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    for (i, (sliced, whole)) in frames(false).into_iter().zip(frames(true)).enumerate() {
        assert!(sliced == whole, "NAL bytes or order changed at frame {i}");
    }
}

#[test]
fn h264_in_10_bits_and_444() {
    for (ten_bit, yuv444, format) in [
        (true, false, "pix_fmt=yuv420p10le"),
        (false, true, "pix_fmt=yuv444p\n"),
    ] {
        let s = Settings {
            ten_bit,
            yuv444,
            ..settings(Codec::H264, 640, 360)
        };
        let info = stream(&s, 10, format.trim());
        assert!(info.contains(format), "{info}");
    }
}
const HDR: Hdr = Hdr {
    primaries: [[34000, 16000], [13250, 34500], [7500, 3000]],
    white_point: [15635, 16450],
    max_luminance: 10_000_000,
    min_luminance: 50,
    max_cll: 1000,
    max_fall: 400,
};
#[test]
fn hevc_and_av1_decode_with_colour_and_hdr() {
    for codec in [Codec::Hevc, Codec::Av1] {
        let info = stream(&settings(codec, 640, 360), 20, "sdr");
        assert!(info.contains("color_space=bt709"), "{info}");
        let s = Settings {
            ten_bit: true,
            colour: Colour::BT2020_PQ,
            hdr: Some(HDR),
            ..settings(codec, 640, 360)
        };
        let info = stream(&s, 20, "hdr");
        for part in [
            "color_transfer=smpte2084",
            "color_primaries=bt2020",
            "color_space=bt2020nc",
            "max_luminance=10000000/10000",
            "max_content=1000",
        ] {
            // FFmpeg 6.1 passes no metadata on to libaom.
            if codec == Codec::Hevc || !part.starts_with("max_") {
                assert!(info.contains(part), "{codec:?} lacks {part}: {info}");
            }
        }
    }
}
#[test]
fn hevc_reuses_a_picture_across_bitrate_and_hdr_changes() {
    let s = Settings {
        ten_bit: true,
        colour: Colour::BT2020_PQ,
        hdr: Some(HDR),
        ..settings(Codec::Hevc, 640, 360)
    };
    let mut encoder = Encoder::open(&s).unwrap();
    draw(&mut encoder, &s, 0);
    assert!(encode(&mut encoder, 0, true)[0].2);
    // The worker sets the bitrate first. It can repeat the last picture
    // without calling planes() again, including on an HDR-only update.
    encoder.set_bitrate(6_000, 200).unwrap();
    encoder.set_hdr(Hdr {
        max_luminance: 9_000_000,
        max_cll: 900,
        ..HDR
    });
    assert!(encode(&mut encoder, 1, false)[0].2);
    encoder.set_hdr(Hdr {
        max_luminance: 8_000_000,
        max_cll: 800,
        ..HDR
    });
    assert!(!encode(&mut encoder, 2, false)[0].2);
    // x265 signals mastering metadata at open, so check the next restart.
    encoder.set_bitrate(5_000, 166).unwrap();
    let packets = encode(&mut encoder, 3, false);
    assert!(packets[0].2);
    let (errors, pictures, info) = decode(s.codec, &packets[0].0, "updated-hdr");
    assert_eq!((errors.as_str(), pictures), ("", 1));
    assert!(info.contains("max_luminance=8000000/10000"), "{info}");
    assert!(info.contains("max_content=800"), "{info}");
}
#[test]
fn av1_defaults_to_nine_and_honours_the_low_delay_override() {
    let mut s = Settings {
        threads: 8,
        ..settings(Codec::Av1, 512, 512)
    };
    let keyframe = |s: &Settings| {
        let mut encoder = Encoder::open(s).unwrap();
        draw(&mut encoder, s, 1);
        encode(&mut encoder, 0, true)
    };
    assert_eq!(s.preset(), Some("9"));
    let default = keyframe(&s);
    s.preset = Some("9".into());
    assert!(default == keyframe(&s));
    s.preset = Some("10".into());
    assert_eq!(s.preset(), Some("10"));
    let fast = keyframe(&s);
    assert!(default != fast);
    s.preset = Some("9".into());
    s.options = Some("aom-params=cpu-used=10".into());
    assert!(fast == keyframe(&s));
}
#[test]
fn av1_tile_rows_decode_across_the_size_boundary() {
    for (width, height) in [(512, 512), (514, 510), (1026, 578)] {
        let s = Settings {
            threads: 8,
            ..settings(Codec::Av1, width, height)
        };
        stream(&s, 6, "av1-tiles");
    }
}
#[test]
fn av1_speed_nine_decodes_with_a_shifted_keyframe() {
    let mut s = Settings {
        preset: Some("9".into()),
        ..settings(Codec::Av1, 640, 360)
    };
    // Frame 3 requests a keyframe with edges halfway between 16-pixel boundaries.
    stream(&s, 6, "av1-speed9");
    s.options = Some("aom-params=cpu-used=9".into());
    stream(&s, 6, "av1-custom");
}
#[test]
fn a_lost_picture_is_left_out_without_a_keyframe() {
    let s = settings(Codec::H264, 640, 360);
    let mut encoder = Encoder::open(&s).unwrap();
    let mut received = Vec::new();
    for i in 0..20 {
        draw(&mut encoder, &s, i);
        // Pictures 9 to 11 never arrive; the client says so before picture 12.
        if i == 12 {
            assert!(encoder.invalidate(9));
        }
        let packets = encode(&mut encoder, i, false);
        assert_eq!(packets[0].2, i == 0, "{i}");
        if !(9..12).contains(&i) {
            received.extend(packets.into_iter().flat_map(|p| p.0));
        }
    }
    let path = std::env::temp_dir().join(format!("rl-{}-lost.h264", std::process::id()));
    std::fs::write(&path, &received).unwrap();
    // Without error detection: the gap in frame numbers is expected, broken pictures are not.
    let run = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(&path)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(!errors.contains("Missing reference"), "{errors}");
    // With every kept picture gone, only a keyframe helps, and x264 makes one by itself.
    draw(&mut encoder, &s, 20);
    encoder.invalidate(0);
    assert!(encode(&mut encoder, 20, false)[0].2);
}
#[test]
fn memory_input_recovers_after_a_failed_codec_reopen() {
    let s = settings(Codec::Hevc, 640, 360);
    let mut encoder = Encoder::open(&s).unwrap();
    draw(&mut encoder, &s, 0);
    assert!(encode(&mut encoder, 0, true)[0].2);
    draw(&mut encoder, &s, 1);
    let Inner::Av(av) = encoder.inner else {
        unreachable!()
    };
    // SAFETY: this live encoder is idle. Leave it exactly as a failed reopen does.
    unsafe { ffi::rl_av_close_codec(av.as_ptr()) };
    encoder.set_bitrate(2_000, 50).unwrap();
    assert!(encode(&mut encoder, 1, false)[0].2);
}

#[test]
fn the_bitrate_changes_while_encoding() {
    for codec in [Codec::H264, Codec::Hevc] {
        let s = settings(codec, 1280, 720);
        let mut encoder = Encoder::open(&s).unwrap();
        let mut noise = 1_u32;
        let mut sizes = [0; 2];
        for i in 0..120 {
            for plane in encoder.planes().unwrap() {
                for sample in plane.data.iter_mut().step_by(3) {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *sample = (noise >> 24) as u8;
                }
            }
            if i == 60 {
                encoder.set_bitrate(2_000, 50).unwrap();
            }
            let size: usize = encode(&mut encoder, i, false)
                .iter()
                .map(|p| p.0.len())
                .sum();
            // Leave out the keyframes and the rate control's way to the new rate.
            if i % 60 >= 20 {
                sizes[i / 60] += size;
            }
        }
        assert!(sizes[1] * 2 < sizes[0], "{codec:?} {sizes:?}");
    }
}
#[test]
fn a_vaapi_encoder_opens_with_the_rate_control_and_lowest_quantizer_of_its_options() {
    unsafe extern "C" {
        fn rl_test_vaapi_options(options: *const c_char, rate_control: *mut i32) -> i32;
    }
    let open = |options: &str| {
        let options = CString::new(options).unwrap();
        let mut rate_control = 0;
        // SAFETY: the fixture owns its context, opens no device and keeps no pointer.
        let quantizer = unsafe { rl_test_vaapi_options(options.as_ptr(), &mut rate_control) };
        (quantizer, rate_control)
    };
    let (constant, variable) = (2, 3);
    assert_eq!(open("rc_mode=CBR:qmin=18"), (18, constant));
    // FFmpeg's own: no limit
    assert_eq!(open("rc_mode=CBR"), (-1, constant));
    assert_eq!(open("rc_mode=VBR"), (-1, variable));
    assert!(open("rc_mode=CBR:qmin_=18").0 < -1, "an unknown option");
}

#[test]
fn a_new_bitrate_keeps_only_a_vaapi_encoder_open_that_takes_one() {
    unsafe extern "C" {
        fn rl_test_vaapi_bitrate(patched: i32, live: i32) -> i32;
    }
    // SAFETY: the fixture owns its context and opens no device.
    let change = |patched, live| unsafe { rl_test_vaapi_bitrate(patched, live) };
    let (in_place, opened_again) = (1, 2);
    assert_eq!(change(1, 1), in_place);
    assert_eq!(
        change(1, 0),
        opened_again,
        "a rate control without a bitrate"
    );
    assert_eq!(change(0, 0), opened_again, "a distribution's FFmpeg");
}

/// A VA-API encoder at 1080p60, and what came out of it.
struct OnGpu {
    encoder: Encoder,
    codec: Codec,
    options: Option<&'static str>,
    name: String,
    stream: Vec<u8>,
    sizes: Vec<usize>,
    keyframes: Vec<usize>,
    /// The keyframes there should be.
    wanted: Vec<usize>,
}
impl OnGpu {
    fn open(codec: Codec, options: Option<&'static str>, kbps: u32) -> Self {
        let s = Settings {
            backend: Backend::Vaapi,
            device: Some(node()),
            bitrate_kbps: kbps,
            vbv_kbits: kbps / 60,
            slices: 1,
            references: 1,
            options: options.map(str::to_owned),
            ..settings(codec, 1920, 1080)
        };
        Self {
            encoder: Encoder::open(&s).unwrap(),
            codec,
            options,
            name: format!("{codec:?}-{}-{kbps}", options.unwrap_or("rc_mode=auto")),
            stream: Vec::new(),
            sizes: Vec::new(),
            keyframes: Vec::new(),
            wanted: Vec::new(),
        }
    }
    /// Pictures that no other one predicts, from flat to noisy in tiles of 64 pixels: at every
    /// quantizer some of it is left, so that the rate control finds one for each bitrate.
    fn picture(number: usize) -> &'static [u8] {
        static PICTURES: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
            let mut noise = 7_u32;
            (0..4 * 1920 * 1080)
                .map(|i| {
                    let (x, y) = (i % 1920, i / 1920 % 1080);
                    let strength = ((x / 64 * 7 + y / 64 * 13) % 16) as u32;
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    64 + (((noise >> 24) * strength * strength) >> 11) as u8
                })
                .collect()
        });
        &PICTURES[number % 4 * 1920 * 1080..][..1920 * 1080]
    }
    /// Encodes `pictures`, the first as a keyframe if `key`. Returns its number.
    fn encode(&mut self, pictures: usize, key: bool) -> usize {
        let start = self.sizes.len();
        for number in start..start + pictures {
            let mut planes = self.encoder.planes().unwrap();
            let stride = planes[0].stride;
            let rows = planes[0].data.chunks_mut(stride);
            for (row, drawn) in rows.zip(Self::picture(number).chunks(1920)) {
                row[..1920].copy_from_slice(drawn);
            }
            planes[1].data.fill(128);
            drop(planes);
            let packets = encode(&mut self.encoder, number, key && number == start);
            if packets[0].2 {
                self.keyframes.push(number);
            }
            // As the host does: some drivers leave out the temporal delimiter.
            if self.codec == Codec::Av1 && packets[0].0[0] >> 3 & 15 != 2 {
                self.stream.extend([0x12, 0]);
            }
            self.sizes.push(packets.iter().map(|p| p.0.len()).sum());
            self.stream.extend(packets.into_iter().flat_map(|p| p.0));
        }
        start
    }
    /// The bitrate from the 11th picture after `start`, in kbit/s.
    fn settled(&self, start: usize) -> f64 {
        let sizes = &self.sizes[start + 11..];
        sizes.iter().sum::<usize>() as f64 * 8. * 60. / 1000. / sizes.len() as f64
    }
    /// Encodes 120 pictures at `kbps`: without a keyframe where FFmpeg has our change, and with
    /// one for each step where it hasn't.
    fn at(&mut self, kbps: u32) {
        if !self.sizes.is_empty() {
            assert_eq!(self.encoder.live_bitrate(), PATCHED, "{}", self.name);
            self.encoder.set_bitrate(kbps, kbps / 60).unwrap();
        }
        let start = self.encode(120, false);
        if start == 0 || !PATCHED {
            self.wanted.push(start);
        }
        let name = &self.name;
        assert_eq!(self.keyframes, self.wanted, "{name} at {kbps}");
        let (first, mean) = (self.sizes[start], self.settled(start));
        let largest = self.sizes[start + 1..].iter().max().unwrap();
        println!("{name} {kbps}: {first} B, then up to {largest} B and {mean:.0} kbit/s");
        // Mesa's variable rate is less exact, also right after opening. Of HEVC at a low
        // bitrate it makes a third more.
        let allowed = match (self.options, self.codec, kbps) {
            (Some("rc_mode=VBR"), Codec::Hevc, ..10_000) => 0.4,
            (Some("rc_mode=VBR"), ..) => 0.1,
            _ => 0.03,
        };
        let off = mean / f64::from(kbps) - 1.;
        assert!(off.abs() < allowed, "{name} at {kbps}: {mean:.0}");
    }
    /// Every picture decodes without an error, on the CPU and the GPU to the same one.
    fn decodes(&self) {
        let name = &self.name;
        let extension = ["h264", "hevc", "obu"][self.codec as usize];
        let path = format!("rl-gpu-{}-{name}.{extension}", std::process::id());
        let path = std::env::temp_dir().join(path);
        std::fs::write(&path, &self.stream).unwrap();
        let checksums = |input: &[&str], output: &[&str]| {
            let run = Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-err_detect", "explode"])
                .args(input)
                .arg("-i")
                .arg(&path)
                .args(output)
                .args(["-f", "framecrc", "-"])
                .output()
                .expect("these tests need the ffmpeg program");
            let lines = String::from_utf8(run.stdout).unwrap();
            let lines = lines.lines().filter(|l| !l.starts_with('#'));
            let sums = lines.map(|l| l.rsplit(',').next().unwrap().trim().to_owned());
            (
                String::from_utf8_lossy(&run.stderr).into_owned(),
                sums.collect::<Vec<_>>(),
            )
        };
        // Fails if the GPU does not take the stream, rather than decoding on the CPU.
        let node = node();
        let on_gpu = ["-hwaccel", "vaapi", "-hwaccel_device", &node];
        let on_gpu = [&on_gpu[..], &["-hwaccel_output_format", "vaapi"]].concat();
        let (cpu, gpu) = std::thread::scope(|scope| {
            let cpu = scope.spawn(|| checksums(&[], &["-pix_fmt", "yuv420p"]));
            let gpu = checksums(&on_gpu, &["-vf", "hwdownload,format=nv12,format=yuv420p"]);
            (cpu.join().unwrap(), gpu)
        });
        std::fs::remove_file(&path).unwrap();
        for (decoder, (errors, pictures)) in [("CPU", &cpu), ("GPU", &gpu)] {
            let result = (errors.as_str(), pictures.len());
            assert_eq!(result, ("", self.sizes.len()), "{name} on the {decoder}");
        }
        assert!(cpu.1 == gpu.1, "{name}: the GPU decodes other pictures");
    }
}
fn node() -> String {
    std::env::var("RUBYLIGHT_TEST_VAAPI").expect("RUBYLIGHT_TEST_VAAPI names a render node")
}
/// Whether FFmpeg is the one of rust/tools/build_codecs_linux.sh.
const PATCHED: bool = option_env!("RUBYLIGHT_CODECS").is_some();

/// The rate controls to try.
fn modes(codec: Codec) -> &'static [Option<&'static str>] {
    let name = node();
    let card = std::path::Path::new(&name).file_name().unwrap();
    let vendor = std::path::Path::new("/sys/class/drm").join(card);
    let vendor = std::fs::read_to_string(vendor.join("device/vendor")).unwrap();
    match vendor.trim() {
        // The host's own choice. A constant rate's padding can reset the GPU in AV1.
        "0x1002" if codec == Codec::Av1 => &[Some("rc_mode=VBR")],
        "0x1002" => &[Some("rc_mode=VBR"), Some("rc_mode=CBR")],
        _ => &[None],
    }
}
/// Goes from the full bitrate to a quarter and back.
fn changes_the_bitrate_on_the_gpu(codec: Codec) {
    for options in modes(codec) {
        let mut run = OnGpu::open(codec, *options, 20_000);
        for kbps in [
            20_000, 10_000, 5_000, 15_000, 20_000, 17_000, 12_000, 12_600,
        ] {
            run.at(kbps);
        }
        // Only another buffer, and then a keyframe, which must not bring back the first bitrate.
        run.encoder.set_bitrate(12_600, 420).unwrap();
        let start = run.encode(60, false);
        if !PATCHED {
            run.wanted.push(start);
        }
        assert_eq!(run.keyframes, run.wanted, "{}: the buffer", run.name);
        let start = run.encode(120, true);
        run.wanted.push(start);
        assert_eq!(run.keyframes, run.wanted, "{}: a keyframe", run.name);
        let mean = run.settled(start);
        println!("{} after a keyframe: {mean:.0} kbit/s", run.name);
        assert!((mean / 12_600. - 1.).abs() < 0.1, "{}: {mean:.0}", run.name);
        run.decodes();
    }
}
/// Goes far above the bitrate it opened with. The header still names that one's level, and in
/// H.264 its HRD: at 80 Mbit/s all three codecs are above it, which decoders have to take.
fn climbs_above_the_first_bitrate_on_the_gpu(codec: Codec) {
    for options in modes(codec) {
        let mut run = OnGpu::open(codec, *options, 10_000);
        for kbps in [10_000, 20_000, 80_000, 10_000] {
            run.at(kbps);
        }
        run.decodes();
    }
}
/// `RUBYLIGHT_TEST_VAAPI=/dev/dri/renderD128 cargo test --release -p rubylight-linux-encode vaapi_ -- --ignored --nocapture`
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node"]
fn vaapi_conversion_made_ready_ahead_is_there_for_the_first_picture() {
    let node = std::env::var("RUBYLIGHT_TEST_VAAPI").expect("a render node");
    prepare_vulkan(Some(&node)).unwrap();
    for hdr in [false, true] {
        let took = [(); 2].map(|()| {
            let started = Instant::now();
            prepare_conversion(&node, hdr).unwrap();
            let took = started.elapsed();
            // Mesa writes its cache just after, and long before a stream has its first picture.
            std::thread::sleep(std::time::Duration::from_millis(100));
            took
        });
        println!("hdr {hdr}: translated in {:?}, then {:?}", took[0], took[1]);
        assert!(took[1] < std::time::Duration::from_millis(50), "{took:?}");
    }
}
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node"]
fn vaapi_changes_the_bitrate_of_h264() {
    changes_the_bitrate_on_the_gpu(Codec::H264);
}
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node"]
fn vaapi_changes_the_bitrate_of_hevc() {
    changes_the_bitrate_on_the_gpu(Codec::Hevc);
}
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node that encodes AV1"]
fn vaapi_changes_the_bitrate_of_av1() {
    changes_the_bitrate_on_the_gpu(Codec::Av1);
}
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node"]
fn vaapi_climbs_above_the_first_bitrate_of_h264() {
    climbs_above_the_first_bitrate_on_the_gpu(Codec::H264);
}
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node"]
fn vaapi_climbs_above_the_first_bitrate_of_hevc() {
    climbs_above_the_first_bitrate_on_the_gpu(Codec::Hevc);
}
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node that encodes AV1"]
fn vaapi_climbs_above_the_first_bitrate_of_av1() {
    climbs_above_the_first_bitrate_on_the_gpu(Codec::Av1);
}
/// Our FFmpeg too starts over where its rate control has no bitrate to change.
#[test]
#[ignore = "set RUBYLIGHT_TEST_VAAPI to a render node"]
fn vaapi_starts_over_without_a_live_bitrate() {
    let mut run = OnGpu::open(Codec::H264, Some("rc_mode=CQP"), 20_000);
    run.encode(3, false);
    assert!(!run.encoder.live_bitrate());
    run.encoder.set_bitrate(5_000, 83).unwrap();
    run.encode(3, false);
    assert_eq!(run.keyframes, [0, 3]);
    run.decodes();
}

#[test]
fn refused_settings_say_why() {
    let error = |s: &Settings| match Encoder::open(s) {
        Ok(mut e) => e.planes().err().expect("accepted").0,
        Err(e) => e.0,
    };
    let s = settings(Codec::H264, 640, 360);
    assert!(
        error(&Settings {
            width: 641,
            ..s.clone()
        })
        .contains("641x360")
    );
    assert!(
        error(&Settings {
            bitrate_kbps: 0,
            ..s.clone()
        })
        .contains("bitrate")
    );
    let preset = Some("nonsense".into());
    assert!(
        error(&Settings {
            preset,
            ..s.clone()
        })
        .contains("nonsense")
    );
    let no_aq = Settings {
        options: Some("aq-mode=0".into()),
        ..s.clone()
    };
    assert!(!Encoder::open(&no_aq).unwrap().supports_focus());
    let options = Some("nonsense=1".into());
    assert!(
        error(&Settings {
            options,
            ..s.clone()
        })
        .contains("nonsense")
    );
    let gpu = Settings {
        backend: Backend::Vaapi,
        device: Some("/nonexistent".into()),
        ..s
    };
    assert!(error(&gpu).contains("not available"), "{}", error(&gpu));
}
#[test]
fn a_panic_in_the_callback_reaches_the_caller() {
    let s = settings(Codec::H264, 640, 360);
    let mut encoder = Encoder::open(&s).unwrap();
    draw(&mut encoder, &s, 0);
    let run = std::panic::AssertUnwindSafe(|| encoder.encode(0, false, &mut |_| panic!("full")));
    assert!(std::panic::catch_unwind(run).is_err());
    assert!(encode(&mut encoder, 1, false)[0].2);
}

/// `cargo test --release -p rubylight-linux-encode -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn speed() {
    for (codec, preset, width, height) in [
        (Codec::H264, "ultrafast", 1920, 1080),
        (Codec::H264, "superfast", 1920, 1080),
        (Codec::H264, "veryfast", 1920, 1080),
        (Codec::Hevc, "ultrafast", 1920, 1080),
        (Codec::Av1, "9", 1920, 1080),
        (Codec::Av1, "10", 1920, 1080),
        (Codec::H264, "superfast", 2560, 1440),
        (Codec::H264, "superfast", 3840, 2160),
        (Codec::H264, "ultrafast", 3840, 2160),
    ] {
        let s = Settings {
            preset: Some(preset.into()),
            bitrate_kbps: 20_000,
            vbv_kbits: 500,
            ..settings(codec, width, height)
        };
        if std::env::var("RL_CODEC").is_ok_and(|only| only != format!("{codec:?}")) {
            continue;
        }
        let mut encoder = Encoder::open(&s).unwrap();
        let (mut first, mut whole) = (Vec::new(), Vec::new());
        for i in 0..100 {
            draw(&mut encoder, &s, i);
            let start = Instant::now();
            let mut at = None;
            encoder
                .encode(i as i64, false, &mut |_| {
                    at.get_or_insert_with(|| start.elapsed());
                })
                .unwrap();
            if i > 0 {
                first.push(at.unwrap().as_secs_f64() * 1e3);
                whole.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
        for v in [&mut first, &mut whole] {
            v.sort_by(f64::total_cmp);
        }
        println!(
            "{codec:?} {preset} {width}x{height}: first slice {:.2} ms, picture {:.2}, p99 {:.2}",
            first[50], whole[50], whole[97]
        );
    }
}

/// The client must see the picture of now, also with a noisy scene and one picture's bits to
/// spend: starved of them, an encoder skips everything and the stream stands still.
#[test]
fn every_codec_keeps_up_with_motion() {
    for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
        let kbps = 7400;
        let s = Settings {
            bitrate_kbps: kbps,
            vbv_kbits: kbps / 60,
            threads: 2,
            slices: 2,
            whole_frames: true,
            ..settings(codec, 1280, 720)
        };
        let (width, height) = (1280, 720);
        let mut seed = 1u32;
        let mut encoder = Encoder::open(&s).unwrap();
        let (mut stream, mut drawn) = (Vec::new(), Vec::new());
        for i in 0..40u32 {
            let mut planes = encoder.planes().unwrap();
            let stride = planes[0].stride;
            for (y, row) in planes[0].data.chunks_mut(stride).take(height).enumerate() {
                for (x, out) in row[..width].iter_mut().enumerate() {
                    let at = (x as u32 + i * 8) / 48 + y as u32 / 48;
                    *out = if y < height * 17 / 20 {
                        (60 + at % 2 * 60 + (x + y) as u32 / 20) as u8
                    } else {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        (seed >> 24) as u8
                    };
                }
            }
            drawn = planes[0]
                .data
                .chunks(stride)
                .take(height)
                .flat_map(|row| row[..width].to_vec())
                .collect();
            for plane in &mut planes[1..] {
                plane.data.fill(128);
            }
            drop(planes);
            encoder
                .encode(i64::from(i) + 1, i == 0, &mut |p| {
                    stream.extend_from_slice(p.data)
                })
                .unwrap();
        }
        let extension = ["h264", "hevc", "obu"][codec as usize];
        let path =
            std::env::temp_dir().join(format!("rl-{}-motion.{extension}", std::process::id()));
        std::fs::write(&path, &stream).unwrap();
        let run = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(&path)
            .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
            .output()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let size = width * height;
        assert_eq!(run.stdout.len(), 40 * size, "{codec:?}");
        let clean = size * 17 / 20;
        if codec == Codec::H264 {
            // Every 48-row band moves on every picture. A slice can freeze for
            // one picture and recover before the final quality check.
            let pictures = run.stdout.chunks_exact(size);
            for (i, (prev, now)) in pictures.clone().zip(pictures.skip(1)).enumerate() {
                let band = 48 * width;
                for start in (0..=clean - band).step_by(band) {
                    assert!(
                        now[start..start + band] != prev[start..start + band],
                        "H264 froze at row {} on picture {}",
                        start / width,
                        i + 2
                    );
                }
            }
        }
        let last = &run.stdout[39 * size..][..clean];
        let error: f64 = last
            .iter()
            .zip(&drawn)
            .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
            .sum();
        let psnr = 10. * (255f64.powi(2) / (error / clean as f64)).log10();
        println!("{codec:?}: {} bytes, {psnr:.1} dB", stream.len());
        assert!(psnr > 25., "{codec:?} shows an old picture: {psnr:.1} dB");
    }
}

/// What the shaders are asked to make, into a buffer or into images: BT.709 in 8 bits, 4:2:0.
fn target(width: usize, height: usize, buffer: bool) -> ffi::Settings {
    ffi::Settings {
        width: width as i32,
        height: height as i32,
        matrix: 1,
        slices: if buffer { 2 } else { 0 },
        // SAFETY: numbers and null pointers only.
        ..unsafe { std::mem::zeroed() }
    }
}
/// The planes of a picture that was converted `times` times. None without a Vulkan device.
fn converted(raw: &ffi::Settings, rgb: &[[u8; 3]], width: usize, times: i32) -> Option<Vec<u8>> {
    converted_with(raw, rgb, width, ffi::View::default(), times)
}
fn converted_with(
    raw: &ffi::Settings,
    rgb: &[[u8; 3]],
    width: usize,
    view: ffi::View,
    times: i32,
) -> Option<Vec<u8>> {
    let picture: Vec<u8> = rgb.iter().flat_map(|&[r, g, b]| [b, g, r, 0]).collect();
    let mut out = vec![0; (raw.width * raw.height) as usize * 3 * 2];
    let mut error = [0; ROOM];
    // SAFETY: a picture of that size, and room for the largest format.
    let ret = unsafe {
        ffi::rl_convert_once(
            raw,
            picture.as_ptr(),
            width as i32,
            (rgb.len() / width) as i32,
            &view,
            out.as_mut_ptr(),
            out.len(),
            times,
            error.as_mut_ptr(),
            ROOM,
        )
    };
    assert!(ret >= 0, "{}", text(&error));
    if ret > 0 {
        eprintln!("SKIPPED: there is no Vulkan device, not even one on the CPU");
    }
    (ret == 0).then_some(out)
}

mod colour;

/// The shaders that convert into a buffer and into images, on
/// whatever Vulkan device there is, also one on the CPU.
#[test]
fn the_gpu_conversion_gives_the_exact_codes() {
    for buffer in [false, true] {
        exact_codes(buffer);
    }
}
fn exact_codes(buffer: bool) {
    const WIDTH: usize = 128;
    const HEIGHT: usize = 64;
    let convert =
        |matrix, full_range: bool, ten_bit: bool, yuv444: bool, rgb: &dyn Fn(usize) -> [u8; 3]| {
            let raw = ffi::Settings {
                matrix,
                full_range: full_range.into(),
                ten_bit: ten_bit.into(),
                yuv444: yuv444.into(),
                ..target(WIDTH, HEIGHT, buffer)
            };
            let picture: Vec<_> = (0..WIDTH * HEIGHT).map(|i| rgb(i % WIDTH)).collect();
            // More than the pictures in flight at once
            let out = converted(&raw, &picture, WIDTH, 6)?;
            // Code `i` of the output
            Some(move |i: usize| match ten_bit {
                true => i32::from(u16::from_le_bytes([out[i * 2], out[i * 2 + 1]]) >> 6),
                false => i32::from(out[i]),
            })
        };
    let size = WIDTH * HEIGHT;
    // Each takes a new device; the matrices are the same for both.
    let matrices = [(1, 0.2126, 0.0722), (6, 0.299, 0.114), (9, 0.2627, 0.0593)];
    for &(matrix, red, blue) in &matrices[..if buffer { 1 } else { 3 }] {
        for (full, ten, yuv444) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            for rgb in [
                [255, 0, 0],
                [0, 255, 0],
                [0, 0, 255],
                [50, 100, 200],
                [255; 3],
                [0; 3],
            ] {
                let Some(code) = convert(matrix, full, ten, yuv444, &|_| rgb) else {
                    return;
                };
                let [r, g, b] = rgb.map(|v| f64::from(v) / 255.);
                let y = red * r + (1. - red - blue) * g + blue * b;
                let unit = if ten { 4. } else { 1. };
                let most = 256. * unit - 1.;
                let (luma, chroma, black) = if full {
                    (most, most, 0.)
                } else {
                    (219. * unit, 224. * unit, 16. * unit)
                };
                let wanted = [
                    black + luma * y,
                    128. * unit + chroma * (b - y) / (2. - 2. * blue),
                    128. * unit + chroma * (r - y) / (2. - 2. * red),
                ];
                let places = [0, size, if yuv444 { 2 * size } else { size + 1 }];
                for (place, wanted) in places.into_iter().zip(wanted) {
                    let got = f64::from(code(place));
                    assert!(
                        (got - wanted.clamp(0., most)).abs() <= 0.6,
                        "buffer {buffer} matrix {matrix} full {full} ten {ten} 444 {yuv444} {rgb:?}: {got} for {wanted}"
                    );
                }
            }
        }
    }
    // 4:2:0 samples lie on the left one of two columns: a blue edge right of column 63 gives the
    // sample on column 64 three quarters of the blue, and leaves the one on column 62 alone.
    let code = convert(1, true, false, false, &|x| {
        [0, 0, if x < 64 { 0 } else { 255 }]
    })
    .unwrap();
    let cb = |x: usize| code(size + x);
    assert_eq!((cb(62), cb(66)), (128, 255));
    assert!((222..=225).contains(&cb(64)), "{}", cb(64));
}

/// The same picture from any size, by the book: each pixel is the mean of what it covers, and the
/// 4:2:0 samples are taken from those pixels.
fn by_the_book(rgb: &[[u8; 3]], from: (usize, usize), to: (usize, usize)) -> [Vec<f64>; 3] {
    let shares = |at: usize, from: usize, to: usize| {
        let wide = from as f64 / to as f64;
        let (left, right) = (at as f64 * wide, (at + 1) as f64 * wide);
        (left as usize..(right.ceil() as usize).min(from)).map(move |x| {
            let covered = right.min((x + 1) as f64) - left.max(x as f64);
            (x, covered / wide)
        })
    };
    let pixel = |x: usize, y: usize| {
        let mut sum = [0.; 3];
        for (row, down) in shares(y, from.1, to.1) {
            for (column, across) in shares(x, from.0, to.0) {
                for (sum, v) in sum.iter_mut().zip(rgb[row * from.0 + column]) {
                    *sum += f64::from(v) / 255. * across * down;
                }
            }
        }
        sum
    };
    let small: Vec<_> = (0..to.0 * to.1)
        .map(|i| pixel(i % to.0, i / to.0))
        .collect();
    let bright = |[r, g, b]: [f64; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let luma = small.iter().map(|v| 16. + 219. * bright(*v)).collect();
    let chroma = |channel: usize, scale: f64| {
        (0..to.0 / 2 * (to.1 / 2))
            .map(|i| {
                let (x, y) = (i % (to.0 / 2) * 2, i / (to.0 / 2) * 2);
                let around = [(x.saturating_sub(1), 0.125), (x, 0.25), (x + 1, 0.125)];
                let mean: f64 = [y, y + 1]
                    .iter()
                    .flat_map(|y| around.map(|(x, share)| (small[y * to.0 + x], share)))
                    .map(|(v, share)| (v[channel] - bright(v)) * share)
                    .sum();
                128. + 224. * mean / scale
            })
            .collect()
    };
    [luma, chroma(2, 1.8556), chroma(0, 1.5748)]
}

/// A line between two samples of the desktop must not vanish, nor must it lose its colour.
#[test]
fn a_smaller_picture_shows_all_of_the_desktop() {
    const TO: (usize, usize) = (128, 64);
    let mut seed = 1u32;
    let mut noise = move || -> [u8; 3] {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed.to_le_bytes()[1..].try_into().unwrap()
    };
    // The desktop's size in halves of the stream's, and how exact the sampler can be.
    for (halves, exact) in [(2, 0.6), (4, 0.8), (6, 0.8), (3, 1.6), (5, 1.6), (9, 1.6)] {
        let from = (TO.0 * halves / 2, TO.1 * halves / 2);
        let draw = |colour: &mut dyn FnMut(usize, usize) -> [u8; 3]| -> Vec<_> {
            (0..from.0 * from.1)
                .map(|i| colour(i % from.0, i / from.0))
                .collect()
        };
        let mut pictures = vec![draw(&mut |_, _| noise())];
        for phase in 0..4 {
            match halves {
                4 => pictures.push(draw(&mut |_, y| {
                    [if (y + phase) % 4 % 3 == 0 { 255 } else { 0 }, 0, 0]
                })),
                6 => pictures.push(draw(&mut |x, _| [if x % 3 == phase { 255 } else { 0 }; 3])),
                _ => (),
            }
        }
        for picture in &pictures {
            let wanted = by_the_book(picture, from, TO);
            for buffer in [false, true] {
                let Some(out) = converted(&target(TO.0, TO.1, buffer), picture, from.0, 1) else {
                    return;
                };
                assert_codes(&out, &wanted, exact);
            }
        }
        // The pointer is part of the desktop, with lines of its own.
        let (at, size) = ([50, 7], [40, 30]);
        let pointer: Vec<[u8; 4]> = (0..size[0] * size[1])
            .map(|i| {
                let [r, g, b] = noise();
                [r, g, b, [0, 255, 128][i % 3]]
            })
            .collect();
        let grey = [90; 3];
        let desktop = draw(&mut |_, _| grey);
        let under = draw(&mut |x, y| {
            let (x, y) = (x.wrapping_sub(at[0]), y.wrapping_sub(at[1]));
            if x >= size[0] || y >= size[1] {
                return grey;
            }
            let [r, g, b, a] = pointer[y * size[0] + x];
            [r, g, b].map(|v| ((f64::from(v) - 90.) * f64::from(a) / 255. + 90.).round() as u8)
        });
        let wanted = by_the_book(&under, from, TO);
        for buffer in [false, true] {
            let cursor = ffi::Layer {
                rgba: pointer.as_ptr().cast(),
                at: at.map(|v| v as i32),
                size: size.map(|v| v as u32),
            };
            let raw = target(TO.0, TO.1, buffer);
            let view = ffi::View {
                cursor,
                ..Default::default()
            };
            let out = converted_with(&raw, &desktop, from.0, view, 1).unwrap();
            assert_codes(&out, &wanted, exact + 0.5);
        }
    }
}
/// 8-bit 4:2:0 as the encoder gets it: the brightness, then both colours in turn.
fn assert_codes(out: &[u8], [luma, cb, cr]: &[Vec<f64>; 3], exact: f64) {
    let (bright, colour) = out.split_at(luma.len());
    let pairs = (bright.iter().zip(luma))
        .chain(colour.iter().step_by(2).zip(cb))
        .chain(colour[1..].iter().step_by(2).zip(cr));
    for (at, (got, wanted)) in pairs.enumerate() {
        let off = (f64::from(*got) - wanted).abs();
        assert!(off <= exact, "code {at}: {got} for {wanted}");
    }
}

/// `cargo test --release -p rubylight-linux-encode conversion_speed -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn conversion_speed() {
    const TIMES: i32 = 400;
    let (uhd, qhd, hd, small) = ((3840, 2160), (2560, 1440), (1920, 1080), (1280, 720));
    for (from, to) in [
        (uhd, uhd),
        (uhd, qhd),
        (uhd, hd),
        (uhd, small),
        (qhd, hd),
        (hd, hd),
    ] {
        let picture: Vec<[u8; 3]> = (0..from.0 * from.1)
            .map(|i| {
                (i as u32).wrapping_mul(2654435761).to_le_bytes()[1..]
                    .try_into()
                    .unwrap()
            })
            .collect();
        for buffer in [false, true] {
            let raw = target(to.0, to.1, buffer);
            let took = |times| {
                let begun = Instant::now();
                let out = converted(&raw, &picture, from.0, times).unwrap();
                let hash = out.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
                    (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
                });
                (begun.elapsed().as_secs_f64() * 1e3, hash)
            };
            let first = took(1);
            let mut each: Vec<_> = (0..3)
                .map(|_| (took(1 + TIMES).0 - took(1).0) / f64::from(TIMES))
                .collect();
            each.sort_by(f64::total_cmp);
            println!(
                "{from:?} to {to:?}, buffer {buffer}: {:.3} ms a picture, device and first one {:.0} ms, {:016x}",
                each[1], first.0, first.1
            );
        }
    }
}

#[test]
fn nvenc_only_uses_automatic_references_when_the_card_refuses_explicit_counts() {
    unsafe extern "C" {
        fn rl_test_nvenc_refs(scenario: i32, refs: i32) -> i32;
    }
    for refs in [1, 5] {
        // SAFETY: The fake codec takes two integers and owns its entire context.
        let open = |scenario| unsafe { rl_test_nvenc_refs(scenario, refs) };
        assert_eq!(open(1), refs);
        assert!(open(2) < 0, "another missing capability");
        assert!(open(3) < 0, "allocation failure");
        assert_eq!(open(4), 0);
        assert!(open(5) < 0, "failure with the driver default");
    }
}

#[test]
fn nvenc_sets_spatial_aq_and_low_delay_keyframe_scale() {
    unsafe extern "C" {
        fn rl_test_nvenc_options(
            codec_name: *const std::ffi::c_char,
            spatial_aq: i32,
            out_saq: *mut i32,
            out_ldkfs: *mut i32,
            pipeline: i32,
        ) -> i32;
    }
    for codec in [c"h264_nvenc", c"hevc_nvenc", c"av1_nvenc"] {
        for (spatial_aq, pipeline) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (mut out_saq, mut out_ldkfs) = (-1, -1);
            // SAFETY: Static C string and valid stack locals for the fake-codec call.
            let ret = unsafe {
                rl_test_nvenc_options(
                    codec.as_ptr(),
                    spatial_aq,
                    &mut out_saq,
                    &mut out_ldkfs,
                    pipeline,
                )
            };
            assert_eq!(ret, 0, "{codec:?} spatial_aq={spatial_aq}");
            assert_eq!(
                (out_saq, out_ldkfs),
                (spatial_aq, 1),
                "{codec:?} spatial_aq={spatial_aq}"
            );
        }
    }
}

#[test]
fn nvenc_depth_preserves_all_limited_range_sdr_greys() {
    unsafe extern "C" {
        fn rl_test_nvenc_depth(name: *const std::ffi::c_char, ten_bit: i32, bad_preset: i32)
        -> i32;
    }
    let depth = |name: &std::ffi::CStr, ten, bad| {
        // SAFETY: The codec name lives through the synchronous fake open.
        unsafe { rl_test_nvenc_depth(name.as_ptr(), ten, bad) }
    };
    assert_eq!(depth(c"hevc_nvenc", 1, 0), 10);
    assert_eq!(depth(c"av1_nvenc", 1, 1), -2, "invalid preset");
    let ramp: Vec<_> = (0..256 * 16).map(|x| [x as u8; 3]).collect();
    for ten_bit in [0, 1] {
        let bits = depth(c"av1_nvenc", ten_bit, 0);
        assert_eq!(bits, if ten_bit == 0 { 8 } else { 10 });
        let raw = ffi::Settings {
            ten_bit,
            ..target(256, 16, true)
        };
        let Some(out) = converted(&raw, &ramp, 256, 1) else {
            continue;
        };
        let mut codes: Vec<_> = out
            .chunks_exact(if bits == 10 { 2 } else { 1 })
            .take(256)
            .collect();
        codes.dedup();
        assert_eq!(codes.len(), if ten_bit == 0 { 220 } else { 256 });
    }
}

#[test]
fn nvenc_retires_surfaces_only_after_the_last_reference() {
    unsafe extern "C" {
        fn rl_test_surface_retirement() -> i32;
    }
    // SAFETY: the fixture owns its pool and all AVBufferRefs.
    assert_eq!(unsafe { rl_test_surface_retirement() }, 0);
}

#[test]
fn nvenc_bounds_overlap_checks_pts_and_drains_once() {
    unsafe extern "C" {
        fn rl_test_nvenc_pipeline() -> i32;
    }
    // SAFETY: the fixture owns the fake codec and every input and output.
    assert_eq!(unsafe { rl_test_nvenc_pipeline() }, 0, "C assertion line");
}

#[test]
fn nvenc_close_drains_once_even_after_failed_flush() {
    unsafe extern "C" {
        fn rl_test_nvenc_teardown() -> i32;
    }
    // SAFETY: the fixture owns and closes each codec context.
    assert_eq!(unsafe { rl_test_nvenc_teardown() }, 0, "C assertion line");
}

#[test]
fn surface_open_failure_and_zero_frame_vaapi_close_release_the_device() {
    unsafe extern "C" {
        fn rl_test_surface_open() -> i32;
    }
    // SAFETY: fixture owns its fake devices and releases all references.
    assert_eq!(unsafe { rl_test_surface_open() }, 0);
}

#[test]
fn failed_encode_waits_for_every_busy_vulkan_input() {
    unsafe extern "C" {
        fn rl_test_conversion_wait() -> i32;
    }
    // SAFETY: fixture owns its fake fences and Vulkan dispatch table.
    assert_eq!(unsafe { rl_test_conversion_wait() }, 0);
}

#[test]
fn repeats_require_an_open_codec_and_preserve_keyframe_requests() {
    let settings = settings(Codec::Hevc, 320, 192);
    let mut encoder = Encoder::open(&settings).unwrap();
    assert!(encoder.repeat(0, false, &mut |_| {}).is_none());
    draw(&mut encoder, &settings, 0);
    encode(&mut encoder, 0, true);
    assert!(encoder.repeat(1, true, &mut |_| {}).unwrap().unwrap());
    if let Inner::Av(e) = encoder.inner {
        // SAFETY: this test has exclusive access to a live encoder.
        unsafe { ffi::rl_av_close_codec(e.as_ptr()) };
    }
    assert!(encoder.repeat(2, false, &mut |_| {}).is_none());
}

#[test]
fn a_busy_surface_is_never_repeated() {
    unsafe extern "C" {
        fn rl_test_repeat() -> i32;
    }
    // SAFETY: local fixture holding extra references to a dummy allocation.
    assert_eq!(unsafe { rl_test_repeat() }, 1);
}

#[test]
fn intel_can_cache_imports_without_requiring_dedicated_memory() {
    unsafe extern "C" {
        fn rl_import_mapping(vendor: u32) -> u32;
    }
    // SAFETY: pure mapping of the Vulkan vendor number.
    unsafe {
        assert_eq!(rl_import_mapping(0x8086), 2); // cache, with FFmpeg on ENOSYS
        assert_eq!(rl_import_mapping(0x1002), 1); // dedicated memory required
        assert_eq!(rl_import_mapping(0x10de), 1);
        assert_eq!(rl_import_mapping(0), 0); // keep FFmpeg's own import
    }
}

#[test]
fn vaapi_import_check_rejects_bad_formats_and_modifiers_before_encoding() {
    unsafe extern "C" {
        fn rl_test_check_import() -> i32;
    }
    // SAFETY: the fixture owns its descriptors and opens no device.
    assert_eq!(unsafe { rl_test_check_import() }, 1);
}

#[test]
fn vaapi_query_requires_an_encode_profile_entrypoint_and_coded_size() {
    unsafe extern "C" {
        fn rl_test_vaapi_supports() -> i32;
    }
    // SAFETY: only the fake attribute query is reached.
    assert_eq!(unsafe { rl_test_vaapi_supports() }, 1);
}

#[test]
fn vaapi_fatal_error_stops_only_its_render_node() {
    unsafe extern "C" {
        fn rl_test_two_cards() -> i32;
    }
    // SAFETY: the fixture uses synthetic node numbers and no driver.
    assert_eq!(unsafe { rl_test_two_cards() }, 1);
    assert!(Card::new(Some("/dev/dri/renderD249")).stopped());
    assert!(!Card::new(Some("/dev/dri/renderD250")).stopped());
    assert!(!Card::default().stopped());
}

#[test]
fn frame_warp_stops_an_open_worker_only_on_its_own_node() {
    // Implicit layout is refused before a device can be opened.
    let image = DmaBuf {
        width: 4,
        height: 4,
        planes: vec![DmaBufPlane {
            fd: -1,
            offset: 0,
            stride: 16,
        }],
        fourcc: 0,
        modifier: (1 << 56) - 1,
    };
    let run = |worker: &mut Warp| {
        let mut constants = [0; 16];
        constants[..4].fill(4);
        worker
            .run(&image, constants, 4, &mut [0; 16], &mut [])
            .unwrap_err()
            .to_string()
    };
    let node = "/dev/dri/renderD247";
    let mut a = Warp::open(node).unwrap();
    let mut b = Warp::open("/dev/dri/renderD248").unwrap();
    assert!(run(&mut a).contains("buffer layout"));
    Card::new(Some(node)).stop();
    assert!(run(&mut a).contains("GPU work stopped"));
    assert!(run(&mut b).contains("buffer layout"));
}

#[test]
fn sleep_retires_old_devices_but_a_fresh_failure_still_stops_the_card() {
    // The generation is process-wide. Keep cargo test's parallel workers independent.
    if std::env::var_os("RUBYLIGHT_FAKE_SLEEP_TEST").is_none() {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .env("RUBYLIGHT_FAKE_SLEEP_TEST", "1")
            .arg("sleep_retires_old_devices_but_a_fresh_failure")
            .output()
            .unwrap();
        assert!(
            run.status.success() && String::from_utf8_lossy(&run.stdout).contains("1 passed"),
            "{run:?}"
        );
        return;
    }
    unsafe extern "C" {
        fn rl_test_vulkan_lifetime() -> i32;
    }
    let old = Card::new(Some("renderD241"));
    let broken = Card::new(Some("renderD242"));
    broken.stop();
    // SAFETY: this test uses synthetic card numbers and one-byte AVBuffers.
    assert_eq!(unsafe { rl_test_vulkan_lifetime() }, 1);
    let fresh = Card::new(Some("renderD241"));
    assert!(old.stale() && old.stopped());
    assert!(!fresh.stopped());
    assert!(Card::new(Some("renderD242")).stopped());
    fresh.stop();
    assert!(Card::new(Some("renderD241")).stopped());
    assert!(!Card::new(Some("renderD243")).stopped());
}

#[test]
fn the_chosen_gpu_priority_reaches_the_worker_and_the_next_device() {
    unsafe extern "C" {
        fn rl_priority_enabled() -> i32;
        fn rl_priority_worker() -> i32;
        fn rl_test_priority_change() -> i32;
    }
    for (choice, own, worker) in [
        (GpuPriority::Automatic, 0, 1),
        (GpuPriority::Normal, 0, 0),
        (GpuPriority::High, 1, 1),
        (GpuPriority::Automatic, 0, 1),
    ] {
        set_gpu_priority(choice);
        // SAFETY: both read one number and the environment.
        let answered = unsafe { (rl_priority_enabled(), rl_priority_worker()) };
        assert_eq!(answered, (own, worker), "{choice:?}");
    }
    // SAFETY: synthetic AVBufferRefs, no driver calls or shared device slots.
    assert_eq!(unsafe { rl_test_priority_change() }, 1);
}

#[test]
fn one_device_open_covers_overlapping_launch_and_stream() {
    unsafe extern "C" {
        fn rl_test_warm_sharing(count: u32) -> i32;
    }
    let started = Instant::now();
    const COUNT: u32 = 100_000;
    // SAFETY: synthetic AVBufferRefs, no driver calls or shared device slots.
    assert_eq!(unsafe { rl_test_warm_sharing(COUNT) }, 1);
    eprintln!(
        "one fake device, {COUNT} warm acquisitions and releases, {:?} each",
        started.elapsed() / COUNT
    );
}
