//! No number in a packet decides how much memory is taken before its limit was checked: whatever
//! the bytes of the native protocol claim, decoding them takes memory by their own length.

use rubylight_protocol::native::datagram::{Header, Part, Side};
use rubylight_protocol::native::hello::{BulkHello, ClientHello, HostHello};
use rubylight_protocol::native::input::{Applies, Event, InputPart, InputReceiver, Pc, Place};
use rubylight_protocol::native::picture::PictureHead;
use rubylight_protocol::native::record::{
    Long, MAX_STATE, Record, State, Urgent, Usb, next, next_usb,
};
use rubylight_protocol::native::{sort, stream};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[path = "native/vectors.rs"]
mod vectors;
use vectors::seeds;

struct Counting;
static TAKEN: AtomicUsize = AtomicUsize::new(0);

// SAFETY: all calls go to the system's allocator as they are.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TAKEN.fetch_add(layout.size(), Relaxed);
        // SAFETY: the caller keeps `GlobalAlloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        TAKEN.fetch_add(size, Relaxed);
        // SAFETY: as above.
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bytes `work` takes from the allocator.
fn taken(work: impl FnOnce()) -> usize {
    let before = TAKEN.load(Relaxed);
    work();
    TAKEN.load(Relaxed) - before
}

/// Every decoder on `bytes`, as they are and behind a head that names their own length.
fn decode_all(bytes: &[u8]) {
    for side in [Side::Host, Side::Client] {
        black_box(Part::decode(bytes, side));
    }
    black_box((Header::decode(bytes), PictureHead::decode(bytes)));
    black_box((sort::listening(bytes), sort::punched(bytes, true, true)));
    black_box((Event::decode(bytes), InputPart::decode(bytes)));
    black_box(bytes.first_chunk().and_then(stream::RequestHead::decode));
    black_box(bytes.first_chunk().and_then(stream::FileHead::decode));
    for method in [stream::method::LAUNCH, stream::method::ROUTE] {
        let head = bytes.first_chunk();
        black_box(head.and_then(|head| stream::AnswerHead::decode(head, method)));
    }
    let records = [next(bytes, MAX_STATE), next_usb(bytes)];
    let claimed = records
        .into_iter()
        .flatten()
        .flatten()
        .map(|(record, _)| record);
    let whole = bytes.split_first_chunk().map(|(kind, rest)| Record {
        kind: u16::from_le_bytes(*kind),
        body: rest.get(2..).unwrap_or(&[]),
    });
    for record in claimed.chain(whole) {
        black_box((Urgent::decode(record), State::decode(record)));
        black_box((Long::decode(record), Usb::decode(record)));
        black_box((ClientHello::decode(record), HostHello::decode(record)));
        black_box(BulkHello::decode(record));
    }
}

struct Ignores;

impl Pc for Ignores {
    fn lost(&mut self, _: u16) {}

    fn focus(&mut self, _: u16, surface: u16, _: u8, _: Option<Place>) -> bool {
        surface.is_multiple_of(2)
    }

    fn apply(&mut self, _: u8, _: &Event<'_>, _: Applies) {}
}

// One test alone: the counter is the process's.
#[test]
fn claims_take_no_memory() {
    let mut receiver = InputReceiver::default();
    let mut decoded = 0;
    for file in [
        include_str!("native/records.txt"),
        include_str!("native/datagrams.txt"),
        include_str!("native/pictures.txt"),
        include_str!("native/input.txt"),
        include_str!("native/streams.txt"),
    ] {
        for seed in seeds(file) {
            // Large numbers in every place, one, two and four bytes wide.
            for width in [0, 1, 2, 4]
                .into_iter()
                .filter(|&width| width <= seed.len())
            {
                for at in 0..=seed.len() - width {
                    for value in [0xFF, 0x7F, 0x0F] {
                        let mut bytes = seed.clone();
                        bytes[at..at + width].fill(value);
                        // Each decoder reads the bytes twice at most, and a list that doesn't
                        // know its length doubles as it grows.
                        let most = 16 * bytes.len() + 512;
                        let took = taken(|| decode_all(&bytes));
                        assert!(took <= most, "{took} for {bytes:02x?}");
                        let (round, _) = receiver.applied();
                        let took = taken(|| {
                            if let Some(part) = bytes.get(6..).and_then(InputPart::decode) {
                                let _ = black_box(receiver.part(round.max(1), &part, &mut Ignores));
                            }
                        });
                        assert!(took <= most, "{took} for input {bytes:02x?}");
                        decoded += 1;
                    }
                }
            }
        }
    }
    assert!(decoded > 10_000);
}
