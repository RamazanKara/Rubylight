//! The start of every QUIC stream, and the heads of requests, answers and files.
//!
//! A stream starts with `type: u16`, `version: u16`. A reader closes one of a type or version it
//! doesn't know with [`close::UNKNOWN_STREAM`]; the connection stays. Then, for version 1:
//!
//! - [`URGENT`], [`TEXT`], [`STATE`], [`USB`]: records ([`super::record`]).
//! - [`REQUEST`], from the side that asks: [`RequestHead`], the JSON, raw bytes to the end of the
//!   stream. Their number is a u64 in the JSON. The answer on the same stream: [`AnswerHead`], the
//!   JSON, raw bytes. Exactly one answer or a close.
//! - [`FILE`]: one [`method::ROUTE`] request and answer, with streaming bodies. The
//!   request declares the upload length, the final answer may omit its length. Both
//!   require FIN. An interim 100 with zero JSON bytes is followed by [`FileHead`]
//!   granting upload credit at that offset on this stream (transfer zero).
//!
//! | Request | Type | Field |
//! |---|---|---|
//! | 0 | u16 | method ([`method`]) |
//! | 2 | u16 | flags, 0; other values are refused |
//! | 4 | u32 | JSON bytes |
//! | 8 | u64 | operation ([`operation`]), 0 for a request that may simply be repeated |
//!
//! | Answer | Type | Field |
//! |---|---|---|
//! | 0 | u16 | status, the number the same route answers over HTTPS |
//! | 2 | u16 | flags, 0; other values are refused |
//! | 4 | u32 | JSON bytes |
//!
//! | File | Type | Field |
//! |---|---|---|
//! | 0 | u64 | transfer, as the request that arranged it named it |
//! | 8 | u64 | offset of the first byte |
//! | 16 | u64 | bytes that follow |

use super::Fields;

/// Bytes of a stream's type and version.
pub const HEAD_BYTES: usize = 4;
/// The version of every stream type here.
pub const VERSION: u16 = 1;

/// Hello, then short records that wait for nobody. One, both ways.
pub const URGENT: u16 = 1;
/// Text too long for the input log. One, to the PC.
pub const TEXT: u16 = 2;
/// Small descriptors with a revision. One, both ways.
pub const STATE: u16 = 3;
/// One per request. Either side opens it.
pub const REQUEST: u16 = 4;
/// One per device, on the bulk connection.
pub const USB: u16 = 5;
/// One per transfer, on the bulk connection.
pub const FILE: u16 = 6;

/// Application error codes a stream is reset or a connection closed with.
pub mod close {
    /// Nothing went wrong.
    pub const DONE: u32 = 0;
    /// Bytes that break the format.
    pub const FORMAT: u32 = 1;
    /// Longer than its limit, or more of them than allowed at once.
    pub const LIMIT: u32 = 2;
    /// A stream type or version this side doesn't know.
    pub const UNKNOWN_STREAM: u32 = 3;
    /// This device may not do that, here or now.
    pub const NOT_ALLOWED: u32 = 4;
    /// The side that asked doesn't want it any more.
    pub const CANCELLED: u32 = 5;
    /// The device was switched off, unpaired or lost the right in the middle.
    pub const REVOKED: u32 = 6;
    /// Another attachment took its place.
    pub const MOVED: u32 = 7;
    /// Took too long.
    pub const TIME: u32 = 8;
    /// A connection id is taken already; connect again.
    pub const AGAIN: u32 = 9;
    /// Two successive input rounds failed to make progress for a second each.
    pub const INPUT_STALLED: u32 = 10;
    /// Arrange a file transfer on the bulk connection for this target.
    pub const USE_FILE: u32 = 11;
    /// ROUTE cannot carry a Range condition.
    pub const RANGE: u32 = 12;
}

/// A stream's first bytes.
pub const fn head(kind: u16) -> [u8; HEAD_BYTES] {
    let (kind, version) = (kind.to_le_bytes(), VERSION.to_le_bytes());
    [kind[0], kind[1], version[0], version[1]]
}

/// The type a stream's first bytes name, or the code to close it with.
pub const fn open(head: [u8; HEAD_BYTES]) -> Result<u16, u32> {
    let kind = u16::from_le_bytes([head[0], head[1]]);
    let version = u16::from_le_bytes([head[2], head[3]]);
    match kind {
        URGENT..=FILE if version == VERSION => Ok(kind),
        _ => Err(close::UNKNOWN_STREAM),
    }
}

/// What a request asks for.
pub mod method {
    /// Who the PC is and whether it knows this device; with pairing all an unknown one may ask.
    pub const IDENTIFY: u16 = 1;
    pub const PAIR_START: u16 = 2;
    pub const PAIR_FINISH: u16 = 3;
    pub const PAIR_APPROVAL: u16 = 4;
    pub const LAUNCH: u16 = 16;
    /// A return to a session after the connection was lost.
    pub const RESUME: u16 = 17;
    pub const PLAN: u16 = 18;
    pub const END: u16 = 19;
    /// What became of an operation. Never runs anything.
    pub const OPERATION: u16 = 20;
    pub const SUBSCRIBE: u16 = 21;
    pub const UNSUBSCRIBE: u16 = 22;
    /// Arms a speed test or keep-awake.
    pub const TEST: u16 = 23;
    /// A cursor image or small clipboard item, on its own Play attachment.
    pub const FETCH: u16 = 24;
    /// Any route of the HTTPS API ([`route`](super::super::route)).
    pub const ROUTE: u16 = 256;
}

/// Closed list of FETCH kinds. Limits include the existing control payload header.
pub mod fetch {
    pub const CURSOR: u16 = 1;
    pub const TEXT: u16 = 2;
    pub const IMAGE: u16 = 3;
    pub const fn limit(kind: u16) -> Option<usize> {
        match kind {
            CURSOR => Some(crate::cursor_shape::MAX_PAYLOAD),
            TEXT | IMAGE => Some(crate::clipboard_sync::MAX_FRAME_BYTES),
            _ => None,
        }
    }
}

pub const REQUEST_HEAD_BYTES: usize = 16;
pub const ANSWER_HEAD_BYTES: usize = 8;
pub const FILE_HEAD_BYTES: usize = 24;

/// JSON of a request or answer whose method names no other limit.
pub const MAX_JSON: u32 = 256 << 10;

/// The most JSON a request of `method` and its answer have.
pub const fn json_limit(method: u16) -> u32 {
    match method {
        method::ROUTE => super::route::MAX_JSON,
        method::FETCH => 128,
        method::LAUNCH | method::RESUME | method::PLAN | method::END => 16 << 10,
        _ => MAX_JSON,
    }
}

/// An operation's id: a random number for this start of Nightjar and a counter from 1.
pub const fn operation(start: u32, count: u32) -> u64 {
    ((start as u64) << 32) | count as u64
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestHead {
    pub method: u16,
    pub flags: u16,
    pub json: u32,
    pub operation: u64,
}

impl RequestHead {
    pub fn encode(&self) -> [u8; REQUEST_HEAD_BYTES] {
        let mut out = [0; REQUEST_HEAD_BYTES];
        out[..2].copy_from_slice(&self.method.to_le_bytes());
        out[2..4].copy_from_slice(&self.flags.to_le_bytes());
        out[4..8].copy_from_slice(&self.json.to_le_bytes());
        out[8..].copy_from_slice(&self.operation.to_le_bytes());
        out
    }

    /// `None` for JSON past the method's [`json_limit`].
    pub fn decode(bytes: &[u8; REQUEST_HEAD_BYTES]) -> Option<Self> {
        let head = Self::read(bytes)?;
        (head.json <= json_limit(head.method)).then_some(head)
    }
    pub fn decode_file(bytes: &[u8; REQUEST_HEAD_BYTES]) -> Option<Self> {
        let head = Self::read(bytes)?;
        (head.method == method::ROUTE && head.json <= super::route::MAX_FILE_JSON).then_some(head)
    }
    fn read(bytes: &[u8; REQUEST_HEAD_BYTES]) -> Option<Self> {
        let mut f = Fields(bytes);
        let head = Self {
            method: f.u16()?,
            flags: f.u16()?,
            json: f.u32()?,
            operation: f.u64()?,
        };
        Some(head)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnswerHead {
    pub status: u16,
    pub flags: u16,
    pub json: u32,
}

impl AnswerHead {
    pub fn encode(&self) -> [u8; ANSWER_HEAD_BYTES] {
        let mut out = [0; ANSWER_HEAD_BYTES];
        out[..2].copy_from_slice(&self.status.to_le_bytes());
        out[2..4].copy_from_slice(&self.flags.to_le_bytes());
        out[4..].copy_from_slice(&self.json.to_le_bytes());
        out
    }

    /// The answer to a request of `method`; `None` for JSON past its [`json_limit`] or a status
    /// outside 100 to 599.
    pub fn decode(bytes: &[u8; ANSWER_HEAD_BYTES], method: u16) -> Option<Self> {
        let mut f = Fields(bytes);
        let head = Self {
            status: f.u16()?,
            flags: f.u16()?,
            json: f.u32()?,
        };
        (head.json <= json_limit(method) && matches!(head.status, 100..=599)).then_some(head)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileHead {
    pub transfer: u64,
    pub offset: u64,
    pub bytes: u64,
}

impl FileHead {
    pub fn encode(&self) -> [u8; FILE_HEAD_BYTES] {
        let mut out = [0; FILE_HEAD_BYTES];
        out[..8].copy_from_slice(&self.transfer.to_le_bytes());
        out[8..16].copy_from_slice(&self.offset.to_le_bytes());
        out[16..].copy_from_slice(&self.bytes.to_le_bytes());
        out
    }

    /// `None` when the end lies past what a u64 counts.
    pub fn decode(bytes: &[u8; FILE_HEAD_BYTES]) -> Option<Self> {
        let mut f = Fields(bytes);
        let head = Self {
            transfer: f.u64()?,
            offset: f.u64()?,
            bytes: f.u64()?,
        };
        head.offset.checked_add(head.bytes).map(|_| head)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_stream_is_refused_with_its_code() {
        for kind in URGENT..=FILE {
            assert_eq!(open(head(kind)), Ok(kind));
        }
        for bad in [
            [0, 0, 1, 0],
            [7, 0, 1, 0],
            [1, 1, 1, 0],
            [1, 0, 2, 0],
            [1, 0, 0, 0],
        ] {
            assert_eq!(open(bad), Err(close::UNKNOWN_STREAM), "{bad:?}");
        }
    }

    #[test]
    fn a_file_ends_where_a_number_does() {
        for (offset, bytes, good) in [
            (u64::MAX, 0, true),
            (0, u64::MAX, true),
            (u64::MAX, 1, false),
            (1, u64::MAX, false),
        ] {
            let head = FileHead {
                transfer: 1,
                offset,
                bytes,
            };
            let read = FileHead::decode(&head.encode());
            assert_eq!(read, good.then_some(head), "{offset} {bytes}");
        }
    }

    #[test]
    fn json_is_bounded_by_method() {
        for (method, limit) in [
            (method::LAUNCH, 16 << 10),
            (method::RESUME, 16 << 10),
            (method::PLAN, 16 << 10),
            (method::END, 16 << 10),
            (method::ROUTE, 8 << 10),
            (u16::MAX, 256 << 10),
        ] {
            let head = |json| RequestHead {
                method,
                json,
                ..Default::default()
            };
            assert!(RequestHead::decode(&head(limit).encode()).is_some());
            assert!(RequestHead::decode(&head(limit + 1).encode()).is_none());
            let head = |json| AnswerHead {
                status: 200,
                flags: 0,
                json,
            };
            assert!(AnswerHead::decode(&head(limit).encode(), method).is_some());
            assert!(AnswerHead::decode(&head(limit + 1).encode(), method).is_none());
        }
        for status in [0, 99, 600] {
            let head = AnswerHead {
                status,
                flags: 0,
                json: 0,
            };
            assert!(AnswerHead::decode(&head.encode(), method::LAUNCH).is_none());
        }
        assert_eq!(operation(0xAABB_CCDD, 7), 0xAABB_CCDD_0000_0007);
    }
}
