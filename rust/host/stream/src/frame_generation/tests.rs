//! The menu's switch against a host with a library, a running game and a stream of it, without
//! Lossless Scaling itself: a stand-in file for the program, and workers that stand still.
use super::*;
use crate::{process::RunningApp, state::test_support::Fixture};
use butterpollo_session::state::Client;
use serde_json::json;

const GAME: &str = "Elden Ring";

/// A host whose library has the desktop and a game with `fields`, and "Lossless Scaling".
fn host(fields: serde_json::Value) -> Fixture {
    let directory = Fixture::profile();
    let mut game = json!({"name": GAME, "cmd": r"C:\Games\ER\eldenring.exe", "uuid": "game"});
    for (key, value) in fields.as_object().unwrap() {
        game[key] = value.clone();
    }
    let library = json!({"env": {}, "apps": [{"name": "Desktop", "uuid": "desktop"}, game]});
    std::fs::write(directory.join("apps.json"), library.to_string()).unwrap();
    let program = directory.join("LosslessScaling.exe");
    std::fs::write(&program, "no program").unwrap();
    let f = Fixture::load(directory);
    f.host.config.write().unwrap().values.insert(
        "lossless_scaling_path".into(),
        program.to_string_lossy().into_owned(),
    );
    f
}
fn app(f: &Fixture, name: &str) -> App {
    let apps = f.host.apps.read().unwrap();
    apps.iter().find(|app| app.name == name).unwrap().clone()
}
/// The one paired device.
fn device(f: &Fixture) -> Client {
    let paired = f.host.paired.read().unwrap().clients.first().cloned();
    paired.unwrap_or_else(|| f.client(u32::MAX))
}
/// Runs `name` without starting anything, and streams it to a device.
fn play(f: &Fixture, name: &str) -> (Client, Arc<Session>) {
    let app = app(f, name);
    let nothing = App {
        cmd: String::new(),
        ..app.clone()
    };
    let mut running = RunningApp::with_environment(&nothing, Default::default()).unwrap();
    if !app.cmd.is_empty() {
        running.mark_launching();
    }
    *f.host.current_app.lock().unwrap() = Some(running);
    f.host.sessions.lock().unwrap().active.clear();
    let device = device(f);
    let stream = watch(f, &device, &app);
    (device, stream)
}
fn watch(f: &Fixture, device: &Client, app: &App) -> Arc<Session> {
    let mut launch = f.launch(device.clone(), Role::Stream);
    launch.app_id = app.id();
    let shown = Negotiated {
        width: 1920,
        height: 1080,
        fps: 120,
        ..Default::default()
    };
    let stream = Session::new(launch, shown);
    let mut sessions = f.host.sessions.lock().unwrap();
    sessions
        .active
        .insert(stream.launch.id.clone(), stream.clone());
    stream
}
fn worker(f: &Fixture, state: Worker) {
    let app = app(f, GAME);
    let shown = Negotiated {
        fps: 120,
        ..Default::default()
    };
    let config = f.host.config.read().unwrap().clone();
    let options = options(&with_choice(&app, ON), &config, &shown).unwrap();
    let standing = crate::lossless::Session::standing(options, state);
    with_running(&f.host, &app, |running| running.set_lossless(standing)).unwrap();
}
/// The switch in the menu was pressed for the game and has not shown that it works.
fn asked(f: &Fixture) {
    with_running(&f.host, &app(f, GAME), |running| {
        running.set_frame_generation_asked(true);
    })
    .unwrap();
}
/// Whether the game's cap counts on generated frames.
fn caps(f: &Fixture, stream: &Session) -> bool {
    let running = crate::stream::launch_app(&f.host, &stream.launch).unwrap();
    Choice::of(&values(&running)).enabled
}
fn target(f: &Fixture) -> Option<f64> {
    with_running(&f.host, &app(f, GAME), |running| {
        running.lossless().unwrap().options().profile.target_fps
    })
    .unwrap()
}
fn saved(f: &Fixture) -> Choice {
    Choice::of(&values(&app(f, GAME)))
}
const ON: Choice = Choice {
    enabled: true,
    base_fps: Some(60),
};
const OFF: Choice = Choice {
    enabled: false,
    base_fps: Some(60),
};

#[test]
fn the_choice_is_kept_for_the_game_and_runs_from_its_next_start_on() {
    let f = host(json!({}));
    let (device, stream) = play(&f, GAME);
    let before = status(&f.host, &device.uuid).unwrap();
    assert_eq!((before.state, before.choice.enabled), (State::Off, false));
    assert_eq!((before.target_fps, before.app.as_str()), (120, GAME));

    // The host does not know this game's process, so nothing can start beside it now.
    let after = set(&f.host, &device.uuid, ON).unwrap();
    assert_eq!((after.state, after.choice), (State::NextStart, ON));
    assert_eq!(saved(&f), ON);
    let on_disk = std::fs::read_to_string(f.host.directory.join("apps.json")).unwrap();
    assert!(on_disk.contains("lossless-scaling"), "{on_disk}");
    // The game that runs is not held at half its rate meanwhile.
    let running = crate::stream::launch_app(&f.host, &stream.launch).unwrap();
    assert!(!Choice::of(&values(&running)).enabled);

    let off = set(&f.host, &device.uuid, OFF).unwrap();
    assert_eq!((off.state, off.choice), (State::Off, OFF));
    assert_eq!(f.host.frame_generation.waits.load(Ordering::Acquire), 0);

    // Another game's start is not held back by this one's choice.
    set(&f.host, &device.uuid, ON).unwrap();
    f.host.current_app.lock().unwrap().take();
    let next = crate::stream::launch_app(&f.host, &stream.launch).unwrap();
    assert_eq!(Choice::of(&values(&next)), ON);
}

#[test]
fn a_game_that_generates_its_own_frames_gets_that_back_when_switched_off() {
    let f = host(json!({"frame-generation-mode": "game-provided"}));
    let (device, stream) = play(&f, GAME);
    let mode = |app: &App| app.extra.get("frame-generation-mode").cloned();
    let before = status(&f.host, &device.uuid).unwrap();
    assert!(before.state == State::Off && before.replaces_game_frames);

    let on = set(&f.host, &device.uuid, ON).unwrap();
    assert_eq!((on.state, on.choice), (State::NextStart, ON));
    assert!(!on.replaces_game_frames);
    assert_eq!(mode(&app(&f, GAME)), Some("lossless-scaling".into()));
    // The game that runs still generates its own.
    let running = crate::stream::launch_app(&f.host, &stream.launch).unwrap();
    assert_eq!(mode(&running), Some("game-provided".into()));

    let off = set(&f.host, &device.uuid, OFF).unwrap();
    assert!(off.state == State::Off && off.replaces_game_frames);
    assert_eq!(mode(&app(&f, GAME)), Some("game-provided".into()));

    // The same after a start that failed.
    set(&f.host, &device.uuid, ON).unwrap();
    asked(&f);
    worker(&f, Worker::Failed(Cause::Closed));
    give_up(&f.host, &app(&f, GAME), Cause::Closed);
    assert_eq!(mode(&app(&f, GAME)), Some("game-provided".into()));
    let failed = status(&f.host, &device.uuid).unwrap();
    assert!(matches!(failed.state, State::Failed(_)) && failed.replaces_game_frames);
}

#[test]
fn only_a_game_the_device_streams_itself_can_be_switched() {
    let f = host(json!({}));
    let device = device(&f);
    assert!(matches!(
        status(&f.host, &device.uuid),
        Err(Refused::Access(_))
    ));
    let (device, _stream) = play(&f, "Desktop");
    assert!(matches!(
        set(&f.host, &device.uuid, ON),
        Err(Refused::NoGame)
    ));
    let desktop = app(&f, "Desktop");
    assert!(!desktop.extra.contains_key("lossless-scaling-enabled"));
    assert!(!Choice::of(&values(&desktop)).enabled);

    let (device, _stream) = play(&f, GAME);
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("lossless_scaling_path".into(), "Z:\\nowhere".into());
    assert!(matches!(
        set(&f.host, &device.uuid, ON),
        Err(Refused::NotInstalled)
    ));
    assert!(!saved(&f).enabled);
}

#[test]
fn a_switch_that_never_took_goes_back_to_off_and_says_why() {
    let f = host(json!({}));
    let (device, stream) = play(&f, GAME);
    let game = app(&f, GAME);
    save(&f.host, &game, ON).unwrap();
    asked(&f);
    worker(&f, Worker::Failed(Cause::Closed));
    give_up(&f.host, &app(&f, GAME), Cause::Closed);
    let after = status(&f.host, &device.uuid).unwrap();
    assert_eq!(after.state, State::Failed(Cause::Closed));
    // The base rate stays for the next try.
    assert_eq!(saved(&f), OFF);
    assert!(stream.frame_cap_due.load(Ordering::Acquire));
    // Switched on again, the old reason is gone.
    assert_eq!(
        set(&f.host, &device.uuid, ON).unwrap().state,
        State::NextStart
    );
}

#[test]
fn one_that_ran_and_was_closed_is_tried_again_at_the_next_start() {
    let f = host(json!({}));
    let (device, stream) = play(&f, GAME);
    save(&f.host, &app(&f, GAME), ON).unwrap();
    asked(&f);
    worker(&f, Worker::On);
    told(&f.host, &app(&f, GAME))(&Worker::On);
    worker(&f, Worker::Failed(Cause::Closed));
    give_up(&f.host, &app(&f, GAME), Cause::Closed);
    let after = status(&f.host, &device.uuid).unwrap();
    assert_eq!(after.state, State::Failed(Cause::Closed));
    assert_eq!(saved(&f), ON);
    // Until then the game runs without its cap.
    assert!(!caps(&f, &stream));

    // News of a worker that is not there any more changes nothing.
    worker(&f, Worker::On);
    asked(&f);
    give_up(&f.host, &app(&f, GAME), Cause::NotStarted);
    assert_eq!(saved(&f), ON);
    assert!(
        with_running(&f.host, &app(&f, GAME), |running| running
            .lossless()
            .is_some())
        .unwrap()
    );
}

#[test]
fn a_switch_pressed_beside_a_running_lossless_scaling_goes_back_to_off_as_well() {
    // It scaled the game without generated frames, or the console's start left it there.
    let f = host(json!({"lossless-scaling-enabled": true}));
    let (device, _stream) = play(&f, GAME);
    worker(&f, Worker::On);
    set(&f.host, &device.uuid, ON).unwrap();
    worker(&f, Worker::Failed(Cause::NoHotkey));
    give_up(&f.host, &app(&f, GAME), Cause::NoHotkey);
    assert_eq!(saved(&f), OFF);

    // Pressed again after a failure whose choice stayed on.
    save(&f.host, &app(&f, GAME), ON).unwrap();
    worker(&f, Worker::Failed(Cause::Closed));
    give_up(&f.host, &app(&f, GAME), Cause::Closed);
    assert_eq!(saved(&f), ON);
    set(&f.host, &device.uuid, ON).unwrap();
    worker(&f, Worker::Failed(Cause::NotStarted));
    give_up(&f.host, &app(&f, GAME), Cause::NotStarted);
    assert_eq!(saved(&f), OFF);
}

#[test]
fn the_cap_follows_lossless_scaling_as_it_comes_and_goes() {
    let f = host(json!({}));
    let (_device, stream) = play(&f, GAME);
    let game = app(&f, GAME);
    save(&f.host, &game, ON).unwrap();
    worker(&f, Worker::On);
    let due = || stream.frame_cap_due.swap(false, Ordering::AcqRel);
    assert!(caps(&f, &stream) && !due());
    let told = told(&f.host, &game);
    // Started again for another stream: nothing is generated meanwhile, so the cap opens.
    told(&Worker::Starting);
    assert!(!caps(&f, &stream) && due());
    told(&Worker::On);
    assert!(caps(&f, &stream) && due());
}

#[test]
fn a_game_nobody_generates_frames_for_is_not_held_at_half() {
    // Taken over after the host crashed, or chosen in the console while the game ran.
    let f = host(json!({"frame-generation-mode": "lossless-scaling"}));
    let (device, stream) = play(&f, GAME);
    let shown = Negotiated {
        fps: 120,
        ..Default::default()
    };
    assert!(caps(&f, &stream));
    follow_stream(&f.host, &stream, &shown);
    assert!(!caps(&f, &stream));
    assert!(stream.frame_cap_due.swap(false, Ordering::AcqRel));
    assert_eq!(
        status(&f.host, &device.uuid).unwrap().state,
        State::NextStart
    );
    // Once is enough.
    follow_rate(&f.host, &stream, &shown, false);
    assert!(!stream.frame_cap_due.load(Ordering::Acquire));

    // Lossless Scaling failed before the game counted as the running one: nobody heard it.
    let (_device, stream) = play(&f, GAME);
    worker(&f, Worker::Failed(Cause::NotStarted));
    follow_stream(&f.host, &stream, &shown);
    let until = Instant::now() + Duration::from_secs(10);
    while !stream.frame_cap_due.load(Ordering::Acquire) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!caps(&f, &stream));
    let after = status(&f.host, &device.uuid).unwrap();
    assert_eq!(after.state, State::Failed(Cause::NotStarted));
}

#[test]
fn the_cap_is_half_of_what_runs_and_not_of_a_rate_the_stream_came_down_to() {
    let f = host(json!({"frame-generation-mode": "lossless-scaling"}));
    let (device, stream) = play(&f, GAME);
    worker(&f, Worker::On);
    let shown = |fps| Negotiated {
        fps,
        ..Default::default()
    };
    assert_eq!(running_rate_millihz(&f.host, &stream), 120_000);
    // Automatic quality on a weak network, then a slower device: Lossless Scaling runs on.
    follow_rate(&f.host, &stream, &shown(90), false);
    follow_stream(&f.host, &stream, &shown(60));
    assert_eq!(running_rate_millihz(&f.host, &stream), 120_000);
    let now = status(&f.host, &device.uuid).unwrap();
    assert_eq!((now.state, now.target_fps), (State::On, 120));
    // That stream began with half of its own rate as the cap.
    assert!(stream.frame_cap_due.swap(false, Ordering::AcqRel));
    let cap = |up_to| {
        let config = f.host.config.read().unwrap().clone();
        let mut stream_now = shown(60);
        stream_now.generated_rate_millihz = up_to;
        let app = app(&f, GAME);
        let policy = crate::display_session::frame_policy(
            Some(&app),
            &stream.launch,
            &stream_now,
            &config,
            true,
        );
        policy.unwrap().0.rate.0
    };
    assert_eq!((cap(0), cap(120_000)), (30_000, 60_000));

    // The same rate again changes nothing at all.
    follow_stream(&f.host, &stream, &shown(120));
    assert!(!stream.frame_cap_due.load(Ordering::Acquire));
    // A faster device starts it again, and the cap opens until it runs.
    follow_stream(&f.host, &stream, &shown(240));
    let now = status(&f.host, &device.uuid).unwrap();
    assert_eq!((now.state, now.target_fps), (State::Starting, 240));
    assert!(!caps(&f, &stream) && stream.frame_cap_due.load(Ordering::Acquire));
}

#[test]
fn without_a_hotkey_the_menu_and_the_cap_keep_to_what_really_runs() {
    let by_hand = |f: &Fixture, choice| {
        let config = f.host.config.read().unwrap().clone();
        let shown = Negotiated {
            fps: 120,
            ..Default::default()
        };
        let options = options(&with_choice(&app(f, GAME), choice), &config, &shown).unwrap();
        let standing = crate::lossless::Session::standing(options, Worker::On);
        with_running(&f.host, &app(f, GAME), |running| {
            running.set_lossless(standing.left_to_the_person());
        })
        .unwrap();
    };
    let f = host(json!({"frame-generation-mode": "lossless-scaling"}));
    let (device, stream) = play(&f, GAME);
    by_hand(&f, ON);
    let shown = Negotiated {
        fps: 240,
        ..Default::default()
    };
    follow_stream(&f.host, &stream, &shown);
    let now = status(&f.host, &device.uuid).unwrap();
    assert_eq!((now.state, now.target_fps), (State::On, 120));
    assert_eq!(running_rate_millihz(&f.host, &stream), 120_000);

    // It only scales the game: the menu's switch does not say On for that.
    let f = host(json!({"lossless-scaling-enabled": true}));
    let (device, _stream) = play(&f, GAME);
    by_hand(&f, OFF);
    let on = set(&f.host, &device.uuid, ON).unwrap();
    assert_eq!(on.state, State::NextStart);
    assert!(
        with_running(&f.host, &app(&f, GAME), |running| running
            .lossless()
            .is_none())
        .unwrap()
    );

    // Generated frames chosen in the console meanwhile come with the next start as well, and the
    // game is not held at half its rate until then.
    let f = host(json!({"lossless-scaling-enabled": true}));
    let (device, stream) = play(&f, GAME);
    by_hand(&f, OFF);
    save(&f.host, &app(&f, GAME), ON).unwrap();
    follow_stream(&f.host, &stream, &shown);
    assert!(!caps(&f, &stream));
    let now = status(&f.host, &device.uuid).unwrap();
    assert_eq!(now.state, State::NextStart);
}

#[test]
fn a_game_that_was_started_again_meanwhile_keeps_its_new_lossless_scaling() {
    let f = host(json!({"frame-generation-mode": "lossless-scaling"}));
    let (device, stream) = play(&f, GAME);
    worker(&f, Worker::On);
    let played = played(&f.host, &device.uuid).unwrap();
    start(&f.host, &played);
    assert!(caps(&f, &stream));
    let state = with_running(&f.host, &app(&f, GAME), |running| {
        running.lossless().unwrap().state()
    });
    assert_eq!(state, Some(Worker::On));
}

#[test]
fn frames_are_generated_up_to_what_the_only_stream_of_the_game_shows() {
    let f = host(json!({"frame-generation-mode": "lossless-scaling"}));
    let (_device, stream) = play(&f, GAME);
    worker(&f, Worker::On);
    let shown = |fps, screen_rate_millihz| Negotiated {
        fps,
        screen_rate_millihz,
        ..Default::default()
    };
    follow_stream(&f.host, &stream, &shown(120, 90_000));
    assert_eq!(target(&f), Some(90.));
    // Moonlight does not say what its screen shows.
    worker(&f, Worker::On);
    follow_stream(&f.host, &stream, &shown(120, 0));
    assert_eq!(target(&f), Some(120.));

    // Two devices watch at rates of their own: neither changes the game for the other.
    let mut second = device(&f);
    second.uuid = "second".into();
    let other = watch(&f, &second, &app(&f, GAME));
    follow_stream(&f.host, &other, &shown(90, 0));
    assert_eq!(target(&f), Some(120.));
}

#[test]
fn the_recommended_profile_follows_the_streams_hdr() {
    let f = host(json!({
        "frame-generation-mode": "lossless-scaling",
        "lossless-scaling-profile": "recommended",
    }));
    let (_device, stream) = play(&f, GAME);
    worker(&f, Worker::On);
    // Moonlight says as much: whether its stream is HDR.
    for hdr in [true, false] {
        let shown = Negotiated {
            fps: 120,
            hdr,
            ..Default::default()
        };
        follow_stream(&f.host, &stream, &shown);
        let profile = with_running(&f.host, &app(&f, GAME), |running| {
            running.lossless().unwrap().options().profile
        });
        assert_eq!(profile.unwrap().hdr, Some(hdr));
    }
}

#[test]
fn a_target_set_in_the_console_always_wins() {
    let f = host(json!({
        "frame-generation-mode": "lossless-scaling",
        "lossless-scaling-target-fps": 144,
    }));
    let (device, stream) = play(&f, GAME);
    worker(&f, Worker::On);
    let shown = Negotiated {
        fps: 120,
        screen_rate_millihz: 60_000,
        ..Default::default()
    };
    follow_stream(&f.host, &stream, &shown);
    assert_eq!(target(&f), Some(144.));
    assert_eq!(status(&f.host, &device.uuid).unwrap().target_fps, 144);
}
