//! The one display of a private X server. A new server is a new worker lease.
use super::{BoundWindow, WorkerIdentity};
use anyhow::{Result, ensure};
use butterpollo_session::workstation::presentation::feed::video::{Display, Orientation, Topology};
use rubylight_linux_desktop::x11::PrivateDisplay;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use x11rb::{
    protocol::xproto::{ConnectionExt as _, MapState, WindowClass},
    rust_connection::RustConnection,
};

pub enum ResizeDesktopObservation {
    Pinned(Box<ChildDisplayPin>),
    TransientGeometryChange,
}

#[derive(PartialEq)]
pub struct ChildDisplayPin {
    server: PrivateDisplay,
    revision: u64,
    topology: Topology,
    retired: Cell<bool>,
}

impl ChildDisplayPin {
    pub fn desktop(worker: &WorkerIdentity) -> Result<Self> {
        worker.recheck()?;
        let server = worker.display().clone();
        let (size, revision) = server.geometry();
        let topology = Self::panel(size)?;
        let pin = Self {
            server,
            revision,
            topology,
            retired: Cell::new(false),
        };
        pin.check_desktop(worker)?;
        Ok(pin)
    }

    fn panel((width, height): (u32, u32)) -> Result<Topology> {
        Topology::new(&[Display {
            id: 1,
            x: 0,
            y: 0,
            width,
            height,
            scale_pct: 100,
            orientation: if width >= height {
                Orientation::Landscape
            } else {
                Orientation::Portrait
            },
            primary: true,
        }])
        .map_err(|_| anyhow::anyhow!("invalid private desktop geometry"))
    }

    /// The panel for a device's screen of `size`: that, or the largest of its shape.
    pub fn nearest((width, height): (u32, u32)) -> (u32, u32) {
        let long = u64::from(width.max(height).max(PrivateDisplay::MAX_EDGE));
        let edge = |edge: u32| {
            let scaled = u64::from(edge) * u64::from(PrivateDisplay::MAX_EDGE) / long;
            (scaled as u32 & !1).max(PrivateDisplay::MIN_EDGE)
        };
        (edge(width), edge(height))
    }

    /// The same single-panel rules apply before journaling and at the worker.
    pub fn supports(next: &Topology) -> bool {
        let [panel] = next.displays() else {
            return false;
        };
        PrivateDisplay::supported_size(panel.width, panel.height)
            && Self::panel((panel.width, panel.height)).is_ok_and(|wanted| wanted == *next)
    }

    /// Check mapped frames before tearing down the old routes. Repeat this
    /// check at commit, since a window can change after the host's preflight.
    /// A refusal leaves this pin valid. A failed operation retires it permanently.
    pub fn resize(
        &mut self,
        worker: &WorkerIdentity,
        previous: &[u8],
        desired: &[u8],
        preflight: bool,
        before_apply: impl FnOnce() -> Result<bool>,
    ) -> Result<bool> {
        self.check_desktop(worker)?;
        let Some(next) = Topology::decode(desired) else {
            return Ok(false);
        };
        if self.topology.encode() != previous || !Self::supports(&next) {
            return Ok(false);
        }
        let panel = next.displays()[0];
        let size = (panel.width, panel.height);
        let old = self.topology.displays()[0];
        let before = (old.width, old.height);
        if size == before {
            return Ok(true);
        }
        // Openbox tracks a maximized frame across monitor changes. Inspect the
        // mapped frames directly and leave all app placement to the window manager.
        let (c, root) = self.server.connect()?;
        if !frames_fit(&c, root, &next, Some(&self.topology)).unwrap_or(false) {
            self.check_desktop(worker)?;
            return Ok(false);
        }
        if preflight {
            return Ok(true);
        }
        if !before_apply()? {
            return Ok(false);
        }
        self.retired.set(true);
        if !self.server.resize(before, size)? {
            self.retired.set(false);
            return Ok(false);
        }
        let accepted = settled(&c, root, &next);
        if !accepted {
            ensure!(self.server.resize(size, before)? && settled(&c, root, &self.topology));
        }
        let fresh = Self::desktop(worker)?;
        let expected = if accepted { &next } else { &self.topology };
        ensure!(&fresh.topology == expected);
        *self = fresh;
        Ok(accepted)
    }

    pub fn observe_desktop_for_resize(
        worker: &WorkerIdentity,
        expected_slot: u64,
    ) -> Result<ResizeDesktopObservation> {
        let pin = Self::desktop(worker)?;
        ensure!(pin.topology.displays()[0].id == expected_slot);
        Ok(ResizeDesktopObservation::Pinned(Box::new(pin)))
    }

    pub fn acquire(target: &BoundWindow) -> Result<Self> {
        target.recheck()?;
        let pin = Self::desktop(target.worker())?;
        pin.recheck(target)?;
        Ok(pin)
    }

    pub fn check_desktop(&self, worker: &WorkerIdentity) -> Result<()> {
        ensure!(!self.retired.replace(true) && worker.display() == &self.server);
        worker.recheck()?;
        ensure!(self.server.geometry().1 == self.revision);
        self.retired.set(false);
        Ok(())
    }

    pub fn recheck(&self, target: &BoundWindow) -> Result<()> {
        self.check_desktop(target.worker())?;
        self.retired.set(true);
        target.recheck()?;
        self.retired.set(false);
        Ok(())
    }

    pub fn topology(&self) -> &Topology {
        &self.topology
    }

    pub fn monitor(&self, worker: &WorkerIdentity) -> Result<(&str, usize, u32)> {
        self.check_desktop(worker)?;
        Ok((self.server.name(), self.server.root() as usize, 96))
    }
}

fn frames_fit(
    c: &RustConnection,
    root: u32,
    desired: &Topology,
    before: Option<&Topology>,
) -> Result<bool> {
    let target = desired.displays()[0];
    let screen = before.unwrap_or(desired);
    let Display { width, height, .. } = screen.displays()[0];
    let children = c.query_tree(root)?.reply()?.children;
    ensure!(children.len() <= 4096);
    for id in children {
        let attr = c.get_window_attributes(id)?.reply()?;
        if attr.override_redirect
            || attr.map_state != MapState::VIEWABLE
            || attr.class != WindowClass::INPUT_OUTPUT
        {
            continue;
        }
        let g = c.get_geometry(id)?.reply()?;
        let (x, y) = (i32::from(g.x), i32::from(g.y));
        let border = 2 * u32::from(g.border_width);
        let (w, h) = (u32::from(g.width) + border, u32::from(g.height) + border);
        if before.is_some() && (x, y, w, h) == (0, 0, width, height) {
            continue;
        }
        if w > target.width || h > target.height {
            return Ok(false);
        }
        // Openbox may leave part of a movable frame outside the screen. Require
        // a usable visible area as defined by the shared window placement policy.
        let visible = |at: i32, len: u32, edge: u32| {
            ((at + len as i32).min(edge as i32) - at.max(0)).max(0) as u32
        };
        let (vw, vh) = (visible(x, w, width), visible(y, h, height));
        if (vw, vh) != (w, h)
            && screen
                .placement_display(x.max(0), y.max(0), vw, vh, 100)
                .is_none()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

// Openbox processes the RandR notification after the server grab is released.
fn settled(c: &RustConnection, root: u32, desired: &Topology) -> bool {
    let deadline = Instant::now() + Duration::from_millis(200);
    loop {
        if frames_fit(c, root, desired, None).unwrap_or(false) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_devices_screen_keeps_its_shape_within_what_the_desktop_can_have() {
        for (screen, panel) in [
            ((1920, 1080), (1920, 1080)),
            ((1080, 2400), (1080, 2400)),
            ((2560, 1600), (2560, 1600)),
            ((1367, 769), (1366, 768)),
            ((5120, 1440), (3840, 1080)),
            ((7680, 4320), (3840, 2160)),
            ((320, 200), (320, 240)),
            ((8192, 200), (3840, 240)),
        ] {
            assert_eq!(ChildDisplayPin::nearest(screen), panel, "{screen:?}");
            assert!(PrivateDisplay::supported_size(panel.0, panel.1));
        }
    }
}
