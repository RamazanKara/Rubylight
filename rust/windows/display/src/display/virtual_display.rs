//! Virtual displays from Rubylight's display driver (`rubylight_vdd`): creation, modes and
//! heartbeats.

use super::modes::{
    ModeOutcome, Timing, current_timing, format_timing, lists_rate, mode_outcome,
    mode_outcome_exact, offered_rates, refresh_retry, supported_modes, timing_drifted,
    timing_matches, timing_matches_exact,
};
use super::rubylight_vdd::{self, Control};
use super::topology::{Recall, Route, activate_target, is_rubylight_monitor, is_virtual_monitor};
use super::*;
use butterpollo_media_policy::virtual_output::{DisplayProvider, Mode};
#[cfg(test)]
use driver::problem_text_for;
pub use driver::{
    RenderAdapter, RenderResolver, VirtualOptions, configured_render_adapter_with,
    ensure_virtual_display_available, installation_check, virtual_display_available,
    virtual_display_installed, virtual_display_os, virtual_display_status, windows_build,
};
use driver::{apply_render_adapter, reresolve_render_adapter};
pub use lease::joinable_mode;
use lease::reshape;
pub(super) use lease::{
    DisplayLease, SharedDisplay, display_lease, joined_monitor, raise_lease, reserve_lease,
    retime_lease_exclusive,
};
#[cfg(test)]
use lease::{Leases, join, joined_lease, lease, lease_or_join, retime, take_name};
use presence::{
    Heartbeat, cloned_with_physical, connected, heartbeat, lease_exists, listed, listed_by_path,
    not_active, retry_busy, still_duplicated, wait_for_monitor, wait_listed,
};
pub use resize::{ScaleRule, SizeChange};
use swap_chain::SwapChain;
pub use swap_chain::{
    CardList, SwapChainOptions, automatic_swap_chain, on_d3d12, report_swap_chain,
};

mod driver;
pub(super) mod drops;
mod lease;
mod own_desktop;
mod presence;
mod renewal;
pub use renewal::Renewal;
mod resize;
mod swap_chain;

/// How long a create retries while a previous host's display with the same identity departs.
const CREATE_RETRY: Duration = Duration::from_secs(10);
/// How long a recovery waits for the display it replaces to depart; the next heartbeat tries again.
const DEPARTURE_WAIT: Duration = Duration::from_secs(3);
/// How long Windows has to list a mode the driver was asked to offer on a live display.
const MODE_LIST_WAIT: Duration = Duration::from_secs(2);
/// `DISPLAYCONFIG_ROTATION_IDENTITY`.
const UPRIGHT: u32 = 1;
pub struct VirtualDisplay {
    driver: std::sync::Arc<Control>,
    renewals: renewal::Slot,
    pub name: String,
    id: u64,
    registration: u64,
    /// Recovery checks and renewal have separate clocks: a paused owner of a
    /// shared display must not postpone another owner's active recovery.
    pub(super) last_feed: Instant,
    last_renew: Instant,
    mode: (u32, u32, u32),
    /// The mode the display was created with. `mode` follows the rate,
    /// rotation and size changes made in place, so a second stream that asks
    /// for the first one's launch size still joins ([`join`]).
    created: (u32, u32, u32),
    /// The modes the driver lists for the live display ([`SharedDisplay::offered`]).
    offered: Vec<Timing>,
    /// Windows showed `mode`'s resolution after it was last set, at that or a
    /// slower refresh it accepted.
    size_applied: std::sync::atomic::AtomicBool,
    /// How the display stood at the last heartbeat (`DISPLAYCONFIG_ROTATION`): a turn a
    /// stream runs with is the player's.
    rotation: std::sync::atomic::AtomicU32,
    /// A change of the display's size is under way ([`resize`]): what Windows shows
    /// meanwhile is neither the stream's mode nor the user's choice.
    changing: Option<std::sync::Arc<resize::Reservation>>,
    options: VirtualOptions,
    swap_chain: SwapChain,
    pub(super) generation: u64,
    startup_protection: Option<hotplug::Protection>,
    pub(super) resolved_target: Option<Monitor>,
    /// The adapter and target the driver reported. Windows lists the display
    /// there while it is off, and may list it elsewhere while it is on.
    driver_route: Option<Route>,
    /// Windows switched it off while it was leased.
    pub(super) drops: drops::Drops,
    /// Windows left this display off and the host switched it on.
    pub switched_on: bool,
    /// Dropped after [`Drop`] removed the display: the last virtual display
    /// gone puts the physical displays' scales back (issue #129).
    dpi_baseline: crate::display_recovery::DpiBaseline,
}
impl VirtualDisplay {
    pub fn create(stable_id: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        Self::create_rate(
            stable_id,
            width,
            height,
            fps.checked_mul(1000).context("refresh overflow")?,
        )
    }
    pub fn create_rate(stable_id: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        Self::create_options(stable_id, width, height, fps, VirtualOptions::default())
    }
    pub fn create_options(
        stable_id: &str,
        width: u32,
        height: u32,
        fps: u32,
        options: VirtualOptions,
    ) -> Result<Self> {
        if !(320..=7680).contains(&width)
            || !(200..=4320).contains(&height)
            || !(1000..=1_000_000).contains(&fps)
        {
            bail!("virtual display mode is outside the driver limits");
        }
        // Windows lists a monitor's modes from the list it arrived with, so the
        // client's own resolution must be offered at the stream's rate too: a
        // fixed refresh below the stream would otherwise hide 2400x1080@120 on
        // a 20:9 client. The mode the host applies stays `fps`.
        let listed = butterpollo_media_policy::display_policy::advertised_virtual_rate(
            fps,
            options.mode_list_mhz,
        )
        .min(1_000_000);
        let driver = super::driver_probe::open_for_create()?;
        // Before the display joins the desktop and Windows rescales the others.
        let mut dpi_baseline = crate::display_recovery::DpiBaseline::acquire();
        let id = butterpollo_media_policy::display_policy::virtual_display_id(stable_id);
        let accepted = apply_render_adapter(&driver, &options);
        let swap_chain = SwapChain::choose(id, &driver, &options, accepted);
        // A previous host's display can survive a session handover until its
        // removal completes or its heartbeat expires. Keep the same identity.
        let (result, startup_protection) = retry_busy(
            || {
                let protection = match hotplug::Protection::capture() {
                    Ok(protection) => protection,
                    Err(error) => {
                        tracing::warn!(
                            error = %format!("{error:#}"),
                            "could not snapshot monitor names for virtual hotplug protection; continuing with empty baseline"
                        );
                        hotplug::Protection::empty()
                    }
                };
                let result = driver.add_bytes(
                    &rubylight_vdd::add_request_with_options(
                        id,
                        (width, height, listed),
                        options.peak_nits,
                        options.hdr_volume,
                        swap_chain.asks(),
                    ),
                    options.other_screen((width, height)),
                    &options.own_sizes,
                )?;
                Ok((result, protection))
            },
            CREATE_RETRY,
        )?;
        // The driver can change physical timings before resolve, even
        // when resolve fails and the new display is rolled back.
        Topology::layout_written();
        dpi_baseline.added();
        let mut display = Self {
            driver: std::sync::Arc::new(driver),
            renewals: Default::default(),
            name: String::new(),
            id,
            registration: 0,
            last_feed: Instant::now(),
            last_renew: Instant::now(),
            mode: (width, height, fps),
            created: (width, height, listed),
            offered: vec![(width, height, listed)],
            size_applied: std::sync::atomic::AtomicBool::new(false),
            rotation: std::sync::atomic::AtomicU32::new(UPRIGHT),
            changing: None,
            options,
            swap_chain,
            generation: 0,
            startup_protection: Some(startup_protection),
            resolved_target: None,
            driver_route: None,
            drops: Default::default(),
            switched_on: false,
            dpi_baseline,
        };
        display.resolve(&result)?;
        display.swap_chain.created(id, display.registration);
        ensure_applied_mode_offered(&mut display);
        display.check_hotplug("created")?;
        if let Err(error) =
            crate::display_arrangement::display_arrived(&display.hotplug_monitor()?.device_id)
        {
            tracing::warn!(error = %format!("{error:#}"), "settling the saved layout for a second stream's display failed");
        }
        display.dpi_baseline.created();
        Ok(display)
    }
    /// The display path the driver's create reply names.
    fn identity(&mut self, result: &[u8]) -> Result<(LUID, u32)> {
        identity_for(self.id, &mut self.registration, result)
    }
    fn resolve(&mut self, result: &[u8]) -> Result<()> {
        let (luid, target) = self.identity(result)?;
        self.driver_route = Some((luid, target));
        let deadline = Instant::now() + Duration::from_secs(10);
        // Windows decides whether a display it has just connected joins the
        // desktop. A layout it saved for the same displays (duplicate, or one
        // screen only) can leave the new virtual display connected but off.
        // Vibepollo's display helper switches it on after a short grace; so
        // do we, without changing the other displays.
        let mut connected_since = None;
        let mut next_check = Instant::now();
        // What the last attempt to switch it on came to.
        let mut activation = String::from("not tried");
        // The display while Windows has it duplicated on a physical display.
        let mut duplicated: Option<Monitor> = None;
        let others = rubylight_vdd::others(self.id);
        while Instant::now() < deadline {
            if let Ok(monitors) = basic_monitors()
                && let Some(m) = listed(&monitors, luid, target, &others)
            {
                if !cloned_with_physical(&monitors, m) {
                    return self.adopt(m.clone());
                }
                // Not ready: the stream's mode would change the physical
                // display. Give it a desktop of its own.
                duplicated = Some(m.clone());
            }
            if Instant::now() >= next_check {
                next_check = Instant::now() + Duration::from_millis(250);
                let mut routes = vec![(luid, target)];
                routes.extend(duplicated.iter().map(|m| (m.adapter, m.target)));
                if duplicated.is_some() || connected(&routes) {
                    let since = *connected_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(250) {
                        next_check = Instant::now() + Duration::from_secs(1);
                        match activate_target(&routes, Recall::on_arrival()) {
                            Ok(Some(kept_timings)) => {
                                activation = "Windows accepted the layout".into();
                                self.switched_on = true;
                                tracing::info!(
                                    kept_timings,
                                    duplicated = duplicated.is_some(),
                                    "switched the new virtual display on beside the current displays"
                                )
                            }
                            Ok(None) => activation = "no route to switch on".into(),
                            Err(error) => {
                                activation = format!("{error:#}");
                                tracing::warn!(
                                    error = activation,
                                    "could not switch on the new virtual display"
                                )
                            }
                        }
                    }
                }
            }
            if self.last_feed.elapsed() >= Duration::from_secs(1) {
                self.renew()?;
                self.last_feed = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if duplicated.is_some() {
            // Streaming it would set the stream's mode on the panel's source.
            bail!(still_duplicated(&activation));
        }
        bail!(not_active(connected_since.is_some(), &activation))
    }
    /// Take `m`, the monitor Windows lists for the new display, as the
    /// display's own.
    fn adopt(&mut self, m: Monitor) -> Result<()> {
        if let Some((luid, target)) = self.driver_route
            && (m.adapter, m.target) != (luid, target)
        {
            tracing::info!(
                driver_adapter = luid.LowPart,
                driver_target = target,
                listed_adapter = m.adapter.LowPart,
                listed_target = m.target,
                "Windows lists the new virtual display under another adapter and target than the driver reported"
            );
            rubylight_vdd::rehome(self.id, (m.adapter.LowPart, m.adapter.HighPart), m.target);
        }
        self.name = m.display_name.clone();
        self.resolved_target = Some(m);
        self.last_feed = Instant::now();
        Ok(())
    }
    pub(super) fn owns_monitor(&self, monitor: &Monitor) -> bool {
        self.resolved_target.as_ref().is_some_and(|owned| {
            self.routes()
                .is_ok_and(|routes| routes.contains(&(monitor.adapter, monitor.target)))
                && owned
                    .monitor_device_path
                    .eq_ignore_ascii_case(&monitor.monitor_device_path)
        })
    }
    /// Every adapter and target the display can be listed under.
    pub(super) fn routes(&self) -> Result<Vec<Route>> {
        let owned = self.hotplug_monitor()?;
        let mut routes = vec![(owned.adapter, owned.target)];
        routes.extend(self.driver_route.filter(|route| *route != routes[0]));
        Ok(routes)
    }
    fn hotplug_monitor(&self) -> Result<&Monitor> {
        // Resolve stores the target returned by our driver request. Never infer
        // ownership from a GDI display name that Windows could later reuse.
        self.resolved_target
            .as_ref()
            .context("owned virtual display unavailable during startup protection")
    }
    fn refresh_name(&mut self) -> Result<()> {
        self.name = self.current_monitor()?.display_name;
        Ok(())
    }
    pub(super) fn current_monitor(&mut self) -> Result<Monitor> {
        let owned = self.hotplug_monitor()?.clone();
        let routes = self.routes()?;
        // Windows can list the display under another pair after switching it
        // off and on: its device path stays, so that finds it. Poll with
        // `basic_monitors` (avoiding per-monitor HDR CCD queries every 10 ms)
        // and query colour state once on the matched monitor.
        let mut monitor = wait_for_monitor(
            || {
                Ok(listed_by_path(
                    basic_monitors()?,
                    &owned.monitor_device_path,
                ))
            },
            || {
                // Windows can switch the owned target off during startup,
                // before the stream starts feeding its lease.
                self.renew()?;
                self.last_feed = Instant::now();
                // SAFETY: Topology::shows supplies initialized device-name
                // structures with matching header types and sizes.
                if Topology::query_all()?.shows(&routes, &owned, |header| unsafe {
                    DisplayConfigGetDeviceInfo(header)
                })? && let Some(kept_timings) = activate_target(&routes, Recall::on_arrival())?
                {
                    self.switched_on = true;
                    tracing::info!(
                        kept_timings,
                        "owned virtual display reactivated during startup"
                    );
                }
                Ok(())
            },
            Duration::from_secs(10),
        )?;
        let color = color_state::query(monitor.adapter, monitor.target).unwrap_or_default();
        monitor.hdr_supported = color.supported;
        monitor.hdr_enabled = color.enabled;
        monitor.hdr_requested = color.requested;
        if (monitor.adapter, monitor.target) != (owned.adapter, owned.target) {
            tracing::info!(
                from_adapter = owned.adapter.LowPart,
                from_target = owned.target,
                listed_adapter = monitor.adapter.LowPart,
                listed_target = monitor.target,
                "Windows lists the virtual display under another adapter and target than before"
            );
            rubylight_vdd::rehome(
                self.id,
                (monitor.adapter.LowPart, monitor.adapter.HighPart),
                monitor.target,
            );
            self.resolved_target = Some(monitor.clone());
        }
        Ok(monitor)
    }
    fn check_hotplug(&mut self, stage: &str) -> Result<()> {
        if let Some(protection) = &self.startup_protection {
            if let Err(error) = protection.check(self.hotplug_monitor()?, stage) {
                if stage == "created"
                    && error
                        .to_string()
                        .contains("display layout changed during virtual hotplug protection")
                {
                    tracing::debug!(
                        error = %format!("{error:#}"),
                        stage,
                        "virtual hotplug protection deferred through concurrent startup transition"
                    );
                } else {
                    // Keeping another display off is a courtesy; a stream that
                    // cannot start is worse than one that leaves it on.
                    tracing::warn!(
                        error = format!("{error:#}"),
                        stage,
                        "could not keep inactive displays off; streaming without startup protection"
                    );
                    self.startup_protection = None;
                }
            }
            self.refresh_name()?;
        }
        Ok(())
    }
    /// Finish only after virtual HDR settings have settled. Afterwards the
    /// user is free to change displays without a stream overriding them.
    pub(super) fn finish_hotplug(&mut self, stage: &str) -> Result<()> {
        self.stand_upright(stage);
        if self.startup_protection.is_some() {
            // Refresh the owned display's name first: on a recovery retry it
            // may be stale, and applying the mode under it could retime
            // whatever display now bears that name. The stream's mode then
            // goes on before the settle, so protection applies retain the
            // owned path already at that mode instead of the timing Windows
            // chose on arrival; what the settle still retimes is put back
            // below.
            self.refresh_name()?;
            self.apply_mode(stage);
            let before_settle = current_timing(&self.name).ok();
            let owned = self.hotplug_monitor()?.clone();
            let skip_settle = self.options.skip_hotplug_settle;
            let protection = self.startup_protection.as_mut().unwrap();
            if let Err(error) = protection.settle(&owned, stage, skip_settle) {
                // The guard covers startup only and is a courtesy to the other
                // displays: end it and keep streaming rather than fail.
                tracing::warn!(
                    error = format!("{error:#}"),
                    stage,
                    "virtual display startup protection ended before the layout settled"
                );
            }
            self.refresh_name()?;
            self.startup_protection = None;
            // Re-apply only on a positive post-settle read that drifted: a
            // failed read leaves the pre-settle apply standing instead of
            // clobbering its outcome with an unknown-mode retry.
            let after_settle = current_timing(&self.name).ok();
            if after_settle.is_some() && timing_drifted(before_settle, after_settle) {
                self.apply_mode_after_layout(stage);
            }
        } else {
            self.apply_mode(stage);
        }
        Ok(())
    }
    /// Set the stream's mode on the display. The driver offers it, but
    /// Windows picks the mode it saved for this display identity, or the
    /// EDID's preferred timing, which the driver caps at 60 Hz for 4K. It
    /// does so on arrival, when it switches the display back on and when a
    /// layout is applied. A refused mode is logged, not retried: the stream
    /// continues at the display's mode and its card reports the difference.
    /// Returns whether Windows shows the mode.
    pub(super) fn apply_mode(&self, stage: &str) -> bool {
        self.apply_mode_with(stage, false)
    }
    /// Like [`Self::apply_mode`], but requires exact refresh matching (e.g. for
    /// switching between fractional and integer rates or rolling back a retime).
    pub(super) fn apply_mode_exact(&self, stage: &str) -> bool {
        self.apply_mode_with(stage, true)
    }
    /// [`Self::apply_mode`] once a layout was applied, which can bring a turn back.
    pub(super) fn apply_mode_after_layout(&self, stage: &str) {
        self.stand_upright(stage);
        self.apply_mode(stage);
    }
    /// Windows keeps a rotation for each set of displays, so one turn of this display (in
    /// Windows' settings, by a driver's hotkey or a game) comes back with every later stream.
    /// The display is made in the stream's shape: turned, it cannot show the stream's mode.
    /// Only where Windows can have recalled one: when a display arrives and after a layout, not
    /// when a live display's refresh or HDR changes, which may find the player's own fresh turn.
    fn stand_upright(&self, stage: &str) {
        let held = self.rotation.load(std::sync::atomic::Ordering::Relaxed);
        let Ok(id) = self.hotplug_monitor().map(|owned| &owned.device_id) else {
            return;
        };
        let Ok(now) = super::rotation(id) else {
            return;
        };
        if !recalled_turn(held, now) {
            return;
        }
        match Topology::turn_alone(id, UPRIGHT) {
            Ok(()) => {
                tracing::info!(output = %self.name, stage, rotation = now, "Windows brought the virtual display back turned; it stands upright again")
            }
            Err(error) => {
                tracing::warn!(output = %self.name, stage, rotation = now, error = %format!("{error:#}"), "Windows brought the virtual display back turned, and it could not be set upright")
            }
        }
    }
    fn apply_mode_with(&self, stage: &str, exact: bool) -> bool {
        let (width, height, rate) = self.mode;
        let result = if exact {
            Topology::set_mode_rate_exact(
                &self.name,
                width,
                height,
                butterpollo_media_policy::framegen::Rate(rate),
            )
        } else {
            Topology::set_mode_rate(
                &self.name,
                width,
                height,
                butterpollo_media_policy::framegen::Rate(rate),
            )
        };
        let actual = current_timing(&self.name);
        let requested = format_timing(self.mode);
        let mut size_applied = true;
        let outcome = if exact {
            mode_outcome_exact(self.mode, actual.as_ref().ok().copied())
        } else {
            mode_outcome(self.mode, actual.as_ref().ok().copied())
        };
        let applied = match outcome {
            // Applied tolerates rational rates: log what Windows shows.
            ModeOutcome::Applied => {
                tracing::info!(
                    output = %self.name,
                    stage,
                    requested = %requested,
                    actual = %actual.as_ref().map_or(requested.clone(), |t| format_timing(*t)),
                    "virtual display mode applied"
                );
                true
            }
            outcome => {
                let actual_text = match outcome {
                    ModeOutcome::Kept(actual) => format_timing(actual),
                    _ => "unknown".into(),
                };
                let offered = offered_rates(&supported_modes(&self.name), width, height);
                let error = result.err().or(actual.err()).map(|e| format!("{e:#}"));
                // A refused refresh must not cost the resolution too (issue #40: 4K at
                // 1000 Hz for VRR refused, and Windows fell back to 1440p), nor leave the
                // display slower than a refresh it offers (a 1000 Hz refresh refused,
                // Windows keeping 60 Hz). A refresh that falls back that way is the
                // setting working, not a refused mode: logged as information.
                let wrong_size =
                    !matches!(outcome, ModeOutcome::Kept((w, h, _)) if (w, h) == (width, height));
                size_applied = !wrong_size;
                let mut fell_back = false;
                if !exact && let Some(fallback) = refresh_retry(self.mode, &outcome, &offered) {
                    let retried = Topology::set_mode_rate(
                        &self.name,
                        width,
                        height,
                        butterpollo_media_policy::framegen::Rate(fallback),
                    );
                    let now = current_timing(&self.name).ok();
                    size_applied = now.is_some_and(|(w, h, _)| (w, h) == (width, height));
                    fell_back =
                        now.is_some_and(|now| timing_matches((width, height, fallback), now));
                    if fell_back {
                        tracing::info!(
                            output = %self.name,
                            stage,
                            requested = %requested,
                            refused_at = %actual_text,
                            offered_hz = ?offered,
                            actual = %now.map_or_else(String::new, format_timing),
                            "virtual display refused its refresh; running at the fastest one it offers below it"
                        );
                    } else {
                        tracing::warn!(
                            output = %self.name,
                            stage,
                            fallback_millihz = fallback,
                            error = ?retried.err().map(|e| format!("{e:#}")),
                            "virtual display refused the fallback refresh too"
                        );
                    }
                }
                if !fell_back {
                    tracing::warn!(
                        output = %self.name,
                        stage,
                        requested = %requested,
                        actual = %actual_text,
                        offered_hz = ?offered,
                        error = ?error,
                        "virtual display mode not applied; streaming at the mode Windows chose"
                    );
                }
                false
            }
        };
        self.size_applied
            .store(size_applied, std::sync::atomic::Ordering::Relaxed);
        applied
    }
    /// Give the display another size at its refresh in place, for a stream
    /// that turned between portrait and landscape ([`reshape`]). False when
    /// Windows did not show that size; the display goes back to its previous
    /// mode then.
    pub(super) fn reshape(&mut self, width: u32, height: u32) -> bool {
        reshape(self, width, height)
    }
    /// Make a resolution the user chose in Windows the one later layouts,
    /// resumes and recoveries put back. Windows shows it, so the driver offers
    /// it. The refresh stays the stream's (VRR's 1000 Hz, say); one Windows
    /// refuses falls back at this resolution as for any other.
    pub(super) fn adopt_size(&mut self, width: u32, height: u32) {
        self.mode.0 = width;
        self.mode.1 = height;
        self.size_applied
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    /// The stream's resolution, when Windows showed it after it was last set:
    /// a display at another one then is the user's choice, not a refusal.
    pub(super) fn applied_size(&self) -> Option<(u32, u32)> {
        (self.changing.is_none() && self.size_applied.load(std::sync::atomic::Ordering::Relaxed))
            .then_some((self.mode.0, self.mode.1))
    }
    /// Whether the display was created to list both `sizes`.
    pub(super) fn lists_both(&self, sizes: [(u32, u32); 2]) -> bool {
        self.driver.supports_second_size()
            && self
                .options
                .screens
                .is_some_and(|[a, b]| [a, b] == sizes || [b, a] == sizes)
    }
    pub(super) fn expected_mode(&self) -> (u32, u32, u32) {
        self.mode
    }
    fn renew(&mut self) -> Result<()> {
        self.last_renew = Instant::now();
        let renew = self.renew_control();
        anyhow::ensure!(renew()??, "virtual display lease expired");
        Ok(())
    }
    pub(super) fn renewal_due(&self, active: bool) -> bool {
        let last = if active {
            self.last_feed
        } else {
            self.last_renew
        };
        last.elapsed() >= Duration::from_secs(1)
    }
    /// Keep a paused game's driver lease alive without changing the desktop.
    pub(super) fn keep_alive(&mut self) -> Result<()> {
        if self.renewal_due(false) {
            self.maintain(false, None)?;
        }
        Ok(())
    }
    pub fn feed(&mut self) -> Result<()> {
        if self.renewal_due(true) {
            self.maintain(true, None)?;
        }
        Ok(())
    }
    /// The driver's status for this display: whether Windows assigned a swap
    /// chain, how many frames it composed, and its flag bits.
    pub fn status(&self) -> Result<rubylight_vdisplay_proto::control::MonitorStatus> {
        self.driver.query(self.id)
    }
    /// Whether Windows still shows the display on an active path. This is the
    /// CCD view the heartbeat checks, not the driver's swap-chain flag.
    pub fn active(&self) -> Result<bool> {
        let routes = self.routes()?;
        // SAFETY: Topology::shows supplies live source- and target-name
        // structures with matching header types and sizes.
        let device_info = |header: &mut DISPLAYCONFIG_DEVICE_INFO_HEADER| unsafe {
            DisplayConfigGetDeviceInfo(header)
        };
        Topology::query()?.shows(&routes, self.hotplug_monitor()?, device_info)
    }
    /// Forward the driver's queued log lines now, for a first-frame failure.
    pub fn drain_log(&self) {
        self.driver.drain_log();
    }
    pub(super) fn maintain(&mut self, recover: bool, checked: Option<Renewal>) -> Result<()> {
        let checked = checked.map(|check| self.accept(check)).transpose()?;
        let capture = || crate::display_arrangement::virtual_arrival(None);
        let fallback = if recover {
            self.last_feed = Instant::now();
            self.leave_d3d12(capture)?
        } else {
            None
        };
        let renewed = if let (Some(exists), None) = (checked, &fallback) {
            Ok(exists)
        } else {
            // A D3D12 fallback removed the monitor after the preflight.
            let check = self.check_lease(recover)()?;
            self.accept(check)
        };
        // SAFETY: Topology::shows supplies a live source- or target-name structure with a matching header type and size.
        let device_info = |header: &mut DISPLAYCONFIG_DEVICE_INFO_HEADER| unsafe {
            DisplayConfigGetDeviceInfo(header)
        };
        // Without a resolved display the lookups below report that.
        let routes = self.routes().unwrap_or_default();
        match heartbeat(
            renewed,
            recover,
            || {
                let topology = Topology::query()?;
                let shown = topology.shows(&routes, self.hotplug_monitor()?, device_info)?;
                if let Some(rotation) = topology.rotation_at(&routes).filter(|_| shown) {
                    self.rotation
                        .store(rotation, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(shown)
            },
            || {
                let path = &self.hotplug_monitor()?.monitor_device_path;
                Ok(listed_by_path(basic_monitors()?, path).is_some())
            },
            || Topology::query_all()?.shows(&routes, self.hotplug_monitor()?, device_info),
        )? {
            Heartbeat::Keep => return Ok(()),
            Heartbeat::Present => {
                self.drops.present();
                return Ok(());
            }
            Heartbeat::Relisted => {
                // Windows moved the active display to another adapter and
                // target, so its desktop name changed too. The name lookup
                // follows the device path and takes the new pair as the
                // display's routes; the guard then reapplies the stream's
                // layout and HDR on the new name. A GPU reset can move the
                // render GPU to a new LUID: ask for it again under that one.
                if self.refresh_render_adapter() {
                    apply_render_adapter(&self.driver, &self.options);
                }
                self.drops.present();
                self.generation = self.generation.wrapping_add(1);
                self.refresh_name()?;
                tracing::info!(output=%self.name, "owned virtual display moved to another adapter or target");
                return Ok(());
            }
            Heartbeat::SwitchOn => {
                // A live lease can be switched off by a Windows layout
                // recall. Activate that same target; creating its ID again
                // returns BUSY.
                // #334: the displays Windows has connected and shows while
                // this one is off. One query, and a failed one only logs None.
                let listed = Topology::query_all().map(|t| t.available_basic_monitors());
                let connected_now = listed.as_ref().ok().map(Vec::as_slice);
                if !self.drops.due(Instant::now(), connected_now) {
                    return Ok(());
                }
                let shown = connected_now.map(drops::shown_kinds);
                let connected: Option<Vec<_>> = listed
                    .as_ref()
                    .ok()
                    .map(|all| all.iter().map(|m| &m.device_id).collect());
                let active: Option<Vec<_>> = listed.as_ref().ok().map(|all| {
                    let shown = all.iter().filter(|m| !m.display_name.is_empty());
                    shown.map(|m| &m.device_id).collect()
                });
                let _arrival = fallback.map_or_else(capture, Ok)?;
                activate_target(&self.routes()?, Recall::Keep)?
                    .context("owned virtual display has no connected route yet")?;
                // Publish the change before the name lookup, which can lag
                // the switch. Once the display is on, later heartbeats find
                // it present, so a failed lookup must not leave the guard
                // unaware: it reapplies the stream's layout and HDR and
                // takes the display's new desktop name itself.
                self.generation = self.generation.wrapping_add(1);
                self.drops.switched_on();
                let physical_on = shown.map(|(physical, _)| physical);
                let virtual_on = shown.map(|(_, other)| other);
                tracing::info!(drop = self.drops.count, ?physical_on, ?virtual_on, waited = ?self.drops.wait(), monitor_arrived = self.drops.arrived, "the stream's display was switched off");
                self.refresh_name()?;
                tracing::info!(output=%self.name, ?active, ?connected, "owned virtual display reactivated");
                return Ok(());
            }
            Heartbeat::Recreate => {}
        }
        // Only a confirmed missing lease permits creation. Retain the
        // stream's descriptor and identity, never a recalled desktop mode.
        // A restarted driver has forgotten the render adapter, and the GPU
        // may be back under another LUID.
        self.refresh_render_adapter();
        let accepted = apply_render_adapter(&self.driver, &self.options);
        let swap_chain = SwapChain::choose(self.id, &self.driver, &self.options, accepted);
        let protection = match hotplug::Protection::capture() {
            Ok(protection) => protection,
            Err(error) => {
                tracing::warn!(
                    error = %format!("{error:#}"),
                    "could not snapshot monitor names during virtual display recovery; continuing with empty baseline"
                );
                hotplug::Protection::empty()
            }
        };
        // A new display list starts at the mode it is created with: keep the
        // stream's rate in it (`created`) as well as the mode the host applies
        // now, which a game or the user may have raised.
        let listed = butterpollo_media_policy::display_policy::advertised_virtual_rate(
            self.mode.2,
            self.options.mode_list_mhz,
        )
        .min(1_000_000);
        let recreated = (self.mode.0, self.mode.1, listed);
        // One this heartbeat removed ([`Self::leave_d3d12`]) can still be departing.
        let _arrival = fallback.map_or_else(capture, Ok)?;
        let response = retry_busy(
            || {
                self.driver.add_bytes(
                    &rubylight_vdd::add_request_with_options(
                        self.id,
                        recreated,
                        self.options.peak_nits,
                        self.options.hdr_volume,
                        swap_chain.asks(),
                    ),
                    self.options.other_screen((recreated.0, recreated.1)),
                    &self.options.own_sizes,
                )
            },
            DEPARTURE_WAIT,
        )?;
        Topology::layout_written();
        // A new display: its driver list starts again from the mode it is created with.
        let previous_offered = std::mem::replace(&mut self.offered, vec![recreated]);
        let previous_protection = self.startup_protection.replace(protection);
        let previous_route = self.driver_route;
        let previous_owned = rubylight_vdd::registered(self.registration);
        let previous_switched_on = self.switched_on;
        if let Err(error) = self.resolve(&response) {
            DisplayProvider::remove(&*self.driver, self.id);
            self.offered = previous_offered;
            self.startup_protection = previous_protection;
            self.driver_route = previous_route;
            self.registration =
                rubylight_vdd::rollback_registration(self.registration, previous_owned);
            self.switched_on = previous_switched_on;
            return Err(error);
        }
        self.swap_chain = swap_chain;
        self.swap_chain.created(self.id, self.registration);
        // Retain a resolved recovery even if protection needs a retry, so
        // Guard::feed still completes HDR/startup validation next time.
        ensure_applied_mode_offered(self);
        self.drops.present();
        self.generation = self.generation.wrapping_add(1);
        self.check_hotplug("recreated")?;
        tracing::info!(output=%self.name, "owned virtual display recovered");
        Ok(())
    }
}
impl VirtualDisplay {
    /// Resolves the render GPU again under its live LUID; whether it changed.
    fn refresh_render_adapter(&mut self) -> bool {
        let adapter = reresolve_render_adapter(
            self.options.render_adapter.clone(),
            self.options.render_resolver.as_ref(),
        );
        let changed = adapter != self.options.render_adapter;
        self.options.render_adapter = adapter;
        changed
    }
}
impl Drop for VirtualDisplay {
    fn drop(&mut self) {
        self.renewals = Default::default();
        Topology::with_removal(
            || crate::display_arrangement::virtual_arrival(None),
            || DisplayProvider::remove(&*self.driver, self.id),
        );
        rubylight_vdd::unregister_registration(self.registration);
        swap_chain::removed(self.registration);
    }
}

/// Whether the display was turned while no stream ran on it: it stood upright then (`held`), or
/// is new, and is turned `now`.
fn recalled_turn(held: u32, now: u32) -> bool {
    held == UPRIGHT && now != UPRIGHT
}

/// Decodes an `AddReply` from `result` and registers `session_id` in `rubylight_vdd`.
fn identity_for(session_id: u64, registration: &mut u64, result: &[u8]) -> Result<(LUID, u32)> {
    let reply = rubylight_vdisplay_proto::control::AddReply::decode(result)
        .map_err(|e| anyhow::anyhow!("invalid display driver reply: {e}"))?;
    let previous = *registration;
    *registration = rubylight_vdd::register(rubylight_vdd::Owned {
        session_id,
        adapter: (reply.adapter_luid_low, reply.adapter_luid_high),
        target: reply.target_id,
        wudf_pid: reply.wudf_pid,
        listed: None,
        registration: 0, // Assigned by register after this successful ADD.
    });
    rubylight_vdd::unregister_registration(previous);
    Ok((
        LUID {
            LowPart: reply.adapter_luid_low,
            HighPart: reply.adapter_luid_high,
        },
        reply.target_id,
    ))
}

/// Ensure a display created at a higher advertised refresh (`created.2`) also
/// offers its applied mode (`mode`, e.g. a non-standard configured rate like
/// 90 Hz / 75 Hz / 72 Hz / 144 Hz below `mode_list_mhz`) so Windows lists it
/// before `apply_mode`.
fn ensure_applied_mode_offered(display: &mut impl lease::SharedDisplay) -> bool {
    let (_, mode) = display.modes();
    if display.offered().contains(&mode) {
        return true;
    }
    // Only skip offering via whole-Hz GDI listing for integer rates: an integer
    // 60/120 Hz mode must not satisfy 59.94/119.88 Hz, and a GDI floor (59 Hz)
    // cannot distinguish exact fractional rates.
    if mode.2.is_multiple_of(1000) && lists_rate(&display.listed_rates(), mode.2) {
        display.offered().push(mode);
        return true;
    }
    if !display.offer_mode() {
        return false;
    }
    lease::record_offered(display, mode);
    wait_listed(
        || lists_rate(&display.listed_rates(), mode.2),
        MODE_LIST_WAIT,
    )
    .is_some()
}

#[cfg(test)]
mod tests;
