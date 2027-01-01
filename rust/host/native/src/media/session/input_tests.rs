//! Sealed loopback through both real codecs, with a recording injector.
//! Avoid printing any event payload, including on an assertion failure.
use super::translate::{Apply, Devices, Target};
use nightjar_gamestream::input::{InputEvent as E, event::Delivery, packets::InputWire};
use nightjar_native::input::Sender;
use rubylight_native::wire::{
    datagram::{self as dg, Part, Side},
    input::{Confirmed, InputReceiver, KEYBOARD, What},
    record,
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    input::{self, Input},
    native_media::{Zeroizing, connection},
};
use std::{net::UdpSocket, time::Duration};

#[derive(Default)]
struct Capture {
    events: Vec<Input>,
    revoked: bool,
    held: [bool; 4],
    releases: usize,
}
impl Target for &mut Capture {
    fn submit(&mut self, event: Input) -> bool {
        if self.revoked {
            return false;
        }
        match &event {
            Input::Keyboard { down, .. } => self.held[0] = *down,
            Input::MouseButton { down, .. } => self.held[1] = *down,
            Input::Controller { sticks, .. } => self.held[2] = sticks != &[0; 4],
            _ => {}
        }
        self.events.push(event);
        true
    }
    fn release(&mut self) {
        self.held.fill(false);
        self.releases += 1;
    }
    fn lost(&mut self, _: u16) {}
}
fn socket() -> UdpSocket {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    s
}
pub(in crate::media) fn script(down: bool) -> [E; 6] {
    [
        E::Keyboard {
            key_code: 0x8041,
            down,
            modifiers: 0,
            flags: 0,
        },
        E::MouseMove { dx: 3, dy: -2 },
        E::MouseButton { button: 1, down },
        E::Scroll { amount: 120 },
        E::Touch {
            event: if down { 1 } else { 2 },
            pointer_id: 0,
            x: 1.,
            y: 0.,
            pressure_or_distance: 1.,
            contact_major: 0.,
            contact_minor: 0.,
            rotation: 0,
        },
        E::Controller {
            number: 0,
            active_mask: 1,
            buttons: u32::from(down),
            left_trigger: 0,
            right_trigger: 0,
            left_stick: (if down { 1450 } else { 0 }, 0),
            right_stick: (0, 0),
        },
    ]
}
fn take(rx: &mut InputReceiver, devices: &mut Devices, pc: &mut Capture, part: &[u8]) {
    let (head, Part::Input(body)) = Part::decode(part, Side::Client).unwrap() else {
        panic!()
    };
    let mut apply = Apply {
        target: pc,
        surface: 1,
        transform: 1,
        devices,
    };
    rx.part(head.epoch, &body, &mut apply).unwrap();
}

#[test]
fn native_input_matches_moonlight_under_loss_and_reordering() {
    for loss in [1, 5] {
        let (client, host) = (socket(), socket());
        let keys =
            |role, peer| connection(Zeroizing::new([93; 32]), MediaSuite::Aes128Gcm, role, peer);
        let (seal, _) = keys(StreamRole::Client, host.local_addr().unwrap());
        let (_, mut open) = keys(StreamRole::Host, client.local_addr().unwrap());
        let mut sender = Sender::new(1, 1);
        let mut rx = InputReceiver::default();
        let mut held = None;
        let mut devices = Devices::default();
        let mut pc = Capture::default();
        let mut oracle = Vec::new();
        let mut bytes = Vec::new();
        let mut buf = [0; dg::FIRST_DATAGRAM];
        let mut sent = 0;
        let arrival = E::ControllerArrival {
            number: 0,
            kind: 1,
            capabilities: 0,
            supported_buttons: 0,
        };
        for event in std::iter::once(arrival).chain((0..100).flat_map(|i| script(i % 2 == 0))) {
            oracle.push(input::decode(&event.encode(true)).unwrap());
            sender.event(&event, event.default_delivery());
            for _ in 0..8 {
                bytes.clear();
                bytes.resize(dg::HEADER_BYTES, 0);
                if !sender.log.write(sent, &mut bytes) {
                    break;
                }
                bytes.resize(bytes.len() + dg::TAG_BYTES, 0);
                let (_, to) = seal.seal(&mut bytes).unwrap();
                client.send_to(&bytes, to).unwrap();
                let n = host.recv(&mut buf).unwrap();
                sent += 1;
                if sent % 100 < loss {
                    continue;
                }
                if sent % 17 == 0 && held.is_none() {
                    held = Some((buf, n));
                    continue;
                }
                let opened = open.open(&mut buf[..n]).unwrap();
                take(&mut rx, &mut devices, &mut pc, opened.part);
                if let Some((mut packet, size)) = held.take() {
                    let opened = open.open(&mut packet[..size]).unwrap();
                    take(&mut rx, &mut devices, &mut pc, opened.part);
                }
                let (round, number) = rx.applied();
                sender.log.confirmed(sent, round, number, &mut sender.text);
                if sender.log.repeat_after_ms().is_none() {
                    break;
                }
            }
        }
        assert_eq!(oracle.len(), pc.events.len());
        for (i, (a, b)) in oracle.iter().zip(&pc.events).enumerate() {
            assert!(a == b, "event index {i}");
        }
        assert!(sender.log.repeat_after_ms().is_none());
        assert_eq!(pc.held, [false; 4]);
    }
}

#[test]
fn native_input_long_text_waits_for_the_preceding_key_and_blocks_the_next() {
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let mut devices = Devices::default();
    let mut pc = Capture::default();
    let mut bytes = Vec::new();
    sender.event(&script(true)[0], Delivery::Reliable);
    sender
        .log
        .long_edge(KEYBOARD, 1, What::Text(&"x".repeat(900)), &mut sender.text);
    sender.event(&script(false)[0], Delivery::Reliable);
    sender.log.write(0, &mut bytes);
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert_eq!(pc.events.len(), 1);
    let record = record::next(&sender.text, record::MAX_TEXT)
        .unwrap()
        .unwrap()
        .0;
    let long = record::Long::decode(record).unwrap();
    let mut apply = Apply {
        target: &mut pc,
        surface: 1,
        transform: 1,
        devices: &mut devices,
    };
    rx.long(&long, &mut apply);
    rx.long(&long, &mut apply);
    bytes.clear();
    sender.log.write(2, &mut bytes);
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert!(matches!(
        pc.events.as_slice(),
        [
            Input::Keyboard { down: true, .. },
            Input::Text(_),
            Input::Keyboard { down: false, .. }
        ]
    ));
}

#[test]
fn native_input_releases_and_discards_old_packets_before_replay() {
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let mut devices = Devices::default();
    let mut pc = Capture::default();
    for event in script(true) {
        sender.event(&event, event.default_delivery());
    }
    let mut bytes = Vec::new();
    sender.log.write(0, &mut bytes);
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert!(pc.held[..3].iter().all(|v| *v));
    let before = pc.events.len();
    (&mut pc).release();
    rx.release();
    devices = Devices::default();
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert_eq!(pc.events.len(), before);
    assert!(!pc.held.iter().any(|v| *v));
    let (round, n) = rx.applied();
    assert_eq!(
        sender.log.confirmed(1200, round, n, &mut sender.text),
        Confirmed::NewRound
    );
    sender.restore();
    bytes.clear();
    sender.log.write(1200, &mut bytes);
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert!(pc.held[..3].iter().all(|v| *v));
    pc.revoked = true;
    (&mut pc).release();
    let before = pc.events.len();
    sender.event(&script(true)[0], Delivery::Reliable);
    bytes.clear();
    sender.log.write(1201, &mut bytes);
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert_eq!(pc.events.len(), before);
    assert!(devices.dropped > 0);
}

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(in crate::media) struct Recorder(Capture, Devices);
#[cfg(target_os = "linux")]
impl Recorder {
    pub fn native(&mut self, rx: &mut InputReceiver, part: &[u8]) {
        take(rx, &mut self.1, &mut self.0, part)
    }
    pub fn classic(&mut self, input: Input) {
        assert!((&mut self.0).submit(input));
    }
    pub fn take(&mut self) -> Input {
        assert_eq!(self.0.events.len(), 1);
        self.0.events.pop().unwrap()
    }
}

#[test]
fn native_input_held_keys_wrong_transform_controller_and_lease() {
    use rubylight_native::wire::input::{Applies, CONTROLLER, Event, HELD_KEYS, Pc, Place};
    let mut devices = Devices::default();
    let mut capture = Capture::default();
    let mut a = Apply {
        target: &mut capture,
        surface: 1,
        transform: 2,
        devices: &mut devices,
    };
    let report = |key, more| {
        let mut keys = [(0, 0); HELD_KEYS];
        keys[0] = (key, 0);
        Event {
            lease: 1,
            surface: 1,
            what: What::HeldKeys { keys, more },
        }
    };
    a.apply(KEYBOARD, &report(1, false), Applies::Whole);
    a.apply(KEYBOARD, &report(1, false), Applies::Whole);
    a.apply(KEYBOARD, &report(0, true), Applies::Whole);
    // A delayed report cannot let go of a key now held in a new lease.
    a.apply(KEYBOARD, &report(0, false), Applies::Releases);
    assert!(a.target.held[0]);
    assert_eq!(a.target.events.len(), 1);
    a.apply(KEYBOARD, &report(0, false), Applies::Whole);
    assert!(!a.target.held[0]);
    assert!(!a.focus(
        2,
        1,
        1,
        Some(Place {
            revision: 1,
            x: 0,
            y: 0
        })
    ));
    assert!(!a.focus(3, 2, 1, None));
    a.devices.pads[0] = Some(2);
    a.apply(
        CONTROLLER,
        &Event {
            lease: 1,
            surface: 0,
            what: What::Pad {
                buttons: 1,
                triggers: [1; 2],
                sticks: [1; 4],
            },
        },
        Applies::Whole,
    );
    assert_eq!(a.target.events.len(), 2);
    assert!(a.devices.dropped >= 4);
}

#[test]
fn native_input_refused_focus_drops_the_key_behind_the_click() {
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let mut devices = Devices::default();
    let mut capture = Capture::default();
    let mut bytes = Vec::new();
    sender.log.focus(2, 1, None);
    sender.event(&script(true)[0], Delivery::Reliable);
    assert!(sender.log.write(0, &mut bytes));
    take(&mut rx, &mut devices, &mut capture, &bytes);
    assert!(capture.events.is_empty());
    assert!(devices.dropped >= 2);
}

#[test]
fn native_input_another_pad_reports_the_departure_and_the_slot_can_return() {
    let report = |number, active_mask| E::Controller {
        number,
        active_mask,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        left_stick: (0, 0),
        right_stick: (0, 0),
    };
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let mut devices = Devices::default();
    let mut capture = Capture::default();
    let mut bytes = Vec::new();
    for (i, event) in [report(0, 3), report(1, 3), report(0, 1), report(1, 3)]
        .iter()
        .enumerate()
    {
        sender.event(event, event.default_delivery());
        bytes.clear();
        assert!(sender.log.write(i as u64, &mut bytes));
        take(&mut rx, &mut devices, &mut capture, &bytes);
        let (round, n) = rx.applied();
        sender.log.confirmed(i as u64, round, n, &mut sender.text);
        assert_eq!(devices.pads[0], Some(1));
        assert_eq!(devices.pads[1], [None, Some(1), None, Some(2)][i]);
        assert_eq!(devices.pads[1], sender.log.generation(1));
    }
}

#[test]
fn native_input_controllers_only_is_optional_and_round_trips() {
    use rubylight_native_api::stream::Answer;
    let mut answer = Answer::default();
    let before = serde_json::to_value(&answer).unwrap();
    assert!(before.get("controllers_only").is_none());
    assert!(
        !serde_json::from_value::<Answer>(before)
            .unwrap()
            .controllers_only
    );
    answer.controllers_only = true;
    let bytes = serde_json::to_vec(&answer).unwrap();
    assert!(
        serde_json::from_slice::<Answer>(&bytes)
            .unwrap()
            .controllers_only
    );
}

fn touchpad(event: u8, pointer_id: u32) -> E {
    E::Touchpad {
        event,
        buttons: 0,
        pointer_id,
        x: 0.5,
        y: 0.5,
        pressure: 0.,
        rotation: 0,
        width_mm: 100,
        height_mm: 100,
        contact_major: 0.,
        contact_minor: 0.,
    }
}

#[test]
fn native_input_round_feedback_before_focus_lost() {
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let mut devices = Devices::default();
    let mut pc = Capture::default();
    let mut bytes = Vec::new();
    assert!(sender.log.write(0, &mut bytes));
    take(&mut rx, &mut devices, &mut pc, &bytes);
    let lease = rx.unfocus().unwrap();
    rx.release();
    let (round, n) = rx.applied();
    assert_eq!(
        sender.log.confirmed(1, round, n, &mut sender.text),
        Confirmed::NewRound
    );
    sender.restore();
    // The automatic Resume has advanced the lease but no deliberate
    // press has taken focus between the datagram and reliable stream.
    sender.lost(lease);
    sender.event(&script(true)[0], Delivery::Reliable);
    bytes.clear();
    assert!(sender.log.write(2, &mut bytes));
    take(&mut rx, &mut devices, &mut pc, &bytes);
    assert!(pc.held[0], "round feedback displaced the first sign-in key");
    assert!(
        sender.log.lost(lease).is_none(),
        "old loss crossed a deliberate change of focus"
    );
}

#[test]
fn native_input_deliberate_down_recovers_without_mouse() {
    let pen = E::Pen {
        event: 1,
        tool: 1,
        buttons: 0,
        x: 0.5,
        y: 0.5,
        pressure_or_distance: 1.,
        contact_major: 0.,
        contact_minor: 0.,
        rotation: 0,
        tilt: 0,
        roll: 0,
    };
    for event in [&script(true)[0], &script(true)[4], &pen, &touchpad(1, 1)] {
        let mut sender = Sender::new(1, 1);
        let mut rx = InputReceiver::default();
        let mut pc = Capture::default();
        let mut devices = Devices::default();
        let mut bytes = vec![];
        assert!(sender.log.write(0, &mut bytes));
        take(&mut rx, &mut devices, &mut pc, &bytes);
        let (round, number) = rx.applied();
        sender.log.confirmed(1, round, number, &mut sender.text);
        sender.lost(rx.unfocus().unwrap());
        sender.event(event, Delivery::Reliable);
        bytes.clear();
        assert!(sender.log.write(2, &mut bytes));
        take(&mut rx, &mut devices, &mut pc, &bytes);
        assert!(matches!(
            pc.events.as_slice(),
            [Input::Keyboard { .. }
                | Input::Pen { .. }
                | Input::Touch { .. }
                | Input::Touchpad { .. }]
        ));
    }
}

#[test]
fn native_input_partial_and_last_touchpad_lifts() {
    use rubylight_native::wire::input::action;
    let mut sender = Sender::new(1, 1);
    let mut rx = InputReceiver::default();
    let mut pc = Capture::default();
    let mut devices = Devices::default();
    for (n, (event, id)) in [(1, 0), (1, 1), (2, 0), (2, 1)].into_iter().enumerate() {
        sender.event(&touchpad(event, id), Delivery::Reliable);
        let mut bytes = vec![];
        assert!(sender.log.write(n as u64, &mut bytes));
        take(&mut rx, &mut devices, &mut pc, &bytes);
        let (round, number) = rx.applied();
        sender
            .log
            .confirmed(n as u64, round, number, &mut sender.text);
        if event == action::UP {
            assert!(pc.events.iter().any(|e| matches!(e,Input::Touchpad{contacts,contacts_len,..} if contacts[..*contacts_len as usize].iter().any(|c| c.event==action::UP && c.id==id))));
        }
        pc.events.clear();
    }
}
