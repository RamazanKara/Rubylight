//! Both ends of native input together, over a line that loses, doubles and reorders datagrams.

use super::super::*;
use super::*;
use crate::native::datagram::{FIRST_DATAGRAM, HEADER_BYTES, Part, Side, TAG_BYTES};
use crate::native::record::{MAX_TEXT, next};
use crate::steam_controller::SteamAttributes;
use alloc::{string::String, vec};
use std::collections::VecDeque;
use std::format;

const PAD: u8 = CONTROLLER + 2;
/// The surface the tests begin on, and one nobody may have.
const HOME: u16 = 4;
const LOCKED: u16 = 7;

const ARRIVAL: What<'static> = What::Arrival {
    family: 1,
    capabilities: 0,
    buttons: 0xFFFF,
    vendor: 0,
    product: 0,
};

fn key(key: u8, down: bool) -> What<'static> {
    What::Key {
        key,
        flags: 0,
        modifiers: 0,
        down,
    }
}

fn button(button: u8, down: bool) -> What<'static> {
    What::Button {
        button,
        down,
        place: None,
    }
}

fn focus(keyboard: u32, button: u8, place: Option<Place>) -> What<'static> {
    What::Focus {
        keyboard,
        button,
        place,
    }
}

fn pad(buttons: u32, x: i16) -> What<'static> {
    What::Pad {
        buttons,
        triggers: [0; 2],
        sticks: [x, 0, 0, 0],
    }
}

fn contact(contact: u8, action: u8) -> What<'static> {
    What::Contact {
        contact,
        action,
        place: Place::default(),
        pressure: 1,
        major: 0,
        minor: 0,
        rotation: 0,
    }
}

fn holding(down: &[u8]) -> What<'static> {
    let mut keys = [(0, 0); HELD_KEYS];
    for (slot, key) in keys.iter_mut().zip(down) {
        slot.0 = *key;
    }
    What::HeldKeys { keys, more: false }
}

/// Writes down what it is told.
#[derive(Default)]
struct Host {
    said: Vec<String>,
    decided: VecDeque<(u16, u16, bool)>,
}

impl Pc for Host {
    fn may_focus(&mut self, surface: u16) -> bool {
        surface != LOCKED
    }

    fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies) {
        if let What::Focus { .. } = event.what {
            let taken = how == Applies::Whole;
            self.decided.push_back((event.lease, event.surface, taken));
        }
        self.said.push(said(device, event.lease, event.what, how));
    }
}

fn said(device: u8, lease: u16, what: What<'_>, how: Applies) -> String {
    format!("{device} {lease} {what:?} {how:?}")
}

fn whole(device: u8, lease: u16, what: What<'_>) -> String {
    said(device, lease, what, Applies::Whole)
}

fn write(sender: &mut InputSender) -> Vec<u8> {
    let mut part = Vec::new();
    assert!(sender.write(&mut part));
    assert!(HEADER_BYTES + part.len() + TAG_BYTES <= FIRST_DATAGRAM);
    part
}

fn take(receiver: &mut InputReceiver, part: &[u8], host: &mut Host) {
    let (head, Part::Input(input)) = Part::decode(part, Side::Client).unwrap() else {
        panic!("no input");
    };
    receiver.part(head.epoch, &input, host).unwrap();
}

/// Takes the sender's next part in and returns what was applied.
fn read(receiver: &mut InputReceiver, part: &[u8]) -> Vec<String> {
    let mut host = Host::default();
    take(receiver, part, &mut host);
    host.said
}

/// Confirms what the receiver has.
fn confirm(sender: &mut InputSender, receiver: &InputReceiver) -> Confirmed {
    let (round, number) = receiver.applied();
    sender.confirmed(round, number)
}

/// Both ends with the focus on [`HOME`] by lease 1 and nothing to confirm.
fn start() -> (InputSender, InputReceiver) {
    let (mut sender, mut receiver) = (InputSender::default(), InputReceiver::default());
    assert_eq!(sender.focus(HOME, 0, None), Taken::Logged);
    let part = write(&mut sender);
    assert_eq!(
        read(&mut receiver, &part),
        [
            whole(CONTROLLERS, 0, What::Controllers(0)),
            whole(MOUSE, 1, focus(0, 0, None)),
        ]
    );
    sender.decided(1, HOME, true);
    confirm(&mut sender, &receiver);
    assert_eq!(sender.repeat_after_ms(), None);
    (sender, receiver)
}

/// The record at the front of the text stream.
fn record(stream: &[u8]) -> Long<'_> {
    Long::decode(next(stream, MAX_TEXT).unwrap().unwrap().0).unwrap()
}

#[test]
fn an_edge_leaves_alone_then_twice_soon_then_every_4_ms() {
    let (mut sender, receiver) = start();
    assert_eq!(sender.edge(KEYBOARD, HOME, key(65, true)), Taken::Logged);
    assert!(sender.fresh());
    let mut waits = Vec::new();
    for _ in 0..8 {
        write(&mut sender);
        waits.push(sender.repeat_after_ms().unwrap());
    }
    assert_eq!(waits, [2, 2, 4, 4, 4, 4, 4, 4]);
    let (round, _) = receiver.applied();
    assert_eq!(sender.confirmed(round, 2), Confirmed::Here);
    assert_eq!(sender.repeat_after_ms(), None);
}

#[test]
fn a_lost_datagram_costs_nothing_once_the_next_arrives() {
    let (mut sender, mut receiver) = start();
    sender.edge(KEYBOARD, HOME, key(65, true));
    write(&mut sender);
    sender.motion(5, -3);
    sender.edge(MOUSE, HOME, button(1, true));
    sender.motion(40_000, 0);
    let moved = |dx, dy| whole(MOUSE, 1, What::Move { dx, dy });
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [
            whole(KEYBOARD, 1, key(65, true)),
            moved(5, -3),
            whole(MOUSE, 1, button(1, true)),
            moved(i16::MAX, 0),
            moved(40_000u16.wrapping_sub(32_767) as i16, 0),
        ]
    );
    assert_eq!(receiver.applied(), (1, 3));
    confirm(&mut sender, &receiver);
    assert_eq!(sender.repeat_after_ms(), None);
    assert!(!sender.write(&mut Vec::new()));
}

#[test]
fn a_full_log_keeps_the_edge_with_its_sender() {
    let (mut sender, mut receiver) = start();
    for i in 0..64 {
        let what = key(65 + i % 26, true);
        assert_eq!(sender.edge(KEYBOARD, HOME, what), Taken::Logged);
    }
    assert_eq!(sender.focus(9, 1, None), Taken::Full);
    assert_eq!(sender.edge(PAD, 0, ARRIVAL), Taken::Full);
    assert!(!sender.state(PAD, 0, pad(0, 1), true), "it isn't there");
    let text = What::Text("a");
    let stream = &mut Vec::new();
    assert_eq!(sender.long_edge(KEYBOARD, HOME, text, stream), Taken::Full);
    let mut applied = 0;
    while sender.repeat_after_ms().is_some() {
        applied += read(&mut receiver, &write(&mut sender)).len();
        confirm(&mut sender, &receiver);
    }
    assert_eq!(applied, 64, "in parts of 512 bytes");
    assert_eq!(sender.focus(9, 1, None), Taken::Logged);
}

#[test]
fn what_is_no_event_of_its_device_is_refused() {
    let (mut sender, _) = start();
    sender.edge(PAD, 0, ARRIVAL);
    let motion = |value| What::Motion {
        sensor: 1,
        xyz: [value; 3],
    };
    for (device, what) in [
        (MOUSE, key(65, true)),
        (KEYBOARD, key(0, true)),
        (KEYBOARD, What::Text("")),
        (PAD, motion(0.0)),
        (CONTROLLER + 16, ARRIVAL),
        (CONTROLLER + 1, What::Left),
        (MOUSE, focus(0, 1, None)),
        (CONTROLLERS, What::Controllers(1)),
        (TOUCH, contact(MAX_CONTACTS, action::DOWN)),
    ] {
        assert_eq!(sender.edge(device, 0, what), Taken::Refused, "{what:?}");
    }
    assert!(!sender.state(PAD, 0, motion(f32::NAN), false));
    assert!(sender.state(PAD, 0, motion(1.0), false));
    // A touchpad's fingers have slots: 255 would read as none, and two can't share one.
    let touchpad = |first, second| What::Touchpad {
        buttons: 0,
        width_mm: 1,
        height_mm: 1,
        contacts: [Some((first, 1, 2)), Some((second, 3, 4)), None, None, None],
    };
    for (first, second, fits) in [
        (0, 15, true),
        (255, 1, false),
        (16, 1, false),
        (3, 3, false),
    ] {
        let what = touchpad(first, second);
        assert_eq!(sender.state(TOUCHPAD, HOME, what, true), fits);
        assert_eq!(sender.edge(TOUCHPAD, HOME, what) == Taken::Logged, fits);
    }
    let long = "a".repeat(MAX_LONG + 1);
    let mut stream = Vec::new();
    for what in [What::Text(&long), What::Attributes(&[1, 2, 3])] {
        for device in [KEYBOARD, PAD] {
            let taken = sender.long_edge(device, 0, what, &mut stream);
            assert_eq!(taken, Taken::Refused);
        }
    }
    assert!(stream.is_empty());
    // Before the first focus nobody knows where a key belongs.
    let mut early = InputSender::default();
    assert_eq!(early.edge(KEYBOARD, 0, key(65, true)), Taken::Refused);
    assert!(!early.state(KEYBOARD, 0, holding(&[65]), true));
}

#[test]
fn long_text_keeps_its_place_between_keys() {
    let (mut sender, mut receiver) = start();
    let long = "ä".repeat(MAX_LONG / 2);
    let (long, short) = (What::Text(&long), What::Text("short"));
    let mut stream = Vec::new();
    sender.edge(KEYBOARD, HOME, key(65, true));
    let taken = sender.long_edge(KEYBOARD, HOME, long, &mut stream);
    assert_eq!(taken, Taken::OnStream);
    sender.edge(KEYBOARD, HOME, key(65, false));
    let taken = sender.long_edge(KEYBOARD, HOME, short, &mut stream);
    assert_eq!(taken, Taken::Logged);

    let mut host = Host::default();
    // The stream was faster than the key before it.
    assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Early);
    let part = write(&mut sender);
    assert_eq!(
        read(&mut receiver, &part),
        [whole(KEYBOARD, 1, key(65, true))]
    );
    assert_eq!(receiver.applied(), (1, 1), "the key behind isn't applied");
    for _ in 0..2 {
        let read = receiver.long(&record(&stream), &mut host);
        assert_eq!(read, LongRead::Done);
    }
    assert_eq!(host.said, [whole(KEYBOARD, 1, long)], "once");
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [
            whole(KEYBOARD, 1, key(65, false)),
            whole(KEYBOARD, 1, short)
        ]
    );
    assert_eq!(receiver.applied(), (1, 3));
}

#[test]
fn a_paste_alone_leaves_nothing_for_a_datagram() {
    let (mut sender, mut receiver) = start();
    let (long, mut stream) = ("a".repeat(44), Vec::new());
    let mut paste = |sender: &mut InputSender| {
        stream.clear();
        sender.long_edge(KEYBOARD, HOME, What::Text(&long), &mut stream)
    };
    assert_eq!(paste(&mut sender), Taken::OnStream);
    assert!(!sender.fresh());
    assert!(!sender.write(&mut Vec::new()));
    assert_eq!(sender.repeat_after_ms(), None);
    // A state that waits comes after the paste now, and has to say so.
    sender.state(KEYBOARD, HOME, holding(&[65]), true);
    write(&mut sender);
    assert!(!sender.fresh());
    assert_eq!(paste(&mut sender), Taken::OnStream);
    assert!(sender.fresh());
    assert_eq!(read(&mut receiver, &write(&mut sender)), [""; 0]);
    confirm(&mut sender, &receiver);
    assert!(sender.repeat_after_ms().is_some());
}

#[test]
fn what_was_typed_before_a_click_lands_in_the_old_window() {
    let paste = "x".repeat(MAX_SHORT_TEXT + 1);
    let paste = What::Text(&paste);
    let place = Some(Place {
        revision: 3,
        x: 5,
        y: 6,
    });
    for (surface, stream_first) in [(9, true), (9, false), (LOCKED, true), (LOCKED, false)] {
        let (mut sender, mut receiver) = start();
        let mut stream = Vec::new();
        sender.edge(KEYBOARD, HOME, key(65, true));
        sender.long_edge(KEYBOARD, HOME, paste, &mut stream);
        sender.edge(KEYBOARD, HOME, key(65, false));
        assert_eq!(sender.focus(surface, 1, place), Taken::Logged);
        sender.edge(KEYBOARD, surface, key(66, true));
        sender.edge(MOUSE, surface, button(1, false));
        sender.edge(KEYBOARD, surface, key(66, false));
        let mut host = Host::default();
        if stream_first {
            // Nothing before the key counts yet.
            let early = receiver.long(&record(&stream), &mut host);
            assert_eq!(early, LongRead::Early);
        }
        take(&mut receiver, &write(&mut sender), &mut host);
        assert_eq!(host.said, [whole(KEYBOARD, 1, key(65, true))]);
        assert_eq!(receiver.applied(), (1, 1), "nothing else is confirmed");
        let late = receiver.long(&record(&stream), &mut host);
        assert_eq!(late, LongRead::Done);
        take(&mut receiver, &write(&mut sender), &mut host);

        let mut expected = vec![
            whole(KEYBOARD, 1, key(65, true)),
            whole(KEYBOARD, 1, paste),
            whole(KEYBOARD, 1, key(65, false)),
        ];
        let click = focus(3, 1, place);
        if surface == LOCKED {
            // The click has no effect, and what came with its lease only lets go.
            expected.extend([
                said(MOUSE, 2, click, Applies::Refused),
                said(MOUSE, 2, button(1, false), Applies::Releases),
                said(KEYBOARD, 2, key(66, false), Applies::Releases),
            ]);
        } else {
            expected.extend([
                whole(MOUSE, 2, click),
                whole(KEYBOARD, 2, key(66, true)),
                whole(MOUSE, 2, button(1, false)),
                whole(KEYBOARD, 2, key(66, false)),
            ]);
        }
        assert_eq!(host.said, expected);
        confirm(&mut sender, &receiver);
        assert_eq!(sender.repeat_after_ms(), None, "all of it is confirmed");

        // After the decision Nightjar types into the window that has the focus.
        let (lease, surface, taken) = host.decided.pop_front().unwrap();
        sender.decided(lease, surface, taken);
        sender.edge(KEYBOARD, HOME, key(67, true));
        sender.motion(1, 1);
        let lease = if taken { 2 } else { 1 };
        assert_eq!(
            read(&mut receiver, &write(&mut sender)),
            [
                whole(KEYBOARD, lease, key(67, true)),
                whole(MOUSE, lease, What::Move { dx: 1, dy: 1 }),
            ]
        );
    }
}

#[test]
fn a_release_counts_under_any_lease() {
    let (mut sender, mut receiver) = start();
    sender.focus(LOCKED, 0, None);
    sender.edge(KEYBOARD, LOCKED, key(65, true));
    sender.edge(KEYBOARD, LOCKED, key(65, false));
    sender.edge(MOUSE, LOCKED, button(1, true));
    sender.edge(MOUSE, LOCKED, button(1, false));
    sender.edge(TOUCH, LOCKED, contact(1, action::DOWN));
    sender.edge(TOUCH, LOCKED, contact(1, action::UP));
    sender.edge(TOUCH, LOCKED, contact(0, action::CANCEL_ALL));
    sender.state(KEYBOARD, LOCKED, holding(&[87]), true);
    sender.state(TOUCH, LOCKED, contact(2, action::MOVE), true);
    let releases = |device, what| said(device, 2, what, Applies::Releases);
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [
            said(MOUSE, 2, focus(0, 0, None), Applies::Refused),
            releases(KEYBOARD, key(65, false)),
            releases(MOUSE, button(1, false)),
            releases(TOUCH, contact(1, action::UP)),
            releases(TOUCH, contact(0, action::CANCEL_ALL)),
            releases(KEYBOARD, holding(&[87])),
        ]
    );
    assert_eq!(receiver.applied(), (1, 2), "the rest is refused for good");
}

#[test]
fn a_state_waits_for_a_focus_that_had_no_room() {
    for keys in [30, 31] {
        let (mut sender, mut receiver) = start();
        for i in 0..keys {
            sender.edge(KEYBOARD, HOME, key(65 + i, true));
        }
        sender.focus(9, 1, Some(Place::default()));
        let held = holding(&[87]);
        sender.state(KEYBOARD, 9, held, true);
        let applied = read(&mut receiver, &write(&mut sender));
        assert_eq!(applied.len(), usize::from(keys), "the focus had no room");
        confirm(&mut sender, &receiver);
        assert_eq!(
            read(&mut receiver, &write(&mut sender)),
            [
                whole(MOUSE, 2, focus(keys.into(), 1, Some(Place::default()))),
                whole(KEYBOARD, 2, held),
            ]
        );
        confirm(&mut sender, &receiver);
        assert_eq!(sender.repeat_after_ms(), None);
    }
}

#[test]
fn a_state_waits_for_the_decision_and_only_the_newest_counts() {
    let (mut sender, mut receiver) = start();
    let (long, mut stream) = ("a".repeat(44), Vec::new());
    sender.long_edge(KEYBOARD, HOME, What::Text(&long), &mut stream);
    sender.focus(9, 0, None);
    for finger in [1, 2] {
        sender.state(TOUCH, 9, contact(finger, action::MOVE), true);
        assert_eq!(read(&mut receiver, &write(&mut sender)), [""; 0]);
        confirm(&mut sender, &receiver);
        sender.edge(TOUCH, 9, contact(finger, action::UP));
    }
    sender.state(TOUCH, 9, contact(3, action::MOVE), true);
    receiver.long(&record(&stream), &mut Host::default());
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [
            whole(MOUSE, 2, focus(1, 0, None)),
            whole(TOUCH, 2, contact(1, action::UP)),
            whole(TOUCH, 2, contact(2, action::UP)),
            whole(TOUCH, 2, contact(3, action::MOVE)),
        ]
    );
}

#[test]
fn a_controllers_attributes_keep_their_place() {
    let attributes = SteamAttributes::default().encode();
    let attributes = What::Attributes(&attributes);
    for stream_first in [true, false] {
        let (mut sender, mut receiver) = start();
        let mut stream = Vec::new();
        sender.edge(PAD, 0, ARRIVAL);
        let taken = sender.long_edge(PAD, 0, attributes, &mut stream);
        assert_eq!(taken, Taken::OnStream);
        sender.edge(PAD, 0, pad(1, 0));
        sender.state(PAD, 0, pad(1, 9), true);
        let mut host = Host::default();
        if stream_first {
            let early = receiver.long(&record(&stream), &mut host);
            assert_eq!(early, LongRead::Early);
        }
        take(&mut receiver, &write(&mut sender), &mut host);
        assert_eq!(receiver.applied(), (1, 1));
        let late = receiver.long(&record(&stream), &mut host);
        assert_eq!(late, LongRead::Done);
        take(&mut receiver, &write(&mut sender), &mut host);
        assert_eq!(
            host.said,
            [
                whole(PAD, 1, ARRIVAL),
                whole(PAD, 1, attributes),
                whole(PAD, 1, pad(1, 0)),
                whole(PAD, 1, pad(1, 9)),
            ]
        );
        assert_eq!(receiver.applied(), (1, 3));
    }
}

#[test]
fn after_a_silence_both_ends_start_the_next_round() {
    let (mut sender, mut receiver) = start();
    sender.edge(KEYBOARD, HOME, key(87, true));
    read(&mut receiver, &write(&mut sender));
    confirm(&mut sender, &receiver);
    // In the silence a pad is replaced by another, a second one goes and somebody clicks.
    sender.edge(PAD, 0, ARRIVAL);
    sender.edge(PAD, 0, What::Left);
    sender.edge(PAD, 0, ARRIVAL);
    sender.edge(PAD + 1, 0, ARRIVAL);
    sender.edge(PAD + 1, 0, What::Left);
    sender.focus(9, 1, None);
    let (mut long, text) = (Vec::new(), "a".repeat(50));
    sender.long_edge(KEYBOARD, 9, What::Text(&text), &mut long);
    let lost = write(&mut sender);
    receiver.release();
    assert_eq!(read(&mut receiver, &lost), [""; 0]);
    assert_eq!(receiver.applied(), (2, 0));
    assert_eq!(confirm(&mut sender, &receiver), Confirmed::NewRound);
    sender.state(KEYBOARD, 9, holding(&[87]), true);
    sender.state(PAD, 0, pad(1, 5), true);
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [
            whole(CONTROLLERS, 0, What::Controllers(1 << 2)),
            whole(PAD, 2, ARRIVAL),
            whole(MOUSE, 3, focus(0, 0, None)),
            whole(MOUSE, 4, focus(0, 0, None)),
            whole(PAD, 2, pad(1, 5)),
            whole(KEYBOARD, 4, holding(&[87])),
        ]
    );
    // What was still on its way: a record, a decision and feedback of the round before.
    let old = receiver.long(&record(&long), &mut Host::default());
    assert_eq!(old, LongRead::Done);
    sender.decided(2, 9, true);
    assert_eq!(sender.confirmed(1, 9), Confirmed::Here);
    assert_eq!(sender.confirmed(0, 0), Confirmed::Here);
    assert!(sender.repeat_after_ms().is_some());
    sender.edge(KEYBOARD, 9, key(66, true));
    assert_eq!(
        read(&mut receiver, &write(&mut sender))[0],
        whole(KEYBOARD, 4, key(66, true)),
        "not by the old decision"
    );
}

#[test]
fn a_fresh_receiver_hears_who_is_there() {
    let (mut sender, mut receiver) = start();
    sender.edge(PAD, 0, ARRIVAL);
    sender.edge(CONTROLLER, 0, ARRIVAL);
    read(&mut receiver, &write(&mut sender));
    confirm(&mut sender, &receiver);
    // Another connection, with a PC that knows nothing.
    sender.restart();
    sender.state(PAD, 0, pad(1, 0), true);
    for mut receiver in [receiver, InputReceiver::default()] {
        let part = write(&mut sender);
        assert_eq!(
            read(&mut receiver, &part),
            [
                whole(CONTROLLERS, 0, What::Controllers(0b101)),
                whole(CONTROLLER, 1, ARRIVAL),
                whole(PAD, 1, ARRIVAL),
                whole(MOUSE, 2, focus(0, 0, None)),
                whole(PAD, 1, pad(1, 0)),
            ]
        );
    }
}

#[test]
fn everything_that_is_there_fits_the_rounds_first_datagram() {
    let (mut sender, _) = start();
    for slot in 0..MAX_CONTROLLERS {
        assert_eq!(sender.edge(CONTROLLER + slot, 0, ARRIVAL), Taken::Logged);
    }
    sender.focus(9, 1, None);
    sender.restart();
    let mut receiver = InputReceiver::default();
    assert_eq!(read(&mut receiver, &write(&mut sender)).len(), 1 + 16 + 2);
    assert_eq!(receiver.applied(), (2, 1));
}

#[test]
fn a_counter_near_its_end_begins_a_round() {
    let (mut sender, mut receiver) = start();
    sender.number = RENEWED;
    let (long, mut stream) = ("a".repeat(50), Vec::new());
    sender.edge(KEYBOARD, HOME, key(65, true));
    sender.long_edge(KEYBOARD, HOME, What::Text(&long), &mut stream);
    read(&mut receiver, &write(&mut sender));
    let there = confirm(&mut sender, &receiver);
    assert_eq!(there, Confirmed::Here, "the paste may not be there yet");
    receiver.long(&record(&stream), &mut Host::default());
    sender.edge(KEYBOARD, HOME, key(66, true));
    assert_eq!(sender.confirmed(1, 0), Confirmed::Here, "nor the key");
    read(&mut receiver, &write(&mut sender));
    assert_eq!(confirm(&mut sender, &receiver), Confirmed::NewRound);
    sender.state(KEYBOARD, HOME, holding(&[65, 66]), true);
    stream.clear();
    sender.long_edge(KEYBOARD, HOME, What::Text(&long), &mut stream);
    // The stream may be faster with the new round than the datagrams.
    let mut host = Host::default();
    let early = receiver.long(&record(&stream), &mut host);
    assert_eq!(early, LongRead::Early);
    read(&mut receiver, &write(&mut sender));
    assert_eq!(receiver.applied(), (2, 0));
    assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Done);
    assert_eq!(
        read(&mut receiver, &write(&mut sender)),
        [whole(KEYBOARD, 2, holding(&[65, 66]))]
    );
    assert_eq!(confirm(&mut sender, &receiver), Confirmed::Here);
    assert_eq!(sender.repeat_after_ms(), None);
}

#[test]
fn a_waiting_state_follows_the_edges_after_it() {
    let (mut sender, mut receiver) = start();
    sender.state(KEYBOARD, HOME, holding(&[87, 65]), true);
    sender.edge(KEYBOARD, HOME, key(87, false));
    sender.edge(KEYBOARD, HOME, key(68, true));
    let pointer = |buttons, place| What::Pointer { buttons, place };
    sender.state(MOUSE, HOME, pointer(0b01, None), true);
    let place = Some(Place {
        revision: 2,
        x: 7,
        y: 8,
    });
    let button = |button, down| What::Button {
        button,
        down,
        place,
    };
    sender.edge(MOUSE, HOME, button(3, true));
    sender.edge(MOUSE, HOME, button(1, false));
    assert_eq!(
        read(&mut receiver, &write(&mut sender))[4..],
        [
            whole(MOUSE, 1, pointer(0b100, place)),
            whole(KEYBOARD, 1, holding(&[68, 65])),
        ]
    );

    // A finger that left, a controller that left, and a place on the surface before.
    let (mut sender, mut receiver) = start();
    for finger in 0..3 {
        assert!(sender.state(TOUCH, HOME, contact(finger, action::MOVE), true));
    }
    sender.edge(TOUCH, HOME, contact(1, action::UP));
    sender.edge(PAD, 0, ARRIVAL);
    sender.state(PAD, 0, pad(0, 9), true);
    sender.edge(PAD, 0, What::Left);
    sender.state(MOUSE, HOME, pointer(0, place), true);
    let part = write(&mut sender);
    assert_eq!(
        read(&mut receiver, &part),
        [
            whole(TOUCH, 1, contact(1, action::UP)),
            whole(PAD, 1, ARRIVAL),
            whole(PAD, 1, What::Left),
            whole(MOUSE, 1, pointer(0, place)),
            whole(TOUCH, 1, contact(2, action::MOVE)),
            whole(TOUCH, 1, contact(0, action::MOVE)),
        ]
    );
    sender.focus(9, 0, None);
    confirm(&mut sender, &receiver);
    let part = write(&mut sender);
    assert_eq!(
        read(&mut receiver, &part),
        [whole(MOUSE, 2, focus(0, 0, None))]
    );
}

#[test]
fn more_keys_than_a_state_holds_are_told() {
    let (mut sender, mut receiver) = start();
    let sixteen: Vec<u8> = (65..81).collect();
    sender.state(KEYBOARD, HOME, holding(&sixteen), true);
    sender.edge(KEYBOARD, HOME, key(65, true));
    let What::HeldKeys { keys, .. } = holding(&sixteen) else {
        unreachable!()
    };
    for (next, more) in [(key(80, true), false), (key(90, true), true)] {
        sender.edge(KEYBOARD, HOME, next);
        let applied = read(&mut receiver, &write(&mut sender));
        let held = whole(KEYBOARD, 1, What::HeldKeys { keys, more });
        assert_eq!(applied.last(), Some(&held));
    }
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

/// Keys, clicks with and without the right to the window, pastes, pads, their attributes and
/// motion over datagrams and a stream that are both late, with decisions later still.
#[test]
fn every_edge_arrives_once_and_in_order_over_a_bad_line() {
    let attributes = SteamAttributes::default().encode();
    for seed in 1..400 {
        let mut random = Random(seed * 7919);
        let loss = random.below(60);
        let (mut sender, mut receiver) = (InputSender::default(), InputReceiver::default());
        let mut host = Host::default();
        // Every edge with its lease, and which leases were for a window it may have.
        let mut sent: Vec<(u8, u16, String, String)> = Vec::new();
        let mut locked = [false; 400];
        let mut total = (0i64, 0i64);
        let mut stick = 0;
        let mut line: Vec<Vec<u8>> = Vec::new();
        let mut stream = Vec::new();
        sender.focus(HOME, 0, None);
        sender.edge(PAD, 0, ARRIVAL);
        for step in 0..500u32 {
            let long = "x".repeat(44 + random.below(100) as usize);
            let mut edge = |sender: &mut InputSender, device, what| {
                let lease = sender.stamp(device).unwrap();
                let long = matches!(what, What::Text(_) | What::Attributes(_));
                let taken = if long {
                    sender.long_edge(device, 0, what, &mut stream)
                } else {
                    sender.edge(device, 0, what)
                };
                if matches!(taken, Taken::Logged | Taken::OnStream) {
                    let releases = match what {
                        What::Key { down: false, .. } | What::Button { down: false, .. } => {
                            said(device, lease, what, Applies::Releases)
                        }
                        _ => String::new(),
                    };
                    sent.push((device, lease, whole(device, lease, what), releases));
                }
                taken
            };
            match random.below(12) {
                _ if step >= 400 => {}
                0..=2 => {
                    let down = random.below(2) == 0;
                    edge(
                        &mut sender,
                        KEYBOARD,
                        key(1 + random.below(200) as u8, down),
                    );
                }
                3 => {
                    edge(&mut sender, MOUSE, button(1, random.below(2) == 0));
                }
                4 => {
                    // Its buttons are told apart by 1 << 20: a state, not an edge.
                    if edge(&mut sender, PAD, pad(random.below(9), 0)) == Taken::Logged {
                        stick = 0;
                    }
                }
                5 | 6 => {
                    stick = random.below(1000) as i16 + 1;
                    assert!(sender.state(PAD, 0, pad(1 << 20, stick), true));
                }
                7 => {
                    let (dx, dy) = (random.below(99) as i32, random.below(99) as i32);
                    sender.motion(dx, dy);
                    total = (total.0 + i64::from(dx), total.1 + i64::from(dy));
                }
                8 if random.below(3) == 0 => {
                    let taken = edge(&mut sender, KEYBOARD, What::Text(&long));
                    assert_eq!(taken, Taken::OnStream);
                }
                9 if random.below(6) == 0 => {
                    edge(&mut sender, PAD, What::Attributes(&attributes));
                }
                10 if random.below(3) == 0 => {
                    let surface = [HOME, 9, LOCKED][random.below(3) as usize];
                    if sender.focus(surface, 1, None) == Taken::Logged {
                        locked[usize::from(sender.lease)] = surface == LOCKED;
                        assert!(sender.state(KEYBOARD, surface, holding(&[1]), true));
                    }
                }
                _ => {}
            }
            let mut part = Vec::new();
            if sender.write(&mut part) {
                line.push(part);
            }
            while !line.is_empty() && (random.below(3) != 0 || step > 480) {
                let at = random.below(line.len().min(3) as u32) as usize;
                let part = line.remove(at);
                if random.below(100) >= loss || step >= 450 {
                    take(&mut receiver, &part, &mut host);
                }
            }
            while random.below(8) == 0 || step > 440 {
                let Ok(Some((record, used))) = next(&stream, MAX_TEXT) else {
                    break;
                };
                let long = Long::decode(record).unwrap();
                if receiver.long(&long, &mut host) == LongRead::Early {
                    break;
                }
                stream.drain(..used);
            }
            if (random.below(10) == 0 || step > 440)
                && let Some((lease, surface, taken)) = host.decided.pop_front()
            {
                assert_eq!(taken, !locked[usize::from(lease)]);
                sender.decided(lease, surface, taken);
            }
            if random.below(100) >= loss || step >= 450 {
                confirm(&mut sender, &receiver);
            }
        }
        let (mut moved, mut shown) = ((0i64, 0i64), 0);
        for said in &host.said {
            let number = |name: &str| -> i64 {
                let rest = said.split(name).nth(1).unwrap();
                let end = rest.find([',', ' ', ']']).unwrap();
                rest[..end].parse().unwrap()
            };
            if said.contains("Move {") {
                moved = (moved.0 + number("dx: "), moved.1 + number("dy: "));
            } else if said.contains("Pad {") {
                shown = number("sticks: [");
            }
        }
        for device in [KEYBOARD, MOUSE, PAD] {
            let expected = sent.iter().filter(|(of, ..)| *of == device);
            let expected: Vec<&String> = expected
                .filter_map(|(_, lease, whole, releases)| {
                    if device == PAD || !locked[usize::from(*lease)] {
                        Some(whole)
                    } else {
                        Some(releases).filter(|releases| !releases.is_empty())
                    }
                })
                .collect();
            let of = format!("{device} ");
            let states = ["Move {", "HeldKeys", "Focus", "Arrival", "buttons: 1048576"];
            let got = host.said.iter().filter(|said| said.starts_with(&of));
            let got: Vec<&String> = got
                .filter(|said| !states.iter().any(|state| said.contains(state)))
                .collect();
            assert_eq!(got, expected, "seed {seed} device {device}");
        }
        assert_eq!(moved, total, "seed {seed}");
        assert_eq!(shown, i64::from(stick), "seed {seed}");
        assert_eq!(sender.repeat_after_ms(), None, "seed {seed}");
    }
}
