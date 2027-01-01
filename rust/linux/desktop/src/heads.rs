//! The connected displays, on or off, and changes to them. A change of several displays is one
//! transaction, so the desktop is never seen half arranged.
use crate::Output;
use anyhow::{Result, bail};
use std::time::Duration;

/// Pixels before rotation and a refresh in millihertz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    /// The connector, such as `DP-1`.
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    pub preferred: Option<Mode>,
    pub mode: Option<Mode>,
    /// Logical coordinates.
    pub position: (i32, i32),
    pub scale: f64,
    /// `wl_output.transform`.
    pub transform: u32,
    pub primary: bool,
    /// Whether HDR is on; `None` when the desktop does not offer it for the display.
    pub hdr: Option<bool>,
    /// Whether SDR is shown in the display's own colours (GNOME 50's `sdr-native`).
    pub native_sdr: bool,
}
impl Head {
    /// The size the display takes on the desktop.
    pub fn logical(&self) -> (u32, u32) {
        let Some(mode) = self.mode else {
            return (0, 0);
        };
        let scale = if self.scale > 0. { self.scale } else { 1. };
        let size = |pixels: u32| (f64::from(pixels) / scale).round() as u32;
        if self.transform & 1 == 1 {
            (size(mode.height), size(mode.width))
        } else {
            (size(mode.width), size(mode.height))
        }
    }
}
/// What to change of one display; `None` leaves a setting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub name: String,
    pub enabled: Option<bool>,
    pub mode: Option<Mode>,
    pub position: Option<(i32, i32)>,
    pub scale: Option<f64>,
    pub transform: Option<u32>,
    pub primary: Option<bool>,
    pub hdr: Option<bool>,
    /// Without HDR, back to SDR in the display's own colours, where it still offers them.
    pub native_sdr: bool,
}
impl Change {
    pub fn of(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Default::default()
        }
    }
    /// Whether `head` already is as asked.
    pub fn met_by(&self, head: &Head) -> bool {
        let same = |wanted: Mode| {
            head.mode.is_some_and(|mode| {
                (mode.width, mode.height) == (wanted.width, wanted.height)
                    && mode.refresh_mhz.abs_diff(wanted.refresh_mhz) <= 5
            })
        };
        if self.enabled.is_some_and(|on| on != head.enabled) {
            return false;
        }
        !head.enabled
            || self.mode.is_none_or(same)
                && self
                    .position
                    .is_none_or(|position| position == head.position)
                && self
                    .scale
                    .is_none_or(|scale| (scale - head.scale).abs() < 0.005)
                && self.transform.is_none_or(|turn| turn == head.transform)
                && self.primary.is_none_or(|primary| primary == head.primary)
                && self.hdr.is_none_or(|hdr| head.hdr == Some(hdr))
                && (!self.native_sdr || self.hdr == Some(true) || head.native_sdr)
    }
}

/// How long a compositor may take over a transaction; a display's own mode set is part of it.
pub(crate) const APPLY: Duration = Duration::from_secs(5);

enum Backend {
    Kde,
    Mutter,
    Wlr,
    Watch,
}
fn backend() -> Backend {
    let names = crate::desktop_names();
    if names.iter().any(|name| name == "kde") && crate::kde::available() {
        Backend::Kde
    } else if names.iter().any(|name| name == "gnome") {
        Backend::Mutter
    } else if crate::is_wayland() && crate::wlr::available() {
        Backend::Wlr
    } else {
        Backend::Watch
    }
}
/// Sample display management on one read-only worker. A stalled D-Bus
/// call or registry must not keep a launch (or its undo stack) alive.
static SAMPLE: crate::discovery::Discovery<Vec<Head>> = crate::discovery::Discovery::new();

pub fn sample_until(deadline: std::time::Instant, stopped: impl Fn() -> bool) -> Result<Vec<Head>> {
    let sample = SAMPLE.get_until(
        deadline,
        |_| false,
        || managed_heads().map(std::sync::Arc::new),
        stopped,
    )?;
    Ok((*sample).clone())
}

fn capture_heads() -> Result<Vec<Head>> {
    Ok(crate::outputs()?.iter().map(from_output).collect())
}

/// Every connected display.
pub fn heads() -> Result<Vec<Head>> {
    // Don't immediately repeat a stalled launch query on the RTSP worker.
    if SAMPLE.unavailable() {
        return capture_heads();
    }
    managed_heads()
}

fn managed_heads() -> Result<Vec<Head>> {
    match backend() {
        Backend::Kde => crate::kde::heads(),
        Backend::Mutter => crate::mutter::heads(),
        Backend::Wlr => crate::wlr::heads(),
        Backend::Watch => capture_heads(),
    }
}
/// Makes every change at once. Changes already in force cost nothing.
pub fn apply(changes: &[Change]) -> Result<()> {
    apply_checked(changes, |_| Ok(()))
}

/// The backend calls this on the state it will submit, including on retries.
pub(crate) type Plan<'a> = dyn Fn(&[Head]) -> Result<Vec<Change>> + 'a;

/// Check the identity on the snapshot used for each submission. The check must
/// not query the desktop again: wlroots holds the output lock during planning.
pub fn apply_checked(changes: &[Change], check: impl Fn(&[Head]) -> Result<()>) -> Result<()> {
    let backend = backend();
    let plan = |current: &[Head]| {
        check(current)?;
        pending(changes, current, matches!(backend, Backend::Kde))
    };
    let started = std::time::Instant::now();
    match backend {
        Backend::Kde => crate::kde::apply(&plan)?,
        Backend::Mutter => crate::mutter::apply(&plan)?,
        Backend::Wlr => crate::wlr::apply(&plan)?,
        Backend::Watch => {
            if !plan(&capture_heads()?)?.is_empty() {
                bail!("this desktop does not let other programs arrange its displays");
            }
            return Ok(());
        }
    }
    tracing::info!(
        ?changes,
        took_ms = started.elapsed().as_secs_f64() * 1000.,
        "display layout applied"
    );
    Ok(())
}

fn pending(changes: &[Change], current: &[Head], kde: bool) -> Result<Vec<Change>> {
    let mut wanted = changes.to_vec();
    if kde {
        no_negative_positions(&mut wanted, current);
    }
    let open: Vec<Change> = wanted
        .iter()
        .filter(|change| {
            current
                .iter()
                .find(|head| head.name == change.name)
                .is_none_or(|head| !change.met_by(head))
        })
        .cloned()
        .collect();
    if let Some(missing) = open
        .iter()
        .find(|change| !current.iter().any(|head| head.name == change.name))
    {
        bail!("the display {} is not connected", missing.name);
    }
    Ok(open)
}
/// KWin refuses a display left of or above the origin, where a layout made around the primary
/// display has them. Moves the whole layout so that it starts there; one that has no negative
/// position stays.
fn no_negative_positions(changes: &mut Vec<Change>, current: &[Head]) {
    let on: Vec<(&Head, (i32, i32))> = current
        .iter()
        .filter_map(|head| {
            let change = changes.iter().find(|change| change.name == head.name);
            change
                .and_then(|change| change.enabled)
                .unwrap_or(head.enabled)
                .then(|| {
                    let position = change.and_then(|change| change.position);
                    (head, position.unwrap_or(head.position))
                })
        })
        .collect();
    let left = on.iter().map(|(_, at)| at.0).min().unwrap_or(0).min(0);
    let top = on.iter().map(|(_, at)| at.1).min().unwrap_or(0).min(0);
    if (left, top) == (0, 0) {
        return;
    }
    for (head, (x, y)) in on {
        let position = Some((x - left, y - top));
        match changes.iter_mut().find(|change| change.name == head.name) {
            Some(change) => change.position = position,
            None => changes.push(Change {
                position,
                ..Change::of(&head.name)
            }),
        }
    }
}
/// Gives a virtual display of the desktop's own a mode it does not list yet.
pub fn add_mode(name: &str, mode: Mode) -> Result<()> {
    match backend() {
        Backend::Kde => crate::kde::add_mode(name, mode),
        _ => bail!("this desktop takes no modes of other programs"),
    }
}
/// The mode of `head` nearest to what is asked: that size, and the refresh nearest to it.
pub fn nearest(modes: &[Mode], wanted: Mode) -> Option<Mode> {
    modes
        .iter()
        .filter(|mode| (mode.width, mode.height) == (wanted.width, wanted.height))
        .min_by_key(|mode| mode.refresh_mhz.abs_diff(wanted.refresh_mhz))
        .copied()
}
pub(crate) fn from_output(output: &Output) -> Head {
    let mode = Mode {
        width: output.mode.0,
        height: output.mode.1,
        refresh_mhz: output.refresh_mhz,
    };
    Head {
        name: output.name.clone(),
        description: output.description.clone(),
        make: output.make.clone(),
        model: output.model.clone(),
        serial: String::new(),
        enabled: true,
        modes: vec![mode],
        preferred: None,
        mode: Some(mode),
        position: (output.rect.left, output.rect.top),
        scale: output.factor(),
        transform: output.transform,
        primary: output.primary,
        hdr: None,
        native_sdr: false,
    }
}
/// A desktop without a primary display: the one at the origin, else the leftmost.
pub(crate) fn name_primary(heads: &mut [Head]) {
    if heads.iter().any(|head| head.primary) {
        return;
    }
    if let Some(primary) = heads
        .iter_mut()
        .filter(|head| head.enabled)
        .min_by_key(|head| (head.position != (0, 0), head.position))
    {
        primary.primary = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_around_the_primary_display_is_moved_to_the_origin() {
        let head = |name: &str, position| Head {
            name: name.into(),
            enabled: true,
            position,
            ..Default::default()
        };
        let to = |name: &str, x, y| Change {
            position: Some((x, y)),
            ..Change::of(name)
        };
        // A portrait display on the left, the primary one on the right, a virtual one after it.
        let current = [
            head("DP-1", (0, 0)),
            head("DP-2", (1440, 292)),
            head("V", (4931, 0)),
        ];
        let mut changes = vec![to("DP-2", 0, 0), to("DP-1", -1440, -292)];
        no_negative_positions(&mut changes, &current);
        assert_eq!(
            changes,
            [to("DP-2", 1440, 292), to("DP-1", 0, 0), to("V", 6371, 292)]
        );
        // One that is off does not count, and a good layout stays.
        let mut changes = vec![
            to("DP-2", 0, 0),
            Change {
                enabled: Some(false),
                ..to("DP-1", -1440, -292)
            },
        ];
        let before = changes.clone();
        no_negative_positions(&mut changes, &current);
        assert_eq!(changes, before);
    }
}
