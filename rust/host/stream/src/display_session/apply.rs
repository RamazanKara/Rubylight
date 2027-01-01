//! Stream display preparation, Windows mode application, and desktop-refusal retry.
use super::lifecycle::{Ready, StreamPreparation};
use super::mode_report::ModeReport;
use super::policy::{
    client_display, display_ask, display_changes, display_is_fixed, frame_policy, inherited_layout,
    joined_hdr_mismatch, joined_hdr_request, joined_report, joining_physical_game, layout_owner,
    layout_reason, physical_output, profile_choice, stream_mode,
};
use super::scale::{
    holds_layout_while_paused, kept_scale, physical_calibration, physical_scale, render_scales,
    scale_setup, set_up_scale, stream_profile, virtual_display_size,
};
use super::screen_change::{admitted, free_size};
use super::turn::{PhysicalTurn, adjust_physical, plan_follow, plan_physical_turn};
use super::virtual_dd::{
    VirtualSelection, acquire_and_verify_layout, display_output_override, remembered_resolution,
    resolve_virtual_identity, select_virtual_mode, should_skip_hotplug_settle,
};
use super::window_target::{configured_window, configured_window_open};
use super::{AppliedMode, Prepared};
use crate::state::{Launch, Shared};
use anyhow::{Context, Result};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    beside::beside,
    display_session_machine::{DisplaySessionMachine, should_retry_desktop_refused},
    framegen::{Policy, Rate},
    rtsp::Negotiated,
};
use butterpollo_session::{session::Role, state::App};
use butterpollo_win_display::{
    display::{self, Guard},
    display_arrangement, hdr_profile,
};
use butterpollo_win_graphics::vulkan;
use butterpollo_win_io::limiter;
use std::{sync::Arc, time::Duration};

pub(super) fn applied_mode(output: &str) -> Result<AppliedMode> {
    let topology = display::Topology::query()?;
    let monitor = topology
        .monitors()
        .into_iter()
        .find(|m| m.matches(output))
        .context("selected display missing after preparation")?;
    let mode = display::mode(output)?;
    let refresh = topology.refresh(&monitor.device_id)?;
    Ok((
        mode.dmPelsWidth,
        mode.dmPelsHeight,
        refresh.0,
        monitor.hdr_enabled,
    ))
}

/// Log a layout that could not be put back once a monitor returned, and return what the
/// stream's card says about it.
pub(super) fn failed_wake_layout(error: anyhow::Error) -> String {
    let error = format!("{error:#}");
    tracing::warn!(error = %error, "laying out the stream around a monitor that returned failed");
    error
}

/// Whether a stream's end is still at work on the displays, though no stream or teardown
/// shows it any more: what reads or writes the layout outside a launch waits for that.
pub fn displays_settling() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if super::test_support::DISPLAYS_SETTLING.with(std::cell::Cell::get) {
        return true;
    }
    // The monitors' scales go back on a thread of their own.
    #[cfg(windows)]
    if butterpollo_win_display::display_recovery::restore_settling() {
        return true;
    }
    display_arrangement::wake_watch_settling()
}

/// Whether something of the displays that a stream's end could not put back is still on its way,
/// for a host at rest. What waits for a monitor that is off is not.
pub(crate) fn displays_going_back() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if super::test_support::DISPLAYS_GOING_BACK.with(std::cell::Cell::get) {
        return true;
    }
    #[cfg(windows)]
    return butterpollo_win_display::display_recovery::going_back();
    #[cfg(not(windows))]
    butterpollo_win_display::display_recovery::has_pending()
}

/// Every launch and re-prepare holds this: the end of the stream before it waits for
/// nothing, and what is left of that end stops ([`display_arrangement::WakeWatchOff`]).
pub(crate) fn hold_off_wake_watch() -> display_arrangement::WakeWatchOff {
    #[cfg(test)]
    super::tests::WAKE_WATCH_HOLDS.with(|holds| holds.set(holds.get() + 1));
    display_arrangement::hold_off_wake_watch()
}

/// Prepare a stream's display. While Windows shows the lock or sign-in
/// screen it allows display configuration only from that screen's desktop,
/// so the work moves there (issue #6). If the virtual display or its layout
/// still cannot be set up, the stream shows the physical display, as
/// Vibepollo does while Windows is locked. `stop` says that nobody needs the display any more.
pub fn prepare_stream(
    h: &Shared,
    launch: &Launch,
    stream: &Negotiated,
    config: &Config,
    stop: &Stop,
) -> Result<StreamPreparation> {
    prepare_for_launch(h, launch, stream, config, stop, &|| {})
}

pub(crate) fn prepare_for_launch(
    h: &Shared,
    launch: &Launch,
    stream: &Negotiated,
    config: &Config,
    stop: &Stop,
    before_display_change: &(dyn Fn() + Sync),
) -> Result<StreamPreparation> {
    let _wake_watch = hold_off_wake_watch();
    // No GPU device may be older than the display this makes, not even an earlier launch's.
    // `create_display` waits for those that are still in the driver.
    butterpollo_win_graphics::capture::prepared::release();
    #[cfg(target_os = "linux")]
    if crate::gamescope::held(launch) {
        return Ready::game_target(
            h,
            stream,
            config,
            butterpollo_win_io::process::gamescope::OUTPUT.into(),
            None,
            launch.warnings.clone(),
        );
    }
    if let Some(target) = configured_window(config)? {
        configured_window_open(&target)?;
        tracing::info!(target = %target, "streaming the configured window");
        let name = target.to_string();
        return Ready::window(
            h,
            stream,
            config,
            name.clone(),
            Box::new(move |_, _| configured_window_open(&target).map(|()| name.clone())),
            launch.warnings.clone(),
        );
    }
    let prepare = |physical_only: bool| {
        butterpollo_win_io::input::on_input_desktop(|| {
            Ready::prepare(Prepared::create(
                h,
                launch,
                stream,
                config,
                physical_only,
                stop,
                before_display_change,
            )?)
        })
    };
    let prepared = retry_refused_layout(|| prepare(false));
    match prepared {
        Err(error) if !stop() && butterpollo_win_io::input::secure_desktop_shown() => {
            tracing::warn!(error = %format!("{error:#}"), "stream display could not be prepared while Windows is locked; trying the physical display");
            prepare(true).map_err(|fallback| {
                tracing::warn!(error = %format!("{fallback:#}"), "physical display could not be prepared either");
                error
            })
        }
        result => result,
    }
}

/// How long a launch waits before preparing its display again after Windows
/// refused the layout to this desktop.
const DESKTOP_REFUSED_RETRY: Duration = Duration::from_secs(2);

/// Runs `attempt`, and once more after `wait` when Windows `refused` the layout to this
/// desktop while no lock or sign-in screen is shown (`secure`).
pub(super) fn retry_refused<T>(
    mut attempt: impl FnMut() -> Result<T>,
    refused: impl Fn(&anyhow::Error) -> bool,
    secure: impl Fn() -> bool,
    wait: impl FnOnce(),
) -> Result<T> {
    match attempt() {
        Err(error) if should_retry_desktop_refused(refused(&error), secure()) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                input_desktop = ?butterpollo_win_io::input::input_desktop_name(),
                "Windows refused the stream display's layout to this desktop; trying again"
            );
            wait();
            attempt()
        }
        result => result,
    }
}

/// [`retry_refused`] with Windows' own answers and [`DESKTOP_REFUSED_RETRY`]: a launch's
/// display and a kept display's resume alike.
pub(super) fn retry_refused_layout<T>(attempt: impl FnMut() -> Result<T>) -> Result<T> {
    retry_refused(
        attempt,
        butterpollo_win_io::input::desktop_refused,
        butterpollo_win_io::input::secure_desktop_shown,
        || std::thread::sleep(DESKTOP_REFUSED_RETRY),
    )
}

/// Disconnects a remote monitor this launch connected, unless the launch keeps it.
struct RemoteMonitorRollback<'a> {
    host: &'a Shared,
    client: &'a str,
    armed: bool,
}
impl Drop for RemoteMonitorRollback<'_> {
    fn drop(&mut self) {
        if self.armed {
            crate::remote_display::disconnect(self.host, Some(self.client));
        }
    }
}

/// Whether the launch or the stream a display is prepared for has ended.
pub type Stop<'a> = dyn Fn() -> bool + Sync + 'a;

/// Whether preparing this stream makes a display arrive: a virtual one, a remote monitor, or a
/// physical one that is off (`switches_on`). A stream that joins a display makes none.
fn display_arrives(
    virtual_mode: bool,
    remote: bool,
    joined: bool,
    switches_on: impl FnOnce() -> bool,
) -> bool {
    !joined && (virtual_mode || remote || switches_on())
}

impl Prepared {
    pub(super) fn create(
        h: &Shared,
        launch: &Launch,
        stream: &Negotiated,
        config: &Config,
        physical_only: bool,
        stop: &Stop,
        before_display_change: &dyn Fn(),
    ) -> Result<(Self, limiter::Lease)> {
        butterpollo_win_io::wake::wake_console_if_idle("launch");
        let guest_room = launch.is_guest_room();
        let app = crate::stream::launch_app(h, launch);
        let output_override = display_output_override(launch, app.as_ref());
        let output = physical_output(h, launch, config, output_override);
        let client_display = client_display(launch);
        let background = butterpollo_session::background::enabled(config);
        let joining_physical =
            guest_room || joining_physical_game(h, launch, app.as_ref(), background);
        let selection = select_virtual_mode(
            h,
            launch,
            app.as_ref(),
            config,
            client_display,
            background,
            output_override,
            &output,
            physical_only,
            joining_physical || display_is_fixed(background),
        )?;
        let virtual_mode = selection.virtual_mode;
        if virtual_mode {
            h.refresh_vdisplay_capabilities();
        }
        let (mut framegen, device_mode) =
            frame_policy(app.as_ref(), launch, stream, config, virtual_mode)?;
        if guest_room {
            framegen.enabled = false;
        } else {
            crate::host_warnings::games_uncapped(&h.warnings, &framegen);
        }
        // The limiter and the display need nothing from each other, and either can take most of a
        // second. Windows can hand off the lease while RTSS finishes. Game commands
        // wait for it after GPU and sound preparation, and any early return drops it.
        let policy = framegen.clone();
        let ((prepared, mut remote_rollback), limiter) = beside(
            "frame-limiter",
            || {
                #[cfg(windows)]
                if launch.role == Role::Stream
                    && launch.preparing.load(std::sync::atomic::Ordering::Acquire)
                {
                    return limiter::Lease::begin(
                        &h.directory,
                        config,
                        &policy,
                        Some(launch.timeline.clone()),
                    );
                }
                launch.timeline.step("frame limiter", || {
                    limiter::Lease::acquire(&h.directory, config, &policy)
                })
            },
            || {
                Self::create_display(
                    h,
                    launch,
                    stream,
                    config,
                    &app,
                    &selection,
                    joining_physical,
                    (framegen, device_mode),
                    before_display_change,
                    stop,
                )
            },
        )?;
        // Only now: a limiter that failed takes a new remote monitor away with the display.
        remote_rollback.armed = false;
        Ok((prepared, limiter))
    }

    /// The display of [`Self::create`], once which display and which frame policy are decided.
    #[allow(
        clippy::too_many_arguments,
        reason = "what `create` decided before the limiter and the display part"
    )]
    fn create_display<'a>(
        h: &'a Shared,
        launch: &'a Launch,
        stream: &Negotiated,
        config: &Config,
        app: &Option<App>,
        selection: &VirtualSelection<'_>,
        joining_physical: bool,
        (framegen, device_mode): (Policy, Option<super::DeviceMode>),
        before_display_change: &dyn Fn(),
        stop: &Stop,
    ) -> Result<(Self, RemoteMonitorRollback<'a>)> {
        let output_override = display_output_override(launch, app.as_ref());
        let client_display = client_display(launch);
        let background = butterpollo_session::background::enabled(config);
        let virtual_mode = selection.virtual_mode;
        let output = selection.output.as_str();
        let vulkan = if stream.hdr && config.boolean("vulkan_hdr_layer", true) {
            Some(vulkan::Lease::acquire()?)
        } else {
            None
        };
        let vid = resolve_virtual_identity(
            h,
            launch,
            app.as_ref(),
            config,
            virtual_mode,
            selection.mode,
        )?;
        let joined_mode = vid.joined_mode;
        let shares = vid.shares;
        let shared_id = vid.shared_id;
        let (client_scale, app_scale) = render_scales(launch, app.as_ref());
        let (display_width, display_height) = stream.display_size();
        let (render_width, render_height) =
            butterpollo_media_policy::display_policy::render_dimensions(
                display_width,
                display_height,
                client_scale,
                app_scale,
            );
        let joined_any = joined_mode.is_some() || joining_physical;
        // A Mac's own screen keeps its mode, and every capture of it chooses HDR for itself.
        let keeps_physical = joining_physical
            || display_is_fixed(background)
            || (cfg!(target_os = "macos") && !virtual_mode);
        let mut request = butterpollo_media_policy::display_policy::display_request_rate(
            config,
            render_width,
            render_height,
            framegen.display_rate,
            stream.hdr,
            virtual_mode,
        )?;
        if keeps_physical {
            request.resolution = None;
            request.refresh = None;
            request.hdr = None;
            request.prefer_highest = false;
        } else if let Some((width, height, _)) = device_mode
            && (virtual_mode || config.get("dd_configuration_option", "verify_only") != "disabled")
        {
            request.resolution = Some((width, height));
            request.refresh = Some(framegen.display_rate.0);
            request.prefer_highest = false;
        }
        let (remember, saved_res) =
            remembered_resolution(launch, virtual_mode, shares, device_mode.is_some());
        if let Some(resolution) = saved_res {
            request.resolution = Some(resolution);
        }
        // A mode or HDR change can briefly remove the same HDMI endpoint
        // as an exclusive layout. Use the final request, including overrides.
        if !display_is_fixed(background)
            && super::virtual_dd::may_disconnect_audio(
                launch,
                app.as_ref(),
                config,
                client_display,
                virtual_mode,
                &request,
            )
        {
            before_display_change();
        }
        // Device enumeration may have taken a while. Honour a cancellation
        // before any remote, virtual or physical screen can change.
        if stop() {
            anyhow::bail!(crate::process::LAUNCH_STOPPED);
        }
        let (width, height) = if virtual_mode {
            virtual_display_size(
                config,
                request.resolution.unwrap_or((render_width, render_height)),
                (display_width, display_height),
            )
        } else {
            (display_width, display_height)
        };
        let own_rate = if virtual_mode {
            Rate(request.refresh.unwrap_or(framegen.display_rate.0))
        } else {
            framegen.display_rate
        };
        let ((width, height), rate, display_hdr) =
            display_ask(joined_mode, (width, height), own_rate, request.hdr);
        #[cfg(target_os = "macos")]
        if virtual_mode && joined_mode.is_none() && launch.role == Role::Stream {
            let client = &launch.client.uuid;
            let hdr = display_hdr == Some(true);
            super::mac_release::before_create(h, &shared_id, client, (width, height), hdr, stop)?;
        }
        let activates = !virtual_mode
            && !keeps_physical
            && launch.role != Role::RemoteMonitor
            && matches!(
                config.get("dd_configuration_option", "verify_only"),
                "ensure_active" | "ensure_primary" | "ensure_only_display"
            );
        crate::stream::first_picture::wait_for_older_devices(
            launch,
            || {
                let remote = launch.role == Role::RemoteMonitor;
                display_arrives(virtual_mode, remote, joined_any, || {
                    activates && display_arrangement::Activation::switches_on(output)
                })
            },
            stop,
        )?;
        // Both screens of a foldable, on a display that is this stream's alone.
        let own_display = virtual_mode && !selection.headless_fallback && !joined_any && !shares;
        let screens = own_display
            .then(|| admitted(launch, app.as_ref(), config, (width, height)))
            .flatten();
        let remote_before = if launch.role == Role::RemoteMonitor {
            display::Snapshot::capture()
                .inspect_err(|error| {
                    tracing::warn!(error = %format!("{error:#}"), "display layout before the remote monitor could not be read")
                })
                .ok()
        } else {
            None
        };
        let (retained, created_remote) = if launch.role == Role::RemoteMonitor {
            let (lease, created) = crate::remote_display::activate(
                h,
                &launch.client.uuid,
                stream,
                stream.hdr && !butterpollo_media_policy::nvidia_enhance::rtx_hdr_runs(config),
                &launch.warnings,
            )?;
            (Some(lease), created)
        } else {
            (None, false)
        };
        let remote_rollback = RemoteMonitorRollback {
            host: h,
            client: &launch.client.uuid,
            armed: created_remote,
        };
        let activation = if activates {
            display_arrangement::Activation::acquire(output)?
        } else {
            None
        };
        let physical = !virtual_mode && retained.is_none();
        let alone = retained.is_none() && !joined_any && !keeps_physical;
        let follow = plan_follow(config.dd_rotation_option(), alone, virtual_mode, || {
            // A foldable's two screens have a path of their own.
            height > width
                && !shares
                && screens.is_none()
                && free_size(launch, app.as_ref(), config, (width, height))
        });
        let turn = if physical && !keeps_physical {
            plan_physical_turn(
                config,
                (display_width, display_height),
                request.resolution,
                || display::stream_display_rotation(output),
            )?
        } else {
            PhysicalTurn {
                before: request.resolution,
                after: request.resolution,
                ..Default::default()
            }
        };
        if request.prefer_highest && physical && !keeps_physical {
            request.refresh = Some(display::highest_refresh(output, turn.before)?.0);
        }
        let hdr_volume = crate::stream::effective_hdr_calibration(launch, config);
        #[cfg(target_os = "macos")]
        let mac_scale = |virtual_layout| {
            scale_setup(
                config,
                launch.options.display.scale.as_ref(),
                virtual_layout,
                false,
                || Ok(500),
            )?
            .on_a_mac((width, height))
        };
        let virtual_options = display::VirtualOptions {
            peak_nits: hdr_volume.map_or_else(
                || config.integer("hdr_peak_brightness", 1000).clamp(400, 2000) as u32,
                |volume| u32::from(volume.peak_nits),
            ),
            hdr_volume,
            render_adapter: if virtual_mode {
                crate::win_bridge::configured_render_adapter(config)
            } else {
                None
            },
            render_resolver: virtual_mode
                .then(|| crate::win_bridge::render_resolver(config, Some(launch.warnings.clone()))),
            joins: joined_mode.is_some(),
            mode_list_mhz: stream.fps_millihz(),
            #[cfg(target_os = "macos")]
            dense: mac_scale(virtual_mode)?.scale == 200,
            #[cfg(target_os = "macos")]
            relaunch_client: (virtual_mode
                && launch.role == Role::Stream
                && !joined_any
                && !background
                && !super::mac_release::game_keeps(h, &shared_id))
            .then(|| launch.client.uuid.clone()),
            #[cfg(target_os = "macos")]
            device: Some(launch.client.uuid.clone()),
            skip_hotplug_settle: should_skip_hotplug_settle(
                virtual_mode,
                retained.is_some(),
                joined_any,
                display_arrangement::has_active_lease(),
                launch,
                app.as_ref(),
                config,
                client_display,
            ),
            #[cfg(windows)]
            swap_chain: crate::win_bridge::swap_chain_options(config),
            #[cfg(windows)]
            own_sizes: crate::win_bridge::own_sizes(config),
            screens,
        };
        let original = if virtual_mode && retained.is_none() && launch.role == Role::Stream {
            display::Snapshot::capture()
                .inspect_err(|error| {
                    tracing::warn!(error = %format!("{error:#}"), "display layout before the virtual display could not be read")
                })
                .ok()
        } else {
            None
        };
        let mut display = if retained.is_none() {
            #[cfg(windows)]
            let _arrival = virtual_mode
                .then(|| display_arrangement::virtual_arrival(original.as_ref()))
                .transpose()?;
            Some(Guard::new_virtual_options(
                output,
                virtual_mode,
                &shared_id,
                width,
                height,
                rate,
                display_hdr,
                turn.before,
                request.refresh.map(Rate),
                &virtual_options,
            )?)
        } else {
            None
        };
        let attached_existing = display.as_ref().is_some_and(Guard::attached_existing);
        // An older driver made it with one size.
        let screens =
            screens.filter(|&sizes| display.as_ref().is_some_and(|d| d.lists_both(sizes)));
        let leaves_display = joined_any || attached_existing;
        let changes = display_changes(
            leaves_display,
            stream.hdr,
            virtual_mode || retained.is_some(),
        );
        // When client HDR calibration (`hdr_volume`) is active, CTA-861.3 EDID already carries
        // the client's luminance volume; skip installing an MHC2 `hdr_profile` lease that would
        // silently override the EDID luminance in DXGI (`IDXGIOutput6::GetDesc1`).
        let recovery_profile = if hdr_volume.is_some() {
            None
        } else {
            stream_profile(
                changes.hdr_profile,
                launch
                    .client
                    .extra
                    .get("hdr_profile")
                    .and_then(serde_json::Value::as_str),
                virtual_mode
                    && retained.is_none()
                    && !attached_existing
                    && config.boolean("virtual_display_hdr_calibration", false),
                physical_calibration,
            )
        };
        if physical
            && !keeps_physical
            && let Some(guard) = display.as_mut()
        {
            adjust_physical(guard, turn.degrees, physical_scale(&launch.client))?;
        }
        let output = retained
            .as_ref()
            .map(|d| d.current_output())
            .or_else(|| display.as_ref().map(|d| d.output.clone()))
            .context("display lease unavailable")?;
        let virtual_layout = virtual_mode || retained.is_some();
        #[cfg(target_os = "macos")]
        let setup = mac_scale(changes.scale)?;
        #[cfg(not(target_os = "macos"))]
        let setup = scale_setup(
            config,
            launch.options.display.scale.as_ref(),
            changes.scale,
            remember && display.is_some(),
            || display::largest_scale(&output),
        )?;
        let remembered = kept_scale(remember, &launch.client.extra);
        let (scale, scale_baseline, warning) = setup.finish(set_up_scale(
            &output,
            setup.scale,
            setup.requested,
            remembered,
            (width, height),
            setup.learns,
            display::virtual_scale,
            display::output_scale,
        ))?;
        match warning {
            Some(warning) => launch.warnings.set("display_scale", warning),
            None => launch.warnings.clear("display_scale"),
        }
        let before_stream = super::virtual_dd::before_stream_nodes(
            original.as_ref(),
            remote_before.as_ref(),
            created_remote,
            &output,
        );
        let layout = acquire_and_verify_layout(
            h,
            launch,
            app.as_ref(),
            config,
            client_display,
            virtual_mode,
            virtual_layout,
            &output,
            display.as_ref(),
            changes.mode,
            original,
            before_stream,
        )?;
        let in_force = layout
            .arrangement
            .as_ref()
            .map(display_arrangement::Lease::arrangement);
        tracing::info!(
            client = %launch.client.name,
            role = ?launch.role,
            client_virtual_display = ?selection.client_virtual,
            client_display = ?client_display,
            virtual_display_mode = selection.mode,
            output_override = ?output_override,
            virtual_display = virtual_mode,
            output = %output,
            layout = layout.selection,
            layout_reason = layout_reason(layout.monitors_kept, layout.configured).as_deref(),
            arrangement = ?layout.parsed,
            requested_refresh_millihz = request.refresh.or(virtual_mode.then_some(rate.0)),
            limiter_rate = %framegen.rate,
            limiter_enabled = framegen.enabled,
            "stream display selection"
        );
        let requested = if leaves_display {
            joined_report(
                own_rate,
                joined_hdr_request(config, virtual_mode, stream.hdr, request.hdr),
            )
        } else if virtual_mode {
            (
                Some((width, height)),
                request.refresh.map(|_| rate.0),
                request.hdr,
            )
        } else {
            (turn.after, request.refresh, request.hdr)
        };
        let mut mode_report =
            ModeReport::new(launch.warnings.clone(), requested, stream.fps_millihz())
                .asked_hdr(request.hdr);
        mode_report.unrepaired_at_start(
            layout
                .arrangement
                .as_ref()
                .and_then(|lease| lease.repair_failure()),
        );
        if virtual_mode && shares {
            mode_report = mode_report.shared();
        }
        #[cfg(target_os = "linux")]
        if virtual_mode {
            mode_report = mode_report
                .one_rate(butterpollo_win_display::display::virtual_display_only_refresh());
        }
        #[cfg(windows)]
        mode_report.swap_chain(match &retained {
            Some(retained) => retained.swap_chain(),
            None => display.as_ref().and_then(Guard::swap_chain),
        });
        let applied = applied_mode(&output);
        if let Some(wanted) = joined_hdr_mismatch(
            leaves_display,
            requested.2,
            applied.as_ref().ok().map(|actual| actual.3),
        ) {
            tracing::warn!(
                client = %launch.client.name,
                output = %output,
                wanted,
                "this stream joined an existing display whose HDR stays as it is: an HDR stream carries the SDR picture without highlights, an SDR stream the HDR picture limited to SDR"
            );
        }
        mode_report.publish(applied);
        let revision = retained.as_ref().map_or(0, |r| r.capture_target().1);
        let owns_display = display.is_some();
        let exclusive = layout
            .arrangement
            .as_ref()
            .is_some_and(display_arrangement::Lease::exclusive);
        let hold_layout_while_paused = holds_layout_while_paused(config, exclusive);
        #[cfg(target_os = "macos")]
        let pause = super::pause::Pause::new(config, exclusive);
        let recovery_dimensions = display
            .as_ref()
            .filter(|d| d.attached_existing())
            .and_then(Guard::virtual_current_size)
            .unwrap_or((width, height));
        // Assemble `Prepared` before acquiring the HDR profile so an ICC failure
        // runs `Prepared::drop` (`lease.end((display, activation, golden))`)
        // instead of unwinding locals in reverse declaration order (T2-1).
        let mut prepared = Self {
            display,
            output,
            framegen,
            _arrangement: layout.arrangement,
            _activation: activation,
            #[cfg(target_os = "macos")]
            pause,
            _profile: None,
            _retained: retained,
            _vulkan: vulkan,
            mode: stream_mode(stream),
            display_hdr: butterpollo_media_policy::display_policy::requested_display_hdr(
                config,
                stream.hdr,
                virtual_mode,
            ),
            layout_owner: layout_owner(
                launch,
                virtual_mode && !background && client_display.is_none() && layout.learnable,
                layout.monitors_kept,
                layout.parsed,
                in_force,
            ),
            client_display,
            launch_options: super::lifecycle::display_options(launch),
            virtual_layout: virtual_layout.then(|| layout.selection.to_owned()),
            inherited_layout: virtual_layout
                .then(|| inherited_layout(config, app.as_ref()).to_owned()),
            resolution_owner: (remember && owns_display).then(|| launch.client.uuid.clone()),
            scale_baseline,
            follow,
            screens,
            identity: (virtual_mode && owns_display).then(|| shared_id.clone()),
            joined: joined_any,
            launch_monitor: selection.launch_monitor.clone(),
            #[cfg(any(test, feature = "test-support"))]
            layout_snapshot: None,
            #[cfg(test)]
            size_snapshot: None,
            #[cfg(test)]
            scale_snapshot: None,
            #[cfg(test)]
            scales_set: std::sync::Mutex::new(Vec::new()),
            revision,
            machine: DisplaySessionMachine::launch(
                std::time::Instant::now(),
                display_arrangement::departures(),
                display_arrangement::wake_layouts(),
                layout.start_primary_mismatch,
                hold_layout_while_paused,
            ),
            mode_report,
            recovery_scale: scale,
            recovery_dimensions,
            recovery_profile,
            virtual_mode,
            headless_fallback: selection.headless_fallback,
            profile_choice: profile_choice(launch),
            host: Arc::downgrade(h),
        };
        prepared._profile = prepared
            .recovery_profile
            .as_ref()
            .map(|p| hdr_profile::Lease::acquire(&prepared.output, p))
            .transpose()?;
        Ok((prepared, remote_rollback))
    }
}

#[cfg(test)]
mod tests {
    use super::display_arrives;

    #[test]
    fn only_a_display_that_arrives_waits_for_older_devices() {
        let (on, off) = (|| false, || true);
        assert!(display_arrives(true, false, false, on));
        assert!(display_arrives(false, true, false, on));
        assert!(display_arrives(false, false, false, off));
        assert!(!display_arrives(false, false, false, on));
        assert!(!display_arrives(true, false, true, off));
    }

    #[test]
    fn hdmi_snapshot_runs_before_display_changes_on_the_launch_path() {
        use super::*;
        use std::cell::Cell;

        let fixture = crate::state::test_support::Fixture::new();
        let launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        let stream = Negotiated {
            width: 3840,
            height: 2160,
            fps: 120,
            hdr: true,
            ..Default::default()
        };
        for (physical, layout, virtual_mode, expected) in [
            // A Mac leaves its own screen as it is.
            (
                "verify_only",
                "extended",
                false,
                i32::from(!cfg!(target_os = "macos")),
            ),
            ("disabled", "extended", false, 0),
            ("disabled", "exclusive", true, 1),
            ("disabled", "extended", true, 0),
        ] {
            let config = Config::parse(&format!(
                "dd_configuration_option={physical}\nvirtual_display_layout={layout}\nvulkan_hdr_layer=false"
            )).unwrap();
            let selection = VirtualSelection {
                mode: "per_client",
                client_virtual: None,
                virtual_mode,
                headless_fallback: false,
                output: String::new(),
                launch_monitor: Default::default(),
            };
            let snapshots = Cell::new(0);
            let result = Prepared::create_display(
                &fixture.host,
                &launch,
                &stream,
                &config,
                &None,
                &selection,
                false,
                frame_policy(None, &launch, &stream, &config, virtual_mode).unwrap(),
                &|| snapshots.set(snapshots.get() + 1),
                // Stop at the boundary, before any OS display call.
                &|| true,
            );
            assert_eq!(
                result.err().unwrap().to_string(),
                crate::process::LAUNCH_STOPPED
            );
            assert_eq!(
                snapshots.get(),
                expected,
                "{physical} / {layout} / virtual={virtual_mode}"
            );
        }
    }

    #[test]
    fn older_devices_go_before_any_way_a_display_arrives() {
        let source = include_str!("apply.rs").replace("\r\n", "\n");
        let source = &source[..source.find("#[cfg(test)]\nmod tests").unwrap()];
        let released = source.find("prepared::release();").unwrap();
        assert!(released < source.find("Prepared::create(\n").unwrap());
        let create = &source[source.find("fn create_display<'a>(").unwrap()..];
        let waits = create.find("wait_for_older_devices(\n").unwrap();
        for makes in [
            "remote_display::activate(",
            "Activation::acquire(",
            "Guard::new_virtual_options(",
        ] {
            assert!(waits < create.find(makes).unwrap(), "{makes}");
        }
    }
}
