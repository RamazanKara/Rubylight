//! Background controller acquisition (`STR-02`), guest replay and emulator input.

use super::*;
use butterpollo_session::multiclient::Permission;
use rubylight_wire::input::magic;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

fn loopback_wake_pair() -> (UdpSocket, Arc<UdpSocket>) {
    let rx = UdpSocket::bind("127.0.0.1:0").expect("bind loopback wake receiver");
    rx.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set read timeout");
    let tx = UdpSocket::bind("127.0.0.1:0").expect("bind loopback wake sender");
    tx.connect(rx.local_addr().unwrap())
        .expect("connect loopback wake sender");
    (rx, Arc::new(tx))
}

#[test]
fn async_controller_acquire_does_not_block_caller_holds_pad_input_and_wakes_on_completion() {
    let (wake_rx, wake_tx) = loopback_wake_pair();
    let (started_tx, started_rx) = sync_channel(1);
    let (release_tx, release_rx) = sync_channel(1);
    let mut wait = PadsWait::default();
    let t0 = Instant::now();
    let finished = Arc::new(AtomicBool::new(false));
    let worker_finished = finished.clone();

    assert!(wait.start_with(t0, wake_tx.clone(), move || {
        let _ = started_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(30));
        worker_finished.store(true, Ordering::Release);
        anyhow::bail!("previous controller still unplugging")
    }));
    // The caller returned while the worker is still blocked.
    assert!(!finished.load(Ordering::Acquire));
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("background acquire started");
    assert!(wait.is_waiting());
    assert_eq!(wait.retry_at(), None);
    assert!(wait.poll_pending(Instant::now()).is_none());

    // While acquisition is in flight, mouse/keyboard pass through and pad packets are held.
    let arrival = input::Input::Arrival {
        id: 0,
        kind: 1,
        capabilities: 0,
        buttons: 0,
    };
    let controller = input::Input::Controller {
        id: 0,
        active: 1,
        buttons: 1,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    };
    let mut inputs = vec![
        input::Input::Relative { x: 5, y: -3 },
        arrival.clone(),
        controller.clone(),
    ];
    wait.hold(&mut inputs);
    assert_eq!(inputs.len(), 1);
    assert!(matches!(inputs[0], input::Input::Relative { x: 5, y: -3 }));

    // Releasing the worker wakes the control loop and schedules a retry timer.
    release_tx.send(()).unwrap();
    let mut byte = [0u8; 1];
    assert_eq!(wake_rx.recv(&mut byte).expect("wake received"), 1);

    let failed_at = Instant::now();
    let polled = wait
        .poll_pending(failed_at)
        .expect("completed result ready");
    assert!(polled.is_err());
    assert_eq!(wait.retry_at(), Some(failed_at + PADS_RETRY));
    assert!(wait.is_waiting());

    // Once retry succeeds, held pad inputs replay in order and waiting clears.
    let replayed = wait
        .retry(failed_at + PADS_RETRY, || Ok(()))
        .expect("retry succeeded");
    assert_eq!(replayed.len(), 2);
    assert!(matches!(replayed[0], input::Input::Arrival { id: 0, .. }));
    assert!(matches!(
        replayed[1],
        input::Input::Controller { id: 0, .. }
    ));
    assert!(!wait.is_waiting());
    assert_eq!(wait.retry_at(), None);
}

#[test]
fn dropping_pads_wait_while_acquire_in_flight_skips_spurious_wake() {
    let (wake_rx, wake_tx) = loopback_wake_pair();
    wake_rx
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let (started_tx, started_rx) = sync_channel(1);
    let (release_tx, release_rx) = sync_channel(1);
    let (done_tx, done_rx) = sync_channel(1);

    {
        let mut wait = PadsWait::default();
        assert!(wait.start_with(Instant::now(), wake_tx, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            let _ = done_tx.send(());
            anyhow::bail!("disconnected")
        }));
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker started");
    }

    release_tx.send(()).unwrap();
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker exited cleanly");
    let mut byte = [0u8; 1];
    assert!(
        wake_rx.recv(&mut byte).is_err(),
        "dropped peer must not wake the control loop"
    );
}

fn packet(magic: u32, len: u32) -> Vec<u8> {
    let mut packet = [&(len - 4).to_be_bytes()[..], &magic.to_le_bytes()].concat();
    packet.resize(len as usize, 0);
    packet
}

/// The device's first controller, with a button held.
fn held_button() -> Vec<u8> {
    let mut state = packet(magic::MULTI_CONTROLLER, 34);
    (state[12], state[16]) = (1, 1);
    state
}

fn peer_for(host: &Shared, session: &Arc<Session>) -> ControlPeer {
    ControlPeer::new(
        host,
        &session.launch,
        PeerID(0),
        Some(session.clone()),
        &ControlSeqMemory::default(),
    )
}

/// Pass the packets through the same admission and queue as ENet and direct UDP.
fn queued(host: &Shared, peer: &mut ControlPeer, packets: &[&[u8]]) -> Vec<input::Input> {
    let session = peer.session.clone().unwrap();
    for packet in packets {
        handle_input_packet(host, 0x30, peer, &session, packet, true, &mut Vec::new());
    }
    std::mem::take(&mut peer.inputs)
}

#[test]
fn continue_here_gives_the_former_owner_a_new_guest_peer() {
    use crate::multiclient::{Gate, Join};
    use butterpollo_session::multiclient::{JOIN_SETTING, PERMISSION_SETTING};

    let f = crate::state::test_support::Fixture::new();
    let mut config = f.host.config.write().unwrap();
    config.values.insert(JOIN_SETTING.into(), "allow".into());
    config
        .values
        .insert(PERMISSION_SETTING.into(), "view".into());
    config.values.insert("controller".into(), "false".into()); // No emulator output.
    drop(config);
    let owner = f.client(u32::MAX);
    let mut phone = owner.clone();
    phone.uuid = "phone".into();
    let app = f.host.apps.read().unwrap()[0].clone();
    let mut running =
        crate::process::RunningApp::with_environment(&app, Default::default()).unwrap();
    running.owner = owner.uuid.clone();
    *f.host.current_app.lock().unwrap() = Some(running);

    let guests = &f.host.device_guests;
    let connect = |client| {
        let mut launch = f.launch(client, Role::Stream);
        let join = Join {
            client: &launch.client,
            joins_game: true,
            plain: true,
        };
        if let Gate::Guest { id, .. } = guests.gate(&f.host, &join).unwrap() {
            launch.options.guest = Some(id);
            assert!(guests.joined(id, &launch));
        }
        let s = Session::new(launch, Default::default());
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(s.launch.id.clone(), s.clone());
        peer_for(&f.host, &s)
    };
    let [mut first, mut watching] = [owner.clone(), phone.clone()].map(connect);
    let arrival = packet(magic::CONTROLLER_ARRIVAL, 16);
    let state = held_button();
    let packets: [&[u8]; 2] = [&arrival, &state];
    let expected = packets.map(|packet| input::decode(packet).unwrap());
    assert!(first.announcements.is_none());
    assert!(watching.announcements.is_some());
    assert_eq!(queued(&f.host, &mut first, &packets), expected);
    assert!(queued(&f.host, &mut watching, &packets).is_empty());

    f.host.continue_here(&phone).unwrap();
    assert!(first.session.as_ref().unwrap().stopping());
    assert!(watching.session.as_ref().unwrap().stopping());
    let [mut promoted, mut returning] = [phone, owner].map(connect);
    assert!(promoted.announcements.is_none());
    assert!(returning.announcements.is_some());
    let id = returning.session.as_ref().unwrap().launch.guest().unwrap();
    let next = |peer: &mut ControlPeer| queued(&f.host, peer, &[&state]);
    assert_eq!(next(&mut promoted), expected[1..]);
    // The former owner replays only the new guest's battery, never its old arrival.
    let battery = packet(magic::CONTROLLER_BATTERY, 12);
    assert!(queued(&f.host, &mut returning, &[&battery]).is_empty());
    guests
        .set_permission(&f.host, id, Permission::Controller)
        .unwrap();
    assert_eq!(
        next(&mut returning),
        [input::decode(&battery).unwrap(), expected[1].clone()]
    );
}

#[test]
fn guest_replays_setup_in_order_after_denial_and_each_silent_unplug() {
    use butterpollo_input_policy::input_policy::CTYPE_STEAM;
    use butterpollo_input_policy::steam_pad::{LI_CCAP_STEAM_ATTRIBUTES, SteamAttributes};
    use rubylight_protocol::controller_identity::{
        ControllerIdentity, STEAM_CONTROLLER_2026_PUCK, VALVE,
    };

    let f = crate::state::test_support::Fixture::new();
    let host = &f.host;
    let mut config = host.config.write().unwrap();
    config.values.insert("controller".into(), "false".into()); // No emulator output.
    drop(config);
    let (id, session) = crate::multiclient::tests::guest_session(&f, "phone", Permission::View);
    let mut peer = peer_for(host, &session);
    let guests = &host.device_guests;
    let permission = |value| guests.set_permission(host, id, value).unwrap();
    let identity = ControllerIdentity {
        controller: 0,
        vendor: VALVE,
        product: STEAM_CONTROLLER_2026_PUCK,
    }
    .encode();
    let mut arrival = packet(magic::CONTROLLER_ARRIVAL, 16);
    arrival[9] = CTYPE_STEAM;
    arrival[10..12].copy_from_slice(&LI_CCAP_STEAM_ATTRIBUTES.to_le_bytes());
    let attributes = SteamAttributes {
        valid_mask: 1,
        firmware_build_time: 123,
        ..Default::default()
    }
    .encode();
    let mut battery = packet(magic::CONTROLLER_BATTERY, 12);
    (battery[9], battery[10]) = (2, 80);
    let state = held_button();
    let packets: [&[u8]; 5] = [&identity, &arrival, &attributes, &battery, &state];
    let expected = packets.map(|packet| input::decode(packet).unwrap());
    let pointer = rubylight_protocol::input_repeat::relative_move(4, -2);
    let mut send = |packets: &[&[u8]]| queued(host, &mut peer, packets);
    assert!(send(&packets[..4]).is_empty());
    for epoch in 0..=2 {
        if epoch > 0 {
            // An idle, parked session makes unplug advance the epoch without opening a driver.
            let pool = &host.controller_sessions;
            drop(
                pool.acquire(&session.launch, &Default::default(), false)
                    .unwrap(),
            );
            permission(Permission::View);
        }
        assert_eq!(guests.controller_epoch(&session.launch), epoch);
        permission(Permission::ControllerKeyboardMouse);
        guests.give_keyboard_mouse(Some(id)).unwrap();
        assert_eq!(send(&[&pointer]), [input::decode(&pointer).unwrap()]);
        assert_eq!(send(&[&state]), expected);
        assert_eq!(send(&[&state]), expected[4..]);
    }
}

/// **Controller input** holds for emulators as for games: with it off they lose the controller,
/// a button held at that moment included. A device's own choice counts before the PC's.
#[test]
fn emulators_get_a_controller_only_with_controller_input_on() {
    let f = crate::state::test_support::Fixture::new();
    crate::dsu::start(Some(0), false, &f.host.warnings);
    let connect = |own: serde_json::Value| {
        let mut client = f.client(u32::MAX);
        client.extra.insert("config_overrides".into(), own);
        let session = Session::new(f.launch(client, Role::Stream), Default::default());
        let peer = peer_for(&f.host, &session);
        (session, peer)
    };
    let held = held_button();
    let found = |(session, peer): &mut (Arc<Session>, ControlPeer), pc: bool| {
        let mut config = f.host.config.write().unwrap();
        config.values.insert("controller".into(), pc.to_string());
        drop(config);
        f.host.config_version.fetch_add(1, Ordering::Release);
        handle_input_packet(&f.host, 0x30, peer, session, &held, true, &mut Vec::new());
        crate::dsu::connected()
    };

    let mut plain = connect(serde_json::json!({}));
    assert_eq!(
        [true, false, true].map(|pc| found(&mut plain, pc)),
        [1, 0, 1]
    );
    crate::dsu::forget(&plain.0.launch.id);
    assert_eq!(
        found(&mut connect(serde_json::json!({"controller": false})), true),
        0
    );
    assert_eq!(
        found(&mut connect(serde_json::json!({"controller": true})), false),
        1
    );
}

/// A mouse button or a key as a client sends it.
fn press(magic: u32, code: u8, len: u32) -> Vec<u8> {
    let mut packet = packet(magic, len);
    // A key's code follows its flags.
    packet[if len == 9 { 8 } else { 9 }] = code;
    packet
}

/// "Microphone only" told the player to turn on Mouse and Controllers for a device that had both.
#[test]
fn a_sound_only_session_ignores_input_without_blaming_the_devices_permissions() {
    let f = crate::state::test_support::Fixture::new();
    let refused = |option: Option<&str>| {
        let mut launch = f.launch(f.client(u32::MAX), Role::InputOnly);
        launch.client.perm &= butterpollo_session::mic::ONLY_PERMISSION;
        if let Some(option) = option {
            launch.options.mic_only = option == butterpollo_session::mic::ONLY_OPTION;
            launch.options.speakers_only = option == "rlSpeakersOnly";
        }
        let session = Session::new(launch, Default::default());
        let mut peer = peer_for(&f.host, &session);
        let click = press(8, 1, 9);
        let taken = queued(&f.host, &mut peer, &[&click, &held_button()]);
        assert!(taken.is_empty(), "{taken:?}");
        session.launch.warnings.snapshot().len()
    };
    assert_eq!(
        refused(None),
        2,
        "a device without the permissions hears of it"
    );
    assert_eq!(refused(Some(butterpollo_session::mic::ONLY_OPTION)), 0);
    assert_eq!(refused(Some("rlSpeakersOnly")), 0);
}

/// The owner moves in while a guest's press still waits: nothing may put that button down any
/// more, since the guest's release is no longer let through. Keys are shared and stay.
#[test]
fn a_former_mouse_holders_waiting_input_goes_with_the_handoff() {
    use crate::{multiclient::tests::guest_session, stream::reconnect_harness::Fixture as Seen};
    use input::Input::{Keyboard, MouseButton};

    let f = crate::state::test_support::Fixture::new();
    f.host.set_reconnect_fixture(Arc::new(Seen {
        record_inputs: AtomicBool::new(true),
        ..Default::default()
    }));
    let guests = &f.host.device_guests;
    let owner = f.session(f.client(u32::MAX), Role::Stream);
    let (id, guest) = guest_session(&f, "guest", Permission::ControllerKeyboardMouse);
    let mut peers: HashMap<_, _> = [(PeerID(0), &owner), (PeerID(1), &guest)]
        .map(|(peer, session)| {
            let session = session.clone();
            let known = ControlSeqMemory::default();
            let made = ControlPeer::new(
                &f.host,
                &session.launch,
                peer,
                Some(session.clone()),
                &known,
            );
            (peer, made)
        })
        .into();
    let send = |peers: &mut HashMap<PeerID, ControlPeer>, peer, packet: Vec<u8>| {
        let p = peers.get_mut(&PeerID(peer)).unwrap();
        let s = p.session.clone().unwrap();
        handle_input_packet(&f.host, 0x30, p, &s, &packet, true, &mut Vec::new());
    };
    let (_wake, control_wake) = loopback_wake_pair();
    let (switches, _switched) = sync_channel(1);
    // What one pass of the control loop injects.
    let inject = |peers: &mut HashMap<PeerID, ControlPeer>| {
        let mut menus = crate::couch_menu::Workers::default();
        inject_pending_inputs(
            &f.host,
            &control_wake,
            peers,
            &mut menus,
            &switches,
            None,
            &mut Vec::new(),
        );
        let seen = &f.host.reconnect_fixture().unwrap().forwarded_inputs;
        std::mem::take(&mut *seen.lock().unwrap())
    };
    let count = |seen: &[input::Input], wanted: fn(&input::Input) -> bool| {
        seen.iter().filter(|event| wanted(event)).count()
    };

    guests.give_keyboard_mouse(Some(id)).unwrap();
    send(&mut peers, 1, press(3, 0x57, 14));
    send(&mut peers, 1, press(8, 1, 9));
    // The owner's own click ends the guest's turn; an older handoff must not take it away.
    send(&mut peers, 0, press(8, 3, 9));
    send(&mut peers, 1, press(9, 1, 9));
    let seen = inject(&mut peers);
    assert_eq!(
        count(&seen, |e| matches!(
            e,
            Keyboard {
                key: 0x57,
                down: true,
                ..
            }
        )),
        1
    );
    assert_eq!(
        count(&seen, |e| matches!(
            e,
            MouseButton {
                button: 3,
                down: true
            }
        )),
        1
    );
    assert_eq!(seen.len(), 2, "{seen:?}");

    // Its permission taken away, its waiting keys go too.
    guests.give_keyboard_mouse(Some(id)).unwrap();
    send(&mut peers, 1, press(3, 0x41, 14));
    send(&mut peers, 1, press(8, 1, 9));
    guests
        .set_permission(&f.host, id, Permission::Controller)
        .unwrap();
    let seen = inject(&mut peers);
    assert!(seen.is_empty(), "{seen:?}");
}

#[test]
fn steam_stick_touch_follows_saves_on_the_active_worker() {
    use crate::controller_sessions::{acquire_for, key};
    use butterpollo_session::session::Role;
    let f = crate::state::test_support::Fixture::new();
    let session = f.session(f.client(u32::MAX), Role::Stream);
    let mut peer = peer_for(&f.host, &session);
    let _pads = acquire_for(&f.host, &session.launch, &Default::default()).unwrap();
    let threshold = || {
        f.host
            .controller_sessions
            .policy(&key(&session.launch))
            .unwrap()
            .steam_stick_touch_threshold
    };
    assert_eq!(threshold(), 10);
    for percent in [2, 0, 10] {
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("steam_stick_touch_threshold".into(), percent.to_string());
        let version = f.host.config_version.fetch_add(1, Ordering::Release) + 1;
        follow_stick_touch(&f.host, &mut peer, &session, version);
        assert_eq!(threshold(), percent);
    }
    f.host.apps.write().unwrap()[0].extra.insert(
        "config-overrides".into(),
        serde_json::json!({"steam_stick_touch_threshold": 7}),
    );
    let version = f.host.config_version.fetch_add(1, Ordering::Release) + 1;
    follow_stick_touch(&f.host, &mut peer, &session, version);
    assert_eq!(threshold(), 7, "the running game's override wins");
}

#[test]
fn rumble_settings_follow_saves_on_the_active_worker() {
    use crate::controller_sessions::{acquire_for, key};
    use butterpollo_session::session::Role;
    let f = crate::state::test_support::Fixture::new();
    let session = f.session(f.client(u32::MAX), Role::Stream);
    let mut peer = peer_for(&f.host, &session);
    let _pads = acquire_for(&f.host, &session.launch, &Default::default()).unwrap();
    let policy = || {
        f.host
            .controller_sessions
            .policy(&key(&session.launch))
            .unwrap()
    };
    assert!(policy().dualsense_rumble && policy().forward_rumble);
    for (forward, dualsense) in [(true, false), (false, false), (false, true), (true, true)] {
        {
            let mut config = f.host.config.write().unwrap();
            config
                .values
                .insert("forward_rumble".into(), forward.to_string());
            config
                .values
                .insert("dualsense_rumble".into(), dualsense.to_string());
        }
        let version = f.host.config_version.fetch_add(1, Ordering::Release) + 1;
        follow_stick_touch(&f.host, &mut peer, &session, version);
        assert_eq!(policy().forward_rumble, forward);
        assert_eq!(policy().dualsense_rumble, dualsense);
    }
    f.host.apps.write().unwrap()[0].extra.insert(
        "config-overrides".into(),
        serde_json::json!({"dualsense_rumble": false}),
    );
    let version = f.host.config_version.fetch_add(1, Ordering::Release) + 1;
    follow_stick_touch(&f.host, &mut peer, &session, version);
    assert!(
        !policy().dualsense_rumble && policy().forward_rumble,
        "the running game's override wins"
    );
}

#[test]
fn guest_rights_release_the_earlier_remote_input_once_even_without_a_packet() {
    use crate::{multiclient::tests::guest_session, stream::reconnect_harness::Fixture as Seen};
    let f = crate::state::test_support::Fixture::new();
    let seen = Arc::new(Seen {
        record_inputs: AtomicBool::new(true),
        ..Default::default()
    });
    f.host.set_reconnect_fixture(seen.clone());
    let mut device = f.client(u32::MAX);
    device.uuid = "friend".into();
    let remote = f.session(device.second_screen(), Role::InputOnly);
    let mut peer = peer_for(&f.host, &remote);
    let presses = [press(3, 0x57, 14), press(8, 1, 9), held_button()];
    let send = |peer: &mut ControlPeer| {
        for packet in &presses {
            handle_input_packet(&f.host, 0x30, peer, &remote, packet, true, &mut Vec::new());
        }
    };
    send(&mut peer);
    assert_eq!(peer.inputs.len(), 3);
    let mut peers = HashMap::from([(PeerID(0), peer)]);
    let (_wake, control_wake) = loopback_wake_pair();
    let (switches, _) = sync_channel(1);
    let inject = |peers: &mut HashMap<_, _>| {
        inject_pending_inputs(
            &f.host,
            &control_wake,
            peers,
            &mut Default::default(),
            &switches,
            None,
            &mut Vec::new(),
        );
    };
    inject(&mut peers);
    assert_eq!(seen.forwarded_inputs.lock().unwrap().len(), 3);
    let peer = peers.get_mut(&PeerID(0)).unwrap();
    send(peer);
    peer.pads_wait
        .held
        .push(peer.inputs.last().unwrap().clone());

    let (id, _guest) = guest_session(&f, "friend", Permission::Controller);
    inject(&mut peers);
    let peer = peers.get_mut(&PeerID(0)).unwrap();
    assert!(peer.inputs.is_empty() && peer.pads_wait.held.is_empty());
    assert!(peer.guest_blocked);
    send(peer);
    assert!(peer.inputs.is_empty());
    inject(&mut peers);
    assert_eq!(seen.input_releases.load(Ordering::Acquire), 1);
    assert_eq!(seen.forwarded_inputs.lock().unwrap().len(), 3);

    f.host.device_guests.kick(&f.host, id).unwrap();
    inject(&mut peers);
    let peer = peers.get_mut(&PeerID(0)).unwrap();
    assert!(!peer.guest_blocked);
    send(peer);
    assert_eq!(peer.inputs.len(), 3);
}
