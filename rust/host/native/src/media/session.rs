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
use butterpollo_stream::{network, state::Session};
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
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Book {
    next: AtomicU32,
    sessions: Mutex<HashMap<u64, Weak<Active>>>,
}

fn stale() -> Failure {
    fail(Reason::Stale, "This stream is no longer attached.")
}
fn moved() -> Failure {
    fail(Reason::Moved, "The stream moved to another device.")
}

impl Book {
    /// Use the service's existing maintenance tick, including for a parked
    /// session. A disconnect never starts a second timeout.
    pub(crate) fn expire(&self, shutdown: bool) {
        self.sessions.lock().unwrap().retain(|_, entry| {
            let Some(active) = entry.upgrade() else {
                return false;
            };
            let mut state = active.state.lock().unwrap();
            if !state.ending && (shutdown || state.expired(active.hold)) {
                if !shutdown {
                    // QUIC may still carry TrackEnded after a silent line.
                    state.lost = state.last_received();
                }
                active.stop(&mut state);
            }
            !state.ending
        });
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
        buffer: u32,
    ) -> Result<(Arc<Active>, Answer)> {
        let id = self
            .next_id()
            .ok_or_else(|| anyhow::anyhow!("attachment limit"))?;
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
        let hold = network::ping_timeout(&service.h.config.read().unwrap());
        let state = State {
            answer: answer.clone(),
            link: Arc::downgrade(link),
            lost: None,
            paused: false,
            ending: false,
            ready: false,
            sounding: false,
        };
        let active = Arc::new(Active {
            owner,
            host: Arc::downgrade(service),
            hold,
            buffer,
            session: OnceLock::new(),
            state: Mutex::new(state),
            wake: Condvar::new(),
            input_route: Mutex::new(input::Route::new(link, &answer)),
            devices: Default::default(),
            screen: Default::default(),
            video: Mutex::default(),
            audio: Mutex::default(),
        });
        link.attach(&active, &answer, buffer)?;
        let mut table = self.sessions.lock().unwrap();
        ensure!(!*service.stopping.borrow());
        table.insert(answer.attachment.session, Arc::downgrade(&active));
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
        let active = self
            .sessions
            .lock()
            .unwrap()
            .get(&old.session)
            .and_then(Weak::upgrade)
            .ok_or_else(stale)?;
        if active.owner != device_key(device).map_err(|_| stale())? || !device.viewer() {
            return Err(stale());
        }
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
            || state.expired(active.hold)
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
        for p in &mut answer.tracks.pictures {
            p.track.epoch = p.track.epoch.checked_add(1).ok_or_else(stale)?;
        }
        for a in &mut answer.tracks.sounds {
            a.track.epoch = a.track.epoch.checked_add(1).ok_or_else(stale)?;
        }
        if let Some(mic) = &mut answer.tracks.microphone {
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
            mic.epoch = mic.epoch.checked_add(1).ok_or_else(stale)?;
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
        state.lost = None;
        state.paused = false;
        state.ready = false;
        state.sounding = false;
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
        self.window.read().unwrap().received(Instant::now());
        *self.active.lock().unwrap() = Some(Arc::downgrade(active));
        Ok(())
    }
    pub(crate) fn current(&self) -> Option<Arc<Active>> {
        self.active.lock().unwrap().as_ref()?.upgrade()
    }
    pub(super) fn roamed(&self) {
        use butterpollo_stream::network;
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
        state.lost = Some(self.window.read().unwrap().last_received());
        state.link = Weak::new();
        if state.expired(active.hold) {
            active.stop(&mut state);
        }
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
                        self.notify(Urgent::TrackChanged {
                            track,
                            epoch: current.epoch,
                            format: 0,
                            reason: reason::RESUMED,
                        });
                        state.ready = false;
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

struct State {
    answer: Answer,
    link: Weak<Link>,
    lost: Option<Instant>,
    paused: bool,
    ending: bool,
    ready: bool,
    sounding: bool,
}
impl State {
    fn last_received(&self) -> Option<Instant> {
        self.lost.or_else(|| {
            self.link
                .upgrade()
                .map(|l| l.window.read().unwrap().last_received())
        })
    }
    fn expired(&self, hold: Duration) -> bool {
        self.last_received()
            .is_none_or(|last| last.elapsed() >= hold)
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
    buffer: u32,
    session: OnceLock<Weak<Session>>,
    state: Mutex<State>,
    wake: Condvar,
    input_route: Mutex<input::Route>,
    // These are scratch buffers, each used by exactly one producer.
    devices: Mutex<input::Receiver>,
    screen: OnceLock<Arc<butterpollo_stream::stream::native::Screen>>,
    video: Mutex<sink::Video>,
    audio: Mutex<packet::Sounds>,
}
impl Active {
    fn session(&self) -> Option<Arc<Session>> {
        self.session.get()?.upgrade()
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
            p.bitrate_kbps = applied;
        }
        answer.plan = wanted;
        Ok(answer.clone())
    }
    pub(super) fn feedback(&self, link: &Link, report: &Feedback) {
        let Some(session) = self.session().filter(|s| !s.stopping()) else {
            return;
        };
        let state = self.state.lock().unwrap();
        if !state.on(link) || state.parked() {
            return;
        }
        let Some(p) = state.answer.tracks.pictures.first() else {
            return;
        };
        let track = p.track;
        let Some(status) = report
            .tracks
            .iter()
            .find(|t| t.track == track.id && t.epoch == track.epoch)
        else {
            return;
        };
        if status.need != Need::Nothing {
            session.request_client_keyframe();
        } else if !report.missing.is_empty()
            && let Ok(mut video) = self.video.try_lock()
        {
            // Never delay an in-progress picture to retry one it supersedes.
            drop(state);
            video
                .packets
                .resend(&link.output, track, &report.missing, || {
                    !session.stopping()
                        && link.live()
                        && self.state.lock().unwrap().sending(link, track)
                });
        }
    }
}

#[cfg(test)]
pub(super) mod input_tests;
