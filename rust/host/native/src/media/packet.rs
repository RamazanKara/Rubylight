//! One reusable picture slab, a segmented batch and a small packet scratch
//! buffer per producer. No encoded pictures are queued behind the pacer.
use super::send::{BATCH, Output};
use anyhow::{Result, ensure};
use butterpollo_media_policy::{
    network_pacing::{self, Pacer},
    packet::cauchy_encode_slab,
};
use rubylight_native::wire::{
    datagram::{self as dg, FIRST_DATAGRAM as MTU, PartHead, kind},
    picture::{self, PictureHead, PictureKind, SendOrder, Shard},
};
use rubylight_native_api::stream::Track;
use rubylight_wire::native_budget::Class;
use std::time::{Duration, Instant};

const SHARD: usize = MTU - dg::MIN_DATAGRAM - picture::SHARD_BYTES;
const START: usize = dg::HEADER_BYTES + dg::PART_HEAD_BYTES;

struct Block {
    first: usize,
    shard: Shard,
}

#[derive(Default)]
pub(super) struct Pictures {
    bytes: Vec<u8>,
    blocks: Vec<Block>,
    order: SendOrder,
    batch: Vec<u8>,
    pace: Option<Pacer>,
    retry: Option<Retry>,
}

/// A one-picture history in the existing FEC slab, valid for one period.
/// A new picture invalidates it before overwriting any bytes.
struct Retry {
    track: Track,
    number: u32,
    flags: u8,
    left: usize,
    deadline: Instant,
}

pub(super) struct Frame<'a> {
    pub track: Track,
    pub number: u32,
    pub head: PictureHead,
    pub data: butterpollo_media_policy::pyrowave::Payload<'a>,
    pub fec: u8,
    pub rate_bps: u64,
    pub period: Duration,
}

/// Nightjar reserves entire shards, including the last one's padding.
fn data_shards(size: usize) -> Result<usize> {
    let count = size.div_ceil(SHARD);
    ensure!(count <= picture::MAX_PICTURE / SHARD);
    Ok(count)
}

#[test]
fn native_stream_padded_picture_fits_the_receive_slot() {
    let limit = picture::MAX_PICTURE / SHARD * SHARD;
    assert_eq!(data_shards(limit).unwrap(), limit / SHARD);
    assert!(data_shards(limit + 1).is_err());
}

impl Pictures {
    fn prepare(&mut self, frame: &Frame<'_>) -> Result<usize> {
        let (head, len) = frame
            .head
            .encode()
            .ok_or_else(|| anyhow::anyhow!("invalid picture description"))?;
        ensure!(!frame.data.is_empty() && frame.data.len() <= picture::MAX_PICTURE - len);
        let size = len + frame.data.len();
        let data = data_shards(size)?;
        let parity = |n: usize| (n * usize::from(frame.fec)).div_ceil(100);
        let limit = 25500 / (100 + usize::from(frame.fec));
        let blocks = data.div_ceil(limit);
        ensure!(blocks <= usize::from(picture::MAX_BLOCKS));
        self.blocks.clear();
        self.order.start(blocks as u8);
        let mut first = 0;
        for i in 0..blocks {
            let start = data * i / blocks;
            let end = data * (i + 1) / blocks;
            let n = end - start;
            let m = parity(n);
            self.blocks.push(Block {
                first,
                shard: Shard {
                    picture: frame.number,
                    offset: (start * SHARD) as u32,
                    padding: (end * SHARD).saturating_sub(size) as u16,
                    data: n as u8,
                    parity: m as u8,
                    index: 0,
                    block: i as u8,
                    blocks: blocks as u8,
                },
            });
            first += (n + m) * SHARD;
        }
        self.bytes.resize(first, 0);
        for block in &self.blocks {
            let s = block.shard;
            let (n, m) = (usize::from(s.data), usize::from(s.parity));
            let out = &mut self.bytes[block.first..][..(n + m) * SHARD];
            let skip = if s.block == 0 {
                out[..len].copy_from_slice(&head[..len]);
                len
            } else {
                0
            };
            let end = n * SHARD - usize::from(s.padding);
            let start = s.offset as usize + skip - len;
            frame.data.copy_to(start, &mut out[skip..end]);
            out[end..n * SHARD].fill(0);
            cauchy_encode_slab::<0>(out, SHARD, n, m)?;
            self.order.ready(s.block, s.data, s.parity, false);
        }
        Ok(data)
    }

    pub fn send(
        &mut self,
        out: &Output,
        frame: Frame<'_>,
        running: impl Fn() -> bool,
    ) -> Result<bool> {
        self.retry = None;
        let deadline = Instant::now() + frame.period;
        out.picture(frame.period);
        let data = self.prepare(&frame)?;
        let flags = if frame.head.kind == PictureKind::Keyframe {
            picture::KEYFRAME
        } else {
            0
        };
        let ipv6 = out.peer().is_ipv6();
        let rate = out.pace(frame.rate_bps).max(1_000_000);
        let limit = network_pacing::startup_batch_payload_limit_for_period(
            frame.number,
            rate,
            MTU,
            ipv6,
            BATCH * MTU,
            frame.period,
        ) / MTU;
        let limit = limit
            .clamp(1, BATCH)
            .min((rate / (8000 * (MTU + network_pacing::overhead(ipv6)) as u64)).max(1) as usize);
        let pacer = self.pace.get_or_insert_with(|| Pacer::new(Instant::now()));
        let mut sent = 0;
        let all = self.bytes.len() / SHARD;
        while sent < all {
            // Fill the last data batch with the parity already due behind it.
            // Each shard keeps its own class in the send history.
            let class = if sent < data {
                Class::Picture
            } else {
                Class::Parity
            };
            let n = (all - sent).min(limit);
            self.batch.resize(n * MTU, 0);
            for packet in self.batch.as_chunks_mut::<MTU>().0 {
                let (block, index) = self.order.next_shard().unwrap();
                let b = &self.blocks[usize::from(block)];
                let s = Shard { index, ..b.shard };
                let head = PartHead {
                    kind: s.kind(),
                    flags,
                    track: frame.track.id,
                    epoch: frame.track.epoch,
                };
                packet[dg::HEADER_BYTES..START].copy_from_slice(&head.encode());
                packet[START..START + picture::SHARD_BYTES].copy_from_slice(&s.encode());
                let at = b.first + usize::from(index) * SHARD;
                packet[START + picture::SHARD_BYTES..MTU - dg::TAG_BYTES]
                    .copy_from_slice(&self.bytes[at..at + SHARD]);
            }
            if let Some(wait) = pacer.due().checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            if !running() {
                return Ok(false);
            }
            out.send(class, frame.track.id, frame.number, &mut self.batch)?;
            pacer.sent(Instant::now(), self.batch.len(), n, ipv6, rate);
            sent += n;
        }
        self.retry = Some(Retry {
            track: frame.track,
            number: frame.number,
            flags,
            left: data / 10,
            deadline,
        });
        Ok(true)
    }

    pub fn resend(
        &mut self,
        out: &Output,
        track: Track,
        missing: &[rubylight_native::wire::feedback::Missing],
        running: impl Fn() -> bool,
    ) {
        let Some(retry) = &mut self.retry else { return };
        if retry.track != track {
            return;
        }
        let mut batch = 4;
        for range in missing {
            if range.picture != retry.number || range.track != track.id {
                continue;
            }
            let Some(block) = self.blocks.get(usize::from(range.block)) else {
                continue;
            };
            let Some(end) = range
                .first
                .checked_add(range.shards)
                .filter(|end| *end <= block.shard.data)
            else {
                continue;
            };
            for index in range.first..end {
                if retry.left == 0 || batch == 0 || !running() || !out.retry_fits(retry.deadline) {
                    return;
                }
                let shard = Shard {
                    index,
                    ..block.shard
                };
                let mut packet = [0; MTU];
                packet[dg::HEADER_BYTES..START].copy_from_slice(
                    &PartHead {
                        kind: shard.kind(),
                        flags: retry.flags,
                        track: track.id,
                        epoch: track.epoch,
                    }
                    .encode(),
                );
                packet[START..START + picture::SHARD_BYTES].copy_from_slice(&shard.encode());
                let at = block.first + usize::from(index) * SHARD;
                packet[START + picture::SHARD_BYTES..MTU - dg::TAG_BYTES]
                    .copy_from_slice(&self.bytes[at..at + SHARD]);
                retry.left -= 1;
                batch -= 1;
                if out
                    .send(Class::Resend, track.id, retry.number, &mut packet)
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

pub(super) struct Small(Vec<u8>);
impl Default for Small {
    fn default() -> Self {
        Self(Vec::with_capacity(MTU))
    }
}
impl Small {
    fn begin(&mut self, kind: u8, track: Track) {
        self.0.clear();
        self.0.resize(dg::HEADER_BYTES, 0);
        self.0.extend_from_slice(
            &PartHead {
                kind,
                track: track.id,
                epoch: track.epoch,
                flags: 0,
            }
            .encode(),
        );
    }

    fn send(&mut self, out: &Output, class: Class, track: Track, picture: u32) -> Result<()> {
        self.0.resize(self.0.len() + dg::TAG_BYTES, 0);
        out.send(class, track.id, picture, &mut self.0)
    }

    pub fn beside(
        &mut self,
        out: &Output,
        track: Track,
        picture: u32,
        revision: u16,
        item: u8,
        data: &[u8],
    ) -> Result<()> {
        ensure!((1..=dg::MAX_BESIDE).contains(&data.len()));
        let chunks = data.chunks(MTU - dg::MIN_DATAGRAM - 10);
        let pieces = chunks.len() as u8;
        for (piece, bytes) in chunks.enumerate() {
            self.begin(kind::BESIDE, track);
            let part = dg::Beside {
                picture,
                revision,
                item,
                piece: piece as u8,
                pieces,
                bytes,
            };
            ensure!(part.encode_into(&mut self.0));
            self.send(out, Class::Metadata, track, picture)?;
        }
        Ok(())
    }
}

/// Only the immediately preceding packet can be copied, and only in the
/// same format and epoch. Never hold the current packet for a later one.
#[derive(Default)]
pub(super) struct Sounds {
    small: Small,
    previous: Vec<u8>,
    last: Option<(Track, u8)>,
    origin: u32,
    position: u32,
}
impl Sounds {
    pub fn sound(
        &mut self,
        out: &Output,
        track: Track,
        format: u8,
        position: u32,
        captured_us: u32,
        data: &[u8],
    ) -> Result<()> {
        ensure!((1..=dg::MAX_SOUND_PACKET).contains(&data.len()));
        const BYTES: usize = MTU - dg::MIN_DATAGRAM - 12;
        if self.last != Some((track, format)) {
            self.last = Some((track, format));
            self.previous.clear();
            self.origin = position;
        }
        let position = position.wrapping_sub(self.origin);
        let chunks = data.chunks(BYTES);
        let pieces = chunks.len() as u8;
        for (piece, packet) in chunks.enumerate() {
            self.small.begin(kind::SOUND, track);
            let mut part = dg::Sound {
                position,
                captured_us: Some(captured_us),
                format,
                piece: piece as u8,
                pieces,
                packet,
                copies: [None; 2],
            };
            if pieces == 1
                && !self.previous.is_empty()
                && let Ok(back) = u16::try_from(position.wrapping_sub(self.position))
                && back != 0
                && out.repeat_sound()
            {
                part.copies[0] = Some(dg::SoundCopy {
                    back,
                    packet: &self.previous,
                });
                if part.encoded_len(kind::SOUND) + dg::MIN_DATAGRAM > MTU {
                    part.copies[0] = None;
                }
            }
            ensure!(part.encode_into(kind::SOUND, &mut self.small.0));
            self.small.send(out, Class::Sound, track, 0)?;
        }
        self.previous.clear();
        if pieces == 1 {
            self.previous.extend_from_slice(data);
            self.position = position;
        }
        Ok(())
    }
}
