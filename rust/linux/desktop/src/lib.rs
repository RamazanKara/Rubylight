//! What capture, display management and input all need to know of the desktop: how to reach its
//! compositor, and which outputs it shows where.
#![cfg(target_os = "linux")]
#![warn(clippy::undocumented_unsafe_blocks)]

mod discovery;
pub mod game_mode;
pub mod gamescope;
mod heads;
mod kde;
mod mutter;
mod sockets;
mod wayland;
pub mod windows;
mod wlr;
pub mod x11;

pub use heads::{Change, Head, Mode, add_mode, apply, apply_checked, heads, nearest, sample_until};
pub use kde::takes_modes as kwin_takes_modes;
pub use sockets::{compositor_ipc, entries as socket_entries, open as open_socket};
pub use wayland::{connect, display};
pub use x11::read as x11_outputs;
pub use {wayland_client, wayland_protocols, wayland_protocols_misc, wayland_protocols_wlr, x11rb};

use anyhow::Result;
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// A rectangle in the desktop's logical coordinates, with Windows' field names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    /// The connector, such as `DP-1`.
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    /// Place and size in the desktop's logical coordinates, which input uses.
    pub rect: RECT,
    /// The mode's size in pixels, before rotation.
    pub mode: (u32, u32),
    /// The mode's refresh rate in millihertz; 0 when the compositor does not say.
    pub refresh_mhz: u32,
    /// `wl_output.transform`: quarter turns, plus 4 when flipped.
    pub transform: u32,
    /// The compositor's integer scale; the logical size tells the fractional one.
    pub scale: i32,
    /// X11's primary output. Wayland tells clients of none.
    pub primary: bool,
    /// The compositor's number for it, never reused; 0 on X11.
    pub global: u32,
}
impl Output {
    /// The size of its picture in pixels, after rotation.
    pub fn pixels(&self) -> (u32, u32) {
        if self.transform & 1 == 1 {
            (self.mode.1, self.mode.0)
        } else {
            self.mode
        }
    }
    /// The scale from the logical size, 1.0 when unknown.
    pub fn factor(&self) -> f64 {
        let width = f64::from(self.rect.right - self.rect.left);
        if width > 0. && self.mode.0 > 0 {
            f64::from(self.pixels().0) / width
        } else {
            f64::from(self.scale.max(1))
        }
    }
}

#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) state: Mutex<State>,
    pub(crate) changed: Condvar,
}
#[derive(Default)]
pub(crate) struct State {
    pub(crate) outputs: Vec<Output>,
    pub(crate) generation: u64,
    /// Outputs whose monitor this process unplugged, which the compositor still lists.
    pub(crate) retired: Vec<Output>,
    /// The connection ended; the next caller makes a new one.
    pub(crate) closed: bool,
}
impl Shared {
    pub(crate) fn publish(&self, mut outputs: Vec<Output>) {
        outputs.sort_by(|a, b| {
            (!a.primary, a.rect.left, a.rect.top, &a.name).cmp(&(
                !b.primary,
                b.rect.left,
                b.rect.top,
                &b.name,
            ))
        });
        let mut state = self.lock();
        state
            .retired
            .retain(|gone| outputs.iter().any(|output| output.global == gone.global));
        outputs.retain(|output| {
            state
                .retired
                .iter()
                .all(|gone| gone.global != output.global)
        });
        if state.outputs != outputs {
            state.outputs = outputs;
            state.generation += 1;
            self.changed.notify_all();
        }
    }
    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(crate) fn wait_until(
        &self,
        deadline: Instant,
        mut found: impl FnMut(&[Output]) -> bool,
    ) -> Option<Vec<Output>> {
        let mut state = self.lock();
        loop {
            if found(&state.outputs) {
                return Some(state.outputs.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || state.closed {
                return None;
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// The watch, kept for the process: outputs are asked for all the time.
static WATCH: discovery::Discovery<Shared> = discovery::Discovery::new();

fn watch() -> Result<Arc<Shared>> {
    watch_until(Instant::now() + Duration::from_secs(5))
}

fn watch_until(deadline: Instant) -> Result<Arc<Shared>> {
    WATCH.get(deadline, |shared| !shared.lock().closed, open_watch)
}

fn open_watch() -> Result<Arc<Shared>> {
    // Keep X11 fallback available even if a Wayland socket accepts but
    // never answers. A late Wayland reply cannot overwrite X11's snapshot.
    static WAYLAND: discovery::Discovery<Shared> = discovery::Discovery::new();
    let wayland = match WAYLAND.get(
        Instant::now() + Duration::from_secs(4),
        |shared| !shared.lock().closed,
        || {
            let shared = Arc::new(Shared::default());
            wayland::watch(&shared)?;
            Ok(shared)
        },
    ) {
        Ok(shared) => return Ok(shared),
        Err(error) => error,
    };
    let shared = Arc::new(Shared::default());
    if let Err(x11) = x11::watch(&shared) {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            anyhow::bail!(
                "No desktop display was passed to the host. In a terminal on the desktop, run systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP XDG_SESSION_TYPE && systemctl --user restart rubylight.service"
            );
        }
        anyhow::bail!("no desktop can be reached (Wayland: {wayland:#}; X11: {x11:#})");
    }
    Ok(shared)
}

/// The outputs that show something now, the primary or leftmost first.
pub fn outputs() -> Result<Vec<Output>> {
    Ok(watch()?.lock().outputs.clone())
}
/// The outputs with a number that changes whenever they do.
pub fn outputs_generation() -> Result<(Vec<Output>, u64)> {
    let shared = watch()?;
    let state = shared.lock();
    Ok((state.outputs.clone(), state.generation))
}
/// Read the Wayland or RandR watch without cloning the output list or waiting
/// for discovery. A missing desktop uses the same retry backoff as other readers.
pub fn output_generation() -> Option<u64> {
    if WATCH.unavailable() {
        return None;
    }
    let watch = watch_until(Instant::now()).ok()?;
    let state = watch.lock();
    (!state.closed).then_some(state.generation)
}

/// Waits, on the compositor's events, until `found` says so or `timeout` passes.
pub fn wait_outputs(
    timeout: Duration,
    found: impl FnMut(&[Output]) -> bool,
) -> Result<Option<Vec<Output>>> {
    wait_outputs_until(Instant::now() + timeout, found)
}

/// Includes opening the watcher in the caller's deadline.
pub fn wait_outputs_until(
    deadline: Instant,
    found: impl FnMut(&[Output]) -> bool,
) -> Result<Option<Vec<Output>>> {
    Ok(watch_until(deadline)?.wait_until(deadline, found))
}
/// Hides the output `name` from now on: its monitor was just unplugged, and the compositor takes
/// a moment to notice. A monitor plugged into the same connector meanwhile is a new output.
pub fn retire(name: &str) {
    let Ok(shared) = watch() else { return };
    let mut state = shared.lock();
    if let Some(at) = state.outputs.iter().position(|output| output.name == name)
        && state.outputs[at].global != 0
    {
        let output = state.outputs.remove(at);
        state.retired.push(output);
        state.generation += 1;
        shared.changed.notify_all();
    }
}
/// Shows the output `name` again after [`retire`]: the compositor missed that its monitor was
/// gone for a moment and carries on with the same output.
pub fn unretire(name: &str) {
    let Ok(shared) = watch() else { return };
    let mut state = shared.lock();
    if state.outputs.iter().any(|output| output.name == name) {
        return;
    }
    if let Some(at) = state.retired.iter().rposition(|output| output.name == name) {
        let output = state.retired.remove(at);
        state.outputs.push(output);
        state.generation += 1;
        shared.changed.notify_all();
    }
}
/// The rectangle around all outputs.
pub fn bounds(outputs: &[Output]) -> RECT {
    let mut all = outputs.iter().map(|output| output.rect);
    let Some(first) = all.next() else {
        return RECT::default();
    };
    all.fold(first, |a, b| RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}
/// Which session to use, including while its compositor restarts.
pub fn is_wayland() -> bool {
    wayland::session()
}
/// Desktop environments named by the session, lower case: `kde`, `gnome`, `sway`, ...
pub fn desktop_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|name| !name.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    for (variable, name) in [
        ("SWAYSOCK", "sway"),
        ("HYPRLAND_INSTANCE_SIGNATURE", "hyprland"),
    ] {
        if std::env::var_os(variable).is_some() && !names.iter().any(|n| n == name) {
            names.push(name.into());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_generation_changes_only_when_the_published_layout_changes() {
        let watch = Shared::default();
        let mut screen = Output {
            name: "DP-1".into(),
            mode: (1920, 1080),
            ..Default::default()
        };
        watch.publish(vec![screen.clone()]);
        let first = watch.lock().generation;
        watch.publish(vec![screen.clone()]);
        assert_eq!(watch.lock().generation, first);
        screen.mode = (2560, 1440);
        watch.publish(vec![screen]);
        assert_eq!(watch.lock().generation, first + 1);
        watch.publish(vec![]);
        assert_eq!(watch.lock().generation, first + 2);
    }
}
