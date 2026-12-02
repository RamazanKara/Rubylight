//! The in-driver encode worker thread (`rlvd-encode`): pipelined submit-before-poll loop
//! over [`EncodePool`] and [`AmfEncoder`], publishing compressed AUs into [`AuSection`].
//!
//! Adapted from punktfunk's `pf-vdisplay` `encode/thread.rs` and `pf-encode-session`
//! `drive.rs` by Enrico Bühler (unom), MIT OR Apache-2.0.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rubylight_vdisplay_proto::encode::au::{self, AuSlot, HeapRing};
use rubylight_vdisplay_proto::encode::{
    FrameToken, SetEncodeReply, backend, driver_status, flags, reply_status,
};
use windows::Win32::System::Threading::{SetEvent, WaitForMultipleObjects};

use super::amf::{AmfEncoder, EncodedAu};
use super::nvenc::NvencEncoder;
use super::pool::EncodePool;
use super::section::AuSection;
use super::{Ctl, EncodeSession};
use crate::direct_3d_device::Direct3DDevice;
use crate::frame_ring::qpc_now;
use crate::monitor::Monitor;
use crate::worker::{Mmcss, OwnedHandle};

enum DriverEncoder {
    Amf(Box<AmfEncoder>),
    Nvenc(NvencEncoder),
}

impl DriverEncoder {
    fn backend_wire(&self) -> u32 {
        match self {
            Self::Amf(_) => backend::AMF,
            Self::Nvenc(_) => backend::NVENC,
        }
    }

    fn dxgi_format(&self) -> windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT {
        match self {
            Self::Amf(e) => e.dxgi_format(),
            Self::Nvenc(e) => e.dxgi_format(),
        }
    }

    fn applied_bitrate_kbps(&self) -> u32 {
        match self {
            Self::Amf(e) => e.applied_bitrate_kbps(),
            Self::Nvenc(e) => e.applied_bitrate_kbps(),
        }
    }

    fn reply_flags(&self) -> u32 {
        match self {
            Self::Amf(e) => e.reply_flags(),
            Self::Nvenc(e) => e.reply_flags(),
        }
    }

    fn ready_event_raw(&self) -> windows::Win32::Foundation::HANDLE {
        match self {
            Self::Amf(e) => e.ready_event_raw(),
            Self::Nvenc(e) => e.ready_event_raw(),
        }
    }

    fn in_flight(&self) -> usize {
        match self {
            Self::Amf(e) => e.in_flight(),
            Self::Nvenc(e) => e.in_flight(),
        }
    }

    fn request_keyframe(&mut self) {
        match self {
            Self::Amf(e) => e.request_keyframe(),
            Self::Nvenc(e) => e.request_keyframe(),
        }
    }

    fn invalidate_ref_frames(&mut self, first: u64, last: u64) {
        match self {
            Self::Amf(e) => e.request_keyframe(),
            Self::Nvenc(e) => e.invalidate_ref_frames(first, last),
        }
    }

    fn reconfigure_bitrate(&mut self, kbps: u32) -> u32 {
        match self {
            Self::Amf(e) => e.reconfigure_bitrate(kbps),
            Self::Nvenc(e) => e.reconfigure_bitrate(kbps),
        }
    }

    fn set_hdr_meta(&mut self, bytes: [u8; 28]) {
        if let Self::Amf(e) = self {
            e.set_hdr_meta(bytes);
        }
    }

    fn set_max_au_bytes(&mut self, bytes: u32) {
        if let Self::Amf(e) = self {
            e.set_max_au_bytes(bytes);
        }
    }

    fn max_au_bytes(&self) -> u32 {
        match self {
            Self::Amf(e) => e.max_au_bytes(),
            Self::Nvenc(_) => 0,
        }
    }

    fn flush(&mut self) {
        match self {
            Self::Amf(e) => e.flush(),
            Self::Nvenc(e) => e.flush(),
        }
    }

    fn submit(
        &mut self,
        frame: super::pool::TakenFrame,
        present_qpc: u64,
        submit_qpc: u64,
        repeat: bool,
        wire_seq: u64,
    ) -> Result<bool, i32> {
        match self {
            Self::Amf(e) => e.submit(frame, present_qpc, submit_qpc, repeat),
            Self::Nvenc(e) => e.submit(frame, present_qpc, submit_qpc, repeat, wire_seq),
        }
    }

    fn poll_ready(&mut self) -> Result<Option<EncodedAu>, String> {
        match self {
            Self::Amf(e) => e.poll_ready(),
            Self::Nvenc(e) => e.poll_ready(),
        }
    }
}

/// Maximum frames in flight inside the hardware encoder (2 keeps VCN saturated).
const MAX_INFLIGHT: usize = 2;

/// Bounded wait when stopping `rlvd-encode`; a thread wedged inside a vendor driver call is
/// detached and counted in `AuHeader::detached` so IOCTL teardown never deadlocks WUDFHost.
/// Sized above AMF's 50 ms `QueryTimeout` + 4K multi-slice `Flush`/`Terminate` teardown time.
const STOP_BOUND: Duration = Duration::from_millis(1000);

/// Wake interval for checking stop/telemetry when idle.
const IDLE_WAIT_MS: u32 = 50;

pub struct ThreadCtx {
    pub session: Arc<EncodeSession>,
    pub monitor: Weak<Monitor>,
    pub device: Arc<Direct3DDevice>,
    pub pool: Arc<EncodePool>,
    pub opened: SyncSender<SetEncodeReply>,
}

pub struct EncodeThread {
    stop: Arc<AtomicBool>,
    stop_event: Arc<OwnedHandle>,
    join: Option<JoinHandle<()>>,
}

impl EncodeThread {
    pub fn spawn(ctx: ThreadCtx) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_event = Arc::new(OwnedHandle::event(true)?);
        let t_stop = stop.clone();
        let t_stop_event = stop_event.clone();
        let join = std::thread::Builder::new()
            .name("rlvd-encode".into())
            .spawn(move || {
                let _mmcss = Mmcss::distribution("encode");
                run_thread(ctx, t_stop, t_stop_event);
            })
            .ok()?;
        Some(Self {
            stop,
            stop_event,
            join: Some(join),
        })
    }

    /// Stop `rlvd-encode` within [`STOP_BOUND`]; detach and count if wedged.
    /// Returns `true` if the thread joined cleanly, `false` if detached.
    #[must_use]
    pub fn stop(mut self, section: &AuSection) -> bool {
        self.stop.store(true, Ordering::Release);
        // SAFETY: `self.stop_event` is owned and live until `self` drops.
        unsafe {
            let _ = SetEvent(self.stop_event.as_raw());
        }
        let Some(handle) = self.join.take() else {
            return true;
        };
        let deadline = Instant::now() + STOP_BOUND;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        if handle.is_finished() {
            let _ = handle.join();
            true
        } else {
            let count = section.add_u32(au::H_DETACHED, 1);
            section.store_encoder_state(au::ENCODER_WEDGED);
            section.signal_ready();
            dbglog!(
                "[rlvd] encode thread wedged past {} ms; detached (total={count})",
                STOP_BOUND.as_millis()
            );
            // Leave `handle` detached without blocking WUDFHost.
            false
        }
    }
}

fn open_backend_with_req(
    device: &Direct3DDevice,
    req: &rubylight_vdisplay_proto::encode::SetEncodeRequest,
    generation: u32,
    surface_dxgi_format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    pool: Arc<EncodePool>,
) -> Result<DriverEncoder, SetEncodeReply> {
    let try_amf = req.backend == backend::AUTO || req.backend == backend::AMF;
    let try_nvenc = req.backend == backend::AUTO || req.backend == backend::NVENC;

    if try_amf && super::amf::probe_amd_adapter(&device.device).is_some() {
        return match AmfEncoder::open(&device.device, req, surface_dxgi_format, pool) {
            Ok(enc) => Ok(DriverEncoder::Amf(Box::new(enc))),
            Err((code, stage)) => {
                dbglog!("[rlvd] in-driver AMF open declined at {stage}: {code}");
                let status = if matches!(stage, "not-amd" | "amfrt-load" | "yuv444-unsupported") {
                    reply_status::NO_BACKEND
                } else {
                    reply_status::OPEN_FAILED
                };
                Err(SetEncodeReply {
                    status,
                    generation,
                    hresult: code,
                    ..SetEncodeReply::default()
                })
            }
        };
    }

    if try_nvenc && super::nvenc::probe_nvidia_adapter(&device.device).is_some() {
        return match NvencEncoder::open(&device.device, req, surface_dxgi_format, pool) {
            Ok(enc) => Ok(DriverEncoder::Nvenc(enc)),
            Err((code, stage)) => {
                dbglog!("[rlvd] in-driver NVENC open declined at {stage}: {code}");
                let status = if stage == "not-nvidia" || stage == "nvenc-load" {
                    reply_status::NO_BACKEND
                } else {
                    reply_status::OPEN_FAILED
                };
                Err(SetEncodeReply {
                    status,
                    generation,
                    hresult: code,
                    ..SetEncodeReply::default()
                })
            }
        };
    }

    Err(SetEncodeReply {
        status: reply_status::NO_BACKEND,
        generation,
        ..SetEncodeReply::default()
    })
}

fn open_backend(
    device: &Direct3DDevice,
    session: &EncodeSession,
    surface_dxgi_format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    pool: Arc<EncodePool>,
) -> Result<DriverEncoder, SetEncodeReply> {
    open_backend_with_req(
        device,
        &session.request,
        session.generation,
        surface_dxgi_format,
        pool,
    )
}

fn run_thread(ctx: ThreadCtx, stop: Arc<AtomicBool>, stop_event: Arc<OwnedHandle>) {
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    };

    let session = ctx.session;
    let pool = ctx.pool;
    let generation = session.generation;
    let req = session.request;
    let initial_fmt = if req.flags & flags::HDR != 0 {
        DXGI_FORMAT_R16G16B16A16_FLOAT
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM
    };

    let mut enc = match open_backend(&ctx.device, &session, initial_fmt, pool.clone()) {
        Ok(enc) => {
            let reply = SetEncodeReply {
                status: reply_status::OK,
                backend_used: enc.backend_wire(),
                applied_bitrate_kbps: enc.applied_bitrate_kbps(),
                flags: enc.reply_flags(),
                generation,
                hresult: 0,
                detail_code: 0,
            };
            session
                .section
                .store_u32(au::H_APPLIED_BITRATE_KBPS, enc.applied_bitrate_kbps());
            session.section.store_encoder_state(au::ENCODER_OPEN);
            let _ = ctx.opened.send(reply);
            enc
        }
        Err(reply) => {
            session.section.store_encoder_state(au::ENCODER_CLOSED);
            let _ = ctx.opened.send(reply);
            return;
        }
    };

    // At >125 Hz (e.g. 144/165/240 Hz), holding `Place::Direct` across an encode would block
    // `IddCxSwapChainFinishedProcessingFrame` and serialize DWM + AMF to depth 1. Use the
    // in-driver 3-slot GPU `CopyResource` pool (~0.15 ms on the same D3D11 device, zero
    // cross-process hop) so DWM runs at full refresh and AMF pipelines MAX_INFLIGHT = 2 across
    // dual VCN engines.
    let allow_bypass = (req.flags & flags::ALLOW_BYPASS != 0) && req.fps_millihz <= 125_000;
    pool.set_live(generation, true, allow_bypass, req.width, req.height);

    let (heap_off, heap_bytes) = session.section.heap();
    let mut ring = HeapRing::resume(heap_off, heap_bytes, &session.section.all_slots());
    let mut wire_seq = session.wire_seq_base.load(Ordering::Acquire);
    let mut publish_seq: u32 = 0;
    let mut pending_keyframe = false;
    let mut pending_recovery_anchor = false;
    let mut draining_for_format = false;
    let mut wedged = false;

    let stop_h = stop_event.as_raw();
    let mut wait_handles = [stop_h, pool.frame_event_raw(), enc.ready_event_raw()];

    while !stop.load(Ordering::Acquire) {
        if ctx.device.is_removed() || ctx.monitor.upgrade().is_none() {
            session
                .section
                .store_u32(au::H_DRIVER_STATUS, driver_status::DEVICE_REMOVED);
            session.section.store_encoder_state(au::ENCODER_WEDGED);
            wedged = true;
            break;
        }

        // 1. Drain control ops queued by `IOCTL_ENCODE_CTL`.
        for ctl in session.take_ctl() {
            match ctl {
                Ctl::RequestKeyframe => {
                    enc.request_keyframe();
                    pending_keyframe = true;
                }
                Ctl::InvalidateRefFrames(first, last) => {
                    enc.invalidate_ref_frames(first, last);
                    pending_keyframe = true;
                    pending_recovery_anchor = true;
                }
                Ctl::ReconfigureBitrate(kbps) => {
                    let applied = enc.reconfigure_bitrate(kbps);
                    session
                        .section
                        .store_u32(au::H_APPLIED_BITRATE_KBPS, applied);
                }
                Ctl::SetHdrMeta(bytes) => {
                    enc.set_hdr_meta(bytes);
                }
                Ctl::SetMaxAuBytes(bytes) => {
                    enc.set_max_au_bytes(bytes);
                }
                Ctl::Flush => {
                    enc.flush();
                }
            }
        }

        let mut progressed = false;

        if draining_for_format && enc.in_flight() == 0 {
            draining_for_format = false;
        }

        // 2. Submit before poll whenever pipeline has room and AU slot table has free room.
        let has_au_room = session.section.slot_states().contains(&au::FREE);
        if !draining_for_format && has_au_room && enc.in_flight() < MAX_INFLIGHT {
            let (taken, shed) = pool.take_within(generation, 1);
            if shed > 0 {
                session.section.add_u64(au::H_DROPPED_TOTAL, shed);
            }
            let frame = match taken {
                Some(f) => Some((f, false)),
                None if pending_keyframe => pool.take_republish(generation).map(|f| (f, true)),
                None => None,
            };
            if let Some((frame, repeat)) = frame {
                let slot = frame.slot;
                if frame.format != enc.dxgi_format() {
                    let target_fmt = frame.format;
                    // Release the slot (and any `Place::Direct` hold) BEFORE reopening AMF so
                    // DWM never stalls past `BYPASS_HOLD_MS` while AMF initializes.
                    drop(frame);
                    pool.release(generation, slot);
                    if enc.in_flight() > 0 {
                        // Fall through to step 3 so in-flight frames drain instead of livelocking.
                        draining_for_format = true;
                    } else {
                        dbglog!(
                            "[rlvd] swap-chain format {:?} != encoder {:?}; reopening encoder",
                            target_fmt.0,
                            enc.dxgi_format().0
                        );
                        let mut live_req = req;
                        live_req.bitrate_kbps = enc.applied_bitrate_kbps().max(500);
                        live_req.max_au_bytes = enc.max_au_bytes();
                        match open_backend_with_req(
                            &ctx.device,
                            &live_req,
                            generation,
                            target_fmt,
                            pool.clone(),
                        ) {
                            Ok(new_enc) => {
                                enc = new_enc;
                                wait_handles[2] = enc.ready_event_raw();
                                continue;
                            }
                            Err(reply) => {
                                session
                                    .section
                                    .store_u32(au::H_DRIVER_STATUS, driver_status::SUBMIT_FAILED);
                                session
                                    .section
                                    .store_u32(au::H_DRIVER_STATUS_DETAIL, reply.hresult as u32);
                                session.section.store_encoder_state(au::ENCODER_WEDGED);
                                wedged = true;
                                dbglog!(
                                    "[rlvd] encode format reopen declined: status={} hr={}",
                                    reply.status,
                                    reply.hresult
                                );
                                break;
                            }
                        }
                    }
                } else {
                    let submit_qpc = qpc_now();
                    let pts_qpc = if frame.present_qpc != 0 {
                        frame.present_qpc
                    } else {
                        submit_qpc
                    };
                    let submit_wire_seq = u64::from(wire_seq.wrapping_add(enc.in_flight() as u32));
                    match enc.submit(frame, pts_qpc, submit_qpc, repeat, submit_wire_seq) {
                        Ok(true) => {
                            pending_keyframe = false;
                            progressed = true;
                        }
                        Ok(false) => {
                            // AMF_INPUT_FULL: return slot and poll outputs first.
                            pool.release(generation, slot);
                        }
                        Err(code) => {
                            pool.release(generation, slot);
                            session
                                .section
                                .store_u32(au::H_DRIVER_STATUS, driver_status::SUBMIT_FAILED);
                            session
                                .section
                                .store_u32(au::H_DRIVER_STATUS_DETAIL, code as u32);
                            session.section.store_encoder_state(au::ENCODER_WEDGED);
                            wedged = true;
                            dbglog!("[rlvd] encode submit fatal error: {code}");
                            break;
                        }
                    }
                }
            }
        }

        // 3. Drain all finished AUs ready from the retrieve thread.
        loop {
            match enc.poll_ready() {
                Ok(Some(au)) => {
                    progressed = true;
                    // Return the pool slot / release `DIRECT` bypass hold once the final unit
                    // of the frame has been retrieved.
                    if au.last {
                        pool.release(generation, au.slot);
                    }
                    let recovery_anchor = au.first && std::mem::take(&mut pending_recovery_anchor);
                    if publish_au(
                        &session,
                        &mut ring,
                        &mut wire_seq,
                        &mut publish_seq,
                        &au,
                        recovery_anchor,
                        &pool,
                    ) {
                        session.section.store_encoder_state(au::ENCODER_ENCODING);
                    } else {
                        // Dropped AU leaves a gap in encoder reference state; advance `wire_seq`
                        // and force a recovery IDR so the decoder never references a missing frame.
                        wire_seq = wire_seq.wrapping_add(1);
                        enc.request_keyframe();
                        pending_keyframe = true;
                    }
                }
                Ok(None) => break,
                Err(msg) => {
                    dbglog!("[rlvd] encode poll fatal error: {msg}");
                    session
                        .section
                        .store_u32(au::H_DRIVER_STATUS, driver_status::POLL_FAILED);
                    session.section.store_encoder_state(au::ENCODER_WEDGED);
                    wedged = true;
                    stop.store(true, Ordering::Release);
                    break;
                }
            }
        }

        if !progressed && !stop.load(Ordering::Acquire) {
            // SAFETY: all 3 handles remain live for the duration of `run_thread`.
            let _ = unsafe { WaitForMultipleObjects(&wait_handles, false, IDLE_WAIT_MS) };
        }
    }

    pool.set_live(generation, false, false, 0, 0);
    pool.reclaim(generation);
    drop(enc);
    if wedged {
        session.section.store_encoder_state(au::ENCODER_WEDGED);
        session.section.signal_ready();
    } else {
        session.section.store_encoder_state(au::ENCODER_CLOSED);
    }
}

fn publish_au(
    session: &EncodeSession,
    ring: &mut HeapRing,
    wire_seq: &mut u32,
    publish_seq: &mut u32,
    au: &EncodedAu,
    recovery_anchor: bool,
    pool: &EncodePool,
) -> bool {
    let len = u32::try_from(au.bytes.len()).unwrap_or(u32::MAX);
    let states = session.section.slot_states();
    let Some((slot_idx, offset)) = ring.take(len, &states) else {
        session.section.add_u64(au::H_DROPPED_TOTAL, 1);
        return false;
    };
    if !session.section.write_heap(offset, &au.bytes) {
        session.section.add_u64(au::H_DROPPED_TOTAL, 1);
        return false;
    }
    let now_qpc = qpc_now();
    let mut slot_flags = 0u32;
    if au.first {
        slot_flags |= au::AU_FIRST;
    }
    if au.last {
        slot_flags |= au::AU_LAST;
    }
    if au.keyframe {
        slot_flags |= au::AU_KEYFRAME;
    }
    if au.repeat {
        slot_flags |= au::AU_REPEAT;
    }
    if recovery_anchor {
        slot_flags |= au::AU_RECOVERY_ANCHOR;
    }
    let rec = AuSlot {
        offset,
        len,
        wire_seq: *wire_seq,
        source_seq: au.source_seq as u32,
        qpc_pts: au.present_qpc,
        flags: slot_flags,
        state: au::PUBLISHED,
        qpc_submit: au.submit_qpc,
        qpc_published: now_qpc,
    };
    session.section.publish_slot(slot_idx, &rec);
    *wire_seq = wire_seq.wrapping_add(1);
    *publish_seq = publish_seq.wrapping_add(1);

    let (bypass_active, bypass_frames, copy_frames) = pool.stats();
    session.section.store_u64(au::H_LAST_AU_QPC, now_qpc);
    session.section.add_u64(au::H_PUBLISHED_TOTAL, 1);
    session
        .section
        .store_u32(au::H_BYPASS_ACTIVE, u32::from(bypass_active));
    session
        .section
        .store_u64(au::H_BYPASS_FRAMES, bypass_frames);
    session.section.store_u64(au::H_COPY_FRAMES, copy_frames);
    session.section.publish_latest(FrameToken {
        generation: session.generation,
        seq: *publish_seq,
        slot: slot_idx as u8,
    });
    true
}
