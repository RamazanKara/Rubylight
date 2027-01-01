//! Tests for the monitor a launch names: which output its display is prepared on, and which
//! launches take a display that was kept for a reconnect.
use super::super::policy::physical_output;
use super::super::test_support::{retained_monitor, retained_on, stream_on_monitor};
use super::super::virtual_dd::select_virtual_mode;
use super::*;
use crate::state::test_support::Fixture;
use butterpollo_media_policy::launch_monitor::{Prepared as Named, Shown};
use rubylight_native_api::launch_monitor::LAUNCH_OPTION;
use rubylight_protocol::launch_warning::{LAUNCH_MONITOR_NOT_ALLOWED, LAUNCH_MONITOR_UNAVAILABLE};

/// A host that streams its monitors, `monitors` of which are on.
fn host_with(monitors: &[&str]) -> (Fixture, Config) {
    let f = Fixture::new();
    f.host.set_reconnect_fixture(Default::default());
    on(&f, monitors);
    let mut config = f.host.config.read().unwrap().clone();
    for (key, value) in [
        ("virtual_display_mode", "disabled"),
        ("output_name", "usual"),
    ] {
        config.values.insert(key.into(), value.into());
    }
    (f, config)
}

/// The monitors that are on now.
fn on(f: &Fixture, monitors: &[&str]) {
    *f.host
        .reconnect_fixture()
        .unwrap()
        .launch_monitors
        .lock()
        .unwrap() = monitors
        .iter()
        .enumerate()
        .map(|(at, id)| Shown {
            id: (*id).into(),
            name: format!(r"\\.\DISPLAY{}", at + 1),
            ..Default::default()
        })
        .collect();
}

fn naming(f: &Fixture, monitor: Option<&str>) -> Launch {
    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    if let Some(monitor) = monitor {
        launch.options.insert(LAUNCH_OPTION.into(), monitor.into());
    }
    launch
}

/// The output a display is made on for `launch`, and what it remembers of the choice.
/// `keeps`: the stream takes the display as it is, such as one it joins.
fn selected(f: &Fixture, launch: &Launch, config: &Config, keeps: bool) -> (String, Named) {
    let selection = select_virtual_mode(
        &f.host,
        launch,
        None,
        config,
        client_display(launch),
        false,
        None,
        "usual",
        // As behind the lock screen: no virtual display is tried on the machine that runs the test.
        true,
        keeps,
    )
    .unwrap();
    assert!(!selection.virtual_mode);
    (selection.output, selection.launch_monitor)
}

fn warned(launch: &Launch) -> bool {
    warnings(launch) == [LAUNCH_MONITOR_UNAVAILABLE]
}

fn warnings(launch: &Launch) -> Vec<String> {
    let all = launch.warnings.snapshot();
    all.into_iter().map(|warning| warning.code).collect()
}

/// What a display remembers that was made for `monitor`, on the display `shown_as`.
fn named(monitor: &str, shown_as: Option<&str>) -> Named {
    Named {
        named: Some(monitor.into()),
        shown_as: shown_as.map(str::to_owned),
    }
}

#[test]
fn the_display_is_made_on_the_monitor_the_launch_names() {
    let (f, config) = host_with(&["mon-a", "mon-b"]);
    let launch = naming(&f, Some("mon-b"));
    assert_eq!(
        selected(&f, &launch, &config, false),
        ("mon-b".to_owned(), named("mon-b", Some(B)))
    );
    assert!(!warned(&launch));
    // Without a choice, and for a stream that takes a display as it is, nothing changes.
    let usual = ("usual".to_owned(), Named::default());
    assert_eq!(selected(&f, &naming(&f, None), &config, false), usual);
    assert_eq!(selected(&f, &launch, &config, true), usual);
}

#[test]
fn the_usual_display_is_made_while_the_monitor_is_away_and_the_launch_is_warned() {
    let (f, config) = host_with(&["mon-a"]);
    let launch = naming(&f, Some("mon-b"));
    assert_eq!(
        selected(&f, &launch, &config, false),
        ("usual".to_owned(), named("mon-b", None))
    );
    assert!(warned(&launch));
    // Tried once more with the monitor back, the same launch has nothing left to warn of.
    on(&f, &["mon-a", "mon-b"]);
    assert_eq!(selected(&f, &launch, &config, false).0, "mon-b");
    assert!(!warned(&launch));
}

/// Someone who joins a stream sees what its owner sees.
#[test]
fn a_guest_does_not_choose_the_monitor() {
    let (f, config) = host_with(&["mon-a", "mon-b"]);
    for guest in [
        butterpollo_session::multiclient::LAUNCH_OPTION,
        butterpollo_session::session::GUEST_ROOM_OPTION,
    ] {
        let mut launch = naming(&f, Some("mon-b"));
        // Guest rooms are opened by browsers.
        launch.transport = butterpollo_session::session::Transport::WebRtc;
        if guest == butterpollo_session::session::GUEST_ROOM_OPTION {
            launch.options.guest_room = true;
        } else {
            launch.options.guest = Some(1);
        }
        assert_eq!(
            selected(&f, &launch, &config, false),
            ("usual".into(), Named::default()),
            "{guest}"
        );
        assert!(!warned(&launch), "{guest}");
    }
}

/// Whether `launch` takes the display kept from one that named `kept`.
fn takes(f: &Fixture, config: &Config, kept: &Named, launch: &Launch) -> bool {
    let display = retained_monitor(&f.host, config, false, kept.clone());
    f.host
        .app_display
        .lock()
        .unwrap()
        .insert(launch.client.uuid.clone(), (display, None));
    let taken = take_retained_display(&f.host, launch, config, None, |_| true, |_| true).is_ok();
    f.host.app_display.lock().unwrap().clear();
    taken
}

#[test]
fn a_kept_display_serves_only_a_launch_that_names_the_same_monitor() {
    let (f, config) = host_with(&["mon-a", "mon-b"]);
    let usual = Named::default();
    for (kept, wanted, taken) in [
        (&usual, None, true),
        (&usual, Some("mon-b"), false),
        (&named("mon-b", Some(B)), Some("mon-b"), true),
        (&named("mon-b", Some(B)), Some("MON-B"), true),
        (&named("mon-b", Some(B)), Some("mon-a"), false),
        (&named("mon-b", Some(B)), None, false),
    ] {
        assert_eq!(
            takes(&f, &config, kept, &naming(&f, wanted)),
            taken,
            "{kept:?} for {wanted:?}"
        );
    }
}

/// Unplugged and back while the device was away, the monitor has another name, and its old one is
/// another monitor's now.
#[test]
fn a_reconnect_follows_its_monitor_when_the_desktop_names_it_anew() {
    let (f, config) = host_with(&["mon-a", "mon-b"]);
    let kept = named("mon-b", Some(B));
    let launch = naming(&f, Some("mon-b"));
    assert!(takes(&f, &config, &kept, &launch));

    on(&f, &["mon-b", "mon-a"]);
    assert!(!takes(&f, &config, &kept, &launch));
    assert_eq!(
        selected(&f, &launch, &config, false),
        ("mon-b".to_owned(), named("mon-b", Some(A)))
    );
    assert!(!warned(&launch));
}

#[test]
fn a_display_made_while_its_monitor_was_away_is_kept_until_the_monitor_is_back() {
    let (f, config) = host_with(&["mon-a"]);
    let missed = named("mon-b", None);
    let launch = naming(&f, Some("mon-b"));
    assert!(takes(&f, &config, &missed, &launch));
    // The stream that takes it is told again why it shows the usual monitor.
    assert!(warned(&launch));
    on(&f, &["mon-a", "mon-b"]);
    let launch = naming(&f, Some("mon-b"));
    assert!(!takes(&f, &config, &missed, &launch));
    assert!(!warned(&launch));
}

/// A monitor unplugged while the device was away shows nothing any more: the stream comes back on
/// the usual one and says so.
#[test]
fn a_kept_display_whose_monitor_was_unplugged_is_not_taken_again() {
    let (f, config) = host_with(&["mon-a", "mon-b"]);
    let kept = named("mon-b", Some(B));
    assert!(takes(&f, &config, &kept, &naming(&f, Some("mon-b"))));

    on(&f, &["mon-a"]);
    let launch = naming(&f, Some("mon-b"));
    assert!(!takes(&f, &config, &kept, &launch));
    assert_eq!(
        selected(&f, &launch, &config, false),
        ("usual".to_owned(), named("mon-b", None))
    );
    assert!(warned(&launch));
}

#[test]
fn a_device_that_may_not_choose_keeps_the_usual_display_and_is_told_why() {
    let (f, config) = host_with(&["mon-a", "mon-b"]);
    let denied = |monitor| {
        let mut launch = naming(&f, monitor);
        launch.client.perm &= !butterpollo_input_policy::input::KEYBOARD_PERMISSION;
        launch
    };
    // Its first launch, and the one that takes the display kept from it.
    let launch = denied(Some("mon-b"));
    assert_eq!(
        selected(&f, &launch, &config, false),
        ("usual".to_owned(), Named::default())
    );
    assert_eq!(warnings(&launch), [LAUNCH_MONITOR_NOT_ALLOWED]);
    let launch = denied(Some("mon-b"));
    assert!(takes(&f, &config, &Named::default(), &launch));
    assert_eq!(warnings(&launch), [LAUNCH_MONITOR_NOT_ALLOWED]);
    // It chose while it still might: that display is not the usual one.
    assert!(!takes(&f, &config, &named("mon-b", Some(B)), &launch));
    // One that names nothing is told nothing.
    let launch = denied(None);
    assert!(takes(&f, &config, &Named::default(), &launch));
    assert!(warnings(&launch).is_empty());
}

const A: &str = r"\\.\DISPLAY1";
const B: &str = r"\\.\DISPLAY2";

/// The PC runs a game that `owner` plays on one of its monitors.
fn playing(f: &Fixture, owner: &str) {
    let mut app = f.host.apps.read().unwrap()[0].clone();
    app.cmd = "game.exe".into();
    let mut running =
        crate::process::RunningApp::with_environment(&app, Default::default()).unwrap();
    running.owner = owner.into();
    running.id = app.id();
    *f.host.current_app.lock().unwrap() = Some(running);
}

/// A launch of `device`, for a guest of the game with `guest`.
fn device(f: &Fixture, uuid: &str, guest: bool) -> Launch {
    let mut client = f.client(u32::MAX);
    client.uuid = uuid.into();
    let mut launch = f.launch(client, Role::Stream);
    launch.app_id = f.host.apps.read().unwrap()[0].id();
    if guest {
        launch.options.guest = Some(1);
    }
    launch
}

/// The host is set to monitor A and the player launched on B. Whatever sets up the display, and
/// whatever the app or the guest's own device name, the guest is prepared on B.
#[test]
fn a_guest_is_prepared_on_the_monitor_the_player_streams() {
    for setup in ["disabled", "verify_only", "ensure_active"] {
        let (f, mut config) = host_with(&["usual", "mon-b"]);
        let option = ("dd_configuration_option".into(), setup.into());
        config.values.extend([option]);
        playing(&f, "player");
        let (player, guest) = (device(&f, "player", false), device(&f, "friend", true));
        let output = |launch, own| physical_output(&f.host, launch, &config, own);
        // Nobody has streamed the game yet: there is nothing to follow.
        assert_eq!(output(&guest, None), "usual", "{setup}");

        let stream = stream_on_monitor(&f.host, &config, B, false);
        record_game_display(&f.host, &player, &stream.display);
        let live = (stream.display.clone(), None);
        let displays = || f.host.app_display.lock().unwrap();
        displays().insert("player".into(), live);
        for own in [None, Some("mon-a"), Some("")] {
            assert_eq!(output(&guest, own), B, "{setup} {own:?}");
        }
        assert_eq!(output(&player, None), "usual", "only guests follow");
        assert_eq!(output(&player, Some("mon-a")), "mon-a");

        // The player is away and the display given back: the game is still where it was.
        displays().clear();
        assert_eq!(output(&guest, None), B, "{setup}");
        // The player is back, on the usual one this time.
        let back = stream_on_monitor(&f.host, &config, A, false);
        record_game_display(&f.host, &player, &back.display);
        assert_eq!(output(&guest, None), A, "{setup}");
        // A guest's own stream says nothing about where the game is.
        let joined = stream_on_monitor(&f.host, &config, B, true);
        record_game_display(&f.host, &guest, &joined.display);
        assert_eq!(output(&guest, None), A, "{setup}");
        f.host.current_app.lock().unwrap().take();
    }
}

/// The player switched monitors during its stream. A guest is prepared where the player is, not where
/// it launched: while it streams, after it left, and once its display was given back.
#[test]
fn a_guest_is_prepared_on_the_monitor_the_player_switched_to() {
    let (f, config) = host_with(&["usual", "mon-b"]);
    playing(&f, "player");
    let (player, guest) = (device(&f, "player", false), device(&f, "friend", true));
    let output = || physical_output(&f.host, &guest, &config, None);
    let scope = Arc::new(crate::display_session::MonitorOverride::default());

    let stream = stream_on_monitor(&f.host, &config, B, false);
    record_game_display(&f.host, &player, &stream.display);
    let live = (stream.display.clone(), None);
    let displays = || f.host.app_display.lock().unwrap();
    displays().insert("player".into(), live);
    stream.display.bind_monitor_override(scope.clone(), true);
    assert_eq!(output(), B);
    stream.display.set_monitor_override(Some(A.into()));
    assert_eq!(output(), A);
    // A guest's kept display is still good: it goes where the player goes.
    let kept = stream_on_monitor(&f.host, &config, B, true);
    kept.display.bind_monitor_override(scope, false);
    displays().insert("friend".into(), (kept.display.clone(), None));
    let taken = take_retained_display(&f.host, &guest, &config, None, |_| true, |_| true);
    assert!(taken.is_ok());

    drop(stream);
    assert_eq!(output(), A, "the player left");
    displays().clear();
    assert_eq!(output(), A, "and its display was given back");
    f.host.current_app.lock().unwrap().take();
}

/// A guest that reconnects takes its display again only where the player still is.
#[test]
fn a_kept_guest_display_is_taken_again_only_on_the_players_monitor() {
    let (f, config) = host_with(&["usual", "mon-b"]);
    playing(&f, "player");
    let (player, guest) = (device(&f, "player", false), device(&f, "friend", true));
    let takes = |players: &str| {
        let stream = stream_on_monitor(&f.host, &config, players, false);
        record_game_display(&f.host, &player, &stream.display);
        let kept = stream_on_monitor(&f.host, &config, B, true);
        let kept = (kept.display.clone(), None);
        let mut displays = f.host.app_display.lock().unwrap();
        displays.insert("friend".into(), kept);
        drop(displays);
        let taken =
            take_retained_display(&f.host, &guest, &config, None, |_| true, |_| true).is_ok();
        f.host.app_display.lock().unwrap().clear();
        taken
    };
    assert!(takes(B));
    assert!(!takes(A));
    f.host.current_app.lock().unwrap().take();
}

#[test]
fn a_kept_virtual_display_serves_its_stream_whatever_monitor_the_launch_names() {
    let (f, mut config) = host_with(&["mon-a", "mon-b"]);
    config
        .values
        .insert("virtual_display_mode".into(), "per_client".into());
    let launch = naming(&f, Some("mon-b"));
    let uuid = &launch.client.uuid;
    f.host.app_display.lock().unwrap().insert(
        uuid.clone(),
        (retained_on(&f.host, &config, uuid, false), None),
    );
    let mut denied = naming(&f, Some("mon-b"));
    denied.client.perm &= !butterpollo_input_policy::input::KEYBOARD_PERMISSION;
    for launch in [&launch, &denied] {
        assert!(take_retained_display(&f.host, launch, &config, None, |_| true, |_| true).is_ok());
        assert!(warnings(launch).is_empty(), "it asked for no monitor");
        let mut displays = f.host.app_display.lock().unwrap();
        displays.insert(
            uuid.clone(),
            (retained_on(&f.host, &config, uuid, false), None),
        );
    }
    f.host.app_display.lock().unwrap().clear();
}

/// A stream on one of the PC's monitors, or on a display that never came, forgets nothing of
/// a game's windows.
#[cfg(windows)]
#[test]
fn the_list_of_a_games_windows_stays_until_their_display_is_back() {
    let (f, config) = host_with(&["usual"]);
    playing(&f, "player");
    let player = device(&f, "player", false);
    f.host
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .displaced = Some(Default::default());
    let kept = |display: &Ready| {
        record_game_display(&f.host, &player, display);
        let current = f.host.current_app.lock().unwrap();
        current.as_ref().unwrap().displaced.is_some()
    };
    let physical = stream_on_monitor(&f.host, &config, A, false);
    assert!(kept(&physical.display));
    for identity in ["another display", "phone's display"] {
        let display = retained_on(&f.host, &config, identity, false);
        assert!(kept(&display), "{identity}");
    }
    f.host.current_app.lock().unwrap().take();
}

/// Continue here: whoever plays the game now takes its windows onto a display of their own,
/// whichever device's display they were on. Nobody else does, and no display that is joined.
#[cfg(windows)]
#[test]
fn a_games_windows_follow_it_to_the_device_that_took_it_over() {
    let (f, config) = host_with(&["usual"]);
    playing(&f, "tablet");
    let (phone, tablet) = (device(&f, "phone", false), device(&f, "tablet", false));
    let app = |change: &dyn Fn(&mut crate::process::RunningApp)| {
        change(f.host.current_app.lock().unwrap().as_mut().unwrap());
    };
    app(&|app| app.display = Some("phone's display".into()));
    app(&|app| app.displaced = Some(Default::default()));
    let taken = |launch: &Launch, display: &Ready| {
        super::super::game_windows::to_return(&f.host, launch, display).is_some()
    };
    let own = |identity| retained_on(&f.host, &config, identity, false);
    assert!(taken(&tablet, &own("tablet's display")));
    assert!(taken(&tablet, &own("phone's display")));
    assert!(!taken(&phone, &own("phone's display")));
    let joined = retained_on(&f.host, &config, "phone's display", true);
    assert!(!taken(&tablet, &joined));
    let monitor = stream_on_monitor(&f.host, &config, A, false);
    assert!(!taken(&tablet, &monitor.display));
    // Somebody still looks whether they stay.
    let looking = std::sync::Arc::new(());
    app(&|app| app.displaced.as_mut().unwrap().returning = std::sync::Arc::downgrade(&looking));
    assert!(!taken(&tablet, &own("tablet's display")));
    f.host.current_app.lock().unwrap().take();
}
