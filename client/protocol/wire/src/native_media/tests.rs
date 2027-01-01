//! Both ends of sealed datagrams against each other, against forgers and against the byte vectors.

use super::*;
use crate::aead_media::MEDIA_REPLAY_WINDOW;
use proptest::prelude::*;
use rubylight_protocol::native::datagram::{Part, Side};

const SUITES: [MediaSuite; 2] = [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305];
const EXPORTED: [u8; 32] = [7; 32];

fn host() -> (Sealer, Opener) {
    let (sealer, _) = connection(&EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Host);
    let (_, opener) = connection(&EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Client);
    (sealer, opener)
}

/// A datagram of `len` bytes whose part is `fill`.
fn packet(fill: u8, len: usize) -> Vec<u8> {
    vec![fill; len]
}

fn sealed(sealer: &Sealer, fill: u8) -> Vec<u8> {
    let mut packet = packet(fill, 60);
    sealer.seal(&mut packet).unwrap();
    packet
}

/// Lets `sealer` go on at `next`.
fn skip_to(sealer: &Sealer, next: u64) {
    sealer.state().next = next;
}

/// Lets `opener` have opened `highest`.
fn heard(opener: &mut Opener, highest: u64) {
    opener.period = highest / MEDIA_KEY_PACKETS;
    opener.keys = [-1i64, 0, 1].map(|step| {
        let period = opener.period.checked_add_signed(step)?;
        Some(opener.direction.key(period))
    });
    opener.window.accept(highest);
}

#[test]
fn a_batch_arrives_in_any_order_and_once() {
    for suite in SUITES {
        let (sealer, _) = connection(&EXPORTED, suite, StreamRole::Client);
        let (_, mut opener) = connection(&EXPORTED, suite, StreamRole::Host);
        let mut packets = vec![0x55; 5 * 1200 - 700];
        let mut batch = sealer.claim(5).unwrap();
        batch.seal_all(&mut packets, 1200).unwrap();
        assert_eq!(batch.left(), 0);
        assert_eq!(batch.seal(&mut packet(0, 60)), Err(SealError::Used));
        let mut reversed: Vec<Vec<u8>> = packets.chunks(1200).rev().map(<[u8]>::to_vec).collect();
        for (i, packet) in reversed.iter_mut().enumerate() {
            let opened = opener.open(packet).unwrap();
            assert_eq!((opened.sequence, opened.moved), (4 - i as u64, false));
            assert!(opened.part.iter().all(|byte| *byte == 0x55));
        }
        let mut again = 0;
        opener.open_all(&mut packets, 1200, |opened| {
            assert_eq!(opened, Err(OpenError::Seen));
            again += 1;
        });
        assert_eq!(again, 5);
    }
}

#[test]
fn directions_and_connections_have_keys_and_ids_of_their_own() {
    let (host_seals, mut host_opens) =
        connection(&EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Host);
    let mut back = sealed(&host_seals, 1);
    assert_eq!(host_opens.open(&mut back), Err(OpenError::Connection));
    // With the right id as well.
    let mut back = sealed(&host_seals, 1);
    back[2..8].copy_from_slice(&host_opens.ids().next().unwrap());
    assert_eq!(host_opens.open(&mut back), Err(OpenError::Forged));
    let (_, mut other) = connection(&[8; 32], MediaSuite::Aes128Gcm, StreamRole::Client);
    assert_eq!(
        other.open(&mut sealed(&host_seals, 1)),
        Err(OpenError::Connection)
    );
    assert_ne!(bulk_binding(&EXPORTED), bulk_binding(&[8; 32]));
}

#[test]
fn a_forger_moves_nothing() {
    let (sealer, mut opener) = host();
    opener.open(&mut sealed(&sealer, 1)).unwrap();
    let honest = sealed(&sealer, 2);
    for at in 0..honest.len() {
        let mut forged = honest.clone();
        forged[at] ^= 1;
        let expected = match at {
            0 => OpenError::Form,
            2..8 => OpenError::Connection,
            // Number 1 becomes 0, then 257 and 65,537, and then it is past the next period.
            8 => OpenError::Seen,
            11..16 => OpenError::Ahead,
            _ => OpenError::Forged,
        };
        let opened = opener.open(&mut forged);
        assert_eq!(opened, Err(expected), "byte {at}");
    }
    // An id of a change that didn't happen, and a period that didn't come.
    let mut forged = honest.clone();
    forged[2..8].copy_from_slice(&opener.ids().nth(5).unwrap());
    assert_eq!(opener.open(&mut forged), Err(OpenError::Forged));
    let mut forged = honest.clone();
    forged[8..16].copy_from_slice(&(MEDIA_KEY_PACKETS + 5).to_le_bytes());
    assert_eq!(opener.open(&mut forged), Err(OpenError::Forged));
    assert_eq!(forged[16..44], [0; 28], "wiped");
    assert_eq!((opener.period, opener.counter), (0, 0));
    assert_eq!(opener.window.highest(), Some(0));
    assert!(opener.open(&mut honest.clone()).is_ok());
}

#[test]
fn the_window_forgets_what_is_too_old() {
    let (sealer, mut opener) = host();
    let (mut first, mut second) = (sealed(&sealer, 1), sealed(&sealer, 2));
    skip_to(&sealer, MEDIA_REPLAY_WINDOW);
    opener.open(&mut sealed(&sealer, 3)).unwrap();
    assert_eq!(opener.open(&mut first), Err(OpenError::Seen));
    assert!(opener.open(&mut second).is_ok());
}

#[test]
fn a_batch_goes_over_into_the_next_period() {
    let (sealer, mut opener) = host();
    let first = MEDIA_KEY_PACKETS - 2;
    skip_to(&sealer, first);
    let mut batch = sealer.claim(4).unwrap();
    let mut packets: Vec<Vec<u8>> = (0..4).map(|fill| packet(fill, 60)).collect();
    for packet in &mut packets {
        batch.seal(packet).unwrap();
    }
    packets.push(sealed(&sealer, 4));
    // The new period first: one key ahead is there already.
    for i in [3, 0, 2, 1, 4] {
        let opened = opener.open(&mut packets[i]).unwrap();
        assert_eq!(opened.sequence, first + i as u64);
        assert!(opened.part.iter().all(|byte| *byte == i as u8));
    }
    assert_eq!(opener.period, 1);
    // Two ahead isn't.
    skip_to(&sealer, 3 * MEDIA_KEY_PACKETS);
    assert_eq!(opener.open(&mut sealed(&sealer, 5)), Err(OpenError::Ahead));
}

#[test]
fn threads_share_a_batch_and_no_number_twice() {
    let (sealer, mut opener) = host();
    let mut whole = sealer.claim(100).unwrap();
    let parts = [whole.take(30), whole.take(50), whole.take(1000)];
    assert_eq!((whole.left(), parts[2].left()), (0, 20));
    let sealer = &sealer;
    let packets: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for mut part in parts {
            threads.push(scope.spawn(move || {
                let mut packets = Vec::new();
                while part.left() != 0 {
                    let mut packet = packet(1, 60);
                    part.seal(&mut packet).unwrap();
                    packets.push(packet);
                    packets.push(sealed(sealer, 2));
                }
                packets
            }));
        }
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    assert_eq!(packets.len(), 200);
    for mut packet in packets {
        opener.open(&mut packet).unwrap();
    }
    assert_eq!(opener.window.highest(), Some(199));
}

#[test]
fn numbers_end_before_the_last_and_with_the_connection() {
    let (sealer, mut opener) = host();
    skip_to(&sealer, u64::MAX - 3);
    heard(&mut opener, u64::MAX - 4);
    assert_eq!(sealer.claim(4).err(), Some(SealError::Stopped));
    let mut batch = sealer.claim(3).unwrap();
    for _ in 0..3 {
        let mut packet = packet(1, 60);
        let sequence = batch.seal(&mut packet).unwrap();
        assert!(sequence < u64::MAX);
        assert_eq!(opener.open(&mut packet).unwrap().sequence, sequence);
    }
    assert_eq!(sealer.seal(&mut packet(1, 60)), Err(SealError::Stopped));
    assert_eq!(sealer.claim(0).err(), Some(SealError::Stopped));

    let (sealer, mut opener) = host();
    let mut waiting = sealed(&sealer, 1);
    sealer.stop();
    sealer.stop();
    assert_eq!(sealer.seal(&mut packet(1, 60)), Err(SealError::Stopped));
    opener.stop();
    assert_eq!(opener.open(&mut waiting), Err(OpenError::Stopped));
    assert_eq!(opener.ids().count(), 0);
}

#[test]
fn a_change_of_address_takes_the_next_id() {
    let (sealer, mut opener) = host();
    let all: Vec<ConnectionId> = (0..30).map(|n| sealer.direction.id(n)).collect();
    assert!(opener.ids().eq(all[..9].iter().copied()));
    let old = (sealed(&sealer, 1), sealed(&sealer, 1));
    sealer.next_connection();
    let (mut lost, mut new) = (sealed(&sealer, 2), sealed(&sealer, 2));
    assert!(opener.open(&mut new).unwrap().moved);
    assert!(!opener.open(&mut lost).unwrap().moved, "only the first");
    assert!(opener.ids().eq(all[..10].iter().copied()));
    // What was under way with the old one still counts, and nothing goes back.
    let (mut first, mut second) = old;
    assert!(!opener.open(&mut first).unwrap().moved);
    // Eight changes of which nothing arrived.
    (0..8).for_each(|_| sealer.next_connection());
    assert!(opener.open(&mut sealed(&sealer, 3)).unwrap().moved);
    assert!(opener.ids().eq(all[8..18].iter().copied()));
    assert_eq!(opener.open(&mut second), Err(OpenError::Connection));
    (0..9).for_each(|_| sealer.next_connection());
    assert_eq!(
        opener.open(&mut sealed(&sealer, 4)),
        Err(OpenError::Connection)
    );
}

#[test]
fn sizes_are_checked_before_a_number_is_used() {
    let (sealer, mut opener) = host();
    for len in [0, MIN_DATAGRAM - 1, MAX_DATAGRAM + 1] {
        let mut packet = packet(1, len);
        assert_eq!(sealer.seal(&mut packet), Err(SealError::Size));
        assert_eq!(opener.open(&mut packet), Err(OpenError::Form));
        let mut batch = sealer.claim(0).unwrap();
        assert_eq!(batch.seal_all(&mut packet, len), Err(SealError::Size));
    }
    opener.open_all(&mut [0; 60], 0, |opened| {
        assert_eq!(opened, Err(OpenError::Form));
    });
    for len in [MIN_DATAGRAM, MAX_DATAGRAM] {
        let mut packet = packet(1, len);
        assert_eq!(
            sealer.seal(&mut packet).unwrap(),
            u64::from(len != MIN_DATAGRAM)
        );
        assert!(opener.open(&mut packet).is_ok());
    }
}

/// Blocks of `name` and `key value` lines, as in the other vector files.
fn vectors() -> Vec<std::collections::HashMap<&'static str, &'static str>> {
    include_str!("../../../core/tests/native/sealed.txt")
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines().filter(|line| !line.starts_with('#'));
            let name = lines.next()?;
            let fields = lines.map(|line| line.split_once(' ').unwrap());
            Some(fields.chain([("name", name)]).collect())
        })
        .collect()
}

fn hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2));
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

#[test]
fn the_vectors_hold() {
    let array = |text: &str| -> [u8; 32] { hex(text).try_into().unwrap() };
    let mut sealed = 0;
    for vector in vectors() {
        let name = vector["name"];
        let expected = hex(vector["hex"]);
        match name {
            "exporter-context" => {
                let nonce = hex(vector["nonce"]).try_into().unwrap();
                let (client, host) = (array(vector["client"]), array(vector["host"]));
                let context = exporter_context(vector["alpn"].as_bytes(), &client, &host, &nonce);
                assert_eq!(context, expected);
                assert_eq!(vector["label"].as_bytes(), EXPORTER_LABEL);
                continue;
            }
            "bulk-binding" => {
                assert_eq!(bulk_binding(&array(vector["exported"])), expected[..]);
                continue;
            }
            _ => {}
        }
        let suite = match vector["cipher"] {
            "aes-128-gcm" => MediaSuite::Aes128Gcm,
            "chacha20-poly1305" => MediaSuite::ChaCha20Poly1305,
            other => panic!("{other}"),
        };
        let (from, to, side) = match vector["from"] {
            "host" => (StreamRole::Host, StreamRole::Client, Side::Host),
            "client" => (StreamRole::Client, StreamRole::Host, Side::Client),
            other => panic!("{other}"),
        };
        let exported = array(vector["exported"]);
        let (sealer, _) = connection(&exported, suite, from);
        let (_, mut opener) = connection(&exported, suite, to);
        let sequence: u64 = vector["sequence"].parse().unwrap();
        skip_to(&sealer, sequence);
        let moves: u64 = vector["moves"].parse().unwrap();
        (0..moves).for_each(|_| sealer.next_connection());
        if let Some(before) = sequence.checked_sub(1) {
            heard(&mut opener, before);
        }
        let part = hex(vector["part"]);
        let mut packet = packet(0, HEADER_BYTES);
        packet.extend_from_slice(&part);
        packet.extend_from_slice(&[0; TAG_LEN]);
        assert_eq!(sealer.seal(&mut packet), Ok(sequence), "{name}");
        assert_eq!(packet, expected, "{name}");
        let opened = opener.open(&mut packet).unwrap();
        assert_eq!((opened.sequence, opened.moved), (sequence, moves != 0));
        assert_eq!(opened.part, part, "{name}");
        assert!(Part::decode(opened.part, side).is_some(), "{name}");
        sealed += 1;
    }
    assert!(sealed >= 4);
}

proptest! {
    /// Anything a stranger sends is dropped and changes nothing, and what a sender sealed comes
    /// out as it went in.
    #[test]
    fn a_stranger_never_gets_in(
        mut bytes in proptest::collection::vec(any::<u8>(), 0..200),
        like_ours in any::<bool>(),
        id in 0usize..12,
        sequence in prop_oneof![0u64..4, any::<u64>()],
        part in proptest::collection::vec(any::<u8>(), 6..200),
    ) {
        let (sealer, mut opener) = host();
        opener.open(&mut sealed(&sealer, 1)).unwrap();
        if like_ours && bytes.len() >= HEADER_BYTES {
            bytes[0] = 0xA8;
            if let Some(id) = opener.ids().nth(id) {
                bytes[2..8].copy_from_slice(&id);
            }
            bytes[8..16].copy_from_slice(&sequence.to_le_bytes());
        }
        prop_assert!(opener.open(&mut bytes).is_err());
        prop_assert_eq!((opener.window.highest(), opener.period, opener.counter), (Some(0), 0, 0));

        let mut packet = vec![0; HEADER_BYTES];
        packet.extend_from_slice(&part);
        packet.extend_from_slice(&[0; TAG_LEN]);
        sealer.seal(&mut packet).unwrap();
        let opened = opener.open(&mut packet).unwrap();
        prop_assert_eq!(&opened.part[..], &part[..]);
        // A sender that is proven may still send nonsense.
        let _ = Part::decode(opened.part, Side::Host);
        let _ = Part::decode(opened.part, Side::Client);
    }
}
