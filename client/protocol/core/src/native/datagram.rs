//! Our datagram: a clear header, one sealed part and the cipher's tag.
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u8 | [`MAGIC`] |
//! | 1 | u8 | flags, 0; a reader ignores them |
//! | 2 | 6 bytes | connection id |
//! | 8 | u64 | sequence plus the connection id's offset, wrapping (`native_media` in `rubylight-wire`) |
//! | 16 | | the sealed part |
//! | end − 16 | 16 bytes | tag; the header is the associated data |
//!
//! The sequence counts a direction's datagrams from 0, over all kinds and tracks. Before it ends
//! comes a new connection.
//!
//! The part starts with [`PartHead`]: `kind: u8`, `flags: u8` (the kind's own, unknown bits
//! ignored), `track: u16`, `epoch: u16`. `epoch` is the track's configuration, and for input the
//! round ([`super::input`]). Kinds without a track have 0 in both.
//!
//! After that, by kind, with offsets from the end of [`PartHead`]:
//!
//! **[`kind::PICTURE`], [`kind::PARITY`]**: [`super::picture`]. **[`kind::INPUT`]**:
//! [`super::input`]. **[`kind::FEEDBACK`]**: [`super::feedback`].
//!
//! **[`kind::SOUND`]** (PC): position u32, capture time u32, format u8, piece u8, pieces u8,
//! copies u8. Every piece repeats the first sample's capture time, the low 32 bits of the same
//! monotonic µs as pictures. Zero means unknown. Send a real zero as 1. Compare by wrapping
//! difference against a recent host clock estimate. A device or sample clock change starts a
//! new epoch with a fresh mapping of sample position to host time.
//!
//! **[`kind::MICROPHONE`]** (Nightjar): position u32, format u8, piece u8, pieces u8, copies u8.
//!
//! Both layouts ([`Sound`]) continue with `back: u16`, `bytes: u16` per copy, then the packet
//! or its piece, then copies. Position counts samples from zero in this epoch. A copy starts
//! `back` samples earlier. Derive its time from that position in the same epoch. Never copy
//! across an epoch boundary.
//!
//! **[`kind::CLOCK`]** ([`Clock`]): asked u64, received u64, answered u64, µs of each side's own
//! monotonic clock; the host's is the one of its pictures ([`super::picture`]). The question has 0
//! in the last two and is as long as its answer.
//!
//! **[`kind::BESIDE`]** ([`Beside`]), what goes with a picture: picture u32, revision u16, piece
//! u8, pieces u8, item u8 ([`item`]), reserved u8, then the item or its piece. Each item keeps the
//! layout of its own module.
//!
//! **[`kind::HAPTICS`]** ([`Haptics`]): controller u8, what u8, generation u16, counter u16, then
//! levels, samples or a report.
//!
//! **[`kind::PATH`]** ([`Path`]): step u8, class u8, 16 bytes. All steps have one size.
//!
//! **[`kind::TEST`]** ([`Test`]): test u32, index u32, milliseconds u16, bytes u32, then filler.
//!
//! **[`kind::KEEP_AWAKE`]**: nothing but filler, which is ignored.

use alloc::vec::Vec;

use super::feedback::Feedback;
use super::input::InputPart;
use super::picture::Shard;
use super::{Fields, MAX_CONTROLLERS};

/// First byte of every datagram of ours. No QUIC packet has it ([`super::sort`]).
pub const MAGIC: u8 = 0xA8;
pub const CONNECTION_ID_BYTES: usize = 6;
pub const HEADER_BYTES: usize = 16;
pub const PART_HEAD_BYTES: usize = 6;
pub const TAG_BYTES: usize = 16;
/// The shortest datagram: a part that is its head alone.
pub const MIN_DATAGRAM: usize = HEADER_BYTES + PART_HEAD_BYTES + TAG_BYTES;
/// The largest before QUIC's own size discovery found more.
pub const FIRST_DATAGRAM: usize = 1200;
/// The largest ever: an Ethernet jumbo frame less IPv6 and UDP. Receive buffers have this size.
pub const MAX_DATAGRAM: usize = 8952;

/// The clear header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub connection: [u8; CONNECTION_ID_BYTES],
    /// With the id's offset.
    pub sequence: u64,
}

impl Header {
    #[inline]
    pub fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut out = [0; HEADER_BYTES];
        out[0] = MAGIC;
        out[2..8].copy_from_slice(&self.connection);
        out[8..].copy_from_slice(&self.sequence.to_le_bytes());
        out
    }

    /// The header of a whole datagram; `None` when it isn't ours or is too short or too long.
    #[inline]
    pub fn decode(datagram: &[u8]) -> Option<Self> {
        if !(MIN_DATAGRAM..=MAX_DATAGRAM).contains(&datagram.len()) || datagram[0] != MAGIC {
            return None;
        }
        let mut f = Fields(&datagram[2..]);
        Some(Self {
            connection: f.array()?,
            sequence: f.u64()?,
        })
    }
}

/// What a sealed part is.
pub mod kind {
    pub const PICTURE: u8 = 1;
    pub const PARITY: u8 = 2;
    pub const SOUND: u8 = 3;
    pub const MICROPHONE: u8 = 4;
    pub const INPUT: u8 = 5;
    pub const FEEDBACK: u8 = 6;
    pub const CLOCK: u8 = 7;
    pub const BESIDE: u8 = 8;
    pub const HAPTICS: u8 = 9;
    pub const PATH: u8 = 10;
    pub const TEST: u8 = 11;
    pub const KEEP_AWAKE: u8 = 12;
}

/// Who sent a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Host,
    Client,
}

/// Whether `kind` may come from `side`. An unknown one may come from both.
pub const fn sent_by(side: Side, kind: u8) -> bool {
    match kind {
        kind::PICTURE | kind::PARITY | kind::SOUND | kind::BESIDE | kind::HAPTICS => {
            matches!(side, Side::Host)
        }
        kind::MICROPHONE | kind::INPUT => matches!(side, Side::Client),
        _ => true,
    }
}

/// The first bytes of a sealed part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartHead {
    pub kind: u8,
    pub flags: u8,
    pub track: u16,
    pub epoch: u16,
}

impl PartHead {
    #[inline]
    pub fn encode(&self) -> [u8; PART_HEAD_BYTES] {
        let (track, epoch) = (self.track.to_le_bytes(), self.epoch.to_le_bytes());
        [
            self.kind, self.flags, track[0], track[1], epoch[0], epoch[1],
        ]
    }

    /// The head, and the kind's own bytes.
    #[inline]
    pub fn decode(part: &[u8]) -> Option<(Self, &[u8])> {
        let mut f = Fields(part);
        let head = Self {
            kind: f.u8()?,
            flags: f.u8()?,
            track: f.u16()?,
            epoch: f.u16()?,
        };
        Some((head, f.0))
    }
}

/// An opened part, by its kind.
#[derive(Clone, Debug, PartialEq)]
pub enum Part<'a> {
    /// A picture's data or parity ([`Shard::is_parity`]), and the shard's bytes.
    Shard(Shard, &'a [u8]),
    /// Sound or microphone.
    Sound(Sound<'a>),
    Input(InputPart<'a>),
    Feedback(Feedback),
    Clock(Clock),
    Beside(Beside<'a>),
    Haptics(Haptics<'a>),
    Path(Path),
    Test(Test),
    KeepAwake,
    /// A kind this version doesn't know. It still proves the sender alive.
    Unknown,
}

impl<'a> Part<'a> {
    /// Reads what `from` sent; `None` for a part to drop.
    pub fn decode(part: &'a [u8], from: Side) -> Option<(PartHead, Self)> {
        let (head, body) = PartHead::decode(part)?;
        if !sent_by(from, head.kind) {
            return None;
        }
        let part = match head.kind {
            kind::PICTURE | kind::PARITY => {
                let (shard, bytes) = Shard::decode(head.kind, body)?;
                Self::Shard(shard, bytes)
            }
            kind::SOUND | kind::MICROPHONE => Self::Sound(Sound::decode(head.kind, body)?),
            kind::INPUT => Self::Input(InputPart::decode(body)?),
            kind::FEEDBACK => Self::Feedback(Feedback::decode(body)?),
            kind::CLOCK => Self::Clock(Clock::decode(body)?),
            kind::BESIDE => Self::Beside(Beside::decode(body)?),
            kind::HAPTICS => Self::Haptics(Haptics::decode(body)?),
            kind::PATH => Self::Path(Path::decode(body)?),
            kind::TEST => Self::Test(Test::decode(body)?),
            kind::KEEP_AWAKE => Self::KeepAwake,
            _ => Self::Unknown,
        };
        Some((head, part))
    }
}

/// A packet as its codec made it has at most this many bytes (a Dolby frame).
pub const MAX_SOUND_PACKET: usize = 4096;
/// Pieces a packet takes at [`FIRST_DATAGRAM`].
pub const MAX_SOUND_PIECES: u8 = 4;
/// Copies of earlier packets beside one: only while loss is reported, and only when it all fits.
pub const MAX_SOUND_COPIES: usize = 2;
const MIC_BYTES: usize = 8;
const SOUND_BYTES: usize = MIC_BYTES + 4;
const COPY_BYTES: usize = 4;

/// An earlier sound packet, once more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundCopy<'a> {
    /// Samples from its start to this packet's.
    pub back: u16,
    pub packet: &'a [u8],
}

/// Sound in either direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound<'a> {
    /// The packet's first sample since the epoch began. It wraps, and is compared that way.
    pub position: u32,
    /// Host capture time modulo 2^32 µs. None for unknown time and for microphone packets.
    pub captured_us: Option<u32>,
    /// The format's revision: what [`TrackReady`](super::record::Urgent::TrackReady) or
    /// [`TrackChanged`](super::record::Urgent::TrackChanged) named.
    pub format: u8,
    pub piece: u8,
    pub pieces: u8,
    /// The packet, or its piece number `piece`.
    pub packet: &'a [u8],
    /// Only beside a packet in one piece; filled from the front.
    pub copies: [Option<SoundCopy<'a>>; MAX_SOUND_COPIES],
}

impl<'a> Sound<'a> {
    /// Appends the bytes after the part's head; false, with `out` as it was, past a limit.
    pub fn encode_into(&self, kind: u8, out: &mut Vec<u8>) -> bool {
        if !self.valid()
            || !(kind == kind::SOUND || (kind == kind::MICROPHONE && self.captured_us.is_none()))
        {
            return false;
        }
        let copies = self.copies.iter().flatten();
        out.extend_from_slice(&self.position.to_le_bytes());
        if kind == kind::SOUND {
            let time = self.captured_us.map_or(0, |time| time.max(1));
            out.extend_from_slice(&time.to_le_bytes());
        }
        out.extend_from_slice(&[
            self.format,
            self.piece,
            self.pieces,
            copies.clone().count() as u8,
        ]);
        for copy in copies.clone() {
            out.extend_from_slice(&copy.back.to_le_bytes());
            out.extend_from_slice(&(copy.packet.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(self.packet);
        for copy in copies {
            out.extend_from_slice(copy.packet);
        }
        true
    }

    /// Bytes [`Self::encode_into`] appends.
    pub fn encoded_len(&self, kind: u8) -> usize {
        let copies = self.copies.iter().flatten();
        let copies = copies.map(|copy| COPY_BYTES + copy.packet.len());
        let header = if kind == kind::SOUND {
            SOUND_BYTES
        } else {
            MIC_BYTES
        };
        header + self.packet.len() + copies.sum::<usize>()
    }

    pub fn decode(kind: u8, body: &'a [u8]) -> Option<Self> {
        let mut f = Fields(body);
        let position = f.u32()?;
        let captured_us = match kind {
            kind::SOUND => {
                let stamp = f.u32()?;
                (stamp != 0).then_some(stamp)
            }
            kind::MICROPHONE => None,
            _ => return None,
        };
        let format = f.u8()?;
        let (piece, pieces) = (f.u8()?, f.u8()?);
        let count = usize::from(f.u8()?);
        if count > MAX_SOUND_COPIES {
            return None;
        }
        let mut sizes = [(0, 0); MAX_SOUND_COPIES];
        for size in &mut sizes[..count] {
            *size = (f.u16()?, usize::from(f.u16()?));
        }
        let copied = sizes.iter().map(|(_, len)| len).sum();
        let packet = f.bytes(f.0.len().checked_sub(copied)?)?;
        let mut copies = [None; MAX_SOUND_COPIES];
        for (copy, (back, len)) in copies.iter_mut().zip(&sizes[..count]) {
            *copy = Some(SoundCopy {
                back: *back,
                packet: f.bytes(*len)?,
            });
        }
        let sound = Self {
            position,
            captured_us,
            format,
            piece,
            pieces,
            packet,
            copies,
        };
        sound.valid().then_some(sound)
    }

    fn valid(&self) -> bool {
        let size = |packet: &[u8]| (1..=MAX_SOUND_PACKET).contains(&packet.len());
        // By its own size a piece says how large the whole gets at least.
        let whole = if self.piece < self.pieces.saturating_sub(1) {
            (usize::from(self.pieces) - 1) * self.packet.len() + 1
        } else {
            self.packet.len()
        };
        size(self.packet)
            && whole <= MAX_SOUND_PACKET
            && (1..=MAX_SOUND_PIECES).contains(&self.pieces)
            && self.piece < self.pieces
            && !matches!(self.copies, [None, Some(_)])
            && self
                .copies
                .iter()
                .flatten()
                .all(|copy| self.pieces == 1 && copy.back != 0 && size(copy.packet))
    }
}

/// [`PartHead::flags`] of a clock part: this is the answer.
pub const CLOCK_ANSWER: u8 = 1;
/// Questions a side asks at most.
pub const MAX_CLOCKS_PER_SECOND: u32 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// When the question left, by the asker's monotonic clock.
    pub asked_us: u64,
    /// When it came and when the answer left, by the other side's.
    pub received_us: u64,
    pub answered_us: u64,
}

impl Clock {
    pub fn encode(&self) -> [u8; 24] {
        let mut out = [0; 24];
        out[..8].copy_from_slice(&self.asked_us.to_le_bytes());
        out[8..16].copy_from_slice(&self.received_us.to_le_bytes());
        out[16..].copy_from_slice(&self.answered_us.to_le_bytes());
        out
    }

    pub fn decode(body: &[u8]) -> Option<Self> {
        let mut f = Fields(body);
        Some(Self {
            asked_us: f.u64()?,
            received_us: f.u64()?,
            answered_us: f.u64()?,
        })
    }
}

/// What [`Beside`] carries.
pub mod item {
    /// [`crate::cursor_shape::CursorState`].
    pub const CURSOR: u8 = 1;
    /// [`crate::frame_warp::Tags`].
    pub const WARP_TAGS: u8 = 2;
    /// [`crate::frame_warp_v2::FrameWarpV2Meta`].
    pub const WARP_META: u8 = 3;
    /// [`crate::frame_warp::Mask`].
    pub const WARP_MASK: u8 = 4;
    /// The moves of [`crate::motion_cover`].
    pub const MOTION: u8 = 5;
}

/// The most one item has, in all its pieces.
pub const MAX_BESIDE: usize = 48 << 10;
pub const MAX_BESIDE_PIECES: u8 = 64;
const BESIDE_BYTES: usize = 10;

/// Something that goes with a picture. It is gone with its picture, which never waits for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beside<'a> {
    pub picture: u32,
    /// The Frame Warp model's revision it was made with; 0 where there is none.
    pub revision: u16,
    pub piece: u8,
    pub pieces: u8,
    pub item: u8,
    /// Every piece but the last has the same size.
    pub bytes: &'a [u8],
}

impl<'a> Beside<'a> {
    /// Appends the bytes after the part's head; false, with `out` as it was, past a limit.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        if !self.valid() {
            return false;
        }
        out.reserve(BESIDE_BYTES + self.bytes.len());
        out.extend_from_slice(&self.picture.to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
        out.extend_from_slice(&[self.piece, self.pieces, self.item, 0]);
        out.extend_from_slice(self.bytes);
        true
    }

    pub fn decode(body: &'a [u8]) -> Option<Self> {
        let mut f = Fields(body);
        let (picture, revision) = (f.u32()?, f.u16()?);
        let (piece, pieces) = (f.u8()?, f.u8()?);
        let item = f.u8()?;
        f.u8()?;
        let beside = Self {
            picture,
            revision,
            piece,
            pieces,
            item,
            bytes: f.0,
        };
        beside.valid().then_some(beside)
    }

    fn valid(&self) -> bool {
        // As a piece of sound.
        let whole = if self.piece < self.pieces.saturating_sub(1) {
            (usize::from(self.pieces) - 1) * self.bytes.len() + 1
        } else {
            self.bytes.len()
        };
        (1..=MAX_BESIDE_PIECES).contains(&self.pieces)
            && self.piece < self.pieces
            && !self.bytes.is_empty()
            && whole <= MAX_BESIDE
    }
}

/// What [`Haptics`] carries.
pub mod haptic {
    /// [`super::Levels`].
    pub const LEVELS: u8 = 1;
    /// 48 kHz stereo samples, s16le, of both actuators.
    pub const SAMPLES: u8 = 2;
    /// A Steam Controller's output report, its id first.
    pub const REPORT: u8 = 3;
}

/// An actuator stops by itself this long after the last part for it.
pub const HAPTICS_HOLD_MS: u32 = 250;
/// 5 ms of [`haptic::SAMPLES`].
pub const MAX_HAPTICS: usize = 960;

/// What a controller's motors do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Haptics<'a> {
    pub controller: u8,
    pub what: u8,
    /// The generation its arrival had.
    pub generation: u16,
    /// Advances separately per controller, generation and kind. Only [`haptic::LEVELS`]
    /// shares its counter with [`super::record::Urgent::MotorZero`]. Drop a counter
    /// unless it is [`newer`] than the last of its kind.
    pub counter: u16,
    pub bytes: &'a [u8],
}

impl<'a> Haptics<'a> {
    /// Appends the bytes after the part's head; false, with `out` as it was, past a limit.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        if !self.valid() {
            return false;
        }
        out.extend_from_slice(&[self.controller, self.what]);
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&self.counter.to_le_bytes());
        out.extend_from_slice(self.bytes);
        true
    }

    pub fn decode(body: &'a [u8]) -> Option<Self> {
        let mut f = Fields(body);
        let haptics = Self {
            controller: f.u8()?,
            what: f.u8()?,
            generation: f.u16()?,
            counter: f.u16()?,
            bytes: f.0,
        };
        haptics.valid().then_some(haptics)
    }

    fn valid(&self) -> bool {
        self.controller < MAX_CONTROLLERS
            && self.bytes.len() <= MAX_HAPTICS
            && match self.what {
                haptic::LEVELS => self.bytes.len() == LEVELS_BYTES,
                haptic::SAMPLES => !self.bytes.is_empty() && self.bytes.len().is_multiple_of(4),
                _ => !self.bytes.is_empty(),
            }
    }
}

/// Whether the wrapping counter `a` comes after `b`.
pub const fn newer(a: u16, b: u16) -> bool {
    a != b && a.wrapping_sub(b) < 0x8000
}

pub const LEVELS_BYTES: usize = 8;

/// Motor strengths, 0 to 65535: low, high, left trigger, right trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Levels(pub [u16; 4]);

impl Levels {
    pub fn encode(&self) -> [u8; LEVELS_BYTES] {
        let mut out = [0; LEVELS_BYTES];
        for (out, level) in out.as_chunks_mut::<2>().0.iter_mut().zip(self.0) {
            *out = level.to_le_bytes();
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut f = Fields(bytes);
        Some(Self([f.u16()?, f.u16()?, f.u16()?, f.u16()?]))
    }
}

/// A step of the check of a new address. Media moves there after the third.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Step {
    /// From the new address, with random bytes.
    Probe = 1,
    /// Back to it, with the other side's own random bytes.
    Challenge = 2,
    /// From the new address, with the challenge's bytes.
    Confirm = 3,
    /// Back to it, with the challenge's bytes: media comes there now.
    Moved = 4,
}

/// What a client's socket is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Class {
    /// Everything, or all but pictures when those have a socket of their own.
    Rest = 0,
    Pictures = 1,
}

pub const PATH_BYTES: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Path {
    pub step: Step,
    pub class: Class,
    pub token: [u8; 16],
}

impl Path {
    pub fn encode(&self) -> [u8; PATH_BYTES] {
        let mut out = [0; PATH_BYTES];
        out[0] = self.step as u8;
        out[1] = self.class as u8;
        out[2..].copy_from_slice(&self.token);
        out
    }

    pub fn decode(body: &[u8]) -> Option<Self> {
        let mut f = Fields(body);
        Some(Self {
            step: match f.u8()? {
                1 => Step::Probe,
                2 => Step::Challenge,
                3 => Step::Confirm,
                4 => Step::Moved,
                _ => return None,
            },
            class: match f.u8()? {
                0 => Class::Rest,
                1 => Class::Pictures,
                _ => return None,
            },
            token: f.array()?,
        })
    }
}

/// The longest and the largest speed test.
pub const MAX_TEST_MS: u16 = 3_000;
pub const MAX_TEST_BYTES: u32 = 1 << 30;
pub const TEST_BYTES: usize = 14;
/// A client's keep-awake datagram has this size as a whole; the host's has [`MIN_DATAGRAM`]. Small
/// returns alone let some radios sleep ([`crate::wifi_keepawake`]).
pub const KEEP_AWAKE_RETURN: usize = 96;

/// One packet of a speed test that a request armed, with both limits. It goes to the address the
/// connection has, never to one a peer names, and both ends stop at the limit that comes first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Test {
    pub test: u32,
    /// Counts the test's packets from 0.
    pub index: u32,
    /// What the whole test takes at most.
    pub milliseconds: u16,
    pub bytes: u32,
}

impl Test {
    /// `None` past a limit. Filler follows up to the size under test.
    pub fn encode(&self) -> Option<[u8; TEST_BYTES]> {
        let mut out = [0; TEST_BYTES];
        out[..4].copy_from_slice(&self.test.to_le_bytes());
        out[4..8].copy_from_slice(&self.index.to_le_bytes());
        out[8..10].copy_from_slice(&self.milliseconds.to_le_bytes());
        out[10..].copy_from_slice(&self.bytes.to_le_bytes());
        self.valid().then_some(out)
    }

    pub fn decode(body: &[u8]) -> Option<Self> {
        let mut f = Fields(body);
        let test = Self {
            test: f.u32()?,
            index: f.u32()?,
            milliseconds: f.u16()?,
            bytes: f.u32()?,
        };
        test.valid().then_some(test)
    }

    fn valid(&self) -> bool {
        self.milliseconds <= MAX_TEST_MS && self.bytes <= MAX_TEST_BYTES
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sound(packet: &[u8]) -> Sound<'_> {
        Sound {
            position: 960,
            captured_us: None,
            format: 1,
            piece: 0,
            pieces: 1,
            packet,
            copies: [None; 2],
        }
    }

    #[test]
    fn a_dolby_frame_fits_its_pieces_at_the_first_size() {
        let room = FIRST_DATAGRAM - MIN_DATAGRAM - SOUND_BYTES;
        assert!(MAX_SOUND_PACKET.div_ceil(room) <= usize::from(MAX_SOUND_PIECES));
        // And an item beside a picture its own.
        let room = FIRST_DATAGRAM - MIN_DATAGRAM - BESIDE_BYTES;
        assert!(MAX_BESIDE.div_ceil(room) <= usize::from(MAX_BESIDE_PIECES));
        const { assert!(MAX_HAPTICS + 6 + MIN_DATAGRAM <= FIRST_DATAGRAM) };
    }

    #[test]
    fn sound_distinguishes_wrap_from_unknown_time() {
        for (captured_us, wire) in [(None, 0u32), (Some(0), 1), (Some(u32::MAX), u32::MAX)] {
            let sound = Sound {
                captured_us,
                ..sound(&[1])
            };
            let mut out = Vec::new();
            assert!(sound.encode_into(kind::SOUND, &mut out));
            assert_eq!(out[4..8], wire.to_le_bytes());
            assert_eq!(
                Sound::decode(kind::SOUND, &out).unwrap().captured_us,
                (wire != 0).then_some(wire)
            );
            out.clear();
            assert_eq!(
                sound.encode_into(kind::MICROPHONE, &mut out),
                captured_us.is_none()
            );
        }
    }

    #[test]
    fn sound_past_its_limits_is_refused() {
        let (packet, earlier) = ([7; 40], [6; 30]);
        let copy = Some(SoundCopy {
            back: 240,
            packet: &earlier,
        });
        let good = Sound {
            copies: [copy, None],
            ..sound(&packet)
        };
        let mut out = Vec::new();
        assert!(good.encode_into(kind::SOUND, &mut out));
        assert_eq!(out.len(), good.encoded_len(kind::SOUND));
        for bad in [
            Sound {
                pieces: 0,
                ..sound(&packet)
            },
            Sound {
                pieces: 5,
                ..sound(&packet)
            },
            Sound {
                piece: 1,
                ..sound(&packet)
            },
            Sound { pieces: 2, ..good },
            Sound {
                copies: [None, copy],
                ..good
            },
            sound(&[]),
            sound(&[0; MAX_SOUND_PACKET + 1]),
            // Three more like it, or one byte more, would be too much.
            Sound {
                pieces: 4,
                ..sound(&[0; MAX_SOUND_PACKET])
            },
            Sound {
                pieces: 2,
                ..sound(&[0; MAX_SOUND_PACKET])
            },
        ] {
            assert!(!bad.encode_into(kind::SOUND, &mut Vec::new()), "{bad:?}");
        }
        // The copy's size past the datagram's end, and a third copy.
        out[14..16].copy_from_slice(&71u16.to_le_bytes());
        assert_eq!(Sound::decode(kind::SOUND, &out), None);
        out[11] = 3;
        assert_eq!(Sound::decode(kind::SOUND, &out), None);
    }

    #[test]
    fn a_piece_says_how_large_the_whole_may_get() {
        let bytes = vec![0; 1000];
        let beside = |piece, pieces| Beside {
            picture: 1,
            revision: 2,
            piece,
            pieces,
            item: item::WARP_MASK,
            bytes: &bytes,
        };
        assert!(beside(0, 50).encode_into(&mut Vec::new()));
        assert!(
            !beside(0, 51).encode_into(&mut Vec::new()),
            "50 whole ones before the last"
        );
        let last = vec![0; 1024];
        let last = Beside {
            bytes: &last,
            ..beside(0, 49)
        };
        assert!(
            !last.encode_into(&mut Vec::new()),
            "no room for the last one"
        );
        assert!(!beside(3, 3).encode_into(&mut Vec::new()));
        assert!(!beside(0, 65).encode_into(&mut Vec::new()));
        assert!(!beside(255, 2).encode_into(&mut Vec::new()));
        assert!(!beside(0, 0).encode_into(&mut Vec::new()));
    }

    #[test]
    fn counters_wrap() {
        assert!(newer(1, 0) && newer(0, 0xFFFF) && newer(0x7FFF, 0));
        assert!(!newer(0, 0) && !newer(0xFFFF, 0) && !newer(0x8000, 0));
    }

    #[test]
    fn each_side_sends_its_own_kinds() {
        let part = |kind| {
            PartHead {
                kind,
                ..Default::default()
            }
            .encode()
        };
        for (kind, host, client) in [
            (kind::KEEP_AWAKE, true, true),
            (200, true, true),
            (kind::INPUT, false, true),
            (kind::HAPTICS, true, false),
        ] {
            assert_eq!(sent_by(Side::Host, kind), host);
            assert_eq!(sent_by(Side::Client, kind), client);
        }
        let unknown = PartHead {
            kind: 200,
            ..Default::default()
        };
        assert_eq!(
            Part::decode(&part(200), Side::Host),
            Some((unknown, Part::Unknown))
        );
        assert_eq!(Part::decode(&part(200)[..5], Side::Host), None);
    }
}
