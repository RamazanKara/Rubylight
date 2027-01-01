//! Both ends of native input together, over a line that loses, doubles and reorders datagrams.

use super::super::datagram::{FIRST_DATAGRAM, HEADER_BYTES, Part, Side, TAG_BYTES};
use super::super::record::{MAX_TEXT, Text, next};
use super::*;
use alloc::{string::String, vec};
use std::borrow::ToOwned;

const PAD: u8 = CONTROLLER + 2;

fn on(lease: u16, what: What<'_>) -> Event<'_> {
    Event {
        lease,
        surface: 0,
        what,
    }
}

fn key_press(key: u8, down: bool) -> What<'static> {
    What::Key {
        key,
        flags: 0,
        modifiers: 0,
        down,
    }
}

fn pad(buttons: u32, x: i16) -> What<'static> {
    What::Pad {
        buttons,
        triggers: [0; 2],
        sticks: [x, 0, 0, 0],
    }
}

fn write(sender: &mut InputSender) -> Vec<u8> {
    let mut part = Vec::new();
    assert!(sender.write(&mut part));
    assert!(HEADER_BYTES + part.len() + TAG_BYTES <= FIRST_DATAGRAM);
    part
}

/// Takes a part in and returns what it applied, as text.
fn read(receiver: &mut InputReceiver, part: &[u8]) -> Vec<String> {
    let (head, Part::Input(input)) = Part::decode(part, Side::Client).unwrap() else {
        panic!("no input");
    };
    let mut applied = Vec::new();
    receiver
        .part(head.epoch, &input, |device, event| {
            applied.push(std::format!("{device} {} {:?}", event.lease, event.what));
        })
        .unwrap();
    applied
}

fn said(device: u8, lease: u16, what: What<'_>) -> String {
    std::format!("{device} {lease} {what:?}")
}

#[test]
fn an_edge_leaves_alone_then_twice_soon_then_every_4_ms() {
    let mut sender = InputSender::default();
    assert_eq!(sender.repeat_after_ms(), None);
    assert_eq!(
        sender.edge(KEYBOARD, &on(0, key_press(65, true))),
        Taken::Logged
    );
    assert!(sender.fresh());
    let mut waits = Vec::new();
    for _ in 0..8 {
        write(&mut sender);
        waits.push(sender.repeat_after_ms().unwrap());
    }
    assert_eq!(waits, [2, 2, 4, 4, 4, 4, 4, 4]);
    let (round, _) = InputReceiver::default().applied();
    assert_eq!(sender.confirmed(round, 1), Confirmed::Here);
    assert_eq!(sender.repeat_after_ms(), None);
}

#[test]
fn a_lost_datagram_costs_nothing_once_the_next_arrives() {
    let mut sender = InputSender::default();
    let mut receiver = InputReceiver::default();
    sender.edge(KEYBOARD, &on(0, key_press(65, true)));
    write(&mut sender);
    sender.motion(5, -3);
    let button = What::Button {
        button: 1,
        down: true,
        place: None,
    };
    sender.edge(MOUSE, &on(0, button));
    sender.motion(40_000, 0);
    let second = write(&mut sender);
    let moved = |dx, dy| said(MOUSE, 0, What::Move { dx, dy });
    assert_eq!(
        read(&mut receiver, &second),
        [
            said(KEYBOARD, 0, key_press(65, true)),
            moved(5, -3),
            said(MOUSE, 0, button),
            moved(i16::MAX, 0),
            moved(40_000u16.wrapping_sub(32_767) as i16, 0),
        ]
    );
    assert_eq!(receiver.applied(), (1, 2));
    sender.confirmed(1, 2);
    assert_eq!(sender.repeat_after_ms(), None);
    assert!(!sender.write(&mut Vec::new()));
}

#[test]
fn a_full_log_keeps_the_edge_with_its_sender() {
    let mut sender = InputSender::default();
    for i in 0..64 {
        assert_eq!(
            sender.edge(KEYBOARD, &on(0, key_press(65 + i % 26, true))),
            Taken::Logged
        );
    }
    assert_eq!(sender.edge(MOUSE, &on(0, What::Focus)), Taken::Full);
    assert_eq!(sender.text(0, 0, "a", &mut Vec::new()), Taken::Full);
    let mut receiver = InputReceiver::default();
    let mut applied = 0;
    while sender.repeat_after_ms().is_some() {
        applied += read(&mut receiver, &write(&mut sender)).len();
        let (round, number) = receiver.applied();
        sender.confirmed(round, number);
    }
    assert_eq!(applied, 64, "in parts of 512 bytes");
    assert_eq!(sender.edge(MOUSE, &on(0, What::Focus)), Taken::Logged);
    // What is no edge, and what is out of range.
    for (device, what) in [
        (MOUSE, key_press(65, true)),
        (KEYBOARD, key_press(0, true)),
        (
            PAD,
            What::Motion {
                sensor: 1,
                xyz: [0.0; 3],
            },
        ),
        (CONTROLLER + 16, What::Left),
    ] {
        assert_eq!(
            sender.edge(device, &on(0, what)),
            Taken::Refused,
            "{what:?}"
        );
    }
    assert!(!sender.state(
        PAD,
        &on(
            0,
            What::Motion {
                sensor: 1,
                xyz: [f32::NAN; 3]
            }
        ),
        false
    ));
}

#[test]
fn long_text_keeps_its_place_between_keys() {
    let mut sender = InputSender::default();
    let mut receiver = InputReceiver::default();
    let long = "ä".repeat(MAX_LONG_TEXT / 2);
    let mut stream = Vec::new();
    sender.edge(KEYBOARD, &on(3, key_press(65, true)));
    assert_eq!(sender.text(3, 0, &long, &mut stream), Taken::OnStream);
    sender.edge(KEYBOARD, &on(3, key_press(65, false)));
    assert_eq!(sender.text(3, 0, "short", &mut stream), Taken::Logged);
    assert_eq!(
        sender.text(3, 0, &"a".repeat(MAX_LONG_TEXT + 1), &mut stream),
        Taken::Refused
    );

    let (record, used) = next(&stream, MAX_TEXT).unwrap().unwrap();
    assert_eq!(used, stream.len());
    let text = Text::decode(record).unwrap();
    let mut applied = Vec::new();
    let mut apply = |_, event: &Event<'_>| {
        let What::Text(text) = event.what else {
            panic!()
        };
        applied.push(text.to_owned());
    };
    // The stream was faster than the key before it.
    assert_eq!(receiver.text(&text, &mut apply), TextRead::Early);
    let part = write(&mut sender);
    assert_eq!(
        read(&mut receiver, &part),
        [said(KEYBOARD, 3, key_press(65, true))]
    );
    assert_eq!(
        receiver.applied(),
        (1, 0),
        "the key behind the text isn't applied"
    );
    assert_eq!(receiver.text(&text, &mut apply), TextRead::Done);
    assert_eq!(receiver.text(&text, &mut apply), TextRead::Done, "once");
    assert_eq!(applied, [long]);
    let part = write(&mut sender);
    assert_eq!(
        read(&mut receiver, &part),
        [
            said(KEYBOARD, 3, key_press(65, false)),
            said(KEYBOARD, 3, What::Text("short")),
        ]
    );
    assert_eq!(receiver.applied(), (1, 2));
}

#[test]
fn after_a_silence_both_ends_start_the_next_round() {
    let mut sender = InputSender::default();
    let mut receiver = InputReceiver::default();
    sender.edge(MOUSE, &on(4, What::Focus));
    sender.edge(KEYBOARD, &on(4, key_press(87, true)));
    read(&mut receiver, &write(&mut sender));
    receiver.release();
    // A click of the silence arrives late.
    let button = What::Button {
        button: 1,
        down: true,
        place: None,
    };
    sender.edge(MOUSE, &on(4, button));
    assert_eq!(read(&mut receiver, &write(&mut sender)), [""; 0]);
    let (round, number) = receiver.applied();
    assert_eq!((round, number), (2, 0));
    assert_eq!(sender.confirmed(round, number), Confirmed::NewRound);
    assert_eq!(sender.repeat_after_ms(), None, "the click is gone");
    sender.edge(MOUSE, &on(4, What::Focus));
    let mut held = [(0, 0); HELD_KEYS];
    held[0] = (87, 0);
    assert!(sender.state(KEYBOARD, &on(4, What::HeldKeys(held)), true));
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [
            said(MOUSE, 4, What::Focus),
            said(KEYBOARD, 4, What::HeldKeys(held))
        ]
    );
    // Feedback that was under way from the round before, and no round at all.
    assert_eq!(sender.confirmed(1, 2), Confirmed::Here);
    assert_eq!(sender.confirmed(0, 0), Confirmed::Here);
    assert!(sender.repeat_after_ms().is_some());
}

#[test]
fn a_waiting_state_follows_the_edges_after_it() {
    let mut sender = InputSender::default();
    let mut held = [(0, 0); HELD_KEYS];
    held[0] = (87, 1);
    held[1] = (65, 0);
    sender.state(KEYBOARD, &on(0, What::HeldKeys(held)), true);
    sender.edge(KEYBOARD, &on(0, key_press(87, false)));
    sender.edge(KEYBOARD, &on(0, key_press(68, true)));
    let pointer = |buttons, place| What::Pointer { buttons, place };
    sender.state(MOUSE, &on(0, pointer(0b01, None)), true);
    let place = Place {
        revision: 2,
        x: 7,
        y: 8,
    };
    let button = |button, down| What::Button {
        button,
        down,
        place: Some(place),
    };
    sender.edge(MOUSE, &on(0, button(3, true)));
    sender.edge(MOUSE, &on(0, button(1, false)));
    let applied = read(&mut InputReceiver::default(), &write(&mut sender));
    held[0] = (68, 0);
    assert_eq!(
        applied[4..],
        [
            said(MOUSE, 0, pointer(0b100, Some(place))),
            said(KEYBOARD, 0, What::HeldKeys(held)),
        ]
    );

    // A finger that left, a controller that left, and a place on the surface before.
    let contact = |contact, action| What::Contact {
        contact,
        action,
        place,
        pressure: 1,
        major: 0,
        minor: 0,
        rotation: 0,
    };
    let mut sender = InputSender::default();
    for finger in 0..3 {
        assert!(sender.state(TOUCH, &on(0, contact(finger, action::MOVE)), true));
    }
    sender.edge(TOUCH, &on(0, contact(1, action::UP)));
    sender.state(PAD, &on(1, pad(0, 9)), true);
    sender.edge(PAD, &on(1, What::Left));
    sender.state(MOUSE, &on(0, pointer(0, Some(place))), true);
    sender.edge(MOUSE, &on(1, What::Focus));
    let applied = read(&mut InputReceiver::default(), &write(&mut sender));
    assert_eq!(
        applied,
        [
            said(TOUCH, 0, contact(1, action::UP)),
            said(PAD, 1, What::Left),
            said(MOUSE, 1, What::Focus),
            said(TOUCH, 0, contact(2, action::MOVE)),
            said(TOUCH, 0, contact(0, action::MOVE)),
        ]
    );
}

#[test]
fn a_click_elsewhere_takes_the_focus_or_takes_nothing() {
    for allowed in [true, false] {
        let mut sender = InputSender::default();
        let mut receiver = InputReceiver::default();
        let mut leases = Leases::default();
        let click = What::Button {
            button: 1,
            down: true,
            place: Some(Place::default()),
        };
        sender.edge(KEYBOARD, &on(0, key_press(65, true)));
        sender.edge(
            MOUSE,
            &Event {
                surface: 7,
                ..on(1, What::Focus)
            },
        );
        sender.edge(
            MOUSE,
            &Event {
                surface: 7,
                ..on(1, click)
            },
        );
        sender.edge(
            KEYBOARD,
            &Event {
                surface: 7,
                ..on(1, key_press(66, true))
            },
        );
        sender.motion(1, 1);
        // Made before the click reached the window's thread.
        sender.edge(KEYBOARD, &on(0, key_press(67, true)));
        let part = write(&mut sender);
        let (head, Part::Input(input)) = Part::decode(&part, Side::Client).unwrap() else {
            panic!();
        };
        let mut judged = Vec::new();
        receiver
            .part(head.epoch, &input, |device, event| {
                judged.push(leases.admit(device, event, |surface| {
                    assert_eq!(surface, 7);
                    allowed
                }));
            })
            .unwrap();
        use Admitted::{No, Refused, Yes};
        let expected = if allowed {
            [Yes, Yes, Yes, Yes, No, Yes]
        } else {
            [Yes, Refused, No, No, Yes, No]
        };
        assert_eq!(judged, expected);
    }
}

#[test]
fn a_controllers_generation_guards_it() {
    let mut leases = Leases::default();
    let arrival = What::Arrival {
        family: 1,
        capabilities: 0,
        buttons: 0,
        vendor: 0,
        product: 0,
    };
    let mut admit = |lease, what| leases.admit(PAD, &on(lease, what), |_| unreachable!());
    assert_eq!(admit(0, pad(1, 0)), Admitted::No, "before it arrived");
    assert_eq!(admit(1, arrival), Admitted::Yes);
    assert_eq!(admit(1, pad(1, 0)), Admitted::Yes);
    assert_eq!(admit(2, arrival), Admitted::Yes);
    assert_eq!(admit(1, pad(1, 0)), Admitted::No);
    assert_eq!(admit(1, What::Left), Admitted::No);
    assert_eq!(admit(2, What::Left), Admitted::Yes);
    assert_eq!(admit(2, pad(1, 0)), Admitted::No);
}

/// A small generator, so that the lines are the same in every run.
struct Random(u32);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % limit
    }
}

#[test]
fn every_edge_arrives_once_and_in_order_over_a_bad_line() {
    for seed in 1..200 {
        let mut random = Random(seed * 7919);
        let loss = random.below(60);
        let mut sender = InputSender::default();
        let mut receiver = InputReceiver::default();
        let (mut sent, mut got) = (vec![Vec::new(); 48], vec![Vec::new(); 48]);
        let (mut total, mut moved) = ((0i64, 0i64), (0i64, 0i64));
        let (mut stick, mut shown) = (0, 0);
        let mut line: Vec<Vec<u8>> = Vec::new();
        let mut stream = Vec::new();
        for step in 0..400u32 {
            if step < 300 {
                match random.below(6) {
                    0 => {
                        let what = key_press(1 + random.below(200) as u8, random.below(2) == 0);
                        if sender.edge(KEYBOARD, &on(0, what)) == Taken::Logged {
                            sent[usize::from(KEYBOARD)].push(said(KEYBOARD, 0, what));
                        }
                    }
                    1 => {
                        let what = pad(random.below(9), 0);
                        if sender.edge(PAD, &on(0, what)) == Taken::Logged {
                            sent[usize::from(PAD)].push(said(PAD, 0, what));
                            stick = 0;
                        }
                    }
                    2 => {
                        stick = random.below(1000) as i16 + 1;
                        // Its buttons are told apart by 1 << 20: a state, not an edge.
                        sender.state(PAD, &on(0, pad(1 << 20, stick)), true);
                    }
                    3 => {
                        let (dx, dy) = (random.below(99) as i32, random.below(99) as i32);
                        sender.motion(dx, dy);
                        total = (total.0 + i64::from(dx), total.1 + i64::from(dy));
                    }
                    4 if random.below(8) == 0 => {
                        let long = "x".repeat(50 + random.below(100) as usize);
                        assert_eq!(sender.text(0, 0, &long, &mut stream), Taken::OnStream);
                        sent[usize::from(KEYBOARD)].push(said(KEYBOARD, 0, What::Text(&long)));
                    }
                    _ => {}
                }
            }
            let mut part = Vec::new();
            if sender.write(&mut part) {
                line.push(part);
            }
            let mut take = |device: u8, event: &Event<'_>| match event.what {
                What::Move { dx, dy } => {
                    moved = (moved.0 + i64::from(dx), moved.1 + i64::from(dy));
                }
                What::Pad {
                    buttons: 0x10_0000,
                    sticks,
                    ..
                } => shown = sticks[0],
                what => {
                    if matches!(what, What::Pad { .. }) {
                        shown = 0;
                    }
                    got[usize::from(device)].push(said(device, event.lease, what));
                }
            };
            while !line.is_empty() && (random.below(3) != 0 || step > 380) {
                let at = random.below(line.len().min(3) as u32) as usize;
                let part = line.remove(at);
                if random.below(100) < loss && step < 350 {
                    continue;
                }
                let (head, Part::Input(input)) = Part::decode(&part, Side::Client).unwrap() else {
                    panic!();
                };
                receiver.part(head.epoch, &input, &mut take).unwrap();
            }
            while let Ok(Some((record, used))) = next(&stream, MAX_TEXT) {
                if receiver.text(&Text::decode(record).unwrap(), &mut take) == TextRead::Early {
                    break;
                }
                stream.drain(..used);
            }
            if random.below(100) >= loss || step >= 350 {
                let (round, number) = receiver.applied();
                sender.confirmed(round, number);
            }
        }
        assert_eq!(got, sent, "seed {seed}");
        assert_eq!(moved, total, "seed {seed}");
        assert_eq!(shown, stick, "seed {seed}");
        assert_eq!(sender.repeat_after_ms(), None, "seed {seed}");
    }
}
