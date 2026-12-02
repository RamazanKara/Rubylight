//! Pure NVENC parameter helpers: codec/preset GUIDs, VUI/color mapping,
//! HDR10 mastering/light metadata conversion, and API fallback diagnostics.

use anyhow::{Result, bail};
use butterpollo_media_policy::{
    nvenc::{ApiVersion, Tuning},
    rtsp::Negotiated,
};
use butterpollo_win_abi::nvenc::*;

/// What a stream loses when the driver rejected a newer API and an older one
/// opened instead, for its session warning: the retry must not drop HDR10
/// metadata or split encoding silently.
pub(super) fn api_fallback_warning(
    failures: &[String],
    api: ApiVersion,
    stream: &Negotiated,
    tuning: &Tuning,
) -> String {
    let mut lost = Vec::new();
    if stream.hdr && api < ApiVersion(13, 0) {
        lost.push("HDR10 mastering metadata is sent on the control channel only");
    }
    if stream.codec != 0
        && tuning.split != butterpollo_media_policy::nvenc::SPLIT_DISABLED
        && !api.modern_depth()
    {
        lost.push("split-frame encoding is unavailable");
    }
    let lost = if lost.is_empty() {
        "The stream continues, but without the newer API's encoder features.".to_owned()
    } else {
        format!("The stream continues, but {}.", lost.join(", and "))
    };
    format!(
        "The NVIDIA driver rejected a newer NVENC API ({}) and Rubylight opened {}.{}. {lost} Update the NVIDIA driver if HDR looks wrong or encoding is slower than expected.",
        failures.join("; "),
        api.0,
        api.1
    )
}

pub(super) fn validate(functions: &NV_ENCODE_API_FUNCTION_LIST) -> Result<()> {
    macro_rules! require { ($($entry:ident),+ $(,)?) => { $(
        if functions.$entry.is_none() { bail!(concat!("NVENC driver lacks ", stringify!($entry))); }
    )+ }; }
    require!(
        nvEncOpenEncodeSessionEx,
        nvEncGetEncodeCaps,
        nvEncInitializeEncoder,
        nvEncRegisterResource,
        nvEncUnregisterResource,
        nvEncMapInputResource,
        nvEncUnmapInputResource,
        nvEncCreateBitstreamBuffer,
        nvEncDestroyBitstreamBuffer,
        nvEncEncodePicture,
        nvEncLockBitstream,
        nvEncUnlockBitstream,
        nvEncDestroyEncoder
    );
    Ok(())
}

pub(super) fn codec_guid(codec: u8) -> Result<GUID> {
    match codec {
        0 => Ok(NV_ENC_CODEC_H264_GUID),
        1 => Ok(NV_ENC_CODEC_HEVC_GUID),
        2 => Ok(NV_ENC_CODEC_AV1_GUID),
        _ => bail!("unsupported NVENC codec"),
    }
}

pub(super) fn preset_guid(preset: usize) -> GUID {
    [
        NV_ENC_PRESET_P1_GUID,
        NV_ENC_PRESET_P2_GUID,
        NV_ENC_PRESET_P3_GUID,
        NV_ENC_PRESET_P4_GUID,
        NV_ENC_PRESET_P5_GUID,
        NV_ENC_PRESET_P6_GUID,
        NV_ENC_PRESET_P7_GUID,
    ][preset.clamp(1, 7) - 1]
}

pub(super) fn buffer_format(config: &Negotiated) -> NV_ENC_BUFFER_FORMAT {
    match (config.yuv444, config.ten_bit()) {
        (false, false) => _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_NV12,
        (false, true) => _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_YUV420_10BIT,
        (true, false) => _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_AYUV,
        (true, true) => _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_YUV444_10BIT,
    }
}

/// Direct packed-RGB NVENC input format when the hardware encoder accepts desktop RGB
/// directly without a colour-conversion shader pass (`nvEncodeAPI.h:395,411`):
/// - 8-bit SDR (`DXGI_FORMAT_B8G8R8A8_UNORM`) -> `NV_ENC_BUFFER_FORMAT_ARGB` (`0x01000000`)
/// - 10-bit 4:4:4 (`DXGI_FORMAT_R10G10B10A2_UNORM`) -> `NV_ENC_BUFFER_FORMAT_ABGR10` (`0x20000000`)
#[cfg(test)]
pub(super) fn direct_rgb_buffer_format(config: &Negotiated) -> Option<NV_ENC_BUFFER_FORMAT> {
    match (config.yuv444, config.ten_bit(), config.hdr) {
        (_, false, false) => Some(_NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ARGB),
        (true, true, false) => Some(_NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ABGR10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_rgb_formats_match_nvenc_sdk_13_header() {
        let sdr = Negotiated {
            codec: 1,
            hdr: false,
            sdr_10bit: false,
            yuv444: false,
            ..Negotiated::default()
        };
        assert_eq!(
            direct_rgb_buffer_format(&sdr),
            Some(_NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ARGB)
        );
        assert_eq!(_NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ARGB, 0x0100_0000);

        let sdr_10_444 = Negotiated {
            yuv444: true,
            sdr_10bit: true,
            ..sdr
        };
        assert_eq!(
            direct_rgb_buffer_format(&sdr_10_444),
            Some(_NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ABGR10)
        );
        assert_eq!(
            _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ABGR10,
            0x2000_0000
        );

        let hdr = Negotiated { hdr: true, ..sdr };
        assert_eq!(direct_rgb_buffer_format(&hdr), None);
    }

    #[test]
    fn in_driver_nvenc_abi_matches_sdk_13_header() {
        use rubylight_vdisplay_proto::encode::nvenc_abi as abi;
        use std::mem::{align_of, offset_of, size_of};

        let same_guid = |a: abi::Guid, b: GUID| {
            assert_eq!(a.data1, b.Data1);
            assert_eq!(a.data2, b.Data2);
            assert_eq!(a.data3, b.Data3);
            assert_eq!(a.data4, b.Data4);
        };
        same_guid(abi::CODEC_H264_GUID, NV_ENC_CODEC_H264_GUID);
        same_guid(abi::CODEC_HEVC_GUID, NV_ENC_CODEC_HEVC_GUID);
        same_guid(abi::CODEC_AV1_GUID, NV_ENC_CODEC_AV1_GUID);
        same_guid(abi::H264_PROFILE_HIGH_GUID, NV_ENC_H264_PROFILE_HIGH_GUID);
        same_guid(
            abi::H264_PROFILE_HIGH_444_GUID,
            NV_ENC_H264_PROFILE_HIGH_444_GUID,
        );
        same_guid(abi::HEVC_PROFILE_MAIN_GUID, NV_ENC_HEVC_PROFILE_MAIN_GUID);
        same_guid(
            abi::HEVC_PROFILE_MAIN10_GUID,
            NV_ENC_HEVC_PROFILE_MAIN10_GUID,
        );
        same_guid(abi::HEVC_PROFILE_FREXT_GUID, NV_ENC_HEVC_PROFILE_FREXT_GUID);
        same_guid(abi::AV1_PROFILE_MAIN_GUID, NV_ENC_AV1_PROFILE_MAIN_GUID);
        same_guid(abi::PRESET_P1_GUID, NV_ENC_PRESET_P1_GUID);
        same_guid(abi::PRESET_P2_GUID, NV_ENC_PRESET_P2_GUID);
        same_guid(abi::PRESET_P3_GUID, NV_ENC_PRESET_P3_GUID);
        same_guid(abi::PRESET_P4_GUID, NV_ENC_PRESET_P4_GUID);

        assert_eq!(
            abi::NV_ENC_BUFFER_FORMAT_ARGB,
            _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ARGB
        );
        assert_eq!(
            abi::NV_ENC_BUFFER_FORMAT_ABGR10,
            _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_ABGR10
        );
        assert_eq!(
            abi::NV_ENC_CAPS_WIDTH_MAX,
            _NV_ENC_CAPS_NV_ENC_CAPS_WIDTH_MAX
        );
        assert_eq!(
            abi::NV_ENC_CAPS_HEIGHT_MAX,
            _NV_ENC_CAPS_NV_ENC_CAPS_HEIGHT_MAX
        );
        assert_eq!(
            abi::NV_ENC_CAPS_SUPPORT_10BIT_ENCODE,
            _NV_ENC_CAPS_NV_ENC_CAPS_SUPPORT_10BIT_ENCODE
        );
        assert_eq!(
            abi::NV_ENC_CAPS_SUPPORT_YUV444_ENCODE,
            _NV_ENC_CAPS_NV_ENC_CAPS_SUPPORT_YUV444_ENCODE
        );
        assert_eq!(
            abi::NV_ENC_CAPS_ASYNC_ENCODE_SUPPORT,
            _NV_ENC_CAPS_NV_ENC_CAPS_ASYNC_ENCODE_SUPPORT
        );

        // Exact struct sizes & alignments against bindgen'd nvEncodeAPI.h.
        macro_rules! check_layout {
            ($a:ty, $b:ty) => {
                assert_eq!(size_of::<$a>(), size_of::<$b>(), stringify!($a));
                assert_eq!(align_of::<$a>(), align_of::<$b>(), stringify!($a));
            };
        }
        check_layout!(abi::NvEncodeApiFunctionList, NV_ENCODE_API_FUNCTION_LIST);
        check_layout!(
            abi::NvEncOpenSessionExParams,
            NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS
        );
        check_layout!(abi::NvEncCapsParam, NV_ENC_CAPS_PARAM);
        check_layout!(abi::NvEncEventParams, NV_ENC_EVENT_PARAMS);
        check_layout!(abi::NvEncRegisterResource, NV_ENC_REGISTER_RESOURCE);
        check_layout!(abi::NvEncMapInputResource, NV_ENC_MAP_INPUT_RESOURCE);
        check_layout!(
            abi::NvEncCreateBitstreamBuffer,
            NV_ENC_CREATE_BITSTREAM_BUFFER
        );
        check_layout!(abi::NvEncPresetConfig, NV_ENC_PRESET_CONFIG);
        check_layout!(abi::NvEncConfig, NV_ENC_CONFIG);
        check_layout!(abi::NvEncInitializeParams, NV_ENC_INITIALIZE_PARAMS);
        check_layout!(abi::NvEncPicParams, NV_ENC_PIC_PARAMS);
        check_layout!(abi::NvEncLockBitstream, NV_ENC_LOCK_BITSTREAM);
        check_layout!(abi::NvEncReconfigureParams, NV_ENC_RECONFIGURE_PARAMS);

        // Exact byte offsets inside the byte-backed union/bitfield structs.
        use abi::offsets as o;
        assert_eq!(o::PRESET_CFG, offset_of!(NV_ENC_PRESET_CONFIG, presetCfg));
        assert_eq!(o::CFG_PROFILE_GUID, offset_of!(NV_ENC_CONFIG, profileGUID));
        assert_eq!(o::CFG_GOP_LENGTH, offset_of!(NV_ENC_CONFIG, gopLength));
        assert_eq!(
            o::CFG_FRAME_INTERVAL_P,
            offset_of!(NV_ENC_CONFIG, frameIntervalP)
        );
        assert_eq!(o::CFG_RC_PARAMS, offset_of!(NV_ENC_CONFIG, rcParams));
        assert_eq!(
            o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG, encodeCodecConfig)
        );
        assert_eq!(
            o::RC_AVG_BITRATE - o::CFG_RC_PARAMS,
            offset_of!(NV_ENC_RC_PARAMS, averageBitRate)
        );
        assert_eq!(
            o::RC_VBV_SIZE - o::CFG_RC_PARAMS,
            offset_of!(NV_ENC_RC_PARAMS, vbvBufferSize)
        );
        assert_eq!(
            o::RC_BITFIELD1 - o::CFG_RC_PARAMS,
            offset_of!(NV_ENC_RC_PARAMS, _bitfield_1)
        );
        assert_eq!(
            o::H264_SLICE_MODE - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_H264, sliceMode)
        );
        assert_eq!(
            o::H264_VUI - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_H264, h264VUIParameters)
        );
        assert_eq!(
            o::H264_CHROMA_FORMAT_IDC - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_H264, chromaFormatIDC)
        );
        assert_eq!(
            o::HEVC_SLICE_MODE - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_HEVC, sliceMode)
        );
        assert_eq!(
            o::HEVC_VUI - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_HEVC, hevcVUIParameters)
        );
        assert_eq!(
            o::HEVC_OUTPUT_BIT_DEPTH - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_HEVC, outputBitDepth)
        );
        assert_eq!(
            o::VUI_VIDEO_SIGNAL_TYPE_PRESENT,
            offset_of!(
                NV_ENC_CONFIG_H264_VUI_PARAMETERS,
                videoSignalTypePresentFlag
            )
        );
        assert_eq!(
            o::VUI_VIDEO_FORMAT,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, videoFormat)
        );
        assert_eq!(
            o::VUI_VIDEO_FULL_RANGE,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, videoFullRangeFlag)
        );
        assert_eq!(
            o::VUI_COLOUR_DESCRIPTION_PRESENT,
            offset_of!(
                NV_ENC_CONFIG_H264_VUI_PARAMETERS,
                colourDescriptionPresentFlag
            )
        );
        assert_eq!(
            o::VUI_COLOUR_PRIMARIES,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, colourPrimaries)
        );
        assert_eq!(
            o::VUI_TRANSFER_CHARACTERISTICS,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, transferCharacteristics)
        );
        assert_eq!(
            o::VUI_COLOUR_MATRIX,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, colourMatrix)
        );
        assert_eq!(
            o::VUI_CHROMA_SAMPLE_LOCATION_FLAG,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, chromaSampleLocationFlag)
        );
        assert_eq!(
            o::VUI_BITSTREAM_RESTRICTION_FLAG,
            offset_of!(NV_ENC_CONFIG_H264_VUI_PARAMETERS, bitstreamRestrictionFlag)
        );
        assert_eq!(
            o::AV1_COLOR_RANGE - o::CFG_CODEC_CONFIG,
            offset_of!(NV_ENC_CONFIG_AV1, colorRange)
        );
        assert_eq!(
            o::INIT_ENCODE_CONFIG,
            offset_of!(NV_ENC_INITIALIZE_PARAMS, encodeConfig)
        );
        assert_eq!(
            o::INIT_TUNING_INFO,
            offset_of!(NV_ENC_INITIALIZE_PARAMS, tuningInfo)
        );
        assert_eq!(
            o::INIT_BUFFER_FORMAT,
            offset_of!(NV_ENC_INITIALIZE_PARAMS, bufferFormat)
        );
        assert_eq!(
            o::PIC_OUTPUT_BITSTREAM,
            offset_of!(NV_ENC_PIC_PARAMS, outputBitstream)
        );
        assert_eq!(o::PIC_BUFFER_FMT, offset_of!(NV_ENC_PIC_PARAMS, bufferFmt));
        assert_eq!(
            o::LOCK_SIZE_BYTES,
            offset_of!(NV_ENC_LOCK_BITSTREAM, bitstreamSizeInBytes)
        );
        assert_eq!(
            o::LOCK_BUFFER_PTR,
            offset_of!(NV_ENC_LOCK_BITSTREAM, bitstreamBufferPtr)
        );
        assert_eq!(
            o::LOCK_PIC_TYPE,
            offset_of!(NV_ENC_LOCK_BITSTREAM, pictureType)
        );
        assert_eq!(
            o::RECFG_INIT_PARAMS,
            offset_of!(NV_ENC_RECONFIGURE_PARAMS, reInitEncodeParams)
        );
        assert_eq!(
            o::RECFG_BITFIELD1,
            offset_of!(NV_ENC_RECONFIGURE_PARAMS, _bitfield_1)
        );

        // API structure version macros match host `butterpollo_media_policy::nvenc::ApiVersion`.
        for (a, h) in [
            (abi::ApiVersion(13, 0), ApiVersion(13, 0)),
            (abi::ApiVersion(12, 2), ApiVersion(12, 2)),
            (abi::ApiVersion(12, 1), ApiVersion(12, 1)),
            (abi::ApiVersion(12, 0), ApiVersion(12, 0)),
            (abi::ApiVersion(11, 0), ApiVersion(11, 0)),
        ] {
            assert_eq!(a.packed(), h.packed());
            assert_eq!(a.initialize(), h.initialize());
            assert_eq!(a.config(), h.config());
            assert_eq!(a.preset(), h.preset());
            assert_eq!(a.reconfigure(), h.reconfigure());
            assert_eq!(a.register_resource(), h.register());
            assert_eq!(a.picture(), h.picture());
        }
    }
}

pub(super) fn vui(config: &Negotiated) -> NV_ENC_CONFIG_H264_VUI_PARAMETERS {
    let (primaries, transfer, matrix) = colors(config);
    NV_ENC_CONFIG_H264_VUI_PARAMETERS {
        videoSignalTypePresentFlag: 1,
        videoFormat: 5,
        videoFullRangeFlag: u32::from(config.full_range()),
        colourDescriptionPresentFlag: 1,
        colourPrimaries: primaries,
        transferCharacteristics: transfer,
        colourMatrix: matrix,
        chromaSampleLocationFlag: u32::from(!config.yuv444),
        bitstreamRestrictionFlag: 1,
        ..Default::default()
    }
}

pub(super) fn colors(config: &Negotiated) -> (u32, u32, u32) {
    let (primaries, matrix, transfer) = match config.color_matrix() {
        0 => (6, 6, 6),
        2 => (9, 9, 14),
        _ => (1, 1, 1),
    };
    // PQ, or ARIB STD-B67 for HLG and Dolby Vision 8.4.
    let transfer = match (config.hdr, config.hlg()) {
        (true, true) => 18,
        (true, false) => 16,
        _ => transfer,
    };
    (primaries, transfer, matrix)
}

pub(super) fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.Data1 == b.Data1 && a.Data2 == b.Data2 && a.Data3 == b.Data3 && a.Data4 == b.Data4
}

/// The codec's name for a refusal.
pub(super) fn codec_name(codec: u8) -> &'static str {
    match codec {
        0 => "H.264",
        1 => "HEVC",
        _ => "AV1",
    }
}

/// What [`super::Session::open`] tried: each rejected API, or, when the driver
/// is older than all of them, its API and the reviewed ones for the codec.
pub(super) fn api_failures(codec: u8, maximum: ApiVersion, failures: &[String]) -> String {
    if !failures.is_empty() {
        return failures.join("; ");
    }
    let reviewed = ApiVersion::candidates(codec, ApiVersion::COMPILED)
        .map(|api| format!("{}.{}", api.0, api.1))
        .collect::<Vec<_>>();
    format!(
        "this driver offers API {}.{}, and {} needs one of {}. Update the NVIDIA driver",
        maximum.0,
        maximum.1,
        codec_name(codec),
        if reviewed.is_empty() {
            "none".into()
        } else {
            reviewed.join(", ")
        }
    )
}

/// The NVENC capability behind AMF's throughput property names, for the
/// codec it names.
pub(super) fn throughput_codec(name: &str) -> Option<u8> {
    match name {
        "MaxThroughput" => Some(0),
        "HevcMaxThroughput" => Some(1),
        "Av1CapMaxThroughput" => Some(2),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EncodedMetadata {
    pub(super) primaries: [[u16; 2]; 3],
    pub(super) white: [u16; 2],
    pub(super) maximum: u32,
    pub(super) minimum: u32,
    pub(super) max_cll: u16,
    pub(super) max_fall: u16,
}

#[derive(Default)]
pub(super) struct Metadata {
    pub(super) mastering: Box<MASTERING_DISPLAY_INFO>,
    pub(super) light: Box<CONTENT_LIGHT_LEVEL>,
}

impl Metadata {
    pub(super) fn new(codec: u8) -> Self {
        let mut metadata = Self::default();
        metadata.update(butterpollo_media_policy::hdr::Metadata::default(), codec);
        metadata
    }

    pub(super) fn update(&mut self, metadata: butterpollo_media_policy::hdr::Metadata, codec: u8) {
        // NVENC takes each codec's syntax units, not a common HDR10 unit.
        // AV1 uses 0.16 chromaticities, 24.8 maximum and 18.14 minimum nits;
        // HEVC uses 1/50000 chromaticities and 1/10000 nit luminance.
        let point = |[x, y]: [u16; 2]| {
            let scale = |value| {
                if codec == 2 {
                    ((u32::from(value) * 65536 + 25000) / 50000).min(u32::from(u16::MAX)) as u16
                } else {
                    value
                }
            };
            CHROMA_POINTS {
                x: scale(x),
                y: scale(y),
            }
        };
        self.mastering.r = point(metadata.primaries[0]);
        self.mastering.g = point(metadata.primaries[1]);
        self.mastering.b = point(metadata.primaries[2]);
        self.mastering.whitePoint = point(metadata.white);
        self.mastering.maxLuma =
            u32::from(metadata.maximum_nits) * if codec == 2 { 256 } else { 10000 };
        self.mastering.minLuma = if codec == 2 {
            (u32::from(metadata.minimum) * 16384 + 5000) / 10000
        } else {
            u32::from(metadata.minimum)
        };
        self.light.maxContentLightLevel = metadata.max_cll;
        self.light.maxPicAverageLightLevel = metadata.max_fall;
    }

    pub(super) fn encoded(&self) -> EncodedMetadata {
        let point = |p: CHROMA_POINTS| [p.x, p.y];
        EncodedMetadata {
            primaries: [
                point(self.mastering.r),
                point(self.mastering.g),
                point(self.mastering.b),
            ],
            white: point(self.mastering.whitePoint),
            maximum: self.mastering.maxLuma,
            minimum: self.mastering.minLuma,
            max_cll: self.light.maxContentLightLevel,
            max_fall: self.light.maxPicAverageLightLevel,
        }
    }
}
