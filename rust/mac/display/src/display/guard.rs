//! A stream's lease on a physical display or an owned, resizable virtual display.

use super::virtual_display::owner::Owner;
use super::{
    Monitor, Timing, Topology, VirtualDisplay, VirtualOptions, modes, node_of, timing_matches_exact,
};
use anyhow::{Context, Result, bail};
use butterpollo_media_policy::{framegen::Rate, topology::Node};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayStatus {
    pub swap_chain: bool,
    pub ring: bool,
    pub frames_acquired: u64,
    pub frames_pushed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayDiagnostics {
    pub status: DisplayStatus,
    pub ccd_active: Option<bool>,
}

/// Active virtual monitor, expected timing, and expected HDR state.
pub type VirtualWarmState<'a> = (&'a Monitor, Timing, Option<bool>);

pub struct Guard {
    pub output: String,
    pub(super) virtual_display: Option<VirtualDisplay>,
    attached_existing: bool,
    generation: u64,
    hdr: Option<bool>,
}

impl Guard {
    #[allow(clippy::too_many_arguments)]
    pub fn new_virtual_options(
        output: &str,
        virtual_mode: bool,
        stable_id: &str,
        width: u32,
        height: u32,
        rate: Rate,
        hdr: Option<bool>,
        physical_resolution: Option<(u32, u32)>,
        physical_refresh: Option<Rate>,
        options: &VirtualOptions,
    ) -> Result<Self> {
        if virtual_mode {
            let (display, view, attached_existing) = VirtualDisplay::acquire(
                stable_id,
                (width, height, rate.0),
                hdr == Some(true),
                options.clone(),
            )?;
            // As on the other systems, the capture reports SDR and the stream goes on in 10-bit SDR.
            if hdr == Some(true) && !view.look.hdr {
                tracing::warn!(
                    "the virtual display stays SDR: another stream uses it, or this Mac offers no HDR for it"
                );
            }
            return Ok(Self {
                output: display.name.clone(),
                virtual_display: Some(display),
                attached_existing,
                generation: view.generation,
                // Expecting what it did not get would lay the screens out again on every return.
                hdr: hdr.filter(|&on| on == view.look.hdr),
            });
        }
        let monitor = modes::find(output)?;
        let current = modes::of(&monitor.info).context("the display has no mode")?;
        let current_timing = (
            current.dmPelsWidth,
            current.dmPelsHeight,
            current.refresh_mhz,
        );
        let wanted = (
            physical_resolution.map_or(current_timing.0, |(w, _)| w),
            physical_resolution.map_or(current_timing.1, |(_, h)| h),
            physical_refresh.map_or(current_timing.2, |r| r.0),
        );
        if !timing_matches_exact(wanted, current_timing) {
            tracing::info!(output = %monitor.display_name, ?wanted, current = ?current_timing, "the physical display keeps its macOS mode");
        }
        Ok(Self {
            output: monitor.display_name,
            virtual_display: None,
            attached_existing: false,
            generation: 0,
            hdr,
        })
    }

    pub fn switch_hdr(&mut self, requested: Option<bool>) -> Result<bool> {
        if let (Some(display), Some(on)) = (&self.virtual_display, requested)
            && !display.request(move |owner, key| owner.set_hdr(key, on))?
        {
            tracing::warn!(output = %self.output, on, "the virtual display keeps its HDR state");
            return Ok(false);
        }
        self.hdr = requested;
        Ok(true)
    }

    pub fn rotate(&mut self, degrees: u16) -> Result<()> {
        let monitor = modes::find(&self.output)?;
        if monitor.info.rotation == degrees % 360 {
            return Ok(());
        }
        bail!("Display rotation changes aren't available on macOS yet")
    }

    pub fn scale(&mut self, configured: i64) -> Result<()> {
        if self.is_virtual() {
            let (w, h) = self
                .virtual_current_size()
                .context("the virtual display is gone")?;
            return modes::virtual_scale(&self.output, configured, w, h);
        }
        if configured == 0 {
            return Ok(());
        }
        bail!("Display scale changes aren't available on macOS yet")
    }

    pub fn apply_stream_mode(&self, stage: &str) {
        if !self.attached_existing
            && let Some(display) = &self.virtual_display
            && let Err(error) = display.request(Owner::repair_mode)
        {
            tracing::warn!(output = %self.output, stage, %error, "the virtual display did not take its mode");
        }
    }

    pub fn is_virtual(&self) -> bool {
        self.virtual_display.is_some()
    }

    fn set_rate(&self, rate: Rate, lower: bool) -> Option<u32> {
        let display = self.virtual_display.as_ref()?;
        display.request(move |owner, key| owner.rate(key, rate.0, lower))
            .inspect_err(|error| tracing::warn!(output = %self.output, %error, "the virtual display keeps its refresh"))
            .ok()
    }

    pub fn raise_virtual_rate(&self, rate: Rate) -> Option<u32> {
        self.set_rate(rate, false)
    }

    pub fn retime_virtual_rate(&self, rate: Rate) -> Option<u32> {
        self.set_rate(rate, true)
    }

    pub fn virtual_current_mode(&self) -> Option<Timing> {
        self.virtual_display.as_ref()?.view().map(|view| view.mode)
    }

    pub fn reshape_virtual(&self, width: u32, height: u32) -> Result<()> {
        self.virtual_display
            .as_ref()
            .context("this stream has no virtual display")?
            .request(move |owner, key| owner.reshape(key, (width, height), false))
    }

    pub fn attached_existing(&self) -> bool {
        self.attached_existing
    }

    pub fn virtual_current_size(&self) -> Option<(u32, u32)> {
        self.virtual_current_mode().map(|mode| (mode.0, mode.1))
    }

    pub fn virtual_size(&self) -> Option<(u32, u32)> {
        let display = self.virtual_display.as_ref()?;
        let view = display.view()?;
        if self.attached_existing || view.users != 1 {
            return None;
        }
        let size = (view.mode.0, view.mode.1);
        let shown = modes::mode(&self.output).ok()?;
        ((shown.dmPelsWidth, shown.dmPelsHeight) == size).then_some(size)
    }

    // The owner publishes the new timing as part of reshape, including a reserved size change.
    pub fn adopt_virtual_size(&self, _width: u32, _height: u32) {}

    pub fn feed(&mut self) -> Result<bool> {
        let Some(display) = &mut self.virtual_display else {
            return Ok(false);
        };
        display.feed()?;
        let view = display.view().context("the virtual display is gone")?;
        if view.generation == self.generation {
            return Ok(false);
        }
        self.generation = view.generation;
        self.hdr = self.hdr.filter(|&on| on == view.look.hdr);
        self.output.clone_from(&display.name);
        Ok(true)
    }

    pub fn diagnostics(&self, _stage: &str) -> Result<Option<DisplayDiagnostics>> {
        Ok(None)
    }

    pub fn monitor_status(&self) -> Option<DisplayStatus> {
        None
    }

    pub fn drain_display_log(&self) {}

    pub fn keep_alive(&mut self) -> Result<()> {
        Ok(())
    }

    pub fn resume(&mut self) -> Result<bool> {
        let recovered = self.feed()?;
        self.apply_stream_mode("resume");
        Ok(recovered)
    }

    pub fn virtual_warm_state<'a>(&self, monitors: &'a [Monitor]) -> Option<VirtualWarmState<'a>> {
        let display = self.virtual_display.as_ref()?;
        let view = display.view()?;
        if view.generation != self.generation {
            return None;
        }
        let monitor = monitors
            .iter()
            .find(|m| m.display_name == self.output && m.is_rubylight())?;
        Some((monitor, view.mode, self.hdr))
    }

    pub(super) fn owns(&self, monitor: &Monitor) -> bool {
        self.virtual_display
            .as_ref()
            .is_some_and(|display| monitor.device_id == display.device_id())
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub fn renew_virtual(&mut self) -> Result<()> {
        Ok(())
    }
}

/// The displays that are on.
pub fn baseline_nodes() -> Result<Vec<Node>> {
    Ok(super::monitors()?.iter().map(node_of).collect())
}

/// The rotation in degrees and the pixel size of the display a stream on `output` gets.
pub fn stream_display_rotation(output: &str) -> Result<(u16, (u32, u32))> {
    let monitors = Topology::query()?.monitors();
    let chosen = if output.is_empty() {
        monitors.iter().find(|m| m.primary).or(monitors.first())
    } else {
        monitors.iter().find(|m| m.matches(output))
    }
    .context("display unavailable")?;
    let mode = modes::of(&chosen.info).context("the display has no mode")?;
    Ok((chosen.info.rotation, (mode.dmPelsWidth, mode.dmPelsHeight)))
}

/// What the stream got is what it finds on its return, so the screens stay as they are.
#[test]
#[ignore = "requires permission to wake the Mac's output and change its live display topology"]
fn live_virtual_guard_expects_the_hdr_it_got_when_a_paused_stream_returns() -> Result<()> {
    let awake = crate::awake::Hold::new()?;
    super::monitors()?;
    let mut states = Vec::new();
    for asked in [true, false] {
        let guard = Guard::new_virtual_options(
            "",
            true,
            "rubylight-live-hdr-return",
            1920,
            1080,
            Rate(60_000),
            Some(asked),
            None,
            None,
            &VirtualOptions::default(),
        )?;
        let monitors = Topology::query()?.monitors();
        states.push(
            guard
                .virtual_warm_state(&monitors)
                .map(|(monitor, mode, hdr)| (monitor.hdr_enabled, mode, hdr)),
        );
    }
    let removed = super::shutdown_virtual_displays();
    drop(awake);
    let mode = (1920, 1080, 60_000);
    let has = super::virtual_display_hdr();
    assert_eq!(
        states,
        [
            Some((has, mode, has.then_some(true))),
            Some((false, mode, Some(false)))
        ]
    );
    assert!(removed);
    Ok(())
}
