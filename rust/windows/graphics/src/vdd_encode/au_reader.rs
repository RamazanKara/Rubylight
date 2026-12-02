//! Host-side reader over the shared AU section (`rubylight_vdisplay_proto::encode::au`).
//!
//! Adapted from punktfunk's `pf-capture` `windows/remote/au_reader.rs` by Enrico Bühler
//! (unom), MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>).
//!
//! Operates over a raw page-aligned memory view so the exact same code reads the driver's
//! shared section at runtime and a heap-allocated `Vec<u64>` in unit tests.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use rubylight_vdisplay_proto::encode::FrameToken;
use rubylight_vdisplay_proto::encode::au::{self, AuHeader, AuSlot};

/// Borrowed read/write view over a mapped AU section.
#[derive(Clone, Copy)]
pub(crate) struct AuView {
    base: *mut u8,
    len: usize,
}

// SAFETY: `AuView` is owned exclusively by one reader on one session thread; concurrent
// writes from WUDFHost arrive strictly through aligned atomic words and non-overlapping
// heap ranges guarded by slot state transitions (`PUBLISHED -> READING -> FREE`).
unsafe impl Send for AuView {}

impl AuView {
    /// # Safety
    /// `base` must be 8-byte aligned and valid for read/write of `len` bytes for the view's life.
    pub(crate) unsafe fn from_raw(base: *mut u8, len: usize) -> Self {
        assert!(len >= au::HEAP_OFFSET);
        assert!((base as usize).is_multiple_of(8));
        Self { base, len }
    }

    #[cfg(test)]
    pub(crate) fn over(buf: &mut [u64]) -> Self {
        let len = std::mem::size_of_val(buf);
        // SAFETY: `buf` is 8-aligned and live for the test's scope.
        unsafe { Self::from_raw(buf.as_mut_ptr().cast(), len) }
    }

    pub(crate) fn u32_at(&self, off: usize) -> &AtomicU32 {
        assert!(off + 4 <= self.len && off.is_multiple_of(4));
        // SAFETY: `self.base` is 8-aligned and `off` is 4-aligned inside `self.len`.
        unsafe { &*self.base.cast::<AtomicU32>().add(off / 4) }
    }

    pub(crate) fn u64_at(&self, off: usize) -> &AtomicU64 {
        assert!(off + 8 <= self.len && off.is_multiple_of(8));
        // SAFETY: `self.base` is 8-aligned and `off` is 8-aligned inside `self.len`.
        unsafe { &*self.base.cast::<AtomicU64>().add(off / 8) }
    }

    /// Stamp the host-owned layout fields, storing `AU_MAGIC` last with Release.
    pub(crate) fn stamp_header(&self, heap_bytes: u32, wire_seq_base: u32) {
        self.u32_at(au::H_VERSION)
            .store(au::AU_VERSION, Ordering::Relaxed);
        self.u32_at(au::H_HEAP_OFFSET)
            .store(au::HEAP_OFFSET as u32, Ordering::Relaxed);
        self.u32_at(au::H_HEAP_BYTES)
            .store(heap_bytes, Ordering::Relaxed);
        self.u32_at(au::H_SLOT_TABLE_OFFSET)
            .store(au::SLOT_TABLE_OFFSET as u32, Ordering::Relaxed);
        self.u32_at(au::H_SLOT_COUNT)
            .store(au::AU_SLOTS, Ordering::Relaxed);
        self.u32_at(au::H_WIRE_SEQ_BASE)
            .store(wire_seq_base, Ordering::Relaxed);
        self.u32_at(au::H_MAGIC)
            .store(au::AU_MAGIC, Ordering::Release);
    }

    pub(crate) fn header(&self) -> AuHeader {
        let u32_at = |off: usize| self.u32_at(off).load(Ordering::Relaxed);
        let u64_at = |off: usize| self.u64_at(off).load(Ordering::Relaxed);
        AuHeader {
            magic: u32_at(au::H_MAGIC),
            version: u32_at(au::H_VERSION),
            heap_offset: u32_at(au::H_HEAP_OFFSET),
            heap_bytes: u32_at(au::H_HEAP_BYTES),
            slot_table_offset: u32_at(au::H_SLOT_TABLE_OFFSET),
            slot_count: u32_at(au::H_SLOT_COUNT),
            latest: self.u64_at(au::H_LATEST).load(Ordering::Acquire),
            generation: self.u32_at(au::H_GENERATION).load(Ordering::Acquire),
            wire_seq_base: u32_at(au::H_WIRE_SEQ_BASE),
            encoder_state: self.u32_at(au::H_ENCODER_STATE).load(Ordering::Acquire),
            detached: u32_at(au::H_DETACHED),
            last_au_qpc: u64_at(au::H_LAST_AU_QPC),
            drain_heartbeat_qpc: u64_at(au::H_DRAIN_HEARTBEAT_QPC),
            source_seq: u64_at(au::H_SOURCE_SEQ),
            dropped_total: u64_at(au::H_DROPPED_TOTAL),
            published_total: u64_at(au::H_PUBLISHED_TOTAL),
            driver_status: u32_at(au::H_DRIVER_STATUS),
            driver_status_detail: u32_at(au::H_DRIVER_STATUS_DETAIL),
            applied_bitrate_kbps: u32_at(au::H_APPLIED_BITRATE_KBPS),
            bypass_active: u32_at(au::H_BYPASS_ACTIVE),
            bypass_frames: u64_at(au::H_BYPASS_FRAMES),
            copy_frames: u64_at(au::H_COPY_FRAMES),
        }
    }

    fn slot_state(&self, i: usize) -> &AtomicU32 {
        self.u32_at(au::slot_offset(i) + au::S_STATE)
    }

    fn slot(&self, i: usize) -> AuSlot {
        let base = au::slot_offset(i);
        let state = self.slot_state(i).load(Ordering::Acquire);
        AuSlot {
            offset: self.u32_at(base + au::S_OFFSET).load(Ordering::Relaxed),
            len: self.u32_at(base + au::S_LEN).load(Ordering::Relaxed),
            wire_seq: self.u32_at(base + au::S_WIRE_SEQ).load(Ordering::Relaxed),
            source_seq: self.u32_at(base + au::S_SOURCE_SEQ).load(Ordering::Relaxed),
            qpc_pts: self.u64_at(base + au::S_QPC_PTS).load(Ordering::Relaxed),
            flags: self.u32_at(base + au::S_FLAGS).load(Ordering::Relaxed),
            state,
            qpc_submit: self.u64_at(base + au::S_QPC_SUBMIT).load(Ordering::Relaxed),
            qpc_published: self
                .u64_at(base + au::S_QPC_PUBLISHED)
                .load(Ordering::Relaxed),
        }
    }

    fn copy_heap_checked(&self, off: usize, len: usize, into: &mut Vec<u8>) {
        debug_assert!(off.checked_add(len).is_some_and(|end| end <= self.len));
        // SAFETY: caller validated `[off, off + len)` against immutable host-owned heap bounds
        // and `self.len`, and the slot is `READING`, so the driver will not overwrite these bytes
        // until we Release-store `FREE`.
        let src = unsafe { std::slice::from_raw_parts(self.base.add(off), len) };
        into.clear();
        into.extend_from_slice(src);
    }
}

/// One compressed AU taken out of the shared section.
pub(crate) struct TakenAu {
    pub data: Vec<u8>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub wire_seq: u32,
    pub qpc_pts: u64,
    pub qpc_submit: u64,
    pub qpc_published: u64,
    pub flags: u32,
}

/// A slot whose heap range lies outside the validated heap bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AuFault {
    pub slot: usize,
    pub offset: u32,
    pub len: u32,
}

impl std::fmt::Display for AuFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AU slot {} names {} bytes at offset {} outside the heap",
            self.slot, self.len, self.offset
        )
    }
}

impl std::error::Error for AuFault {}

/// Walks published slots out of an [`AuView`] in `wire_seq` order.
pub(crate) struct AuReader {
    view: AuView,
    /// Immutable host-owned heap bounds cached at construction so a corrupted or malicious
    /// shared-memory header can never widen heap bounds or trigger an oversized allocation.
    heap_offset: u32,
    heap_bytes: u32,
    expected_gen: u32,
    next_wire_seq: u32,
    pub freed_unread: u64,
    pub gaps: u64,
}

impl AuReader {
    pub(crate) fn new(view: AuView, expected_gen: u32, wire_seq_base: u32) -> Self {
        let h = view.header();
        let heap_offset = h.heap_offset;
        let heap_bytes = h.heap_bytes;
        assert!(
            au::au_readable(&h)
                && (heap_offset as usize)
                    .checked_add(heap_bytes as usize)
                    .is_some_and(|end| end <= view.len),
            "AuReader constructed over an invalid AU section header"
        );
        Self {
            view,
            heap_offset,
            heap_bytes,
            expected_gen: expected_gen & FrameToken::GENERATION_MASK,
            next_wire_seq: wire_seq_base,
            freed_unread: 0,
            gaps: 0,
        }
    }

    pub(crate) fn view(&self) -> &AuView {
        &self.view
    }

    fn published_for_us(&self) -> bool {
        let h = self.view.header();
        h.latest != 0 && FrameToken::unpack(h.latest).generation == self.expected_gen
    }

    fn ahead(&self, wire_seq: u32) -> Option<u32> {
        let rel = wire_seq.wrapping_sub(self.next_wire_seq);
        (rel < (1 << 31)).then_some(rel)
    }

    fn transition(&self, i: usize, from: u32, to: u32) -> bool {
        self.view
            .slot_state(i)
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn scan(&mut self) -> Option<(usize, AuSlot, u32)> {
        let mut pick: Option<(u32, usize, AuSlot)> = None;
        for i in 0..au::AU_SLOTS as usize {
            let s = self.view.slot(i);
            if s.state != au::PUBLISHED {
                continue;
            }
            let Some(rel) = self.ahead(s.wire_seq) else {
                if self.transition(i, au::PUBLISHED, au::FREE) {
                    self.freed_unread += 1;
                }
                continue;
            };
            if pick.as_ref().is_none_or(|p| rel < p.0) {
                pick = Some((rel, i, s));
            }
        }
        pick.map(|(rel, i, s)| (i, s, rel))
    }

    pub(crate) fn take_next(&mut self) -> Result<Option<TakenAu>, AuFault> {
        if !self.published_for_us() {
            return Ok(None);
        }
        let Some((i, s, rel)) = self.scan() else {
            return Ok(None);
        };
        if !self.transition(i, au::PUBLISHED, au::READING) {
            return Ok(None);
        }
        // Validate against immutable host-owned heap bounds BEFORE allocating from `frame_pool`
        // so a corrupted `s.len` (e.g. `u32::MAX`) can never trigger a 4 GiB allocation.
        let heap_start = self.heap_offset as usize;
        let heap_len = self.heap_bytes as usize;
        let heap_end = heap_start + heap_len;
        let off = s.offset as usize;
        let len = s.len as usize;
        let inside = len <= heap_len
            && off >= heap_start
            && off
                .checked_add(len)
                .is_some_and(|end| end <= heap_end && end <= self.view.len);
        if !inside {
            self.view.slot_state(i).store(au::FREE, Ordering::Release);
            return Err(AuFault {
                slot: i,
                offset: s.offset,
                len: s.len,
            });
        }
        let mut data = crate::frame_pool::take(len);
        self.view.copy_heap_checked(off, len, &mut data);
        self.view.slot_state(i).store(au::FREE, Ordering::Release);
        if rel > 0 {
            self.gaps += 1;
        }
        self.next_wire_seq = s.wire_seq.wrapping_add(1);
        Ok(Some(TakenAu {
            data,
            wire_seq: s.wire_seq,
            qpc_pts: s.qpc_pts,
            qpc_submit: s.qpc_submit,
            qpc_published: s.qpc_published,
            flags: s.flags,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_vdisplay_proto::encode::au::HeapRing;

    fn make_section() -> Vec<u64> {
        vec![0u64; au::section_bytes(au::HEAP_MIN_BYTES) as usize / 8]
    }

    fn publish(
        view: &AuView,
        ring: &mut HeapRing,
        gen_id: u32,
        pub_seq: &mut u32,
        wire_seq: u32,
        data: &[u8],
        flags: u32,
    ) -> usize {
        let states = std::array::from_fn(|i| view.slot_state(i).load(Ordering::Acquire));
        let (slot, off) = ring.take(data.len() as u32, &states).unwrap();
        // SAFETY: `off..off+len` is within test section heap.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), view.base.add(off as usize), data.len());
        }
        let base = au::slot_offset(slot);
        view.u32_at(base + au::S_OFFSET)
            .store(off, Ordering::Relaxed);
        view.u32_at(base + au::S_LEN)
            .store(data.len() as u32, Ordering::Relaxed);
        view.u32_at(base + au::S_WIRE_SEQ)
            .store(wire_seq, Ordering::Relaxed);
        view.u32_at(base + au::S_FLAGS)
            .store(flags, Ordering::Relaxed);
        view.slot_state(slot)
            .store(au::PUBLISHED, Ordering::Release);
        *pub_seq += 1;
        view.u64_at(au::H_LATEST).store(
            FrameToken {
                generation: gen_id,
                seq: *pub_seq,
                slot: slot as u8,
            }
            .pack(),
            Ordering::Release,
        );
        slot
    }

    #[test]
    fn reads_aus_in_wire_order_and_rejects_wrong_generation_and_bad_bounds() {
        let mut buf = make_section();
        let view = AuView::over(&mut buf);
        view.stamp_header(au::HEAP_MIN_BYTES, 10);
        let mut ring = HeapRing::new(au::HEAP_OFFSET as u32, au::HEAP_MIN_BYTES);
        let mut pub_seq = 0;

        // Wrong generation is ignored.
        let s_old = publish(
            &view,
            &mut ring,
            2,
            &mut pub_seq,
            10,
            b"stale",
            au::AU_FIRST | au::AU_LAST,
        );
        let mut reader = AuReader::new(view, 5, 10);
        assert!(reader.take_next().unwrap().is_none());
        view.slot_state(s_old).store(au::FREE, Ordering::Release);

        // Matching generation, published out of slot order.
        publish(
            &view,
            &mut ring,
            5,
            &mut pub_seq,
            11,
            b"second",
            au::AU_FIRST | au::AU_LAST,
        );
        publish(
            &view,
            &mut ring,
            5,
            &mut pub_seq,
            10,
            b"first",
            au::AU_FIRST | au::AU_LAST | au::AU_KEYFRAME,
        );

        let a = reader.take_next().unwrap().unwrap();
        assert_eq!((a.wire_seq, a.data.as_slice()), (10, &b"first"[..]));
        assert!(a.flags & au::AU_KEYFRAME != 0);
        let b = reader.take_next().unwrap().unwrap();
        assert_eq!((b.wire_seq, b.data.as_slice()), (11, &b"second"[..]));
        assert!(reader.take_next().unwrap().is_none());

        // Out-of-bounds length triggers AuFault BEFORE allocating and frees the slot cleanly,
        // even if the shared header's `H_HEAP_BYTES` was tampered with after `AuReader::new`.
        view.u32_at(au::H_HEAP_BYTES)
            .store(u32::MAX, Ordering::Relaxed);
        let bad = publish(
            &view,
            &mut ring,
            5,
            &mut pub_seq,
            12,
            b"x",
            au::AU_FIRST | au::AU_LAST,
        );
        view.u32_at(au::slot_offset(bad) + au::S_LEN)
            .store(u32::MAX, Ordering::Relaxed);
        assert!(matches!(reader.take_next(), Err(AuFault { slot, .. }) if slot == bad));
        assert_eq!(view.slot_state(bad).load(Ordering::Acquire), au::FREE);
    }
}
