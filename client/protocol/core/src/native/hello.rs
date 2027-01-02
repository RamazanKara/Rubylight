//! The first record on the urgent stream, each way. Its type is in [`super::record::kind`], its
//! limit [`super::record::MAX_HELLO`].
//!
//! Nightjar's ([`ClientHello`]):
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u16 | version ([`super::VERSION`]) |
//! | 2 | u8 | role ([`role`]) |
//! | 3 | u8 | flags: bit 0 ([`WINDOWS`]): it can show single windows |
//! | 4 | u8 | picture tracks it can show at once |
//! | 5 | u8 | sound tracks it can play at once |
//! | 6 | u8 | ciphers it takes, as bits ([`cipher`]) |
//! | 7 | u8 | the one of them it is fastest with |
//! | 8 | list of u16 | features beyond version 1, each a number given when it is added; none yet |
//! | | list of u8 | datagram kinds it reads |
//! | | list of 12 bytes | [`CodecOffer`]: codec u8, samples u8, HDR u8, flags u8, width u16, height u16, thousand samples per second u32 |
//! | | to the end | tagged fields |
//!
//! The PC's ([`HostHello`]), only after the device is proven and may come in:
//!
//! | Off | Type | Field |
//! |---|---|---|
//! | 0 | u16 | version |
//! | 2 | u8 | the cipher of all datagrams |
//! | 3 | u8 | flags, 0 |
//! | 4 | 16 bytes | run id: another one means "forget everything and ask for the state" |
//! | 20 | 16 bytes | nonce for the datagrams' keys |
//! | 36 | u32 | this device's permissions, the host's own bits |
//! | 40 | list of u16 | features |
//! | | list of u8 | datagram kinds it reads |
//! | | to the end | tagged fields |
//!
//! On the bulk connection Nightjar says [`BulkHello`] instead: 32 bytes from the first
//! connection's exported secret, which name that one.
//!
//! A list is `count: u8`, `size: u8`, then the entries of `size` bytes. An entry can grow: a reader
//! takes the bytes it knows of each.
//!
//! A **tagged field** is `tag: u16`, `length: u16`, then its bytes. These two hellos grow by them alone:
//! a reader skips a tag it doesn't know and refuses a hello that has one twice or is cut inside a
//! field. Version 1 has none.
//!
//! A request field, record or datagram kind that is not in version 1
//! is only sent to a side whose hello lists its feature or kind.

use alloc::vec::Vec;

use super::Fields;
use super::record::{MAX_HELLO, Record, append, kind};

/// What the device comes for.
pub mod role {
    pub const PLAY: u8 = 1;
    pub const GUEST: u8 = 2;
    /// Watches, beside a running game too.
    pub const MONITOR: u8 = 3;
    /// A game of its own in the background, with controllers alone.
    pub const BACKGROUND: u8 = 4;
    pub const INPUT: u8 = 5;
    pub const MICROPHONE: u8 = 6;
    pub const SPEAKERS: u8 = 7;
    pub const WORK: u8 = 8;
}

/// Ciphers for datagrams, as bits. They are [`crate::session_cipher`]'s.
pub mod cipher {
    pub const AES_128_GCM: u8 = 1;
    pub const CHACHA20_POLY1305: u8 = 2;
}

/// [`ClientHello::flags`].
pub const WINDOWS: u8 = 1;

/// Samples a decoder takes, as bits of [`CodecOffer::samples`]; 8-bit 4:2:0 always.
pub mod samples {
    pub const BITS_10: u8 = 1;
    pub const YUV444: u8 = 2;
    pub const PACKED444: u8 = 4;
}

/// A codec, and the largest picture of it the client decodes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodecOffer {
    /// [`super::picture::codec`].
    pub codec: u8,
    pub samples: u8,
    /// The formats of [`crate::hdr`] it can show.
    pub hdr: u8,
    pub flags: u8,
    pub width: u16,
    pub height: u16,
    /// Thousand luma samples a second.
    pub rate: u32,
}

const CODEC_BYTES: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientHello {
    pub version: u16,
    pub role: u8,
    pub flags: u8,
    pub picture_tracks: u8,
    pub sound_tracks: u8,
    pub ciphers: u8,
    pub fastest: u8,
    pub features: Vec<u16>,
    pub kinds: Vec<u8>,
    pub codecs: Vec<CodecOffer>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostHello {
    pub version: u16,
    pub cipher: u8,
    pub flags: u8,
    pub run: [u8; 16],
    pub nonce: [u8; 16],
    pub permissions: u32,
    pub features: Vec<u16>,
    pub kinds: Vec<u8>,
}

/// The bulk connection's first record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulkHello {
    pub first: [u8; 32],
    /// Granted receive buffer of the socket actually carrying this child.
    /// Zero if the platform did not expose a size or the field is absent.
    pub receive_kib: u32,
}

fn put_list<const N: usize>(out: &mut Vec<u8>, entries: impl ExactSizeIterator<Item = [u8; N]>) {
    out.extend_from_slice(&[entries.len() as u8, N as u8]);
    for entry in entries {
        out.extend_from_slice(&entry);
    }
}

/// The first `N` bytes of each of a list's entries.
fn list<'a, const N: usize>(
    f: &mut Fields<'a>,
) -> Option<impl Iterator<Item = [u8; N]> + use<'a, N>> {
    let (count, size) = (usize::from(f.u8()?), usize::from(f.u8()?));
    if size < N {
        return None;
    }
    let entries = f.bytes(count * size)?.chunks_exact(size);
    Some(entries.filter_map(|entry| entry.first_chunk().copied()))
}

/// Passes over the tagged fields; `None` when one is twice there or cut off.
fn skip_tagged(mut f: Fields<'_>) -> Option<()> {
    let mut seen = [0u64; 1 << 10];
    while !f.0.is_empty() {
        let (tag, len) = (usize::from(f.u16()?), usize::from(f.u16()?));
        f.bytes(len)?;
        let (word, bit) = (&mut seen[tag / 64], 1 << (tag % 64));
        if *word & bit != 0 {
            return None;
        }
        *word |= bit;
    }
    Some(())
}

fn fits(len: usize) -> bool {
    len <= usize::from(u8::MAX)
}

impl ClientHello {
    /// Appends the record; false, with `out` as it was, for a list of more than 255.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        fits(self.features.len())
            && fits(self.kinds.len())
            && fits(self.codecs.len())
            && append(out, kind::CLIENT_HELLO, MAX_HELLO, |out| {
                out.extend_from_slice(&self.version.to_le_bytes());
                out.extend_from_slice(&[
                    self.role,
                    self.flags,
                    self.picture_tracks,
                    self.sound_tracks,
                    self.ciphers,
                    self.fastest,
                ]);
                put_list(
                    out,
                    self.features.iter().map(|feature| feature.to_le_bytes()),
                );
                put_list(out, self.kinds.iter().map(|kind| [*kind]));
                put_list(out, self.codecs.iter().map(CodecOffer::encode));
            })
    }

    /// `None` for another record or a broken one. The caller checks the version.
    pub fn decode(record: Record<'_>) -> Option<Self> {
        if record.kind != kind::CLIENT_HELLO {
            return None;
        }
        let mut f = Fields(record.body);
        let hello = Self {
            version: f.u16()?,
            role: f.u8()?,
            flags: f.u8()?,
            picture_tracks: f.u8()?,
            sound_tracks: f.u8()?,
            ciphers: f.u8()?,
            fastest: f.u8()?,
            features: list(&mut f)?.map(u16::from_le_bytes).collect(),
            kinds: list::<1>(&mut f)?.flatten().collect(),
            codecs: list(&mut f)?
                .filter_map(|entry| CodecOffer::decode(&entry))
                .collect(),
        };
        skip_tagged(f)?;
        Some(hello)
    }
}

impl CodecOffer {
    fn encode(&self) -> [u8; CODEC_BYTES] {
        let mut out = [0; CODEC_BYTES];
        out[..4].copy_from_slice(&[self.codec, self.samples, self.hdr, self.flags]);
        out[4..6].copy_from_slice(&self.width.to_le_bytes());
        out[6..8].copy_from_slice(&self.height.to_le_bytes());
        out[8..].copy_from_slice(&self.rate.to_le_bytes());
        out
    }

    fn decode(entry: &[u8; CODEC_BYTES]) -> Option<Self> {
        let mut f = Fields(entry);
        Some(Self {
            codec: f.u8()?,
            samples: f.u8()?,
            hdr: f.u8()?,
            flags: f.u8()?,
            width: f.u16()?,
            height: f.u16()?,
            rate: f.u32()?,
        })
    }
}

impl HostHello {
    /// Appends the record; false, with `out` as it was, for a list of more than 255.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> bool {
        fits(self.features.len())
            && fits(self.kinds.len())
            && append(out, kind::HOST_HELLO, MAX_HELLO, |out| {
                out.extend_from_slice(&self.version.to_le_bytes());
                out.extend_from_slice(&[self.cipher, self.flags]);
                out.extend_from_slice(&self.run);
                out.extend_from_slice(&self.nonce);
                out.extend_from_slice(&self.permissions.to_le_bytes());
                put_list(
                    out,
                    self.features.iter().map(|feature| feature.to_le_bytes()),
                );
                put_list(out, self.kinds.iter().map(|kind| [*kind]));
            })
    }

    /// `None` for another record or a broken one. The caller checks the version.
    pub fn decode(record: Record<'_>) -> Option<Self> {
        if record.kind != kind::HOST_HELLO {
            return None;
        }
        let mut f = Fields(record.body);
        let hello = Self {
            version: f.u16()?,
            cipher: f.u8()?,
            flags: f.u8()?,
            run: f.array()?,
            nonce: f.array()?,
            permissions: f.u32()?,
            features: list(&mut f)?.map(u16::from_le_bytes).collect(),
            kinds: list::<1>(&mut f)?.flatten().collect(),
        };
        skip_tagged(f)?;
        Some(hello)
    }
}

impl BulkHello {
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        append(out, kind::BULK_HELLO, MAX_HELLO, |out| {
            out.extend_from_slice(&self.first);
            if self.receive_kib != 0 {
                out.extend_from_slice(&self.receive_kib.to_le_bytes());
            }
        });
    }

    /// `None` for another record or a short one.
    pub fn decode(record: Record<'_>) -> Option<Self> {
        let mut fields = Fields(record.body);
        let first = fields.array()?;
        let receive_kib = if fields.0.is_empty() {
            0
        } else {
            fields.u32()?
        };
        (record.kind == kind::BULK_HELLO).then_some(Self { first, receive_kib })
    }
}

#[cfg(test)]
mod tests {
    use super::super::record::next;
    use super::*;
    use alloc::vec;

    #[test]
    fn a_list_entry_can_grow_and_not_shrink() {
        let hello = ClientHello {
            version: 1,
            features: vec![7, 300],
            kinds: vec![1, 2],
            ..Default::default()
        };
        let mut bytes = Vec::new();
        assert!(hello.encode_into(&mut bytes));
        // Features of three bytes each from a newer side.
        let mut newer = bytes[..4 + 8].to_vec();
        newer.extend_from_slice(&[2, 3, 7, 0, 0xEE, 44, 1, 0xEE, 2, 1, 1, 2, 0, 12]);
        newer[2] = (newer.len() - 4) as u8;
        let (record, _) = next(&newer, MAX_HELLO).unwrap().unwrap();
        assert_eq!(ClientHello::decode(record), Some(hello));
        newer[13] = 1;
        let (record, _) = next(&newer, MAX_HELLO).unwrap().unwrap();
        assert_eq!(ClientHello::decode(record), None);
    }

    #[test]
    fn the_hosts_lists_grow_as_well() {
        let hello = HostHello {
            version: 1,
            features: vec![300],
            kinds: vec![5],
            ..Default::default()
        };
        let mut bytes = Vec::new();
        assert!(hello.encode_into(&mut bytes));
        let fixed = bytes.len() - 4 - 7;
        let read = |lists: &[u8]| {
            let body = [&bytes[4..4 + fixed], lists].concat();
            let record = Record {
                kind: kind::HOST_HELLO,
                body: &body,
            };
            HostHello::decode(record)
        };
        assert_eq!(read(&[1, 3, 44, 1, 0xEE, 1, 2, 5, 0xEE]), Some(hello));
        // Entries too short, none, and more than there are.
        assert_eq!(read(&[1, 1, 44, 1, 1, 5]), None);
        assert_eq!(read(&[1, 0, 1, 1, 5]), None);
        assert_eq!(read(&[255, 255, 44, 1, 1, 1, 5]), None);
    }

    #[test]
    fn a_hello_grows_by_tagged_fields() {
        let (client, host) = (ClientHello::default(), HostHello::default());
        let (mut first, mut second) = (Vec::new(), Vec::new());
        assert!(client.encode_into(&mut first) && host.encode_into(&mut second));
        let read = |tagged: &[u8]| {
            let with = |kind, hello: &[u8]| {
                let body = [&hello[4..], tagged].concat();
                let record = Record { kind, body: &body };
                (ClientHello::decode(record), HostHello::decode(record))
            };
            let (client, _) = with(kind::CLIENT_HELLO, &first);
            let (_, host) = with(kind::HOST_HELLO, &second);
            assert_eq!(client.is_some(), host.is_some());
            client.zip(host)
        };
        let same = Some((client.clone(), host.clone()));
        let every: Vec<u8> = (0..3_000u16)
            .flat_map(|tag| tag.to_be_bytes().into_iter().chain([0; 2]))
            .collect();
        for unknown in [
            &[][..],
            &[7, 0, 0, 0],
            &[
                7, 0, 2, 0, 1, 2, 7, 1, 1, 0, 3, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0,
            ],
            &every,
        ] {
            assert_eq!(read(unknown), same);
        }
        // Twice, also with others between; cut in a tag, a length and the bytes.
        assert_eq!(read(&[7, 0, 0, 0, 7, 0, 0, 0]), None);
        assert_eq!(read(&[255, 255, 0, 0, 7, 0, 1, 0, 9, 255, 255, 0, 0]), None);
        for cut in [&[7][..], &[7, 0, 1], &[7, 0, 1, 0], &[7, 0, 255, 255, 1]] {
            assert_eq!(read(cut), None);
        }
    }

    #[test]
    fn the_largest_hello_keeps_its_limit() {
        let hello = ClientHello {
            features: vec![0; 255],
            kinds: vec![0; 255],
            codecs: vec![CodecOffer::default(); 255],
            ..Default::default()
        };
        assert!(hello.encode_into(&mut Vec::new()));
        let long = ClientHello {
            kinds: vec![0; 256],
            ..hello
        };
        assert!(!long.encode_into(&mut Vec::new()));
    }
}
