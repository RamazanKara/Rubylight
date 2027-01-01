//! Which app a launch means, and what it asks before it closes another one.

use super::{
    steps::{
        ask_before_replacing, prepare_launch_display, replace_launch_app, resolve_launch_app,
        streams_elsewhere,
    },
    test_support::{running_app, running_desktop},
};

/// What an ordinary launch does to the app that runs: it asks, then closes it.
fn replace_app(h: &crate::state::Shared, launch: &crate::state::Launch) -> anyhow::Result<()> {
    ask_before_replacing(h, launch, false, butterpollo_session::remote::Owner::None)?;
    replace_launch_app(h, launch, false)
}

#[test]
fn a_launch_that_replaces_the_game_logs_the_stop_and_who_launched() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    running_app(&f, "owner");
    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    launch.app_id = f.host.current_app.lock().unwrap().as_ref().unwrap().id + 1;
    let path = f.host.directory.join("replace.log");
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_writer(std::sync::Mutex::new(std::fs::File::create(&path).unwrap()))
        .finish();
    crate::test_log::capture_during(subscriber, || {
        // The host asks first: nothing stops yet.
        assert!(replace_app(&f.host, &launch).is_err());
        assert!(f.host.current_app.lock().unwrap().is_some());
        // The same launch again confirms it.
        replace_app(&f.host, &launch).unwrap();
    });
    assert!(f.host.current_app.lock().unwrap().is_none());
    let log = std::fs::read_to_string(path).unwrap();
    let stops: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("stopping the application"))
        .collect();
    assert_eq!(stops.len(), 1, "{log}");
    for field in ["reason=\"replaced\"", "by=\"parity-device\"", "owner=owner"] {
        assert!(stops[0].contains(field), "{field} missing: {log}");
    }
}

/// A new cover or name changes an app's id, also while its game runs or is paused: a launch of the
/// app is still of that game, and no device is asked to close it first.
#[test]
fn a_running_game_whose_app_got_a_new_id_is_not_another_game() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::{remote::Owner, session::Role};
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    running_app(&f, &client.uuid);
    let running = || {
        let current = f.host.current_app.lock().unwrap();
        let app = current.as_ref().unwrap();
        (app.id, app.generation.clone())
    };
    let (old, generation) = running();
    let new = old + 1;
    {
        let mut apps = f.host.apps.write().unwrap();
        apps[0].computed_id = Some(new);
        apps[0].aliases = vec![old];
        apps[0]
            .extra
            .insert("uuid".into(), serde_json::json!("the-app"));
    }
    // Every device is told the id its app list has, and may still use the one of an older list.
    // Either names the game, so that a device joining it asks its owner (`multiclient`).
    let game = super::remote_game(&f.host).unwrap();
    assert_eq!((game.app.id, game.app.uuid.as_str()), (new, "the-app"));
    for requested in [new, old] {
        assert!(super::names_game(&f.host, requested, Some(&game)));
        let (_, app, app_id, _) = resolve_launch_app(
            &f.host,
            &Default::default(),
            &client,
            requested,
            None,
            Owner::None,
            false,
        )
        .unwrap();
        assert!(app.is_some());
        let mut launch = f.launch(client.clone(), Role::Stream);
        launch.app_id = app_id;
        replace_app(&f.host, &launch).unwrap();
        // The game goes on, as the one it was.
        assert_eq!(running(), (old, generation.clone()));
        assert_eq!(app_id, old);
    }
    assert!(!super::names_game(&f.host, new + 1, Some(&game)));
    assert!(!super::names_game(&f.host, 0, Some(&game)));
    // Once it is over the app starts under its own id.
    f.host.current_app.lock().unwrap().take();
    let (_, _, app_id, _) = resolve_launch_app(
        &f.host,
        &Default::default(),
        &client,
        old,
        None,
        Owner::None,
        false,
    )
    .unwrap();
    assert_eq!(app_id, new);
}

#[test]
fn a_running_game_is_resumed_after_its_app_was_removed_from_the_library() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::{remote::Owner, session::Role};
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    running_app(&f, &client.uuid);
    let id = f.host.current_app.lock().unwrap().as_ref().unwrap().id;
    f.host.apps.write().unwrap().clear();
    let resolve = |resume| {
        resolve_launch_app(
            &f.host,
            &Default::default(),
            &client,
            id,
            None,
            Owner::None,
            resume,
        )
    };
    let (role, app, resumed, coop) = resolve(true).unwrap();
    assert_eq!((role, resumed), (Role::Stream, id));
    assert!(app.is_none() && coop.is_none());
    // Starting it is not possible any more, nor is it another device's to resume unseen.
    assert_eq!(
        resolve(false).unwrap_err().to_string(),
        crate::launch::APPLICATION_NOT_FOUND
    );
    let mut current = f.host.current_app.lock().unwrap();
    current.as_mut().unwrap().owner = "another-device".into();
    drop(current);
    assert_eq!(
        resolve(true).unwrap_err().to_string(),
        crate::launch::APPLICATION_NOT_FOUND
    );
    f.host.current_app.lock().unwrap().take();
    assert_eq!(
        resolve(true).unwrap_err().to_string(),
        crate::launch::NOTHING_TO_RESUME
    );
}

/// Nothing closes when a game replaces a desktop that its device has left, so nobody is asked. A
/// device that still shows it would lose its stream: that is asked for, as for a game.
#[test]
fn a_left_desktop_is_replaced_without_asking() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    for (owner, streaming, asks) in [
        ("parity-device", None, false),
        ("another", None, false),
        ("parity-device", Some("parity-device"), false),
        ("another", Some("another"), true),
    ] {
        let f = Fixture::new();
        running_desktop(&f, owner);
        let client = f.client(u32::MAX);
        assert_eq!(client.uuid, "parity-device");
        if let Some(uuid) = streaming {
            let mut shows = client.clone();
            shows.uuid = uuid.into();
            f.session(shows, Role::Stream);
        }
        let mut launch = f.launch(client, Role::Stream);
        launch.app_id = f.host.current_app.lock().unwrap().as_ref().unwrap().id + 1;
        launch.options.confirm_replace = Some(false);
        assert_eq!(
            streams_elsewhere(&f.host, &launch.client),
            asks,
            "{owner} {streaming:?}"
        );
        if asks {
            let error = replace_app(&f.host, &launch).unwrap_err().to_string();
            assert!(error.contains("already running"), "{error}");
            assert!(f.host.current_app.lock().unwrap().is_some());
        } else if streaming.is_none() {
            replace_app(&f.host, &launch).unwrap();
            assert!(f.host.current_app.lock().unwrap().is_none());
        }
    }
}

/// A device that has its launch reply but not its stream yet would lose the connection it is making.
/// A launch its client never took is no such device, nor is one that starts no stream of the app.
#[test]
fn a_desktop_another_device_is_connecting_to_is_asked_for() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::{LAUNCH_WAIT, Role};
    for (uuid, role, gave_up, asks) in [
        ("another", Role::Stream, false, true),
        ("another", Role::Stream, true, false),
        ("another", Role::RemoteMonitor, false, false),
        ("parity-device", Role::Stream, false, false),
    ] {
        let f = Fixture::new();
        running_desktop(&f, uuid);
        let client = f.client(u32::MAX);
        let mut connects = client.clone();
        connects.uuid = uuid.into();
        let mut pending = f.launch(connects, role);
        if gave_up {
            pending.created -= LAUNCH_WAIT;
        }
        let id = pending.id.clone();
        let sessions = &f.host.sessions;
        sessions.lock().unwrap().pending.insert(id.clone(), pending);
        let mut launch = f.launch(client, Role::Stream);
        launch.app_id = f.host.current_app.lock().unwrap().as_ref().unwrap().id + 1;
        launch.options.confirm_replace = Some(false);
        assert_eq!(
            streams_elsewhere(&f.host, &launch.client),
            asks,
            "{uuid} {role:?}, gave up: {gave_up}"
        );
        if asks {
            let error = replace_app(&f.host, &launch).unwrap_err().to_string();
            assert!(error.contains("already running"), "{error}");
            assert!(f.host.current_app.lock().unwrap().is_some());
            assert!(sessions.lock().unwrap().pending.contains_key(&id));
        }
    }
}

#[test]
fn a_client_that_sends_the_confirmation_replaces_only_on_that_request() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    running_app(&f, "owner");
    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    let (id, generation) = f
        .host
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .map(|app| (app.id, app.generation.clone()))
        .unwrap();
    launch.app_id = id + 1;
    launch.options.confirm_replace = Some(false);
    let asking = || {
        f.host.confirmations.lock().unwrap().active(
            &launch.client.uuid,
            butterpollo_session::remote::Confirmation::Replace,
            &generation,
        )
    };
    // A remembered launch or a retry after a cancelled prompt never
    // redeems the prompt, however often it repeats within 60 seconds.
    for _ in 0..3 {
        let error = replace_app(&f.host, &launch).unwrap_err().to_string();
        assert!(error.contains("already running"), "{error}");
        assert!(f.host.current_app.lock().unwrap().is_some());
        // Serverinfo still shows the game while the client asks.
        assert!(asking());
    }
    launch.options.confirm_replace = Some(true);
    replace_app(&f.host, &launch).unwrap();
    assert!(f.host.current_app.lock().unwrap().is_none());
    assert!(!asking());
}

#[test]
fn a_confirmation_closes_only_the_game_its_prompt_named() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    running_app(&f, "owner");
    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    launch.app_id = f.host.current_app.lock().unwrap().as_ref().unwrap().id + 1;
    launch.options.confirm_replace = Some(true);
    let refused = |launch: &crate::state::Launch| {
        let error = replace_app(&f.host, launch).unwrap_err().to_string();
        assert!(error.contains("already running"), "{error}");
        assert!(f.host.current_app.lock().unwrap().is_some());
    };
    // A confirmation the host never asked for closes nothing; it asks.
    refused(&launch);
    // The prompt named a game that ended; another device started the
    // one running now, which nobody agreed to close.
    f.host
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .generation = "started-after-the-prompt".into();
    refused(&launch);
    // The answer to the prompt for the game running now closes it.
    replace_app(&f.host, &launch).unwrap();
    assert!(f.host.current_app.lock().unwrap().is_none());
}

#[test]
fn a_launch_stops_the_watch_before_it_looks_at_a_display() {
    use crate::display_session::tests::WAKE_WATCH_HOLDS;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    let launch = f.launch(f.client(u32::MAX), Role::Stream);
    let request = super::LaunchRequest {
        mode: Some("not a mode".into()),
        ..Default::default()
    };
    WAKE_WATCH_HOLDS.with(|holds| holds.set(0));
    // Refused before any display: what a launch does first is all this reaches.
    assert!(
        prepare_launch_display(
            &f.host,
            &request,
            &launch,
            &Default::default(),
            &|| false,
            &mut || {}
        )
        .is_err()
    );
    assert_eq!(WAKE_WATCH_HOLDS.with(std::cell::Cell::get), 1);
}

#[test]
fn speakers_only_respects_the_pcs_audio_source_and_mute() {
    use butterpollo_config::config::Config;
    assert!(crate::stream::check_speakers(&Config::default()).is_ok());
    for line in [
        "stream_audio=false",
        "audio_capture_mode=game",
        "audio_capture_mode=display",
    ] {
        assert!(crate::stream::check_speakers(&Config::parse(line).unwrap()).is_err());
    }
}

fn coop_fixture() -> (
    crate::state::test_support::Fixture,
    butterpollo_session::state::Client,
    crate::nucleus::CoopApp,
) {
    use crate::{nucleus, state::test_support::Fixture};
    let f = Fixture::new();
    let h = &f.host;
    let client = f.client(u32::MAX);
    h.nucleus
        .use_pc(std::sync::Arc::new(nucleus::fake::Pc::installed()));
    let mut app = h.apps.read().unwrap()[0].clone();
    app.name = "Portal 2".into();
    app.cmd = format!("\"{}\"", nucleus::fake::EXE);
    app.computed_id = None;
    // running_app uses the first entry as the desktop. On Windows
    // its executable must exist, unlike the fake co-op game's.
    h.apps.write().unwrap().push(app.clone());
    let coop = h.nucleus.entries(&[app], "").remove(0);

    (f, client, coop)
}

fn admit_coop(
    h: &crate::state::Shared,
    client: &butterpollo_session::state::Client,
    launch: &str,
    coop: &crate::nucleus::CoopApp,
) -> Result<butterpollo_session::session::Seat, crate::nucleus::Refusal> {
    use crate::nucleus::{Admission, Game};
    h.nucleus.admit(Admission {
        client,
        launch,
        game: Game::Coop(coop),
        size: (1920, 1080),
        config: &h.config_snapshot(),
        warnings: Default::default(),
        release_parked: &|| Ok(()),
        instances: None,
    })
}

enum Expiry {
    BeforeTick,
    AnotherPlayer,
    Ended(u64),
}

enum Receipt {
    Start(crate::quit::Ticket),
    Legacy(Option<crate::quit::QuitTarget>),
}

fn received(h: &crate::state::Shared, device: &str) -> Receipt {
    h.starts
        .latest(device)
        .map(Receipt::Start)
        .unwrap_or_else(|| Receipt::Legacy(crate::quit::QuitTarget::capture(h)))
}

fn stock_cancel(
    h: &crate::state::Shared,
    device: &str,
    receipt: Receipt,
) -> crate::quit::QuitOutcome {
    match receipt {
        Receipt::Start(ticket) => crate::quit::cancel_start(h, device, ticket),
        Receipt::Legacy(target) => crate::quit::quit_running(h, device, target),
    }
}

fn expired_player(expiry: Expiry, guarded: bool) {
    use crate::quit::QuitOutcome;
    use butterpollo_session::{
        nucleus::coop::GRACE,
        remote::{Control, Owner},
        session::Role,
    };
    use std::time::{Duration, Instant};

    for streaming in [false, true] {
        let (f, client, coop) = coop_fixture();
        let h = &f.host;
        let seat = admit_coop(h, &client, "first", &coop).unwrap();
        h.nucleus.leave(seat, "first");
        let mut other = client.clone();
        other.uuid = "other".into();
        running_app(&f, &other.uuid);
        let stream = streaming.then(|| f.session(other, Role::Stream));
        let age = match expiry {
            Expiry::BeforeTick => 0,
            Expiry::AnotherPlayer => {
                let mut player = client.clone();
                player.uuid = "seated".into();
                admit_coop(h, &player, "second", &coop).unwrap();
                0
            }
            Expiry::Ended(age) => age,
        };
        let in_flight = received(h, &client.uuid);
        let when = Instant::now() - Duration::from_secs(age);
        let session = h.nucleus.instance(seat.session).unwrap();
        session.session(|s| {
            s.slots[seat.slot].seat.as_mut().unwrap().away_since = Some(when - GRACE);
            if !matches!(expiry, Expiry::BeforeTick) {
                s.tick(when);
                assert!(s.slot_of(&client.uuid).is_none());
                assert_eq!(s.ended(), matches!(expiry, Expiry::Ended(_)));
            }
        });
        let result = |id, control| {
            resolve_launch_app(
                h,
                &Default::default(),
                &client,
                id,
                control,
                Owner::None,
                true,
            )
        };
        let resumed = result(2147483501, Some(Control::Resume));
        if guarded {
            // A late Cancel cannot adopt the other desktop, even without
            // an active stream to protect it.
            let outcome = stock_cancel(h, &client.uuid, received(h, &client.uuid));
            assert!(
                resumed.is_err() && super::remote_game(h).is_some(),
                "reached the other desktop: resumed={}, closed={}",
                resumed.is_ok(),
                super::remote_game(h).is_none()
            );
            assert!(matches!(outcome, QuitOutcome::Done));
            assert!(matches!(
                stock_cancel(h, &client.uuid, in_flight),
                QuitOutcome::Done
            ));
            assert!(super::remote_game(h).is_some());
            assert!(stream.as_ref().is_none_or(|s| !s.stopping()));
            for (id, tile) in [
                (0, None),
                (coop.id(), None),
                (2147483501, Some(Control::Resume)),
                (2147483507, Some(Control::RunningGame)),
            ] {
                let game = super::remote_game(h);
                assert_eq!(
                    super::resume_seat(h, &client, game.as_ref(), id, tile)
                        .unwrap_err()
                        .to_string(),
                    super::NOTHING_TO_RESUME
                );
                assert!(result(id, tile).is_err());
            }
            if matches!(expiry, Expiry::AnotherPlayer) {
                assert!(session.session(|s| s.slot_of("seated")).is_some());
                let delayed = received(h, &client.uuid);
                h.nucleus.end(seat.session);
                for receipt in [delayed, received(h, &client.uuid)] {
                    assert!(matches!(
                        stock_cancel(h, &client.uuid, receipt),
                        QuitOutcome::Done
                    ));
                    assert_eq!(super::remote_game(h).unwrap().owner, "other");
                    assert!(stream.as_ref().is_none_or(|s| !s.stopping()));
                    assert!(result(0, None).is_err());
                }
            }
        } else {
            assert!(resumed.unwrap().3.is_none());
            assert!(result(0, None).unwrap().3.is_none());
            if !streaming {
                assert!(matches!(
                    stock_cancel(h, &client.uuid, received(h, &client.uuid)),
                    QuitOutcome::Done
                ));
                assert!(super::remote_game(h).is_none());
            }
        }
    }
}

#[test]
fn coop_resume_last_away_before_the_cleanup_tick() {
    expired_player(Expiry::BeforeTick, true);
}

#[test]
fn coop_resume_last_away_after_the_cleanup_tick() {
    expired_player(Expiry::Ended(0), true);
}

#[test]
fn coop_resume_last_away_29_seconds_after_end() {
    expired_player(Expiry::Ended(29), true);
}

#[test]
fn coop_resume_last_away_31_seconds_after_end() {
    expired_player(Expiry::Ended(31), false);
}

#[test]
fn coop_resume_while_another_player_still_has_a_seat() {
    expired_player(Expiry::AnotherPlayer, true);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Main,
    Second,
    Resume,
}

fn cancel_opening_launch(opening: Opening) {
    use crate::quit::QuitOutcome;
    use std::time::{Duration, Instant};
    for streaming in [None, Some(false), Some(true)] {
        let (f, client, coop) = coop_fixture();
        let h = &f.host;
        let seat = admit_coop(h, &client, "first", &coop).unwrap();
        h.nucleus.leave(seat, "first");
        assert!(h.nucleus.last_coop(&client.uuid).is_some());
        let other_stream = streaming.and_then(|active| {
            let mut other = client.clone();
            other.uuid = "other".into();
            running_app(&f, &other.uuid);
            active.then(|| f.session(other, butterpollo_session::session::Role::Stream))
        });
        // Moonlight sends Cancel before the new game has a current_app.
        let screen = if opening == Opening::Second {
            butterpollo_session::state::second_screen_uuid(&client.uuid)
        } else {
            client.uuid.clone()
        };
        let turn = h.launch_transition.lock().unwrap();
        let started = h.launch_started(&screen);
        let receipt = received(h, &client.uuid);
        let host = h.clone();
        let device = client.uuid.clone();
        let quit = std::thread::spawn(move || stock_cancel(&host, &device, receipt));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !h.launch_stopped() && !quit.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let stopped = h.launch_stopped();
        drop(started);
        drop(turn);
        let outcome = quit.join().unwrap();
        assert!(stopped, "{opening:?}");
        assert_eq!(
            super::remote_game(h).map(|g| g.owner),
            streaming.map(|_| "other".to_owned())
        );
        assert!(other_stream.as_ref().is_none_or(|s| !s.stopping()));
        assert!(matches!(outcome, QuitOutcome::Done));
        // An unsuccessful start leaves the previous game intact.
        assert!(h.nucleus.last_coop(&client.uuid).is_some());
        assert!(super::held_coop_for(h, &client, None).is_some());
        // The player can still explicitly choose the seat from Join co-op.
        assert_eq!(h.nucleus.join(seat.session, &client).unwrap().0, seat.slot);
    }
}

#[test]
fn coop_resume_cancel_during_an_ordinary_launch() {
    cancel_opening_launch(Opening::Main);
}

#[test]
fn coop_resume_cancel_during_a_second_screen_launch() {
    cancel_opening_launch(Opening::Second);
}

#[test]
fn coop_resume_cancel_stops_the_opening_resume_itself() {
    cancel_opening_launch(Opening::Resume);
}

#[test]
fn coop_resume_cancel_releases_a_held_seat_only_with_the_turn() {
    use crate::{quit::QuitOutcome, state::test_support::returns_while_locked};
    let (f, client, coop) = coop_fixture();
    let h = &f.host;
    let seat = admit_coop(h, &client, "first", &coop).unwrap();
    h.nucleus.leave(seat, "first");
    running_app(&f, "other");
    let cancel = || stock_cancel(h, &client.uuid, received(h, &client.uuid));
    assert_eq!(
        returns_while_locked(&h.launch_transition, cancel),
        QuitOutcome::Busy
    );
    assert!(h.nucleus.held_coop(&client).is_some());
    assert_eq!(cancel(), QuitOutcome::Done);
    assert!(h.nucleus.held_coop(&client).is_none());
    assert_eq!(super::remote_game(h).unwrap().owner, "other");
}

#[test]
fn coop_resume_cancel_is_busy_during_another_launch_then_stops_the_playing_seat() {
    use crate::quit::QuitOutcome;
    use butterpollo_session::session::Role;

    let (f, client, coop) = coop_fixture();
    let h = &f.host;
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.nucleus = Some(admit_coop(h, &client, &launch.id, &coop).unwrap());
    let stream = f.stream(launch);
    running_app(&f, "other");
    let turn = h.launch_transition.lock().unwrap();
    let started = h.launch_started("other");
    let cancel = || stock_cancel(h, &client.uuid, received(h, &client.uuid));
    assert_eq!(cancel(), QuitOutcome::Busy);
    assert!(!stream.stopping() && !h.launch_stopped());
    drop(started);
    drop(turn);
    assert_eq!(cancel(), QuitOutcome::Done);
    assert!(stream.stopping());
    assert_eq!(super::remote_game(h).unwrap().owner, "other");
}

#[test]
fn coop_resume_cancel_quits_the_devices_own_desktop_before_its_held_seat() {
    use crate::quit::QuitOutcome;
    let (f, client, coop) = coop_fixture();
    let h = &f.host;
    let seat = admit_coop(h, &client, "first", &coop).unwrap();
    h.nucleus.leave(seat, "first");
    running_app(&f, &client.uuid);
    cancel_order::record_desktop(h, &client.uuid);
    assert!(super::held_coop_for(h, &client, super::remote_game(h).as_ref()).is_none());
    assert_eq!(
        stock_cancel(h, &client.uuid, received(h, &client.uuid)),
        QuitOutcome::Done
    );
    assert!(super::remote_game(h).is_none());
    assert!(h.nucleus.held_coop(&client).is_some());
}

/// A retained co-op seat has the ordinary Resume and Quit controls. A
/// console-started game can even be absent from the device's library.
#[test]
fn coop_resume_and_both_quits_can_only_reach_the_devices_held_seat() {
    use crate::quit::QuitOutcome;
    use butterpollo_session::remote::Owner;
    for named in [false, true] {
        let (f, client, coop) = coop_fixture();
        let h = &f.host;
        let mut other = client.clone();
        other.uuid = "another".into();
        let launch = "fedcba98-7654-4321-8123-678901abcdef";
        let admit = |client, launch, coop| admit_coop(h, client, launch, coop);
        let seat = admit(&client, launch, &coop).unwrap();
        let other_seat = admit(&other, "other", &coop).unwrap();
        let resume =
            |client| resolve_launch_app(h, &Default::default(), client, 0, None, Owner::None, true);
        h.nucleus.leave(seat, launch);
        let named_resume =
            |who, id| resolve_launch_app(h, &Default::default(), who, id, None, Owner::None, true);
        h.nucleus.leave(other_seat, "other");
        let mut revoked = other.clone();
        revoked.extra.insert("coop_join".into(), false.into());
        running_app(&f, &client.uuid);
        assert!(named_resume(&revoked, coop.id()).is_err());
        assert!(
            super::resume_seat(h, &revoked, super::remote_game(h).as_ref(), coop.id(), None)
                .is_err()
        );
        h.current_app.lock().unwrap().take();
        assert_eq!(admit(&other, "again", &coop).unwrap().slot, other_seat.slot);
        assert!(named_resume(&client, coop.id()).is_ok());
        assert!(named_resume(&client, coop.id() + 1).is_err());
        let (_, target) = super::held_coop_for(h, &client, None).unwrap();
        assert_eq!(target.app_id, coop.id());
        assert_eq!(target.generation, launch);
        assert!(target.is_valid() && !target.separate);
        assert!(resume(&other).is_err());
        let (_, _, id, returned) = resume(&client).unwrap();
        assert_eq!(id, coop.id());
        let returned = returned.unwrap();
        assert_eq!(returned.joined_session, Some(seat.session));
        let receipt = received(h, &client.uuid);
        assert_eq!(admit(&client, "new", &returned).unwrap().slot, seat.slot);
        assert!(matches!(
            crate::quit::quit_named(h, &client.uuid, &target),
            QuitOutcome::Changed
        ));
        assert_eq!(stock_cancel(h, &client.uuid, receipt), QuitOutcome::Changed);
        assert!(
            h.nucleus
                .player_launches()
                .iter()
                .any(|p| p.id == "new" && p.held)
        );
        h.nucleus.leave(seat, "new");
        running_app(&f, &client.uuid);
        assert!(super::held_coop_for(h, &client, super::remote_game(h).as_ref()).is_none());
        assert!(resume(&client).unwrap().3.is_none());
        h.current_app.lock().unwrap().take();
        let (_, target) = super::held_coop_for(h, &client, None).unwrap();
        let outcome = if named {
            crate::quit::quit_named(h, &client.uuid, &target)
        } else {
            stock_cancel(h, &client.uuid, received(h, &client.uuid))
        };
        assert!(matches!(outcome, QuitOutcome::Done));
        assert_eq!(h.nucleus.last_coop(&client.uuid), Some(coop.id()));
        assert!(resume(&client).is_err());
        assert!(admit(&client, "stale", &returned).is_err());
        assert_eq!(
            h.nucleus
                .instance(other_seat.session)
                .unwrap()
                .session(|s| s.slot_of(&other.uuid)),
            Some(other_seat.slot)
        );
        assert_eq!(h.nucleus.player_launches().len(), 1);
    }
}

mod cancel_order;
