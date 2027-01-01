//! Both ends of sealed datagrams against each other, against forgers and against the byte vectors.

use super::*;
use crate::aead_media::MEDIA_REPLAY_WINDOW;
use proptest::prelude::*;
use rubylight_protocol::native::datagram::{Part, Side};

const SUITES: [MediaSuite; 2] = [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305];
const EXPORTED: [u8; 32] = [7; 32];

fn end(exported: [u8; 32], suite: MediaSuite, role: StreamRole) -> (Sealer, Opener) {
    connection(Zeroizing::new(exported), suite, role)
}

/// What the PC seals with and Nightjar opens with.
fn line(suite: MediaSuite) -> (Sealer, Opener) {
    let (sealer, _) = end(EXPORTED, suite, StreamRole::Host);
    let (_, opener) = end(EXPORTED, suite, StreamRole::Client);
    (sealer, opener)
}

fn host() -> (Sealer, Opener) {
    line(MediaSuite::Aes128Gcm)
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

/// Gives `packet` the opener's id number `at` and the sequence `sequence`, without its key.
fn claims(packet: &mut [u8], opener: &Opener, at: usize, sequence: u64) {
    let name = opener.names[at];
    packet[2..8].copy_from_slice(&name.id);
    packet[8..16].copy_from_slice(&sequence.wrapping_add(name.offset).to_le_bytes());
}

fn id_of(packet: &[u8]) -> ConnectionId {
    packet[2..8].try_into().unwrap()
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
        let (sealer, _) = end(EXPORTED, suite, StreamRole::Client);
        let (_, mut opener) = end(EXPORTED, suite, StreamRole::Host);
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
    let (host_seals, mut host_opens) = end(EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Host);
    let mut back = sealed(&host_seals, 1);
    assert_eq!(host_opens.open(&mut back), Err(OpenError::Connection));
    // With the right id as well.
    let mut back = sealed(&host_seals, 1);
    claims(&mut back, &host_opens, 0, 1);
    assert_eq!(host_opens.open(&mut back), Err(OpenError::Forged));
    let (_, mut other) = end([8; 32], MediaSuite::Aes128Gcm, StreamRole::Client);
    assert_eq!(
        other.open(&mut sealed(&host_seals, 1)),
        Err(OpenError::Connection)
    );
    assert_ne!(bulk_binding(&EXPORTED), bulk_binding(&[8; 32]));
}

#[test]
fn ciphers_derive_independent_keys_ivs_and_ids() {
    let secrets = SUITES.map(|suite| {
        let (sealer, _) = end(EXPORTED, suite, StreamRole::Host);
        let state = sealer.state();
        *state.direction.secret
    });
    assert_ne!(secrets[0], secrets[1]);
    // With the same secret the shorter key would be the start of the longer one.
    let key = |secret: &[u8; 32]| {
        let mut key = [0; 16];
        hkdf_expand_sha256(secret, &[b"rl key", &[0; 8]], &mut key);
        key
    };
    assert_ne!(key(&secrets[0]), key(&secrets[1]));
    let [(aes, mut aes_opens), (chacha, mut chacha_opens)] = SUITES.map(line);
    let ivs = [&aes, &chacha].map(|sealer| {
        let key = sealer.state().key.clone().unwrap();
        *key.iv
    });
    assert_ne!(ivs[0], ivs[1]);
    assert!(
        aes_opens
            .ids()
            .all(|id| chacha_opens.ids().all(|other| id != other))
    );
    for (sealer, opener) in [(&aes, &mut chacha_opens), (&chacha, &mut aes_opens)] {
        let mut other = sealed(sealer, 1);
        assert_eq!(opener.open(&mut other), Err(OpenError::Connection));
        let mut other = sealed(sealer, 1);
        claims(&mut other, opener, 0, 1);
        assert_eq!(opener.open(&mut other), Err(OpenError::Forged));
    }
}

#[test]
fn exporter_context_binds_every_field() {
    let good = Handshake {
        client_leaf: b"client",
        host_leaf: b"host",
        resumed: false,
        admitted: true,
        suite: MediaSuite::Aes128Gcm,
        nonce: &[3; 16],
    };
    let context = good.exporter_context().unwrap();
    assert_eq!(context.len(), 2 + ALPN.len() + 32 + 32 + 16 + 1);
    let others = [
        Handshake {
            client_leaf: b"clienu",
            ..good
        },
        Handshake {
            host_leaf: b"hosu",
            ..good
        },
        Handshake {
            client_leaf: b"host",
            host_leaf: b"client",
            ..good
        },
        Handshake {
            nonce: &[2; 16],
            ..good
        },
        Handshake {
            suite: MediaSuite::ChaCha20Poly1305,
            ..good
        },
    ]
    .map(|handshake| handshake.exporter_context().unwrap());
    for (i, other) in others.iter().enumerate() {
        assert_ne!(*other, context, "{i}");
        assert!(!others[..i].contains(other), "{i}");
    }
    // Another protocol, and one whose name ends where the next field begins.
    let context = |alpn: &[u8]| crate::spake2::exporter_context(alpn, &[b'b'; 32], &[1; 32]);
    let alpns: [&[u8]; 5] = [ALPN, b"rubylight-work/2", b"", b"a", b"ab"];
    for (i, alpn) in alpns.iter().enumerate() {
        assert!(
            alpns[..i]
                .iter()
                .all(|other| context(other) != context(alpn))
        );
    }
    // Who proved nothing, or isn't known, gets no keys.
    for bad in [
        Handshake {
            client_leaf: b"",
            ..good
        },
        Handshake {
            host_leaf: b"",
            ..good
        },
        Handshake {
            resumed: true,
            ..good
        },
        Handshake {
            admitted: false,
            ..good
        },
    ] {
        assert_eq!(bad.exporter_context(), None);
    }
}

#[test]
fn the_client_orders_the_ciphers() {
    let (aes, chacha) = (MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305);
    for (ciphers, fastest, expected) in [
        (3, 1, Some(aes)),
        (3, 2, Some(chacha)),
        // The PC takes no ChaCha20, or the client named one it hasn't or that is unknown.
        (1, 2, Some(aes)),
        (2, 1, Some(chacha)),
        (3, 4, Some(aes)),
        (7, 4, Some(aes)),
        (4, 4, None),
        (0, 1, None),
    ] {
        assert_eq!(choose(ciphers, fastest), expected, "{ciphers} {fastest}");
    }
    let (all, fastest) = ciphers();
    assert_eq!(all, 3);
    let chosen = choose(all, fastest);
    assert_eq!(chosen == Some(chacha), current_target_prefers_chacha20());
    assert!(!cfg!(target_arch = "arm") || chosen == Some(chacha));
}

#[test]
fn a_forger_moves_nothing() {
    for suite in SUITES {
        let (sealer, mut opener) = line(suite);
        opener.open(&mut sealed(&sealer, 1)).unwrap();
        let honest = sealed(&sealer, 2);
        for at in 0..honest.len() {
            let mut forged = honest.clone();
            forged[at] ^= 1;
            let opened = opener.open(&mut forged);
            match at {
                0 => assert_eq!(opened, Err(OpenError::Form)),
                2..8 => assert_eq!(opened, Err(OpenError::Connection)),
                // The number is another one, and by chance even one that may come.
                8..16 => assert!(opened.is_err()),
                _ => {
                    assert_eq!(opened, Err(OpenError::Forged), "byte {at}");
                    assert_eq!(forged[16..44], [0; 28], "wiped");
                }
            }
        }
        // Numbers that were seen, that may come, and that are too far ahead; then an id of a
        // change that didn't happen.
        for (at, sequence, expected) in [
            (0, 0, OpenError::Seen),
            (0, 2, OpenError::Forged),
            (0, MEDIA_KEY_PACKETS + 5, OpenError::Forged),
            (0, 2 * MEDIA_KEY_PACKETS, OpenError::Ahead),
            (0, u64::MAX, OpenError::Ahead),
            (5, 1, OpenError::Forged),
        ] {
            let mut forged = honest.clone();
            claims(&mut forged, &opener, at, sequence);
            assert_eq!(opener.open(&mut forged), Err(expected), "{at} {sequence}");
        }
        assert_eq!((opener.period, opener.counter), (0, 0));
        assert_eq!(opener.window.highest(), Some(0));
        assert!(opener.open(&mut honest.clone()).is_ok());
    }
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
fn long_loss_across_period_and_first_packet_in_period_one() {
    let (sealer, mut opener) = host();
    let sealed_at = |sequence| {
        skip_to(&sealer, sequence);
        sealed(&sealer, 1)
    };
    let (mut first, mut late) = (sealed_at(0), sealed_at(MEDIA_KEY_PACKETS - 1));
    // Nothing of the first period arrived before the second began.
    let mut second = sealed_at(MEDIA_KEY_PACKETS);
    let opened = opener.open(&mut second).unwrap();
    assert_eq!(opened.sequence, MEDIA_KEY_PACKETS);
    assert_eq!(opener.period, 1);
    assert!(opener.open(&mut late).is_ok());
    assert_eq!(opener.open(&mut first), Err(OpenError::Seen));
    // More than the window is lost, on into the third, and the first one's key is gone.
    let far = 2 * MEDIA_KEY_PACKETS + MEDIA_REPLAY_WINDOW + 7;
    let mut unseen = sealed_at(MEDIA_KEY_PACKETS - 2);
    assert!(opener.open(&mut sealed_at(far)).is_ok());
    assert_eq!(opener.open(&mut unseen), Err(OpenError::Seen));
    assert!(
        opener
            .open(&mut sealed_at(far - MEDIA_REPLAY_WINDOW + 1))
            .is_ok()
    );
    // The number that is never sealed.
    heard(&mut opener, u64::MAX - 1);
    let mut forged = sealed_at(5);
    claims(&mut forged, &opener, 0, u64::MAX);
    assert_eq!(opener.open(&mut forged), Err(OpenError::Forged));
    assert_eq!(opener.window.highest(), Some(u64::MAX - 1));
}

#[test]
fn partial_seal_all_dropped_batch_and_take_across_period() {
    let (sealer, mut opener) = host();
    // A last packet that is too short, and more packets than numbers.
    let mut batch = sealer.claim(4).unwrap();
    let mut packets = packet(1, 3 * 60 + MIN_DATAGRAM - 1);
    assert_eq!(batch.seal_all(&mut packets, 60), Err(SealError::Size));
    assert_eq!(batch.left(), 1);
    let mut more = packet(1, 2 * 60);
    assert_eq!(batch.seal_all(&mut more, 60), Err(SealError::Used));
    packets.truncate(3 * 60);
    packets.extend_from_slice(&more[..60]);
    let mut sequences = Vec::new();
    opener.open_all(&mut packets, 60, |opened| {
        sequences.push(opened.unwrap().sequence);
    });
    assert_eq!(sequences, [0, 1, 2, 3]);
    // The numbers of a batch that is dropped are gone.
    let mut dropped = sealer.claim(10).unwrap();
    dropped.seal(&mut packet(1, 60)).unwrap();
    drop(dropped);
    let mut next = sealed(&sealer, 1);
    assert_eq!(opener.open(&mut next).unwrap().sequence, 14);

    // Two threads share a batch that goes over into the next period, and the connection ends.
    let first = MEDIA_KEY_PACKETS - 2;
    skip_to(&sealer, first);
    heard(&mut opener, first - 1);
    let mut back = sealer.claim(4).unwrap();
    let front = back.take(3);
    sealer.stop();
    assert_eq!(sealer.claim(1).err(), Some(SealError::Stopped));
    let seal = |mut batch: Batch| {
        let mut packets = Vec::new();
        while batch.left() != 0 {
            let mut packet = packet(1, 60);
            batch.seal(&mut packet).unwrap();
            packets.push(packet);
        }
        packets
    };
    let packets = std::thread::scope(|scope| {
        let threads = [front, back].map(|batch| scope.spawn(|| seal(batch)));
        threads.map(|thread| thread.join().unwrap()).concat()
    });
    for (i, mut packet) in packets.into_iter().enumerate() {
        let opened = opener.open(&mut packet).unwrap();
        assert_eq!(opened.sequence, first + i as u64);
    }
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
fn stop_wipes_secrets_and_drops_keys() {
    let (sealer, mut opener) = host();
    let key = sealer.state().key.clone().unwrap();
    let batch = sealer.claim(1).unwrap();
    sealer.stop();
    {
        let state = sealer.state();
        assert_eq!(*state.direction.secret, [0; 32]);
        assert!(state.key.is_none());
        assert_eq!(state.name, Name::default());
    }
    assert_eq!(sealer.commit(1), Err(SealError::Stopped));
    assert_eq!(sealer.claim_ahead(1, 1).err(), Some(SealError::Stopped));
    assert_eq!(sealer.state().name, Name::default());
    // The batch under way was the last that had the key.
    drop(batch);
    assert_eq!(Arc::strong_count(&key), 1);
    opener.stop();
    assert_eq!(*opener.direction.secret, [0; 32]);
    assert!(opener.keys.iter().all(Option::is_none));
    // Dropped ones wipe by their types.
    let _: &Zeroizing<[u8; 12]> = &key.iv;
    let _: &Zeroizing<[u8; 32]> = &opener.direction.secret;
}

#[test]
fn a_change_of_address_takes_the_next_id() {
    let (sealer, mut opener) = host();
    let all: Vec<ConnectionId> = {
        let state = sealer.state();
        (0..40).map(|n| state.direction.name(n).id).collect()
    };
    assert!(opener.ids().eq(all[..9].iter().copied()));
    let old = (sealed(&sealer, 1), sealed(&sealer, 1));
    sealer.commit(1).unwrap();
    let (mut lost, mut new) = (sealed(&sealer, 2), sealed(&sealer, 2));
    assert!(opener.open(&mut new).unwrap().moved);
    assert!(!opener.open(&mut lost).unwrap().moved, "only the first");
    assert!(opener.ids().eq(all[..10].iter().copied()));
    // What was under way with the old one still counts, by its own offset, and nothing goes back.
    let (mut first, mut second) = old;
    let opened = opener.open(&mut first).unwrap();
    assert_eq!((opened.sequence, opened.moved), (0, false));
    // Eight changes of which nothing arrived.
    (0..8).for_each(|_| sealer.commit(1).unwrap());
    assert!(opener.open(&mut sealed(&sealer, 3)).unwrap().moved);
    assert!(opener.ids().eq(all[6..18].iter().copied()));
    assert_eq!(opener.open(&mut second), Err(OpenError::Connection));
    (0..9).for_each(|_| sealer.commit(1).unwrap());
    assert_eq!(
        opener.open(&mut sealed(&sealer, 4)),
        Err(OpenError::Connection)
    );
}

#[test]
fn candidate_path_uses_next_id_while_old_path_continues() {
    let (sealer, mut opener) = host();
    let (mut old, mut new) = (Vec::new(), vec![Vec::new(); CANDIDATES]);
    // Three addresses are tried, media stays, and then it moves to the last.
    for ahead in 1..=CANDIDATES as u8 {
        for _ in 0..2 {
            old.push(sealed(&sealer, 0));
            let mut check = packet(ahead, 60);
            let mut batch = sealer.claim_ahead(ahead, 1).unwrap();
            batch.seal(&mut check).unwrap();
            new[usize::from(ahead) - 1].push(check);
        }
    }
    sealer.commit(3).unwrap();
    new[2].push(sealed(&sealer, 3));
    let ids: Vec<ConnectionId> = old.iter().map(|packet| id_of(packet)).collect();
    assert!(ids.iter().all(|id| *id == ids[0]));
    for (i, path) in new.iter().enumerate() {
        let id = id_of(&path[0]);
        assert!(path.iter().all(|packet| id_of(packet) == id));
        assert!(!ids.contains(&id));
        assert!(new[..i].iter().all(|other| id_of(&other[0]) != id));
    }
    // All of it arrives, the last address first.
    let mut sequences = Vec::new();
    for packet in new.iter_mut().rev().flatten().chain(&mut old) {
        sequences.push(opener.open(packet).unwrap().sequence);
    }
    sequences.sort_unstable();
    assert!(sequences.into_iter().eq(0..13));
    for ahead in [0, CANDIDATES as u8 + 1] {
        assert_eq!(sealer.claim_ahead(ahead, 1).err(), Some(SealError::Ahead));
        assert_eq!(sealer.commit(ahead), Err(SealError::Ahead));
    }
}

#[test]
fn a_change_of_address_hides_the_count() {
    for suite in SUITES {
        let (sealer, mut opener) = line(suite);
        let shown = |packet: &[u8]| u64::from_le_bytes(packet[8..16].try_into().unwrap());
        let mut all = Vec::new();
        for _ in 0..20 {
            let (mut one, mut two) = (sealed(&sealer, 1), sealed(&sealer, 1));
            let (first, second) = (shown(&one), shown(&two));
            // On one address it still counts.
            assert_eq!(second.wrapping_sub(first), 1);
            all.push(first);
            sealer.commit(1).unwrap();
            let sequence = opener.open(&mut one).unwrap().sequence;
            assert_eq!(opener.open(&mut two).unwrap().sequence, sequence + 1);
        }
        for (i, first) in all.iter().enumerate() {
            let near = |other: &u64| first.abs_diff(*other) < 1 << 32;
            assert!(!near(&0) && !all[..i].iter().any(near));
        }
    }
}

#[test]
fn the_newest_of_two_equal_ids_counts() {
    let (sealer, mut opener) = host();
    sealer.commit(1).unwrap();
    let mut moved = sealed(&sealer, 1);
    opener.names[0].id = opener.names[1].id;
    assert!(opener.open(&mut moved).unwrap().moved);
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

#[path = "../../../core/tests/native/vectors.rs"]
mod vectors;
use vectors::{hex, vectors};

#[test]
fn the_vectors_hold() {
    let mut sealed = 0;
    for vector in vectors(include_str!("../../../core/tests/native/sealed.txt")) {
        let (name, expected) = (vector.name, vector.bytes);
        let vector = vector.fields;
        if name == "bulk-binding" {
            let exported = hex(vector["exported"]).try_into().unwrap();
            assert_eq!(bulk_binding(&exported)[..], expected);
            continue;
        }
        let suite = match vector["cipher"] {
            "aes-128-gcm" => MediaSuite::Aes128Gcm,
            "chacha20-poly1305" => MediaSuite::ChaCha20Poly1305,
            other => panic!("{other}"),
        };
        if name.starts_with("exporter-context") {
            let handshake = Handshake {
                client_leaf: &hex(vector["client_leaf"]),
                host_leaf: &hex(vector["host_leaf"]),
                resumed: false,
                admitted: true,
                suite,
                nonce: &hex(vector["nonce"]).try_into().unwrap(),
            };
            assert_eq!(handshake.exporter_context(), Some(expected), "{name}");
            assert_eq!(vector["label"].as_bytes(), EXPORTER_LABEL);
            assert_eq!(vector["alpn"].as_bytes(), ALPN);
            continue;
        }
        let (from, to, side) = match vector["from"] {
            "host" => (StreamRole::Host, StreamRole::Client, Side::Host),
            "client" => (StreamRole::Client, StreamRole::Host, Side::Client),
            other => panic!("{other}"),
        };
        let exported = hex(vector["exported"]).try_into().unwrap();
        let (sealer, _) = end(exported, suite, from);
        let (_, mut opener) = end(exported, suite, to);
        if name.starts_with("names-") {
            let state = sealer.state();
            let names = (0..10).map(|n| state.direction.name(n));
            let names = names.flat_map(|name| [&name.id[..], &name.offset.to_le_bytes()].concat());
            assert!(names.eq(expected), "{name}");
            continue;
        }
        let sequence: u64 = vector["sequence"].parse().unwrap();
        skip_to(&sealer, sequence);
        let moves: u64 = vector["moves"].parse().unwrap();
        (0..moves).for_each(|_| sealer.commit(1).unwrap());
        // The others were heard of before: nine are more than a receiver looks ahead.
        for _ in 1..moves {
            assert!(opener.advance(opener.names.len() - IDS_AHEAD));
        }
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
    assert_eq!(sealed, 8);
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
