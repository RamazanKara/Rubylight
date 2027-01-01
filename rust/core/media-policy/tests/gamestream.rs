//! Complete datagrams for deterministic GameStream frames and input decoder vectors.
#[path = "../../../../client/protocol/client/tests/gamestream/check.rs"]
mod snapshot;

use butterpollo_crypto::aead_media::MediaSuite;
use butterpollo_media_policy::packet::{
    AudioPacketizer, ControlCipher, FecScheme, FrameOptions, PacketSlab, VideoPacketizer,
};
use rubylight_wire::input;
use snapshot::check;
use std::fmt::Write;

fn packets(name: &str, packets: Vec<Vec<u8>>) {
    let mut trace = String::new();
    for (index, packet) in packets.iter().enumerate() {
        writeln!(trace, "packet {index} ({} bytes)", packet.len()).unwrap();
        for row in packet.chunks(32) {
            writeln!(trace, "{}", hex::encode(row)).unwrap();
        }
    }
    check(name, &trace);
}

#[test]
fn gamestream_video() {
    // Cross both the RTP wrap and a shard boundary. The last shard needs padding.
    let frame: Vec<_> = (0..435).map(|i| (i * 13 + 5) as u8).collect();
    for (name, scheme, key) in [
        ("video-gf8", FecScheme::Gf8, None),
        ("video-gf16", FecScheme::Gf16, None),
        ("video-encrypted", FecScheme::Gf8, Some([0x42; 16])),
        ("video-chacha", FecScheme::Gf16, Some([0x42; 16])),
    ] {
        let mut sender = VideoPacketizer {
            sequence: 65535,
            iv_counter: 19,
            frame: 0x123456,
            packet_size: 256,
            fec_percent: 50,
            min_fec: 2,
            key,
        };
        let options = if name == "video-chacha" {
            FrameOptions {
                extra_flags: 1,
                chacha_key: Some([0x43; 32]),
                capture_start_us: Some(123456789),
            }
        } else {
            FrameOptions::default()
        };
        let mut streaming = sender.clone();
        let mut data = Vec::new();
        let mut from_slabs = Vec::new();
        for (payload, idr, timestamp, latency, flags) in [
            (frame.as_slice(), true, 90000, 1234, options),
            (
                &frame[..67],
                false,
                91500,
                503,
                FrameOptions {
                    extra_flags: 0,
                    ..options
                },
            ),
        ] {
            data.extend(
                sender
                    .encode_scheme_with_options(
                        scheme, payload, idr, !idr, timestamp, latency, flags,
                    )
                    .unwrap(),
            );
            if scheme == FecScheme::Gf8 {
                // The streaming path finalizes RTP headers separately. Both paths
                // must match the same recording, including parity packet headers.
                let mut slab = PacketSlab::default();
                let (_, _, mut next) = streaming
                    .conventional_blocks_slab_with_options(
                        payload, idr, !idr, timestamp, latency, flags,
                    )
                    .unwrap();
                while next(&mut slab).unwrap() != 0 {
                    from_slabs.extend((0..slab.len()).map(|i| slab.packet(i).unwrap().to_vec()));
                }
            }
        }
        if scheme == FecScheme::Gf8 {
            packets(name, from_slabs);
        }
        packets(name, data);
    }
}

#[test]
fn gamestream_audio() {
    let key = [0x32; 16];
    let id = 0x12345678;
    for (name, mut sender) in [
        ("audio-clear", AudioPacketizer::new(key, id, false, 5)),
        ("audio-cbc", AudioPacketizer::new(key, id, true, 5)),
        (
            "audio-gcm",
            AudioPacketizer::with_aead(key, id, MediaSuite::Aes128Gcm, 5),
        ),
        (
            "audio-chacha",
            AudioPacketizer::with_aead(key, id, MediaSuite::ChaCha20Poly1305, 5),
        ),
    ] {
        let mut block = Vec::new();
        for n in 0..4 {
            block.extend(sender.encode(&[0x78, n, 0x80 + n, 0xff - n]).unwrap());
        }
        assert_eq!(block.len(), 6);
        packets(name, block);
    }
}

#[test]
fn gamestream_control() {
    for (name, cipher) in [
        ("control-v1", ControlCipher::new(&[0x42; 16], false)),
        ("control-v2", ControlCipher::new(&[0x42; 16], true)),
        ("control-chacha", ControlCipher::new_chacha20(&[0x43; 32])),
    ] {
        packets(
            name,
            vec![
                cipher
                    .seal(0x12345678, 0x010b, &[0, 0, 1, 0, 2, 0, 3, 0])
                    .unwrap(),
                cipher
                    .seal(0x12345679, 0x0109, &[0x80, 0x03, 0, 0x23])
                    .unwrap(),
            ],
        );
    }
}

#[test]
fn gamestream_input() {
    let mut trace = String::new();
    for wire in [
        "0000000a03000000014180020000",
        "0000000a04000000014180020000",
        "000000071700000041c3a9",
        "0000000e05000000012c00c8000007800438",
        "0000000806000000fffe0100",
        "0000000807000000fffe0100",
        "000000050800000003",
        "000000050900000003",
        "0000000a0a000000ff88ff880000",
        "00000006010000550078",
        "0000001e0c0000001a0002000500140003407ffe0080ff7f0100fffe000002400000",
        "0000000c0400005502010300fe010000",
        "000000080700005502035000",
        "000000200200005501000000030000000000003f0000803e0000003f0000000000000000",
        "0000002003000055010200000000003f0000803e0000003f000000000000000000000000",
        "000000050800000006",
        "0000000807000000",
        "0000000407000000",
        "00000004ffffffff",
    ] {
        let decoded = input::decode(&hex::decode(wire).unwrap());
        writeln!(trace, "{wire} -> {decoded:?}").unwrap();
    }
    check("input", &trace);
}
