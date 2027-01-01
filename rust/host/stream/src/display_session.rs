//! Prepare display and game integrations before running application commands.
//! The same leases move from an authorized pending launch into its transport.
use crate::state::Shared;
use butterpollo_media_policy::{
    display_policy::HostDisplay,
    display_session_machine::DisplaySessionMachine,
    framegen::{Policy, Rate},
};
use butterpollo_win_display::{
    display::{Guard, Retained},
    display_arrangement, hdr_profile,
};
use butterpollo_win_graphics::vulkan;
use std::sync::Arc;

mod apply;
mod baseline;
#[cfg(windows)]
pub(crate) mod game_windows;
pub mod launch_monitor;
mod lifecycle;
#[cfg(any(test, target_os = "macos"))]
mod mac_release;
mod mode_report;
mod monitor_override;
#[cfg(any(test, target_os = "macos"))]
mod pause;
mod policy;
mod remembered;
mod restore;
mod scale;
mod screen_change;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
pub(crate) mod tests;
mod turn;
mod virtual_dd;
mod window_target;
pub(crate) use window_target::{same_window, window_capture};

/// How often the PC resumed from sleep while the host ran: Windows puts its displays back then.
#[cfg(windows)]
static PC_RESUMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(windows)]
pub(crate) fn pc_resumed() {
    PC_RESUMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
#[cfg(windows)]
fn pc_resumes() -> u64 {
    PC_RESUMES.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) use apply::displays_going_back;
pub use apply::{Stop, displays_settling, prepare_stream};
pub(crate) use apply::{hold_off_wake_watch, prepare_for_launch};
pub use lifecycle::{PlayersMonitor, Ready, StreamPreparation, retime};
use mode_report::ModeReport;
pub use monitor_override::MonitorOverride;
#[cfg(test)]
use policy::joined_report;
pub(crate) use policy::{
    BROWSER_ON_THIS_PC, REMEMBERED_RESOLUTION, REMEMBERED_SCALE, display_of_new_owner,
    frame_policy, launch_display_layout, legacy_host_layout, legacy_layout_notice,
    migrate_legacy_extended_layouts, record_game_display, take_retained_display,
    virtual_display_mode,
};
pub use policy::{LEARNED_OVER, RESUMES_GAME, SET_BY_USER, client_display};
#[cfg(test)]
pub(crate) use policy::{browser_keeps_monitors, virtual_display_layout};
pub(crate) use screen_change::ScreenSlot;
pub use screen_change::{launch_offers_screens, offered_screens};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{DISPLAYS_GOING_BACK, DISPLAYS_SETTLING};
use turn::Follow;

/// Resolution, refresh in millihertz and HDR a stream asked its display for.
type RequestedMode = butterpollo_media_policy::display_session_machine::RequestedMode;
/// Resolution, refresh in millihertz and HDR a display shows.
type AppliedMode = (u32, u32, u32, bool);
/// The resolution a stream set on its virtual display, and the one Windows shows.
type SizeChange = ((u32, u32), (u32, u32));
/// A device's own display mode (`display_mode`): width, height and refresh.
type DeviceMode = (u32, u32, Rate);

pub struct Prepared {
    pub display: Option<Guard>,
    pub output: String,
    pub framegen: Policy,
    // Restore topology while the selected monitor still exists, then remove it.
    _arrangement: Option<display_arrangement::Lease>,
    _activation: Option<display_arrangement::Activation>,
    #[cfg(target_os = "macos")]
    pause: pause::Pause,
    _profile: Option<hdr_profile::Lease>,
    _retained: Option<Arc<Retained>>,
    _vulkan: Option<vulkan::Lease>,
    mode: (u32, u32, u32, bool, bool),
    /// Desired Windows display HDR state (`display_policy::requested_display_hdr`) when
    /// this display was prepared, so resume checks detect SDR<->HDR shifts (e.g. RTX HDR).
    display_hdr: Option<bool>,
    client_display: Option<HostDisplay>,
    /// What else its launch asked of the display ([`lifecycle::display_options`]).
    launch_options: crate::nvhttp::Args,
    virtual_layout: Option<String>,
    /// The device whose stream this is, when it keeps a layout the user chose
    /// during the stream: a stream on its own virtual display whose client did
    /// not choose the layout itself.
    layout_owner: Option<String>,
    /// The app or host layout a layout learned for the device replaces.
    inherited_layout: Option<String>,
    /// The device that keeps the resolution the user chose during the stream
    /// (`remember_display_mode`): a stream on its own virtual display without
    /// a display mode of its own.
    resolution_owner: Option<String>,
    /// The scale the display showed once the stream set up, when the device keeps the scale
    /// the user picks (`remember_display_mode` and no configured scale).
    scale_baseline: Option<u32>,
    /// How the stream's own display follows a stream that turns, if it does.
    follow: Option<Follow>,
    /// Both screens of a foldable, when its own virtual display lists both sizes.
    screens: Option<[(u32, u32); 2]>,
    /// The identity of the virtual display it holds, by which streams lease it.
    identity: Option<String>,
    /// That display is a running game's, which this stream joined: it takes the
    /// display as it is, and never changes its mode, HDR or scale.
    joined: bool,
    /// The monitor its launch named, which a later launch has to name too to take the display.
    launch_monitor: butterpollo_media_policy::launch_monitor::Prepared,
    /// A topology fixture keeps lifecycle tests independent of the real desktop.
    #[cfg(any(test, feature = "test-support"))]
    layout_snapshot: Option<Vec<(String, bool)>>,
    /// The resolution the stream set and the one shown, for lifecycle tests.
    #[cfg(test)]
    size_snapshot: Option<SizeChange>,
    /// The scale the display shows, for lifecycle tests.
    #[cfg(test)]
    scale_snapshot: Option<u32>,
    /// The scales put back on the display, for lifecycle tests.
    #[cfg(test)]
    scales_set: std::sync::Mutex<Vec<i64>>,
    revision: u64,
    /// Pure display session lifecycle state machine (recovery, layout/primary watches,
    /// departure/wake epochs, pause/resume transitions).
    machine: DisplaySessionMachine,
    mode_report: ModeReport,
    recovery_scale: i64,
    recovery_dimensions: (u32, u32),
    recovery_profile: Option<String>,
    /// The stream uses a virtual display, as its frame policy was resolved for.
    virtual_mode: bool,
    /// The virtual display was enabled only because the host had no active display
    /// (headless fallback despite `virtual_display_mode = disabled` or `hostDisplay = physical`).
    headless_fallback: bool,
    /// The HDR profile the device had chosen (`hdr_profile`), which a resume compares.
    profile_choice: Option<String>,
    host: std::sync::Weak<crate::state::Host>,
}

impl Prepared {
    /// Nothing prepared: a stream of `output` that holds no display, layout,
    /// profile or lease.
    fn bare(
        h: &Shared,
        output: String,
        framegen: Policy,
        mode: (u32, u32, u32, bool, bool),
        display_hdr: Option<bool>,
        mode_report: ModeReport,
    ) -> Self {
        Self {
            display: None,
            output,
            framegen,
            _arrangement: None,
            _activation: None,
            #[cfg(target_os = "macos")]
            pause: Default::default(),
            _profile: None,
            _retained: None,
            _vulkan: None,
            mode,
            display_hdr,
            client_display: None,
            launch_options: Default::default(),
            virtual_layout: None,
            layout_owner: None,
            inherited_layout: None,
            resolution_owner: None,
            scale_baseline: None,
            follow: None,
            screens: None,
            identity: None,
            joined: false,
            launch_monitor: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            layout_snapshot: None,
            #[cfg(test)]
            size_snapshot: None,
            #[cfg(test)]
            scale_snapshot: None,
            #[cfg(test)]
            scales_set: std::sync::Mutex::new(Vec::new()),
            revision: 0,
            // A game window holds no layout to keep while paused.
            machine: DisplaySessionMachine::launch(
                std::time::Instant::now(),
                display_arrangement::departures(),
                display_arrangement::wake_layouts(),
                false,
                false,
            ),
            mode_report,
            recovery_scale: 0,
            recovery_dimensions: (mode.0, mode.1),
            recovery_profile: None,
            virtual_mode: false,
            headless_fallback: false,
            profile_choice: None,
            host: Arc::downgrade(h),
        }
    }

    fn capture_target(&self) -> (String, u64) {
        self._retained.as_ref().map_or_else(
            || (self.output.clone(), self.revision),
            |display| display.capture_target(),
        )
    }
}

#[cfg(target_os = "linux")]
fn has_preparation(
    app: &butterpollo_session::state::App,
    config: &butterpollo_config::config::Config,
) -> bool {
    app.prep.iter().any(|cmd| !cmd.r#do.is_empty())
        || (!crate::process::app_bool(app, "exclude-global-prep-cmd", false)
            && config.get("global_prep_cmd", "[]").trim() != "[]")
}

/// Linux preparation commands may create the very connector we are about to
/// select. Keep the ordinary order for virtual displays and private sessions.
#[cfg(target_os = "linux")]
pub(crate) fn command_output(
    h: &Shared,
    launch: &mut crate::state::Launch,
    app: &butterpollo_session::state::App,
    resume: bool,
) -> anyhow::Result<Option<String>> {
    command_output_with(
        h,
        launch,
        app,
        resume,
        butterpollo_win_display::display::ensure_virtual_display_available,
        |output| {
            butterpollo_win_display::display::off_before_commands(output, || h.launch_stopped())
        },
    )
}

#[cfg(target_os = "linux")]
fn command_output_with(
    h: &Shared,
    launch: &mut crate::state::Launch,
    app: &butterpollo_session::state::App,
    resume: bool,
    available: impl FnOnce() -> bool,
    off: impl FnOnce(&str) -> bool,
) -> anyhow::Result<Option<String>> {
    let previous = {
        let current = h.current_app.lock().unwrap();
        if let Some(game) = current.as_ref() {
            if game.id != launch.app_id || game.command_monitor.is_none() {
                return Ok(None);
            }
            game.command_monitor.clone()
        } else {
            None
        }
    };
    if previous.is_none() && (resume || !has_preparation(app, &h.config.read().unwrap())) {
        return Ok(None);
    }
    let config = crate::stream::effective_config(h, launch)?;
    let choice = virtual_dd::display_output_override(launch, Some(app));
    let output = policy::physical_output(h, launch, &config, choice);
    if output.starts_with("window:") || butterpollo_session::background::enabled(&config) {
        return Ok(None);
    }
    let mode =
        |default_virtual| virtual_display_mode(&config, &launch.client, Some(app), default_virtual);
    let request = virtual_dd::virtual_display_request(
        launch,
        Some(app),
        &config,
        client_display(launch),
        false,
        mode(true),
        choice,
    );
    // Only the implicit virtual-display default yields to an off connector.
    // Once prep enables it, the same decision has to survive negotiation and resume.
    if choice.is_none()
        && !output.is_empty()
        && !request.output_virtual()
        && !request.client_physical
        && !request.client_requested
        && !request.client_forced
        && !request.app_requested
        && mode(true) != mode(false)
        && previous
            .as_ref()
            .map_or_else(|| off(&output), |prior| prior == &output)
    {
        tracing::info!(%output, "using the monitor selected for preparation commands; choose a virtual display explicitly to override it");
        launch.options.insert(
            HostDisplay::PARAMETER.into(),
            HostDisplay::Physical.name().into(),
        );
    } else if previous.is_some() || request.uses_virtual(false, available) {
        return Ok(None);
    }
    Ok(previous.is_none().then_some(output))
}
