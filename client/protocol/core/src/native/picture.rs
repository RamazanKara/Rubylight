//! Shards of pictures, and the head every picture starts with.
//!
//! A picture is cut into blocks and a block into shards of one even size: data first, then
//! parity ([below](#parity)). Each shard is one datagram ([`super::datagram::kind`]) with, after the part's
//! head:
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u32 | picture, counted per track from 1, on through every epoch |
//! | 4 | u32 | where the block starts in the picture |
//! | 8 | u16 | data shards of the block |
//! | 10 | u16 | parity shards of the block, with the data at most [`MAX_SHARDS`] |
//! | 12 | u16 | index in the block, data first |
//! | 14 | u16 | padding: bytes at the block's end that aren't the picture's |
//! | 16 | u8 | block |
//! | 17 | u8 | blocks of the picture, known before the first leaves |
//! | 18 | | the shard |
//!
//! A track's numbers never begin again, so what names a picture ([`super::feedback::Missing`]) needs
//! no epoch.
//!
//! Every shard of a block says the same but for its index, so any of them places the block. A
//! picture is whole when all its blocks are. How long an unfinished one is kept is the receiver's
//! business.
//!
//! # Order
//!
//! The sender's rule: every data shard of a picture, of all its blocks, leaves before the first
//! parity shard, and the last parity shard of the last block that has parity leaves last. So parity
//! holds up no data, and who has that last one and still too few shards of a block knows that the
//! picture can't be repaired, but for what the line put out of order. A picture without parity says
//! so in every shard; the next picture's first shard is its end.
//!
//! It holds for pictures that are encoded in slices. A block is a slice or a part of one, so its
//! own numbers and offset are known when it is cut and only the count of blocks must be known
//! before. The parity of early blocks waits for the last slice.
//!
//! # Parity
//!
//! The block's size says which code it has, and [`code`] is the one place that decides: GF(2^8) up to
//! [`GF8_SHARDS`] data and parity shards together, GF(2^16) for more. Both cover the whole shard, and
//! both want an even size, so that shards look the same. With `n` data shards and `m` parity shards,
//! parity `j` is the sum over `i` of data `i` times:
//!
//! - **GF(2^8)**, each byte a symbol, polynomial 0x11D: `1 / ((m + i) ^ j)`. That is Moonlight's video
//!   code, whose own limit is the same 255, so nothing differs but what it covers.
//! - **GF(2^16)**, Leopard's: polynomial 0x1002D, a symbol's bits stand for Leopard's Cantor basis.
//!   Within 64 bytes the first 32 are the symbols' low bytes and the next 32 their high ones; what is
//!   left at the end is halved the same way. `tests/native/vectors.py` has its sums.
//!
//! The client's hello states the largest block it wants, and the sender cuts a picture into that
//! many more ([`most_shards`]). A receiver may drop a larger one. 64 blocks of 255 are 16,320 shards:
//! in datagrams of 1,200 bytes 18.6 MB with their parity, or 16.9 MB of picture at 10 % parity. That
//! is less than [`MAX_PICTURE`], so for such a client a picture that needs more blocks is too large,
//! as one past [`MAX_PICTURE`] is for everybody: no part of it is sent.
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

use super::Fields;
use super::datagram::kind;

/// A picture's bytes, its head included.
pub const MAX_PICTURE: usize = 32 << 20;
/// Data and parity of one block together.
pub const MAX_SHARDS: u16 = 4096;
pub const MAX_BLOCKS: u8 = 64;
/// Data and parity of the largest block with GF(2^8) parity.
pub const GF8_SHARDS: u16 = 255;
/// The largest block Nightjar wants, for its hello. GF(2^16) has no fast path on 32-bit ARM: there
/// it takes half a frame's time for 100 KiB.
pub const WANTED_SHARDS: u16 = if cfg!(target_arch = "arm") {
    GF8_SHARDS
} else {
    MAX_SHARDS
};
/// Bytes of [`Shard`] before the shard itself.
pub const SHARD_BYTES: usize = 18;

/// Part flag: a PyroWave record starts at this shard's first byte.
pub const RECORD_START: u8 = 1 << 0;
/// Part flag: PyroWave's coarse part, which alone makes a picture.
pub const COARSE: u8 = 1 << 1;
/// Part flag: the picture is a keyframe.
pub const KEYFRAME: u8 = 1 << 2;

/// The code of a block's parity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Gf8,
    Gf16,
}

/// The code of a block with so many data and parity shards, for both sides.
pub const fn code(data: u16, parity: u16) -> Code {
    if data.saturating_add(parity) <= GF8_SHARDS {
        Code::Gf8
    } else {
        Code::Gf16
    }
}

/// The largest block for a client whose hello states `wanted`
/// ([`block_shards`](super::hello::ClientHello::block_shards)). Every client takes [`GF8_SHARDS`].
pub const fn most_shards(wanted: u16) -> u16 {
    match wanted {
        ..GF8_SHARDS => GF8_SHARDS,
        MAX_SHARDS.. => MAX_SHARDS,
        _ => wanted,
    }
}

/// Where a shard belongs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shard {
    pub picture: u32,
    pub offset: u32,
    pub data: u16,
    pub parity: u16,
    pub index: u16,
    pub padding: u16,
    pub block: u8,
    pub blocks: u8,
}

impl Shard {
    #[inline]
    pub fn encode(&self) -> [u8; SHARD_BYTES] {
        let mut out = [0; SHARD_BYTES];
        out[..4].copy_from_slice(&self.picture.to_le_bytes());
        out[4..8].copy_from_slice(&self.offset.to_le_bytes());
        out[8..10].copy_from_slice(&self.data.to_le_bytes());
        out[10..12].copy_from_slice(&self.parity.to_le_bytes());
        out[12..14].copy_from_slice(&self.index.to_le_bytes());
        out[14..16].copy_from_slice(&self.padding.to_le_bytes());
        out[16] = self.block;
        out[17] = self.blocks;
        out
    }

    /// The shard in a part of `part_kind`, and its bytes; `None` past a limit.
    #[inline]
    pub fn decode(part_kind: u8, body: &[u8]) -> Option<(Self, &[u8])> {
        let mut f = Fields(body);
        let shard = Self {
            picture: f.u32()?,
            offset: f.u32()?,
            data: f.u16()?,
            parity: f.u16()?,
            index: f.u16()?,
            padding: f.u16()?,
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
        // At most 2^12 × 2^16 bytes, which no usize overflows with the offset's 2^32 as u64.
        let block = u64::from(self.data) * bytes as u64;
        bytes != 0
            && bytes.is_multiple_of(2)
            && self.data != 0
            && self.data.saturating_add(self.parity) <= MAX_SHARDS
            && self.index < self.data + self.parity
            && self.block < self.blocks
            && self.blocks <= MAX_BLOCKS
            && u64::from(self.padding) < block
            && u64::from(self.offset) + block - u64::from(self.padding) <= MAX_PICTURE as u64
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
            data: 20,
            parity: 4,
            index: 3,
            padding: 2,
            block: 1,
            blocks: 2,
        }
    }

    #[test]
    fn a_picture_datagram_costs_56_bytes() {
        assert_eq!(HEADER_BYTES + PART_HEAD_BYTES + SHARD_BYTES + TAG_BYTES, 56);
    }

    #[test]
    fn the_size_of_a_block_says_its_code() {
        for (data, parity, expected) in [
            (1, 0, Code::Gf8),
            (1, 253, Code::Gf8),
            (231, 24, Code::Gf8),
            (232, 24, Code::Gf16),
            (1, 255, Code::Gf16),
            (4000, 96, Code::Gf16),
            (u16::MAX, u16::MAX, Code::Gf16),
        ] {
            assert_eq!(code(data, parity), expected, "{data} {parity}");
        }
        for (wanted, most) in [
            (0, 255),
            (254, 255),
            (255, 255),
            (256, 256),
            (4096, 4096),
            (u16::MAX, 4096),
        ] {
            assert_eq!(most_shards(wanted), most);
        }
        assert_eq!(most_shards(WANTED_SHARDS), WANTED_SHARDS);
    }

    #[test]
    fn small_blocks_hold_half_of_the_largest_picture() {
        let shard = super::super::datagram::FIRST_DATAGRAM - 56;
        let shards = |block: u16| usize::from(MAX_BLOCKS) * usize::from(block);
        assert_eq!(shards(GF8_SHARDS) * shard, 18_670_080);
        // 10 % parity: 231 and 24.
        assert_eq!(shards(231) * shard, 16_912_896);
        assert!(shards(GF8_SHARDS) * shard < MAX_PICTURE);
        assert!(shards(MAX_SHARDS / 2) * shard > MAX_PICTURE);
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
        assert!(!decode(good, kind::PARITY, 1144), "data in a parity part");
        assert!(!decode(good, kind::PICTURE, 1143), "odd");
        assert!(!decode(good, kind::PICTURE, 0));
        for bad in [
            Shard { data: 0, ..good },
            Shard { data: 4097, ..good },
            Shard {
                parity: 4077,
                ..good
            },
            Shard {
                parity: u16::MAX,
                ..good
            },
            Shard { block: 2, ..good },
            Shard { blocks: 65, ..good },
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
        for (data, parity) in [(20, 4076), (4096, 0), (1, 4095)] {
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
