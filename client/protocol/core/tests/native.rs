//! The native protocol against its byte vectors in `tests/native/*.txt`: what the fields of each
//! say encodes to its bytes, and the bytes decode to the fields. `sealed.txt` is checked by
//! `rubylight-wire`, which has the ciphers.

use rubylight_protocol::native::datagram::{
    Beside, Class, Clock, Haptics, Header, Levels, Part, PartHead, Path, Side, Sound, SoundCopy,
    Step, Test, kind as part_kind,
};
use rubylight_protocol::native::feedback::{Feedback, Missing, Need, TrackState};
use rubylight_protocol::native::hello::{BulkHello, ClientHello, CodecOffer, HostHello};
use rubylight_protocol::native::input::{
    CONTROLLER, Event, InputPart, InputReceiver, InputSender, KEYBOARD, MOUSE, Place, Taken, What,
};
use rubylight_protocol::native::picture::{Description, PictureHead, PictureKind, Shard};
use rubylight_protocol::native::record::{
    self, Cursor, MAX_HELLO, MAX_STATE, MAX_TEXT, MAX_URGENT, Message, Record, State, Text, Urgent,
    Usb, kind, next, next_usb,
};
use rubylight_protocol::native::stream::{self, AnswerHead, FileHead, RequestHead};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::str::FromStr;

struct Vector {
    name: &'static str,
    fields: BTreeMap<&'static str, &'static str>,
    bytes: Vec<u8>,
    read: RefCell<BTreeSet<&'static str>>,
}

impl Vector {
    fn text(&self, key: &'static str) -> &'static str {
        self.read.borrow_mut().insert(key);
        self.fields
            .get(key)
            .unwrap_or_else(|| panic!("{}: no {key}", self.name))
    }

    fn n<T: FromStr<Err: Debug>>(&self, key: &'static str) -> T {
        self.text(key).parse().unwrap()
    }

    fn list<T: FromStr<Err: Debug>>(&self, key: &'static str) -> Vec<T> {
        numbers(self.text(key), ',')
    }

    fn array<T: FromStr<Err: Debug> + Debug, const N: usize>(&self, key: &'static str) -> [T; N] {
        self.list(key).try_into().unwrap()
    }

    /// Groups like `1/2/3,4/5/6`.
    fn rows(&self, key: &'static str) -> Vec<Vec<u64>> {
        match self.text(key) {
            "-" => Vec::new(),
            rows => rows.split(',').map(|row| numbers(row, '/')).collect(),
        }
    }

    fn hex(&self, key: &'static str) -> Vec<u8> {
        hex(self.text(key))
    }

    fn place(&self) -> Option<Place> {
        let text = self.text("place");
        (text != "-").then(|| {
            let [revision, x, y] = numbers(text, '/').try_into().unwrap();
            Place { revision, x, y }
        })
    }
}

fn numbers<T: FromStr<Err: Debug>>(text: &str, by: char) -> Vec<T> {
    if text == "-" {
        return Vec::new();
    }
    text.split(by).map(|n| n.parse().unwrap()).collect()
}

fn hex(text: &str) -> Vec<u8> {
    if text == "-" {
        return Vec::new();
    }
    assert!(text.len().is_multiple_of(2));
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// Runs `check` on every block of a file, and wants every field looked at.
fn each(file: &'static str, check: impl Fn(&Vector)) {
    let mut count = 0;
    for block in file.split("\n\n") {
        let mut lines = block.lines().filter(|line| !line.starts_with('#'));
        let Some(name) = lines.next() else { continue };
        let mut fields: BTreeMap<_, _> = lines.map(|line| line.split_once(' ').unwrap()).collect();
        let vector = Vector {
            name,
            bytes: hex(fields.remove("hex").unwrap()),
            fields,
            read: RefCell::default(),
        };
        check(&vector);
        let read = vector.read.borrow();
        assert!(
            vector.fields.keys().eq(read.iter()),
            "{name}: read {read:?}"
        );
        count += 1;
    }
    assert!(count > 3);
}

const RECORDS: &str = include_str!("native/records.txt");
const DATAGRAMS: &str = include_str!("native/datagrams.txt");

#[test]
fn streams() {
    each(include_str!("native/streams.txt"), |v| {
        if v.name.starts_with("stream-") {
            let kind = v.n("type");
            assert_eq!(v.n::<u16>("version"), stream::VERSION);
            assert_eq!(stream::head(kind), v.bytes[..], "{}", v.name);
            assert_eq!(stream::open(v.bytes[..].try_into().unwrap()), Ok(kind));
        } else if v.name.starts_with("request-") {
            let head = RequestHead {
                method: v.n("method"),
                flags: v.n("flags"),
                json: v.n("json"),
                operation: v.n("operation"),
            };
            assert_eq!(head.encode(), v.bytes[..], "{}", v.name);
            let bytes = v.bytes[..].try_into().unwrap();
            assert_eq!(RequestHead::decode(bytes), Some(head));
        } else if v.name.starts_with("answer-") {
            let head = AnswerHead {
                status: v.n("status"),
                flags: v.n("flags"),
                json: v.n("json"),
            };
            assert_eq!(head.encode(), v.bytes[..], "{}", v.name);
            let bytes = v.bytes[..].try_into().unwrap();
            let method = stream::method::LIBRARY;
            assert_eq!(AnswerHead::decode(bytes, method), Some(head));
        } else {
            let head = FileHead {
                transfer: v.n("transfer"),
                offset: v.n("offset"),
                bytes: v.n("bytes"),
            };
            assert_eq!(head.encode(), v.bytes[..], "{}", v.name);
            let bytes = v.bytes[..].try_into().unwrap();
            assert_eq!(FileHead::decode(bytes), Some(head));
        }
    });
}

/// A record of any stream.
#[derive(Debug, PartialEq)]
enum Any<'a> {
    Client(ClientHello),
    Host(HostHello),
    Bulk(BulkHello),
    Urgent(Urgent<'a>),
    State(State<'a>),
    Text(Text<'a>),
    Usb(Usb<'a>),
}

impl<'a> Any<'a> {
    fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match self {
            Self::Client(hello) => hello.encode_into(&mut out),
            Self::Host(hello) => hello.encode_into(&mut out),
            Self::Bulk(hello) => {
                hello.encode_into(&mut out);
                true
            }
            Self::Urgent(record) => record.encode_into(&mut out),
            Self::State(record) => record.encode_into(&mut out),
            Self::Text(record) => record.encode_into(&mut out),
            Self::Usb(record) => record.encode_into(&mut out),
        }
        .then_some(out)
    }

    /// Reads `bytes` with the decoder of `self`'s stream.
    fn decode_like(&self, bytes: &'a [u8]) -> Option<Self> {
        let take = |limit| next(bytes, limit).unwrap().unwrap();
        let ((record, used), usb) = match self {
            Self::Usb(_) => (next_usb(bytes).unwrap().unwrap(), true),
            Self::Urgent(_) => (take(MAX_URGENT), false),
            Self::State(_) => (take(MAX_STATE), false),
            Self::Text(_) => (take(MAX_TEXT), false),
            _ => (take(MAX_HELLO), false),
        };
        assert_eq!(used, bytes.len());
        assert_eq!(usb, matches!(self, Self::Usb(_)));
        match self {
            Self::Client(_) => ClientHello::decode(record).map(Self::Client),
            Self::Host(_) => HostHello::decode(record).map(Self::Host),
            Self::Bulk(_) => BulkHello::decode(record).map(Self::Bulk),
            Self::Urgent(_) => Urgent::decode(record).map(Self::Urgent),
            Self::State(_) => State::decode(record).map(Self::State),
            Self::Text(_) => Text::decode(record).map(Self::Text),
            Self::Usb(_) => Usb::decode(record).map(Self::Usb),
        }
    }
}

/// The record `v`'s fields describe; `bytes` keeps what it borrows.
fn record<'a>(v: &Vector, bytes: &'a mut Vec<u8>) -> Any<'a> {
    let borrowed = ["json", "payload", "data"];
    if let Some(key) = borrowed.into_iter().find(|key| v.fields.contains_key(key)) {
        *bytes = v.hex(key);
    }
    let message = |action, payload| Message {
        action,
        scope: v.n("scope"),
        epoch: v.n("epoch"),
        id: v.n("id"),
        payload,
    };
    match v.name {
        "client-hello" | "client-hello-bare" => Any::Client(ClientHello {
            version: v.n("version"),
            role: v.n("role"),
            flags: v.n("flags"),
            picture_tracks: v.n("picture_tracks"),
            sound_tracks: v.n("sound_tracks"),
            ciphers: v.n("ciphers"),
            fastest: v.n("fastest"),
            features: v.list("features"),
            kinds: v.list("kinds"),
            codecs: v
                .rows("codecs")
                .iter()
                .map(|row| CodecOffer {
                    codec: row[0] as u8,
                    samples: row[1] as u8,
                    hdr: row[2] as u8,
                    flags: row[3] as u8,
                    width: row[4] as u16,
                    height: row[5] as u16,
                    rate: row[6] as u32,
                })
                .collect(),
        }),
        "host-hello" => Any::Host(HostHello {
            version: v.n("version"),
            cipher: v.n("cipher"),
            flags: v.n("flags"),
            run: v.hex("run").try_into().unwrap(),
            nonce: v.hex("nonce").try_into().unwrap(),
            permissions: v.n("permissions"),
            features: v.list("features"),
            kinds: v.list("kinds"),
        }),
        "bulk-hello" => Any::Bulk(BulkHello {
            first: v.hex("first").try_into().unwrap(),
        }),
        "refused" => Any::Urgent(Urgent::Refused {
            kind: v.n("type"),
            reason: v.n("reason"),
        }),
        "track-ready" => Any::Urgent(Urgent::TrackReady {
            track: v.n("track"),
            epoch: v.n("epoch"),
            picture: v.n("picture"),
        }),
        "track-changed" => Any::Urgent(Urgent::TrackChanged {
            track: v.n("track"),
            epoch: v.n("epoch"),
            reason: v.n("reason"),
        }),
        "track-ended" => Any::Urgent(Urgent::TrackEnded {
            track: v.n("track"),
            reason: v.n("reason"),
        }),
        "focus" => Any::Urgent(Urgent::Focus {
            lease: v.n("lease"),
            surface: v.n("surface"),
            taken: v.n::<u8>("taken") == 1,
        }),
        "cancel" => Any::Urgent(Urgent::Cancel {
            operation: v.n("operation"),
        }),
        "stop" => Any::Urgent(Urgent::Stop {
            what: v.n("what"),
            id: v.n("id"),
        }),
        "revoke" => Any::Urgent(Urgent::Revoke {
            what: v.n("what"),
            id: v.n("id"),
            reason: v.n("reason"),
        }),
        "motor-zero" => Any::Urgent(Urgent::MotorZero {
            controller: v.n("controller"),
            generation: v.n("generation"),
            counter: v.n("counter"),
        }),
        "message" => Any::Urgent(Urgent::Message(message(false, bytes))),
        "message-action" => Any::State(State::Message(message(true, bytes))),
        "cursor-shape" => Any::State(State::CursorShape {
            track: v.n("track"),
            cursor: match v.n("shape") {
                0u8 => Cursor::Hidden,
                1 => Cursor::Default,
                _ => Cursor::Image,
            },
            id: v.n("id"),
        }),
        "clipboard-offer" => Any::State(State::ClipboardOffer {
            revision: v.n("revision"),
            formats: v.n("formats"),
            size: v.n("size"),
        }),
        "changed" | "changed-too-large" => Any::State(State::Changed {
            resource: v.n("resource"),
            flags: v.n("flags"),
            revision: v.n("revision"),
            json: bytes,
        }),
        "subscription-ended" => Any::State(State::SubscriptionEnded {
            resource: v.n("resource"),
            reason: v.n("reason"),
        }),
        "battery" => Any::State(State::Battery {
            controller: v.n("controller"),
            generation: v.n("generation"),
            state: v.n("state"),
            percent: v.n("percent"),
        }),
        "text" => Any::Text(Text {
            round: v.n("round"),
            number: v.n("number"),
            lease: v.n("lease"),
            surface: v.n("surface"),
            text: v.text("text"),
        }),
        "usb-data" => Any::Usb(Usb::Data(bytes)),
        "usb-message" => Any::Usb(Usb::Message(message(false, bytes))),
        other => panic!("{other}"),
    }
}

#[test]
fn records() {
    each(RECORDS, |v| {
        let mut bytes = Vec::new();
        let value = record(v, &mut bytes);
        assert_eq!(value.encode().as_ref(), Some(&v.bytes), "{}", v.name);
        assert_eq!(value.decode_like(&v.bytes).as_ref(), Some(&value));
    });
}

/// `v`'s record with `body` instead of its own.
fn with_body(v: &Vector, body: &[u8]) -> Vec<u8> {
    let mut bytes = v.bytes[..2].to_vec();
    if v.name.starts_with("usb-") {
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    } else {
        bytes.extend_from_slice(&(body.len() as u16).to_le_bytes());
    }
    bytes.extend_from_slice(body);
    bytes
}

#[test]
fn every_kind_of_record_can_grow_at_its_end_and_not_shrink() {
    let seen = RefCell::new(BTreeSet::new());
    each(RECORDS, |v| {
        let mut bytes = Vec::new();
        let value = record(v, &mut bytes);
        let body = &v.bytes[if v.name.starts_with("usb-") { 6 } else { 4 }..];
        for more in [&[0][..], &[0xFF; 9]] {
            let grown = with_body(v, &[body, more].concat());
            assert_eq!(
                value.decode_like(&grown).as_ref(),
                Some(&value),
                "{}",
                v.name
            );
        }
        for len in 0..body.len() {
            let short = with_body(v, &body[..len]);
            assert_eq!(value.decode_like(&short), None, "{} of {len}", v.name);
        }
        seen.borrow_mut()
            .insert(u16::from_le_bytes([v.bytes[0], v.bytes[1]]));
    });
    let all = [
        kind::CLIENT_HELLO,
        kind::HOST_HELLO,
        kind::BULK_HELLO,
        kind::REFUSED,
        kind::TRACK_READY,
        kind::TRACK_CHANGED,
        kind::TRACK_ENDED,
        kind::FOCUS,
        kind::CURSOR_SHAPE,
        kind::CLIPBOARD_OFFER,
        kind::CHANGED,
        kind::SUBSCRIPTION_ENDED,
        kind::BATTERY,
        kind::TEXT,
        kind::MESSAGE,
        kind::USB_DATA,
        kind::CANCEL,
        kind::STOP,
        kind::REVOKE,
        kind::MOTOR_ZERO,
        kind::MESSAGE_ACTION,
    ];
    // No type that a decoder takes is missing above, and none is without a vector.
    let read = |kind: u16| {
        let body = &[1; 64];
        let record = Record { kind, body };
        ClientHello::decode(record).is_some()
            || HostHello::decode(record).is_some()
            || BulkHello::decode(record).is_some()
            || Urgent::decode(record).is_some()
            || State::decode(record).is_some()
            || [0, 1].iter().any(|_| known_by_length(kind))
    };
    let seen = seen.into_inner();
    assert!(seen.iter().eq(BTreeSet::from(all).iter()));
    for kind in 0..=u16::MAX {
        assert!(
            !read(kind) || seen.contains(&kind),
            "{kind:#x} has no vector"
        );
    }
}

/// Whether a text or USB decoder takes `kind`, with a body that holds its lengths.
fn known_by_length(kind: u16) -> bool {
    let text = &[0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, b'a'];
    let data = &[1, 0, 0, 0, 7];
    Text::decode(Record { kind, body: text }).is_some()
        || Usb::decode(Record { kind, body: data }).is_some()
}

#[test]
fn an_unknown_action_is_told_from_an_unknown_notice() {
    for (kind, action) in [(0x0099, false), (0x8099, true)] {
        let body = &[0; 32];
        let record = Record { kind, body };
        assert!(Urgent::decode(record).is_none() && State::decode(record).is_none());
        assert_eq!(record.kind & record::ACTION != 0, action);
    }
}

#[test]
fn datagrams() {
    let seen = RefCell::new(BTreeSet::new());
    each(DATAGRAMS, |v| {
        if v.name == "header" {
            let header = Header {
                connection: v.hex("connection").try_into().unwrap(),
                sequence: v.n("sequence"),
            };
            assert_eq!(header.encode(), v.bytes[..]);
            let mut datagram = v.bytes.clone();
            datagram.extend_from_slice(&[0; 22]);
            assert_eq!(Header::decode(&datagram), Some(header));
            // Flags are ignored.
            datagram[1] = 0xFF;
            assert_eq!(Header::decode(&datagram), Some(header));
            datagram.pop();
            assert_eq!(Header::decode(&datagram), None, "too short");
            return;
        }
        let head = PartHead {
            kind: v.n("kind"),
            flags: v.n("flags"),
            track: v.n("track"),
            epoch: v.n("epoch"),
        };
        let mut out = head.encode().to_vec();
        let (body, packet) = (RefCell::new(Vec::new()), RefCell::new([vec![], vec![]]));
        *body.borrow_mut() = ["shard", "packet", "body", "bytes", "filler"]
            .into_iter()
            .find(|key| v.fields.contains_key(key) && v.name != "test")
            .map(|key| v.hex(key))
            .unwrap_or_default();
        let bytes = body.borrow().clone();
        let from = match head.kind {
            part_kind::MICROPHONE | part_kind::INPUT => Side::Client,
            _ => Side::Host,
        };
        let (read, part) = Part::decode(&v.bytes, from).expect(v.name);
        assert_eq!(read, head, "{}", v.name);
        seen.borrow_mut().insert(head.kind);
        let value = match head.kind {
            part_kind::PICTURE | part_kind::PARITY => {
                let shard = Shard {
                    picture: v.n("picture"),
                    offset: v.n("offset"),
                    data: v.n("data"),
                    parity: v.n("parity"),
                    index: v.n("index"),
                    padding: v.n("padding"),
                    block: v.n("block"),
                    blocks: v.n("blocks"),
                };
                assert_eq!(shard.kind(), head.kind);
                out.extend_from_slice(&shard.encode());
                out.extend_from_slice(&bytes);
                Part::Shard(shard, &bytes)
            }
            part_kind::SOUND | part_kind::MICROPHONE => {
                let count: usize = v.n("copies");
                let mut copies = [None; 2];
                let mut packets = packet.borrow_mut();
                let mut backs = [0; 2];
                for (i, key) in ["copy1", "copy2"].into_iter().take(count).enumerate() {
                    let (back, bytes) = v.text(key).split_once('/').unwrap();
                    (backs[i], packets[i]) = (back.parse().unwrap(), hex(bytes));
                }
                let packets = packets.each_ref();
                for i in 0..count {
                    copies[i] = Some(SoundCopy {
                        back: backs[i],
                        packet: packets[i],
                    });
                }
                let sound = Sound {
                    position: v.n("position"),
                    format: v.n("format"),
                    piece: v.n("piece"),
                    pieces: v.n("pieces"),
                    packet: &bytes,
                    copies,
                };
                assert!(sound.encode_into(&mut out));
                assert_eq!(sound.encoded_len(), out.len() - 6);
                assert_eq!(part, Part::Sound(sound), "{}", v.name);
                assert_eq!(out, v.bytes, "{}", v.name);
                return;
            }
            part_kind::INPUT => {
                let number: u32 = v.n("number");
                out.extend_from_slice(&number.to_le_bytes());
                out.extend_from_slice(&bytes);
                Part::Input(InputPart {
                    number,
                    body: &bytes,
                })
            }
            part_kind::FEEDBACK => {
                let feedback = feedback(v);
                assert!(feedback.encode_into(&mut out));
                assert_eq!(feedback.encoded_len(), out.len() - 6);
                Part::Feedback(feedback)
            }
            part_kind::CLOCK => {
                let clock = Clock {
                    asked_us: v.n("asked_us"),
                    received_us: v.n("received_us"),
                    answered_us: v.n("answered_us"),
                };
                out.extend_from_slice(&clock.encode());
                Part::Clock(clock)
            }
            part_kind::BESIDE => {
                let beside = Beside {
                    picture: v.n("picture"),
                    revision: v.n("revision"),
                    piece: v.n("piece"),
                    pieces: v.n("pieces"),
                    item: v.n("item"),
                    bytes: &bytes,
                };
                assert!(beside.encode_into(&mut out));
                Part::Beside(beside)
            }
            part_kind::HAPTICS => {
                let levels = v.fields.contains_key("levels");
                let levels = levels.then(|| Levels(v.array("levels")).encode());
                let haptics = Haptics {
                    controller: v.n("controller"),
                    what: v.n("what"),
                    generation: v.n("generation"),
                    counter: v.n("counter"),
                    bytes: levels.as_ref().map_or(&bytes, |levels| levels),
                };
                assert!(haptics.encode_into(&mut out));
                assert_eq!(part, Part::Haptics(haptics));
                assert_eq!(out, v.bytes, "{}", v.name);
                return;
            }
            part_kind::PATH => {
                let path = Path {
                    step: match v.n("step") {
                        1u8 => Step::Probe,
                        2 => Step::Challenge,
                        3 => Step::Confirm,
                        _ => Step::Moved,
                    },
                    class: match v.n("class") {
                        0u8 => Class::Rest,
                        _ => Class::Pictures,
                    },
                    token: v.hex("token").try_into().unwrap(),
                };
                out.extend_from_slice(&path.encode());
                Part::Path(path)
            }
            part_kind::TEST => {
                let test = Test {
                    test: v.n("test"),
                    index: v.n("index"),
                    milliseconds: v.n("milliseconds"),
                    bytes: v.n("bytes"),
                };
                out.extend_from_slice(&test.encode().unwrap());
                out.extend_from_slice(&v.hex("filler"));
                Part::Test(test)
            }
            part_kind::KEEP_AWAKE => {
                out.extend_from_slice(&bytes);
                Part::KeepAwake
            }
            _ => {
                out.extend_from_slice(&bytes);
                Part::Unknown
            }
        };
        assert_eq!(part, value, "{}", v.name);
        assert_eq!(out, v.bytes, "{}", v.name);
    });
    assert!((1..=12).all(|kind| seen.borrow().contains(&kind)));
}

fn feedback(v: &Vector) -> Feedback {
    Feedback {
        base: v.n("base"),
        report: v.n("report"),
        base_arrival_us: v.n("base_arrival_us"),
        stride: v.n("stride"),
        late: v.n("late"),
        input_round: v.n("input_round"),
        input_applied: v.n("input_applied"),
        entries: v.list("entries"),
        missing: v
            .rows("missing")
            .iter()
            .map(|row| Missing {
                track: row[0] as u16,
                picture: row[1] as u32,
                block: row[2] as u8,
                first: row[3] as u16,
                shards: row[4] as u16,
            })
            .collect(),
        tracks: v
            .rows("tracks")
            .iter()
            .map(|row| TrackState {
                track: row[0] as u16,
                epoch: row[1] as u16,
                need: match row[2] {
                    0 => Need::Nothing,
                    1 => Need::Keyframe,
                    _ => Need::After,
                },
                have: row[3] as u32,
                shards: row[4] as u32,
                lost: row[5] as u32,
                unrepaired: row[6] as u32,
            })
            .collect(),
    }
}

#[test]
fn picture_heads() {
    each(include_str!("native/pictures.txt"), |v| {
        let described = v.n::<u8>("flags") == 1;
        let head = PictureHead {
            kind: match v.n("kind") {
                0u8 => PictureKind::Follows,
                1 => PictureKind::Keyframe,
                _ => PictureKind::Recovery,
            },
            captured_us: v.n("captured_us"),
            reference: v.n("reference"),
            timed_picture: v.n("timed_picture"),
            encode_us: v.n("encode_us"),
            description: described.then(|| {
                let [width, height] = v.array("size");
                Description {
                    codec: v.n("codec"),
                    bits: v.n("bits"),
                    chroma: v.n("chroma"),
                    flags: v.n("color_flags"),
                    primaries: v.n("primaries"),
                    transfer: v.n("transfer"),
                    matrix: v.n("matrix"),
                    hdr: v.n("hdr"),
                    width,
                    height,
                    rate_millihz: v.n("rate_millihz"),
                    setup: v.n("setup"),
                    hdr_values: v.array("hdr_values"),
                }
            }),
        };
        let mut picture = v.bytes.clone();
        picture.extend_from_slice(b"codec");
        assert_eq!(
            PictureHead::decode(&picture),
            Some((head, v.bytes.len())),
            "{}",
            v.name
        );
        assert_eq!(PictureHead::decode(&v.bytes[..v.bytes.len() - 1]), None);
        if v.name != "newer" {
            let (bytes, len) = head.encode().unwrap();
            assert_eq!(bytes[..len], v.bytes, "{}", v.name);
        }
    });
}

fn event<'a>(v: &Vector) -> What<'a> {
    match v.name {
        "key" => What::Key {
            key: v.n("key"),
            flags: v.n("flags"),
            modifiers: v.n("modifiers"),
            down: v.n::<u8>("down") == 1,
        },
        "text" => What::Text(v.text("text")),
        "button" | "button-relative" => What::Button {
            button: v.n("button"),
            down: v.n::<u8>("down") == 1,
            place: v.place(),
        },
        "wheel" => What::Wheel {
            x: v.n("x"),
            y: v.n("y"),
            place: v.place(),
        },
        "focus" => What::Focus,
        "contact" => What::Contact {
            contact: v.n("contact"),
            action: v.n("action"),
            place: v.place().unwrap(),
            pressure: v.n("pressure"),
            major: v.n("major"),
            minor: v.n("minor"),
            rotation: v.n("rotation"),
        },
        "pen" => What::Pen {
            action: v.n("action"),
            tool: v.n("tool"),
            buttons: v.n("buttons"),
            tilt: v.n("tilt"),
            place: v.place().unwrap(),
            pressure: v.n("pressure"),
            rotation: v.n("rotation"),
            roll: v.n("roll"),
        },
        "touchpad" => {
            let mut contacts = [None; 5];
            for (contact, row) in contacts.iter_mut().zip(v.rows("contacts")) {
                *contact = Some((row[0] as u8, row[1] as u16, row[2] as u16));
            }
            What::Touchpad {
                buttons: v.n("buttons"),
                width_mm: v.n("width_mm"),
                height_mm: v.n("height_mm"),
                contacts,
            }
        }
        "arrival" => What::Arrival {
            family: v.n("family"),
            capabilities: v.n("capabilities"),
            buttons: v.n("buttons"),
            vendor: v.n("vendor"),
            product: v.n("product"),
        },
        "left" => What::Left,
        "pad" => What::Pad {
            buttons: v.n("buttons"),
            triggers: v.array("triggers"),
            sticks: v.array("sticks"),
        },
        "motion" => What::Motion {
            sensor: v.n("sensor"),
            xyz: v.array("xyz"),
        },
        "held-keys" => {
            let mut keys = [(0, 0); 16];
            for (key, row) in keys.iter_mut().zip(v.rows("keys")) {
                *key = (row[0] as u8, row[1] as u8);
            }
            What::HeldKeys(keys)
        }
        "pointer" => What::Pointer {
            buttons: v.n("buttons"),
            place: v.place(),
        },
        "move" => What::Move {
            dx: v.n("dx"),
            dy: v.n("dy"),
        },
        other => panic!("{other}"),
    }
}

#[test]
fn input() {
    let events = RefCell::new(BTreeMap::new());
    each(include_str!("native/input.txt"), |v| {
        if v.name == "part" {
            a_whole_part(&events.borrow(), &v.bytes);
            return;
        }
        let event = Event {
            lease: v.n("lease"),
            surface: v.n("surface"),
            what: event(v),
        };
        let mut bytes = Vec::new();
        event.encode_into(&mut bytes);
        assert_eq!(bytes, v.bytes, "{}", v.name);
        assert_eq!(Event::decode(&bytes), Some(event), "{}", v.name);
        events.borrow_mut().insert(v.name, event);
    });
}

/// A key, motion 10/-2, a click, motion 3/0, then a stick: both ends of the log.
fn a_whole_part(events: &BTreeMap<&str, Event<'_>>, expected: &[u8]) {
    let mut sender = InputSender::default();
    assert_eq!(sender.edge(KEYBOARD, &events["key"]), Taken::Logged);
    sender.motion(10, -2);
    assert_eq!(sender.edge(MOUSE, &events["button"]), Taken::Logged);
    sender.motion(3, 0);
    assert!(sender.state(CONTROLLER, &events["pad"], true));
    let mut part = Vec::new();
    assert!(sender.write(&mut part));
    assert_eq!(part, expected);

    let Some((head, Part::Input(input))) = Part::decode(&part, Side::Client) else {
        panic!("no input");
    };
    let mut applied = Vec::new();
    InputReceiver::default()
        .part(head.epoch, &input, |device, event| {
            applied.push(format!("{device} {:?}", event.what));
        })
        .unwrap();
    let expected = [
        (KEYBOARD, events["key"].what),
        (MOUSE, What::Move { dx: 10, dy: -2 }),
        (MOUSE, events["button"].what),
        (MOUSE, What::Move { dx: 3, dy: 0 }),
        (CONTROLLER, events["pad"].what),
    ]
    .map(|(device, what)| format!("{device} {what:?}"));
    assert_eq!(applied, expected);
}
