//! Unit tests for the Nucleus Co-op session registry.

use super::*;

fn first_player() -> (Arc<fake::Pc>, Registry, CoopApp, Client, Seat) {
    let pc = Arc::new(fake::Pc::installed());
    let registry = Registry::new(pc.clone());
    let apps = vec![App {
        name: "Portal 2".into(),
        cmd: format!("\"{}\" -novid", fake::EXE),
        working_dir: String::new(),
        prep: Vec::new(),
        computed_id: None,
        aliases: Vec::new(),
        extra: BTreeMap::new(),
    }];
    let coop = registry.entries(&apps, "").remove(0);
    let client: Client = serde_json::from_value(serde_json::json!({
        "name": "Device A",
        "cert": "",
        "uuid": "A",
        "perm": butterpollo_session::state::PLAY_DEVICE_PERMISSION,
    }))
    .unwrap();
    let seat = registry
        .admit(Admission {
            launch: "a",
            client: &client,
            game: Game::Coop(&coop),
            size: (1920, 1080),
            config: &Config::default(),
            warnings: Default::default(),
            release_parked: &|| Ok(()),
            instances: None,
        })
        .unwrap();
    (pc, registry, coop, client, seat)
}

#[test]
fn access_ends_releases_active_and_reserved_coop_seats_without_a_ban() {
    let (_, registry, _, mut client, seat) = first_player();
    let session = registry.instance(seat.session).unwrap();
    registry.release_device(&client.uuid);
    assert_eq!(session.session(|s| s.slot_of(&client.uuid)), None);
    assert_eq!(registry.join(seat.session, &client).unwrap().0, seat.slot);
    registry.leave(seat, "a");
    registry.release_device(&client.uuid);
    client.uuid = "B".into();
    assert_eq!(registry.join(seat.session, &client).unwrap().0, seat.slot);
}

#[test]
fn joining_player_never_gets_rumble_from_before_their_launch() {
    let (pc, registry, coop, mut client, a) = first_player();
    let rumble = |n| PadReport::Feedback {
        id: 0,
        kind: 0x010b,
        data: vec![n],
    };
    let instance = pc.last();
    instance.reports.lock().unwrap().push((1, rumble(1)));
    assert!(registry.feedback(a).is_empty());
    instance
        .reports
        .lock()
        .unwrap()
        .extend([(1, rumble(2)), (0, rumble(3))]);
    client.uuid = "B".into();
    let b = registry
        .admit(Admission {
            launch: "b",
            client: &client,
            game: Game::Coop(&coop),
            size: (1920, 1080),
            config: &Config::default(),
            warnings: Default::default(),
            release_parked: &|| Ok(()),
            instances: None,
        })
        .unwrap();
    assert_eq!(b.slot, 1);
    instance.reports.lock().unwrap().push((1, rumble(4)));
    assert_eq!(registry.feedback(b), [rumble(4)]);
    assert_eq!(registry.feedback(a), [rumble(3)]);
}

#[test]
fn registry_leave_releases_held_controller_before_marking_away() {
    let (pc, registry, _, _, seat) = first_player();
    let instance = registry.instance(seat.session).unwrap();
    instance
        .input(
            "A",
            Input::Controller {
                id: 0,
                active: 1,
                buttons: 0x0010,
                left_trigger: 128,
                right_trigger: 64,
                sticks: [1234, -5678, 0, 0],
            },
        )
        .unwrap();

    registry.leave(seat, "a");

    let inputs = pc.last().inputs.lock().unwrap().clone();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1].0, seat.slot);
    assert!(matches!(
        inputs[1].1,
        Input::Controller {
            buttons: 0,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0, 0, 0, 0],
            ..
        }
    ));
}

#[test]
fn game_folder_probes_always_run_under_user_impersonation_and_refuse_when_unavailable() {
    use std::sync::atomic::Ordering;
    let dir = std::env::temp_dir().join(format!("nucleus-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("indie.exe");
    std::fs::write(&exe, b"MZ").unwrap();
    let app = App {
        name: "Indie".into(),
        cmd: format!("\"{}\"", exe.display()),
        working_dir: String::new(),
        prep: Vec::new(),
        computed_id: None,
        aliases: Vec::new(),
        extra: BTreeMap::new(),
    };

    let pc = Arc::new(fake::Pc::installed());
    let registry = Registry::new(pc.clone());
    // Clear hub catalog so `own_status` runs the game-folder probes.
    pc.catalog.lock().unwrap().games.clear();

    // When impersonation fails, probes refuse without touching disk and are not cached as lasting.
    *pc.user_probe_error.lock().unwrap() = Some("nobody is signed in to Windows".into());
    let refused = registry.own_status(&app).unwrap_err();
    assert!(
        matches!(refused, Missing::Refused { ref reason } if reason.contains("signed-in user")),
        "{refused:?}"
    );
    assert!(
        pc.user_probes.load(Ordering::Relaxed) >= 2,
        "expected metadata + unreal_shipping probes to attempt user impersonation"
    );

    // Once a user is signed in, the same app probes cleanly (was not cached as a lasting error).
    *pc.user_probe_error.lock().unwrap() = None;
    let before = pc.user_probes.load(Ordering::Relaxed);
    let run = registry.own_status(&app).unwrap();
    assert!(run.is_some());
    assert!(
        pc.user_probes.load(Ordering::Relaxed) >= before + 4,
        "expected metadata, unreal_shipping, is_file, and anti_cheat to all run under as_game_user"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_background_refusal_reads_on_after_its_colon() {
    let mid = super::admit::mid_sentence;
    assert_eq!(
        mid("The co-op helper is not ready: x"),
        "the co-op helper is not ready: x"
    );
    assert_eq!(
        mid("Co-op sessions need the service"),
        "co-op sessions need the service"
    );
    assert_eq!(
        mid("Portal 2 refused its hooks"),
        "Portal 2 refused its hooks"
    );
}

mod hsc22_tests {
    use super::super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn own_status_cache_hit_within_ttl_skips_user_impersonation_probes() {
        let dir = std::env::temp_dir().join(format!("nucleus-hsc22-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("indie.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let app = App {
            name: "Indie".into(),
            cmd: format!("\"{}\"", exe.display()),
            working_dir: String::new(),
            prep: Vec::new(),
            computed_id: None,
            aliases: Vec::new(),
            extra: BTreeMap::new(),
        };

        let pc = Arc::new(fake::Pc::installed());
        let registry = Registry::new(pc.clone());
        pc.catalog.lock().unwrap().games.clear();

        let first = registry.own_status(&app).unwrap();
        assert!(first.is_some());
        let probes_after_miss = pc.user_probes.load(Ordering::Relaxed);
        assert!(probes_after_miss >= 4);

        let second = registry.own_status(&app).unwrap();
        assert_eq!(second, first);
        assert_eq!(
            pc.user_probes.load(Ordering::Relaxed),
            probes_after_miss,
            "fresh OWN_STATUS_TTL cache hit must not run user impersonation metadata probes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn second_screen_cannot_claim_a_coop_slot_via_registry_join() {
    let pc = Arc::new(fake::Pc::installed());
    let registry = Registry::new(pc);
    let apps = vec![App {
        name: "Portal 2".into(),
        cmd: format!("\"{}\" -novid", fake::EXE),
        working_dir: String::new(),
        prep: Vec::new(),
        computed_id: None,
        aliases: Vec::new(),
        extra: BTreeMap::new(),
    }];
    let coop = registry.entries(&apps, "").remove(0);
    let client: Client = serde_json::from_value(serde_json::json!({
        "name": "Device A",
        "cert": "",
        "uuid": "A",
        "perm": butterpollo_session::state::PLAY_DEVICE_PERMISSION,
    }))
    .unwrap();
    let seat = registry
        .admit(Admission {
            launch: "a",
            client: &client,
            game: Game::Coop(&coop),
            size: (1920, 1080),
            config: &Config::default(),
            warnings: Default::default(),
            release_parked: &|| Ok(()),
            instances: None,
        })
        .unwrap();

    let second = client.second_screen();
    assert_eq!(
        registry.join(seat.session, &second),
        Err(JoinError::Refused(Refused::NotPermitted))
    );
    let listed = registry.sessions();
    assert_eq!(listed.len(), 1);
    assert!(
        listed[0].session.slots[1].seat.is_none(),
        "second screen must not reserve a free co-op slot"
    );
}

#[test]
fn only_an_away_players_previous_stream_can_resume_until_its_deadline() {
    let (_, registry, _, client, seat) = first_player();
    let mut second = client.clone();
    second.uuid = "B".into();
    assert!(registry.held_coop(&client).is_none());
    registry.join(seat.session, &second).unwrap();
    assert!(registry.held_coop(&second).is_none());
    registry.leave(seat, "a");
    let mut launch_only = client.clone();
    launch_only.perm = butterpollo_session::state::LAUNCH_APPS;
    let held = registry.held_coop(&launch_only).unwrap();
    assert_eq!(held.0, seat.session);
    assert_eq!(held.1.generation, "a");
    let mut revoked = client.clone();
    revoked.perm = 0;
    assert!(registry.held_coop(&revoked).is_none());
    let session = registry.instance(seat.session).unwrap();
    session.session(|s| {
        s.slots[seat.slot].seat.as_mut().unwrap().away_since = Some(Instant::now() - coop::GRACE);
    });
    assert!(registry.held_coop(&client).is_none());
    assert!(registry.join(seat.session, &client).is_err());
    let old = registry.player_launches().remove(0);
    assert!(!registry.release_held_coop(&old));
    assert_eq!(session.session(|s| s.slot_of(&second.uuid)), Some(1));
}

#[test]
fn coop_history_lasts_only_while_someone_is_playing_or_waiting() {
    let (_, registry, _, client, seat) = first_player();
    let mut second = client.clone();
    second.uuid = "B".into();
    registry.join(seat.session, &second).unwrap();
    registry.leave(seat, "a");
    registry.kick(seat.session, seat.slot).unwrap();
    assert!(registry.last_coop(&client.uuid).is_none());

    let (_, registry, _, client, seat) = first_player();
    registry.leave(seat, "a");
    assert!(registry.last_coop(&client.uuid).is_some());
    registry.instance(seat.session).unwrap().session(|s| {
        s.slots[seat.slot].seat.as_mut().unwrap().away_since = Some(Instant::now() - coop::GRACE);
    });
    let (seats, history) = registry.quit_snapshot();
    assert_eq!(
        seats.len(),
        1,
        "the cleanup tick has not yet freed the seat"
    );
    assert!(history.is_empty());
    assert!(registry.last_coop(&client.uuid).is_none());
}
