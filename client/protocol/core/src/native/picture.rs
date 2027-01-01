//! Shards of pictures, and the head every picture starts with.
//!
//! A picture is cut into blocks and a block into shards of one even size: data first, then
//! GF(2^16) parity. Each shard is one datagram ([`super::datagram::kind`]) with, after the part's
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
//! | 4 | u64 | capture time, µs of the host's clock; 0 when unknown |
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
/// Bytes of [`Shard`] before the shard itself.
pub const SHARD_BYTES: usize = 18;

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
