//! In-driver virtual display encoding (`IOCTL_SET_ENCODE`, `IOCTL_ENCODE_CTL`).
//!
//! Adapted from punktfunk's `pf-vdisplay` `encode/mod.rs` by Enrico Bühler (unom),
//! MIT OR Apache-2.0 (<https://git.unom.io/unom/punktfunk>).
//!
//! Manages one monitor's live [`EncodeSession`]: adopts the host's sealed AU section and
//! ready event, opens the hardware encoder on the monitor's pooled `Direct3DDevice`, runs
//! `rlvd-encode` over the monitor's zero-copy [`EncodePool`], and handles control verbs
//! (`KEYFRAME`, `INVALIDATE_REF_FRAMES`, `RECONFIGURE_BITRATE`, `SET_HDR_META`, `FLUSH`,
//! `RESET`, and generation-scoped `CLOSE`).

pub mod amf;
pub mod amf_sys;
pub mod nvenc;
pub mod pool;
pub mod section;
pub mod thread;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rubylight_vdisplay_proto::encode::au;
use rubylight_vdisplay_proto::encode::{
    EncodeCtlRequest, SetEncodeReply, SetEncodeRequest, ctl_op, reply_status,
};
use wdk_sys::NTSTATUS;

use self::section::AuSection;
use self::thread::{EncodeThread, ThreadCtx};
use crate::monitor::Monitor;
use crate::registry::lock;

const STATUS_UNSUCCESSFUL: NTSTATUS = 0xC000_0001u32 as NTSTATUS;
const OPEN_BOUND: Duration = Duration::from_secs(5);
const SWAP_BOUND: Duration = Duration::from_millis(1500);

/// Queued control op drained by `rlvd-encode`.
#[derive(Clone, Copy, Debug)]
pub enum Ctl {
    RequestKeyframe,
    InvalidateRefFrames(u64, u64),
    ReconfigureBitrate(u32),
    SetHdrMeta([u8; 28]),
    SetMaxAuBytes(u32),
    Flush,
}

impl Ctl {
    pub fn from_request(req: &EncodeCtlRequest) -> Option<Self> {
        Some(match req.op {
            ctl_op::REQUEST_KEYFRAME => Self::RequestKeyframe,
            ctl_op::INVALIDATE_REF_FRAMES => {
                Self::InvalidateRefFrames(u64::from(req.arg0), u64::from(req.arg1))
            }
            ctl_op::RECONFIGURE_BITRATE => Self::ReconfigureBitrate(req.arg0),
            ctl_op::SET_HDR_META => Self::SetHdrMeta(req.payload),
            ctl_op::SET_MAX_AU_BYTES => Self::SetMaxAuBytes(req.arg0),
            ctl_op::FLUSH => Self::Flush,
            _ => return None,
        })
    }
}

/// One monitor's live in-driver encode session.
pub struct EncodeSession {
    pub request: SetEncodeRequest,
    pub section: AuSection,
    pub generation: u32,
    pub wire_seq_base: AtomicU32,
    ctl: Mutex<VecDeque<Ctl>>,
    thread: Mutex<Option<EncodeThread>>,
}

impl EncodeSession {
    pub fn new(request: SetEncodeRequest, section: AuSection) -> Self {
        let generation = request.generation;
        section.store_u32(au::H_GENERATION, generation);
        section.store_u32(au::H_WIRE_SEQ_BASE, request.wire_seq_base);
        section.store_encoder_state(au::ENCODER_CLOSED);
        Self {
            request,
            section,
            generation,
            wire_seq_base: AtomicU32::new(request.wire_seq_base),
            ctl: Mutex::new(VecDeque::new()),
            thread: Mutex::new(None),
        }
    }

    pub fn push_ctl(&self, op: Ctl) {
        lock(&self.ctl).push_back(op);
    }

    pub fn take_ctl(&self) -> Vec<Ctl> {
        lock(&self.ctl).drain(..).collect()
    }

    #[must_use]
    pub fn set_thread(&self, thread: EncodeThread) -> Option<EncodeThread> {
        lock(&self.thread).replace(thread)
    }

    #[must_use]
    pub fn take_thread(&self) -> Option<EncodeThread> {
        lock(&self.thread).take()
    }

    pub fn rebase(&self, wire_seq_base: u32) {
        for i in 0..au::AU_SLOTS as usize {
            let _ = self.section.slot_state(i).compare_exchange(
                au::PUBLISHED,
                au::FREE,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        self.wire_seq_base.store(wire_seq_base, Ordering::Release);
        self.section.store_u32(au::H_WIRE_SEQ_BASE, wire_seq_base);
    }

    #[must_use]
    pub fn stop(&self) -> bool {
        if let Some(t) = self.take_thread() {
            t.stop(&self.section)
        } else {
            true
        }
    }
}

fn wait_render_luid(monitor: &Monitor) -> Option<windows::Win32::Foundation::LUID> {
    let deadline = Instant::now() + SWAP_BOUND;
    loop {
        if let Some(luid) = monitor.render_luid() {
            return Some(luid);
        }
        if monitor.is_gone() || Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `IOCTL_SET_ENCODE`: install or replace the monitor's in-driver encoder session.
/// On `Err(NTSTATUS)`, NOTHING was adopted; on `Ok(SetEncodeReply)`, the driver adopted the
/// handles (and drops them cleanly if `reply.status != OK`).
pub fn set_encode(owner: u32, req: &SetEncodeRequest) -> Result<SetEncodeReply, NTSTATUS> {
    let Some(monitor) = crate::monitor::find_session(owner, req.session_id) else {
        return Err(crate::STATUS_NOT_FOUND);
    };
    let section = AuSection::adopt(req.section, req.event, req.section_bytes)?;
    let _op = monitor.lock_encode_op();
    // Stop any previous encode session under the per-monitor lifecycle guard before starting the
    // replacement so concurrent SET_ENCODE/RESET/CLOSE calls never overlap on `EncodePool`.
    if let Some(old) = monitor.take_encode() {
        let joined = old.stop();
        if let Some(pool) = monitor.encode_pool() {
            pool.reclaim(old.generation);
        }
        if !joined {
            return Ok(SetEncodeReply {
                status: reply_status::TIMEOUT,
                generation: req.generation,
                ..SetEncodeReply::default()
            });
        }
    }
    let Some(luid) = wait_render_luid(&monitor) else {
        return Ok(SetEncodeReply {
            status: reply_status::NO_DEVICE,
            generation: req.generation,
            ..SetEncodeReply::default()
        });
    };
    let Some(device) = crate::direct_3d_device::pooled_device(luid) else {
        return Ok(SetEncodeReply {
            status: reply_status::NO_DEVICE,
            generation: req.generation,
            ..SetEncodeReply::default()
        });
    };
    let Some(pool) = monitor.get_or_create_encode_pool(&device) else {
        return Ok(SetEncodeReply {
            status: reply_status::THREAD_FAILED,
            generation: req.generation,
            ..SetEncodeReply::default()
        });
    };

    let session = Arc::new(EncodeSession::new(*req, section));
    let (tx, rx) = sync_channel(1);
    let Some(thread) = EncodeThread::spawn(ThreadCtx {
        session: session.clone(),
        monitor: Arc::downgrade(&monitor),
        device,
        pool: pool.clone(),
        opened: tx,
    }) else {
        return Ok(SetEncodeReply {
            status: reply_status::THREAD_FAILED,
            generation: req.generation,
            ..SetEncodeReply::default()
        });
    };

    let reply = match rx.recv_timeout(OPEN_BOUND) {
        Ok(reply) => reply,
        Err(RecvTimeoutError::Timeout) => SetEncodeReply {
            status: reply_status::TIMEOUT,
            generation: req.generation,
            ..SetEncodeReply::default()
        },
        Err(RecvTimeoutError::Disconnected) => SetEncodeReply {
            status: reply_status::THREAD_FAILED,
            generation: req.generation,
            ..SetEncodeReply::default()
        },
    };

    if reply.status != reply_status::OK {
        let _ = thread.stop(&session.section);
        pool.reclaim(session.generation);
        return Ok(reply);
    }

    if let Some(prev) = session.set_thread(thread) {
        let _ = prev.stop(&session.section);
    }
    match monitor.set_encode(session) {
        Ok(displaced) => {
            if let Some(old) = displaced {
                let _ = old.stop();
                pool.reclaim(old.generation);
            }
            Ok(reply)
        }
        Err(session) => {
            let _ = session.stop();
            pool.reclaim(session.generation);
            Ok(SetEncodeReply {
                status: reply_status::NO_MONITOR,
                generation: req.generation,
                ..SetEncodeReply::default()
            })
        }
    }
}

/// `IOCTL_ENCODE_CTL`: dispatch one control verb to a monitor's active encode session.
pub fn encode_ctl(owner: u32, req: &EncodeCtlRequest) -> NTSTATUS {
    let Some(monitor) = crate::monitor::find_session(owner, req.session_id) else {
        return crate::STATUS_NOT_FOUND;
    };
    match req.op {
        ctl_op::RESET => {
            let _op = monitor.lock_encode_op();
            let Some(session) = monitor.encode() else {
                return crate::STATUS_NOT_FOUND;
            };
            reset(&monitor, &session, req.arg0)
        }
        ctl_op::CLOSE => {
            let _op = monitor.lock_encode_op();
            if let Some(live) = monitor.take_encode_if(req.arg0) {
                let _ = live.stop();
                if let Some(pool) = monitor.encode_pool() {
                    pool.reclaim(live.generation);
                }
            }
            crate::STATUS_SUCCESS
        }
        _ => {
            let Some(session) = monitor.encode() else {
                return crate::STATUS_NOT_FOUND;
            };
            let Some(op) = Ctl::from_request(req) else {
                return crate::STATUS_INVALID_PARAMETER;
            };
            session.push_ctl(op);
            if let Some(pool) = monitor.encode_pool() {
                pool.wake();
            }
            crate::STATUS_SUCCESS
        }
    }
}

fn reset(monitor: &Arc<Monitor>, session: &Arc<EncodeSession>, wire_seq_base: u32) -> NTSTATUS {
    if !session.stop() {
        // The previous thread detached and may still hold `session.section`; refuse to spawn
        // a second writer on the same `AuSection`.
        if let Some(pool) = monitor.encode_pool() {
            pool.reclaim(session.generation);
        }
        return crate::STATUS_DEVICE_BUSY;
    }
    if let Some(pool) = monitor.encode_pool() {
        pool.reclaim(session.generation);
    }
    session.rebase(wire_seq_base);
    let Some(device) = monitor
        .render_luid()
        .and_then(crate::direct_3d_device::pooled_device)
    else {
        return STATUS_UNSUCCESSFUL;
    };
    let Some(pool) = monitor.get_or_create_encode_pool(&device) else {
        return STATUS_UNSUCCESSFUL;
    };
    let (tx, rx) = sync_channel(1);
    let Some(thread) = EncodeThread::spawn(ThreadCtx {
        session: session.clone(),
        monitor: Arc::downgrade(monitor),
        device,
        pool: pool.clone(),
        opened: tx,
    }) else {
        return STATUS_UNSUCCESSFUL;
    };
    let reply = rx.recv_timeout(OPEN_BOUND).ok();
    if reply.is_none_or(|r| r.status != reply_status::OK) {
        let _ = thread.stop(&session.section);
        pool.reclaim(session.generation);
        return STATUS_UNSUCCESSFUL;
    }
    if monitor.is_encode_live(session) {
        if let Some(prev) = session.set_thread(thread) {
            let _ = prev.stop(&session.section);
        }
        crate::STATUS_SUCCESS
    } else {
        let _ = thread.stop(&session.section);
        pool.reclaim(session.generation);
        crate::STATUS_NOT_FOUND
    }
}
