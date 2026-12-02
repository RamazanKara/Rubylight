//! Host-side consumer for zero-copy in-driver encoding inside `rubylight-vdisplay`.
//!
//! Creates a sealed unnamed AU section + auto-reset ready event, duplicates minimal-rights
//! handles into `WUDFHost`, installs the session via `IOCTL_SET_ENCODE`, reads compressed
//! access units out of the shared section as [`crate::encoder::Encoded`] frames, and forwards
//! IDR, reference-invalidation, bitrate, and HDR10 metadata controls via `IOCTL_ENCODE_CTL`.

mod au_reader;
mod cursor;

pub use cursor::{VddCursorSnapshot, VddCursorSync};

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use butterpollo_config::config::Config;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_media_policy::vdd_encode::DriverBackend;
use rubylight_vdisplay_proto::control::{CAP_HARDWARE_CURSOR, CAP_IN_DRIVER_ENCODE};
use rubylight_vdisplay_proto::encode::{
    EncodeCtlRequest, SetEncodeReply, SetEncodeRequest, au, backend, ctl_op, flags, reply_flags,
    reply_status,
};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CreateEventW, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{Interface, PCWSTR, w};

use crate::capture::idd_push::{Remote, VddBridge, VddControl, VddOwned};
use crate::encoder::{Encoded, Unit};
use au_reader::{AuReader, AuView};
use cursor::VddCursorChannel;

/// Minimal rights on WUDFHost's duplicated section handle: map read/write only.
const SECTION_MAP_RW: u32 = 0x0004 | 0x0002;
/// Minimal rights on WUDFHost's duplicated event handle: `SetEvent` only.
const EVENT_MODIFY_STATE: u32 = 0x0002;

static NEXT_GENERATION: AtomicU32 = AtomicU32::new(1);

fn next_generation() -> u32 {
    loop {
        let g = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
            & rubylight_vdisplay_proto::encode::FrameToken::GENERATION_MASK;
        if g != 0 {
            return g;
        }
    }
}

/// Telemetry snapshot read directly from the driver's AU header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VddEncodeStats {
    pub bypass_active: bool,
    pub bypass_frames: u64,
    pub copy_frames: u64,
    pub dropped_total: u64,
    pub published_total: u64,
    pub applied_bitrate_kbps: u32,
    pub detached: u32,
    pub encoder_state: u32,
}

struct OwnedWinHandle(HANDLE);
// SAFETY: Win32 kernel handles are process-wide tokens; owned exclusively and closed once on Drop.
unsafe impl Send for OwnedWinHandle {}

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: sole owner of `self.0`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct MappedAu {
    _mapping: OwnedWinHandle,
    base: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}
// SAFETY: mapped view is process-wide; owned exclusively by `VddEncoderSession`.
unsafe impl Send for MappedAu {}

impl MappedAu {
    fn create(len: usize, sa: &SECURITY_ATTRIBUTES) -> Result<(Self, HANDLE)> {
        let size = u32::try_from(len).context("AU section size overflow")?;
        // SAFETY: `sa` points at a live security descriptor for this call; returned handle is owned.
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(sa),
                PAGE_READWRITE,
                0,
                size,
                PCWSTR::null(),
            )
            .context("CreateFileMappingW(AU section)")?
        };
        let mapping = OwnedWinHandle(mapping);
        // SAFETY: `mapping.0` is a live pagefile section of `len` bytes.
        let base = unsafe { MapViewOfFile(mapping.0, FILE_MAP_ALL_ACCESS, 0, 0, len) };
        if base.Value.is_null() {
            return Err(windows::core::Error::from_thread()).context("MapViewOfFile(AU section)");
        }
        let raw = mapping.0;
        Ok((
            Self {
                _mapping: mapping,
                base,
                len,
            },
            raw,
        ))
    }

    fn view(&self) -> AuView {
        // SAFETY: `self.base.Value` is a page-aligned live mapping of `self.len` bytes.
        unsafe { AuView::from_raw(self.base.Value.cast(), self.len) }
    }
}

impl Drop for MappedAu {
    fn drop(&mut self) {
        if !self.base.Value.is_null() {
            // SAFETY: sole owner of `self.base`, unmapped before `_mapping` drops.
            unsafe {
                let _ = UnmapViewOfFile(self.base);
            }
        }
    }
}

struct SdGuard(PSECURITY_DESCRIPTOR);
impl Drop for SdGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            unsafe {
                let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(self.0.0)));
            }
        }
    }
}

fn system_only_sd() -> Result<SdGuard> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // Protected SYSTEM + Administrators DACL (matching rubylight_vdisplay.inx); WUDFHost receives
    // minimal-access duplicated handles.
    // SAFETY: static wide SDDL string and live out-pointer.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .context("build SYSTEM-only SDDL for AU section")?;
    }
    Ok(SdGuard(sd))
}

/// Read DXGI HDR10 luminance metadata (`IDXGIOutput6::GetDesc1`) for `display_name` without
/// creating a D3D11 device. Falls back to [`butterpollo_media_policy::hdr::Metadata::default`]
/// when the output is unavailable.
pub fn display_hdr_metadata(display_name: &str) -> butterpollo_media_policy::hdr::Metadata {
    // SAFETY: DXGI enumeration only queries immutable output descriptors; all COM refs drop on return.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return butterpollo_media_policy::hdr::Metadata::default();
        };
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            adapter_idx += 1;
            let mut output_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(output_idx) {
                output_idx += 1;
                let Ok(output6) = output.cast::<IDXGIOutput6>() else {
                    continue;
                };
                let Ok(desc) = output6.GetDesc1() else {
                    continue;
                };
                let name = crate::text::from_wide(&desc.DeviceName);
                if name.eq_ignore_ascii_case(display_name) {
                    return butterpollo_media_policy::hdr::Metadata::display(
                        desc.MaxLuminance,
                        desc.MinLuminance,
                        desc.MaxFullFrameLuminance,
                    );
                }
            }
        }
    }
    butterpollo_media_policy::hdr::Metadata::default()
}

/// Live host handle to an in-driver hardware encoder session inside `rubylight-vdisplay`.
pub struct VddEncoderSession {
    control: Box<dyn VddControl>,
    monitor: VddOwned,
    remote: Remote,
    _mapped: MappedAu,
    ready_event: OwnedWinHandle,
    reader: AuReader,
    generation: u32,
    reply: SetEncodeReply,
    qpc_hz: u64,
    last_bitrate_kbps: u32,
    last_max_au_bytes: u32,
    last_hdr_payload: Option<[u8; 28]>,
    slice_blocks: u8,
    slice_index: u32,
    cursor: Option<VddCursorChannel>,
    cursor_failed: bool,
}

impl VddEncoderSession {
    /// Query whether the installed `rubylight-vdisplay` driver advertises `CAP_IN_DRIVER_ENCODE`
    /// and owns `display_name`.
    pub fn probe_support(display_name: &str, vdd: &dyn VddBridge) -> (bool, bool) {
        let owned = matches!(vdd.owned_display(display_name), Ok(Some(_)));
        let cap = vdd
            .open_control()
            .is_ok_and(|c| c.caps() & CAP_IN_DRIVER_ENCODE != 0);
        (owned, cap)
    }

    /// Resolve the render GPU PCI vendor ID and adapter name for the virtual monitor on
    /// `display_name` so eligibility can gate vendor-specific capabilities before opening an
    /// in-driver encode session.
    pub fn probe_adapter_info(display_name: &str, vdd: &dyn VddBridge) -> (Option<u32>, String) {
        let gpus = crate::capture::gpus().unwrap_or_default();
        if let Ok(Some(owned)) = vdd.owned_display(display_name)
            && let Ok(ctrl) = vdd.open_control()
            && let Ok(status) = ctrl.query(owned.session_id)
            && (status.render_luid_low != 0 || status.render_luid_high != 0)
            && let Some(gpu) = gpus
                .iter()
                .find(|g| g.luid == (status.render_luid_low, status.render_luid_high))
        {
            return (Some(gpu.vendor), gpu.name.clone());
        }
        // Before the first swap-chain assignment `render_luid` may be 0; if the system only has
        // one hardware vendor (e.g. single-GPU NVIDIA or AMD PC), report it directly.
        let mut vendors: Vec<u32> = gpus
            .iter()
            .map(|g| g.vendor)
            .filter(|&v| v == 0x1002 || v == 0x10de)
            .collect();
        vendors.sort_unstable();
        vendors.dedup();
        if vendors.len() == 1 {
            let v = vendors[0];
            let name = gpus
                .iter()
                .find(|g| g.vendor == v)
                .map(|g| g.name.clone())
                .unwrap_or_default();
            return (Some(v), name);
        }
        let name = gpus.first().map(|g| g.name.clone()).unwrap_or_default();
        (None, name)
    }

    /// Open a zero-copy in-driver encoder session on `display_name`.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        display_name: &str,
        stream: &Negotiated,
        backend: DriverBackend,
        allow_bypass: bool,
        wire_seq_base: u32,
        max_au_bytes: u32,
        config: &Config,
        vdd: &dyn VddBridge,
    ) -> Result<Self> {
        let monitor = vdd
            .owned_display(display_name)?
            .with_context(|| format!("{display_name} is not a Rubylight virtual display"))?;
        let control = vdd.open_control()?;
        if control.caps() & CAP_IN_DRIVER_ENCODE == 0 {
            bail!("installed rubylight-vdisplay driver does not report CAP_IN_DRIVER_ENCODE");
        }
        let status = control.query(monitor.session_id)?;
        let remote = Remote::open(monitor.wudf_pid)?;

        let fps = (stream.fps_millihz() / 1000).max(1);
        let base_heap = au::heap_bytes_for(stream.bitrate_kbps.max(20_000), fps);
        let min_res_heap = if u64::from(stream.width) * u64::from(stream.height) >= 2560 * 1440 {
            4 * 1024 * 1024
        } else {
            au::HEAP_MIN_BYTES
        };
        let heap_bytes = base_heap.max(min_res_heap).min(au::HEAP_MAX_BYTES);
        let section_bytes = au::section_bytes(heap_bytes);

        let sd = system_only_sd()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0.0,
            bInheritHandle: false.into(),
        };
        let (mapped, section_handle) = MappedAu::create(section_bytes as usize, &sa)?;
        // SAFETY: `sa` is valid for this call; returned event is owned here.
        let ready_event = OwnedWinHandle(
            unsafe { CreateEventW(Some(&sa), false, false, PCWSTR::null()) }
                .context("CreateEventW(AU ready)")?,
        );
        mapped.view().stamp_header(heap_bytes, wire_seq_base);

        let remote_section = remote.duplicate_with_access(section_handle, SECTION_MAP_RW)?;
        let remote_event = match remote.duplicate_with_access(ready_event.0, EVENT_MODIFY_STATE) {
            Ok(h) => h,
            Err(err) => {
                remote.close(remote_section);
                return Err(err);
            }
        };

        let mut enc_flags = 0u32;
        if stream.hdr {
            enc_flags |= flags::HDR | flags::TEN_BIT;
        } else if stream.ten_bit() {
            enc_flags |= flags::TEN_BIT;
        }
        if stream.hlg() {
            enc_flags |= flags::HLG;
        }
        if stream.full_range() {
            enc_flags |= flags::FULL_RANGE;
        }
        if stream.yuv444 {
            enc_flags |= flags::YUV444;
        }
        if stream.intra_refresh {
            enc_flags |= flags::INTRA_REFRESH;
        }
        if stream.vrr_low_latency {
            enc_flags |= flags::VRR;
        }
        if allow_bypass {
            enc_flags |= flags::ALLOW_BYPASS;
        }

        let quality_preset = match config.get("amd_quality", "speed") {
            "balanced" => 1,
            "quality" => 2,
            _ => 0,
        };
        let policy_slices =
            butterpollo_media_policy::encoder_policy::slice_delivery(config, stream);
        let requested_slices = u32::from(policy_slices).max(stream.slices);
        let generation = next_generation();
        let req = SetEncodeRequest {
            session_id: monitor.session_id,
            generation,
            wire_seq_base,
            codec: u32::from(stream.codec),
            backend: backend.wire(),
            width: stream.width,
            height: stream.height,
            fps_millihz: stream.fps_millihz(),
            bitrate_kbps: stream.bitrate_kbps.max(500),
            flags: enc_flags,
            color_matrix: u32::from(stream.color_matrix()),
            ltr_frames: config.integer("amd_ltr_frames", 4).clamp(0, 8) as u32,
            max_ref_frames: stream.references,
            slices: requested_slices,
            quality_preset,
            adapter_luid_low: status.render_luid_low,
            adapter_luid_high: status.render_luid_high,
            section_bytes,
            max_au_bytes,
            section: remote_section,
            event: remote_event,
        };

        let reply = match control.set_encode(&req) {
            Ok(r) => r,
            Err(err) => {
                // IOCTL failed before driver adopted the handles: reap them in WUDFHost.
                remote.close(remote_section);
                remote.close(remote_event);
                return Err(err);
            }
        };
        if reply.status != reply_status::OK {
            bail!(
                "rubylight-vdisplay declined in-driver encode (status={}, hresult={:#x})",
                reply.status,
                reply.hresult
            );
        }

        let reader = AuReader::new(mapped.view(), generation, wire_seq_base);
        let qpc_hz = crate::timing::qpc_frequency().max(1);
        let slice_blocks = if reply.flags & reply_flags::SUBFRAME_SLICES != 0 {
            policy_slices.max(if requested_slices > 1 {
                requested_slices.min(4) as u8
            } else {
                0
            })
        } else {
            0
        };
        tracing::info!(
            display = %display_name,
            generation,
            backend = reply.backend_used,
            bitrate_kbps = reply.applied_bitrate_kbps,
            max_au_bytes,
            direct_rgb = (reply.flags & reply_flags::DIRECT_RGB) != 0,
            bypass = (reply.flags & reply_flags::BYPASS_ELIGIBLE) != 0,
            studio_range = (reply.flags & reply_flags::STUDIO_RANGE) != 0,
            slice_blocks,
            "in-driver virtual display encoder opened"
        );
        Ok(Self {
            control,
            monitor,
            remote,
            _mapped: mapped,
            ready_event,
            reader,
            generation,
            reply,
            qpc_hz,
            last_bitrate_kbps: reply.applied_bitrate_kbps,
            last_max_au_bytes: max_au_bytes,
            last_hdr_payload: None,
            slice_blocks,
            slice_index: 0,
            cursor: None,
            cursor_failed: false,
        })
    }

    pub const fn reply(&self) -> SetEncodeReply {
        self.reply
    }

    /// Short session label matching `Session::encoder` (`"vdd-amf"`, `"vdd-nvenc"`, etc.).
    pub const fn encoder_name(&self) -> &'static str {
        match self.reply.backend_used {
            backend::AMF => "vdd-amf",
            backend::NVENC => "vdd-nvenc",
            _ => "vdd-in-driver",
        }
    }

    /// Active subframe slice block count (`0` when whole-frame output is active).
    pub const fn slice_blocks(&self) -> u8 {
        self.slice_blocks
    }

    /// Arm, poll, or disarm `rubylight-vdisplay`'s opt-in hardware cursor channel so zero-copy
    /// in-driver encoding and zero-latency client-drawn cursors work together.
    pub fn sync_hardware_cursor(&mut self, want_separated: bool) -> VddCursorSync {
        if !want_separated {
            if let Some(ch) = self.cursor.take() {
                let _ = self
                    .control
                    .clear_hardware_cursor(self.monitor.session_id, ch.generation());
            }
            self.cursor_failed = false;
            return VddCursorSync::default();
        }
        if self.cursor.is_none() && !self.cursor_failed {
            if self.control.caps() & CAP_HARDWARE_CURSOR == 0 {
                self.cursor_failed = true;
                return VddCursorSync::default();
            }
            match system_only_sd().and_then(|sd| {
                let sa = SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: sd.0.0,
                    bInheritHandle: false.into(),
                };
                VddCursorChannel::attach(
                    self.control.as_ref(),
                    &self.remote,
                    self.monitor.session_id,
                    &sa,
                )
            }) {
                Ok(ch) => {
                    tracing::info!(
                        generation = ch.generation(),
                        "in-driver encode attached Rubylight hardware cursor separation"
                    );
                    self.cursor = Some(ch);
                }
                Err(error) => {
                    self.cursor_failed = true;
                    tracing::warn!(
                        error = %format!("{error:#}"),
                        "hardware cursor separation unavailable during in-driver encode; keeping OS cursor in video"
                    );
                    return VddCursorSync::default();
                }
            }
        }
        self.cursor
            .as_mut()
            .map_or_else(VddCursorSync::default, VddCursorChannel::sync)
    }

    /// Block up to `timeout_ms` for either the driver's AU ready event or a hardware cursor update.
    pub fn wait_ready(&self, timeout_ms: u32) -> bool {
        if let Some(ch) = &self.cursor {
            let handles = [self.ready_event.0, ch.event_raw()];
            // SAFETY: both event handles are owned by `self` and live for the session's lifetime.
            let res = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
            res == WAIT_OBJECT_0 || res.0 == WAIT_OBJECT_0.0 + 1
        } else {
            // SAFETY: `self.ready_event.0` is live for the session's lifetime.
            unsafe { WaitForSingleObject(self.ready_event.0, timeout_ms) == WAIT_OBJECT_0 }
        }
    }

    /// Drain all currently published access units into [`Encoded`] frames.
    pub fn poll_encoded(&mut self) -> Result<Vec<Encoded>> {
        let mut out = Vec::new();
        let now = Instant::now();
        while let Some(au) = self.reader.take_next()? {
            let idr = (au.flags & au::AU_KEYFRAME) != 0;
            let encode_us = if au.qpc_published > au.qpc_submit && au.qpc_submit != 0 {
                (au.qpc_published - au.qpc_submit).saturating_mul(1_000_000) / self.qpc_hz
            } else {
                0
            };
            let latency = (encode_us > 0).then(|| Duration::from_micros(encode_us));
            let presentation = if au.qpc_published > au.qpc_pts && au.qpc_pts != 0 {
                let age_us =
                    (au.qpc_published - au.qpc_pts).saturating_mul(1_000_000) / self.qpc_hz;
                now.checked_sub(Duration::from_micros(age_us)).or(Some(now))
            } else {
                Some(now)
            };
            let unit = unit_from_au_flags(au.flags, &mut self.slice_index);
            out.push(Encoded {
                framing: None,
                bytes: au.data,
                unit,
                idr,
                after_invalidation: (au.flags & au::AU_RECOVERY_ANCHOR) != 0,
                frame_cap_bytes: (self.last_max_au_bytes > 0)
                    .then_some(u64::from(self.last_max_au_bytes)),
                reencoded: false,
                frame_cap_target: None,
                latency,
                presentation,
            });
        }
        Ok(out)
    }

    pub fn request_keyframe(&self) -> Result<()> {
        self.control.encode_ctl(&EncodeCtlRequest::simple(
            self.monitor.session_id,
            ctl_op::REQUEST_KEYFRAME,
            0,
            0,
        ))
    }

    pub fn invalidate_ref_frames(&self, first: u32, last: u32) -> Result<()> {
        self.control.encode_ctl(&EncodeCtlRequest::simple(
            self.monitor.session_id,
            ctl_op::INVALIDATE_REF_FRAMES,
            first,
            last,
        ))
    }

    pub fn set_bitrate(&mut self, kbps: u32) -> Result<()> {
        if kbps == self.last_bitrate_kbps || kbps == 0 {
            return Ok(());
        }
        self.last_bitrate_kbps = kbps;
        self.control.encode_ctl(&EncodeCtlRequest::simple(
            self.monitor.session_id,
            ctl_op::RECONFIGURE_BITRATE,
            kbps,
            0,
        ))
    }

    /// Update the in-driver encoder's per-frame compressed AU byte cap (`MaxAUSize`), skipping
    /// small upward jitter (<10%) while immediately honouring decreases.
    pub fn set_max_au_bytes(&mut self, bytes: u32) -> Result<()> {
        if bytes == 0 || bytes == self.last_max_au_bytes {
            return Ok(());
        }
        let prev = self.last_max_au_bytes;
        if prev > 0 && bytes > prev && u64::from(bytes - prev) * 10 <= u64::from(prev) {
            return Ok(());
        }
        self.last_max_au_bytes = bytes;
        self.control.encode_ctl(&EncodeCtlRequest::simple(
            self.monitor.session_id,
            ctl_op::SET_MAX_AU_BYTES,
            bytes,
            0,
        ))
    }

    pub fn set_hdr_metadata(&self, payload: [u8; 28]) -> Result<()> {
        let req = EncodeCtlRequest {
            session_id: self.monitor.session_id,
            op: ctl_op::SET_HDR_META,
            arg0: 0,
            arg1: 0,
            payload,
        };
        self.control.encode_ctl(&req)
    }

    /// Encode static HDR10 mastering metadata into AMF's 28-byte `AMFHDRMetadata` layout
    /// (HEVC 1/50000 chroma + 1/10000 nit luminance; AV1 0.16 chroma + 24.8 / 18.14 luminance)
    /// and send it only when it changes.
    pub fn set_hdr_metadata_from(
        &mut self,
        codec: u8,
        metadata: butterpollo_media_policy::hdr::Metadata,
    ) -> Result<()> {
        let av1 = codec == 2;
        let chroma = |pair: [u16; 2]| {
            if av1 {
                pair.map(|value| (u32::from(value) * 65536 / 50000).min(65535) as u16)
            } else {
                pair
            }
        };
        let red = chroma(metadata.primaries[0]);
        let green = chroma(metadata.primaries[1]);
        let blue = chroma(metadata.primaries[2]);
        let white = chroma(metadata.white);
        let max_lum = u32::from(metadata.maximum_nits) * if av1 { 256 } else { 10000 };
        let min_lum = if av1 {
            u32::from(metadata.minimum) * 16384 / 10000
        } else {
            u32::from(metadata.minimum)
        };
        let mut payload = [0u8; 28];
        payload[0..2].copy_from_slice(&red[0].to_le_bytes());
        payload[2..4].copy_from_slice(&red[1].to_le_bytes());
        payload[4..6].copy_from_slice(&green[0].to_le_bytes());
        payload[6..8].copy_from_slice(&green[1].to_le_bytes());
        payload[8..10].copy_from_slice(&blue[0].to_le_bytes());
        payload[10..12].copy_from_slice(&blue[1].to_le_bytes());
        payload[12..14].copy_from_slice(&white[0].to_le_bytes());
        payload[14..16].copy_from_slice(&white[1].to_le_bytes());
        payload[16..20].copy_from_slice(&max_lum.to_le_bytes());
        payload[20..24].copy_from_slice(&min_lum.to_le_bytes());
        payload[24..26].copy_from_slice(&metadata.max_cll.to_le_bytes());
        payload[26..28].copy_from_slice(&metadata.max_fall.to_le_bytes());
        if self.last_hdr_payload == Some(payload) {
            return Ok(());
        }
        self.set_hdr_metadata(payload)?;
        self.last_hdr_payload = Some(payload);
        Ok(())
    }

    pub fn is_wedged(&self) -> bool {
        if self.remote.has_exited() {
            return true;
        }
        let h = self.reader.view().header();
        h.encoder_state == au::ENCODER_WEDGED
            || h.encoder_state == au::ENCODER_CLOSED
            || h.detached > 0
    }

    pub fn telemetry(&self) -> VddEncodeStats {
        let h = self.reader.view().header();
        VddEncodeStats {
            bypass_active: h.bypass_active != 0,
            bypass_frames: h.bypass_frames,
            copy_frames: h.copy_frames,
            dropped_total: h.dropped_total,
            published_total: h.published_total,
            applied_bitrate_kbps: h.applied_bitrate_kbps,
            detached: h.detached,
            encoder_state: h.encoder_state,
        }
    }
}

impl Drop for VddEncoderSession {
    fn drop(&mut self) {
        if let Some(ch) = self.cursor.take() {
            let _ = self
                .control
                .clear_hardware_cursor(self.monitor.session_id, ch.generation());
        }
        let _ = self.control.encode_ctl(&EncodeCtlRequest::simple(
            self.monitor.session_id,
            ctl_op::CLOSE,
            self.generation,
            0,
        ));
    }
}

fn unit_from_au_flags(au_flags: u32, slice_index: &mut u32) -> Unit {
    let first = (au_flags & au::AU_FIRST) != 0;
    let last = (au_flags & au::AU_LAST) != 0;
    match (first, last) {
        (true, true) => {
            *slice_index = 0;
            Unit::Whole
        }
        (true, false) => {
            *slice_index = 1;
            Unit::Slice { index: 0 }
        }
        (false, false) => {
            let idx = *slice_index;
            *slice_index = idx.saturating_add(1);
            Unit::Slice { index: idx }
        }
        (false, true) => {
            let idx = *slice_index;
            *slice_index = 0;
            Unit::Last { index: idx }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn au_flags_map_whole_and_multi_slice_units() {
        let mut idx = 0;
        assert_eq!(
            unit_from_au_flags(au::AU_FIRST | au::AU_LAST, &mut idx),
            Unit::Whole
        );
        assert_eq!(idx, 0);

        assert_eq!(
            unit_from_au_flags(au::AU_FIRST, &mut idx),
            Unit::Slice { index: 0 }
        );
        assert_eq!(unit_from_au_flags(0, &mut idx), Unit::Slice { index: 1 });
        assert_eq!(unit_from_au_flags(0, &mut idx), Unit::Slice { index: 2 });
        assert_eq!(
            unit_from_au_flags(au::AU_LAST, &mut idx),
            Unit::Last { index: 3 }
        );
        assert_eq!(idx, 0);

        // Next whole frame (e.g. joined IDR) resets cleanly.
        assert_eq!(
            unit_from_au_flags(au::AU_FIRST | au::AU_LAST | au::AU_KEYFRAME, &mut idx),
            Unit::Whole
        );
        assert_eq!(idx, 0);
    }
}
