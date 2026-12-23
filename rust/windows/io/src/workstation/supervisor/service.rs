//! Authenticated worker-only service and emergency pipes. No client can
//! choose an OS handle, desktop, path, executable, or capture target.
pub mod bulk;
pub(super) mod media_wire;
use super::*;
use crate::audio_route::workstation::{FirstSound, Step};
use anyhow::bail;
use bulk::{Kind, Payload};
use butterpollo_session::workstation::{
    ClipboardBoundary, DeviceBoundary, InputBoundary, IsolationEvidence, MediaBoundary,
    SessionEvidence, provider::ProviderSession,
};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setup {
    pub video: Option<butterpollo_media_policy::workstation::app_video::AppVideo>,
    pub playback: bool,
    pub microphone_enabled: bool,
    pub display: Option<(String, String, [u8; 16])>,
    pub pipes: Option<(String, String, String)>,
    pub microphone: Option<String>,
    /// The library ID of the one game this worker is for. Work has none.
    #[serde(default)]
    pub game: Option<u32>,
}
#[derive(Serialize, Deserialize)]
pub enum Operation {
    Observe,
    Inventory,
    Resize {
        previous: Vec<u8>,
        desired: Vec<u8>,
    },
    First,
    Desktop {
        app: u64,
        generation: u64,
    },
    Terminal {
        app: u64,
        generation: u64,
    },
    Restart {
        generation: u64,
    },
    Clipboard,
    ClearClipboard {
        pending: Option<u32>,
    },
    Read(u32, Kind),
    Write(u32, Payload),
    Playback {
        route: u64,
        limit: u8,
    },
    StopPlayback(u64),
    Close {
        app: u64,
        pid: u32,
        created: u64,
        wait: bool,
    },
    Browser {
        visit: u64,
        app: u64,
        event: [u8; 16],
        wheel: Option<(i16, bool)>,
    },
    ReleaseBrowser(u64),
    Release {
        input: bool,
        media: bool,
    },
    /// Capture and encode a picture of the game worker's own test window.
    GameProbe {
        generation: u64,
    },
    /// What the running game's next stream is encoded as.
    GameVideo {
        app: u32,
        video: Box<butterpollo_media_policy::workstation::app_video::AppVideo>,
    },
    /// What a program in this session reads from its only controller.
    GamePad,
}

impl Operation {
    /// For the log. What a request carries stays out of it.
    fn name(&self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Inventory => "inventory",
            Self::Resize { .. } => "resize",
            Self::First => "first",
            Self::Desktop { .. } => "desktop",
            Self::Terminal { .. } => "terminal",
            Self::Restart { .. } => "restart",
            Self::Close { .. } => "close",
            Self::Release { .. } => "release",
            Self::GameProbe { .. } | Self::GameVideo { .. } | Self::GamePad => "game",
            _ => "other",
        }
    }
    /// A game's worker does nothing for Work, and the other way round. Both
    /// only observe, list what runs, size their own display and let go.
    pub(super) fn serves(&self, game: bool) -> bool {
        match self {
            Self::Observe | Self::Inventory | Self::Resize { .. } | Self::Release { .. } => true,
            Self::GameProbe { .. } | Self::GameVideo { .. } | Self::GamePad => game,
            _ => !game,
        }
    }
}
#[derive(Serialize, Deserialize)]
pub struct Process {
    pub app: u64,
    pub pid: u32,
    pub created: u64,
    pub size: Option<(u32, u32)>,
    pub additional: Vec<u64>,
}
/// One 5 ms stereo block from a pinned child process mix. The age is
/// measured relative to the start of the worker call, never a wall clock.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackPacket {
    pub age_us: u32,
    pub samples: Vec<i16>,
}
impl Drop for PlaybackPacket {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.samples);
    }
}
#[derive(Serialize, Deserialize)]
pub enum Answer {
    Sample {
        leases: [u64; 5],
        n: u64,
        /// In one sample only.
        first_sound: Option<FirstSound>,
    },
    Inventory {
        displays: Vec<u8>,
        processes: Vec<Process>,
    },
    Frame(u64),
    Revision(u32, Option<Kind>),
    Data(Payload),
    Audio(Vec<PlaybackPacket>),
    /// `None` unless the session has exactly one controller.
    Pad(Option<butterpollo_session::workstation::game::pad::State>),
    Done,
    Denied,
    /// The first program shows no picture, but the session goes on.
    NoPicture(LastWords),
    Authorize,
}

/// Where a helper's work failed. Only these names and a number reach the host's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Setup and requests on the control pipe.
    Control,
    /// The regular check of the programs that may be heard.
    Sound,
    /// A request, before or after what it asks for.
    Request,
    /// The worker's identity, sound output or clipboard.
    Worker,
    /// The session's display or controllers.
    Routes,
    FirstProgram,
    FirstWindow,
    FirstCapture,
    FirstPicture,
    FirstEncoder,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Name the step of an error that has no name yet. The innermost one counts.
pub fn during<T>(step: Step, result: Result<T>) -> Result<T> {
    result.map_err(|error| match error.downcast_ref::<Step>() {
        Some(_) => error,
        None => error.context(step),
    })
}

/// What a helper still says about an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastWords {
    pub step: Step,
    /// See [`crate::workstation::refusal::status`].
    pub status: Option<i32>,
}

impl LastWords {
    pub(super) fn of(error: &anyhow::Error) -> Self {
        Self {
            step: error.downcast_ref().copied().unwrap_or(Step::Control),
            status: crate::workstation::refusal::status(error),
        }
    }
}
#[derive(Serialize, Deserialize)]
pub(in crate::workstation) struct Envelope<T> {
    pub generation: u64,
    pub sequence: u64,
    pub body: T,
}

type FenceCheck = Box<dyn Fn() -> bool>;

thread_local! {
    static ACTIVE_FENCE: std::cell::RefCell<Option<FenceCheck>> = const { std::cell::RefCell::new(None) };
}

/// Scoped thread-local fence probe installed by the helper service loop while
/// dispatching child commands so wait loops can detect worker cancellation
/// without consuming IPC authorization exchanges.
pub(super) struct FenceScope(Option<FenceCheck>);

impl FenceScope {
    pub(super) fn enter(check: impl Fn() -> bool + 'static) -> Self {
        let prev = ACTIVE_FENCE.with(|slot| slot.borrow_mut().replace(Box::new(check)));
        Self(prev)
    }
}

impl Drop for FenceScope {
    fn drop(&mut self) {
        let prev = self.0.take();
        ACTIVE_FENCE.with(|slot| *slot.borrow_mut() = prev);
    }
}

/// Returns `true` if the active helper service dispatch has observed a worker
/// fence/cancellation signal, without issuing an IPC authorization exchange.
pub fn fenced() -> bool {
    ACTIVE_FENCE.with(|slot| slot.borrow().as_ref().is_some_and(|check| check()))
}

fn authorization_limit(op: &Operation) -> usize {
    match op {
        Operation::Restart { .. } => 2 * MAX_APPLICATIONS,
        // Initial and rebound browser input authorizes once before creating
        // private input and a second time immediately before dispatching the event.
        Operation::Browser { .. } => 2,
        _ => 1,
    }
}

trait CallChannel {
    fn send_frame(&mut self, bytes: &[u8]) -> Result<()>;
    fn recv_frame(&mut self) -> Result<Vec<u8>>;
    fn send_payload(&mut self, data: &Payload) -> Result<()>;
    fn recv_payload(&mut self, data: &mut Payload) -> Result<()>;
}

struct PipeCallChannel<'a> {
    pipe: &'a WorkstationMedia,
    until: Instant,
}

impl CallChannel for PipeCallChannel<'_> {
    fn send_frame(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= 65536 && self.pipe.try_send(bytes)?);
        Ok(())
    }

    fn recv_frame(&mut self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        read_into_adaptive(self.pipe, &mut bytes, self.until)?;
        Ok(bytes)
    }

    fn send_payload(&mut self, data: &Payload) -> Result<()> {
        data.send(self.pipe, self.until)
    }

    fn recv_payload(&mut self, data: &mut Payload) -> Result<()> {
        data.receive(self.pipe, self.until)
    }
}

fn drive_call_exchange(
    channel: &mut impl CallChannel,
    generation: u64,
    seq: u64,
    op: &Operation,
    lost: &AtomicBool,
    mut authorize: impl FnMut() -> Result<bool>,
    mut recheck_pin: impl FnMut() -> Result<()>,
) -> Result<Answer> {
    let limit = authorization_limit(op);
    let request = serde_json::to_vec(&Envelope {
        generation,
        sequence: seq,
        body: op,
    })?;
    ensure!(request.len() <= 65536);
    channel.send_frame(&request)?;
    if let Operation::Write(_, data) = op {
        channel.send_payload(data)?;
    }
    let mut asked = 0usize;
    loop {
        let raw = channel.recv_frame()?;
        let mut r: Envelope<Answer> = serde_json::from_slice(&raw)?;
        ensure!(r.sequence == seq && generation == r.generation);
        if matches!(r.body, Answer::Authorize) {
            ensure!(asked < limit);
            asked += 1;
            let authorized = !lost.load(Ordering::Acquire) && authorize()?;
            let reply = serde_json::to_vec(&Envelope {
                generation,
                sequence: seq,
                body: authorized,
            })?;
            ensure!(reply.len() <= 65536);
            channel.send_frame(&reply)?;
            continue;
        }
        if let Answer::Data(data) = &mut r.body {
            channel.recv_payload(data)?;
        }
        recheck_pin()?;
        ensure!(!lost.load(Ordering::Acquire));
        return Ok(r.body);
    }
}

/// The worker's answer to [`Operation::Inventory`].
///
/// A window that opens, closes or shows a message while the worker looks fails the whole list.
/// That alone says nothing about the session. `prove` checks everything else again: if it still
/// holds, only this request is refused and the next one looks again. If it doesn't, the worker
/// ends, as after every other failed check.
pub(super) fn inventory_answer(
    displays: Vec<u8>,
    listed: Result<Vec<Process>>,
    prove: impl FnOnce() -> Result<()>,
) -> Result<Answer> {
    match listed {
        Ok(processes) => Ok(Answer::Inventory {
            displays,
            processes,
        }),
        Err(_) => prove().map(|()| Answer::Denied),
    }
}

/// The worker's answer to [`Operation::First`].
///
/// A first window that can't be shown refuses this start. As with the list, the worker ends only
/// if `prove` finds that the session itself is no longer what it was.
pub(super) fn first_answer(
    shown: Result<()>,
    prove: impl FnOnce() -> Result<()>,
    frame: impl FnOnce() -> Result<u64>,
) -> Result<Answer> {
    prove()?;
    match shown {
        Ok(()) => frame().map(Answer::Frame),
        Err(error) => Ok(Answer::NoPicture(LastWords::of(&error))),
    }
}

pub(in crate::workstation) fn write<T: Serialize>(
    pipe: &WorkstationMedia,
    message: &T,
) -> Result<()> {
    let bytes = serde_json::to_vec(message)?;
    ensure!(bytes.len() <= 65536 && pipe.try_send(&bytes)?);
    Ok(())
}
pub(super) fn write_bytes_retry(
    pipe: &WorkstationMedia,
    bytes: &[u8],
    until: Instant,
) -> Result<bool> {
    loop {
        if pipe.try_send(bytes)? {
            return Ok(true);
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        super::wait_for_pipe(Duration::from_micros(250));
    }
}

pub(super) fn read_into_adaptive(
    pipe: &WorkstationMedia,
    buf: &mut Vec<u8>,
    until: Instant,
) -> Result<()> {
    let started = Instant::now();
    loop {
        if pipe.try_receive_into(buf)? {
            return Ok(());
        }
        if Instant::now() >= until {
            bail!("workstation worker response expired");
        }
        super::wait_for_pipe(if started.elapsed() < Duration::from_millis(50) {
            Duration::from_micros(250)
        } else {
            Duration::from_millis(2)
        });
    }
}

pub(super) fn read<T: serde::de::DeserializeOwned>(
    pipe: &WorkstationMedia,
    until: Instant,
) -> Result<T> {
    let mut bytes = Vec::new();
    read_into_adaptive(pipe, &mut bytes, until)?;
    Ok(serde_json::from_slice(&bytes)?)
}
struct PipeState {
    pipe: WorkstationMedia,
    sequence: u64,
}
struct MediaPipeState {
    pipe: WorkstationMedia,
    sequence: u64,
    dead: bool,
    tx_buf: Zeroizing<Vec<u8>>,
    rx_buf: Zeroizing<Vec<u8>>,
}
impl MediaPipeState {
    fn new(pipe: WorkstationMedia) -> Self {
        Self {
            pipe,
            sequence: 0,
            dead: false,
            tx_buf: Zeroizing::new(Vec::new()),
            rx_buf: Zeroizing::new(Vec::new()),
        }
    }
}
struct Client {
    generation: u64,
    target: LaunchTarget,
    stamp: WorkerStamp,
    pin: identity::WorkerProcess,
    state: Mutex<PipeState>,
    fence: WorkstationMedia,
    playback: Mutex<MediaPipeState>,
    pin_checked: Mutex<Option<Instant>>,
    lost: AtomicBool,
}

#[derive(Clone, Default)]
pub struct WorkerLink(
    Arc<Mutex<Option<Arc<Client>>>>,
    Arc<Mutex<Option<Arc<Owner>>>>,
    pub(super) Option<butterpollo_media_policy::workstation::app_video::AppVideo>,
    pub(super) Option<u32>,
);
struct Owner {
    keys: Arc<crate::workstation::webauthn::Bridge>,
    pid: u32,
    generation: u64,
    pipe: Mutex<WorkstationMedia>,
    microphone: Option<Mutex<MediaPipeState>>,
}
impl WorkerLink {
    pub fn with_video(
        mut self,
        video: butterpollo_media_policy::workstation::app_video::AppVideo,
    ) -> Self {
        self.2 = Some(video);
        self
    }
    /// Make the worker behind this link one game's. It refuses all of Work.
    pub fn for_game(mut self, app: u32) -> Self {
        self.3 = Some(app);
        self
    }
    pub(super) fn display_owner(
        &self,
        owner: &Helper,
        generation: u64,
        (pipe, keys): (WorkstationMedia, WorkstationMedia),
        microphone: Option<WorkstationMedia>,
    ) -> Result<()> {
        owner.alive()?;
        let pid = owner.process.pid;
        ensure!(!owner.target.is_worker() && pipe.connected(pid)?);
        if let Some(pipe) = &microphone {
            ensure!(pipe.connected(pid)?);
        }
        let mut active = self
            .1
            .lock()
            .map_err(|_| anyhow::anyhow!("display link unavailable"))?;
        ensure!(active.is_none());
        *active = Some(Arc::new(Owner {
            keys: crate::workstation::webauthn::Bridge::connected(keys, pid)?,
            generation,
            pid,
            pipe: Mutex::new(pipe),
            microphone: microphone.map(|pipe| Mutex::new(MediaPipeState::new(pipe))),
        }));
        Ok(())
    }
    pub fn security_keys(
        &self,
        session: &ProviderSession,
    ) -> Option<Arc<crate::workstation::webauthn::Bridge>> {
        self.current().ok()?.verify(session).ok()?;
        let active = self.1.lock().ok()?;
        let owner = active.as_ref()?;
        (owner.generation == session.generation).then(|| owner.keys.clone())
    }
    /// Verified console session ID and user SID pinned to this active
    /// Workstation session, for binding Session 0 file impersonation cleanly.
    pub fn console_user(
        &self,
        session: &ProviderSession,
    ) -> Option<crate::user_folder::ExpectedUser> {
        let client = self.current().ok()?;
        client.verify(session).ok()?;
        Some(crate::user_folder::ExpectedUser {
            session_id: Some(client.target.console.session),
            account_sid: Some(client.target.console.sid.clone()),
        })
    }
    pub fn interrupt_keys(&self) {
        if let Ok(active) = self.1.lock()
            && let Some(owner) = active.as_ref()
        {
            owner.keys.interrupt();
        }
    }
    /// Check only for cleanup of a failed worker. A successful result grants
    /// no right to resume the session or to sign out any Windows account.
    pub fn confirm_exit(&self, session: &ProviderSession) -> Result<bool> {
        let client = self.current()?;
        client.verify_binding(session)?;
        Ok(client.pin.confirm_exit()? && Arc::ptr_eq(&client, &self.current()?))
    }
    fn resize(
        &self,
        session: &ProviderSession,
        sequence: u64,
        size: (u32, u32, u16, u32),
        allowed: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let active = self
            .1
            .lock()
            .map_err(|_| anyhow::anyhow!("display link unavailable"))?;
        let owner = active.clone().context("missing display owner")?;
        drop(active);
        let pipe = owner
            .pipe
            .lock()
            .map_err(|_| anyhow::anyhow!("display link unavailable"))?;
        let generation = session.generation;
        ensure!(generation == owner.generation && allowed());
        let (width, height, scale, rotation) = size;
        write(
            &pipe,
            &Envelope {
                generation,
                sequence,
                body: (session.identity.session_id, width, height, scale, rotation),
            },
        )?;
        let reply: Envelope<bool> = read(&pipe, Instant::now() + Duration::from_secs(2))?;
        ensure!(reply.generation == generation && reply.sequence == sequence);
        Ok(reply.body)
    }
    fn current(&self) -> Result<Arc<Client>> {
        self.0
            .lock()
            .ok()
            .and_then(|v| v.clone())
            .context("no supervised workstation")
    }
    pub(super) fn connect(
        &self,
        worker: &Helper,
        generation: u64,
        pipe: WorkstationMedia,
        fence: WorkstationMedia,
        playback: WorkstationMedia,
    ) -> Result<()> {
        worker.alive()?;
        worker.target.recheck()?;
        let stamp = worker.stamp();
        ensure!(
            pipe.connected(stamp.pid)?
                && fence.connected(stamp.pid)?
                && playback.connected(stamp.pid)?
        );
        let pin = identity::WorkerProcess::pin(
            stamp,
            worker.target.session(),
            worker.target.account_sid(),
        )?;
        let client = Arc::new(Client {
            generation,
            target: worker.target.clone(),
            stamp,
            pin,
            state: Mutex::new(PipeState { pipe, sequence: 0 }),
            fence,
            playback: Mutex::new(MediaPipeState::new(playback)),
            pin_checked: Mutex::new(None),
            lost: AtomicBool::new(false),
        });
        let mut slot = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("worker link unavailable"))?;
        ensure!(slot.is_none());
        *slot = Some(client);
        Ok(())
    }
    pub(super) fn forget(&self, pid: u32) {
        let mut owner = self.1.lock().unwrap_or_else(|e| e.into_inner());
        if owner.as_ref().is_some_and(|o| o.pid == pid) {
            *owner = None;
        }
        drop(owner);
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|c| c.stamp.pid == pid)
            && let Some(c) = slot.take()
        {
            c.lost.store(true, Ordering::Release);
        }
    }
    /// A separate nonblocking message can overtake a blocked request or
    /// control transaction. No coordinator or RPC lock is needed.
    pub fn interrupt(&self) {
        self.interrupt_keys();
        if let Ok(c) = self.current()
            && !matches!(c.fence.try_send(&[1]), Ok(true))
        {
            c.lost.store(true, Ordering::Release)
        }
    }
    /// Dedicated playback request on its own pipe, mutex and sequence. Never
    /// blocks behind Observer/Clipboard calls on the shared services link.
    /// Full host process pin verification is bounded to once per
    /// `PLAYBACK_VERIFY_INTERVAL`; every batch is still fenced by the cheap
    /// atomic `lost` flag, the caller's live grant/route atomics and the
    /// helper's own bounded-period playback gate.
    pub fn call_playback(
        &self,
        s: &ProviderSession,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        let req = match op {
            Operation::Playback { route, limit } => media_wire::PlaybackReq::Pull { route, limit },
            Operation::StopPlayback(route) => media_wire::PlaybackReq::Stop { route },
            _ => bail!("unsupported playback pipe operation"),
        };
        let c = self.current()?;
        c.verify_binding(s)?;
        let mut p = c
            .playback
            .lock()
            .map_err(|_| anyhow::anyhow!("worker playback unavailable"))?;
        ensure!(!c.lost.load(Ordering::Acquire) && allowed());
        let seq = p
            .sequence
            .checked_add(1)
            .context("worker playback sequence expired")?;
        let generation = c.generation;
        let result = (|| -> Result<Answer> {
            c.check_playback_pin()?;
            ensure!(!c.lost.load(Ordering::Acquire) && allowed());
            let encoded = media_wire::encode_playback_request(generation, seq, req)?;
            let until = Instant::now() + Duration::from_secs(4);
            let sent = write_bytes_retry(&p.pipe, &encoded, until)?;
            ensure!(sent, "workstation playback request timed out");
            let p_mut = &mut *p;
            read_into_adaptive(&p_mut.pipe, &mut p_mut.rx_buf, until)?;
            let decoded = media_wire::decode_playback_response(&p.rx_buf);
            p.rx_buf.zeroize();
            p.rx_buf.clear();
            let (reply_gen, reply_seq, body) = decoded?;
            ensure!(reply_gen == generation && reply_seq == seq);
            ensure!(!c.lost.load(Ordering::Acquire));
            Ok(match body {
                media_wire::PlaybackResp::Audio(packets) => Answer::Audio(packets),
                media_wire::PlaybackResp::Done => Answer::Done,
                media_wire::PlaybackResp::Denied => Answer::Denied,
            })
        })();
        if result.is_err() {
            c.lost.store(true, Ordering::Release);
            let _ = c.fence.try_send(&[1]);
        }
        p.sequence = seq;
        ensure!(allowed());
        result
    }

    /// Deliver one authenticated Work microphone block to the limited owner
    /// helper that hosts `mstscax`. The caller's live route, grant and sample
    /// age predicate is checked immediately before the request is written.
    /// The owner helper copies the exact block into the local virtual capture
    /// endpoint and acknowledges before this call returns. A late or revoked
    /// block returns `Ok(false)` without disturbing the worker link.
    pub fn call_microphone(
        &self,
        s: &ProviderSession,
        samples: &[i16],
        started: Instant,
        allowed: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let c = self.current()?;
        c.verify_binding(s)?;
        ensure!(!c.lost.load(Ordering::Acquire));
        let active = self
            .1
            .lock()
            .map_err(|_| anyhow::anyhow!("display link unavailable"))?;
        let owner = active.clone().context("missing display owner")?;
        drop(active);
        ensure!(owner.generation == s.generation);
        let stream = owner
            .microphone
            .as_ref()
            .context("microphone unavailable")?;
        let mut p = stream
            .lock()
            .map_err(|_| anyhow::anyhow!("microphone pipe unavailable"))?;
        ensure!(!p.dead, "microphone pipe unavailable");
        if !allowed() {
            return Ok(false);
        }
        let seq = p
            .sequence
            .checked_add(1)
            .context("microphone sequence expired")?;
        let generation = s.generation;
        let age_us = u32::try_from(
            Instant::now()
                .saturating_duration_since(started)
                .as_micros(),
        )
        .unwrap_or(u32::MAX);
        media_wire::encode_mic_request(&mut p.tx_buf, generation, seq, age_us, samples)?;
        let clear = samples.is_empty();
        let clear_deadline = Instant::now() + Duration::from_millis(250);
        loop {
            if !clear && !allowed() {
                p.tx_buf.zeroize();
                p.tx_buf.clear();
                return Ok(false);
            }
            match p.pipe.try_send(&p.tx_buf) {
                Ok(true) => break,
                Ok(false) => {
                    if clear {
                        if Instant::now() >= clear_deadline {
                            p.tx_buf.zeroize();
                            p.tx_buf.clear();
                            bail!("microphone clear request timed out");
                        }
                    } else {
                        let age = Instant::now().saturating_duration_since(started);
                        if age >= butterpollo_media_policy::workstation::playback::BLOCK_EXPIRY {
                            p.tx_buf.zeroize();
                            p.tx_buf.clear();
                            return Ok(false);
                        }
                        let age_us = u32::try_from(age.as_micros()).unwrap_or(u32::MAX);
                        media_wire::update_mic_request_age(&mut p.tx_buf, age_us)?;
                    }
                    super::wait_for_pipe(Duration::from_micros(250));
                }
                Err(error) => {
                    p.tx_buf.zeroize();
                    p.tx_buf.clear();
                    return Err(error);
                }
            }
        }
        p.tx_buf.zeroize();
        p.tx_buf.clear();
        p.sequence = seq;
        let until = Instant::now() + Duration::from_secs(2);
        let p_mut = &mut *p;
        if let Err(error) = read_into_adaptive(&p_mut.pipe, &mut p_mut.rx_buf, until) {
            p_mut.dead = true;
            p_mut.rx_buf.zeroize();
            p_mut.rx_buf.clear();
            return Err(error);
        }
        let decoded = media_wire::decode_mic_reply(&p.rx_buf);
        p.rx_buf.zeroize();
        p.rx_buf.clear();
        let (reply_gen, reply_seq, delivered) = match decoded {
            Ok(decoded) => decoded,
            Err(error) => {
                p.dead = true;
                return Err(error);
            }
        };
        if reply_gen != generation || reply_seq != seq {
            p.dead = true;
            bail!("microphone reply sequence mismatch");
        }
        Ok(delivered && allowed())
    }

    pub fn call(
        &self,
        s: &ProviderSession,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        self.call_ref(s, &op, allowed)
    }
    /// Like [`Self::call`], for a caller that needs the payload again when it is refused.
    pub fn call_ref(
        &self,
        s: &ProviderSession,
        op: &Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        let c = self.current()?;
        c.verify(s)?;
        let mut p = c
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("worker unavailable"))?;
        ensure!(!c.lost.load(Ordering::Acquire) && allowed());
        let seq = p
            .sequence
            .checked_add(1)
            .context("worker sequence expired")?;
        let generation = c.generation;
        let resize = if let Operation::Resize { desired, .. } = op {
            let layout =
                butterpollo_session::workstation::presentation::feed::video::Topology::decode(
                    desired,
                )
                .context("invalid child topology")?;
            let [d] = layout.displays() else {
                bail!("one child display required")
            };
            use butterpollo_session::workstation::presentation::feed::video::Orientation;
            let rotation = match d.orientation {
                Orientation::Landscape => 0,
                Orientation::Portrait => 90,
                Orientation::LandscapeFlipped => 180,
                Orientation::PortraitFlipped => 270,
            };
            Some((d.width, d.height, d.scale_pct, rotation))
        } else {
            None
        };
        let result: Result<Answer> = {
            let until = Instant::now() + Duration::from_secs(12);
            let mut channel = PipeCallChannel {
                pipe: &p.pipe,
                until,
            };
            drive_call_exchange(
                &mut channel,
                generation,
                seq,
                op,
                &c.lost,
                || {
                    let mut authorized = allowed();
                    if authorized && let Some(size) = resize {
                        c.target.recheck()?;
                        authorized = self.resize(s, seq, size, allowed)?;
                    }
                    Ok(authorized)
                },
                || c.pin.recheck(),
            )
        };
        if let Err(error) = &result {
            tracing::warn!(
                operation = op.name(),
                status = crate::workstation::refusal::status(error),
                "Workstation worker lost during a request"
            );
            c.lost.store(true, Ordering::Release);
            let _ = c.fence.try_send(&[1]);
        }
        p.sequence = seq;
        ensure!(allowed());
        result
    }
    pub fn observe(&self, s: &ProviderSession) -> Result<IsolationEvidence> {
        let c = self.current()?;
        c.verify(s)?;
        let pair = ChildSessions {
            parent: c.target.console.session,
            child: s.identity.session_id,
        };
        c.target.observe_pair(pair)?;
        let Answer::Sample {
            leases: [display, audio, desktop, clipboard, device],
            n,
            first_sound,
        } = self.call(s, Operation::Observe, &|| true)?
        else {
            bail!("missing Work observation")
        };
        if let Some(first) = first_sound {
            let opened = match first.speakers {
                Step::Done => "opened",
                _ => "did not open",
            };
            tracing::info!(
                client = ?first.client,
                speakers = ?first.speakers,
                opened_ms = first.ms,
                "{opened} the session's speakers before its first sound"
            );
        }
        // call has just rechecked the pinned process after receiving the
        // sample. Require that it was the same client, then bracket the
        // independent WTS read with that pin and a fresh verification below.
        ensure!(Arc::ptr_eq(&c, &self.current()?));
        // The helper mints each lease only after verifying that boundary
        // locally. Every sample rechecks every pin and the console verifies
        // the WTS pair and the disabled RDP redirections separately.
        let snapshot = c.target.observe_pair(pair)?;
        c.verify(s)?;
        ensure!(Arc::ptr_eq(&c, &self.current()?));
        let active = |id| {
            snapshot.sessions.iter().any(|entry| {
                entry.session_id == id
                    && entry.connection_status == crate::workstation::ConnectionStatus::Active
            })
        };
        let proof = IsolationEvidence {
            session: SessionEvidence {
                target: s.identity.clone(),
                target_active: active(s.identity.session_id),
                console_active: active(c.target.console.session),
                console_session_id: c.target.console.session,
                console_account: s.identity.account.clone(),
            },
            sample: n,
            media: MediaBoundary {
                display_lease: display,
                audio_lease: audio,
                display_bound: display != 0,
                audio_bound: audio != 0,
            },
            input: InputBoundary {
                desktop_lease: desktop,
                targets_worker: desktop != 0,
                console_isolated: c.target.console.session != s.identity.session_id,
                supported: desktop != 0,
            },
            clipboard: ClipboardBoundary {
                clipboard_lease: clipboard,
                isolated: clipboard != 0,
            },
            device: DeviceBoundary {
                device_lease: device,
                isolated: device != 0,
            },
        };
        proof
            .verify()
            .map_err(|_| anyhow::anyhow!("unverified Work routes"))?;
        Ok(proof)
    }
}
impl Client {
    fn check_playback_pin(&self) -> Result<()> {
        let mut last = self
            .pin_checked
            .lock()
            .map_err(|_| anyhow::anyhow!("worker pin clock unavailable"))?;
        if last.is_none_or(|at| {
            at.elapsed()
                >= butterpollo_media_policy::workstation::playback::PLAYBACK_VERIFY_INTERVAL
        }) {
            self.pin.recheck()?;
            *last = Some(Instant::now());
        }
        ensure!(!self.lost.load(Ordering::Acquire));
        Ok(())
    }

    fn verify(&self, s: &ProviderSession) -> Result<()> {
        self.verify_binding(s)?;
        ensure!(!self.lost.load(Ordering::Acquire));
        self.pin.recheck()
    }

    fn verify_binding(&self, s: &ProviderSession) -> Result<()> {
        let id = &s.identity;
        let account =
            AccountKey::from_verified_pair(&self.target.console.sid, self.target.account_sid())
                .map_err(|_| anyhow::anyhow!("worker account changed"))?;
        ensure!(
            self.generation == s.generation
                && id.worker_pid == self.stamp.pid
                && id.worker_created == self.stamp.created
                && id.logon_id == self.stamp.logon
                && id.session_id == self.target.session()
                && id.session_id > 1
                && self.target.is_worker()
                && id.provider == "native child session"
                && id.desktop == r"WinSta0\Default"
                && account.matches(&id.account)
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workstation::refusal::Number;
    use std::sync::mpsc;

    struct MemoryChannel {
        tx: mpsc::Sender<Vec<u8>>,
        rx: mpsc::Receiver<Vec<u8>>,
    }

    impl CallChannel for MemoryChannel {
        fn send_frame(&mut self, bytes: &[u8]) -> Result<()> {
            ensure!(bytes.len() <= 65536);
            self.tx
                .send(bytes.to_vec())
                .map_err(|_| anyhow::anyhow!("peer disconnected"))
        }

        fn recv_frame(&mut self) -> Result<Vec<u8>> {
            self.rx
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| anyhow::anyhow!("peer response timed out"))
        }

        fn send_payload(&mut self, _: &Payload) -> Result<()> {
            bail!("unexpected bulk payload send")
        }

        fn recv_payload(&mut self, _: &mut Payload) -> Result<()> {
            bail!("unexpected bulk payload receive")
        }
    }

    fn ipc_pair() -> (MemoryChannel, MemoryChannel) {
        let (sup_tx, worker_rx) = mpsc::channel();
        let (worker_tx, sup_rx) = mpsc::channel();
        (
            MemoryChannel {
                tx: sup_tx,
                rx: sup_rx,
            },
            MemoryChannel {
                tx: worker_tx,
                rx: worker_rx,
            },
        )
    }

    #[test]
    fn a_games_worker_and_a_work_worker_refuse_each_others_operations() {
        let both = [
            Operation::Observe,
            Operation::Inventory,
            Operation::Release {
                input: true,
                media: true,
            },
        ];
        let game = [Operation::GameProbe { generation: 1 }, Operation::GamePad];
        let work = [
            Operation::First,
            Operation::Desktop {
                app: 1,
                generation: 1,
            },
            Operation::Terminal {
                app: 1,
                generation: 1,
            },
            Operation::Restart { generation: 1 },
            Operation::Clipboard,
            Operation::ClearClipboard { pending: None },
            Operation::Playback { route: 1, limit: 1 },
            Operation::StopPlayback(1),
            Operation::ReleaseBrowser(1),
        ];
        assert!(both.iter().all(|op| op.serves(true) && op.serves(false)));
        assert!(game.iter().all(|op| op.serves(true) && !op.serves(false)));
        assert!(work.iter().all(|op| !op.serves(true) && op.serves(false)));
    }

    #[test]
    fn authorization_limits_match_operation_budgets() {
        assert_eq!(
            authorization_limit(&Operation::Browser {
                visit: 1,
                app: 10,
                event: [0; 16],
                wheel: None,
            }),
            2
        );
        assert_eq!(
            authorization_limit(&Operation::Restart { generation: 1 }),
            2 * MAX_APPLICATIONS
        );
        assert_eq!(
            authorization_limit(&Operation::Close {
                app: 10,
                pid: 42,
                created: 99,
                wait: true,
            }),
            1
        );
        assert_eq!(authorization_limit(&Operation::First), 1);
        assert_eq!(
            authorization_limit(&Operation::Desktop {
                app: 10,
                generation: 1,
            }),
            1
        );
        assert_eq!(
            authorization_limit(&Operation::Terminal {
                app: 10,
                generation: 1,
            }),
            1
        );
    }

    #[test]
    fn browser_input_initial_steady_and_rebind_ipc_exchanges_succeed_without_losing_worker()
    -> Result<()> {
        let generation = 7u64;
        let (mut supervisor, worker_chan) = ipc_pair();

        // Worker mirrors `child.rs::work_command` for `Operation::Browser`:
        // initial input and route rebinding authorize once before creating
        // private input and a second time immediately before dispatching;
        // steady-state input on the same bound app authorizes once.
        let worker = std::thread::spawn(move || -> Result<()> {
            let mut active_route: Option<(u64, u64)> = None;
            let request_auth = |tx: &mpsc::Sender<Vec<u8>>,
                                rx: &mpsc::Receiver<Vec<u8>>,
                                seq: u64|
             -> Result<bool> {
                tx.send(serde_json::to_vec(&Envelope {
                    generation,
                    sequence: seq,
                    body: Answer::Authorize,
                })?)?;
                let raw = rx.recv_timeout(Duration::from_secs(2))?;
                let reply: Envelope<bool> = serde_json::from_slice(&raw)?;
                ensure!(reply.generation == generation && reply.sequence == seq);
                Ok(reply.body)
            };

            for _ in 0..3 {
                let raw = worker_chan.rx.recv_timeout(Duration::from_secs(2))?;
                let req: Envelope<Operation> = serde_json::from_slice(&raw)?;
                ensure!(req.generation == generation);
                let Operation::Browser { visit, app, .. } = req.body else {
                    bail!("expected browser operation");
                };
                if active_route.is_some_and(|(v, bound)| v == visit && bound != app) {
                    active_route = None;
                }
                if active_route.is_none() {
                    ensure!(request_auth(
                        &worker_chan.tx,
                        &worker_chan.rx,
                        req.sequence
                    )?);
                    active_route = Some((visit, app));
                }
                ensure!(request_auth(
                    &worker_chan.tx,
                    &worker_chan.rx,
                    req.sequence
                )?);
                worker_chan.tx.send(serde_json::to_vec(&Envelope {
                    generation,
                    sequence: req.sequence,
                    body: Answer::Done,
                })?)?;
            }
            Ok(())
        });

        let lost = AtomicBool::new(false);
        for (seq, app, expected_auths) in [(1u64, 101u64, 2usize), (2, 101, 1), (3, 202, 2)] {
            let mut auths = 0usize;
            let op = Operation::Browser {
                visit: 55,
                app,
                event: [1; 16],
                wheel: None,
            };
            let answer = drive_call_exchange(
                &mut supervisor,
                generation,
                seq,
                &op,
                &lost,
                || {
                    auths += 1;
                    Ok(true)
                },
                || Ok(()),
            )?;
            assert!(matches!(answer, Answer::Done));
            assert_eq!(auths, expected_auths, "seq {seq} app {app}");
            assert!(!lost.load(Ordering::Acquire));
        }

        worker.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn a_window_list_that_fails_ends_the_worker_only_if_the_session_failed_too() {
        let generation = 5u64;
        let (mut supervisor, worker_chan) = ipc_pair();
        let running = || Process {
            app: 7,
            pid: 42,
            created: 99,
            size: Some((800, 600)),
            additional: vec![],
        };
        // Each request finds the next one of these: whether the windows could be listed, and
        // whether everything else still holds.
        let looks = [(false, true), (true, true), (false, true), (false, false)];
        let worker = std::thread::spawn(move || -> Result<()> {
            let mut looks = looks.into_iter();
            // Like the worker's own loop: the first error ends it.
            while let Ok(raw) = worker_chan.rx.recv_timeout(Duration::from_secs(2)) {
                let request: Envelope<Operation> = serde_json::from_slice(&raw)?;
                let body = match request.body {
                    Operation::Observe => Answer::Sample {
                        leases: [1; 5],
                        n: request.sequence,
                        first_sound: None,
                    },
                    Operation::Inventory => {
                        let (listed, holds) = looks.next().context("one look too many")?;
                        let listed = listed
                            .then(|| vec![running()])
                            .context("a window changed during the look");
                        inventory_answer(vec![1], listed, || {
                            ensure!(holds, "worker route changed");
                            Ok(())
                        })?
                    }
                    _ => bail!("unexpected operation"),
                };
                worker_chan.tx.send(serde_json::to_vec(&Envelope {
                    generation,
                    sequence: request.sequence,
                    body,
                })?)?;
            }
            Ok(())
        });

        let lost = AtomicBool::new(false);
        let mut sequence = 0;
        let mut ask = |op: Operation| {
            sequence += 1;
            drive_call_exchange(
                &mut supervisor,
                generation,
                sequence,
                &op,
                &lost,
                || Ok(true),
                || Ok(()),
            )
        };
        assert!(matches!(ask(Operation::Inventory), Ok(Answer::Denied)));
        // Pictures go out only as long as the worker answers these.
        assert!(matches!(ask(Operation::Observe), Ok(Answer::Sample { .. })));
        assert!(matches!(
            ask(Operation::Inventory),
            Ok(Answer::Inventory { displays, processes })
                if displays == [1] && matches!(&processes[..], [p] if p.app == 7)
        ));
        assert!(matches!(ask(Operation::Inventory), Ok(Answer::Denied)));
        assert!(matches!(ask(Operation::Observe), Ok(Answer::Sample { .. })));
        assert!(ask(Operation::Inventory).is_err());
        let ended = worker.join().unwrap().unwrap_err();
        assert_eq!(ended.to_string(), "worker route changed");
    }

    #[test]
    fn a_first_window_that_shows_no_picture_refuses_the_start_and_keeps_the_worker() {
        let generation = 6u64;
        let (mut supervisor, worker_chan) = ipc_pair();
        // Whether the first window could be shown, and whether the session still holds.
        let looks = [(false, true), (true, true), (true, false)];
        let worker = std::thread::spawn(move || -> Result<()> {
            for (n, (shown, holds)) in (1..).zip(looks) {
                let raw = worker_chan.rx.recv_timeout(Duration::from_secs(2))?;
                let request: Envelope<Operation> = serde_json::from_slice(&raw)?;
                ensure!(matches!(request.body, Operation::First));
                let shown = shown.then_some(()).context(Number(1 << 10));
                let shown = shown.context("private text about a window");
                let body = first_answer(
                    during(Step::FirstPicture, shown),
                    || during(Step::Worker, holds.then_some(()).context("changed")),
                    || Ok(n),
                )?;
                worker_chan.tx.send(serde_json::to_vec(&Envelope {
                    generation,
                    sequence: request.sequence,
                    body,
                })?)?;
            }
            Ok(())
        });
        let lost = AtomicBool::new(false);
        let mut sequence = 0;
        let mut first = || {
            sequence += 1;
            let op = Operation::First;
            let allow = || Ok(true);
            drive_call_exchange(
                &mut supervisor,
                generation,
                sequence,
                &op,
                &lost,
                allow,
                || Ok(()),
            )
        };
        let why = LastWords {
            step: Step::FirstPicture,
            status: Some(1 << 10),
        };
        assert!(matches!(first(), Ok(Answer::NoPicture(said)) if said == why));
        assert!(matches!(first(), Ok(Answer::Frame(2))));
        assert!(first().is_err());
        let ended = worker.join().unwrap().unwrap_err();
        assert_eq!(LastWords::of(&ended).step, Step::Worker);
    }

    #[test]
    fn last_words_name_the_innermost_step_and_nothing_private() {
        let error = Err::<(), _>(anyhow::anyhow!("C:\\private").context(Number(5)));
        let error = during(Step::Request, during(Step::Routes, error)).unwrap_err();
        let said = serde_json::to_string(&LastWords::of(&error)).unwrap();
        assert_eq!(said, r#"{"step":"routes","status":5}"#);
        let unnamed = LastWords::of(&anyhow::anyhow!("no step"));
        assert_eq!((unnamed.step, unnamed.status), (Step::Control, None));
        // An answer that is still in the pipe is never taken for them.
        assert!(serde_json::from_str::<LastWords>(r#"{"step":"routes","body":1}"#).is_err());
    }

    #[test]
    fn excess_authorization_exchanges_fail_and_trip_lost_for_browser_and_single_auth_ops() {
        let generation = 9u64;

        // Browser allows at most 2 authorization exchanges; a 3rd must fail.
        {
            let (mut supervisor, worker_chan) = ipc_pair();
            let worker = std::thread::spawn(move || {
                let raw = worker_chan.rx.recv_timeout(Duration::from_secs(2)).unwrap();
                let req: Envelope<Operation> = serde_json::from_slice(&raw).unwrap();
                for _ in 0..3 {
                    let _ = worker_chan.tx.send(
                        serde_json::to_vec(&Envelope {
                            generation,
                            sequence: req.sequence,
                            body: Answer::Authorize,
                        })
                        .unwrap(),
                    );
                    if worker_chan
                        .rx
                        .recv_timeout(Duration::from_millis(200))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let lost = AtomicBool::new(false);
            let mut auths = 0usize;
            let op = Operation::Browser {
                visit: 55,
                app: 101,
                event: [2; 16],
                wheel: None,
            };
            let res = drive_call_exchange(
                &mut supervisor,
                generation,
                1,
                &op,
                &lost,
                || {
                    auths += 1;
                    Ok(true)
                },
                || Ok(()),
            );
            assert!(res.is_err(), "3rd browser authorization must be rejected");
            assert_eq!(auths, 2);
            drop(supervisor);
            worker.join().unwrap();
        }

        // Non-browser single-auth operations (e.g. Close) still reject a 2nd exchange.
        {
            let (mut supervisor, worker_chan) = ipc_pair();
            let worker = std::thread::spawn(move || {
                let raw = worker_chan.rx.recv_timeout(Duration::from_secs(2)).unwrap();
                let req: Envelope<Operation> = serde_json::from_slice(&raw).unwrap();
                for _ in 0..2 {
                    let _ = worker_chan.tx.send(
                        serde_json::to_vec(&Envelope {
                            generation,
                            sequence: req.sequence,
                            body: Answer::Authorize,
                        })
                        .unwrap(),
                    );
                    if worker_chan
                        .rx
                        .recv_timeout(Duration::from_millis(200))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let lost = AtomicBool::new(false);
            let mut auths = 0usize;
            let op = Operation::Close {
                app: 101,
                pid: 42,
                created: 1000,
                wait: false,
            };
            let res = drive_call_exchange(
                &mut supervisor,
                generation,
                1,
                &op,
                &lost,
                || {
                    auths += 1;
                    Ok(true)
                },
                || Ok(()),
            );
            assert!(res.is_err(), "2nd Close authorization must be rejected");
            assert_eq!(auths, 1);
            drop(supervisor);
            worker.join().unwrap();
        }
    }

    #[test]
    fn fence_scope_polls_non_ipc_cancellation_and_restores_on_drop() {
        assert!(!fenced());
        let tripped = Arc::new(AtomicBool::new(false));
        let outer = FenceScope::enter({
            let tripped = Arc::clone(&tripped);
            move || tripped.load(Ordering::Acquire)
        });
        assert!(!fenced());
        {
            let inner = FenceScope::enter(|| true);
            assert!(fenced());
            drop(inner);
        }
        assert!(!fenced());
        tripped.store(true, Ordering::Release);
        assert!(fenced());
        drop(outer);
        assert!(!fenced());
    }
}
