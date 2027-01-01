//! The native protocol's decoders. Inputs are its byte vectors, edited, cut short or extended, and
//! random bytes; what decodes has to encode to bytes that decode to the same.

use super::{Index, message, proptest, vec};
use crate::native::datagram::{Header, Part, PartHead, Side};
use crate::native::hello::{BulkHello, ClientHello, HostHello};
use crate::native::input::{
    Applies, CONTROLLER, Event, InputPart, InputReceiver, InputSender, KEYBOARD, LongRead, Pc,
    Place,
};
use crate::native::picture::PictureHead;
use crate::native::record::{
    Long, MAX_HELLO, MAX_STATE, MAX_TEXT, MAX_URGENT, MAX_USB, Record, State, Urgent, Usb, next,
    next_usb,
};
use crate::native::route::{RouteAnswer, RouteRequest};
use crate::native::{route, sort, stream};
use alloc::vec::Vec;
use proptest::prelude::*;
use proptest::sample::select;

const RECORDS: &str = include_str!("../../tests/native/records.txt");
const DATAGRAMS: &str = include_str!("../../tests/native/datagrams.txt");
const PICTURES: &str = include_str!("../../tests/native/pictures.txt");
const INPUT: &str = include_str!("../../tests/native/input.txt");
const STREAMS: &str = include_str!("../../tests/native/streams.txt");
const ROUTES: &str = include_str!("../../tests/native/routes.txt");

#[path = "../../tests/native/vectors.rs"]
mod vectors;
use vectors::seeds;

/// Lets every second surface have the focus. What counts whole has it, with its lease.
#[derive(Default)]
struct Evens(Option<u16>, Option<u16>);

impl Pc for Evens {
    fn lost(&mut self, _: u16) {
        *self = Self::default();
    }

    fn focus(&mut self, lease: u16, surface: u16, _: u8, _: Option<Place>) -> bool {
        self.1 = None;
        self.0 = surface.is_multiple_of(2).then_some(lease);
        self.0.is_some()
    }

    fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies) {
        assert!(event.belongs_to(device));
        if (KEYBOARD..CONTROLLER).contains(&device) {
            assert_eq!(how == Applies::Whole, self.0 == Some(event.lease));
        }
    }
}

/// `again` decodes `bytes` to `value` as well.
macro_rules! same {
    ($value:expr, $again:expr) => {{
        let (value, again) = ($value, $again);
        prop_assert_eq!(again.as_ref(), Some(&value));
    }};
}

/// Encodes `$value`, takes the record off again and decodes it.
macro_rules! record_round_trip {
    ($record:expr, $limit:expr, $($kind:ident),*) => {$(
        if let Some(value) = $kind::decode($record) {
            let mut wire = Vec::new();
            prop_assert!(value.encode_into(&mut wire), "{value:?} does not encode");
            let (record, used) = next(&wire, $limit).unwrap().unwrap();
            prop_assert_eq!(used, wire.len());
            same!(value, $kind::decode(record));
        }
    )*};
}

fn part_again(head: PartHead, part: &Part<'_>) -> Vec<u8> {
    let mut out = head.encode().to_vec();
    let fits = match part {
        Part::Shard(shard, bytes) => {
            out.extend_from_slice(&shard.encode());
            out.extend_from_slice(bytes);
            shard.kind() == head.kind
        }
        Part::Sound(sound) => sound.encode_into(head.kind, &mut out),
        Part::Input(input) => {
            out.extend_from_slice(&input.number.to_le_bytes());
            out.extend_from_slice(input.body);
            true
        }
        Part::Feedback(feedback) => feedback.encode_into(&mut out),
        Part::Clock(clock) => {
            out.extend_from_slice(&clock.encode());
            true
        }
        Part::Beside(beside) => beside.encode_into(&mut out),
        Part::Haptics(haptics) => haptics.encode_into(&mut out),
        Part::Path(path) => {
            out.extend_from_slice(&path.encode());
            true
        }
        Part::Test(test) => test.encode().is_some_and(|test| {
            out.extend_from_slice(&test);
            true
        }),
        Part::KeepAwake | Part::Unknown => true,
    };
    assert!(fits, "{part:?} does not encode");
    out
}

proptest! {
    #[test]
    fn native_records(bytes in message(select(seeds(RECORDS))), limit in 0usize..MAX_STATE) {
        if let Ok(Some((record, used))) = next(&bytes, limit) {
            prop_assert!(record.body.len() <= limit && used <= bytes.len());
        }
        if let Ok(Some((record, used))) = next_usb(&bytes) {
            prop_assert!(record.body.len() <= MAX_USB && used <= bytes.len());
            if let Some(value) = Usb::decode(record) {
                let mut wire = Vec::new();
                if value.encode_into(&mut wire) {
                    let (record, _) = next_usb(&wire).unwrap().unwrap();
                    same!(value, Usb::decode(record));
                }
            }
        }
        // Whatever length the record claims.
        if let Some((kind, rest)) = bytes.split_first_chunk() {
            let record = Record { kind: u16::from_le_bytes(*kind), body: rest.get(2..).unwrap_or(&[]) };
            // A body past its stream's limit never comes out of `next`.
            if record.body.len() <= MAX_URGENT {
                record_round_trip!(record, MAX_URGENT, Urgent);
            }
            if record.body.len() <= MAX_TEXT {
                record_round_trip!(record, MAX_TEXT, Long);
            }
            const { assert!(MAX_HELLO == MAX_STATE) };
            if record.body.len() <= MAX_STATE {
                record_round_trip!(record, MAX_STATE, State, ClientHello, HostHello);
            }
            if let Some(hello) = BulkHello::decode(record) {
                let mut wire = Vec::new();
                hello.encode_into(&mut wire);
                same!(hello, BulkHello::decode(next(&wire, 64).unwrap().unwrap().0));
            }
        }
    }

    #[test]
    fn native_parts(bytes in message(select(seeds(DATAGRAMS)))) {
        for side in [Side::Host, Side::Client] {
            if let Some((head, part)) = Part::decode(&bytes, side) {
                let wire = part_again(head, &part);
                same!((head, part), Part::decode(&wire, side));
            }
        }
        let _ = Header::decode(&bytes);
        let _ = sort::listening(&bytes);
        for (proven, awaited) in [(false, false), (true, false), (false, true), (true, true)] {
            let _ = sort::punched(&bytes, proven, awaited);
        }
    }

    #[test]
    fn native_picture_heads(bytes in message(select(seeds(PICTURES)))) {
        if let Some((head, len)) = PictureHead::decode(&bytes) {
            prop_assert!(len <= bytes.len());
            let (wire, len) = head.encode().unwrap();
            same!((head, len), PictureHead::decode(&wire[..len]));
        }
    }

    #[test]
    fn native_stream_heads(bytes in message(select(seeds(STREAMS))), method in any::<u16>()) {
        if let Some(head) = bytes.first_chunk() {
            let _ = stream::open(*head);
        }
        if let Some(head) = bytes.first_chunk().and_then(stream::RequestHead::decode) {
            prop_assert!(head.json <= stream::json_limit(head.method));
            same!(head, stream::RequestHead::decode(&head.encode()));
        }
        if let Some(head) = bytes.first_chunk().and_then(|b| stream::AnswerHead::decode(b, method)) {
            prop_assert!(head.json <= stream::json_limit(method));
            same!(head, stream::AnswerHead::decode(&head.encode(), method));
        }
        if let Some(head) = bytes.first_chunk().and_then(stream::FileHead::decode) {
            same!(head, stream::FileHead::decode(&head.encode()));
        }
    }

    #[test]
    fn native_routes(bytes in message(select(seeds(ROUTES)))) {
        if let Ok(request) = RouteRequest::decode(&bytes) {
            prop_assert!(request.target.starts_with('/') && !request.target.starts_with("//"));
            let known = |(name, _): &(_, _)| route::REQUEST_HEADERS.contains(name);
            prop_assert!(request.headers.iter().all(known));
            // Another writer's JSON may just fit without what ours always names.
            if let Ok(json) = request.encode() {
                same!(request, RouteRequest::decode(json.as_bytes()).ok());
            }
        }
        if let Some(answer) = RouteAnswer::decode(&bytes) {
            prop_assert!(answer.headers.iter().all(|(name, _)| route::HEADERS.contains(name)));
            if let Some(json) = answer.encode() {
                same!(answer, RouteAnswer::decode(json.as_bytes()));
            }
        }
    }

    #[test]
    fn native_events(bytes in message(select(seeds(INPUT)))) {
        // Bits that are NaN don't decode, so equal is equal.
        if let Some(event) = Event::decode(&bytes) {
            let mut wire = Vec::new();
            event.encode_into(&mut wire);
            same!(event, Event::decode(&wire));
        }
    }

    /// A sender that is proven and still sends nonsense: parts, long edges and silences in any
    /// order. Nothing panics, and the numbers applied stay those that were sent.
    #[test]
    fn native_input_from_a_broken_sender(
        steps in vec((message(select(seeds(INPUT))), 0u8..8, any::<Index>()), 1..12),
    ) {
        let (mut receiver, mut pc) = (InputReceiver::default(), Evens::default());
        for (bytes, step, at) in steps {
            let (round, before) = receiver.applied();
            match step {
                0 if at.index(2) == 0 => {
                    prop_assert_eq!(receiver.unfocus(), pc.0.take().or(pc.1.take()));
                }
                0 => {
                    receiver.release();
                    pc.1 = pc.0.take();
                }
                1 => {
                    let long = Long {
                        round: round.max(1),
                        device: [1, 2, 3, 0x10][at.index(4)],
                        number: at.index(3) as u32 + 1,
                        event: &bytes,
                    };
                    if receiver.long(&long, &mut pc) == LongRead::Done {
                        prop_assert_eq!(receiver.long(&long, &mut pc), LongRead::Done);
                    }
                }
                _ => {
                    if let Some(part) = bytes.get(6..).and_then(InputPart::decode) {
                        let _ = receiver.part(round.max(1), &part, &mut pc);
                        let (_, applied) = receiver.applied();
                        prop_assert!(applied == before || applied == part.number);
                        // The other end hears any confirmation.
                        let mut sender = InputSender::default();
                        let _ = sender.confirmed(0, part.number as u16, part.number, &mut Vec::new());
                    }
                }
            }
        }
    }
}
