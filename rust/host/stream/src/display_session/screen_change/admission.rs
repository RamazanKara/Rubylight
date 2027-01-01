//! Which streams may change their display between a foldable's two screens: an ordinary stream
//! of a device's main screen, on a virtual display of its own, whose size nothing but the device
//! decides. Every other launch goes on as if it had named no screens.
use super::super::Ready;
use super::super::policy::{device_mode, is_second_screen, virtual_display_mode};
use super::super::scale::render_scales;
use super::super::virtual_dd::{display_output_override, remembered_resolution};
use super::super::window_target::configured_window;
use crate::state::{Launch, Shared};
use butterpollo_config::config::{Config, DisplayAdjust};
use butterpollo_media_policy::display_policy::render_dimensions;
use butterpollo_media_policy::screen_change::{Size, launch_screens};
use butterpollo_session::session::{Role, Transport};
use butterpollo_session::state::App;

/// The two screens `launch` names for a display of `size`, when its device, its app and the
/// settings leave the size to the screens.
pub(in crate::display_session) fn admitted(
    launch: &Launch,
    app: Option<&App>,
    config: &Config,
    size: Size,
) -> Option<[Size; 2]> {
    let screens = launch_screens(
        launch.options.display.screen_change,
        launch.options.display.other_screen,
        size,
    )?;
    let ordinary = launch.role == Role::Stream
        && launch.transport == Transport::GameStream
        && launch.guest().is_none()
        && launch.nucleus.is_none()
        && launch.background != Some(true)
        && !butterpollo_session::background::enabled(config)
        && !is_second_screen(&launch.client.uuid);
    let windows_11 = butterpollo_win_display::display::virtual_display_os();
    let own_display = virtual_display_mode(config, &launch.client, app, windows_11) == "per_client"
        && display_output_override(launch, app).is_none()
        && matches!(configured_window(config), Ok(None))
        && butterpollo_media_policy::app_window::settings(config).is_none();
    let free_size = free_size(launch, app, config, size);
    let admitted = ordinary && own_display && free_size;
    if !admitted {
        tracing::debug!(client = %launch.client.name, ordinary, own_display, free_size, "the display keeps one size: this stream's display does not follow the device's screens");
    }
    admitted.then_some(screens)
}

/// The two screens a stream of `launch` may change between on `display`, the one shown first.
pub fn offered_screens(
    h: &Shared,
    launch: &Launch,
    config: &Config,
    display: &Ready,
) -> Option<[Size; 2]> {
    let screens = display.screens_for(launch)?;
    let app = crate::stream::launch_app(h, launch);
    admitted(launch, app.as_ref(), config, screens[0])
}

/// Whether nothing but the device decides the size of a virtual display of `size`: no setting,
/// scale or fixed size of the PC, the app or the device, and none the PC remembers.
pub(in crate::display_session) fn free_size(
    launch: &Launch,
    app: Option<&App>,
    config: &Config,
    size: Size,
) -> bool {
    let (client_scale, app_scale) = render_scales(launch, app);
    config.get("dd_resolution_option", "auto") == "auto"
        && config.dd_rotation_option() != DisplayAdjust::Manual
        && render_dimensions(size.0, size.1, client_scale, app_scale) == size
        && device_mode(launch).is_none()
        && remembered_resolution(launch, true, false, false)
            .1
            .is_none()
}

/// [`offered_screens`] for a launch whose stream has not begun.
pub fn launch_offers_screens(h: &Shared, launch: &Launch, config: &Config) -> bool {
    if launch.options.display.screen_change.is_none() {
        return false;
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fixture) = h.reconnect_fixture() {
        let display = fixture.foldable.lock().unwrap().clone();
        let app = crate::stream::launch_app(h, launch);
        return display.is_some_and(|display| {
            admitted(launch, app.as_ref(), config, display.screens[0]) == Some(display.screens)
        });
    }
    let display = launch
        .preparation
        .lock()
        .unwrap()
        .as_ref()
        .map(|preparation| preparation.prepared().display.clone());
    display.is_some_and(|display| offered_screens(h, launch, config, &display).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_media_policy::screen_change::{LAUNCH_PARAMETER, OTHER_PARAMETER, parse_size};

    const COVER: Size = (1972, 1248);
    const INNER: Size = (2448, 1848);
    const PLAIN: &str = "virtual_display_mode = per_client\n";

    fn admits(launch: &Launch, app: Option<&App>, config: &str) -> bool {
        let config = Config::parse(config).unwrap();
        admitted(launch, app, &config, COVER).is_some()
    }

    fn foldable(fixture: &Fixture) -> Launch {
        let mut launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        for (name, value) in [(LAUNCH_PARAMETER, "1"), (OTHER_PARAMETER, "2448x1848")] {
            if name == LAUNCH_PARAMETER {
                launch.options.display.screen_change = Some(value == "1");
            } else {
                launch.options.display.other_screen = parse_size(value);
            }
        }
        launch
    }

    #[test]
    fn an_ordinary_stream_on_its_own_display_is_admitted() {
        let fixture = Fixture::new();
        let launch = foldable(&fixture);
        let config = Config::parse(PLAIN).unwrap();
        assert_eq!(
            admitted(&launch, None, &config, COVER),
            Some([COVER, INNER])
        );
        // A turning phone and a Windows scale do not decide the size.
        for more in [
            "dd_rotation_option = auto\n",
            "dd_virtual_display_scale = 150\n",
            "dd_virtual_display_scale = -1\n",
            "dd_refresh_rate_option = prefer_highest\n",
        ] {
            assert!(admits(&launch, None, &format!("{PLAIN}{more}")), "{more}");
        }
    }

    #[test]
    fn a_launch_without_a_valid_pair_goes_on_as_any_other() {
        let fixture = Fixture::new();
        let stock = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        assert!(!admits(&stock, None, PLAIN));
        for (name, value) in [
            (LAUNCH_PARAMETER, "0"),
            (LAUNCH_PARAMETER, "yes"),
            (OTHER_PARAMETER, ""),
            (OTHER_PARAMETER, "2448"),
            (OTHER_PARAMETER, "2447x1848"),
            (OTHER_PARAMETER, "1848x2448"),
            (OTHER_PARAMETER, "1972x1248"),
            (OTHER_PARAMETER, "99999x99999"),
        ] {
            let mut launch = foldable(&fixture);
            if name == LAUNCH_PARAMETER {
                launch.options.display.screen_change = Some(value == "1");
            } else {
                launch.options.display.other_screen = parse_size(value);
            }
            assert!(!admits(&launch, None, PLAIN), "{name}={value}");
        }
    }

    #[test]
    fn a_display_somebody_else_decides_about_keeps_its_size() {
        let fixture = Fixture::new();
        let launch = foldable(&fixture);
        for config in [
            "virtual_display_mode = disabled\n".to_owned(),
            "virtual_display_mode = shared\n".to_owned(),
            format!("{PLAIN}dd_resolution_option = disabled\n"),
            format!("{PLAIN}dd_resolution_option = manual\ndd_manual_resolution = 1920x1080\n"),
            format!("{PLAIN}dd_rotation_option = manual\ndd_manual_rotation = 90\n"),
            format!("{PLAIN}capture_window = window\n"),
            format!("{PLAIN}output_name = window:0x10/4@DISPLAY1\n"),
        ] {
            assert!(!admits(&launch, None, &config), "{config}");
        }
        // The device's own settings.
        for (name, value) in [
            ("virtual_display_mode", serde_json::json!("shared")),
            ("output_name_override", serde_json::json!(r"\\.\DISPLAY1")),
            ("display_mode", serde_json::json!("1920x1080x60")),
        ] {
            let mut launch = foldable(&fixture);
            launch.client.extra.insert(name.to_owned(), value);
            assert!(!admits(&launch, None, PLAIN), "{name}");
        }
        let mut launch = foldable(&fixture);
        launch
            .client
            .extra
            .insert("remember_display_mode".into(), true.into());
        assert!(admits(&launch, None, PLAIN), "nothing is remembered yet");
        launch
            .client
            .extra
            .insert("remembered_resolution".into(), "1920x1080".into());
        assert!(!admits(&launch, None, PLAIN));
        let mut launch = foldable(&fixture);
        launch.options.display.render_scale = Some(50);
        assert!(!admits(&launch, None, PLAIN));
        // And the app's.
        for (name, value) in [
            ("scale-factor", serde_json::json!(150)),
            ("display-output", serde_json::json!(r"\\.\DISPLAY1")),
            ("virtual-display-mode", serde_json::json!("shared")),
        ] {
            let mut app = fixture.host.apps.read().unwrap()[0].clone();
            assert!(admits(&foldable(&fixture), Some(&app), PLAIN));
            app.extra.insert(name.to_owned(), value);
            assert!(!admits(&foldable(&fixture), Some(&app), PLAIN), "{name}");
        }
    }

    #[test]
    fn a_fixed_size_is_never_free() {
        let fixture = Fixture::new();
        let free = |launch: &Launch, app: Option<&App>, config: &str| {
            free_size(launch, app, &Config::parse(config).unwrap(), (1600, 2560))
        };
        let plain = || fixture.launch(fixture.client(u32::MAX), Role::Stream);
        assert!(free(&plain(), None, PLAIN));
        for config in [
            "dd_resolution_option = disabled\n",
            "dd_resolution_option = manual\ndd_manual_resolution = 1920x1080\n",
        ] {
            assert!(!free(&plain(), None, config), "{config}");
        }
        let mut launch = plain();
        launch
            .client
            .extra
            .insert("display_mode".into(), "1920x1080x60".into());
        assert!(!free(&launch, None, PLAIN));
        let mut launch = plain();
        for (name, value) in [
            ("remember_display_mode", serde_json::json!(true)),
            ("remembered_resolution", serde_json::json!("1920x1080")),
        ] {
            launch.client.extra.insert(name.to_owned(), value);
        }
        assert!(!free(&launch, None, PLAIN));
        let mut app = fixture.host.apps.read().unwrap()[0].clone();
        app.extra.insert("scale-factor".to_owned(), 150.into());
        assert!(!free(&plain(), Some(&app), PLAIN));
    }

    #[test]
    fn only_a_devices_own_game_stream_takes_part() {
        let fixture = Fixture::new();
        type Change = (&'static str, fn(&mut Launch));
        let changes: [Change; 7] = [
            ("remote monitor", |l| l.role = Role::RemoteMonitor),
            ("input only", |l| l.role = Role::InputOnly),
            ("browser", |l| l.transport = Transport::WebRtc),
            ("guest", |l| {
                l.options.guest = Some(1);
            }),
            ("co-op player", |l| {
                l.nucleus = Some(butterpollo_session::session::Seat {
                    session: 1,
                    slot: 0,
                });
            }),
            ("background", |l| l.background = Some(true)),
            ("second screen", |l| {
                l.client.uuid = butterpollo_session::state::second_screen_uuid(&l.client.uuid);
            }),
        ];
        for (what, change) in changes {
            let mut launch = foldable(&fixture);
            change(&mut launch);
            assert!(!admits(&launch, None, PLAIN), "{what}");
        }
    }
}
