//! When the NVIDIA image enhancements apply, and with which values.
//!
//! RTX HDR (NVIDIA TrueHDR) turns an SDR game into HDR for a device that asks
//! for HDR. RTX Video enhancement runs NVIDIA's video super resolution at the
//! capture's own size, cleaning up and sharpening SDR and HDR pictures before
//! encoding. Both need Rubylight's NVIDIA component, an NVIDIA GPU and a
//! driver whose runtime reports the feature; this module only decides.
//!
//! The per-app enhancement design (an app setting, the stream's own choice
//! from the device, RTX HDR first when both are on, HDR pictures kept HDR by
//! enhancing an SDR proxy and adding back only the bounded change) follows
//! Foundation Sunshine's NVIDIA image enhancements (GPL-3.0).
use butterpollo_config::config::Config;
use std::collections::BTreeMap;

pub use rubylight_protocol::nvidia_enhance::{
    ALL, RTX_HDR, RTX_HDR_PARAMETER, RTX_VIDEO, RTX_VIDEO_PARAMETER, SERVERINFO_FIELD,
    launch_choice, parse_offer,
};

/// The RTX HDR settings a device or app may set, under their host names.
pub const RTX_HDR_KEYS: &[&str] = &[
    "rtx_hdr",
    "rtx_hdr_sdr_brightness",
    "rtx_hdr_contrast",
    "rtx_hdr_saturation",
    "rtx_hdr_middle_gray",
];
/// The RTX Video enhancement settings a device or app may set.
pub const RTX_VIDEO_KEYS: &[&str] = &["rtx_video", "rtx_video_intensity", "rtx_video_scale"];
/// App settings (the app's own JSON names) and the host setting each sets.
pub const APP_KEYS: &[(&str, &str)] = &[
    ("rtx-hdr", "rtx_hdr"),
    ("rtx-hdr-sdr-brightness", "rtx_hdr_sdr_brightness"),
    ("rtx-hdr-contrast", "rtx_hdr_contrast"),
    ("rtx-hdr-saturation", "rtx_hdr_saturation"),
    ("rtx-hdr-middle-gray", "rtx_hdr_middle_gray"),
    ("rtx-video", "rtx_video"),
    ("rtx-video-intensity", "rtx_video_intensity"),
    ("rtx-video-scale", "rtx_video_scale"),
];
/// Every enhancement setting.
pub fn is_key(key: &str) -> bool {
    RTX_HDR_KEYS.contains(&key) || RTX_VIDEO_KEYS.contains(&key)
}

/// The configuration value marking `key` as chosen by a device, an app or the
/// stream's launch rather than inherited from the host.
pub fn marker(key: &str) -> String {
    format!("__runtime_override_{key}")
}

/// Internal marker prefix recording that an enhancement setting came from a
/// client launch parameter (`rlRtxHdr` / `rlRtxVideo`).
pub const LAUNCH_APPLIED_PREFIX: &str = "__runtime_launch_";

/// The configuration value marking `key` as supplied by the stream's launch
/// parameter (`rlRtxHdr` / `rlRtxVideo`).
pub fn launch_marker(key: &str) -> String {
    format!("{LAUNCH_APPLIED_PREFIX}{key}")
}

/// Where `key`'s effective value came from: `"client_param"` when applied from a
/// launch parameter (`rlRtxHdr` / `rlRtxVideo`), `"device_or_app"` when set by a
/// device or app override, or `"host"` when inherited from host settings.
pub fn setting_source(config: &Config, key: &str) -> &'static str {
    if config.boolean(&launch_marker(key), false) {
        "client_param"
    } else if config.boolean(&marker(key), false) {
        "device_or_app"
    } else {
        "host"
    }
}

/// Where RTX HDR's effective setting came from (`"client_param"`,
/// `"device_or_app"`, or `"host"`).
pub fn rtx_hdr_source(config: &Config) -> &'static str {
    setting_source(config, "rtx_hdr")
}

/// Where `enhancement`'s activation came from, for transition logs; `None` for
/// [`Enhancement::None`].
pub fn enhancement_source(config: &Config, enhancement: Enhancement) -> Option<&'static str> {
    match enhancement {
        Enhancement::RtxHdr => Some(rtx_hdr_source(config)),
        Enhancement::RtxVideo => Some(setting_source(config, "rtx_video")),
        Enhancement::None => None,
    }
}

/// RTX HDR is enabled when the effective stream configuration turns `rtx_hdr`
/// on (from host settings, device/app overrides, or the launch parameter).
pub fn rtx_hdr_enabled(config: &Config) -> bool {
    config.boolean("rtx_hdr", false)
}

/// The runtime value carrying what this host's GPU and driver offer
/// (`RTX_HDR`, `RTX_VIDEO` bits), set by the host in each stream's
/// configuration; absent in a build without the NVIDIA enhancements.
pub const OFFERED_KEY: &str = "__nvidia_enhancements";

/// What the host offers, from its stream configuration.
pub fn offered(config: &Config) -> u8 {
    u8::try_from(config.integer(OFFERED_KEY, 0).clamp(0, i64::from(ALL))).unwrap_or(0) & ALL
}

/// RTX HDR is chosen and this host offers it: the display stays SDR for an
/// HDR stream and the picture is converted before encoding.
pub fn rtx_hdr_runs(config: &Config) -> bool {
    offered(config) & RTX_HDR != 0 && rtx_hdr_enabled(config)
}

/// RTX Video enhancement: the host's `rtx_video` is every app's default, as
/// Foundation's saved stream default is (off until turned on).
pub fn rtx_video_enabled(config: &Config) -> bool {
    config.boolean("rtx_video", false) && rtx_video_quality(config).is_some()
}

/// RTX Video enhancement is enabled (non-zero intensity) and this host offers it.
pub fn rtx_video_runs(config: &Config) -> bool {
    offered(config) & RTX_VIDEO != 0 && rtx_video_enabled(config)
}

/// Whether either NVIDIA image enhancement (RTX HDR or RTX Video) can run for
/// this stream configuration.
pub fn any_runs(config: &Config) -> bool {
    rtx_hdr_runs(config) || rtx_video_runs(config)
}

/// The quality level (NVIDIA's VSR level 1 Low to 4 Ultra) for the strength
/// `rtx_video_intensity`, 0 to 100 like Foundation's 0 to 1 intensity
/// (default 100, its 1.0): each quarter one level up. 0 leaves pictures
/// unchanged, so it runs nothing.
pub fn rtx_video_quality(config: &Config) -> Option<u32> {
    quality_for(config.integer("rtx_video_intensity", 100))
}

/// See [`rtx_video_quality`].
pub fn quality_for(intensity: i64) -> Option<u32> {
    match intensity.clamp(0, 100) {
        0 => None,
        value => Some(((value + 24) / 25) as u32),
    }
}

/// Minimum RTX Video processing scale percentage (4-tap bilinear downsample footprint).
pub const RTX_VIDEO_SCALE_MIN: u32 = 50;
/// Maximum RTX Video processing scale percentage (native capture resolution).
pub const RTX_VIDEO_SCALE_MAX: u32 = 100;
/// Step size in percentage points for [`rtx_video_scale`].
pub const RTX_VIDEO_SCALE_STEP: u32 = 5;
/// Default RTX Video processing scale percentage.
pub const RTX_VIDEO_SCALE_DEFAULT: u32 = 100;

/// Normalizes an RTX Video processing scale percentage into `50..=100` snapped
/// to 5% steps (matching Foundation Sunshine's bilinear proxy downsample footprint).
pub fn normalize_rtx_video_scale(percent: i64) -> u32 {
    let clamped = percent.clamp(
        i64::from(RTX_VIDEO_SCALE_MIN),
        i64::from(RTX_VIDEO_SCALE_MAX),
    ) as u32;
    let offset = clamped - RTX_VIDEO_SCALE_MIN;
    RTX_VIDEO_SCALE_MIN
        + ((offset + RTX_VIDEO_SCALE_STEP / 2) / RTX_VIDEO_SCALE_STEP) * RTX_VIDEO_SCALE_STEP
}

/// The processing scale percentage (50 to 100 in 5% steps, default 100) at
/// which RTX Video runs its proxy model pass before matched-sample residual
/// resolution back onto the native capture.
pub fn rtx_video_scale(config: &Config) -> u32 {
    normalize_rtx_video_scale(config.integer("rtx_video_scale", i64::from(RTX_VIDEO_SCALE_DEFAULT)))
}

/// Scaled model dimension for `size` at `scale_percent` (`50..=100`), matching
/// Foundation Sunshine's `nr_scaled_dimension`: rounded to the nearest pixel
/// and at least 1. At 100%, returns `size` unchanged.
pub fn scaled_dimension(size: u32, scale_percent: u32) -> u32 {
    let pct = normalize_rtx_video_scale(i64::from(scale_percent));
    if pct >= RTX_VIDEO_SCALE_MAX {
        return size;
    }
    let scaled = ((u64::from(size) * u64::from(pct) + 50) / 100) as u32;
    scaled.max(1)
}

/// Whether transitioning between `from` and `to` changes the pixel format or
/// HDR signal kind (true when entering or leaving RTX HDR, which converts
/// `Bgra8 <-> RgbaF16` and alters stream HDR metadata; false when toggling RTX
/// Video on/off at constant pixel format).
pub fn enhancement_transition_changes_format(from: Enhancement, to: Enhancement) -> bool {
    from != to && (from == Enhancement::RtxHdr || to == Enhancement::RtxHdr)
}

/// Whether a live pre-encode enhancement transition requires tearing down and
/// rebuilding the video encoder rather than swapping textures via a GPU fence.
///
/// Toggling RTX Video on/off (or changing its strength/scale) keeps pixel
/// format, dimensions, and shareability identical, so NVENC swaps pool textures
/// via `RtxPoolTransition::SwapViaFence` with zero encoder teardown.
pub fn enhancement_requires_encoder_rebuild(
    from: Enhancement,
    to: Enhancement,
    prev_source: Source,
    next_source: Source,
    same_device: bool,
    accepts_gpu_device: bool,
    hdr_changed: bool,
) -> bool {
    !same_device
        || !accepts_gpu_device
        || hdr_changed
        || prev_source != next_source
        || enhancement_transition_changes_format(from, to)
}

/// NGX's TrueHDR values: contrast and saturation (0 to 200, 100 neutral),
/// middle gray (10 to 100 nits) and the device's peak (400 to 2000 nits, the
/// range of `TrueHDR.MaxLuminance` in RTX Video SDK 1.1.0, as Foundation
/// Sunshine and Vibepollo pass it).
pub fn rtx_parameters(config: &Config) -> [u32; 4] {
    [
        (config.integer("rtx_hdr_contrast", 0) + 100).clamp(0, 200) as u32,
        (config.integer("rtx_hdr_saturation", 0) + 100).clamp(0, 200) as u32,
        config.integer("rtx_hdr_middle_gray", 50).clamp(10, 100) as u32,
        peak_nits(config),
    ]
}

/// The peak brightness of the device's screen, 400 to 2000 nits.
pub fn peak_nits(config: &Config) -> u32 {
    config.integer("hdr_peak_brightness", 1000).clamp(400, 2000) as u32
}

/// The encoder's SDR white (nits) and linear scale for an RTX HDR picture.
/// TrueHDR outputs FP16 (`pixel == 1`), where `color.hlsl` multiplies by
/// `hdrScale` (`luminance[1]`), while overlays/cursors use `sdrWhiteScale`
/// (`luminance[0] / 80.0`).
pub fn rtx_luminance(config: &Config) -> (f32, f32) {
    let white = 100. + config.integer("rtx_hdr_sdr_brightness", 0).clamp(0, 100) as f32;
    (white, white / 100.)
}

/// Driver profile tuning supplies RTX HDR's values for the game in front,
/// where the app or device did not choose them, as NVIDIA's own overlay
/// does; when no tracked game is in front, the configured host/app values stay
/// intact. It never turns RTX HDR on.
pub fn resolve(
    config: &Config,
    foreground_matches: bool,
    profile: &BTreeMap<String, i64>,
) -> Config {
    let mut result = config.clone();
    if foreground_matches {
        for (key, value) in profile {
            if key != "rtx_hdr" && !config.boolean(&marker(key), false) {
                result.values.insert(key.clone(), value.to_string());
            }
        }
    }
    result
}

/// Sets `key` from a device, app or launch, marking it as chosen; `None`
/// (an emptied field) restores the inherited value.
pub fn choose(config: &mut Config, inherited: &Config, key: &str, value: Option<String>) {
    config.values.remove(&launch_marker(key));
    match value {
        Some(value) => {
            config.values.insert(key.into(), value);
            config.values.insert(marker(key), "true".into());
        }
        None => {
            match inherited.values.get(key) {
                Some(value) => config.values.insert(key.into(), value.clone()),
                None => config.values.remove(key),
            };
            match inherited.values.get(&marker(key)) {
                Some(value) => config.values.insert(marker(key), value.clone()),
                None => config.values.remove(&marker(key)),
            };
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchChoices {
    pub hdr: crate::extensions::LaunchSwitch,
    pub video: crate::extensions::LaunchSwitch,
}

/// The stream's own choices from its launch (`rlRtxHdr`, `rlRtxVideo`).
/// Only what the host offers counts. An explicit per-device or per-app `Off`
/// override (`marker(key) == true` and `key == false`) blocks a client launch
/// parameter from forcing the enhancement back on, while `0` always disables it
/// for the stream and a host-global `false` still allows `1`.
pub fn apply_launch(config: &mut Config, choices: LaunchChoices, offered: u8) {
    for (bit, choice, key) in [
        (RTX_HDR, choices.hdr, "rtx_hdr"),
        (RTX_VIDEO, choices.video, "rtx_video"),
    ] {
        if offered & bit == 0 {
            continue;
        }
        if let Some(on) = choice.value() {
            if on && config.boolean(&marker(key), false) && !config.boolean(key, false) {
                continue;
            }
            config.values.insert(key.into(), on.to_string());
            config.values.insert(marker(key), "true".into());
            config.values.insert(launch_marker(key), "true".into());
        }
    }
}

/// What the capture delivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// 8-bit SDR.
    Sdr,
    /// Linear FP16 scRGB, an HDR desktop.
    ScRgb,
    /// 10-bit PQ, which no enhancement reads.
    Pq10,
}

/// The one enhancement a stream runs before encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Enhancement {
    #[default]
    None,
    RtxHdr,
    RtxVideo,
}

/// Which enhancement runs: RTX HDR when it is on, the device streams HDR and
/// the picture is SDR, as in Foundation where it takes the one pre-encode
/// slot first; otherwise RTX Video enhancement for an SDR or FP16 HDR
/// picture. `offered` is what the GPU and driver reported.
pub fn select(config: &Config, offered: u8, stream_hdr: bool, source: Source) -> Enhancement {
    if offered & RTX_HDR != 0 && rtx_hdr_enabled(config) && stream_hdr && source == Source::Sdr {
        Enhancement::RtxHdr
    } else if offered & RTX_VIDEO != 0
        && rtx_video_enabled(config)
        && matches!(source, Source::Sdr | Source::ScRgb)
    {
        Enhancement::RtxVideo
    } else {
        Enhancement::None
    }
}

/// A capture on a GPU that is not NVIDIA's, where neither enhancement can
/// run whatever the NVIDIA card offers: on a PC with an NVIDIA card beside
/// another GPU, the stream captures and encodes on the display's GPU unless
/// Graphics card names the NVIDIA one (issue #103).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elsewhere<'a> {
    /// The capture GPU's name.
    pub gpu: &'a str,
    /// The capture method (Desktop Duplication, AMD Direct Capture) captures
    /// only on the GPU the display is connected to, whatever Graphics card
    /// names.
    pub display_bound: bool,
}

impl Elsewhere<'_> {
    /// Why `name`, which the NVIDIA card offers, does not run on this capture.
    fn reason(&self, name: &str) -> String {
        let gpu = self.gpu;
        let advice = if self.display_bound {
            "Desktop Duplication and AMD Direct Capture capture only on the GPU the display is connected to: to use it, choose Automatic under Capture method (Settings › Picture › Capture) and the NVIDIA card under Graphics card (Settings › Picture › Encoder)."
        } else {
            "To use it, choose the NVIDIA card under Graphics card (Settings › Picture › Encoder)."
        };
        format!(
            "{name} is on, but this stream captures and encodes on {gpu}, and {name} runs only on an NVIDIA graphics card. {advice}"
        )
    }
}

/// Why an enhancement the stream asked for does not run, for the session's
/// warning; `None` when everything asked for runs or nothing was asked.
/// `offered` is what the NVIDIA card and driver offer; `elsewhere` is a
/// capture on another GPU, named only for what the card does offer (RTX HDR
/// only for an HDR stream, the one it would run for).
pub fn unavailable(
    config: &Config,
    offered: u8,
    stream_hdr: bool,
    source: Source,
    elsewhere: Option<Elsewhere>,
) -> Option<String> {
    let mut reasons: Vec<String> = Vec::new();
    if rtx_hdr_enabled(config) {
        if offered & RTX_HDR == 0 {
            reasons.push(
                "RTX HDR is on, but this PC's NVIDIA GPU or driver does not offer it.".into(),
            );
        } else if let Some(elsewhere) = elsewhere.filter(|_| stream_hdr) {
            reasons.push(elsewhere.reason("RTX HDR"));
        } else if stream_hdr && source != Source::Sdr {
            // The stream's own display follows RTX HDR, also during the stream (#208). One it may
            // not change stays in HDR: another stream shares it, or Windows display settings are
            // left alone.
            reasons.push("RTX HDR is on, but the streamed display is in HDR, and RTX HDR converts only an SDR picture. Rubylight could not switch this display to SDR, for example because another stream shares it. To use RTX HDR, turn off HDR for that display in Windows. If this game has its own HDR, you can ignore this.".into());
        }
    }
    if rtx_video_enabled(config) {
        if offered & RTX_VIDEO == 0 {
            reasons.push(
                "RTX Video enhancement is on, but this PC's NVIDIA GPU or driver does not offer it."
                    .into(),
            );
        } else if let Some(elsewhere) = elsewhere {
            reasons.push(elsewhere.reason("RTX Video enhancement"));
        } else if source == Source::Pq10 {
            reasons.push("RTX Video enhancement is on, but this capture delivers 10-bit HDR, which it cannot read. Turn on the FP16 HDR capture or stream in SDR.".into());
        }
    }
    (!reasons.is_empty()).then(|| reasons.join(" "))
}

/// How long the NVIDIA component's check may run. It takes a few
/// hundred milliseconds; NGX's first start after a driver update can take
/// seconds.
pub const PROBE_TIMEOUT_SECS: u64 = 30;

/// What the GPU and driver offer (`RTX_HDR`, `RTX_VIDEO` bits) and why each
/// missing enhancement is missing.
pub type Offer = (u8, Vec<(&'static str, String)>);

/// How the NVIDIA component's check process (`--nvidia-probe`) ended.
#[derive(Clone, Copy, Debug)]
pub enum ProbeEnd {
    Code(i32),
    TimedOut,
}

/// The enhancements the check printed (one JSON line), or why it gave no
/// answer. Only a check that ended normally counts: one that crashed after
/// its answer would crash a stream's NGX the same way.
pub fn read_probe(line: Option<&str>, ended: ProbeEnd) -> Offer {
    match ended {
        ProbeEnd::TimedOut => {
            return probe_failed(format!(
                "NVIDIA's check did not finish within {PROBE_TIMEOUT_SECS} s; update the NVIDIA driver"
            ));
        }
        // NTSTATUS exception codes: an access violation, a fail-fast and so on.
        ProbeEnd::Code(code) if code as u32 >= 0xc000_0000 => {
            return probe_failed(format!(
                "NVIDIA's check crashed ({:#010x}); update the NVIDIA driver",
                code as u32
            ));
        }
        ProbeEnd::Code(0) => {}
        ProbeEnd::Code(code) => {
            return probe_failed(format!("NVIDIA's check failed (exit code {code})"));
        }
    }
    let Some(answer) = line.and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
    else {
        return probe_failed("NVIDIA's check gave no answer".into());
    };
    let offered = answer["offered"].as_u64().unwrap_or(0) as u8 & (RTX_HDR | RTX_VIDEO);
    let errors = ["rtx_hdr", "rtx_video"]
        .into_iter()
        .filter_map(|feature| Some((feature, answer["errors"][feature].as_str()?.to_owned())))
        .collect();
    (offered, errors)
}

/// Neither enhancement, both for `reason`.
pub fn probe_failed(reason: String) -> Offer {
    (0, vec![("rtx_hdr", reason.clone()), ("rtx_video", reason)])
}

/// The adapter NVIDIA's check asks, by index among the adapters' PCI vendors
/// in DXGI's order: the first NVIDIA one, never adapter 0 or the display's
/// for its own sake, so an NVIDIA card beside an AMD or Intel GPU is the one
/// asked (issue #103). None without an NVIDIA adapter.
pub fn ngx_adapter(vendors: &[u32]) -> Option<usize> {
    vendors
        .iter()
        .position(|vendor| crate::encoder_gpu::is_nvidia(*vendor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        Config::parse(text).unwrap()
    }

    #[test]
    fn rtx_hdr_runs_only_where_the_host_offers_it() {
        let mut c = config(
            "rtx_hdr = true
",
        );
        c.values.insert(marker("rtx_hdr"), "true".into());
        assert!(rtx_hdr_enabled(&c));
        assert!(!rtx_hdr_runs(&c));
        c.values.insert(OFFERED_KEY.into(), RTX_VIDEO.to_string());
        assert!(!rtx_hdr_runs(&c));
        c.values.insert(OFFERED_KEY.into(), ALL.to_string());
        assert!(rtx_hdr_runs(&c));
        c.values.insert(OFFERED_KEY.into(), "999".into());
        assert_eq!(offered(&c), ALL);
    }

    #[test]
    fn rtx_hdr_honors_host_default_and_app_device_overrides() {
        let mut c = config("rtx_hdr = true\n");
        assert!(rtx_hdr_enabled(&c));
        let inherited = c.clone();
        choose(&mut c, &inherited, "rtx_hdr", Some("false".into()));
        assert!(!rtx_hdr_enabled(&c));
        choose(&mut c, &inherited, "rtx_hdr", None);
        assert!(rtx_hdr_enabled(&c), "the host value is restored");
        assert!(!rtx_hdr_enabled(&config("")));
    }

    #[test]
    fn rtx_video_follows_the_host_default_and_its_intensity() {
        assert!(!rtx_video_enabled(&config("")));
        assert!(rtx_video_enabled(&config("rtx_video = true\n")));
        assert_eq!(rtx_video_quality(&config("")), Some(4));
        assert!(!rtx_video_enabled(&config(
            "rtx_video = true\nrtx_video_intensity = 0\n"
        )));
        for (intensity, level) in [
            (-5, None),
            (0, None),
            (1, Some(1)),
            (25, Some(1)),
            (26, Some(2)),
            (50, Some(2)),
            (51, Some(3)),
            (75, Some(3)),
            (76, Some(4)),
            (100, Some(4)),
            (400, Some(4)),
        ] {
            assert_eq!(quality_for(intensity), level, "{intensity}");
        }
    }

    #[test]
    fn launch_choices_replace_the_app_only_when_offered() {
        use crate::extensions::LaunchSwitch::*;
        let options = LaunchChoices {
            hdr: On,
            video: Off,
        };
        let mut c = config("rtx_video = true\n");
        apply_launch(&mut c, options, 0);
        assert!(!rtx_hdr_enabled(&c));
        assert!(rtx_video_enabled(&c));
        apply_launch(&mut c, options, ALL);
        assert!(rtx_hdr_enabled(&c));
        assert!(!rtx_video_enabled(&c));
        let mut follow = config("rtx_video = true\n");
        apply_launch(&mut follow, Default::default(), ALL);
        assert!(rtx_video_enabled(&follow));
    }

    #[test]
    fn explicit_off_override_blocks_client_launch_enable_and_tracks_source() {
        use crate::extensions::LaunchSwitch::*;
        let enable_both = LaunchChoices { hdr: On, video: On };
        let disable_hdr = LaunchChoices {
            hdr: Off,
            video: Absent,
        };
        // Explicit per-device/per-app Off override (marker == true, key == false) blocks rlRtxHdr=1 / rlRtxVideo=1.
        let mut device_or_app_off = config("rtx_hdr = true\nrtx_video = true\n");
        let inherited = device_or_app_off.clone();
        choose(
            &mut device_or_app_off,
            &inherited,
            "rtx_hdr",
            Some("false".into()),
        );
        choose(
            &mut device_or_app_off,
            &inherited,
            "rtx_video",
            Some("false".into()),
        );
        apply_launch(&mut device_or_app_off, enable_both, ALL);
        assert!(!rtx_hdr_enabled(&device_or_app_off));
        assert!(!rtx_video_enabled(&device_or_app_off));
        assert_eq!(rtx_hdr_source(&device_or_app_off), "device_or_app");
        assert_eq!(
            enhancement_source(&device_or_app_off, Enhancement::RtxVideo),
            Some("device_or_app")
        );

        // Host global rtx_hdr = false (no marker) still allows client rlRtxHdr=1.
        let mut host_off = config("rtx_hdr = false\n");
        assert_eq!(rtx_hdr_source(&host_off), "host");
        apply_launch(&mut host_off, enable_both, ALL);
        assert!(rtx_hdr_enabled(&host_off));
        assert_eq!(rtx_hdr_source(&host_off), "client_param");
        assert_eq!(
            enhancement_source(&host_off, Enhancement::RtxHdr),
            Some("client_param")
        );
        assert_eq!(enhancement_source(&host_off, Enhancement::None), None);

        // Client rlRtxHdr=0 still disables host rtx_hdr = true and explicit app rtx_hdr = true.
        let mut host_on = config("rtx_hdr = true\n");
        assert_eq!(rtx_hdr_source(&host_on), "host");
        apply_launch(&mut host_on, disable_hdr, ALL);
        assert!(!rtx_hdr_enabled(&host_on));
        assert_eq!(rtx_hdr_source(&host_on), "client_param");

        let mut app_on = config("rtx_hdr = false\n");
        let app_inherited = app_on.clone();
        choose(&mut app_on, &app_inherited, "rtx_hdr", Some("true".into()));
        assert_eq!(rtx_hdr_source(&app_on), "device_or_app");
        apply_launch(&mut app_on, disable_hdr, ALL);
        assert!(!rtx_hdr_enabled(&app_on));
        assert_eq!(rtx_hdr_source(&app_on), "client_param");
    }

    #[test]
    fn rtx_hdr_goes_first_and_each_reads_only_what_it_can() {
        let both = {
            let mut c = config("rtx_video = true\n");
            let inherited = c.clone();
            choose(&mut c, &inherited, "rtx_hdr", Some("true".into()));
            c
        };
        use Enhancement as E;
        use Source as S;
        assert_eq!(select(&both, ALL, true, S::Sdr), E::RtxHdr);
        // An SDR stream, or an HDR desktop, is enhanced instead.
        assert_eq!(select(&both, ALL, false, S::Sdr), E::RtxVideo);
        assert_eq!(select(&both, ALL, true, S::ScRgb), E::RtxVideo);
        assert_eq!(select(&both, ALL, true, S::Pq10), E::None);
        assert_eq!(select(&both, RTX_VIDEO, true, S::Sdr), E::RtxVideo);
        assert_eq!(select(&both, RTX_HDR, false, S::Sdr), E::None);
        assert_eq!(select(&both, 0, true, S::Sdr), E::None);
        assert_eq!(select(&config(""), ALL, true, S::Sdr), E::None);
    }

    #[test]
    fn what_is_asked_for_and_cannot_run_is_said() {
        let video = config(
            "rtx_video = true
",
        );
        assert_eq!(unavailable(&video, ALL, true, Source::Sdr, None), None);
        assert!(
            unavailable(&video, RTX_HDR, true, Source::Sdr, None)
                .unwrap()
                .contains("does not offer")
        );
        assert!(
            unavailable(&video, ALL, true, Source::Pq10, None)
                .unwrap()
                .contains("10-bit")
        );
        assert_eq!(unavailable(&config(""), 0, true, Source::Sdr, None), None);
    }

    #[test]
    fn rtx_hdr_on_a_display_that_stays_in_hdr_says_why_it_does_not_run() {
        // Issue #208: nothing said why. A reconnect is no way out: the display was asked already.
        let hdr = config("rtx_hdr = true\n");
        for source in [Source::ScRgb, Source::Pq10] {
            assert_eq!(select(&hdr, ALL, true, source), Enhancement::None);
            let reason = unavailable(&hdr, ALL, true, source, None).unwrap();
            assert!(reason.starts_with("RTX HDR is on"), "{reason}");
            assert!(reason.contains("another stream shares it"), "{reason}");
            assert!(!reason.contains("connect again"), "{reason}");
            assert!(reason.contains("its own HDR"), "{reason}");
            // An SDR stream never runs it, so there is nothing to explain.
            assert_eq!(unavailable(&hdr, ALL, false, source, None), None);
        }
        assert_eq!(unavailable(&hdr, ALL, true, Source::Sdr, None), None);
        assert_eq!(
            unavailable(&config(""), ALL, true, Source::ScRgb, None),
            None
        );
    }

    #[test]
    fn a_capture_on_another_gpu_says_where_it_runs() {
        // Issue #103: the NVIDIA card offers both, and the stream captures on
        // the AMD iGPU that drives the display.
        let igpu = Elsewhere {
            gpu: "AMD Radeon 780M Graphics",
            display_bound: false,
        };
        let mut hdr = config(
            "rtx_hdr = true
",
        );
        hdr.values.insert(marker("rtx_hdr"), "true".into());
        let reason = unavailable(&hdr, ALL, true, Source::Sdr, Some(igpu)).unwrap();
        assert!(reason.starts_with("RTX HDR is on"), "{reason}");
        assert!(reason.contains("AMD Radeon 780M Graphics"), "{reason}");
        assert!(reason.contains("Graphics card"), "{reason}");
        assert!(!reason.contains("Capture method"), "{reason}");
        assert!(!reason.contains("driver"), "{reason}");
        // RTX HDR runs only for an HDR stream, on any GPU.
        assert_eq!(unavailable(&hdr, ALL, false, Source::Sdr, Some(igpu)), None);
        let video = config(
            "rtx_video = true
",
        );
        let reason = unavailable(&video, ALL, true, Source::Pq10, Some(igpu)).unwrap();
        assert!(
            reason.starts_with("RTX Video enhancement is on"),
            "{reason}"
        );
        assert!(!reason.contains("10-bit"), "{reason}");
        // Nothing asked for, nothing said.
        assert_eq!(
            unavailable(&config(""), ALL, true, Source::Sdr, Some(igpu)),
            None
        );
    }

    #[test]
    fn another_gpu_is_named_only_for_what_the_nvidia_card_offers() {
        let igpu = Some(Elsewhere {
            gpu: "AMD Radeon 780M Graphics",
            display_bound: false,
        });
        let video = config(
            "rtx_video = true
",
        );
        // A PC without an NVIDIA card, or a check that failed: the card's own
        // reason, not Graphics card.
        let reason = unavailable(&video, 0, true, Source::Sdr, igpu).unwrap();
        assert!(reason.contains("does not offer"), "{reason}");
        assert!(!reason.contains("Graphics card"), "{reason}");
    }

    #[test]
    fn a_capture_method_bound_to_the_display_says_to_change_it() {
        // Graphics card already names the NVIDIA card; Desktop Duplication or
        // AMD Direct Capture captures on the display's GPU anyway.
        let bound = Some(Elsewhere {
            gpu: "AMD Radeon 780M Graphics",
            display_bound: true,
        });
        let video = config(
            "rtx_video = true
",
        );
        let reason = unavailable(&video, ALL, true, Source::Sdr, bound).unwrap();
        assert!(reason.contains("Capture method"), "{reason}");
        assert!(reason.contains("AMD Radeon 780M Graphics"), "{reason}");
    }

    #[test]
    fn nvidias_check_asks_the_first_nvidia_adapter() {
        const AMD: u32 = 0x1002;
        const NVIDIA: u32 = 0x10de;
        const INTEL: u32 = 0x8086;
        const SOFTWARE: u32 = 0x1414;
        // Issue #103: a Radeon 780M first, an RTX 5060 Ti on OCuLink second.
        assert_eq!(ngx_adapter(&[AMD, NVIDIA]), Some(1));
        assert_eq!(ngx_adapter(&[NVIDIA, AMD]), Some(0));
        assert_eq!(ngx_adapter(&[INTEL, SOFTWARE, NVIDIA]), Some(2));
        assert_eq!(ngx_adapter(&[INTEL, NVIDIA, NVIDIA]), Some(1));
        assert_eq!(ngx_adapter(&[AMD, SOFTWARE]), None);
        assert_eq!(ngx_adapter(&[]), None);
    }

    #[test]
    fn parameters_pass_the_device_peak_up_to_2000_nits() {
        assert_eq!(rtx_parameters(&config("")), [100, 100, 50, 1000]);
        assert_eq!(
            rtx_parameters(&config(
                "rtx_hdr_contrast = 14
rtx_hdr_saturation = -300
rtx_hdr_middle_gray = 60
hdr_peak_brightness = 1500
"
            )),
            [114, 0, 60, 1500]
        );
        assert_eq!(
            rtx_parameters(&config(
                "hdr_peak_brightness = 100
"
            ))[3],
            400
        );
        assert_eq!(
            rtx_parameters(&config(
                "hdr_peak_brightness = 4000
"
            ))[3],
            2000
        );
        assert_eq!(
            rtx_luminance(&config(
                "rtx_hdr_sdr_brightness = 30
hdr_peak_brightness = 2000
"
            )),
            (130., 1.3)
        );
        assert_eq!(rtx_luminance(&config("")), (100., 1.));
    }

    #[test]
    fn driver_tuning_cannot_enable_hdr_or_override_explicit_choices() {
        let mut c = config("rtx_hdr = false\nrtx_hdr_contrast = 14\nhdr_peak_brightness = 1500\n");
        c.values.insert(marker("rtx_hdr_contrast"), "true".into());
        let profile = BTreeMap::from([
            ("rtx_hdr".into(), 1),
            ("rtx_hdr_contrast".into(), 27),
            ("rtx_hdr_saturation".into(), 51),
        ]);
        let resolved = resolve(&c, true, &profile);
        assert_eq!(resolved.integer("rtx_hdr_contrast", 0), 14);
        assert_eq!(resolved.integer("rtx_hdr_saturation", 0), 51);
        assert!(!resolved.boolean("rtx_hdr", false));
        // On desktop / untracked app, global host values stay intact and profile tuning is skipped.
        let desktop = resolve(
            &config("rtx_hdr_contrast = 12\nrtx_hdr_saturation = 9\nrtx_hdr_middle_gray = 65\n"),
            false,
            &profile,
        );
        assert_eq!(desktop.integer("rtx_hdr_contrast", 0), 12);
        assert_eq!(desktop.integer("rtx_hdr_saturation", 0), 9);
        assert_eq!(desktop.integer("rtx_hdr_middle_gray", 50), 65);
    }

    #[test]
    fn every_app_key_names_an_enhancement_setting() {
        for (_, key) in APP_KEYS {
            assert!(is_key(key), "{key}");
            assert!(butterpollo_config::config::override_allowed(key), "{key}");
            assert!(!butterpollo_config::config::removed(key), "{key}");
        }
    }

    /// Issue #103: the former NVIDIA build's host did not start on an RTX card. Its
    /// check of NVIDIA's NGX runs in a process of its own, and only an
    /// answer from a check that ended normally reaches the host.
    #[test]
    fn nvidia_checks_that_crash_or_hang_offer_nothing_and_say_why() {
        let answer = r#"{"offered":3,"errors":{}}"#;
        assert_eq!(read_probe(Some(answer), ProbeEnd::Code(0)), (3, vec![]));
        let partial =
            r#"{"offered":2,"errors":{"rtx_hdr":"the NVIDIA driver is too old","x":"y"}}"#;
        assert_eq!(
            read_probe(Some(partial), ProbeEnd::Code(0)),
            (
                2,
                vec![("rtx_hdr", "the NVIDIA driver is too old".to_owned())]
            )
        );
        // Bits beyond the two enhancements are not offered.
        assert_eq!(
            read_probe(Some(r#"{"offered":255}"#), ProbeEnd::Code(0)).0,
            ALL
        );
        let crash = 0xc000_0005_u32 as i32;
        for (line, ended, reason) in [
            (Some(answer), ProbeEnd::Code(crash), "crashed (0xc0000005)"),
            (None, ProbeEnd::TimedOut, "did not finish within 30 s"),
            (Some(answer), ProbeEnd::Code(1), "failed (exit code 1)"),
            (None, ProbeEnd::Code(0), "gave no answer"),
            (Some("not json"), ProbeEnd::Code(0), "gave no answer"),
        ] {
            let (offered, errors) = read_probe(line, ended);
            assert_eq!(offered, 0, "{ended:?}");
            let features: Vec<_> = errors.iter().map(|(feature, _)| *feature).collect();
            assert_eq!(features, ["rtx_hdr", "rtx_video"], "{ended:?}");
            for (_, error) in errors {
                assert!(error.contains(reason), "{error}");
            }
        }
    }

    #[test]
    fn any_runs_requires_offered_and_actually_enabled_enhancements() {
        // Host-wide rtx_hdr = true runs whenever RTX_HDR is offered.
        let mut cfg = config("rtx_hdr = true\n");
        assert!(!rtx_hdr_runs(&cfg));
        assert!(!any_runs(&cfg));
        cfg.values.insert(OFFERED_KEY.into(), ALL.to_string());
        assert!(rtx_hdr_runs(&cfg));
        assert!(any_runs(&cfg));
        cfg.values.insert(OFFERED_KEY.into(), RTX_VIDEO.to_string());
        assert!(!rtx_hdr_runs(&cfg));
        assert!(!any_runs(&cfg));
        cfg.values.insert(OFFERED_KEY.into(), ALL.to_string());
        cfg.values.insert("rtx_hdr".into(), "false".into());
        assert!(!rtx_hdr_runs(&cfg));
        assert!(!any_runs(&cfg));

        // rtx_video with intensity 0 never runs even when offered.
        let mut vid = config("rtx_video = true\nrtx_video_intensity = 0\n");
        vid.values.insert(OFFERED_KEY.into(), ALL.to_string());
        assert!(!rtx_video_runs(&vid));
        assert!(!any_runs(&vid));

        // Positive intensity runs only when RTX_VIDEO is offered.
        vid.values.insert("rtx_video_intensity".into(), "50".into());
        assert!(rtx_video_runs(&vid));
        assert!(any_runs(&vid));
        vid.values.insert(OFFERED_KEY.into(), "0".into());
        assert!(!rtx_video_runs(&vid));
        assert!(!any_runs(&vid));
    }

    #[test]
    fn rtx_video_scale_normalizes_and_scales_dimensions() {
        assert_eq!(rtx_video_scale(&config("")), 100);
        assert_eq!(normalize_rtx_video_scale(100), 100);
        assert_eq!(normalize_rtx_video_scale(120), 100);
        assert_eq!(normalize_rtx_video_scale(20), 50);
        assert_eq!(normalize_rtx_video_scale(50), 50);
        assert_eq!(normalize_rtx_video_scale(72), 70);
        assert_eq!(normalize_rtx_video_scale(73), 75);
        assert_eq!(normalize_rtx_video_scale(75), 75);
        assert_eq!(rtx_video_scale(&config("rtx_video_scale = 75\n")), 75);
        assert_eq!(rtx_video_scale(&config("rtx_video_scale = 68\n")), 70);

        assert_eq!(scaled_dimension(3840, 100), 3840);
        assert_eq!(scaled_dimension(2160, 100), 2160);
        assert_eq!(scaled_dimension(3840, 75), 2880);
        assert_eq!(scaled_dimension(2160, 75), 1620);
        assert_eq!(scaled_dimension(1920, 50), 960);
        assert_eq!(scaled_dimension(1080, 50), 540);
        assert_eq!(scaled_dimension(1, 50), 1);
    }

    #[test]
    fn rtx_video_live_toggle_swaps_via_fence_without_encoder_rebuild() {
        // Toggling RTX Video on/off at constant SDR or FP16 HDR format needs no rebuild.
        assert!(!enhancement_transition_changes_format(
            Enhancement::None,
            Enhancement::RtxVideo
        ));
        assert!(!enhancement_transition_changes_format(
            Enhancement::RtxVideo,
            Enhancement::None
        ));
        assert!(!enhancement_requires_encoder_rebuild(
            Enhancement::None,
            Enhancement::RtxVideo,
            Source::Sdr,
            Source::Sdr,
            true,
            true,
            false
        ));
        assert!(!enhancement_requires_encoder_rebuild(
            Enhancement::RtxVideo,
            Enhancement::None,
            Source::ScRgb,
            Source::ScRgb,
            true,
            true,
            false
        ));
        // Entering or leaving RTX HDR alters Bgra8 <-> RgbaF16 and HDR metadata -> rebuild.
        assert!(enhancement_transition_changes_format(
            Enhancement::None,
            Enhancement::RtxHdr
        ));
        assert!(enhancement_transition_changes_format(
            Enhancement::RtxHdr,
            Enhancement::RtxVideo
        ));
        assert!(enhancement_requires_encoder_rebuild(
            Enhancement::None,
            Enhancement::RtxHdr,
            Source::Sdr,
            Source::Sdr,
            true,
            true,
            false
        ));
        // Dropping shareability or switching device/HDR forces a deterministic rebuild.
        assert!(enhancement_requires_encoder_rebuild(
            Enhancement::None,
            Enhancement::RtxVideo,
            Source::Sdr,
            Source::Sdr,
            true,
            false,
            false
        ));
        assert!(enhancement_requires_encoder_rebuild(
            Enhancement::RtxVideo,
            Enhancement::RtxVideo,
            Source::Sdr,
            Source::ScRgb,
            true,
            true,
            false
        ));
        assert!(enhancement_requires_encoder_rebuild(
            Enhancement::None,
            Enhancement::RtxVideo,
            Source::Sdr,
            Source::Sdr,
            false,
            true,
            false
        ));
        assert!(enhancement_requires_encoder_rebuild(
            Enhancement::None,
            Enhancement::RtxVideo,
            Source::Sdr,
            Source::Sdr,
            true,
            true,
            true
        ));
    }
}
