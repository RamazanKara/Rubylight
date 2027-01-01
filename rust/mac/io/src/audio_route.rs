//! Where programs play while a client listens: macOS captures them on any device, so the host
//! only has to keep that device quiet, unless the player wants it heard too.
use crate::core_audio::{CoreAudio, Outputs, Watch};
use anyhow::{Result, bail};
use butterpollo_config::config::Config;
use butterpollo_session::session::AudioPreparation;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
mod guard;
pub use guard::watch_mac_audio;
mod mute;
use mute::{Heard, JOURNAL, Mute};
pub mod workstation {
    //! Work cannot acquire a private playback device on macOS.
    #[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
    pub enum PinRefusal {
        Com,
        Watch,
        Inventory,
        Notification,
        UnstableInventory,
        RenderCandidate,
        CaptureCandidate,
        DefaultOutput,
        DefaultMicrophone,
        SharedContainer,
        SharedEndpoint,
        DefaultContainer,
        Unknown,
    }
    pub struct RouteChecks {
        pub playback: Result<(), PinRefusal>,
    }
    impl RouteChecks {
        pub fn observe() -> Self {
            Self {
                playback: Err(PinRefusal::Unknown),
            }
        }
    }
}
pub mod work {
    //! Work has no sound on macOS.
    /// Whether the speakers Work plays into on Windows are there.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum VirtualSpeakers {
        Ready,
        Off,
        Installable,
        NoSteam,
    }

    /// The PC's sound as Setup shows it on Windows.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct PcSound {
        pub streaming: bool,
        pub speakers: Option<String>,
        pub virtual_speakers: VirtualSpeakers,
    }
}
pub mod notify {
    //! Wakes the route's upkeep when Core Audio reports another device.
    use anyhow::Result;
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    pub const POLL: Duration = Duration::from_secs(1);
    pub const MIN_GAP: Duration = Duration::from_millis(100);
    pub type Wake = Arc<dyn Fn() + Send + Sync>;
    pub struct EndpointWatch {
        _watch: crate::core_audio::Watch,
    }
    impl EndpointWatch {
        pub fn new(wake: Wake) -> Result<Self> {
            Ok(Self {
                _watch: crate::core_audio::Watch::new(wake)?,
            })
        }
    }
    pub fn park_until_round(last_round: Instant) {
        std::thread::park_timeout(POLL.saturating_sub(last_round.elapsed()));
        std::thread::sleep(MIN_GAP.saturating_sub(last_round.elapsed()));
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub description: String,
    pub adapter: String,
    pub default: bool,
    pub virtual_sink: bool,
}
pub fn endpoints() -> Result<Vec<Endpoint>> {
    Ok(CoreAudio
        .outputs()?
        .into_iter()
        .map(|output| Endpoint {
            id: output.uid,
            description: output.name.clone(),
            name: output.name,
            adapter: output.maker,
            default: output.default,
            virtual_sink: output.is_virtual,
        })
        .collect())
}
pub fn steam_microphone(_endpoints: &[Endpoint]) -> Option<&'static Endpoint> {
    None
}
pub fn pre_stream_physical_endpoint(_directory: &Path) -> Option<Endpoint> {
    None
}
pub fn redirects_to_virtual_sink(_directory: &Path, _physical_endpoint_id: &str) -> bool {
    false
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreDisplayDefaults {
    pub playback: [Option<String>; 3],
    pub capture: [Option<String>; 3],
}
pub fn snapshot_before_display(_directory: &Path) -> Option<PreDisplayDefaults> {
    None
}

/// Puts back what an interrupted stream left changed, unless a stream is using it.
pub fn recover(directory: &Path) -> Result<()> {
    // Held to the end, so that no stream starts meanwhile.
    let active = active();
    if active.is_some() || !directory.join(JOURNAL).try_exists()? {
        return Ok(());
    }
    let _lease = guard::lock()?;
    Mute::release(directory, &CoreAudio)
}
pub fn recover_microphone(_directory: &Path) -> Result<()> {
    Ok(())
}
pub fn warm_steam_speakers(_config: &Config, _directory: &Path) {}

/// Puts back a device that was away as its stream ended, once it returns.
pub struct PendingRestoreWatch {
    stop: mpsc::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl PendingRestoreWatch {
    pub fn start(directory: PathBuf) -> Self {
        let (stop, wake) = mpsc::channel();
        let changed = stop.clone();
        let thread = std::thread::Builder::new()
            .name("audio-restore".into())
            .spawn(move || {
                let _watch = Watch::new(Arc::new(move || {
                    let _ = changed.send(false);
                }))
                .inspect_err(|error| tracing::warn!("sound devices are not watched: {error:#}"));
                while let Ok(false) = wake.recv() {
                    // A burst of changes is one look.
                    while let Ok(stopping) = wake.recv_timeout(Duration::from_millis(200)) {
                        if stopping {
                            return;
                        }
                    }
                    if directory.join(JOURNAL).exists()
                        && let Err(error) = recover(&directory)
                    {
                        tracing::warn!("a sound device was not put back: {error:#}");
                    }
                }
            })
            .ok();
        Self { stop, thread }
    }
}
impl Drop for PendingRestoreWatch {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the live streams want of the Mac's own output. It is quiet only while all of them want
/// that: sound somebody asked for is heard.
struct Active {
    mute: Mute,
    guard: Option<guard::Guard>,
    /// The recovery helper ended by itself, and what this host muted may still be.
    unguarded: bool,
    /// When a helper that did not start gets another try.
    retry: Option<Instant>,
    /// Whether each route wants the sound heard on the Mac as well.
    routes: BTreeMap<u64, bool>,
    heard: Heard,
}
impl Active {
    fn new(directory: &Path) -> Self {
        Self {
            mute: Mute::new(directory),
            guard: None,
            unguarded: false,
            retry: None,
            routes: BTreeMap::new(),
            heard: Heard::No,
        }
    }
    fn release(&self, devices: &dyn Outputs) -> Result<()> {
        let _lease = match (&self.guard, self.unguarded) {
            (Some(_), _) => None,
            (None, true) => Some(guard::lock()?),
            (None, false) => return Ok(()),
        };
        Mute::release(self.mute.directory(), devices)
    }
    fn settle(&mut self, devices: &dyn Outputs) -> Result<()> {
        self.settle_with(devices, Instant::now(), guard::Guard::start)
    }
    fn settle_with(
        &mut self,
        devices: &dyn Outputs,
        now: Instant,
        start: impl FnOnce(&Path) -> Result<guard::Guard>,
    ) -> Result<()> {
        if self.routes.values().any(|&aloud| aloud) {
            self.heard = Heard::OnRequest;
            return self.release(devices);
        }
        if let Some(guard) = self.guard.as_mut()
            && let Err(error) = guard.check()
        {
            tracing::warn!("starting the sound recovery helper again: {error:#}");
            self.guard = None;
            self.unguarded = true;
        }
        if self.guard.is_none() {
            // The volume keys may unmute the Mac meanwhile, so the player is told.
            self.heard = Heard::Yes;
            if self.retry.is_some_and(|at| now < at) {
                bail!("the sound recovery helper did not start");
            }
            self.retry = Some(now + RETRY);
            self.guard = Some(start(self.mute.directory())?);
            self.unguarded = false;
            self.retry = None;
        }
        self.heard = self.mute.hold(devices)?;
        Ok(())
    }
}
/// A helper that does not answer takes three seconds to say so.
const RETRY: Duration = Duration::from_secs(10);
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
/// What [`ACTIVE`] says, for the threads that send sound: starting the helper and putting a
/// device back can hold the lock for a second and more.
static HEARD: AtomicBool = AtomicBool::new(false);
static QUIET: AtomicBool = AtomicBool::new(false);
static ROUTES: AtomicUsize = AtomicUsize::new(0);
static NEXT_ROUTE: AtomicU64 = AtomicU64::new(1);
fn active() -> std::sync::MutexGuard<'static, Option<Active>> {
    ACTIVE.lock().unwrap_or_else(PoisonError::into_inner)
}
fn publish(active: Option<&Active>) {
    let heard = active.is_some_and(|active| active.heard == Heard::Yes);
    HEARD.store(heard, Ordering::Release);
    let quiet = active.is_some_and(|a| a.heard == Heard::No && !a.routes.is_empty());
    QUIET.store(quiet, Ordering::Release);
    let routes = active.map_or(0, |active| active.routes.len());
    ROUTES.store(routes, Ordering::Release);
}

/// Whether a stream keeps the Mac's own sound off right now.
pub fn keeps_quiet() -> bool {
    QUIET.load(Ordering::Acquire)
}

/// macOS captures all devices together: there is one source, and it never changes.
const EVERYTHING: &str = "macos";

pub struct Route {
    pub sink: String,
    aloud: bool,
    keep: bool,
    id: u64,
}
impl AudioPreparation<Route> for Arc<Route> {
    fn route(&self) -> Arc<Route> {
        self.clone()
    }
}
fn wants_aloud(config: &Config, host_audio: bool) -> bool {
    host_audio || !config.boolean("stream_audio", true)
}
impl Route {
    /// A route that owns no device and restores nothing when dropped, for tests of how long the
    /// host keeps one.
    #[cfg(feature = "test-route")]
    pub fn detached(_directory: &Path) -> Self {
        Self {
            sink: String::new(),
            aloud: true,
            keep: false,
            id: 0,
        }
    }
    pub fn matches_request(&self, config: &Config, host_audio: bool) -> bool {
        self.aloud == wants_aloud(config, host_audio)
    }
    pub fn private(&self) -> bool {
        false
    }
    /// Whether no other live stream shares the output.
    pub fn is_sole_active(&self) -> bool {
        ROUTES.load(Ordering::Acquire) == 1
    }
    pub fn warning(&self, host_audio: bool) -> Option<&'static str> {
        let heard = HEARD.load(Ordering::Acquire);
        (!host_audio && !self.aloud && heard).then_some(
            "This sound output can't be muted from here, so game audio also plays on the Mac.",
        )
    }
    pub fn acquire(
        config: &Config,
        directory: &Path,
        host_audio: bool,
        channels: usize,
    ) -> Result<Self> {
        Self::acquire_with_snapshot(config, directory, host_audio, channels, None)
    }
    pub fn acquire_with_snapshot(
        config: &Config,
        directory: &Path,
        host_audio: bool,
        _channels: usize,
        _pre_display: Option<&PreDisplayDefaults>,
    ) -> Result<Self> {
        // Dropped again when the rest fails, which puts everything back.
        let route = Self {
            sink: EVERYTHING.into(),
            aloud: wants_aloud(config, host_audio),
            keep: config.boolean("keep_sink_default", true),
            id: NEXT_ROUTE.fetch_add(1, Ordering::Relaxed),
        };
        let mut slot = active();
        let active = slot.get_or_insert_with(|| Active::new(directory));
        active.routes.insert(route.id, route.aloud);
        if let Err(error) = active.settle(&CoreAudio) {
            // The stream has its sound all the same.
            tracing::warn!("the Mac's sound output was not muted: {error:#}");
            active.heard = Heard::Yes;
        }
        publish(slot.as_ref());
        drop(slot);
        Ok(route)
    }
    /// Follows the default output as it changes, and mutes it again after the volume keys
    /// unmuted it, unless `keep_sink_default` is off.
    pub fn maintain_default(&self) -> Result<()> {
        if !self.keep {
            return Ok(());
        }
        let mut slot = active();
        let settled = slot
            .as_mut()
            .map_or(Ok(()), |active| active.settle(&CoreAudio));
        publish(slot.as_ref());
        settled
    }
    pub fn capture_sink(&self, _config: &Config) -> Result<String> {
        Ok(self.sink.clone())
    }
    /// The capture is stereo whatever the stream has.
    pub fn set_channels(&self, _channels: usize) -> Result<usize> {
        Ok(2)
    }
    pub fn open_capture(
        &self,
        channels: usize,
        rate: u32,
        name: &str,
        trace: bool,
    ) -> Result<crate::audio::Loopback> {
        crate::audio::Loopback::new_sink_rate_traced(channels, rate, name, trace)
    }
}
impl Drop for Route {
    fn drop(&mut self) {
        let mut slot = active();
        let Some(active) = slot.as_mut() else { return };
        if active.routes.remove(&self.id).is_none() {
            return;
        }
        let settled = if active.routes.is_empty() {
            let settled = active.release(&CoreAudio);
            *slot = None;
            settled
        } else {
            active.settle(&CoreAudio)
        };
        publish(slot.as_ref());
        if let Err(error) = settled {
            tracing::warn!(
                "the Mac's sound output was not put back; trying again when a device changes: {error:#}"
            );
        }
    }
}
const MICROPHONE: &str = "Microphone routing isn't available on macOS yet";
pub struct MicrophoneRoute(std::convert::Infallible);
impl MicrophoneRoute {
    pub fn acquire(_directory: &Path) -> Result<Self> {
        bail!(MICROPHONE)
    }
}
pub struct SavedDefaults(std::convert::Infallible);
impl SavedDefaults {
    pub fn restore(&self) -> Result<()> {
        match self.0 {}
    }
}
pub fn install_steam_microphone(_config: &Config) -> Result<Option<SavedDefaults>> {
    bail!(MICROPHONE)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicrophoneFormats {
    pub before: String,
    pub after: String,
    pub recording: String,
}
impl MicrophoneFormats {
    pub fn changed(&self) -> bool {
        self.before != self.after
    }
}
pub fn match_steam_microphone_format(_playback: &str) -> Result<MicrophoneFormats> {
    bail!(MICROPHONE)
}
pub struct SteamMicrophoneGain(std::convert::Infallible);
impl SteamMicrophoneGain {
    pub fn open() -> Result<Self> {
        bail!(MICROPHONE)
    }
    pub fn limit(&self) -> Result<Option<f32>> {
        match self.0 {}
    }
}
