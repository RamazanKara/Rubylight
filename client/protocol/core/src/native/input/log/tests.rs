//! Both ends of native input together, over a line that loses, doubles and reorders datagrams.

use super::super::*;
use super::*;
use crate::native::datagram::{FIRST_DATAGRAM, HEADER_BYTES, Part, Side, TAG_BYTES};
use crate::native::record::{MAX_TEXT, next};
use crate::steam_controller::STEAM_ATTRIBUTES_BYTES;
use alloc::{string::String, vec};
use std::collections::{BTreeSet, VecDeque};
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

/// What the PC says of a focus it decided on.
fn focus(lease: u16, surface: u16, button: u8, taken: bool) -> String {
    format!("{MOUSE} {lease} {surface} by button {button}: {taken}")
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

/// Writes down what it is told, and does with keys and attributes what the PC does.
#[derive(Default)]
struct Host {
    said: Vec<String>,
    /// The surfaces' transform now, and one that is closed.
    revision: u16,
    gone: u16,
    /// The lease that has the focus once this was asked for one, and those to tell of as lost.
    lease: Option<Option<u16>>,
    lost: VecDeque<u16>,
    keys: BTreeSet<u8>,
    /// The keys of the state applied last.
    state: Option<BTreeSet<u8>>,
    attributes: Option<(u16, Vec<u8>)>,
    moved: (i32, i32),
}

impl Pc for Host {
    fn lost(&mut self, lease: u16) {
        self.lease = Some(None);
        self.lost.push_back(lease);
        self.said.push(format!("lost {lease}"));
    }

    fn focus(&mut self, lease: u16, surface: u16, button: u8, place: Option<Place>) -> bool {
        let taken = surface != LOCKED
            && surface != self.gone
            && place.is_none_or(|place| place.revision >= self.revision);
        self.said.push(focus(lease, surface, button, taken));
        self.lease = Some(taken.then_some(lease));
        if !taken {
            self.lost.push_back(lease);
        }
        taken
    }

    fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies) {
        let whole = how == Applies::Whole;
        if let (KEYBOARD..CONTROLLER, Some(lease)) = (device, self.lease) {
            assert_eq!(whole, lease == Some(event.lease), "{event:?}");
        }
        match event.what {
            What::Reset => self.keys.clear(),
            What::Key { key, down, .. } => {
                assert!(whole || !down);
                if down {
                    self.keys.insert(key);
                } else {
                    self.keys.remove(&key);
                }
            }
            What::HeldKeys { keys, more } => {
                let named: BTreeSet<u8> = keys.map(|(key, _)| key).into_iter().collect();
                let named = &named - &BTreeSet::from([0]);
                if !more {
                    self.keys.retain(|key| named.contains(key));
                }
                if whole {
                    self.keys.extend(&named);
                }
                self.state = Some(named);
            }
            What::Attributes(bytes) => {
                let now = Some((event.lease, bytes.to_vec()));
                if self.attributes == now {
                    return;
                }
                self.attributes = now;
            }
            What::Move { dx, dy } => {
                self.moved.0 += i32::from(dx);
                self.moved.1 += i32::from(dy);
            }
            _ => {}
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
    assert!(sender.write(0, &mut part));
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
    confirm_to(sender, receiver, &mut Vec::new())
}

fn confirm_to(
    sender: &mut InputSender,
    receiver: &InputReceiver,
    stream: &mut Vec<u8>,
) -> Confirmed {
    let (round, number) = receiver.applied();
    sender.confirmed(0, round, number, stream)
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
            focus(1, HOME, 0, true),
        ]
    );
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
    let confirmed = sender.confirmed(0, round, 2, &mut Vec::new());
    assert_eq!(confirmed, Confirmed::Here);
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
    assert!(!sender.write(0, &mut Vec::new()));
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
        (
            MOUSE,
            What::Focus {
                keyboard: 0,
                button: 1,
                place: None,
            },
        ),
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
    assert!(!sender.write(0, &mut Vec::new()));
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
        if surface == LOCKED {
            // The click has no effect, and what came with its lease only lets go.
            expected.extend([
                focus(2, LOCKED, 1, false),
                said(MOUSE, 2, button(1, false), Applies::Releases),
                said(KEYBOARD, 2, key(66, false), Applies::Releases),
            ]);
        } else {
            expected.extend([
                focus(2, surface, 1, true),
                whole(KEYBOARD, 2, key(66, true)),
                whole(MOUSE, 2, button(1, false)),
                whole(KEYBOARD, 2, key(66, false)),
            ]);
        }
        assert_eq!(host.said, expected);
        confirm(&mut sender, &receiver);
        assert_eq!(sender.repeat_after_ms(), None, "all of it is confirmed");

        // The old window gets nothing more, unless it is asked for anew.
        let mut lease = 2;
        host.said.clear();
        expected.clear();
        if let Some(refused) = host.lost.pop_front() {
            assert_eq!(sender.lost(refused), Some(LOCKED));
            sender.motion(9, 9);
            take(&mut receiver, &write(&mut sender), &mut host);
            sender.focus(HOME, 0, None);
            lease = 3;
            expected.push(focus(3, HOME, 0, true));
        }
        sender.edge(KEYBOARD, HOME, key(67, true));
        sender.motion(1, 1);
        take(&mut receiver, &write(&mut sender), &mut host);
        expected.extend([
            whole(KEYBOARD, lease, key(67, true)),
            whole(MOUSE, lease, What::Move { dx: 1, dy: 1 }),
        ]);
        assert_eq!(host.said, expected);
    }
}

/// A state that waits belongs to the lease it was taken under, whatever becomes of the next one.
#[test]
fn a_press_after_a_click_is_in_no_state_from_before_it() {
    for surface in [9, LOCKED] {
        let (mut sender, mut receiver) = start();
        let mut host = Host {
            lease: Some(Some(1)),
            ..Host::default()
        };
        sender.edge(KEYBOARD, HOME, key(87, true));
        take(&mut receiver, &write(&mut sender), &mut host);
        confirm(&mut sender, &receiver);
        sender.state(KEYBOARD, HOME, holding(&[87]), true);
        sender.state(
            MOUSE,
            HOME,
            What::Pointer {
                buttons: 0,
                place: None,
            },
            true,
        );
        write(&mut sender);
        sender.focus(surface, 1, None);
        sender.edge(KEYBOARD, surface, key(65, true));
        host.said.clear();
        take(&mut receiver, &write(&mut sender), &mut host);
        let taken = surface != LOCKED;
        let mut expected = vec![focus(2, surface, 1, taken)];
        expected.extend(taken.then(|| whole(KEYBOARD, 2, key(65, true))));
        assert_eq!(host.said, expected, "nor is the state itself left");
        let held = if taken { vec![65, 87] } else { vec![87] };
        assert_eq!(host.keys, BTreeSet::from_iter(held));
        confirm(&mut sender, &receiver);
        assert_eq!(sender.repeat_after_ms(), None);
        // What is held is let go of, and named again only under a lease that holds.
        sender.state(KEYBOARD, surface, holding(&[65]), true);
        take(&mut receiver, &write(&mut sender), &mut host);
        let held = if taken { vec![65] } else { vec![] };
        assert_eq!(host.keys, BTreeSet::from_iter(held));
    }
}

/// The window moved or grew between the click and its arrival, so the place means another one.
#[test]
fn a_click_on_a_surface_as_it_was_gives_it_no_focus() {
    let (mut sender, mut receiver) = start();
    let mut host = Host {
        revision: 4,
        ..Host::default()
    };
    let place = |revision| {
        Some(Place {
            revision,
            x: 1,
            y: 2,
        })
    };
    sender.focus(9, 1, place(3));
    sender.edge(KEYBOARD, 9, key(65, true));
    take(&mut receiver, &write(&mut sender), &mut host);
    assert_eq!(host.said, [focus(2, 9, 1, false)]);
    assert_eq!(host.keys, BTreeSet::new());
    confirm(&mut sender, &receiver);
    assert_eq!(sender.repeat_after_ms(), None, "it isn't repeated either");
    sender.focus(9, 1, place(4));
    sender.edge(KEYBOARD, 9, key(65, true));
    take(&mut receiver, &write(&mut sender), &mut host);
    assert_eq!(
        host.said[1..],
        [focus(3, 9, 1, true), whole(KEYBOARD, 3, key(65, true))]
    );
}

#[test]
fn news_of_a_lost_focus_is_for_the_last_one_alone() {
    let (mut sender, mut receiver) = start();
    let mut host = Host::default();
    sender.focus(LOCKED, 1, None);
    take(&mut receiver, &write(&mut sender), &mut host);
    assert_eq!(host.lost, [2]);
    // The news is lost: a new click works as any other.
    sender.focus(9, 1, None);
    sender.edge(KEYBOARD, 9, key(65, true));
    take(&mut receiver, &write(&mut sender), &mut host);
    assert_eq!(
        host.said[1..],
        [focus(3, 9, 1, true), whole(KEYBOARD, 3, key(65, true))]
    );
    // Or it is late, or for a lease nobody gave out.
    for other in [0, 1, 2, 4, u16::MAX] {
        assert_eq!(sender.lost(other), None);
    }
    // The window closes, and what was on its way to it is dropped.
    sender.edge(KEYBOARD, 9, key(66, true));
    sender.edge(KEYBOARD, 9, key(65, false));
    sender.motion(1, 1);
    assert_eq!(receiver.unfocus(), Some(3));
    assert_eq!(receiver.unfocus(), None, "told once");
    host.lease = Some(None);
    host.said.clear();
    take(&mut receiver, &write(&mut sender), &mut host);
    let released = said(KEYBOARD, 3, key(65, false), Applies::Releases);
    assert_eq!(host.said, [released]);
    confirm(&mut sender, &receiver);
    assert_eq!(sender.repeat_after_ms(), None);
    assert_eq!(sender.lost(3), Some(9));
}

/// Whether the window had the focus before the silence or was only asked for in it.
#[test]
fn a_window_that_closes_in_a_silence_has_no_focus_after_it() {
    for asked_before in [true, false] {
        let (mut sender, mut receiver) = match asked_before {
            true => start(),
            false => Default::default(),
        };
        sender.focus(9, 1, None);
        if asked_before {
            read(&mut receiver, &write(&mut sender));
        } else {
            write(&mut sender);
            // The PC has heard of this device by another datagram.
            receiver.round = 1;
        }
        receiver.release();
        let mut host = Host {
            gone: 9,
            ..Host::default()
        };
        assert_eq!(confirm(&mut sender, &receiver), Confirmed::NewRound);
        let lease = sender.lease;
        sender.state(KEYBOARD, 9, holding(&[87]), true);
        sender.edge(KEYBOARD, 9, key(65, true));
        take(&mut receiver, &write(&mut sender), &mut host);
        let held = said(KEYBOARD, lease, holding(&[87, 65]), Applies::Releases);
        assert_eq!(
            host.said,
            [
                whole(CONTROLLERS, 0, What::Controllers(0)),
                if asked_before {
                    focus(lease, 9, 0, false)
                } else {
                    format!("lost {lease}")
                },
                held,
            ]
        );
        assert_eq!(host.keys, BTreeSet::new());
        confirm(&mut sender, &receiver);
        assert_eq!(sender.repeat_after_ms(), None);
        // An automatic resume inherits the previous window's revocation.
        // A deliberate focus, however, supersedes both notifications.
        assert_eq!(sender.lost(lease - 1), Some(9));
        assert_eq!(sender.lost(lease), Some(9));
        assert_eq!(sender.focus(HOME, 0, None), Taken::Logged);
        assert_eq!(sender.lost(lease - 1), None);
        assert_eq!(sender.lost(lease), None);
        sender.state(KEYBOARD, HOME, holding(&[87]), true);
        take(&mut receiver, &write(&mut sender), &mut host);
        assert_eq!(host.keys, BTreeSet::from([87]));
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
            focus(2, LOCKED, 0, false),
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
            [focus(2, 9, 1, true), whole(KEYBOARD, 2, held),]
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
            focus(2, 9, 0, true),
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
            String::from("lost 3"),
            whole(PAD, 2, pad(1, 5)),
            said(KEYBOARD, 3, holding(&[87]), Applies::Releases),
        ]
    );
    // What was still on its way: a record and feedback of the round before.
    let old = receiver.long(&record(&long), &mut Host::default());
    assert_eq!(old, LongRead::Done);
    for (round, number) in [(1, 9), (0, 0)] {
        let old = sender.confirmed(0, round, number, &mut Vec::new());
        assert_eq!(old, Confirmed::Here);
    }
    assert!(sender.repeat_after_ms().is_some());
}

#[test]
fn returning_after_worker_teardown_carries_only_the_prior_focus() {
    let (mut sender, mut receiver) = start();
    receiver.release();
    let previous = receiver.resumable_focus();
    assert_eq!(previous, Some((1, HOME)));
    sender.restart(&mut Vec::new());
    sender.edge(KEYBOARD, HOME, key(65, true));
    let packet = write(&mut sender);
    let mut returned = InputReceiver::returning(previous);
    assert_eq!(returned.applied(), (0, 0));
    assert_eq!(
        read(&mut returned, &packet),
        [
            whole(CONTROLLERS, 0, What::Controllers(0)),
            focus(2, HOME, 0, true),
            whole(KEYBOARD, 2, key(65, true)),
        ]
    );
    let mut revoked = InputReceiver::returning(previous);
    assert_eq!(revoked.unfocus(), Some(1));
    assert_eq!(revoked.resumable_focus(), None);
    for mut denied in [
        revoked,
        InputReceiver::returning(Some((1, HOME + 1))),
        InputReceiver::returning(Some((2, HOME))),
    ] {
        assert_eq!(
            read(&mut denied, &packet),
            [
                whole(CONTROLLERS, 0, What::Controllers(0)),
                String::from("lost 2")
            ]
        );
    }
}

#[test]
fn a_fresh_receiver_hears_who_is_there() {
    let (mut sender, mut receiver) = start();
    sender.edge(PAD, 0, ARRIVAL);
    sender.edge(CONTROLLER, 0, ARRIVAL);
    read(&mut receiver, &write(&mut sender));
    confirm(&mut sender, &receiver);
    // Another connection, with a PC that knows nothing.
    sender.restart(&mut Vec::new());
    sender.state(PAD, 0, pad(1, 0), true);
    for (fresh, mut receiver) in [(false, receiver), (true, InputReceiver::default())] {
        let part = write(&mut sender);
        assert_eq!(
            read(&mut receiver, &part),
            [
                whole(CONTROLLERS, 0, What::Controllers(0b101)),
                whole(CONTROLLER, 1, ARRIVAL),
                whole(PAD, 1, ARRIVAL),
                if fresh {
                    String::from("lost 2")
                } else {
                    focus(2, HOME, 0, true)
                },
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
    sender.restart(&mut Vec::new());
    let mut receiver = InputReceiver::default();
    assert_eq!(read(&mut receiver, &write(&mut sender)).len(), 1 + 16 + 1);
    assert_eq!(receiver.applied(), (2, 1));
}

/// A controller's attributes, told apart by `mark`.
fn attributes(mark: u8) -> [u8; STEAM_ATTRIBUTES_BYTES] {
    let attributes = SteamAttributes {
        controller: mark,
        ..Default::default()
    };
    attributes.encode()
}

#[test]
fn attributes_come_again_with_the_controller_and_before_its_state() {
    let (mut sender, mut receiver) = start();
    let (mut stream, attributes) = (Vec::new(), attributes(7));
    let attributes = What::Attributes(&attributes);
    for device in [PAD, PAD + 1] {
        sender.edge(device, 0, ARRIVAL);
        sender.long_edge(device, 0, attributes, &mut stream);
    }
    // Another controller in the same place has none of them.
    sender.edge(PAD + 1, 0, What::Left);
    sender.edge(PAD + 1, 0, ARRIVAL);
    write(&mut sender);
    receiver.release();
    let mut host = Host::default();
    assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Done);
    assert!(host.said.is_empty(), "of the round before");
    stream.clear();
    let begun = confirm_to(&mut sender, &receiver, &mut stream);
    assert_eq!(begun, Confirmed::NewRound);
    for fresh in [false, true] {
        if fresh {
            stream.clear();
            sender.restart(&mut stream);
            (receiver, host) = Default::default();
        }
        let round = sender.round;
        sender.state(PAD, 0, pad(1, 5), true);
        assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Early);
        take(&mut receiver, &write(&mut sender), &mut host);
        let begin = [
            whole(CONTROLLERS, 0, What::Controllers(0b1100)),
            whole(PAD, 1, ARRIVAL),
            whole(PAD + 1, 2, ARRIVAL),
            if fresh {
                format!("lost {round}")
            } else {
                focus(round, HOME, 0, true)
            },
        ];
        assert_eq!(host.said, begin, "the stick waits");
        assert_eq!(receiver.applied(), (round, 0));
        assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Done);
        take(&mut receiver, &write(&mut sender), &mut host);
        assert_eq!(
            host.said[4..],
            [whole(PAD, 1, attributes), whole(PAD, 1, pad(1, 5))]
        );
        assert_eq!(receiver.applied(), (round, 2));
    }
}

#[test]
fn a_counter_near_its_end_begins_a_round() {
    let (mut sender, mut receiver) = start();
    let (mut host, mut stream) = (Host::default(), Vec::new());
    host.lease = Some(Some(1));
    sender.number = RENEWED;
    let long = "a".repeat(50);
    sender.edge(KEYBOARD, HOME, key(65, true));
    sender.long_edge(KEYBOARD, HOME, What::Text(&long), &mut stream);
    take(&mut receiver, &write(&mut sender), &mut host);
    sender.motion(1, 2);
    write(&mut sender);
    let there = confirm_to(&mut sender, &receiver, &mut stream);
    assert_eq!(there, Confirmed::Here, "the paste may not be there yet");
    // From here on edges have to wait, and motion does.
    sender.motion(3, 4);
    assert_eq!(sender.edge(KEYBOARD, HOME, key(66, true)), Taken::Full);
    assert_eq!(sender.focus(9, 1, None), Taken::Full);
    let text = What::Text(&long);
    let taken = sender.long_edge(KEYBOARD, HOME, text, &mut stream);
    assert_eq!(taken, Taken::Full);
    take(&mut receiver, &write(&mut sender), &mut host);
    let there = confirm_to(&mut sender, &receiver, &mut stream);
    assert_eq!(there, Confirmed::Here, "the paste is missing");
    receiver.long(&record(&stream), &mut host);
    take(&mut receiver, &write(&mut sender), &mut host);
    let there = confirm_to(&mut sender, &receiver, &mut stream);
    assert_eq!(there, Confirmed::NewRound);
    assert_eq!(sender.edge(KEYBOARD, HOME, key(66, true)), Taken::Logged);
    stream.clear();
    sender.long_edge(KEYBOARD, HOME, What::Text(&long), &mut stream);
    // The stream may be faster with the new round than the datagrams.
    assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Early);
    take(&mut receiver, &write(&mut sender), &mut host);
    assert_eq!(receiver.applied(), (2, 1));
    assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Done);
    assert_eq!(
        host.said,
        [
            whole(KEYBOARD, 1, key(65, true)),
            whole(MOUSE, 1, What::Move { dx: 1, dy: 2 }),
            whole(KEYBOARD, 1, What::Text(&long)),
            whole(CONTROLLERS, 0, What::Controllers(0)),
            focus(2, HOME, 0, true),
            whole(KEYBOARD, 2, key(66, true)),
            whole(MOUSE, 2, What::Move { dx: 3, dy: 4 }),
            whole(KEYBOARD, 2, What::Text(&long)),
        ],
        "each once"
    );
    assert_eq!(confirm(&mut sender, &receiver), Confirmed::Here);
    assert_eq!(sender.repeat_after_ms(), None);
}

/// The attributes are the controller's last edge for the whole session: with the line quiet, and
/// with a stick and a mouse that never rest.
#[test]
fn a_round_ends_without_another_edge_and_without_a_pause() {
    for moves in [false, true] {
        let (mut sender, mut receiver) = start();
        let (mut host, mut stream) = (Host::default(), Vec::new());
        let attributes = attributes(7);
        sender.edge(PAD, 0, ARRIVAL);
        sender.long_edge(PAD, 0, What::Attributes(&attributes), &mut stream);
        take(&mut receiver, &write(&mut sender), &mut host);
        receiver.long(&record(&stream), &mut host);
        sender.state(PAD, 0, pad(0, 1), true);
        take(&mut receiver, &write(&mut sender), &mut host);
        confirm(&mut sender, &receiver);
        assert_eq!(sender.repeat_after_ms(), None);
        sender.number = RENEWED;
        sender.state(PAD, 0, pad(0, 2), true);
        // Confirmations are 3 datagrams old.
        let mut answers = VecDeque::from([(1, 0); 3]);
        let mut rounds = 0;
        for step in 0..12i16 {
            if moves {
                sender.state(PAD, 0, pad(0, 3 + step), true);
                sender.motion(1, -1);
            }
            let mut part = Vec::new();
            if sender.write(0, &mut part) {
                take(&mut receiver, &part, &mut host);
            }
            answers.push_back(receiver.applied());
            let (round, number) = answers.pop_front().unwrap();
            if sender.confirmed(0, round, number, &mut stream) == Confirmed::NewRound {
                rounds += 1;
                sender.state(PAD, 0, pad(0, 3 + step), true);
            }
            while let Ok(Some((record, used))) = next(&stream, MAX_TEXT) {
                let long = Long::decode(record).unwrap();
                if receiver.long(&long, &mut host) == LongRead::Early {
                    break;
                }
                stream.drain(..used);
            }
        }
        assert_eq!((rounds, sender.round), (1, 2), "moves: {moves}");
        assert!(sender.number < 12);
        let moved = if moves { (12, -12) } else { (0, 0) };
        assert_eq!(host.moved, moved, "none of it lost at the border");
        assert_eq!(receiver.log.count(PAD), 2, "the arrival and the attributes");
    }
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
    assert_eq!(read(&mut receiver, &part), [focus(2, 9, 0, true)]);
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
/// motion over datagrams and a stream that are both late, a round that ends in the middle, and news
/// of refusals that is late or lost.
#[test]
fn every_edge_arrives_once_and_in_order_over_a_bad_line() {
    for seed in 1..400 {
        let mut random = Random(seed * 7919);
        let loss = random.below(60);
        let (mut sender, mut receiver) = (InputSender::default(), InputReceiver::default());
        let mut host = Host::default();
        // Every edge with its lease, and which leases were for a window it may have.
        let mut sent: Vec<(u8, u16, String, String)> = Vec::new();
        let mut locked = vec![false; 600];
        // The keys down after each of the keyboard's edges in this round.
        let mut keys = vec![BTreeSet::new()];
        let mut total = (0, 0);
        let (mut stick, mut marks) = (0, 0);
        let mut line: Vec<Vec<u8>> = Vec::new();
        let mut stream = Vec::new();
        let ends = random.below(400);
        let mut inherited = None;
        sender.focus(HOME, 0, None);
        sender.edge(PAD, 0, ARRIVAL);
        for step in 0..500u32 {
            let long = format!("{step} {}", "x".repeat(44 + random.below(100) as usize));
            let mark = attributes(marks);
            if step == ends {
                sender.number = RENEWED;
            }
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
                    if device == KEYBOARD {
                        let mut now = keys.last().unwrap().clone();
                        match what {
                            What::Key {
                                key, down: true, ..
                            } => _ = now.insert(key),
                            What::Key { key, .. } => _ = now.remove(&key),
                            _ => {}
                        }
                        keys.push(now);
                    }
                }
                taken
            };
            let mut click = None;
            match random.below(12) {
                _ if step >= 400 => {}
                0..=2 => {
                    // As many as a state holds, each press and release told apart.
                    let what = What::Key {
                        key: 1 + random.below(HELD_KEYS as u32) as u8,
                        flags: 0,
                        modifiers: step as u8,
                        down: random.below(2) == 0,
                    };
                    edge(&mut sender, KEYBOARD, what);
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
                    total = (total.0 + dx, total.1 + dy);
                }
                8 if random.below(3) == 0 => {
                    edge(&mut sender, KEYBOARD, What::Text(&long));
                }
                9 if random.below(6) == 0 => {
                    // Never the same twice in a row: the PC passes over what it has.
                    edge(&mut sender, PAD, What::Attributes(&mark));
                    marks = marks.wrapping_add(1);
                }
                10 if random.below(3) == 0 => {
                    click = Some([HOME, 9, LOCKED][random.below(3) as usize]);
                }
                11 => {
                    let what = holding(&Vec::from_iter(keys.last().unwrap().clone()));
                    assert!(sender.state(KEYBOARD, 0, what, true));
                }
                _ => {}
            }
            if (random.below(10) == 0 || step > 440)
                && let Some(lease) = host.lost.pop_front()
                && random.below(3) != 0
            {
                assert!(locked[usize::from(lease)]);
                let surface = sender.lost(lease);
                assert_eq!(
                    surface.is_some(),
                    lease == sender.lease || inherited == Some(lease)
                );
                click = surface.map(|_| HOME).or(click);
            }
            if step == 445 {
                click = Some(HOME);
            }
            if let Some(surface) = click
                && sender.focus(surface, 1, None) == Taken::Logged
            {
                inherited = None;
                locked[usize::from(sender.lease)] = surface == LOCKED;
                let what = holding(&Vec::from_iter(keys.last().unwrap().clone()));
                assert!(sender.state(KEYBOARD, surface, what, true));
            }
            let mut part = Vec::new();
            if sender.write(0, &mut part) {
                line.push(part);
            }
            while !line.is_empty() && (random.below(3) != 0 || step > 480) {
                let at = random.below(line.len().min(3) as u32) as usize;
                let part = line.remove(at);
                if random.below(100) >= loss || step >= 450 {
                    take(&mut receiver, &part, &mut host);
                    if let Some(named) = host.state.take() {
                        let count = receiver.log.count(KEYBOARD) as usize;
                        // The edge that ends a round after long text is no key's, and the state of
                        // a round that has ended says what was down at its end.
                        let down = if receiver.round == sender.round {
                            keys.get(count).or(keys.last()).unwrap()
                        } else {
                            &keys[0]
                        };
                        assert_eq!(named, *down, "seed {seed} after edge {count}");
                    }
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
            let previous = sender.lease;
            if (random.below(100) >= loss || step >= 450)
                && confirm_to(&mut sender, &receiver, &mut stream) == Confirmed::NewRound
            {
                inherited = sender.surface.map(|_| previous);
                if sender.surface.is_none() {
                    // A request made while ending was full. Retry the deliberate focus now.
                    assert_eq!(sender.focus(HOME, 1, None), Taken::Logged);
                }
                locked[usize::from(sender.lease)] = sender.surface == Some(LOCKED);
                keys.drain(..keys.len() - 1);
                let what = holding(&Vec::from_iter(keys[0].clone()));
                assert!(sender.state(KEYBOARD, 0, what, true));
                assert!(sender.state(PAD, 0, pad(1 << 20, stick), true));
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
            // Checked for themselves, or sent again by the new round.
            let others = [
                "Move {",
                "HeldKeys",
                "by button",
                "Arrival",
                "buttons: 1048576",
            ];
            let got = host.said.iter().filter(|said| said.starts_with(&of));
            let got: Vec<&String> = got
                .filter(|said| !others.iter().any(|other| said.contains(other)))
                .collect();
            assert_eq!(got, expected, "seed {seed} device {device}");
        }
        assert_eq!(&host.keys, keys.last().unwrap(), "seed {seed}");
        let shown = host.said.iter().rfind(|said| said.contains("Pad {"));
        let shown = shown.map_or("0", |said| said.split("sticks: [").nth(1).unwrap());
        assert!(shown.starts_with(&format!("{stick}")), "seed {seed}");
        assert_eq!(sender.round, 2, "seed {seed}");
        assert_eq!(sender.repeat_after_ms(), None, "seed {seed}");
        // Motion without a focus goes nowhere, and only then.
        if !locked.contains(&true) {
            assert_eq!(host.moved, total, "seed {seed}");
        }
    }
}

#[test]
fn refused_focus_stays_refused_across_rounds() {
    for silence in [true, false] {
        for informed in [true, false] {
            let (mut sender, mut receiver) = start();
            let mut host = Host {
                revision: 4,
                ..Host::default()
            };
            let mut stream = Vec::new();
            if !silence {
                sender.number = RENEWED - 1;
            }
            sender.focus(
                9,
                1,
                Some(Place {
                    revision: 3,
                    x: 1,
                    y: 2,
                }),
            );
            sender.edge(KEYBOARD, 9, key(65, true));
            sender.long_edge(KEYBOARD, 9, What::Text(&"x".repeat(44)), &mut stream);
            take(&mut receiver, &write(&mut sender), &mut host);
            assert_eq!(host.lease, Some(None));
            if informed {
                assert_eq!(sender.lost(2), Some(9));
            }
            if silence {
                receiver.release();
            } else {
                assert_eq!(confirm(&mut sender, &receiver), Confirmed::Here);
                sender.motion(13, 17);
                assert_eq!(receiver.long(&record(&stream), &mut host), LongRead::Done);
                take(&mut receiver, &write(&mut sender), &mut host);
            }
            assert_eq!(confirm(&mut sender, &receiver), Confirmed::NewRound);
            sender.state(KEYBOARD, 9, holding(&[65]), true);
            take(&mut receiver, &write(&mut sender), &mut host);
            assert_eq!(host.moved, (0, 0));
            assert!(host.keys.is_empty());
            assert_eq!(host.lease, Some(None));
            sender.focus(HOME, 1, None);
            sender.edge(KEYBOARD, HOME, key(66, true));
            take(&mut receiver, &write(&mut sender), &mut host);
            assert_eq!(host.keys, BTreeSet::from([66]));
        }
    }
}

#[test]
fn a_stalled_pad_does_not_hold_a_key_forever() {
    let (mut sender, mut receiver) = start();
    let mut stream = Vec::new();
    let mut host = Host::default();
    sender.number = RENEWED - 1;
    sender.edge(KEYBOARD, HOME, key(87, true));
    sender.edge(PAD, 0, ARRIVAL);
    sender.long_edge(PAD, 0, What::Attributes(&attributes(2)), &mut stream);
    take(&mut receiver, &write(&mut sender), &mut host);
    assert_eq!(confirm(&mut sender, &receiver), Confirmed::Here);
    assert_eq!(sender.edge(KEYBOARD, HOME, key(87, false)), Taken::Full);
    for tick in 1..=20 {
        take(&mut receiver, &write(&mut sender), &mut host);
        let (round, number) = receiver.applied();
        let result = sender.confirmed(tick * 50, round, number, &mut stream);
        assert_eq!(
            result,
            if tick == 20 {
                Confirmed::NewRound
            } else {
                Confirmed::Here
            }
        );
    }
    assert_eq!(sender.round, 2);
    assert_eq!(host.keys, BTreeSet::from([87]));
    // No new attributes reach the PC. Release still happens before the dependent state.
    sender.state(PAD, 0, pad(1, 0), true);
    let mut part = Vec::new();
    assert!(sender.write(1000, &mut part));
    take(&mut receiver, &part, &mut host);
    assert!(host.keys.is_empty());
    assert_eq!(receiver.applied(), (2, 0));
    assert_eq!(sender.deadline_ms(), Some(2000));
    assert_eq!(sender.timeout(1999, &mut stream), Confirmed::Here);
    assert_eq!(
        sender.timeout(2000, &mut stream),
        Confirmed::Close(crate::native::stream::close::INPUT_STALLED)
    );
    let (_, used) = next(&stream, MAX_TEXT).unwrap().unwrap();
    assert_eq!(record(&stream[used..]).round, 2);
}

#[test]
fn a_new_confirmation_rearms_recovery_and_quiet_time_does_not_count() {
    let (mut sender, mut receiver) = start();
    let mut stream = Vec::new();
    let mut part = Vec::new();
    assert_eq!(sender.timeout(90_000, &mut stream), Confirmed::Here);
    sender.edge(KEYBOARD, HOME, key(65, true));
    sender.write(90_000, &mut part);
    assert_eq!(sender.timeout(91_000, &mut stream), Confirmed::NewRound);
    part.clear();
    sender.write(91_000, &mut part);
    read(&mut receiver, &part);
    assert_eq!(sender.confirmed(91_050, 2, 1, &mut stream), Confirmed::Here);
    assert_eq!(sender.deadline_ms(), None);
    sender.motion(2, 3);
    sender.write(92_000, &mut part);
    assert_eq!(sender.confirmed(92_950, 2, 0, &mut stream), Confirmed::Here);
    assert_eq!(sender.timeout(93_000, &mut stream), Confirmed::NewRound);
}

#[test]
fn losing_a_grant_before_or_during_silence_prevents_resume() {
    for during in [false, true] {
        let (mut sender, mut receiver) = start();
        if during {
            receiver.release();
        }
        assert_eq!(receiver.unfocus(), Some(1));
        if !during {
            receiver.release();
        }
        assert_eq!(confirm(&mut sender, &receiver), Confirmed::NewRound);
        sender.motion(1, 1);
        sender.edge(KEYBOARD, HOME, key(65, true));
        assert_eq!(
            read(&mut receiver, &write(&mut sender)),
            [
                whole(CONTROLLERS, 0, What::Controllers(0)),
                String::from("lost 2")
            ]
        );
    }
}

#[test]
fn a_release_waiting_for_renewal_has_one_second_even_when_the_log_drains_slowly() {
    let (mut sender, mut receiver) = start();
    sender.number = RENEWED;
    let text = "a".repeat(MAX_SHORT_TEXT);
    while sender.edge(KEYBOARD, HOME, What::Text(&text)) == Taken::Logged {}
    let mut stream = Vec::new();
    for now in [0, 400, 800] {
        let mut part = Vec::new();
        assert!(sender.write(now, &mut part));
        read(&mut receiver, &part);
        let (round, number) = receiver.applied();
        assert_eq!(
            sender.confirmed(now, round, number, &mut stream),
            Confirmed::Here
        );
        assert_eq!(sender.edge(KEYBOARD, HOME, key(87, false)), Taken::Full);
    }
    assert_eq!(sender.deadline_ms(), Some(1000));
    assert_eq!(sender.timeout(1000, &mut stream), Confirmed::NewRound);
    let events = read(&mut receiver, &write(&mut sender));
    assert_eq!(events[0], whole(CONTROLLERS, 0, What::Reset));
}
