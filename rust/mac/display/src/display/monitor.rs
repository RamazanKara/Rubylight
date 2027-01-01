//! Connected display descriptor shared across topology queries, HDR state, and arrangement.

use crate::cg::DisplayInfo;
use serde::Serialize;

#[derive(Clone, Serialize)]
pub struct Monitor {
    pub device_id: String,
    pub monitor_device_path: String,
    /// Stable per-session display identifier, such as `display-1`.
    pub display_name: String,
    pub friendly_name: String,
    pub hdr_supported: bool,
    pub hdr_enabled: bool,
    #[serde(skip)]
    pub hdr_requested: bool,
    pub primary: bool,
    #[serde(skip)]
    pub(crate) info: DisplayInfo,
}

impl Monitor {
    pub(crate) fn of(info: DisplayInfo) -> Self {
        let monitor_device_path = format!("cg:{}", info.id);
        Self {
            device_id: info.device_id.clone(),
            monitor_device_path,
            display_name: info.display_name.clone(),
            friendly_name: info.friendly_name.clone(),
            hdr_supported: false,
            hdr_enabled: info.rubylight && super::virtual_display::has_hdr(info.id),
            hdr_requested: false,
            primary: info.primary,
            info,
        }
    }

    pub fn matches(&self, hint: &str) -> bool {
        if hint.is_empty() {
            return false;
        }
        [
            &self.device_id,
            &self.monitor_device_path,
            &self.display_name,
        ]
        .iter()
        .any(|value| value.eq_ignore_ascii_case(hint))
    }

    /// The CoreGraphics display identifier for capture and input on this connection.
    pub fn core_graphics_id(&self) -> u32 {
        self.info.id
    }

    pub fn is_rubylight(&self) -> bool {
        self.info.rubylight
    }

    pub fn is_known_physical(&self) -> bool {
        !self.is_rubylight()
    }

    pub fn pixel_size(&self) -> (u32, u32) {
        (self.info.pixel_width, self.info.pixel_height)
    }

    /// Logical desktop dimensions of this display.
    pub fn logical_size(&self) -> (u32, u32) {
        (self.info.logical_width, self.info.logical_height)
    }

    /// Top-left desktop origin in logical coordinates.
    pub fn position(&self) -> (i32, i32) {
        (self.info.x, self.info.y)
    }

    /// Current refresh rate in millihertz, or 0 when unreported.
    pub fn refresh_mhz(&self) -> u32 {
        self.info.refresh_mhz
    }

    /// Current backing scale factor in percent (for example 200 on Retina).
    pub fn scale_percent(&self) -> u32 {
        super::modes::percent(self.info.scale)
    }
}
