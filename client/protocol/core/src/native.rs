//! Rubylight's native protocol, version 1: every byte of it, once for the host and Nightjar.
//!
//! One QUIC connection carries control and requests, a second carries files. Picture, sound, input
//! and all that is worthless when late travel as datagrams of our own on the same socket, sealed
//! with keys from that connection (`native_media` in `rubylight-wire`).
//!
//! | Module | What |
//! |---|---|
//! | [`sort`] | What a packet on a shared socket is, by its first bytes |
//! | [`stream`] | The head of every QUIC stream, of a request, its answer and a file; close codes |
//! | [`route`] | A route of the HTTPS API as a request: the JSON of both heads |
//! | [`hello`] | The first record each way |
//! | [`record`] | The records after it: urgent, text, state, USB |
//! | [`datagram`] | Our datagram: header, the sealed part's head and its kinds |
//! | [`picture`] | Shards of pictures, and the head of a picture |
//! | [`input`] | Input events and both ends of the log that repeats them |
//! | [`feedback`] | What arrived, what is missing, which input was applied |
//!
//! No sockets, threads, clocks or ciphers here. Rules for all of it:
//!
//! - Integers are little-endian and lie where the tables say, without alignment.
//! - **Records** grow at the end only. A reader takes the fields it knows and ignores what
//!   follows, and a record shorter than its version-1 fields is an error. Text, JSON and lists
//!   inside a record carry their own length, so that fields can follow them. An unknown record is
//!   skipped, unless [`record::ACTION`] is set: then it is refused and has no effect.
//! - The two hellos grow by tagged fields instead ([`hello`]).
//! - **Datagram kinds** and the heads in [`stream`] never change. Another layout gets another kind
//!   or stream version, which is used only when the other side's hello lists it.
//! - Limits stand next to what they limit, and are checked before a number from the wire is used
//!   for memory. Decoders return `None` for bytes to drop.
//! - What a field's value means and this version doesn't know (a reason, a feature) is passed on as
//!   it is.
//! - A number, once given, keeps its meaning and is never given again. All of them are in
//!   `tests/native/numbers.txt`, the retired ones too.
//! - Times are µs of their sender's monotonic clock. Nobody reads one as a time of day.
//! - No counter begins again under the same keys and the same name. Pictures count on when their
//!   track's epoch changes ([`picture`]), input begins a new round before one of its counters ends
//!   ([`input`]), and a new connection comes before the sequence of [`datagram`] ends.
//!
//! The byte vectors in `tests/native/` are this format's second definition: an accidental change
//! of a byte fails there.

pub mod datagram;
pub mod feedback;
pub mod hello;
pub mod input;
pub mod picture;
pub mod record;
pub mod route;
pub mod sort;
pub mod stream;

/// The protocol's name in the TLS handshake.
pub const ALPN: &[u8] = b"rubylight/1";
/// Version in both hellos. A host refuses another one.
pub const VERSION: u16 = 1;
/// Controllers one connection has.
pub const MAX_CONTROLLERS: u8 = 16;

/// Takes fields off the front of a slice.
pub(crate) struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    pub fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(bytes)
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (bytes, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*bytes)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_le_bytes)
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn i16(&mut self) -> Option<i16> {
        self.array().map(i16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
}
