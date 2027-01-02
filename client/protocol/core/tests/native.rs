//! The native protocol against its byte vectors in `tests/native/*.txt`: what the fields of each
//! say encodes to its bytes, and the bytes decode to the fields, through the decoder that reads
//! them last. `sealed.txt` is checked by `rubylight-wire`, which has the ciphers.

use rubylight_protocol::cursor_shape::CursorState;
use rubylight_protocol::frame_warp::{Mask, Tags};
use rubylight_protocol::frame_warp_v2::FrameWarpV2Meta;
use rubylight_protocol::motion_cover::{self, MOTION_COVER_MESSAGE_TYPE, Moves};
use rubylight_protocol::native::datagram::{
    Beside, Class, Clock, Haptics, Header, Levels, MAX_BESIDE, Part, PartHead, Path, Side, Sound,
    SoundCopy, Step, Test, haptic, item, kind as part_kind,
};
use rubylight_protocol::native::feedback::{Feedback, Missing, Need, TrackState};
use rubylight_protocol::native::hello::{BulkHello, ClientHello, CodecOffer, HostHello};
use rubylight_protocol::native::input::{
    Applies, CONTROLLER, CONTROLLERS, Event, InputPart, InputReceiver, InputSender, KEYBOARD,
    LongRead, MARKER, MOUSE, Pc, Place, Taken, What,
};
use rubylight_protocol::native::picture::{Description, PictureHead, PictureKind, Shard};
use rubylight_protocol::native::record::{
    self, Cursor, Long, MAX_HELLO, MAX_STATE, MAX_TEXT, MAX_URGENT, Message, Record, State, Urgent,
    Usb, kind, next, next_usb,
};
use rubylight_protocol::native::route::{HEADERS, REQUEST_HEADERS, RouteAnswer, RouteRequest};
use rubylight_protocol::native::stream::{self, AnswerHead, FileHead, RequestHead};
use rubylight_protocol::steam_controller::{SteamAttributes, SteamHaptic};
use rubylight_protocol::text_input::{TEXT_INPUT_MESSAGE_TYPE, TextInputRequest};
use rubylight_protocol::usb::{USB_MESSAGE_TYPE, UsbMessage};
use rubylight_protocol::usbip;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::str::FromStr;

#[path = "native/vectors.rs"]
mod vectors;
use vectors::{hex, parts, vectors};

/// An example, and which of its fields were looked at.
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

    /// A text that may be absent, or long and of repeated pieces.
    fn maybe(&self, key: &'static str) -> Option<String> {
        let found = self.fields.contains_key(key);
        found.then(|| parts(self.text(key), '\0').concat())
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
        let rows = parts(self.text(key), ',').into_iter();
        rows.map(|row| numbers(row, '/')).collect()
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
    let numbers = parts(text, by).into_iter();
    numbers.map(|n| n.parse().unwrap()).collect()
}

/// Runs `check` on every example of a file, and wants every field looked at.
fn each(file: &'static str, mut check: impl FnMut(&Vector)) {
    for vector in vectors(file) {
        let vector = Vector {
            name: vector.name,
            fields: vector.fields,
            bytes: vector.bytes,
            read: RefCell::default(),
        };
        check(&vector);
        let (name, read) = (vector.name, vector.read.borrow());
        assert!(
            vector.fields.keys().eq(read.iter()),
            "{name}: read {read:?}"
        );
    }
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
            let method = v.n("method");
            assert_eq!(AnswerHead::decode(bytes, method), Some(head), "{}", v.name);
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

#[test]
fn routes() {
    each(include_str!("native/routes.txt"), |v| {
        let text = |key| v.maybe(key);
        let (kind, bytes) = (text("type"), v.n("bytes"));
        let headers = |known: &[&'static str]| {
            let known = known.iter();
            known
                .filter_map(|name| Some((*name, text(name)?)))
                .collect()
        };
        if v.name.starts_with("request-") {
            let head = RouteRequest {
                verb: text("verb").unwrap(),
                target: text("target").unwrap(),
                kind,
                bytes,
                headers: headers(&REQUEST_HEADERS),
            };
            assert_eq!(head.encode().unwrap().as_bytes(), v.bytes, "{}", v.name);
            assert_eq!(RouteRequest::decode(&v.bytes), Ok(head), "{}", v.name);
        } else {
            let head = RouteAnswer {
                kind,
                bytes,
                headers: headers(&HEADERS),
            };
            assert_eq!(head.encode().unwrap().as_bytes(), v.bytes, "{}", v.name);
            assert_eq!(RouteAnswer::decode(&v.bytes), Some(head), "{}", v.name);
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
    Long(Long<'a>),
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
            Self::Long(record) => record.encode_into(&mut out),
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
            Self::Long(_) => (take(MAX_TEXT), false),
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
            Self::Long(_) => Long::decode(record).map(Self::Long),
            Self::Usb(_) => Usb::decode(record).map(Self::Usb),
        }
    }
}

/// The record `v`'s fields describe; `bytes` keeps what it borrows.
fn record<'a>(v: &Vector, bytes: &'a mut Vec<u8>) -> Any<'a> {
    let borrowed = ["json", "payload", "data", "event"];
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
    // What follows a name's kind says which example it is.
    let is = |kind: &str| v.name.starts_with(kind);
    match v.name {
        _ if is("client-hello") => Any::Client(ClientHello {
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
        _ if is("host-hello") => Any::Host(HostHello {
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
            receive_kib: v.n("receive_kib"),
        }),
        "refused" => Any::Urgent(Urgent::Refused {
            kind: v.n("type"),
            reason: v.n("reason"),
        }),
        _ if is("track-ready") => Any::Urgent(Urgent::TrackReady {
            track: v.n("track"),
            epoch: v.n("epoch"),
            picture: v.n("picture"),
            format: v.n("format"),
        }),
        _ if is("track-changed") => Any::Urgent(Urgent::TrackChanged {
            track: v.n("track"),
            epoch: v.n("epoch"),
            reason: v.n("reason"),
            format: v.n("format"),
        }),
        "track-ended" => Any::Urgent(Urgent::TrackEnded {
            track: v.n("track"),
            reason: v.n("reason"),
        }),
        "focus-lost" => Any::Urgent(Urgent::FocusLost {
            lease: v.n("lease"),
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
        _ if is("track-pause") => Any::Urgent(Urgent::TrackPause {
            track: v.n("track"),
            paused: v.n::<u8>("paused") == 1,
        }),
        "message-action" => Any::State(State::Message(message(true, bytes))),
        _ if is("message") => Any::Urgent(Urgent::Message(message(false, bytes))),
        _ if is("cursor-shape") => Any::State(State::CursorShape {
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
        _ if is("changed") => Any::State(State::Changed {
            resource: v.n("resource"),
            flags: v.n("flags"),
            revision: v.n("revision"),
            json: bytes,
        }),
        "subscription-ended" => Any::State(State::SubscriptionEnded {
            resource: v.n("resource"),
            reason: v.n("reason"),
        }),
        "heartbeat" => Any::State(State::Heartbeat),
        "battery" => Any::State(State::Battery {
            controller: v.n("controller"),
            generation: v.n("generation"),
            state: v.n("state"),
            percent: v.n("percent"),
        }),
        _ if is("long-") => Any::Long(Long {
            round: v.n("round"),
            device: v.n("device"),
            number: v.n("number"),
            event: bytes,
        }),
        _ if is("usb-data") => Any::Usb(Usb::Data(bytes)),
        "usb-message" => Any::Usb(Usb::Message(message(false, bytes))),
        other => panic!("{other}"),
    }
}

#[test]
fn records() {
    each(RECORDS, |v| {
        let mut bytes = Vec::new();
        let value = record(v, &mut bytes);
        // Tagged fields of a later version, which this one can only read.
        let tagged = v.fields.contains_key("tagged").then(|| v.hex("tagged"));
        let mut encoded = value.encode().unwrap();
        if let Some(tagged) = tagged {
            encoded = with_body(v, &[&encoded[4..], &tagged].concat());
        }
        assert_eq!(encoded, v.bytes, "{}", v.name);
        assert_eq!(value.decode_like(&v.bytes).as_ref(), Some(&value));
        reads_on(&value, v.name);
    });
}

/// What a record carries for another module decodes there as well, and is the same again.
fn reads_on(value: &Any<'_>, name: &str) {
    let message = match value {
        Any::Urgent(Urgent::Message(message)) | Any::State(State::Message(message)) => message,
        Any::Usb(Usb::Message(message)) => message,
        Any::Usb(Usb::Data(bytes)) if name == "usb-data" => {
            let (op, _) = bytes.split_first_chunk().unwrap();
            let op = usbip::OpHeader::decode(op);
            assert_eq!(
                (op.version, op.code),
                (usbip::VERSION, usbip::OP_REQ_IMPORT)
            );
            let busid = usbip::decode_import_request((*bytes).try_into().unwrap());
            assert_eq!(busid.as_deref(), Some("1-4"));
            return;
        }
        Any::Long(long) => {
            let event = Event::decode(long.event).unwrap();
            assert!(event.belongs_to(long.device), "{name}");
            let mut again = Vec::new();
            event.encode_into(&mut again);
            assert_eq!(again, long.event, "{name}");
            return;
        }
        Any::State(State::Changed { json, .. }) => {
            assert!(json.is_ascii(), "{name}");
            return;
        }
        _ => return,
    };
    let again = match message.id {
        TEXT_INPUT_MESSAGE_TYPE => {
            let request = TextInputRequest::decode(message.payload).unwrap();
            request.encode().to_vec()
        }
        MOTION_COVER_MESSAGE_TYPE => {
            let request = motion_cover::Request::decode(message.payload).unwrap();
            request.encode().to_vec()
        }
        USB_MESSAGE_TYPE => {
            let attach = UsbMessage::decode(message.payload).unwrap();
            attach.encode().unwrap()
        }
        other => panic!("{other:#x}"),
    };
    // The largest has more than today's fields.
    assert!(message.payload.starts_with(&again), "{name}");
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
    let mut seen = BTreeSet::new();
    each(RECORDS, |v| {
        let mut bytes = Vec::new();
        let value = record(v, &mut bytes);
        let body = &v.bytes[if v.name.starts_with("usb-") { 6 } else { 4 }..];
        seen.insert(u16::from_le_bytes([v.bytes[0], v.bytes[1]]));
        if v.name.ends_with("-largest") {
            return;
        }
        if v.fields.contains_key("tagged") {
            v.text("tagged");
            return;
        }
        // Both hellos by tagged fields, every other record by any bytes.
        let hello = matches!(value, Any::Client(_) | Any::Host(_));
        let more: [&[u8]; 2] = if hello {
            [&[0; 4], &[9, 0, 1, 0, 0xFF, 8, 0, 0, 0]]
        } else {
            [&[0], &[0xFF; 9]]
        };
        for more in more {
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
    });
    let all = [
        kind::CLIENT_HELLO,
        kind::HOST_HELLO,
        kind::BULK_HELLO,
        kind::REFUSED,
        kind::TRACK_READY,
        kind::TRACK_CHANGED,
        kind::TRACK_ENDED,
        kind::FOCUS_LOST,
        kind::CURSOR_SHAPE,
        kind::CLIPBOARD_OFFER,
        kind::CHANGED,
        kind::SUBSCRIPTION_ENDED,
        kind::BATTERY,
        kind::HEARTBEAT,
        kind::LONG_EDGE,
        kind::MESSAGE,
        kind::USB_DATA,
        kind::CANCEL,
        kind::STOP,
        kind::REVOKE,
        kind::MOTOR_ZERO,
        kind::TRACK_PAUSE,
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
            || known_by_length(kind)
    };
    assert!(seen.iter().eq(BTreeSet::from(all).iter()));
    for kind in 0..=u16::MAX {
        assert!(
            !read(kind) || seen.contains(&kind),
            "{kind:#x} has no vector"
        );
    }
}

/// Whether the long edges' or USB's decoder takes `kind`, with a body that holds its lengths.
fn known_by_length(kind: u16) -> bool {
    let long = &[1, 0, 2, 1, 0, 0, 0, 1, 0, b'a'];
    let data = &[1, 0, 0, 0, 7];
    Long::decode(Record { kind, body: long }).is_some()
        || Usb::decode(Record { kind, body: data }).is_some()
}

/// The modules with numbers in them: all of `native.rs`.
const MODULES: [(&str, &str); 10] = [
    ("native", include_str!("../src/native.rs")),
    ("datagram", include_str!("../src/native/datagram.rs")),
    ("feedback", include_str!("../src/native/feedback.rs")),
    ("hello", include_str!("../src/native/hello.rs")),
    ("input", include_str!("../src/native/input.rs")),
    ("picture", include_str!("../src/native/picture.rs")),
    ("record", include_str!("../src/native/record.rs")),
    ("route", include_str!("../src/native/route.rs")),
    ("sort", include_str!("../src/native/sort.rs")),
    ("stream", include_str!("../src/native/stream.rs")),
];

/// The value of a constant as it is written: numbers and names of `known` with `|` and `<<`.
fn value(text: &str, known: &BTreeMap<String, u64>) -> u64 {
    let one = |text: &str| match text.trim() {
        "crate::input_repeat::MOUSE_CHANNEL" => {
            rubylight_protocol::input_repeat::MOUSE_CHANNEL.into()
        }
        hex if hex.starts_with("0x") => {
            u64::from_str_radix(&hex[2..].replace('_', ""), 16).unwrap()
        }
        name => known.get(name).copied().unwrap_or_else(|| {
            let number = name.replace('_', "");
            number.parse().unwrap_or_else(|_| panic!("{text}"))
        }),
    };
    let term = |term: &str| match term.split_once("<<") {
        Some((value, by)) => one(value) << one(by),
        None => one(term),
    };
    text.split('|').map(term).fold(0, |all, term| all | term)
}

/// Every number of `source` by its path, but for limits and sizes: constants of u8 to u64, and
/// enums whose variants have one.
fn defined(module: &str, source: &str, out: &mut BTreeMap<String, u64>) {
    let mut inside = None;
    let mut known = BTreeMap::new();
    for line in source.lines() {
        if line.starts_with("#[cfg(test)]") {
            break;
        }
        if line == "}" {
            inside = None;
        }
        for start in ["mod ", "enum "] {
            let name = line
                .strip_prefix("pub ")
                .unwrap_or(line)
                .strip_prefix(start);
            inside = name.and_then(|name| name.strip_suffix(" {")).or(inside);
        }
        let line = line.trim();
        let constant = line.strip_prefix("pub ").unwrap_or(line);
        let number = match constant.strip_prefix("const ") {
            Some(constant) => constant.split_once(": ").and_then(|(name, rest)| {
                let (kind, text) = rest.split_once(" = ")?;
                let sized = ["u8", "u16", "u32", "u64"].contains(&kind);
                let limit = name.starts_with("MAX_") || name == "HAPTICS_HOLD_MS";
                (sized && !limit).then(|| (name, text.strip_suffix(';').unwrap()))
            }),
            None => inside
                .and(line.strip_suffix(','))
                .and_then(|line| line.split_once(" = ")),
        };
        let Some((name, text)) = number else {
            continue;
        };
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let number = value(text, &known);
        known.insert(name.into(), number);
        let path = [module].into_iter().chain(inside).chain([name]);
        out.insert(path.collect::<Vec<_>>().join("::"), number);
    }
}

/// `numbers.txt` as path and number, each space's numbers only once.
fn listed(file: &str) -> Result<BTreeMap<String, u64>, String> {
    let mut all = BTreeMap::new();
    let mut given = BTreeSet::new();
    for space in file.split("\n\n") {
        let mut lines = space.lines().filter(|line| !line.starts_with('#'));
        let Some(space) = lines.next().and_then(|head| head.split(' ').next()) else {
            continue;
        };
        let path = space.split_once('/').map_or(space, |(path, _)| path);
        for line in lines {
            let (number, name) = line.split_once(' ').ok_or(line)?;
            let number = value(number, &BTreeMap::new());
            if !given.insert((space, number)) {
                return Err(format!("{space}: {number} twice"));
            }
            let retired = name.starts_with("retired: ");
            if !retired && all.insert(format!("{path}::{name}"), number).is_some() {
                return Err(format!("{path}: {name} twice"));
            }
        }
    }
    Ok(all)
}

#[test]
fn every_number_is_in_the_list_and_given_once() {
    let modules = MODULES[0].1.lines();
    let modules = modules.filter_map(|line| line.strip_prefix("pub mod ")?.strip_suffix(';'));
    assert!(modules.eq(MODULES[1..].iter().map(|(name, _)| *name)));
    let mut all = BTreeMap::new();
    for (module, source) in MODULES {
        defined(module, source, &mut all);
    }
    assert_eq!(listed(include_str!("native/numbers.txt")), Ok(all));
    // The list's own rules.
    assert!(listed("a::b what\n1 ONE\n2 TWO\n3 retired: three\n\na::c\n1 ONE").is_ok());
    assert!(listed("a::b\n1 ONE\n2 TWO\n1 retired: one").is_err());
    assert!(listed("a::b\n1 ONE\n0x1 UNO").is_err());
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
    let mut seen = BTreeSet::new();
    let mut mask = Vec::new();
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
            .find(|key| v.fields.contains_key(key) && head.kind != part_kind::TEST)
            .map(|key| v.hex(key))
            .unwrap_or_default();
        let bytes = body.borrow().clone();
        let from = match head.kind {
            part_kind::MICROPHONE | part_kind::INPUT => Side::Client,
            _ => Side::Host,
        };
        let (read, part) = Part::decode(&v.bytes, from).expect(v.name);
        assert_eq!(read, head, "{}", v.name);
        seen.insert(head.kind);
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
                    captured_us: (head.kind == part_kind::SOUND)
                        .then(|| v.n("captured_us"))
                        .filter(|&t| t != 0),
                    position: v.n("position"),
                    format: v.n("format"),
                    piece: v.n("piece"),
                    pieces: v.n("pieces"),
                    packet: &bytes,
                    copies,
                };
                assert!(sound.encode_into(head.kind, &mut out));
                assert_eq!(sound.encoded_len(head.kind), out.len() - 6);
                assert_eq!(part, Part::Sound(sound), "{}", v.name);
                assert_eq!(out, v.bytes, "{}", v.name);
                return;
            }
            part_kind::INPUT => {
                let number: u32 = v.n("number");
                out.extend_from_slice(&number.to_le_bytes());
                out.extend_from_slice(&bytes);
                let part = InputPart {
                    number,
                    body: &bytes,
                };
                let mut receiver = InputReceiver::default();
                let read = receiver.part(head.epoch, &part, &mut Host::default());
                assert!(matches!(read, Ok(Some(_))), "{}", v.name);
                assert_eq!(receiver.applied(), (head.epoch, number));
                Part::Input(part)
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
                reads_item(v.name, &beside, &mut mask);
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
                match haptics.what {
                    haptic::LEVELS => {
                        let levels = Levels::decode(haptics.bytes).unwrap();
                        assert_eq!(levels.encode(), haptics.bytes);
                    }
                    haptic::REPORT => {
                        let report = SteamHaptic::new(2, haptics.bytes).unwrap();
                        assert_eq!(report.report(), haptics.bytes);
                    }
                    _ => {}
                }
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
    assert!((1..=12).all(|kind| seen.contains(&kind)));
}

/// An item beside a picture, whole or joined from its pieces, decodes in its own module and is the
/// same again. `mask` gathers the pieces of one.
fn reads_item(name: &str, beside: &Beside<'_>, mask: &mut Vec<u8>) {
    let bytes = beside.bytes;
    let again = match beside.item {
        item::CURSOR => CursorState::decode(bytes).unwrap().encode().to_vec(),
        item::WARP_TAGS => Tags::decode(bytes).unwrap().encode().unwrap(),
        item::WARP_META => {
            let meta = FrameWarpV2Meta::decode(bytes).unwrap();
            meta.encode().unwrap().to_vec()
        }
        item::WARP_MASK => {
            if name == "beside-mask-largest-64" {
                // The last piece of the mask before it.
                assert_eq!(mask.len(), MAX_BESIDE);
                assert!(mask.ends_with(bytes));
                assert_eq!(usize::from(beside.pieces) * bytes.len(), MAX_BESIDE);
                return;
            }
            if beside.piece == 0 {
                mask.clear();
            }
            mask.extend_from_slice(bytes);
            if beside.piece + 1 < beside.pieces {
                return;
            }
            let again = Mask::decode(mask).unwrap().encode().unwrap();
            assert_eq!(again, *mask, "{name}");
            return;
        }
        item::MOTION => Moves::decode(bytes).unwrap().encode().unwrap(),
        other => panic!("{other}"),
    };
    assert_eq!(again, bytes, "{name}");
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
                first: row[3] as u8,
                shards: row[4] as u8,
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
        _ if v.name.starts_with("text") => What::Text(words(v.text("text"))),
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
        "resume" => What::Resume(v.n("previous")),
        "reset" => What::Reset,
        "focus" | "focus-without-click" => What::Focus {
            keyboard: v.n("keyboard"),
            button: v.n("button"),
            place: v.place(),
        },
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
        "touchpad" | "touchpad-full" => {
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
        "held-keys" | "held-keys-and-more" => {
            let mut keys = [(0, 0); 16];
            for (key, row) in keys.iter_mut().zip(v.rows("keys")) {
                *key = (row[0] as u8, row[1] as u8);
            }
            What::HeldKeys {
                keys,
                more: v.n::<u8>("more") == 1,
            }
        }
        "pointer" => What::Pointer {
            buttons: v.n("buttons"),
            place: v.place(),
        },
        "move" => What::Move {
            dx: v.n("dx"),
            dy: v.n("dy"),
        },
        "controllers" => What::Controllers(v.n("there")),
        "attributes" => {
            let packet = v.hex("packet");
            let attributes = SteamAttributes::decode(&packet).unwrap();
            assert_eq!(attributes.encode(), packet[..]);
            What::Attributes(packet.leak())
        }
        other => panic!("{other}"),
    }
}

/// Text, or a character and how often it comes.
fn words(text: &'static str) -> &'static str {
    match text.split_once('*') {
        Some((character, count)) => character.repeat(count.parse().unwrap()).leak(),
        None => text,
    }
}

fn focused(surface: u16, button: u8, place: Option<Place>) -> String {
    format!("{surface} has the focus by button {button} at {place:?}")
}

/// Writes down what it is told.
#[derive(Default)]
struct Host(Vec<String>);

impl Pc for Host {
    fn lost(&mut self, _: u16) {}

    fn focus(&mut self, _: u16, surface: u16, button: u8, place: Option<Place>) -> bool {
        self.0.push(focused(surface, button, place));
        true
    }

    fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies) {
        assert_eq!(how, Applies::Whole);
        self.0.push(format!("{device} {:?}", event.what));
    }
}

#[test]
fn input() {
    let mut events = BTreeMap::new();
    each(include_str!("native/input.txt"), |v| {
        match v.name {
            "marker" => {
                assert_eq!(v.bytes, MARKER);
                assert_eq!(Event::decode(&v.bytes), None);
                return;
            }
            "part" => return a_whole_part(&events, &v.bytes),
            "part-full" => return a_full_part(&events, &v.bytes),
            _ => {}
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
        events.insert(v.name, event.what);
    });
}

/// The sender's first part is `expected`, and a receiver takes all of it. What it applied.
fn exchange(sender: &mut InputSender, expected: &[u8]) -> Vec<String> {
    let mut part = Vec::new();
    assert!(sender.write(0, &mut part));
    assert_eq!(part, expected);
    let Some((head, Part::Input(input))) = Part::decode(&part, Side::Client) else {
        panic!("no input");
    };
    let (mut receiver, mut host) = (InputReceiver::default(), Host::default());
    let read = receiver.part(head.epoch, &input, &mut host);
    assert!(matches!(read, Ok(Some(_))));
    assert_eq!(receiver.applied(), (1, 1));
    host.0
}

/// Who is there, the focus, a key, motion 10/-2, a click, a controller, motion 3/0, then the keys
/// and the stick that are held: both ends of the log.
fn a_whole_part(events: &BTreeMap<&str, What<'_>>, expected: &[u8]) {
    let mut sender = InputSender::default();
    assert_eq!(sender.focus(4, 0, None), Taken::Logged);
    assert_eq!(sender.edge(KEYBOARD, 4, events["key"]), Taken::Logged);
    sender.motion(10, -2);
    assert_eq!(sender.edge(MOUSE, 4, events["button"]), Taken::Logged);
    sender.motion(3, 0);
    assert_eq!(sender.edge(CONTROLLER, 0, events["arrival"]), Taken::Logged);
    assert!(sender.state(CONTROLLER, 0, events["pad"], true));
    assert!(sender.state(KEYBOARD, 4, events["held-keys"], true));
    let expected_events = [
        (CONTROLLERS, What::Controllers(0)),
        (KEYBOARD, events["key"]),
        (MOUSE, What::Move { dx: 10, dy: -2 }),
        (MOUSE, events["button"]),
        (CONTROLLER, events["arrival"]),
        (MOUSE, What::Move { dx: 3, dy: 0 }),
        (KEYBOARD, events["held-keys"]),
        (CONTROLLER, events["pad"]),
    ]
    .map(|(device, what)| format!("{device} {what:?}"));
    let mut expected_events = expected_events.to_vec();
    expected_events.insert(1, focused(4, 0, None));
    assert_eq!(exchange(&mut sender, expected), expected_events);
}

/// The log's share of a datagram, full to the last byte.
fn a_full_part(events: &BTreeMap<&str, What<'_>>, expected: &[u8]) {
    let mut sender = InputSender::default();
    assert_eq!(sender.focus(4, 0, None), Taken::Logged);
    for i in 1..=28 {
        let What::Key {
            flags,
            modifiers,
            down,
            ..
        } = events["key"]
        else {
            unreachable!()
        };
        let key = What::Key {
            key: 0x40 + i,
            flags,
            modifiers,
            down,
        };
        assert_eq!(sender.edge(KEYBOARD, 4, key), Taken::Logged);
    }
    let log = rubylight_protocol::input_repeat::LOG_BYTES;
    let room = log - 1 - (expected.len() - 10 - 1);
    assert_eq!(room, 0, "the head and the number are before it");
    let text = "a".repeat(511 - 46 - 28 * 16 - 12);
    assert_eq!(sender.edge(KEYBOARD, 4, What::Text(&text)), Taken::Logged);
    // It has no room any more.
    assert_eq!(sender.edge(KEYBOARD, 4, events["key"]), Taken::Logged);
    assert_eq!(exchange(&mut sender, expected).len(), 2 + 28 + 1);
}

#[test]
fn long_edges_take_their_turn_in_the_log() {
    each(RECORDS, |v| {
        let mut bytes = Vec::new();
        let Any::Long(long) = record(v, &mut bytes) else {
            v.read.borrow_mut().extend(v.fields.keys());
            return;
        };
        let event = Event::decode(long.event).unwrap();
        let mut sender = InputSender::default();
        assert_eq!(sender.focus(event.surface, 0, None), Taken::Logged);
        let arrival = What::Arrival {
            family: 4,
            capabilities: 0,
            buttons: 0,
            vendor: 0,
            product: 0,
        };
        if long.device >= CONTROLLER {
            assert_eq!(sender.edge(long.device, 0, arrival), Taken::Logged);
        }
        let mut stream = Vec::new();
        let taken = sender.long_edge(long.device, event.surface, event.what, &mut stream);
        assert_eq!(taken, Taken::OnStream, "{}", v.name);
        let (mut receiver, mut host) = (InputReceiver::default(), Host::default());
        let sent = Long::decode(next(&stream, MAX_TEXT).unwrap().unwrap().0).unwrap();
        assert_eq!(receiver.long(&sent, &mut host), LongRead::Early);
        let mut part = Vec::new();
        assert!(sender.write(0, &mut part));
        let Some((head, Part::Input(input))) = Part::decode(&part, Side::Client) else {
            panic!("no input");
        };
        receiver.part(head.epoch, &input, &mut host).unwrap();
        assert_eq!(receiver.long(&sent, &mut host), LongRead::Done);
        let expected = format!("{} {:?}", long.device, event.what);
        assert_eq!(host.0.last(), Some(&expected), "{}", v.name);
    });
}

#[test]
fn retired_numbers_stay_retired_across_sections() {
    assert!(
        listed("record::kind existing\n0x8005 retired: old\n\nrecord::kind additions\n0x8005 NEW")
            .is_err()
    );
}

#[test]
fn hub_targets_have_the_https_prefix() {
    for v in vectors(include_str!("native/routes.txt")) {
        if matches!(v.name, "request-create" | "request-unchanged") {
            assert!(v.fields["target"].starts_with("/api/native/v1/hub/"));
        }
    }
}

#[test]
fn ranges_and_saved_clips_are_not_ordinary_routes() {
    for (target, code) in [
        ("/api/native/v1/library", stream::close::RANGE),
        (
            "/api/native/v1/dvr/clips/123/content?download=1",
            stream::close::USE_FILE,
        ),
    ] {
        for name in ["Range", "range", "RANGE"] {
            let json = format!(
                r#"{{"verb":"GET","target":"{target}","bytes":0,"headers":{{"{name}":"bytes=0-99"}}}}"#
            );
            assert_eq!(RouteRequest::decode(json.as_bytes()), Err(code));
            let request = RouteRequest {
                verb: "GET".into(),
                target: target.into(),
                headers: vec![(name, "bytes=0-99".into())],
                ..Default::default()
            };
            assert_eq!(request.encode(), Err(code));
        }
    }
    for (path, file) in [
        ("123/content", true),
        ("123/content?q", true),
        ("123", false),
        ("123/content/more", false),
        ("123/4/content", false),
        ("123?x=/content", false),
    ] {
        let json =
            format!(r#"{{"verb":"GET","target":"/api/native/v1/dvr/clips/{path}","bytes":0}}"#);
        assert_eq!(
            RouteRequest::decode(json.as_bytes()).err(),
            file.then_some(stream::close::USE_FILE)
        );
    }
}

#[test]
fn sound_includes_the_host_clock_and_microphone_does_not() {
    for v in vectors(include_str!("native/datagrams.txt")) {
        match v.name {
            "sound-piece" | "sound-last-piece" => {
                assert_eq!(v.bytes[10..14], 0x12345678u32.to_le_bytes())
            }
            "microphone" => assert_eq!(v.bytes[10..14], [0, 0, 1, 0]),
            _ => {}
        }
    }
}
