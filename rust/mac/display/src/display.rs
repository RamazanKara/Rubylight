//! Displays, their modes and layout, virtual displays and what a stream leases of them.

mod geometry;
mod guard;
pub mod headroom;
mod modes;
mod monitor;
mod resize;
mod retained;
mod snapshot;
mod topology;
mod virtual_display;

pub mod rubylight_vdd;
pub mod self_test;

pub use geometry::{Geometry, Placed, geometry, placed};
pub use guard::{
    DisplayDiagnostics, DisplayStatus, Guard, VirtualWarmState, baseline_nodes,
    stream_display_rotation,
};
pub use modes::find as find_monitor;
pub use modes::{
    DisplayMode, dpi_scale, highest_refresh, largest_scale, mode, offered_scale, output_scale,
    scale_percent, sdr_white_nits, set_mode, timing_matches, timing_matches_exact, virtual_scale,
};
pub use monitor::Monitor;
pub use resize::{ScaleRule, SizeChange};
pub use retained::Retained;
pub use snapshot::Snapshot;
pub(crate) use topology::node_of;
pub use topology::{
    Topology, active_displays, apply_layout, edid_refresh, monitors, restore_positions,
    shown_primary,
};
pub use virtual_display::{
    RenderAdapter, RenderResolver, VirtualDisplay, VirtualOptions, configured_render_adapter_with,
    ensure_virtual_display_available, joinable_mode, left_with_other_hdr, pick_display_mode,
    shutdown_virtual_displays, virtual_display_available, virtual_display_hdr,
    virtual_display_installed, virtual_display_only_refresh, virtual_display_os,
    virtual_display_status, windows_build,
};

pub(crate) use virtual_display::{
    VENDOR as VIRTUAL_VENDOR, on_owner, owned_device_id, post_on_owner,
};

/// Width, height and refresh in millihertz.
pub(crate) type Timing = (u32, u32, u32);

/// Whether macOS draws on this display now.
pub fn is_active(display: u32) -> bool {
    crate::cg::display_active(display)
}

/// A display's pixels and refresh at this moment, by its CoreGraphics id.
pub fn current_timing(display: u32) -> Option<(u32, u32, u32)> {
    crate::cg::current_mode(display, false)
        .map(|mode| (mode.pixel_width, mode.pixel_height, mode.refresh_mhz))
}

/// Whether a connected display is physical.
pub fn is_real(name: &str) -> Option<bool> {
    monitors()
        .ok()?
        .iter()
        .find(|monitor| monitor.matches(name))
        .map(Monitor::is_known_physical)
}

/// Connected displays for HDR capability reporting.
pub fn screens() -> anyhow::Result<Vec<butterpollo_media_policy::hdr_picture::Screen>> {
    use butterpollo_media_policy::hdr_picture::Screen;
    Ok(Topology::query_all()?
        .monitors()
        .into_iter()
        .map(|monitor| Screen {
            real: monitor.is_known_physical(),
            hdr: monitor.hdr_supported,
            primary: monitor.primary,
            name: monitor.friendly_name,
            id: monitor.device_id,
        })
        .collect())
}
