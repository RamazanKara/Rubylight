//! Unit tests for multi-client guest joins and keyboard/mouse takeover.

use super::*;
use crate::state::test_support::Fixture;
use butterpollo_session::session::Role;

/// Guest device `device` in the running game with `permission`, and its stream.
pub(crate) fn guest_session(
    f: &Fixture,
    device: &str,
    permission: Permission,
) -> (u32, Arc<Session>) {
    let guests = &f.host.device_guests;
    let mut client = f.client(u32::MAX);
    client.uuid = device.into();
    let mut launch = f.launch(client, Role::Stream);
    let Admission::Granted { id, .. } = ({
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        state.admit(
            device,
            device,
            JoinPolicy::Allow,
            permission,
            unix_now(),
            Instant::now(),
        )
    }) else {
        panic!("expected guest to be admitted");
    };
    launch.options.guest = Some(id);
    assert!(guests.joined(id, &launch));
    (id, Session::new(launch, Default::default()))
}

#[test]
fn joined_rejects_unknown_or_ended_guests_without_recording_pads() {
    let f = Fixture::new();
    let mut guest_client = f.client(0);
    guest_client.uuid = "guest-device".into();
    let mut launch = f.launch(guest_client, Role::Stream);
    launch.options.guest = Some(42);

    let guests = &f.host.device_guests;
    assert!(!guests.joined(42, &launch));
    assert!(locked(&guests.pads).is_empty());
    assert!(!guests.streaming.load(Ordering::Acquire));

    // Admit a valid guest, then confirm joined returns true and records its pad.
    let Admission::Granted { id, .. } = ({
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        state.admit(
            "guest-device",
            "Guest",
            JoinPolicy::Allow,
            Permission::ControllerKeyboardMouse,
            unix_now(),
            Instant::now(),
        )
    }) else {
        panic!("expected guest to be admitted");
    };
    launch.options.guest = Some(id);
    assert!(guests.joined(id, &launch));
    assert!(locked(&guests.pads).contains_key(&id));
    assert!(guests.streaming.load(Ordering::Acquire));
}

/// The place ends while the second screen starts: the first screen's controllers are still
/// listed, so that they are unplugged.
#[test]
fn a_refused_second_screen_leaves_the_first_ones_controllers_listed() {
    let f = Fixture::new();
    let guests = &f.host.device_guests;
    let mut client = f.client(0);
    client.uuid = "guest-device".into();
    let Admission::Granted { id, .. } = ({
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        state.admit(
            "guest-device",
            "Guest",
            JoinPolicy::Allow,
            Permission::Controller,
            unix_now(),
            Instant::now(),
        )
    }) else {
        panic!("expected guest to be admitted");
    };
    let [first, second] = [client.clone(), client.second_screen()].map(|client| {
        let mut launch = f.launch(client, Role::Stream);
        launch.options.guest = Some(id);
        launch
    });
    assert!(guests.joined(id, &first));
    guests.kick(&f.host, id).unwrap();
    assert!(!guests.joined(id, &second));
    assert!(locked(&guests.pads)[&id].contains(&crate::controller_sessions::key(&first)));
    guests.unplug_guest_pad(&f.host, id);
    assert!(locked(&guests.pads).is_empty());
}

/// A guest whose connection was lost keeps its place without a stream; its Nightjar asks why the
/// stream ended before it reconnects by itself.
#[test]
fn a_guest_without_a_stream_learns_why_its_place_ended() {
    let f = Fixture::new();
    let guests = &f.host.device_guests;
    let join = |device: &str, streams: bool| {
        let mut client = f.client(0);
        client.uuid = device.into();
        let mut launch = f.launch(client, Role::Stream);
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        let Admission::Granted { id, .. } = state.admit(
            device,
            "Guest",
            JoinPolicy::Allow,
            Permission::Controller,
            unix_now(),
            Instant::now(),
        ) else {
            panic!("expected guest to be admitted");
        };
        drop(state);
        launch.options.guest = Some(id);
        assert!(guests.joined(id, &launch));
        if !streams {
            locked(&guests.state).left(&launch.id);
        }
        id
    };
    for streams in [false, true] {
        let kicked = join("kicked", streams);
        let blocked = join("blocked", streams);
        guests.kick(&f.host, kicked).unwrap();
        guests.revoke(&f.host, blocked).unwrap();
        let reason = |device| f.host.last_failure(device);
        assert_eq!(reason("kicked").as_deref(), Some(policy::KICKED));
        assert_eq!(reason("blocked").as_deref(), Some(policy::REVOKED));
        assert_eq!(reason("someone-else"), None);
        f.host.clear_failure("kicked");
        assert_eq!(reason("kicked"), None, "a start of its own is a new one");
        let _ = locked(&guests.state).follow_game(None);
    }

    // Its time ended while it was away.
    let _ = locked(&guests.state).follow_game(Some(("game-2", "parity-device")));
    let now = unix_now();
    {
        let mut state = locked(&guests.state);
        let asked = Instant::now();
        let Admission::Waiting { id } = state.admit(
            "late",
            "Guest",
            JoinPolicy::Ask,
            Permission::Controller,
            now,
            asked,
        ) else {
            panic!("expected the guest to wait");
        };
        let stay = policy::MIN_LIFETIME;
        assert!(state.approve_at(id, Permission::Controller, Some(stay), now, asked));
    }
    let over = Expired::take(
        &mut locked(&guests.state),
        now + policy::MIN_LIFETIME.as_secs(),
    );
    assert!(over.launches.is_empty());
    over.end(&f.host);
    assert_eq!(
        f.host.last_failure("late").as_deref(),
        Some(policy::EXPIRED)
    );

    // A stream it runs as no guest goes on, and reconnects when its connection is lost.
    let mut client = f.client(0);
    client.uuid = "kicked".into();
    let remote_input = f.session(client.clone(), Role::InputOnly);
    f.host.clear_failure("kicked");
    let kicked = join("kicked", false);
    guests.kick(&f.host, kicked).unwrap();
    assert_eq!(f.host.last_failure("kicked"), None);
    let over = Expired {
        devices: vec!["kicked".into()],
        launches: Vec::new(),
    };
    over.end(&f.host);
    assert_eq!(f.host.last_failure("kicked"), None);

    // The same for one that is about to start.
    remote_input.stop();
    let starting = f.launch(client, Role::InputOnly);
    let id = starting.id.clone();
    drop(f.host.sessions.lock().unwrap().queue(starting).unwrap());
    let kicked = join("kicked", false);
    guests.kick(&f.host, kicked).unwrap();
    assert_eq!(f.host.last_failure("kicked"), None);

    // One that is ending, or whose client never came, does not go on: the reason stays.
    {
        let mut sessions = f.host.sessions.lock().unwrap();
        let abandoned = sessions.pending.get_mut(&id).unwrap();
        abandoned.created -= butterpollo_session::session::LAUNCH_WAIT;
    }
    let kicked = join("kicked", false);
    guests.kick(&f.host, kicked).unwrap();
    assert_eq!(
        f.host.last_failure("kicked").as_deref(),
        Some(policy::KICKED)
    );
    drop(f.host.sessions.lock().unwrap().pending.remove(&id));
}

/// Dual screen mode: the second screen streams beside the first, in the same guest place.
#[test]
fn a_guests_streams_end_on_both_screens() {
    let f = Fixture::new();
    let guests = &f.host.device_guests;
    let ways: [(&str, &dyn Fn(u32)); 4] = [
        (policy::KICKED, &|id| guests.kick(&f.host, id).unwrap()),
        (policy::REVOKED, &|id| guests.revoke(&f.host, id).unwrap()),
        (policy::EXPIRED, &|_| {
            let end = unix_now() + policy::MIN_LIFETIME.as_secs() + 1;
            let over = Expired::take(&mut locked(&guests.state), end);
            over.end(&f.host);
        }),
        (policy::REVOKED, &|_| {
            guests.remove_device(&f.host, "guest-device");
        }),
    ];
    for (reason, end) in ways {
        for starting in [false, true] {
            let mut client = f.client(0);
            client.uuid = "guest-device".into();
            let id = {
                let mut state = locked(&guests.state);
                let _ = state.follow_game(None);
                let _ = state.follow_game(Some(("game", "parity-device")));
                let asked = Instant::now();
                let Admission::Waiting { id } = state.admit(
                    "guest-device",
                    "Guest",
                    JoinPolicy::Ask,
                    Permission::Controller,
                    unix_now(),
                    asked,
                ) else {
                    panic!("expected the guest to wait");
                };
                let stay = Some(policy::MIN_LIFETIME);
                assert!(state.approve(id, Permission::Controller, stay, unix_now()));
                id
            };
            let [first, second] = [client.clone(), client.second_screen()].map(|client| {
                let mut launch = f.launch(client, Role::Stream);
                launch.options.guest = Some(id);
                let canceled = f.host.sessions.lock().unwrap().queue(launch.clone());
                assert!(canceled.unwrap().is_empty(), "the screens stream together");
                assert!(guests.joined(id, &launch));
                launch
            });
            assert_eq!(locked(&guests.pads)[&id].len(), 2);
            let start = |launch: &Launch| {
                let mut sessions = f.host.sessions.lock().unwrap();
                sessions.start(launch.clone(), Default::default()).unwrap()
            };
            let mut streams = vec![start(&first)];
            if !starting {
                streams.push(start(&second));
            }
            end(id);
            for stream in &streams {
                assert!(stream.stopping(), "{reason}, starting: {starting}");
                assert_eq!(stream.failure().as_deref(), Some(reason));
            }
            let mut sessions = f.host.sessions.lock().unwrap();
            assert!(sessions.pending.is_empty(), "{reason}: it still starts");
            sessions.active.clear();
        }
    }
}

#[test]
fn kbm_transfer_away_from_owner_records_owner_release() {
    let f = Fixture::new();
    let owner_client = f.client(0);
    let owner = f.session(owner_client, Role::Stream);
    let mut guest_client = f.client(0);
    guest_client.uuid = "guest-device".into();
    let mut guest_launch = f.launch(guest_client, Role::Stream);

    let guests = &f.host.device_guests;
    let Admission::Granted { id, .. } = ({
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        state.admit(
            "guest-device",
            "Guest",
            JoinPolicy::Allow,
            Permission::ControllerKeyboardMouse,
            unix_now(),
            Instant::now(),
        )
    }) else {
        panic!("expected guest to be admitted");
    };
    guest_launch.options.guest = Some(id);
    assert!(guests.joined(id, &guest_launch));
    let guest = Session::new(guest_launch, Default::default());

    // Owner holds pointer, then gives it to the guest: owner releases held mouse buttons only.
    assert_eq!(locked(&guests.kbm).holder(), Source::Owner);
    guests.give_keyboard_mouse(Some(id)).unwrap();
    assert_eq!(guests.take_release(&owner), Some(ReleaseKind::Mouse));
    assert_eq!(guests.take_release(&owner), None);
    assert_eq!(guests.take_release(&guest), None);

    // Owner takes pointer back by sending mouse input: guest releases mouse buttons only.
    let mouse_perm = butterpollo_input_policy::input::required_permission(
        &butterpollo_input_policy::input::Input::Relative { x: 1, y: 1 },
    );
    assert!(guests.admits(&owner, mouse_perm));
    assert_eq!(guests.take_release(&guest), Some(ReleaseKind::Mouse));
    assert_eq!(guests.take_release(&owner), None);

    // Guest takes pointer via admits once handoff idle elapses: owner releases mouse buttons only.
    {
        let mut kbm = locked(&guests.kbm);
        let past = Instant::now() - policy::HANDOFF_IDLE - Duration::from_secs(1);
        assert_eq!(kbm.input(Source::Owner, past), Verdict::Accept);
    }
    assert!(guests.admits(&guest, mouse_perm));
    assert_eq!(guests.take_release(&owner), Some(ReleaseKind::Mouse));
    assert_eq!(guests.take_release(&owner), None);
}

#[test]
fn kbm_transfer_away_from_owner_notifies_every_owner_session() {
    let f = Fixture::new();
    let owner_client = f.client(0);
    let owner_stream = f.session(owner_client.clone(), Role::Stream);
    let owner_input = f.session(owner_client, Role::InputOnly);
    let mut guest_client = f.client(0);
    guest_client.uuid = "guest-device".into();
    let mut guest_launch = f.launch(guest_client, Role::Stream);

    let guests = &f.host.device_guests;
    let Admission::Granted { id, .. } = ({
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        state.admit(
            "guest-device",
            "Guest",
            JoinPolicy::Allow,
            Permission::ControllerKeyboardMouse,
            unix_now(),
            Instant::now(),
        )
    }) else {
        panic!("expected guest to be admitted");
    };
    guest_launch.options.guest = Some(id);
    assert!(guests.joined(id, &guest_launch));

    guests.give_keyboard_mouse(Some(id)).unwrap();
    assert_eq!(guests.take_release(&owner_stream), Some(ReleaseKind::Mouse));
    assert_eq!(guests.take_release(&owner_input), Some(ReleaseKind::Mouse));
    assert_eq!(guests.take_release(&owner_stream), None);
    assert_eq!(guests.take_release(&owner_input), None);
}

/// Dual screen mode: each of the guest's two streams holds keys and buttons of its own.
#[test]
fn a_guest_lets_go_on_both_screens() {
    let f = Fixture::new();
    let guests = &f.host.device_guests;
    let mut client = f.client(0);
    client.uuid = "guest-device".into();
    let Admission::Granted { id, .. } = ({
        let mut state = locked(&guests.state);
        let _ = state.follow_game(Some(("game-1", "parity-device")));
        state.admit(
            "guest-device",
            "Guest",
            JoinPolicy::Allow,
            Permission::ControllerKeyboardMouse,
            unix_now(),
            Instant::now(),
        )
    }) else {
        panic!("expected guest to be admitted");
    };
    let [first, second] = [client.clone(), client.second_screen()].map(|client| {
        let mut launch = f.launch(client, Role::Stream);
        launch.options.guest = Some(id);
        assert!(guests.joined(id, &launch));
        Session::new(launch, Default::default())
    });

    // The mouse passes back to the PC.
    guests.give_keyboard_mouse(Some(id)).unwrap();
    guests.local_input();
    for screen in [&second, &first] {
        assert_eq!(guests.take_release(screen), Some(ReleaseKind::Mouse));
        assert_eq!(guests.take_release(screen), None, "once each");
    }
    assert!(locked(&guests.release).is_empty());

    // It loses keyboard and mouse while one screen has not let go of the mouse yet.
    guests.give_keyboard_mouse(Some(id)).unwrap();
    guests.local_input();
    assert_eq!(guests.take_release(&first), Some(ReleaseKind::Mouse));
    guests
        .set_permission(&f.host, id, Permission::Controller)
        .unwrap();
    for screen in [&first, &second] {
        assert_eq!(
            guests.take_release(screen),
            Some(ReleaseKind::KeyboardMouse)
        );
    }

    // A screen that closed first keeps nobody waiting.
    guests.release_later(Source::Guest(id), ReleaseKind::KeyboardMouse);
    let still_open: BTreeSet<String> = [first.launch.id.clone()].into();
    assert_eq!(
        guests.take_release(&first),
        Some(ReleaseKind::KeyboardMouse)
    );
    guests.reconcile_releases(&still_open, &BTreeSet::new(), true, 0);
    assert!(locked(&guests.release).is_empty());
}

#[test]
fn shared_keyboard_allows_concurrent_input_while_mouse_handoff_and_revoke_distinguish_releases() {
    let f = Fixture::new();
    let owner_client = f.client(0);
    let owner = f.session(owner_client, Role::Stream);

    let guests = &f.host.device_guests;
    let spawn_guest = |device, permission| guest_session(&f, device, permission);

    let (kbm_id, kbm_guest) = spawn_guest("guest-kbm", Permission::ControllerKeyboardMouse);
    let (_pad_id, pad_guest) = spawn_guest("guest-pad", Permission::Controller);
    let (_view_id, view_guest) = spawn_guest("guest-view", Permission::View);

    let key_perm = butterpollo_input_policy::input::KEYBOARD_PERMISSION;
    let mouse_perm = butterpollo_input_policy::input::required_permission(
        &butterpollo_input_policy::input::Input::Relative { x: 1, y: 0 },
    );

    // Even right after the owner uses the mouse, a keyboard-permitted guest can press keys
    // concurrently without waiting for HANDOFF_IDLE or queueing any release.
    assert!(guests.admits(&owner, mouse_perm));
    assert!(guests.admits(&kbm_guest, key_perm));
    assert!(guests.admits(&owner, key_perm));
    assert_eq!(guests.take_release(&owner), None);
    assert_eq!(guests.take_release(&kbm_guest), None);

    // View and Controller guests are still denied keyboard input.
    assert!(!guests.admits(&pad_guest, key_perm));
    assert!(!guests.admits(&view_guest, key_perm));

    // When the guest holds the mouse and the local PC mouse is bumped, only ReleaseKind::Mouse
    // is queued so the guest's held movement keys stay down.
    guests.give_keyboard_mouse(Some(kbm_id)).unwrap();
    assert_eq!(guests.take_release(&owner), Some(ReleaseKind::Mouse));
    guests.local_input();
    assert_eq!(guests.take_release(&kbm_guest), Some(ReleaseKind::Mouse));
    assert!(guests.admits(&kbm_guest, key_perm));

    // Downgrading the guest's permission queues ReleaseKind::KeyboardMouse (and upgrades any
    // pending Mouse release) so held keys are released too.
    guests.give_keyboard_mouse(Some(kbm_id)).unwrap();
    let _ = guests.take_release(&owner);
    guests.local_input();
    guests
        .set_permission(&f.host, kbm_id, Permission::Controller)
        .unwrap();
    assert_eq!(
        guests.take_release(&kbm_guest),
        Some(ReleaseKind::KeyboardMouse)
    );
    assert!(!guests.admits(&kbm_guest, key_perm));
}

/// The sweeper on a thread, and a channel that hears it return.
fn spawn_sweeper(f: &Fixture) -> (std::thread::JoinHandle<()>, std::sync::mpsc::Receiver<()>) {
    let weak = Arc::downgrade(&f.host);
    let (done, returned) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("test-guests-sweeper".into())
        .spawn(move || {
            sweeper(&weak);
            let _ = done.send(());
        })
        .unwrap();
    (thread, returned)
}

/// Ends the wait for a sweeper that was never woken. It times nothing: an idle sweeper parks
/// without a timeout, so only a wake can end it.
const SWEEPER_HANG: Duration = Duration::from_secs(30);

#[test]
fn sweeper_parks_when_idle_wakes_on_signal_and_exits_promptly_on_stop() {
    let f = Fixture::new();
    assert!(!has_active_work(&f.host));
    let (thread, returned) = spawn_sweeper(&f);

    // Let the sweeper complete its initial pass and park indefinitely on the condvar.
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        !thread.is_finished(),
        "sweeper should stay parked while idle"
    );

    f.host.stop.store(true, Ordering::Release);
    f.host.device_guests.wake_sweeper();
    returned
        .recv_timeout(SWEEPER_HANG)
        .expect("the wake on stop must end the parked sweeper");
    thread.join().unwrap();
}

#[test]
fn sweeper_exits_when_host_drops_without_stop_flag() {
    let f = Fixture::new();
    // Idle: the sweeper parks without a timeout, so only the drop's wake can end it.
    assert!(!has_active_work(&f.host));
    let (thread, returned) = spawn_sweeper(&f);

    std::thread::sleep(Duration::from_millis(50));
    // The fixture's cleanup runs before the Host goes, and takes as long as the disk does.
    drop(f);
    returned
        .recv_timeout(SWEEPER_HANG)
        .expect("dropping the Host must wake and end the sweeper");
    thread.join().unwrap();
}

#[test]
fn guest_rights_follow_the_grant_and_never_add_input_or_pc_controls() {
    for permission in [Permission::Controller, Permission::ControllerKeyboardMouse] {
        let f = Fixture::new();
        let (id, s) = guest_session(&f, "friend", permission);
        let mut device = s.launch.client.clone();
        assert!(
            !f.host.device_guests.usb_allowed(&s),
            "no yes from the owner"
        );
        let mut unanswered = device.clone();
        f.host.device_guests.restrict_guest(&mut unanswered, id);
        unanswered.perm = u32::MAX;
        assert!(!unanswered.allows_usb(), "a guest follows nothing");
        device.extra.insert("allow_usb".into(), true.into());
        device.extra.insert("host_control".into(), true.into());
        f.host.device_guests.restrict_guest(&mut device, id);
        assert!(device.allows(permission.input_mask()));
        assert!(!device.allows_host_control());
        assert_eq!(device.allows_usb(), permission.keyboard_mouse());
        assert_eq!(
            device.allows((1 << 16) | (1 << 17)),
            permission.keyboard_mouse()
        );
        assert_eq!(
            device.perm & ((1 << 20) | butterpollo_session::native::LAUNCH),
            0
        );
        device.perm = butterpollo_session::native::VIEW;
        f.host.device_guests.restrict_guest(&mut device, id);
        assert_eq!(device.perm, butterpollo_session::native::VIEW);
    }
}

#[test]
fn guest_rights_apply_to_input_on_an_earlier_remote_session() {
    let f = Fixture::new();
    let mut device = f.client(u32::MAX);
    device.uuid = "friend".into();
    let remote = f.session(device.second_screen(), Role::InputOnly);
    let allowed = || {
        f.host.device_guests.admits(
            &remote,
            butterpollo_input_policy::input::KEYBOARD_PERMISSION,
        )
    };
    assert!(allowed() && f.host.device_guests.full_access(&remote));
    let (_, guest) = guest_session(&f, "friend", Permission::Controller);
    assert!(!allowed() && !f.host.device_guests.full_access(&remote));
    assert!(
        f.host
            .device_guests
            .admits(&guest, Permission::Controller.input_mask())
    );
}

#[test]
fn kick_revoke_expiry_permission_drop_and_stop_trip_input_gate_immediately() {
    use butterpollo_session::input_dispatch::{Key, Record};

    let f = Fixture::new();
    let guests = &f.host.device_guests;
    let press_mouse = Record::Button {
        button: 1,
        down: true,
    };
    let release_mouse = Record::Button {
        button: 1,
        down: false,
    };
    let press_key = Record::Key {
        code: Key::Virtual(0x41),
        extended: false,
        down: true,
    };
    let release_key = Record::Key {
        code: Key::Virtual(0x41),
        extended: false,
        down: false,
    };

    // 1. Permission downgrade to View immediately trips the registered guest gate
    //    before the control loop ever calls take_release().
    let (id1, g1) = guest_session(&f, "g-perm", Permission::ControllerKeyboardMouse);
    guests.register_input_gate(&g1.launch.id, Source::Guest(id1), g1.input_gate.clone());
    let tok1 = g1.input_gate.snapshot();
    assert!(g1.input_gate.allows_record(tok1, press_key));
    guests
        .set_permission(&f.host, id1, Permission::View)
        .unwrap();
    assert!(!g1.input_gate.allows_record(tok1, press_key));
    assert!(!g1.input_gate.allows_record(tok1, press_mouse));
    assert!(g1.input_gate.allows_record(tok1, release_key));
    assert!(g1.input_gate.allows_record(tok1, release_mouse));

    // 2. Pointer handoff revokes mouse/pointer immediately while keeping keyboard allowed.
    let (id2, g2) = guest_session(&f, "g-handoff", Permission::ControllerKeyboardMouse);
    guests.register_input_gate(&g2.launch.id, Source::Guest(id2), g2.input_gate.clone());
    guests.give_keyboard_mouse(Some(id2)).unwrap();
    let tok2 = g2.input_gate.snapshot();
    guests.give_keyboard_mouse(None).unwrap();
    assert!(!g2.input_gate.allows_record(tok2, press_mouse));
    assert!(g2.input_gate.allows_record(tok2, press_key));
    assert!(g2.input_gate.allows_record(tok2, release_mouse));

    // 3. Kick and revoke stop the session's gate immediately.
    let (id3, g3) = guest_session(&f, "g-kick", Permission::ControllerKeyboardMouse);
    guests.register_input_gate(&g3.launch.id, Source::Guest(id3), g3.input_gate.clone());
    let tok3 = g3.input_gate.snapshot();
    guests.kick(&f.host, id3).unwrap();
    assert!(g3.input_gate.is_stopped());
    assert!(!g3.input_gate.allows_record(tok3, press_key));
    assert!(g3.input_gate.allows_record(tok3, release_key));

    let (id4, g4) = guest_session(&f, "g-revoke", Permission::ControllerKeyboardMouse);
    guests.register_input_gate(&g4.launch.id, Source::Guest(id4), g4.input_gate.clone());
    let tok4 = g4.input_gate.snapshot();
    guests.revoke(&f.host, id4).unwrap();
    assert!(g4.input_gate.is_stopped());
    assert!(!g4.input_gate.allows_record(tok4, press_mouse));

    // 4. Expired::end and direct Session::stop (Leave / fast user switch) stop immediately.
    let (id5, g5) = guest_session(&f, "g-expire", Permission::ControllerKeyboardMouse);
    guests.register_input_gate(&g5.launch.id, Source::Guest(id5), g5.input_gate.clone());
    let over = Expired {
        devices: vec!["g-expire".into()],
        launches: vec![g5.launch.id.clone()],
    };
    over.end(&f.host);
    assert!(g5.input_gate.is_stopped());

    let owner = f.session(f.client(u32::MAX), Role::Stream);
    let tok_owner = owner.input_gate.snapshot();
    assert!(owner.input_gate.allows_record(tok_owner, press_mouse));
    owner.stop();
    assert!(owner.input_gate.is_stopped());
    assert!(!owner.input_gate.allows_record(tok_owner, press_mouse));
    assert!(owner.input_gate.allows_record(tok_owner, release_mouse));
}
