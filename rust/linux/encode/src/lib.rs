//! Video encoders for a low-latency stream on Linux.
//!
//! H.264 on the CPU uses libx264 directly: it hands over each slice as soon as it is done,
//! changes its bitrate in place and leaves lost pictures out as references. PyroWave runs
//! directly on Vulkan through its optional 1.x SDK. The remaining video encoding
//! goes through FFmpeg's libavcodec: VA-API (AMD, Intel), NVENC, and
//! x265 and libaom on the CPU.
//!
//! One picture goes in and its bitstream comes out before the call returns; no encoder here
//! may hold pictures back. Which encoder a stream uses is the caller's decision: a failure to
//! open is an error, never a switch to another one.
#![cfg(target_os = "linux")]

pub mod audio;
mod ffi;
mod probe;
mod qp;
pub use probe::Probe;
pub use qp::QpReader;
mod warp;
pub use warp::Warp;
#[cfg(test)]
mod tests;

use std::{
    ffi::{CStr, CString, c_char, c_void},
    fmt, ptr,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    PyroWave,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// libx264, x265 or libaom.
    Software,
    Vaapi,
    Nvenc,
    Vulkan,
}
/// Colour as ITU-T H.273 numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colour {
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
    pub full_range: bool,
}
impl Colour {
    pub const BT709: Self = Self::limited(1, 1, 1);
    pub const BT601: Self = Self::limited(6, 6, 6);
    pub const BT2020_PQ: Self = Self::limited(9, 16, 9);
    pub const BT2020_HLG: Self = Self::limited(9, 18, 9);
    const fn limited(primaries: u8, transfer: u8, matrix: u8) -> Self {
        Self {
            primaries,
            transfer,
            matrix,
            full_range: false,
        }
    }
}
/// HDR10 static metadata in the units the bitstream has.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Hdr {
    /// Red, green, blue, in 0.00002.
    pub primaries: [[u16; 2]; 3],
    pub white_point: [u16; 2],
    /// In 0.0001 nits.
    pub max_luminance: u32,
    pub min_luminance: u32,
    pub max_cll: u16,
    pub max_fall: u16,
}
/// NVENC's choices between time and quality, as the numbers of its interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nvenc {
    /// 0: one pass, 1: a first one at a quarter of the size, 2: at the full size. Not for AV1.
    pub multipass: u32,
    /// 0: the driver decides, 1: split over the GPU's encoders, 2 to 4: into so many strips,
    /// 15: never.
    pub split: u32,
    /// Spatial adaptive quantization; enabled in balanced/reference and off in lowest latency.
    pub spatial_aq: bool,
}

impl Default for Nvenc {
    fn default() -> Self {
        Self {
            multipass: 1,
            split: 0,
            spatial_aq: true,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Settings {
    pub backend: Backend,
    pub codec: Codec,
    /// The GPU's render node, such as `/dev/dri/renderD128`.
    pub device: Option<String>,
    pub width: u32,
    pub height: u32,
    /// The rate as a fraction.
    pub fps: (u32, u32),
    pub bitrate_kbps: u32,
    /// How much one burst may take: about one frame's share for low latency.
    pub vbv_kbits: u32,
    /// The fewest slices the client asked for.
    pub slices: u32,
    /// For the encoders on the CPU.
    pub threads: u32,
    /// How many pictures the client keeps.
    pub references: u32,
    /// Storage depth of converted input planes.
    pub ten_bit: bool,
    pub yuv444: bool,
    /// One packet per picture, even where slices could go out earlier.
    pub whole_frames: bool,
    pub colour: Colour,
    pub hdr: Option<Hdr>,
    pub preset: Option<String>,
    pub nvenc: Nvenc,
    /// `key=value:key=value`, set last.
    pub options: Option<String>,
}
impl Settings {
    /// What the encoder takes from memory: luma plus one plane of pairs, or three planes.
    /// Samples of 10 bits are in the low bits, except on a GPU, where they occupy the high bits.
    pub fn interleaved_chroma(&self) -> bool {
        !self.yuv444
            && self.codec != Codec::PyroWave
            && !(self.backend == Backend::Software && self.codec != Codec::H264)
    }
    /// The preset sent to the encoder, including defaults chosen here.
    pub fn preset(&self) -> Option<&str> {
        self.preset.as_deref().or(match (self.backend, self.codec) {
            (Backend::Software, Codec::H264) => Some("superfast"),
            (Backend::Software, Codec::Av1) => Some("9"),
            _ => None,
        })
    }
    /// FFmpeg's name of the encoder.
    pub fn encoder_name(&self) -> &'static str {
        match (self.backend, self.codec) {
            (_, Codec::PyroWave) | (Backend::Vulkan, _) => "pyrowave",
            (Backend::Software, Codec::H264) => "libx264",
            (Backend::Software, Codec::Hevc) => "libx265",
            (Backend::Software, Codec::Av1) => "libaom-av1",
            (Backend::Vaapi, Codec::H264) => "h264_vaapi",
            (Backend::Vaapi, Codec::Hevc) => "hevc_vaapi",
            (Backend::Vaapi, Codec::Av1) => "av1_vaapi",
            (Backend::Nvenc, Codec::H264) => "h264_nvenc",
            (Backend::Nvenc, Codec::Hevc) => "hevc_nvenc",
            (Backend::Nvenc, Codec::Av1) => "av1_nvenc",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

/// A plane of the encoder's own input picture.
pub struct Plane<'a> {
    pub data: &'a mut [u8],
    pub stride: usize,
}
/// A completed picture in GPU memory. The caller acquires its producer fence
/// and keeps the descriptors and pixels valid until the encoder is done.
#[derive(Clone, Debug)]
pub struct DmaBuf {
    pub planes: Vec<DmaBufPlane>,
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub modifier: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct DmaBufPlane {
    pub fd: std::os::fd::RawFd,
    pub offset: u32,
    pub stride: u32,
}
/// Straight-alpha sRGB pixels to place over a GPU picture.
pub struct Layer<'a> {
    pub at: [i32; 2],
    pub size: [u32; 2],
    pub rgba: &'a [u8],
}
/// Colours, letterboxing and optional overlays for the RGB-to-YUV pass.
#[derive(Default)]
pub struct View<'a> {
    pub active: [u32; 4],
    /// For packed 4:4:4, the negotiated version and the unpadded extent.
    pub packing: u8,
    pub visible: [u32; 2],
    pub white_nits: f32,
    pub source_pq: bool,
    /// Display peak in nits for Method B, or zero to keep tone mapping off.
    pub tone_map_peak: u16,
    pub cursor: Option<Layer<'a>>,
    pub menu: Option<Layer<'a>>,
    pub menu_scale: u32,
    pub revision: u64,
}
impl View<'_> {
    fn raw(&self) -> Result<ffi::View, Error> {
        fn layer(value: &Option<Layer<'_>>) -> Result<ffi::Layer, Error> {
            let Some(layer) = value else {
                return Ok(ffi::Layer::default());
            };
            let [w, h] = layer.size;
            if w == 0
                || h == 0
                || w > 16384
                || h > 16384
                || layer.rgba.len() != w as usize * h as usize * 4
            {
                return Err(Error("invalid RGBA overlay".into()));
            }
            Ok(ffi::Layer {
                rgba: layer.rgba.as_ptr(),
                at: layer.at,
                size: layer.size,
            })
        }
        Ok(ffi::View {
            active: self.active,
            white_nits: self.white_nits,
            source_pq: self.source_pq.into(),
            tone_map_peak: self.tone_map_peak.into(),
            scale: self.menu_scale.max(1),
            cursor: layer(&self.cursor)?,
            menu: layer(&self.menu)?,
            revision: self.revision,
            packing: self.packing.into(),
            visible: self.visible,
        })
    }
}

/// A piece of a picture's bitstream: slices in order, or all of it.
#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    pub data: &'a [u8],
    pub last: bool,
    pub keyframe: bool,
}

enum Inner {
    X264(ptr::NonNull<ffi::X264>),
    Av(ptr::NonNull<ffi::Av>),
}
/// One span in the SDK's packetization, matching pyrowave_packet in the 1.x C header.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct WavePacket {
    pub offset: usize,
    pub size: usize,
}

pub struct Encoder {
    inner: Inner,
    packets: Vec<WavePacket>,
    height: usize,
    yuv444: bool,
    /// The next picture must be a keyframe.
    restart: bool,
    refused: bool,
}
// SAFETY: neither library ties an encoder to a thread, and `&mut self` keeps calls apart.
unsafe impl Send for Encoder {}

const ROOM: usize = 512;
fn text(error: &[c_char; ROOM]) -> Error {
    // SAFETY: snprintf ends the text, and it is all zeros before.
    let text = unsafe { CStr::from_ptr(error.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    Error(if text.is_empty() {
        "out of memory".into()
    } else {
        text
    })
}

/// Calls a Rust closure from the encoder's threads, one at a time.
struct Sink<'a> {
    emit: &'a mut (dyn FnMut(Packet<'_>) + Send),
    panic: Option<Box<dyn std::any::Any + Send>>,
}
unsafe extern "C" fn emit(context: *mut c_void, piece: *const ffi::Piece) {
    // SAFETY: `encode` passes its sink and waits; the C side calls under a lock.
    let (sink, piece) = unsafe { (&mut *context.cast::<Sink<'_>>(), &*piece) };
    if sink.panic.is_some() {
        return;
    }
    let packet = Packet {
        // SAFETY: valid for the length of the call.
        data: unsafe { std::slice::from_raw_parts(piece.data, piece.size) },
        last: piece.last != 0,
        keyframe: piece.keyframe != 0,
    };
    let call = std::panic::AssertUnwindSafe(|| (sink.emit)(packet));
    if let Err(panic) = std::panic::catch_unwind(call) {
        sink.panic = Some(panic);
    }
}

/// A native I/O failure is terminal for this render node until restart.
/// The index is resolved once, before the worker starts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Card(u32);

impl Default for Card {
    fn default() -> Self {
        Self::new(None)
    }
}

/// Retains the shared device through rebuilds, even when no encoder is open.
pub struct VideoSession(Card);
impl Drop for VideoSession {
    fn drop(&mut self) {
        // SAFETY: exactly one matching start per session.
        unsafe { ffi::rl_gpu_session(self.0.0, 0) }
    }
}

impl Card {
    pub fn set_idle(self, enable: bool) {
        // SAFETY: this is a token from the native parser.
        unsafe { ffi::rl_gpu_set_idle(self.0, enable.into()) }
    }
    pub fn follow(self, owner: &mut Option<VideoSession>) {
        if owner.as_ref().is_some_and(|session| session.0 == self) {
            return;
        }
        // SAFETY: the matching end is owned by VideoSession.
        unsafe { ffi::rl_gpu_session(self.0, 1) }
        *owner = Some(VideoSession(self));
    }
    pub fn new(node: Option<&str>) -> Self {
        let path = node.and_then(|path| CString::new(path).ok());
        // SAFETY: the name remains valid while the native parser reads it.
        Self(unsafe { ffi::rl_gpu_node(path.as_ref().map_or(ptr::null(), |s| s.as_ptr())) })
    }
    /// Retire the devices owned by the previous login power cycle.
    pub fn power_changed(preparing: bool) {
        // SAFETY: updates only the atomic power state.
        unsafe { ffi::rl_gpu_sleep(preparing.into()) };
    }
    pub fn stale(self) -> bool {
        // SAFETY: the card token carries its opening generation.
        unsafe { ffi::rl_gpu_stale(self.0) != 0 }
    }
    pub fn stop(self) {
        // SAFETY: only the native parser or the default slot can construct a card.
        unsafe { ffi::rl_gpu_fail(self.0) }
    }
    pub fn stopped(self) -> bool {
        // SAFETY: the index is valid for the lifetime of the process.
        unsafe { ffi::rl_gpu_failed(self.0) != 0 }
    }
    pub fn any_stopped() -> bool {
        // SAFETY: reads only the native summary flag.
        unsafe { ffi::rl_gpu_any_failed() != 0 }
    }
}

/// Whose work the graphics card does first. `RUBYLIGHT_GPU_PRIORITY` overrides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum GpuPriority {
    /// PyroWave goes before the game, in a worker of its own.
    Automatic,
    Normal,
    /// The host's own Vulkan work as well, where the driver allows it.
    High,
}

/// Counts for every encoder and device opened from here on.
pub fn set_gpu_priority(priority: GpuPriority) {
    // SAFETY: stores one number.
    unsafe { ffi::rl_priority_set(priority as i32) }
}

/// Prepare conversion before the first picture. Idle devices stay warm for quick reconnects.
pub fn prepare_vulkan(device: Option<&str>) -> Result<(), Error> {
    let device = device
        .map(CString::new)
        .transpose()
        .map_err(|_| Error("a setting contains a zero byte".into()))?;
    let mut error = [0; ROOM];
    let pointer = device.as_ref().map_or(ptr::null(), |t| t.as_ptr());
    // SAFETY: the string lives through the call, which copies what it keeps.
    match unsafe { ffi::rl_av_prepare(pointer, error.as_mut_ptr(), ROOM) } {
        0.. => Ok(()),
        _ => Err(text(&error)),
    }
}

/// [`prepare_vulkan`], and has the driver translate the colour conversion of an SDR or `hdr`
/// stream, which the first picture would wait for otherwise.
pub fn prepare_conversion(node: &str, hdr: bool) -> Result<(), Error> {
    let node = CString::new(node).map_err(|_| Error("invalid render node".into()))?;
    let mut error = [0; ROOM];
    // SAFETY: the string and the error output live through the call.
    match unsafe {
        ffi::rl_av_prepare_conversion(node.as_ptr(), hdr.into(), error.as_mut_ptr(), ROOM)
    } {
        0.. => Ok(()),
        _ => Err(text(&error)),
    }
}

/// A pre-opened VA display on a single render node. The encoder takes its own FFmpeg
/// reference, so ending a launch never invalidates a live encoder.
pub struct Vaapi {
    node: String,
    identity: (u64, u64, u64),
    device: ptr::NonNull<c_void>,
}
// SAFETY: FFmpeg buffer references are thread safe and this owner moves between threads.
unsafe impl Send for Vaapi {}
impl Vaapi {
    fn identity(node: &str) -> Result<(u64, u64, u64), Error> {
        use std::os::unix::fs::MetadataExt;
        let file = std::fs::metadata(node).map_err(|error| Error(format!("{node}: {error}")))?;
        Ok((file.dev(), file.rdev(), file.ino()))
    }
    pub fn open(node: &str) -> Result<Self, Error> {
        let identity = Self::identity(node)?;
        let c_node = CString::new(node).map_err(|_| Error("invalid render node".into()))?;
        let mut error = [0; ROOM];
        // SAFETY: the string and error output are live through the call.
        let device = unsafe { ffi::rl_vaapi_open(c_node.as_ptr(), error.as_mut_ptr(), ROOM) };
        Ok(Self {
            node: node.to_owned(),
            identity,
            device: ptr::NonNull::new(device).ok_or_else(|| text(&error))?,
        })
    }
    /// A check of the packed surface, before PLAY. Unknown size
    /// limits leave the result of the startup codec check in force.
    pub fn packed(&self, av1: bool, ten_bit: bool, size: (u32, u32)) -> bool {
        let (Ok(w), Ok(h)) = (i32::try_from(size.0), i32::try_from(size.1)) else {
            return false;
        };
        // SAFETY: this display owns the VA device until after the query.
        unsafe { ffi::rl_vaapi_packed(self.device.as_ptr(), av1.into(), ten_bit.into(), w, h) != 0 }
    }
    pub fn node(&self) -> &str {
        &self.node
    }
}
impl Drop for Vaapi {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of the handle returned by rl_vaapi_open.
        unsafe { ffi::rl_vaapi_close(self.device.as_ptr()) };
    }
}

impl Encoder {
    /// Starts the encoder, or on a GPU its device: with GPU buffers the encoder itself starts
    /// with the first one.
    pub fn open(settings: &Settings) -> Result<Self, Error> {
        Self::open_prepared(settings, None)
    }
    /// Reuse a prepared VA display only if the settings still name this exact GPU.
    pub fn open_prepared(settings: &Settings, vaapi: Option<&Vaapi>) -> Result<Self, Error> {
        let s = settings;
        if (s.codec == Codec::PyroWave) != (s.backend == Backend::Vulkan) {
            return Err(Error(
                "PyroWave and the Vulkan encoder belong together".into(),
            ));
        }
        let vaapi = vaapi
            .filter(|gpu| {
                s.backend == Backend::Vaapi
                    && s.device.as_deref() == Some(gpu.node())
                    && Vaapi::identity(gpu.node()).ok() == Some(gpu.identity)
            })
            .map_or(ptr::null_mut(), |gpu| gpu.device.as_ptr());
        let odd = !s.yuv444 && !(s.width.is_multiple_of(2) && s.height.is_multiple_of(2));
        if s.width == 0 || s.height == 0 || s.width > 16384 || s.height > 16384 || odd {
            return Err(Error(format!("{}x{} cannot be encoded", s.width, s.height)));
        }
        if s.fps.0 == 0 || s.fps.1 == 0 || s.bitrate_kbps == 0 || s.vbv_kbits == 0 {
            return Err(Error("the rate and the bitrate must not be 0".into()));
        }
        let c = |value: Option<&str>| {
            value
                .map(CString::new)
                .transpose()
                .map_err(|_| Error("a setting contains a zero byte".into()))
        };
        let codec = c(Some(s.encoder_name()))?;
        let device = c(s.device.as_deref())?;
        let software_h264 = s.backend == Backend::Software && s.codec == Codec::H264;
        let preset = c(s.preset())?;
        let options = c(s.options.as_deref())?;
        let pointer = |text: &Option<CString>| text.as_ref().map_or(ptr::null(), |t| t.as_ptr());
        let int = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
        let raw = ffi::Settings {
            codec: pointer(&codec),
            device: pointer(&device),
            preset: pointer(&preset),
            options: pointer(&options),
            width: int(s.width),
            height: int(s.height),
            fps_num: int(s.fps.0),
            fps_den: int(s.fps.1),
            // Both are multiplied by 1000 into 32 bits on the way.
            bitrate_kbps: int(s.bitrate_kbps.min(2_000_000)),
            vbv_kbits: int(s.vbv_kbits.min(2_000_000)),
            slices: int(s.slices.clamp(1, 32)),
            threads: int(s.threads.clamp(1, 32)),
            references: int(s.references.clamp(1, 16)),
            ten_bit: s.ten_bit.into(),
            yuv444: s.yuv444.into(),
            whole_frames: s.whole_frames.into(),
            multipass: int(s.nvenc.multipass),
            split: int(s.nvenc.split),
            spatial_aq: s.nvenc.spatial_aq.into(),
            reserved: 0,
            primaries: s.colour.primaries.into(),
            transfer: s.colour.transfer.into(),
            matrix: s.colour.matrix.into(),
            full_range: s.colour.full_range.into(),
            hdr: s.hdr.is_some().into(),
            metadata: s.hdr.unwrap_or_default(),
        };
        let mut error = [0; ROOM];
        // SAFETY: the strings live through the call, and the C side copies what it keeps.
        let inner = unsafe {
            if software_h264 {
                ptr::NonNull::new(ffi::rl_x264_open(&raw, error.as_mut_ptr(), ROOM))
                    .map(Inner::X264)
            } else {
                ptr::NonNull::new(ffi::rl_av_open(&raw, vaapi, error.as_mut_ptr(), ROOM))
                    .map(Inner::Av)
            }
        };
        Ok(Self {
            inner: inner.ok_or_else(|| text(&error))?,
            packets: Vec::new(),
            height: s.height as usize,
            yuv444: s.yuv444,
            restart: true,
            refused: false,
        })
    }

    /// The input picture to draw into before [`Self::encode`]. Its content is undefined.
    pub fn planes(&mut self) -> Result<Vec<Plane<'_>>, Error> {
        let mut raw = [ffi::Plane {
            data: ptr::null_mut(),
            stride: 0,
        }; 3];
        let mut error = [0; ROOM];
        // SAFETY: room for three planes.
        let count = unsafe {
            match &self.inner {
                Inner::X264(e) => ffi::rl_x264_planes(e.as_ptr(), raw.as_mut_ptr()),
                Inner::Av(e) => {
                    ffi::rl_av_planes(e.as_ptr(), raw.as_mut_ptr(), error.as_mut_ptr(), ROOM)
                }
            }
        };
        let Ok(count) = usize::try_from(count) else {
            return Err(text(&error));
        };
        let (height, yuv444) = (self.height, self.yuv444);
        Ok(raw[..count]
            .iter()
            .enumerate()
            .map(|(i, plane)| {
                let rows = if i == 0 || yuv444 { height } else { height / 2 };
                let stride = plane.stride as usize;
                Plane {
                    // SAFETY: the plane has these rows, apart from the others, until the next
                    // call, which the borrow of `self` holds off.
                    data: unsafe { std::slice::from_raw_parts_mut(plane.data, stride * rows) },
                    stride,
                }
            })
            .collect())
    }

    /// Encodes what was drawn into [`Self::planes`]. `number` grows with every picture.
    /// `emit` may run on the encoder's threads, but never twice at once and not after this
    /// returns. Returns whether the picture became a keyframe.
    pub fn encode(
        &mut self,
        number: i64,
        keyframe: bool,
        emit: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Result<bool, Error> {
        self.run(None, number, keyframe, false, &mut [], emit)
    }
    /// Encode the previous pixels with fresh timing and keyframe flags.
    /// None means the codec still owns them or has been reopened.
    pub fn repeat(
        &mut self,
        number: i64,
        keyframe: bool,
        emit: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Option<Result<bool, Error>> {
        if self.restart {
            return None;
        }
        if let Inner::Av(e) = self.inner
            // SAFETY: this live encoder retains its last converted frame.
            && unsafe { ffi::rl_av_can_repeat(e.as_ptr()) } == 0
        {
            return None;
        }
        Some(self.run(None, number, keyframe, true, &mut [], emit))
    }

    /// Whether this exact x264 session accepts macroblock QP offsets.
    pub fn supports_focus(&self) -> bool {
        // SAFETY: this live encoder retains its effective parameters.
        matches!(self.inner, Inner::X264(e) if unsafe { ffi::rl_x264_focus(e.as_ptr()) != 0 })
    }
    /// Encode a predicted x264 frame with one QP offset per 16×16 block in raster order.
    pub fn encode_focused(
        &mut self,
        number: i64,
        deltas: &mut [f32],
        emit: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Result<bool, Error> {
        if deltas.is_empty() || !self.supports_focus() {
            return Err(Error("this encoder cannot apply the QP map".into()));
        }
        self.run(None, number, false, false, deltas, emit)
    }
    /// Update the metadata attached to subsequent HDR10 frames.
    pub fn set_hdr(&mut self, metadata: Hdr) {
        if let Inner::Av(encoder) = self.inner {
            // SAFETY: this live encoder copies the value and keeps no pointer to it.
            unsafe { ffi::rl_av_hdr(encoder.as_ptr(), &metadata) }
        }
    }

    /// Before the first GPU input, allow one NVENC picture to remain outstanding.
    /// Each callback then belongs to the oldest submission (checked against packet PTS).
    /// A successful call without a callback means the input is still held.
    /// Keep each DMA-BUF alive and unchanged through its callback or drain.
    pub fn enable_nvenc_pipeline(&mut self) -> Result<(), Error> {
        if let Inner::Av(e) = self.inner
            // SAFETY: exclusive access to a live encoder.
            && unsafe { ffi::rl_av_pipeline(e.as_ptr()) } == 0
        {
            return Ok(());
        }
        Err(Error("two-picture encoding requires unopened NVENC".into()))
    }

    /// Ask about the actual coded dimensions and codec without creating
    /// an encode context. None means the driver could not answer.
    pub fn vaapi_supports(&self) -> Option<bool> {
        let Inner::Av(e) = self.inner else {
            return None;
        };
        // SAFETY: the encoder holds the VA display for this call.
        match unsafe { ffi::rl_av_supports(e.as_ptr()) } {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// After an error, wait for any queued Vulkan reads before recycling capture buffers.
    /// If this fails, hardware is stopped and the caller must keep the source alive.
    pub fn wait_for_inputs(&mut self) -> bool {
        let Inner::Av(e) = self.inner else {
            return true;
        };
        // SAFETY: exclusive access to the encoder and its conversion queue.
        unsafe { ffi::rl_av_wait_inputs(e.as_ptr()) != 0 }
    }

    /// Deliver the outstanding NVENC packet before a rate change or at end of input.
    pub fn drain_nvenc(
        &mut self,
        output: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Result<(), Error> {
        let Inner::Av(e) = self.inner else {
            return Ok(());
        };
        let mut sink = Sink {
            emit: output,
            panic: None,
        };
        let mut error = [0; ROOM];
        // SAFETY: the encoder borrows the sink only until this call returns.
        let result = unsafe {
            ffi::rl_av_drain(
                e.as_ptr(),
                emit,
                ptr::from_mut(&mut sink).cast(),
                error.as_mut_ptr(),
                ROOM,
            )
        };
        if let Some(panic) = sink.panic {
            std::panic::resume_unwind(panic);
        }
        if result < 0 {
            return Err(text(&error));
        }
        Ok(())
    }

    /// Import and convert into a VA surface, without opening a codec. As for
    /// encode_view, on failure retire outstanding reads before recycling the source.
    pub fn check_import(&mut self, image: &DmaBuf) -> Result<(), Error> {
        let Inner::Av(e) = self.inner else {
            return Err(Error("expected a VA-API device".into()));
        };
        let raw = Self::dma(image, &View::default())?;
        let mut error = [0; ROOM];
        // SAFETY: the encoder is borrowed exclusively. The caller retains
        // the DMA-BUF while the device reads it and the error array is live.
        let result = unsafe { ffi::rl_av_check_import(e.as_ptr(), &raw, error.as_mut_ptr(), ROOM) };
        self.refused = result == ffi::REFUSED;
        if result < 0 {
            Err(text(&error))
        } else {
            Ok(())
        }
    }

    /// Encodes a GPU buffer, scaled and converted on the GPU.
    pub fn encode_dmabuf(
        &mut self,
        image: &DmaBuf,
        number: i64,
        keyframe: bool,
        emit: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Result<bool, Error> {
        self.encode_view(image, &View::default(), number, keyframe, emit)
    }

    /// Convert and compose a GPU buffer in one pass. Overlay bytes need only
    /// live for this call, since the GPU reads its own copy.
    pub fn encode_view(
        &mut self,
        image: &DmaBuf,
        view: &View<'_>,
        number: i64,
        keyframe: bool,
        emit: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Result<bool, Error> {
        let raw = Self::dma(image, view)?;
        self.run(Some(&raw), number, keyframe, false, &mut [], emit)
    }

    fn dma(image: &DmaBuf, view: &View<'_>) -> Result<ffi::DmaBuf, Error> {
        if image.planes.is_empty() || image.planes.len() > 4 {
            return Err(Error("a GPU buffer has 1 to 4 planes".into()));
        }
        let mut raw = ffi::DmaBuf {
            planes: image.planes.len() as i32,
            fds: [-1; 4],
            offsets: [0; 4],
            strides: [0; 4],
            fourcc: image.fourcc,
            width: image.width,
            height: image.height,
            modifier: image.modifier,
            view: view.raw()?,
        };
        for (i, plane) in image.planes.iter().enumerate() {
            raw.fds[i] = plane.fd;
            raw.offsets[i] = plane.offset;
            raw.strides[i] = plane.stride;
        }
        Ok(raw)
    }

    /// Convert and encode one image, or upload the previously filled planes.
    /// Read the SDK's packet ranges directly into the transport's frame pool.
    pub fn encode_pyrowave(
        &mut self,
        picture: Option<(&DmaBuf, &View<'_>)>,
        budget: usize,
        boundary: usize,
        take: fn(usize) -> Vec<u8>,
    ) -> Result<(Vec<u8>, &[WavePacket]), Error> {
        let Inner::Av(encoder) = self.inner else {
            return Err(Error("PyroWave requires the Vulkan encoder".into()));
        };
        let raw = picture
            .map(|(image, view)| Self::dma(image, view))
            .transpose()?;
        let (mut length, mut count) = (0, 0);
        let mut error = [0; ROOM];
        // SAFETY: the encoder and any borrowed input are live through GPU completion.
        // The size query does not read or write any packet storage yet.
        let result = unsafe {
            ffi::rl_av_wave(
                encoder.as_ptr(),
                raw.as_ref().map_or(ptr::null(), ptr::from_ref),
                budget,
                boundary,
                &mut length,
                &mut count,
                error.as_mut_ptr(),
                ROOM,
            )
        };
        self.refused = result == ffi::REFUSED;
        if result < 0 {
            return Err(text(&error));
        }
        if length > 64 * 1024 * 1024 || !(1..=65535).contains(&count) {
            return Err(Error("invalid PyroWave bitstream or packet count".into()));
        }
        let mut bytes = take(length + 8);
        self.packets.resize(count, WavePacket::default());
        let mut written = 0;
        // SAFETY: no intervening encode can change the SDK's current frame. The
        // packet array has its reported count, and the byte capacity is explicit.
        let result = unsafe {
            ffi::rl_av_packetize(
                encoder.as_ptr(),
                boundary,
                &mut written,
                self.packets.as_mut_ptr(),
                bytes.as_mut_ptr(),
                bytes.len(),
                error.as_mut_ptr(),
                ROOM,
            )
        };
        if result < 0 {
            return Err(text(&error));
        }
        if !(1..=count).contains(&written) {
            return Err(Error("invalid PyroWave packetization".into()));
        }
        Ok((bytes, &self.packets[..written]))
    }

    fn run(
        &mut self,
        image: Option<&ffi::DmaBuf>,
        number: i64,
        keyframe: bool,
        repeat: bool,
        deltas: &mut [f32],
        output: &mut (dyn FnMut(Packet<'_>) + Send),
    ) -> Result<bool, Error> {
        let keyframe = i32::from(keyframe || self.restart);
        let mut sink = Sink {
            emit: output,
            panic: None,
        };
        let context = ptr::from_mut(&mut sink).cast();
        let mut error = [0; ROOM];
        // SAFETY: the sink and offsets outlive the call. The C side keeps neither.
        let result = unsafe {
            match (&self.inner, image) {
                (Inner::X264(_), Some(_)) => {
                    return Err(Error("libx264 takes pictures from memory".into()));
                }
                (Inner::X264(e), None) => ffi::rl_x264_encode(
                    e.as_ptr(),
                    number,
                    keyframe,
                    deltas.as_mut_ptr(),
                    deltas.len(),
                    emit,
                    context,
                ),
                (Inner::Av(e), image) => ffi::rl_av_encode(
                    e.as_ptr(),
                    image.map_or(ptr::null(), ptr::from_ref),
                    number,
                    keyframe,
                    i32::from(repeat),
                    emit,
                    context,
                    error.as_mut_ptr(),
                    ROOM,
                ),
            }
        };
        if let Some(panic) = sink.panic {
            std::panic::resume_unwind(panic);
        }
        // After an error nobody knows what the client got.
        self.restart = result < 0;
        self.refused = result == ffi::REFUSED;
        match (&self.inner, result) {
            (Inner::X264(_), ..0) => Err(Error("libx264 failed to encode a picture".into())),
            (Inner::Av(_), ..0) => Err(text(&error)),
            _ => Ok(result != 0),
        }
    }

    /// Whether the last picture failed because this GPU cannot read its buffer, and not for a
    /// reason that may pass.
    pub fn refused_buffer(&self) -> bool {
        self.refused
    }

    /// Whether [`Self::set_bitrate`] now costs no keyframe: always with libx264, and with VA-API
    /// once its encoder has started, if FFmpeg has the change our packages carry.
    pub fn live_bitrate(&self) -> bool {
        match &self.inner {
            Inner::X264(_) => true,
            // SAFETY: only reads an option of a live encoder.
            Inner::Av(e) => unsafe { ffi::rl_av_live_bitrate(e.as_ptr()) != 0 },
        }
    }

    /// From the next picture on. Encoders that cannot change it start again, with a keyframe.
    pub fn set_bitrate(&mut self, kbps: u32, vbv_kbits: u32) -> Result<(), Error> {
        let [kbps, vbv] = [kbps, vbv_kbits].map(|v| v.clamp(1, 2_000_000) as i32);
        let mut error = [0; ROOM];
        // SAFETY: plain calls on a live encoder.
        unsafe {
            match &self.inner {
                Inner::X264(e) if ffi::rl_x264_bitrate(e.as_ptr(), kbps, vbv) < 0 => {
                    Err(Error("libx264 refused the bitrate".into()))
                }
                Inner::X264(_) => Ok(()),
                Inner::Av(e) => {
                    match ffi::rl_av_bitrate(e.as_ptr(), kbps, vbv, error.as_mut_ptr(), ROOM) {
                        ..0 => Err(text(&error)),
                        started => {
                            self.restart |= started != 0;
                            Ok(())
                        }
                    }
                }
            }
        }
    }

    /// Whether the encoder can go on without the pictures from number `from` to the newest one.
    /// False: ask for a keyframe instead.
    pub fn invalidate(&mut self, from: i64) -> bool {
        match &self.inner {
            // SAFETY: not during an encode, as `&mut self` shows.
            Inner::X264(e) => unsafe { ffi::rl_x264_invalidate(e.as_ptr(), from) >= 0 },
            Inner::Av(_) => false,
        }
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, closed once.
        unsafe {
            match &self.inner {
                Inner::X264(e) => ffi::rl_x264_close(e.as_ptr()),
                Inner::Av(e) => ffi::rl_av_close(e.as_ptr()),
            }
        }
    }
}

/// Entry point for the packaged Linux worker, which owns its Vulkan device.
#[doc(hidden)]
pub fn run_worker() -> ! {
    unsafe extern "C" {
        fn rl_worker_main() -> i32;
    }
    // SAFETY: the C entry point validates the inherited socket and its peer.
    std::process::exit(unsafe { rl_worker_main() })
}
