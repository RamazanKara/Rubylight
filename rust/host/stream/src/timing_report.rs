//! Timing reports belong to one stream. Only the worker converts or writes rows.
mod archive;
mod capture;
pub mod console;
#[cfg(test)]
mod tests;
mod worker;

use crate::{
    pc_access,
    state::{Session, Shared},
};
use butterpollo_session::{
    native::{LAUNCH, VIEW},
    session::Transport,
    state::Client,
};
use rubylight_native_api::{error::ErrorCode, timing_report::*};
use std::{
    sync::{Arc, Mutex, OnceLock, Weak, atomic::Ordering::Acquire},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::watch;

const PICKUP: Duration = Duration::from_secs(1800);
const DENIED: ErrorCode = ErrorCode::PermissionRequired;
const BAD: ErrorCode = ErrorCode::InvalidRequest;
const BUSY: ErrorCode = ErrorCode::SessionBusy;

#[derive(Default)]
pub struct Reports {
    jobs: Mutex<Vec<Job>>,
    changed: OnceLock<watch::Sender<u64>>,
    waiting: Mutex<std::collections::HashSet<String>>,
}

impl Reports {
    /// Called after dropping the pairing write lock, even if a grant is
    /// immediately restored or a certificate pairs again.
    pub fn revoke(&self, device: Option<&str>) {
        let mut jobs = self.jobs.lock().unwrap();
        let count = jobs.len();
        jobs.retain(|j| device.is_some_and(|id| j.device != id));
        if jobs.len() != count {
            self.notify();
        }
    }

    fn events(&self) -> &watch::Sender<u64> {
        self.changed.get_or_init(|| watch::channel(0).0)
    }
    fn notify(&self) {
        self.events().send_modify(|n| *n += 1);
    }
    pub async fn wait(&self, device: String, revision: u64) -> Result<(), ErrorCode> {
        struct Guard<'a>(&'a Reports, String);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.waiting.lock().unwrap().remove(&self.1);
            }
        }
        if !self.waiting.lock().unwrap().insert(device.clone()) {
            return Err(BUSY);
        }
        let _guard = Guard(self, device);
        let mut events = self.events().subscribe();
        let _ = tokio::time::timeout(Duration::from_secs(10), events.wait_for(|n| *n != revision))
            .await;
        Ok(())
    }
}

struct Job {
    device: String,
    cert: String,
    session: Weak<Session>,
    start: Instant,
    stopped: Option<Instant>,
    status: Status,
    upload: Option<archive::Upload>,
    bytes: Vec<u8>,
    #[cfg(test)]
    fail_allocation: bool,
    worker: thread::Thread,
    reset: Option<Instant>,
}

impl Job {
    fn stop(&mut self, now: Instant, reason: u8) {
        if self.stopped.is_none() {
            if let Some(s) = self.session.upgrade() {
                s.timing_report.end(self.status.handle);
            }
            self.stopped = Some(now);
            self.status.phase = Phase::Draining;
            self.status.stop = reason;
            self.worker.unpark();
        }
    }
    fn snapshot(&self, now: Instant, revision: u64) -> Status {
        let mut state = self.status.clone();
        state.revision = revision;
        state.elapsed_ms = self
            .stopped
            .unwrap_or(now)
            .duration_since(self.start)
            .as_millis() as u32;
        state.remaining_ms = (self.stopped.unwrap_or(self.start) + PICKUP)
            .saturating_duration_since(now)
            .as_millis() as u32;
        state.host_only = state.phase == Phase::Waiting
            && self
                .stopped
                .is_some_and(|stop| now.duration_since(stop) >= Duration::from_secs(15));
        state.bytes = self.bytes.len() as u32;
        state
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(s) = self.session.upgrade() {
            s.timing_report.end(self.status.handle);
            s.timing_report.drain(self.status.handle).for_each(drop);
        }
        self.worker.unpark();
    }
}

pub enum Reply {
    State(Status),
    Bytes(Vec<u8>),
}

fn granted(h: &Shared, device: &str, cert: &str) -> bool {
    let paired = h.paired.read().unwrap().clients.iter().any(|c| {
        c.uuid == device
            && c.cert == cert
            && (c.allows(VIEW) || c.allows(LAUNCH))
            && !c.is_webrtc()
            && butterpollo_session::invites::invited_guest(c).is_none()
    });
    paired && h.device_guests.guest_id(h, device).is_none()
}
fn eligible(h: &Shared, s: &Session) -> bool {
    let l = &s.launch;
    !s.stopping()
        && l.plain_stream()
        && !l.sound_only()
        && l.guest().is_none()
        && !l.options.guest_room
        && matches!(l.transport, Transport::GameStream | Transport::Native)
        && !s.timing_report.disconnected.load(Acquire)
        && pc_access::may_reach_pc(h, l)
}

/// None is reserved for an authenticated local console caller. The paired
/// adapters always supply the freshly authorized TLS peer.
pub fn call(h: &Shared, client: Option<&Client>, request: Request) -> Result<Reply, ErrorCode> {
    if request.version != MAJOR || request.stream.len() > 128 {
        return Err(BAD);
    }
    let read = matches!(request.action, Action::Status | Action::Wait { .. });
    if request.stream.is_empty() && (!read || client.is_none()) {
        return Err(BAD);
    }
    if let Some(c) = client
        && !granted(h, &c.uuid, &c.cert)
    {
        return Err(DENIED);
    }
    let reports = &h.timing_reports;
    let mut jobs = reports.jobs.lock().unwrap();
    let now = Instant::now();
    jobs.retain(|j| j.stopped.is_none_or(|at| now < at + PICKUP));
    let revision = || *reports.events().borrow();
    if let Some(i) = jobs.iter().position(|j| {
        if request.stream.is_empty() {
            client.is_some_and(|c| j.device == c.uuid)
        } else {
            j.status.stream == request.stream
        }
    }) {
        let j = &mut jobs[i];
        if client.is_some_and(|c| j.device != c.uuid || j.cert != c.cert)
            || !granted(h, &j.device, &j.cert)
            || (!request.stream.is_empty() && request.attachment != j.status.attachment)
            || (request.handle != j.status.handle
                && !(request.handle == 0 && (read || matches!(request.action, Action::Start))))
        {
            return Err(DENIED);
        }
        if j.stopped.is_none() {
            if now >= j.start + PICKUP {
                j.stop(j.start + PICKUP, 2);
                reports.notify();
            } else if !worker::live(h, j) {
                j.stop(now, 3);
                reports.notify();
            }
        }
        if client.is_some()
            && matches!(request.action, Action::Fetch { .. } | Action::Append(_))
            && j.session.upgrade().is_some_and(|s| {
                !s.stopping()
                    && s.launch.transport == Transport::GameStream
                    && (s.send_refusal.recent(now)
                        || s.congestion
                            .try_lock()
                            .map_or(true, |c| c.limited_from().is_some()))
            })
        {
            return Err(ErrorCode::TemporarilyUnavailable);
        }
        if matches!(request.action, Action::Discard) {
            let mut state = j.snapshot(now, revision());
            jobs.remove(i);
            reports.notify();
            state.phase = Phase::Idle;
            state.handle = 0;
            state.origins.clear();
            state.revision = revision();
            return Ok(Reply::State(state));
        }
        let changed = match request.action {
            Action::Status | Action::Wait { .. } | Action::Start => false,
            Action::Consent { include }
                if client.is_some() && j.status.phase == Phase::Recording =>
            {
                if j.status.consent.is_some_and(|old| old != include) {
                    return Err(BAD);
                }
                if let Some(s) = j.session.upgrade() {
                    s.timing_report.consent.store(
                        if include { 1 } else { 2 },
                        std::sync::atomic::Ordering::Release,
                    );
                }
                j.status.consent = Some(include);
                true
            }
            Action::Reset { segment }
                if j.status.phase == Phase::Recording && j.status.consent == Some(true) =>
            {
                if j.status
                    .origins
                    .last()
                    .is_some_and(|o| o.segment == segment)
                {
                    j.reset.get_or_insert(now);
                    true
                } else {
                    false
                }
            }
            Action::Retry if j.status.phase == Phase::Failed => {
                j.status.phase = Phase::Preparing;
                true
            }
            Action::Stop => {
                j.stop(now, 1);
                true
            }
            Action::HostOnly if j.snapshot(now, revision()).host_only => {
                j.upload = None;
                j.status.partial = 3;
                j.status.phase = Phase::Preparing;
                true
            }
            Action::Append(chunk) if client.is_some() && j.status.consent == Some(true) => {
                if j.status.phase == Phase::Waiting {
                    if !j
                        .upload
                        .get_or_insert_default()
                        .append(chunk, &mut j.status)
                    {
                        return Err(BAD);
                    }
                    if j.status.phase == Phase::Preparing {
                        let rows = &j.upload.as_ref().unwrap().pictures;
                        let key = |r: &Device| (r.segment, r.picture);
                        if rows.first().map(key) != j.status.first {
                            j.status.partial = 4;
                        } else if rows.last().map(key) != j.status.last {
                            j.status.partial = 5;
                        }
                    }
                    true
                } else if matches!(j.status.phase, Phase::Preparing | Phase::Ready) {
                    false
                } else {
                    return Err(BUSY);
                }
            }
            Action::Fetch { offset } if j.status.phase == Phase::Ready => {
                let at = offset as usize;
                if at >= j.bytes.len() {
                    return Err(BAD);
                }
                return Ok(Reply::Bytes(
                    j.bytes[at..(at + FETCH_BYTES).min(j.bytes.len())].to_vec(),
                ));
            }
            _ => return Err(BAD),
        };
        if changed {
            reports.notify();
            j.worker.unpark();
        }
        return Ok(Reply::State(j.snapshot(now, revision())));
    }
    if request.handle != 0 || !(read || matches!(request.action, Action::Start)) {
        return Err(DENIED);
    }
    let streams = if let Some(c) = client {
        pc_access::own_streams(h, &c.uuid)
    } else {
        h.sessions
            .lock()
            .unwrap()
            .active
            .values()
            .cloned()
            .collect()
    };
    let mut streams = streams
        .into_iter()
        .filter(|s| (request.stream.is_empty() || request.stream == s.launch.id) && eligible(h, s));
    let s = streams.next().ok_or(DENIED)?;
    let owner = &s.launch.client;
    let attachment = s.timing_report.attachment.load(Acquire);
    if streams.next().is_some()
        || !granted(h, &owner.uuid, &owner.cert)
        || client.is_some_and(|c| c.cert != owner.cert)
        || (!request.stream.is_empty() && request.attachment != attachment)
    {
        return Err(DENIED);
    }
    let mut status = Status {
        stream: s.launch.id.clone(),
        attachment,
        revision: revision(),
        handle: 0,
        phase: Phase::Idle,
        consent: None,
        elapsed_ms: 0,
        remaining_ms: 0,
        stop: 0,
        partial: 0,
        host_only: false,
        origins: vec![],
        first: None,
        last: None,
        next: 0,
        bytes: 0,
    };
    if read {
        return Ok(Reply::State(status));
    }
    if jobs.len() >= 8
        || jobs
            .iter()
            .any(|j| j.device == owner.uuid || j.stopped.is_none())
    {
        return Err(BUSY);
    }
    let id = rand::random::<u64>().max(1);
    status.handle = id;
    status.phase = Phase::Recording;
    if client.is_some() {
        s.timing_report
            .consent
            .store(1, std::sync::atomic::Ordering::Release);
    }
    status.consent = match s.timing_report.consent.load(Acquire) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    };
    let mut window = capture::Window::new(now);
    window.start_counts(&s);
    status.origins.extend(window.origins.iter().copied());
    let host = Arc::downgrade(h);
    let session = s.clone();
    s.timing_report.begin(id);
    let thread = thread::Builder::new()
        .name("timing-report".into())
        .spawn(move || worker::run(host, session, id, window))
        .map_err(|_| {
            s.timing_report.end(id);
            ErrorCode::Internal
        })?;
    let job = Job {
        device: owner.uuid.clone(),
        cert: owner.cert.clone(),
        session: Arc::downgrade(&s),
        status,
        start: now,
        stopped: None,
        upload: None,
        bytes: vec![],
        #[cfg(test)]
        fail_allocation: false,
        worker: thread.thread().clone(),
        reset: None,
    };
    reports.notify();
    let state = job.snapshot(now, revision());
    jobs.push(job);
    Ok(Reply::State(state))
}
