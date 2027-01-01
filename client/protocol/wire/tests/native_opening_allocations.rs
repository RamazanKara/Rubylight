//! A forged datagram of the native protocol costs no memory, whatever its header claims.

use rubylight_wire::aead_media::{MEDIA_KEY_PACKETS, MediaSuite, StreamRole};
use rubylight_wire::native_media::{OpenError, Zeroizing, connection};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static TAKEN: AtomicUsize = AtomicUsize::new(0);

// SAFETY: all calls go to the system's allocator as they are.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TAKEN.fetch_add(1, Relaxed);
        // SAFETY: the caller keeps `GlobalAlloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn forged_packets_take_no_memory() {
    for suite in [MediaSuite::Aes128Gcm, MediaSuite::ChaCha20Poly1305] {
        let end = |role| {
            connection(
                Zeroizing::new([7; 32]),
                suite,
                role,
                ([127, 0, 0, 1], 0).into(),
            )
        };
        let ((sealer, _), (_, mut opener)) = (end(StreamRole::Host), end(StreamRole::Client));
        let mut honest = vec![1; 1_200];
        sealer.seal(&mut honest).unwrap();
        let shown = u64::from_le_bytes(honest[8..16].try_into().unwrap());
        let ids: Vec<_> = opener.ids().chain([[9; 6]]).collect();
        let mut packets = Vec::new();
        for id in &ids {
            for sequence in (0..64).map(|n| n * (MEDIA_KEY_PACKETS / 8 + 1)) {
                let mut forged = honest.clone();
                forged[2..8].copy_from_slice(id);
                forged[8..16].copy_from_slice(&shown.wrapping_add(sequence).to_le_bytes());
                forged[1_199] ^= 1;
                packets.push(forged);
            }
        }
        let mut tags = 0;
        let before = TAKEN.load(Relaxed);
        for packet in &mut packets {
            tags += usize::from(opener.open(packet) == Err(OpenError::Forged));
        }
        assert_eq!(TAKEN.load(Relaxed), before, "{suite:?}");
        assert!(tags > 8, "the two keys at hand were tried: {tags}");
        assert!(opener.ids().eq(ids[..ids.len() - 1].iter().copied()));
        assert!(opener.open(&mut honest).is_ok());
    }
}
