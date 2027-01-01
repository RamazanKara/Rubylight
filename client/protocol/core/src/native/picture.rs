//! Shards of pictures, and the head every picture starts with.
//!
//! A picture is cut into blocks and a block into shards of one size: data first, then parity
//! ([below](#parity)). Each shard is one datagram ([`super::datagram::kind`]) with, after the part's
//! head:
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u32 | picture, counted per track from 1, on through every epoch |
//! | 4 | u32 | where the block starts in the picture |
//! | 8 | u16 | padding: bytes at the block's end that aren't the picture's |
//! | 10 | u8 | data shards of the block |
//! | 11 | u8 | parity shards of the block, with the data at most [`MAX_SHARDS`] |
//! | 12 | u8 | index in the block, data first |
//! | 13 | u8 | block |
//! | 14 | u8 | blocks of the picture, known before the first leaves |
//! | 15 | | the shard |
//!
//! A track's numbers never begin again, so what names a picture ([`super::feedback::Missing`]) needs
//! no epoch.
//!
//! Every shard of a block says the same but for its index, so any of them places the block. A
//! receiver fixes the block count per (track, epoch, picture), and each block's offset, shard
//! size, data and parity counts and padding on first receipt. Reject contradictory shards before
//! declaring completion. Unpadded blocks must cover the picture from byte zero without gaps or
//! overlaps. The receiver decides how long to keep an incomplete picture.
//!
//! # Order
//!
//! [`SendOrder`] is the sender's rule:
//!
//! - Every data shard of a picture, of all its blocks, leaves before the first parity shard. So
//!   parity holds up no data.
//! - Blocks take turns, a shard each, so that a burst of loss costs each of them little. PyroWave's
//!   coarse blocks go first, among themselves in turns.
//! - Only blocks that are ready take turns. A slice that is encoded leaves at once and alone when no
//!   other is; the parity waits for the last slice.
//! - A block's own shards leave in the order of their index.
//!
//! So who has the last parity shard of a block and still fewer shards of it than it has data knows
//! that the picture can't be repaired, but for what the line put out of order. Without parity, or
//! when that shard is lost, the next picture's first one says so.
//!
//! # Parity
//!
//! GF(2^8) over the whole shard, each byte a symbol, polynomial 0x11D. With `n` data shards and `m`
//! parity shards, parity `j` is the sum over `i` of data `i` times `1 / ((m + i) ^ j)`. That is
//! Moonlight's video code with its limit of 255; only what it covers differs. Another code would be
//! another kind of datagram.
//!
//! [`MAX_BLOCKS`] blocks hold [`MAX_PICTURE`] in datagrams of 1,200 bytes with up to 120 % parity,
//! and less with more. No part of a picture that doesn't fit is sent.
//!
//! # Head of a picture
//!
//! The picture's own first bytes, so parity covers them. The codec's bytes follow.
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u8 | length of this head in units of 4 bytes |
//! | 1 | u8 | version, 1 |
//! | 2 | u8 | [`PictureKind`] |
//! | 3 | u8 | flags: bit 0 ([`HEAD_DESCRIBED`]): a [`Description`] follows |
//! | 4 | u64 | when it was captured, µs of the host's monotonic clock, the one it answers [`super::datagram::Clock`] with; 0 when it doesn't know |
//! | 12 | u32 | the newest picture this one needs; 0 for none |
//! | 16 | u32 | the earlier picture the next field is about; 0 for none |
//! | 20 | u32 | how long that one took to encode, µs |
//! | 24 | 48 bytes | [`Description`], with the flag |
//!
//! Later versions add fields at the end, after the description where there is one. A reader takes
//! what it knows and skips to the length. Every keyframe has the description, so that it can be
//! decoded before `track changed` arrives:
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u8 | codec ([`codec`]) |
//! | 1 | u8 | bits per sample, 8 or 10 |
//! | 2 | u8 | chroma ([`chroma`]) |
//! | 3 | u8 | flags: bit 0 ([`FULL_RANGE`]), bit 1 ([`HDR_VALUES`]): the last field counts |
//! | 4 | 3 × u8 | primaries, transfer and matrix, by ITU-T H.273 |
//! | 7 | u8 | HDR format, one bit of [`crate::hdr`]; 0 for SDR |
//! | 8 | 2 × u16 | width, height |
//! | 12 | u32 | rate in 1/1000 Hz |
//! | 16 | u32 | the codec's setup: PyroWave's bitstream id, 0 where its own bytes say all |
//! | 20 | 13 × u16 | HDR10 static values: red, green, blue and white x and y in 1/50000, most nits, least in 1/10000 nits, brightest sample, brightest average, most nits over the whole picture |
//! | 46 | u16 | reserved, 0 |

use alloc::collections::VecDeque;

use super::Fields;
use super::datagram::kind;

/// A picture's bytes, its head included.
pub const MAX_PICTURE: usize = 32 << 20;
/// Data and parity of one block together.
pub const MAX_SHARDS: u8 = 255;
pub const MAX_BLOCKS: u8 = 255;
/// Bytes of [`Shard`] before the shard itself.
pub const SHARD_BYTES: usize = 15;

/// Part flag: a PyroWave record starts at this shard's first byte.
pub const RECORD_START: u8 = 1 << 0;
/// Part flag: PyroWave's coarse part, which alone makes a picture.
pub const COARSE: u8 = 1 << 1;
/// Part flag: the picture is a keyframe.
pub const KEYFRAME: u8 = 1 << 2;

/// Where a shard belongs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shard {
    pub picture: u32,
    pub offset: u32,
    pub padding: u16,
    pub data: u8,
    pub parity: u8,
    pub index: u8,
    pub block: u8,
    pub blocks: u8,
}

impl Shard {
    #[inline]
    pub fn encode(&self) -> [u8; SHARD_BYTES] {
        let mut out = [0; SHARD_BYTES];
        out[..4].copy_from_slice(&self.picture.to_le_bytes());
        out[4..8].copy_from_slice(&self.offset.to_le_bytes());
        out[8..10].copy_from_slice(&self.padding.to_le_bytes());
        out[10..].copy_from_slice(&[self.data, self.parity, self.index, self.block, self.blocks]);
        out
    }

    /// The shard in a part of `part_kind`, and its bytes; `None` past a limit.
    #[inline]
    pub fn decode(part_kind: u8, body: &[u8]) -> Option<(Self, &[u8])> {
        let mut f = Fields(body);
        let shard = Self {
            picture: f.u32()?,
            offset: f.u32()?,
            padding: f.u16()?,
            data: f.u8()?,
            parity: f.u8()?,
            index: f.u8()?,
            block: f.u8()?,
            blocks: f.u8()?,
        };
        (shard.is_parity() == (part_kind == kind::PARITY) && shard.fits(f.0.len()))
            .then_some((shard, f.0))
    }

    #[inline]
    pub fn is_parity(&self) -> bool {
        self.index >= self.data
    }

    /// The part's kind.
    #[inline]
    pub fn kind(&self) -> u8 {
        if self.is_parity() {
            kind::PARITY
        } else {
            kind::PICTURE
        }
    }

    /// Whether the block keeps every limit with shards of `bytes`.
    #[inline]
    pub fn fits(&self, bytes: usize) -> bool {
        let block = u64::from(self.data) * bytes as u64;
        bytes != 0
            && self.data != 0
            // Together at most MAX_SHARDS: what a u8 holds.
            && self.data.checked_add(self.parity).is_some_and(|all| self.index < all)
            && self.block < self.blocks
            && u64::from(self.padding) < block
            && u64::from(self.offset) + block - u64::from(self.padding) <= MAX_PICTURE as u64
    }
}

/// A block whose shards are leaving.
#[derive(Clone, Copy)]
struct Turn {
    block: u8,
    data: u8,
    all: u8,
    next: u8,
}

/// The order in which a picture's shards leave ([above](self#order)).
#[derive(Default)]
pub struct SendOrder {
    /// Blocks that aren't ready yet.
    waiting: u8,
    coarse: VecDeque<Turn>,
    rest: VecDeque<Turn>,
    parity: VecDeque<Turn>,
}

impl SendOrder {
    /// Begins a picture of `blocks`. What is left of the last one is forgotten.
    pub fn start(&mut self, blocks: u8) {
        self.waiting = blocks;
        for turns in [&mut self.coarse, &mut self.rest, &mut self.parity] {
            turns.clear();
        }
    }

    /// The block is encoded and cut; `coarse` when its shards have [`COARSE`].
    pub fn ready(&mut self, block: u8, data: u8, parity: u8, coarse: bool) {
        self.waiting = self.waiting.saturating_sub(1);
        let turn = Turn {
            block,
            data,
            all: data.saturating_add(parity),
            next: 0,
        };
        let turns = if coarse {
            &mut self.coarse
        } else {
            &mut self.rest
        };
        turns.push_back(turn);
    }

    /// Block and index of the next shard; `None` while none is ready, and at the end.
    pub fn next_shard(&mut self) -> Option<(u8, u8)> {
        let data = [&mut self.coarse, &mut self.rest];
        let turns = match data.into_iter().find(|turns| !turns.is_empty()) {
            Some(data) => data,
            None if self.waiting == 0 => &mut self.parity,
            None => return None,
        };
        let mut turn = turns.pop_front()?;
        let index = turn.next;
        turn.next += 1;
        if turn.next < turn.all {
            let turns = if turn.next == turn.data {
                &mut self.parity
            } else {
                turns
            };
            turns.push_back(turn);
        }
        Some((turn.block, index))
    }
}

/// What a picture needs to be decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PictureKind {
    /// Pictures before it.
    #[default]
    Follows = 0,
    /// Nothing; an epoch starts with one.
    Keyframe = 1,
    /// Only pictures the client said it has, after a loss.
    Recovery = 2,
}

pub mod codec {
    pub const H264: u8 = 1;
    pub const HEVC: u8 = 2;
    pub const AV1: u8 = 3;
    pub const PYROWAVE: u8 = 4;
}

pub mod chroma {
    pub const YUV420: u8 = 1;
    pub const YUV444: u8 = 2;
    /// 4:4:4 in a 4:2:0 picture ([`crate::packed444`]).
    pub const PACKED444: u8 = 3;
}

/// [`Description::flags`]: samples use the full range.
pub const FULL_RANGE: u8 = 1 << 0;
/// [`Description::flags`]: [`Description::hdr_values`] count.
pub const HDR_VALUES: u8 = 1 << 1;

const DESCRIPTION_BYTES: usize = 48;

/// All a decoder and a screen need to know about an epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Description {
    pub codec: u8,
    pub bits: u8,
    pub chroma: u8,
    pub flags: u8,
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
    pub hdr: u8,
    pub width: u16,
    pub height: u16,
    pub rate_millihz: u32,
    pub setup: u32,
    pub hdr_values: [u16; 13],
}

impl Description {
    fn encode(&self, out: &mut [u8]) {
        out[..8].copy_from_slice(&[
            self.codec,
            self.bits,
            self.chroma,
            self.flags,
            self.primaries,
            self.transfer,
            self.matrix,
            self.hdr,
        ]);
        out[8..10].copy_from_slice(&self.width.to_le_bytes());
        out[10..12].copy_from_slice(&self.height.to_le_bytes());
        out[12..16].copy_from_slice(&self.rate_millihz.to_le_bytes());
        out[16..20].copy_from_slice(&self.setup.to_le_bytes());
        for (out, value) in out[20..46]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(self.hdr_values)
        {
            *out = value.to_le_bytes();
        }
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut f = Fields(bytes);
        let mut description = Self {
            codec: f.u8()?,
            bits: f.u8()?,
            chroma: f.u8()?,
            flags: f.u8()?,
            primaries: f.u8()?,
            transfer: f.u8()?,
            matrix: f.u8()?,
            hdr: f.u8()?,
            width: f.u16()?,
            height: f.u16()?,
            rate_millihz: f.u32()?,
            setup: f.u32()?,
            hdr_values: [0; 13],
        };
        for value in &mut description.hdr_values {
            *value = f.u16()?;
        }
        f.u16()?;
        (description.width != 0 && description.height != 0).then_some(description)
    }
}

const HEAD_VERSION: u8 = 1;
/// Flag of a picture's head: a [`Description`] follows.
pub const HEAD_DESCRIBED: u8 = 1 << 0;
const HEAD_BYTES: usize = 24;
/// The longest head this version writes.
pub const MAX_HEAD: usize = HEAD_BYTES + DESCRIPTION_BYTES;

/// The head of a picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PictureHead {
    pub kind: PictureKind,
    pub captured_us: u64,
    pub reference: u32,
    pub timed_picture: u32,
    pub encode_us: u32,
    /// Always there on a keyframe.
    pub description: Option<Description>,
}

impl PictureHead {
    /// The head's bytes: that many from the front of the array. `None` for a keyframe without
    /// its description or a description without a size.
    pub fn encode(&self) -> Option<([u8; MAX_HEAD], usize)> {
        if !self.valid() {
            return None;
        }
        let mut out = [0; MAX_HEAD];
        let len = match &self.description {
            Some(description) => {
                out[3] = HEAD_DESCRIBED;
                description.encode(&mut out[HEAD_BYTES..]);
                MAX_HEAD
            }
            None => HEAD_BYTES,
        };
        out[0] = (len / 4) as u8;
        out[1] = HEAD_VERSION;
        out[2] = self.kind as u8;
        out[4..12].copy_from_slice(&self.captured_us.to_le_bytes());
        out[12..16].copy_from_slice(&self.reference.to_le_bytes());
        out[16..20].copy_from_slice(&self.timed_picture.to_le_bytes());
        out[20..24].copy_from_slice(&self.encode_us.to_le_bytes());
        Some((out, len))
    }

    /// The head at the front of a picture, and where the codec's bytes start.
    pub fn decode(picture: &[u8]) -> Option<(Self, usize)> {
        let len = usize::from(*picture.first()?) * 4;
        let mut f = Fields(picture.get(1..len)?);
        if f.u8()? < HEAD_VERSION {
            return None;
        }
        let kind = match f.u8()? {
            0 => PictureKind::Follows,
            1 => PictureKind::Keyframe,
            2 => PictureKind::Recovery,
            _ => return None,
        };
        let described = f.u8()? & HEAD_DESCRIBED != 0;
        let head = Self {
            kind,
            captured_us: f.u64()?,
            reference: f.u32()?,
            timed_picture: f.u32()?,
            encode_us: f.u32()?,
            description: if described {
                Some(Description::decode(f.bytes(DESCRIPTION_BYTES)?)?)
            } else {
                None
            },
        };
        head.valid().then_some((head, len))
    }

    fn valid(&self) -> bool {
        match &self.description {
            Some(description) => description.width != 0 && description.height != 0,
            None => self.kind != PictureKind::Keyframe,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::datagram::{HEADER_BYTES, PART_HEAD_BYTES, TAG_BYTES};
    use super::*;
    use alloc::vec::Vec;

    fn shard() -> Shard {
        Shard {
            picture: 9,
            offset: 1000,
            padding: 2,
            data: 20,
            parity: 4,
            index: 3,
            block: 1,
            blocks: 2,
        }
    }

    #[test]
    fn a_picture_datagram_costs_53_bytes() {
        assert_eq!(HEADER_BYTES + PART_HEAD_BYTES + SHARD_BYTES + TAG_BYTES, 53);
    }

    #[test]
    fn the_largest_picture_fits_with_any_parity_up_to_120_percent() {
        let shard = super::super::datagram::FIRST_DATAGRAM - 53;
        let holds = |percent: usize| {
            let fits = |data: &usize| data + (data * percent).div_ceil(100) <= MAX_SHARDS.into();
            let data = (1..=MAX_SHARDS.into()).rfind(fits).unwrap();
            usize::from(MAX_BLOCKS) * data * shard
        };
        assert!((0..=120).all(|percent| holds(percent) >= MAX_PICTURE));
        assert!(holds(125) < MAX_PICTURE);
        // Its last block is one the decoder takes.
        let data = 115;
        let blocks = MAX_PICTURE.div_ceil(data * shard);
        let (offset, bytes) = ((blocks - 1) * data * shard, blocks * data * shard);
        let last = Shard {
            offset: offset as u32,
            padding: 0,
            data: (data - (bytes - MAX_PICTURE) / shard) as u8,
            parity: 138,
            index: 0,
            block: (blocks - 1) as u8,
            blocks: blocks.try_into().unwrap(),
            picture: 1,
        };
        let padding = offset + usize::from(last.data) * shard - MAX_PICTURE;
        let last = Shard {
            padding: padding as u16,
            ..last
        };
        assert!(last.fits(shard));
    }

    /// Every shard of `order`'s picture that can leave now.
    fn leaving(order: &mut SendOrder) -> Vec<(u8, u8)> {
        core::iter::from_fn(|| order.next_shard()).collect()
    }

    #[test]
    fn a_burst_costs_each_block_one_shard() {
        let mut order = SendOrder::default();
        // Blocks as a splitter makes them, with one shard more or less.
        for last in [20, 19] {
            order.start(4);
            for block in 0..4 {
                order.ready(block, if block == 3 { last } else { 20 }, 3, false);
            }
            let sent = leaving(&mut order);
            assert_eq!(sent.len(), 72 + usize::from(last - 1) + 1);
            for burst in sent.windows(4) {
                for block in 0..4 {
                    let hit = burst.iter().filter(|(of, _)| *of == block).count();
                    assert_eq!(hit, 1, "{burst:?}");
                }
            }
        }
    }

    #[test]
    fn data_leaves_first_and_coarse_before_the_rest() {
        let mut order = SendOrder::default();
        order.start(3);
        for (block, data, parity) in [(0, 2, 1), (1, 3, 0), (2, 1, 2)] {
            order.ready(block, data, parity, block == 2);
        }
        let expected = [
            (2, 0),
            (0, 0),
            (1, 0),
            (0, 1),
            (1, 1),
            (1, 2),
            (2, 1),
            (0, 2),
            (2, 2),
        ];
        assert_eq!(leaving(&mut order), expected);
        // The largest block, and a picture that was given up half-way.
        order.start(2);
        order.ready(0, 1, 254, false);
        assert_eq!(leaving(&mut order), [(0, 0)]);
        order.start(1);
        order.ready(0, 1, 254, false);
        assert!(leaving(&mut order).into_iter().eq((0..255).map(|i| (0, i))));
    }

    #[test]
    fn a_ready_slice_waits_for_no_other() {
        let mut order = SendOrder::default();
        order.start(3);
        assert_eq!(order.next_shard(), None);
        order.ready(0, 3, 1, false);
        assert_eq!(leaving(&mut order), [(0, 0), (0, 1), (0, 2)]);
        order.ready(1, 2, 1, false);
        assert_eq!(order.next_shard(), Some((1, 0)));
        // The last one comes while the second still leaves: they take turns, then the parity.
        order.ready(2, 2, 1, false);
        let expected = [(1, 1), (2, 0), (2, 1), (0, 3), (1, 2), (2, 2)];
        assert_eq!(leaving(&mut order), expected);
    }

    #[test]
    fn a_shard_past_a_limit_is_refused() {
        let good = shard();
        let decode = |shard: Shard, kind, len| {
            let mut body = shard.encode().to_vec();
            body.resize(SHARD_BYTES + len, 0);
            Shard::decode(kind, &body).is_some()
        };
        assert!(decode(good, kind::PICTURE, 1144));
        assert!(decode(good, kind::PICTURE, 1147));
        assert!(!decode(good, kind::PARITY, 1144), "data in a parity part");
        assert!(!decode(good, kind::PICTURE, 0));
        for bad in [
            Shard { data: 0, ..good },
            Shard {
                parity: 236,
                ..good
            },
            Shard {
                parity: 255,
                ..good
            },
            Shard { block: 2, ..good },
            Shard { blocks: 0, ..good },
            Shard {
                padding: 20 * 1144,
                ..good
            },
            Shard {
                offset: MAX_PICTURE as u32,
                ..good
            },
            Shard {
                offset: u32::MAX,
                ..good
            },
        ] {
            assert!(!decode(bad, kind::PICTURE, 1144), "{bad:?}");
        }
        for (data, parity) in [(20, 235), (255, 0), (1, 254)] {
            let most = Shard {
                data,
                parity,
                index: 0,
                ..good
            };
            assert!(decode(most, kind::PICTURE, 1144));
        }
        assert!(decode(Shard { index: 23, ..good }, kind::PARITY, 1144));
        assert!(!decode(Shard { index: 24, ..good }, kind::PARITY, 1144));
        // The last byte of the largest picture.
        let last = Shard {
            offset: (MAX_PICTURE - 2) as u32,
            data: 1,
            index: 0,
            padding: 1142,
            ..good
        };
        assert!(decode(last, kind::PICTURE, 1144));
        assert!(!decode(
            Shard {
                padding: 1141,
                ..last
            },
            kind::PICTURE,
            1144
        ));
    }

    #[test]
    fn an_old_reader_skips_what_a_newer_head_adds() {
        for description in [
            None,
            Some(Description {
                width: 2,
                height: 2,
                ..Default::default()
            }),
        ] {
            let head = PictureHead {
                captured_us: 5,
                description,
                ..Default::default()
            };
            let (bytes, len) = head.encode().unwrap();
            let mut newer: Vec<u8> = bytes[..len].to_vec();
            newer.extend_from_slice(&[0xEE; 8]);
            newer[0] += 2;
            newer[1] = 2;
            newer[3] |= 0x80;
            newer.extend_from_slice(b"codec");
            assert_eq!(PictureHead::decode(&newer), Some((head, len + 8)));
            // Shorter than version 1, or than it says.
            newer[0] = (len / 4 - 1) as u8;
            assert_eq!(PictureHead::decode(&newer), None);
            assert_eq!(PictureHead::decode(&bytes[..len - 1]), None);
        }
        let keyframe = PictureHead {
            kind: PictureKind::Keyframe,
            ..Default::default()
        };
        assert_eq!(keyframe.encode(), None, "a keyframe describes its epoch");
    }
}
