//! CPU-only host hardware cursor channel for zero-copy in-driver VDD encoding.
//!
//! Attaches `rubylight-vdisplay`'s opt-in hardware cursor section (`IOCTL_SET_HARDWARE_CURSOR`)
//! without opening a host D3D11 capture device, decodes cursor shapes into CPU RGBA buffers for
//! `ClientCursor::note_with_position`, and enforces the no-invisible-cursor invariant:
//! [`VddCursorSync::active`] is `true` only when the shared header's atomic state is
//! [`rubylight_vdisplay_proto::cursor::State::Active`] both before and after reading.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use anyhow::{Context, Result};
use rubylight_vdisplay_proto::control::{CAP_HARDWARE_CURSOR, SetHardwareCursorRequest};
use rubylight_vdisplay_proto::cursor::{self, Header, ShapeMeta, ShapeType, State as DriverState};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::PCWSTR;

use crate::capture::idd_push::{Remote, VddControl};
use crate::cursor::{RawShapeKind, decode_raw};

/// Monotonic non-zero hardware-cursor attachment generations distinct from `idd-push`
/// (high bit set so concurrent/sequential handoffs never collide on generation IDs).
static NEXT_CURSOR_GEN: AtomicU32 = AtomicU32::new(1);

fn next_cursor_generation() -> u32 {
    loop {
        let cur = NEXT_CURSOR_GEN.fetch_add(1, Ordering::Relaxed) & 0x7FFF_FFFF;
        if cur != 0 {
            return cur | 0x8000_0000;
        }
    }
}

/// CPU-decoded hardware pointer snapshot for `ClientCursor::note_with_position`.
#[derive(Clone)]
pub struct VddCursorSnapshot {
    pub width: u32,
    pub height: u32,
    pub position: [i32; 2],
    pub hotspot: [i32; 2],
    pub logic: bool,
    pub pixels: Arc<[u8]>,
}

/// Outcome of polling the driver's hardware cursor section.
#[derive(Default)]
pub struct VddCursorSync {
    /// True only while the driver confirmed `State::Active` across the read.
    pub active: bool,
    /// True when state, visibility, position, or shape changed since the previous sync.
    pub changed: bool,
    /// Visible cursor shape and position when `active && visible`.
    pub pointer: Option<VddCursorSnapshot>,
}

struct OwnedHandle(HANDLE);
// SAFETY: Win32 kernel handles are process-wide tokens owned exclusively and closed once on Drop.
unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: sole owner of `self.0`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct MappedCursorSection {
    handle: OwnedHandle,
    base: MEMORY_MAPPED_VIEW_ADDRESS,
}
// SAFETY: shared section is accessed exclusively through atomics + seqlock validation; unmapped once in Drop.
unsafe impl Send for MappedCursorSection {}

impl MappedCursorSection {
    fn create(sa: &SECURITY_ATTRIBUTES) -> Result<Self> {
        // SAFETY: `sa` points at a live security descriptor for this call; handle is owned.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(sa),
                PAGE_READWRITE,
                0,
                cursor::SECTION_BYTES as u32,
                PCWSTR::null(),
            )
            .context("CreateFileMappingW(VDD hardware cursor)")?
        };
        let handle = OwnedHandle(handle);
        // SAFETY: `handle.0` is a live pagefile section of `cursor::SECTION_BYTES` bytes.
        let base =
            unsafe { MapViewOfFile(handle.0, FILE_MAP_ALL_ACCESS, 0, 0, cursor::SECTION_BYTES) };
        if base.Value.is_null() {
            return Err(windows::core::Error::from_thread())
                .context("MapViewOfFile(VDD hardware cursor)");
        }
        Ok(Self { handle, base })
    }

    fn header(&self) -> Header<'_> {
        // SAFETY: page-aligned mapping of `SECTION_BYTES >= HEADER_BYTES` containing `HEADER_WORDS` aligned AtomicU64s.
        let words = unsafe {
            std::slice::from_raw_parts(self.base.Value.cast::<AtomicU64>(), cursor::HEADER_WORDS)
        };
        Header::new(words).expect("cursor section holds a full header")
    }

    fn read_shape_into(&self, seq: u64, dst: &mut Vec<u8>) -> Option<ShapeMeta> {
        let header = self.header();
        let (slot, meta) = header.begin_shape_read(seq)?;
        let len = meta.data_bytes as usize;
        if len > cursor::SLOT_BYTES {
            return None;
        }
        dst.resize(len, 0);
        let offset = cursor::slot_pixel_offset(slot);
        // SAFETY: `offset + len <= cursor::SECTION_BYTES`; torn reads are rejected by `finish_shape_read`.
        unsafe {
            let src = self.base.Value.cast::<u8>().add(offset);
            std::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), len);
        }
        if !header.finish_shape_read(slot, seq) {
            return None;
        }
        Some(meta)
    }

    fn read_latest_shape_into(
        &self,
        already_seen: u64,
        dst: &mut Vec<u8>,
    ) -> Option<(u64, ShapeMeta)> {
        let header = self.header();
        for _ in 0..4 {
            let seq = header.shape_seq();
            if seq == 0 || seq == already_seen {
                return None;
            }
            if let Some(meta) = self.read_shape_into(seq, dst) {
                return Some((seq, meta));
            }
            std::hint::spin_loop();
        }
        None
    }
}

impl Drop for MappedCursorSection {
    fn drop(&mut self) {
        if !self.base.Value.is_null() {
            // SAFETY: sole owner of `self.base`; unmapped before `handle` drops.
            unsafe {
                let _ = UnmapViewOfFile(self.base);
            }
        }
    }
}

fn map_shape_kind(kind: ShapeType) -> RawShapeKind {
    match kind {
        ShapeType::Alpha => RawShapeKind::Alpha,
        ShapeType::MaskedColor => RawShapeKind::MaskedColor,
        ShapeType::Monochrome => RawShapeKind::Monochrome,
    }
}

/// Decoded latest shape kept across position-only updates.
struct CachedShape {
    width: u32,
    height: u32,
    hotspot: [i32; 2],
    logic: bool,
    pixels: Arc<[u8]>,
}

/// Active hardware-cursor channel attached to a [`super::VddEncoderSession`].
pub(super) struct VddCursorChannel {
    section: MappedCursorSection,
    wake_event: OwnedHandle,
    generation: u32,
    last_state: DriverState,
    last_pos_seq: u64,
    last_shape_seq: u64,
    warned_failed: bool,
    scratch: Vec<u8>,
    shape: Option<CachedShape>,
    visible: bool,
    position: [i32; 2],
}

impl VddCursorChannel {
    pub(super) fn attach(
        control: &dyn VddControl,
        remote: &Remote,
        session_id: u64,
        sa: &SECURITY_ATTRIBUTES,
    ) -> Result<Self> {
        anyhow::ensure!(
            control.caps() & CAP_HARDWARE_CURSOR != 0,
            "rubylight-vdisplay does not report CAP_HARDWARE_CURSOR"
        );
        let generation = next_cursor_generation();
        let section = MappedCursorSection::create(sa)?;
        section.header().init_host(generation);
        // SAFETY: `sa` is valid for this call; returned auto-reset event is owned here.
        let wake_event = OwnedHandle(
            unsafe { CreateEventW(Some(sa), false, false, PCWSTR::null()) }
                .context("CreateEventW(VDD hardware cursor)")?,
        );
        let remote_section = remote.duplicate(section.handle.0)?;
        let remote_event = match remote.duplicate(wake_event.0) {
            Ok(h) => h,
            Err(err) => {
                remote.close(remote_section);
                return Err(err);
            }
        };
        let request = SetHardwareCursorRequest {
            session_id,
            generation,
            max_width: cursor::MAX_DIM,
            max_height: cursor::MAX_DIM,
            section_bytes: cursor::SECTION_BYTES as u32,
            section: remote_section,
            event: remote_event,
        };
        if let Err(err) = control.set_hardware_cursor(&request) {
            remote.close(remote_section);
            remote.close(remote_event);
            return Err(err).context("IOCTL_SET_HARDWARE_CURSOR failed for vdd_direct");
        }
        Ok(Self {
            section,
            wake_event,
            generation,
            last_state: DriverState::Inactive,
            last_pos_seq: 0,
            last_shape_seq: 0,
            warned_failed: false,
            scratch: Vec::new(),
            shape: None,
            visible: false,
            position: [0, 0],
        })
    }

    pub(super) const fn generation(&self) -> u32 {
        self.generation
    }

    pub(super) const fn event_raw(&self) -> HANDLE {
        self.wake_event.0
    }

    fn current_snapshot(&self) -> Option<VddCursorSnapshot> {
        if !self.visible {
            return None;
        }
        let shape = self.shape.as_ref()?;
        Some(VddCursorSnapshot {
            width: shape.width,
            height: shape.height,
            position: self.position,
            hotspot: shape.hotspot,
            logic: shape.logic,
            pixels: shape.pixels.clone(),
        })
    }

    pub(super) fn sync(&mut self) -> VddCursorSync {
        let header = self.section.header();
        let before = header.state();
        if !header.valid(self.generation) || before != DriverState::Active {
            if let DriverState::Failed(status) = before
                && !std::mem::replace(&mut self.warned_failed, true)
            {
                tracing::warn!(
                    status = format_args!("{status:#010x}"),
                    "Rubylight virtual display hardware cursor failed during in-driver encode; keeping OS cursor in video"
                );
            }
            let changed = self.last_state != before;
            self.last_state = before;
            self.visible = false;
            return VddCursorSync {
                active: false,
                changed,
                pointer: None,
            };
        }
        self.warned_failed = false;

        let Some(pos) = header.read_position() else {
            let still_active = header.state() == DriverState::Active;
            if !still_active {
                self.last_state = header.state();
                self.visible = false;
            }
            return VddCursorSync {
                active: still_active,
                changed: !still_active,
                pointer: still_active.then(|| self.current_snapshot()).flatten(),
            };
        };

        let mut shape_changed = false;
        if pos.shape_seq != 0
            && pos.shape_seq != self.last_shape_seq
            && let Some((loaded_seq, meta)) = self
                .section
                .read_latest_shape_into(self.last_shape_seq, &mut self.scratch)
            && let Ok(decoded) = decode_raw(
                map_shape_kind(meta.shape_type),
                meta.width,
                meta.height,
                meta.pitch,
                &self.scratch,
            )
        {
            self.shape = Some(CachedShape {
                width: decoded.width,
                height: decoded.height,
                hotspot: [meta.hotspot_x, meta.hotspot_y],
                logic: decoded.logic,
                pixels: Arc::from(decoded.pixels),
            });
            self.last_shape_seq = loaded_seq;
            shape_changed = true;
        }
        self.visible = pos.visible;
        if pos.position_valid {
            self.position = [pos.x, pos.y];
        }

        // Re-check Active after reading position and shape (no-invisible-cursor invariant).
        let after = header.state();
        if after != DriverState::Active {
            self.last_state = after;
            self.visible = false;
            return VddCursorSync {
                active: false,
                changed: true,
                pointer: None,
            };
        }

        let changed = self.last_state != DriverState::Active
            || pos.pos_seq != self.last_pos_seq
            || shape_changed;
        self.last_state = DriverState::Active;
        self.last_pos_seq = pos.pos_seq;
        VddCursorSync {
            active: true,
            changed,
            pointer: self.current_snapshot(),
        }
    }
}
