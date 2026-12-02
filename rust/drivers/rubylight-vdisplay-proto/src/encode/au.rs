//! The AU section: header, a fixed slot table, and a bitstream heap, in one host-created
//! mapping the driver writes and the host reads.
//!
//! Adapted from punktfunk's `pf-driver-proto` `encode/au.rs` by Enrico Bühler (unom),
//! MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>), with Rubylight's `"RLAU"`
//! magic and dependency-free byte-offset layout.
//!
//! The driver's encode thread is the only writer. It copies an access unit (or one slice
//! chunk of one) into the heap, fills a [`FREE`] slot, stores [`PUBLISHED`] with Release,
//! stores a packed [`FrameToken`](super::FrameToken) into `H_LATEST` with Release, and
//! signals the ready event. The host loads `H_LATEST` with Acquire, checks the generation,
//! transitions the slot `PUBLISHED -> READING`, bounds-checks `[offset, offset + len)`
//! inside the heap, copies the bytes out, and releases the slot back to [`FREE`].

/// Header magic (`"RLAU"` LE), stamped by the host before the handle is delivered.
pub const AU_MAGIC: u32 = u32::from_le_bytes(*b"RLAU");
/// AU-section layout version; [`au_readable`] accepts no other.
pub const AU_VERSION: u32 = 1;
/// Slots in the table. Fixed: the host allocates exactly this many.
pub const AU_SLOTS: u32 = 16;
/// [`AuHeader`] size, and therefore where the slot table starts.
pub const AU_HEADER_SIZE: usize = 128;
/// [`AuSlot`] size.
pub const AU_SLOT_SIZE: usize = 48;
/// Byte offset of the slot table inside the section.
pub const SLOT_TABLE_OFFSET: usize = AU_HEADER_SIZE;
/// Byte offset of the heap: past the header and the whole table, 64-byte aligned so
/// heap writes never share a cache line with a slot record the host is polling.
pub const HEAP_OFFSET: usize = SLOT_TABLE_OFFSET + AU_SLOTS as usize * AU_SLOT_SIZE;

/// Heap sizes round up to this.
pub const HEAP_GRANULE: u32 = 64 * 1024;
/// Heap floor: 16 slots need room for 16 access units whatever the bitrate implies.
pub const HEAP_MIN_BYTES: u32 = 1024 * 1024;
/// Heap cap. Past this the session is misconfigured, not bandwidth-hungry.
pub const HEAP_MAX_BYTES: u32 = 64 * 1024 * 1024;
/// Section page alignment ([`section_bytes`]).
pub const SECTION_ALIGN: u32 = 4096;

/// [`AuHeader::encoder_state`]: no encoder — before the first `SET_ENCODE`, or closed.
pub const ENCODER_CLOSED: u32 = 0;
/// A backend is open and the encode thread is waiting on pool slots.
pub const ENCODER_OPEN: u32 = 1;
/// Access units are flowing.
pub const ENCODER_ENCODING: u32 = 2;
/// A backend call has not returned or failed fatally; the host resets or falls back.
pub const ENCODER_WEDGED: u32 = 3;

/// [`AuSlot::flags`]: opens an access unit.
pub const AU_FIRST: u32 = 1 << 0;
/// Closes the access unit.
pub const AU_LAST: u32 = 1 << 1;
/// IDR / keyframe.
pub const AU_KEYFRAME: u32 = 1 << 2;
/// Recovery anchor after reference-frame invalidation.
pub const AU_RECOVERY_ANCHOR: u32 = 1 << 3;
/// Picture repeated the previous source frame (re-encode for IDR/cursor).
pub const AU_REPEAT: u32 = 1 << 4;

/// [`AuSlot::state`]: the encode thread may take this slot.
pub const FREE: u32 = 0;
/// Written and published; the host may take it.
pub const PUBLISHED: u32 = 1;
/// The host is copying the bytes out; the encode thread must not touch it.
pub const READING: u32 = 2;

// Fixed byte offsets inside the 128-byte header (all naturally aligned for atomic access).
pub const H_MAGIC: usize = 0; // u32
pub const H_VERSION: usize = 4; // u32
pub const H_HEAP_OFFSET: usize = 8; // u32
pub const H_HEAP_BYTES: usize = 12; // u32
pub const H_SLOT_TABLE_OFFSET: usize = 16; // u32
pub const H_SLOT_COUNT: usize = 20; // u32
pub const H_LATEST: usize = 24; // u64 (packed FrameToken)
pub const H_GENERATION: usize = 32; // u32
pub const H_WIRE_SEQ_BASE: usize = 36; // u32
pub const H_ENCODER_STATE: usize = 40; // u32
pub const H_DETACHED: usize = 44; // u32
pub const H_LAST_AU_QPC: usize = 48; // u64
pub const H_DRAIN_HEARTBEAT_QPC: usize = 56; // u64
pub const H_SOURCE_SEQ: usize = 64; // u64
pub const H_DROPPED_TOTAL: usize = 72; // u64
pub const H_PUBLISHED_TOTAL: usize = 80; // u64
pub const H_DRIVER_STATUS: usize = 88; // u32
pub const H_DRIVER_STATUS_DETAIL: usize = 92; // u32
pub const H_APPLIED_BITRATE_KBPS: usize = 96; // u32
pub const H_BYPASS_ACTIVE: usize = 100; // u32 (1 = direct zero-copy bypass used)
pub const H_BYPASS_FRAMES: usize = 104; // u64
pub const H_COPY_FRAMES: usize = 112; // u64
pub const H_RESERVED_U64: usize = 120; // u64

// Fixed byte offsets inside each 48-byte slot record.
pub const S_OFFSET: usize = 0; // u32
pub const S_LEN: usize = 4; // u32
pub const S_WIRE_SEQ: usize = 8; // u32
pub const S_SOURCE_SEQ: usize = 12; // u32
pub const S_QPC_PTS: usize = 16; // u64
pub const S_FLAGS: usize = 24; // u32
pub const S_STATE: usize = 28; // u32
pub const S_QPC_SUBMIT: usize = 32; // u64
pub const S_QPC_PUBLISHED: usize = 40; // u64

/// Snapshot of the 128-byte AU section header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuHeader {
    pub magic: u32,
    pub version: u32,
    pub heap_offset: u32,
    pub heap_bytes: u32,
    pub slot_table_offset: u32,
    pub slot_count: u32,
    pub latest: u64,
    pub generation: u32,
    pub wire_seq_base: u32,
    pub encoder_state: u32,
    pub detached: u32,
    pub last_au_qpc: u64,
    pub drain_heartbeat_qpc: u64,
    pub source_seq: u64,
    pub dropped_total: u64,
    pub published_total: u64,
    pub driver_status: u32,
    pub driver_status_detail: u32,
    pub applied_bitrate_kbps: u32,
    pub bypass_active: u32,
    pub bypass_frames: u64,
    pub copy_frames: u64,
}

/// Snapshot of one 48-byte slot record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuSlot {
    /// Byte offset from the start of the section (not from `heap_offset`).
    pub offset: u32,
    /// Bytes of bitstream.
    pub len: u32,
    /// Wire frame index the packetizer stamps.
    pub wire_seq: u32,
    /// Low half of the source frame counter this AU encodes.
    pub source_seq: u32,
    /// Source present/acquire QPC.
    pub qpc_pts: u64,
    /// `AU_*` flag bits.
    pub flags: u32,
    /// [`FREE`], [`PUBLISHED`] or [`READING`].
    pub state: u32,
    /// QPC when the driver handed the frame to its encoder.
    pub qpc_submit: u64,
    /// QPC when the driver wrote this record.
    pub qpc_published: u64,
}

/// Heap bytes for a session: at least eight frames at `max_bitrate_kbps` and at least
/// 100 ms of stream bitrate (so high-fps 4K keyframes fit without heap overflow), rounded
/// up to [`HEAP_GRANULE`] and clamped into [`HEAP_MIN_BYTES`]..=[`HEAP_MAX_BYTES`].
#[must_use]
pub const fn heap_bytes_for(max_bitrate_kbps: u32, fps: u32) -> u32 {
    let fps = if fps == 0 { 1 } else { fps as u64 };
    let per_second = (max_bitrate_kbps as u64) * 1000 / 8;
    let granule = HEAP_GRANULE as u64;
    let eight_frames = 8 * (per_second / fps);
    let keyframe_window = per_second / 10;
    let raw = if eight_frames > keyframe_window {
        eight_frames
    } else {
        keyframe_window
    };
    let rounded = raw.div_ceil(granule) * granule;
    if rounded < HEAP_MIN_BYTES as u64 {
        HEAP_MIN_BYTES
    } else if rounded > HEAP_MAX_BYTES as u64 {
        HEAP_MAX_BYTES
    } else {
        rounded as u32
    }
}

/// Section bytes for a heap: header, slot table and heap, rounded up to a 4 KiB page.
#[must_use]
pub const fn section_bytes(heap_bytes: u32) -> u32 {
    let align = SECTION_ALIGN as u64;
    let total = HEAP_OFFSET as u64 + heap_bytes as u64;
    (total.div_ceil(align) * align) as u32
}

/// Byte offset of slot `i`'s record inside the section.
#[must_use]
pub const fn slot_offset(i: usize) -> usize {
    SLOT_TABLE_OFFSET + i * AU_SLOT_SIZE
}

/// Whether a mapped header may be read past its magic: the host's magic, this version, the
/// layout constants both sides agree on, and a heap within the caps.
#[must_use]
pub const fn au_readable(header: &AuHeader) -> bool {
    header.magic == AU_MAGIC
        && header.version == AU_VERSION
        && header.slot_count == AU_SLOTS
        && header.slot_table_offset as usize == SLOT_TABLE_OFFSET
        && header.heap_offset as usize == HEAP_OFFSET
        && header.heap_bytes >= HEAP_MIN_BYTES
        && header.heap_bytes <= HEAP_MAX_BYTES
}

/// The writer's bookkeeping over the heap and the slot table: which slot an access unit
/// goes into and where its bytes land. Pure over a snapshot of the slot states.
#[derive(Clone, Debug)]
pub struct HeapRing {
    heap_offset: u32,
    heap_bytes: u32,
    /// Next write offset, section-relative.
    head: u32,
    /// Round-robin start for the slot pick.
    next_slot: usize,
    /// `(offset, len)` last handed out per slot; `len == 0` = nothing recorded.
    ranges: [(u32, u32); AU_SLOTS as usize],
}

impl HeapRing {
    #[must_use]
    pub const fn new(heap_offset: u32, heap_bytes: u32) -> Self {
        Self {
            heap_offset,
            heap_bytes,
            head: heap_offset,
            next_slot: 0,
            ranges: [(0, 0); AU_SLOTS as usize],
        }
    }

    /// A ring over the table an earlier writer left: each non-[`FREE`] slot's range inside the
    /// heap is recorded, and the bump pointer resumes past the newest by `qpc_published`.
    #[must_use]
    pub fn resume(heap_offset: u32, heap_bytes: u32, slots: &[AuSlot; AU_SLOTS as usize]) -> Self {
        let mut ring = Self::new(heap_offset, heap_bytes);
        let end = u64::from(heap_offset) + u64::from(heap_bytes);
        let held = slots.iter().enumerate().filter(|(_, s)| {
            s.state != FREE
                && s.offset >= heap_offset
                && u64::from(s.offset) + u64::from(s.len) <= end
        });
        for (i, s) in held.clone() {
            ring.ranges[i] = (s.offset, s.len);
        }
        if let Some((_, s)) = held.max_by_key(|(_, s)| s.qpc_published) {
            ring.head = s.offset + s.len;
        }
        ring
    }

    /// A [`FREE`] slot and a heap range of `len` bytes for it, recorded as the slot's.
    /// `None` when no slot is free, `len` exceeds the heap, or both placements — in
    /// place and after a wrap — overlap a range the host still holds.
    pub fn take(&mut self, len: u32, states: &[u32; AU_SLOTS as usize]) -> Option<(usize, u32)> {
        if len > self.heap_bytes {
            return None;
        }
        let n = AU_SLOTS as usize;
        let slot = (0..n)
            .map(|k| (self.next_slot + k) % n)
            .find(|&i| states[i] == FREE)?;
        let end = self.heap_offset + self.heap_bytes;
        let in_place = (self.head.checked_add(len).is_some_and(|e| e <= end)).then_some(self.head);
        let offset = in_place
            .into_iter()
            .chain(core::iter::once(self.heap_offset))
            .find(|&at| !self.overlaps(at, len, states))?;
        self.ranges[slot] = (offset, len);
        self.head = offset + len;
        self.next_slot = (slot + 1) % n;
        Some((slot, offset))
    }

    fn overlaps(&self, at: u32, len: u32, states: &[u32; AU_SLOTS as usize]) -> bool {
        let at_end = u64::from(at) + u64::from(len);
        self.ranges
            .iter()
            .zip(states)
            .any(|(&(off, held), &state)| {
                state != FREE
                    && held != 0
                    && u64::from(at) < u64::from(off) + u64::from(held)
                    && u64::from(off) < at_end
            })
    }
}

const _: () = {
    assert!(H_RESERVED_U64 + 8 == AU_HEADER_SIZE);
    assert!(S_QPC_PUBLISHED + 8 == AU_SLOT_SIZE);
    assert!(HEAP_OFFSET == 896 && HEAP_OFFSET.is_multiple_of(64));
    assert!(SLOT_TABLE_OFFSET.is_multiple_of(8));
};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn heap_and_section_sizing_bounds() {
        let mib = 1024 * 1024;
        assert_eq!(heap_bytes_for(20_000, 60), HEAP_MIN_BYTES);
        assert_eq!(HEAP_MIN_BYTES, mib);
        let big = heap_bytes_for(400_000, 60);
        assert!(big <= 8 * mib);
        assert!(big > 4 * mib);
        assert!(heap_bytes_for(400_000, 120) < big);
        assert_eq!(big % HEAP_GRANULE, 0);
        assert_eq!(heap_bytes_for(u32::MAX, 1), HEAP_MAX_BYTES);
        assert_eq!(heap_bytes_for(400_000, 0), heap_bytes_for(400_000, 1));

        for heap in [HEAP_MIN_BYTES, big, HEAP_MAX_BYTES] {
            let s = section_bytes(heap);
            assert_eq!(s % SECTION_ALIGN, 0);
            assert!(s as usize >= HEAP_OFFSET + heap as usize);
            assert!((s as usize) < HEAP_OFFSET + heap as usize + 4096);
        }
    }

    #[test]
    fn au_readable_is_fail_closed() {
        let good = AuHeader {
            magic: AU_MAGIC,
            version: AU_VERSION,
            heap_offset: HEAP_OFFSET as u32,
            heap_bytes: heap_bytes_for(50_000, 60),
            slot_table_offset: SLOT_TABLE_OFFSET as u32,
            slot_count: AU_SLOTS,
            ..AuHeader::default()
        };
        assert!(au_readable(&good));
        assert!(!au_readable(&AuHeader::default()));
        for bad in [
            AuHeader {
                magic: 0x4456_4650,
                ..good
            },
            AuHeader { version: 2, ..good },
            AuHeader {
                heap_bytes: HEAP_MAX_BYTES + 1,
                ..good
            },
            AuHeader {
                heap_bytes: 4096,
                ..good
            },
            AuHeader {
                slot_count: 8,
                ..good
            },
            AuHeader {
                slot_table_offset: 64,
                ..good
            },
            AuHeader {
                heap_offset: 128,
                ..good
            },
        ] {
            assert!(!au_readable(&bad));
        }
    }

    #[test]
    fn heap_ring_back_pressures_and_wraps_safely() {
        let n = AU_SLOTS as usize;
        let mut ring = HeapRing::new(HEAP_OFFSET as u32, HEAP_MIN_BYTES);
        let mut states = [FREE; AU_SLOTS as usize];
        let mut offsets = Vec::new();
        for k in 0..n {
            let (slot, offset) = ring.take(1000, &states).expect("free slot");
            assert_eq!(slot, k);
            states[slot] = PUBLISHED;
            offsets.push(offset);
        }
        assert_eq!(ring.take(1000, &states), None);
        states[5] = READING;
        assert_eq!(ring.take(1000, &states), None);
        states[5] = FREE;
        let (slot, offset) = ring.take(1000, &states).expect("freed slot");
        assert_eq!(slot, 5);
        assert_eq!(offset, offsets[n - 1] + 1000);
        assert_eq!(ring.take(HEAP_MIN_BYTES + 1, &states), None);

        // Wrap safety
        let heap = HEAP_MIN_BYTES;
        let base = HEAP_OFFSET as u32;
        let mut ring = HeapRing::new(base, heap);
        let mut states = [FREE; AU_SLOTS as usize];
        let chunk = heap / 4 + 1;
        let mut placed = Vec::new();
        for _ in 0..3 {
            let (slot, off) = ring.take(chunk, &states).unwrap();
            states[slot] = PUBLISHED;
            placed.push((slot, off));
            assert!(off + chunk <= base + heap);
        }
        assert_eq!(ring.take(chunk, &states), None);
        states[placed[0].0] = FREE;
        let (slot, off) = ring.take(chunk, &states).unwrap();
        assert_eq!(off, base);
        states[slot] = PUBLISHED;
        assert_eq!(ring.take(chunk, &states), None);
    }

    #[test]
    fn heap_ring_resumes_clear_of_held_slots() {
        let base = HEAP_OFFSET as u32;
        let heap = HEAP_MIN_BYTES;
        let mut slots = [AuSlot::default(); AU_SLOTS as usize];
        slots[0] = AuSlot {
            offset: base,
            len: 100,
            state: READING,
            qpc_published: 7,
            ..AuSlot::default()
        };
        slots[1] = AuSlot {
            offset: base,
            len: 100,
            state: FREE,
            qpc_published: 9,
            ..AuSlot::default()
        };
        let states = slots.map(|s| s.state);
        let mut ring = HeapRing::resume(base, heap, &slots);
        assert_eq!(ring.take(100, &states), Some((1, base + 100)));
    }
}
