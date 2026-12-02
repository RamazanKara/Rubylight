//! Zero-copy D3D11 NVIDIA NVENC in-driver hardware encoder (`nvEncodeAPI64.dll`).
//!
//! Adapted from punktfunk's `pf-encode-win` NVENC D3D11 direct-RGB architecture by Enrico Bühler
//! (unom), MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>), with ABI layouts and API
//! version negotiation verified against `rust/windows/abi/include/nvEncodeAPI.h` (SDK 13.0).
//!
//! Runs directly on the swap chain's pooled `ID3D11Device` inside `WUDFHost`, ingesting
//! `DXGI_FORMAT_B8G8R8A8_UNORM` (`NV_ENC_BUFFER_FORMAT_ARGB`) and
//! `DXGI_FORMAT_R10G10B10A2_UNORM` (`NV_ENC_BUFFER_FORMAT_ABGR10`) directly without a host
//! colour-conversion pass. HDR scRGB (`DXGI_FORMAT_R16G16B16A16_FLOAT`) and 10-bit 4:4:4 decline
//! cleanly so the host CUDA/D3D12 PQ pipeline handles them.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use rubylight_vdisplay_proto::encode::nvenc_abi::{self as abi, ApiVersion, offsets};
use rubylight_vdisplay_proto::encode::{SetEncodeRequest, codec, flags, reply_flags};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::{ResetEvent, SetEvent, WaitForSingleObject};
use windows::core::{Interface, s, w};

use super::amf::EncodedAu;
use super::pool::EncodePool;
use crate::registry::lock;
use crate::worker::{Mmcss, OwnedHandle};

/// Number of NVENC output bitstream slots (matches `MAX_INFLIGHT = 2` + 1 spare).
const BITSTREAM_SLOTS: usize = 3;

struct NvencLib {
    create_instance: abi::NvEncodeApiCreateInstanceFn,
}
// SAFETY: `nvEncodeAPI64.dll` stays loaded for the process lifetime; function pointer is immutable.
unsafe impl Send for NvencLib {}
// SAFETY: see above.
unsafe impl Sync for NvencLib {}

fn load_nvenc() -> Result<&'static NvencLib, &'static str> {
    static LIB: OnceLock<Result<NvencLib, &'static str>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: SYSTEM32-only DLL load of `nvEncodeAPI64.dll`; module stays loaded for process life.
        unsafe {
            let module =
                LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                    .map_err(|_| "nvEncodeAPI64.dll unavailable")?;
            let create = GetProcAddress(module, s!("NvEncodeAPICreateInstance"))
                .ok_or("nvEncodeAPI64.dll missing NvEncodeAPICreateInstance")?;
            let create_instance: abi::NvEncodeApiCreateInstanceFn = core::mem::transmute(create);
            Ok(NvencLib { create_instance })
        }
    })
    .as_ref()
    .map_err(|&e| e)
}

/// Detect NVIDIA GPU vendor (`0x10DE`) on `device`.
pub fn probe_nvidia_adapter(device: &ID3D11Device) -> Option<u32> {
    let dxgi: IDXGIDevice = device.cast().ok()?;
    // SAFETY: live DXGI device and adapter.
    let desc = unsafe { dxgi.GetAdapter().ok()?.GetDesc().ok()? };
    (desc.VendorId == 0x10DE).then_some(desc.DeviceId)
}

/// Map a swap-chain `DXGI_FORMAT` to the direct-RGB `NV_ENC_BUFFER_FORMAT`, or `None` when the
/// surface requires host-side colour conversion (e.g. `RGBA_F16` scRGB HDR).
pub const fn direct_nvenc_format(dxgi: DXGI_FORMAT, hdr: bool) -> Option<u32> {
    if hdr {
        return None;
    }
    if dxgi.0 == DXGI_FORMAT_B8G8R8A8_UNORM.0 {
        Some(abi::NV_ENC_BUFFER_FORMAT_ARGB)
    } else if dxgi.0 == DXGI_FORMAT_R10G10B10A2_UNORM.0 {
        Some(abi::NV_ENC_BUFFER_FORMAT_ABGR10)
    } else {
        None
    }
}

struct SendPtr(*mut c_void);
// SAFETY: NVENC session/bitstream/registered handles have no thread affinity; serialized by
// `SessionCore`'s ownership and `in_flight` queue, destroyed only after `rlvd-nvenc-out` joins.
unsafe impl Send for SendPtr {}
// SAFETY: see above.
unsafe impl Sync for SendPtr {}

struct PendingNvenc {
    bitstream_idx: usize,
    slot: usize,
    source_seq: u64,
    present_qpc: u64,
    submit_qpc: u64,
    requested_idr: bool,
    repeat: bool,
    mapped: SendPtr,
    registered: SendPtr,
    _texture: ID3D11Texture2D,
}

struct BitstreamSlot {
    buf: SendPtr,
    event: Option<OwnedHandle>,
    in_use: bool,
}

struct CompletedInput {
    mapped: SendPtr,
    registered: SendPtr,
    _texture: ID3D11Texture2D,
}

struct SharedState {
    pool: Arc<EncodePool>,
    generation: u32,
    funcs: abi::NvEncodeApiFunctionList,
    encoder: SendPtr,
    api: ApiVersion,
    async_mode: bool,
    bitstreams: Mutex<Vec<BitstreamSlot>>,
    pending: Mutex<VecDeque<PendingNvenc>>,
    completed_inputs: Mutex<Vec<CompletedInput>>,
    ready: Mutex<VecDeque<EncodedAu>>,
    in_flight: AtomicUsize,
    error: Mutex<Option<String>>,
    ready_event: OwnedHandle,
    stop: AtomicBool,
}

// SAFETY: `SharedState` guards every mutable handle and queue behind `Mutex`es; `funcs` and
// `encoder` live until `NvencEncoder::drop` joins `retrieve_thread` and calls `nvEncDestroyEncoder`.
unsafe impl Send for SharedState {}
// SAFETY: see above.
unsafe impl Sync for SharedState {}

/// Live in-driver NVIDIA NVENC encoder session.
pub struct NvencEncoder {
    shared: Arc<SharedState>,
    retrieve_thread: Option<JoinHandle<()>>,
    init_params: Box<abi::NvEncInitializeParams>,
    enc_config: Box<abi::NvEncConfig>,
    width: u32,
    height: u32,
    fps: u32,
    dxgi_format: DXGI_FORMAT,
    nvenc_format: u32,
    applied_bitrate_kbps: u32,
    reply_flags: u32,
    dynamic_bitrate: bool,
    invalidation: bool,
    next_pts: u64,
    force_idr: bool,
}

fn codec_guid(c: u32) -> Result<abi::Guid, (i32, &'static str)> {
    match c {
        codec::H264 => Ok(abi::CODEC_H264_GUID),
        codec::HEVC => Ok(abi::CODEC_HEVC_GUID),
        codec::AV1 => Ok(abi::CODEC_AV1_GUID),
        _ => Err((-10, "nvenc-codec")),
    }
}

fn preset_guid(q: u32) -> abi::Guid {
    match q {
        1 => abi::PRESET_P3_GUID,
        2 => abi::PRESET_P4_GUID,
        _ => abi::PRESET_P1_GUID,
    }
}

fn query_cap(
    funcs: &abi::NvEncodeApiFunctionList,
    encoder: *mut c_void,
    api: ApiVersion,
    guid: abi::Guid,
    cap: u32,
) -> Option<i32> {
    let get = funcs.nv_enc_get_encode_caps?;
    let mut param = abi::NvEncCapsParam::new(api.caps(), cap);
    let mut val = 0i32;
    // SAFETY: `encoder` is live and `param` is versioned for `api`.
    let st = unsafe { get(encoder, guid, &mut param, &mut val) };
    (st == abi::NV_ENC_SUCCESS).then_some(val)
}

impl NvencEncoder {
    pub fn open(
        device: &ID3D11Device,
        req: &SetEncodeRequest,
        surface_dxgi_format: DXGI_FORMAT,
        pool: Arc<EncodePool>,
    ) -> Result<Self, (i32, &'static str)> {
        if probe_nvidia_adapter(device).is_none() {
            return Err((-1, "not-nvidia"));
        }
        let is_hdr = req.flags & flags::HDR != 0;
        let is_ten_bit = req.flags & flags::TEN_BIT != 0 || is_hdr;
        let is_444 = req.flags & flags::YUV444 != 0;
        let Some(nvenc_format) = direct_nvenc_format(surface_dxgi_format, is_hdr) else {
            return Err((-5, "nvenc-format-unsupported"));
        };
        if is_444 && (is_ten_bit || req.codec == codec::AV1) {
            return Err((-6, "nvenc-444-host-only"));
        }

        let lib = load_nvenc().map_err(|_| (-2, "nvenc-load"))?;
        let guid = codec_guid(req.codec)?;

        // Try API versions from 13.0 down to 11.0 (AV1 requires >= 12.0).
        let mut opened: Option<(ApiVersion, abi::NvEncodeApiFunctionList, *mut c_void)> = None;
        let mut last_err = abi::NV_ENC_ERR_INVALID_VERSION;
        for api in ApiVersion::CANDIDATES {
            if req.codec == codec::AV1 && api < ApiVersion(12, 0) {
                continue;
            }
            let mut funcs = abi::NvEncodeApiFunctionList::zeroed();
            funcs.version = api.function_list();
            // SAFETY: `create_instance` fills `funcs` for `api`.
            let st = unsafe { (lib.create_instance)(&mut funcs) };
            if st != abi::NV_ENC_SUCCESS {
                last_err = st;
                continue;
            }
            let Some(open_ex) = funcs.nv_enc_open_encode_session_ex else {
                last_err = -3;
                continue;
            };
            let mut open_params = abi::NvEncOpenSessionExParams::zeroed();
            open_params.version = api.open_session_ex();
            open_params.device_type = abi::NV_ENC_DEVICE_TYPE_DIRECTX;
            open_params.device = device.as_raw();
            open_params.api_version = api.packed();
            let mut raw_enc: *mut c_void = ptr::null_mut();
            // SAFETY: `device` is a live `ID3D11Device`; `open_params` is versioned.
            let st = unsafe { open_ex(&mut open_params, &mut raw_enc) };
            if st == abi::NV_ENC_SUCCESS && !raw_enc.is_null() {
                opened = Some((api, funcs, raw_enc));
                break;
            }
            last_err = st;
        }
        let Some((api, funcs, raw_enc)) = opened else {
            return Err((last_err, "nvenc-open"));
        };

        // Ensure all required entry points are present before proceeding.
        let required_ok = funcs.nv_enc_initialize_encoder.is_some()
            && funcs.nv_enc_register_resource.is_some()
            && funcs.nv_enc_unregister_resource.is_some()
            && funcs.nv_enc_map_input_resource.is_some()
            && funcs.nv_enc_unmap_input_resource.is_some()
            && funcs.nv_enc_create_bitstream_buffer.is_some()
            && funcs.nv_enc_destroy_bitstream_buffer.is_some()
            && funcs.nv_enc_encode_picture.is_some()
            && funcs.nv_enc_lock_bitstream.is_some()
            && funcs.nv_enc_unlock_bitstream.is_some()
            && funcs.nv_enc_destroy_encoder.is_some();
        if !required_ok {
            if let Some(destroy) = funcs.nv_enc_destroy_encoder {
                // SAFETY: `raw_enc` was just opened above.
                unsafe {
                    let _ = destroy(raw_enc);
                }
            }
            return Err((-4, "nvenc-vtable"));
        }

        // Guard helper that destroys `raw_enc` on any early configuration failure.
        let destroy_on_err = |code: i32, stage: &'static str| -> (i32, &'static str) {
            if let Some(destroy) = funcs.nv_enc_destroy_encoder {
                // SAFETY: `raw_enc` is live and not yet owned by `SharedState`.
                unsafe {
                    let _ = destroy(raw_enc);
                }
            }
            (code, stage)
        };

        let max_w = query_cap(&funcs, raw_enc, api, guid, abi::NV_ENC_CAPS_WIDTH_MAX)
            .unwrap_or(8192)
            .max(0) as u32;
        let max_h = query_cap(&funcs, raw_enc, api, guid, abi::NV_ENC_CAPS_HEIGHT_MAX)
            .unwrap_or(8192)
            .max(0) as u32;
        if req.width > max_w || req.height > max_h {
            return Err(destroy_on_err(-7, "nvenc-size"));
        }
        if is_ten_bit
            && query_cap(
                &funcs,
                raw_enc,
                api,
                guid,
                abi::NV_ENC_CAPS_SUPPORT_10BIT_ENCODE,
            )
            .unwrap_or(0)
                == 0
        {
            return Err(destroy_on_err(-8, "nvenc-10bit"));
        }
        if is_444
            && query_cap(
                &funcs,
                raw_enc,
                api,
                guid,
                abi::NV_ENC_CAPS_SUPPORT_YUV444_ENCODE,
            )
            .unwrap_or(0)
                == 0
        {
            return Err(destroy_on_err(-9, "nvenc-444"));
        }

        let async_mode = query_cap(
            &funcs,
            raw_enc,
            api,
            guid,
            abi::NV_ENC_CAPS_ASYNC_ENCODE_SUPPORT,
        )
        .unwrap_or(0)
            != 0
            && funcs.nv_enc_register_async_event.is_some()
            && funcs.nv_enc_unregister_async_event.is_some();
        let dynamic_bitrate = funcs.nv_enc_reconfigure_encoder.is_some()
            && query_cap(
                &funcs,
                raw_enc,
                api,
                guid,
                abi::NV_ENC_CAPS_SUPPORT_DYN_BITRATE_CHANGE,
            )
            .unwrap_or(0)
                != 0;
        let invalidation = funcs.nv_enc_invalidate_ref_frames.is_some()
            && query_cap(
                &funcs,
                raw_enc,
                api,
                guid,
                abi::NV_ENC_CAPS_SUPPORT_REF_PIC_INVALIDATION,
            )
            .unwrap_or(0)
                != 0;

        let pguid = preset_guid(req.quality_preset);
        let mut preset_cfg = Box::new(abi::NvEncPresetConfig::zeroed());
        preset_cfg.put_u32(offsets::PRESET_VERSION, api.preset());
        preset_cfg.put_u32(offsets::PRESET_CFG + offsets::CFG_VERSION, api.config());
        let preset_st = if let Some(get_ex) = funcs.nv_enc_get_encode_preset_config_ex {
            // SAFETY: `raw_enc` is live; `preset_cfg` is heap-allocated and versioned.
            unsafe {
                get_ex(
                    raw_enc,
                    guid,
                    pguid,
                    abi::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
                    preset_cfg.as_mut(),
                )
            }
        } else if let Some(get) = funcs.nv_enc_get_encode_preset_config {
            // SAFETY: legacy fallback for older drivers.
            unsafe { get(raw_enc, guid, pguid, preset_cfg.as_mut()) }
        } else {
            abi::NV_ENC_ERR_UNSUPPORTED_PARAM
        };
        if preset_st != abi::NV_ENC_SUCCESS {
            return Err(destroy_on_err(preset_st, "nvenc-preset"));
        }

        let mut enc_config = Box::new(abi::NvEncConfig::zeroed());
        enc_config.raw.copy_from_slice(
            &preset_cfg.raw[offsets::PRESET_CFG..offsets::PRESET_CFG + abi::NvEncConfig::SIZE],
        );
        enc_config.put_u32(offsets::CFG_VERSION, api.config());
        let profile_guid = match (req.codec, is_444, is_ten_bit) {
            (codec::H264, true, _) => abi::H264_PROFILE_HIGH_444_GUID,
            (codec::H264, false, _) => abi::H264_PROFILE_HIGH_GUID,
            (codec::HEVC, true, _) => abi::HEVC_PROFILE_FREXT_GUID,
            (codec::HEVC, false, true) => abi::HEVC_PROFILE_MAIN10_GUID,
            (codec::HEVC, false, false) => abi::HEVC_PROFILE_MAIN_GUID,
            _ => abi::AV1_PROFILE_MAIN_GUID,
        };
        enc_config.put_guid(offsets::CFG_PROFILE_GUID, profile_guid);
        enc_config.put_u32(offsets::CFG_GOP_LENGTH, u32::MAX); // NVENC_INFINITE_GOPLENGTH
        enc_config.put_i32(offsets::CFG_FRAME_INTERVAL_P, 1); // no B-frames
        enc_config.put_u32(
            offsets::CFG_FRAME_FIELD_MODE,
            abi::NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME,
        );
        enc_config.put_u32(
            offsets::CFG_MV_PRECISION,
            abi::NV_ENC_MV_PRECISION_QUARTER_PEL,
        );

        let fps = req.fps().max(1);
        let bps = req.bitrate_kbps.saturating_mul(1000).max(500_000);
        let vbv = (bps / fps).saturating_mul(2).max(262_144);
        enc_config.put_u32(offsets::RC_MODE, abi::NV_ENC_PARAMS_RC_CBR);
        enc_config.put_u32(offsets::RC_AVG_BITRATE, bps);
        enc_config.put_u32(offsets::RC_MAX_BITRATE, bps);
        enc_config.put_u32(offsets::RC_VBV_SIZE, vbv);
        enc_config.put_u32(offsets::RC_VBV_INIT_DELAY, vbv);
        enc_config.set_bits(
            offsets::RC_BITFIELD1,
            offsets::RC_ZERO_REORDER_DELAY_BIT,
            1,
            1,
        );
        enc_config.put_u32(offsets::RC_MULTI_PASS, abi::NV_ENC_MULTI_PASS_DISABLED);

        let chroma_idc = if is_444 { 3u32 } else { 1u32 };
        let bit_depth = if is_ten_bit {
            abi::NV_ENC_BIT_DEPTH_10
        } else {
            abi::NV_ENC_BIT_DEPTH_8
        };
        let (primaries, transfer, matrix) = match req.color_matrix {
            0 => (6u32, 6u32, 6u32),
            2 => (9u32, 14u32, 9u32),
            _ => (1u32, 1u32, 1u32),
        };
        let full_range = u32::from(req.flags & flags::FULL_RANGE != 0);
        let write_vui = |cfg: &mut abi::NvEncConfig, base: usize| {
            cfg.put_u32(base + offsets::VUI_VIDEO_SIGNAL_TYPE_PRESENT, 1);
            cfg.put_u32(base + offsets::VUI_VIDEO_FORMAT, 5);
            cfg.put_u32(base + offsets::VUI_VIDEO_FULL_RANGE, full_range);
            cfg.put_u32(base + offsets::VUI_COLOUR_DESCRIPTION_PRESENT, 1);
            cfg.put_u32(base + offsets::VUI_COLOUR_PRIMARIES, primaries);
            cfg.put_u32(base + offsets::VUI_TRANSFER_CHARACTERISTICS, transfer);
            cfg.put_u32(base + offsets::VUI_COLOUR_MATRIX, matrix);
            cfg.put_u32(
                base + offsets::VUI_CHROMA_SAMPLE_LOCATION_FLAG,
                u32::from(!is_444),
            );
            cfg.put_u32(base + offsets::VUI_BITSTREAM_RESTRICTION_FLAG, 1);
        };
        let slices = req.slices.clamp(1, 16);
        match req.codec {
            codec::H264 => {
                enc_config.set_bits(
                    offsets::H264_BITFIELD1,
                    offsets::H264_REPEAT_SPSPPS_BIT,
                    1,
                    1,
                );
                enc_config.put_u32(offsets::H264_IDR_PERIOD, u32::MAX);
                enc_config.put_u32(offsets::H264_CHROMA_FORMAT_IDC, chroma_idc);
                if slices > 1 {
                    enc_config.put_u32(offsets::H264_SLICE_MODE, 3);
                    enc_config.put_u32(offsets::H264_SLICE_MODE_DATA, slices);
                }
                if req.max_ref_frames > 0 {
                    enc_config.put_u32(offsets::H264_MAX_REF_FRAMES, req.max_ref_frames);
                }
                write_vui(&mut enc_config, offsets::H264_VUI);
                if api.modern_depth() {
                    enc_config.put_u32(offsets::H264_OUTPUT_BIT_DEPTH, bit_depth);
                    enc_config.put_u32(offsets::H264_INPUT_BIT_DEPTH, bit_depth);
                }
            }
            codec::HEVC => {
                enc_config.set_bits(
                    offsets::HEVC_BITFIELD1,
                    offsets::HEVC_REPEAT_SPSPPS_BIT,
                    1,
                    1,
                );
                enc_config.set_bits(
                    offsets::HEVC_BITFIELD1,
                    offsets::HEVC_CHROMA_FORMAT_IDC_BIT,
                    2,
                    chroma_idc,
                );
                enc_config.put_u32(offsets::HEVC_IDR_PERIOD, u32::MAX);
                if slices > 1 {
                    enc_config.put_u32(offsets::HEVC_SLICE_MODE, 3);
                    enc_config.put_u32(offsets::HEVC_SLICE_MODE_DATA, slices);
                }
                if req.max_ref_frames > 0 {
                    enc_config.put_u32(offsets::HEVC_MAX_REF_FRAMES, req.max_ref_frames);
                }
                write_vui(&mut enc_config, offsets::HEVC_VUI);
                if api.modern_depth() {
                    enc_config.put_u32(offsets::HEVC_OUTPUT_BIT_DEPTH, bit_depth);
                    enc_config.put_u32(offsets::HEVC_INPUT_BIT_DEPTH, bit_depth);
                }
            }
            _ => {
                enc_config.set_bits(
                    offsets::AV1_BITFIELD1,
                    offsets::AV1_CHROMA_FORMAT_IDC_BIT,
                    2,
                    1,
                );
                enc_config.put_u32(offsets::AV1_IDR_PERIOD, u32::MAX);
                if req.max_ref_frames > 0 {
                    enc_config.put_u32(offsets::AV1_MAX_REF_FRAMES, req.max_ref_frames);
                }
                enc_config.put_u32(offsets::AV1_COLOR_PRIMARIES, primaries);
                enc_config.put_u32(offsets::AV1_TRANSFER_CHAR, transfer);
                enc_config.put_u32(offsets::AV1_MATRIX_COEFFS, matrix);
                enc_config.put_u32(offsets::AV1_COLOR_RANGE, full_range);
                if api.modern_depth() {
                    enc_config.put_u32(offsets::AV1_OUTPUT_BIT_DEPTH, bit_depth);
                    enc_config.put_u32(offsets::AV1_INPUT_BIT_DEPTH, bit_depth);
                }
            }
        }

        let mut init_params = Box::new(abi::NvEncInitializeParams::zeroed());
        init_params.put_u32(offsets::INIT_VERSION, api.initialize());
        init_params.put_guid(offsets::INIT_ENCODE_GUID, guid);
        init_params.put_guid(offsets::INIT_PRESET_GUID, pguid);
        init_params.put_u32(offsets::INIT_WIDTH, req.width);
        init_params.put_u32(offsets::INIT_HEIGHT, req.height);
        init_params.put_u32(offsets::INIT_DAR_WIDTH, req.width);
        init_params.put_u32(offsets::INIT_DAR_HEIGHT, req.height);
        init_params.put_u32(offsets::INIT_FPS_NUM, req.fps_millihz);
        init_params.put_u32(offsets::INIT_FPS_DEN, 1000);
        init_params.put_u32(offsets::INIT_ASYNC, u32::from(async_mode));
        init_params.put_u32(offsets::INIT_ENABLE_PTD, 1);
        init_params.put_ptr(
            offsets::INIT_ENCODE_CONFIG,
            enc_config.as_mut() as *mut abi::NvEncConfig as *mut c_void,
        );
        init_params.put_u32(offsets::INIT_MAX_WIDTH, req.width);
        init_params.put_u32(offsets::INIT_MAX_HEIGHT, req.height);
        init_params.put_u32(
            offsets::INIT_TUNING_INFO,
            abi::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
        );
        // `bufferFormat` in NV_ENC_INITIALIZE_PARAMS was added in NVENC API 12.0; on API 11.0
        // this offset is reserved and must stay zero.
        if api.0 >= 12 {
            init_params.put_u32(offsets::INIT_BUFFER_FORMAT, nvenc_format);
        }

        // SAFETY: `raw_enc` is live; `init_params` and `enc_config` are boxed and versioned.
        let init_st =
            unsafe { (funcs.nv_enc_initialize_encoder.unwrap())(raw_enc, init_params.as_mut()) };
        if init_st != abi::NV_ENC_SUCCESS {
            return Err(destroy_on_err(init_st, "nvenc-init"));
        }

        // Allocate `BITSTREAM_SLOTS` output buffers (and async completion events if supported).
        let mut bitstreams = Vec::with_capacity(BITSTREAM_SLOTS);
        for _ in 0..BITSTREAM_SLOTS {
            let mut create_bs = abi::NvEncCreateBitstreamBuffer::zeroed();
            create_bs.version = api.create_bitstream();
            create_bs.memory_heap = abi::NV_ENC_MEMORY_HEAP_SYSMEM_CACHED;
            // SAFETY: `raw_enc` is initialized and live.
            let st =
                unsafe { (funcs.nv_enc_create_bitstream_buffer.unwrap())(raw_enc, &mut create_bs) };
            if st != abi::NV_ENC_SUCCESS || create_bs.bitstream_buffer.is_null() {
                cleanup_bitstreams(&funcs, raw_enc, api, &mut bitstreams);
                return Err(destroy_on_err(st, "nvenc-bitstream"));
            }
            let event = if async_mode {
                let Some(ev) = OwnedHandle::event(false) else {
                    if let Some(d) = funcs.nv_enc_destroy_bitstream_buffer {
                        // SAFETY: `bitstream_buffer` was just created above.
                        unsafe {
                            let _ = d(raw_enc, create_bs.bitstream_buffer);
                        }
                    }
                    cleanup_bitstreams(&funcs, raw_enc, api, &mut bitstreams);
                    return Err(destroy_on_err(-11, "nvenc-event"));
                };
                let mut ep = abi::NvEncEventParams::new(api.event_params(), ev.as_raw().0);
                // SAFETY: `ev` stays alive until unregistered in `cleanup_bitstreams`.
                let reg_st =
                    unsafe { (funcs.nv_enc_register_async_event.unwrap())(raw_enc, &mut ep) };
                if reg_st != abi::NV_ENC_SUCCESS {
                    if let Some(d) = funcs.nv_enc_destroy_bitstream_buffer {
                        // SAFETY: `bitstream_buffer` was just created above.
                        unsafe {
                            let _ = d(raw_enc, create_bs.bitstream_buffer);
                        }
                    }
                    cleanup_bitstreams(&funcs, raw_enc, api, &mut bitstreams);
                    return Err(destroy_on_err(reg_st, "nvenc-reg-event"));
                }
                Some(ev)
            } else {
                None
            };
            bitstreams.push(BitstreamSlot {
                buf: SendPtr(create_bs.bitstream_buffer),
                event,
                in_use: false,
            });
        }

        let Some(ready_event) = OwnedHandle::event(true) else {
            cleanup_bitstreams(&funcs, raw_enc, api, &mut bitstreams);
            return Err(destroy_on_err(-12, "nvenc-ready-event"));
        };

        let shared = Arc::new(SharedState {
            pool,
            generation: req.generation,
            funcs,
            encoder: SendPtr(raw_enc),
            api,
            async_mode,
            bitstreams: Mutex::new(bitstreams),
            pending: Mutex::new(VecDeque::new()),
            completed_inputs: Mutex::new(Vec::new()),
            ready: Mutex::new(VecDeque::new()),
            in_flight: AtomicUsize::new(0),
            error: Mutex::new(None),
            ready_event,
            stop: AtomicBool::new(false),
        });

        let t_shared = shared.clone();
        let retrieve_thread = match std::thread::Builder::new()
            .name("rlvd-nvenc-out".into())
            .spawn(move || {
                let _mmcss = Mmcss::distribution("nvenc-out");
                nvenc_retrieve_loop(&t_shared);
            }) {
            Ok(t) => t,
            Err(_) => {
                let mut bss = lock(&shared.bitstreams);
                cleanup_bitstreams(&shared.funcs, raw_enc, api, &mut bss);
                drop(bss);
                if let Some(destroy) = shared.funcs.nv_enc_destroy_encoder {
                    // SAFETY: thread spawn failed; bitstreams and async events were cleaned up above.
                    unsafe {
                        let _ = destroy(raw_enc);
                    }
                }
                return Err((-13, "nvenc-thread"));
            }
        };

        let mut rflags = reply_flags::DIRECT_RGB | reply_flags::BYPASS_ELIGIBLE;
        if req.flags & flags::FULL_RANGE == 0 {
            rflags |= reply_flags::STUDIO_RANGE;
        }
        if invalidation && req.max_ref_frames > 1 {
            rflags |= reply_flags::LTR_ACTIVE;
        }

        dbglog!(
            "[rlvd] NVENC in-driver encoder open: api={}.{} codec={} {}x{}@{}Hz bitrate={}kbps fmt={:#x} async={} slices={}",
            api.0,
            api.1,
            req.codec,
            req.width,
            req.height,
            fps,
            bps / 1000,
            nvenc_format,
            async_mode,
            slices
        );

        Ok(Self {
            shared,
            retrieve_thread: Some(retrieve_thread),
            init_params,
            enc_config,
            width: req.width,
            height: req.height,
            fps,
            dxgi_format: surface_dxgi_format,
            nvenc_format,
            applied_bitrate_kbps: bps / 1000,
            reply_flags: rflags,
            dynamic_bitrate,
            invalidation,
            next_pts: 1,
            force_idr: true,
        })
    }

    pub const fn dxgi_format(&self) -> DXGI_FORMAT {
        self.dxgi_format
    }

    pub const fn applied_bitrate_kbps(&self) -> u32 {
        self.applied_bitrate_kbps
    }

    pub const fn reply_flags(&self) -> u32 {
        self.reply_flags
    }

    pub fn ready_event_raw(&self) -> HANDLE {
        self.shared.ready_event.as_raw()
    }

    pub fn in_flight(&self) -> usize {
        self.shared.in_flight.load(Ordering::Acquire)
    }

    pub fn request_keyframe(&mut self) {
        self.force_idr = true;
    }

    pub fn invalidate_ref_frames(&mut self, first: u64, last: u64) {
        self.drain_completed_inputs();
        let end = last.max(first);
        if self.invalidation
            && end.saturating_sub(first) <= 16
            && let Some(inv) = self.shared.funcs.nv_enc_invalidate_ref_frames
        {
            for ts in first..=end {
                // SAFETY: `self.shared.encoder.0` is live on `rlvd-encode`.
                let st = unsafe { inv(self.shared.encoder.0, ts) };
                if st != abi::NV_ENC_SUCCESS {
                    self.force_idr = true;
                    return;
                }
            }
            return;
        }
        self.force_idr = true;
    }

    fn drain_completed_inputs(&mut self) {
        let completed: Vec<CompletedInput> = {
            let mut list = lock(&self.shared.completed_inputs);
            std::mem::take(&mut *list)
        };
        if completed.is_empty() {
            return;
        }
        let encoder = self.shared.encoder.0;
        let funcs = &self.shared.funcs;
        for c in completed {
            // SAFETY: `rlvd-encode` owns all non-lock NVENC API calls; `c` is done encoding.
            unsafe {
                let _ = (funcs.nv_enc_unmap_input_resource.unwrap())(encoder, c.mapped.0);
                let _ = (funcs.nv_enc_unregister_resource.unwrap())(encoder, c.registered.0);
            }
        }
    }

    pub fn reconfigure_bitrate(&mut self, kbps: u32) -> u32 {
        if !self.dynamic_bitrate {
            return self.applied_bitrate_kbps;
        }
        let Some(reconf) = self.shared.funcs.nv_enc_reconfigure_encoder else {
            return self.applied_bitrate_kbps;
        };
        let bps = kbps.max(100).saturating_mul(1000);
        let vbv = (bps / self.fps).saturating_mul(2).max(262_144);
        self.enc_config.put_u32(offsets::RC_AVG_BITRATE, bps);
        self.enc_config.put_u32(offsets::RC_MAX_BITRATE, bps);
        self.enc_config.put_u32(offsets::RC_VBV_SIZE, vbv);
        self.enc_config.put_u32(offsets::RC_VBV_INIT_DELAY, vbv);
        self.init_params.put_ptr(
            offsets::INIT_ENCODE_CONFIG,
            self.enc_config.as_mut() as *mut abi::NvEncConfig as *mut c_void,
        );
        let mut params = Box::new(abi::NvEncReconfigureParams::zeroed());
        params.put_u32(offsets::RECFG_VERSION, self.shared.api.reconfigure());
        params.raw[offsets::RECFG_INIT_PARAMS
            ..offsets::RECFG_INIT_PARAMS + abi::NvEncInitializeParams::SIZE]
            .copy_from_slice(&self.init_params.raw);
        // SAFETY: `encoder` is live; `params` carries live `enc_config` pointer.
        let st = unsafe { reconf(self.shared.encoder.0, params.as_mut()) };
        if st == abi::NV_ENC_SUCCESS {
            self.applied_bitrate_kbps = bps / 1000;
        }
        self.applied_bitrate_kbps
    }

    pub fn flush(&mut self) {
        self.force_idr = true;
    }

    pub fn submit(
        &mut self,
        frame: super::pool::TakenFrame,
        present_qpc: u64,
        submit_qpc: u64,
        repeat: bool,
        wire_seq: u64,
    ) -> Result<bool, i32> {
        self.drain_completed_inputs();
        let super::pool::TakenFrame {
            slot,
            texture,
            format,
            source_seq,
            ..
        } = frame;
        if format != self.dxgi_format {
            return Err(abi::NV_ENC_ERR_UNSUPPORTED_PARAM);
        }

        // Claim a free bitstream slot.
        let (bs_idx, bs_buf, bs_event) = {
            let mut bss = lock(&self.shared.bitstreams);
            let Some((idx, s)) = bss.iter_mut().enumerate().find(|(_, s)| !s.in_use) else {
                return Ok(false);
            };
            s.in_use = true;
            let ev = s.event.as_ref().map_or(ptr::null_mut(), |h| h.as_raw().0);
            (idx, s.buf.0, ev)
        };

        let release_bs = |shared: &SharedState, idx: usize| {
            let mut bss = lock(&shared.bitstreams);
            if let Some(s) = bss.get_mut(idx) {
                s.in_use = false;
            }
        };

        // Register & map the D3D11 texture directly.
        let mut reg = abi::NvEncRegisterResource::zeroed();
        reg.version = self.shared.api.register_resource();
        reg.resource_type = abi::NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
        reg.width = self.width;
        reg.height = self.height;
        reg.resource_to_register = texture.as_raw();
        reg.buffer_format = self.nvenc_format;
        reg.buffer_usage = abi::NV_ENC_BUFFER_USAGE_INPUT_IMAGE;
        // SAFETY: `encoder` and `texture` are live on the same D3D11 device.
        let reg_st = unsafe {
            (self.shared.funcs.nv_enc_register_resource.unwrap())(self.shared.encoder.0, &mut reg)
        };
        if reg_st != abi::NV_ENC_SUCCESS || reg.registered_resource.is_null() {
            release_bs(&self.shared, bs_idx);
            return Err(reg_st);
        }

        let mut map = abi::NvEncMapInputResource::zeroed();
        map.version = self.shared.api.map_input();
        map.registered_resource = reg.registered_resource;
        // SAFETY: `registered_resource` was just registered above.
        let map_st = unsafe {
            (self.shared.funcs.nv_enc_map_input_resource.unwrap())(self.shared.encoder.0, &mut map)
        };
        if map_st != abi::NV_ENC_SUCCESS || map.mapped_resource.is_null() {
            // SAFETY: unwind registration.
            unsafe {
                let _ = (self.shared.funcs.nv_enc_unregister_resource.unwrap())(
                    self.shared.encoder.0,
                    reg.registered_resource,
                );
            }
            release_bs(&self.shared, bs_idx);
            return Err(map_st);
        }

        let pts = if wire_seq > 0 {
            wire_seq
        } else {
            self.next_pts
        };
        let idr = self.force_idr;
        let mut pic = Box::new(abi::NvEncPicParams::zeroed());
        pic.put_u32(offsets::PIC_VERSION, self.shared.api.picture());
        pic.put_u32(offsets::PIC_WIDTH, self.width);
        pic.put_u32(offsets::PIC_HEIGHT, self.height);
        pic.put_u32(
            offsets::PIC_FLAGS,
            if idr {
                abi::NV_ENC_PIC_FLAG_FORCEIDR | abi::NV_ENC_PIC_FLAG_OUTPUT_SPSPPS
            } else {
                0
            },
        );
        pic.put_u32(offsets::PIC_FRAME_IDX, pts as u32);
        pic.put_u64(offsets::PIC_TIMESTAMP, pts);
        pic.put_ptr(offsets::PIC_INPUT_BUFFER, map.mapped_resource);
        pic.put_ptr(offsets::PIC_OUTPUT_BITSTREAM, bs_buf);
        pic.put_ptr(offsets::PIC_COMPLETION_EVENT, bs_event);
        pic.put_u32(offsets::PIC_BUFFER_FMT, map.mapped_buffer_fmt);
        pic.put_u32(offsets::PIC_STRUCT, abi::NV_ENC_PIC_STRUCT_FRAME);

        // SAFETY: `encoder`, `mapped_resource`, `bs_buf`, and `bs_event` are live.
        let enc_st = unsafe {
            (self.shared.funcs.nv_enc_encode_picture.unwrap())(self.shared.encoder.0, pic.as_mut())
        };
        if enc_st != abi::NV_ENC_SUCCESS && enc_st != abi::NV_ENC_ERR_NEED_MORE_INPUT {
            // SAFETY: unwind map + registration on failure.
            unsafe {
                let _ = (self.shared.funcs.nv_enc_unmap_input_resource.unwrap())(
                    self.shared.encoder.0,
                    map.mapped_resource,
                );
                let _ = (self.shared.funcs.nv_enc_unregister_resource.unwrap())(
                    self.shared.encoder.0,
                    reg.registered_resource,
                );
            }
            release_bs(&self.shared, bs_idx);
            return Err(enc_st);
        }

        self.next_pts = pts.saturating_add(1);
        if idr {
            self.force_idr = false;
        }
        self.shared.in_flight.fetch_add(1, Ordering::AcqRel);
        lock(&self.shared.pending).push_back(PendingNvenc {
            bitstream_idx: bs_idx,
            slot,
            source_seq,
            present_qpc,
            submit_qpc,
            requested_idr: idr,
            repeat,
            mapped: SendPtr(map.mapped_resource),
            registered: SendPtr(reg.registered_resource),
            _texture: texture,
        });
        if let Some(t) = &self.retrieve_thread {
            t.thread().unpark();
        }
        Ok(true)
    }

    pub fn poll_ready(&mut self) -> Result<Option<EncodedAu>, String> {
        self.drain_completed_inputs();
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
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.retrieve_thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
        self.drain_completed_inputs();
        // Unmap/unregister any leftover pending inputs before destroying bitstreams and session.
        let encoder = self.shared.encoder.0;
        let funcs = &self.shared.funcs;
        for p in lock(&self.shared.pending).drain(..) {
            let slot = p.slot;
            // SAFETY: `encoder` is still live; `retrieve_thread` has already joined.
            unsafe {
                let _ = (funcs.nv_enc_unmap_input_resource.unwrap())(encoder, p.mapped.0);
                let _ = (funcs.nv_enc_unregister_resource.unwrap())(encoder, p.registered.0);
            }
            drop(p);
            self.shared.pool.release(self.shared.generation, slot);
        }
        for au in lock(&self.shared.ready).drain(..) {
            if au.last {
                self.shared.pool.release(self.shared.generation, au.slot);
            }
        }
        let mut bss = lock(&self.shared.bitstreams);
        cleanup_bitstreams(funcs, encoder, self.shared.api, &mut bss);
        drop(bss);
        if let Some(destroy) = funcs.nv_enc_destroy_encoder {
            // SAFETY: all inputs, events, and bitstreams were released above.
            unsafe {
                let _ = destroy(encoder);
            }
        }
    }
}

fn cleanup_bitstreams(
    funcs: &abi::NvEncodeApiFunctionList,
    encoder: *mut c_void,
    api: ApiVersion,
    slots: &mut Vec<BitstreamSlot>,
) {
    for s in slots.drain(..) {
        if let Some(ev) = s.event
            && let Some(unreg) = funcs.nv_enc_unregister_async_event
        {
            let mut ep = abi::NvEncEventParams::new(api.event_params(), ev.as_raw().0);
            // SAFETY: `ev` is live until dropped at end of scope.
            unsafe {
                let _ = unreg(encoder, &mut ep);
            }
        }
        if !s.buf.0.is_null()
            && let Some(destroy_bs) = funcs.nv_enc_destroy_bitstream_buffer
        {
            // SAFETY: `s.buf.0` was created on `encoder`.
            unsafe {
                let _ = destroy_bs(encoder, s.buf.0);
            }
        }
    }
}

fn nvenc_retrieve_loop(shared: &SharedState) {
    while !shared.stop.load(Ordering::Acquire) {
        let next = lock(&shared.pending).pop_front();
        let Some(p) = next else {
            std::thread::park_timeout(Duration::from_millis(5));
            continue;
        };

        let (bs_buf, bs_event) = {
            let bss = lock(&shared.bitstreams);
            let s = &bss[p.bitstream_idx];
            (s.buf.0, s.event.as_ref().map(OwnedHandle::as_raw))
        };

        if shared.async_mode
            && let Some(ev) = bs_event
        {
            // Wait up to 250 ms for the GPU completion event so stop checks stay responsive.
            let mut waited = false;
            for _ in 0..10 {
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                // SAFETY: `ev` stays live until `Drop` joins this thread.
                if unsafe { WaitForSingleObject(ev, 25) } == WAIT_OBJECT_0 {
                    waited = true;
                    break;
                }
            }
            if !waited && shared.stop.load(Ordering::Acquire) {
                let slot = p.slot;
                lock(&shared.completed_inputs).push(CompletedInput {
                    mapped: p.mapped,
                    registered: p.registered,
                    _texture: p._texture,
                });
                lock(&shared.bitstreams)[p.bitstream_idx].in_use = false;
                shared.in_flight.fetch_sub(1, Ordering::AcqRel);
                shared.pool.release(shared.generation, slot);
                break;
            }
        }

        let mut lock_bs = Box::new(abi::NvEncLockBitstream::zeroed());
        lock_bs.put_u32(offsets::LOCK_VERSION, shared.api.lock_bitstream());
        lock_bs.put_ptr(offsets::LOCK_OUTPUT_BITSTREAM, bs_buf);
        // SAFETY: `encoder` and `bs_buf` are live.
        let st = unsafe {
            (shared.funcs.nv_enc_lock_bitstream.unwrap())(shared.encoder.0, lock_bs.as_mut())
        };

        let mut extracted = None;
        if st == abi::NV_ENC_SUCCESS {
            let size = lock_bs.get_u32(offsets::LOCK_SIZE_BYTES) as usize;
            let ptr = lock_bs.get_ptr(offsets::LOCK_BUFFER_PTR) as *const u8;
            let pic_type = lock_bs.get_u32(offsets::LOCK_PIC_TYPE);
            let bytes = if !ptr.is_null() && size > 0 && size <= 64 * 1024 * 1024 {
                // SAFETY: NVENC guarantees `ptr..ptr+size` is readable until `nvEncUnlockBitstream`.
                unsafe { core::slice::from_raw_parts(ptr, size).to_vec() }
            } else {
                Vec::new()
            };
            // SAFETY: matched to successful `nvEncLockBitstream` above.
            unsafe {
                let _ = (shared.funcs.nv_enc_unlock_bitstream.unwrap())(shared.encoder.0, bs_buf);
            }
            let is_key = pic_type == abi::NV_ENC_PIC_TYPE_IDR || p.requested_idr;
            if !bytes.is_empty() {
                extracted = Some((bytes, is_key));
            }
        }

        // Hand the finished input resource back to `rlvd-encode` for serialized unmap/unregister
        // so `rlvd-nvenc-out` never invokes non-lock NVENC APIs concurrently with submit/reconfig.
        let slot = p.slot;
        let source_seq = p.source_seq;
        let present_qpc = p.present_qpc;
        let submit_qpc = p.submit_qpc;
        let repeat = p.repeat;
        lock(&shared.completed_inputs).push(CompletedInput {
            mapped: p.mapped,
            registered: p.registered,
            _texture: p._texture,
        });
        lock(&shared.bitstreams)[p.bitstream_idx].in_use = false;

        if st != abi::NV_ENC_SUCCESS {
            shared.pool.release(shared.generation, slot);
            *lock(&shared.error) = Some(format!("NVENC nvEncLockBitstream failed: {st}"));
            shared.in_flight.fetch_sub(1, Ordering::AcqRel);
            // SAFETY: `ready_event` is owned by `shared`.
            unsafe {
                let _ = SetEvent(shared.ready_event.as_raw());
            }
            break;
        }

        if let Some((bytes, keyframe)) = extracted {
            let au = EncodedAu {
                bytes,
                keyframe,
                first: true,
                last: true,
                slot,
                source_seq,
                present_qpc,
                submit_qpc,
                repeat,
            };
            let mut ready = lock(&shared.ready);
            ready.push_back(au);
            drop(ready);
            shared.in_flight.fetch_sub(1, Ordering::AcqRel);
            // SAFETY: `ready_event` is owned by `shared`.
            unsafe {
                let _ = SetEvent(shared.ready_event.as_raw());
            }
        } else {
            shared.pool.release(shared.generation, slot);
            shared.in_flight.fetch_sub(1, Ordering::AcqRel);
        }
    }
}
