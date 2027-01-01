//! Modes, scales and HDR of one display.
#![allow(non_snake_case)] // The host reads a mode by the names Windows gives its fields.

use super::{Monitor, Timing, Topology, virtual_display::platform::density};
use crate::cg::{self, DisplayInfo};
use anyhow::{Context, Result, bail};
use butterpollo_media_policy::{
    display_policy::{DISPLAY_SCALES, refresh_matches, refresh_matches_exact},
    framegen::Rate,
};

/// A display's mode as its picture is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayMode {
    pub dmPelsWidth: u32,
    pub dmPelsHeight: u32,
    /// Whole hertz.
    pub dmDisplayFrequency: u32,
    pub refresh_mhz: u32,
}

pub(super) fn of(info: &DisplayInfo) -> Option<DisplayMode> {
    if info.pixel_width == 0 || info.pixel_height == 0 {
        return None;
    }
    Some(DisplayMode {
        dmPelsWidth: info.pixel_width,
        dmPelsHeight: info.pixel_height,
        dmDisplayFrequency: (info.refresh_mhz + 500) / 1000,
        refresh_mhz: info.refresh_mhz,
    })
}

pub(super) fn percent(scale: f64) -> u32 {
    (scale * 100.0).round().clamp(1.0, 1000.0) as u32
}

/// Resolves a live display by its output name or stable device id.
pub fn find(output: &str) -> Result<Monitor> {
    let monitors = Topology::query()?.monitors();
    if output.is_empty() {
        return monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
            .cloned()
            .context("no display is available");
    }
    monitors
        .into_iter()
        .find(|monitor| monitor.matches(output))
        .with_context(|| format!("the display {output} is not on"))
}

pub fn mode(name: &str) -> Result<DisplayMode> {
    let monitor = find(name)?;
    of(&monitor.info).with_context(|| format!("the display {name} has no mode"))
}

pub fn set_mode(name: &str, width: u32, height: u32, fps: u32) -> Result<()> {
    let monitor = find(name)?;
    let timing = (
        width,
        height,
        fps.checked_mul(1000).context("refresh overflow")?,
    );
    if monitor.is_rubylight() {
        return super::virtual_display::set_mode(&monitor.device_id, timing);
    }
    let current = of(&monitor.info).context("the display has no mode")?;
    if timing_matches_exact(
        timing,
        (
            current.dmPelsWidth,
            current.dmPelsHeight,
            current.refresh_mhz,
        ),
    ) {
        return Ok(());
    }
    bail!("Physical display mode changes are unavailable on macOS")
}

/// Strict, symmetric timing check.
pub fn timing_matches_exact(expected: Timing, actual: Timing) -> bool {
    (expected.0, expected.1) == (actual.0, actual.1) && refresh_matches_exact(expected.2, actual.2)
}

/// Whether a display shows a mode: same size, the exact refresh for explicit fractional
/// requests and the nominal one for whole ones.
pub fn timing_matches(requested: Timing, actual: Timing) -> bool {
    (requested.0, requested.1) == (actual.0, actual.1) && refresh_matches(requested.2, actual.2)
}

pub fn highest_refresh(output: &str, resolution: Option<(u32, u32)>) -> Result<Rate> {
    let monitor = find(output)?;
    let current = of(&monitor.info).context("the display has no mode")?;
    let all = cg::display_modes(monitor.info.id);
    let target = resolution
        .filter(|&(w, h)| {
            all.iter()
                .any(|m| (m.pixel_width, m.pixel_height) == (w, h))
        })
        .unwrap_or((current.dmPelsWidth, current.dmPelsHeight));
    let best = all
        .iter()
        .filter(|m| (m.pixel_width, m.pixel_height) == target)
        .map(|m| m.refresh_mhz)
        .max()
        .filter(|&rate| rate > 0)
        .unwrap_or(current.refresh_mhz);
    Ok(Rate(best))
}

/// The display's backing scale in percent.
pub fn dpi_scale(monitor: &Monitor) -> Result<u32> {
    Ok(percent(find(&monitor.display_name)?.info.scale))
}

/// The largest scale a virtual display takes: double density, where the size has room for it.
pub fn largest_scale(output: &str) -> Result<u32> {
    let mode = mode(output)?;
    Ok(offered_scale(400, (mode.dmPelsWidth, mode.dmPelsHeight)))
}

/// The scale a virtual display of this size shows for a wished one: macOS has one or two pixels
/// for each point, and nothing between.
pub fn offered_scale(percent: u32, (width, height): (u32, u32)) -> u32 {
    100 * density((width, height, 0), percent >= 150)
}

pub fn output_scale(output: &str) -> Result<u32> {
    Ok(percent(find(output)?.info.scale))
}

/// A new display already comes on at the scale in force. One kept from before may have another.
pub fn virtual_scale(output: &str, configured: i64, width: u32, height: u32) -> Result<()> {
    if configured == 0 {
        return Ok(());
    }
    let scale = offered_scale(scale_percent(configured, width, height)?, (width, height));
    let monitor = find(output)?;
    if percent(monitor.info.scale) == scale {
        return Ok(());
    }
    super::virtual_display::set_dense(&monitor.device_id, scale == 200)
}

/// The percent `dd_virtual_display_scale` asks of a display of this size: the value itself, or
/// for a negative one the scale nearest to what Windows recommends for it.
pub fn scale_percent(configured: i64, width: u32, height: u32) -> Result<u32> {
    if configured >= 0 {
        return Ok(u32::try_from(configured)?);
    }
    let ideal = f64::from(width.min(height)) * 100.0 / 864.0;
    let distance = |scale: u32| (f64::from(scale) - ideal).abs();
    Ok(DISPLAY_SCALES
        .into_iter()
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .unwrap_or(100))
}

/// SDR white on an HDR display. HDR switching isn't available on macOS yet.
pub fn sdr_white_nits(_output: &str) -> Option<f32> {
    None
}

#[cfg(test)]
mod tests {
    use super::offered_scale;

    #[test]
    fn a_virtual_display_has_one_or_two_pixels_for_a_point() {
        for (asked, size, shown) in [
            (100, (2752, 2064), 100),
            (125, (2752, 2064), 100),
            (150, (2752, 2064), 200),
            (200, (2752, 2064), 200),
            (400, (2560, 1664), 200),
            // A phone held upright.
            (200, (1170, 2532), 200),
            (200, (1080, 2400), 200),
            (200, (1920, 1080), 200),
            (200, (1600, 1050), 200),
            // macOS refuses it at these, and half of the last has no whole points.
            (200, (1280, 720), 100),
            (200, (720, 1280), 100),
            (200, (1600, 900), 100),
            (200, (1560, 1080), 100),
            (200, (1920, 1040), 100),
            (200, (2751, 2064), 100),
            // macOS has no single density for a display this wide.
            (100, (3840, 2160), 200),
        ] {
            assert_eq!(offered_scale(asked, size), shown, "{asked}% at {size:?}");
        }
    }
}
