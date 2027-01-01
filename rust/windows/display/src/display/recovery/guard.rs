//! Per-stream display settings guard for physical and virtual displays.

use super::super::modes::{
    Observation, Timing, format_timing, observed_timing, supported_modes, timing_and_rotation,
};
use super::super::virtual_display::{
    DisplayLease, SharedDisplay, display_lease, joined_monitor, raise_lease, reserve_lease,
    retime_lease_exclusive,
};
use super::super::*;
use super::{
    Pending, Plan, SETTINGS, apply_physical_mode, before_turn, choose, hdr_switch, lease_hdr,
    lease_setting, plan, restore_recorded_mode, restore_settings, retain_timing, rotation,
    set_rotation, still_left,
};

/// The driver's view of a virtual display while a stream waits for its first
/// frame: whether Windows assigned a swap chain, whether the ring is held, and
/// how many frames were composed and pushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayStatus {
    pub swap_chain: bool,
    pub ring: bool,
    pub frames_acquired: u64,
    pub frames_pushed: u64,
}

/// [`DisplayStatus`] beside whether the CCD path still shows the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayDiagnostics {
    pub status: DisplayStatus,
    /// None when the CCD query failed, as it does while the lock screen owns
    /// the input desktop; false is a real "not on an active path".
    pub ccd_active: Option<bool>,
}

pub struct Guard {
    pub output: String,
    virtual_display: Option<DisplayLease>,
    attached_existing: bool,
    identity: String,
    pub(super) generation: u64,
    hdr: Option<bool>,
    /// The drops of the display this guard already told ([`Self::take_drop`]).
    drops_told: u64,
    /// How long this guard's stream wants the display left off after the next one.
    switch_on_wait: crate::display::virtual_display::drops::Wait,
    /// A recovered display's HDR and mode still to be restored.
    pub(super) restore_pending: bool,
}

fn display_slot(identity: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    static SLOTS: std::sync::Mutex<
        std::collections::BTreeMap<String, std::sync::Weak<std::sync::Mutex<()>>>,
    > = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let mut slots = crate::lock_unpoisoned(&SLOTS);
    slots.retain(|_, slot| slot.strong_count() != 0);
    if let Some(slot) = slots.get(identity).and_then(std::sync::Weak::upgrade) {
        return slot;
    }
    let slot = std::sync::Arc::new(std::sync::Mutex::new(()));
    slots.insert(identity.to_owned(), std::sync::Arc::downgrade(&slot));
    slot
}

struct SettingsCommit<'a> {
    identity: &'a str,
    local: super::Settings,
}

impl Drop for SettingsCommit<'_> {
    fn drop(&mut self) {
        let mut all = crate::lock_unpoisoned(&SETTINGS);
        if let Some(target) = all.get_mut(self.identity) {
            // The map owns the live reference count. Move every setting,
            // including unresolved probes and writes, together.
            self.local.users = target.users;
            *target = std::mem::take(&mut self.local);
        }
    }
}

/// Use the same observation to decide what to adopt and what to change.
/// A manual mode supersedes the earlier desktop even if no write is needed.
fn acquisition_timing(left: &mut Pending, rotation: Option<u32>, current: Timing) -> Observation {
    retain_timing(left, rotation, || Ok(current));
    let reference = left
        .mode
        .and(left.mode_rotation)
        .or(left.rotation.map(|r| r.0))
        .or(rotation);
    (reference.zip(rotation), current)
}

/// A failed acquisition drops its lease too. Inherit the desktop before any
/// mode write, but only a live lease's applied mode can block a new request.
/// Leave HDR planning to lease_hdr and fill in any remaining debts on error.
fn take_over(
    settings: &mut super::Settings,
    chosen: &Monitor,
    left: &Pending,
    acquire: impl FnOnce(&mut super::Settings, Option<&Timing>) -> Result<bool>,
) -> Result<bool> {
    let recorded = settings.mode.map(|(_, applied)| applied);
    if settings.mode.is_none() && left.mode.is_some() {
        settings.mode = left.mode;
        settings.mode_requested = left.mode_requested;
        settings.mode_from = left.mode_from;
        // A failed acquisition can reach Drop before the next timing probe.
        // Older journals used the rotation lease as the mode's only reference.
        settings.mode_rotation = settings
            .mode_rotation
            .or(left.mode_rotation)
            .or(left.rotation.map(|r| r.0));
    }
    let result = acquire(settings, recorded.as_ref());
    settings.rotation = settings.rotation.or(left.rotation);
    settings.scale = settings.scale.or(left.scale);
    if settings.color.is_none() {
        settings.color = left
            .hdr
            .map(|(previous, applied)| (chosen.clone(), previous, applied));
    }
    result
}

impl Guard {
    #[allow(clippy::too_many_arguments)] // Native display lease parameters.
    pub fn new(
        output: &str,
        virtual_mode: bool,
        stable_id: &str,
        width: u32,
        height: u32,
        fps: u32,
        hdr: bool,
        physical_resolution: Option<(u32, u32)>,
        physical_refresh: Option<u32>,
    ) -> Result<Self> {
        Self::new_options(
            output,
            virtual_mode,
            stable_id,
            width,
            height,
            butterpollo_media_policy::framegen::Rate(
                fps.checked_mul(1000).context("refresh overflow")?,
            ),
            Some(hdr),
            physical_resolution,
            physical_refresh
                .map(|r| butterpollo_media_policy::framegen::Rate(r.saturating_mul(1000))),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_options(
        output: &str,
        virtual_mode: bool,
        stable_id: &str,
        width: u32,
        height: u32,
        rate: butterpollo_media_policy::framegen::Rate,
        hdr: Option<bool>,
        physical_resolution: Option<(u32, u32)>,
        physical_refresh: Option<butterpollo_media_policy::framegen::Rate>,
    ) -> Result<Self> {
        Self::new_virtual_options(
            output,
            virtual_mode,
            stable_id,
            width,
            height,
            rate,
            hdr,
            physical_resolution,
            physical_refresh,
            &VirtualOptions::default(),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_virtual_options(
        output: &str,
        virtual_mode: bool,
        stable_id: &str,
        width: u32,
        height: u32,
        rate: butterpollo_media_policy::framegen::Rate,
        hdr: Option<bool>,
        physical_resolution: Option<(u32, u32)>,
        physical_refresh: Option<butterpollo_media_policy::framegen::Rate>,
        options: &VirtualOptions,
    ) -> Result<Self> {
        let (virtual_display, needed, attached_existing) = if virtual_mode {
            let (lease, needed, attached_existing) =
                display_lease(stable_id, width, height, rate.0, options)?;
            (Some(lease), needed, attached_existing)
        } else {
            (None, None, false)
        };
        let chosen = if let Some(v) = &virtual_display {
            joined_monitor(&mut *crate::lock_unpoisoned(v), needed)?
        } else {
            let choices = monitors()?;
            choose(&choices, output)
                .context("display unavailable")?
                .clone()
        };
        // Secondary streams attaching to an already-live shared virtual display keep
        // the active display's HDR state untouched (including during later recovery).
        let effective_hdr = (!attached_existing).then_some(hdr).flatten();
        let mut guard = Self {
            output: chosen.display_name.clone(),
            switch_on_wait: Default::default(),
            drops_told: virtual_display
                .as_ref()
                .map_or(0, |v| crate::lock_unpoisoned(v).drops.count),
            generation: virtual_display
                .as_ref()
                .map_or(0, |v| crate::lock_unpoisoned(v).generation),
            hdr: effective_hdr,
            virtual_display,
            attached_existing,
            identity: chosen.device_id.clone(),
            restore_pending: false,
        };
        let display_lock = display_slot(&guard.identity);
        let _display_lock = crate::lock_unpoisoned(&display_lock);
        let local = {
            let mut all = crate::lock_unpoisoned(&SETTINGS);
            let settings = all.entry(guard.identity.clone()).or_default();
            settings.users += 1;
            settings.clone()
        };
        let mut commit = SettingsCommit {
            identity: &guard.identity,
            local,
        };
        // The first user takes over what an earlier stream left pending
        // on this display, so that its original values come back.
        let found = if commit.local.users == 1 {
            crate::display_recovery::pending(&guard.identity)
        } else {
            Default::default()
        };
        let found = if guard.virtual_display.is_some() {
            // Its mode and scale entries are this stream's own by now.
            Pending {
                hdr: found.hdr,
                ..Default::default()
            }
        } else {
            Pending {
                profile: None,
                ..found
            }
        };
        let mut observed = None;
        let mut probe = || -> Result<_> {
            let (rotation, now) = timing_and_rotation(
                &guard.identity,
                commit.local.users == 1,
                Some(&guard.output),
            )?;
            observed = rotation.map(|value| (value, now));
            Ok((rotation, now))
        };
        // A turn between two queries must not make an owned mode look manual.
        let initial = found.mode.and_then(|_| probe().ok());
        let mut rotation_only = None;
        let mut left = still_left(
            &found,
            hdr_switch(&chosen),
            || {
                initial
                    .map(|(_, mode)| mode)
                    .context("display timing unavailable")
            },
            || match initial {
                Some((Some(current), _)) => Ok(current),
                _ => rotation(&guard.identity).inspect(|&turn| rotation_only = Some(turn)),
            },
            || dpi_scale(&chosen),
        );
        // Resolve ownership before adopt can carry an old original into the
        // next journal write. Propagate probe errors inside take_over so the
        // failed guard still inherits any settings it owes.
        let timing = (guard.virtual_display.is_none()
            && (physical_resolution.is_some() || physical_refresh.is_some()))
        .then(|| probe().map(|(rotation, now)| acquisition_timing(&mut left, rotation, now)));
        let result = take_over(&mut commit.local, &chosen, &left, |settings, applied| {
            if found != Pending::default() {
                let (rotation, mode) = observed.unzip();
                crate::display_recovery::adopt_observed(
                    &guard.identity,
                    &guard.output,
                    &found,
                    &left,
                    rotation.or(rotation_only),
                    mode,
                )?;
            }
            if let Some(timing) = timing {
                let (turn, current) = timing?;
                let supported = supported_modes(&guard.output);
                let requested = if supported.is_empty() {
                    let (width, height) = physical_resolution.unwrap_or((current.0, current.1));
                    (
                        width,
                        height,
                        physical_refresh.map_or(current.2, |rate| rate.0),
                    )
                } else {
                    butterpollo_media_policy::display_policy::physical_mode(
                        &supported,
                        (physical_resolution, physical_refresh.map(|rate| rate.0)),
                        current,
                    )
                };
                if let Some((width, height)) = physical_resolution
                    && (width, height) != (requested.0, requested.1)
                {
                    tracing::info!(
                        output = %guard.output,
                        "display has no {width}x{height} mode; keeping {}x{} and scaling the stream",
                        requested.0,
                        requested.1
                    );
                }
                let (width, height, fps) = requested;
                let upright = |mode| before_turn(mode, turn);
                if let Some((reference, _)) = turn {
                    settings.mode_rotation = Some(reference);
                    settings.held = Some(upright(requested));
                }
                if plan(settings.users, applied, &current, &requested) == Plan::Keep {
                    // Another stream uses this display; keep its mode and let
                    // the encoder scale, rather than refuse the second stream.
                    let kept = *applied.unwrap_or(&current);
                    if kept != requested {
                        tracing::info!(
                            output = %guard.output,
                            "another stream uses this display at {}x{}; scaling this stream",
                            kept.0,
                            kept.1
                        );
                    }
                } else {
                    let reference = settings.mode_rotation;
                    let (actual_mode, applied) = apply_physical_mode(
                        settings,
                        (turn, current),
                        requested,
                        |before, mode, pending| {
                            crate::display_recovery::record_mode(
                                &guard.identity,
                                &guard.output,
                                before,
                                mode,
                                pending,
                                reference,
                            )
                        },
                        || {
                            Topology::set_mode_rate(
                                &guard.identity,
                                width,
                                height,
                                butterpollo_media_policy::framegen::Rate(fps),
                            )
                        },
                        || observed_timing(&guard.identity, reference),
                    )?;
                    if let Err(error) = applied {
                        // A physical monitor that only exposes nominal 60.00/120.00 Hz
                        // must not fail launch when a client asks for 59.94/119.88 Hz
                        // and the monitor accepted the resolution at its nominal rate.
                        let nominal_fractional_fallback = !fps.is_multiple_of(1000)
                            && (actual_mode.0, actual_mode.1) == (width, height)
                            && actual_mode.2.abs_diff(fps)
                                <= butterpollo_media_policy::display_policy::NOMINAL_RATE_TOLERANCE_MHZ;
                        if nominal_fractional_fallback {
                            settings.held = Some(upright(actual_mode));
                            tracing::warn!(
                                output = %guard.output,
                                requested = %format_timing(requested),
                                actual = %format_timing(actual_mode),
                                error = %format!("{error:#}"),
                                "physical display does not support the exact fractional refresh; keeping its nominal refresh"
                            );
                        } else {
                            return Err(error);
                        }
                    }
                }
            }
            lease_hdr(
                settings,
                &chosen,
                effective_hdr,
                left.hdr,
                |before, applied| {
                    crate::display_recovery::hdr(&guard.identity, &guard.output, before, applied)?;
                    if guard.virtual_display.is_some() {
                        crate::display_recovery::mark_virtual(&guard.identity)?;
                    }
                    Ok(())
                },
                |m, enabled| change_hdr(guard.virtual_display.as_ref(), m, enabled),
            )
        });
        drop(commit);
        drop(_display_lock);
        let hdr_taken = result?;
        if !hdr_taken {
            // Not asked for again at every heartbeat, nor expected by a resume.
            guard.hdr = None;
        }
        if let Some(display) = &guard.virtual_display {
            let mut display = crate::lock_unpoisoned(display);
            // The stream's mode comes next: on a duplicate it would change the physical display.
            display.ensure_own_desktop()?;
            display.finish_hotplug("after settings")?;
            guard.output = display.name.clone();
        }
        Ok(guard)
    }
    /// Give this running stream's display another HDR state (`requested`, or without one what it
    /// had before the stream) when the stream is its sole user; teardown, or recovery after a
    /// crash, puts the user's back. False when it keeps another state.
    pub fn switch_hdr(&mut self, requested: Option<bool>) -> Result<bool> {
        if self.hdr == requested {
            return Ok(true);
        }
        let display_lock = display_slot(&self.identity);
        let display_lock = crate::lock_unpoisoned(&display_lock);
        let monitors = monitors()?;
        let chosen = monitors
            .iter()
            .find(|m| m.device_id == self.identity)
            .context("display is unavailable for its HDR state")?;
        let local = crate::lock_unpoisoned(&SETTINGS)
            .get(&self.identity)
            .context("display has no settings lease")?
            .clone();
        let mut commit = SettingsCommit {
            identity: &self.identity,
            local,
        };
        let switched = super::switch_hdr(
            &mut commit.local,
            chosen,
            requested,
            |before, applied| {
                crate::display_recovery::hdr(&self.identity, &self.output, before, applied)?;
                if self.virtual_display.is_some() {
                    crate::display_recovery::mark_virtual(&self.identity)?;
                }
                Ok(())
            },
            |m, enabled| change_hdr(self.virtual_display.as_ref(), m, enabled),
        );
        drop(commit);
        drop(display_lock);
        if !switched? {
            return Ok(false);
        }
        // A display that is switched on again later gets this state back.
        self.hdr = requested;
        if let Some(display) = &self.virtual_display {
            crate::lock_unpoisoned(display).apply_mode("after an HDR change");
        }
        Ok(true)
    }
    /// Turn this stream's physical display to `degrees` clockwise when the
    /// stream is its sole user; teardown, or recovery after a crash, turns it
    /// back. A display another stream uses keeps its rotation.
    pub fn rotate(&mut self, degrees: u16) -> Result<()> {
        if self.virtual_display.is_some() {
            bail!("a virtual display is shaped for a stream, not turned");
        }
        let requested = butterpollo_media_policy::display_policy::rotation_code(degrees)
            .with_context(|| format!("{degrees}° is not a display rotation"))?;
        let display_lock = display_slot(&self.identity);
        let _display_lock = crate::lock_unpoisoned(&display_lock);
        let current = rotation(&self.identity)?;
        let (users, mut rot) = {
            let all = crate::lock_unpoisoned(&SETTINGS);
            let settings = all
                .get(&self.identity)
                .context("display has no settings lease")?;
            (settings.users, settings.rotation)
        };
        let result = lease_setting(
            users,
            &mut rot,
            current,
            requested,
            |before, applied| {
                crate::display_recovery::rotation(&self.identity, &self.output, before, applied)
            },
            |rotation| set_rotation(&self.identity, rotation),
        );
        {
            let mut all = crate::lock_unpoisoned(&SETTINGS);
            if let Some(settings) = all.get_mut(&self.identity) {
                settings.rotation = rot;
            }
        }
        let turned = result?;
        if turned {
            tracing::info!(output = %self.output, degrees, "display turned for the stream");
        } else if current != requested {
            tracing::warn!(output = %self.output, degrees, "another stream uses this display; keeping its rotation and scaling this stream");
        }
        Ok(())
    }
    /// Give this stream's physical display the Windows scale
    /// `dd_virtual_display_scale` asks for (0 leaves it) when the stream is its
    /// sole user; teardown, or recovery after a crash, puts the user's back.
    pub fn scale(&mut self, configured: i64) -> Result<()> {
        if configured == 0 {
            return Ok(());
        }
        if self.virtual_display.is_some() {
            bail!("a virtual display's scale is set with the display, not leased");
        }
        let display_lock = display_slot(&self.identity);
        let _display_lock = crate::lock_unpoisoned(&display_lock);
        let desktop = mode(&self.output)?;
        let requested = super::super::modes::scale_percent(
            configured,
            desktop.dmPelsWidth,
            desktop.dmPelsHeight,
        )?;
        let monitors = monitors()?;
        let monitor = monitors
            .iter()
            .find(|m| m.device_id == self.identity)
            .context("display is unavailable for scaling")?;
        let current = dpi_scale(monitor)?;
        let (users, mut scale) = {
            let all = crate::lock_unpoisoned(&SETTINGS);
            let settings = all
                .get(&self.identity)
                .context("display has no settings lease")?;
            (settings.users, settings.scale)
        };
        let result = lease_setting(
            users,
            &mut scale,
            current,
            requested,
            |before, requested| {
                crate::display_recovery::scale_requested(
                    &self.identity,
                    &self.output,
                    before,
                    requested,
                )
            },
            |percent| set_dpi_scale(monitor, percent),
        );
        let scaled = match result {
            Ok(scaled) => scaled,
            Err(error) => {
                let mut all = crate::lock_unpoisoned(&SETTINGS);
                if let Some(settings) = all.get_mut(&self.identity) {
                    settings.scale = scale;
                }
                return Err(error);
            }
        };
        if scaled {
            // Windows may clamp or round the requested scale to a supported
            // percentage; record the landed scale so teardown and crash
            // recovery restore the original only while the display still has it.
            let applied = record_landed_scale(&mut scale, dpi_scale(monitor), requested);
            {
                let mut all = crate::lock_unpoisoned(&SETTINGS);
                if let Some(settings) = all.get_mut(&self.identity) {
                    settings.scale = scale;
                }
            }
            crate::display_recovery::scale(&self.identity, &self.output, current, applied)?;
            tracing::info!(output = %self.output, scale = applied, "display scaled for the stream");
        } else {
            let mut all = crate::lock_unpoisoned(&SETTINGS);
            if let Some(settings) = all.get_mut(&self.identity) {
                settings.scale = scale;
            }
            if current != requested {
                tracing::warn!(output = %self.output, scale = current, "another stream uses this display; keeping its scale");
            }
        }
        Ok(())
    }
    /// Virtual displays have their own driver lease. Physical timings are
    /// verified synchronously by the arrangement that changed them.
    pub fn apply_stream_mode(&self, stage: &str) {
        if let Some(display) = &self.virtual_display {
            crate::lock_unpoisoned(display).apply_mode_after_layout(stage);
        }
    }

    /// A physical lease that did not need to set the mode still protects
    /// the desktop from a layout switch until its final guard leaves.
    pub(crate) fn holds_timing(id: &str) -> bool {
        crate::lock_unpoisoned(&SETTINGS)
            .get(id)
            .is_some_and(|s| s.held.is_some())
    }

    /// The final guard must use the same ownership decision as a restart.
    /// In particular it cannot reclaim a setting someone changed by hand.
    pub(crate) fn follow_layout(id: &str, pending: Pending) {
        let mut settings = crate::lock_unpoisoned(&SETTINGS);
        let Some(local) = settings.get_mut(id).filter(|s| s.held.is_some()) else {
            return;
        };
        local.rotation = pending.rotation;
        local.mode = pending.mode;
        local.mode_rotation = pending.mode_rotation.or(pending.rotation.map(|r| r.0));
        local.mode_requested = pending.mode_requested;
        local.mode_from = pending.mode_from;
    }

    pub(crate) fn before_layout(
        identity: &str,
        baseline: Option<&mut super::Snapshot>,
        original: Option<&super::Snapshot>,
    ) -> Result<Option<super::Timing>> {
        // A recovering virtual guard can already hold its own display slot.
        if !Self::holds_timing(identity) {
            return Ok(None);
        }
        let slot = display_slot(identity);
        let _lock = crate::lock_unpoisoned(&slot);
        let Some(local) = crate::lock_unpoisoned(&SETTINGS)
            .get(identity)
            .filter(|s| s.users > 0 && s.held.is_some())
            .cloned()
        else {
            return Ok(None);
        };
        let reference = local.mode_rotation;
        let probe = || observed_timing(identity, reference);
        let observation = match original {
            Some(snapshot) => snapshot.observed_mode(identity, reference),
            None => probe().or_else(|_| probe()),
        };
        let (rotation, now) = match observation {
            Ok(observation) => observation,
            Err(error) => {
                tracing::warn!(identity, %error, "display timing unavailable before layout; ownership uncertain");
                return Ok(None);
            }
        };
        let before = before_turn(now, rotation);
        let mut commit = SettingsCommit { identity, local };
        super::adopt_manual(&mut commit.local, before, || {
            crate::display_recovery::manual_mode(identity, before, reference)?;
            if let Some(snapshot) = baseline {
                snapshot.remember_timing(identity, before, reference);
            }
            Ok(())
        })?;
        Ok(Some(before))
    }

    pub(crate) fn verify_layout(
        identity: &str,
        before: super::Timing,
        rollback: bool,
    ) -> Result<()> {
        let slot = display_slot(identity);
        let _lock = crate::lock_unpoisoned(&slot);
        let Some(local) = crate::lock_unpoisoned(&SETTINGS)
            .get(identity)
            .filter(|s| s.users > 0 && s.held.is_some())
            .cloned()
        else {
            return Ok(());
        };
        let reference = local.mode_rotation;
        let mut commit = SettingsCommit { identity, local };
        super::verify_timing(
            &mut commit.local,
            before,
            rollback,
            || observed_timing(identity, reference),
            |before, mode, pending| {
                crate::display_recovery::record_mode(
                    identity, identity, before, mode, pending, reference,
                )
            },
            |now, wanted| {
                tracing::info!(
                    identity, shown = %format_timing(now),
                    stream = %format_timing(wanted),
                    "Windows gave the display another mode; setting the stream's again"
                );
                Topology::set_mode_rate(
                    identity,
                    wanted.0,
                    wanted.1,
                    butterpollo_media_policy::framegen::Rate(wanted.2),
                )
            },
        )
    }
    /// Whether this guard owns a virtual display rather than a physical one.
    pub fn is_virtual(&self) -> bool {
        self.virtual_display.is_some()
    }
    /// Raise this guard's own virtual display to at least `rate` without
    /// recreating it, returning the refresh (millihertz) it has now. A shared
    /// one is raised too, as for a stream that joins it. None without a
    /// virtual display, or when Windows refused the rate.
    pub fn raise_virtual_rate(
        &self,
        rate: butterpollo_media_policy::framegen::Rate,
    ) -> Option<u32> {
        raise_lease(self.virtual_display.as_ref()?, rate.0)
    }
    /// Retime this guard's exclusively owned virtual display in place to `rate`
    /// (including downward fractional refinements like `120.00 -> 119.88` or
    /// `60.00 -> 59.94`). If another stream shares the lease, falls back to
    /// monotonic raising so the other stream is never slowed down.
    pub fn retime_virtual_rate(
        &self,
        rate: butterpollo_media_policy::framegen::Rate,
    ) -> Option<u32> {
        retime_lease_exclusive(self.virtual_display.as_ref()?, rate.0)
    }
    /// The virtual display's active `(width, height, refresh_mhz)` mode.
    pub fn virtual_current_mode(&self) -> Option<(u32, u32, u32)> {
        Some(
            crate::lock_unpoisoned(self.virtual_display.as_ref()?)
                .modes()
                .1,
        )
    }
    /// Give this guard's own virtual display another size at the stream's
    /// refresh without recreating it, for a stream that turned between
    /// portrait and landscape. A display another stream shares keeps its
    /// shape, and one Windows refused keeps its previous size: both fail.
    pub fn reshape_virtual(&self, width: u32, height: u32) -> Result<()> {
        let display = self
            .virtual_display
            .as_ref()
            .context("a physical display turns rather than changes shape")?;
        if std::sync::Arc::strong_count(display) > 1 {
            bail!("another stream shares this virtual display, so it keeps its shape");
        }
        if !crate::lock_unpoisoned(display).reshape(width, height) {
            bail!("Windows did not show {width}x{height} on the virtual display");
        }
        Ok(())
    }
    /// Whether this guard created its virtual display with both `sizes`, so that Windows can
    /// switch between them.
    pub fn lists_both(&self, sizes: [(u32, u32); 2]) -> bool {
        !self.attached_existing
            && self
                .virtual_display
                .as_ref()
                .is_some_and(|display| crate::lock_unpoisoned(display).lists_both(sizes))
    }
    /// Reserves this guard's own virtual display for a change between `sizes`, or says why
    /// not. A stream that joins the display waits until the reservation is dropped.
    pub fn reserve_size(
        &self,
        sizes: [(u32, u32); 2],
        scale: ScaleRule,
    ) -> std::result::Result<SizeChange, butterpollo_media_policy::screen_change::Reason> {
        use butterpollo_media_policy::screen_change::Reason;
        let display = self.virtual_display.as_ref().ok_or(Reason::Ineligible)?;
        if !self.lists_both(sizes) {
            return Err(Reason::Ineligible);
        }
        {
            let current = crate::lock_unpoisoned(display);
            // Recovered since this stream last looked: its layout, HDR and mode come first.
            if current.generation != self.generation || self.restore_pending {
                return Err(Reason::Busy);
            }
        }
        let size = self.virtual_size();
        let claim = reserve_lease(display).ok_or(Reason::OwnershipChanged)?;
        let change = SizeChange::new(display.clone(), claim, self.identity.clone(), scale);
        // A resolution chosen in Windows during the stream stays.
        let shown = mode(&self.output).map(|now| (now.dmPelsWidth, now.dmPelsHeight));
        match (size, shown) {
            (Some(size), Ok(shown)) if size == shown && sizes.contains(&size) => Ok(change),
            (_, Ok(_)) => Err(Reason::Ineligible),
            (_, Err(_)) => Err(Reason::Busy),
        }
    }
    /// Whether this guard attached to an already-live shared virtual display
    /// instead of creating a fresh one (so DPI scale, HDR, ICC profile, and
    /// active display resolution belong to the existing display).
    pub fn attached_existing(&self) -> bool {
        self.attached_existing
    }
    /// The virtual display's active mode size, even when shared by multiple streams.
    pub fn virtual_current_size(&self) -> Option<(u32, u32)> {
        let display = self.virtual_display.as_ref()?;
        let (_, current) = crate::lock_unpoisoned(display).modes();
        Some((current.0, current.1))
    }
    /// The resolution this guard sets on its own virtual display. None
    /// without one, when another stream shares it, or when Windows did not
    /// show that resolution after it was last set.
    pub fn virtual_size(&self) -> Option<(u32, u32)> {
        let display = self.virtual_display.as_ref()?;
        if std::sync::Arc::strong_count(display) > 1 {
            return None;
        }
        crate::lock_unpoisoned(display).applied_size()
    }
    /// Set this resolution, at the stream's refresh, from now on where the
    /// guard sets its virtual display's mode again: after a layout, a resume
    /// or a recovery.
    pub fn adopt_virtual_size(&self, width: u32, height: u32) {
        if let Some(display) = &self.virtual_display {
            crate::lock_unpoisoned(display).adopt_size(width, height);
        }
    }
    /// True when the display was recovered, or a recovered display's HDR and
    /// mode were restored late: capture and the stream's layout follow it.
    pub fn feed(&mut self) -> Result<bool> {
        if let Some(display) = &mut self.virtual_display {
            let mut display = crate::lock_unpoisoned(display);
            display.feed()?;
            if display.generation != self.generation {
                let chosen = monitors()?
                    .into_iter()
                    .find(|m| display.owns_monitor(m))
                    .context("recovered display unavailable")?;
                // A display switched back on can have another desktop name,
                // which the heartbeat's own lookup may not have caught.
                display.name = chosen.display_name.clone();
                if chosen.device_id != self.identity {
                    let old_slot = display_slot(&self.identity);
                    let _old_lock = crate::lock_unpoisoned(&old_slot);
                    let released = {
                        let mut settings = crate::lock_unpoisoned(&SETTINGS);
                        if let Some(old) = settings.get_mut(&self.identity) {
                            old.users -= 1;
                            if old.users == 0 {
                                settings.remove(&self.identity);
                            }
                        }
                        !settings.contains_key(&self.identity)
                    };
                    if released {
                        crate::display_recovery::release(&self.identity)?;
                    }
                    drop(_old_lock);
                    let new_slot = display_slot(&chosen.device_id);
                    let _new_lock = crate::lock_unpoisoned(&new_slot);
                    crate::lock_unpoisoned(&SETTINGS)
                        .entry(chosen.device_id.clone())
                        .or_default()
                        .users += 1;
                    self.identity = chosen.device_id.clone();
                }
                let restored = restore_recovered(&mut display, &self.identity, self.hdr);
                // Capture moves to the display even when its HDR or mode
                // cannot be restored yet: the old one shows nothing, so the
                // picture would freeze until the restore succeeds.
                self.output = display.name.clone();
                self.generation = display.generation;
                self.restore_pending = restored.is_err();
                if let Err(error) = restored {
                    tracing::warn!(error = %format!("{error:#}"), output = %self.output, "recovered display's HDR and mode will be restored on the next heartbeat");
                }
                return Ok(true);
            }
            if self.restore_pending {
                restore_recovered(&mut display, &self.identity, self.hdr)?;
                self.restore_pending = false;
                self.output = display.name.clone();
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Whether something switched the display off, and it is on again, since this was last asked:
    /// then whether a monitor was plugged in with it.
    pub fn take_drop(&mut self) -> Option<bool> {
        let display = crate::lock_unpoisoned(self.virtual_display.as_ref()?);
        let count = display.drops.count;
        (std::mem::replace(&mut self.drops_told, count) != count).then_some(display.drops.arrived)
    }
    /// Leave the display off for this long when it is switched off again. Another stream on it
    /// can ask for longer; this guard's wish ends with it.
    pub fn wait_before_switch_on(&self, wait: std::time::Duration) {
        if let Some(display) = &self.virtual_display {
            crate::lock_unpoisoned(display)
                .drops
                .tell(&self.switch_on_wait, wait);
        }
    }
    /// Whether the display was found switched off, and is not on again yet.
    pub fn switched_off(&self) -> bool {
        self.virtual_display
            .as_ref()
            .is_some_and(|display| crate::lock_unpoisoned(display).drops.off())
    }
    /// The driver's status for the owned virtual display, with whether the
    /// CCD path still shows it. None for a physical display.
    pub fn diagnostics(&self, _stage: &str) -> Result<Option<DisplayDiagnostics>> {
        let Some(display) = &self.virtual_display else {
            return Ok(None);
        };
        let display = crate::lock_unpoisoned(display);
        let status = display.status()?;
        let active = display.active().ok();
        Ok(Some(DisplayDiagnostics {
            status: DisplayStatus {
                swap_chain: status.flags & rubylight_vdisplay_proto::control::MONITOR_SWAP_CHAIN
                    != 0,
                ring: status.flags & rubylight_vdisplay_proto::control::MONITOR_RING != 0,
                frames_acquired: status.frames_acquired,
                frames_pushed: status.frames_pushed,
            },
            ccd_active: active,
        }))
    }
    /// Whether Windows assigned a swap chain to the owned virtual display;
    /// None for a physical display or a status read that failed.
    pub fn monitor_status(&self) -> Option<DisplayStatus> {
        let display = self.virtual_display.as_ref()?;
        let status = crate::lock_unpoisoned(display).status().ok()?;
        Some(DisplayStatus {
            swap_chain: status.flags & rubylight_vdisplay_proto::control::MONITOR_SWAP_CHAIN != 0,
            ring: status.flags & rubylight_vdisplay_proto::control::MONITOR_RING != 0,
            frames_acquired: status.frames_acquired,
            frames_pushed: status.frames_pushed,
        })
    }
    /// The owned virtual display's swap chain and why it has that one; None
    /// for a physical display.
    pub fn swap_chain(&self) -> Option<butterpollo_media_policy::display_swap_chain::Decision> {
        let display = self.virtual_display.as_ref()?;
        Some(crate::lock_unpoisoned(display).swap_chain().clone())
    }
    /// Forward the display driver's queued log lines, for a first-frame
    /// failure that the host could not explain from its own log.
    pub fn drain_display_log(&self) {
        if let Some(display) = &self.virtual_display {
            crate::lock_unpoisoned(display).drain_log();
        }
    }
    /// A paused game retains its display for reconnect, but must not switch
    /// it on or restore mode/HDR after the user changed the local layout.
    pub fn keep_alive(&mut self) -> Result<()> {
        if let Some(display) = &self.virtual_display {
            crate::lock_unpoisoned(display).keep_alive()?;
        }
        Ok(())
    }
    /// Repair and publish a paused display before its stream resumes.
    pub fn resume(
        &mut self,
        checked: Option<super::super::virtual_display::Renewal>,
    ) -> Result<bool> {
        if let Some(display) = &self.virtual_display {
            let mut display = crate::lock_unpoisoned(display);
            // A resume needs the display now, however often it was switched off.
            display.drops.at_once = true;
            let maintained = display.maintain(true, checked);
            display.drops.at_once = false;
            maintained?;
        }
        self.feed()
    }
    /// If this guard owns a virtual display still at the same generation with no
    /// pending recovery restore and currently active in `monitors` under
    /// `self.output`, returns its active monitor, expected `(width, height, refresh_millihz)`
    /// timing, and expected HDR state.
    pub fn virtual_warm_state<'a>(&self, monitors: &'a [Monitor]) -> Option<VirtualWarmState<'a>> {
        if self.restore_pending {
            return None;
        }
        let display = self.virtual_display.as_ref()?;
        let display = crate::lock_unpoisoned(display);
        if display.generation != self.generation {
            return None;
        }
        let monitor = monitors
            .iter()
            .find(|m| m.display_name == self.output && display.owns_monitor(m))?;
        Some((monitor, display.expected_mode(), self.hdr))
    }
    /// Snapshot only the driver handle. The caller releases its prepared
    /// state before running this check, then validates the answer on return.
    pub fn lease_check(
        &self,
        active: bool,
        force: bool,
    ) -> Option<impl FnOnce() -> Result<super::super::virtual_display::Renewal> + use<>> {
        let display = crate::lock_unpoisoned(self.virtual_display.as_ref()?);
        (force || display.renewal_due(active)).then(|| display.check_lease(active))
    }

    pub fn finish_heartbeat(
        &mut self,
        active: bool,
        check: super::super::virtual_display::Renewal,
    ) -> Result<()> {
        let Some(display) = &self.virtual_display else {
            return Ok(());
        };
        let mut display = crate::lock_unpoisoned(display);
        if display.renewal_due(active) {
            display.maintain(active, Some(check))?;
        }
        Ok(())
    }

    pub fn warm_renewed(&mut self, check: &super::super::virtual_display::Renewal) -> bool {
        self.virtual_display
            .as_ref()
            .is_some_and(|display| crate::lock_unpoisoned(display).warm_renewed(check))
    }
}
/// Change the HDR of the display a stream leases, under its settings slot's lock. Taking the
/// virtual display's lock there is safe although a heartbeat takes them the other way round:
/// only a display's sole guard changes its HDR, so no other one feeds it.
fn change_hdr(display: Option<&DisplayLease>, monitor: &Monitor, enabled: bool) -> Result<()> {
    match display {
        Some(display) => crate::lock_unpoisoned(display).set_hdr(monitor, enabled),
        None => set_hdr(monitor, enabled),
    }
}
/// Active virtual monitor, expected `(width, height, refresh_millihz)` timing,
/// and expected HDR state returned by [`Guard::virtual_warm_state`].
pub type VirtualWarmState<'a> = (&'a Monitor, (u32, u32, u32), Option<bool>);

/// Replaces the leased applied scale with what Windows actually landed on
/// (`read_back.unwrap_or(requested)`), keeping the original scale intact.
fn record_landed_scale(
    slot: &mut Option<(u32, u32)>,
    read_back: Result<u32>,
    requested: u32,
) -> u32 {
    let applied = read_back.unwrap_or(requested);
    if let Some((original, _)) = *slot {
        *slot = Some((original, applied));
    }
    applied
}

/// Bring a recovered virtual display's HDR state and mode back to the
/// stream's: Windows recalls what it saved for the display when it returns.
fn restore_recovered(
    display: &mut VirtualDisplay,
    identity: &str,
    hdr: Option<bool>,
) -> Result<()> {
    if let Some(hdr) = hdr {
        let chosen = monitors()?
            .into_iter()
            .find(|m| display.owns_monitor(m))
            .context("recovered display unavailable")?;
        let slot = display_slot(identity);
        let _display_lock = crate::lock_unpoisoned(&slot);
        {
            let mut settings = crate::lock_unpoisoned(&SETTINGS);
            if let Some(color) = settings.get_mut(identity).and_then(|s| s.color.as_mut()) {
                color.0 = chosen.clone();
            }
        }
        if chosen.hdr_enabled != hdr {
            let on = hdr_switch(&chosen);
            if on != hdr {
                crate::display_recovery::hdr(identity, &chosen.display_name, on, hdr)?;
                crate::display_recovery::mark_virtual(identity)?;
                let mut settings = crate::lock_unpoisoned(&SETTINGS);
                let state = settings
                    .get_mut(identity)
                    .context("recovered display has no settings lease")?;
                if state.color.is_none() {
                    state.color = Some((chosen.clone(), on, hdr));
                }
            }
            display.set_hdr(&chosen, hdr)?;
        }
    }
    // On a duplicate the stream's mode would change the physical display. A failure leaves the
    // restore pending: the stream goes on, and the next heartbeat tries again.
    display.ensure_own_desktop()?;
    display.finish_hotplug("after recovery settings")
}
fn drop_guard_with(
    settings_map: &std::sync::Mutex<std::collections::BTreeMap<String, super::Settings>>,
    identity: &str,
    restore_and_release: impl FnOnce(&super::Settings) -> Option<u32>,
    settle_scale: impl FnOnce(u32),
) {
    let slot = display_slot(identity);
    let display_lock = crate::lock_unpoisoned(&slot);
    let settings = {
        let mut all = crate::lock_unpoisoned(settings_map);
        let Some(settings) = all.get_mut(identity) else {
            return;
        };
        settings.users -= 1;
        if settings.users != 0 {
            return;
        }
        settings.clone()
    };
    // Leave `identity` in `SETTINGS` (with `users == 0`) while `SETTINGS` is unlocked
    // across Win32 display restore and journal release so concurrent `leased_displays()`
    // callers never treat the display as unleased mid-restore. Always remove `identity`
    // before unlocking `display_lock`, including on unwind.
    struct ReleaseSettings<'a>(
        &'a std::sync::Mutex<std::collections::BTreeMap<String, super::Settings>>,
        &'a str,
    );
    impl Drop for ReleaseSettings<'_> {
        fn drop(&mut self) {
            crate::lock_unpoisoned(self.0).remove(self.1);
        }
    }
    let release_settings = ReleaseSettings(settings_map, identity);
    let scale_put_back = restore_and_release(&settings);
    drop(release_settings);
    drop(display_lock);
    if let Some(previous) = scale_put_back {
        settle_scale(previous);
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        drop_guard_with(
            &SETTINGS,
            &self.identity,
            |settings| {
                // A scale put back is checked once the display lock is free.
                let scale_put_back = std::cell::Cell::new(None);
                // A physical display that is off or unplugged now keeps its journal
                // entry: Windows remembers HDR and modes per display, and the next
                // stream on it or host start restores them once it is back.
                let now = monitors().ok();
                let mut completed = crate::display_recovery::ManualDisplay::default();
                let restored = restore_settings(
                    settings,
                    &self.identity,
                    &self.output,
                    self.virtual_display.is_some(),
                    now.as_deref(),
                    set_hdr,
                    |previous, applied| {
                        let observed = restore_recorded_mode(
                            &self.identity,
                            previous,
                            applied,
                            settings.mode_requested,
                            settings.mode_from,
                            settings.mode_rotation,
                        )?;
                        if self.virtual_display.is_none() {
                            completed.timing =
                                Some((observed.unwrap_or(previous), settings.mode_rotation));
                        }
                        Ok(())
                    },
                    |previous, applied| {
                        completed.turn = Some(crate::display_recovery::restore_turn(
                            previous,
                            applied,
                            rotation(&self.identity)?,
                            |turn| set_rotation(&self.identity, turn),
                        )?);
                        Ok(())
                    },
                    |previous, applied| {
                        let list;
                        let monitors = match now.as_deref() {
                            Some(list) => list,
                            None => {
                                list = monitors()?;
                                &list
                            }
                        };
                        let monitor = monitors
                            .iter()
                            .find(|m| m.device_id == self.identity)
                            .context("display is unavailable for its scale")?;
                        crate::display_recovery::put_back(
                            dpi_scale(monitor),
                            previous,
                            applied,
                            |previous| {
                                set_dpi_scale(monitor, previous)?;
                                scale_put_back.set(Some(previous));
                                Ok(())
                            },
                        )
                    },
                );
                if !restored && let Err(error) = completed.save(&self.identity) {
                    tracing::warn!(%error, "could not preserve completed display settings");
                    return scale_put_back.get();
                }
                if let Err(e) = super::finish_journal(
                    settings,
                    restored,
                    || crate::display_recovery::release_with(&self.identity, &completed),
                    |before, actual| {
                        if completed.timing.is_some() {
                            return Ok(());
                        }
                        crate::display_recovery::record_mode(
                            &self.identity,
                            &self.output,
                            before,
                            actual,
                            None,
                            settings.mode_rotation,
                        )
                    },
                ) {
                    tracing::warn!(error=%e,"display recovery journal cleanup failed");
                }
                scale_put_back.get()
            },
            |previous| {
                if let Err(e) = crate::display_recovery::settle_scale(&self.identity, previous) {
                    tracing::warn!(output = %self.output, error = %format!("{e:#}"), "a display's Windows scale did not stay after the stream");
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::{Settings, restore_target};
    use crate::display_recovery::{adopt_mode_in, pending_in, read_pending_arrangement};

    const DESKTOP: Timing = (1920, 1080, 60000);
    const PRIOR: Timing = (2560, 1440, 60000);
    const MANUAL: Timing = (1600, 900, 60000);
    const WANTED: Timing = (3840, 2160, 120000);

    /// The TV was unreachable on the first probe. The acquisition probe and
    /// readback can each find it in a different orientation.
    fn takeover_after_probe_loss(
        rotation: u32,
        current: Timing,
        wanted: Timing,
        readback: Option<(u32, Timing)>,
        legacy_turn: Option<(u32, u32)>,
    ) -> Result<(Pending, (u32, Timing))> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("display-recovery.json");
        let baseline = Snapshot::decode(&serde_json::json!({
            "topology":[["tv"], ["desk"]], "primary":"tv", "layouts":{"tv":{"rotation":90}},
            "modes": {
                "tv":{"w":1080,"h":1920,"num":60,"den":1},
                "desk":{"w":1920,"h":1080,"num":60,"den":1}
            }
        }))?;
        let mut exclusive = baseline.nodes.clone();
        exclusive.retain(|node| node.device_id == "tv");
        assert!(crate::display_arrangement::disabled_original_displays(
            &baseline.nodes,
            &exclusive
        ));
        let mut tv = serde_json::json!({
            "output": "TV", "mode_rate": [DESKTOP, PRIOR], "scale": [100, 150],
        });
        if let Some(turn) = legacy_turn {
            tv["rotation"] = serde_json::json!(turn);
        } else {
            tv["mode_rotation"] = 1.into();
        }
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "pid": 0, "started": 0, "entries": {
                    "tv": tv, "display-arrangement": {"output": "", "arrangement": [baseline, exclusive]}
                }
            }))?,
        )?;
        let found = pending_in(&path, "tv")?;
        let mut left = still_left(
            &found,
            false,
            || bail!("TV asleep"),
            || {
                anyhow::ensure!(legacy_turn.is_none(), "rotation lost");
                Ok(1)
            },
            || Ok(150),
        );
        assert_eq!(left, found);
        let (turn, current) = acquisition_timing(&mut left, Some(rotation), current);
        let reference = turn.map(|(start, _)| start);
        let mut local = Settings {
            users: 1,
            ..Default::default()
        };
        let result = take_over(
            &mut local,
            &monitor("tv", 1, false),
            &left,
            |settings, recorded| {
                let journal =
                    adopt_mode_in(&path, "tv", &found, &left, reference, (rotation, current))?;
                settings.mode_rotation = reference;
                settings.held = Some(before_turn(wanted, turn));
                if plan(settings.users, recorded, &current, &wanted) == Plan::Keep {
                    return Ok(false);
                }
                let (actual, applied) = apply_physical_mode(
                    settings,
                    (turn, current),
                    wanted,
                    journal,
                    || bail!("mode refused"),
                    || {
                        let (after, mode) = readback.context("readback unavailable")?;
                        Ok((reference.zip(Some(after)), mode))
                    },
                )?;
                let (after, mode) = readback.unwrap();
                assert_eq!(actual, before_turn(mode, Some((rotation, after))));
                applied?;
                unreachable!()
            },
        );
        if current == wanted {
            assert!(!result?);
        } else {
            let error = if readback.is_some() {
                "mode refused"
            } else {
                "readback unavailable"
            };
            assert_eq!(result.unwrap_err().to_string(), error);
        }
        let saved = pending_in(&path, "tv")?;
        assert_eq!(local.mode, saved.mode);
        assert_eq!(local.mode_from, saved.mode_from);
        assert_eq!(local.mode_requested, saved.mode_requested);
        if saved.mode.is_some() {
            assert_eq!(local.mode_rotation, saved.mode_rotation);
        }
        assert_eq!(local.rotation, None);
        assert_eq!(saved.rotation, None);
        assert_eq!(local.scale, Some((100, 150)));
        assert_eq!(local.scale, saved.scale);
        let baseline = read_pending_arrangement(&path)?.unwrap();
        let mode = baseline.observed_mode("tv", None)?.1;
        Ok((saved, (baseline.rotation["tv"], mode)))
    }

    fn target(saved: &Pending, rotation: u32, now: Timing) -> Option<Timing> {
        let (original, applied) = saved.mode?;
        restore_target(
            (saved.mode_rotation.zip(Some(rotation)), now),
            original,
            applied,
            saved.mode_requested,
            saved.mode_from,
        )
    }

    #[test]
    fn manual_mode_after_a_failed_probe_becomes_the_desktop() -> Result<()> {
        for rotation in [1, 2] {
            let shown = |mode| before_turn(mode, Some((1, rotation)));
            let manual = shown(MANUAL);
            let wanted = shown(WANTED);
            let (saved, baseline) =
                takeover_after_probe_loss(rotation, manual, wanted, None, None)?;
            assert_eq!(baseline, (2, (900, 1600, 60000)));
            assert_eq!(saved.mode, Some((manual, wanted)));
            assert_eq!(saved.mode_rotation, Some(rotation));
            assert!(saved.mode_requested);
            assert_eq!(saved.mode_from, None);
            assert_eq!(target(&saved, 1, MANUAL), Some(MANUAL));
            assert_eq!(target(&saved, 1, WANTED), Some(MANUAL));
            assert_eq!(target(&saved, 1, PRIOR), None);
            let (unchanged, baseline) =
                takeover_after_probe_loss(rotation, manual, manual, None, None)?;
            assert_eq!(baseline, (2, (900, 1600, 60000)));
            assert_eq!(unchanged.mode, None);
            assert_eq!(unchanged.mode_rotation, None);
        }
        Ok(())
    }

    #[test]
    fn manual_rotation_preserves_the_mode_from_a_legacy_journal() -> Result<()> {
        let portrait = (1440, 2560, 60000);
        let (saved, baseline) =
            takeover_after_probe_loss(4, portrait, portrait, None, Some((1, 2)))?;
        assert_eq!(baseline, (4, (1080, 1920, 60000)));
        assert_eq!(saved.rotation, None);
        assert_eq!(saved.mode_rotation, Some(1));
        assert_eq!(target(&saved, 4, portrait), Some((1080, 1920, 60000)));
        Ok(())
    }

    #[test]
    fn a_manual_turn_to_landscape_reorients_the_exclusive_desktop() -> Result<()> {
        for (now, desktop) in [(PRIOR, DESKTOP), (MANUAL, MANUAL)] {
            let (saved, baseline) = takeover_after_probe_loss(3, now, now, None, Some((1, 2)))?;
            assert_eq!(baseline, (3, desktop));
            assert_eq!(target(&saved, 3, now), (now == PRIOR).then_some(DESKTOP));
        }
        Ok(())
    }

    #[test]
    fn failed_takeover_readback_preserves_the_mode_before_the_write() -> Result<()> {
        let (saved, baseline) = takeover_after_probe_loss(1, PRIOR, WANTED, None, None)?;
        assert_eq!(baseline, (2, (1080, 1920, 60000)));
        assert_eq!(saved.mode_from, Some(PRIOR));
        assert_eq!(target(&saved, 1, PRIOR), Some(DESKTOP));
        assert_eq!(target(&saved, 1, WANTED), Some(DESKTOP));
        assert_eq!(target(&saved, 1, MANUAL), None);
        Ok(())
    }

    #[test]
    fn rotation_during_a_refused_mode_write_preserves_the_desktop() -> Result<()> {
        let portrait = (1440, 2560, 60000);
        for (current, wanted) in [(PRIOR, WANTED), (DESKTOP, PRIOR)] {
            let (saved, _) =
                takeover_after_probe_loss(1, current, wanted, Some((2, portrait)), None)?;
            assert_eq!(saved.mode, Some((DESKTOP, PRIOR)));
            assert_eq!(saved.mode_rotation, Some(1));
            assert!(!saved.mode_requested);
            assert_eq!(saved.mode_from, None);
            assert_eq!(target(&saved, 2, portrait), Some((1080, 1920, 60000)));
            assert_eq!(target(&saved, 1, PRIOR), Some(DESKTOP));
            assert_eq!(target(&saved, 1, MANUAL), None);
        }
        Ok(())
    }

    #[test]
    fn a_rotated_partial_write_stays_owned_across_a_shared_lease() -> Result<()> {
        let tv = monitor("tv", 1, false);
        let found = Pending {
            mode: Some((DESKTOP, WANTED)),
            mode_requested: true,
            mode_from: Some(PRIOR),
            mode_rotation: Some(1),
            rotation: Some((1, 2)),
            scale: Some((100, 150)),
            ..Default::default()
        };
        let mut left = still_left(
            &found,
            false,
            || bail!("TV asleep"),
            || bail!("rotation lost"),
            || Ok(100),
        );
        // Windows took only the refresh. The user turned the screen and put
        // the scale back, so neither of those belongs to the new stream.
        let now = (1440, 2560, 120000);
        let (turn, _) = acquisition_timing(&mut left, Some(4), now);
        assert_eq!(turn, Some((1, 4)));
        assert_eq!(left.rotation, None);
        assert_eq!(left.scale, None);
        assert_eq!(target(&left, 4, now), Some((1080, 1920, 60000)));
        let mut local = Settings {
            users: 1,
            ..Default::default()
        };
        take_over(&mut local, &tv, &left, |settings, recorded| {
            assert_eq!(plan(settings.users, recorded, &now, &now), Plan::Keep);
            Ok(false)
        })?;
        local.users += 1;
        take_over(
            &mut local,
            &tv,
            &Pending::default(),
            |settings, recorded| {
                assert_eq!(recorded, Some(&WANTED));
                assert_eq!(plan(settings.users, recorded, &now, &MANUAL), Plan::Keep);
                Ok(false)
            },
        )?;
        assert_eq!(local.mode, found.mode);
        assert_eq!(local.mode_from, found.mode_from);
        assert!(local.mode_requested);
        assert_eq!((local.rotation, local.scale), (None, None));
        Ok(())
    }

    #[test]
    fn failed_takeover_keeps_the_legacy_mode_reference_until_guard_drop() -> Result<()> {
        let tv = monitor("tv", 1, false);
        let found = Pending {
            mode: Some((DESKTOP, PRIOR)),
            rotation: Some((1, 2)),
            ..Default::default()
        };
        let probe = || -> Result<Timing> { bail!("TV asleep") };
        let left = still_left(
            &found,
            false,
            probe,
            || bail!("no rotation"),
            || unreachable!(),
        );
        let mut local = Settings {
            users: 1,
            ..Default::default()
        };
        let failed = take_over(&mut local, &tv, &left, |_, _| probe().map(|_| true));
        assert_eq!(failed.unwrap_err().to_string(), "TV asleep");
        let map = std::sync::Mutex::new(std::collections::BTreeMap::from([("tv".into(), local)]));
        let mut restored = None;
        drop_guard_with(
            &map,
            "tv",
            |settings| {
                assert!(restore_settings(
                    settings,
                    "tv",
                    &tv.display_name,
                    false,
                    Some(std::slice::from_ref(&tv)),
                    |_, _| unreachable!(),
                    |previous, applied| {
                        restored = restore_target(
                            (settings.mode_rotation.zip(Some(4)), (1440, 2560, 60000)),
                            previous,
                            applied,
                            settings.mode_requested,
                            settings.mode_from,
                        );
                        Ok(())
                    },
                    |previous, applied| crate::display_recovery::put_back(
                        Ok(4),
                        previous,
                        applied,
                        |_| panic!("manual turn")
                    ),
                    |_, _| unreachable!()
                ));
                None
            },
            |_| unreachable!(),
        );
        assert_eq!(restored, Some((1080, 1920, 60000)));
        Ok(())
    }

    #[test]
    fn failed_rotation_query_keeps_pending_scale_and_hdr() -> Result<()> {
        failed_takeover(
            || anyhow::bail!("rotation unavailable"),
            "rotation unavailable",
        )
    }

    #[test]
    fn rejected_mode_keeps_pending_scale_and_hdr_and_the_partial_readback() -> Result<()> {
        failed_takeover(|| Ok(1), "mode rejected")
    }

    fn failed_takeover(rotation: impl FnOnce() -> Result<u32>, expected: &str) -> Result<()> {
        use super::super::finish_journal;
        use crate::display_recovery::release_in;

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("display-recovery.json");
        let tv = monitor("tv", 1, true);
        let id = tv.device_id.as_str();
        let desktop = (1920, 1080, 60000);
        let current = (2560, 1440, 60000);
        let requested = (3840, 2160, 120000);
        let partial = (3840, 2160, 60000);
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "pid": 0, "started": 0,
                "entries": {"tv": {"output": tv.display_name, "hdr": [false, true],
                    "scale": [100, 150], "mode_rate": [desktop, current]}},
            }))?,
        )?;
        let found = pending_in(&path, id)?;
        let left = still_left(
            &found,
            hdr_switch(&tv),
            || Ok(current),
            || unreachable!(),
            || Ok(150),
        );
        let mut local = Settings {
            users: 1,
            ..Default::default()
        };
        let mut observed = current;
        let result = take_over(&mut local, &tv, &left, |settings, recorded| {
            assert_eq!(recorded, None);
            let turn = rotation()?;
            settings.mode_rotation = Some(turn);
            settings.held = Some(requested);
            let (_, applied) = apply_physical_mode(
                settings,
                (Some((turn, turn)), current),
                requested,
                |_, _, _| Ok(()),
                || anyhow::bail!("mode rejected"),
                || {
                    observed = partial;
                    Ok((Some((turn, turn)), partial))
                },
            )?;
            applied?;
            unreachable!()
        });
        assert_eq!(result.unwrap_err().to_string(), expected);

        // The mode rolls back, but Windows still refuses both other restores.
        let map = std::sync::Mutex::new(std::collections::BTreeMap::from([(id.to_owned(), local)]));
        let mut hdr = None;
        let mut scale = None;
        let mut mode = None;
        drop_guard_with(
            &map,
            id,
            |settings| {
                let restored = restore_settings(
                    settings,
                    id,
                    &tv.display_name,
                    false,
                    Some(std::slice::from_ref(&tv)),
                    |_, previous| {
                        hdr = Some(previous);
                        anyhow::bail!("HDR busy")
                    },
                    |before, applied| {
                        mode = Some((before, applied));
                        Ok(())
                    },
                    |_, _| unreachable!(),
                    |before, applied| {
                        scale = Some((before, applied));
                        anyhow::bail!("scale busy")
                    },
                );
                finish_journal(settings, restored, || release_in(&path, id), |_, _| Ok(()))
                    .unwrap();
                None
            },
            |_| unreachable!(),
        );
        // pending_in opens the file afresh, as a restarted host would.
        let reopened = pending_in(&path, id)?;
        assert_eq!(reopened.scale, Some((100, 150)));
        assert_eq!(reopened.hdr, Some((false, true)));
        assert_eq!(scale, reopened.scale);
        assert_eq!(hdr, Some(false));
        assert_eq!(mode, Some((desktop, observed)));
        Ok(())
    }

    #[test]
    fn guard_scale_records_the_landed_dpi_scale_and_falls_back_to_requested() {
        let mut lease = Some((100, 225));
        assert_eq!(record_landed_scale(&mut lease, Ok(200), 225), 200);
        assert_eq!(lease, Some((100, 200)));

        let mut fallback = Some((125, 175));
        assert_eq!(
            record_landed_scale(&mut fallback, Err(anyhow::anyhow!("unavailable")), 175),
            175
        );
        assert_eq!(fallback, Some((125, 175)));
    }

    #[test]
    fn guard_drop_releases_global_settings_before_running_restore() {
        let id = "wsi26-guard-drop-test";
        {
            let mut all = crate::lock_unpoisoned(&SETTINGS);
            all.insert(
                id.into(),
                super::super::Settings {
                    users: 1,
                    rotation: Some((1, 2)),
                    ..Default::default()
                },
            );
        }
        let guard = Guard {
            output: "DISPLAY-TEST".into(),
            virtual_display: None,
            attached_existing: false,
            identity: id.into(),
            generation: 0,
            drops_told: 0,
            switch_on_wait: Default::default(),
            hdr: None,
            restore_pending: false,
        };
        drop(guard);
        assert!(
            !crate::display::leased_displays().contains(&id.to_owned()),
            "SETTINGS must be updated and unlocked before Guard::drop returns"
        );
    }

    #[test]
    fn guard_drop_keeps_display_leased_across_restore_and_removes_before_display_unlock() {
        let id = "adv-fix-guard-drop-leased-mid-restore";
        let settings_map: std::sync::Mutex<
            std::collections::BTreeMap<String, super::super::Settings>,
        > = std::sync::Mutex::new(std::collections::BTreeMap::new());
        settings_map.lock().unwrap().insert(
            id.into(),
            super::super::Settings {
                users: 2,
                rotation: Some((1, 2)),
                ..Default::default()
            },
        );

        // First user leaving keeps `users == 1` and skips restore.
        drop_guard_with(
            &settings_map,
            id,
            |_| unreachable!("restore must not run while another user remains"),
            |_| unreachable!(),
        );
        assert!(settings_map.lock().unwrap().contains_key(id));

        // Last user leaving keeps `id` in `SETTINGS` (`leased_displays()`) across the unlocked
        // restore window while holding `display_slot(id)`, then removes `id` before unlock.
        let mut saw_restore = false;
        let mut saw_settle = false;
        drop_guard_with(
            &settings_map,
            id,
            |settings| {
                assert_eq!(settings.users, 0);
                assert_eq!(settings.rotation, Some((1, 2)));
                let guard = settings_map
                    .try_lock()
                    .expect("SETTINGS map must stay unlocked while Win32 restore runs");
                assert!(
                    guard.contains_key(id),
                    "display must stay reported as leased until restore finishes"
                );
                drop(guard);
                let busy = std::thread::spawn(move || display_slot(id).try_lock().is_err())
                    .join()
                    .unwrap();
                assert!(busy, "display_slot must remain locked across restore");
                saw_restore = true;
                Some(125)
            },
            |previous| {
                assert_eq!(previous, 125);
                assert!(
                    !settings_map.lock().unwrap().contains_key(id),
                    "display must be removed from SETTINGS before settle_scale"
                );
                let free = std::thread::spawn(move || display_slot(id).try_lock().is_ok())
                    .join()
                    .unwrap();
                assert!(free, "display_slot must be unlocked before settle_scale");
                saw_settle = true;
            },
        );
        assert!(saw_restore);
        assert!(saw_settle);
        assert!(!settings_map.lock().unwrap().contains_key(id));

        // Even if restore panics, `id` is still removed from `SETTINGS` before `display_lock` drops.
        let panic_id = "adv-fix-guard-drop-panic-cleanup";
        settings_map.lock().unwrap().insert(
            panic_id.into(),
            super::super::Settings {
                users: 1,
                ..Default::default()
            },
        );
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop_guard_with(
                &settings_map,
                panic_id,
                |_| panic!("simulated restore panic"),
                |_| {},
            );
        }));
        assert!(panicked.is_err());
        assert!(!settings_map.lock().unwrap().contains_key(panic_id));
        assert!(
            std::thread::spawn(move || display_slot(panic_id).try_lock().is_ok())
                .join()
                .unwrap()
        );
    }
}
