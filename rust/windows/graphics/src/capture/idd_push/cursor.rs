//! Host side of `rubylight-vdisplay`'s opt-in hardware cursor separation
//! (`rubylight_vdisplay_proto::cursor`).
//!
//! Creates a pagefile-backed shared section (`cursor::SECTION_BYTES`), duplicates it and the
//! capture session's wake event into WUDFHost, and registers it with
//! `IOCTL_SET_HARDWARE_CURSOR` only when the driver reports `CAP_HARDWARE_CURSOR` and the
//! stream wants separated cursor state (`client_cursor` or `frame_warp`).
//!
//! **No-invisible-cursor invariant:** [`CursorChannel::sync`] reports `active = true` ONLY
//! when the shared header's atomic state is [`cursor::State::Active`] both before and after
//! reading the cursor snapshot. Any `Inactive`, `Failed`, or malformed state fails closed
//! (`active = false`, `cursor = None`) so the host keeps the OS cursor visible in video.

use super::{Delivery, Remote, VddControl};
use crate::capture::Device;
use crate::cursor::{self as host_cursor, RawShapeKind};
use anyhow::{Context, Result};
use rubylight_vdisplay_proto::control::{CAP_HARDWARE_CURSOR, SetHardwareCursorRequest};
use rubylight_vdisplay_proto::cursor::{self, Header, ShapeMeta, ShapeType, State as DriverState};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use windows::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::PCWSTR;

/// Monotonic non-zero attachment generations shared across sessions in this process so a
/// closing capture's `IOCTL_CLEAR_HARDWARE_CURSOR` never disarms a newer capture.
static NEXT_GENERATION: AtomicU32 = AtomicU32::new(1);

pub(super) fn next_generation() -> u32 {
    loop {
        let current = NEXT_GENERATION.load(Ordering::Relaxed);
        let next = if current == u32::MAX { 1 } else { current + 1 };
        if NEXT_GENERATION
            .compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return current;
        }
    }
}

/// Whether `idd-push` should opt into hardware cursor separation for `config` on a driver
/// advertising `caps`. Delegates consumer gating to
/// [`butterpollo_media_policy::capture_policy::idd_hardware_cursor`].
pub(super) fn wants_hardware_cursor(
    caps: u32,
    config: &butterpollo_config::config::Config,
) -> bool {
    (caps & CAP_HARDWARE_CURSOR != 0)
        && butterpollo_media_policy::capture_policy::idd_hardware_cursor(config)
}

/// Drops per-cursor HDR white level (`sdr_white_nits`) when the captured desktop surface
/// is SDR (`Pixel::Bgra8`). An SDR surface has no HDR desktop white level to match, and if
/// RTX HDR later upgrades that surface to FP16 scRGB, a stale 80-nit default from
/// `QueryHardwareCursor3` would otherwise override RTX HDR's `sdrWhiteScale` and render a
/// dim cursor.
pub(super) fn sanitize_cursor_for_surface(
    cursor: Option<host_cursor::Cursor>,
    pixel: crate::capture::Pixel,
) -> Option<host_cursor::Cursor> {
    let mut cursor = cursor?;
    if pixel == crate::capture::Pixel::Bgra8 {
        cursor.sdr_white_nits = None;
    }
    Some(cursor)
}

/// Whether `idd-push` may cache a desktop snapshot for cursor-only static-desktop updates.
/// Non-separated frames already have DWM's software cursor baked into the texture and must
/// never be cached (or re-published after hardware cursor activates).
pub(super) const fn should_cache_last_desktop(
    cursor_attached: bool,
    separated_cursor: bool,
) -> bool {
    cursor_attached && separated_cursor
}

/// Shared memory mapping for the cursor header and two ping-pong shape buffers.
pub(super) struct CursorSection {
    pub(super) handle: OwnedHandle,
    base: *mut std::ffi::c_void,
}

// SAFETY: the header is accessed through atomics and the pixel slots are synchronized by the
// per-slot `S_SEQ` sequence lock; the mapping is unmapped once in Drop and the handle is owned.
unsafe impl Send for CursorSection {}
// SAFETY: as above.
unsafe impl Sync for CursorSection {}

impl CursorSection {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: unnamed pagefile-backed mapping of `cursor::SECTION_BYTES`, owned by
        // `OwnedHandle` and unmapped once in Drop.
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                cursor::SECTION_BYTES as u32,
                PCWSTR::null(),
            )?;
            let handle = OwnedHandle::from_raw_handle(handle.0);
            let view = MapViewOfFile(
                HANDLE(handle.as_raw_handle()),
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                cursor::SECTION_BYTES,
            );
            anyhow::ensure!(!view.Value.is_null(), "map the hardware cursor section");
            Ok(Self {
                handle,
                base: view.Value,
            })
        }
    }

    pub(super) fn header(&self) -> Header<'_> {
        // SAFETY: page-aligned mapping of `SECTION_BYTES >= HEADER_BYTES` containing
        // `HEADER_WORDS` aligned `AtomicU64` words.
        let words = unsafe {
            std::slice::from_raw_parts(self.base.cast::<AtomicU64>(), cursor::HEADER_WORDS)
        };
        Header::new(words).expect("cursor section holds a full header")
    }

    /// Copy shape `seq`'s pixel payload into `dst`, returning its metadata only if the slot
    /// stayed committed at `seq` across the entire read.
    pub(super) fn read_shape_into(&self, seq: u64, dst: &mut Vec<u8>) -> Option<ShapeMeta> {
        let header = self.header();
        let (slot, meta) = header.begin_shape_read(seq)?;
        let len = meta.data_bytes as usize;
        if len > cursor::SLOT_BYTES {
            return None;
        }
        dst.resize(len, 0);
        let offset = cursor::slot_pixel_offset(slot);
        // SAFETY: `self.base` maps `cursor::SECTION_BYTES` bytes and `offset + len <=
        // SECTION_BYTES`. Any concurrent overwrite by the driver is caught by
        // `finish_shape_read` below before the caller uses `dst`.
        unsafe {
            let src = self.base.cast::<u8>().add(offset);
            std::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), len);
        }
        if !header.finish_shape_read(slot, seq) {
            return None;
        }
        Some(meta)
    }

    /// Copy the newest committed shape (`header.shape_seq()`) into `dst`, retrying across
    /// concurrent rapid updates by re-reading `header.shape_seq()` on each attempt.
    pub(super) fn read_latest_shape_into(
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

impl Drop for CursorSection {
    fn drop(&mut self) {
        // SAFETY: this value's single view; `self.handle` closes afterward as a struct field.
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.base });
        }
    }
}

/// Snapshot produced by synchronizing with the driver's shared cursor section.
pub(super) struct CursorSync {
    /// True only when the driver confirmed `State::Active` across the read.
    pub(super) active: bool,
    /// True when state, visibility, position, HDR white level, or shape changed since last sync.
    pub(super) changed: bool,
    /// Current GPU cursor texture + metadata when `active` and visible.
    pub(super) cursor: Option<host_cursor::Cursor>,
}

fn map_shape_kind(kind: ShapeType) -> RawShapeKind {
    match kind {
        ShapeType::Alpha => RawShapeKind::Alpha,
        ShapeType::MaskedColor => RawShapeKind::MaskedColor,
        ShapeType::Monochrome => RawShapeKind::Monochrome,
    }
}

fn sdr_white_nits(level: u32) -> Option<f32> {
    (level > 0).then(|| (level as f32).clamp(80.0, 1000.0))
}

/// Active opt-in hardware cursor channel for one `idd_push::Session`.
pub(super) struct CursorChannel {
    section: CursorSection,
    pub(super) generation: u32,
    last_state: DriverState,
    last_pos_seq: u64,
    last_shape_seq: u64,
    warned_failed: bool,
    scratch: Vec<u8>,
    state: host_cursor::State,
}

impl CursorChannel {
    /// Allocate the shared section, duplicate handles into WUDFHost, and register hardware
    /// cursor separation with the driver. On failure, any duplicated remote handles are closed
    /// and the caller continues with DWM's composited cursor.
    pub(super) fn attach(
        control: &dyn VddControl,
        remote: &Remote,
        session_id: u64,
        wake_event: HANDLE,
    ) -> Result<Self> {
        let generation = next_generation();
        let section = CursorSection::new()?;
        section.header().init_host(generation);

        let mut delivery = Delivery {
            remote,
            values: Vec::new(),
            adopted: false,
        };
        let request = SetHardwareCursorRequest {
            session_id,
            generation,
            max_width: cursor::MAX_DIM,
            max_height: cursor::MAX_DIM,
            section_bytes: cursor::SECTION_BYTES as u32,
            section: delivery.send(HANDLE(section.handle.as_raw_handle()))?,
            event: delivery.send(wake_event)?,
        };
        request
            .validate()
            .map_err(|e| anyhow::anyhow!("hardware cursor request: {e}"))?;
        control
            .set_hardware_cursor(&request)
            .context("the Rubylight display driver refused hardware cursor separation")?;
        delivery.adopted = true;

        Ok(Self {
            section,
            generation,
            last_state: DriverState::Inactive,
            last_pos_seq: 0,
            last_shape_seq: 0,
            warned_failed: false,
            scratch: Vec::new(),
            state: host_cursor::State::default(),
        })
    }

    /// Cheap lock-free check for [`super::Session::pending_frame`].
    pub(super) fn pending(&self) -> bool {
        let header = self.section.header();
        let state = header.state();
        if state != self.last_state {
            return true;
        }
        state == DriverState::Active
            && (header.pos_seq() != self.last_pos_seq || header.shape_seq() != self.last_shape_seq)
    }

    /// Whether a visible cursor is currently tracked in local state.
    pub(super) fn shown(&self) -> bool {
        self.last_state == DriverState::Active && self.state.shown()
    }

    pub(super) fn carry(&self) -> host_cursor::Carried {
        self.state.carry()
    }

    pub(super) fn resume(&mut self, gpu: &Device, carried: host_cursor::Carried) -> Result<()> {
        self.state.resume(gpu, carried)
    }

    /// Synchronize local GPU cursor state with the driver's shared memory.
    pub(super) fn sync(&mut self, gpu: &Device) -> Result<CursorSync> {
        let header = self.section.header();
        let before = header.state();
        if !header.valid(self.generation) || before != DriverState::Active {
            if let DriverState::Failed(status) = before
                && !std::mem::replace(&mut self.warned_failed, true)
            {
                tracing::warn!(
                    status = format_args!("{status:#010x}"),
                    "Rubylight virtual display hardware cursor failed; keeping the OS cursor in video"
                );
            }
            let changed = self.last_state != before;
            self.last_state = before;
            self.state.set_hidden();
            return Ok(CursorSync {
                active: false,
                changed,
                cursor: None,
            });
        }
        self.warned_failed = false;

        let Some(pos) = header.read_position() else {
            // Writer stayed mid-update across bounded retries; keep previous snapshot safely
            // only if the driver is still Active.
            let still_active = header.state() == DriverState::Active;
            if !still_active {
                self.last_state = header.state();
                self.state.set_hidden();
            }
            return Ok(CursorSync {
                active: still_active,
                changed: !still_active,
                cursor: still_active.then(|| self.state.snapshot()).flatten(),
            });
        };

        let mut shape_changed = false;
        let white_nits = sdr_white_nits(pos.sdr_white_level);
        if pos.shape_seq != 0 && pos.shape_seq != self.last_shape_seq {
            if let Some((loaded_seq, meta)) = self
                .section
                .read_latest_shape_into(self.last_shape_seq, &mut self.scratch)
            {
                self.state.update_raw(
                    gpu,
                    pos.visible,
                    pos.position_valid.then_some([pos.x, pos.y]),
                    Some((
                        map_shape_kind(meta.shape_type),
                        meta.width,
                        meta.height,
                        meta.pitch,
                        [meta.hotspot_x, meta.hotspot_y],
                        &self.scratch,
                    )),
                    white_nits,
                )?;
                self.last_shape_seq = loaded_seq;
                shape_changed = true;
            } else {
                // Could not read a consistent shape on this pass; update position/visibility
                // only and leave `last_shape_seq` behind so the next pass retries.
                self.state.update_raw(
                    gpu,
                    pos.visible,
                    pos.position_valid.then_some([pos.x, pos.y]),
                    None,
                    white_nits,
                )?;
            }
        } else {
            self.state.update_raw(
                gpu,
                pos.visible,
                pos.position_valid.then_some([pos.x, pos.y]),
                None,
                white_nits,
            )?;
        }

        // Re-check Active after reading position/shape so a concurrent mode commit or
        // unassign never lets a stale cursor hide DWM's software cursor.
        let after = header.state();
        if after != DriverState::Active {
            self.last_state = after;
            self.state.set_hidden();
            return Ok(CursorSync {
                active: false,
                changed: true,
                cursor: None,
            });
        }

        let changed = self.last_state != DriverState::Active
            || pos.pos_seq != self.last_pos_seq
            || shape_changed;
        self.last_state = DriverState::Active;
        self.last_pos_seq = pos.pos_seq;
        Ok(CursorSync {
            active: true,
            changed,
            cursor: self.state.snapshot(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_config::config::Config;

    #[test]
    fn hardware_cursor_opt_in_requires_capability_and_consumer_setting() {
        let default_cfg = Config::default();
        assert!(wants_hardware_cursor(CAP_HARDWARE_CURSOR, &default_cfg));
        assert!(!wants_hardware_cursor(0, &default_cfg));

        let client_cursor_only =
            Config::parse("client_cursor = true\nframe_warp = false\n").unwrap();
        assert!(wants_hardware_cursor(
            CAP_HARDWARE_CURSOR,
            &client_cursor_only
        ));

        let frame_warp_only = Config::parse("client_cursor = false\nframe_warp = true\n").unwrap();
        assert!(wants_hardware_cursor(CAP_HARDWARE_CURSOR, &frame_warp_only));

        let focus_centre_only =
            Config::parse("client_cursor = false\nframe_warp = false\nencoder_focus = centre\n")
                .unwrap();
        assert!(wants_hardware_cursor(
            CAP_HARDWARE_CURSOR,
            &focus_centre_only
        ));

        let focus_static_only =
            Config::parse("client_cursor = false\nframe_warp = false\nencoder_focus = static\n")
                .unwrap();
        assert!(!wants_hardware_cursor(
            CAP_HARDWARE_CURSOR,
            &focus_static_only
        ));

        let mut rtx_video_only =
            Config::parse("client_cursor = false\nframe_warp = false\nrtx_video = true\n").unwrap();
        // Unoffered (e.g. AMD host or missing component): does not arm.
        assert!(!wants_hardware_cursor(CAP_HARDWARE_CURSOR, &rtx_video_only));
        // Offered with intensity = 0: does not arm.
        rtx_video_only.values.insert(
            butterpollo_media_policy::nvidia_enhance::OFFERED_KEY.into(),
            butterpollo_media_policy::nvidia_enhance::ALL.to_string(),
        );
        rtx_video_only
            .values
            .insert("rtx_video_intensity".into(), "0".into());
        assert!(!wants_hardware_cursor(CAP_HARDWARE_CURSOR, &rtx_video_only));
        // Offered with positive intensity: arms.
        rtx_video_only
            .values
            .insert("rtx_video_intensity".into(), "75".into());
        assert!(wants_hardware_cursor(CAP_HARDWARE_CURSOR, &rtx_video_only));

        let mut rtx_hdr_only =
            Config::parse("client_cursor = false\nframe_warp = false\nrtx_hdr = true\n").unwrap();
        rtx_hdr_only.values.insert(
            butterpollo_media_policy::nvidia_enhance::OFFERED_KEY.into(),
            butterpollo_media_policy::nvidia_enhance::ALL.to_string(),
        );
        // Host rtx_hdr with RTX_HDR offered runs and arms hardware cursor separation.
        assert!(wants_hardware_cursor(CAP_HARDWARE_CURSOR, &rtx_hdr_only));
        // With runtime override marker and RTX_HDR offered: also arms.
        rtx_hdr_only.values.insert(
            butterpollo_media_policy::nvidia_enhance::marker("rtx_hdr"),
            "true".into(),
        );
        assert!(wants_hardware_cursor(CAP_HARDWARE_CURSOR, &rtx_hdr_only));
        // Without RTX_HDR offered: does not arm.
        rtx_hdr_only.values.insert(
            butterpollo_media_policy::nvidia_enhance::OFFERED_KEY.into(),
            butterpollo_media_policy::nvidia_enhance::RTX_VIDEO.to_string(),
        );
        assert!(!wants_hardware_cursor(CAP_HARDWARE_CURSOR, &rtx_hdr_only));

        let both_off = Config::parse("client_cursor = false\nframe_warp = false\n").unwrap();
        assert!(!wants_hardware_cursor(CAP_HARDWARE_CURSOR, &both_off));
    }

    #[test]
    fn sanitize_cursor_drops_sdr_white_nits_on_sdr_surface_only() -> Result<()> {
        let gpu = Device::warp_for_test()?;
        let make = |nits: Option<f32>| host_cursor::Cursor::test_rgba(&gpu, [0, 0], nits);
        let sdr =
            sanitize_cursor_for_surface(Some(make(Some(80.0))?), crate::capture::Pixel::Bgra8)
                .expect("cursor kept");
        assert_eq!(sdr.sdr_white_nits, None);

        let hdr_fp16 =
            sanitize_cursor_for_surface(Some(make(Some(240.0))?), crate::capture::Pixel::RgbaF16)
                .expect("cursor kept");
        assert_eq!(hdr_fp16.sdr_white_nits, Some(240.0));

        let hdr_pq =
            sanitize_cursor_for_surface(Some(make(Some(200.0))?), crate::capture::Pixel::Rgba10Pq)
                .expect("cursor kept");
        assert_eq!(hdr_pq.sdr_white_nits, Some(200.0));

        assert!(sanitize_cursor_for_surface(None, crate::capture::Pixel::RgbaF16).is_none());
        Ok(())
    }

    #[test]
    fn cursor_section_reads_committed_ping_pong_shapes_and_hdr_white_level() -> Result<()> {
        let section = CursorSection::new()?;
        let header = section.header();
        header.init_host(11);
        assert!(header.valid(11));
        assert_eq!(header.state(), DriverState::Inactive);

        // Simulate driver publishing an alpha 2x1 cursor in slot 1.
        let seq = header.next_shape_seq();
        let slot = header.begin_shape_write(seq);
        let pixels: [u8; 8] = [10, 20, 30, 255, 40, 50, 60, 128];
        // SAFETY: test owns the single `CursorSection` mapping; offset + len fits `SECTION_BYTES`.
        unsafe {
            let dst = section
                .base
                .cast::<u8>()
                .add(cursor::slot_pixel_offset(slot));
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), dst, pixels.len());
        }
        let meta = ShapeMeta {
            seq,
            shape_id: 7,
            shape_type: ShapeType::Alpha,
            width: 2,
            height: 1,
            pitch: 8,
            data_bytes: 8,
            hotspot_x: 1,
            hotspot_y: 0,
        };
        header.commit_shape_write(slot, meta);
        header.publish_position(true, true, 120, 240, 5, 3, 240);
        header.set_state(DriverState::Active);

        let mut buf = Vec::new();
        let got_meta = section
            .read_shape_into(seq, &mut buf)
            .expect("committed shape reads cleanly");
        assert_eq!(got_meta, meta);
        assert_eq!(buf, pixels);
        assert_eq!(sdr_white_nits(240), Some(240.0));
        assert_eq!(sdr_white_nits(0), None);
        assert_eq!(sdr_white_nits(50), Some(80.0));
        assert_eq!(sdr_white_nits(2000), Some(1000.0));
        Ok(())
    }

    #[test]
    fn cursor_generations_are_monotonic_and_nonzero() {
        let a = next_generation();
        let b = next_generation();
        assert_ne!(a, 0);
        assert_ne!(b, 0);
        assert_ne!(a, b);
    }

    #[test]
    fn last_desktop_is_only_cached_when_cursor_is_attached_and_separated() {
        assert!(!should_cache_last_desktop(false, false));
        assert!(!should_cache_last_desktop(false, true));
        assert!(!should_cache_last_desktop(true, false));
        assert!(should_cache_last_desktop(true, true));
    }

    #[test]
    fn read_latest_shape_recovers_after_rapid_slot_overwrite() -> Result<()> {
        let section = CursorSection::new()?;
        let header = section.header();
        header.init_host(19);

        let write_shape = |pixel: u8, shape_id: u32| -> (u64, ShapeMeta, [u8; 4]) {
            let seq = header.next_shape_seq();
            let slot = header.begin_shape_write(seq);
            let pixels = [pixel, pixel.wrapping_add(1), pixel.wrapping_add(2), 255];
            // SAFETY: test owns the single `CursorSection` mapping; offset + len fits `SECTION_BYTES`.
            unsafe {
                let dst = section
                    .base
                    .cast::<u8>()
                    .add(cursor::slot_pixel_offset(slot));
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), dst, pixels.len());
            }
            let meta = ShapeMeta {
                seq,
                shape_id,
                shape_type: ShapeType::Alpha,
                width: 1,
                height: 1,
                pitch: 4,
                data_bytes: 4,
                hotspot_x: 0,
                hotspot_y: 0,
            };
            header.commit_shape_write(slot, meta);
            (seq, meta, pixels)
        };

        // Write three shapes back-to-back so seq 1's ping-pong slot is overwritten by seq 3.
        let (seq1, _, _) = write_shape(10, 1);
        let (_seq2, _, _) = write_shape(20, 2);
        let (seq3, meta3, pixels3) = write_shape(30, 3);

        let mut buf = Vec::new();
        assert!(section.read_shape_into(seq1, &mut buf).is_none());
        let (got_seq, got_meta) = section
            .read_latest_shape_into(0, &mut buf)
            .expect("latest committed shape is readable after older slot overwrite");
        assert_eq!(got_seq, seq3);
        assert_eq!(got_meta, meta3);
        assert_eq!(buf, pixels3);
        assert!(section.read_latest_shape_into(seq3, &mut buf).is_none());
        Ok(())
    }
}
