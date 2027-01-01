//! Processor time of the native protocol's sealing and parity beside today's, on one thread:
//! `cargo run --release -p butterpollo-probes --features dev-probes --example native_speed`, about a
//! minute.
//!
//! Today: the host seals Moonlight's 32-byte envelope in place and Nightjar opens it into a buffer,
//! parity is GF(2^8) in blocks of up to 255 shards, or GF(2^16) between Rubylight and Nightjar.
//! Native: 56 bytes around a shard, sealed and opened in place, one block, whose size says the code.
//! The last table shows the step at 256 shards, and that block cut in two. All variants take turns, and each one's fastest turn counts, so that other work on the PC disturbs little.

use butterpollo_crypto::crypto::PacketSealer;
use butterpollo_media_policy::packet::{cauchy_encode, gfni_active};
use nightjar_core::fec::ReedSolomon;
use rubylight_protocol::native::picture::{Code, MAX_SHARDS, code};
use rubylight_wire::aead_media::{ChaChaKey, MediaSuite, StreamRole, VideoPacketCipher};
use rubylight_wire::fec::{Gf16Decoder, Gf16Encoder};
use rubylight_wire::native_media::{Zeroizing, connection};
use std::hint::black_box;
use std::time::{Duration, Instant};

const TURNS: usize = 10;
const TURN: Duration = Duration::from_millis(30);
const BATCH: usize = 64;
/// Bytes around a shard: native; today's envelope, RTP and video header, whose last 16 bytes
/// GF(2^8) parity covers too; the same with GF(2^16)'s block header, which it doesn't cover.
const NATIVE: usize = 56;
const TODAY_GF8: usize = 64;
const TODAY_GF16: usize = 72;

/// A variant: does its work some times and says how often and how long it took.
type Work<'a> = Box<dyn FnMut() -> (usize, Duration) + 'a>;

/// Nanoseconds per unit of each variant's fastest turn.
fn race<const N: usize>(mut work: [Work<'_>; N]) -> [f64; N] {
    let mut best = [f64::INFINITY; N];
    for _ in 0..TURNS {
        for (work, best) in work.iter_mut().zip(&mut best) {
            let (mut units, mut took) = (0, Duration::ZERO);
            while took < TURN {
                let (n, time) = work();
                units += n;
                took += time;
            }
            *best = best.min(took.as_nanos() as f64 / units as f64);
        }
    }
    best
}

fn timed(units: usize, work: impl FnOnce()) -> (usize, Duration) {
    let start = Instant::now();
    work();
    (units, start.elapsed())
}

/// Nanoseconds a packet costs.
#[derive(Clone, Copy)]
struct Packet {
    seal_today: f64,
    seal: f64,
    open_today: f64,
    open: f64,
}

fn packets(size: usize, suite: MediaSuite) -> Packet {
    let chacha = suite == MediaSuite::ChaCha20Poly1305;
    let (key, long) = ([3; 16], [3; 32]);
    let (gcm_seal, chacha_seal) = (PacketSealer::new(&key), ChaChaKey::new(&long));
    let gcm_open = VideoPacketCipher::legacy_aes128_gcm(&key);
    let chacha_open = VideoPacketCipher::ChaCha20Poly1305(ChaChaKey::new(&long));
    // As the host's packetizer: nonce, frame, tag and the sealed bytes, in place.
    let today = |packet: &mut [u8], counter: u64| {
        let nonce = VideoPacketCipher::video_nonce(counter);
        let (head, body) = packet.split_at_mut(32);
        head[..12].copy_from_slice(&nonce);
        head[12..16].copy_from_slice(&1u32.to_le_bytes());
        let tag = if chacha {
            chacha_seal.seal_in_place(&nonce, &head[..16], body)
        } else {
            gcm_seal.seal(&nonce, body)
        };
        head[16..].copy_from_slice(&tag.unwrap());
    };
    // A pair per variant, each with keys it shares with the other side alone.
    let connection = |role| connection(Zeroizing::new([7; 32]), suite, role);
    let (sealer, _) = connection(StreamRole::Host);
    let (one_sealer, _) = connection(StreamRole::Host);
    let (open_sealer, _) = connection(StreamRole::Host);
    let (_, mut opener) = connection(StreamRole::Client);
    let (single_sealer, _) = connection(StreamRole::Host);
    let (_, mut single) = connection(StreamRole::Client);

    let mut buffers: [Vec<u8>; 6] = std::array::from_fn(|_| vec![0x5A; size * BATCH]);
    let [a, b, c, d, e, f] = &mut buffers;
    let (mut counter, mut open_counter, mut out) = (0, 0, Vec::with_capacity(size));
    let [seal_today, seal_one, seal, open_today, open_one, open] = race([
        Box::new(|| {
            timed(BATCH, || {
                for packet in a.chunks_exact_mut(size) {
                    counter += 1;
                    today(packet, counter);
                }
            })
        }),
        Box::new(|| {
            timed(BATCH, || {
                for packet in b.chunks_exact_mut(size) {
                    one_sealer.seal(packet).unwrap();
                }
            })
        }),
        Box::new(|| {
            timed(BATCH, || {
                let mut batch = sealer.claim(BATCH as u16).unwrap();
                batch.seal_all(c, size).unwrap();
            })
        }),
        Box::new(|| {
            for packet in d.chunks_exact_mut(size) {
                open_counter += 1;
                today(packet, open_counter);
            }
            timed(BATCH, || {
                for packet in d.chunks_exact(size) {
                    let cipher = if chacha { &chacha_open } else { &gcm_open };
                    black_box(cipher.open_datagram(packet, &mut out).unwrap());
                }
            })
        }),
        Box::new(|| {
            let mut batch = single_sealer.claim(BATCH as u16).unwrap();
            batch.seal_all(e, size).unwrap();
            timed(BATCH, || {
                for packet in e.chunks_exact_mut(size) {
                    black_box(single.open(packet).unwrap());
                }
            })
        }),
        Box::new(|| {
            let mut batch = open_sealer.claim(BATCH as u16).unwrap();
            batch.seal_all(f, size).unwrap();
            timed(BATCH, || {
                opener.open_all(f, size, |opened| {
                    black_box(opened.unwrap());
                });
            })
        }),
    ]);
    println!(
        "| {size} | {} | {seal_today:.0} | {seal_one:.0} | {seal:.0} | {open_today:.0} | {open_one:.0} | {open:.0} |",
        if chacha { "ChaCha20" } else { "AES-128-GCM" },
    );
    Packet {
        seal_today,
        seal,
        open_today,
        open,
    }
}

/// How a picture of `bytes` is cut: data and parity shards of each block.
fn blocks(bytes: usize, payload: usize, percent: usize, most: usize) -> Vec<(usize, usize)> {
    let parity = |data: usize| (data * percent).div_ceil(100);
    let shards = bytes.div_ceil(payload);
    let mut count = 1;
    while shards.div_ceil(count) + parity(shards.div_ceil(count)) > most {
        count += 1;
    }
    (0..count)
        .map(|i| shards * (i + 1) / count - shards * i / count)
        .map(|data| (data, parity(data)))
        .collect()
}

fn filled(shards: usize, bytes: usize) -> Vec<Vec<u8>> {
    let byte = |i: usize, j: usize| (i * 31 + j * 7 + i * j) as u8;
    (0..shards)
        .map(|i| (0..bytes).map(|j| byte(i, j)).collect())
        .collect()
}

/// GF(2^16) parity and repair of every block, each with as many shards lost as it has parity.
fn gf16<'a>(blocks: &[(usize, usize)], bytes: usize) -> [Work<'a>; 2] {
    let sets: Vec<_> = blocks
        .iter()
        .map(|&(data, parity)| (filled(data, bytes), vec![vec![0; bytes]; parity]))
        .collect();
    let (mut encode_sets, mut encoder) = (sets, None::<Gf16Encoder>);
    let gfni = gfni_active();
    let mut encode = move || {
        for (data, parity) in &mut encode_sets {
            let encoder = match &mut encoder {
                Some(encoder) => {
                    encoder
                        .reset(data.len(), parity.len(), bytes, gfni)
                        .unwrap();
                    encoder
                }
                slot => {
                    slot.insert(Gf16Encoder::new(data.len(), parity.len(), bytes, gfni).unwrap())
                }
            };
            for shard in data.iter() {
                encoder.add_original_shard(shard).unwrap();
            }
            let result = encoder.encode().unwrap();
            for (out, shard) in parity.iter_mut().zip(result.recovery_iter()) {
                out.copy_from_slice(shard);
            }
        }
    };
    encode();
    let mut repair_sets: Vec<_> = blocks
        .iter()
        .map(|&(data, parity)| {
            let shards = filled(data, bytes);
            let mut encoder = Gf16Encoder::new(data, parity, bytes, gfni).unwrap();
            for shard in &shards {
                encoder.add_original_shard(shard).unwrap();
            }
            let result = encoder.encode().unwrap();
            let recovery: Vec<Vec<u8>> = result.recovery_iter().map(<[u8]>::to_vec).collect();
            let mut have = vec![true; data];
            (0..parity).for_each(|i| have[i * data / parity] = false);
            (shards, recovery, have)
        })
        .collect();
    let mut decoder = Gf16Decoder::default();
    [
        Box::new(move || timed(1, &mut encode)),
        Box::new(move || {
            timed(1, || {
                for (data, recovery, have) in &mut repair_sets {
                    let parity: Vec<_> = recovery.iter().map(Vec::as_slice).enumerate().collect();
                    let mut data: Vec<&mut [u8]> = data.iter_mut().map(Vec::as_mut_slice).collect();
                    decoder
                        .reconstruct(parity.len(), &mut data, have, &parity)
                        .unwrap();
                }
            })
        }),
    ]
}

/// The same with the GF(2^8) code.
fn gf8<'a>(blocks: &[(usize, usize)], bytes: usize) -> [Work<'a>; 2] {
    let sets = || -> Vec<_> {
        blocks
            .iter()
            .map(|&(data, parity)| {
                let mut shards = filled(data, bytes);
                shards.resize(data + parity, vec![0; bytes]);
                cauchy_encode(&mut shards, data, parity).unwrap();
                (shards, data, parity)
            })
            .collect()
    };
    let (mut encode_sets, repair_sets) = (sets(), sets());
    let mut repair_sets: Vec<_> = repair_sets
        .into_iter()
        .map(|(shards, data, parity)| {
            let mut missing = vec![false; data + parity];
            (0..parity).for_each(|i| missing[i * data / parity] = true);
            (shards, missing, ReedSolomon::new(data, parity).unwrap())
        })
        .collect();
    [
        Box::new(move || {
            timed(1, || {
                for (shards, data, parity) in &mut encode_sets {
                    cauchy_encode(shards, *data, *parity).unwrap();
                }
            })
        }),
        Box::new(move || {
            timed(1, || {
                for (shards, missing, code) in &mut repair_sets {
                    code.decode(shards, missing, bytes).unwrap();
                }
            })
        }),
    ]
}

/// The same with the native protocol's code for that size.
fn native<'a>(blocks: &[(usize, usize)], bytes: usize) -> [Work<'a>; 2] {
    let (data, parity) = blocks[0];
    match code(data as u16, parity as u16) {
        Code::Gf8 => gf8(blocks, bytes),
        Code::Gf16 => gf16(blocks, bytes),
    }
}

/// Parity and repair of a full block on either side of the border.
fn border(size: usize) {
    let bytes = size - NATIVE;
    for blocks in [&[(231, 24)][..], &[(232, 24)], &[(116, 12), (116, 12)]] {
        let [make, fix] = race(native(blocks, bytes)).map(|ns| ns / 1000.0);
        let shape: Vec<_> = blocks.iter().map(|(a, b)| format!("{a}+{b}")).collect();
        let (data, parity) = blocks[0];
        let code = code(data as u16, parity as u16);
        println!("| {} | {code:?} | {make:.1} | {fix:.1} |", shape.join(", "));
    }
}

fn pictures(kib: usize, percent: usize, size: usize, packet: Packet) {
    let bytes = kib << 10;
    // GF(2^8) parity also covers the 16 bytes of the video header.
    let old = blocks(bytes, size - TODAY_GF8, percent, 255);
    let middle = blocks(bytes, size - TODAY_GF16, percent, 16_384);
    let new = blocks(bytes, size - NATIVE, percent, MAX_SHARDS.into());
    let [old_make, old_fix] = gf8(&old, size - TODAY_GF8 + 16);
    let [middle_make, middle_fix] = gf16(&middle, size - TODAY_GF16);
    let [new_make, new_fix] = native(&new, size - NATIVE);
    let fec = race([
        old_make,
        middle_make,
        new_make,
        old_fix,
        middle_fix,
        new_fix,
    ]);
    let [
        old_make,
        middle_make,
        new_make,
        old_fix,
        middle_fix,
        new_fix,
    ] = fec.map(|ns| ns / 1000.0);
    let sum = |blocks: &[(usize, usize)], data: bool| -> f64 {
        let count = |&(all, parity): &(usize, usize)| if data { all } else { all + parity };
        blocks.iter().map(count).sum::<usize>() as f64
    };
    // Everything is sealed. As many packets as there is parity were lost, so the rest is opened.
    let sends = |blocks, seal: f64, make| sum(blocks, false) * seal / 1000.0 + make;
    let takes = |blocks, open: f64, fix| sum(blocks, true) * open / 1000.0 + fix;
    println!(
        "| {kib} | {percent} | {old_make:.1} | {middle_make:.1} | {new_make:.1} | {old_fix:.1} | {middle_fix:.1} | {new_fix:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
        sends(&old, packet.seal_today, old_make),
        sends(&middle, packet.seal_today, middle_make),
        sends(&new, packet.seal, new_make),
        takes(&old, packet.open_today, old_fix),
        takes(&middle, packet.open_today, middle_fix),
        takes(&new, packet.open, new_fix),
    );
}

fn main() {
    println!("GFNI {}\n", gfni_active());
    println!("Nanoseconds per datagram; one: a number each, batch: {BATCH} at once\n");
    println!("| bytes | cipher | seal today | one | batch | open today | one | batch |");
    println!("|---|---|---|---|---|---|---|---|");
    let aes = packets(1200, MediaSuite::Aes128Gcm);
    let _ = packets(1200, MediaSuite::ChaCha20Poly1305);
    let _ = packets(1452, MediaSuite::Aes128Gcm);
    let _ = packets(1452, MediaSuite::ChaCha20Poly1305);
    println!("\nMicroseconds per picture in datagrams of 1,200 bytes, AES-128-GCM");
    println!("(today with GF(2^8), today with GF(2^16), native)\n");
    println!(
        "| KiB | parity % | parity 8 | 16 | native | repair 8 | 16 | native | seal + parity 8 | 16 | native | open + repair 8 | 16 | native |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for kib in [20, 100, 400] {
        for percent in [5, 10, 20] {
            pictures(kib, percent, 1200, aes);
        }
    }
    println!(
        "\nMicroseconds per picture around the border, as many shards lost as there is parity\n"
    );
    println!("| blocks | code | parity | repair |");
    println!("|---|---|---|---|");
    border(1200);
}
