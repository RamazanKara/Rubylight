//! An attachment is replaceable. The session, display, app, and workers are
//! held exactly once by the shared host. No return can start or evict a game.
pub(super) mod desktop;
pub(super) mod input;
mod motors;
mod sink;
mod translate;
mod voice;
use super::{Link, packet};
use crate::{
    Service,
    device::Device,
    launch::{Failure, fail, plan},
    operations::device_key,
};
use anyhow::{Result, ensure};
use butterpollo_stream::{
    network,
    state::Session,
    stream::{LOST_CONNECTION_HOLD, connection_lost},
};
use rubylight_native::wire::{
    feedback::{Feedback, Need},
    record::{Urgent, reason, target},
    stream::close,
};
use rubylight_native_api::stream::{
    Answer, Attachment, PictureTrack, PlanRequest, Reason, SoundTrack, Track,
};
use std::sync::{
    Arc, Condvar, Mutex, OnceLock, Weak,
    atomic::{AtomicU32, Ordering},
};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Book {
    next: AtomicU32,
    sessions: Mutex<HashMap<u64, Entry>>,
}

#[derive(Clone)]
enum Entry {
    Live(Weak<Active>),
    Lost(Arc<Recovery>),
}

/// No codec, display lease, session, input state or connection survives here.
/// The shared host alone decides whether the original game can still be joined.
pub(crate) struct Recovery {
    focus: input::Focus,
    screen: Option<Arc<butterpollo_stream::stream::native::Screen>>,
    owner: [u8; 32],
    until: Instant,
    pub answer: Answer,
    pub options: rubylight_native_api::stream::Options,
    pub game: Option<rubylight_native_api::session::GameTarget>,
}

fn advance(answer: &mut Answer) -> Option<()> {
    for track in answer
        .tracks
        .pictures
        .iter_mut()
        .map(|p| &mut p.track)
        .chain(answer.tracks.sounds.iter_mut().map(|s| &mut s.track))
        .chain(answer.tracks.microphone.iter_mut())
    {
        track.epoch = track.epoch.checked_add(1)?;
    }
    Some(())
}

fn stale() -> Failure {
    fail(Reason::Stale, "This stream is no longer attached.")
}
fn moved() -> Failure {
    fail(Reason::Moved, "The stream moved to another device.")
}

impl Book {
    /// One clock from the last packet. At the ping timeout release the workers
    /// just like GameStream. Keep only the right to request a fresh shared
    /// resume during the display hold. Shutdown cancels both stages.
    pub(crate) fn expire(&self, shutdown: bool) {
        let now = Instant::now();
        self.sessions.lock().unwrap().retain(|_, entry| {
            let weak = match entry {
                Entry::Lost(saved) => {
                    if let Some(screen) = &saved.screen {
                        let _ = screen.observe();
                    }
                    return !shutdown && now < saved.until;
                }
                Entry::Live(weak) => weak,
            };
            let Some(active) = weak.upgrade() else {
                return false;
            };
            if let Some(screen) = active.screen.get() {
                let _ = screen.observe();
            }
            let mut state = active.state.lock().unwrap();
            if state.ending {
                return false;
            }
            if shutdown {
                active.stop(&mut state);
                return false;
            }
            let Some(last) = state.last_received() else {
                active.stop(&mut state);
                return false;
            };
            let lost = last + active.hold;
            if now < lost {
                return true;
            }
            let Some(session) = active.session().filter(|s| !s.stopping()) else {
                return active.session.get().is_none();
            };
            let Some(service) = active.host.upgrade() else {
                return false;
            };
            let mut focus = active.devices.lock().unwrap().focus();
            let screen = active.screen.get().cloned();
            if let Some(screen) = &screen
                && (screen.observe() != focus.lock_epoch() || screen.locked() || screen.away())
            {
                focus.revoke();
            }
            state.lost = Some(last);
            connection_lost(&service.h, &session);
            active.stop(&mut state);
            let until = lost + LOST_CONNECTION_HOLD;
            if now >= until || (!state.answer.plan.pictures.is_empty() && active.game.is_none()) {
                return false;
            }
            *entry = Entry::Lost(Arc::new(Recovery {
                focus,
                screen,
                owner: active.owner,
                until,
                answer: state.answer.clone(),
                options: active.options.clone(),
                game: active.game.clone(),
            }));
            true
        });
    }

    /// Notify every live session whose client asked about Windows session switches
    /// before closing the endpoint at shutdown. Returns whether any session was notified.
    pub(crate) fn notify_session_switch(&self) -> bool {
        let live: Vec<Arc<Active>> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter_map(|entry| match entry {
                Entry::Live(weak) => weak.upgrade(),
                Entry::Lost(_) => None,
            })
            .collect();
        let mut notified = false;
        for active in live {
            let mut state = active.state.lock().unwrap();
            if state.ending {
                continue;
            }
            if let Some(link) = state.link.upgrade()
                && state.on(&link)
                && active.send_session_switch_locked(&mut state, &link)
            {
                active.stop(&mut state);
                notified = true;
            }
        }
        notified
    }

    /// Check again under the shared launch turn after admission. Another
    /// connection might have returned or started a new stream in the meantime.
    pub(crate) fn holds(&self, saved: &Arc<Recovery>) -> bool {
        matches!(self.sessions.lock().unwrap().get(&saved.answer.attachment.session),
            Some(Entry::Lost(current)) if Arc::ptr_eq(current, saved) && Instant::now() < current.until)
    }

    #[cfg(test)]
    pub(crate) fn age_disconnect(&self, id: u64, age: Duration) -> bool {
        let table = self.sessions.lock().unwrap();
        let Some(Entry::Live(weak)) = table.get(&id) else {
            return false;
        };
        let Some(active) = weak.upgrade() else {
            return false;
        };
        let mut state = active.state.lock().unwrap();
        if state.lost.is_none() {
            return false;
        }
        state.lost = Some(Instant::now() - age);
        true
    }

    fn next_id(&self) -> Option<u32> {
        self.next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .ok()
            .map(|id| id + 1)
    }

    pub fn begin(
        &self,
        service: &Arc<Service>,
        owner: [u8; 32],
        link: &Arc<Link>,
        mut answer: Answer,
        options: &rubylight_native_api::stream::Options,
        previous: Option<&Recovery>,
    ) -> Result<(Arc<Active>, Answer)> {
        let buffer = options.receive_kib[0];
        let id = self
            .next_id()
            .ok_or_else(|| anyhow::anyhow!("attachment limit"))?;
        if let Some(saved) = previous {
            answer.attachment = Attachment {
                id,
                ..saved.answer.attachment
            };
            answer.tracks = saved.answer.tracks.clone();
            answer.plan.revision = saved.answer.plan.revision;
            advance(&mut answer).ok_or_else(|| anyhow::anyhow!("track epoch exhausted"))?;
        } else {
            answer.attachment = Attachment {
                run: service.run,
                session: u64::from(id),
                id,
                owner_revision: service.h.moves.owner_revision(),
            };
            if let Some(p) = answer.plan.pictures.first() {
                answer.tracks.pictures.push(PictureTrack {
                    entry: p.id,
                    track: Track { id: 1, epoch: 1 },
                    surface: 1,
                    transform: 1,
                });
            }
            if let Some(a) = answer.plan.sounds.first() {
                answer.tracks.sounds.push(SoundTrack {
                    entry: a.id,
                    track: Track { id: 2, epoch: 1 },
                    format: 1,
                });
            }
            if answer.plan.microphone {
                answer.tracks.microphone = Some(Track { id: 3, epoch: 1 });
            }
        }
        let game = if answer.plan.pictures.is_empty() {
            None
        } else {
            butterpollo_stream::launch::remote_game(&service.h)
                .map(|game| butterpollo_stream::quit::game_target(&service.h, &game))
        };
        let hold = network::ping_timeout(&service.h.config.read().unwrap());
        let initial_epoch = answer.tracks.pictures.first().map_or(0, |p| p.track.epoch);
        let state = State {
            answer: answer.clone(),
            link: Arc::downgrade(link),
            lost: None,
            paused: false,
            ending: false,
            ready: false,
            sounding: false,
            access_warning: None,
            access_ended_sent: false,
            session_switch_sent: false,
            feedback: FeedbackState::new(initial_epoch),
        };
        let watched = (!answer.plan.pictures.is_empty() || answer.plan.microphone)
            .then(|| {
                service.pipeline.as_ref().map(|media| {
                    butterpollo_stream::stream::native::Screen::watch(media, &service.h)
                })
            })
            .flatten();
        let (focus, lock_epoch) = match (previous, &watched) {
            (Some(saved), Some(screen)) => {
                let mut focus = saved.focus;
                let epoch = screen.observe();
                if epoch != focus.lock_epoch() || screen.locked() || screen.away() {
                    focus.revoke();
                }
                (focus, epoch)
            }
            (Some(saved), None) => (saved.focus, saved.focus.lock_epoch()),
            (None, Some(screen)) => (input::Focus::default(), screen.observe()),
            (None, None) => (input::Focus::default(), 0),
        };
        let screen = OnceLock::new();
        if let Some(watched) = watched {
            let _ = screen.set(watched);
        }
        let active = Arc::new(Active {
            owner,
            host: Arc::downgrade(service),
            hold,
            game,
            options: options.clone(),
            buffer,
            session: OnceLock::new(),
            state: Mutex::new(state),
            wake: Condvar::new(),
            input_route: Mutex::new(input::Route::new(link, &answer)),
            devices: Mutex::new(input::Receiver::returning(focus, lock_epoch)),
            screen,
            mic_policy: Default::default(),
            video: Mutex::default(),
            refs: Mutex::default(),
            audio: Mutex::default(),
        });
        link.attach(&active, &answer, buffer)?;
        let mut table = self.sessions.lock().unwrap();
        ensure!(!*service.stopping.borrow());
        table.retain(|_, entry| !matches!(entry, Entry::Lost(saved)
            if owner == saved.owner && saved.answer.plan.pictures.is_empty() == answer.plan.pictures.is_empty()
                && saved.answer.plan.sounds.is_empty() == answer.plan.sounds.is_empty()));
        table.insert(
            answer.attachment.session,
            Entry::Live(Arc::downgrade(&active)),
        );
        Ok((active, answer))
    }

    pub fn resume(
        &self,
        device: &Device,
        link: &Arc<Link>,
        old: Attachment,
    ) -> Result<Answer, Failure> {
        let service = &device.service;
        if old.run != service.run {
            return Err(stale());
        }
        // Continue here takes the same lock before advancing the owner revision.
        let _turn = service.h.launch_transition.lock().unwrap();
        if old.owner_revision != service.h.moves.owner_revision() {
            return Err(moved());
        }
        self.expire(false);
        let owner = device_key(device).map_err(|_| stale())?;
        if !device.viewer() || *service.stopping.borrow() {
            return Err(stale());
        }
        let entry = self
            .sessions
            .lock()
            .unwrap()
            .get(&old.session)
            .cloned()
            .ok_or_else(stale)?;
        let active = match entry {
            Entry::Live(active) => active
                .upgrade()
                .filter(|a| a.owner == owner)
                .ok_or_else(stale)?,
            Entry::Lost(saved) => {
                if saved.owner != owner || saved.answer.attachment != old {
                    return Err(stale());
                }
                drop(_turn);
                return crate::launch::recover(device, link, saved);
            }
        };
        let session = active.session().ok_or_else(stale)?;
        butterpollo_stream::launch::negotiate::check_attachment(
            &service.h,
            &session.launch,
            "native_resume",
        )
        .map_err(crate::launch::failed)?;
        let mut state = active.state.lock().unwrap();
        if state.ending
            || state.answer.attachment != old
            || state.on(link)
            || *service.stopping.borrow()
            || session.stopping()
        {
            return Err(stale());
        }
        if link.current().is_some() {
            return Err(fail(
                Reason::Conflict,
                "This connection already has a stream.",
            ));
        }
        plan::check(&link.hello, &state.answer.plan)
            .map_err(|error| error.holding(&state.answer))?;
        let mut answer = state.answer.clone();
        answer.attachment.id = self.next_id().ok_or_else(stale)?;
        advance(&mut answer).ok_or_else(stale)?;
        if answer.tracks.microphone.is_some() {
            crate::launch::check_microphone(&service.h, &session.launch)
                .map_err(crate::launch::failed)?;
            if session.launch.mic_only()
                && device.current(|c| c.allows(butterpollo_session::state::LAUNCH_APPS))
                    != Some(true)
            {
                return Err(fail(
                    Reason::Forbidden,
                    "A microphone-only session needs the launch permission.",
                ));
            }
        }
        link.attach(&active, &answer, active.buffer)
            .map_err(|_| stale())?;
        if let Some(old) = state.link.upgrade() {
            // The old connection may not have noticed the loss yet.
            old.closed.store(true, Ordering::Release);
            old.connection.close(close::DONE);
        }
        *active.input_route.lock().unwrap() = input::Route::new(link, &answer);
        state.answer = answer.clone();
        state.link = Arc::downgrade(link);
        session
            .timing_report
            .attachment
            .store(u64::from(answer.attachment.id), Ordering::Release);
        session
            .timing_report
            .disconnected
            .store(false, Ordering::Release);
        state.lost = None;
        state.paused = false;
        state.ready = false;
        state.sounding = false;
        if let Some(epoch) = state.answer.tracks.pictures.first().map(|p| p.track.epoch) {
            state.feedback.reset(epoch);
        }
        if session.client_ip() != link.peer().ip() {
            link.roamed();
        }
        session.request_host_keyframe();
        active.wake.notify_all();
        Ok(answer)
    }
}

impl Link {
    pub fn live(&self) -> bool {
        !self.closed.load(Ordering::Acquire) && self.connection.close_reason().is_none()
    }
    fn attach(&self, active: &Arc<Active>, answer: &Answer, buffer: u32) -> Result<()> {
        ensure!(self.live());
        if let Some(p) = answer.plan.pictures.first() {
            self.output.configure(
                p.bitrate_kbps,
                buffer,
                Duration::from_secs_f64(1000. / f64::from(p.rate_millihz)),
            );
        } else if let Some(a) = answer.plan.sounds.first() {
            self.output
                .configure(1_000, buffer, Duration::from_millis(u64::from(a.packet_ms)));
        } else if answer.tracks.microphone.is_some() {
            self.output
                .configure(1_000, buffer, Duration::from_millis(10));
        }
        let voice = answer
            .tracks
            .microphone
            .map_or(0, |t| (u32::from(t.id) << 16) | u32::from(t.epoch));
        self.voice_track.store(voice, Ordering::Release);
        self.heard(self.output.now());
        // Never hold this lock while configuring the output: each send turn
        // checks the current session before sealing a batch.
        self.window.received(Instant::now());
        *self.active.lock().unwrap() = Some(Arc::downgrade(active));
        Ok(())
    }
    pub(crate) fn current(&self) -> Option<Arc<Active>> {
        self.active.lock().unwrap().as_ref()?.upgrade()
    }
    pub(super) fn roamed(&self) {
        use butterpollo_stream::network;
        self.roam_tx.send_modify(|n| *n = n.wrapping_add(1));
        if let Some(session) = self.current().and_then(|a| a.session()) {
            let ip = self.peer().ip();
            session.roamed_with_scope(
                ip,
                Instant::now(),
                network::tunnelled_ip(ip) || !network::local_network(ip),
            );
        }
    }
    // Called with the send turn held. Do not lock QUIC or the stream state:
    // both can themselves be waiting for a turn.
    pub(super) fn may_send(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && self.viewer()
            && self.active.lock().unwrap().as_ref().is_none_or(|active| {
                active
                    .upgrade()
                    .and_then(|a| a.session())
                    .is_some_and(|s| !s.stopping())
            })
    }
    pub fn require(&self) -> Result<Arc<Active>, Failure> {
        self.current().ok_or_else(stale)
    }
    fn notify(&self, event: Urgent<'_>) {
        let queued = crate::device::Event::new(event)
            .is_ok_and(|record| self.events.try_send(record).is_ok());
        if !queued {
            self.connection.close(close::LIMIT);
        }
    }
    fn notify_final(&self, event: Urgent<'_>, close_code: u32) -> bool {
        crate::device::Event::final_notice(event, close_code)
            .is_ok_and(|record| self.events.try_send(record).is_ok())
    }
    pub(super) fn disconnect(&self) {
        self.closed.store(true, Ordering::Release);
        self.wake_input();
        let Some(active) = self.current() else { return };
        let mut state = active.state.lock().unwrap();
        if state.ending || !state.on(self) {
            return;
        }
        if !self.viewer() {
            active.stop(&mut state);
            return;
        }
        if let Some(session) = active.session() {
            session.timing_report.disconnect();
        }
        state.lost = Some(self.window.last_received());
        state.link = Weak::new();
    }

    pub fn action(&self, action: Urgent<'_>) -> Result<(), u16> {
        let Some(active) = self.current() else {
            return Err(reason::GONE);
        };
        let mut state = active.state.lock().unwrap();
        if state.ending || !state.on(self) {
            return Err(reason::GONE);
        }
        match action {
            Urgent::Stop {
                what: target::ATTACHMENT,
                id,
            } if id == state.answer.attachment.id => active.stop(&mut state),
            Urgent::Message(message)
                if message.id
                    == rubylight_protocol::frame_warp::FRAME_WARP_REQUEST_MESSAGE_TYPE =>
            {
                let Some(picture) = state.answer.tracks.pictures.first() else {
                    return Err(reason::GONE);
                };
                if (message.scope, message.epoch) != (picture.track.id, picture.track.epoch) {
                    return Err(reason::GONE);
                }
                let service = active.host.upgrade().ok_or(reason::GONE)?;
                let session = active.session().ok_or(reason::GONE)?;
                drop(state);
                let config =
                    butterpollo_stream::stream::effective_config(&service.h, &session.launch)
                        .map_err(|_| reason::GONE)?;
                if !self
                    .hello
                    .kinds
                    .contains(&rubylight_native::wire::datagram::kind::BESIDE)
                    || !butterpollo_stream::extensions::offered(&service.h, &config).frame_warp
                {
                    return Err(reason::NO_RIGHT);
                }
                session
                    .frame_warp
                    .on_request(message.payload)
                    .ok_or(reason::UNKNOWN)?;
            }
            Urgent::TrackPause { track, paused } => {
                if !state
                    .answer
                    .tracks
                    .pictures
                    .iter()
                    .any(|entry| entry.track.id == track)
                {
                    return Err(reason::GONE);
                }
                if state.paused != paused {
                    if !paused {
                        let current = &mut state.answer.tracks.pictures[0].track;
                        current.epoch = current.epoch.checked_add(1).ok_or(reason::GONE)?;
                        let next_epoch = current.epoch;
                        self.notify(Urgent::TrackChanged {
                            track,
                            epoch: next_epoch,
                            format: 0,
                            reason: reason::RESUMED,
                        });
                        state.ready = false;
                        state.feedback.reset(next_epoch);
                        if let Some(session) = active.session() {
                            session.request_host_keyframe();
                        }
                    }
                    state.paused = paused;
                    active.wake.notify_all();
                }
            }
            _ => return Err(reason::UNKNOWN),
        }
        Ok(())
    }
}

/// Grace window after sending a keyframe so an in-flight pre-keyframe
/// `Feedback(need=Keyframe, shards=0)` never requests a second startup keyframe.
const KEYFRAME_FLIGHT_GRACE: Duration = Duration::from_millis(150);

pub(super) struct FeedbackState {
    epoch: u16,
    last_report: Option<u32>,
    shards: u32,
    lost: u32,
    unrepaired: u32,
    need_requested: bool,
    seen_clean: bool,
    last_keyframe_at: Option<Instant>,
}

impl FeedbackState {
    fn new(epoch: u16) -> Self {
        Self {
            epoch,
            last_report: None,
            shards: 0,
            lost: 0,
            unrepaired: 0,
            need_requested: false,
            seen_clean: false,
            last_keyframe_at: None,
        }
    }
    pub(super) fn reset(&mut self, epoch: u16) {
        self.epoch = epoch;
        self.last_report = None;
        self.shards = 0;
        self.lost = 0;
        self.unrepaired = 0;
        self.need_requested = false;
        self.seen_clean = false;
        self.last_keyframe_at = None;
    }
    pub(super) fn on_keyframe_sent(&mut self, epoch: u16, at: Instant) {
        if self.epoch != epoch {
            self.reset(epoch);
        }
        self.need_requested = false;
        self.last_keyframe_at = Some(at);
    }
}

struct State {
    answer: Answer,
    link: Weak<Link>,
    lost: Option<Instant>,
    paused: bool,
    ending: bool,
    ready: bool,
    sounding: bool,
    /// `None` unless the client negotiated `access_notice`. Otherwise the last
    /// deadline for which a 5-minute warning was queued.
    access_warning: Option<u64>,
    access_ended_sent: bool,
    session_switch_sent: bool,
    feedback: FeedbackState,
}
impl State {
    fn last_received(&self) -> Option<Instant> {
        self.lost
            .or_else(|| self.link.upgrade().map(|l| l.window.last_received()))
    }
    fn on(&self, link: &Link) -> bool {
        std::ptr::eq(self.link.as_ptr(), link)
    }
    fn parked(&self) -> bool {
        self.paused || self.lost.is_some() || self.ending
    }
}

pub(crate) struct Active {
    owner: [u8; 32],
    host: Weak<Service>,
    hold: Duration,
    game: Option<rubylight_native_api::session::GameTarget>,
    options: rubylight_native_api::stream::Options,
    buffer: u32,
    session: OnceLock<Weak<Session>>,
    state: Mutex<State>,
    wake: Condvar,
    input_route: Mutex<input::Route>,
    // These are scratch buffers, each used by exactly one producer.
    devices: Mutex<input::Receiver>,
    screen: OnceLock<Arc<butterpollo_stream::stream::native::Screen>>,
    mic_policy: Mutex<Option<(u64, bool)>>,
    video: Mutex<sink::Video>,
    refs: Mutex<RefMap>,
    audio: Mutex<packet::Sounds>,
}

/// Maps per-epoch wire picture numbers onto the encoder's one-based frame counter
/// for long-term reference confirmations and invalidation ranges.
#[derive(Default)]
pub(super) struct RefMap {
    epoch: u16,
    offset: u64,
    newest_wire: u32,
    confirmed_wire: u32,
    anchor_wire: u32,
    marks: VecDeque<(u32, u64)>,
}

impl RefMap {
    pub(super) fn record(
        &mut self,
        epoch: u16,
        wire: u32,
        encoder_frame: u64,
        idr: bool,
        ltr_marked: bool,
        after_invalidation: bool,
    ) -> u32 {
        if self.epoch != epoch || idr {
            self.epoch = epoch;
            self.offset = encoder_frame.saturating_sub(u64::from(wire));
            self.newest_wire = wire;
            self.confirmed_wire = 0;
            self.anchor_wire = 0;
            self.marks.clear();
        } else {
            self.newest_wire = wire;
        }
        if ltr_marked {
            if self.marks.len() >= 32 {
                self.marks.pop_front();
            }
            self.marks.push_back((wire, encoder_frame));
        }
        if idr {
            0
        } else if after_invalidation {
            self.anchor_wire
        } else {
            wire.wrapping_sub(1)
        }
    }

    fn confirm(&mut self, epoch: u16, have: u32, mut ack: impl FnMut(u64)) {
        if self.epoch != epoch
            || have == 0
            || have <= self.confirmed_wire
            || have > self.newest_wire
        {
            return;
        }
        self.confirmed_wire = have;
        while self.marks.front().is_some_and(|&(w, _)| w <= have) {
            let (w, enc) = self.marks.pop_front().unwrap();
            self.anchor_wire = w;
            ack(enc);
        }
        if self.anchor_wire == 0 {
            self.anchor_wire = have;
        }
    }

    fn invalidation_range(&mut self, epoch: u16, have: u32) -> Option<(u64, u64)> {
        if self.epoch != epoch || have == 0 || have >= self.newest_wire {
            return None;
        }
        self.anchor_wire = if self.anchor_wire == 0 {
            have
        } else {
            self.anchor_wire.min(have)
        };
        let first = self
            .offset
            .saturating_add(u64::from(have))
            .saturating_add(1);
        let last = self.offset.saturating_add(u64::from(self.newest_wire));
        (first <= last).then_some((first, last))
    }
}
impl Active {
    fn session(&self) -> Option<Arc<Session>> {
        self.session.get()?.upgrade()
    }
    fn send_access_ended_locked(&self, state: &mut State, link: &Link) -> bool {
        use rubylight_native::wire::record::Message;
        use rubylight_protocol::access::{ACCESS_UPDATE_MESSAGE_TYPE, Notice};
        if state.access_warning.is_none() {
            return false;
        }
        if state.access_ended_sent {
            return true;
        }
        let payload = Notice::Ended.encode();
        let queued = link.notify_final(
            Urgent::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: ACCESS_UPDATE_MESSAGE_TYPE,
                payload: &payload,
            }),
            close::REVOKED,
        );
        if queued {
            state.access_ended_sent = true;
            if let Some(end) = self.session().and_then(|s| s.access_end()) {
                state.access_warning = Some(end);
            }
        }
        queued
    }
    fn session_switch_decision(&self) -> butterpollo_session::session::session_return::Switch {
        use butterpollo_session::session::session_return::Switch;
        if !butterpollo_stream::session_return::switching() {
            return Switch::No;
        }
        let Some(service) = self.host.upgrade() else {
            return Switch::No;
        };
        let Some(session) = self.session() else {
            return Switch::No;
        };
        butterpollo_stream::session_return::goodbye(&service.h, &session, true)
    }
    fn send_session_switch_locked(&self, state: &mut State, link: &Link) -> bool {
        use butterpollo_session::session::session_return::Switch;
        if state.session_switch_sent {
            return true;
        }
        if self.session_switch_decision() != Switch::ComesBack {
            return false;
        }
        let Some(track) = state
            .answer
            .tracks
            .pictures
            .first()
            .map(|p| p.track.id)
            .or_else(|| state.answer.tracks.sounds.first().map(|s| s.track.id))
            .or_else(|| state.answer.tracks.microphone.map(|m| m.id))
        else {
            return false;
        };
        let queued = link.notify_final(
            Urgent::TrackEnded {
                track,
                reason: reason::SESSION_SWITCH,
            },
            close::DONE,
        );
        if queued {
            state.session_switch_sent = true;
        }
        queued
    }
    pub(crate) fn poll_access_notice(&self, link: &Link, device_expired: bool) -> bool {
        use rubylight_native::wire::record::Message;
        use rubylight_protocol::access::{ACCESS_UPDATE_MESSAGE_TYPE, Notice, WARNING_SECONDS};
        let Some(session) = self.session() else {
            return false;
        };
        let mut state = self.state.lock().unwrap();
        if !state.on(link) {
            return false;
        }
        if session.access_ended() || device_expired {
            return self.send_access_ended_locked(&mut state, link);
        }
        if state.ending || session.stopping() {
            return false;
        }
        let Some(warned) = state.access_warning else {
            return false;
        };
        let Some(end) = session.access_end() else {
            return false;
        };
        if warned == end {
            return false;
        }
        let left = end.saturating_sub(butterpollo_session::state::access::now());
        if left == 0 || left > u64::from(WARNING_SECONDS) {
            return false;
        }
        let payload = Notice::Ending(left as u32).encode();
        link.notify(Urgent::Message(Message {
            action: false,
            scope: 0,
            epoch: 0,
            id: ACCESS_UPDATE_MESSAGE_TYPE,
            payload: &payload,
        }));
        state.access_warning = Some(end);
        false
    }
    fn stop(&self, state: &mut State) {
        state.ending = true;
        if let Some(session) = self.session() {
            session.stop();
        }
        self.wake.notify_all();
    }
    pub fn end(&self, link: &Link, attachment: Attachment) -> Result<(), Failure> {
        let mut state = self.state.lock().unwrap();
        if !state.on(link) || attachment != state.answer.attachment {
            return Err(stale());
        }
        self.stop(&mut state);
        Ok(())
    }
    pub fn revise(&self, link: &Link, request: PlanRequest) -> Result<Answer, Failure> {
        let mut state = self.state.lock().unwrap();
        if !state.on(link) || state.ending || request.attachment != state.answer.attachment {
            return Err(stale());
        }
        let answer = &mut state.answer;
        if answer.plan.revision != request.plan.revision {
            return Err(stale().holding(answer));
        }
        plan::check(&link.hello, &request.plan).map_err(|error| error.holding(answer))?;
        let mut wanted = request.plan;
        let mut previous = answer.plan.clone();
        if let (Some(p), Some(new)) = (previous.pictures.first_mut(), wanted.pictures.first()) {
            p.bitrate_kbps = new.bitrate_kbps;
        }
        if previous != wanted {
            return Err(
                fail(Reason::WouldInterrupt, "This change needs a new stream.").holding(answer),
            );
        }
        let session = self.session().filter(|s| !s.stopping()).ok_or_else(stale)?;
        wanted.revision = wanted.revision.checked_add(1).ok_or_else(stale)?;
        if let Some(p) = wanted.pictures.first_mut()
            && p.bitrate_kbps != answer.plan.pictures[0].bitrate_kbps
        {
            let service = self.host.upgrade().ok_or_else(stale)?;
            let config = butterpollo_stream::stream::effective_config(&service.h, &session.launch)
                .map_err(|error| fail(Reason::Unavailable, error).holding(answer))?;
            let applied = butterpollo_media_policy::stream_policy::runtime_bitrate_kbps_for(
                &config,
                session.config.codec,
                p.bitrate_kbps,
            );
            butterpollo_stream::launch::bitrate::set_client_bitrate(
                &session,
                p.bitrate_kbps,
                applied,
            );
            link.output.set_bitrate(applied);
            p.bitrate_kbps = applied;
        }
        answer.plan = wanted;
        Ok(answer.clone())
    }
    pub(super) fn feedback(&self, link: &Link, report: &Feedback) {
        let Some(session) = self.session().filter(|s| !s.stopping()) else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        if !state.on(link) || state.parked() {
            return;
        }
        let Some(p) = state.answer.tracks.pictures.first() else {
            return;
        };
        let track = p.track;
        let invalidation = state
            .answer
            .plan
            .pictures
            .first()
            .is_some_and(|picture| picture.invalidation);
        let Some(status) = report
            .tracks
            .iter()
            .find(|t| t.track == track.id && t.epoch == track.epoch)
        else {
            return;
        };
        if state
            .feedback
            .last_report
            .is_some_and(|last| (report.report.wrapping_sub(last) as i32) <= 0)
        {
            return;
        }
        state.feedback.last_report = Some(report.report);
        if state.feedback.epoch != track.epoch {
            state.feedback.reset(track.epoch);
        }
        let now = Instant::now();
        let d_shards = status.shards.wrapping_sub(state.feedback.shards);
        let d_lost = status.lost.wrapping_sub(state.feedback.lost);
        let d_unrepaired = status.unrepaired.wrapping_sub(state.feedback.unrepaired);
        state.feedback.shards = status.shards;
        state.feedback.lost = status.lost;
        state.feedback.unrepaired = status.unrepaired;
        let loss_delta = d_shards > 0 || d_lost > 0 || d_unrepaired > 0;
        let need_recovery = if status.need == Need::Nothing {
            state.feedback.seen_clean = true;
            state.feedback.need_requested = false;
            None
        } else if !state.ready
            || state.feedback.need_requested
            || session.idr.load(Ordering::Acquire)
            || session.invalidation_pending.load(Ordering::Acquire)
        {
            None
        } else {
            let real_need = d_unrepaired > 0
                || d_lost > 0
                || d_shards > 0
                || status.have > 0
                || state.feedback.seen_clean
                || state
                    .feedback
                    .last_keyframe_at
                    .is_some_and(|at| now.saturating_duration_since(at) >= KEYFRAME_FLIGHT_GRACE);
            if real_need {
                state.feedback.need_requested = true;
                Some(status.need)
            } else {
                None
            }
        };
        let want_resend = status.need == Need::Nothing && !report.missing.is_empty();
        drop(state);
        if status.have != 0 {
            self.refs
                .lock()
                .unwrap()
                .confirm(track.epoch, status.have, |enc| {
                    if let Ok(frame) = u32::try_from(enc) {
                        session.acknowledge_reference(&frame.to_le_bytes());
                    }
                });
        }
        if loss_delta {
            session.record_native_loss(d_shards, d_lost, d_unrepaired, now);
        }
        match need_recovery {
            Some(Need::Keyframe) => session.request_client_keyframe(),
            Some(Need::After) => {
                if invalidation
                    && let Some((first, last)) = self
                        .refs
                        .lock()
                        .unwrap()
                        .invalidation_range(track.epoch, status.have)
                {
                    session.request_invalidation(first, last);
                } else {
                    session.request_client_keyframe();
                }
            }
            _ if want_resend => {
                if let Ok(mut video) = self.video.try_lock() {
                    // Never delay an in-progress picture to retry one it supersedes.
                    let sink::Video {
                        recent, packets, ..
                    } = &mut *video;
                    let Some(payload) = recent.as_ref().and_then(|frame| frame.payload().ok())
                    else {
                        return;
                    };
                    packets.resend(&link.output, track, payload, &report.missing, || {
                        !session.stopping()
                            && link.live()
                            && self.state.lock().unwrap().sending(link, track)
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub(super) mod input_tests;

#[cfg(test)]
mod review_m5_tests {
    use super::*;
    use butterpollo_session::session::{Role, Transport};
    use butterpollo_stream::{
        state::test_support::Fixture,
        stream::{Media, reconnect_harness},
    };
    use rubylight_native::wire::{
        VERSION,
        datagram::kind,
        hello::{ClientHello, role},
        picture::{chroma, codec},
    };
    use rubylight_native_api::stream::{Options, Picture, Plan};
    use std::sync::atomic::AtomicBool;

    #[tokio::test]
    async fn review_m5_startup_watch_does_not_wipe_saved_lease() {
        let f = Fixture::new();
        let client = f.client(u32::MAX);
        let recorder = Arc::new(reconnect_harness::Fixture {
            record_inputs: AtomicBool::new(true),
            screen_starting: Arc::new(AtomicBool::new(true)),
            ..Default::default()
        });
        f.host.set_reconnect_fixture(recorder.clone());
        let media = Media::loopback().unwrap();
        let host = crate::listen_on(
            f.host.clone(),
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            Arc::new(()),
            axum::Router::new(),
            false,
            Some(media.clone()),
        )
        .unwrap();
        let mut ep = rubylight_native::endpoint(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            None,
            Arc::new(()),
        )
        .unwrap();
        ep.set_default_client_config(
            rubylight_native::client_config(
                crate::identity(&f.host).unwrap(),
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        let conn = rubylight_native::Connection::new(
            ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                .unwrap()
                .await
                .unwrap(),
        )
        .unwrap();
        let mut urgent = conn
            .open(rubylight_native::wire::stream::URGENT)
            .await
            .unwrap();
        let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
        let hello = ClientHello {
            version: VERSION,
            role: role::PLAY,
            ciphers,
            fastest,
            picture_tracks: 1,
            sound_tracks: 1,
            kinds: vec![
                kind::PICTURE,
                kind::SOUND,
                kind::FEEDBACK,
                kind::CLOCK,
                kind::INPUT,
            ],
            codecs: vec![rubylight_native::wire::hello::CodecOffer {
                codec: codec::H264,
                width: 1280,
                height: 720,
                rate: 60000,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut buf = vec![];
        assert!(hello.encode_into(&mut buf));
        urgent.write_record(&buf).await.unwrap();
        let _ = urgent.read_record(&mut buf).await.unwrap();
        let link = host
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(Weak::upgrade)
            .unwrap();
        let mut saved_answer = Answer {
            plan: Plan {
                revision: 1,
                pictures: vec![Picture {
                    id: 5,
                    width: 1280,
                    height: 720,
                    rate_millihz: 60000,
                    bitrate_kbps: 8000,
                    codec: codec::H264,
                    bits: 8,
                    chroma: chroma::YUV420,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        saved_answer.attachment = Attachment {
            run: host.service.run,
            session: 1,
            id: 1,
            owner_revision: f.host.moves.owner_revision(),
        };
        saved_answer.tracks.pictures.push(PictureTrack {
            entry: 5,
            track: Track { id: 1, epoch: 1 },
            surface: 1,
            transform: 1,
        });
        let saved = Recovery {
            focus: input::Focus::for_test(Some((1, 1)), u32::MAX, 0),
            screen: None,
            owner: [1; 32],
            until: Instant::now() + Duration::from_secs(60),
            answer: saved_answer.clone(),
            options: Options::default(),
            game: None,
        };
        let (active, _) = host
            .service
            .sessions
            .begin(
                &host.service,
                [1; 32],
                &link,
                saved_answer,
                &Options::default(),
                Some(&saved),
            )
            .unwrap();
        let mut launch = f.launch(client, Role::Stream);
        launch.transport = Transport::Native;
        let session = Session::new(launch, Default::default());
        let id = session.launch.id.clone();
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(id.clone(), session.clone());
        let _ = active.session.set(Arc::downgrade(&session));
        media.register_native(&id, active.clone());
        let mut poll = media.recorded_input(&f.host);

        // First poll while Screen is still starting: private() is fail-closed,
        // yet the saved focus lease must stay intact.
        assert!(active.screen.get().unwrap().private());
        poll();
        assert_eq!(
            active.devices.lock().unwrap().focus().lease(),
            Some((1, 1)),
            "startup before Screen is ready must not wipe the saved focus lease"
        );

        // Once Screen reports Unlocked, private() clears and the saved lease remains intact.
        recorder.screen_starting.store(false, Ordering::Release);
        assert!(!active.screen.get().unwrap().private());
        poll();
        assert_eq!(
            active.devices.lock().unwrap().focus().lease(),
            Some((1, 1)),
            "valid saved lease must survive Screen becoming ready unlocked"
        );

        // A real lock afterwards revokes the saved lease.
        recorder.screen_locked.store(true, Ordering::Release);
        poll();
        assert_eq!(
            active.devices.lock().unwrap().focus().lease(),
            None,
            "an actual PC lock must revoke the saved focus lease"
        );

        // Lock+unlock while the link is closed (before ping_timeout) also revokes a live lease.
        recorder.screen_locked.store(false, Ordering::Release);
        let epoch_now = active.screen.get().unwrap().observe();
        *active.devices.lock().unwrap() = input::Receiver::returning(
            input::Focus::for_test(Some((2, 1)), u32::MAX, epoch_now),
            epoch_now,
        );
        link.closed.store(true, Ordering::Release);
        recorder.screen_locked.store(true, Ordering::Release);
        poll();
        recorder.screen_locked.store(false, Ordering::Release);
        poll();
        assert_eq!(
            active.devices.lock().unwrap().focus().lease(),
            None,
            "lock+unlock while link is closed before ping_timeout must revoke the lease"
        );

        // Seat switch via host.note_session_switch() revokes a saved Entry::Lost focus lease.
        let before_switch = active.screen.get().unwrap().observe();
        f.host.note_session_switch();
        let after_switch = active.screen.get().unwrap().observe();
        assert_ne!(before_switch, after_switch);

        media.remove_native(&id, false);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn access_notice_sends_warning_and_ended_only_when_negotiated() {
        use butterpollo_session::state::access;
        use butterpollo_stream::stream::native::Sink;
        use rubylight_native::wire::record::Message;
        use rubylight_protocol::access::{ACCESS_UPDATE_MESSAGE_TYPE, Notice};

        for negotiated in [true, false] {
            let f = Fixture::new();
            let mut client = f.client(u32::MAX);
            client.set_access_duration(Some(access::FOUR_HOURS));
            f.host.paired.write().unwrap().clients[0] = client.clone();
            let media = Media::loopback().unwrap();
            let host = crate::listen_on(
                f.host.clone(),
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                Arc::new(()),
                axum::Router::new(),
                false,
                Some(media.clone()),
            )
            .unwrap();
            let mut ep = rubylight_native::endpoint(
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                None,
                Arc::new(()),
            )
            .unwrap();
            ep.set_default_client_config(
                rubylight_native::client_config(
                    crate::identity(&f.host).unwrap(),
                    Some(&f.host.identity.der),
                    false,
                )
                .unwrap(),
            );
            let conn = rubylight_native::Connection::new(
                ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                    .unwrap()
                    .await
                    .unwrap(),
            )
            .unwrap();
            let mut urgent = conn
                .open(rubylight_native::wire::stream::URGENT)
                .await
                .unwrap();
            let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
            let hello = ClientHello {
                version: VERSION,
                role: role::PLAY,
                ciphers,
                fastest,
                picture_tracks: 1,
                sound_tracks: 1,
                kinds: vec![
                    kind::PICTURE,
                    kind::PARITY,
                    kind::SOUND,
                    kind::FEEDBACK,
                    kind::CLOCK,
                    kind::INPUT,
                ],
                codecs: vec![rubylight_native::wire::hello::CodecOffer {
                    codec: codec::H264,
                    width: 1280,
                    height: 720,
                    rate: 60000,
                    ..Default::default()
                }],
                ..Default::default()
            };
            let mut buf = vec![];
            assert!(hello.encode_into(&mut buf));
            urgent.write_record(&buf).await.unwrap();
            let _ = urgent.read_record(&mut buf).await.unwrap();
            let link = host
                .service
                .hub
                .as_ref()
                .unwrap()
                .routes
                .read()
                .unwrap()
                .peers
                .values()
                .find_map(Weak::upgrade)
                .unwrap();
            let answer = Answer {
                plan: Plan {
                    revision: 1,
                    pictures: vec![Picture {
                        id: 1,
                        width: 1280,
                        height: 720,
                        rate_millihz: 60000,
                        bitrate_kbps: 8000,
                        codec: codec::H264,
                        bits: 8,
                        chroma: chroma::YUV420,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            };
            let options = Options {
                access_notice: negotiated,
                ..Default::default()
            };
            let (active, _) = host
                .service
                .sessions
                .begin(&host.service, [1; 32], &link, answer, &options, None)
                .unwrap();
            let mut launch = f.launch(client.clone(), Role::Stream);
            launch.transport = Transport::Native;
            launch.options.extensions.access_notice = negotiated;
            let session = Arc::new(Session::new(launch, Default::default()));
            active.clone().attached(&session);

            // Set deadline within 5 minutes -> Warning fires if negotiated.
            let soon = access::now() + 180;
            session.set_access_end(Some(soon));
            if negotiated {
                let record =
                    tokio::time::timeout(Duration::from_secs(2), urgent.read_record(&mut buf))
                        .await
                        .unwrap()
                        .unwrap();
                let Some(Urgent::Message(Message {
                    action: false,
                    scope: 0,
                    epoch: 0,
                    id: ACCESS_UPDATE_MESSAGE_TYPE,
                    payload,
                })) = Urgent::decode(record)
                else {
                    panic!("expected ACCESS_UPDATE_MESSAGE_TYPE");
                };
                assert!(matches!(
                    Notice::decode(payload),
                    Some(Notice::Ending(s)) if (1..=180).contains(&s)
                ));
            } else {
                assert!(
                    tokio::time::timeout(Duration::from_millis(350), urgent.read_record(&mut buf))
                        .await
                        .is_err()
                );
            }

            // Expire access on both client and session -> Ended arrives before close if negotiated.
            client.extra.get_mut(access::WINDOW).unwrap()["start"] = 1.into();
            f.host.paired.write().unwrap().clients[0] = client;
            session.set_access_end(Some(1));
            if negotiated {
                let record =
                    tokio::time::timeout(Duration::from_secs(2), urgent.read_record(&mut buf))
                        .await
                        .unwrap()
                        .unwrap();
                let Some(Urgent::Message(Message {
                    action: false,
                    scope: 0,
                    epoch: 0,
                    id: ACCESS_UPDATE_MESSAGE_TYPE,
                    payload,
                })) = Urgent::decode(record)
                else {
                    panic!("expected final Notice::Ended");
                };
                assert_eq!(Notice::decode(payload), Some(Notice::Ended));
            } else {
                let closed = tokio::time::timeout(Duration::from_secs(2), conn.closed())
                    .await
                    .unwrap();
                assert!(matches!(
                    closed,
                    rubylight_native::quinn::ConnectionError::ApplicationClosed(e)
                        if e.error_code == close::REVOKED.into()
                ));
            }
            host.shutdown().await;
        }
    }

    #[tokio::test]
    async fn launch_curtain_sends_live_progress_and_lift_only_when_negotiated() {
        use butterpollo_stream::stream::native::Sink;
        use rubylight_native::wire::record::{Message, State};
        use rubylight_protocol::launch_curtain::{
            CurtainState, Download, DownloadState, LAUNCH_CURTAIN_STATE_MESSAGE_TYPE, Phase,
        };

        for (curtain, progress) in [(true, true), (true, false), (false, false)] {
            let f = Fixture::new();
            f.host
                .config
                .write()
                .unwrap()
                .values
                .insert("launch_curtain".into(), "true".into());
            let client = f.client(u32::MAX);
            let recorder = Arc::new(reconnect_harness::Fixture {
                record_inputs: AtomicBool::new(true),
                ..Default::default()
            });
            f.host.set_reconnect_fixture(recorder.clone());
            let media = Media::loopback().unwrap();
            let host = crate::listen_on(
                f.host.clone(),
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                Arc::new(()),
                axum::Router::new(),
                false,
                Some(media.clone()),
            )
            .unwrap();
            let mut ep = rubylight_native::endpoint(
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                None,
                Arc::new(()),
            )
            .unwrap();
            ep.set_default_client_config(
                rubylight_native::client_config(
                    crate::identity(&f.host).unwrap(),
                    Some(&f.host.identity.der),
                    false,
                )
                .unwrap(),
            );
            let conn = rubylight_native::Connection::new(
                ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                    .unwrap()
                    .await
                    .unwrap(),
            )
            .unwrap();
            let mut urgent = conn
                .open(rubylight_native::wire::stream::URGENT)
                .await
                .unwrap();
            let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
            let mut buf = Vec::new();
            ClientHello {
                version: VERSION,
                role: role::PLAY,
                ciphers,
                fastest,
                picture_tracks: 1,
                sound_tracks: 1,
                kinds: vec![
                    kind::PICTURE,
                    kind::PARITY,
                    kind::SOUND,
                    kind::FEEDBACK,
                    kind::CLOCK,
                    kind::INPUT,
                ],
                codecs: vec![rubylight_native::wire::hello::CodecOffer {
                    codec: codec::H264,
                    width: 1280,
                    height: 720,
                    rate: 60000,
                    ..Default::default()
                }],
                ..Default::default()
            }
            .encode_into(&mut buf);
            urgent.write_record(&buf).await.unwrap();
            let _ = urgent.read_record(&mut buf).await.unwrap();
            let link = host
                .service
                .hub
                .as_ref()
                .unwrap()
                .routes
                .read()
                .unwrap()
                .peers
                .values()
                .find_map(Weak::upgrade)
                .unwrap();
            let answer = Answer {
                plan: Plan {
                    revision: 1,
                    pictures: vec![Picture {
                        id: 1,
                        width: 1280,
                        height: 720,
                        rate_millihz: 60_000,
                        bitrate_kbps: 8000,
                        codec: codec::H264,
                        bits: 8,
                        chroma: chroma::YUV420,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            };
            let options = Options {
                launch_curtain: curtain,
                launch_curtain_progress: progress,
                ..Default::default()
            };
            let (active, _) = host
                .service
                .sessions
                .begin(&host.service, [1; 32], &link, answer, &options, None)
                .unwrap();
            let mut launch = f.launch(client.clone(), Role::Stream);
            launch.transport = Transport::Native;
            launch.options.extensions.launch_curtain = curtain;
            launch.options.extensions.launch_curtain_progress = progress;
            let session = Session::new(launch, Default::default());
            let id = session.launch.id.clone();
            f.host
                .curtain
                .begin(&id, &client.uuid, "gen-curtain".into(), false);
            f.host
                .sessions
                .lock()
                .unwrap()
                .active
                .insert(id.clone(), session.clone());
            active.clone().attached(&session);
            media.register_native(&id, active.clone());
            let mut poll = media.recorded_input(&f.host);

            let download = Download {
                state: DownloadState::Paused,
                done: 12,
                total: 70,
            };
            f.host.curtain.apply_download_for_test(download);
            poll();

            if curtain {
                let mut state_stream = tokio::time::timeout(Duration::from_secs(2), async {
                    conn.incoming().await.unwrap().await.unwrap()
                })
                .await
                .unwrap();
                assert_eq!(state_stream.kind(), rubylight_native::wire::stream::STATE);
                let rec = tokio::time::timeout(
                    Duration::from_secs(2),
                    state_stream.read_record(&mut buf),
                )
                .await
                .unwrap()
                .unwrap();
                let Some(State::Message(Message {
                    action: false,
                    scope: 0,
                    epoch: 0,
                    id: LAUNCH_CURTAIN_STATE_MESSAGE_TYPE,
                    payload,
                })) = State::decode(rec)
                else {
                    panic!("expected launch curtain state message");
                };
                let state = CurtainState::decode(payload).unwrap();
                assert!(!state.phase.lifts());
                assert_eq!(state.download, progress.then_some(download));

                f.host.curtain.dismiss(&client.uuid).unwrap();
                poll();
                let rec = tokio::time::timeout(
                    Duration::from_secs(2),
                    state_stream.read_record(&mut buf),
                )
                .await
                .unwrap()
                .unwrap();
                let Some(State::Message(Message { payload, .. })) = State::decode(rec) else {
                    panic!("expected dismissed curtain state");
                };
                let lifted = CurtainState::decode(payload).unwrap();
                assert_eq!(lifted.phase, Phase::Dismissed);
            } else {
                assert!(
                    tokio::time::timeout(Duration::from_millis(150), conn.incoming())
                        .await
                        .is_err()
                );
            }

            media.remove_native(&id, false);
            host.shutdown().await;
        }
    }

    #[tokio::test]
    async fn native_encoder_keyframe_pattern_matches_gamestream_on_start_return_and_loss() {
        use butterpollo_media_policy::{
            encoded::{Encoded, Unit},
            performance::Claims,
        };
        use butterpollo_stream::stream::native::Sink;
        use rubylight_native::wire::feedback::{Feedback, Need, TrackState};

        let f = Fixture::new();
        let client = f.client(u32::MAX);
        let media = Media::loopback().unwrap();
        let host = crate::listen_on(
            f.host.clone(),
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            Arc::new(()),
            axum::Router::new(),
            false,
            Some(media.clone()),
        )
        .unwrap();
        let mut ep = rubylight_native::endpoint(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            None,
            Arc::new(()),
        )
        .unwrap();
        ep.set_default_client_config(
            rubylight_native::client_config(
                crate::identity(&f.host).unwrap(),
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        let conn = rubylight_native::Connection::new(
            ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                .unwrap()
                .await
                .unwrap(),
        )
        .unwrap();
        let mut urgent = conn
            .open(rubylight_native::wire::stream::URGENT)
            .await
            .unwrap();
        let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
        let hello = ClientHello {
            version: VERSION,
            role: role::PLAY,
            ciphers,
            fastest,
            picture_tracks: 1,
            sound_tracks: 1,
            kinds: vec![
                kind::PICTURE,
                kind::PARITY,
                kind::SOUND,
                kind::FEEDBACK,
                kind::CLOCK,
                kind::INPUT,
            ],
            codecs: vec![rubylight_native::wire::hello::CodecOffer {
                codec: codec::HEVC,
                width: 2560,
                height: 1440,
                rate: 120_000,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut buf = vec![];
        assert!(hello.encode_into(&mut buf));
        urgent.write_record(&buf).await.unwrap();
        let _ = urgent.read_record(&mut buf).await.unwrap();
        let link = host
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(Weak::upgrade)
            .unwrap();
        let answer = Answer {
            plan: Plan {
                revision: 1,
                pictures: vec![Picture {
                    id: 5,
                    width: 2560,
                    height: 1440,
                    rate_millihz: 120_000,
                    bitrate_kbps: 25_004,
                    codec: codec::HEVC,
                    bits: 8,
                    chroma: chroma::YUV420,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (active, answer) = host
            .service
            .sessions
            .begin(
                &host.service,
                [1; 32],
                &link,
                answer,
                &Options::default(),
                None,
            )
            .unwrap();
        let track = answer.tracks.pictures[0].track;

        let neg = butterpollo_media_policy::rtsp::Negotiated {
            codec: 1,
            width: 2560,
            height: 1440,
            fps: 120,
            rate_millihz: 120_000,
            bitrate_kbps: 25_004,
            moonlight_features: butterpollo_media_policy::rtsp::FEC_STATUS_FEATURE,
            ..Default::default()
        };
        let gs = Session::new(f.launch(client.clone(), Role::Stream), neg.clone());
        let mut nv_launch = f.launch(client, Role::Stream);
        nv_launch.transport = Transport::Native;
        let nv = Session::new(nv_launch, neg);
        let id = nv.launch.id.clone();
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(id.clone(), nv.clone());
        let _ = active.session.set(Arc::downgrade(&nv));
        media.register_native(&id, active.clone());

        let feedback = |report: u32,
                        epoch: u16,
                        need: Need,
                        have: u32,
                        shards: u32,
                        lost: u32,
                        unrepaired: u32| {
            Feedback {
                report,
                stride: 1,
                tracks: vec![TrackState {
                    track: track.id,
                    epoch,
                    need,
                    have,
                    shards,
                    lost,
                    unrepaired,
                }],
                ..Default::default()
            }
        };
        let make_frame = |idr: bool| Encoded {
            bytes: vec![0, 0, 0, 1, 0x40, 1, 2, 3, 4, 5],
            framing: None,
            unit: Unit::Whole,
            idr,
            after_invalidation: false,
            ltr_marked: false,
            frame_cap_bytes: None,
            reencoded: false,
            frame_cap_target: None,
            latency: Some(Duration::from_millis(2)),
            ready_at: Some(Instant::now()),
            presentation: Some(Instant::now()),
        };
        let mut claims = Claims::default();

        // Phase 1: Start — 6 periodic startup Feedback packets while the first keyframe encodes.
        assert!(gs.idr.load(Ordering::Acquire));
        assert!(nv.idr.load(Ordering::Acquire));
        for seq in 0..6 {
            active.feedback(
                &link,
                &feedback(seq, track.epoch, Need::Keyframe, 0, 0, 0, 0),
            );
        }
        assert_eq!(
            nv.stats.idr_requests.load(Ordering::Relaxed),
            gs.stats.idr_requests.load(Ordering::Relaxed),
            "startup feedback must not add extra keyframe requests"
        );
        assert!(
            !nv.warnings().iter().any(|w| w.code == "client_idr_storm"),
            "startup must never raise client_idr_storm"
        );

        // Encoder consumes initial IDR on both and sends keyframe #1 on native.
        assert!(gs.idr.swap(false, Ordering::AcqRel));
        assert!(nv.idr.swap(false, Ordering::AcqRel));
        active
            .video(&nv, make_frame(true), Duration::from_millis(2), &mut claims)
            .unwrap();
        // An in-flight startup Feedback arriving right after keyframe #1 was sent must not re-trigger.
        active.feedback(&link, &feedback(6, track.epoch, Need::Keyframe, 0, 0, 0, 0));
        assert_eq!(nv.stats.idr_requests.load(Ordering::Relaxed), 0);
        assert!(!nv.idr.load(Ordering::Acquire));

        // Client receives keyframe #1 cleanly.
        active.feedback(&link, &feedback(7, track.epoch, Need::Nothing, 1, 10, 0, 0));
        assert_eq!(
            nv.stats.performance.lock().unwrap().fec_totals().reports,
            1,
            "clean native feedback must register in session FEC totals"
        );

        // Phase 2: Return (track pause -> unpause, same pattern as reconnect) + trailing P-frame + 5 startup Feedbacks.
        gs.request_host_keyframe();
        link.action(Urgent::TrackPause {
            track: track.id,
            paused: true,
        })
        .unwrap();
        link.action(Urgent::TrackPause {
            track: track.id,
            paused: false,
        })
        .unwrap();
        let next_epoch = active.state.lock().unwrap().answer.tracks.pictures[0]
            .track
            .epoch;
        // Trailing P-frame before encoder consumes the return IDR must not double-request.
        active
            .video(
                &nv,
                make_frame(false),
                Duration::from_millis(2),
                &mut claims,
            )
            .unwrap();
        for seq in 8..13 {
            active.feedback(
                &link,
                &feedback(seq, next_epoch, Need::Keyframe, 0, 0, 0, 0),
            );
        }
        assert_eq!(
            nv.stats.idr_requests.load(Ordering::Relaxed),
            gs.stats.idr_requests.load(Ordering::Relaxed),
            "return must ask the encoder for exactly one keyframe, matching GameStream"
        );
        assert!(gs.idr.swap(false, Ordering::AcqRel));
        assert!(nv.idr.swap(false, Ordering::AcqRel));
        active
            .video(&nv, make_frame(true), Duration::from_millis(2), &mut claims)
            .unwrap();

        // Phase 3: Real lost keyframe / frame — 5 repeated Feedbacks while recovery encodes must count ONCE.
        gs.request_client_keyframe();
        for seq in 13..18 {
            active.feedback(
                &link,
                &feedback(seq, next_epoch, Need::Keyframe, 0, 20, 5, 3),
            );
        }
        assert_eq!(
            nv.stats.idr_requests.load(Ordering::Relaxed),
            gs.stats.idr_requests.load(Ordering::Relaxed),
            "repeated feedback for the same loss must count once while recovery is pending"
        );
        assert!(nv.idr.load(Ordering::Acquire));
        assert!(
            !nv.warnings().iter().any(|w| w.code == "client_idr_storm"),
            "deduplicated recovery must not trip client_idr_storm"
        );
        let fec = nv.stats.performance.lock().unwrap().fec_totals();
        assert_eq!(fec.missing_packets, 5);
        assert_eq!(fec.unrecoverable_frames, 1);
        assert!(nv.packets_lost_within(Instant::now(), Duration::from_secs(5)));

        // Encoder sends recovery keyframe, then a second real loss occurs -> counts once more.
        assert!(gs.idr.swap(false, Ordering::AcqRel));
        assert!(nv.idr.swap(false, Ordering::AcqRel));
        active
            .video(&nv, make_frame(true), Duration::from_millis(2), &mut claims)
            .unwrap();
        gs.request_client_keyframe();
        active.feedback(
            &link,
            &feedback(18, next_epoch, Need::Keyframe, 0, 30, 8, 5),
        );
        active.feedback(
            &link,
            &feedback(19, next_epoch, Need::Keyframe, 0, 30, 8, 5),
        );
        assert_eq!(
            nv.stats.idr_requests.load(Ordering::Relaxed),
            gs.stats.idr_requests.load(Ordering::Relaxed),
            "a second real loss after recovery must request one more keyframe"
        );
        assert_eq!(
            nv.stats
                .performance
                .lock()
                .unwrap()
                .fec_totals()
                .missing_packets,
            8
        );

        media.remove_native(&id, false);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn native_video_records_shared_host_timings_timing_record_and_session_history() {
        use butterpollo_media_policy::{
            encoded::{Encoded, Unit},
            performance::{Claim, Claims},
            timing_record,
        };
        use butterpollo_stream::stream::native::Sink;
        use rubylight_native::wire::feedback::{Feedback, Need, TrackState};

        let f = Fixture::new();
        let client = f.client(u32::MAX);
        let media = Media::loopback().unwrap();
        let host = crate::listen_on(
            f.host.clone(),
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            Arc::new(()),
            axum::Router::new(),
            false,
            Some(media.clone()),
        )
        .unwrap();
        let mut ep = rubylight_native::endpoint(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            None,
            Arc::new(()),
        )
        .unwrap();
        ep.set_default_client_config(
            rubylight_native::client_config(
                crate::identity(&f.host).unwrap(),
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        let conn = rubylight_native::Connection::new(
            ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                .unwrap()
                .await
                .unwrap(),
        )
        .unwrap();
        let mut urgent = conn
            .open(rubylight_native::wire::stream::URGENT)
            .await
            .unwrap();
        let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
        let hello = ClientHello {
            version: VERSION,
            role: role::PLAY,
            ciphers,
            fastest,
            picture_tracks: 1,
            sound_tracks: 1,
            kinds: vec![
                kind::PICTURE,
                kind::PARITY,
                kind::SOUND,
                kind::FEEDBACK,
                kind::CLOCK,
                kind::INPUT,
            ],
            codecs: vec![rubylight_native::wire::hello::CodecOffer {
                codec: codec::HEVC,
                width: 1280,
                height: 720,
                rate: 120_000,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut buf = vec![];
        assert!(hello.encode_into(&mut buf));
        urgent.write_record(&buf).await.unwrap();
        let _ = urgent.read_record(&mut buf).await.unwrap();
        let link = host
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(Weak::upgrade)
            .unwrap();
        let answer = Answer {
            plan: Plan {
                revision: 1,
                pictures: vec![Picture {
                    id: 5,
                    width: 1280,
                    height: 720,
                    rate_millihz: 120_000,
                    bitrate_kbps: 13_804,
                    codec: codec::HEVC,
                    bits: 8,
                    chroma: chroma::YUV420,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (active, answer) = host
            .service
            .sessions
            .begin(
                &host.service,
                [1; 32],
                &link,
                answer,
                &Options::default(),
                None,
            )
            .unwrap();
        let track = answer.tracks.pictures[0].track;

        let neg = butterpollo_media_policy::rtsp::Negotiated {
            codec: 1,
            width: 1280,
            height: 720,
            fps: 120,
            rate_millihz: 120_000,
            bitrate_kbps: 13_804,
            ..Default::default()
        };
        let mut nv_launch = f.launch(client, Role::Stream);
        nv_launch.transport = Transport::Native;
        let nv = Session::new(nv_launch, neg);
        let id = nv.launch.id.clone();
        *nv.media_epoch.write().unwrap() = Some(link.output.start);
        let (sink, rows) = timing_record::channel(8);
        *nv.timing_record.write().unwrap() = Some(Arc::new(sink));
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(id.clone(), nv.clone());
        let _ = active.session.set(Arc::downgrade(&nv));
        media.register_native(&id, active.clone());

        let mut claims = Claims::default();
        for i in 0..3u32 {
            let now = Instant::now();
            let presented = now - Duration::from_millis(3);
            let claimed = now - Duration::from_millis(2);
            claims.push(Claim {
                key: presented,
                presented,
                detected: presented,
                acquired: claimed,
                published: claimed,
                claimed,
                submitted: claimed,
                ready: now,
            });
            let frame = Encoded {
                bytes: vec![0, 0, 0, 1, 0x40, i as u8, 2, 3, 4, 5],
                framing: None,
                unit: Unit::Whole,
                idr: i == 0,
                after_invalidation: false,
                ltr_marked: false,
                frame_cap_bytes: None,
                reencoded: false,
                frame_cap_target: None,
                latency: Some(Duration::from_millis(2)),
                ready_at: Some(now),
                presentation: Some(presented),
            };
            active
                .video(&nv, frame, Duration::from_millis(2), &mut claims)
                .unwrap();
            std::thread::sleep(Duration::from_millis(4));
        }

        // Feed one Feedback report so loss_percent is populated too.
        active.feedback(
            &link,
            &Feedback {
                report: 1,
                stride: 1,
                tracks: vec![TrackState {
                    track: track.id,
                    epoch: track.epoch,
                    need: Need::Nothing,
                    have: 3,
                    shards: 10,
                    lost: 1,
                    unrepaired: 0,
                }],
                ..Default::default()
            },
        );

        assert_eq!(nv.stats.frames.load(Ordering::Relaxed), 3);
        assert!(nv.stats.packets.load(Ordering::Relaxed) >= 3);
        assert!(nv.stats.bytes.load(Ordering::Relaxed) > 0);
        assert_eq!(nv.stats.video_frame.load(Ordering::Acquire), 4);

        let snap = nv
            .stats
            .performance
            .lock()
            .unwrap()
            .snapshot(Instant::now());
        assert!(
            snap["fps"].as_f64().unwrap_or(0.) > 0.,
            "native performance snapshot must report non-zero fps: {snap}"
        );
        assert!(
            snap["encode_mean_ms"].as_f64().unwrap_or(0.) > 0.,
            "native performance snapshot must report encode_mean_ms: {snap}"
        );
        assert_eq!(snap["stages"]["frames"], 3);

        // Drop timing_record sender so receiver drains cleanly.
        *nv.timing_record.write().unwrap() = None;
        let recorded: Vec<_> = rows.try_iter().collect();
        assert_eq!(
            recorded.len(),
            3,
            "BUTTERPOLLO_TIMING_RECORD must record every native frame"
        );
        assert_eq!(recorded[0].wire_frame, 1);
        assert_eq!(recorded[2].wire_frame, 3);

        let t0 = Instant::now();
        f.host.session_history.sample(&nv.launch.id, 0, t0);
        f.host
            .session_history
            .sample(&nv.launch.id, 3, t0 + Duration::from_secs(1));
        f.host
            .record_session(&nv, butterpollo_session::session_history::REASON_ENDED);
        let entry = &f.host.session_history.entries()[0];
        assert_eq!(entry.transport, "native");
        assert!(entry.mean_fps > 0.);
        assert!(entry.mean_bitrate_kbps > 0.);
        assert!(entry.loss_percent.is_some());
        assert!(entry.timing.is_some());

        media.remove_native(&id, false);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn running_game_guests_changed_and_session_switch_emit_only_when_negotiated() {
        use butterpollo_stream::stream::native::Sink;
        use rubylight_native::wire::record::{Message, State};
        use rubylight_protocol::{
            guests_changed::{self, GUESTS_CHANGED_MESSAGE_TYPE},
            running_game::{self, RUNNING_GAME_MESSAGE_TYPE},
        };

        struct SwitchGuard;
        impl Drop for SwitchGuard {
            fn drop(&mut self) {
                butterpollo_session::session::set_session_switching_for_test(false);
            }
        }

        for negotiated in [true, false] {
            let f = Fixture::new();
            std::fs::create_dir_all(&f.host.directory).unwrap();
            let client = f.client(u32::MAX);
            let mut steam_app = butterpollo_session::state::App::desktop();
            steam_app
                .extra
                .insert("launcher-source".into(), serde_json::json!("steam"));
            steam_app
                .extra
                .insert("launcher-id".into(), serde_json::json!("620"));
            let app_id = steam_app.id();
            f.host.apps.write().unwrap().push(steam_app);
            let recorder = Arc::new(reconnect_harness::Fixture {
                record_inputs: AtomicBool::new(true),
                ..Default::default()
            });
            f.host.set_reconnect_fixture(recorder.clone());
            let media = Media::loopback().unwrap();
            let host = crate::listen_on(
                f.host.clone(),
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                Arc::new(()),
                axum::Router::new(),
                false,
                Some(media.clone()),
            )
            .unwrap();
            let mut ep = rubylight_native::endpoint(
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                None,
                Arc::new(()),
            )
            .unwrap();
            ep.set_default_client_config(
                rubylight_native::client_config(
                    crate::identity(&f.host).unwrap(),
                    Some(&f.host.identity.der),
                    false,
                )
                .unwrap(),
            );
            let conn = rubylight_native::Connection::new(
                ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                    .unwrap()
                    .await
                    .unwrap(),
            )
            .unwrap();
            let mut urgent = conn
                .open(rubylight_native::wire::stream::URGENT)
                .await
                .unwrap();
            let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
            let mut buf = Vec::new();
            ClientHello {
                version: VERSION,
                role: role::PLAY,
                ciphers,
                fastest,
                picture_tracks: 1,
                sound_tracks: 1,
                kinds: vec![
                    kind::PICTURE,
                    kind::PARITY,
                    kind::SOUND,
                    kind::FEEDBACK,
                    kind::CLOCK,
                    kind::INPUT,
                ],
                codecs: vec![rubylight_native::wire::hello::CodecOffer {
                    codec: codec::H264,
                    width: 1280,
                    height: 720,
                    rate: 60000,
                    ..Default::default()
                }],
                ..Default::default()
            }
            .encode_into(&mut buf);
            urgent.write_record(&buf).await.unwrap();
            let _ = urgent.read_record(&mut buf).await.unwrap();
            let link = host
                .service
                .hub
                .as_ref()
                .unwrap()
                .routes
                .read()
                .unwrap()
                .peers
                .values()
                .find_map(Weak::upgrade)
                .unwrap();
            let answer = Answer {
                plan: Plan {
                    revision: 1,
                    pictures: vec![Picture {
                        id: 1,
                        width: 1280,
                        height: 720,
                        rate_millihz: 60_000,
                        bitrate_kbps: 8000,
                        codec: codec::H264,
                        bits: 8,
                        chroma: chroma::YUV420,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            };
            let options = Options {
                running_game: negotiated,
                guests_changed: negotiated,
                session_switch: negotiated,
                ..Default::default()
            };
            let (active, _) = host
                .service
                .sessions
                .begin(&host.service, [1; 32], &link, answer, &options, None)
                .unwrap();
            let mut launch = f.launch(client.clone(), Role::Stream);
            launch.app_id = app_id;
            launch.transport = Transport::Native;
            launch.options.extensions.running_game = negotiated;
            launch.options.extensions.guests_changed = negotiated;
            launch.options.extensions.session_switch = negotiated;
            let session = Session::new(launch, Default::default());
            session.note_input(
                &rubylight_wire::input::Input::Relative { x: 1, y: 0 },
                Instant::now(),
            );
            let id = session.launch.id.clone();
            f.host
                .sessions
                .lock()
                .unwrap()
                .active
                .insert(id.clone(), session.clone());
            active.clone().attached(&session);
            media.register_native(&id, active.clone());
            let mut poll = media.recorded_input(&f.host);

            // First poll starts running_game's Watch thread and initializes guest_revision.
            poll();
            f.host.config_version.fetch_add(1, Ordering::AcqRel);
            if negotiated {
                let mut state_stream = tokio::time::timeout(Duration::from_secs(2), async {
                    // Wait for Watch thread to complete its first read and guests_changed to fire.
                    loop {
                        poll();
                        if let Ok(incoming) =
                            tokio::time::timeout(Duration::from_millis(50), conn.incoming()).await
                        {
                            break incoming.unwrap().await.unwrap();
                        }
                    }
                })
                .await
                .unwrap();
                assert_eq!(state_stream.kind(), rubylight_native::wire::stream::STATE);
                let mut saw_game = false;
                let mut saw_guests = false;
                let deadline = Instant::now() + Duration::from_secs(3);
                while !(saw_game && saw_guests) && Instant::now() < deadline {
                    poll();
                    if let Ok(Ok(rec)) = tokio::time::timeout(
                        Duration::from_millis(100),
                        state_stream.read_record(&mut buf),
                    )
                    .await
                        && let Some(State::Message(Message {
                            action: false,
                            scope: 0,
                            epoch: 0,
                            id,
                            payload,
                        })) = State::decode(rec)
                    {
                        if id == RUNNING_GAME_MESSAGE_TYPE {
                            assert_eq!(running_game::decode(payload), Some(Some(620)));
                            saw_game = true;
                        } else if id == GUESTS_CHANGED_MESSAGE_TYPE {
                            assert!(guests_changed::decode(payload));
                            saw_guests = true;
                        }
                    }
                }
                assert!(saw_game, "expected 0x555D running game");
                assert!(saw_guests, "expected 0x555F guests changed");
            } else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                poll();
                assert!(
                    tokio::time::timeout(Duration::from_millis(150), conn.incoming())
                        .await
                        .is_err()
                );
            }

            // Session switch on Listener::shutdown sends TrackEnded { reason: SESSION_SWITCH }.
            let _guard = SwitchGuard;
            butterpollo_session::session::set_session_switching_for_test(true);
            let shutdown = tokio::spawn(host.shutdown());
            if negotiated {
                let rec =
                    tokio::time::timeout(Duration::from_secs(2), urgent.read_record(&mut buf))
                        .await
                        .unwrap()
                        .unwrap();
                assert_eq!(
                    Urgent::decode(rec),
                    Some(Urgent::TrackEnded {
                        track: 1,
                        reason: reason::SESSION_SWITCH,
                    })
                );
                conn.close(close::DONE);
            } else {
                assert!(
                    tokio::time::timeout(Duration::from_secs(2), urgent.read_record(&mut buf))
                        .await
                        .unwrap()
                        .is_err()
                );
            }
            shutdown.await.unwrap();
            media.remove_native(&id, false);
        }
    }

    #[test]
    fn invalidation_ref_map_tracks_ltr_acks_ranges_and_recovery_reference() {
        let mut map = RefMap::default();
        // Encoder frames 1..=2 were dropped before the first IDR; IDR is encoder frame 3, wire 1.
        assert_eq!(map.record(1, 1, 3, true, true, false), 0);
        assert_eq!(map.record(1, 2, 4, false, false, false), 1);
        assert_eq!(map.record(1, 3, 5, false, true, false), 2);
        assert_eq!(map.record(1, 4, 6, false, false, false), 3);
        assert_eq!(map.record(1, 5, 7, false, false, false), 4);

        let mut acked = Vec::new();
        map.confirm(1, 3, |enc| acked.push(enc));
        assert_eq!(acked, vec![3, 5]);
        // Duplicate or out-of-range have does not re-acknowledge.
        map.confirm(1, 3, |enc| acked.push(enc));
        assert_eq!(acked, vec![3, 5]);

        // Loss after wire 3 (wire 4..=5 lost) maps to encoder frames 6..=7.
        assert_eq!(map.invalidation_range(1, 3), Some((6, 7)));
        // Next recovery frame references the confirmed anchor (<= 3), never lost wire 5.
        assert_eq!(map.record(1, 6, 8, false, false, true), 3);
    }

    #[tokio::test]
    async fn invalidation_feedback_routes_need_after_and_ltr_ack_when_negotiated() {
        use butterpollo_stream::stream::native::Sink;
        use rubylight_native::wire::feedback::TrackState;

        for negotiated in [true, false] {
            let f = Fixture::new();
            let client = f.client(u32::MAX);
            let media = Media::loopback().unwrap();
            let host = crate::listen_on(
                f.host.clone(),
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                Arc::new(()),
                axum::Router::new(),
                false,
                Some(media.clone()),
            )
            .unwrap();
            let mut ep = rubylight_native::endpoint(
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                None,
                Arc::new(()),
            )
            .unwrap();
            ep.set_default_client_config(
                rubylight_native::client_config(
                    crate::identity(&f.host).unwrap(),
                    Some(&f.host.identity.der),
                    false,
                )
                .unwrap(),
            );
            let conn = rubylight_native::Connection::new(
                ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                    .unwrap()
                    .await
                    .unwrap(),
            )
            .unwrap();
            let mut urgent = conn
                .open(rubylight_native::wire::stream::URGENT)
                .await
                .unwrap();
            let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
            let mut buf = Vec::new();
            ClientHello {
                version: VERSION,
                role: role::PLAY,
                ciphers,
                fastest,
                picture_tracks: 1,
                sound_tracks: 1,
                kinds: vec![
                    kind::PICTURE,
                    kind::PARITY,
                    kind::SOUND,
                    kind::FEEDBACK,
                    kind::CLOCK,
                ],
                codecs: vec![rubylight_native::wire::hello::CodecOffer {
                    codec: codec::HEVC,
                    width: 1280,
                    height: 720,
                    rate: 60000,
                    ..Default::default()
                }],
                ..Default::default()
            }
            .encode_into(&mut buf);
            urgent.write_record(&buf).await.unwrap();
            let _ = urgent.read_record(&mut buf).await.unwrap();
            let link = host
                .service
                .hub
                .as_ref()
                .unwrap()
                .routes
                .read()
                .unwrap()
                .peers
                .values()
                .find_map(Weak::upgrade)
                .unwrap();
            let answer = Answer {
                plan: Plan {
                    revision: 1,
                    pictures: vec![Picture {
                        id: 1,
                        width: 1280,
                        height: 720,
                        rate_millihz: 60_000,
                        bitrate_kbps: 8000,
                        codec: codec::HEVC,
                        bits: 8,
                        chroma: chroma::YUV420,
                        invalidation: negotiated,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            };
            let (active, answer) = host
                .service
                .sessions
                .begin(
                    &host.service,
                    [1; 32],
                    &link,
                    answer,
                    &Options::default(),
                    None,
                )
                .unwrap();
            let mut launch = f.launch(client, Role::Stream);
            launch.transport = Transport::Native;
            let config = butterpollo_media_policy::stream_settings::Negotiated {
                codec: 1,
                references: if negotiated { 0 } else { 1 },
                ..Default::default()
            };
            let session = Session::new(launch, config);
            session.idr.store(false, Ordering::Release);
            active.clone().attached(&session);
            let track = answer.tracks.pictures[0].track;
            active.state.lock().unwrap().ready = true;
            {
                let mut map = active.refs.lock().unwrap();
                map.record(track.epoch, 1, 1, true, true, false);
                map.record(track.epoch, 2, 2, false, true, false);
                map.record(track.epoch, 3, 3, false, false, false);
                map.record(track.epoch, 4, 4, false, false, false);
            }
            active.feedback(
                &link,
                &Feedback {
                    report: 1,
                    tracks: vec![TrackState {
                        track: track.id,
                        epoch: track.epoch,
                        have: 2,
                        need: Need::After,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            );
            assert_eq!(session.ltr_acks.lock().unwrap().newest(), 2);
            if negotiated {
                assert_eq!(
                    session
                        .stats
                        .reference_invalidations
                        .load(Ordering::Acquire),
                    1
                );
                assert_eq!(*session.invalidation.lock().unwrap(), Some((3, 4)));
                assert!(!session.idr.load(Ordering::Acquire));
            } else {
                assert_eq!(
                    session
                        .stats
                        .reference_invalidations
                        .load(Ordering::Acquire),
                    0
                );
                assert!(session.idr.load(Ordering::Acquire));
            }
            host.shutdown().await;
        }
    }

    #[tokio::test]
    async fn poll_input_and_expire_never_deadlock() {
        use butterpollo_stream::stream::native::Sink;

        let f = Fixture::new();
        let client = f.client(u32::MAX);
        let recorder = Arc::new(reconnect_harness::Fixture {
            record_inputs: AtomicBool::new(true),
            ..Default::default()
        });
        f.host.set_reconnect_fixture(recorder);
        let media = Media::loopback().unwrap();
        let host = crate::listen_on(
            f.host.clone(),
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            Arc::new(()),
            axum::Router::new(),
            false,
            Some(media.clone()),
        )
        .unwrap();
        let mut ep = rubylight_native::endpoint(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            None,
            Arc::new(()),
        )
        .unwrap();
        ep.set_default_client_config(
            rubylight_native::client_config(
                crate::identity(&f.host).unwrap(),
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        let conn = rubylight_native::Connection::new(
            ep.connect(host.endpoint.local_addr().unwrap(), "localhost")
                .unwrap()
                .await
                .unwrap(),
        )
        .unwrap();
        let mut urgent = conn
            .open(rubylight_native::wire::stream::URGENT)
            .await
            .unwrap();
        let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
        let mut buf = Vec::new();
        ClientHello {
            version: VERSION,
            role: role::PLAY,
            ciphers,
            fastest,
            picture_tracks: 1,
            sound_tracks: 1,
            kinds: vec![
                kind::PICTURE,
                kind::SOUND,
                kind::FEEDBACK,
                kind::CLOCK,
                kind::INPUT,
            ],
            codecs: vec![rubylight_native::wire::hello::CodecOffer {
                codec: codec::H264,
                width: 1280,
                height: 720,
                rate: 60000,
                ..Default::default()
            }],
            ..Default::default()
        }
        .encode_into(&mut buf);
        urgent.write_record(&buf).await.unwrap();
        let _ = urgent.read_record(&mut buf).await.unwrap();
        let link = host
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(Weak::upgrade)
            .unwrap();
        let answer = Answer {
            plan: Plan {
                revision: 1,
                pictures: vec![Picture {
                    id: 1,
                    width: 1280,
                    height: 720,
                    rate_millihz: 60_000,
                    bitrate_kbps: 8000,
                    codec: codec::H264,
                    bits: 8,
                    chroma: chroma::YUV420,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (active, _) = host
            .service
            .sessions
            .begin(
                &host.service,
                [1; 32],
                &link,
                answer,
                &Options::default(),
                None,
            )
            .unwrap();
        let mut launch = f.launch(client, Role::Stream);
        launch.transport = Transport::Native;
        let session = Session::new(launch, Default::default());
        let id = session.launch.id.clone();
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(id.clone(), session.clone());
        active.clone().attached(&session);
        media.register_native(&id, active.clone());

        // Hammer the exact Book::expire lock order (state -> devices) against
        // Active::poll_input (which refreshes desktop/access notices).
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let expire_barrier = barrier.clone();
        let expire_active = active.clone();
        let t_expire = std::thread::spawn(move || {
            expire_barrier.wait();
            for _ in 0..500 {
                let _state = expire_active.state.lock().unwrap();
                std::thread::yield_now();
                let _focus = expire_active.devices.lock().unwrap().focus();
            }
        });
        let poll_media = media.clone();
        let poll_host = f.host.clone();
        let t_poll = std::thread::spawn(move || {
            let mut poll = poll_media.recorded_input(&poll_host);
            barrier.wait();
            for _ in 0..500 {
                poll();
            }
        });
        std::thread::spawn(move || {
            let _ = t_expire.join();
            let _ = t_poll.join();
            let _ = done_tx.send(());
        });
        assert!(
            done_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "AB-BA deadlock between Book::expire (state -> devices) and Active::poll_input"
        );

        media.remove_native(&id, false);
        host.shutdown().await;
    }
}
