//! Host side of the bounded Work service channels. A long clipboard request
//! cannot monopolize the microphone, playback or cancellation sockets.
use super::{AppVideo, Setup, WorkstationMedia, launcher::Session};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_session::workstation::{
    IsolationEvidence,
    provider::ProviderSession,
    supervisor::{
        extras::Without,
        rpc::{self, CallChannel, media_wire as wire},
    },
};
use std::{
    os::fd::AsFd,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, atomic::Ordering},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};
pub mod bulk;
pub use super::card::Trouble;
pub use rpc::{Answer, HelperStep, LastWords, Operation, PlaybackPacket, Process, during, fenced};

#[derive(Clone, Default)]
pub struct WorkerLink {
    pub(super) profile: PathBuf,
    pub(super) video: Option<AppVideo>,
    pub(super) card: Option<super::card::Offer>,
    missing: Arc<Mutex<LeftOut>>,
    without: Without,
    current: Arc<Mutex<Weak<Client>>>,
}
pub(super) struct Client {
    session: Arc<Session>,
    expected: ProviderSession,
    calls: Mutex<Line>,
    playback: Mutex<Line>,
    microphone: Mutex<Line>,
    fence: WorkstationMedia,
    epoch: std::sync::atomic::AtomicU64,
}

impl Client {
    pub(super) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    fn fail(&self) {
        self.session.lost.store(true, Ordering::Release);
        // Interrupt an in-flight call even when the cancellation queue is full.
        let _ = rustix::net::shutdown(&self.fence, rustix::net::Shutdown::Both);
    }

    /// The worker says on a channel of its own when the graphics card stops doing its part.
    fn hear_of_trouble(&self, control: &WorkstationMedia) -> Result<()> {
        let (socket, remote) = WorkstationMedia::pair()?;
        control.transfer(
            &"trouble",
            remote.as_fd(),
            Instant::now() + Duration::from_secs(3),
        )?;
        let session = Arc::downgrade(&self.session);
        std::thread::Builder::new()
            .name("work-trouble".into())
            .spawn(move || {
                // Ends with the worker, whose end of the channel closes then.
                const YEARS: Duration = Duration::from_secs(10 * 365 * 86_400);
                while let Ok(trouble) = socket.receive(Instant::now() + YEARS)
                    && let Some(session) = session.upgrade()
                {
                    if let Some(report) = &session.report {
                        report.tell(trouble);
                    }
                }
            })?;
        Ok(())
    }

    /// The expected identity came from this session's immutable, pinned
    /// worker.
    fn recheck(&self, watched: bool) -> Result<()> {
        self.session
            .recheck(self.expected.generation, watched)
            .inspect_err(|_| self.fail())
    }

    /// The worker sends exactly one answer per sequence. Retiring a broken
    /// channel prevents a late reply being read as the next request's answer.
    fn media<T>(
        &self,
        line: &Mutex<Line>,
        allowed: &dyn Fn() -> bool,
        denied: T,
        call: impl FnOnce(&mut Line, u64) -> Result<T>,
    ) -> Result<T> {
        let epoch = self.epoch();
        let mut line = line.lock().unwrap();
        let permitted = || -> Result<bool> {
            self.recheck(true)?;
            Ok(allowed() && self.epoch() == epoch)
        };
        if !permitted()? {
            return Ok(denied);
        }
        let result = call(&mut line, epoch);
        line.buffer.zeroize();
        let answer = result.inspect_err(|_| self.fail())?;
        Ok(if permitted()? { answer } else { denied })
    }
}

struct Line {
    socket: WorkstationMedia,
    sequence: u64,
    buffer: Zeroizing<Vec<u8>>,
}
impl Line {
    fn connect(control: &WorkstationMedia, kind: &str) -> Result<Mutex<Self>> {
        let (socket, remote) = WorkstationMedia::pair()?;
        control.transfer(
            &kind,
            remote.as_fd(),
            Instant::now() + Duration::from_secs(3),
        )?;
        Ok(Mutex::new(Self {
            socket,
            sequence: 0,
            buffer: Zeroizing::default(),
        }))
    }
    fn next(&mut self) -> Result<u64> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .context("expired Work channel")?;
        Ok(self.sequence)
    }
    fn receive(&mut self, limit: usize, until: Instant) -> Result<&[u8]> {
        self.socket.receive_up_to(&mut self.buffer, limit, until)?;
        Ok(&self.buffer)
    }
}
struct Exchange<'a> {
    scope: Option<u64>,
    socket: &'a WorkstationMedia,
    until: Instant,
}
impl CallChannel for Exchange<'_> {
    fn send_frame(&mut self, bytes: &[u8]) -> Result<()> {
        match self.scope.take() {
            Some(epoch) => self.socket.send_scoped(epoch, bytes, self.until),
            None => self.socket.send(bytes, self.until),
        }
    }
    fn recv_frame(&mut self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.socket.receive_into(&mut bytes, self.until)?;
        Ok(bytes)
    }
    fn send_payload(&mut self, data: &bulk::Payload) -> Result<()> {
        data.send_parts(|part| self.send_frame(part))
    }
    fn recv_payload(&mut self, data: &mut bulk::Payload) -> Result<()> {
        data.receive_parts(|part| self.socket.receive_into(part, self.until))
    }
}

impl WorkerLink {
    pub fn in_profile(profile: &Path) -> Self {
        Self {
            profile: profile.to_owned(),
            ..Default::default()
        }
    }
    pub fn with_video(mut self, video: AppVideo) -> Self {
        self.video = Some(video);
        self
    }
    /// Lets Work use the graphics card with this render node. Without one, `node` says why. `told`
    /// hears what the card can't do while Work is open, and `None` when that is over.
    pub fn with_card(
        mut self,
        node: std::result::Result<PathBuf, String>,
        told: impl Fn(Option<Trouble>) + Send + Sync + 'static,
    ) -> Self {
        self.card = Some(super::card::Offer::new(node, Arc::new(told)));
        self
    }
    pub fn for_game(self, _app: u32) -> Self {
        self
    }
    pub fn left_out(&self) -> LeftOut {
        self.missing.lock().unwrap().clone()
    }
    /// The extras that the newest session goes on without.
    pub fn without(&self) -> Without {
        self.without.clone()
    }
    pub fn leave_out(&self, ids: LeftOut) {
        *self.missing.lock().unwrap() = ids;
    }
    pub(super) fn connect(
        &self,
        session: Arc<Session>,
        pipe: &WorkstationMedia,
        setup: &Setup,
    ) -> Result<Arc<Client>> {
        let expected = ProviderSession {
            generation: session.generation(),
            identity: session.evidence()?.target,
        };
        let (fence, remote) = WorkstationMedia::pair()?;
        pipe.transfer(
            setup,
            remote.as_fd(),
            Instant::now() + Duration::from_secs(3),
        )?;
        let client = Arc::new(Client {
            session,
            expected,
            fence,
            epoch: Default::default(),
            calls: Line::connect(pipe, "service")?,
            playback: Line::connect(pipe, "playback")?,
            microphone: Line::connect(pipe, "microphone")?,
        });
        client.hear_of_trouble(pipe)?;
        let mut current = self.current.lock().unwrap();
        ensure!(current.upgrade().is_none(), "Work already has a worker");
        *current = Arc::downgrade(&client);
        Ok(client)
    }
    fn client(&self, session: &ProviderSession) -> Result<Arc<Client>> {
        let c = self
            .current
            .lock()
            .unwrap()
            .upgrade()
            .context("missing Work helper")?;
        ensure!(c.expected == *session);
        c.session.live().inspect_err(|_| c.fail())?;
        Ok(c)
    }
    pub fn security_keys(
        &self,
        _s: &ProviderSession,
    ) -> Option<Arc<crate::workstation::webauthn::Bridge>> {
        None
    }
    pub fn interrupt_keys(&self) {}
    pub fn documents(&self, s: &ProviderSession) -> Result<Arc<super::share::Documents>> {
        let session = self.client(s)?;
        let docs = session.session.sandbox.documents()?;
        docs.verify()?;
        session.recheck(false)?;
        Ok(docs.clone())
    }
    pub fn console_user(&self, s: &ProviderSession) -> Option<crate::user_folder::ExpectedUser> {
        self.client(s).ok()?.recheck(false).ok()?;
        Some(crate::user_folder::ExpectedUser {
            session_id: Some(crate::process::current_session().ok()?),
            account_sid: Some(crate::process::own_sid().ok()?),
        })
    }
    pub fn confirm_exit(&self, s: &ProviderSession) -> Result<bool> {
        let current = self.current.lock().unwrap();
        let c = current.upgrade().context("missing Work helper")?;
        ensure!(c.expected == *s);
        Ok(c.session.exited())
    }
    pub fn interrupt(&self) {
        // Serialize the short nonblocking write with taking a client. No
        // new request can see the new epoch before its fence is readable.
        let current = self.current.lock().unwrap();
        if let Some(c) = current.upgrade() {
            if let Some(next) = c.epoch().checked_add(1)
                && matches!(c.fence.write_packet(&next.to_le_bytes()), Ok(true))
            {
                c.epoch.store(next, Ordering::Release);
            } else {
                c.fail();
            }
        }
    }
    pub fn call(
        &self,
        s: &ProviderSession,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        self.call_ref(s, &op, allowed)
    }
    pub fn call_ref(
        &self,
        s: &ProviderSession,
        op: &Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        let client = self.client(s)?;
        let epoch = client.epoch();
        let watched = matches!(op, Operation::Browser { .. } | Operation::Clipboard);
        let cleanup = matches!(
            op,
            Operation::Release { .. }
                | Operation::ReleaseBrowser(_)
                | Operation::ClearClipboard { .. }
                | Operation::StopPlayback(_)
        );
        let observe = matches!(op, Operation::Observe);
        let mut line = client.calls.lock().unwrap();
        let permitted = || -> Result<bool> {
            client.recheck(watched)?;
            Ok(allowed() && client.epoch() == epoch)
        };
        if !permitted()? {
            return Ok(Answer::Denied);
        }
        let sequence = line.next()?;
        let mut exchange = Exchange {
            scope: Some(epoch),
            socket: &line.socket,
            until: Instant::now() + Duration::from_secs(12),
        };
        // A denial during a call must send Authorize(false) and still drain
        // the final reply (including bulk data). Never revive a denied call
        // on a later authorization within the same exchange.
        let mut authorized = true;
        let mut completed = false;
        let answer = rpc::drive_call_exchange(
            &mut exchange,
            s.generation,
            sequence,
            op,
            &client.session.lost,
            || {
                authorized &= permitted()?;
                Ok(authorized)
            },
            || {
                completed = permitted()?;
                Ok(())
            },
        )
        .inspect_err(|_| client.fail())?;
        if !authorized
            || !completed
            || client.epoch() != epoch
            || (cleanup && !matches!(answer, Answer::Done))
            || (observe
                && !matches!(
                    answer,
                    Answer::Sample {
                        first_sound: None,
                        ..
                    }
                ))
        {
            return Ok(Answer::Denied);
        }
        Ok(answer)
    }
    pub fn observe(&self, s: &ProviderSession) -> Result<IsolationEvidence> {
        let c = self.client(s)?;
        // An interruption can fence an observation already in flight. Discard its reply
        // and sample the same pinned worker again under the new grant epoch.
        let epoch = c.epoch();
        let mut sample = self.call(s, Operation::Observe, &|| true)?;
        if matches!(sample, Answer::Denied) && c.epoch() != epoch {
            sample = self.call(s, Operation::Observe, &|| true)?;
        }
        let Answer::Sample { leases, n, .. } = sample else {
            bail!("missing Work observation")
        };
        ensure!(Arc::ptr_eq(&c, &self.client(s)?));
        let owner = c.session.verify(s).inspect_err(|_| c.fail())?;
        rpc::verified_sample(owner, leases, n)
    }
    pub fn call_playback(
        &self,
        s: &ProviderSession,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        let request = match op {
            Operation::Playback { route, limit } => wire::PlaybackReq::Pull { route, limit },
            Operation::StopPlayback(route) => wire::PlaybackReq::Stop { route },
            _ => bail!("invalid Work playback command"),
        };
        let c = self.client(s)?;
        let stop = matches!(request, wire::PlaybackReq::Stop { .. });
        c.media(&c.playback, allowed, Answer::Denied, |line, epoch| {
            let seq = line.next()?;
            let until = Instant::now() + Duration::from_secs(4);
            let request = wire::encode_playback_request(s.generation, seq, request)?;
            line.socket.send_scoped(epoch, &request, until)?;
            let (generation, sequence, body) =
                wire::decode_playback_response(line.receive(wire::MAX_PLAYBACK_RESPONSE, until)?)?;
            ensure!(generation == s.generation && sequence == seq);
            Ok(match body {
                wire::PlaybackResp::Audio(packets) if !stop => Answer::Audio(packets),
                wire::PlaybackResp::Done if stop => Answer::Done,
                _ => Answer::Denied,
            })
        })
    }
    pub fn call_microphone(
        &self,
        s: &ProviderSession,
        samples: &[i16],
        started: Instant,
        allowed: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let c = self.client(s)?;
        c.media(&c.microphone, allowed, false, |line, epoch| {
            let seq = line.next()?;
            let until = Instant::now() + Duration::from_secs(2);
            let age = started.elapsed().as_micros().try_into().unwrap_or(u32::MAX);
            wire::encode_mic_request(&mut line.buffer, s.generation, seq, age, samples)?;
            line.buffer.extend_from_slice(&clock_us().to_le_bytes());
            line.socket.send_scoped(epoch, &line.buffer, until)?;
            line.buffer.zeroize();
            let (generation, sequence, reply) =
                wire::decode_mic_reply(line.receive(wire::MIC_RESP_LEN, until)?)?;
            ensure!(generation == s.generation && sequence == seq);
            Ok(reply)
        })
    }
}

/// Host and worker share the same Linux monotonic clock. Carry the enqueue
/// time with the private mic packet so a stalled worker cannot play old input.
pub(super) fn clock_us() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (t.tv_sec as u64) * 1_000_000 + (t.tv_nsec as u64) / 1000
}

type LeftOut =
    std::collections::BTreeMap<u64, Option<butterpollo_session::workstation::store_app::Refusal>>;
