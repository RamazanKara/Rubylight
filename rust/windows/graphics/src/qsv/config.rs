//! oneVPL encoder parameters, extended buffers, and pure rate-control helpers.

#![allow(non_upper_case_globals)]

use anyhow::{Result, bail, ensure};
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_win_abi::qsv::*;
use std::mem::{size_of, zeroed};

/// The oneVPL status values this backend interprets.
pub(super) const OK: mfxStatus = mfxStatus_MFX_ERR_NONE;
pub(super) const ERR_NOT_ENOUGH_BUFFER: mfxStatus = mfxStatus_MFX_ERR_NOT_ENOUGH_BUFFER;
pub(super) const ERR_MORE_DATA: mfxStatus = mfxStatus_MFX_ERR_MORE_DATA;
pub(super) const ERR_DEVICE_LOST: mfxStatus = mfxStatus_MFX_ERR_DEVICE_LOST;
pub(super) const ERR_GPU_HANG: mfxStatus = mfxStatus_MFX_ERR_GPU_HANG;
pub(super) const WRN_IN_EXECUTION: mfxStatus = mfxStatus_MFX_WRN_IN_EXECUTION;
pub(super) const WRN_DEVICE_BUSY: mfxStatus = mfxStatus_MFX_WRN_DEVICE_BUSY;
pub(super) const WRN_PARTIAL_ACCELERATION: mfxStatus = mfxStatus_MFX_WRN_PARTIAL_ACCELERATION;

pub(super) fn status_name(status: mfxStatus) -> &'static str {
    match status {
        mfxStatus_MFX_ERR_NONE => "MFX_ERR_NONE",
        mfxStatus_MFX_ERR_UNKNOWN => "MFX_ERR_UNKNOWN",
        mfxStatus_MFX_ERR_NULL_PTR => "MFX_ERR_NULL_PTR",
        mfxStatus_MFX_ERR_UNSUPPORTED => "MFX_ERR_UNSUPPORTED",
        mfxStatus_MFX_ERR_MEMORY_ALLOC => "MFX_ERR_MEMORY_ALLOC",
        mfxStatus_MFX_ERR_NOT_ENOUGH_BUFFER => "MFX_ERR_NOT_ENOUGH_BUFFER",
        mfxStatus_MFX_ERR_INVALID_HANDLE => "MFX_ERR_INVALID_HANDLE",
        mfxStatus_MFX_ERR_LOCK_MEMORY => "MFX_ERR_LOCK_MEMORY",
        mfxStatus_MFX_ERR_NOT_INITIALIZED => "MFX_ERR_NOT_INITIALIZED",
        mfxStatus_MFX_ERR_NOT_FOUND => "MFX_ERR_NOT_FOUND",
        mfxStatus_MFX_ERR_MORE_DATA => "MFX_ERR_MORE_DATA",
        mfxStatus_MFX_ERR_MORE_SURFACE => "MFX_ERR_MORE_SURFACE",
        mfxStatus_MFX_ERR_ABORTED => "MFX_ERR_ABORTED",
        mfxStatus_MFX_ERR_DEVICE_LOST => "MFX_ERR_DEVICE_LOST",
        mfxStatus_MFX_ERR_INCOMPATIBLE_VIDEO_PARAM => "MFX_ERR_INCOMPATIBLE_VIDEO_PARAM",
        mfxStatus_MFX_ERR_INVALID_VIDEO_PARAM => "MFX_ERR_INVALID_VIDEO_PARAM",
        mfxStatus_MFX_ERR_UNDEFINED_BEHAVIOR => "MFX_ERR_UNDEFINED_BEHAVIOR",
        mfxStatus_MFX_ERR_DEVICE_FAILED => "MFX_ERR_DEVICE_FAILED",
        mfxStatus_MFX_ERR_MORE_BITSTREAM => "MFX_ERR_MORE_BITSTREAM",
        mfxStatus_MFX_ERR_GPU_HANG => "MFX_ERR_GPU_HANG",
        mfxStatus_MFX_ERR_REALLOC_SURFACE => "MFX_ERR_REALLOC_SURFACE",
        mfxStatus_MFX_ERR_RESOURCE_MAPPED => "MFX_ERR_RESOURCE_MAPPED",
        mfxStatus_MFX_ERR_NOT_IMPLEMENTED => "MFX_ERR_NOT_IMPLEMENTED",
        mfxStatus_MFX_ERR_MORE_EXTBUFFER => "MFX_ERR_MORE_EXTBUFFER",
        mfxStatus_MFX_WRN_IN_EXECUTION => "MFX_WRN_IN_EXECUTION",
        mfxStatus_MFX_WRN_DEVICE_BUSY => "MFX_WRN_DEVICE_BUSY",
        mfxStatus_MFX_WRN_VIDEO_PARAM_CHANGED => "MFX_WRN_VIDEO_PARAM_CHANGED",
        mfxStatus_MFX_WRN_PARTIAL_ACCELERATION => "MFX_WRN_PARTIAL_ACCELERATION",
        mfxStatus_MFX_WRN_INCOMPATIBLE_VIDEO_PARAM => "MFX_WRN_INCOMPATIBLE_VIDEO_PARAM",
        mfxStatus_MFX_WRN_VALUE_NOT_CHANGED => "MFX_WRN_VALUE_NOT_CHANGED",
        mfxStatus_MFX_WRN_OUT_OF_RANGE => "MFX_WRN_OUT_OF_RANGE",
        mfxStatus_MFX_WRN_FILTER_SKIPPED => "MFX_WRN_FILTER_SKIPPED",
        mfxStatus_MFX_ERR_NONE_PARTIAL_OUTPUT => "MFX_ERR_NONE_PARTIAL_OUTPUT",
        mfxStatus_MFX_WRN_ALLOC_TIMEOUT_EXPIRED => "MFX_WRN_ALLOC_TIMEOUT_EXPIRED",
        _ => "unknown MFX status",
    }
}

fn status_hint(status: mfxStatus) -> &'static str {
    match status {
        mfxStatus_MFX_ERR_UNSUPPORTED | mfxStatus_MFX_ERR_NOT_IMPLEMENTED => {
            " (this GPU or driver does not support the requested encoder)"
        }
        mfxStatus_MFX_ERR_INCOMPATIBLE_VIDEO_PARAM | mfxStatus_MFX_ERR_INVALID_VIDEO_PARAM => {
            " (the requested stream parameters are not supported)"
        }
        mfxStatus_MFX_ERR_DEVICE_LOST | mfxStatus_MFX_ERR_GPU_HANG => {
            " (the Intel graphics device was lost or stopped responding)"
        }
        mfxStatus_MFX_WRN_PARTIAL_ACCELERATION => {
            " (the driver would use software or partial acceleration, which Quick Sync refuses)"
        }
        _ => "",
    }
}

/// What Intel's runtime answered instead of doing `operation`.
#[derive(Debug)]
pub(super) struct MfxError {
    pub(super) status: mfxStatus,
    operation: &'static str,
}

impl std::fmt::Display for MfxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { status, operation } = *self;
        write!(
            f,
            "Intel Quick Sync {operation} failed: {}{} ({status})",
            status_name(status),
            status_hint(status)
        )
    }
}

impl std::error::Error for MfxError {}

pub(super) fn mfx_error(status: mfxStatus, operation: &'static str) -> anyhow::Error {
    MfxError { status, operation }.into()
}

// bindgen emits signed C enums for MSVC and unsigned ones for MinGW.
// oneVPL consumes the same 32-bit pattern for codec, format and buffer IDs.
fn vpl_id(value: impl Into<i64>) -> u32 {
    value.into() as u32
}

pub(super) fn codec_id(codec: u8) -> Result<u32> {
    Ok(match codec {
        0 => vpl_id(MFX_CODEC_AVC),
        1 => vpl_id(MFX_CODEC_HEVC),
        2 => vpl_id(MFX_CODEC_AV1),
        _ => bail!("Intel Quick Sync does not encode this codec"),
    })
}

pub(super) fn codec_profile(coded: &Negotiated) -> Result<u16> {
    let ten = coded.ten_bit();
    Ok(match coded.codec {
        0 if ten => bail!("Intel Quick Sync H.264 does not encode 10-bit streams"),
        0 => MFX_PROFILE_AVC_HIGH as u16,
        1 if ten => MFX_PROFILE_HEVC_MAIN10 as u16,
        1 => MFX_PROFILE_HEVC_MAIN as u16,
        2 => MFX_PROFILE_AV1_MAIN as u16,
        _ => bail!("Intel Quick Sync does not encode this codec"),
    })
}

pub(super) fn fourcc(coded: &Negotiated) -> u32 {
    if coded.ten_bit() {
        vpl_id(MFX_FOURCC_P010)
    } else {
        vpl_id(MFX_FOURCC_NV12)
    }
}

/// The coded picture's own settings: packed 4:4:4 streams code a larger
/// 4:2:0 picture, as the AMF and NVENC backends do.
pub(super) fn coded_config(config: &Negotiated) -> Result<Negotiated> {
    config.validate()?;
    if config.yuv444 {
        bail!("Intel Quick Sync supports only 4:2:0; turn off YUV 4:4:4 or use PyroWave for 4:4:4");
    }
    if config.codec > 2 {
        bail!("Intel Quick Sync does not encode PyroWave streams");
    }
    let mut coded = config.clone();
    if config.chroma_packing != 0 {
        (coded.width, coded.height) = config.coded_size();
        coded.sdr_10bit = config.ten_bit();
        coded.hdr = false;
        coded.csc_mode = 3;
        coded.chroma_packing = 0;
    }
    if coded.ten_bit() && coded.codec == 0 {
        bail!("Intel Quick Sync H.264 does not encode 10-bit or HDR streams");
    }
    if coded.width == 0
        || coded.height == 0
        || !coded.width.is_multiple_of(2)
        || !coded.height.is_multiple_of(2)
    {
        bail!("Intel Quick Sync requires an even, nonzero picture size for NV12/P010");
    }
    if coded.width > 65520 || coded.height > 65520 {
        bail!(
            "Intel Quick Sync cannot encode a {}x{} picture",
            coded.width,
            coded.height
        );
    }
    Ok(coded)
}

/// The scaled CBR fields. BRC values are 16-bit and scaled by
/// `BRCParamMultiplier`, so high bitrates stay representable without changing
/// the requested rate materially.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RateFields {
    pub(super) multiplier: u16,
    pub(super) initial_delay_kb: u16,
    pub(super) buffer_size_kb: u16,
    pub(super) target_kbps: u16,
    pub(super) max_kbps: u16,
}

/// How many pictures' share of the bitrate the buffer holds:
/// - `lowest_latency`: 1 for the tightest latency ceiling.
/// - `reference`: 5 (matching NVENC's `+400%` headroom) so complex keyframes keep detail.
/// - `balanced` / `workstation` (default): 2.
///
/// H.264 always gets 5. With 2 the encoder left most of the bitrate unused: a game at 854x480
/// looked the same at 60 Mbps as at 5, blurred, and 97 % of what it wrote was padding. With 4 that
/// still happened to a page of text at some bitrates (Intel's Linux driver, Gen 9.5, December
/// 2026). HEVC lost next to nothing.
fn buffered_pictures(coded: &Negotiated, stream_preset: &str) -> u64 {
    match stream_preset {
        _ if coded.codec == 0 => 5,
        "lowest_latency" => 1,
        "reference" => 5,
        _ => 2,
    }
}

fn macroblocks(coded: &Negotiated) -> u64 {
    u64::from(coded.width.div_ceil(16)) * u64::from(coded.height.div_ceil(16))
}

/// The highest bitrate H.264 gets. A picture may have 192 bytes for each of its macroblocks, half of
/// what it is without compression. An encoder asked for more than that wrote next to nothing and
/// padded the rest, from 74.6 Mbps on at 854x480 and 30 fps. This stays a tenth below.
pub(super) fn highest_kbps(coded: &Negotiated) -> u32 {
    if coded.codec != 0 {
        return u32::MAX;
    }
    let second = macroblocks(coded) * 192 * 8 * u64::from(coded.fps_millihz().max(1000));
    (second / 1_000_000 * 9 / 10).clamp(1, u64::from(u32::MAX)) as u32
}

/// The smallest buffer H.264 gets. Its coarsest keyframe has to fit in with room to spare, or the
/// encoder skips every picture after it and the stream stands still, as it did at 2 to 4 Mbps in
/// 1080p.
fn smallest_buffer_kb(coded: &Negotiated) -> u64 {
    const FULL_HD: u64 = 120 * 68;
    if coded.codec != 0 {
        return 0;
    }
    (80 * macroblocks(coded).max(FULL_HD)).div_ceil(FULL_HD)
}

pub(super) fn rate_fields(
    coded: &Negotiated,
    bitrate_kbps: u32,
    stream_preset: &str,
) -> RateFields {
    let bitrate = bitrate_kbps.min(highest_kbps(coded)).max(1);
    let multiplier = bitrate.div_ceil(60_000).clamp(1, 65_535) as u16;
    let scale = u32::from(multiplier);
    // Both TargetKbps and MaxKbps are ceilings supplied by the stream.
    // Quantize down by less than one unit instead of exceeding either.
    let field = (bitrate / scale).clamp(1, 65_535) as u16;
    let fps = u64::from(coded.fps_millihz().max(1000));
    let frame_kb = ((u64::from(bitrate) * 1000).div_ceil(8 * fps)).max(1);
    let buffer_actual = frame_kb
        .saturating_mul(buffered_pictures(coded, stream_preset))
        .max(smallest_buffer_kb(coded))
        .min(u64::from(u16::MAX) * u64::from(scale));
    let buffer_size_kb = (buffer_actual.div_ceil(u64::from(scale)) as u32).clamp(1, 65_535) as u16;
    let initial_delay_kb = (buffer_size_kb / 2).max(1);
    RateFields {
        multiplier,
        initial_delay_kb,
        buffer_size_kb,
        target_kbps: field,
        max_kbps: field,
    }
}

/// The lowest bitrate Intel's runtime has for a stream of this size; it raises a lower one to that.
/// H.264 only: the uncompressed pictures divided by 700, which is 2,148 Kbps at 1080p60 and 4,297 at
/// 120 fps, as a chip answered (Gen 9.5, December 2026).
fn lowest_kbps(coded: &Negotiated) -> u32 {
    if coded.codec != 0 {
        return 0;
    }
    let samples =
        u64::from(coded.width.next_multiple_of(16)) * u64::from(coded.height.next_multiple_of(16));
    (samples * 12 * u64::from(coded.fps_millihz()) / 700_000_000) as u32
}

pub(super) fn frame_info(coded: &Negotiated) -> mfxFrameInfo {
    let mut info: mfxFrameInfo = unsafe {
        // SAFETY: mfxFrameInfo is a plain C struct of integers and nested unions; all-zero is a
        // valid empty initializer before the fields below are filled.
        zeroed()
    };
    info.BitDepthLuma = if coded.ten_bit() { 10 } else { 8 };
    info.BitDepthChroma = info.BitDepthLuma;
    // D3D11 P010 stores its ten significant bits in the high bits of each word.
    info.Shift = u16::from(coded.ten_bit());
    info.FourCC = fourcc(coded);
    info.__bindgen_anon_1 = mfxFrameInfo__bindgen_ty_1 {
        __bindgen_anon_1: mfxFrameInfo__bindgen_ty_1__bindgen_ty_1 {
            Width: coded.width.next_multiple_of(16) as u16,
            Height: coded.height.next_multiple_of(16) as u16,
            CropX: 0,
            CropY: 0,
            CropW: coded.width as u16,
            CropH: coded.height as u16,
        },
    };
    info.FrameRateExtN = coded.fps_millihz();
    info.FrameRateExtD = 1000;
    info.PicStruct = MFX_PICSTRUCT_PROGRESSIVE as u16;
    info.ChromaFormat = MFX_CHROMAFORMAT_YUV420 as u16;
    info
}

/// Extended buffers attached to the parameters an encoder opens with.
pub(super) struct ExtBuffers {
    coding: mfxExtCodingOption,
    coding2: mfxExtCodingOption2,
    coding3: mfxExtCodingOption3,
    signal: mfxExtVideoSignalInfo,
}

impl ExtBuffers {
    pub(super) fn new(coded: &Negotiated) -> Self {
        // SAFETY: every extension buffer is a C struct of integers and arrays; zeroing gives
        // reserved fields their documented zero value before the used fields are set.
        let mut ext: Self = unsafe { zeroed() };
        ext.coding.Header = mfxExtBuffer {
            BufferId: vpl_id(MFX_EXTBUFF_CODING_OPTION),
            BufferSz: size_of::<mfxExtCodingOption>() as u32,
        };
        ext.coding.NalHrdConformance = MFX_CODINGOPTION_OFF as u16;
        ext.coding.PicTimingSEI = MFX_CODINGOPTION_OFF as u16;

        ext.coding2.Header = mfxExtBuffer {
            BufferId: vpl_id(MFX_EXTBUFF_CODING_OPTION2),
            BufferSz: size_of::<mfxExtCodingOption2>() as u32,
        };
        ext.coding2.IntRefType = MFX_REFRESH_NO as u16;
        ext.coding2.BRefType = MFX_B_REF_OFF as u16;
        ext.coding2.AdaptiveI = MFX_CODINGOPTION_OFF as u16;
        ext.coding2.AdaptiveB = MFX_CODINGOPTION_OFF as u16;
        if coded.codec == 0 {
            ext.coding2.RepeatPPS = MFX_CODINGOPTION_ON as u16;
        }
        ext.coding2.BufferingPeriodSEI = MFX_BPSEI_DEFAULT as u16;

        ext.coding3.Header = mfxExtBuffer {
            BufferId: vpl_id(MFX_EXTBUFF_CODING_OPTION3),
            BufferSz: size_of::<mfxExtCodingOption3>() as u32,
        };
        ext.coding3.ScenarioInfo = MFX_SCENARIO_GAME_STREAMING as u16;
        ext.coding3.ContentInfo = MFX_CONTENT_FULL_SCREEN_VIDEO as u16;
        // LowDelayBRC is for VBR/VCM. Keep CBR and HRD options consistent.
        if coded.codec == 1 {
            ext.coding3.GPB = MFX_CODINGOPTION_OFF as u16;
        }

        ext.signal.Header = mfxExtBuffer {
            BufferId: vpl_id(MFX_EXTBUFF_VIDEO_SIGNAL_INFO),
            BufferSz: size_of::<mfxExtVideoSignalInfo>() as u32,
        };
        ext.signal.VideoFormat = 5; // unspecified in H.264/HEVC/AV1 VUI
        ext.signal.VideoFullRange = u16::from(coded.full_range());
        ext.signal.ColourDescriptionPresent = 1;
        ext.signal.ColourPrimaries = if coded.hdr || coded.color_matrix() == 2 {
            9 // BT.2020
        } else if coded.color_matrix() == 0 {
            6 // SMPTE 170M
        } else {
            1 // BT.709
        };
        ext.signal.TransferCharacteristics = if coded.hlg() {
            18 // ARIB STD-B67 HLG
        } else if coded.hdr {
            16 // SMPTE ST 2084 PQ
        } else {
            match coded.color_matrix() {
                0 => 6,  // SMPTE 170M
                2 => 14, // BT.2020 10-bit
                _ => 1,  // BT.709
            }
        };
        ext.signal.MatrixCoefficients = match coded.color_matrix() {
            0 => 6,
            2 => 9,
            _ => 1,
        };
        ext
    }

    /// Stable pointers to the attached buffers. The returned array must stay
    /// alive while the parameter pointing to it is used.
    pub(super) fn pointers(
        &mut self,
        codec: u8,
        coding1: bool,
        coding2: bool,
        coding3: bool,
    ) -> ([*mut mfxExtBuffer; 4], u16) {
        let mut ptrs = [std::ptr::null_mut(); 4];
        let mut count = 0;
        // AV1 has neither NAL units nor PPS headers.
        if codec != 2 {
            if coding1 {
                ptrs[count] = &raw mut self.coding.Header;
                count += 1;
            }
            if coding2 {
                ptrs[count] = &raw mut self.coding2.Header;
                count += 1;
            }
        }
        if coding3 {
            ptrs[count] = &raw mut self.coding3.Header;
            count += 1;
        }
        ptrs[count] = &raw mut self.signal.Header;
        count += 1;
        (ptrs, count as u16)
    }
}

/// The references an encoder is asked to use and to keep with one picture, each by the encoder's
/// own count of pictures since it opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Wishes {
    /// The one to predict this picture from.
    pub(super) from: Option<u32>,
    pub(super) forget: Option<u32>,
    /// This picture itself, to be kept as this long-term reference.
    pub(super) keep: Option<(u32, u16)>,
}

pub(super) fn reference_list(wishes: &Wishes) -> mfxExtAVCRefListCtrl {
    // SAFETY: a C structure of integers and arrays of them; zero is every field's "not set".
    let mut list: mfxExtAVCRefListCtrl = unsafe { zeroed() };
    list.Header = mfxExtBuffer {
        BufferId: vpl_id(MFX_EXTBUFF_AVC_REFLIST_CTRL),
        BufferSz: size_of::<mfxExtAVCRefListCtrl>() as u32,
    };
    // As every stream had before: predicted from one picture, whatever else is kept.
    list.NumRefIdxL0Active = 1;
    for entry in (list.PreferredRefList.iter_mut())
        .chain(&mut list.RejectedRefList)
        .chain(&mut list.LongTermRefList)
    {
        entry.FrameOrder = MFX_FRAMEORDER_UNKNOWN as u32;
        entry.PicStruct = MFX_PICSTRUCT_PROGRESSIVE as u16;
    }
    if let Some(order) = wishes.from {
        list.PreferredRefList[0].FrameOrder = order;
    }
    if let Some(order) = wishes.forget {
        list.RejectedRefList[0].FrameOrder = order;
    }
    if let Some((order, slot)) = wishes.keep {
        list.ApplyLongTermIdx = 1;
        list.LongTermRefList[0].FrameOrder = order;
        list.LongTermRefList[0].LongTermIdx = slot;
    }
    list
}

/// Where the encoder finds a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Memory {
    /// In a texture on the graphics card ([`super::frames`]).
    Card,
    /// In main memory, copied there and back again.
    Main,
}

impl Memory {
    fn pattern(self) -> u16 {
        match self {
            Self::Card => MFX_IOPATTERN_IN_VIDEO_MEMORY as u16,
            Self::Main => MFX_IOPATTERN_IN_SYSTEM_MEMORY as u16,
        }
    }
}

pub(super) fn video_param(
    coded: &Negotiated,
    bitrate_kbps: u32,
    stream_preset: &str,
    memory: Memory,
) -> Result<mfxVideoParam> {
    let rate = rate_fields(coded, bitrate_kbps, stream_preset);
    let mut mfx: mfxInfoMFX = unsafe {
        // SAFETY: mfxInfoMFX is a C struct of integer fields and unions; zeroing initializes its
        // reserved fields and the unused decode/JPEG union members.
        zeroed()
    };
    mfx.BRCParamMultiplier = rate.multiplier;
    mfx.FrameInfo = frame_info(coded);
    mfx.CodecId = codec_id(coded.codec)?;
    mfx.CodecProfile = codec_profile(coded)?;
    mfx.CodecLevel = MFX_LEVEL_UNKNOWN as u16;
    mfx.NumThread = 0;
    mfx.__bindgen_anon_1 = mfxInfoMFX__bindgen_ty_1 {
        __bindgen_anon_1: mfxInfoMFX__bindgen_ty_1__bindgen_ty_1 {
            TargetUsage: MFX_TARGETUSAGE_BEST_SPEED as u16,
            GopPicSize: u16::MAX,
            GopRefDist: 1,
            GopOptFlag: MFX_GOP_CLOSED as u16,
            IdrInterval: if coded.codec == 1 { 1 } else { 0 },
            RateControlMethod: MFX_RATECONTROL_CBR as u16,
            __bindgen_anon_1: mfxInfoMFX__bindgen_ty_1__bindgen_ty_1__bindgen_ty_1 {
                InitialDelayInKB: rate.initial_delay_kb,
            },
            BufferSizeInKB: rate.buffer_size_kb,
            __bindgen_anon_2: mfxInfoMFX__bindgen_ty_1__bindgen_ty_1__bindgen_ty_2 {
                TargetKbps: rate.target_kbps,
            },
            __bindgen_anon_3: mfxInfoMFX__bindgen_ty_1__bindgen_ty_1__bindgen_ty_3 {
                MaxKbps: rate.max_kbps,
            },
            NumSlice: coded.slices.clamp(1, 16) as u16,
            // RTSP's maxNumReferenceFrames is a decoder limit. Zero leaves
            // the choice to the driver only if the client set no ceiling.
            NumRefFrame: coded.references as u16,
            EncodedOrder: 0,
        },
    };
    let mut param: mfxVideoParam = unsafe {
        // SAFETY: mfxVideoParam is a C struct of integer fields and a union; zeroing initializes
        // reserved fields before the encoding member is written.
        zeroed()
    };
    param.AsyncDepth = 1;
    param.__bindgen_anon_1 = mfxVideoParam__bindgen_ty_1 { mfx };
    param.IOPattern = memory.pattern();
    Ok(param)
}

/// Check both the corrected Query result and the encoder's working parameters
/// after Init. Return the actual CBR target in Kbps, including scaling.
pub(super) fn validate_param(
    param: &mfxVideoParam,
    coded: &Negotiated,
    requested_kbps: u32,
    stream_preset: &str,
    memory: Memory,
) -> Result<u32> {
    // SAFETY: the caller passes the encoding variant of mfxVideoParam.
    let mfx = unsafe { param.__bindgen_anon_1.mfx };
    let frame = mfx.FrameInfo;
    // SAFETY: progressive video uses the frame geometry and encoding variants.
    let (info, enc) = unsafe {
        (
            frame.__bindgen_anon_1.__bindgen_anon_1,
            mfx.__bindgen_anon_1.__bindgen_anon_1,
        )
    };
    ensure!(
        mfx.CodecId == codec_id(coded.codec)? && mfx.CodecProfile == codec_profile(coded)?,
        "Intel Quick Sync changed the requested codec or profile"
    );
    let depth = if coded.ten_bit() { 10 } else { 8 };
    ensure!(
        param.IOPattern == memory.pattern()
            && frame.FourCC == fourcc(coded)
            && frame.ChromaFormat == MFX_CHROMAFORMAT_YUV420 as u16
            && frame.PicStruct == MFX_PICSTRUCT_PROGRESSIVE as u16
            && frame.Shift == u16::from(coded.ten_bit())
            && frame.BitDepthLuma == depth
            && frame.BitDepthChroma == depth,
        "Intel Quick Sync changed the requested {depth}-bit 4:2:0 input format"
    );
    ensure!(
        u32::from(info.Width) == coded.width.next_multiple_of(16)
            && u32::from(info.Height) == coded.height.next_multiple_of(16)
            && info.CropX == 0
            && info.CropY == 0
            && u32::from(info.CropW) == coded.width
            && u32::from(info.CropH) == coded.height,
        "Intel Quick Sync does not support {}x{} (the driver requires {}x{})",
        coded.width,
        coded.height,
        info.Width,
        info.Height
    );
    // Drivers may normalize 59.940 Hz to 60000/1001. Compare at the
    // precision negotiated by the client.
    let denominator = u64::from(frame.FrameRateExtD);
    ensure!(
        denominator != 0
            && (u64::from(frame.FrameRateExtN) * 1000 + denominator / 2) / denominator
                == u64::from(coded.fps_millihz()),
        "Intel Quick Sync changed the requested frame rate"
    );
    ensure!(
        param.AsyncDepth == 1 && enc.GopRefDist == 1 && enc.EncodedOrder == 0,
        "Intel Quick Sync cannot keep the requested low-delay encoding order"
    );
    ensure!(
        coded.references == 0 || (1..=coded.references).contains(&u32::from(enc.NumRefFrame)),
        "Intel Quick Sync returned {} references for a client limit of {}",
        enc.NumRefFrame,
        coded.references
    );
    ensure!(
        enc.RateControlMethod == MFX_RATECONTROL_CBR as u16,
        "Intel Quick Sync did not accept constant bitrate encoding"
    );
    let scale = u32::from(mfx.BRCParamMultiplier.max(1));
    // SAFETY: CBR selects the bitrate members of both unions.
    let (target, maximum) = unsafe {
        (
            u32::from(enc.__bindgen_anon_2.TargetKbps) * scale,
            u32::from(enc.__bindgen_anon_3.MaxKbps) * scale,
        )
    };
    let rate = rate_fields(coded, requested_kbps, stream_preset);
    let asked = u32::from(rate.target_kbps) * u32::from(rate.multiplier);
    let lowest = lowest_kbps(coded);
    let raised = target > asked && target <= lowest;
    // A zero MaxKbps is unspecified in CBR. Any explicit maximum must
    // respect the wire budget, including when a driver changes the scale.
    // Only the lowest rate there is may be above it: no stream may end over that.
    let budget = if raised {
        requested_kbps.max(lowest)
    } else {
        requested_kbps
    };
    ensure!(
        (target == asked || raised) && (maximum == 0 || (target..=budget).contains(&maximum)),
        "Intel Quick Sync returned a {target} Kbps target and {maximum} Kbps maximum for a {requested_kbps} Kbps request"
    );
    Ok(target)
}

/// Whether Init or Query reported that the driver would not stay on the
/// hardware path. Software and partial acceleration are refused rather than
/// silently accepted.
pub(super) fn ensure_hardware(status: mfxStatus, operation: &'static str) -> Result<()> {
    if status == WRN_PARTIAL_ACCELERATION {
        bail!(
            "Intel Quick Sync {operation} refused software/partial acceleration (MFX_WRN_PARTIAL_ACCELERATION); hardware encoding is unavailable on this GPU or driver"
        );
    }
    if status < 0 {
        return Err(mfx_error(status, operation));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(codec: u8, ten: bool, yuv444: bool, chroma_packing: u8) -> Negotiated {
        Negotiated {
            width: 1920,
            height: 1080,
            fps: 60,
            codec,
            hdr: ten,
            yuv444,
            chroma_packing,
            ..Negotiated::default()
        }
    }

    #[test]
    fn rate_fields_scale_high_bitrates_inside_16_bit_fields() {
        let hevc = stream(1, false, false, 0);
        let low = rate_fields(&hevc, 20_000, "balanced");
        assert_eq!(low.multiplier, 1);
        assert_eq!(low.target_kbps, 20_000);
        assert_eq!(low.max_kbps, 20_000);
        assert!(low.buffer_size_kb >= 80);
        assert!(low.initial_delay_kb <= low.buffer_size_kb);

        let lowest = rate_fields(&hevc, 20_000, "lowest_latency");
        let workstation = rate_fields(&hevc, 20_000, "workstation");
        let reference = rate_fields(&hevc, 20_000, "reference");
        assert_eq!(lowest.buffer_size_kb, 42);
        assert_eq!(workstation.buffer_size_kb, low.buffer_size_kb);
        assert_eq!(low.buffer_size_kb, 84);
        assert_eq!(reference.buffer_size_kb, 210);

        let max = rate_fields(&hevc, 2_000_000, "balanced");
        assert!(max.multiplier > 1);
        let applied_max = u64::from(max.target_kbps) * u64::from(max.multiplier);
        assert!(applied_max <= 2_000_000 && 2_000_000 - applied_max < u64::from(max.multiplier));
        assert!(max.target_kbps > 0);
        assert!(max.max_kbps > 0);
        assert!(max.buffer_size_kb > 0);
        assert!(max.initial_delay_kb <= max.buffer_size_kb);

        // Low frame rates have a larger per-frame VBV and still fit the scaled field.
        let once_a_second = Negotiated {
            fps: 1,
            ..hevc.clone()
        };
        let slow = rate_fields(&once_a_second, 2_000_000, "balanced");
        assert!(u64::from(slow.buffer_size_kb) * u64::from(slow.multiplier) >= 250_000);
        let slow_ref = rate_fields(&once_a_second, 2_000_000, "reference");
        assert!(slow_ref.buffer_size_kb > slow.buffer_size_kb);
    }

    /// With two pictures the encoder filled most of the bitrate with padding, and with less than its
    /// coarsest keyframe needs it stood still. Each new encoder of a stream works its buffer out anew.
    #[test]
    fn h264_gets_the_buffer_its_encoder_needs_and_other_codecs_keep_theirs() {
        for (codec, (width, height), fps, kbps, buffers) in [
            // lowest_latency, balanced, workstation, reference
            (0, (1920, 1080), 60, 20_000, [210; 4]),
            (0, (1920, 1080), 60, 60_000, [625; 4]),
            (0, (1920, 1080), 120, 20_000, [105; 4]),
            (0, (1920, 1080), 60, 3_000, [80; 4]),
            (0, (854, 480), 60, 4_800, [80; 4]),
            (0, (854, 480), 60, 20_000, [210; 4]),
            (0, (2560, 1440), 60, 6_000, [142; 4]),
            (0, (3840, 2160), 60, 8_600, [318; 4]),
            (0, (3840, 2160), 60, 80_000, [836; 4]),
            (1, (1920, 1080), 60, 20_000, [42, 84, 84, 210]),
            (1, (1920, 1080), 60, 3_000, [7, 14, 14, 35]),
            (2, (3840, 2160), 60, 8_600, [18, 36, 36, 90]),
        ] {
            let coded = Negotiated {
                width,
                height,
                fps,
                ..stream(codec, false, false, 0)
            };
            let presets = ["lowest_latency", "balanced", "workstation", "reference"];
            for (preset, buffer) in presets.into_iter().zip(buffers) {
                let rate = rate_fields(&coded, kbps, preset);
                let real = u32::from(rate.buffer_size_kb) * u32::from(rate.multiplier);
                assert_eq!(
                    real, buffer,
                    "{codec} {width}x{height} {fps} {kbps} {preset}"
                );
                assert_eq!(rate.initial_delay_kb, rate.buffer_size_kb / 2);
            }
        }
    }

    #[test]
    fn h264_is_never_asked_for_more_than_its_pictures_may_hold() {
        for (codec, (width, height), fps, asked, target) in [
            // The encoder broke down at 80 and at 150 Mbps.
            (0, (854, 480), 30, 80_000, 67_184),
            (0, (854, 480), 60, 150_000, 134_369),
            (0, (854, 480), 60, 100_000, 100_000),
            (0, (1920, 1080), 60, 500_000, 500_000),
            (1, (854, 480), 30, 150_000, 150_000),
        ] {
            let coded = Negotiated {
                width,
                height,
                fps,
                ..stream(codec, false, false, 0)
            };
            let rate = rate_fields(&coded, asked, "balanced");
            let real = u32::from(rate.target_kbps) * u32::from(rate.multiplier);
            // The fields hold it in up to nine parts.
            let case = format!("{codec} {width}x{height} {fps} {asked}: {real}");
            assert!(real <= target && target - real < 9, "{case}");
        }
    }

    #[test]
    fn coded_config_handles_packed_444_and_refuses_native_444() {
        let packed = stream(1, true, false, 1);
        let coded = coded_config(&packed).unwrap();
        assert_eq!((coded.width, coded.height), packed.coded_size());
        assert!(!coded.hdr);
        assert!(coded.sdr_10bit);
        assert_eq!(coded.chroma_packing, 0);
        assert_eq!(fourcc(&coded).to_le_bytes(), MFX_FOURCC_P010.to_le_bytes());
        assert_eq!(coded.codec, 1);
        assert_eq!(
            codec_profile(&coded).unwrap(),
            MFX_PROFILE_HEVC_MAIN10 as u16
        );

        let native_444 = stream(0, false, true, 0);
        assert!(coded_config(&native_444).is_err());
        let h264_10 = stream(0, true, false, 0);
        assert!(coded_config(&h264_10).is_err());
        let odd = Negotiated {
            width: 641,
            ..stream(1, false, false, 0)
        };
        assert!(coded_config(&odd).is_err());
    }

    #[test]
    fn video_param_is_low_latency_cbr_with_per_frame_keyframes() {
        let coded = coded_config(&stream(1, false, false, 0)).unwrap();
        let p = video_param(&coded, 20_000, "balanced", Memory::Main).unwrap();
        // Read the active union member; `video_param` just wrote it.
        // SAFETY: the union was initialized with `mfx` above.
        let mfx = unsafe { p.__bindgen_anon_1.mfx };
        // SAFETY: `mfx` was initialized with its encoding union member above.
        let enc = unsafe { mfx.__bindgen_anon_1.__bindgen_anon_1 };
        assert_eq!(p.AsyncDepth, 1);
        assert_eq!(p.IOPattern, MFX_IOPATTERN_IN_SYSTEM_MEMORY as u16);
        assert_eq!(mfx.CodecId.to_le_bytes(), MFX_CODEC_HEVC.to_le_bytes());
        assert_eq!(mfx.CodecProfile, MFX_PROFILE_HEVC_MAIN as u16);
        assert_eq!(enc.GopRefDist, 1);
        assert_eq!(enc.RateControlMethod, MFX_RATECONTROL_CBR as u16);
        assert_eq!(enc.IdrInterval, 1);
        // SAFETY: the frame info union was initialized above.
        let info = unsafe { mfx.FrameInfo.__bindgen_anon_1.__bindgen_anon_1 };
        assert_eq!((info.Width, info.Height), (1920, 1088));
        assert_eq!((info.CropW, info.CropH), (1920, 1080));
        assert_eq!(
            mfx.FrameInfo.FourCC.to_le_bytes(),
            MFX_FOURCC_NV12.to_le_bytes()
        );
        assert_eq!(mfx.FrameInfo.FrameRateExtN, 60_000);
        assert_eq!(mfx.FrameInfo.FrameRateExtD, 1000);
    }

    #[test]
    fn only_h264_may_be_raised_and_only_to_the_lowest_rate_there_is() {
        // What a chip answered, for H.264 at 1080p.
        for (codec, fps, asked, answer, taken) in [
            (0, 60, 1_000, 2_148, true),
            (0, 60, 2_000, 2_148, true),
            (0, 120, 2_000, 4_297, true),
            (0, 60, 1_000, 2_149, false),
            (0, 60, 2_148, 2_149, false),
            (0, 60, 5_000, 5_001, false),
            (0, 60, 1_000, 999, false),
            (1, 60, 1_000, 2_148, false),
            (2, 60, 1_000, 2_148, false),
        ] {
            let mut coded = stream(codec, false, false, 0);
            coded.fps = fps;
            let mut param = video_param(&coded, asked, "balanced", Memory::Main).unwrap();
            // SAFETY: video_param wrote the active encoding variant and its bitrates.
            unsafe {
                let mfx = &mut param.__bindgen_anon_1.mfx;
                let enc = &mut mfx.__bindgen_anon_1.__bindgen_anon_1;
                enc.__bindgen_anon_2.TargetKbps = answer;
                enc.__bindgen_anon_3.MaxKbps = answer;
            }
            let result = validate_param(&param, &coded, asked, "balanced", Memory::Main);
            assert_eq!(
                result.ok(),
                taken.then_some(u32::from(answer)),
                "codec {codec}, {fps} fps, {asked}: {answer}"
            );
        }
    }

    #[test]
    fn client_limits_allow_equivalent_driver_rates_and_fewer_references() {
        let mut coded = stream(1, true, false, 0);
        coded.references = 2;
        coded.rate_millihz = 59_940;
        let mut param = video_param(&coded, 90_000, "balanced", Memory::Main).unwrap();
        // SAFETY: video_param wrote the active encoding variant and CBR fields.
        unsafe {
            let mfx = &mut param.__bindgen_anon_1.mfx;
            mfx.FrameInfo.FrameRateExtN = 60_000;
            mfx.FrameInfo.FrameRateExtD = 1_001;
            mfx.BRCParamMultiplier = 3;
            let enc = &mut mfx.__bindgen_anon_1.__bindgen_anon_1;
            assert_eq!(enc.NumRefFrame, 2);
            enc.NumRefFrame = 1;
            enc.__bindgen_anon_2.TargetKbps = 30_000;
            enc.__bindgen_anon_3.MaxKbps = 30_000;
        }
        assert_eq!(
            validate_param(&param, &coded, 90_000, "balanced", Memory::Main).unwrap(),
            90_000
        );
        let mut bad = param;
        bad.__bindgen_anon_1.mfx.FrameInfo.FrameRateExtD = 1_000;
        assert!(validate_param(&bad, &coded, 90_000, "balanced", Memory::Main).is_err());
        bad = param;
        bad.__bindgen_anon_1
            .mfx
            .__bindgen_anon_1
            .__bindgen_anon_1
            .__bindgen_anon_3
            .MaxKbps = 30_001;
        assert!(validate_param(&bad, &coded, 90_000, "balanced", Memory::Main).is_err());
        bad = param;
        bad.AsyncDepth = 2;
        assert!(validate_param(&bad, &coded, 90_000, "balanced", Memory::Main).is_err());
    }

    #[test]
    fn extended_buffers_carry_color_and_low_latency_hints() {
        let coded = coded_config(&stream(2, true, false, 0)).unwrap();
        let mut ext = ExtBuffers::new(&coded);
        let (ptrs, count) = ext.pointers(coded.codec, true, true, true);
        assert_eq!(count, 2);
        assert!(ptrs[..count as usize].iter().all(|p| !p.is_null()));
        assert_eq!(ext.pointers(coded.codec, true, true, false).1, 1);
        assert_eq!(ext.signal.ColourDescriptionPresent, 1);
        assert_eq!(ext.signal.ColourPrimaries, 9);
        assert_eq!(ext.signal.TransferCharacteristics, 16);
        assert_eq!(ext.signal.MatrixCoefficients, 9);
        assert_eq!(frame_info(&coded).Shift, 1);
        let mut avc = ExtBuffers::new(&stream(0, false, false, 0));
        assert_eq!(avc.pointers(0, true, true, true).1, 4);
        assert_eq!(avc.coding2.RepeatPPS, MFX_CODINGOPTION_ON as u16);
        assert_eq!(avc.pointers(0, true, true, false).1, 3);
        assert_eq!(avc.pointers(0, true, false, false).1, 2);
        assert_eq!(avc.pointers(0, false, false, false).1, 1);
    }
}
