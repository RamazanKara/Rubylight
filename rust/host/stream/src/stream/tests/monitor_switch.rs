//! Unit tests for monitor-switch guardrails and CaptureKey isolation.

use super::super::*;

#[test]
fn monitor_switch_allowed_enforces_role_mode_and_keyboard_permission() {
    use butterpollo_input_policy::input::KEYBOARD_PERMISSION;
    let f = crate::state::test_support::Fixture::new();
    let config = Config::default();

    let allowed = f.client(u32::MAX);
    let owner_stream = f.session(allowed.clone(), Role::Stream);
    // Disallowed before display setup registers an owned monitor-switch target.
    assert!(!monitor_switch_allowed(&owner_stream, &config));
    owner_stream
        .monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(monitor_switch_allowed(&owner_stream, &config));

    // Disallowed roles (even if eligibility were flipped).
    let remote = f.session(allowed.clone(), Role::RemoteMonitor);
    remote
        .monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(!monitor_switch_allowed(&remote, &config));
    let input_only = f.session(allowed.clone(), Role::InputOnly);
    input_only
        .monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(!monitor_switch_allowed(&input_only, &config));

    // Disallowed without keyboard permission.
    let no_kb = f.client(u32::MAX ^ KEYBOARD_PERMISSION);
    let no_kb_session = f.session(no_kb, Role::Stream);
    no_kb_session
        .monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(!monitor_switch_allowed(&no_kb_session, &config));

    // Disallowed for joined guest sessions.
    let mut guest_launch = f.launch(allowed.clone(), Role::Stream);
    guest_launch.options.guest = Some(7);
    let guest = Session::new(guest_launch, Default::default());
    guest
        .monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(!monitor_switch_allowed(&guest, &config));

    // Disallowed for Nucleus Co-op sessions.
    let mut coop_launch = f.launch(allowed, Role::Stream);
    coop_launch.nucleus = Some(butterpollo_session::session::Seat {
        session: 1,
        slot: 0,
    });
    let coop = Session::new(coop_launch, Default::default());
    coop.monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(!monitor_switch_allowed(&coop, &config));

    // Disallowed in background mode.
    let mut background = Config::default();
    butterpollo_session::background::apply(&mut background);
    assert!(!monitor_switch_allowed(&owner_stream, &background));

    // Disallowed for configured single-window capture (`output_name = window:...`).
    let mut window_cfg = Config::default();
    window_cfg.values.insert(
        "output_name".into(),
        r"window:0x1234/56@\\.\DISPLAY1".into(),
    );
    assert!(!monitor_switch_allowed(&owner_stream, &window_cfg));
    #[cfg(target_os = "linux")]
    for mode in ["window", "window_focus"] {
        let config = Config::parse(&format!("capture_window = {mode}")).unwrap();
        assert!(!monitor_switch_allowed(&owner_stream, &config));
        assert_eq!(
            super::super::config::initial_target(&owner_stream, &config, "eDP-1"),
            butterpollo_win_graphics::capture::WAITING_WINDOW
        );
        let display =
            crate::display_session::test_support::retained_on(&f.host, &config, "game", false);
        assert!(Media::switch_scope(&f.host, &owner_stream, &config, &display).is_none());
    }
}

#[test]
fn capture_key_switch_scope_isolates_independent_owners_and_disallowed_roles() {
    let config = Config::default();
    let base = CaptureKey::new("wgc", r"\\.\DISPLAY1", false, &config, "");
    let owner_a = CaptureKey::new("wgc", r"\\.\DISPLAY1", false, &config, "")
        .with_switch_scope(Some("owner-a".into()));
    let owner_a_dup = CaptureKey::new("wgc", r"\\.\DISPLAY1", false, &config, "")
        .with_switch_scope(Some("owner-a".into()));
    let owner_b = CaptureKey::new("wgc", r"\\.\DISPLAY1", false, &config, "")
        .with_switch_scope(Some("owner-b".into()));
    assert_eq!(owner_a, owner_a_dup);
    assert_ne!(owner_a, owner_b);
    assert_ne!(owner_a, base);
}

#[test]
fn switch_scope_shares_capture_across_streams_on_same_virtual_display_and_isolates_separate_ones() {
    let f = crate::state::test_support::Fixture::new();
    let config = Config::default();

    let mut client_a = f.client(u32::MAX);
    client_a.uuid = "device-a".into();
    let session_a = f.session(client_a, Role::Stream);

    let mut client_b = f.client(u32::MAX);
    client_b.uuid = "device-b".into();
    let session_b = f.session(client_b, Role::Stream);

    // Non-guest stream joining device-a's virtual display (e.g. Stream here too on a game)
    // shares device-a's switch_scope so both share one idd-push capture worker.
    let owner_vd =
        crate::display_session::test_support::retained_on(&f.host, &config, "device-a", false);
    let joined_vd =
        crate::display_session::test_support::retained_on(&f.host, &config, "device-a", true);
    assert_eq!(
        Media::switch_scope(&f.host, &session_a, &config, &owner_vd).as_deref(),
        Some("device-a")
    );
    assert_eq!(
        Media::switch_scope(&f.host, &session_b, &config, &joined_vd).as_deref(),
        Some("device-a")
    );

    // Shared virtual display mode: both devices share the shared GUID's capture scope.
    let shared_a =
        crate::display_session::test_support::retained_on(&f.host, &config, "shared-guid", false);
    let shared_b =
        crate::display_session::test_support::retained_on(&f.host, &config, "shared-guid", false);
    assert_eq!(
        Media::switch_scope(&f.host, &session_a, &config, &shared_a),
        Media::switch_scope(&f.host, &session_b, &config, &shared_b)
    );

    // Separate per-client virtual displays (e.g. two Desktop streams) stay isolated.
    let own_b =
        crate::display_session::test_support::retained_on(&f.host, &config, "device-b", false);
    assert_ne!(
        Media::switch_scope(&f.host, &session_a, &config, &owner_vd),
        Media::switch_scope(&f.host, &session_b, &config, &own_b)
    );

    // Independent physical display streams remain isolated by client UUID.
    let phys_a =
        crate::display_session::test_support::retained_output(&f.host, &config, r"\\.\DISPLAY1");
    let phys_b =
        crate::display_session::test_support::retained_output(&f.host, &config, r"\\.\DISPLAY1");
    assert_eq!(
        Media::switch_scope(&f.host, &session_a, &config, &phys_a).as_deref(),
        Some("device-a")
    );
    assert_eq!(
        Media::switch_scope(&f.host, &session_b, &config, &phys_b).as_deref(),
        Some("device-b")
    );

    // Compatible settings on the same shared virtual display produce identical CaptureKeys,
    // while incompatible capture settings (backend, zero-copy) or separate virtual displays
    // still separate CaptureKeys.
    let key_for = |kind: &str,
                   output: &str,
                   hdr: bool,
                   cfg: &Config,
                   session: &Session,
                   ready: &crate::display_session::Ready| {
        CaptureKey::new(kind, output, hdr, cfg, "")
            .with_switch_scope(Media::switch_scope(&f.host, session, cfg, ready))
    };
    let shared_key_a = key_for(
        "idd-push",
        r"\\.\DISPLAY31",
        false,
        &config,
        &session_a,
        &shared_a,
    );
    let shared_key_b = key_for(
        "idd-push",
        r"\\.\DISPLAY31",
        false,
        &config,
        &session_b,
        &shared_b,
    );
    assert_eq!(shared_key_a, shared_key_b);
    assert_eq!(
        key_for(
            "idd-push",
            r"\\.\DISPLAY31",
            false,
            &config,
            &session_a,
            &owner_vd
        ),
        key_for(
            "idd-push",
            r"\\.\DISPLAY31",
            false,
            &config,
            &session_b,
            &joined_vd
        )
    );
    let shared_hdr = key_for(
        "idd-push",
        r"\\.\DISPLAY31",
        true,
        &config,
        &session_b,
        &shared_b,
    );
    assert_eq!(shared_key_a == shared_hdr, cfg!(windows));
    assert_ne!(
        shared_key_a,
        key_for(
            "wgc",
            r"\\.\DISPLAY31",
            false,
            &config,
            &session_b,
            &shared_b
        )
    );
    let mut no_zero_copy = config.clone();
    no_zero_copy
        .values
        .insert("idd_push_zero_copy".into(), "false".into());
    assert_ne!(
        shared_key_a,
        key_for(
            "idd-push",
            r"\\.\DISPLAY31",
            false,
            &no_zero_copy,
            &session_b,
            &shared_b
        )
    );
    assert_ne!(
        key_for(
            "idd-push",
            r"\\.\DISPLAY31",
            false,
            &config,
            &session_a,
            &owner_vd
        ),
        key_for(
            "idd-push",
            r"\\.\DISPLAY32",
            false,
            &config,
            &session_b,
            &own_b
        )
    );
}

#[test]
fn monitor_switch_ownership_and_keyboard_eligibility_cover_returning_owners_and_joined_streams() {
    let f = crate::state::test_support::Fixture::new();
    let config = Config::default();

    let mut owner_client = f.client(u32::MAX);
    owner_client.uuid = "device-a".into();
    let owner_session = f.session(owner_client, Role::Stream);

    let mut other_client = f.client(u32::MAX);
    other_client.uuid = "device-b".into();
    let other_session = f.session(other_client.clone(), Role::Stream);

    let mut guest_launch = f.launch(other_client, Role::Stream);
    guest_launch.options.guest = Some(3);
    let guest_session = Session::new(guest_launch, Default::default());

    let mut app = f.host.apps.read().unwrap()[0].clone();
    app.cmd = "game.exe".into();
    let mut running =
        crate::process::RunningApp::with_environment(&app, Default::default()).unwrap();
    running.owner = "device-a".into();
    running.display = Some("device-a".into());
    *f.host.current_app.lock().unwrap() = Some(running);

    let own_vd =
        crate::display_session::test_support::retained_on(&f.host, &config, "device-a", false);
    let joined_vd =
        crate::display_session::test_support::retained_on(&f.host, &config, "device-a", true);
    let shared_vd =
        crate::display_session::test_support::retained_on(&f.host, &config, "shared-guid", false);

    // Non-joined owners (per-client or shared virtual display) own switching authority.
    assert!(Media::is_monitor_switch_owner(
        &f.host,
        &owner_session,
        &own_vd
    ));
    assert!(Media::is_monitor_switch_owner(
        &f.host,
        &other_session,
        &shared_vd
    ));

    // A returning game owner reattaching to its live display (`joined = true`) regains authority.
    assert!(Media::is_monitor_switch_owner(
        &f.host,
        &owner_session,
        &joined_vd
    ));

    // A joined non-owner Stream-here-too peer and an admitted guest do not own switching authority.
    assert!(!Media::is_monitor_switch_owner(
        &f.host,
        &other_session,
        &joined_vd
    ));
    assert!(!Media::is_monitor_switch_owner(
        &f.host,
        &guest_session,
        &joined_vd
    ));

    // Aligning `monitor_switch_eligible` prevents keyboard shortcuts from being silently swallowed.
    other_session
        .monitor_switch_eligible
        .store(false, std::sync::atomic::Ordering::Release);
    assert!(!monitor_switch_allowed(&other_session, &config));
    owner_session
        .monitor_switch_eligible
        .store(true, std::sync::atomic::Ordering::Release);
    assert!(monitor_switch_allowed(&owner_session, &config));
}

const A: &str = r"\\.\DISPLAY1";
const B: &str = r"\\.\DISPLAY2";
const C: &str = r"\\.\DISPLAY3";

/// A game on the PC's own monitors: `player` plays it, and guests may have joined.
struct SharedGame {
    f: crate::state::test_support::Fixture,
    config: Config,
}

impl SharedGame {
    fn new(player: &str) -> Self {
        let f = crate::state::test_support::Fixture::new();
        let mut app = f.host.apps.read().unwrap()[0].clone();
        app.cmd = "game.exe".into();
        let mut running =
            crate::process::RunningApp::with_environment(&app, Default::default()).unwrap();
        running.owner = player.into();
        *f.host.current_app.lock().unwrap() = Some(running);
        // What the PC is set to stream is not what the player picked.
        let config = Config::parse("output_name = mon-a\nvirtual_display_mode = disabled").unwrap();
        Self { f, config }
    }

    /// `device` streams from the monitor `output`, as a guest where it is not the player.
    fn stream(
        &self,
        device: &str,
        output: &str,
        guest: bool,
    ) -> (Arc<Session>, crate::display_session::StreamPreparation) {
        let mut client = self.f.client(u32::MAX);
        client.uuid = device.into();
        let mut launch = self.f.launch(client, Role::Stream);
        launch.id = format!("{device}-{output}");
        if guest {
            launch.options.guest = Some(1);
        }
        let session = Session::new(launch, Default::default());
        let display = crate::display_session::test_support::stream_on_monitor(
            &self.f.host,
            &self.config,
            output,
            guest,
        );
        let h = &self.f.host;
        let live = (display.display.clone(), None);
        h.app_display.lock().unwrap().insert(device.into(), live);
        let mut sessions = h.sessions.lock().unwrap();
        let id = session.launch.id.clone();
        sessions.active.insert(id, session.clone());
        drop(sessions);
        Media::share_display(h, &session, &self.config, &display.display);
        (session, display)
    }

    fn end(&self, session: &Session) {
        let mut sessions = self.f.host.sessions.lock().unwrap();
        sessions.active.remove(&session.launch.id);
    }
}

/// The guest's launch resolved the monitor the PC is set to. It never sees it: the first picture is
/// the player's, and so is every one after a switch, whoever set the displays up.
#[test]
fn a_guest_follows_the_players_monitor_from_the_first_picture() {
    let game = SharedGame::new("player");
    let h = &game.f.host;
    let (player, played) = game.stream("player", B, false);
    let (friend, joined) = game.stream("friend", A, true);
    assert_eq!(joined.display.output(), B);
    assert_eq!(joined.display.prepared_display_target().0, B);
    assert_eq!(
        *player.switch_scope.read().unwrap(),
        *friend.switch_scope.read().unwrap()
    );
    // One capture serves both.
    let key = |session, display: &crate::display_session::StreamPreparation| {
        CaptureKey::new("wgc", &display.display.output(), false, &game.config, "")
            .with_switch_scope(Media::switch_scope(
                h,
                session,
                &game.config,
                &display.display,
            ))
    };
    assert_eq!(key(&player, &played), key(&friend, &joined));

    for selected in [A, C, B] {
        let before = joined.display.target_revision();
        played.display.apply_monitor_switch(h, &player, selected);
        for (session, display) in [(&player, &played), (&friend, &joined)] {
            assert_eq!(display.display.output(), selected);
            assert_eq!(*session.output.read().unwrap(), selected);
        }
        assert_ne!(joined.display.target_revision(), before);
    }
    // The guest steers nothing.
    assert!(joined.display.apply_monitor_switch(h, &friend, A).is_none());
    assert_eq!(played.display.output(), B);
    h.current_app.lock().unwrap().take();
}

/// The player leaves and comes back on another monitor while the guest stays.
#[test]
fn a_guest_goes_along_when_the_player_returns_on_another_monitor() {
    let game = SharedGame::new("player");
    let (player, played) = game.stream("player", B, false);
    let (_friend, joined) = game.stream("friend", A, true);
    game.end(&player);
    drop(played);
    assert_eq!(
        joined.display.output(),
        B,
        "nothing changes while it is away"
    );

    let before = joined.display.target_revision();
    let (_player, played) = game.stream("player", C, false);
    assert_eq!(played.display.output(), C);
    assert_eq!(joined.display.output(), C);
    assert_ne!(joined.display.target_revision(), before);
    game.f.host.current_app.lock().unwrap().take();
}

/// The player launched on B, switched to A and left. Its guests stay on A, also while its launch is
/// being prepared again, and see B only once the player's stream shows it.
#[test]
fn guests_stay_on_the_monitor_the_player_had_switched_to_when_it_left() {
    let game = SharedGame::new("player");
    let h = &game.f.host;
    let (player, played) = game.stream("player", B, false);
    let (friend, joined) = game.stream("friend", A, true);
    played.display.apply_monitor_switch(h, &player, A);
    let shown = joined.display.capture_target();
    assert_eq!(shown.0, A);
    assert!(!joined.display.waits_for_its_player());

    let kept = played.display.clone();
    game.end(&player);
    drop(played);
    assert_eq!(joined.display.capture_target(), shown, "the same picture");
    assert!(joined.display.waits_for_its_player());
    let (_late, second) = game.stream("late", B, true);
    assert_eq!(second.display.output(), A, "a guest who joins meanwhile");

    // The player's launch comes, and is given up before its stream starts.
    let resumed = kept
        .clone()
        .resume(&h.directory, &game.config, Default::default())
        .unwrap();
    assert_eq!(resumed.display.output(), B, "where its own stream starts");
    assert_eq!(joined.display.capture_target(), shown);
    assert!(joined.display.waits_for_its_player(), "still");
    drop(resumed);
    assert_eq!(joined.display.capture_target(), shown);
    assert!(joined.display.waits_for_its_player());

    let back = kept
        .resume(&h.directory, &game.config, Default::default())
        .unwrap();
    Media::share_display(h, &player, &game.config, &back.display);
    for display in [&back, &joined, &second] {
        assert_eq!(display.display.output(), B, "where the player is again");
    }
    assert!(!joined.display.waits_for_its_player());
    drop(friend);
    h.current_app.lock().unwrap().take();
}

/// Continue here gives the game to another device, whose guests they are from then on.
#[test]
fn guests_go_along_when_the_game_moves_to_another_device() {
    let game = SharedGame::new("player");
    let h = &game.f.host;
    let (player, played) = game.stream("player", B, false);
    let (friend, joined) = game.stream("friend", A, true);
    let (stranger, elsewhere) = game.stream("stranger", A, false);
    // Its connection was just lost: its display is kept, and may still speak for a shared capture.
    let (gone, kept) = game.stream("gone", A, true);
    game.end(&gone);
    h.current_app.lock().unwrap().as_mut().unwrap().owner = "couch".into();
    let (couch, moved) = game.stream("couch", C, false);
    assert_eq!(joined.display.output(), C);
    assert_eq!(kept.display.output(), C);
    assert_eq!(
        *friend.switch_scope.read().unwrap(),
        *couch.switch_scope.read().unwrap()
    );
    moved.display.apply_monitor_switch(h, &couch, A);
    assert_eq!(joined.display.output(), A);
    assert_eq!(*friend.output.read().unwrap(), A);
    // The streams that are nobody's guest stay as they are.
    assert_eq!(played.display.output(), B);
    assert_eq!(elsewhere.display.output(), A);
    assert_ne!(
        *stranger.switch_scope.read().unwrap(),
        *couch.switch_scope.read().unwrap()
    );
    drop(player);
    h.current_app.lock().unwrap().take();
}
