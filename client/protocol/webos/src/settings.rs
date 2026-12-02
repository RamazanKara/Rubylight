//! What a stream asks for, from Nightjar's shared settings: the same catalog the desktop app
//! edits (`nightjar_desktop_config`), with each PC's and game's own settings applied first.

use nightjar_desktop_config::config::{AudioChannels, CodecPreference, HostDisplay, Settings};
use nightjar_desktop_config::stream_types::{Display, stream_mode};
use nightjar_policy::viewport_scale::{FormFactor, Viewport, scale};

/// Fallback TV panel when SDL-webOS does not report the panel resolution or refresh rate.
pub const TV_DISPLAY: Display = Display {
    width: 3840,
    height: 2160,
    refresh_hz: 60.0,
    refresh_reported: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// The best the PC offers of HEVC and H.264.
    Auto,
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Debug)]
pub struct StreamOptions {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub codec: Codec,
    pub hdr: bool,
    pub surround: bool,
    pub play_audio_on_host: bool,
    pub sops: bool,
    pub virtual_display: bool,
    pub virtual_display_scale: u32,
    pub virtual_display_dpi: u32,
    pub host_display: HostDisplay,
}

impl StreamOptions {
    /// `settings` already holds the PC's and the game's own values. Surround plays as 5.1 PCM
    /// where the TV's output takes six channels, else stereo.
    pub fn from_settings(settings: &Settings, display: Display, multichannel: bool) -> Self {
        let (width, height, fps, _) = stream_mode(settings, display);
        let bitrate_kbps = if settings.bitrate_kbps == 0 {
            nightjar_policy::bitrate::default_kbps(width, height, fps)
        } else {
            settings.bitrate_kbps
        };
        let codec = match settings.codec {
            CodecPreference::H264 => Codec::H264,
            CodecPreference::Hevc => Codec::Hevc,
            CodecPreference::Av1 => Codec::Av1,
            // PyroWave needs a GPU decoder the TV lacks.
            CodecPreference::Auto | CodecPreference::PyroWave | CodecPreference::PyroWave444 => Codec::Auto,
        };
        Self {
            width,
            height,
            fps,
            bitrate_kbps,
            codec,
            hdr: settings.hdr,
            surround: multichannel && settings.audio != AudioChannels::Stereo,
            play_audio_on_host: settings.play_audio_on_host,
            sops: settings.sops,
            virtual_display: settings.virtual_display,
            virtual_display_scale: settings.virtual_display_scale,
            virtual_display_dpi: settings.virtual_display_dpi,
            host_display: settings.host_display,
        }
    }

    pub fn codec_name(&self) -> &'static str {
        match self.codec {
            Codec::Auto => "Automatic",
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }
}

/// The interface size a TV's 1920×1080 plane gets on a first start: Nightjar's TV rule
/// (`nightjar_policy::viewport_scale`, as on Android TV), rounded to an Interface size step.
pub fn tv_zoom_percent() -> u32 {
    let viewport = Viewport {
        width_dp: 1920.0,
        height_dp: 1080.0,
        dpi: 0.0,
        form: FormFactor::Tv,
        user_scale_pct: 100,
        tv_compact: false,
    };
    let percent = (scale(&viewport).ui * 100.0).round() as u32;
    nightjar_policy::settings_catalog_gen::UI_ZOOM_STEPS
        .iter()
        .copied()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(150)
}
