//! The driver's side of the AU shared-memory section (`rubylight_vdisplay_proto::encode::au`).
//!
//! Adapted from punktfunk's `pf-vdisplay` `encode/section.rs` and `pf-encode-session`
//! `section.rs` by Enrico Bühler (unom), MIT OR Apache-2.0.
//!
//! Maps the host-duplicated section handle, validates the host-stamped header layout before
//! adopting the section and event handles, and exposes bounds-checked atomic read/write and
//! heap-copy helpers.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use rubylight_vdisplay_proto::encode::FrameToken;
use rubylight_vdisplay_proto::encode::au::{self, AuHeader, AuSlot};
use wdk_sys::NTSTATUS;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile};
use windows::Win32::System::Threading::SetEvent;

use crate::worker::{OwnedHandle, OwnedView};

/// Mapped AU section and ready event owned by the driver.
pub struct AuSection {
    view: OwnedView,
    len: usize,
    event: OwnedHandle,
    heap_offset: u32,
    heap_bytes: u32,
}

impl AuSection {
    /// Map `section_raw` (`section_bytes` long) and adopt both handles if the host-stamped
    /// header validates. On `Err`, NOTHING was adopted (the mapping is unmapped and neither
    /// handle is closed, so the host can reap them cleanly).
    pub fn adopt(section_raw: u64, event_raw: u64, section_bytes: u32) -> Result<Self, NTSTATUS> {
        let len = section_bytes as usize;
        if len < au::HEAP_OFFSET + au::HEAP_MIN_BYTES as usize {
            dbglog!("[rlvd] SET_ENCODE: AU section {len} B shorter than minimum layout");
            return Err(crate::STATUS_INVALID_PARAMETER);
        }
        let section_h = HANDLE(section_raw as usize as *mut core::ffi::c_void);
        // SAFETY: `section_h` is a handle value the host duplicated into WUDFHost. A bad
        // handle or too-small section fails `MapViewOfFile` and maps nothing.
        let base = unsafe { MapViewOfFile(section_h, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, len) };
        if base.Value.is_null() {
            dbglog!("[rlvd] SET_ENCODE: MapViewOfFile({len} B) failed; nothing adopted");
            return Err(crate::STATUS_INVALID_PARAMETER);
        }
        // Temporarily wrap as unowned view so we can validate the header without closing
        // `section_h` on validation failure.
        let probe_view =
            // SAFETY: `base.Value` is a valid mapping of `len` bytes created just above.
            unsafe { OwnedView::from_raw(base.Value, OwnedHandle::from_raw(section_h)) };
        let header = read_header_from(probe_view.base(), len);
        let fits =
            au::au_readable(&header) && au::section_bytes(header.heap_bytes) <= section_bytes;
        if !fits {
            dbglog!(
                "[rlvd] SET_ENCODE: AU header unreadable (magic={:#x}, ver={}, heap={})",
                header.magic,
                header.version,
                header.heap_bytes
            );
            // Unmap without closing the host's section handle.
            probe_view.into_unowned();
            return Err(crate::STATUS_INVALID_PARAMETER);
        }
        let event_h = HANDLE(event_raw as usize as *mut core::ffi::c_void);
        // SAFETY: validation succeeded, so the driver now adopts `event_h` as sole closer.
        let event = unsafe { OwnedHandle::from_raw(event_h) };
        Ok(Self {
            view: probe_view,
            len,
            event,
            heap_offset: header.heap_offset,
            heap_bytes: header.heap_bytes,
        })
    }

    pub const fn heap(&self) -> (u32, u32) {
        (self.heap_offset, self.heap_bytes)
    }

    fn u32_at(&self, off: usize) -> &AtomicU32 {
        assert!(off + 4 <= self.len && off.is_multiple_of(4));
        // SAFETY: `self.view.base()` is page-aligned (4096 B) and `off` is 4-aligned inside `self.len`.
        unsafe { &*self.view.base().cast::<AtomicU32>().add(off / 4) }
    }

    fn u64_at(&self, off: usize) -> &AtomicU64 {
        assert!(off + 8 <= self.len && off.is_multiple_of(8));
        // SAFETY: `self.view.base()` is page-aligned (4096 B) and `off` is 8-aligned inside `self.len`.
        unsafe { &*self.view.base().cast::<AtomicU64>().add(off / 8) }
    }

    pub fn slot_state(&self, i: usize) -> &AtomicU32 {
        self.u32_at(au::slot_offset(i) + au::S_STATE)
    }

    pub fn slot(&self, i: usize) -> AuSlot {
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

    pub fn slot_states(&self) -> [u32; au::AU_SLOTS as usize] {
        core::array::from_fn(|i| self.slot_state(i).load(Ordering::Acquire))
    }

    pub fn all_slots(&self) -> [AuSlot; au::AU_SLOTS as usize] {
        core::array::from_fn(|i| self.slot(i))
    }

    pub fn publish_slot(&self, i: usize, slot: &AuSlot) {
        let base = au::slot_offset(i);
        self.u32_at(base + au::S_OFFSET)
            .store(slot.offset, Ordering::Relaxed);
        self.u32_at(base + au::S_LEN)
            .store(slot.len, Ordering::Relaxed);
        self.u32_at(base + au::S_WIRE_SEQ)
            .store(slot.wire_seq, Ordering::Relaxed);
        self.u32_at(base + au::S_SOURCE_SEQ)
            .store(slot.source_seq, Ordering::Relaxed);
        self.u64_at(base + au::S_QPC_PTS)
            .store(slot.qpc_pts, Ordering::Relaxed);
        self.u32_at(base + au::S_FLAGS)
            .store(slot.flags, Ordering::Relaxed);
        self.u64_at(base + au::S_QPC_SUBMIT)
            .store(slot.qpc_submit, Ordering::Relaxed);
        self.u64_at(base + au::S_QPC_PUBLISHED)
            .store(slot.qpc_published, Ordering::Relaxed);
        self.slot_state(i).store(au::PUBLISHED, Ordering::Release);
    }

    #[must_use]
    pub fn write_heap(&self, offset: u32, bytes: &[u8]) -> bool {
        let start = offset as usize;
        let Some(end) = start.checked_add(bytes.len()) else {
            return false;
        };
        let heap_start = self.heap_offset as usize;
        let heap_end = heap_start + self.heap_bytes as usize;
        if start < heap_start || end > heap_end || end > self.len {
            return false;
        }
        // SAFETY: `[start, end)` is within the validated mapped heap, `HeapRing` guarantees
        // no host reader holds `READING` on these bytes, and the encode thread is the sole writer.
        unsafe {
            core::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.view.base().cast::<u8>().add(start),
                bytes.len(),
            );
        }
        true
    }

    pub fn signal_ready(&self) {
        // SAFETY: `self.event` is the live ready event owned by this section.
        unsafe {
            let _ = SetEvent(self.event.as_raw());
        }
    }

    pub fn publish_latest(&self, token: FrameToken) {
        self.u64_at(au::H_LATEST)
            .store(token.pack(), Ordering::Release);
        self.signal_ready();
    }

    pub fn store_encoder_state(&self, state: u32) {
        self.u32_at(au::H_ENCODER_STATE)
            .store(state, Ordering::Release);
    }

    pub fn store_u32(&self, off: usize, v: u32) {
        self.u32_at(off).store(v, Ordering::Relaxed);
    }

    pub fn store_u64(&self, off: usize, v: u64) {
        self.u64_at(off).store(v, Ordering::Relaxed);
    }

    pub fn add_u32(&self, off: usize, n: u32) -> u32 {
        self.u32_at(off).fetch_add(n, Ordering::Relaxed) + n
    }

    pub fn add_u64(&self, off: usize, n: u64) -> u64 {
        self.u64_at(off).fetch_add(n, Ordering::Relaxed) + n
    }
}

fn read_header_from(base: *mut core::ffi::c_void, len: usize) -> AuHeader {
    assert!(len >= au::AU_HEADER_SIZE);
    let u32_at = |off: usize| -> u32 {
        assert!(off + 4 <= len && off.is_multiple_of(4));
        // SAFETY: `base` is page-aligned and `off` is 4-aligned inside the mapped header.
        unsafe { (*base.cast::<AtomicU32>().add(off / 4)).load(Ordering::Relaxed) }
    };
    let u64_at = |off: usize| -> u64 {
        assert!(off + 8 <= len && off.is_multiple_of(8));
        // SAFETY: `base` is page-aligned and `off` is 8-aligned inside the mapped header.
        unsafe { (*base.cast::<AtomicU64>().add(off / 8)).load(Ordering::Relaxed) }
    };
    AuHeader {
        magic: u32_at(au::H_MAGIC),
        version: u32_at(au::H_VERSION),
        heap_offset: u32_at(au::H_HEAP_OFFSET),
        heap_bytes: u32_at(au::H_HEAP_BYTES),
        slot_table_offset: u32_at(au::H_SLOT_TABLE_OFFSET),
        slot_count: u32_at(au::H_SLOT_COUNT),
        latest: u64_at(au::H_LATEST),
        generation: u32_at(au::H_GENERATION),
        wire_seq_base: u32_at(au::H_WIRE_SEQ_BASE),
        encoder_state: u32_at(au::H_ENCODER_STATE),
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
