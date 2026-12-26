//! Where programs play while a client listens: a virtual sink of the host's own (or one the
//! user names), made the default device for the stream and undone after it.
use crate::pw::{self, Connection, Node, VirtualSink};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::Config;
use butterpollo_session::session::AudioPreparation;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

mod gamescope;
pub(crate) use butterpollo_session::state::recovery as hooks;
pub(crate) use gamescope::game_sink;
mod microphone;
pub mod notify;
pub mod workstation;

pub use microphone::{
    MicrophoneFormats, MicrophoneRoute, SavedDefaults, SteamMicrophoneGain,
    install_steam_microphone, match_steam_microphone_format, recover_microphone, steam_microphone,
};

/// The host's own sink. Its node name; the description is what sound settings show.
pub(crate) const SPEAKERS: &str = "rubylight-speakers";
const JOURNAL: &str = "audio-recovery.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub description: String,
    pub adapter: String,
    pub default: bool,
    pub virtual_sink: bool,
}
pub fn endpoints() -> Result<Vec<Endpoint>> {
    let connection = pw::connect()?;
    let default = connection.default(pw::Default::Sink);
    Ok(connection
        .nodes()
        .into_iter()
        .filter(|node| node.is_sink() && !node.name.starts_with(gamescope::PREFIX))
        .map(|node| endpoint(node, default.as_deref()))
        .collect())
}
fn endpoint(node: Node, default: Option<&str>) -> Endpoint {
    let name = if node.description.is_empty() {
        node.name.clone()
    } else {
        node.description.clone()
    };
    Endpoint {
        default: default == Some(&node.name),
        virtual_sink: is_virtual(&node),
        description: name.clone(),
        adapter: node.driver,
        id: node.name,
        name,
    }
}
fn is_virtual(node: &Node) -> bool {
    node.name == SPEAKERS || node.driver == "support.null-audio-sink"
}

/// What the desktop used before the stream, kept on disk until it is put back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Journal {
    /// The device the user had chosen; none when the session manager picked.
    configured: Option<String>,
    /// The device that was playing, for the choice between it and the stream's.
    current: Option<String>,
    applied: String,
}
fn read(directory: &Path, file: &str) -> Option<Journal> {
    serde_json::from_slice(&std::fs::read(directory.join(file)).ok()?).ok()
}
fn save(directory: &Path, file: &str, journal: &Journal) -> Result<()> {
    butterpollo_session::state::atomic_write(
        &directory.join(file),
        &serde_json::to_vec_pretty(journal)?,
    )
    .context("saving the audio devices to restore")
}
fn forget(directory: &Path, file: &str) -> Result<()> {
    match std::fs::remove_file(directory.join(file)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}
/// What the user chose can only be saved while somebody keeps it.
fn session_manager(connection: &Connection) -> Result<()> {
    ensure!(
        connection.has_defaults(),
        "PipeWire's session manager is not running"
    );
    Ok(())
}
/// Puts the default device back unless the user has chosen another one since.
fn restore(directory: &Path, file: &str, source: bool) -> Result<()> {
    let Some(journal) = read(directory, file) else {
        return forget(directory, file);
    };
    let connection = pw::connect()?;
    let (current, configured) = if source {
        (pw::Default::Source, pw::Default::ConfiguredSource)
    } else {
        (pw::Default::Sink, pw::Default::ConfiguredSink)
    };
    let configured = connection.default(configured);
    // A session manager that restarts takes both along and brings them back one after the other.
    // Until then nothing says what the user chose, and the journal stays for the next look.
    ensure!(
        configured.is_some() || connection.default(current).is_some(),
        "PipeWire's session manager has not named the default device yet"
    );
    if configured.as_deref() == Some(&*journal.applied) {
        connection.set_default(source, journal.configured.as_deref())?;
    }
    forget(directory, file)
}

struct Active {
    directory: PathBuf,
    sink: String,
    virtual_sink: bool,
    capture_only: bool,
    host_audio: bool,
    requested_sink: String,
    /// The host's own sink, gone when this drops.
    own: Option<(Arc<Connection>, VirtualSink, usize)>,
    users: usize,
    /// Channels each live stream asked for; the sink has the most of them.
    channels: BTreeMap<u64, usize>,
}
impl Active {
    /// Makes the host's own sink again unless it is there with `channels`. A restarted PipeWire
    /// took it along, and refuses a new one until its session manager is back: each try starts
    /// from what is there.
    fn renew(&mut self, channels: usize) -> Result<()> {
        let own = self.own.as_ref().filter(|(_, sink, _)| sink.alive());
        if own.is_some_and(|(_, _, has)| *has == channels) {
            return Ok(());
        }
        let connection = match own {
            Some((connection, ..)) => connection.clone(),
            None => pw::connect()?,
        };
        // Two sinks of one name would leave the session manager a choice.
        self.own = None;
        let sink = own_sink(&connection, channels)?;
        connection.set_default(false, Some(&self.sink))?;
        self.own = Some((connection, sink, channels));
        Ok(())
    }
}
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static NEXT_ROUTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn active() -> std::sync::MutexGuard<'static, Option<Active>> {
    ACTIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Route {
    pub sink: String,
    private: Option<Arc<gamescope::Sink>>,
    directory: PathBuf,
    keep_default: bool,
    capture_only: bool,
    virtual_sink: bool,
    host_audio: bool,
    requested_sink: String,
    id: u64,
}
impl AudioPreparation<Route> for Arc<Route> {
    fn route(&self) -> Arc<Route> {
        self.clone()
    }
}

/// Restores what an interrupted stream left, unless a stream is using it.
pub fn recover(directory: &Path) -> Result<()> {
    let active = active();
    if active.is_some() {
        return Ok(());
    }
    restore(directory, JOURNAL, false)?;
    hooks::mark_audio(false)
}
/// Whether playback is redirected to a virtual sink other than `physical_endpoint_id`.
pub fn redirects_to_virtual_sink(directory: &Path, physical_endpoint_id: &str) -> bool {
    active().as_ref().is_some_and(|active| {
        active.directory == directory
            && !active.capture_only
            && active.virtual_sink
            && active.sink != physical_endpoint_id
    })
}

/// Whether the stream leaves the desktop's default device alone: when the PC plays along on it, or
/// when the user wants the chosen output's sound and nothing else.
fn desired_capture_only(config: &Config, host_audio: bool) -> bool {
    if !config.boolean("stream_audio", true) {
        return true;
    }
    if config.get("audio_sink", "").is_empty() {
        return host_audio;
    }
    config.boolean("audio_sink_capture_only", false)
        && (host_audio || config.get("virtual_sink", "").is_empty())
}
fn desired_sink(config: &Config, host_audio: bool) -> &str {
    config.get(
        if host_audio || desired_capture_only(config, host_audio) {
            "audio_sink"
        } else {
            "virtual_sink"
        },
        "",
    )
}
/// The sink the user named, by node name or by the name sound settings show.
fn find<'a>(available: &'a [Endpoint], wanted: &str) -> Option<&'a Endpoint> {
    available.iter().find(|e| e.id == wanted).or_else(|| {
        available
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(wanted))
    })
}
/// Makes the host's sink with `channels`, which replaces one of another layout.
fn own_sink(connection: &Arc<Connection>, channels: usize) -> Result<VirtualSink> {
    published_sink(connection, SPEAKERS, "Rubylight Speakers", channels).map(|(sink, _)| sink)
}

fn published_sink(
    connection: &Arc<Connection>,
    name: &str,
    description: &str,
    channels: usize,
) -> Result<(VirtualSink, Node)> {
    let sink = connection.create_sink(name, description, channels)?;
    // The registry names it once the session manager has it.
    let (sender, receiver) = std::sync::mpsc::channel();
    let _watch = pw::watch(Arc::new(move || {
        let _ = sender.send(());
    }));
    let until = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(node) = connection
            .nodes()
            .into_iter()
            .find(|node| node.id == sink.id && node.is_sink() && node.name == name)
        {
            return Ok((sink, node));
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || receiver.recv_timeout(left).is_err() {
            bail!("PipeWire did not publish the virtual sink");
        }
    }
}

impl Route {
    /// A route that owns no device and restores nothing when dropped. Only
    /// for tests of how long the host keeps a route (the `test-route`
    /// feature).
    #[cfg(feature = "test-route")]
    pub fn detached(directory: &Path) -> Self {
        Self {
            sink: String::new(),
            private: None,
            directory: directory.into(),
            keep_default: false,
            capture_only: true,
            virtual_sink: false,
            host_audio: false,
            requested_sink: String::new(),
            id: 0,
        }
    }
    /// Whether this route matches the routing mode and configured sink requested
    /// by `(config, host_audio)`.
    pub fn matches_request(&self, config: &Config, host_audio: bool) -> bool {
        self.private.is_none()
            && self.host_audio == host_audio
            && self.capture_only == desired_capture_only(config, host_audio)
            && self.requested_sink == desired_sink(config, host_audio)
    }
    /// Whether no other live stream shares this route.
    pub fn is_sole_active(&self) -> bool {
        self.private.is_some() || active().as_ref().is_some_and(|active| active.users == 1)
    }
    pub fn warning(&self, host_audio: bool) -> Option<&'static str> {
        if let Some(sink) = &self.private {
            return sink.warning(self.host_audio);
        }
        (!host_audio && !self.capture_only && !self.virtual_sink).then_some(
            "The selected output is not a virtual device, so game audio also plays on this PC.",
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
        channels: usize,
        pre_display: Option<&PreDisplayDefaults>,
    ) -> Result<Self> {
        let capture_only = desired_capture_only(config, host_audio);
        let requested = desired_sink(config, host_audio).to_owned();
        let connection = pw::connect()?;
        let mut slot = active();
        let route = |active: &Active, id| Self {
            sink: active.sink.clone(),
            private: None,
            directory: directory.into(),
            keep_default: config.boolean("keep_sink_default", true),
            capture_only: active.capture_only,
            virtual_sink: active.virtual_sink,
            host_audio: active.host_audio,
            requested_sink: active.requested_sink.clone(),
            id,
        };
        let id = NEXT_ROUTE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(active) = slot.as_mut() {
            ensure!(
                active.directory == directory
                    && active.capture_only == capture_only
                    && active.requested_sink == requested
                    && active.host_audio == host_audio,
                "another active session uses a different audio route"
            );
            // Before the game starts, or it plays on the PC until the stream asks for its sound.
            let gone = !matches!(&active.own, Some((_, sink, _)) if sink.alive());
            if gone && !capture_only && active.sink == SPEAKERS {
                let wanted = active.channels.values().copied().max().unwrap_or(channels);
                active.renew(wanted)?;
            }
            active.users += 1;
            return Ok(route(active, id));
        }
        let available = endpoints()?;
        let default = connection.default(pw::Default::Sink);
        // Never another device instead: its sound may not be meant for the client. The stream
        // sends silence, says why and asks again.
        let named = if requested.is_empty() {
            None
        } else {
            let named = find(&available, &requested).cloned();
            Some(named.with_context(|| format!("the audio device {requested} is not available"))?)
        };
        if capture_only {
            let sink = named
                .map(|e| e.id)
                .or(default)
                .context("no audio output is available")?;
            let virtual_sink = available.iter().any(|e| e.id == sink && e.virtual_sink);
            let active = slot.insert(Active {
                directory: directory.into(),
                sink,
                virtual_sink,
                capture_only,
                host_audio,
                requested_sink: requested,
                own: None,
                users: 1,
                channels: BTreeMap::new(),
            });
            return Ok(route(active, id));
        }
        session_manager(&connection)?;
        let pending = read(directory, JOURNAL);
        let (sink, virtual_sink, own) = match named {
            Some(sink) => (sink.id, sink.virtual_sink, None),
            None => {
                let sink = own_sink(&connection, channels)?;
                (
                    SPEAKERS.to_owned(),
                    true,
                    Some((connection.clone(), sink, channels)),
                )
            }
        };
        // What an interrupted stream saved is still the user's choice.
        let journal = Journal {
            configured: match &pending {
                Some(before) => before.configured.clone(),
                None => connection.default(pw::Default::ConfiguredSink),
            },
            current: pending
                .and_then(|before| before.current)
                .or_else(|| pre_display.and_then(|before| before.playback[0].clone()))
                .or(default),
            applied: sink.clone(),
        };
        save(directory, JOURNAL, &journal)?;
        hooks::mark_audio(true)?;
        if let Err(error) = connection.set_default(false, Some(&sink)) {
            drop(own);
            let _ = restore(directory, JOURNAL, false);
            let _ = hooks::mark_audio(false);
            return Err(error);
        }
        let active = slot.insert(Active {
            directory: directory.into(),
            sink,
            virtual_sink,
            capture_only,
            host_audio,
            requested_sink: requested,
            own,
            users: 1,
            channels: BTreeMap::from([(id, channels)]),
        });
        Ok(route(active, id))
    }
    /// Makes the managed virtual speakers the default again when `keep_sink_default` is on and
    /// something else took their place; the new choice is what teardown restores.
    pub fn maintain_default(&self) -> Result<()> {
        if self.capture_only || self.host_audio || !self.keep_default {
            return Ok(());
        }
        let slot = active();
        let Some(active) = slot.as_ref() else {
            return Ok(());
        };
        let connection = pw::connect()?;
        let configured = connection.default(pw::Default::ConfiguredSink);
        if configured.as_deref() == Some(&*active.sink) {
            return Ok(());
        }
        if let Some(chosen) = configured {
            let mut journal = read(&self.directory, JOURNAL).unwrap_or_default();
            journal.configured = Some(chosen.clone());
            journal.current = Some(chosen);
            journal.applied = active.sink.clone();
            save(&self.directory, JOURNAL, &journal)?;
        }
        connection.set_default(false, Some(&active.sink))
    }
    pub fn capture_sink(&self, config: &Config) -> Result<String> {
        if let Some(sink) = &self.private {
            sink.check()?;
            return Ok(self.sink.clone());
        }
        let connection = pw::connect()?;
        let present = connection
            .nodes()
            .iter()
            .any(|node| node.is_sink() && node.name == self.sink);
        // Only what the PC plays on is followed. Virtual speakers and an output captured on its
        // own are what the user chose, and are waited for.
        let chosen = !self.host_audio || !self.requested_sink.is_empty();
        if !chosen
            && config.boolean("auto_capture_sink", true)
            && let Some(default) = connection.default(pw::Default::Sink)
        {
            return Ok(default);
        }
        ensure!(present, "the streaming audio device {} is gone", self.sink);
        Ok(self.sink.clone())
    }
    /// Gives the host's sink room for `channels` and returns the channels it now has: more when
    /// another stream on it needs them.
    pub fn set_channels(&self, channels: usize) -> Result<usize> {
        if let Some(sink) = &self.private {
            return Ok(sink.channels());
        }
        let mut slot = active();
        let Some(active) = slot.as_mut().filter(|_| !self.capture_only) else {
            return Ok(channels);
        };
        active.channels.insert(self.id, channels);
        let wanted = active.channels.values().copied().max().unwrap_or(channels);
        if active.sink != SPEAKERS {
            let nodes = pw::connect()?.nodes();
            return Ok(nodes
                .iter()
                .find(|node| node.name == active.sink)
                .map_or(channels, |node| node.positions().len()));
        }
        active.renew(wanted)?;
        Ok(wanted)
    }
}
impl Drop for Route {
    fn drop(&mut self) {
        if self.id == 0 {
            return;
        }
        let mut slot = active();
        let Some(active) = slot.as_mut() else { return };
        active.channels.remove(&self.id);
        active.users -= 1;
        if active.users > 0 {
            return;
        }
        let managed = !active.capture_only;
        if managed {
            // The default moves first, so programs go straight to it and not to a third device.
            if let Err(error) = restore(&self.directory, JOURNAL, false) {
                tracing::warn!(error = %format!("{error:#}"), "the audio device was not restored; trying again when PipeWire changes");
            } else if let Err(error) = hooks::mark_audio(false) {
                tracing::warn!(%error, "the audio recovery mark was not cleared");
            }
        }
        *slot = None;
    }
}

/// The user's output, for playing along on the PC while its sound goes to a stream.
pub fn pre_stream_physical_endpoint(directory: &Path) -> Option<Endpoint> {
    let available = endpoints().ok()?;
    let saved = read(directory, JOURNAL).and_then(|j| j.configured.or(j.current));
    let real = |e: &&Endpoint| !e.virtual_sink;
    available
        .iter()
        .filter(real)
        .find(|e| Some(&e.id) == saved.as_ref())
        .or_else(|| available.iter().filter(real).find(|e| e.default))
        .or_else(|| available.iter().find(real))
        .cloned()
}

/// The defaults before the displays change, which can take a monitor's speakers away.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreDisplayDefaults {
    pub playback: [Option<String>; 3],
    pub capture: [Option<String>; 3],
}
pub fn snapshot_before_display(directory: &Path) -> Option<PreDisplayDefaults> {
    if active().is_some() || directory.join(JOURNAL).exists() {
        return None;
    }
    let connection = pw::connect().ok()?;
    let three = |name: Option<String>| [name.clone(), name.clone(), name];
    Some(PreDisplayDefaults {
        playback: three(connection.default(pw::Default::Sink)),
        capture: three(connection.default(pw::Default::Source)),
    })
}

/// Connects to PipeWire ahead of the first launch. The host's sink needs no driver.
pub fn warm_steam_speakers(_config: &Config, _directory: &Path) {
    if let Err(error) = pw::connect() {
        tracing::warn!(error = %format!("{error:#}"), "audio is unavailable");
    }
}

/// Retries restores that failed, whenever PipeWire's devices change.
pub struct PendingRestoreWatch {
    stop: std::sync::mpsc::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl PendingRestoreWatch {
    pub fn start(directory: PathBuf) -> Self {
        let (stop, wake) = std::sync::mpsc::channel();
        let changed = stop.clone();
        let thread = std::thread::Builder::new()
            .name("audio-restore".into())
            .spawn(move || {
                let _watch = pw::watch(Arc::new(move || {
                    let _ = changed.send(false);
                }));
                while let Ok(false) = wake.recv() {
                    // A burst of changes is one look.
                    while let Ok(stopping) = wake.recv_timeout(Duration::from_millis(200)) {
                        if stopping {
                            return;
                        }
                    }
                    if active().is_none() && directory.join(JOURNAL).exists() {
                        let _ = recover(&directory);
                    }
                    if !microphone::in_use() && directory.join(microphone::JOURNAL).exists() {
                        let _ = recover_microphone(&directory);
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
