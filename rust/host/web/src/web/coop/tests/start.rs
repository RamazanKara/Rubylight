//! A console start and the first devices on the same fake PC.
use super::*;
use crate::test_support::request_with;
use butterpollo_session::nucleus::coop::{End, Event, GRACE, Phase, Refused};
use butterpollo_stream::nucleus::JoinError;
use std::time::Instant;

const START: &str = "/api/coop/start";

fn configured() -> (Fixture, Arc<fake::Pc>) {
    let f = Fixture::new();
    f.host.set_reconnect_fixture(Default::default());
    let pc = Arc::new(fake::Pc::installed());
    f.host.nucleus.use_pc(pc.clone());
    let mut apps = f.host.apps.write().unwrap();
    let app = &mut apps[0];
    app.name = "Racer".into();
    app.cmd = format!("\"{}\"", fake::EXE);
    app.extra.insert("uuid".into(), json!("game"));
    drop(apps);
    (f, pc)
}

async fn start(f: &Fixture, status: StatusCode) -> Value {
    value(
        request(f, "POST", START, json!({"app":"game"})).await,
        status,
    )
    .await
}

#[tokio::test]
async fn start_requires_a_signed_in_console_and_a_saved_game() {
    let (f, pc) = configured();
    for authorization in ["", "Basic cGFyaXR5OnBhcml0eS10ZXN0"] {
        let response = request_with(
            &f,
            "POST",
            START,
            json!({"app":"game"}),
            &[("Authorization", authorization)],
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let (access, ..) = f
        .host
        .new_web_session(
            "parity".into(),
            false,
            "test".into(),
            "127.0.0.1".into(),
            None,
        )
        .unwrap();
    let cookie = format!("__Host-apollo_session={access}");
    let missing_csrf = request_with(
        &f,
        "POST",
        START,
        json!({"app":"game"}),
        &[("Cookie", &cookie)],
    )
    .await;
    assert_eq!(missing_csrf.status(), StatusCode::BAD_REQUEST);
    value(
        request(&f, "POST", START, json!({"cmd":fake::EXE})).await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    value(
        request(&f, "POST", START, json!({"app":"missing"})).await,
        StatusCode::NOT_FOUND,
    )
    .await;
    f.host.apps.write().unwrap()[0]
        .extra
        .insert("uuid".into(), json!("other"));
    start(&f, StatusCode::NOT_FOUND).await;
    assert!(pc.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn start_checks_pads_helper_and_running_sessions_and_home_can_quit() {
    let (f, pc) = configured();
    let mut running = butterpollo_stream::process::RunningApp::with_environment(
        &App::desktop(),
        Default::default(),
    )
    .unwrap();
    running.id = f.host.apps.read().unwrap()[0].id();
    *f.host.current_app.lock().unwrap() = Some(running);
    let refused = start(&f, StatusCode::CONFLICT).await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("Quit it on Home")
    );
    f.host.current_app.lock().unwrap().take();
    *pc.free.lock().unwrap() = 0;
    let refused = start(&f, StatusCode::SERVICE_UNAVAILABLE).await;
    assert!(
        refused["error"].as_str().unwrap().contains("Disconnect"),
        "{refused}"
    );
    *pc.free.lock().unwrap() = 1;
    *pc.foreign.lock().unwrap() = Some(42);
    let refused = start(&f, StatusCode::SERVICE_UNAVAILABLE).await;
    assert!(
        refused["error"].as_str().unwrap().contains("close"),
        "{refused}"
    );
    *pc.foreign.lock().unwrap() = None;
    *pc.account.lock().unwrap() = Account::Standard;
    start(&f, StatusCode::SERVICE_UNAVAILABLE).await;
    *pc.account.lock().unwrap() = Account::Elevates;
    assert!(pc.started.lock().unwrap().is_empty());
    let started = start(&f, StatusCode::OK).await;
    start(&f, StatusCode::CONFLICT).await;
    assert_eq!(pc.started.lock().unwrap().len(), 1);
    let home = value(
        request(&f, "GET", "/api/coop/sessions", Value::Null).await,
        StatusCode::OK,
    )
    .await;
    let session = &home["sessions"][0];
    assert_eq!(session["id"], started["session"]);
    assert_eq!(session["phase"], "starting");
    assert_eq!(session["started_on_pc"], true);
    assert_eq!(session["hidden"], false);
    assert!(session["closes_in"].is_null());
    assert_eq!(
        session["players"],
        json!([{"slot":0,"device":null,"name":null,"away":false,"rejoin_in":null}])
    );
    value(
        request(&f, "POST", "/api/coop/end", started).await,
        StatusCode::OK,
    )
    .await;
    assert!(pc.last().stopped());
}

#[tokio::test]
async fn start_leaves_all_slots_free_and_the_ready_game_expires_without_a_player() {
    let (f, pc) = configured();
    let h = &f.host;
    h.config
        .write()
        .unwrap()
        .values
        .insert("fallback_mode".into(), "1367x769x60".into());
    start(&f, StatusCode::OK).await;
    let instance = pc.last();
    assert_eq!(*instance.sizes.lock().unwrap(), [(1366, 768); 2]);
    assert!(pc.instances.lock().unwrap()[0].is_some());
    assert_eq!(h.nucleus.sessions()[0].held, [false, false]);
    assert!(h.sessions.lock().unwrap().pending.is_empty());
    assert!(h.sessions.lock().unwrap().active.is_empty());
    assert!(h.paired.read().unwrap().clients.is_empty());
    let now = Instant::now();
    {
        let mut game = instance.session.lock().unwrap();
        assert!(game.players().iter().all(|p| p.device.is_none()));
        assert!(game.tick(now).is_empty());
        let ready = now + GRACE;
        assert!(game.tick(ready).is_empty());
        game.running(&[Some(1), Some(2)]);
        assert!(game.tick(ready).is_empty());
        assert_eq!(game.empty_left(ready), Some(GRACE));
        assert!(game.tick(ready + GRACE / 2).is_empty());
        assert_eq!(game.empty_left(ready + GRACE / 2), Some(GRACE / 2));
        assert_eq!(game.tick(ready + GRACE), [Event::Ended(End::Empty)]);
    }
    assert_eq!(
        h.nucleus.sessions()[0].session.phase,
        Phase::Ended(End::Empty)
    );
    assert!(instance.stopped());
}

#[tokio::test]
async fn start_gives_no_owner_privileges_and_simultaneous_launch_and_join_take_distinct_pads() {
    let (f, pc) = configured();
    let h = &f.host;
    let mut a = f.client(u32::MAX);
    a.extra.insert("coop_join".into(), false.into());
    h.paired.write().unwrap().clients[0] = a.clone();
    start(&f, StatusCode::OK).await;
    assert!(!h.paired.read().unwrap().clients[0].allows_coop_join());
    let entry = h.nucleus.entries(&h.apps.read().unwrap(), "").remove(0);
    let id = h.nucleus.sessions()[0].session.id;
    let launch = |client: &Client| {
        h.nucleus.admit(Admission {
            launch: &client.uuid,
            client,
            game: Game::Coop(&entry),
            size: (1280, 720),
            config: &Config::default(),
            warnings: Default::default(),
            release_parked: &|| panic!("already started"),
            instances: None,
        })
    };
    assert_eq!(
        h.nucleus.join(id, &a),
        Err(JoinError::Refused(Refused::NotPermitted))
    );
    assert!(
        launch(&a)
            .unwrap_err()
            .message
            .contains("Can join co-op games")
    );
    a.extra.insert("coop_join".into(), true.into());
    let mut b = a.clone();
    b.uuid = "other".into();
    let (first, second) = std::thread::scope(|scope| {
        let gate = Arc::new(std::sync::Barrier::new(2));
        let other = gate.clone();
        let join = scope.spawn(move || {
            other.wait();
            h.nucleus.join(id, &b).unwrap()
        });
        gate.wait();
        (launch(&a).unwrap(), join.join().unwrap())
    });
    assert_eq!(first.session, id);
    assert_eq!(second, (1 - first.slot, entry.id()));
    assert_eq!(pc.started.lock().unwrap().len(), 1);
    let instance = pc.last();
    let mut game = instance.session.lock().unwrap();
    assert_eq!(game.route(&a.uuid), Some(first.slot as u8));
    assert_eq!(game.route("other"), None);
    assert_eq!(
        game.join(&a.uuid, &a.name, false),
        Err(Refused::NotPermitted)
    );
    drop(game);
    let b = Client {
        uuid: "other".into(),
        ..a
    };
    assert_eq!(launch(&b).unwrap().slot, second.0);
    assert_eq!(
        instance.session.lock().unwrap().route("other"),
        Some(second.0 as u8)
    );
}

#[tokio::test]
async fn hidden_coop_entry_is_not_advertised_on_home_by_a_launcher_of_the_same_name() {
    let (f, _) = configured();
    {
        let mut apps = f.host.apps.write().unwrap();
        apps[0].extra.insert("coop-entry".into(), false.into());
        let mut launcher = App::desktop();
        launcher.name = apps[0].name.clone();
        launcher.cmd = "steam://run/123".into();
        launcher.extra.insert("uuid".into(), json!("launcher"));
        apps.push(launcher);
    }
    start(&f, StatusCode::OK).await;
    let home = value(
        request(&f, "GET", "/api/coop/sessions", Value::Null).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(home["sessions"][0]["hidden"], true);
}

#[tokio::test]
async fn hidden_coop_entry_reports_every_id_collision_before_start() {
    for collision in ["app", "alias", "hidden", "listed"] {
        let (f, pc) = configured();
        let id = f.host.nucleus.entries(&f.host.apps.read().unwrap(), "")[0].id();
        {
            let mut apps = f.host.apps.write().unwrap();
            apps[0].extra.insert("coop-entry".into(), false.into());
            let mut other = App::desktop();
            match collision {
                "app" => other.computed_id = Some(id),
                "alias" => other.aliases.push(id),
                _ => {
                    other = apps[0].clone();
                    other
                        .extra
                        .insert("coop-entry".into(), json!(collision == "listed"));
                }
            }
            other.extra.insert("uuid".into(), json!("other"));
            apps.push(other);
        }
        let status = value(
            request(&f, "GET", "/api/coop", Value::Null).await,
            StatusCode::OK,
        )
        .await;
        let game = status["games"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["app"] == "game")
            .unwrap();
        assert_eq!(game["status"], "taken", "{collision}: {game}");
        start(&f, StatusCode::NOT_FOUND).await;
        assert!(pc.started.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn console_coop_does_not_duplicate_a_game_running_under_its_old_id() {
    let (f, pc) = configured();
    let running = butterpollo_stream::process::RunningApp::with_environment(
        &App::desktop(),
        Default::default(),
    )
    .unwrap();
    {
        let mut apps = f.host.apps.write().unwrap();
        apps[0].computed_id = Some(42);
        apps[0].aliases.push(running.id);
    }
    *f.host.current_app.lock().unwrap() = Some(running);
    start(&f, StatusCode::CONFLICT).await;
    assert!(pc.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn unpair_all_releases_both_playing_and_reserved_console_coop_seats() {
    let (f, pc) = configured();
    let h = &f.host;
    let playing = f.client(u32::MAX);
    let mut waiting = playing.clone();
    waiting.uuid = "waiting".into();
    h.paired.write().unwrap().clients.push(waiting.clone());
    start(&f, StatusCode::OK).await;
    let entry = h.nucleus.entries(&h.apps.read().unwrap(), "").remove(0);
    let seat = h
        .nucleus
        .admit(Admission {
            launch: "playing",
            client: &playing,
            game: Game::Coop(&entry),
            size: (1280, 720),
            config: &Config::default(),
            warnings: Default::default(),
            release_parked: &|| panic!("already started"),
            instances: None,
        })
        .unwrap();
    assert_eq!(h.nucleus.join(seat.session, &waiting).unwrap().0, 1);
    let live = &h.nucleus.sessions()[0];
    assert_eq!(live.held, [true, false]);
    assert!(live.session.players()[1].away);

    value(
        request(&f, "POST", "/api/clients/unpair-all", json!({})).await,
        StatusCode::OK,
    )
    .await;
    assert!(h.paired.read().unwrap().clients.is_empty());
    let live = &h.nucleus.sessions()[0];
    assert_eq!(live.held, [false, false]);
    assert!(live.session.players().iter().all(|p| p.device.is_none()));
    assert_eq!(live.session.route(&playing.uuid), None);
    assert_eq!(pc.last().inputs.lock().unwrap().last().unwrap().0, 0);
}
