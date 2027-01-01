//! What a received packet is, by its first bytes: our datagram, QUIC, or on an Internet Play
//! socket one of its own packets. Batches are split into packets before this.
//!
//! Both ends set quinn's `grease_quic_bit(false)`, so every QUIC packet has bit `0x40`, and our
//! [`MAGIC`] never looks like one. A QUIC version nobody knows still goes to QUIC, which answers it.
//! Nothing that is dropped here gets an answer.

use super::datagram::{MAGIC, MAX_DATAGRAM, MIN_DATAGRAM};

/// First bytes of a punched path's own packets.
pub const PUNCH_MAGIC: [u8; 4] = [0xA7, b'R', b'L', 1];
/// STUN's cookie, at offset 4.
pub const STUN_COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];

const STUN_HEADER_BYTES: usize = 20;
/// A punched path's packet with nothing in it.
const PUNCH_BYTES: usize = 40;
const QUIC_FIXED: u8 = 0x40;
const QUIC_LONG: u8 = 0x80;
/// First byte, version and two empty connection ids.
const QUIC_LONG_BYTES: usize = 7;
/// The shortest packet QUIC sends after the handshake, and its stateless reset.
const QUIC_SHORT_BYTES: usize = 21;

/// Where a packet goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packet {
    /// Our datagram ([`super::datagram`]).
    Ours,
    Quic,
    Stun,
    /// A punched path's own packet.
    Punch,
    /// The answer of the directory somebody waits for.
    Directory,
}

/// Whether `packet` has the form of a QUIC packet of any version.
pub fn is_quic(packet: &[u8]) -> bool {
    let Some(&first) = packet.first() else {
        return false;
    };
    // Version 0 offers other versions, and its first byte is random but for the long bit.
    let versions =
        first & QUIC_LONG != 0 && first != MAGIC && packet.get(1..5) == Some(&[0; 4][..]);
    if first & QUIC_FIXED == 0 && !versions {
        return false;
    }
    if first & QUIC_LONG == 0 {
        return packet.len() >= QUIC_SHORT_BYTES;
    }
    // Version, then both connection ids with their lengths.
    packet.len() >= QUIC_LONG_BYTES && {
        let to = usize::from(packet[5]);
        packet
            .get(6 + to)
            .is_some_and(|&from| packet.len() >= 7 + to + usize::from(from))
    }
}

fn is_ours(packet: &[u8]) -> bool {
    (MIN_DATAGRAM..=MAX_DATAGRAM).contains(&packet.len()) && packet[0] == MAGIC
}

/// A packet on a socket for native streams alone: the host's play and Work ports, and the client's
/// sockets to them. `None` drops it.
pub fn listening(packet: &[u8]) -> Option<Packet> {
    if is_ours(packet) {
        Some(Packet::Ours)
    } else {
        is_quic(packet).then_some(Packet::Quic)
    }
}

/// A packet on an Internet Play socket. `proven`: a sealed punch from its sender was opened shortly
/// before, or a path check confirmed the address. Without that there is no QUIC and none of our
/// datagrams. `awaited`: a directory's answer is due, which a proven sender never gives. `None` drops it.
pub fn punched(packet: &[u8], proven: bool, awaited: bool) -> Option<Packet> {
    let first = *packet.first()?;
    if first <= 3 && packet.len() >= STUN_HEADER_BYTES && packet[4..8] == STUN_COOKIE {
        return Some(Packet::Stun);
    }
    if packet.starts_with(&PUNCH_MAGIC) {
        return (packet.len() >= PUNCH_BYTES).then_some(Packet::Punch);
    }
    if first == MAGIC {
        return (proven && is_ours(packet)).then_some(Packet::Ours);
    }
    if proven && is_quic(packet) {
        return Some(Packet::Quic);
    }
    (awaited && !proven).then_some(Packet::Directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn packet(first: u8, len: usize) -> [u8; 64] {
        let mut packet = [0; 64];
        packet[0] = first;
        assert!(len <= 64);
        packet
    }

    #[test]
    fn a_listening_socket_takes_ours_and_quic_alone() {
        for first in 0..=u8::MAX {
            let expected = match first {
                MAGIC => Some(Packet::Ours),
                // The rest is zeros, version 0 among them.
                _ if first & 0xC0 != 0 => Some(Packet::Quic),
                _ => None,
            };
            assert_eq!(listening(&packet(first, 64)), expected, "{first:#x}");
        }
        assert_eq!(listening(&packet(MAGIC, 64)[..MIN_DATAGRAM - 1]), None);
        assert_eq!(listening(&[]), None);
    }

    #[test]
    fn quic_of_an_unknown_version_still_reaches_quic() {
        let mut long = packet(0xC3, 64);
        long[1..5].copy_from_slice(&0xFACE_B00Cu32.to_be_bytes());
        long[5] = 20;
        assert!(is_quic(&long));
        // An id past the end.
        long[5] = 58;
        assert!(!is_quic(&long));
        assert!(!is_quic(&packet(0x40, 64)[..QUIC_SHORT_BYTES - 1]));
        assert!(!is_quic(&packet(0xC0, 64)[..QUIC_LONG_BYTES - 1]));
    }

    #[test]
    fn a_long_header_holds_both_ids() {
        // Version 1, version 2, and the offer of other versions with any first byte.
        for (first, version) in [(0xC0, 1u32), (0xD0, 0x6B33_43CF), (0xC0, 0), (0x80, 0)] {
            for (to, from) in [(20, 20), (255, 255), (0, 8)] {
                let mut long = vec![0; 7 + to + from];
                long[0] = first;
                long[1..5].copy_from_slice(&version.to_be_bytes());
                long[5] = to as u8;
                long[6 + to] = from as u8;
                assert_eq!(
                    listening(&long),
                    Some(Packet::Quic),
                    "{first:#x} {to} {from}"
                );
                long.pop();
                assert_eq!(listening(&long), None, "{first:#x} {to} {from}");
            }
        }
        assert!(!is_quic(&packet(0x80, 4)[..4]));
    }

    #[test]
    fn ours_has_a_largest_size() {
        let mut datagram = vec![0; MAX_DATAGRAM + 1];
        datagram[0] = MAGIC;
        assert_eq!(listening(&datagram), None);
        assert_eq!(punched(&datagram, true, true), None);
        datagram.pop();
        assert_eq!(listening(&datagram), Some(Packet::Ours));
    }

    #[test]
    fn a_punched_socket_sorts_in_its_order() {
        let mut stun = packet(1, 64);
        stun[4..8].copy_from_slice(&STUN_COOKIE);
        let mut punch = packet(0, 64);
        punch[..4].copy_from_slice(&PUNCH_MAGIC);
        for proven in [false, true] {
            for awaited in [false, true] {
                let other = (awaited && !proven).then_some(Packet::Directory);
                let sort = |packet: &[u8]| punched(packet, proven, awaited);
                assert_eq!(sort(&stun), Some(Packet::Stun));
                assert_eq!(sort(&punch), Some(Packet::Punch));
                assert_eq!(sort(&punch[..39]), None);
                // Ours too short, and QUIC cut short.
                assert_eq!(sort(&packet(MAGIC, 64)[..MIN_DATAGRAM - 1]), None);
                assert_eq!(sort(&packet(0x40, 64)[..3]), other);
                assert_eq!(
                    sort(&packet(MAGIC, 64)),
                    proven.then_some(Packet::Ours),
                    "a stranger's datagram is nothing else either"
                );
                // OpenDHT's answers look like QUIC, and come from strangers.
                for first in [0xDE, 0xDF, 0x45] {
                    let expected = if proven { Some(Packet::Quic) } else { other };
                    assert_eq!(sort(&packet(first, 64)), expected);
                }
                // No cookie, and a directory's text.
                assert_eq!(sort(&packet(1, 64)), other);
                assert_eq!(
                    sort(&packet(b'd', 64)[..30]),
                    if proven { Some(Packet::Quic) } else { other }
                );
                assert_eq!(sort(&packet(0x20, 64)), other);
            }
        }
    }
}
