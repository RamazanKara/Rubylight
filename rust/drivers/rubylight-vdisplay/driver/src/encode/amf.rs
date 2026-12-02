//! Zero-copy D3D11 AMD AMF in-driver hardware encoder (`amfrt64.dll`).
//!
//! Adapted from punktfunk's `pf-encode-win` `amf.rs` by Enrico Bühler (unom),
//! MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>).
//!
//! Runs directly on the swap chain's pooled `ID3D11Device` inside `WUDFHost`, ingesting
//! `AMF_SURFACE_BGRA` (SDR 8-bit) and `AMF_SURFACE_RGBA_F16` (HDR scRGB) directly without
//! any 3D/compute colour-conversion pass. A dedicated `rlvd-amf-out` thread blocks in
//! `QueryOutput` (50 ms `QueryTimeout`), extracts compressed bytes, releases the `AMFBuffer`
//! immediately, and signals a manual-reset `ready` event for `rlvd-encode`.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use rubylight_vdisplay_proto::encode::{SetEncodeRequest, codec, flags, reply_flags};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::{ResetEvent, SetEvent};
use windows::core::{Interface, PCWSTR, s, w};

use super::amf_sys::{self as sys, AmfVariant};
use super::pool::EncodePool;
use crate::registry::lock;
use crate::worker::{Mmcss, OwnedHandle};

/// Maximum `QueryTimeout` on the dedicated retrieve thread (ms).
const AMF_QUERY_TIMEOUT_MS: i64 = 50;

/// One finished compressed access unit (or slice) returned by the AMF retrieve thread.
pub struct EncodedAu {
    pub bytes: Vec<u8>,
    pub keyframe: bool,
    pub first: bool,
    pub last: bool,
    pub slot: usize,
    pub source_seq: u64,
    pub present_qpc: u64,
    pub submit_qpc: u64,
    pub repeat: bool,
}

/// Metadata tracked for each submitted frame until `rlvd-amf-out` retrieves its AU.
struct PendingSubmit {
    pts: i64,
    slot: usize,
    source_seq: u64,
    present_qpc: u64,
    submit_qpc: u64,
    requested_idr: bool,
    repeat: bool,
    /// Keeps the D3D11 texture (either pool slot or `DIRECT` surface) alive until its AU arrives.
    _texture: ID3D11Texture2D,
}

struct AmfLib {
    factory: *mut sys::AmfFactory,
}
// SAFETY: `factory` is the process-global AMFInit singleton; `amfrt64.dll` is never unloaded.
unsafe impl Send for AmfLib {}
// SAFETY: AMF documents factory creation as thread-safe; no interior Rust mutation.
unsafe impl Sync for AmfLib {}

fn load_amf() -> Result<&'static AmfLib, &'static str> {
    static LIB: OnceLock<Result<AmfLib, &'static str>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: SYSTEM32-only DLL load of `amfrt64.dll`, resolving `AMFQueryVersion` and
        // `AMFInit` matching `core/Factory.h`. Module stays loaded for process lifetime.
        unsafe {
            let module = LoadLibraryExW(w!("amfrt64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| "amfrt64.dll unavailable")?;
            let qv = GetProcAddress(module, s!("AMFQueryVersion"))
                .ok_or("amfrt64.dll missing AMFQueryVersion")?;
            let init =
                GetProcAddress(module, s!("AMFInit")).ok_or("amfrt64.dll missing AMFInit")?;
            let qv: sys::AmfQueryVersionFn = core::mem::transmute(qv);
            let init: sys::AmfInitFn = core::mem::transmute(init);
            let mut version = 0u64;
            if qv(&mut version) != sys::AMF_OK || version < sys::AMF_MIN_VERSION {
                return Err("AMF runtime too old");
            }
            let init_ver = sys::AMF_HEADER_VERSION.min(version);
            let mut factory: *mut sys::AmfFactory = ptr::null_mut();
            if init(init_ver, &mut factory) != sys::AMF_OK || factory.is_null() {
                return Err("AMFInit failed");
            }
            Ok(AmfLib { factory })
        }
    })
    .as_ref()
    .map_err(|&e| e)
}

struct ContextGuard(*mut sys::AmfContext);
// SAFETY: AMF contexts have no thread affinity; owned exclusively by `AmfEncoder`.
unsafe impl Send for ContextGuard {}

impl Drop for ContextGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: sole owner of live `AmfContext`; Terminate before Release.
            unsafe {
                let vtbl = &*(*self.0).vtbl;
                let _ = (vtbl.terminate)(self.0);
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

struct Component(*mut sys::AmfComponent);
// SAFETY: AMF allows concurrent `QueryOutput` on the retrieve thread while the encode thread
// calls `SubmitInput` / property updates. `Terminate`/`Release` run only after thread join.
unsafe impl Send for Component {}
// SAFETY: see above.
unsafe impl Sync for Component {}

impl Component {
    fn set_prop(&self, name: PCWSTR, val: AmfVariant) -> sys::AmfResult {
        // SAFETY: live component; `name` is NUL-terminated UTF-16.
        unsafe { ((*(*self.0).vtbl).set_property)(self.0, name.as_ptr(), val) }
    }

    fn set_rate(&self, name: PCWSTR, ask: i64, ceiling: &AtomicI64) -> Option<i64> {
        let ask = match ceiling.load(Ordering::Relaxed) {
            0 => ask,
            known => ask.min(known),
        };
        match self.set_prop(name, AmfVariant::from_i64(ask)) {
            sys::AMF_OK => return Some(ask),
            sys::AMF_OUT_OF_RANGE => {}
            _ => return None,
        }
        let (mut lo, mut hi) = (0i64, ask);
        while hi - lo > 1_000_000 {
            let mid = lo + (hi - lo) / 2;
            if self.set_prop(name, AmfVariant::from_i64(mid)) == sys::AMF_OK {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let fit = (lo > 0 && self.set_prop(name, AmfVariant::from_i64(lo)) == sys::AMF_OK)
            .then_some(lo)?;
        ceiling.store(fit, Ordering::Relaxed);
        Some(fit)
    }
}

impl Drop for Component {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: sole remaining owner after retrieve thread joined; Flush+Terminate+Release.
            unsafe {
                let vtbl = &*(*self.0).vtbl;
                let _ = (vtbl.flush)(self.0);
                let _ = (vtbl.terminate)(self.0);
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

struct Props {
    component: PCWSTR,
    usage: PCWSTR,
    usage_ull: i64,
    rc_method: PCWSTR,
    rc_vbr_lat: i64,
    target_bitrate: PCWSTR,
    peak_bitrate: PCWSTR,
    vbv_size: PCWSTR,
    skip_frame: PCWSTR,
    quality_preset: PCWSTR,
    quality_values: [i64; 3], // [speed, balanced, quality]
    lowlatency: PCWSTR,
    lowlatency_val: AmfVariant,
    frame_size: PCWSTR,
    framerate: PCWSTR,
    color_bit_depth: PCWSTR,
    max_au_size: PCWSTR,
    gop_prop: PCWSTR,
    gop_val: i64,
    force_pic: PCWSTR,
    force_idr: i64,
    insert_headers: [Option<PCWSTR>; 2],
    out_data_type: PCWSTR,
    out_key_max: i64,
    query_timeout: PCWSTR,
    out_profile: PCWSTR,
    out_transfer: PCWSTR,
    out_primaries: PCWSTR,
    out_full_range: PCWSTR,
    in_profile: PCWSTR,
    in_transfer: PCWSTR,
    in_primaries: PCWSTR,
    in_full_range: PCWSTR,
    hdr_metadata: Option<PCWSTR>,
    max_refs: PCWSTR,
    multi_hw_instance: Option<PCWSTR>,
    smart_access_video: PCWSTR,
    output_mode: Option<PCWSTR>,
    slices_per_frame: Option<PCWSTR>,
    out_buf_type: Option<PCWSTR>,
}

fn props_for(c: u32) -> Props {
    match c {
        codec::H264 => Props {
            component: w!("AMFVideoEncoderVCE_AVC"),
            usage: w!("Usage"),
            usage_ull: 1,
            rc_method: w!("RateControlMethod"),
            rc_vbr_lat: 3,
            target_bitrate: w!("TargetBitrate"),
            peak_bitrate: w!("PeakBitrate"),
            vbv_size: w!("VBVBufferSize"),
            skip_frame: w!("RateControlSkipFrameEnable"),
            quality_preset: w!("QualityPreset"),
            quality_values: [1, 0, 2],
            lowlatency: w!("LowLatencyInternal"),
            lowlatency_val: AmfVariant::from_bool(true),
            frame_size: w!("FrameSize"),
            framerate: w!("FrameRate"),
            color_bit_depth: w!("ColorBitDepth"),
            max_au_size: w!("MaxAUSize"),
            gop_prop: w!("IDRPeriod"),
            gop_val: 0,
            force_pic: w!("ForcePictureType"),
            force_idr: 2,
            insert_headers: [Some(w!("InsertSPS")), Some(w!("InsertPPS"))],
            out_data_type: w!("OutputDataType"),
            out_key_max: 0,
            query_timeout: w!("QueryTimeout"),
            out_profile: w!("OutColorProfile"),
            out_transfer: w!("OutColorTransferChar"),
            out_primaries: w!("OutColorPrimaries"),
            out_full_range: w!("FullRangeColor"),
            in_profile: w!("InColorProfile"),
            in_transfer: w!("InColorTransferChar"),
            in_primaries: w!("InColorPrimaries"),
            in_full_range: w!("InputFullRangeColor"),
            hdr_metadata: None,
            max_refs: w!("MaxNumRefFrames"),
            multi_hw_instance: None,
            smart_access_video: w!("EnableEncoderSmartAccessVideo"),
            output_mode: Some(w!("OutputMode")),
            slices_per_frame: Some(w!("SlicesPerFrame")),
            out_buf_type: Some(w!("OutputBufferType")),
        },
        codec::HEVC => Props {
            component: w!("AMFVideoEncoderHW_HEVC"),
            usage: w!("HevcUsage"),
            usage_ull: 1,
            rc_method: w!("HevcRateControlMethod"),
            rc_vbr_lat: 1,
            target_bitrate: w!("HevcTargetBitrate"),
            peak_bitrate: w!("HevcPeakBitrate"),
            vbv_size: w!("HevcVBVBufferSize"),
            skip_frame: w!("HevcRateControlSkipFrameEnable"),
            quality_preset: w!("HevcQualityPreset"),
            quality_values: [10, 5, 0],
            lowlatency: w!("LowLatencyInternal"),
            lowlatency_val: AmfVariant::from_bool(true),
            frame_size: w!("HevcFrameSize"),
            framerate: w!("HevcFrameRate"),
            color_bit_depth: w!("HevcColorBitDepth"),
            max_au_size: w!("HevcMaxAUSize"),
            gop_prop: w!("HevcGOPSize"),
            gop_val: 0,
            force_pic: w!("HevcForcePictureType"),
            force_idr: 2,
            insert_headers: [Some(w!("HevcInsertHeader")), None],
            out_data_type: w!("HevcOutputDataType"),
            out_key_max: 0,
            query_timeout: w!("HevcQueryTimeout"),
            out_profile: w!("HevcOutColorProfile"),
            out_transfer: w!("HevcOutColorTransferChar"),
            out_primaries: w!("HevcOutColorPrimaries"),
            out_full_range: w!("HevcNominalRange"),
            in_profile: w!("HevcInColorProfile"),
            in_transfer: w!("HevcInColorTransferChar"),
            in_primaries: w!("HevcInColorPrimaries"),
            in_full_range: w!("HevcInputFullRangeColor"),
            hdr_metadata: Some(w!("HevcInHDRMetadata")),
            max_refs: w!("HevcMaxNumRefFrames"),
            multi_hw_instance: Some(w!("HevcMultiHwInstanceEncode")),
            smart_access_video: w!("HevcEnableEncoderSmartAccessVideo"),
            output_mode: Some(w!("HevcOutputMode")),
            slices_per_frame: Some(w!("HevcSlicesPerFrame")),
            out_buf_type: Some(w!("HevcOutputBufferType")),
        },
        _ => Props {
            component: w!("AMFVideoEncoderHW_AV1"),
            usage: w!("Av1Usage"),
            usage_ull: 2,
            rc_method: w!("Av1RateControlMethod"),
            rc_vbr_lat: 1,
            target_bitrate: w!("Av1TargetBitrate"),
            peak_bitrate: w!("Av1PeakBitrate"),
            vbv_size: w!("Av1VBVBufferSize"),
            skip_frame: w!("Av1RateControlSkipFrameEnable"),
            quality_preset: w!("Av1QualityPreset"),
            quality_values: [100, 70, 30],
            lowlatency: w!("Av1EncodingLatencyMode"),
            lowlatency_val: AmfVariant::from_i64(3), // LOWEST_LATENCY
            frame_size: w!("Av1FrameSize"),
            framerate: w!("Av1FrameRate"),
            color_bit_depth: w!("Av1ColorBitDepth"),
            max_au_size: w!("Av1MaxCompressedFrameSize"),
            gop_prop: w!("Av1GOPSize"),
            gop_val: 0,
            force_pic: w!("Av1ForceFrameType"),
            force_idr: 1,
            insert_headers: [Some(w!("Av1ForceInsertSequenceHeader")), None],
            out_data_type: w!("Av1OutputFrameType"),
            out_key_max: 0,
            query_timeout: w!("Av1QueryTimeout"),
            out_profile: w!("Av1OutputColorProfile"),
            out_transfer: w!("Av1OutputColorTransferChar"),
            out_primaries: w!("Av1OutputColorPrimaries"),
            out_full_range: w!("Av1NominalRange"),
            in_profile: w!("Av1InputColorProfile"),
            in_transfer: w!("Av1InputColorTransferChar"),
            in_primaries: w!("Av1InputColorPrimaries"),
            in_full_range: w!("Av1InputFullRangeColor"),
            hdr_metadata: Some(w!("Av1InHDRMetadata")),
            max_refs: w!("Av1MaxNumRefFrames"),
            multi_hw_instance: Some(w!("Av1MultiHwInstanceEncode")),
            smart_access_video: w!("Av1EnableEncoderSmartAccessVideo"),
            output_mode: None,
            slices_per_frame: None,
            out_buf_type: None,
        },
    }
}

struct SharedQueue {
    pool: Arc<EncodePool>,
    generation: u32,
    pending: Mutex<VecDeque<PendingSubmit>>,
    ready: Mutex<VecDeque<EncodedAu>>,
    error: Mutex<Option<String>>,
    ready_event: OwnedHandle,
    wanted: AtomicBool,
    stop: AtomicBool,
}

/// Live in-driver AMD AMF encoder session.
pub struct AmfEncoder {
    context: ContextGuard,
    component: Arc<Component>,
    props: Props,
    shared: Arc<SharedQueue>,
    retrieve_thread: Option<JoinHandle<()>>,
    codec: u32,
    is_ten_bit: bool,
    dxgi_format: DXGI_FORMAT,
    fps: u32,
    applied_bitrate_kbps: u32,
    max_au_bytes: u32,
    reply_flags: u32,
    rate_ceiling: AtomicI64,
    next_pts: i64,
    force_idr: bool,
    pending_hdr: Option<[u8; 28]>,
}

/// Detect AMD GPU vendor (`0x1002`) and whether the device is RDNA4 (Navi 44/48,
/// `0x7550..=0x759F`), whose AMF BGRA CSC always writes studio-range luma.
pub fn probe_amd_adapter(device: &ID3D11Device) -> Option<(u32, bool)> {
    let dxgi: IDXGIDevice = device.cast().ok()?;
    // SAFETY: live DXGI device and adapter.
    let desc = unsafe { dxgi.GetAdapter().ok()?.GetDesc().ok()? };
    if desc.VendorId != 0x1002 {
        return None;
    }
    let is_rdna4 = (0x7550..=0x759F).contains(&desc.DeviceId);
    Some((desc.DeviceId, is_rdna4))
}

impl AmfEncoder {
    pub fn open(
        device: &ID3D11Device,
        req: &SetEncodeRequest,
        surface_dxgi_format: DXGI_FORMAT,
        pool: Arc<EncodePool>,
    ) -> Result<Self, (i32, &'static str)> {
        if req.flags & flags::YUV444 != 0 {
            return Err((sys::AMF_OK + 10, "yuv444-unsupported"));
        }
        let is_hdr = req.flags & flags::HDR != 0;
        let is_ten_bit = req.flags & flags::TEN_BIT != 0 || is_hdr;
        if is_ten_bit && req.codec == codec::H264 {
            return Err((sys::AMF_OK + 10, "h264-10bit"));
        }
        let Some((_dev_id, is_rdna4)) = probe_amd_adapter(device) else {
            return Err((-1, "not-amd"));
        };
        let lib = load_amf().map_err(|_| (-2, "amfrt-load"))?;

        let mut raw_ctx: *mut sys::AmfContext = ptr::null_mut();
        // SAFETY: `lib.factory` is the live AMF singleton.
        let r = unsafe { ((*(*lib.factory).vtbl).create_context)(lib.factory, &mut raw_ctx) };
        if r != sys::AMF_OK || raw_ctx.is_null() {
            return Err((r, "amf-context"));
        }
        let context = ContextGuard(raw_ctx);

        // SAFETY: `device` is the swap chain's live multithread-protected `ID3D11Device`.
        let r = unsafe {
            ((*(*context.0).vtbl).init_dx11)(context.0, device.as_raw(), sys::AMF_DX11_1)
        };
        if r != sys::AMF_OK {
            return Err((r, "amf-init-dx11"));
        }

        let props = props_for(req.codec);
        let mut raw_comp: *mut sys::AmfComponent = ptr::null_mut();
        // SAFETY: `lib.factory` and `context.0` are live.
        let r = unsafe {
            ((*(*lib.factory).vtbl).create_component)(
                lib.factory,
                context.0,
                props.component.as_ptr(),
                &mut raw_comp,
            )
        };
        if r != sys::AMF_OK || raw_comp.is_null() {
            return Err((r, "amf-component"));
        }
        let component = Arc::new(Component(raw_comp));

        let requested_full = req.flags & flags::FULL_RANGE != 0;
        // RDNA4 BGRA CSC always writes studio samples (punktfunk measurement).
        let effective_full = if !is_hdr && is_rdna4 {
            false
        } else {
            requested_full
        };
        let fps = req.fps().max(1);

        let _ = component.set_prop(props.usage, AmfVariant::from_i64(props.usage_ull));
        let q_idx = (req.quality_preset as usize).min(2);
        let _ = component.set_prop(
            props.quality_preset,
            AmfVariant::from_i64(props.quality_values[q_idx]),
        );
        let _ = component.set_prop(props.rc_method, AmfVariant::from_i64(props.rc_vbr_lat));
        let _ = component.set_prop(props.skip_frame, AmfVariant::from_bool(false));
        let _ = component.set_prop(props.smart_access_video, AmfVariant::from_bool(false));
        let mut multi_hw_ok = false;
        if let Some(multi) = props.multi_hw_instance {
            multi_hw_ok = component.set_prop(multi, AmfVariant::from_bool(true)) == sys::AMF_OK;
        }
        let _ = component.set_prop(props.lowlatency, props.lowlatency_val);
        // Set FrameSize and FrameRate BEFORE rate-control limits so the driver's bitrate ceiling
        // reflects the actual resolution and refresh rate.
        let _ = component.set_prop(
            props.frame_size,
            AmfVariant::from_size(req.width, req.height),
        );
        let _ = component.set_prop(props.framerate, AmfVariant::from_rate(fps, 1));
        let _ = component.set_prop(props.gop_prop, AmfVariant::from_i64(props.gop_val));
        let _ = component.set_prop(
            props.query_timeout,
            AmfVariant::from_i64(AMF_QUERY_TIMEOUT_MS),
        );
        if req.codec == codec::H264 {
            let _ = component.set_prop(w!("Profile"), AmfVariant::from_i64(100));
            let _ = component.set_prop(w!("BPicturesPattern"), AmfVariant::from_i64(0));
        } else if req.codec == codec::AV1 {
            let _ = component.set_prop(w!("Av1AlignmentMode"), AmfVariant::from_i64(3));
            let _ = component.set_prop(w!("Av1BPicturesPattern"), AmfVariant::from_i64(0));
            let _ = component.set_prop(w!("Av1HeaderInsertionMode"), AmfVariant::from_i64(2));
        } else if req.codec == codec::HEVC {
            let _ = component.set_prop(w!("HevcHeaderInsertionMode"), AmfVariant::from_i64(2));
        }
        if is_ten_bit {
            let r = component.set_prop(props.color_bit_depth, AmfVariant::from_i64(10));
            if r != sys::AMF_OK {
                return Err((r, "amf-bit-depth"));
            }
            if req.codec == codec::HEVC {
                let r = component.set_prop(w!("HevcProfile"), AmfVariant::from_i64(2));
                if r != sys::AMF_OK {
                    return Err((r, "amf-hevc-profile"));
                }
            }
        }

        let rate_ceiling = AtomicI64::new(0);
        let ask_bps = i64::from(req.bitrate_kbps) * 1000;
        let applied_bps = component
            .set_rate(props.target_bitrate, ask_bps, &rate_ceiling)
            .unwrap_or(ask_bps);
        let _ = component.set_rate(props.peak_bitrate, applied_bps, &rate_ceiling);
        let vbv = (applied_bps / i64::from(fps))
            .saturating_mul(2)
            .max(262_144);
        let _ = component.set_prop(props.vbv_size, AmfVariant::from_i64(vbv));
        if req.max_au_bytes > 0 {
            let bits = i64::from(req.max_au_bytes).saturating_mul(8);
            let _ = component.set_prop(props.max_au_size, AmfVariant::from_i64(bits));
        }

        // Output colour signalling + input colour description for VCN CSC.
        let out_profile = match (req.color_matrix, effective_full) {
            (0, true) => 3,
            (0, false) => 0,
            (2, true) => 8,
            (2, false) => 2,
            (_, true) => 7,
            (_, false) => 1,
        };
        let out_primaries = match req.color_matrix {
            0 => 6,
            2 => 9,
            _ => 1,
        };
        let is_hlg = req.flags & flags::HLG != 0;
        let out_transfer = if is_hlg {
            18 // ARIB STD-B67 (HLG)
        } else if is_hdr {
            16 // SMPTE ST 2084 (PQ)
        } else {
            match req.color_matrix {
                0 => 6,  // BT.601
                2 => 14, // BT.2020 10-bit SDR
                _ => 1,  // BT.709
            }
        };
        let _ = component.set_prop(props.out_profile, AmfVariant::from_i64(out_profile));
        let _ = component.set_prop(props.out_primaries, AmfVariant::from_i64(out_primaries));
        let _ = component.set_prop(props.out_transfer, AmfVariant::from_i64(out_transfer));
        let _ = component.set_prop(props.out_full_range, AmfVariant::from_bool(effective_full));

        let (dxgi_format, surface_fmt) = if surface_dxgi_format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            (DXGI_FORMAT_R16G16B16A16_FLOAT, sys::AMF_SURFACE_RGBA_F16)
        } else {
            (DXGI_FORMAT_B8G8R8A8_UNORM, sys::AMF_SURFACE_BGRA)
        };
        if dxgi_format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            // scRGB FP16 desktop input: linear transfer (8), BT.709 primaries (1).
            let _ = component.set_prop(props.in_transfer, AmfVariant::from_i64(8));
            let _ = component.set_prop(props.in_primaries, AmfVariant::from_i64(1));
        } else {
            let _ = component.set_prop(props.in_profile, AmfVariant::from_i64(7));
            let _ = component.set_prop(props.in_primaries, AmfVariant::from_i64(1));
            let _ = component.set_prop(props.in_transfer, AmfVariant::from_i64(1));
            let _ = component.set_prop(props.in_full_range, AmfVariant::from_bool(true));
        }

        let mut rflags = reply_flags::DIRECT_RGB | reply_flags::BYPASS_ELIGIBLE;
        if !effective_full {
            rflags |= reply_flags::STUDIO_RANGE;
        }
        if req.slices > 1 {
            if let (Some(mode_prop), Some(slices_prop)) =
                (props.output_mode, props.slices_per_frame)
            {
                let slices = i64::from(req.slices.min(16));
                if component.set_prop(mode_prop, AmfVariant::from_i64(1)) == sys::AMF_OK
                    && component.set_prop(slices_prop, AmfVariant::from_i64(slices)) == sys::AMF_OK
                {
                    rflags |= reply_flags::SUBFRAME_SLICES;
                }
            } else if req.codec == codec::AV1 {
                let _ = component.set_prop(
                    w!("Av1NumTilesPerFrame"),
                    AmfVariant::from_i64(i64::from(req.slices.min(4))),
                );
            }
        }
        // Strictly respect the client's reference frame cap without advertising unimplemented LTR.
        if req.max_ref_frames > 0 {
            let _ = component.set_prop(
                props.max_refs,
                AmfVariant::from_i64(i64::from(req.max_ref_frames)),
            );
        }

        // SAFETY: `component` is live and configured above.
        let init_r = unsafe {
            ((*(*component.0).vtbl).init)(
                component.0,
                surface_fmt,
                req.width as i32,
                req.height as i32,
            )
        };
        if init_r != sys::AMF_OK {
            dbglog!(
                "[rlvd] AMF Init(codec={}, fmt={}, {}x{}) failed: {} ({init_r})",
                req.codec,
                surface_fmt,
                req.width,
                req.height,
                sys::result_name(init_r)
            );
            return Err((init_r, "amf-init"));
        }

        let Some(ready_event) = OwnedHandle::event(true) else {
            return Err((-3, "amf-event"));
        };
        let shared = Arc::new(SharedQueue {
            pool,
            generation: req.generation,
            pending: Mutex::new(VecDeque::new()),
            ready: Mutex::new(VecDeque::new()),
            error: Mutex::new(None),
            ready_event,
            wanted: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });

        let t_comp = component.clone();
        let t_shared = shared.clone();
        let out_prop = props.out_data_type.as_ptr() as usize;
        let out_buf_prop = props.out_buf_type.map_or(0, |p| p.as_ptr() as usize);
        let key_max = props.out_key_max;
        let retrieve_thread = std::thread::Builder::new()
            .name("rlvd-amf-out".into())
            .spawn(move || {
                let _mmcss = Mmcss::distribution("amf-out");
                retrieve_loop(
                    &t_comp,
                    &t_shared,
                    PCWSTR(out_prop as *const u16),
                    (out_buf_prop != 0).then_some(PCWSTR(out_buf_prop as *const u16)),
                    key_max,
                );
            })
            .map_err(|_| (-4, "amf-thread"))?;

        dbglog!(
            "[rlvd] AMF in-driver encoder open: codec={} {}x{}@{}Hz bitrate={}kbps max_au={}B hdr={} hlg={} rdna4={} fmt={} multi_hw={} slices={}",
            req.codec,
            req.width,
            req.height,
            fps,
            applied_bps / 1000,
            req.max_au_bytes,
            is_hdr,
            is_hlg,
            is_rdna4,
            surface_fmt,
            multi_hw_ok,
            if rflags & reply_flags::SUBFRAME_SLICES != 0 {
                req.slices.min(16)
            } else {
                1
            }
        );

        Ok(Self {
            context,
            component,
            props,
            shared,
            retrieve_thread: Some(retrieve_thread),
            codec: req.codec,
            is_ten_bit,
            dxgi_format,
            fps,
            applied_bitrate_kbps: (applied_bps / 1000) as u32,
            max_au_bytes: req.max_au_bytes,
            reply_flags: rflags,
            rate_ceiling,
            next_pts: 1,
            force_idr: true,
            pending_hdr: None,
        })
    }

    pub const fn dxgi_format(&self) -> DXGI_FORMAT {
        self.dxgi_format
    }

    pub const fn applied_bitrate_kbps(&self) -> u32 {
        self.applied_bitrate_kbps
    }

    pub const fn max_au_bytes(&self) -> u32 {
        self.max_au_bytes
    }

    pub const fn reply_flags(&self) -> u32 {
        self.reply_flags
    }

    pub fn ready_event_raw(&self) -> HANDLE {
        self.shared.ready_event.as_raw()
    }

    pub fn in_flight(&self) -> usize {
        lock(&self.shared.pending).len()
    }

    pub fn request_keyframe(&mut self) {
        self.force_idr = true;
    }

    pub fn set_hdr_meta(&mut self, bytes: [u8; 28]) {
        if self.pending_hdr != Some(bytes) {
            self.pending_hdr = Some(bytes);
            self.force_idr = true;
        }
    }

    pub fn set_max_au_bytes(&mut self, bytes: u32) {
        self.max_au_bytes = bytes;
        let bits = i64::from(bytes).saturating_mul(8);
        let _ = self
            .component
            .set_prop(self.props.max_au_size, AmfVariant::from_i64(bits));
    }

    pub fn reconfigure_bitrate(&mut self, kbps: u32) -> u32 {
        let ask_bps = i64::from(kbps.max(100)) * 1000;
        if let Some(applied) =
            self.component
                .set_rate(self.props.target_bitrate, ask_bps, &self.rate_ceiling)
        {
            let _ = self
                .component
                .set_rate(self.props.peak_bitrate, applied, &self.rate_ceiling);
            let vbv = (applied / i64::from(self.fps))
                .saturating_mul(2)
                .max(262_144);
            let _ = self
                .component
                .set_prop(self.props.vbv_size, AmfVariant::from_i64(vbv));
            self.applied_bitrate_kbps = (applied / 1000) as u32;
        }
        self.applied_bitrate_kbps
    }

    pub fn flush(&mut self) {
        // SAFETY: `component` is live.
        unsafe {
            let _ = ((*(*self.component.0).vtbl).flush)(self.component.0);
        }
        let drained: Vec<PendingSubmit> = lock(&self.shared.pending).drain(..).collect();
        for sub in drained {
            let slot = sub.slot;
            drop(sub);
            self.shared.pool.release(self.shared.generation, slot);
        }
        self.force_idr = true;
    }

    /// Submit one D3D11 surface zero-copy to AMF. Returns `Ok(true)` if accepted, `Ok(false)`
    /// on `AMF_INPUT_FULL` (caller should poll and retry), or `Err` on fatal error / format mismatch.
    pub fn submit(
        &mut self,
        frame: super::pool::TakenFrame,
        present_qpc: u64,
        submit_qpc: u64,
        repeat: bool,
    ) -> Result<bool, sys::AmfResult> {
        let super::pool::TakenFrame {
            slot,
            texture,
            format,
            source_seq,
            ..
        } = frame;
        if format != self.dxgi_format {
            return Err(sys::AMF_OK + 14); // AMF_INVALID_FORMAT
        }
        let mut surface: *mut sys::AmfData = ptr::null_mut();
        // SAFETY: `self.context.0` is live DX11-bound AMFContext; `texture.as_raw()` is a live
        // `ID3D11Texture2D` on that same device; AMF AddRefs the texture inside the surface.
        let r = unsafe {
            ((*(*self.context.0).vtbl).create_surface_from_dx11_native)(
                self.context.0,
                texture.as_raw(),
                &mut surface,
                ptr::null_mut(),
            )
        };
        if r != sys::AMF_OK || surface.is_null() {
            return Err(r);
        }

        let pts = self.next_pts;
        let idr = self.force_idr;
        // SAFETY: `surface` is our newly created owned `AmfData`.
        unsafe {
            let vtbl = &*(*surface).vtbl;
            (vtbl.set_pts)(surface, pts);
            if idr {
                let _ = (vtbl.set_property)(
                    surface,
                    self.props.force_pic.as_ptr(),
                    AmfVariant::from_i64(self.props.force_idr),
                );
                for hdr_prop in self.props.insert_headers.into_iter().flatten() {
                    let _ = (vtbl.set_property)(
                        surface,
                        hdr_prop.as_ptr(),
                        AmfVariant::from_bool(true),
                    );
                }
            }
        }
        if let (Some(hdr_bytes), Some(hdr_prop)) = (self.pending_hdr, self.props.hdr_metadata)
            && (idr || self.next_pts == 1)
        {
            self.attach_hdr_metadata(hdr_prop, &hdr_bytes);
        }

        // Push pending entry BEFORE `submit_input` so `rlvd-amf-out` never beats us to it.
        {
            let mut q = lock(&self.shared.pending);
            q.push_back(PendingSubmit {
                pts,
                slot,
                source_seq,
                present_qpc,
                submit_qpc,
                requested_idr: idr,
                repeat,
                _texture: texture,
            });
        }
        self.shared.wanted.store(true, Ordering::Release);
        if let Some(t) = &self.retrieve_thread {
            t.thread().unpark();
        }

        // SAFETY: `component` and `surface` are live.
        let submit_r =
            unsafe { ((*(*self.component.0).vtbl).submit_input)(self.component.0, surface) };
        // Always release our local surface reference; AMF holds its own if accepted.
        // SAFETY: `surface` is live and owned here.
        unsafe {
            let _ = ((*(*surface).vtbl).release)(surface);
        }

        if submit_r == sys::AMF_INPUT_FULL {
            let mut q = lock(&self.shared.pending);
            if q.back().is_some_and(|p| p.pts == pts) {
                q.pop_back();
            }
            return Ok(false);
        }
        if submit_r != sys::AMF_OK {
            let mut q = lock(&self.shared.pending);
            if q.back().is_some_and(|p| p.pts == pts) {
                q.pop_back();
            }
            return Err(submit_r);
        }
        self.next_pts += 1;
        if idr {
            self.force_idr = false;
        }
        let _ = (self.codec, self.is_ten_bit);
        Ok(true)
    }

    pub fn poll_ready(&mut self) -> Result<Option<EncodedAu>, String> {
        if let Some(err) = lock(&self.shared.error).take() {
            return Err(err);
        }
        let mut ready = lock(&self.shared.ready);
        let au = ready.pop_front();
        if ready.is_empty() {
            // SAFETY: `ready_event` is owned by `self.shared`.
            unsafe {
                let _ = ResetEvent(self.shared.ready_event.as_raw());
            }
        }
        Ok(au)
    }

    fn attach_hdr_metadata(&self, prop: PCWSTR, bytes: &[u8; 28]) {
        let mut buf: *mut sys::AmfBuffer = ptr::null_mut();
        // SAFETY: live `AmfContext`; allocates a 28-byte host buffer.
        let r = unsafe {
            ((*(*self.context.0).vtbl).alloc_buffer)(
                self.context.0,
                sys::AMF_MEMORY_HOST,
                28,
                &mut buf,
            )
        };
        if r != sys::AMF_OK || buf.is_null() {
            return;
        }
        // SAFETY: `buf` is a live 28-byte AMF host buffer.
        unsafe {
            let vtbl = &*(*buf).vtbl;
            let dst = (vtbl.get_native)(buf) as *mut u8;
            if !dst.is_null() {
                ptr::copy_nonoverlapping(bytes.as_ptr(), dst, 28);
                let _ = self
                    .component
                    .set_prop(prop, AmfVariant::from_interface(buf.cast()));
            }
            let _ = (vtbl.release)(buf);
        }
    }
}

impl Drop for AmfEncoder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wanted.store(false, Ordering::Release);
        if let Some(t) = self.retrieve_thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
        let pending: Vec<PendingSubmit> = lock(&self.shared.pending).drain(..).collect();
        for sub in pending {
            let slot = sub.slot;
            drop(sub);
            self.shared.pool.release(self.shared.generation, slot);
        }
        let ready: Vec<EncodedAu> = lock(&self.shared.ready).drain(..).collect();
        for au in ready {
            if au.last {
                self.shared.pool.release(self.shared.generation, au.slot);
            }
        }
    }
}

fn retrieve_loop(
    component: &Component,
    shared: &SharedQueue,
    out_data_type: PCWSTR,
    out_buf_type: Option<PCWSTR>,
    out_key_max: i64,
) {
    let mut last_slice_pts: i64 = 0;
    let mut idr_join: Vec<u8> = Vec::new();
    let mut idr_join_pts: i64 = 0;
    while !shared.stop.load(Ordering::Acquire) {
        if !shared.wanted.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(5));
            continue;
        }
        let mut data: *mut sys::AmfData = ptr::null_mut();
        // SAFETY: `component` stays alive until this thread joins in `AmfEncoder::drop`.
        let code = unsafe { ((*(*component.0).vtbl).query_output)(component.0, &mut data) };
        if data.is_null()
            && matches!(
                code,
                sys::AMF_OK | sys::AMF_REPEAT | sys::AMF_EOF | sys::AMF_NEED_MORE_INPUT
            )
        {
            if lock(&shared.pending).is_empty() {
                shared.wanted.store(false, Ordering::Release);
            }
            continue;
        }
        if code != sys::AMF_OK || data.is_null() {
            if !data.is_null() {
                // SAFETY: `QueryOutput` transferred one ref.
                unsafe {
                    let _ = ((*(*data).vtbl).release)(data);
                }
            }
            *lock(&shared.error) = Some(format!(
                "AMF QueryOutput failed: {} ({code})",
                sys::result_name(code)
            ));
            // SAFETY: `ready_event` is owned by `shared`.
            unsafe {
                let _ = SetEvent(shared.ready_event.as_raw());
            }
            break;
        }

        // Extract PTS, picture type, buffer type, and bitstream bytes, then release `AMFBuffer`.
        let ExtractedAu {
            pts,
            buf_type,
            payload,
        } = extract_au(data, out_data_type, out_buf_type, out_key_max);

        // `OutputBufferType`: 0 = whole frame, 1 = non-last slice, 2 = last slice.
        let is_non_last_slice = buf_type == Some(1);
        let first = pts != last_slice_pts;
        let last = !is_non_last_slice;
        last_slice_pts = if last { 0 } else { pts };

        let (skipped_slots, matched) = {
            let mut pending = lock(&shared.pending);
            let pos = pending.iter().position(|p| p.pts == pts);
            let mut skipped = Vec::new();
            let matched = if last {
                match pos {
                    Some(idx) => {
                        for _ in 0..idx {
                            if let Some(sub) = pending.pop_front() {
                                skipped.push(sub.slot);
                            }
                        }
                        pending.pop_front().map(|sub| {
                            (
                                sub.slot,
                                sub.source_seq,
                                sub.present_qpc,
                                sub.submit_qpc,
                                sub.requested_idr,
                                sub.repeat,
                            )
                        })
                    }
                    None => pending.pop_front().map(|sub| {
                        (
                            sub.slot,
                            sub.source_seq,
                            sub.present_qpc,
                            sub.submit_qpc,
                            sub.requested_idr,
                            sub.repeat,
                        )
                    }),
                }
            } else {
                // Keep the pending entry (and its D3D11 texture reference) alive until the last slice.
                pos.and_then(|idx| pending.get(idx))
                    .or_else(|| pending.front())
                    .map(|sub| {
                        (
                            sub.slot,
                            sub.source_seq,
                            sub.present_qpc,
                            sub.submit_qpc,
                            sub.requested_idr,
                            sub.repeat,
                        )
                    })
            };
            (skipped, matched)
        };
        for slot in skipped_slots {
            shared.pool.release(shared.generation, slot);
        }
        let Some((slot, source_seq, present_qpc, submit_qpc, requested_idr, repeat)) = matched
        else {
            continue;
        };
        let Some((is_key, bytes)) = payload else {
            if last {
                shared.pool.release(shared.generation, slot);
            }
            continue;
        };
        let keyframe = is_key.unwrap_or(requested_idr);
        // Join multi-slice IDR frames into a single whole AU so Moonlight's keyframe
        // FEC/pacing path receives complete IDRs while P-frames stream slice-by-slice.
        if keyframe && !last {
            if idr_join_pts != pts {
                idr_join.clear();
                idr_join_pts = pts;
            }
            idr_join.extend_from_slice(&bytes);
            continue;
        }
        let (out_bytes, out_first, out_last) = if idr_join_pts == pts && !idr_join.is_empty() {
            idr_join.extend_from_slice(&bytes);
            idr_join_pts = 0;
            (core::mem::take(&mut idr_join), true, true)
        } else {
            if idr_join_pts != 0 && idr_join_pts != pts {
                idr_join.clear();
                idr_join_pts = 0;
            }
            (bytes, first, last)
        };
        let au = EncodedAu {
            bytes: out_bytes,
            keyframe,
            first: out_first,
            last: out_last,
            slot,
            source_seq,
            present_qpc,
            submit_qpc,
            repeat,
        };
        let mut ready = lock(&shared.ready);
        ready.push_back(au);
        // SAFETY: `ready_event` is owned by `shared`.
        unsafe {
            let _ = SetEvent(shared.ready_event.as_raw());
        }
    }
}

struct ExtractedAu {
    pts: i64,
    buf_type: Option<i64>,
    payload: Option<(Option<bool>, Vec<u8>)>,
}

fn extract_au(
    data: *mut sys::AmfData,
    out_data_type: PCWSTR,
    out_buf_type: Option<PCWSTR>,
    out_key_max: i64,
) -> ExtractedAu {
    // SAFETY: `data` is an owned non-null `AMFData` returned by `QueryOutput`. We always
    // release `data` (and `buf` if `QueryInterface` succeeds) before returning.
    unsafe {
        let d_vtbl = &*(*data).vtbl;
        let pts = (d_vtbl.get_pts)(data);
        let mut pic = AmfVariant::zeroed();
        let is_key = if (d_vtbl.get_property)(data, out_data_type.as_ptr(), &mut pic) == sys::AMF_OK
        {
            pic.as_i64().map(|v| v <= out_key_max)
        } else {
            None
        };
        let buf_type = out_buf_type.and_then(|prop| {
            let mut kind = AmfVariant::zeroed();
            ((d_vtbl.get_property)(data, prop.as_ptr(), &mut kind) == sys::AMF_OK)
                .then(|| kind.as_i64())
                .flatten()
        });
        let mut buf_raw: *mut c_void = ptr::null_mut();
        let qi = (d_vtbl.query_interface)(data, &sys::IID_AMF_BUFFER, &mut buf_raw);
        let _ = (d_vtbl.release)(data);
        if qi != sys::AMF_OK || buf_raw.is_null() {
            return ExtractedAu {
                pts,
                buf_type,
                payload: None,
            };
        }
        let buf = buf_raw.cast::<sys::AmfBuffer>();
        let b_vtbl = &*(*buf).vtbl;
        let size = (b_vtbl.get_size)(buf);
        let native = (b_vtbl.get_native)(buf) as *const u8;
        let bytes = if !native.is_null() && size > 0 && size <= 64 * 1024 * 1024 {
            core::slice::from_raw_parts(native, size).to_vec()
        } else {
            Vec::new()
        };
        let _ = (b_vtbl.release)(buf);
        let payload = (!bytes.is_empty()).then_some((is_key, bytes));
        ExtractedAu {
            pts,
            buf_type,
            payload,
        }
    }
}
