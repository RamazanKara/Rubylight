//! Both entrances to the launch turn and the points where it may commit or unwind.
use super::*;
use butterpollo_stream::launch::{WebRtcLaunch, WebRtcLaunchError, launch_webrtc};
use butterpollo_stream::state::test_support::Fixture;
use std::sync::atomic::Ordering::Acquire;

fn fixture() -> Fixture {
    let f = Fixture::new();
    f.host.set_reconnect_fixture(Default::default());
    f
}

fn browser(f: &Fixture) -> WebRtcLaunch {
    WebRtcLaunch {
        client: f.client(u32::MAX),
        continue_from: None,
        pause_and_play: None,
        peer: std::net::Ipv4Addr::LOCALHOST.into(),
        this_pc: true,
        app_id: f.host.apps.read().unwrap()[0].id(),
        width: 1280,
        height: 720,
        fps: 60,
        hdr: false,
        audio_channels: 2,
        guest_room: false,
        output: None,
    }
}

fn running(f: &Fixture, owner: &str) {
    let app = f.host.apps.read().unwrap()[0].clone();
    let mut game =
        butterpollo_stream::process::RunningApp::with_environment(&app, Default::default())
            .unwrap();
    game.owner = owner.into();
    game.mark_launching();
    *f.host.current_app.lock().unwrap() = Some(game);
}

fn args(f: &Fixture) -> Args {
    Args::from([
        (
            "appid".into(),
            f.host.apps.read().unwrap()[0].id().to_string(),
        ),
        ("rikey".into(), "11".repeat(16)),
        ("rikeyid".into(), "-1".into()),
        ("corever".into(), "1".into()),
        ("mode".into(), "1280x720x60".into()),
        ("rlAutoRateKbps".into(), "28284".into()),
        ("rlAutoRateLink".into(), "0".into()),
        ("rlAutoRatePath".into(), "remote".into()),
    ])
}

/// `start` blocks as the server's blocking threads do, so only the body is read in a runtime: in
/// one, the D-Bus calls of a launch on Linux panic when Nightjar is built along.
fn body(response: Response) -> String {
    let bytes = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(axum::body::to_bytes(response.into_body(), 8192))
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn released(h: &Shared) {
    assert!(h.launch_transition.try_lock().is_ok());
    assert!(h.launch_cancellation().is_none());
    assert!(h.sessions.try_lock().unwrap().pending.is_empty());
    assert!(h.app_display.try_lock().unwrap().is_empty());
    let fake = h.reconnect_fixture().unwrap();
    assert_eq!(fake.displays.load(Acquire), 0);
    assert_eq!(fake.audios.load(Acquire), 0);
}

#[test]
fn browser_checks_pause_conflicts_before_app_lookup_and_room_occupancy() {
    for room in [false, true] {
        let f = fixture();
        let mut r = browser(&f);
        let h = &f.host;
        let playing = f.session(r.client.clone(), Role::Stream);
        r.guest_room = room;
        r.app_id = u32::MAX;
        r.pause_and_play = Some("old".into());
        r.continue_from = (!room).then(|| butterpollo_session::webrtc::protocol::ContinueFrom {
            launch: "old".into(),
            device: "other".into(),
        });
        assert_eq!(
            launch_webrtc(h, r).err(),
            Some(WebRtcLaunchError::SessionActive(
                butterpollo_stream::quick_suspend::switch::REFUSED.into()
            ))
        );
        let mut r = browser(&f);
        r.guest_room = true;
        assert_eq!(
            launch_webrtc(h, r).err(),
            Some(WebRtcLaunchError::SessionActive(
                "A stream is already active; stop it before opening this PC to guests".into()
            ))
        );
        assert!(!playing.stopping());
        released(h);
    }
}

#[test]
fn access_ends_browser_queue_uses_the_grant_changed_during_launch() {
    let f = fixture();
    let mut r = browser(&f);
    r.client = Client::paired_over_webrtc("Browser".into(), "browser", "key");
    r.client.perm = u32::MAX;
    running(&f, "owner");
    r.guest_room = true;
    let mut current = r.client.clone();
    current.set_access_duration(Some(butterpollo_session::state::access::FOUR_HOURS));
    f.host.paired.write().unwrap().clients[0] = current.clone();
    let launch = launch_webrtc(&f.host, r).unwrap();
    assert_eq!(launch.client.access_end(), current.access_end());
    let sessions = f.host.sessions.lock().unwrap();
    assert_eq!(
        sessions.pending[&launch.id].client.access_end(),
        current.access_end()
    );
}

#[test]
fn browser_room_uses_the_hosts_display_and_keeps_the_game() {
    let f = fixture();
    let mut r = browser(&f);
    running(&f, "owner");
    r.guest_room = true;
    r.app_id = u32::MAX;
    r.output = Some("  screen  ".into());
    let h = &f.host;
    let launch = launch_webrtc(h, r).unwrap();
    assert!(launch.is_guest_room() && launch.host_audio);
    assert_eq!(launch.guest_room_output(), Some("screen"));
    assert_eq!(launch.background, Some(false));
    assert_eq!(launch.app_id, 0);
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().owner,
        "owner"
    );
    assert_eq!(
        h.reconnect_fixture()
            .unwrap()
            .resources_retained
            .load(Acquire),
        0
    );
}

#[test]
fn both_launches_queue_before_display_then_roll_back_at_the_second_session_check() {
    for web in [false, true] {
        let f = fixture();
        let r = browser(&f);
        let h = &f.host;
        let fake = h.reconnect_fixture().unwrap();
        fake.disconnect_during_preparation
            .store(true, std::sync::atomic::Ordering::Release);
        let host = Arc::downgrade(h);
        *fake.during_display_preparation.lock().unwrap() = Some(Box::new(move || {
            let h = host.upgrade().unwrap();
            assert!(h.launch_transition.try_lock().is_err());
            assert!(h.launch_cancellation().is_some());
            assert!(h.paired.try_write().is_ok());
            let sessions = h.sessions.try_lock().unwrap();
            assert_eq!(sessions.pending.len(), 1);
            let pending = sessions.pending.values().next().unwrap();
            assert!(pending.preparing.load(Acquire));
            assert!(pending.preparation.try_lock().unwrap().is_some());
            assert!(h.current_app.try_lock().unwrap().is_none());
            assert_eq!(
                h.reconnect_fixture().unwrap().session_checks.load(Acquire),
                1
            );
        }));
        if web {
            assert!(
                matches!(launch_webrtc(h, r), Err(WebRtcLaunchError::Failed(s)) if s.contains("disconnected"))
            );
        } else {
            let xml = body(start(h.clone(), f.connection(true), args(&f), false));
            assert!(xml.contains("disconnected"), "{xml}");
        }
        assert_eq!(fake.session_checks.load(Acquire), 2);
        assert_eq!(fake.apps_prepared.load(Acquire), 1);
        assert_eq!(fake.resources_retained.load(Acquire), 0);
        assert!(h.current_app.lock().unwrap().is_none());
        released(h);
    }
}

#[test]
fn losing_guest_admission_during_display_unwinds_even_after_preparation_succeeds() {
    let f = fixture();
    f.client(u32::MAX);
    running(&f, "owner");
    let h = &f.host;
    h.config
        .write()
        .unwrap()
        .values
        .insert("guest_join".into(), "allow".into());
    let fake = h.reconnect_fixture().unwrap();
    let host = Arc::downgrade(h);
    *fake.during_display_preparation.lock().unwrap() = Some(Box::new(move || {
        let h = host.upgrade().unwrap();
        let id = h
            .sessions
            .lock()
            .unwrap()
            .pending
            .values()
            .next()
            .unwrap()
            .guest()
            .unwrap();
        h.device_guests.kick(&h, id).unwrap();
    }));
    let xml = body(start(h.clone(), f.connection(true), args(&f), false));
    assert!(xml.contains("<gamesession>0</gamesession>"), "{xml}");
    assert_eq!(fake.session_checks.load(Acquire), 2, "{xml}");
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().owner,
        "owner"
    );
    released(h);
}

#[test]
fn only_a_fresh_primary_launch_gets_an_auto_rate_check() {
    for kind in ["launch", "resume", "running", "join", "second"] {
        let f = fixture();
        let client = f.client(u32::MAX);
        let mut c = f.connection(true);
        let mut args = args(&f);
        if matches!(kind, "resume" | "running" | "join") {
            running(&f, &client.uuid);
        }
        if kind == "running" {
            args.insert(
                "appid".into(),
                remote::running_game_id(f.host.apps.read().unwrap()[0].id()).to_string(),
            );
        }
        c.second_screen = kind == "second";
        let xml = body(start(f.host.clone(), c, args, kind == "resume"));
        assert!(xml.contains("status_code=\"200\""), "{kind} {xml}");
        assert_eq!(
            xml.contains("<autoRateCheck>"),
            kind == "launch",
            "{kind} {xml}"
        );
    }
}

#[test]
fn vsync_disabled_ignores_the_display_and_clears_a_previous_warning() {
    let f = fixture();
    let l = f.launch(f.client(u32::MAX), Role::Stream);
    f.host.reconnect_fixture().unwrap().prepare(&l);
    // The fixture panics on a native display query.
    l.warnings.set("driver_vsync", "old");
    let hold = force_vsync(&f.host, &request(&args(&f)), None, &l);
    assert!(launch_warning(&l, None).is_none());
    drop(hold);
    force_vsync(&f.host, &request(&args(&f)), None, &l).keep();
}

// The fixture deliberately bypasses native display reads and driver writes.
// Guard the order around those calls, including the end of the preparation lock.
#[test]
fn physical_mode_is_rechecked_after_commands_before_committing_the_vsync_hold() {
    let mut source = include_str!("../../../../stream/src/launch.rs")
        .split_once("fn launch_back_half(")
        .unwrap()
        .1;
    for step in [
        "card_answers(",
        "split_games::check_app(",
        "let mut session;",
        "pause_before_launch(",
        "let mut launch = launch;",
        "ask_before_replacing(",
        "sessions.supersede(",
        "h.paired.read()",
        "h.sessions.lock()",
        "recheck_launch_client(",
        "sessions.queue(",
        "drop(canceled)",
        "prepare_launch_display(",
        "prepare_best_effort(",
        "force_vsync(",
        "prepare_launch_app(",
        "if let Some(running) = &prepared_app",
        "!prep.prepared().on_virtual_display()",
        "clone(&prep.prepared().display));",
        "display.recheck_mode_after_prep(running.ran_prep_command())",
        "wait_for_conversion(",
        "check_streaming_session(",
        "drop(prepared_app)",
        "if stopped()",
        "pending.created =",
        "retain_launch_app(",
        "vsync.keep()",
        "controllers.keep()",
        "drop(preparing)",
    ] {
        source = source
            .split_once(step)
            .unwrap_or_else(|| panic!("missing or out of order: {step}"))
            .1;
    }
}

#[test]
fn the_turn_ends_before_unlock_and_guests_never_wait_under_it() {
    let source = include_str!("../../../../stream/src/launch.rs");
    let turn = source
        .split_once("struct Turn<")
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0;
    assert!(turn.find("_started:").unwrap() < turn.find("_transition:").unwrap());
    let mut before = include_str!("../../../../stream/src/launch.rs")
        .split_once("fn start_stream<")
        .unwrap()
        .1;
    for step in [
        "game_settings::adopt(",
        "remote_game(",
        "validate_launch_client(",
        "h.usb.launching(",
        "h.device_guests.gate(",
        "h.stop_launch(",
        "h.launch_transition.lock()",
        "requires_guest_gate(",
        "drop(transition)",
        "gate_attempts >= 3",
        "h.auto_rate.cancel_idle()",
        "h.launch_started(",
        "h.clear_failure(",
        "check_streaming_session(",
        "h.request_codec_probe()",
        "h.ask_pyrowave()",
        "validate_launch_request(",
        "resolve_launch_app(",
        "requires_guest_gate(",
        "session_return::bind(",
        "launch_back_half(",
        "guest_live(",
        "pending.remove(",
        "drop(canceled)",
        "drop(previous)",
        "unplug_guest_pad(",
        "auto_rate::launch(",
    ] {
        before = before
            .split_once(step)
            .unwrap_or_else(|| panic!("missing or out of order: {step}"))
            .1;
    }
    let mut web = source.split_once("fn launch_webrtc(").unwrap().1;
    for step in [
        "h.stop_launch(",
        "h.launch_transition.lock()",
        "game_settings::adopt(",
        "h.launch_started(",
        "check_streaming_session(",
        "h.request_codec_probe()",
        "resolve_launch_app(",
        "wait_for_startup_codecs_blocking(",
        "continue_from_home(",
        "launch_back_half(",
    ] {
        web = web
            .split_once(step)
            .unwrap_or_else(|| panic!("missing or out of order: {step}"))
            .1;
    }
}

#[cfg(windows)]
#[test]
fn a_pair_without_the_whole_display_refuses_before_changing_a_stream() {
    use butterpollo_session::split_games::{COMMAND, KEY};
    let f = fixture();
    let mut r = browser(&f);
    let h = &f.host;
    let playing = f.session(r.client.clone(), Role::Stream);
    let mut app = h.apps.read().unwrap()[0].clone();
    app.cmd = COMMAND.into();
    app.extra.insert(
        KEY.into(),
        json!({
            "first": r"C:\Games\One.exe", "second": r"C:\Games\Two.exe", "layout": "top-bottom"
        }),
    );
    r.client.extra.insert(
        "config_overrides".into(),
        json!({"output_name":"window:example"}),
    );
    let mut launch = f.launch(r.client, Role::Stream);
    launch.isolated = true;
    let error = launch_back_half(
        h,
        &request(&args(&f)),
        launch,
        Some(app),
        None,
        false,
        remote::Owner::None,
        None,
        &mut None,
        |_, _, _| {},
    )
    .err()
    .unwrap();
    assert_eq!(
        launch_steps::status(error.downcast_ref::<LaunchRefusal>().unwrap()),
        400
    );
    assert!(!playing.stopping());
    released(h);
}

#[test]
fn bad_launch_values_fail_at_the_original_stage_in_the_original_order() {
    let f = fixture();
    f.client(u32::MAX);
    let mut args = args(&f);
    let app = args["appid"].clone();
    for key in [
        "rikey",
        "rikeyid",
        "appid",
        "rlFecPercentage",
        "rlHdrDynamic",
        "rlRateChange",
        "rlDisplayScale",
    ] {
        args.insert(key.into(), "bad".into());
    }
    args.insert("rikey".into(), "11".into());
    for (key, fixed, why) in [
        ("rikey", "11".repeat(16), "invalid stream key length"),
        ("rikeyid", "-2147483648".into(), "stream key ID must be"),
        ("appid", app, "application not found"),
        ("rlFecPercentage", "10".into(), "invalid rlFecPercentage"),
        ("rlHdrDynamic", "0".into(), "invalid rlHdrDynamic"),
        ("rlRateChange", "1".into(), "invalid rlRateChange"),
        ("rlDisplayScale", "100".into(), "invalid rlDisplayScale"),
    ] {
        let xml = body(start(
            f.host.clone(),
            f.connection(true),
            args.clone(),
            false,
        ));
        assert!(xml.contains(why), "{why} missing in {xml}");
        args.insert(key.into(), fixed);
        released(&f.host);
    }
}
