//! Both ends of sealed datagrams against each other, against forgers and against the byte vectors.

use super::*;
use crate::aead_media::MEDIA_REPLAY_WINDOW;
use proptest::prelude::*;
use rubylight_protocol::native::ALPN;
use rubylight_protocol::native::datagram::{Part, Side};

const SUITES: [MediaSuite; 2] = [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305];
const EXPORTED: [u8; 32] = [7; 32];

fn address(port: u16) -> SocketAddr {
    ([127, 0, 0, 1], port).into()
}

fn end(exported: [u8; 32], suite: MediaSuite, role: StreamRole) -> (Sealer, Opener) {
    connection(Zeroizing::new(exported), suite, role, address(0))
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
    let name = &opener.names[at];
    packet[2..8].copy_from_slice(&name.id);
    packet[8..16].copy_from_slice(&sequence.wrapping_add(name.offset).to_le_bytes());
}

fn id_of(packet: &[u8]) -> ConnectionId {
    packet[2..8].try_into().unwrap()
}

/// Everything moves to a new address.
fn moves(sealer: &Sealer) {
    sealer
        .commit(sealer.candidate(address(1)).unwrap())
        .unwrap();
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
        alpn: ALPN,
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
    let long = [b'a'; 255];
    let alpns: [&[u8]; 5] = [ALPN, b"rubylight-work/2", b"a", b"ab", &long];
    let contexts = alpns.map(|alpn| Handshake { alpn, ..good }.exporter_context().unwrap());
    for (i, context) in contexts.iter().enumerate() {
        assert!(!contexts[..i].contains(context));
    }
    // Who proved nothing, or isn't known, gets no keys.
    for bad in [
        Handshake { alpn: b"", ..good },
        Handshake {
            alpn: &[b'a'; 256],
            ..good
        },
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
    let candidate = sealer.candidate(address(1)).unwrap();
    sealer.stop();
    {
        let state = sealer.state();
        assert_eq!(*state.direction.secret, [0; 32]);
        assert!(state.key.is_none());
        assert_eq!((state.name.id, state.name.offset), ([0; 6], 0));
    }
    assert_eq!(sealer.candidate(address(1)).err(), Some(SealError::Stopped));
    let claimed = sealer.claim_for(&candidate, 1);
    assert_eq!(claimed.err(), Some(SealError::Stopped));
    assert_eq!(sealer.commit(candidate), Err(SealError::Stopped));
    assert_eq!(sealer.state().name.offset, 0);
    // The batch under way was the last that had the key.
    drop(batch);
    assert_eq!(Arc::strong_count(&key), 1);
    opener.stop();
    assert_eq!(*opener.direction.secret, [0; 32]);
    assert!(opener.keys.iter().all(Option::is_none));
    // Dropped ones wipe by their types.
    let _: &Zeroizing<[u8; 12]> = &key.iv;
    let _: &Zeroizing<[u8; 32]> = &opener.direction.secret;
    const { assert!(std::mem::needs_drop::<Name>()) };
    let mut name = opener.direction.name(1);
    name.wipe();
    assert_eq!((name.id, name.offset), ([0; 6], 0));
}

#[test]
fn a_change_of_address_takes_the_next_id() {
    let (sealer, mut opener) = host();
    let all: Vec<ConnectionId> = {
        let state = sealer.state();
        (0..60).map(|n| state.direction.name(n).id).collect()
    };
    assert!(opener.ids().eq(all[..=IDS_AHEAD].iter().copied()));
    let old = (sealed(&sealer, 1), sealed(&sealer, 1));
    moves(&sealer);
    let (mut lost, mut new) = (sealed(&sealer, 2), sealed(&sealer, 2));
    assert!(opener.open(&mut new).unwrap().moved);
    assert!(!opener.open(&mut lost).unwrap().moved, "only the first");
    assert!(opener.ids().eq(all[..=IDS_AHEAD + 1].iter().copied()));
    // What was under way with the old one still counts, by its own offset, and nothing goes back.
    let (mut first, mut second) = old;
    let opened = opener.open(&mut first).unwrap();
    assert_eq!((opened.sequence, opened.moved), (0, false));
    // IDS_AHEAD changes of which nothing arrived still open and keep counter 0 within IDS_BEHIND.
    (0..IDS_AHEAD).for_each(|_| moves(&sealer));
    assert!(opener.open(&mut sealed(&sealer, 3)).unwrap().moved);
    assert!(
        opener
            .ids()
            .eq(all[1 + IDS_AHEAD - IDS_BEHIND..=1 + 2 * IDS_AHEAD]
                .iter()
                .copied())
    );
    // One more move pushes counter 0 past IDS_BEHIND.
    moves(&sealer);
    assert!(opener.open(&mut sealed(&sealer, 3)).unwrap().moved);
    assert_eq!(opener.open(&mut second), Err(OpenError::Connection));
    (0..=IDS_AHEAD).for_each(|_| moves(&sealer));
    assert_eq!(
        opener.open(&mut sealed(&sealer, 4)),
        Err(OpenError::Connection)
    );
}

/// A packet for an address that is tried.
fn tries(sealer: &Sealer, candidate: &Candidate) -> Vec<u8> {
    let mut check = packet(7, 60);
    let mut batch = sealer.claim_for(candidate, 1).unwrap();
    batch.seal(&mut check).unwrap();
    check
}

#[test]
fn candidate_path_uses_next_id_while_old_path_continues() {
    let (sealer, mut opener) = host();
    // Two addresses are tried, media stays, and then it moves to the first.
    let mut old = vec![sealed(&sealer, 0)];
    let [first, second] = [1, 2].map(|port| sealer.candidate(address(port)).unwrap());
    let mut to_first = vec![tries(&sealer, &first)];
    let mut to_second = vec![tries(&sealer, &second)];
    old.push(sealed(&sealer, 0));
    to_second.push(tries(&sealer, &second));
    sealer.commit(first).unwrap();
    to_first.push(sealed(&sealer, 3));
    // The second one's id is spent, though it is the next after the current one.
    let third = sealer.candidate(address(3)).unwrap();
    let mut to_third = vec![tries(&sealer, &third)];
    sealer.commit(third).unwrap();
    to_third.push(sealed(&sealer, 3));
    assert_eq!(sealer.commit(second), Ok(()), "late, and still open");

    let paths = [&old, &to_first, &to_second, &to_third];
    let ids = paths.map(|path| id_of(&path[0]));
    for (i, path) in paths.iter().enumerate() {
        assert!(path.iter().all(|packet| id_of(packet) == ids[i]));
        assert!(!ids[..i].contains(&ids[i]));
    }
    // All of it arrives, the last address first.
    let mut sequences = Vec::new();
    for mut packet in [to_third, to_second, to_first, old].concat() {
        sequences.push(opener.open(&mut packet).unwrap().sequence);
    }
    sequences.sort_unstable();
    assert!(sequences.into_iter().eq(0..8));
}

#[test]
fn one_more_candidate_ends_the_oldest() {
    let (sealer, _) = host();
    let open: Vec<Candidate> = (0..6)
        .map(|_| sealer.candidate(address(1)).unwrap())
        .collect();
    for (n, candidate) in open.iter().enumerate() {
        let claimed = sealer.claim_for(candidate, 1).err();
        assert_eq!(claimed, (n < 4).then_some(SealError::Ended), "{n}");
    }
    let mut open = open.into_iter();
    assert_eq!(sealer.commit(open.next().unwrap()), Err(SealError::Ended));
    assert_eq!(sealer.commit(open.next_back().unwrap()), Ok(()));
}

/// Each address fails by its time while the current one goes on, at 10 % loss and with packets up
/// to 40 places late. No id is on two addresses, and nothing the current one sent is refused.
#[test]
fn ten_failed_candidates_leave_the_current_address_alone() {
    for (seed, together) in (0..200).flat_map(|seed| [(seed, false), (seed, true)]) {
        let (sealer, mut opener) = host();
        let mut random = (seed + 1_u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut below = |n: u64| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random % n
        };
        // When it arrives, where it was sent, and the packet.
        let mut under_way: Vec<(u64, usize, Vec<u8>)> = Vec::new();
        let mut addresses = std::collections::HashMap::new();
        let mut open: Vec<(usize, Candidate)> = Vec::new();
        let (mut current, mut tried, mut arrived) = (0, 0, 0);
        let (time, fresh) = if together { (200, 2) } else { (100, 1) };
        for now in 0..1_300 {
            if now % time == 0 && now <= 1_000 {
                if now == 1_000 {
                    // The last one was proven.
                    let (address, candidate) = open.pop().unwrap();
                    sealer.commit(candidate).unwrap();
                    current = address;
                }
                open.clear();
                for _ in 0..if now < 1_000 { fresh } else { 0 } {
                    tried += 1;
                    open.push((tried, sealer.candidate(address(tried as u16)).unwrap()));
                }
            }
            let mut sent = vec![(current, sealed(&sealer, 1))];
            if now % 5 == 0 {
                let checks = open
                    .iter()
                    .map(|(at, candidate)| (*at, tries(&sealer, candidate)));
                sent.extend(checks);
            }
            for (address, packet) in sent {
                let before = *addresses.entry(id_of(&packet)).or_insert(address);
                assert_eq!(before, address, "one id on two addresses");
                if below(10) != 0 {
                    under_way.push((now + below(40), address, packet));
                }
            }
            for (_, address, mut packet) in under_way.extract_if(.., |(at, ..)| *at <= now) {
                let opened = opener.open(&mut packet);
                assert!(
                    opened.is_ok(),
                    "{seed} {together} {now} {address}: {opened:?}"
                );
                arrived += 1;
            }
        }
        assert_eq!(tried, 10);
        assert_ne!(current, 0);
        assert!(arrived > 1_200);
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
            moves(&sealer);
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
    moves(&sealer);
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
            sealer.seal(&mut packet).unwrap().0,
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
                alpn: vector["alpn"].as_bytes(),
                client_leaf: &hex(vector["client_leaf"]),
                host_leaf: &hex(vector["host_leaf"]),
                resumed: false,
                admitted: true,
                suite,
                nonce: &hex(vector["nonce"]).try_into().unwrap(),
            };
            assert_eq!(handshake.exporter_context(), Some(expected), "{name}");
            assert_eq!(vector["label"].as_bytes(), EXPORTER_LABEL);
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
        let changes: u64 = vector["moves"].parse().unwrap();
        (0..changes).for_each(|_| moves(&sealer));
        // Advance the opener to the move before `changes` so opening proves `moved`.
        for _ in 1..changes {
            assert!(opener.advance(opener.names.len() - IDS_AHEAD));
        }
        if let Some(before) = sequence.checked_sub(1) {
            heard(&mut opener, before);
        }
        let part = hex(vector["part"]);
        let mut packet = packet(0, HEADER_BYTES);
        packet.extend_from_slice(&part);
        packet.extend_from_slice(&[0; TAG_LEN]);
        assert_eq!(
            sealer.seal(&mut packet).map(|p| p.0),
            Ok(sequence),
            "{name}"
        );
        assert_eq!(packet, expected, "{name}");
        let opened = opener.open(&mut packet).unwrap();
        assert_eq!((opened.sequence, opened.moved), (sequence, changes != 0));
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
        id in 0..=IDS_AHEAD,
        sequence in prop_oneof![0u64..4, any::<u64>()],
        part in proptest::collection::vec(any::<u8>(), 6..200),
    ) {
        let (sealer, mut opener) = host();
        opener.open(&mut sealed(&sealer, 1)).unwrap();
        if like_ours && bytes.len() >= HEADER_BYTES {
            bytes[0] = 0xA8;
            claims(&mut bytes, &opener, id, sequence);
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

#[test]
fn candidates_are_local_even_when_both_ends_issued_the_same_number() {
    let (a, _) = host();
    let (b, _) = host();
    let foreign = a.candidate(address(1)).unwrap();
    let own = b.candidate(address(1)).unwrap();
    assert_eq!(b.claim_for(&foreign, 1).err(), Some(SealError::Ended));
    assert_eq!(b.commit(foreign), Err(SealError::Ended));
    b.commit(own).unwrap();
    let future = a.candidate(address(1)).unwrap();
    assert_eq!(b.claim_for(&future, 1).err(), Some(SealError::Ended));
}

#[test]
fn the_claim_keeps_its_address_if_another_thread_moves() {
    let (sealer, _) = host();
    let mut before = sealer.claim(2).unwrap();
    let next = sealer.candidate(address(1)).unwrap();
    let probe = sealer.claim_for(&next, 1).unwrap();
    std::thread::scope(|s| s.spawn(|| sealer.commit(next)).join().unwrap().unwrap());
    assert_eq!(before.take(1).destination(), address(0));
    assert_eq!(before.destination(), address(0));
    assert_eq!(probe.destination(), address(1));
    let after = sealer.claim(1).unwrap();
    assert_eq!(after.destination(), address(1));
    assert_eq!(probe.name.id, after.name.id);
    assert_ne!(before.name.id, after.name.id);
    assert_eq!(sealer.seal(&mut packet(1, 60)).unwrap().1, address(1));
}

/// The first two paths either never got through or lost every return challenge. Their
/// last probes race two live paths. In-flight media on the original address still arrives.
#[test]
fn late_probes_do_not_displace_live_paths() {
    use rubylight_protocol::native::datagram::{Class, PartHead, Path, Step, kind};
    let check = |sealer: &Sealer, candidate: &Candidate, step: Step| {
        let mut bytes = vec![0; HEADER_BYTES];
        bytes.extend(
            PartHead {
                kind: kind::PATH,
                ..Default::default()
            }
            .encode(),
        );
        bytes.extend(
            Path {
                step,
                class: Class::Rest,
                token: [7; 16],
            }
            .encode(),
        );
        bytes.extend([0; TAG_LEN]);
        sealer
            .claim_for(candidate, 1)
            .unwrap()
            .seal(&mut bytes)
            .unwrap();
        bytes
    };
    for seed in 0..50_u64 {
        let suite = SUITES[seed as usize % 2];
        let (client, mut from_host) = end(EXPORTED, suite, StreamRole::Client);
        let (host, mut from_client) = end(EXPORTED, suite, StreamRole::Host);
        let mut old_client = sealed(&client, 1);
        let mut old_host = sealed(&host, 1);
        let mut random = (seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut jitter = || {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random % 10
        };
        let blocked = seed % 2 == 0;
        let mut events = Vec::new();
        let mut live = Vec::new();
        for port in 1..=4 {
            let path = client.candidate(address(port)).unwrap();
            if port <= 2 && blocked {
                let mut probe = check(&client, &path, Step::Probe);
                assert!(from_client.open(&mut probe).unwrap().may_answer_path(false));
                let reply = host.candidate(address(port)).unwrap();
                // One-way loss until these paths time out.
                drop(check(&host, &reply, Step::Challenge));
            }
            for retry in 0..4 {
                let bytes = check(&client, &path, Step::Probe);
                if retry != 0 && jitter() < 3 {
                    continue;
                }
                let at = match port {
                    4 => 408,
                    3 => 420,
                    _ => 411 + jitter() * 2,
                };
                events.push((at + retry * 10, port, bytes));
            }
            if port > 2 {
                live.push(path);
            }
        }
        events.sort_by_key(|e| e.0);
        let mut replies = std::collections::BTreeMap::new();
        for (_, port, mut probe) in events {
            let opened = from_client.open(&mut probe).unwrap();
            assert!(matches!(
                Part::decode(opened.part, Side::Client),
                Some((
                    _,
                    Part::Path(Path {
                        step: Step::Probe,
                        ..
                    })
                ))
            ));
            assert_eq!(
                opened.behind,
                match port {
                    1 => 4,
                    2 => 3,
                    3 => 1,
                    _ => 0,
                }
            );
            assert!(!opened.may_answer_path(true));
            if !opened.may_answer_path(blocked && port <= 2) {
                continue;
            }
            let reply = replies
                .entry(port)
                .or_insert_with(|| host.candidate(address(port)).unwrap());
            let mut challenge = check(&host, reply, Step::Challenge);
            assert!(
                from_host
                    .open(&mut challenge)
                    .unwrap()
                    .may_answer_path(false)
            );
        }
        assert!(replies.keys().copied().eq([3, 4]));
        assert_eq!(from_client.open(&mut old_client).unwrap().behind, 5);
        from_host.open(&mut old_host).unwrap();
        for (path, reply) in live.into_iter().zip(replies.into_values()) {
            let mut confirm = check(&client, &path, Step::Confirm);
            assert!(
                from_client
                    .open(&mut confirm)
                    .unwrap()
                    .may_answer_path(false)
            );
            host.commit(reply).unwrap();
            client.commit(path).unwrap();
        }
    }
}

#[test]
fn split_media_survives_two_candidates_failing_repeatedly() {
    let (seal, mut open) = host();
    let mut pictures = seal.candidate(address(1)).unwrap();
    seal.commit_pictures(&pictures).unwrap();
    let mut seen = std::collections::HashMap::new();
    for port in (2..62).step_by(2) {
        let first = seal.candidate(address(port)).unwrap();
        let other = seal.candidate(address(port + 1)).unwrap();
        for candidate in [None, Some(&pictures), Some(&first), Some(&other)] {
            let mut batch = match candidate {
                Some(c) => seal.claim_for(c, 1),
                None => seal.claim(1),
            }
            .unwrap();
            let mut bytes = packet(7, 60);
            batch.seal(&mut bytes).unwrap();
            let peer = batch.destination();
            assert_eq!(peer, *seen.entry(id_of(&bytes)).or_insert(peer));
            open.open(&mut bytes).unwrap();
        }
        if port % 10 == 0 {
            seal.commit(first).unwrap();
            seal.commit_pictures(&other).unwrap();
            assert_eq!(seal.claim_for(&pictures, 1).err(), Some(SealError::Ended));
            pictures = other;
        }
    }
}

#[test]
fn an_unanswered_single_probe_leaves_room_for_the_next_pair() {
    let (seal, _) = host();
    let pictures = seal.candidate(address(1)).unwrap();
    seal.commit_pictures(&pictures).unwrap();
    let unanswered = seal.first_of_pair(address(2)).unwrap();
    let rest = seal.first_of_pair(address(3)).unwrap();
    let next = seal.candidate(address(4)).unwrap();
    assert_eq!(seal.claim_for(&unanswered, 1).err(), Some(SealError::Ended));
    assert_eq!(
        seal.claim_for(&pictures, 1).unwrap().destination(),
        address(1)
    );
    seal.commit_pair(rest, Some(&next)).unwrap();
    assert_eq!(seal.claim(1).unwrap().destination(), address(3));
    assert_eq!(seal.claim_for(&next, 1).unwrap().destination(), address(4));
}

#[test]
fn review_h3_split_socket_two_unanswered_attempts_exceed_ids_ahead() {
    // Client-side: split-socket connection with unanswered attempts must stay
    // within IDS_AHEAD, avoid burning old-path IDs on unanswered hops, and
    // keep in-flight old-path media inside IDS_BEHIND.
    let (client_seal, _) = end(EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Client);
    let (_, mut host_open) = end(EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Host);
    let pic0 = client_seal.candidate(address(1)).unwrap();
    let mut init_pic = tries(&client_seal, &pic0);
    host_open.open(&mut init_pic).unwrap();
    client_seal.commit_pictures(&pic0).unwrap();
    let mut in_flight_rest = sealed(&client_seal, 1);
    let mut in_flight_pic = tries(&client_seal, &pic0);

    // Attempt 1 and Attempt 2 unanswered.
    let _v1 = client_seal.candidate(address(2)).unwrap();
    let _c1 = client_seal.candidate(address(3)).unwrap();
    let _v2 = client_seal.candidate(address(4)).unwrap();
    let _c2 = client_seal.candidate(address(5)).unwrap();

    // Attempt 3 arrives on a healthy network.
    let v3 = client_seal.candidate(address(6)).unwrap();
    let c3 = client_seal.candidate(address(7)).unwrap();
    let mut p_v3 = tries(&client_seal, &v3);
    let mut p_c3 = tries(&client_seal, &c3);
    let opened_v3 = host_open.open(&mut p_v3).unwrap();
    let opened_c3 = host_open.open(&mut p_c3).unwrap();
    assert_eq!(opened_v3.counter + 1, opened_c3.counter);
    // Unanswered Attempt 3 must not have hopped the unused old-path IDs again.
    assert_eq!(opened_c3.counter, 9);
    // In-flight old-path media (rest=0, pic=1) must not be evicted.
    host_open.open(&mut in_flight_rest).unwrap();
    host_open.open(&mut in_flight_pic).unwrap();

    // Symmetric host-side worst case: active media keeps sealing to dead old
    // path between every unanswered attempt, across 4 total attempts.
    let (host_seal, _) = end(EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Host);
    let (_, mut client_open) = end(EXPORTED, MediaSuite::Aes128Gcm, StreamRole::Client);
    let host_pic0 = host_seal.candidate(address(1)).unwrap();
    let mut hp0 = tries(&host_seal, &host_pic0);
    client_open.open(&mut hp0).unwrap();
    host_seal.commit_pictures(&host_pic0).unwrap();
    let mut old_host_rest = sealed(&host_seal, 1);
    let mut old_host_pic = tries(&host_seal, &host_pic0);

    for attempt in 1..=3u16 {
        let _v = host_seal.first_of_pair(address(attempt * 2)).unwrap();
        let _c = host_seal.candidate(address(attempt * 2 + 1)).unwrap();
        // Host media workers continue sending frames/audio to dead old address.
        let _lost_rest = sealed(&host_seal, 2);
        let _lost_pic = tries(&host_seal, &host_pic0);
    }
    // 4th attempt succeeds; client_open is still at counter 1.
    let v4 = host_seal.first_of_pair(address(10)).unwrap();
    let c4 = host_seal.candidate(address(11)).unwrap();
    let mut pv4 = tries(&host_seal, &v4);
    let mut pc4 = tries(&host_seal, &c4);
    client_open.open(&mut pv4).unwrap();
    client_open.open(&mut pc4).unwrap();
    // Even after the worst-case 4-attempt jump, original old-path media still opens.
    client_open.open(&mut old_host_rest).unwrap();
    client_open.open(&mut old_host_pic).unwrap();
}
