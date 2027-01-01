//! The video encoder of a stream.
//!
//! The setting `amf` is VA-API on an AMD GPU, `nvenc` is NVENC and `qsv` is VA-API on an Intel
//! GPU; Automatic takes the one of the stream's GPU. `software` encodes on the CPU, and only
//! when the setting names it: a GPU encoder that cannot start is the error the stream reports.
//!
//! Each encoder has its own thread, which converts, encodes and hands over every slice as soon
//! as it is done. The stream sees it as it sees the asynchronous encoders on Windows: pictures
//! go in, an event tells of output, and the backlog says when the next picture is welcome.

mod amd;
mod check;
mod focus;
pub mod interrupted;
use butterpollo_media_policy::pyrowave::encode as framing;
mod packed;
mod picture;
mod tone;
mod worker;

use crate::{
    capture::{
        Device, GpuImage, Image,
        route::{self, Import},
    },
    overlay::Overlay,
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::Config;
pub use butterpollo_media_policy::capture_policy::picture::scale_cursor_hotspot;
pub use butterpollo_media_policy::encoded::{Encoded, NotOnThisGpu, SizeTooLarge, Unit};
use butterpollo_media_policy::{
    WarningSink, encoder_focus, encoder_policy, hdr, nvenc, rate_change::Settled,
    recorded_warnings, rtsp::Negotiated,
};
pub use check::{Rehearsed, SharedDevice, packed_amd};
use rubylight_linux_encode as native;
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use worker::{Job, Worker};

/// The visible pointer hotspot in encoded picture coordinates.
pub fn focus_cursor(image: &GpuImage, target: (u32, u32)) -> Option<(i32, i32)> {
    Some(image.pointer()?.focus((image.width, image.height), target))
}

/// Whether the settings ask for the encoder on the CPU, whose pictures it must be able to read.
pub(crate) fn software(config: &Config) -> bool {
    encoder_policy::canonical_name(config.get("encoder", "auto")) == "software"
}

fn gpu_priority(config: &Config) -> native::GpuPriority {
    match config.get("stream_gpu_priority", "auto") {
        "normal" => native::GpuPriority::Normal,
        "high" => native::GpuPriority::High,
        _ => native::GpuPriority::Automatic,
    }
}

/// Before a stream opens the graphics card. The setting is the PC's, so every stream agrees.
pub(crate) fn apply_gpu_priority(config: &Config) {
    native::set_gpu_priority(gpu_priority(config));
}

/// The optional probe owns its lease in the parent, including cancellation
/// and reaping of the child. The child has a separate address space.
pub struct ChildCheck(amd::Lease);

pub(crate) fn after_wake() {
    amd::after_wake();
}
pub use amd::CheckBusy;
impl ChildCheck {
    pub fn retired(&self) -> bool {
        self.0.stale()
    }
    pub fn pause(&self) {
        if let Some(record) = &self.0.recording {
            interrupted::child_failed(record);
        }
        self.0.pause();
    }
}
pub fn stream_vendor(config: &Config) -> Option<u32> {
    if software(config) {
        return None;
    }
    crate::capture::stream_gpu_vendor(config)
}
pub fn child_check(config: &Config) -> Result<Option<ChildCheck>> {
    if !stream_vendor(config).is_some_and(butterpollo_media_policy::encoder_gpu::is_amd) {
        return Ok(None);
    }
    let node = crate::capture::stream_node(config)?;
    let node = node.to_str().context("missing AMD render node")?;
    let Some(mut lease) = amd::enter("amf", Some(node), true)? else {
        return Ok(None);
    };
    lease.recording = interrupted::child_check(node)?;
    Ok(Some(ChildCheck(lease)))
}

/// Does `work` on a thread of its own, whose result is thrown away where nobody waits for it any more.
fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<mpsc::Receiver<Result<T>>> {
    let (done, wait) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("encoder-start".into())
        .spawn(move || {
            let _ = done.send(work());
        })?;
    Ok(wait)
}

/// An encoder that a driver still opens.
pub struct Starting(mpsc::Receiver<Result<Encoder>>);
impl Starting {
    /// None while it isn't there yet.
    pub fn finished(&self) -> Option<Result<Encoder>> {
        match self.0.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            done => Some(done.unwrap_or_else(|gone| Err(gone.into()))),
        }
    }
}

/// One picture is encoded at a time, and the next claim waits for it: it is then the newest.
const BACKLOG: usize = 1;
/// More than any stream asks for; a sick encoder must not collect pictures.
const REFUSE: usize = 3;

pub struct Encoder {
    worker: Worker,
    pipeline: bool,
    focus: focus::Control,
    backend: &'static str,
    adapter: String,
    /// The GPU its pictures come from.
    device: usize,
    /// A check reuses the device it selected, including for CPU input.
    probe: Option<Device>,
    codec: u8,
    /// The number of the next picture, which is the stream's frame number.
    next: u64,
    bitrate_kbps: u32,
    rate_millihz: u32,
    vbv_increase: u32,
    /// The host's cap on one picture, in bytes.
    cap: Option<u64>,
    slice_blocks: u8,
    references: u32,
    last_submitted: Option<Instant>,
    luminance: [f32; 2],
    overlay: Option<Overlay>,
    metadata: hdr::Metadata,
    wave: Option<Box<WaveRate>>,
    repeat: bool,
    budget_dropped: bool,
}

/// Only PyroWave buys a bitstream budget from the interval between submissions.
struct WaveRate {
    config: Negotiated,
    interval: butterpollo_media_policy::pyrowave::Interval,
    fec: u32,
}
impl WaveRate {
    fn plan(&mut self, now: Instant, repeat: bool, kbps: u32) -> framing::Plan {
        use butterpollo_media_policy::pyrowave;
        let interval = self.interval.next(now, repeat);
        let budget = pyrowave::budget_with_header_and_scheme(
            kbps,
            interval,
            self.config.packet_size,
            self.config.pyrowave_records,
            self.fec,
            self.config.min_fec,
            pyrowave::frame_header_bytes(self.config.capture_timing),
            self.config.fec_scheme(),
        );
        framing::Plan {
            budget,
            kbps,
            interval,
        }
    }
}

/// Whether the encoder gets the picture's GPU buffer: not after its GPU refused such ones.
fn takes_buffer(image: &GpuImage) -> bool {
    image.texture.maker().is_some_and(|maker| match maker {
        route::Maker::Capture => !image.gpu.through_memory(),
        route::Maker::Display => route::import(image.gpu.key(), maker) != Import::Refused,
    })
}
/// Keep AMD's original preparation and device lifetime. On Intel warm up
/// Vulkan for explicit DMA-BUF conversion alongside the launch's VA device, with the shader: its
/// translation took 0.8 of the 0.83 seconds Intel's first picture needed. The launch waits for it
/// (`wait_for_conversion`).
pub(crate) fn prepare(
    adapter: &str,
    pnp_id: &str,
    setting: &str,
    hdr: bool,
) -> Result<Option<native::Vaapi>> {
    use butterpollo_media_policy::encoder_gpu::{is_intel, is_nvidia};
    let device = Device::for_probe("", adapter, pnp_id)?;
    let backend = encoder_policy::backend(setting, device.vendor, &device.display.adapter)?;
    let node = device.render_node()?;
    crate::device_loss::DeviceLost::check(Some(node))?;
    let _launch = amd::enter(backend, Some(node), false)?;
    native::Card::new(Some(node)).set_idle(is_intel(device.vendor) || is_nvidia(device.vendor));
    if backend == "nvenc" {
        native::prepare_vulkan(Some(node))?;
        return Ok(None);
    }
    let vaapi = native::Vaapi::open(node)?;
    if is_intel(device.vendor)
        && let Err(error) = native::prepare_conversion(node, hdr)
    {
        tracing::debug!(%error, "could not prepare Vulkan conversion");
    }
    Ok(Some(vaapi))
}
/// Learn whether the encoder can use the compositor's buffer. On AMD,
/// opening a small encoder and replacing it immediately can hang VCN.
fn check_import<T>(
    backend: &str,
    device: &mut T,
    convert: impl FnOnce(&mut T) -> Result<()>,
    encode: impl FnOnce(&mut T) -> Result<()>,
) -> Result<()> {
    match backend {
        "amf" => convert(device),
        _ => encode(device),
    }
}

/// Admission is separate from the import result. A busy check can
/// delay or refuse this start, never teach capture to leave the GPU.
pub(crate) fn import_check(image: &GpuImage) -> Result<impl FnOnce() -> Result<()> + '_> {
    let backend = encoder_policy::backend("auto", image.gpu.vendor, &image.gpu.display.adapter)?;
    let node = image.gpu.render_node()?;
    crate::device_loss::DeviceLost::check(Some(node))?;
    let mut launch = amd::enter(backend, Some(node), false)?;
    let settings = native::Settings {
        backend: match backend {
            "nvenc" => native::Backend::Nvenc,
            _ => native::Backend::Vaapi,
        },
        codec: native::Codec::H264,
        device: Some(node.to_owned()),
        // As small as every encoder takes, and even.
        width: 320,
        height: 240,
        fps: (60, 1),
        bitrate_kbps: 2000,
        vbv_kbits: 2000,
        slices: 1,
        threads: 1,
        references: 1,
        ten_bit: false,
        yuv444: false,
        whole_frames: true,
        colour: native::Colour::BT709,
        hdr: None,
        preset: None,
        nvenc: native::Nvenc::default(),
        options: None,
    };
    if let Some(launch) = &mut launch {
        launch.record("import", &settings)?;
    }
    Ok(move || {
        let _launch = launch;
        let buffer = image
            .texture
            .dmabuf()?
            .context("the picture is in memory")?;
        let mut encoder = native::Encoder::open(&settings)?;
        let result = check_import(
            backend,
            &mut encoder,
            |encoder| encoder.check_import(&buffer).map_err(Into::into),
            |encoder| {
                let mut bytes = 0;
                encoder
                    .encode_dmabuf(&buffer, 0, true, &mut |packet| bytes += packet.data.len())?;
                ensure!(bytes > 0, "the encoder gave no picture");
                Ok(())
            },
        );
        if result.is_err() {
            worker::retire_failed_input(image.texture.clone(), || encoder.wait_for_inputs());
        }
        if (result.is_ok() || encoder.refused_buffer())
            && let Some(maker) = image.texture.maker()
        {
            route::learn(image.gpu.key(), maker, result.is_ok());
        }
        result
    })
}

fn encoding_threads() -> u32 {
    let threads = std::thread::available_parallelism().map_or(1, usize::from) as u32;
    // One thread per physical core, taking two logical ones each: x264 gains nothing from the
    // second, which the game and the compositor can use.
    (threads / 2).clamp(1, 8)
}

fn open(
    stream: &Negotiated,
    device: &Device,
    image: Option<&GpuImage>,
    tuning: &Config,
    warnings: &Arc<dyn WarningSink>,
    threads: u32,
) -> Result<Encoder> {
    let wave = stream.codec == 3;
    let in_software = !wave && software(tuning);
    if !in_software {
        apply_gpu_priority(tuning);
        crate::device_loss::DeviceLost::check(
            device.node.as_deref().and_then(std::path::Path::to_str),
        )?;
    }
    let backend = encoder_policy::for_stream(
        tuning.get("encoder", "auto"),
        device.vendor,
        &device.display.adapter,
        stream,
        || crate::capture::gpu_adapters(&crate::capture::gpus().unwrap_or_default()),
    )?;
    if stream.chroma_packing != 0 {
        stream.validate()?;
    }
    let (width, height) = stream.coded_size();
    let vbv_increase = vbv_increase(tuning, in_software, stream.codec);
    let rate = stream.fps_millihz().max(1000);
    let slice_blocks = if in_software && stream.codec == 0 {
        encoder_policy::slice_delivery(stream)
    } else {
        0
    };
    let mut slices = stream.slices.max(u32::from(slice_blocks)).max(1);
    if in_software {
        // Slices are what the threads share, and a picture on one core takes too long. Each
        // keeps eight rows of blocks, so that prediction across their edges is hardly missed.
        slices = slices.max(threads.min(stream.height.div_ceil(128)));
    }
    ensure!(
        !resets_the_gpu(backend, device.pci_device, stream.codec),
        "AV1 can reset the GPU on AMD Radeon 8050S/8060S with the current Mesa driver. Choose HEVC or H.264."
    );
    let (nvenc_preset, nvenc) = nvenc_choices(backend, tuning, stream)?;
    let settings = native::Settings {
        backend: match backend {
            "software" => native::Backend::Software,
            "pyrowave" => native::Backend::Vulkan,
            "nvenc" => native::Backend::Nvenc,
            _ => native::Backend::Vaapi,
        },
        codec: match stream.codec {
            0 => native::Codec::H264,
            1 => native::Codec::Hevc,
            2 => native::Codec::Av1,
            3 => native::Codec::PyroWave,
            other => bail!("unknown video codec {other}"),
        },
        device: if in_software {
            None
        } else {
            Some(device.render_node()?.to_owned())
        },
        width,
        height,
        fps: (rate, 1000),
        bitrate_kbps: stream.bitrate_kbps.max(1),
        vbv_kbits: vbv(stream.bitrate_kbps, rate, vbv_increase),
        slices,
        threads,
        // Zero means the decoder places no limit. x264 searches one picture,
        // keeping three older ones for repair after a lost packet.
        references: if backend == "software" && stream.codec == 0 && stream.references == 0 {
            4
        } else {
            stream.references.max(1)
        },
        ten_bit: stream.ten_bit(),
        yuv444: stream.yuv444,
        whole_frames: slice_blocks == 0,
        colour: colour(stream),
        hdr: (stream.hdr && !stream.hlg()).then(|| static_metadata(device.hdr_metadata())),
        preset: if in_software {
            let pixels = u64::from(width) * u64::from(height) * u64::from(rate) / 1000;
            software_preset(tuning, stream.codec, pixels).map(str::to_owned)
        } else {
            nvenc_preset
        },
        nvenc,
        options: rate_control(
            backend,
            stream.codec,
            lowest_quantizer(
                stream.bitrate_kbps,
                rate,
                u64::from(width) * u64::from(height),
                stream.hdr,
            ),
        ),
    };
    let started = Instant::now();
    let on_gpu = !in_software && image.is_some_and(takes_buffer);
    if backend == "amf" && !on_gpu && image.is_some() && device.through_memory() {
        warnings.set("encoder_memory", interrupted::messages::MEMORY);
    }
    // Here, as the stream takes a first picture that lasts this long for a stalled encoder.
    if !in_software {
        use butterpollo_media_policy::encoder_gpu::{is_intel, is_nvidia};
        native::Card::new(settings.device.as_deref())
            .set_idle(is_intel(device.vendor) || is_nvidia(device.vendor));
    }
    let ready = if on_gpu && backend == "nvenc" {
        native::prepare_vulkan(settings.device.as_deref())
    } else {
        Ok(())
    };
    let mut lease = amd::enter(backend, settings.device.as_deref(), image.is_none())?;
    if let Some(lease) = &mut lease {
        lease.record(if image.is_none() { "check" } else { "stream" }, &settings)?;
    }
    let prepared = if settings.backend == native::Backend::Vaapi && image.is_some() {
        settings
            .device
            .as_deref()
            .and_then(crate::capture::prepared::take)
    } else {
        None
    };
    let encoder = ready.and_then(|()| native::Encoder::open_prepared(&settings, prepared.as_ref()));
    let mut encoder = encoder.map_err(|error| {
        let error = anyhow::Error::new(error);
        if !in_software
            && let Some(loss) = crate::device_loss::DeviceLost::latched(settings.device.as_deref())
        {
            return error.context(loss);
        }
        match backend {
            "software" => error.context(format!(
                "the software encoder could not start with {}",
                settings.encoder_name()
            )),
            "pyrowave" => error.context(format!(
                "PyroWave could not start on {}",
                device.display.adapter
            )),
            "nvenc" => check::nvenc_failed(error, &device.display.adapter),
            "qsv" => check::qsv_failed(error, &device.display.adapter),
            _ => check::amf_failed(error, &device.display.adapter),
        }
    })?;
    if backend == "amf" && encoder.vaapi_supports() == Some(false) {
        tracing::warn!(
            codec = settings.encoder_name(),
            width,
            height,
            ten_bit = settings.ten_bit,
            "AMD VA-API reports no encoding support for this mode"
        );
        return Err(NotOnThisGpu(interrupted::messages::UNSUPPORTED.into()).into());
    }
    let pipeline = pipeline_enabled(
        backend,
        on_gpu,
        tuning,
        std::env::var("RUBYLIGHT_NVENC_PIPELINE").as_deref() == Ok("2"),
    );
    if pipeline {
        encoder.enable_nvenc_pipeline()?;
    }
    tracing::info!(
        pipeline,
        encoder = settings.encoder_name(),
        width = settings.width,
        height = settings.height,
        slices = settings.slices,
        threads = if in_software { settings.threads } else { 0 },
        preset = settings.preset().unwrap_or("default"),
        vbv_kbits = settings.vbv_kbits,
        options = settings.options.as_deref().unwrap_or("default"),
        multipass = settings.nvenc.multipass,
        split = settings.nvenc.split,
        spatial_aq = settings.nvenc.spatial_aq,
        ten_bit = settings.ten_bit,
        gpu_buffers = on_gpu,
        open_ms = started.elapsed().as_secs_f64() * 1000.,
        "video encoder opened"
    );
    let fec = tuning.pyrowave_fec_percentage().clamp(0, 255) as u32;
    Ok(Encoder {
        pipeline,
        backend,
        focus: focus::Control::new(stream, &encoder, in_software),
        wave: wave.then(|| {
            Box::new(WaveRate {
                config: stream.clone(),
                interval: framing::interval(stream),
                fec,
            })
        }),
        repeat: false,
        budget_dropped: false,
        adapter: device.display.adapter.clone(),
        device: device.key(),
        probe: image.is_none().then(|| device.clone()),
        codec: stream.codec,
        next: 1,
        bitrate_kbps: settings.bitrate_kbps,
        rate_millihz: rate,
        vbv_increase,
        cap: None,
        slice_blocks,
        references: settings.references,
        last_submitted: None,
        luminance: [device.sdr_white_nits(), 1.],
        overlay: None,
        metadata: device.hdr_metadata(),
        worker: Worker::start(
            amd::Active {
                encoder,
                lease: lease.map(Arc::new),
            },
            settings,
            stream.clone(),
            on_gpu,
            fec,
            warnings.clone(),
        )?,
    })
}
fn pipeline_enabled(backend: &str, on_gpu: bool, tuning: &Config, requested: bool) -> bool {
    requested && backend == "nvenc" && on_gpu && !lowest_latency(tuning)
}

fn lowest_latency(config: &Config) -> bool {
    butterpollo_media_policy::stream_preset::selected(config).id == "lowest_latency"
}

fn software_preset(config: &Config, codec: u8, pixels_per_second: u64) -> Option<&'static str> {
    match codec {
        // x264's usual superfast preset misses the frame deadline at 4K120.
        0 if pixels_per_second > 3840 * 2160 * 60 => Some("ultrafast"),
        // Speed 10 avoids the more expensive intra search on sharp edges.
        2 if lowest_latency(config) => Some("10"),
        _ => None,
    }
}

/// The preset, passes and split-frame encoding that the settings, or the stream preset, name for
/// NVENC, read as on Windows.
fn nvenc_choices(
    backend: &str,
    tuning: &Config,
    stream: &Negotiated,
) -> Result<(Option<String>, native::Nvenc)> {
    if backend != "nvenc" {
        return Ok((None, native::Nvenc::default()));
    }
    let tuning = nvenc::Tuning::new(tuning, stream)?;
    Ok((
        Some(format!("p{}", tuning.preset)),
        native::Nvenc {
            multipass: tuning.multipass,
            split: tuning.split,
            spatial_aq: tuning.spatial_aq,
        },
    ))
}

fn vbv_increase(config: &Config, in_software: bool, codec: u8) -> u32 {
    // At one picture's share x265 can overshoot the stream bitrate on sustained motion.
    // Two shares give rate control room to work without queuing a second picture.
    let default = if in_software && codec == 1 && !lowest_latency(config) {
        100
    } else {
        0
    };
    let increase = config.integer("nvenc_vbv_increase", default).clamp(0, 400) as u32;
    if in_software && codec == 0 {
        // With less than half a share extra, x264 repeatedly re-encodes rows to fit.
        increase.max(50)
    } else {
        increase
    }
}

/// See [`rate_control`].
const CONSTANT_RATE: &str = "rc_mode=CBR";

/// AMD's HEVC encoder keeps closer to a buffer of one picture at a constant rate. At a variable one,
/// the first picture that moves after a still scene took twelve times its share (#511), though the
/// peak is the bitrate; at a constant one VCN 5 still takes ten. What a constant rate pads still
/// pictures with, [`worker`] leaves out. In AV1 that padding hangs VCN 4, so the other codecs stay
/// at a variable rate.
///
/// The rest of that picture's size comes from its quantizer, as fine as the still picture's before
/// it. So HEVC also gets a lowest one. It holds for the whole stream: with a bitrate that changes
/// while it runs, Mesa from 24.3 on does not hand AMD's encoder a new one.
fn rate_control(backend: &str, codec: u8, lowest_quantizer: Option<u8>) -> Option<String> {
    (backend == "amf").then(|| match (codec, lowest_quantizer) {
        (1, Some(quantizer)) => format!("{CONSTANT_RATE}:qmin={quantizer}"),
        (1, None) => CONSTANT_RATE.into(),
        _ => "rc_mode=VBR".into(),
    })
}

/// How fine AMD's HEVC encoder may get in a stream with `points` coded points a picture. At 18,
/// small still text looks as it does without a limit, and the first moving picture is about half
/// as large. In HDR the same quantizer takes the colour from small text, and 12 does not: its
/// codes cover far more brightness. Where a point gets many bits, a limit would only cost
/// quality. The measurements are in `rust/PERFORMANCE.md`.
fn lowest_quantizer(kbps: u32, rate_millihz: u32, points: u64, hdr: bool) -> Option<u8> {
    let bits = f64::from(kbps) * 1e6 / f64::from(rate_millihz.max(1)) / points.max(1) as f64;
    let quantizer = 26. - 4. * (bits / 0.32).log2();
    (quantizer >= 12.).then(|| quantizer.min(if hdr { 12. } else { 18. }) as u8)
}

/// The bits one picture may take beyond the steady rate: its own share, and what the setting
/// adds.
fn vbv(kbps: u32, rate_millihz: u32, increase: u32) -> u32 {
    let share =
        u64::from(kbps) * 1000 * u64::from(100 + increase) / (100 * u64::from(rate_millihz.max(1)));
    share.clamp(1, u64::from(u32::MAX)) as u32
}
/// Whether a picture of a new size may take longer than a stalled encoder is given: Mesa translates
/// the conversion for an Intel GPU in 0.8 s. A new encoder would only wait for the same.
fn sets_up_slowly(backend: &str) -> bool {
    backend == "qsv"
}
/// Mesa hands Strix Halo's AV1 encoder an uncleared buffer of an earlier encoder in the process,
/// and its firmware follows what is in it (github.com/ideaconnect/clipra-desktop/pull/83).
fn resets_the_gpu(backend: &str, pci_device: u32, codec: u8) -> bool {
    backend == "amf" && pci_device == 0x1586 && codec == 2
}

fn colour(stream: &Negotiated) -> native::Colour {
    let mut colour = match stream.color_matrix() {
        0 => native::Colour::BT601,
        2 if stream.hlg() => native::Colour::BT2020_HLG,
        2 if stream.hdr => native::Colour::BT2020_PQ,
        2 => native::Colour {
            // SDR in wide gamut keeps BT.709's curve, as BT.2020 defines it for 10 bits.
            transfer: 14,
            ..native::Colour::BT2020_PQ
        },
        _ => native::Colour::BT709,
    };
    colour.full_range = stream.full_range();
    colour
}
fn static_metadata(metadata: hdr::Metadata) -> native::Hdr {
    native::Hdr {
        primaries: metadata.primaries,
        white_point: metadata.white,
        max_luminance: u32::from(metadata.maximum_nits) * 10_000,
        min_luminance: metadata.minimum.into(),
        max_cll: metadata.max_cll,
        max_fall: metadata.max_fall,
    }
}

impl Encoder {
    /// Whether the host works out a limit for each picture: only for an encoder that takes one.
    pub fn uses_frame_cap(&self) -> bool {
        self.adjusts()
    }
    /// Holds pictures to `bytes` where the encoder can change its buffer without starting over.
    pub fn set_frame_cap(&mut self, bytes: u64, _floor: u64) -> Option<u64> {
        if bytes > 0 && self.adjusts() {
            self.cap = Some(bytes);
        }
        self.frame_cap()
    }
    /// Not NVENC: libavcodec starts it over, with a keyframe, for any change of these limits.
    fn adjusts(&self) -> bool {
        self.backend == "software" && self.codec == 0
    }
    /// Whether the host holds pictures below their share of the rate, as on a link that lost some.
    fn capped(&self) -> bool {
        let share = u64::from(vbv(self.bitrate_kbps, self.rate_millihz, 0)) * 1000 / 8;
        self.cap.is_some_and(|cap| cap < share * 95 / 100)
    }
    fn vbv_kbits(&self) -> u32 {
        let ceiling = vbv(self.bitrate_kbps, self.rate_millihz, self.vbv_increase);
        match self.cap {
            // The host's cap is one picture's share where nothing went wrong.
            Some(_) if self.backend == "software" && self.codec == 0 && !self.capped() => ceiling,
            Some(cap) => ceiling.min((cap * 8 / 1000).clamp(1, u64::from(u32::MAX)) as u32),
            None => ceiling,
        }
    }
    pub fn frame_cap(&self) -> Option<u64> {
        self.adjusts()
            .then(|| u64::from(self.vbv_kbits()) * 1000 / 8)
    }
    /// Scene cuts are left to the encoder's own rate control.
    /// The highest bitrate for pictures that get more than the stream's own: none, as what a
    /// change for single pictures costs here is not measured.
    pub fn raise_limit(&mut self) -> Option<u32> {
        None
    }
    pub fn settles_bitrates(&self) -> bool {
        !self.adjusts() && self.wave.is_none()
    }
    pub fn settled(&self, kbps: u32) -> Option<Settled> {
        self.worker.settled(kbps)
    }
    pub fn set_raised(&mut self, _raised: bool) {}
    /// How long the colour conversion took to set up: not told apart here.
    pub fn conversion_setup(&self) -> Option<std::time::Duration> {
        None
    }
    pub fn set_cut_limit(&mut self, _bytes: u64) {}
    pub fn reencoded_cuts(&self) -> u64 {
        0
    }
    pub fn keyframes_over_cap(&self) -> u64 {
        0
    }
    pub fn keyframe_cap_scale(&self) -> f64 {
        1.
    }
    pub fn set_hdr_metadata(&mut self, metadata: hdr::Metadata) {
        self.metadata = metadata;
    }
    pub fn set_hdr_target(&mut self, _nits: u16) {}
    /// The nits of SDR white, for pictures whose curve differs from the stream's.
    pub fn set_luminance(&mut self, white_nits: f32, linear_scale: f32) {
        let limit = |value: f32, low, high, other| {
            if value.is_finite() {
                value.clamp(low, high)
            } else {
                other
            }
        };
        self.luminance = [
            limit(white_nits, 80., 1000., 100.),
            limit(linear_scale, 1., 2., 1.),
        ];
    }
    /// The loss hint delays Windows Quick Sync's optional H.264 work. VA-API,
    /// NVENC, software and PyroWave have no corresponding operation to defer.
    pub fn set_packets_lost(&mut self, _lost: impl FnOnce() -> bool) {}
    pub fn set_repeat(&mut self, repeat: bool) {
        self.repeat = repeat;
    }
    pub fn new_gpu(config: &Negotiated, image: &GpuImage) -> Result<Self> {
        Self::new_gpu_options(config, image, &Config::default())
    }
    pub fn new_gpu_options(config: &Negotiated, image: &GpuImage, tuning: &Config) -> Result<Self> {
        Self::new_gpu_reported(config, image, tuning, &recorded_warnings())
    }
    /// Like [`Self::new_gpu_options`], for a caller with other work to do. A driver that hangs costs
    /// it nothing here, and next to nothing when the encoder goes.
    pub fn start(config: &Negotiated, image: &GpuImage, tuning: &Config) -> Result<Starting> {
        let (config, image, tuning) = (config.clone(), image.clone(), tuning.clone());
        Ok(Starting(aside(move || {
            let mut encoder = Self::new_gpu_options(&config, &image, &tuning)?;
            encoder.worker.leave_behind();
            Ok(encoder)
        })?))
    }
    /// Like [`Self::start`], and waits for it no longer than `limit`.
    pub fn new_in_time(
        config: &Negotiated,
        image: &GpuImage,
        tuning: &Config,
        limit: Duration,
    ) -> Result<Self> {
        let starting = Self::start(config, image, tuning)?;
        (starting.0.recv_timeout(limit)).context("the encoder doesn't start in time")?
    }
    pub fn new_gpu_reported(
        config: &Negotiated,
        image: &GpuImage,
        tuning: &Config,
        warnings: &Arc<dyn WarningSink>,
    ) -> Result<Self> {
        Self::new_gpu_reported_with_compute(config, image, tuning, warnings, true)
    }
    pub fn new_gpu_reported_with_compute(
        config: &Negotiated,
        image: &GpuImage,
        tuning: &Config,
        warnings: &Arc<dyn WarningSink>,
        _allow_compute: bool,
    ) -> Result<Self> {
        for code in [
            "encoder_conversion",
            "encoder_frame_size",
            "encoder_intra_refresh",
            "hdr_dynamic_metadata",
        ] {
            warnings.clear(code);
        }
        let mut stream = config.clone();
        stream.sdr_tone_map = tuning.hdr_sdr_tone_map();
        open(
            &stream,
            &image.gpu,
            Some(image),
            tuning,
            warnings,
            encoding_threads(),
        )
    }
    /// Gives the picture to the encoder's thread and returns what is done already.
    pub fn encode_gpu(
        &mut self,
        image: &GpuImage,
        idr: bool,
        bitrate: u32,
    ) -> Result<Vec<Encoded>> {
        let mut output = Vec::new();
        self.encode_gpu_into(image, idr, bitrate, &mut output)?;
        Ok(output)
    }

    /// Append completed units in delivery order. Discard new units on failure.
    pub fn encode_gpu_into(
        &mut self,
        image: &GpuImage,
        idr: bool,
        bitrate: u32,
        output: &mut Vec<Encoded>,
    ) -> Result<()> {
        if let Some(loss) = self.device_removed() {
            return Err(loss.into());
        }
        if bitrate > 0 {
            self.bitrate_kbps = bitrate;
        }
        if self.worker.backlog() < if self.pipeline { 2 } else { REFUSE } {
            let now = Instant::now();
            let repeat = std::mem::take(&mut self.repeat);
            let plan = self
                .wave
                .as_mut()
                .map(|rate| rate.plan(now, repeat, self.bitrate_kbps));
            if plan.is_some_and(|plan| plan.budget < 16) {
                self.last_submitted = Some(now);
                self.budget_dropped = true;
                return self.poll_into(output);
            }
            self.worker.submit(Job {
                focus: self.focus.request,
                plan,
                repeat,
                image: image.clone(),
                number: self.next,
                idr,
                kbps: self.bitrate_kbps,
                vbv_kbits: self.vbv_kbits(),
                cap: self.frame_cap(),
                target: self.cap,
                white_nits: self.luminance[0],
                metadata: static_metadata(self.metadata),
                overlay: self.overlay.clone(),
                submitted: now,
            });
            self.next += 1;
            self.last_submitted = Some(now);
        }
        self.poll_into(output)
    }
    /// Host-memory frames use the CPU converter.
    pub fn converts_on_compute(&self) -> bool {
        self.worker.on_gpu()
    }
    pub fn compute_fell_back(&self) -> bool {
        false
    }
    pub fn accepts_gpu_device(&self, image: &GpuImage) -> bool {
        self.matches_capture_device(image)
            && if self.backend == "software" {
                image.texture.readable()
            } else {
                self.worker.on_gpu() == takes_buffer(image)
                    && (self.worker.on_gpu() || image.texture.readable())
            }
    }
    pub fn matches_capture_device(&self, image: &GpuImage) -> bool {
        self.device == image.gpu.key()
    }
    pub fn pending(&self) -> bool {
        self.worker.pending()
    }
    pub fn output_event(&self) -> Option<&crate::timing::Signal> {
        self.worker.arm();
        Some(self.worker.signal())
    }
    pub fn output_held(&self) -> bool {
        false
    }
    pub fn poll_blocks(&self) -> bool {
        false
    }
    pub fn last_submitted(&self) -> Option<Instant> {
        self.last_submitted
    }
    pub fn take_dropped(&mut self) -> bool {
        std::mem::take(&mut self.budget_dropped)
    }
    pub fn keep_device(&self, owner: &mut Option<native::VideoSession>) {
        if self.backend != "software" {
            self.worker.card().follow(owner);
        }
    }

    pub fn backlog(&self) -> usize {
        self.worker.backlog()
    }
    pub fn backlog_limit(&self) -> usize {
        if self.pipeline { 2 } else { BACKLOG }
    }
    pub fn recovery_backlog_limit(&self) -> usize {
        self.backlog_limit()
    }
    pub fn recovery_lead(&self) -> Option<std::time::Duration> {
        None
    }
    /// Whether the oldest picture is still on its way through the encoder's own work, not lost in
    /// a driver. The CPU is only slow with it: a new encoder would start the same picture over.
    /// So would one while the compositor still draws the picture, or while Intel's driver
    /// translates the conversion for the first picture of a size.
    pub fn input_pending(&self) -> bool {
        self.worker.drawing()
            || match self.backend {
                "software" => self.worker.backlog() > 0,
                backend => sets_up_slowly(backend) && self.worker.setting_up(),
            }
    }
    pub fn log_stall(&self) {
        tracing::warn!(
            backend = self.backend,
            in_flight = self.worker.backlog(),
            next_frame = self.next,
            last_submitted_ms = ?self.last_submitted.map(|at| at.elapsed().as_millis()),
            "the encoder does not answer"
        );
    }
    pub fn pause_amd(&self) {
        if let Some(amd) = self.worker.amd() {
            amd.pause();
        }
    }
    pub fn device_removed(&self) -> Option<crate::device_loss::DeviceLost> {
        if self.backend == "software" {
            None
        } else if self.worker.amd().is_some_and(amd::Lease::paused) {
            Some(crate::device_loss::DeviceLost::AMD_TIMEOUT)
        } else {
            self.worker.native_loss()
        }
    }
    pub fn adapter(&self) -> Option<&str> {
        Some(if self.backend == "software" {
            "the CPU"
        } else {
            &self.adapter
        })
    }
    pub fn capability(&self, _name: &str) -> Option<i64> {
        None
    }
    pub fn backend(&self) -> &'static str {
        self.backend
    }
    pub fn supports_invalidation(&self) -> bool {
        self.backend == "software" && self.codec == 0 && self.references > 1
    }
    /// Goes on without the pictures from `first`, if one before it can still be referred to.
    pub fn invalidate_ref_frames(&mut self, first: u64, _last: u64) -> bool {
        let applies = self.supports_invalidation()
            && first > 0
            && first < self.next
            && self.next - first < u64::from(self.references);
        if applies {
            self.worker.invalidate(first);
        }
        applies
    }
    pub fn acknowledge_references(&mut self, _repair: &butterpollo_media_policy::ltr::Repair) {}
    pub fn needs_recovery_confirmation(&self) -> bool {
        false
    }
    pub fn poll(&mut self) -> Result<Vec<Encoded>> {
        self.worker.take()
    }
    pub fn poll_into(&mut self, output: &mut Vec<Encoded>) -> Result<()> {
        self.worker.take_into(output)
    }
    /// Waits for the pictures still on their way.
    pub fn finish(&mut self) -> Result<Vec<Encoded>> {
        self.worker.finish()
    }
    pub fn slice_delivery(&self) -> u8 {
        if self.worker.joined() {
            0
        } else {
            self.slice_blocks
        }
    }
    pub fn join_slices(&mut self) {
        self.worker.join_slices();
    }
    pub fn set_next_frame(&mut self, frame: u64) {
        self.next = frame.max(1);
    }
    pub fn new(config: &Negotiated, display: &str) -> Result<Self> {
        Self::new_options(config, display, &Config::default())
    }
    /// For pictures on the CPU, such as the codec probe's, which [`Self::encode`] waits for.
    pub fn new_options(config: &Negotiated, display: &str, tuning: &Config) -> Result<Self> {
        Self::new_checking(config, display, tuning, &mut SharedDevice::default())
    }
    pub fn new_checking(
        config: &Negotiated,
        display: &str,
        tuning: &Config,
        shared: &mut SharedDevice,
    ) -> Result<Self> {
        let device = shared.open(display, tuning)?;
        open(
            config,
            device,
            None,
            tuning,
            &recorded_warnings(),
            encoding_threads(),
        )
    }
    pub fn encode(&mut self, image: &Image, idr: bool, bitrate: u32) -> Result<Vec<Encoded>> {
        ensure!(
            self.overlay.is_none(),
            "the couch menu is only drawn into captured pictures"
        );
        let device = self
            .probe
            .as_ref()
            .context("this encoder takes captured pictures")?;
        let picture = GpuImage::upload(device, image)?;
        let mut done = self.encode_gpu(&picture, idr, bitrate)?;
        // Probes count the pictures they give, not the time an encoder takes for one.
        done.extend(self.finish()?);
        Ok(done)
    }
}
impl Encoder {
    /// Draws the couch menu's panel into the next pictures, or stops.
    pub fn set_overlay(&mut self, overlay: Option<Overlay>) {
        self.overlay = overlay;
    }
    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }
}
#[cfg(test)]
mod tests;
