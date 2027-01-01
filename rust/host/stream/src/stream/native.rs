//! Native Play supplies the delivery ends to the same session workers as
//! other transports. The session table remains the only owner of admission.
use super::{
    Media,
    audio_sink::{AudioSendLoss, AudioSink},
};
use crate::{state::Session, webrtc_bridge::WebRtcVideoSink};
use anyhow::{Context, Result};
use butterpollo_media_policy::{encoded::Encoded, performance::Claims};
use butterpollo_session::session::Transport;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

pub use super::control::InputDesk;
pub use crate::mic::native::Microphone;
pub use butterpollo_win_graphics::timing::wait;

pub trait Sink: Send + Sync {
    fn input_session(&self) -> Option<Arc<Session>> {
        None
    }
    fn input(&self, _desk: &mut InputDesk<'_>) {}
    fn stop_input(&self) {}

    fn attached(self: Arc<Self>, session: &Arc<Session>);
    fn ended(&self, failed: bool);
    fn peer(&self) -> SocketAddr;
    fn paused(&self) -> bool;
    fn wait(&self, timeout: Duration);
    fn has_sound(&self) -> bool;
    fn audio(&self, data: &[u8], captured: Instant, position: u64) -> Result<()>;
    fn video(
        &self,
        session: &Session,
        frame: Encoded,
        latency: Duration,
        claims: &mut Claims,
    ) -> Result<()>;
}

impl Media {
    pub fn voice(
        &self,
        source: std::sync::Weak<dyn Microphone>,
        track: u16,
        epoch: u16,
        position: u32,
        samples: u32,
        opus: &[u8],
    ) {
        if self
            .mic
            .as_ref()
            .is_some_and(|m| m.enqueue(source, track, epoch, position, samples, opus))
            && let Some(wake) = &self.mic_wake
        {
            let _ = wake.send(&[1]);
        }
    }
    /// Wake the existing input thread, including from an idle socket wait.
    pub fn input_ready(&self) {
        let _ = self.control_wake.send(&[1]);
    }

    /// Installed before consuming the pending launch. No media can be looked
    /// up by address and an old teardown cannot remove a new launch.
    pub fn register_native(&self, id: &str, sink: Arc<dyn Sink>) {
        self.native.lock().unwrap().insert(id.to_owned(), sink);
    }

    pub fn remove_native(&self, id: &str, failed: bool) {
        let sink = self.native.lock().unwrap().remove(id);
        if let Some(sink) = sink {
            sink.ended(failed);
            self.input_ready();
        }
    }

    pub(super) fn native_sink(&self, s: &Session) -> Result<Option<Arc<dyn Sink>>> {
        if s.launch.transport != Transport::Native {
            return Ok(None);
        }
        self.native
            .lock()
            .unwrap()
            .get(&s.launch.id)
            .cloned()
            .map(Some)
            .context("native connection ended before media started")
    }
}

pub(super) struct Audio(pub Arc<dyn Sink>);
impl AudioSink for Audio {
    fn ready(&mut self) -> bool {
        true
    }
    fn send(&mut self, data: &[u8], captured: Instant, position: u64) -> Result<AudioSendLoss> {
        self.0.audio(data, captured, position)?;
        Ok(AudioSendLoss::default())
    }
}

/// Both connection-oriented video transports consume encoded access units
/// directly. The shared loop parks the encoder while a receiver is paused.
pub(super) struct Video(pub Arc<dyn Sink>);
impl WebRtcVideoSink for Video {
    fn peer(&self) -> Option<SocketAddr> {
        Some(self.0.peer())
    }
    fn simulated_losses(&self) -> Option<u64> {
        None
    }
    fn has_receivers(&self) -> bool {
        !self.0.paused()
    }
    fn wait_for_receivers(&self, timeout: Duration) {
        self.0.wait(timeout)
    }
    fn submit(
        &self,
        session: &Session,
        frames: std::vec::Drain<'_, Encoded>,
        latency: Duration,
        _started: Instant,
        claims: &mut Claims,
    ) -> Result<()> {
        for frame in frames {
            self.0.video(session, frame, latency, claims)?;
        }
        Ok(())
    }
}

/// Subscribe outside the input pass. OS queries and login manager calls
/// must never be made from an input packet.
pub struct Screen {
    watch: std::sync::OnceLock<butterpollo_win_io::session_lock::SessionLockWatch>,
    starting: Arc<std::sync::atomic::AtomicBool>,
    locked: Arc<std::sync::atomic::AtomicBool>,
    away: Arc<std::sync::atomic::AtomicBool>,
    epoch: Arc<std::sync::atomic::AtomicU64>,
    session_switches: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(windows)]
    private: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(any(test, feature = "test-support"))]
    fixture: Option<Arc<crate::stream::reconnect_harness::Fixture>>,
    #[cfg(any(test, feature = "test-support"))]
    seen_locked: std::sync::atomic::AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    seen_away: std::sync::atomic::AtomicBool,
}

impl Screen {
    pub fn watch(media: &Arc<Media>, h: &crate::state::Shared) -> Arc<Self> {
        media.screen.get_or_init(|| Self::start(media, h)).clone()
    }
    fn start(media: &Arc<Media>, h: &crate::state::Shared) -> Arc<Self> {
        use butterpollo_win_io::session_lock::{Lock, SessionLockWatch};
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let session_switches = h.session_switches.clone();
        #[cfg(any(test, feature = "test-support"))]
        if let Some(fixture) = h.reconnect_fixture() {
            let init_locked = fixture.screen_locked.load(Ordering::Acquire);
            let init_away = fixture.session_disconnected.load(Ordering::Acquire);
            let init_epoch = u64::from(init_locked) + u64::from(init_away);
            return Arc::new(Self {
                watch: Default::default(),
                starting: fixture.screen_starting.clone(),
                locked: fixture.screen_locked.clone(),
                away: Arc::new(AtomicBool::new(init_away)),
                epoch: Arc::new(AtomicU64::new(init_epoch)),
                session_switches,
                #[cfg(windows)]
                private: Default::default(),
                fixture: Some(fixture.clone()),
                seen_locked: AtomicBool::new(init_locked),
                seen_away: AtomicBool::new(init_away),
            });
        }
        let screen = Arc::new(Self {
            watch: Default::default(),
            starting: Arc::new(AtomicBool::new(true)),
            locked: Arc::new(AtomicBool::new(false)),
            away: Arc::new(AtomicBool::new(false)),
            epoch: Arc::new(AtomicU64::new(0)),
            session_switches,
            #[cfg(windows)]
            private: Arc::new(AtomicBool::new(true)),
            #[cfg(any(test, feature = "test-support"))]
            fixture: None,
            #[cfg(any(test, feature = "test-support"))]
            seen_locked: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            seen_away: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&screen);
        let wake = Arc::downgrade(media);
        // Linux's login manager client drives its own runtime. Never start it
        // inside the QUIC task, or stall the input worker on an OS lookup.
        let _ = std::thread::Builder::new()
            .name("input-lock".into())
            .spawn(move || {
                let install = |owner: &Self| {
                    let starting = owner.starting.clone();
                    let locked = owner.locked.clone();
                    let epoch = owner.epoch.clone();
                    let changed = wake.clone();
                    let report = move |lock| {
                        let is_locked = !matches!(lock, Lock::Unlocked);
                        let prev = locked.swap(is_locked, Ordering::AcqRel);
                        let was_starting = starting.swap(false, Ordering::AcqRel);
                        if is_locked && (was_starting || !prev) {
                            epoch.fetch_add(1, Ordering::AcqRel);
                        }
                        if let Some(media) = changed.upgrade() {
                            media.input_ready();
                        }
                    };
                    #[cfg(windows)]
                    let watch = {
                        let away = owner.away.clone();
                        let epoch = owner.epoch.clone();
                        let changed = wake.clone();
                        SessionLockWatch::start_known(report, owner.private.clone(), move |left| {
                            let prev = away.swap(left, Ordering::AcqRel);
                            if left && !prev {
                                epoch.fetch_add(1, Ordering::AcqRel);
                            }
                            if let Some(media) = changed.upgrade() {
                                media.input_ready();
                            }
                        })
                    };
                    #[cfg(not(windows))]
                    let watch = SessionLockWatch::start(report);
                    let Ok(watch) = watch else {
                        return false;
                    };
                    let _ = owner.watch.set(watch);
                    true
                };
                #[cfg(windows)]
                while let Some(owner) = weak.upgrade() {
                    if install(&owner) {
                        return;
                    }
                    // WTS can be unavailable early at boot. Stay private
                    // and retry registration instead of polling forever.
                    drop(owner);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                #[cfg(not(windows))]
                if weak.upgrade().is_some_and(|owner| install(&owner)) {
                    return;
                }
                // macOS has a login query but no event subscription. Keep
                // the check off the injector and fail closed on query errors.
                #[cfg(not(windows))]
                while let Some(owner) = weak.upgrade() {
                    let is_locked = butterpollo_win_io::process::session_locked().unwrap_or(true);
                    let is_away = butterpollo_win_io::process::console_moved_on();
                    let was_starting = owner.starting.swap(false, Ordering::AcqRel);
                    let prev_locked = owner.locked.swap(is_locked, Ordering::AcqRel);
                    let prev_away = owner.away.swap(is_away, Ordering::AcqRel);
                    if is_locked && (was_starting || !prev_locked) {
                        owner.epoch.fetch_add(1, Ordering::AcqRel);
                    }
                    if is_away && !prev_away {
                        owner.epoch.fetch_add(1, Ordering::AcqRel);
                    }
                    if (was_starting || prev_locked != is_locked || prev_away != is_away)
                        && let Some(media) = wake.upgrade()
                    {
                        media.input_ready();
                    }
                    drop(owner);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            });
        screen
    }

    /// True until the watch has reported the initial lock state. Blocks
    /// injection and private data without revoking a valid saved focus lease.
    pub fn starting(&self) -> bool {
        self.starting.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn locked(&self) -> bool {
        self.locked.load(std::sync::atomic::Ordering::Acquire)
    }

    /// True when another user has the active graphical console/seat.
    pub fn away(&self) -> bool {
        use std::sync::atomic::Ordering;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(fixture) = &self.fixture {
            return fixture.session_disconnected.load(Ordering::Acquire);
        }
        #[cfg(target_os = "linux")]
        {
            butterpollo_win_io::process::console_moved_on()
        }
        #[cfg(windows)]
        {
            self.away.load(Ordering::Acquire) || butterpollo_win_io::process::console_moved_on()
        }
        #[cfg(target_os = "macos")]
        {
            self.away.load(Ordering::Acquire)
        }
    }

    /// Monotonic security epoch incremented on every observed lock or user
    /// switch. Comparing before and after an outage detects lock+unlock or
    /// user-switch cycles even if the screen is unlocked again on return.
    pub fn observe(&self) -> u64 {
        use std::sync::atomic::Ordering;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(fixture) = &self.fixture {
            let locked = fixture.screen_locked.load(Ordering::Acquire);
            if !self.seen_locked.swap(locked, Ordering::AcqRel) && locked {
                self.epoch.fetch_add(1, Ordering::AcqRel);
            }
            let away = fixture.session_disconnected.load(Ordering::Acquire);
            if !self.seen_away.swap(away, Ordering::AcqRel) && away {
                self.epoch.fetch_add(1, Ordering::AcqRel);
            }
            return self
                .epoch
                .load(Ordering::Acquire)
                .wrapping_add(self.session_switches.load(Ordering::Acquire));
        }
        #[cfg(target_os = "linux")]
        {
            let away = butterpollo_win_io::process::console_moved_on();
            if !self.away.swap(away, Ordering::AcqRel) && away {
                self.epoch.fetch_add(1, Ordering::AcqRel);
            }
        }
        #[cfg(windows)]
        if butterpollo_win_io::process::console_moved_on()
            && !self.away.swap(true, Ordering::AcqRel)
        {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        self.epoch
            .load(Ordering::Acquire)
            .wrapping_add(self.session_switches.load(Ordering::Acquire))
    }

    /// Windows also switches to Winlogon for UAC without a WTS lock.
    /// Only a positively identified player desktop can share private data.
    pub fn private(&self) -> bool {
        if self.starting() || self.locked() || self.away() {
            return true;
        }
        #[cfg(windows)]
        {
            self.private.load(std::sync::atomic::Ordering::Acquire)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}
