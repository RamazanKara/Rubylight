//! Regression tests for non-blocking background controller acquisition (`STR-02`) and for what
//! emulators get from the motion server.

use super::*;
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
        let peer = ControlPeer::new(
            &f.host,
            &session.launch,
            PeerID(0),
            Some(session.clone()),
            &ControlSeqMemory::default(),
        );
        (session, peer)
    };
    // The device's first controller, with a button held.
    let mut held = [0; 34];
    held[..5].copy_from_slice(&[0, 0, 0, 30, 12]);
    (held[12], held[16]) = (1, 1);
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
    let mut packet = [&(len - 4).to_be_bytes()[..], &magic.to_le_bytes()].concat();
    packet.resize(len as usize, 0);
    // A key's code follows its flags.
    packet[if len == 9 { 8 } else { 9 }] = code;
    packet
}

/// The owner moves in while a guest's press still waits: nothing may put that button down any
/// more, since the guest's release is no longer let through. Keys are shared and stay.
#[test]
fn a_former_mouse_holders_waiting_input_goes_with_the_handoff() {
    use crate::{multiclient::tests::guest_session, stream::reconnect_harness::Fixture as Seen};
    use butterpollo_session::multiclient::Permission;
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
