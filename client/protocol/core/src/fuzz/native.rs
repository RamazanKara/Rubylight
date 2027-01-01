//! The native protocol's decoders. Inputs are its byte vectors, edited, cut short or extended, and
//! random bytes; what decodes has to encode to bytes that decode to the same.

use super::{message, proptest, vec, Index};
use crate::native::datagram::{Header, Part, PartHead, Side};
use crate::native::hello::{BulkHello, ClientHello, HostHello};
use crate::native::input::{Event, InputPart, InputReceiver, InputSender, Leases, TextRead};
use crate::native::picture::PictureHead;
use crate::native::record::{next, next_usb, Record, State, Text, Urgent, Usb, MAX_STATE, MAX_USB};
use crate::native::{sort, stream};
use alloc::vec::Vec;
use proptest::prelude::*;
use proptest::sample::select;

const RECORDS: &str = include_str!("../../tests/native/records.txt");
const DATAGRAMS: &str = include_str!("../../tests/native/datagrams.txt");
const PICTURES: &str = include_str!("../../tests/native/pictures.txt");
const INPUT: &str = include_str!("../../tests/native/input.txt");
const STREAMS: &str = include_str!("../../tests/native/streams.txt");

/// The bytes of each of a file's vectors.
fn seeds(file: &str) -> Vec<Vec<u8>> {
    let hex = file.lines().filter_map(|line| line.strip_prefix("hex "));
    hex.map(|hex| {
        let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        (0..hex.len()).step_by(2).map(byte).collect()
    })
    .collect()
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
        Part::Sound(sound) => sound.encode_into(&mut out),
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
            record_round_trip!(record, MAX_STATE, Urgent, State, Text, ClientHello, HostHello);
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
            prop_assert!(head.json <= stream::MAX_JSON);
            same!(head, stream::RequestHead::decode(&head.encode()));
        }
        if let Some(head) = bytes.first_chunk().and_then(|b| stream::AnswerHead::decode(b, method)) {
            prop_assert!(head.json <= stream::answer_limit(method));
            same!(head, stream::AnswerHead::decode(&head.encode(), method));
        }
        if let Some(head) = bytes.first_chunk().and_then(stream::FileHead::decode) {
            same!(head, stream::FileHead::decode(&head.encode()));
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

    /// A sender that is proven and still sends nonsense: parts, text records and silences in any
    /// order. Nothing panics, and the numbers applied stay those that were sent.
    #[test]
    fn native_input_from_a_broken_sender(
        steps in vec((message(select(seeds(INPUT))), 0u8..8, any::<Index>()), 1..12),
    ) {
        let mut receiver = InputReceiver::default();
        let mut leases = Leases::default();
        for (bytes, step, at) in steps {
            let mut apply = |device: u8, event: &Event<'_>| {
                let _ = leases.admit(device, event, |surface| surface % 2 == 0);
            };
            let (round, before) = receiver.applied();
            match step {
                0 => receiver.release(),
                1 => {
                    let text = Text {
                        round,
                        number: at.index(4) as u32,
                        lease: 0,
                        surface: 0,
                        text: "x",
                    };
                    let read = receiver.text(&text, &mut apply);
                    if read == TextRead::Done {
                        prop_assert_eq!(receiver.text(&text, &mut apply), TextRead::Done);
                    }
                }
                _ => {
                    if let Some(part) = bytes.get(6..).and_then(InputPart::decode) {
                        let _ = receiver.part(round, &part, &mut apply);
                        let (_, applied) = receiver.applied();
                        prop_assert!(applied == before || applied == part.number);
                        // The other end hears any confirmation.
                        let mut sender = InputSender::default();
                        let _ = sender.confirmed(part.number as u16, part.number);
                    }
                }
            }
        }
    }
}
