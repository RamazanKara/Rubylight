//! Native Intel Quick Sync encoder for H.264, HEVC and AV1.
//!
//! Uses Intel oneVPL's C ABI, loaded directly from trusted Windows driver
//! locations (`libmfx64-gen.dll` or Media SDK 1.13+ `libmfxhw64.dll`).
//! The session binds to the capture D3D11 device. Captured GPU textures are
//! converted with [`crate::gpu_color::Converter`] to NV12/P010 and copied on the graphics card
//! into a texture the runtime reads ([`frames`]). A driver that refuses those, when the encoder
//! opens or with any picture, gets them through a staging texture and main memory instead, in the
//! same stream. The log says which way runs and why. Pictures are submitted synchronously with
//! bounded waits. A client that reports lost pictures gets a repair from an older one ([`repairs`]).
//! Only hardware encoding is accepted: software or partial acceleration is refused.

mod adapter;
mod config;
mod frames;
mod repairs;
mod runtime;
mod session;
mod surface;
mod usage;

#[cfg(test)]
mod card_tests;

pub(crate) use adapter::driver_version;

use crate::capture::{Device, GpuImage, Image, Pixel};
use crate::encoder::{Encoded, Unit};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    hdr::Metadata,
    rate_change::Settled,
    rtsp::{MAX_BITRATE_KBPS, Negotiated},
};
use config::Memory;
use repairs::{NeedsKeyframe, Repairs, Role};
use session::{RawFrame, Reason, Refused, Session};
use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};
use surface::{Shape, SurfaceSlot};
use windows::{
    Win32::Graphics::{
        Direct3D11::{ID3D11Multithread, ID3D11Texture2D},
        Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010},
    },
    core::Interface,
};

/// Bound on the application's reusable input surfaces. Synchronous encoding
/// normally uses one slot. Drivers can lock extra reference surfaces.
const MAX_SURFACES: usize = 8;
/// A first conversion that takes longer is named in the log with the call that waited.
const SLOW_CONVERSION: Duration = Duration::from_millis(500);
/// Headroom for static HDR10 SEI/OBU insertion on a keyframe.
const STATIC_HDR_HEADROOM: usize = 64;

/// Where pictures on the graphics card did not work in this process: adapter, codec and depth.
static TROUBLES: Mutex<Vec<(Kind, Trouble)>> = Mutex::new(Vec::new());
/// Where an encoder failed while it kept older pictures. The next stream would stumble over it
/// again, so no later encoder of the kind is asked to keep any.
static FAILED_KEEPING: Mutex<Vec<Kind>> = Mutex::new(Vec::new());
type Kind = (u32, String, u8, bool);

fn kind(device: &Device, coded: &Negotiated) -> Kind {
    let display = &device.display;
    (
        display.adapter_index,
        display.adapter.clone(),
        coded.codec,
        coded.ten_bit(),
    )
}

struct Trouble {
    why: String,
    /// Encoders that failed with a picture, or found too little memory when they opened. One may be
    /// a passing fault, such as a chip that a game kept busy for too long.
    failures: u32,
    /// Refused when an encoder opened: it would be again.
    refused: bool,
}

impl Trouble {
    /// Later encoders of the kind don't try the graphics card either.
    fn lasts(&self) -> bool {
        self.refused || self.failures >= 2
    }
}

/// Why an encoder of this kind gets its pictures through main memory from the start.
fn refused(kind: &Kind) -> Refused {
    let troubles = TROUBLES.lock().unwrap_or_else(PoisonError::into_inner);
    let found = troubles.iter().find(|(known, _)| known == kind)?;
    found.1.lasts().then(|| Reason {
        why: found.1.why.clone(),
        short_of_memory: false,
    })
}

/// Remembers what a driver refused or failed at. Whether that lasts until the process ends.
fn remember(kind: Kind, why: &str, refused: bool) -> bool {
    let mut troubles = TROUBLES.lock().unwrap_or_else(PoisonError::into_inner);
    let at = troubles.iter().position(|(known, _)| *known == kind);
    let at = at.unwrap_or_else(|| {
        let trouble = Trouble {
            why: String::new(),
            failures: 0,
            refused: false,
        };
        troubles.push((kind, trouble));
        troubles.len() - 1
    });
    let trouble = &mut troubles[at].1;
    trouble.why = why.to_owned();
    trouble.refused |= refused;
    trouble.failures += u32::from(!refused);
    trouble.lasts()
}

fn failed_keeping(kind: &Kind) -> bool {
    let kinds = FAILED_KEEPING
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    kinds.contains(kind)
}

fn remember_failed_keeping(kind: Kind) {
    let mut kinds = FAILED_KEEPING
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !kinds.contains(&kind) {
        kinds.push(kind);
    }
}

fn forget_failed_keeping(kind: &Kind) {
    let mut kinds = FAILED_KEEPING
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    kinds.retain(|known| known != kind);
}

/// A higher rate waits this long after the last change, and one that hardly shows even longer: each
/// costs a new encoder and a keyframe.
const RAISE_AFTER: Duration = Duration::from_secs(1);
const SMALL_RAISE_AFTER: Duration = Duration::from_secs(5);

/// Whether the encoder opens again for the rate asked for now. While one waits, only the newest
/// counts. A lower rate may be the answer to a loss and waits only if it is little lower.
fn new_rate_due(applied: u32, requested: u32, since: Duration) -> bool {
    if requested <= applied {
        return butterpollo_media_policy::encoder_backlog::bitrate_decrease_due(
            applied, requested, since, true,
        );
    }
    let shows = u64::from(requested - applied) * 20 >= u64::from(applied);
    since
        >= if shows {
            RAISE_AFTER
        } else {
            SMALL_RAISE_AFTER
        }
}

/// The conversion of a picture failed, which every way needs alike and Intel's runtime has no part
/// in.
#[derive(Debug)]
struct Conversion;

impl std::fmt::Display for Conversion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("converting the picture for Quick Sync")
    }
}

/// Cursor identity for repeat-frame staging reuse. Holds only a weak reference
/// to the pixel buffer so the cache never retains old cursor shapes.
struct CachedCursor {
    pixels: Weak<[u8]>,
    width: u32,
    height: u32,
    logic: bool,
    position: [i32; 2],
    sdr_white_nits: u16,
}

impl CachedCursor {
    fn from_cursor(cursor: &crate::cursor::Cursor) -> Self {
        Self {
            pixels: Arc::downgrade(&cursor.pixels),
            width: cursor.width,
            height: cursor.height,
            logic: cursor.logic,
            position: cursor.position,
            sdr_white_nits: crate::cursor::quantize_sdr_white_nits(cursor.sdr_white_nits),
        }
    }

    fn matches(&self, cursor: &crate::cursor::Cursor) -> bool {
        self.matches_parts(
            &cursor.pixels,
            cursor.width,
            cursor.height,
            cursor.logic,
            cursor.position,
            cursor.sdr_white_nits,
        )
    }

    fn matches_parts(
        &self,
        pixels: &Arc<[u8]>,
        width: u32,
        height: u32,
        logic: bool,
        position: [i32; 2],
        sdr_white_nits: Option<f32>,
    ) -> bool {
        self.width == width
            && self.height == height
            && self.logic == logic
            && self.position == position
            && self.sdr_white_nits == crate::cursor::quantize_sdr_white_nits(sdr_white_nits)
            && self
                .pixels
                .upgrade()
                .is_some_and(|cached| Arc::ptr_eq(&cached, pixels))
    }
}

/// Conversion and encoder-surface inputs that determine the contents of the
/// populated encoder surface for static desktop repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RepeatKey {
    source: (u32, u32, Pixel),
    acquired: Instant,
    origin: u64,
    luminance: [u32; 2],
    display_in_hdr: Option<bool>,
    hdr_max_nits: u16,
    surface_width: u32,
    surface_height: u32,
    surface_format: u32,
    hdr: bool,
    tone_map: bool,
}

impl RepeatKey {
    fn from_frame(
        image: &GpuImage,
        luminance: [f32; 2],
        config: &Negotiated,
        coded: &Negotiated,
        surface_format: u32,
    ) -> Self {
        let tone_mapped = config.sdr_tone_map && !config.hdr;
        Self {
            source: (image.width, image.height, image.pixel),
            acquired: image.acquired,
            origin: image.origin,
            luminance: [luminance[0].to_bits(), luminance[1].to_bits()],
            display_in_hdr: image.in_hdr(),
            hdr_max_nits: crate::gpu_color::source_max_nits(tone_mapped, image),
            surface_width: coded.width,
            surface_height: coded.height,
            surface_format,
            hdr: config.hdr,
            tone_map: config.sdr_tone_map,
        }
    }

    fn matches(&self, cached: &Self, desktop_updated: bool) -> bool {
        self.source == cached.source
            && (cached.acquired == self.acquired
                || (!desktop_updated && cached.origin != 0 && cached.origin == self.origin))
            && self.luminance == cached.luminance
            && self.display_in_hdr == cached.display_in_hdr
            && self.hdr_max_nits == cached.hdr_max_nits
            && self.surface_width == cached.surface_width
            && self.surface_height == cached.surface_height
            && self.surface_format == cached.surface_format
            && self.hdr == cached.hdr
            && self.tone_map == cached.tone_map
    }
}

/// Last converted encoder slot for unchanged repeat frames.
/// Holds only weak references to capture and cursor buffers so pool slots are
/// never pinned.
struct CachedRepeat {
    source_texture: Weak<ID3D11Texture2D>,
    cursor: Option<CachedCursor>,
    key: RepeatKey,
    slot_index: usize,
}

impl CachedRepeat {
    fn new(image: &GpuImage, key: RepeatKey, slot_index: usize) -> Self {
        Self {
            source_texture: Arc::downgrade(&image.texture),
            cursor: image.cursor.as_ref().map(CachedCursor::from_cursor),
            key,
            slot_index,
        }
    }

    fn matches(&self, image: &GpuImage, key: &RepeatKey, repeat: bool) -> bool {
        let same_texture = self
            .source_texture
            .upgrade()
            .is_some_and(|texture| Arc::ptr_eq(&texture, &image.texture));
        let same_cursor = match (&self.cursor, &image.cursor) {
            (None, None) => true,
            (Some(cached), Some(cursor)) => cached.matches(cursor),
            _ => false,
        };
        repeat_entry_matches(
            repeat,
            same_texture,
            &self.key,
            key,
            image.desktop_updated,
            same_cursor,
        )
    }
}

fn repeat_entry_matches(
    repeat: bool,
    same_texture: bool,
    cached: &RepeatKey,
    next: &RepeatKey,
    desktop_updated: bool,
    same_cursor: bool,
) -> bool {
    repeat && same_texture && same_cursor && next.matches(cached, desktop_updated)
}

/// [`Session::open`], or a test's stand-in.
type Open = fn(&Negotiated, u32, &Device, &'static str, Refused) -> Result<Session>;

pub struct Encoder {
    // Declared before the device so Drop closes the oneVPL session while the
    // D3D11 device and input surfaces still exist.
    session: Session,
    open: Open,
    surfaces: Vec<SurfaceSlot>,
    /// For pictures that go through main memory.
    staging: Option<surface::StagingTexture>,
    converter: Option<crate::gpu_color::Converter>,
    lock: ID3D11Multithread,
    gpu: Device,
    stream_preset: &'static str,
    config: Negotiated,
    coded: Negotiated,
    shape: Shape,
    source: Option<(u32, u32, Pixel)>,
    luminance: [f32; 2],
    hdr_metadata: Metadata,
    pending_hdr_idr: bool,
    repeat: bool,
    repeat_cache: Option<CachedRepeat>,
    repairs: Repairs,
    /// The couch menu's panel, drawn into GPU frames by the conversion.
    pub(crate) overlay: Option<crate::overlay::Overlay>,
}

impl Encoder {
    pub fn new_device_options(
        config: &Negotiated,
        device: Device,
        tuning: &Config,
    ) -> Result<Self> {
        Self::with_runtime(config, device, tuning, Session::open)
    }

    fn with_runtime(
        config: &Negotiated,
        device: Device,
        tuning: &Config,
        open: Open,
    ) -> Result<Self> {
        let adapter = device.display.adapter.clone();
        if !butterpollo_media_policy::encoder_gpu::is_intel(device.vendor) {
            bail!("{adapter} is not an Intel graphics adapter; Intel Quick Sync requires one");
        }
        let mut config = config.clone();
        config.sdr_tone_map |= tuning.hdr_sdr_tone_map();
        let mut coded = config::coded_config(&config)?;
        // The host offers repairs before the codec is known, and a client then sets no limit. The
        // encoder keeps to the one picture that every client asked for without the offer.
        let kind = kind(&device, &coded);
        let mut asked = repairs::references(&coded, tuning);
        if asked.is_some() && failed_keeping(&kind) {
            asked = None;
            tracing::info!(
                "Intel Quick Sync failed earlier while it kept older pictures; it keeps none until the host restarts"
            );
        }
        coded.references = asked.unwrap_or(coded.references.max(1));
        let shape = Shape::new(&coded)?;
        let bitrate = config.bitrate_kbps.clamp(1, MAX_BITRATE_KBPS);
        let stream_preset = butterpollo_media_policy::stream_preset::selected(tuning)
            .id
            .as_str();
        let lock: ID3D11Multithread = device
            .context
            .cast()
            .context("locking the Quick Sync D3D11 device context")?;
        // The runtime uses the device from threads of its own.
        // SAFETY: the context is live.
        let _ = unsafe { lock.SetMultithreadProtected(true) };
        let known = refused(&kind);
        let session = open(&coded, bitrate, &device, stream_preset, known.clone())?;
        if let (None, Some(reason)) = (known, session.refused()) {
            let lasts = remember(kind, &reason.why, !reason.short_of_memory);
            let message = match (reason.short_of_memory, lasts) {
                (false, _) => {
                    "Intel Quick Sync does not take pictures on the graphics card; they go through main memory until the host restarts"
                }
                (true, false) => {
                    "Intel Quick Sync had too little memory for pictures on the graphics card; this encoder gets them through main memory, the next one tries again"
                }
                (true, true) => {
                    "Intel Quick Sync had too little memory for pictures on the graphics card again; they go through main memory until the host restarts"
                }
            };
            tracing::warn!(error = %reason.why, "{message}");
        }
        let hdr_metadata = device.hdr_metadata();
        let repairs = Repairs::new(asked.map_or(1, |_| session.references()));
        tracing::info!(
            by = if repairs.on() {
                "older pictures that are kept"
            } else {
                "keyframes"
            },
            "Intel Quick Sync answers lost pictures"
        );
        Ok(Self {
            session,
            open,
            surfaces: Vec::new(),
            staging: None,
            converter: None,
            lock,
            gpu: device,
            stream_preset,
            config,
            coded,
            shape,
            source: None,
            luminance: [100., 1.],
            hdr_metadata,
            pending_hdr_idr: false,
            repeat: false,
            repeat_cache: None,
            repairs,
            overlay: None,
        })
    }

    pub fn log_stall(&self) {
        self.session.log_stall();
    }

    pub fn set_hdr_metadata(&mut self, metadata: Metadata) {
        if should_request_hdr_idr(&self.config, &self.hdr_metadata, &metadata) {
            self.pending_hdr_idr = true;
        }
        self.hdr_metadata = metadata;
    }

    pub fn set_luminance(&mut self, luminance: [f32; 2]) {
        if [self.luminance[0].to_bits(), self.luminance[1].to_bits()]
            != [luminance[0].to_bits(), luminance[1].to_bits()]
        {
            self.repeat_cache = None;
        }
        self.luminance = luminance;
        if let Some(converter) = self.converter.as_mut() {
            converter.set_luminance(luminance);
        }
    }

    pub fn set_repeat(&mut self, repeat: bool) {
        self.repeat = repeat;
    }

    /// Whether `image` lives on the same D3D11 device as this encoder.
    pub fn matches_capture_device(&self, image: &GpuImage) -> bool {
        self.gpu.device.as_raw() == image.gpu.device.as_raw()
    }

    /// When the encoder consumed the input of the last encode call.
    pub fn last_submitted(&self) -> Option<Instant> {
        self.session.last_submitted()
    }

    pub fn device_removed(&self) -> Option<crate::device_loss::DeviceLost> {
        self.session
            .lost()
            .or_else(|| crate::device_loss::DeviceLost::d3d11(&self.gpu.device))
    }

    /// Whether a loss can be repaired without a keyframe.
    pub fn supports_invalidation(&self) -> bool {
        self.repairs.on()
    }

    pub fn invalidation_pending(&self) -> bool {
        self.repairs.pending()
    }

    /// The client lost these wire frames. False asks for a keyframe.
    pub fn invalidate_ref_frames(&mut self, first: u64, last: u64) -> bool {
        self.repairs.invalidate(first, last)
    }

    pub fn acknowledge_references(&mut self, repair: &butterpollo_media_policy::ltr::Repair) {
        self.repairs.acknowledge(repair);
    }

    pub fn set_next_frame(&mut self, frame: u64) {
        self.repairs.set_next_frame(frame);
    }

    /// The GPU this encoder opened on.
    pub fn adapter(&self) -> &str {
        &self.gpu.display.adapter
    }

    fn acquire_surface(&mut self) -> Result<usize> {
        if let Some(index) = self.surfaces.iter().position(|slot| slot.unlocked()) {
            return Ok(index);
        }
        ensure!(
            self.surfaces.len() < MAX_SURFACES,
            "Intel Quick Sync input surfaces are all locked; the driver is not returning frames"
        );
        self.surfaces.push(self.session.new_slot(self.shape)?);
        Ok(self.surfaces.len() - 1)
    }

    /// See [`crate::encoder::Encoder::raise_limit`]. None: every new bitrate opens the encoder
    /// again, which starts over with a keyframe.
    pub fn raise_limit(&self) -> Option<u32> {
        None
    }

    /// See [`crate::encoder::Encoder::settled`].
    pub fn settled(&self, bitrate: u32) -> Option<Settled> {
        self.session.settled(bitrate.clamp(1, MAX_BITRATE_KBPS))
    }

    fn apply_bitrate(&mut self, bitrate: u32) -> Result<()> {
        let requested = bitrate.clamp(1, MAX_BITRATE_KBPS);
        let applied = self.session.applied_bitrate();
        if self.session.at_bitrate(requested) {
            return Ok(());
        }
        let since = self.session.bitrate_changed_at().elapsed();
        let due = if self.session.frame_index() == 0 {
            true
        } else {
            new_rate_due(applied, requested, since)
        };
        if !due {
            return Ok(());
        }
        self.session
            .change_bitrate(requested)
            .with_context(|| format!("changing Quick Sync bitrate to {requested} Kbps"))
    }

    fn convert_frame(&mut self, image: &GpuImage) -> Result<usize> {
        let source = (image.width, image.height, image.pixel);
        let format = if self.coded.ten_bit() {
            DXGI_FORMAT_P010
        } else {
            DXGI_FORMAT_NV12
        };
        let key = RepeatKey::from_frame(
            image,
            self.luminance,
            &self.config,
            &self.coded,
            format.0 as u32,
        );
        if self.overlay.is_none()
            && self.source == Some(source)
            && let Some(cached) = &self.repeat_cache
            && cached.matches(image, &key, self.repeat)
            && self
                .surfaces
                .get(cached.slot_index)
                .is_some_and(SurfaceSlot::unlocked)
        {
            return Ok(cached.slot_index);
        }
        // Clear any stale repeat entry before modifying conversion or staging state.
        self.repeat_cache = None;
        let first = self.surfaces.is_empty();
        let began = Instant::now();
        let (converted, made) = self.converted(image, source).context(Conversion)?;
        let dispatched = Instant::now();
        let slot_index = self.acquire_surface()?;
        let slot = self
            .surfaces
            .get_mut(slot_index)
            .context("Quick Sync input surface slot")?;
        match self.session.memory() {
            Memory::Card => {
                surface::copy_on_card(&self.gpu, &self.lock, &converted, slot, self.shape)?;
            }
            Memory::Main => surface::readback(
                &self.gpu,
                &self.lock,
                &mut self.staging,
                &converted,
                slot,
                self.shape,
                format,
            )?,
        }
        if first && began.elapsed() >= SLOW_CONVERSION {
            tracing::warn!(
                shader_ms = made.duration_since(began).as_millis() as u64,
                dispatch_ms = dispatched.duration_since(made).as_millis() as u64,
                readback_ms = dispatched.elapsed().as_millis() as u64,
                driver = %driver_version(&self.gpu.device),
                shader_cache = %crate::gpu_color::shader_cache(&self.gpu.device),
                "Quick Sync's first colour conversion was slow; the Intel driver translated its shader just now"
            );
        }
        if self.overlay.is_none() {
            self.repeat_cache = Some(CachedRepeat::new(image, key, slot_index));
        }
        Ok(slot_index)
    }

    /// The picture in the stream's format, and when the converter for it was there.
    fn converted(
        &mut self,
        image: &GpuImage,
        source: (u32, u32, Pixel),
    ) -> Result<(Arc<ID3D11Texture2D>, Instant)> {
        if self.converter.is_none() || self.source != Some(source) {
            let converter = crate::gpu_color::Converter::new(&self.gpu, &self.config, source)?;
            self.converter = Some(converter);
            self.source = Some(source);
        }
        let made = Instant::now();
        image.order_d3d11()?;
        let converter = self.converter.as_mut().context("Quick Sync converter")?;
        converter.set_luminance(self.luminance);
        converter.set_overlay(self.overlay.as_ref());
        Ok((converter.convert(image)?, made))
    }

    pub fn encode_gpu(
        &mut self,
        image: &GpuImage,
        idr: bool,
        bitrate: u32,
    ) -> Result<Vec<Encoded>> {
        if let Some(lost) = self.device_removed() {
            return Err(anyhow::Error::new(lost).context("Intel Quick Sync device lost"));
        }
        if self.gpu.device.as_raw() != image.gpu.device.as_raw() {
            bail!("Intel Quick Sync capture device changed; recreate the encoder");
        }
        ensure!(
            image.width > 0 && image.height > 0,
            "Intel Quick Sync received an empty capture image"
        );
        let started = Instant::now();
        self.session.ready()?;
        let force_idr = consume_idr_request(idr, &mut self.pending_hdr_idr);
        let rated = self.apply_bitrate(bitrate);
        let asked = rated.is_ok() && self.repairs.on();
        let mut tried = rated.and_then(|()| self.submit(image, force_idr, started));
        let mut blamed = None;
        // It may be what the encoder was asked to keep that it failed at: once more without, the
        // same picture as a keyframe.
        if asked
            && let Err(error) = &tried
            && self.goes_on_after(error)
        {
            self.repairs.stop(&format!("{error:#}"));
            // Before the encoder closes, which may hang as well.
            let kind = kind(&self.gpu, &self.coded);
            remember_failed_keeping(kind.clone());
            blamed = Some(kind);
            self.coded.references = 1;
            let refused = self.session.refused().clone();
            tried = self
                .open_again(bitrate, refused, error)
                .and_then(|()| self.submit(image, true, started));
        }
        let (raw, role) = match tried {
            // Through main memory then, in the same stream and with the same picture, now as a
            // keyframe. That has no way back, so this happens once at most.
            Err(error) if self.session.memory() == Memory::Card && self.goes_on_after(&error) => {
                let refused = self.leave_the_card(&error);
                self.open_again(bitrate, refused, &error)?;
                if self.repairs.on() {
                    self.repairs.begin(self.session.references());
                }
                let made = self.submit(image, true, started)?;
                // It failed without older pictures as well, and works like this: it was the card.
                if let Some(kind) = blamed {
                    forget_failed_keeping(&kind);
                }
                made
            }
            result => result?,
        };
        let mut encoded = encoded_from(raw, role);
        if encoded.idr {
            ensure_static_hdr_frame(&self.config, &self.hdr_metadata, &mut encoded);
        }
        Ok(vec![encoded])
    }

    /// Whether another encoder may do better after `error`.
    fn goes_on_after(&self, error: &anyhow::Error) -> bool {
        !error.is::<Conversion>() && self.device_removed().is_none()
    }

    /// A new encoder for the same stream after `error`.
    fn open_again(&mut self, bitrate: u32, refused: Refused, error: &anyhow::Error) -> Result<()> {
        self.session = (self.open)(
            &self.coded,
            bitrate.clamp(1, MAX_BITRATE_KBPS),
            &self.gpu,
            self.stream_preset,
            refused,
        )
        .with_context(|| format!("opening the encoder again after: {error:#}"))?;
        self.surfaces.clear();
        self.repeat_cache = None;
        Ok(())
    }

    fn submit(
        &mut self,
        image: &GpuImage,
        idr: bool,
        started: Instant,
    ) -> Result<(RawFrame, Role)> {
        let mut slot_index = self.convert_frame(image)?;
        let headroom = static_hdr_headroom(&self.config);
        let mut idr = self.session.keyframe(idr);
        loop {
            let first = self.session.frame_index() == 0;
            let (ask, wishes) = self.repairs.ask(idr, self.session.order()).unzip();
            self.session.wish(wishes);
            let slot = &mut self.surfaces[slot_index];
            let mut raw = self
                .session
                .submit(slot, idr, image.captured, started, headroom)?;
            if first {
                self.session.first_picture(slot)?;
            }
            match self.repairs.take(ask, &mut raw, headroom) {
                Ok(role) => return Ok((raw, role)),
                // Once at most: a keyframe is taken as it is.
                Err(NeedsKeyframe) => {
                    ensure!(!idr, "Intel Quick Sync made a keyframe that is none");
                    idr = true;
                    crate::frame_pool::give(raw.bytes);
                    if !self.surfaces[slot_index].unlocked() {
                        slot_index = self.convert_frame(image)?;
                    }
                }
            }
        }
    }

    /// Why this encoder goes on through main memory.
    fn leave_the_card(&self, error: &anyhow::Error) -> Refused {
        let reason = Reason::from(error);
        let why = &reason.why;
        if remember(kind(&self.gpu, &self.coded), why, false) {
            tracing::warn!(
                error = %why,
                "Intel Quick Sync failed with a picture on the graphics card again; pictures go through main memory until the host restarts"
            );
        } else {
            tracing::warn!(
                error = %why,
                "Intel Quick Sync failed with a picture on the graphics card; this encoder goes on through main memory, the next one tries again"
            );
        }
        Some(reason)
    }

    /// A CPU image, such as the codec probe's, goes through the same GPU
    /// conversion as a captured frame.
    pub fn encode(&mut self, image: &Image, idr: bool, bitrate: u32) -> Result<Vec<Encoded>> {
        ensure!(
            self.overlay.is_none(),
            "couch menu: needs wgc_direct_encoder_input"
        );
        let gpu = GpuImage::upload(&self.gpu, image)?;
        self.encode_gpu(&gpu, idr, bitrate)
    }
}

fn encoded_from(raw: RawFrame, role: Role) -> Encoded {
    Encoded {
        bytes: raw.bytes,
        framing: None,
        unit: Unit::Whole,
        idr: raw.idr,
        after_invalidation: role.repair,
        ltr_marked: role.kept,
        frame_cap_bytes: None,
        reencoded: false,
        frame_cap_target: None,
        latency: Some(raw.ready_at.saturating_duration_since(raw.started)),
        ready_at: Some(raw.ready_at),
        presentation: Some(raw.presentation),
    }
}

fn static_hdr_headroom(stream: &Negotiated) -> usize {
    if stream.hdr
        && !stream.sdr_10bit
        && !stream.hlg()
        && stream.codec != 0
        && stream.chroma_packing == 0
    {
        STATIC_HDR_HEADROOM
    } else {
        0
    }
}

/// Whether changing static HDR10 metadata requires forcing an IDR frame so
/// `ensure_static_hdr_frame` delivers the updated SEI/OBU promptly.
fn should_request_hdr_idr(stream: &Negotiated, previous: &Metadata, next: &Metadata) -> bool {
    previous != next && static_hdr_headroom(stream) > 0
}

/// Consumes any pending HDR-metadata IDR request unconditionally before combining with
/// `idr` so an already-requested IDR does not short-circuit and force a duplicate IDR on
/// the next frame.
fn consume_idr_request(idr: bool, pending_hdr_idr: &mut bool) -> bool {
    let hdr_idr = std::mem::take(pending_hdr_idr);
    idr || hdr_idr
}

/// Ensures HDR10 PQ keyframes carry static mastering-display and content-light
/// metadata even if the driver omits it, matching the NVENC fallback.
fn ensure_static_hdr_frame(stream: &Negotiated, metadata: &Metadata, frame: &mut Encoded) {
    if !frame.idr || !stream.hdr || stream.sdr_10bit || stream.hlg() || stream.chroma_packing != 0 {
        return;
    }
    let Some(codec) = butterpollo_media_policy::hdr_dynamic::Codec::from_video_format(stream.codec)
    else {
        return;
    };
    let _ = butterpollo_media_policy::hdr_static_sei::ensure_static_hdr_metadata(
        codec,
        &mut frame.bytes,
        metadata,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key(now: Instant) -> RepeatKey {
        RepeatKey {
            source: (1920, 1080, Pixel::RgbaF16),
            acquired: now,
            origin: 42,
            luminance: [100.0f32.to_bits(), 1.0f32.to_bits()],
            display_in_hdr: Some(true),
            hdr_max_nits: 1000,
            surface_width: 1920,
            surface_height: 1080,
            surface_format: DXGI_FORMAT_P010.0 as u32,
            hdr: true,
            tone_map: false,
        }
    }

    #[test]
    fn repeat_cache_key_matches_only_identical_repeat_inputs() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(16);
        let base = sample_key(t0);

        // Exact repeat matches.
        assert!(repeat_entry_matches(true, true, &base, &base, true, true));

        // Cursor-only static-desktop update with unchanged nonzero origin matches.
        let mut cursor_only = base;
        cursor_only.acquired = t1;
        assert!(repeat_entry_matches(
            true,
            true,
            &base,
            &cursor_only,
            false,
            true
        ));

        // Flags and texture identity must match.
        assert!(!repeat_entry_matches(false, true, &base, &base, true, true));
        assert!(!repeat_entry_matches(true, false, &base, &base, true, true));
        assert!(!repeat_entry_matches(true, true, &base, &base, true, false));

        // Acquired mismatch with desktop_updated or zero/different origin invalidates.
        assert!(!repeat_entry_matches(
            true,
            true,
            &base,
            &cursor_only,
            true,
            true
        ));
        let mut zero_origin = base;
        zero_origin.origin = 0;
        let mut zero_origin_later = zero_origin;
        zero_origin_later.acquired = t1;
        assert!(!repeat_entry_matches(
            true,
            true,
            &zero_origin,
            &zero_origin_later,
            false,
            true
        ));
        let mut different_origin = cursor_only;
        different_origin.origin = 43;
        assert!(!repeat_entry_matches(
            true,
            true,
            &base,
            &different_origin,
            false,
            true
        ));

        // Every remaining RepeatKey field invalidates the cache.
        let mut changed = base;
        changed.source = (1280, 720, Pixel::RgbaF16);
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.source = (1920, 1080, Pixel::Bgra8);
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.luminance[0] = 200.0f32.to_bits();
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.luminance[1] = 1.5f32.to_bits();
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.display_in_hdr = Some(false);
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.hdr_max_nits = 600;
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.surface_width = 1280;
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.surface_height = 720;
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.surface_format = DXGI_FORMAT_NV12.0 as u32;
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.hdr = false;
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));

        changed = base;
        changed.tone_map = true;
        assert!(!repeat_entry_matches(
            true, true, &base, &changed, true, true
        ));
    }

    #[test]
    fn repeat_cache_cursor_invalidates_on_any_cursor_change() {
        let pixels_a: Arc<[u8]> = vec![1u8; 16 * 16 * 4].into();
        let pixels_b: Arc<[u8]> = vec![1u8; 16 * 16 * 4].into();
        let cached = CachedCursor {
            pixels: Arc::downgrade(&pixels_a),
            width: 16,
            height: 16,
            logic: false,
            position: [10, 20],
            sdr_white_nits: crate::cursor::quantize_sdr_white_nits(Some(120.0)),
        };

        assert!(cached.matches_parts(&pixels_a, 16, 16, false, [10, 20], Some(120.0)));
        assert!(!cached.matches_parts(&pixels_a, 16, 16, false, [11, 20], Some(120.0)));
        assert!(!cached.matches_parts(&pixels_a, 16, 16, false, [10, 20], Some(200.0)));
        assert!(!cached.matches_parts(&pixels_a, 16, 16, false, [10, 20], None));
        assert!(!cached.matches_parts(&pixels_a, 16, 16, true, [10, 20], Some(120.0)));
        assert!(!cached.matches_parts(&pixels_a, 32, 16, false, [10, 20], Some(120.0)));
        assert!(!cached.matches_parts(&pixels_a, 16, 32, false, [10, 20], Some(120.0)));
        assert!(!cached.matches_parts(&pixels_b, 16, 16, false, [10, 20], Some(120.0)));
    }

    #[test]
    fn hdr_metadata_change_requests_idr_only_when_static_hdr_headroom_applies() {
        let initial = Metadata::default();
        let updated = Metadata {
            maximum_nits: 1000,
            max_cll: 800,
            ..initial
        };
        let hevc_hdr = Negotiated {
            hdr: true,
            codec: 1,
            ..Default::default()
        };
        let av1_hdr = Negotiated {
            hdr: true,
            codec: 2,
            ..Default::default()
        };
        assert!(should_request_hdr_idr(&hevc_hdr, &initial, &updated));
        assert!(should_request_hdr_idr(&av1_hdr, &initial, &updated));
        assert!(
            !should_request_hdr_idr(&hevc_hdr, &updated, &updated),
            "identical metadata must not force an IDR"
        );

        let sdr = Negotiated {
            hdr: false,
            codec: 1,
            ..Default::default()
        };
        let sdr_10bit = Negotiated {
            hdr: true,
            sdr_10bit: true,
            codec: 1,
            ..Default::default()
        };
        let h264_hdr = Negotiated {
            hdr: true,
            codec: 0,
            ..Default::default()
        };
        let packed_444 = Negotiated {
            hdr: true,
            codec: 1,
            chroma_packing: 1,
            ..Default::default()
        };
        let hlg = Negotiated {
            hdr: true,
            codec: 1,
            hdr_format: rubylight_protocol::hdr::HLG,
            ..Default::default()
        };
        for stream in [sdr, sdr_10bit, h264_hdr, packed_444, hlg] {
            assert!(
                !should_request_hdr_idr(&stream, &initial, &updated),
                "no static HDR headroom for {stream:?}"
            );
        }
    }

    #[test]
    fn consume_idr_request_clears_pending_hdr_idr_even_when_idr_already_requested() {
        let mut pending = true;
        assert!(consume_idr_request(true, &mut pending));
        assert!(
            !pending,
            "an explicit IDR already satisfies the pending HDR IDR and must clear it"
        );
        assert!(
            !consume_idr_request(false, &mut pending),
            "following frame must not force a duplicate IDR"
        );

        pending = true;
        assert!(consume_idr_request(false, &mut pending));
        assert!(!pending);

        assert!(consume_idr_request(true, &mut pending));
        assert!(!pending);
        assert!(!consume_idr_request(false, &mut pending));
    }

    /// A dragged slider and the automatic bitrate ask with every picture. Each change costs an
    /// encoder and a keyframe.
    #[test]
    fn a_higher_rate_waits_and_a_clearly_lower_one_never_does() {
        let ms = Duration::from_millis;
        for (applied, requested, since, due) in [
            // The answer to a loss.
            (40_000, 30_000, ms(0), true),
            (40_000, 38_000, ms(0), false),
            (40_000, 38_000, ms(250), true),
            // Three times as much, but the next picture may ask for something else.
            (10_000, 30_000, ms(0), false),
            (10_000, 30_000, ms(999), false),
            (10_000, 30_000, ms(1_000), true),
            (40_000, 41_000, ms(1_000), false),
            (40_000, 41_000, ms(5_000), true),
        ] {
            assert_eq!(
                new_rate_due(applied, requested, since),
                due,
                "{applied} to {requested} after {since:?}"
            );
        }
    }
}
