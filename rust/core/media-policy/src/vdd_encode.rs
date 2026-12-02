//! Pure eligibility and dynamic-fallback routing policy for in-driver virtual display encoding.
//!
//! When a stream runs on a Rubylight virtual display (`rubylight-vdisplay` with
//! `CAP_IN_DRIVER_ENCODE`) and no host-only compositing or GPU-side processing feature is
//! active, encoding inside `WUDFHost` eliminates the cross-process shared texture ring copy,
//! cross-process GPU fences, and host compute colour-conversion pass.
//!
//! Whenever any host-only feature activates (at launch or dynamically mid-stream, such as
//! opening the Couch Menu overlay), [`eligibility`] returns [`Eligibility::HostFallback`]
//! with a concrete [`FallbackReason`] so the session transitions cleanly to the host-side
//! `idd-push` + host encoder path without dropping the Moonlight client.

use crate::rtsp::Negotiated;

/// Snapshot of stream, display, driver, and feature state needed to decide whether in-driver
/// virtual display encoding may run.
#[derive(Clone, Copy, Debug)]
pub struct Inputs<'a> {
    /// Setting `vdd_in_driver_encode` (default `true`).
    pub enabled: bool,
    /// `capture` config value (`"auto"`, `"idd-push"`, `"wgc"`, `"ddx"`).
    pub capture_setting: &'a str,
    /// `encoder` config value (`""`/`"auto"`, `"amd"`, `"nvenc"`, `"software"`, ...).
    pub encoder_setting: &'a str,
    /// Whether the stream targets a Rubylight-owned virtual display.
    pub is_rubylight_vdd: bool,
    /// Whether the installed `rubylight-vdisplay` driver advertises `CAP_IN_DRIVER_ENCODE`.
    pub driver_supports_encode: bool,
    /// PCI vendor ID of the virtual display's render GPU when known (`0x1002` = AMD,
    /// `0x10de` = NVIDIA). `None` skips vendor pre-gating and lets the driver decide.
    pub adapter_vendor: Option<u32>,
    /// Display pixel dimensions `(width, height)` currently set on the virtual monitor.
    pub display_size: (u32, u32),
    /// Negotiated stream parameters (codec, coded size, HDR, 10-bit, 4:4:4, chroma packing).
    pub stream: &'a Negotiated,
    /// Whether a resolution cap (`max_stream_resolution`) shrinks the coded picture below
    /// the display size.
    pub scaled_output: bool,
    /// Whether this stream is a Moonlight/Nightjar UDP stream (false for WebRTC / PyroWave /
    /// guest / window / co-op capture).
    pub single_owner_moonlight: bool,
    /// Whether the Couch Menu overlay is currently visible on the video stream.
    pub couch_menu_overlay: bool,
    /// Whether Frame Warp 2 is active on this stream.
    pub frame_warp_active: bool,
    /// Whether NVIDIA RTX HDR or RTX Video Super Resolution is active.
    pub nvidia_enhancer_active: bool,
    /// Whether Encoder Focus ROI QP-delta maps are active.
    pub encoder_focus_active: bool,
    /// Whether dynamic HDR metadata (HDR10+ / HDR Vivid / Dolby Vision) is active.
    pub dynamic_hdr_active: bool,
    /// Whether this stream requires multi-slice / subframe delivery (`slices > 1` or slice
    /// delivery mode) or host-side bitstream stats not yet exposed by the in-driver path.
    pub subframe_delivery: bool,
}

/// Which hardware encoder backend inside `WUDFHost` should open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverBackend {
    /// Let the driver select from the render GPU vendor (AMF on AMD, NVENC on NVIDIA).
    Auto,
    /// AMD AMF (`amfrt64.dll`).
    Amf,
    /// NVIDIA NVENC (`nvEncodeAPI64.dll`).
    Nvenc,
}

impl DriverBackend {
    /// Wire value for `rubylight_vdisplay_proto::encode::backend`.
    #[must_use]
    pub const fn wire(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::Amf => 1,
            Self::Nvenc => 2,
        }
    }
}

/// Why a stream uses the host-side `idd-push` + host encoder path instead of in-driver encode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackReason {
    DisabledByConfig,
    CaptureSettingExcludesVdd,
    NotRubylightVdd,
    DriverLacksCapability,
    UnsupportedEncoderSetting,
    UnsupportedGpuVendor,
    UnsupportedCodec,
    PackedChroma444,
    Native444RequiresNvenc,
    ScaledOutput,
    NotSingleOwnerMoonlight,
    CouchMenuOverlay,
    FrameWarpActive,
    NvidiaEnhancerActive,
    EncoderFocusActive,
    DynamicHdrActive,
    SubframeDelivery,
}

impl FallbackReason {
    /// Short stable diagnostic label for logs and telemetry.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DisabledByConfig => "disabled-by-config",
            Self::CaptureSettingExcludesVdd => "capture-setting",
            Self::NotRubylightVdd => "not-rubylight-vdd",
            Self::DriverLacksCapability => "driver-lacks-cap",
            Self::UnsupportedEncoderSetting => "encoder-setting",
            Self::UnsupportedGpuVendor => "unsupported-gpu-vendor",
            Self::UnsupportedCodec => "unsupported-codec",
            Self::PackedChroma444 => "packed-444",
            Self::Native444RequiresNvenc => "native-444-non-nvenc",
            Self::ScaledOutput => "scaled-output",
            Self::NotSingleOwnerMoonlight => "shared-or-non-moonlight",
            Self::CouchMenuOverlay => "couch-menu-overlay",
            Self::FrameWarpActive => "frame-warp",
            Self::NvidiaEnhancerActive => "nvidia-enhancer",
            Self::EncoderFocusActive => "encoder-focus",
            Self::DynamicHdrActive => "dynamic-hdr",
            Self::SubframeDelivery => "subframe-delivery",
        }
    }
}

/// Routing decision for a stream frame path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eligibility {
    /// Encode directly inside `rubylight-vdisplay` with zero-copy bypass enabled.
    InDriver {
        backend: DriverBackend,
        allow_bypass: bool,
    },
    /// Use (or transition to) the host-side `idd-push` + host encoder pipeline.
    HostFallback(FallbackReason),
}

impl Eligibility {
    #[must_use]
    pub const fn is_in_driver(self) -> bool {
        matches!(self, Self::InDriver { .. })
    }
}

/// Evaluate whether a stream may use in-driver encoding inside `rubylight-vdisplay`.
#[must_use]
pub fn eligibility(input: &Inputs<'_>) -> Eligibility {
    if !input.enabled {
        return Eligibility::HostFallback(FallbackReason::DisabledByConfig);
    }
    let cap = input.capture_setting.trim();
    if !cap.is_empty()
        && !cap.eq_ignore_ascii_case("auto")
        && !cap.eq_ignore_ascii_case("idd-push")
        && !cap.eq_ignore_ascii_case("idd_push")
    {
        return Eligibility::HostFallback(FallbackReason::CaptureSettingExcludesVdd);
    }
    if !input.is_rubylight_vdd {
        return Eligibility::HostFallback(FallbackReason::NotRubylightVdd);
    }
    if !input.driver_supports_encode {
        return Eligibility::HostFallback(FallbackReason::DriverLacksCapability);
    }
    if !input.single_owner_moonlight {
        return Eligibility::HostFallback(FallbackReason::NotSingleOwnerMoonlight);
    }
    if input.stream.codec > 2 {
        return Eligibility::HostFallback(FallbackReason::UnsupportedCodec);
    }
    let backend = match input.encoder_setting.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => DriverBackend::Auto,
        "amd" | "amf" | "amdvce" => DriverBackend::Amf,
        "nvenc" | "nvidia" => DriverBackend::Nvenc,
        _ => return Eligibility::HostFallback(FallbackReason::UnsupportedEncoderSetting),
    };
    if let Some(vendor) = input.adapter_vendor {
        let amd = crate::encoder_gpu::is_amd(vendor);
        let nvidia = crate::encoder_gpu::is_nvidia(vendor);
        if !amd && !nvidia {
            return Eligibility::HostFallback(FallbackReason::UnsupportedGpuVendor);
        }
        if (backend == DriverBackend::Amf && !amd) || (backend == DriverBackend::Nvenc && !nvidia) {
            return Eligibility::HostFallback(FallbackReason::UnsupportedEncoderSetting);
        }
    }
    let targets_nvidia = backend == DriverBackend::Nvenc
        || input
            .adapter_vendor
            .is_some_and(crate::encoder_gpu::is_nvidia);
    if targets_nvidia && input.stream.hdr {
        // In-driver NVENC only ingests SDR direct-RGB (`BGRA8` / `R10G10B10A2`);
        // scRGB FP16 HDR10 stays on the host CUDA/D3D12 PQ pipeline.
        return Eligibility::HostFallback(FallbackReason::UnsupportedEncoderSetting);
    }
    if input.stream.chroma_packing != 0 {
        return Eligibility::HostFallback(FallbackReason::PackedChroma444);
    }
    if input.stream.yuv444 {
        // VCN/AMF encodes 4:2:0 only; native 8-bit 4:4:4 H.264/HEVC requires in-driver NVENC
        // (and 10-bit / AV1 4:4:4 stay on host).
        if !targets_nvidia || input.stream.ten_bit() || input.stream.codec == 2 {
            return Eligibility::HostFallback(FallbackReason::Native444RequiresNvenc);
        }
    }
    if input.scaled_output
        || input.display_size.0 != input.stream.width
        || input.display_size.1 != input.stream.height
    {
        return Eligibility::HostFallback(FallbackReason::ScaledOutput);
    }
    if input.couch_menu_overlay {
        return Eligibility::HostFallback(FallbackReason::CouchMenuOverlay);
    }
    if input.frame_warp_active {
        return Eligibility::HostFallback(FallbackReason::FrameWarpActive);
    }
    if input.nvidia_enhancer_active {
        return Eligibility::HostFallback(FallbackReason::NvidiaEnhancerActive);
    }
    if input.encoder_focus_active {
        return Eligibility::HostFallback(FallbackReason::EncoderFocusActive);
    }
    if input.dynamic_hdr_active {
        return Eligibility::HostFallback(FallbackReason::DynamicHdrActive);
    }
    if input.subframe_delivery && input.stream.codec == 2 {
        return Eligibility::HostFallback(FallbackReason::SubframeDelivery);
    }
    Eligibility::InDriver {
        backend,
        allow_bypass: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_stream() -> Negotiated {
        Negotiated {
            width: 3840,
            height: 2160,
            fps: 120,
            codec: 1, // HEVC
            bitrate_kbps: 150_000,
            ..Negotiated::default()
        }
    }

    fn base_inputs(stream: &Negotiated) -> Inputs<'_> {
        Inputs {
            enabled: true,
            capture_setting: "auto",
            encoder_setting: "auto",
            is_rubylight_vdd: true,
            driver_supports_encode: true,
            adapter_vendor: Some(crate::encoder_gpu::AMD_VENDOR),
            display_size: (3840, 2160),
            stream,
            scaled_output: false,
            single_owner_moonlight: true,
            couch_menu_overlay: false,
            frame_warp_active: false,
            nvidia_enhancer_active: false,
            encoder_focus_active: false,
            dynamic_hdr_active: false,
            subframe_delivery: false,
        }
    }

    #[test]
    fn eligible_high_hz_vdd_stream_uses_in_driver_bypass() {
        let s = base_stream();
        assert_eq!(
            eligibility(&base_inputs(&s)),
            Eligibility::InDriver {
                backend: DriverBackend::Auto,
                allow_bypass: true,
            }
        );
        let mut amf = base_inputs(&s);
        amf.encoder_setting = "amd";
        assert_eq!(
            eligibility(&amf),
            Eligibility::InDriver {
                backend: DriverBackend::Amf,
                allow_bypass: true,
            }
        );
    }

    #[test]
    fn host_only_features_trigger_explicit_fallback() {
        type Mutator = fn(&mut Inputs<'_>);
        let s = base_stream();
        let cases: &[(Mutator, FallbackReason)] = &[
            (|i| i.enabled = false, FallbackReason::DisabledByConfig),
            (
                |i| i.capture_setting = "wgc",
                FallbackReason::CaptureSettingExcludesVdd,
            ),
            (
                |i| i.is_rubylight_vdd = false,
                FallbackReason::NotRubylightVdd,
            ),
            (
                |i| i.driver_supports_encode = false,
                FallbackReason::DriverLacksCapability,
            ),
            (
                |i| i.encoder_setting = "software",
                FallbackReason::UnsupportedEncoderSetting,
            ),
            (
                |i| i.display_size = (2560, 1440),
                FallbackReason::ScaledOutput,
            ),
            (
                |i| i.couch_menu_overlay = true,
                FallbackReason::CouchMenuOverlay,
            ),
            (
                |i| i.frame_warp_active = true,
                FallbackReason::FrameWarpActive,
            ),
            (
                |i| i.nvidia_enhancer_active = true,
                FallbackReason::NvidiaEnhancerActive,
            ),
            (
                |i| i.encoder_focus_active = true,
                FallbackReason::EncoderFocusActive,
            ),
            (
                |i| i.dynamic_hdr_active = true,
                FallbackReason::DynamicHdrActive,
            ),
        ];
        for &(mutate, expected) in cases {
            let mut input = base_inputs(&s);
            mutate(&mut input);
            assert_eq!(
                eligibility(&input),
                Eligibility::HostFallback(expected),
                "{expected:?}"
            );
        }
        // Multi-slice delivery is supported in-driver for H.264/HEVC, falling back only for AV1.
        let mut sliced_hevc = base_inputs(&s);
        sliced_hevc.subframe_delivery = true;
        assert!(eligibility(&sliced_hevc).is_in_driver());
        let av1 = Negotiated { codec: 2, ..s };
        let mut sliced_av1 = base_inputs(&av1);
        sliced_av1.subframe_delivery = true;
        assert_eq!(
            eligibility(&sliced_av1),
            Eligibility::HostFallback(FallbackReason::SubframeDelivery)
        );
    }

    #[test]
    fn packed_and_unsupported_444_fall_back_to_host() {
        let mut packed = base_stream();
        packed.chroma_packing = 1;
        assert_eq!(
            eligibility(&base_inputs(&packed)),
            Eligibility::HostFallback(FallbackReason::PackedChroma444)
        );

        let mut ten_bit_444 = base_stream();
        ten_bit_444.yuv444 = true;
        ten_bit_444.hdr = true;
        assert_eq!(
            eligibility(&base_inputs(&ten_bit_444)),
            Eligibility::HostFallback(FallbackReason::Native444RequiresNvenc)
        );

        let mut eight_bit_444 = base_stream();
        eight_bit_444.yuv444 = true;
        eight_bit_444.hdr = false;
        // On AMD (or unknown vendor with encoder=auto), 8-bit 4:4:4 must fall back to host.
        assert_eq!(
            eligibility(&base_inputs(&eight_bit_444)),
            Eligibility::HostFallback(FallbackReason::Native444RequiresNvenc)
        );
        let mut unknown_vendor_444 = base_inputs(&eight_bit_444);
        unknown_vendor_444.adapter_vendor = None;
        assert_eq!(
            eligibility(&unknown_vendor_444),
            Eligibility::HostFallback(FallbackReason::Native444RequiresNvenc)
        );
        // On NVIDIA, 8-bit SDR 4:4:4 H.264/HEVC is eligible for in-driver NVENC.
        let mut nvidia_444 = base_inputs(&eight_bit_444);
        nvidia_444.adapter_vendor = Some(crate::encoder_gpu::NVIDIA_VENDOR);
        assert_eq!(
            eligibility(&nvidia_444),
            Eligibility::InDriver {
                backend: DriverBackend::Auto,
                allow_bypass: true,
            }
        );

        // NVIDIA HDR falls back cleanly to host CUDA/D3D12 PQ pipeline.
        let mut hdr_stream = base_stream();
        hdr_stream.hdr = true;
        let mut nvidia_hdr = base_inputs(&hdr_stream);
        nvidia_hdr.adapter_vendor = Some(crate::encoder_gpu::NVIDIA_VENDOR);
        assert_eq!(
            eligibility(&nvidia_hdr),
            Eligibility::HostFallback(FallbackReason::UnsupportedEncoderSetting)
        );

        // Non-AMD / non-NVIDIA GPU vendors fall back cleanly.
        let s = base_stream();
        let mut intel_gpu = base_inputs(&s);
        intel_gpu.adapter_vendor = Some(0x8086);
        assert_eq!(
            eligibility(&intel_gpu),
            Eligibility::HostFallback(FallbackReason::UnsupportedGpuVendor)
        );
    }
}
