//! The monitor a launch names for its stream (`rlLaunchMonitor`): what the PC offers a device, and
//! which monitor its stream is prepared on.
//!
//! The choice belongs to one launch. It never decides between a virtual display and a monitor,
//! never changes a setting, and a launch whose monitor is gone streams what it would have without
//! one, with a warning that says so.
use super::policy::{client_display, display_is_fixed, virtual_display_mode};
use super::virtual_dd::{display_output_override, virtual_display_request};
use crate::pc_access;
use crate::state::{Launch, Shared};
use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_input_policy::input::KEYBOARD_PERMISSION;
use butterpollo_media_policy::app_window;
use butterpollo_media_policy::launch_monitor::{self as policy, Kind, Monitor, Prepared, Shown};
use butterpollo_session::{
    session::Role,
    state::{App, Client, LAUNCH_APPS},
};
use butterpollo_win_display::display;
use rubylight_protocol::launch_warning::{LAUNCH_MONITOR_NOT_ALLOWED, LAUNCH_MONITOR_UNAVAILABLE};

/// Why a stream shows the host's choice and not the monitor its launch names: the code and the
/// words.
type Reason = (&'static str, &'static str);
const MONITOR_IS_OFF: Reason = (
    LAUNCH_MONITOR_UNAVAILABLE,
    "The monitor chosen for this stream is not on, so the stream shows the PC's usual one. Turn the monitor on, or choose another before you start the stream again.",
);
const MAY_NOT_CHOOSE: Reason = (
    LAUNCH_MONITOR_NOT_ALLOWED,
    "This device may not choose the monitor, so the stream shows the PC's usual one. To allow it, turn on Keyboard for this device in the Rubylight console.",
);

/// Whether `client` may name the monitor its stream starts on: as for changing it during the
/// stream, it has to be allowed to launch and to press keys, and be no guest of an invitation.
pub fn may_choose(client: &Client) -> bool {
    client.allows(LAUNCH_APPS)
        && client.allows(KEYBOARD_PERMISSION)
        && butterpollo_session::invites::invited_guest(client).is_none()
}

/// The monitors that are on now and that a launch can name.
fn monitors(h: &Shared) -> Result<Vec<Monitor>> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fixture) = h.reconnect_fixture() {
        return Ok(policy::selectable(&fixture.launch_monitors.lock().unwrap()));
    }
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = h;
    butterpollo_win_io::input::on_input_desktop(shown).map(|shown| policy::selectable(&shown))
}

/// The displays that are on. Capture knows their sizes and which of them it can read; the
/// topology knows the monitors behind them.
fn shown() -> Result<Vec<Shown>> {
    let on = butterpollo_win_graphics::capture::displays()?;
    let topology = display::Topology::query()?;
    Ok(topology
        .monitors()
        .into_iter()
        .filter_map(|monitor| {
            let seen = on
                .iter()
                .find(|d| d.display_name.eq_ignore_ascii_case(&monitor.display_name))?;
            Some(Shown {
                refresh_millihz: topology.refresh(&monitor.device_id).map_or(0, |r| r.0),
                width: seen.width,
                height: seen.height,
                primary: seen.primary,
                own: monitor.is_rubylight(),
                id: monitor.device_id,
                name: monitor.display_name,
                friendly_name: monitor.friendly_name,
            })
        })
        .collect())
}

/// Whether the settings stream something a device cannot change for one launch: a window, a
/// background desktop, a game's own compositor, or the one display Steam arranges.
fn is_fixed(launch: &Launch, app: Option<&App>, config: &Config) -> bool {
    #[cfg(target_os = "linux")]
    if app.is_some_and(|app| crate::gamescope::private(app, config)) {
        return true;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    pc_access::leaves_pc_alone(launch, config)
        || super::window_capture(config)
        || app_window::wants_window(config.get(app_window::SETTING, ""))
        || display_is_fixed(false)
}

/// What a device is offered before it launches.
pub struct Offer {
    pub monitors: Vec<Monitor>,
    /// What most launches stream that leave the display to the host.
    pub kind: Kind,
    /// The apps for which that is something else, by their ids.
    pub apps: Vec<(u32, Kind)>,
}

/// The monitors `client` can name, and what each app streams when it names none.
pub fn offer(h: &Shared, client: &Client) -> Result<Offer> {
    let monitors = monitors(h)?;
    let ids: Vec<u32> = h.apps.read().unwrap().iter().map(App::id).collect();
    let kind_of = |app_id: u32| {
        let launch = crate::launch::steps::build_launch(
            std::net::Ipv4Addr::LOCALHOST.into(),
            &Default::default(),
            client.clone(),
            app_id,
            Role::Stream,
            Default::default(),
            0,
        );
        // Settings that can't be read start no stream either.
        crate::stream::effective_config(h, &launch)
            .map_or(Kind::Fixed, |config| kind(h, &launch, &config))
    };
    // No app has this id, so this is what the settings of the PC and the device say.
    let kind = kind_of(0);
    let apps = ids
        .into_iter()
        .map(|id| (id, kind_of(id)))
        .filter(|(_, own)| *own != kind)
        .collect();
    Ok(Offer {
        monitors,
        kind,
        apps,
    })
}

fn kind(h: &Shared, launch: &Launch, config: &Config) -> Kind {
    let app = crate::stream::launch_app(h, launch);
    let app = app.as_ref();
    let mode = virtual_display_mode(config, &launch.client, app, display::virtual_display_os());
    let request = virtual_display_request(
        launch,
        app,
        config,
        client_display(launch),
        false,
        mode,
        display_output_override(launch, app),
    );
    policy::kind(is_fixed(launch, app, config), &request)
}

/// What a launch says about the monitor of its stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice<'a> {
    /// Nothing.
    None,
    /// It names one, but what it streams is not a monitor it could change.
    Fixed(&'a str),
    /// It names one, but its device may not choose.
    Denied(&'a str),
    Named(&'a str),
}

fn choice<'a>(launch: &'a Launch, app: Option<&App>, config: &Config) -> Choice<'a> {
    let Some(name) = policy::named(launch.options.display.monitor.as_deref()) else {
        return Choice::None;
    };
    if launch.role != Role::Stream
        || launch.guest().is_some()
        || launch.is_guest_room()
        || is_fixed(launch, app, config)
    {
        Choice::Fixed(name)
    } else if may_choose(&launch.client) {
        Choice::Named(name)
    } else {
        Choice::Denied(name)
    }
}

/// Tells the device of `launch` why its stream shows the host's choice, or nothing.
fn tell(launch: &Launch, reason: Option<Reason>) {
    for code in [LAUNCH_MONITOR_UNAVAILABLE, LAUNCH_MONITOR_NOT_ALLOWED] {
        launch.warnings.clear(code);
    }
    if let Some((code, message)) = reason {
        launch.warnings.set(code, message);
    }
}

/// What a launch asks of a display that was kept for its device.
pub(super) struct Wanted<'a> {
    choice: Choice<'a>,
    /// The device name of the monitor it names, or that it is not on. `None` when that is not known.
    now: Option<Option<String>>,
}

impl<'a> Wanted<'a> {
    /// Reads the PC's monitors only for a launch that names the one its display was kept for.
    pub(super) fn of(h: &Shared, launch: &'a Launch, app: Option<&App>, config: &Config) -> Self {
        let choice = choice(launch, app, config);
        let now = match choice {
            Choice::Named(name) => h
                .app_display
                .lock()
                .unwrap()
                .get(&launch.client.uuid)
                .is_some_and(|(kept, _)| kept.launch_monitor.is_for(Some(name)))
                .then_some(name),
            _ => None,
        }
        .and_then(|name| {
            let all = monitors(h).ok()?;
            Some(policy::find(&all, name).map(|monitor| monitor.shown.name.clone()))
        });
        Self { choice, now }
    }

    /// Whether the display `kept` serves it.
    pub(super) fn takes(&self, kept: &Prepared) -> bool {
        // A device that may not choose got the host's choice, and keeps it.
        let named = match self.choice {
            Choice::Named(name) => Some(name),
            _ => None,
        };
        kept.serves(named, self.now.as_ref().map(Option::as_deref))
    }

    /// Tells the device that takes `kept` again why it does not show the monitor it named.
    pub(super) fn report(&self, launch: &Launch, kept: &Prepared) {
        tell(
            launch,
            if matches!(self.choice, Choice::Denied(_)) {
                Some(MAY_NOT_CHOOSE)
            } else {
                kept.missed().then_some(MONITOR_IS_OFF)
            },
        );
    }
}

/// The monitor a stream is prepared on because its launch names it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Picked {
    /// `None`: the host's own choice.
    pub(super) output: Option<String>,
    /// What the display then remembers of it.
    pub(super) prepared: Prepared,
}

/// The monitor `launch` names, for a stream that shows one of the PC's monitors.
pub(super) fn pick(h: &Shared, launch: &Launch, app: Option<&App>, config: &Config) -> Picked {
    let client = launch.client.name.as_str();
    let wanted = match choice(launch, app, config) {
        Choice::None => return Picked::default(),
        Choice::Fixed(monitor) => {
            tracing::info!(%client, monitor, "this launch cannot choose its monitor; streaming the host's choice");
            return Picked::default();
        }
        Choice::Denied(monitor) => {
            tracing::warn!(%client, monitor, "the device may not choose its monitor; streaming the host's choice");
            tell(launch, Some(MAY_NOT_CHOOSE));
            return Picked::default();
        }
        Choice::Named(monitor) => monitor,
    };
    let prepared = |shown_as| Prepared {
        named: Some(wanted.to_owned()),
        shown_as,
    };
    let all = monitors(h)
        .inspect_err(|error| tracing::warn!(%client, error = %format!("{error:#}"), "the PC's monitors could not be read for a launch that names one"))
        .unwrap_or_default();
    let Some(found) = policy::find(&all, wanted) else {
        tracing::warn!(%client, monitor = wanted, on = ?all.iter().map(|m| &m.shown.id).collect::<Vec<_>>(), "the monitor this launch names is not on; streaming the host's choice");
        tell(launch, Some(MONITOR_IS_OFF));
        return Picked {
            output: None,
            prepared: prepared(None),
        };
    };
    tell(launch, None);
    tracing::info!(%client, monitor = %found.shown.name, name = %found.shown.friendly_name, "streaming the monitor this launch names");
    Picked {
        output: Some(found.shown.id.clone()),
        prepared: prepared(Some(found.shown.name.clone())),
    }
}

/// The output the fixture's stream is prepared on, in place of a real display and by its rules.
/// `None` is what Windows calls the primary one, a virtual display and a window.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn fixture_output(h: &Shared, launch: &Launch) -> Option<String> {
    let config = crate::stream::effective_config(h, launch).ok()?;
    let app = crate::stream::launch_app(h, launch);
    if kind(h, launch, &config) == Kind::Virtual || super::window_capture(&config) {
        return None;
    }
    let background = butterpollo_session::background::enabled(&config);
    let output_override = display_output_override(launch, app.as_ref());
    let joins = launch.is_guest_room()
        || super::policy::joining_physical_game(h, launch, app.as_ref(), background);
    let output = super::policy::physical_output(h, launch, &config, output_override);
    super::virtual_dd::select_virtual_mode(
        h,
        launch,
        app.as_ref(),
        &config,
        client_display(launch),
        background,
        output_override,
        &output,
        // As behind the lock screen: it makes no virtual display on the machine that runs the test.
        true,
        joins || display_is_fixed(background),
    )
    .ok()
    .map(|selection| selection.output)
    .filter(|output| !output.is_empty())
}
