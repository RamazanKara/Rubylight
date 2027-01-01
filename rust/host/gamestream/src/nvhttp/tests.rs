use super::stream_key_id;
use butterpollo_stream::launch::test_support::{running_app, running_desktop};

async fn assert_cancel(response: super::Response, status: u16) {
    assert_eq!(response.status(), super::StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let xml = String::from_utf8_lossy(&body);
    let accepted = u8::from(status == 200);
    assert!(xml.contains(&format!(r#"status_code="{status}""#)), "{xml}");
    assert!(
        xml.contains(&format!("<cancel>{accepted}</cancel>")),
        "{xml}"
    );
}

#[test]
fn stock_cancel_can_only_bind_a_preparation_already_running_at_receipt() {
    use std::sync::atomic::Ordering;

    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = &f.host;
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let receive = || {
        super::quit::cancel_snapshot(
            h,
            h.launch_epoch.load(Ordering::Acquire),
            h.quick_suspend.returns(),
        )
    };
    // Both captures find an empty foreground and the same preparation.
    // Only the second request arrived after that preparation started.
    let earlier = receive();
    let _turn = h.transition().unwrap();
    let _launch = h.launch_started("phone");
    assert!(rt.block_on(earlier).is_none());
    let current = rt.block_on(receive()).unwrap();
    assert!(current.preparing(&h.launch_cancellation().unwrap()));
}

#[tokio::test]
async fn stock_cancel_retries_a_busy_app_but_never_follows_a_launch_between_attempts() {
    use butterpollo_stream::state::test_support::Fixture;
    use std::task::{Context, Waker};

    for replace in [false, true] {
        let f = Fixture::new();
        let h = &f.host;
        let client = f.client(butterpollo_session::state::LAUNCH_APPS);
        running_app(&f, &client.uuid);
        let mut cancel = std::pin::pin!(super::cancel(
            super::State(h.clone()),
            super::Extension(f.connection(true))
        ));
        {
            // Poll through the first unsuccessful try_lock before releasing it.
            let _busy = h.current_app.lock().unwrap();
            assert!(
                cancel
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
        }
        if replace {
            let _turn = h.transition().unwrap();
            let _started = h.launch_started(&client.uuid);
            running_app(&f, &client.uuid);
        }
        assert_cancel(cancel.await, if replace { 503 } else { 200 }).await;
        assert_eq!(h.current_app.lock().unwrap().is_some(), replace);
    }
}

#[test]
fn stock_cancel_can_report_busy_while_the_app_lock_is_still_held() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let client = f.client(butterpollo_session::state::LAUNCH_APPS);
    running_app(&f, &client.uuid);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let busy = f.host.current_app.lock().unwrap();
    rt.block_on(async {
        let cancel = super::cancel(
            super::State(f.host.clone()),
            super::Extension(f.connection(true)),
        );
        let response = tokio::time::timeout(std::time::Duration::from_secs(2), cancel)
            .await
            .unwrap();
        assert_cancel(response, 503).await;
    });
    assert!(busy.is_some());
}

#[tokio::test]
async fn stock_cancel_does_not_claim_a_game_published_after_its_snapshot_stopped() {
    use std::time::{Duration, Instant};

    for queued in [true, false] {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let h = &f.host;
        let client = f.client(butterpollo_session::state::LAUNCH_APPS);
        let turn = h.transition().unwrap();
        let started = h.launch_started(&client.uuid);
        assert!(!h.launch_stopped()); // The launch's last check before publication.
        let target = butterpollo_stream::quit::QuitTarget::capture(h).unwrap();
        let host = h.clone();
        let connection = f.connection(true);
        let cancel = move || super::quit::cancel_app(host, connection, Some(target));
        let publish = || {
            running_app(&f, &client.uuid);
            drop(started);
            drop(turn);
        };
        let response = if queued {
            publish();
            cancel()
        } else {
            // Make the signal arrive in the gap between check and publication.
            let worker = std::thread::spawn(cancel);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !h.launch_stopped() {
                assert!(
                    Instant::now() < deadline,
                    "the preparation was never signalled"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            publish();
            worker.join().unwrap()
        };
        assert_cancel(response, 409).await;
        assert!(h.current_app.lock().unwrap().is_some());
    }
}

#[tokio::test]
async fn a_quit_target_is_private_and_tracks_the_accepted_launch() {
    use butterpollo_session::session::Role;
    use butterpollo_stream::state::test_support::Fixture;
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let h = &f.host;
    assert!(
        !super::serverinfo_xml(h, None)
            .await
            .contains("GameQuitTarget")
    );
    assert!(
        super::serverinfo_xml(h, Some(&client))
            .await
            .contains("<GameQuitTarget>none</GameQuitTarget>")
    );
    running_app(&f, &client.uuid);
    let target = super::game_target(h, &super::remote_game(h).unwrap());
    let field = format!("<GameQuitTarget>{target}</GameQuitTarget>");
    assert!(
        super::serverinfo_xml(h, Some(&client))
            .await
            .contains(&field)
    );
    let mut other = client.clone();
    other.uuid = "another".into();
    assert!(
        !super::serverinfo_xml(h, Some(&other))
            .await
            .contains(&field)
    );
    let mut view = client.clone();
    view.perm = 0;
    assert!(
        !super::serverinfo_xml(h, Some(&view))
            .await
            .contains("GameQuitTarget")
    );
    for role in [Role::Stream, Role::InputOnly, Role::RemoteMonitor] {
        let launch = f.launch(client.clone(), role);
        let reply =
            super::launch_steps::started(h, &launch, None, "gamesession", "rtsp://h:1".into());
        let response =
            super::launch_response(Ok(reply), launch.app_id, "gamesession", false, false);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let xml = String::from_utf8(body.to_vec()).unwrap();
        if role == Role::Stream {
            assert!(xml.contains(&field), "{xml}");
        } else {
            assert!(
                xml.contains("<GameQuitTarget>separate</GameQuitTarget>"),
                "{xml}"
            );
        }
    }
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.isolated = true;
    let reply = super::launch_steps::started(h, &launch, None, "gamesession", "rtsp://h:1".into());
    let response = super::launch_response(Ok(reply), launch.app_id, "gamesession", false, false);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let xml = String::from_utf8(body.to_vec()).unwrap();
    let field = format!(
        "<GameQuitTarget>{}.{}.stream</GameQuitTarget>",
        launch.app_id, launch.id
    );
    assert!(xml.contains(&field), "{xml}");
    assert!(butterpollo_stream::session_actions::close_named_game(h, &view, &target).is_err());
    let mut no_control = client.clone();
    no_control
        .extra
        .insert("host_control".into(), serde_json::Value::Bool(false));
    assert!(
        butterpollo_stream::session_actions::close_named_game(h, &no_control, &target).is_err()
    );
    let mut owner = client;
    owner
        .extra
        .insert("host_control".into(), serde_json::Value::Bool(true));
    other.extra = owner.extra.clone();
    assert!(butterpollo_stream::session_actions::close_named_game(h, &other, &target).is_err());
    assert!(h.quit_identity(&target).is_some());
    butterpollo_stream::session_actions::close_named_game(h, &owner, &target).unwrap();
    assert!(h.current_app.lock().unwrap().is_none());
}

/// Only what is a desktop now is named as one: to the device it runs for, in the launch reply of
/// its stream, and never for a game, also one that waits for somebody to sign in on the PC.
#[tokio::test]
async fn the_desktop_is_named_apart_from_a_game() {
    use butterpollo_session::session::Role;
    use butterpollo_stream::state::test_support::Fixture;
    const FIELD: &str = "<GameIsDesktop>1</GameIsDesktop>";
    let f = Fixture::new();
    let h = &f.host;
    let client = f.client(u32::MAX);
    let mut other = client.clone();
    other.uuid = "another".into();
    let reply = async |role| {
        let launch = f.launch(client.clone(), role);
        let started =
            super::launch_steps::started(h, &launch, None, "gamesession", "rtsp://h:1".into());
        let response =
            super::launch_response(Ok(started), launch.app_id, "gamesession", false, false);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    };
    assert!(
        !super::serverinfo_xml(h, Some(&client))
            .await
            .contains(FIELD)
    );
    running_desktop(&f, &client.uuid);
    assert!(
        super::serverinfo_xml(h, Some(&client))
            .await
            .contains(FIELD)
    );
    assert!(!super::serverinfo_xml(h, Some(&other)).await.contains(FIELD));
    assert!(!super::serverinfo_xml(h, None).await.contains(FIELD));
    assert!(reply(Role::Stream).await.contains(FIELD));
    assert!(!reply(Role::RemoteMonitor).await.contains(FIELD));

    running_app(&f, &client.uuid);
    assert!(
        !super::serverinfo_xml(h, Some(&client))
            .await
            .contains(FIELD)
    );
    assert!(!reply(Role::Stream).await.contains(FIELD));
}
/// A co-op player's device hears that only its controllers reach the game, and no other does.
#[tokio::test]
async fn a_co_op_stream_says_that_it_takes_only_controllers() {
    use butterpollo_session::session::{Role, Seat};
    use butterpollo_stream::state::test_support::Fixture;
    let f = Fixture::new();
    for nucleus in [
        None,
        Some(Seat {
            session: 1,
            slot: 0,
        }),
    ] {
        let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
        launch.nucleus = nucleus;
        let started = super::launch_steps::started(
            &f.host,
            &launch,
            None,
            "gamesession",
            "rtsp://h:1".into(),
        );
        let response =
            super::launch_response(Ok(started), launch.app_id, "gamesession", false, false);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let said = String::from_utf8(body.to_vec())
            .unwrap()
            .contains("<ControllersOnly>1</ControllersOnly>");
        assert_eq!(said, nucleus.is_some());
    }
}
#[test]
fn a_delayed_quit_cannot_follow_a_player_into_their_next_background_launch() {
    use butterpollo_session::session::Role;
    use butterpollo_stream::{
        nucleus::{Admission, Game, fake},
        session_actions::{Action, close_named_game, session_action_at},
        state::test_support::Fixture,
    };
    use rubylight_native_api::session::GameTarget;
    let f = Fixture::new();
    let host = &f.host;
    let pc = std::sync::Arc::new(fake::Pc::installed());
    host.nucleus.use_pc(pc.clone());
    let mut client = f.client(u32::MAX);
    client.extra.insert("host_control".into(), true.into());
    host.paired.write().unwrap().clients[0] = client.clone();
    running_app(&f, &client.uuid);
    let mut app = host.apps.read().unwrap()[0].clone();
    app.name = "Portal 2".into();
    app.cmd = format!("\"{}\"", fake::EXE);
    app.computed_id = None;
    let mut config = host.config.read().unwrap().clone();
    config
        .values
        .insert("background_mode".into(), "coop_helper".into());
    let admit = || {
        let mut launch = f.launch(client.clone(), Role::Stream);
        launch.app_id = app.id();
        let seat = host
            .nucleus
            .admit(Admission {
                launch: &launch.id,
                client: &client,
                game: Game::Background(&app),
                size: (1920, 1080),
                config: &config,
                warnings: Default::default(),
                release_parked: &|| Ok(()),
                instances: None,
            })
            .unwrap();
        launch.nucleus = Some(seat);
        let target = GameTarget::for_stream(app.id(), &launch.id);
        host.sessions
            .lock()
            .unwrap()
            .pending
            .insert(launch.id.clone(), launch);
        (target, seat)
    };
    let leave = |target: &GameTarget, seat| {
        let pending = host
            .sessions
            .lock()
            .unwrap()
            .pending
            .remove(&target.generation);
        drop(pending);
        host.nucleus.leave(seat, &target.generation);
    };
    let (a, seat) = admit();
    let native = butterpollo_stream::quit::QuitTarget::capture(host);
    let legacy = butterpollo_stream::quit::QuitTarget::capture(host);
    leave(&a, seat);
    let (b, next) = admit();
    assert_eq!(seat, next);
    assert_ne!(a, b);
    host.nucleus.leave(seat, &a.generation);
    assert!(close_named_game(host, &client, &a).is_err());
    session_action_at(host, &client, Action::CloseGame, native).unwrap();
    super::quit::cancel_app(host.clone(), f.connection(true), legacy);
    assert!(
        host.sessions
            .lock()
            .unwrap()
            .pending
            .contains_key(&b.generation)
    );
    assert!(!pc.last().stopped());
    assert!(host.current_app.lock().unwrap().is_some());
    let end = butterpollo_stream::quit::QuitTarget::capture(host);
    session_action_at(host, &client, Action::End, end).unwrap();
    assert!(!pc.last().stopped());
    leave(&b, next);
    close_named_game(host, &client, &b).unwrap();
    assert!(pc.last().stopped());
    assert!(host.current_app.lock().unwrap().is_some());
    assert!(close_named_game(host, &client, &b).is_err());
}
#[test]
fn a_quit_ends_the_devices_own_isolated_game_and_nothing_else() {
    use butterpollo_session::session::Role;
    use butterpollo_stream::quit::quit_nucleus_stream;
    use butterpollo_stream::{
        state::{Session, test_support::Fixture},
        workstation::games::{BackgroundGames, fake::Pad},
    };
    use std::sync::Arc;

    let stage = || {
        let f = Fixture::new();
        let pad = Pad::plugged();
        let games: Arc<dyn BackgroundGames> = Arc::new(pad.clone());
        assert!(f.host.background_games.set(games).is_ok());
        let mut client = f.client(u32::MAX);
        client.uuid = "device".into();
        let mut launch = f.launch(client.clone(), Role::Stream);
        launch.isolated = true;
        pad.bind_app(&launch.id, launch.app_id);
        let stream = Session::new(launch, Default::default());
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(stream.launch.id.clone(), stream.clone());
        (f, pad, client, stream)
    };
    let leave = |f: &Fixture, stream: &Session| {
        let mut sessions = f.host.sessions.lock().unwrap();
        sessions.active.remove(&stream.launch.id);
    };

    // Nobody else ends it. Disconnect ends the stream, and a quit after it the game.
    let (f, pad, _, stream) = stage();
    assert!(!quit_nucleus_stream(&f.host, "other", false).unwrap());
    assert!(!stream.stopping() && pad.status().is_some());
    assert!(quit_nucleus_stream(&f.host, "device", true).unwrap());
    assert!(stream.stopping() && pad.status().is_some());
    leave(&f, &stream);
    assert!(quit_nucleus_stream(&f.host, "device", false).unwrap());
    assert!(pad.status().is_none());

    let (f, pad, _, stream) = stage();
    assert!(quit_nucleus_stream(&f.host, "device", false).unwrap());
    assert!(stream.stopping() && pad.status().is_none());

    // End returns the PC to normal and must leave this device's game open.
    // The following explicit Quit can arrive after RTSP has already stopped.
    for native in [true, false] {
        use butterpollo_stream::session_actions::{Action, close_named_game, session_action};
        use rubylight_native_api::session::GameTarget;
        let (f, pad, mut client, stream) = stage();
        let host = &f.host;
        running_app(&f, "device");
        session_action(host, &client, Action::End).unwrap();
        assert!(stream.stopping() && pad.status().is_some());
        leave(&f, &stream);
        let target = GameTarget::for_stream(stream.launch.app_id, &stream.launch.id);
        let other = GameTarget::for_stream(target.app_id.wrapping_add(1), &target.generation);
        assert!(close_named_game(host, &client, &target).is_err());
        assert!(butterpollo_stream::quit::quit_separate(host, "other", &target).is_err());
        assert!(butterpollo_stream::quit::quit_separate(host, &client.uuid, &other).is_err());
        assert!(pad.status().is_some());
        if native {
            client.extra.insert("host_control".into(), true.into());
            close_named_game(host, &client, &target).unwrap();
        } else {
            super::quit::cancel_target(host, &client, &target);
        }
        assert!(pad.status().is_none());
        assert!(butterpollo_stream::quit::quit_separate(host, &client.uuid, &target).is_err());
        assert!(host.current_app.lock().unwrap().is_some());
    }

    // A legacy Cancel and Close Game can both be queued before this
    // device leaves one isolated game and starts another one.
    let (f, pad, mut client, stream) = stage();
    client
        .extra
        .insert("host_control".into(), serde_json::json!(true));
    f.host.paired.write().unwrap().clients[0] = client.clone();
    let host = &f.host;
    let native = butterpollo_stream::quit::QuitTarget::capture(host);
    let cancel = butterpollo_stream::quit::QuitTarget::capture(host);
    leave(&f, &stream);
    assert!(pad.quit_at("device", &stream.launch.id));
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.isolated = true;
    pad.bind_app(&launch.id, launch.app_id);
    let next = Session::new(launch, Default::default());
    host.sessions
        .lock()
        .unwrap()
        .active
        .insert(next.launch.id.clone(), next.clone());
    super::quit::cancel_app(host.clone(), f.connection(true), cancel);
    butterpollo_stream::session_actions::session_action_at(
        host,
        &client,
        butterpollo_stream::session_actions::Action::CloseGame,
        native,
    )
    .unwrap();
    let old_target = rubylight_native_api::session::GameTarget::for_stream(
        stream.launch.app_id,
        &stream.launch.id,
    );
    assert!(butterpollo_stream::quit::quit_separate(host, "device", &old_target).is_err());
    assert!(!next.stopping() && pad.status().is_some());
    super::quit::cancel_app(
        host.clone(),
        f.connection(true),
        butterpollo_stream::quit::QuitTarget::capture(host),
    );
    assert!(next.stopping() && pad.status().is_none());

    // If a detached stream vanishes while a request waits, its Quit
    // must not be reinterpreted as a Quit of the same device's PC game.
    for native in [true, false] {
        let (f, pad, mut client, stream) = stage();
        client
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        f.host.paired.write().unwrap().clients[0] = client.clone();
        running_app(&f, "device");
        let target = butterpollo_stream::quit::QuitTarget::capture(&f.host);
        stream.stop();
        if native {
            leave(&f, &stream);
            butterpollo_stream::session_actions::session_action_at(
                &f.host,
                &client,
                butterpollo_stream::session_actions::Action::CloseGame,
                target,
            )
            .unwrap();
        } else {
            super::quit::cancel_app(f.host.clone(), f.connection(true), target);
        }
        assert!(pad.status().is_none());
        assert!(f.host.current_app.lock().unwrap().is_some());
    }

    // Another device opening its own game cannot swallow a desktop Quit.
    for native in [true, false] {
        let f = Fixture::new();
        let pad = Pad::plugged();
        let games: Arc<dyn BackgroundGames> = Arc::new(pad.clone());
        assert!(f.host.background_games.set(games).is_ok());
        let mut owner = f.client(u32::MAX);
        owner
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        f.host.paired.write().unwrap().clients[0] = owner.clone();
        running_app(&f, &owner.uuid);
        let target = butterpollo_stream::quit::QuitTarget::capture(&f.host);
        pad.bind("other-device-stream");
        if native {
            butterpollo_stream::session_actions::session_action_at(
                &f.host,
                &owner,
                butterpollo_stream::session_actions::Action::CloseGame,
                target,
            )
            .unwrap();
        } else {
            super::quit::cancel_app(f.host.clone(), f.connection(true), target);
        }
        assert!(f.host.current_app.lock().unwrap().is_none());
        assert!(pad.status().is_some());
    }

    // The device left the game and streams something else: its quit means that.
    let (f, pad, client, stream) = stage();
    leave(&f, &stream);
    let ordinary = f.session(client, Role::Stream);
    assert!(!quit_nucleus_stream(&f.host, "device", false).unwrap());
    assert!(!ordinary.stopping() && pad.status().is_some());

    // Or it owns the app that runs on the PC.
    let (f, pad, _, stream) = stage();
    leave(&f, &stream);
    running_app(&f, "device");
    assert!(!quit_nucleus_stream(&f.host, "device", false).unwrap());
    assert!(pad.status().is_some());
}
#[test]
fn a_failed_app_lookup_keeps_its_own_status_and_only_an_unknown_app_is_a_404() {
    use butterpollo_stream::launch::{APPLICATION_NOT_FOUND, LaunchRefusal, launch_app_error};
    let status = |error: anyhow::Error| {
        error
            .downcast_ref::<LaunchRefusal>()
            .map(super::launch_steps::status)
    };
    assert_eq!(
        status(launch_app_error(LaunchRefusal::ApplicationNotFound.into())),
        Some(404)
    );
    // The words alone never become a 404: only the typed failure carries the status.
    let words = launch_app_error(anyhow::anyhow!(APPLICATION_NOT_FOUND));
    assert!(words.downcast_ref::<LaunchRefusal>().is_none(), "{words}");
    assert_eq!(
        status(launch_app_error(LaunchRefusal::Unavailable("busy").into())),
        Some(503)
    );
    let other = launch_app_error(anyhow::anyhow!("remote input is disabled"));
    assert_eq!(other.to_string(), "remote input is disabled");
    assert!(other.downcast_ref::<LaunchRefusal>().is_none());
}
#[test]
fn android_signed_stream_keys_preserve_the_wire_iv() {
    for (signed, unsigned) in [
        ("0", "0"),
        ("2147483647", "2147483647"),
        ("-2147483648", "2147483648"),
        ("-1", "4294967295"),
    ] {
        assert_eq!(
            stream_key_id(signed).unwrap().to_be_bytes(),
            stream_key_id(unsigned).unwrap().to_be_bytes()
        );
    }
    for invalid in ["", "-2147483649", "4294967296", "1.5", "0x123", "key"] {
        assert!(stream_key_id(invalid).is_err(), "{invalid}");
    }
}

mod properties {
    use super::stream_key_id;
    use proptest::prelude::*;

    proptest! {
        /// `rikeyid` is any 32-bit decimal, signed or unsigned, and nothing else.
        #[test]
        fn stream_key_ids_are_32_bit_decimals(value in r"[+-]?[0-9]{0,11}|\PC{0,12}") {
            let wide = value.parse::<i64>().ok().filter(|n| (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(n));
            prop_assert_eq!(stream_key_id(&value).ok(), wide.map(|n| n as u32));
        }

        #[test]
        fn signed_and_unsigned_ids_agree(id in any::<u32>()) {
            prop_assert_eq!(stream_key_id(&id.to_string()).unwrap(), id);
            prop_assert_eq!(stream_key_id(&(id as i32).to_string()).unwrap(), id);
        }
    }
}

#[tokio::test]
async fn a_successful_launch_reports_its_setup_fallback_and_a_failed_one_never_does() {
    use butterpollo_session::{remote::Control, session::Role};
    use butterpollo_stream::state::test_support::Fixture;
    async fn body(response: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }
    let f = Fixture::new();
    let launch = f.launch(f.client(u32::MAX), Role::Stream);
    assert_eq!(super::launch_steps::launch_warning(&launch, None), None);
    launch.warnings.set("audio_route", "not a setup fallback");
    launch
        .warnings
        .set("display_scale", "Scale <b>lowered</b>.");
    assert_eq!(super::launch_steps::launch_warning(&launch, None), None);
    launch.warnings.set(
        "display_virtual",
        "Using a physical display & \u{202E}more.",
    );
    let warning = super::launch_steps::launch_warning(&launch, None);
    assert_eq!(
        warning,
        Some((
            "virtual_display_unavailable".into(),
            "Using a physical display & more.".into()
        ))
    );
    assert_eq!(
        super::launch_steps::launch_warning(&launch, Some(Control::Resume)),
        None
    );
    let ok = body(super::launch_response(
        Ok(super::launch_steps::started(
            &f.host,
            &launch,
            None,
            "gamesession",
            "rtsp://h:1".into(),
        )),
        1,
        "gamesession",
        false,
        true,
    ))
    .await;
    assert!(ok.contains("<gamesession>1</gamesession>"), "{ok}");
    assert!(
        ok.contains("<clientWarning>virtual_display_unavailable</clientWarning><clientWarningMessage>Using a physical display &amp; more.</clientWarningMessage>"),
        "{ok}"
    );
    let failed = body(super::launch_response(
        Err(anyhow::anyhow!("no")),
        1,
        "gamesession",
        false,
        false,
    ))
    .await;
    assert!(!failed.contains("clientWarning"), "{failed}");
}

/// Nightjar shows words of its own for this one; every other client shows the host's.
#[tokio::test]
async fn a_refused_launch_names_the_other_account_beside_the_words() {
    let refused = async |error: anyhow::Error| {
        let reply = super::launch_response(Err(error), 1, "gamesession", false, false);
        let body = axum::body::to_bytes(reply.into_body(), usize::MAX).await;
        String::from_utf8(body.unwrap().to_vec()).unwrap()
    };
    let words = "Somebody else is signed in to Windows now. Start the game again if you want to stream there.";
    let root = format!(r#"<root status_code="503" status_message="{words}">"#);
    let named = refused(butterpollo_stream::session_return::OtherAccount.into()).await;
    assert!(
        named.ends_with(&format!(
            "{root}<gamesession>0</gamesession><launchRefusal>other_account</launchRefusal></root>"
        )),
        "{named}"
    );
    // The words alone name nothing.
    let other = refused(super::LaunchRefusal::Unavailable(words).into()).await;
    assert!(
        other.ends_with(&format!("{root}<gamesession>0</gamesession></root>")),
        "{other}"
    );
}

mod xml_escape_tests {
    use super::super::*;

    #[test]
    fn escape_strips_xml10_illegal_control_chars_and_keeps_valid_whitespace() {
        assert_eq!(
            escape("A\x00B\x07C\x08D\tE\nF\rG\x0BH\x0CI\x1FJ\u{FFFE}K<&>\"'"),
            "ABCD\tE\nF\rGHIJK&lt;&amp;&gt;&quot;&apos;"
        );
    }
}

#[tokio::test]
async fn sound_only_never_dispatches_a_stale_terminate_tile() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let client = f.client(u32::MAX);
    running_app(&f, &client.uuid);
    for mode in ["rlSpeakersOnly", butterpollo_session::mic::ONLY_OPTION] {
        let args = super::Args::from([
            ("appid".into(), "2147483504".into()),
            ("input_only".into(), "1".into()),
            (mode.into(), "1".into()),
        ]);
        let response = super::launch::start(f.host.clone(), f.connection(true), args, false);
        let body = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains("status_code=\"400\""));
        assert!(f.host.current_app.lock().unwrap().is_some());
    }
}

#[test]
fn speakers_only_requires_view_and_launch_and_never_takes_input() {
    use super::{
        Args,
        launch_steps::{build_launch, resolve_launch_app},
    };
    use butterpollo_session::{
        remote::Owner,
        session::Role,
        state::{LAUNCH_APPS, VIEW_STREAMS},
    };
    use butterpollo_stream::state::test_support::Fixture;
    let f = Fixture::new();
    let mut args = Args::from([
        ("input_only".into(), "1".into()),
        ("rlSpeakersOnly".into(), "1".into()),
    ]);
    let resolve = |args: &Args, permission, resume| {
        resolve_launch_app(
            &f.host,
            args,
            &f.client(permission),
            123,
            None,
            Owner::None,
            resume,
        )
    };
    for perm in [0, VIEW_STREAMS, LAUNCH_APPS] {
        assert!(resolve(&args, perm, false).is_err());
    }
    let (role, app, id, coop) = resolve(&args, LAUNCH_APPS | VIEW_STREAMS, false).unwrap();
    assert_eq!(role, Role::InputOnly);
    assert!(app.is_none() && coop.is_none() && id == 0);
    let launch = build_launch(
        "127.0.0.1".parse().unwrap(),
        &args,
        f.client(u32::MAX),
        id,
        role,
        [0; 16],
        1,
    );
    assert!(launch.speakers_only() && launch.sound_only() && !launch.mic_only());
    assert_eq!(
        launch.client.perm,
        butterpollo_session::mic::ONLY_PERMISSION
    );
    assert!(launch.host_audio);
    assert!(resolve(&args, u32::MAX, true).is_err());
    args.insert(butterpollo_session::mic::ONLY_OPTION.into(), "1".into());
    assert!(resolve(&args, u32::MAX, false).is_err());
    args.remove(butterpollo_session::mic::ONLY_OPTION);
    args.remove("input_only");
    assert!(resolve(&args, u32::MAX, false).is_err());
}

#[tokio::test]
async fn pause_and_play_needs_its_own_path_and_never_accepts_replacement_confirmation() {
    use axum::{
        Extension,
        extract::{OriginalUri, Query, State},
    };
    use butterpollo_stream::state::test_support::Fixture;
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    running_app(&f, &client.uuid);
    let current = || {
        f.host
            .current_app
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .generation
            .clone()
    };
    let original = current();
    for (path, guard, confirm, code) in [
        ("/launch", Some(original.as_str()), false, 400),
        ("/launch-paused", None, false, 400),
        ("/launch-paused", Some(""), false, 409),
        ("/launch-paused", Some(original.as_str()), true, 409),
    ] {
        let mut args = super::Args::from([("appid".into(), "9999".into())]);
        if let Some(guard) = guard {
            args.insert("rlPauseAndPlay".into(), guard.into());
        }
        if confirm {
            args.insert("rlConfirmReplace".into(), "1".into());
        }
        let response = super::launch(
            State(f.host.clone()),
            Extension(f.connection(true)),
            OriginalUri(path.parse().unwrap()),
            Query(args),
        )
        .await;
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&body).contains(&format!(r#"status_code="{code}""#)),
            "{body:?}"
        );
        assert_eq!(current(), original);
        assert!(f.host.sessions.lock().unwrap().idle());
    }
}

/// Started on the TV, ended from the phone: Moonlight's Quit names no game, and Launch apps is all
/// it takes. Only the named Quit of Nightjar asks for the game's own device.
#[tokio::test]
async fn an_unnamed_quit_from_another_paired_device_ends_the_game() {
    use butterpollo_session::{session::Role, state::LAUNCH_APPS};
    for allowed in [false, true] {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let h = &f.host;
        let phone = f.client(if allowed { u32::MAX } else { !LAUNCH_APPS });
        let mut tv = phone.clone();
        tv.uuid = "tv".into();
        running_app(&f, &tv.uuid);
        let playing = f.session(tv, Role::Stream);
        let target = butterpollo_stream::quit::QuitTarget::capture(h);
        let answer = super::quit::cancel_app(h.clone(), f.connection(true), target);
        if allowed {
            assert_cancel(answer, 200).await;
        }
        assert_eq!(playing.stopping(), allowed);
        assert_eq!(h.current_app.lock().unwrap().is_none(), allowed);
    }
}

#[tokio::test]
async fn guest_rights_block_quit_after_leaving_only_for_the_game_joined() {
    use butterpollo_session::{multiclient::JOIN_SETTING, session::Role};
    use butterpollo_stream::{
        multiclient::{Gate, Join},
        state::test_support::Fixture,
    };

    let f = Fixture::new();
    let h = &f.host;
    let client = f.client(u32::MAX);
    let mut owner = client.clone();
    owner.uuid = "owner".into();
    running_app(&f, &owner.uuid);
    let playing = f.session(owner, Role::Stream);
    h.config
        .write()
        .unwrap()
        .values
        .insert(JOIN_SETTING.into(), "allow".into());
    let Gate::Guest { id, .. } = h
        .device_guests
        .gate(
            h,
            &Join {
                client: &client,
                joins_game: true,
                plain: true,
            },
        )
        .unwrap()
    else {
        panic!("expected a guest")
    };
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.options.guest = Some(id);
    assert!(h.device_guests.joined(id, &launch));
    let guest = butterpollo_stream::state::Session::new(launch, Default::default());
    h.sessions
        .lock()
        .unwrap()
        .active
        .insert(guest.launch.id.clone(), guest.clone());
    guest.stop();
    butterpollo_stream::multiclient::sweep(h);
    assert!(butterpollo_stream::quit::terminate_refused(h, &client.uuid));
    assert!(butterpollo_stream::quit::terminate_refused(
        h,
        &client.clone().second_screen().uuid
    ));
    assert_cancel(
        super::quit::cancel_app(
            h.clone(),
            f.connection(true),
            butterpollo_stream::quit::QuitTarget::capture(h),
        ),
        403,
    )
    .await;
    assert!(!playing.stopping());
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().owner,
        "owner"
    );

    h.device_guests.kick(h, id).unwrap();
    assert_cancel(
        super::quit::cancel_app(
            h.clone(),
            f.connection(true),
            butterpollo_stream::quit::QuitTarget::capture(h),
        ),
        403,
    )
    .await;
    assert!(!playing.stopping());

    // A replacement has another generation, even before the guest sweeper runs.
    running_app(&f, "someone else");
    assert!(!butterpollo_stream::quit::terminate_refused(
        h,
        &client.uuid
    ));
    running_app(&f, &client.uuid);
    assert!(!butterpollo_stream::quit::terminate_refused(
        h,
        &client.uuid
    ));
    assert!(!butterpollo_stream::quit::terminate_refused(
        h,
        &client.second_screen().uuid
    ));
}

#[test]
fn guest_rights_keep_the_disconnect_monitor_and_input_tiles_available() {
    use butterpollo_session::session::Role;
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let client = f.client(u32::MAX);
    running_app(&f, "owner");
    let other = f.guest_stream(client.clone().second_screen());
    for (appid, role) in [
        ("2147483502", Role::RemoteMonitor),
        ("2147483503", Role::InputOnly),
    ] {
        let local = f.session(client.clone(), role);
        let args = super::Args::from([("appid".into(), appid.into())]);
        let _ = super::launch::start(f.host.clone(), f.connection(true), args, false);
        assert!(local.stopping());
        assert!(!other.stopping());
        assert!(f.host.current_app.lock().unwrap().is_some());
    }
}

#[test]
fn the_resolved_game_goes_through_guest_approval_by_number_uuid_or_shortcut() {
    use butterpollo_session::state::VIEW_STREAMS;
    use std::time::{Duration, Instant};

    for policy in ["ask", "allow"] {
        for (number, uuid) in [(true, false), (false, true), (true, true)] {
            for permission in [VIEW_STREAMS, u32::MAX] {
                let f = butterpollo_stream::state::test_support::Fixture::new();
                let client = f.client(permission);
                let h = &f.host;
                h.config
                    .write()
                    .unwrap()
                    .values
                    .insert("guest_join".into(), policy.into());
                let id = {
                    let mut apps = h.apps.write().unwrap();
                    apps[0]
                        .extra
                        .insert("uuid".into(), serde_json::json!("game-uuid"));
                    apps[0].id()
                };
                running_app(&f, "owner");
                let mut args = super::Args::new();
                args.insert("appid".into(), if number { id } else { 0 }.to_string());
                if uuid {
                    args.insert("appuuid".into(), "game-uuid".into());
                }
                // Omit the stream key. The real launch goes through admission,
                // then ends without starting a stream or touching a display.
                std::thread::scope(|scope| {
                    let start = scope
                        .spawn(|| super::launch::start(h.clone(), f.connection(true), args, false));
                    if policy == "ask" {
                        let until = Instant::now() + Duration::from_secs(5);
                        loop {
                            if let Some(wait) = h.device_guests.view(h).waiting.first() {
                                assert_eq!(wait.device, client.uuid);
                                h.device_guests.deny(wait.id).unwrap();
                                break;
                            }
                            assert!(
                                !start.is_finished() && Instant::now() < until,
                                "no question for number={number} uuid={uuid} permission={permission}"
                            );
                            std::thread::yield_now();
                        }
                    }
                    let _ = start.join().unwrap();
                });
                let view = h.device_guests.view(h);
                assert!(view.waiting.is_empty());
                if policy == "allow" {
                    assert_eq!(view.guests.len(), 1);
                    assert_eq!(view.guests[0].device, client.uuid);
                    assert_eq!(view.guests[0].permission, view.default_permission);
                } else {
                    assert!(view.guests.is_empty());
                }
            }
        }
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        running_app(&f, &client.uuid);
        let h = &f.host;
        h.config
            .write()
            .unwrap()
            .values
            .insert("guest_join".into(), policy.into());
        let args =
            super::Args::from([("appid".into(), h.apps.read().unwrap()[0].id().to_string())]);
        let mut connection = f.connection(true);
        connection.second_screen = true;
        let _ = super::launch::start(h.clone(), connection, args, false);
        let view = h.device_guests.view(h);
        assert!(view.guests.is_empty() && view.waiting.is_empty());
    }
}
