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
const PAYLOAD: usize = START + picture::SHARD_BYTES;

struct Block {
    first: usize,
    shard: Shard,
}

pub(super) struct BatchTiming {
    pub packetized: Instant,
    pub prepared: Instant,
    pub first: Option<Instant>,
    pub last: Instant,
    pub shards: (usize, usize),
    pub sent_packets: usize,
    pub sent_bytes: usize,
}

#[derive(Default)]
pub(super) struct Pictures {
    bytes: Vec<u8>,
    blocks: Vec<Block>,
    order: SendOrder,
    batch: Vec<u8>,
    pace: Option<Pacer>,
    retry: Option<Retry>,
    pub timing: Option<BatchTiming>,
}

/// Only the original encoded frame is retained by the worker. A retry
/// rebuilds the requested data shard and always takes a new send number.
struct Retry {
    track: Track,
    number: u32,
    flags: u8,
    head: PictureHead,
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

fn write_part(packet: &mut [u8], track: Track, flags: u8, shard: Shard) {
    let head = PartHead {
        kind: shard.kind(),
        flags,
        track: track.id,
        epoch: track.epoch,
    };
    packet[dg::HEADER_BYTES..START].copy_from_slice(&head.encode());
    packet[START..PAYLOAD].copy_from_slice(&shard.encode());
}

fn fill_data(
    packet: &mut [u8],
    start: usize,
    head: &[u8],
    data: &mut butterpollo_media_policy::pyrowave::PayloadCursor<'_>,
) {
    let bytes = &mut packet[PAYLOAD..MTU - dg::TAG_BYTES];
    let skip = if start == 0 {
        bytes[..head.len()].copy_from_slice(head);
        head.len()
    } else {
        0
    };
    let at = start + skip - head.len();
    let len = (bytes.len() - skip).min(data.len() - at);
    data.copy_to(at, &mut bytes[skip..skip + len]);
    bytes[skip + len..].fill(0);
}

impl Pictures {
    fn prepare(&mut self, frame: &Frame<'_>, flags: u8) -> Result<(usize, usize)> {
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
            first += (n + m) * MTU;
        }
        // Keep capacity and initialized length across varying picture sizes.
        if self.bytes.len() < first {
            self.bytes.resize(first, 0);
        }
        let mut cursor = frame.data.cursor();
        for block in &self.blocks {
            let s = block.shard;
            let (n, m) = (usize::from(s.data), usize::from(s.parity));
            let out = &mut self.bytes[block.first..][..(n + m) * MTU];
            for (i, packet) in out.as_chunks_mut::<MTU>().0.iter_mut().enumerate() {
                write_part(
                    packet,
                    frame.track,
                    flags,
                    Shard {
                        index: i as u8,
                        ..s
                    },
                );
                if i < n {
                    fill_data(
                        packet,
                        s.offset as usize + i * SHARD,
                        &head[..len],
                        &mut cursor,
                    );
                }
            }
            // The tag occupies the unused tail of each SIMD row. FEC is
            // column-wise and sealing replaces this tail on every packet.
            cauchy_encode_slab::<PAYLOAD>(out, MTU, n, m)?;
            if blocks > 1 {
                self.order.ready(s.block, s.data, s.parity, false);
            }
        }
        Ok((data, first / MTU))
    }

    #[cfg(test)]
    pub fn send(
        &mut self,
        out: &Output,
        frame: Frame<'_>,
        running: impl Fn() -> bool,
    ) -> Result<bool> {
        self.send_timed(out, frame, running, false)
    }

    pub fn send_timed(
        &mut self,
        out: &Output,
        frame: Frame<'_>,
        running: impl Fn() -> bool,
        timing: bool,
    ) -> Result<bool> {
        self.retry = None;
        let packetized = Instant::now();
        let deadline = packetized + frame.period;
        out.picture(frame.period);
        let flags = if frame.head.kind == PictureKind::Keyframe {
            picture::KEYFRAME
        } else {
            0
        };
        let (data, all) = self.prepare(&frame, flags)?;
        self.timing = timing.then(|| BatchTiming {
            packetized,
            prepared: Instant::now(),
            first: None,
            last: packetized,
            shards: (data, all - data),
            sent_packets: 0,
            sent_bytes: 0,
        });
        let ipv6 = super::send::is_ipv6_wire(out.peer());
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
        while sent < all {
            // Fill the last data batch with the parity already due behind it.
            // Each shard keeps its own class in the send history.
            let class = if sent < data {
                Class::Picture
            } else {
                Class::Parity
            };
            let n = (all - sent).min(limit);
            let batch = if self.blocks.len() == 1 {
                &mut self.bytes[sent * MTU..(sent + n) * MTU]
            } else {
                // Very large frames interleave blocks in wire order.
                if self.batch.len() < n * MTU {
                    self.batch.resize(n * MTU, 0);
                }
                let batch = &mut self.batch[..n * MTU];
                for packet in batch.as_chunks_mut::<MTU>().0 {
                    let (block, index) = self.order.next_shard().unwrap();
                    let at = self.blocks[usize::from(block)].first + usize::from(index) * MTU;
                    packet.copy_from_slice(&self.bytes[at..at + MTU]);
                }
                batch
            };
            if let Some(wait) = pacer.due().checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            if !running() {
                return Ok(false);
            }
            out.send(class, frame.track.id, frame.number, batch)?;
            let sent_at = Instant::now();
            pacer.sent(sent_at, batch.len(), n, ipv6, rate);
            if let Some(t) = &mut self.timing {
                t.first.get_or_insert(sent_at);
                t.last = sent_at;
                t.sent_packets += n;
                t.sent_bytes += batch.len();
            }
            sent += n;
        }
        self.retry = Some(Retry {
            track: frame.track,
            number: frame.number,
            flags,
            head: frame.head,
            left: data / 10,
            deadline,
        });
        Ok(true)
    }

    pub fn resend(
        &mut self,
        out: &Output,
        track: Track,
        payload: butterpollo_media_policy::pyrowave::Payload<'_>,
        missing: &[rubylight_native::wire::feedback::Missing],
        running: impl Fn() -> bool,
    ) {
        let Some(retry) = &mut self.retry else { return };
        if retry.track != track {
            return;
        }
        let Some((head, len)) = retry.head.encode() else {
            return;
        };
        let mut cursor = payload.cursor();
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
                write_part(&mut packet, track, retry.flags, shard);
                fill_data(
                    &mut packet,
                    shard.offset as usize + usize::from(index) * SHARD,
                    &head[..len],
                    &mut cursor,
                );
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
