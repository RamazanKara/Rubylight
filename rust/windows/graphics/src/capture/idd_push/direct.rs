//! Switch a running RGB capture to a driver-converted generation, and back.

use super::*;
use butterpollo_media_policy::display_ring_ahead::Poll;
use rubylight_vdisplay_proto::control::MONITOR_D3D12;

pub(super) fn fits(layout: Layout, conversion: DirectRgb) -> bool {
    layout.width == conversion.width()
        && layout.height == conversion.height()
        && layout.format == conversion.source_format()
}

/// Let device and adapter losses take the usual recovery path. A refusal of
/// conversion alone must never demote a working RGB transport to D3D11 or WGC.
pub(super) fn refusal(
    status: u32,
    surface: (u32, u32, u32),
    layout: Layout,
    started: bool,
    elapsed: Duration,
) -> Option<Why> {
    match status {
        ring::STATUS_DIRECT_UNAVAILABLE => {
            let (width, height, format) = surface;
            if width > 0
                && height > 0
                && (width, height, format) != (layout.width, layout.height, layout.format)
            {
                Some(Why::Changed)
            } else {
                Some(Why::Refused)
            }
        }
        ring::STATUS_OPEN_FAILED => Some(Why::Refused),
        ring::STATUS_SIZE_MISMATCH | ring::STATUS_FORMAT_MISMATCH => Some(Why::Changed),
        ring::STATUS_WAITING | ring::STATUS_STREAMING
            if !started && elapsed >= FENCE_HANDOFF_TIMEOUT =>
        {
            Some(Why::NoPicture)
        }
        _ => None,
    }
}

/// When direct conversion ends because the display changed size or format, build the
/// replacement RGB ring at the reported surface shape so recovery avoids a second reshape.
pub(super) fn rgb_layout_after_refusal(
    layout: Layout,
    reason: Why,
    surface: (u32, u32, u32),
) -> Layout {
    let (width, height, format) = surface;
    if reason == Why::Changed && width > 0 && height > 0 && ring::supported_format(format) {
        Layout {
            width,
            height,
            format,
            ..layout
        }
    } else {
        layout
    }
}

impl Session {
    pub(in crate::capture) fn direct_rgb_available(&self) -> bool {
        self.conversion.allows() || self.ring.fences.direct.is_some()
    }

    pub(in crate::capture) fn conversion(&self) -> State {
        self.conversion
    }

    /// The driver gave up on converting. It wakes the capture then, which need not wait for its
    /// next regular check: no picture comes until the ring has RGB again.
    pub(super) fn direct_refused(&self) -> bool {
        if self.ring.fences.direct.is_none() {
            return false;
        }
        let header = self.ring.section.header();
        refusal(
            header.status().0,
            header.surface(),
            self.ring.layout,
            true,
            Duration::ZERO,
        )
        .is_some()
    }

    pub(in crate::capture) fn set_direct_rgb(
        &mut self,
        requested: Option<DirectRgb>,
    ) -> Result<()> {
        let requested =
            requested.filter(|&c| self.conversion.allows() && fits(self.ring.layout, c));
        let current = self.ring.fences.direct;
        if requested.is_none() {
            self.next_ring.forget();
        }
        if current == requested || (current.is_none() && !self.started) {
            return Ok(());
        }
        if current.is_some() {
            // A changed request first gets a new RGB picture. Never replace
            // a failed generation before device recovery sees the failure.
            self.check()?;
            if self.ring.fences.direct.is_some() {
                self.conversion = State::Back(Why::Needed);
                self.return_to_rgb()?;
            }
            return Ok(());
        }
        let Some(conversion) = requested else {
            return Ok(());
        };
        // D3D12 PSO creation can take hundreds of milliseconds on a cold
        // driver. Keep publishing RGB until that work has actually finished.
        let header = self.ring.section.header();
        match header.direct_setup() {
            ring::DirectSetup::Idle => {
                header.prepare_direct();
                return Ok(());
            }
            ring::DirectSetup::Requested | ring::DirectSetup::Switching => return Ok(()),
            ring::DirectSetup::Unavailable => {
                self.conversion = State::Back(Why::Refused);
                tracing::warn!(
                    "the display driver could not prepare conversion, keeping RGB capture"
                );
                return Ok(());
            }
            ring::DirectSetup::Ready => {}
        }
        // Neither is a set of YUV pictures made between two frames. RGB goes on while
        // another thread makes it, for exactly this ring's successor.
        let mut layout = self.ring.layout;
        layout.generation = next_generation(layout.generation);
        let (gpu, compute) = (self.gpu.clone(), self.compute.clone());
        let remote = self.remote.clone();
        let made = match self.next_ring.poll((layout, conversion), move || {
            let access = Access::SimultaneousUav;
            let direct = Some(conversion);
            Ring::with_conversion(&gpu, compute, layout, access, true, Some(remote), direct)
        }) {
            Poll::Pending => return Ok(()),
            Poll::Ready(made) => made,
            Poll::Failed => Err(anyhow::anyhow!("its textures could not be made ahead")),
        };
        // Keep the normal health-check cadence during preparation. Only
        // recheck immediately when a generation is about to be retired.
        self.check()?;
        if !self.started || next_generation(self.ring.layout.generation) != layout.generation {
            return Ok(());
        }
        if let Err(error) = made.and_then(|ring| self.start_direct(ring)) {
            if crate::device_loss::DeviceLost::from_error(&error).is_some()
                || self.compute.is_stuck()
                || self.ring.fences.failed.load(Ordering::Acquire)
            {
                return Err(error);
            }
            self.conversion = State::Back(Why::Setup);
            tracing::warn!(error = %format!("{error:#}"), "direct conversion unavailable, keeping RGB capture");
            // Allocation can fail while the original RGB ring is still running.
            // A refused registration, however, has already retired that ring.
            if self.ring.fences.direct.is_some() {
                self.return_to_rgb()?;
            }
        }
        Ok(())
    }

    fn start_direct(&mut self, ring: Ring) -> Result<()> {
        let status = self.control.query(self.monitor.session_id);
        anyhow::ensure!(
            status.is_ok_and(|status| status.flags & MONITOR_D3D12 != 0),
            "the current display swap chain is not on D3D12"
        );
        self.hand_over(ring)?;
        self.expect_a_picture();
        Ok(())
    }

    pub(super) fn return_to_rgb(&mut self) -> Result<()> {
        self.return_to_rgb_with(self.ring.layout)
    }

    pub(super) fn return_to_rgb_with(&mut self, layout: Layout) -> Result<()> {
        self.replace_ring(layout)?;
        self.expect_a_picture();
        Ok(())
    }

    fn expect_a_picture(&mut self) {
        self.startup = self.opened;
        self.reshapes = 0;
        // Windows can stop presenting a static desktop, and the driver may have
        // no retained RGB image to seed.
        self.live.expect(self.opened);
    }
}
