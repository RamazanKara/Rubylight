//! Host runtime coordinator for physical monitor privacy curtains.
//!
//! Bridges the pure state machine (`butterpollo_session::privacy_curtain::CurtainState`),
//! poster image decoding (`butterpollo_win_graphics::image::decode_bgra`), and
//! platform curtain windows (`butterpollo_win_display::privacy_curtain`).
//!
//! Lock discipline: never drop [`CurtainHandle`] while holding the internal mutex, because
//! `CurtainHandle::drop` joins the curtain thread whose emergency-dismiss callback also
//! locks the mutex.

#[cfg(not(target_os = "macos"))]
pub(crate) mod shortcut;

use butterpollo_config::config::{Config, PrivacyCurtainMode};
use butterpollo_session::privacy_curtain::{
    Coverage, CoverageAction, CoverageWatch, CurtainState, DesiredCurtain, Journal,
    MAX_IMAGE_DIMENSION, validate_image_file,
};
use butterpollo_win_display::privacy_curtain::{CurtainHandle, CurtainSpec, PosterBitmap};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Live snapshot reported to the Web Console and Native API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CurtainSnapshot {
    pub mode: PrivacyCurtainMode,
    pub active: bool,
    pub emergency_dismissed: bool,
    pub can_toggle: bool,
    pub monitors_covered: u32,
    pub monitors_total: u32,
    pub coverage_complete: bool,
    pub dismiss_shortcut: Option<&'static str>,
}

const FIRST_COVER: Duration = Duration::from_millis(900);
const MISSING_COVER: &str = "Privacy curtain could not cover every physical monitor before streaming. Check the displays before reconnecting.";
const INCOMPLETE: &str = "Privacy curtain incomplete. Someone at the PC may see the screen.";

type Key = (PrivacyCurtainMode, Option<String>, Option<String>);

trait Backend: Send + Sync {
    fn poster(&self, raw: Option<&str>) -> Option<PosterBitmap> {
        load_poster(raw)
    }

    fn raise(
        &self,
        _coordinator: &PrivacyCurtain,
        desired: &DesiredCurtain,
        on_emergency: Arc<dyn Fn() + Send + Sync>,
        _cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<ActiveCurtain>;
}

enum ActiveCurtain {
    Platform {
        handle: CurtainHandle,
        #[cfg(not(target_os = "macos"))]
        shortcut: shortcut::Binding,
    },
    #[cfg(any(test, feature = "test-support"))]
    Fake(FakeCurtain),
}

#[cfg(any(test, feature = "test-support"))]
struct FakeCurtain {
    monitors: u32,
    total: u32,
    /// Like Linux and macOS: another target needs new surfaces.
    fixed: bool,
    exited: Option<Arc<std::sync::atomic::AtomicBool>>,
    on_drop: Option<Box<dyn FnOnce() + Send>>,
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for FakeCurtain {
    fn drop(&mut self) {
        if let Some(cb) = self.on_drop.take() {
            cb();
        }
    }
}

impl ActiveCurtain {
    fn retarget(&self, _outputs: Option<String>) -> bool {
        match self {
            #[cfg(windows)]
            Self::Platform { handle, .. } => {
                handle.set_outputs(_outputs);
                true
            }
            #[cfg(not(windows))]
            Self::Platform { .. } => false,
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(fake) => !fake.fixed,
        }
    }

    fn repaint(&self, _mode: PrivacyCurtainMode, _image: Option<PosterBitmap>) {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::Platform { handle, .. } => handle.repaint(_mode, _image),
            #[cfg(target_os = "macos")]
            Self::Platform { .. } => {}
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(_) => {}
        }
    }

    fn needs_retry(&self) -> bool {
        match self {
            Self::Platform {
                handle,
                #[cfg(not(target_os = "macos"))]
                shortcut,
            } => {
                #[cfg(not(target_os = "macos"))]
                if shortcut.needs_retry() {
                    return true;
                }
                handle.needs_retry()
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(fake) => fake
                .exited
                .as_ref()
                .is_some_and(|e| e.load(std::sync::atomic::Ordering::Acquire)),
        }
    }

    fn coverage(&self) -> Coverage {
        match self {
            Self::Platform { handle, .. } => handle.coverage(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(f) => Coverage {
                covered: if self.needs_retry() { 0 } else { f.monitors },
                total: f.total,
            },
        }
    }
}

struct PlatformBackend;

impl Backend for PlatformBackend {
    fn raise(
        &self,
        _coordinator: &PrivacyCurtain,
        desired: &DesiredCurtain,
        on_emergency: Arc<dyn Fn() + Send + Sync>,
        _cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<ActiveCurtain> {
        let spec = CurtainSpec {
            mode: if cfg!(target_os = "macos") {
                desired.mode
            } else {
                PrivacyCurtainMode::Blank
            },
            captured_output: desired.captured_output.clone(),
            poster: None,
        };
        anyhow::ensure!(!_cancelled(), "privacy curtain cancelled");
        #[cfg(target_os = "macos")]
        let handle = CurtainHandle::show(spec, move || on_emergency())?;
        #[cfg(not(target_os = "macos"))]
        let (handle, shortcut) =
            _coordinator
                .shortcuts
                .curtain(on_emergency, |shared, press| {
                    use shortcut::Registration;
                    #[cfg(windows)]
                    {
                        let locale = _coordinator.lock().locale.clone();
                        let hints = crate::couch_menu::curtain_hints(&locale);
                        let handle = CurtainHandle::show_with_shortcut(
                            spec,
                            move || press(),
                            _cancelled,
                            shared,
                            hints,
                        )?;
                        let (key, alive) = handle.shortcut();
                        Ok((
                            handle,
                            key,
                            key.filter(|_| !shared)
                                .map(|_| Registration::new((), alive)),
                        ))
                    }
                    #[cfg(target_os = "linux")]
                    {
                        use butterpollo_session::privacy_curtain::DismissKey;
                        let mut owner = None;
                        let key = DismissKey::choose(shared, |key| {
                            let press = press.clone();
                            let Ok(hotkey) = butterpollo_win_io::hotkey::Hotkey::register(
                                0x1b,
                                key.modifiers(),
                                move || press(),
                            ) else {
                                return false;
                            };
                            let alive = hotkey.alive_flag();
                            owner = Some(Registration::new(hotkey, alive));
                            true
                        });
                        let locale = _coordinator.lock().locale.clone();
                        let hint = DismissKey::hint(key, crate::couch_menu::curtain_hints(&locale));
                        let handle = CurtainHandle::show_with_hint(spec, || {}, _cancelled, hint)?;
                        Ok((handle, key, owner))
                    }
                })?;
        Ok(ActiveCurtain::Platform {
            handle,
            #[cfg(not(target_os = "macos"))]
            shortcut,
        })
    }
}

fn load_poster(raw: Option<&str>) -> Option<PosterBitmap> {
    let path = raw?.to_owned();
    bounded_poster(move || decode_poster(&path), Duration::from_millis(750))
}

fn bounded_poster(
    read: impl FnOnce() -> Option<PosterBitmap> + Send + 'static,
    timeout: Duration,
) -> Option<PosterBitmap> {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    // A disconnected network mount can hang even in metadata(). Keep a
    // single outstanding read and cover with the built-in poster on timeout.
    std::thread::Builder::new()
        .name("curtain-image".into())
        .spawn(move || {
            static LOADING: Mutex<()> = Mutex::new(());
            if let Ok(_loading) = LOADING.try_lock() {
                let _ = send.send(read());
            }
        })
        .ok()?;
    match receive.recv_timeout(timeout) {
        Ok(poster) => poster,
        Err(error) => {
            tracing::warn!(%error, "privacy poster unavailable, using built-in dark poster");
            None
        }
    }
}

fn decode_poster(raw: &str) -> Option<PosterBitmap> {
    let path = match validate_image_file(raw) {
        Ok(Some(path)) => path,
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!(%error, "privacy poster image rejected; falling back to built-in dark poster");
            return None;
        }
    };
    match butterpollo_win_graphics::image::decode_bgra(&path, MAX_IMAGE_DIMENSION) {
        Ok((width, height, bgra)) => Some(PosterBitmap {
            width,
            height,
            bgra,
        }),
        Err(error) => {
            tracing::warn!(
                %error,
                path = %path.display(),
                "privacy poster image could not be decoded; falling back to built-in dark poster"
            );
            None
        }
    }
}

struct Lease {
    session: std::sync::Weak<crate::state::Session>,
    required: bool,
    watch: CoverageWatch,
    warning: bool,
    hide_at: Option<Instant>,
}

struct Inner {
    leases: HashMap<String, Lease>,
    retry_at: Option<Instant>,
    state: CurtainState,
    /// What `handle` was raised for; None once a raise for something newer failed.
    active_key: Option<Key>,
    handle: Option<ActiveCurtain>,
    /// Monotonic generation bumped on every handle replacement or emergency dismiss so a
    /// stale curtain thread callback can never clear a newer curtain's active state.
    generation: u64,
    #[cfg(not(target_os = "macos"))]
    locale: String,
}

impl Inner {
    /// Surfaces left from an earlier target cover the wrong monitors, however healthy they are.
    fn coverage(&self) -> Coverage {
        let mut sample = self
            .handle
            .as_ref()
            .map_or_else(Coverage::default, ActiveCurtain::coverage);
        if self.active_key.is_none() {
            sample.covered = 0;
        }
        sample
    }
}

/// Only the latest request matters. A pending task always samples the current
/// desired state, so a busy filesystem cannot build a queue of obsolete raises.
#[derive(Default)]
struct Worker {
    state: Mutex<Work>,
    idle: std::sync::Condvar,
}

type Task = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Work {
    running: bool,
    next: Option<Task>,
}

impl Worker {
    fn submit(self: &Arc<Self>, name: &str, task: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.running {
            state.next = Some(Box::new(task));
            return;
        }
        let worker = self.clone();
        state.running = true;
        if let Err(error) = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut work: Task = Box::new(task);
                loop {
                    work();
                    let mut state = worker.state.lock().unwrap_or_else(PoisonError::into_inner);
                    let Some(next) = state.next.take() else {
                        state.running = false;
                        worker.idle.notify_all();
                        return;
                    };
                    work = next;
                }
            })
        {
            state.running = false;
            tracing::warn!(%error, name, "could not start curtain worker");
        }
    }

    /// Only explicit device/console requests wait for acknowledgement.
    /// Stream admission, session ticks and lease teardown never call this.
    fn wait(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (state, _) = self
            .idle
            .wait_timeout_while(state, Duration::from_secs(3), |s| s.running)
            .unwrap_or_else(PoisonError::into_inner);
        !state.running
    }
}

/// The writer samples published state after it takes its turn. A late clear
/// cannot erase a newly installed curtain. No file operation owns a state lock.
fn persist(inner: &Arc<Mutex<Inner>>, writer: &Arc<Worker>, profile_dir: &Path) {
    // The Mac helper exits on parent death. There is no display state to
    // restore and no host left to remove a marker after SIGKILL.
    if cfg!(target_os = "macos") {
        return;
    }
    let inner = inner.clone();
    let directory = profile_dir.to_owned();
    writer.submit("curtain-journal", move || {
        let profile_dir = directory.as_path();
        let entry = {
            let inner = inner.lock().unwrap_or_else(PoisonError::into_inner);
            inner
                .active_key
                .as_ref()
                .map(|key| (key.0, inner.state.active_session_count()))
        };
        if let Some((mode, active_sessions)) = entry {
            let updated_at_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            let _ = Journal {
                mode,
                active_sessions,
                updated_at_ms,
            }
            .write(profile_dir);
        } else {
            let _ = Journal::clear(profile_dir);
        }
    });
}

/// Host-owned coordinator for physical monitor privacy curtains across concurrent streams.
pub struct PrivacyCurtain {
    inner: Arc<Mutex<Inner>>,
    published: Arc<std::sync::Condvar>,
    reconcile: Arc<Worker>,
    writer: Arc<Worker>,
    painter: Arc<Worker>,
    backend: Arc<std::sync::RwLock<Arc<dyn Backend>>>,
    #[cfg(not(target_os = "macos"))]
    pub(crate) shortcuts: Arc<shortcut::Shortcuts>,
}

impl Default for PrivacyCurtain {
    fn default() -> Self {
        Self::with_backend(Arc::new(PlatformBackend))
    }
}

impl PrivacyCurtain {
    fn with_backend(backend: Arc<dyn Backend>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                leases: HashMap::new(),
                retry_at: None,
                state: CurtainState::default(),
                active_key: None,
                handle: None,
                generation: 0,
                #[cfg(not(target_os = "macos"))]
                locale: String::new(),
            })),
            published: Arc::default(),
            reconcile: Arc::default(),
            writer: Arc::default(),
            painter: Arc::default(),
            backend: Arc::new(std::sync::RwLock::new(backend)),
            #[cfg(not(target_os = "macos"))]
            shortcuts: Arc::default(),
        }
    }

    fn backend(&self) -> Arc<dyn Backend> {
        self.backend
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the curtain backend with a display-free fake for tests (never opens windows or
    /// changes displays).
    #[cfg(any(test, feature = "test-support"))]
    pub fn use_fake_monitors(&self, monitors: u32) {
        struct StaticFake(u32);
        impl Backend for StaticFake {
            fn raise(
                &self,
                _coordinator: &PrivacyCurtain,
                _desired: &DesiredCurtain,
                _on_emergency: Arc<dyn Fn() + Send + Sync>,
                _cancelled: &dyn Fn() -> bool,
            ) -> anyhow::Result<ActiveCurtain> {
                Ok(ActiveCurtain::Fake(FakeCurtain {
                    monitors: self.0,
                    total: self.0,
                    fixed: true,
                    exited: None,
                    on_drop: None,
                }))
            }
        }
        *self.backend.write().unwrap_or_else(PoisonError::into_inner) =
            Arc::new(StaticFake(monitors));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Startup crash recovery: clear any stale journal left by an earlier crashed host process.
    /// Windows already destroyed the dead process's curtain HWNDs immediately upon exit.
    pub fn recover_on_startup(profile_dir: &Path) {
        if let Some(journal) = Journal::read(profile_dir) {
            tracing::info!(
                mode = ?journal.mode,
                sessions = journal.active_sessions,
                "cleared stale privacy curtain journal after previous host exit"
            );
            let _ = Journal::clear(profile_dir);
        }
    }

    /// NVHTTP can launch the game well before RTSP starts a video worker.
    /// Hold the same guard through the handshake, including failure paths.
    pub(crate) fn before_app(
        &self,
        h: &crate::state::Shared,
        launch: &crate::state::Launch,
        config: &Config,
    ) -> anyhow::Result<()> {
        if config.privacy_curtain_mode() == PrivacyCurtainMode::Off {
            return Ok(());
        }
        let output = launch
            .preparation
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.prepared().display.output());
        let guard = self.begin_stream(launch.id.clone(), config, output, &h.directory);
        let covered = guard.first_cover(
            || h.stop.load(std::sync::atomic::Ordering::Acquire),
            FIRST_COVER,
        );
        anyhow::ensure!(
            !h.stop.load(std::sync::atomic::Ordering::Acquire),
            "Host stopping"
        );
        if !covered {
            anyhow::ensure!(!config.privacy_curtain_required(), "{MISSING_COVER}");
            launch.warnings.set("privacy_curtain", INCOMPLETE);
        }
        *launch.curtain.lock().unwrap() = Some(Box::new(guard));
        Ok(())
    }

    pub(crate) fn before_capture(
        &self,
        h: &crate::state::Shared,
        session: &Arc<crate::state::Session>,
        config: &Config,
        output: String,
    ) -> Option<StreamCurtainGuard> {
        let launch = &session.launch;
        let pending = launch.curtain.lock().unwrap().take();
        let (guard, budget) = if let Some(pending) = pending {
            let guard = *pending
                .downcast::<StreamCurtainGuard>()
                .expect("host curtain lease");
            if self.lock().state.retarget(&launch.id, output) {
                self.enqueue(&h.directory);
            }
            (guard, Duration::ZERO)
        } else {
            (
                self.begin_stream(launch.id.clone(), config, Some(output), &h.directory),
                FIRST_COVER,
            )
        };
        let covered = guard.first_cover(
            || session.stopping() || h.stop.load(std::sync::atomic::Ordering::Acquire),
            budget,
        );
        if !covered && config.privacy_curtain_required() && self.lock().state.requested(&launch.id)
        {
            session.fail(MISSING_COVER);
            return None;
        }
        if covered {
            launch.warnings.clear("privacy_curtain");
        }
        let guard = guard.watch(session, config.privacy_curtain_required());
        if !covered {
            self.tick(h);
        }
        Some(guard)
    }

    /// Register a stream with the privacy curtain coordinator and return an RAII guard that
    /// removes the stream and tears down the curtain automatically when dropped.
    pub fn begin_stream(
        &self,
        session_id: String,
        config: &Config,
        captured_output: Option<String>,
        profile_dir: &Path,
    ) -> StreamCurtainGuard {
        let mode = config.privacy_curtain_mode();
        let image_path = config.get("privacy_curtain_image", "").to_owned();
        let desired = {
            let mut inner = self.lock();
            #[cfg(not(target_os = "macos"))]
            {
                inner.locale = config.get("locale", "en").to_owned();
            }
            inner
                .state
                .begin_stream(session_id.clone(), mode, image_path, captured_output)
        };
        if desired.active {
            self.enqueue(profile_dir);
        }
        StreamCurtainGuard {
            coordinator: self.clone_handle(),
            session_id,
            profile_dir: profile_dir.to_path_buf(),
        }
    }

    /// Console or host-control request without a streaming lease.
    pub fn set_mode(&self, mode: PrivacyCurtainMode, profile_dir: &Path) -> CurtainSnapshot {
        self.set_mode_for(None, mode, profile_dir)
    }

    pub fn set_mode_for(
        &self,
        requester: Option<&str>,
        mode: PrivacyCurtainMode,
        profile_dir: &Path,
    ) -> CurtainSnapshot {
        self.lock().state.set_override(requester, mode);
        self.enqueue(profile_dir);
        self.reconcile.wait();
        self.snapshot(true)
    }

    /// Fail-safe emergency dismiss (`Ctrl+Alt+Esc`, display restore hotkey, or console button).
    pub fn emergency_dismiss(&self, profile_dir: &Path) {
        let (was_active, old_handle) = {
            let mut inner = self.lock();
            let (was_active, _) = inner.state.emergency_dismiss();
            inner.generation = inner.generation.wrapping_add(1);
            inner.active_key = None;
            (was_active, inner.handle.take())
        };
        drop(old_handle);
        persist(&self.inner, &self.writer, profile_dir);
        if was_active {
            tracing::info!("physical monitor privacy curtain dismissed");
        }
    }

    /// Current status snapshot for Web Console or Native API.
    pub fn snapshot(&self, can_toggle: bool) -> CurtainSnapshot {
        let inner = self.lock();
        let desired = inner.state.desired();
        let coverage = inner.coverage();
        let active = desired.active && coverage.complete();
        let monitors_covered = if desired.active { coverage.covered } else { 0 };
        CurtainSnapshot {
            mode: if desired.active {
                desired.mode
            } else {
                PrivacyCurtainMode::Off
            },
            active,
            emergency_dismissed: desired.emergency_dismissed,
            can_toggle: can_toggle && inner.state.active_session_count() > 0,
            monitors_covered,
            monitors_total: coverage.total,
            coverage_complete: active,
            #[cfg(target_os = "macos")]
            dismiss_shortcut: None,
            #[cfg(not(target_os = "macos"))]
            dismiss_shortcut: match &inner.handle {
                Some(ActiveCurtain::Platform { handle, shortcut })
                    if desired.active && !handle.needs_retry() =>
                {
                    shortcut.label()
                }
                _ => None,
            },
        }
    }

    fn end_stream(&self, session_id: &str, profile_dir: &Path) {
        {
            let mut inner = self.lock();
            inner.leases.remove(session_id);
            let desired = inner.state.end_stream(session_id);
            if !desired.active {
                // Invalidate even a pre-ready worker before waiting on any
                // serialization. The apply worker retains ownership until reaped.
                inner.generation = inner.generation.wrapping_add(1);
                inner.active_key = None;
                match inner.handle.as_ref() {
                    None => return,
                    Some(ActiveCurtain::Platform { handle, .. }) => {
                        #[cfg(not(target_os = "macos"))]
                        handle.signal_stop();
                        #[cfg(target_os = "macos")]
                        if let Some(stop) = handle.dismiss_signal() {
                            stop();
                        }
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    Some(ActiveCurtain::Fake(_)) => {}
                }
            }
        }
        self.enqueue(profile_dir);
    }

    /// Called by the host's session tick, never on a frame or control thread.
    pub(crate) fn tick(&self, h: &crate::state::Shared) {
        self.tick_at(h, Instant::now());
    }

    fn tick_at(&self, h: &crate::state::Shared, now: Instant) {
        let mut inner = self.lock();
        if inner.leases.is_empty() {
            return;
        }
        let up = inner.state.raised();
        let coverage = if up {
            inner.coverage()
        } else {
            Coverage::default()
        };
        let Inner {
            state,
            leases,
            handle,
            retry_at,
            active_key,
            ..
        } = &mut *inner;
        // The Windows worker can replace a missing popup between two session ticks.
        #[cfg(windows)]
        let repaired =
            matches!(handle, Some(ActiveCurtain::Platform { handle, .. }) if handle.take_loss());
        #[cfg(not(windows))]
        let repaired = false;
        let mut changes = Vec::new();
        for (id, lease) in leases {
            let requested = state.requested(id);
            let action = lease
                .watch
                .observe(now, requested, coverage, lease.required);
            let action = if repaired && requested && coverage.complete() {
                CoverageAction::Warn
            } else {
                action
            };
            let hide = lease.hide_at.is_some_and(|at| now >= at || !requested);
            if !hide
                && (action == CoverageAction::Wait
                    || (action == CoverageAction::Clear && !lease.warning))
            {
                continue;
            }
            if let Some(session) = lease.session.upgrade().filter(|s| !s.stopping()) {
                if action == CoverageAction::Warn {
                    lease.hide_at = Some(now + Duration::from_secs(5));
                } else if hide {
                    lease.hide_at = None;
                }
                lease.warning = action != CoverageAction::Clear;
                changes.push((session, action, hide));
            }
        }
        // Release a locally dismissed listener on the reconcile worker.
        // Its own callback cannot join the thread that delivered the key.
        let retry = retry_at.is_none_or(|at| now >= at)
            && if up {
                active_key.is_none() || handle.as_ref().is_none_or(ActiveCurtain::needs_retry)
            } else {
                handle.is_some()
            };
        if retry {
            *retry_at = Some(now + Duration::from_secs(1));
        }
        drop(inner);
        for (s, action, hide) in changes {
            if hide {
                s.couch_menu.warning(None);
            }
            const CODE: &str = "privacy_curtain";
            match action {
                CoverageAction::Stop => {
                    // A device may have switched off while we released the coordinator lock.
                    if self.lock().state.requested(&s.launch.id) {
                        s.fail("Privacy curtain could not cover every physical monitor for three seconds. Check the displays before reconnecting.");
                    }
                }
                CoverageAction::Warn => {
                    s.launch.warnings.set(CODE, INCOMPLETE);
                    crate::couch_menu::privacy_warning(h, &s);
                }
                CoverageAction::Clear => {
                    s.launch.warnings.clear(CODE);
                }
                CoverageAction::Wait => {}
            }
        }
        // A compositor disconnect, a topology event on Linux, or startup on a
        // secure desktop can end the window worker. Never retry a local dismissal.
        if retry {
            self.enqueue(&h.directory);
        }
    }

    fn enqueue(&self, profile_dir: &Path) {
        let coordinator = self.clone_handle();
        let directory = profile_dir.to_owned();
        self.reconcile.submit("curtain-reconcile", move || {
            coordinator.apply_desired(&directory)
        });
    }

    fn clone_handle(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            published: self.published.clone(),
            reconcile: Arc::clone(&self.reconcile),
            writer: Arc::clone(&self.writer),
            painter: self.painter.clone(),
            backend: Arc::clone(&self.backend),
            #[cfg(not(target_os = "macos"))]
            shortcuts: self.shortcuts.clone(),
        }
    }

    /// Only read a poster after the opaque windows are published. A delayed
    /// decode cannot repaint a newer request or retain its windows.
    fn paint(&self, key: Key, generation: u64) {
        let inner = Arc::downgrade(&self.inner);
        let backend = self.backend();
        self.painter.submit("curtain-paint", move || {
            let image = (key.0 == PrivacyCurtainMode::Poster)
                .then(|| backend.poster(key.1.as_deref()))
                .flatten();
            let Some(inner) = inner.upgrade() else { return };
            let state = inner.lock().unwrap_or_else(PoisonError::into_inner);
            if state.generation == generation
                && state
                    .active_key
                    .as_ref()
                    .is_some_and(|active| active.0 == key.0 && active.1 == key.1)
                && let Some(handle) = &state.handle
            {
                handle.repaint(key.0, image);
            }
        });
    }

    fn apply_desired(&self, profile_dir: &Path) {
        let (desired, key, raise_gen) = {
            let mut inner = self.lock();
            let latest = inner.state.desired();
            if !latest.active {
                inner.generation = inner.generation.wrapping_add(1);
                inner.active_key = None;
                let old = inner.handle.take();
                drop(inner);
                drop(old);
                persist(&self.inner, &self.writer, profile_dir);
                return;
            }
            let latest_key: Key = (
                latest.mode,
                latest.image_path.clone(),
                latest.captured_output.clone(),
            );
            if let (Some(key), Some(handle)) = (&inner.active_key, &inner.handle)
                && !handle.needs_retry()
                && (key.2 == latest_key.2 || handle.retarget(latest_key.2.clone()))
            {
                let repaint = key.0 != latest_key.0 || key.1 != latest_key.1;
                let generation = inner.generation;
                inner.active_key = Some(latest_key.clone());
                drop(inner);
                if repaint {
                    self.paint(latest_key, generation);
                }
                persist(&self.inner, &self.writer, profile_dir);
                return;
            }
            // Linux and macOS need a new compositor connection/helper for
            // different targets. Keep the old surfaces until the new ones map.
            inner.generation = inner.generation.wrapping_add(1);
            let raise_gen = inner.generation;
            (latest, latest_key, raise_gen)
        };

        let inner_weak = Arc::downgrade(&self.inner);
        let dismiss_dir = profile_dir.to_path_buf();
        let writer = self.writer.clone();
        let on_emergency: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(inner_arc) = inner_weak.upgrade() {
                let mut inner = inner_arc.lock().unwrap_or_else(PoisonError::into_inner);
                if inner.generation != raise_gen {
                    return;
                }
                let _ = inner.state.emergency_dismiss();
                inner.generation = inner.generation.wrapping_add(1);
                inner.active_key = None;
                // The MCP thread may own this key. Signal without joining
                // either listener from inside its own callback.
                #[cfg(not(target_os = "macos"))]
                if let Some(ActiveCurtain::Platform { handle, .. }) = &inner.handle {
                    handle.signal_stop();
                }
                // Do not take/drop handle here — we are executing on the curtain thread itself.
                drop(inner);
                persist(&inner_arc, &writer, &dismiss_dir);
            }
        });

        match self.backend().raise(self, &desired, on_emergency, &|| {
            self.lock().generation != raise_gen
        }) {
            Ok(handle) => {
                let covered = handle.coverage().covered;
                let mut inner = self.lock();
                let latest = inner.state.desired();
                let latest_key: Key = (
                    latest.mode,
                    latest.image_path.clone(),
                    latest.captured_output.clone(),
                );
                if inner.generation == raise_gen && latest.active && latest_key == key {
                    inner.active_key = Some(key.clone());
                    let previous = inner.handle.replace(handle);
                    self.published.notify_all();
                    drop(inner);
                    drop(previous);
                    if key.0 == PrivacyCurtainMode::Poster {
                        self.paint(key, raise_gen);
                    }
                    tracing::info!(
                        mode = ?desired.mode,
                        monitors_covered = covered,
                        "physical monitor privacy curtain worker started"
                    );
                } else {
                    // A later enqueue will reconcile the new request.
                    drop(inner);
                    drop(handle);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not raise physical monitor privacy curtain");
                // The earlier surfaces stay up meanwhile, and the session tick tries again.
                let mut inner = self.lock();
                if inner.generation == raise_gen {
                    inner.active_key = None;
                }
            }
        }
        persist(&self.inner, &self.writer, profile_dir);
    }
}

/// RAII stream lease for the physical monitor privacy curtain.
pub struct StreamCurtainGuard {
    coordinator: PrivacyCurtain,
    session_id: String,
    profile_dir: PathBuf,
}

impl StreamCurtainGuard {
    /// Allow a 500 ms Windows desktop verification tick, without spending a full
    /// second of the client's startup budget. Off peers never wait here.
    fn first_cover(&self, cancelled: impl Fn() -> bool, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        loop {
            let state = self.coordinator.lock();
            if !state.state.requested(&self.session_id) {
                return true;
            }
            if state.state.raised() && state.coverage().complete() {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || cancelled() {
                return false;
            }
            // Wake immediately on publication. Recheck cancellation and any
            // in-place repairs even when a worker has already published.
            drop(
                self.coordinator
                    .published
                    .wait_timeout(state, left.min(Duration::from_millis(40)))
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }

    pub(crate) fn watch(self, session: &Arc<crate::state::Session>, required: bool) -> Self {
        self.coordinator.lock().leases.insert(
            self.session_id.clone(),
            Lease {
                session: Arc::downgrade(session),
                required,
                watch: CoverageWatch::default(),
                warning: false,
                hide_at: None,
            },
        );
        self
    }
}

impl Drop for StreamCurtainGuard {
    fn drop(&mut self) {
        self.coordinator
            .end_stream(&self.session_id, &self.profile_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeBackend {
        raises: AtomicUsize,
        monitors: u32,
        last_emergency: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    }

    impl Backend for FakeBackend {
        fn raise(
            &self,
            _coordinator: &PrivacyCurtain,
            _desired: &DesiredCurtain,
            on_emergency: Arc<dyn Fn() + Send + Sync>,
            _cancelled: &dyn Fn() -> bool,
        ) -> anyhow::Result<ActiveCurtain> {
            self.raises.fetch_add(1, Ordering::SeqCst);
            *self.last_emergency.lock().unwrap() = Some(on_emergency);
            Ok(ActiveCurtain::Fake(FakeCurtain {
                monitors: self.monitors,
                total: self.monitors,
                fixed: false,
                exited: None,
                on_drop: None,
            }))
        }
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "rubylight-privacy-curtain-{tag}-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn guard_raises_curtain_writes_journal_and_tears_down_on_drop() {
        let dir = TempDir::new("guard");
        let backend = Arc::new(FakeBackend {
            raises: AtomicUsize::new(0),
            monitors: 2,
            last_emergency: Mutex::new(None),
        });
        let curtain = PrivacyCurtain::with_backend(backend.clone());
        let config = Config::parse("privacy_curtain_mode = blank\n").unwrap();

        {
            let _guard = curtain.begin_stream("s1".into(), &config, None, dir.path());
            settled(&curtain);
            let snap = curtain.snapshot(true);
            assert!(snap.active);
            assert_eq!(snap.mode, PrivacyCurtainMode::Blank);
            assert_eq!(snap.monitors_covered, 2);
            assert_eq!(
                Journal::read(dir.path()).is_some(),
                !cfg!(target_os = "macos")
            );
        }

        // Guard dropped -> torn down and journal cleared.
        let snap = curtain.snapshot(true);
        assert!(!snap.active);
        assert_eq!(snap.mode, PrivacyCurtainMode::Off);
        assert_eq!(snap.monitors_covered, 0);
        settled(&curtain);
        assert!(Journal::read(dir.path()).is_none());
        assert_eq!(backend.raises.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stalled_poster_read_falls_back_before_the_file_returns() {
        let (release, blocked) = std::sync::mpsc::channel();
        let (notify, finished) = std::sync::mpsc::channel();
        let poster = bounded_poster(
            move || {
                let released = blocked.recv_timeout(Duration::from_secs(3)).is_ok();
                let _ = notify.send(released);
                None
            },
            Duration::from_millis(50),
        );
        assert!(poster.is_none());
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    /// Until the work is done, however busy the disk: `wait` gives up after what a console
    /// request may take, and nothing here is about that time.
    fn done(worker: &Worker) {
        while !worker.wait() {}
    }

    fn settled(curtain: &PrivacyCurtain) {
        done(&curtain.reconcile);
        done(&curtain.writer);
    }

    fn off_peer_joins_and_leaves(curtain: &PrivacyCurtain, dir: &Path) {
        let peer = curtain.clone_handle();
        let directory = dir.to_owned();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let lease = peer.begin_stream("off".into(), &Config::default(), None, &directory);
            drop(lease);
            let _ = send.send(());
        });
        receive
            .recv_timeout(Duration::from_secs(1))
            .expect("Off peer blocked on curtain I/O");
        assert_eq!(curtain.lock().state.active_session_count(), 1);
    }

    #[test]
    fn slow_poster_and_journal_do_not_hold_up_off_peers_or_last_lease() {
        use std::sync::mpsc;
        struct SlowPoster {
            entered: mpsc::Sender<()>,
            read: Mutex<mpsc::Receiver<()>>,
        }
        impl Backend for SlowPoster {
            fn poster(&self, _: Option<&str>) -> Option<PosterBitmap> {
                self.entered.send(()).unwrap();
                self.read
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                None
            }

            fn raise(
                &self,
                _: &PrivacyCurtain,
                _: &DesiredCurtain,
                _: Arc<dyn Fn() + Send + Sync>,
                _: &dyn Fn() -> bool,
            ) -> anyhow::Result<ActiveCurtain> {
                Ok(ActiveCurtain::Fake(FakeCurtain {
                    monitors: 1,
                    total: 1,
                    fixed: false,
                    exited: None,
                    on_drop: None,
                }))
            }
        }
        let dir = TempDir::new("blocked");
        let (entered, reading) = mpsc::channel();
        let (complete, read) = mpsc::channel();
        let curtain = PrivacyCurtain::with_backend(Arc::new(SlowPoster {
            entered,
            read: Mutex::new(read),
        }));
        let config = Config::parse("privacy_curtain_mode = poster\n").unwrap();
        let lease = curtain.begin_stream("s".into(), &config, None, dir.path());
        reading.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(lease.first_cover(|| false, Duration::ZERO));
        assert!(curtain.snapshot(true).active);
        off_peer_joins_and_leaves(&curtain, dir.path());

        // A journal write still under way would leave this one waiting, and the next
        // write then takes its place.
        done(&curtain.writer);
        let (writing, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        curtain.writer.submit("blocked-writer", move || {
            writing.send(()).unwrap();
            let _ = blocked.recv_timeout(Duration::from_secs(5));
        });
        started.recv_timeout(Duration::from_secs(1)).unwrap();
        complete.send(()).unwrap();
        done(&curtain.reconcile);
        assert!(curtain.snapshot(true).active);
        off_peer_joins_and_leaves(&curtain, dir.path());

        let (entered, applying) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        curtain.reconcile.submit("blocked-setup", move || {
            entered.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(5));
        });
        applying.recv_timeout(Duration::from_secs(1)).unwrap();
        let generation = curtain.lock().generation;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            drop(lease);
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(1))
            .expect("last lease waited for setup or disk");
        assert_ne!(curtain.lock().generation, generation);
        assert!(!curtain.snapshot(true).active);
        resume.send(()).unwrap();
        done(&curtain.reconcile);
        let next = Config::parse("privacy_curtain_mode = blank\n").unwrap();
        let _next = curtain.begin_stream("next".into(), &next, None, dir.path());
        done(&curtain.reconcile);
        release.send(()).unwrap();
        settled(&curtain);
        assert_eq!(
            Journal::read(dir.path()).map(|journal| journal.mode),
            (!cfg!(target_os = "macos")).then_some(PrivacyCurtainMode::Blank)
        );
        assert!(curtain.snapshot(true).active);
    }

    #[test]
    fn application_waits_for_black_and_a_second_output_never_lifts_it() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::session::Role;
        use std::sync::mpsc;
        let f = Fixture::new();
        let s = f.session(f.client(0), Role::Stream);
        let config =
            Config::parse("privacy_curtain_mode = poster\nprivacy_curtain_required = true\n")
                .unwrap();
        let backend = Arc::new(FakeBackend {
            raises: AtomicUsize::new(0),
            monitors: 1,
            last_emergency: Mutex::new(None),
        });
        let curtain = PrivacyCurtain::with_backend(backend.clone());
        let (resume, wait) = mpsc::channel();
        curtain.reconcile.submit("held-cover", move || {
            let _ = wait.recv_timeout(Duration::from_secs(3));
        });
        std::thread::scope(|scope| {
            let (launch, launched) = mpsc::channel();
            let c = &curtain;
            let host = &f.host;
            let session = &s;
            let cfg = &config;
            scope.spawn(move || {
                c.before_app(host, &session.launch, cfg).unwrap();
                launch.send(c.snapshot(true).coverage_complete).unwrap();
            });
            assert!(launched.recv_timeout(Duration::from_millis(40)).is_err());
            resume.send(()).unwrap();
            assert!(launched.recv_timeout(Duration::from_secs(1)).unwrap());
        });
        let guard = curtain
            .before_capture(&f.host, &s, &config, "A".into())
            .unwrap();
        settled(&curtain);
        let dropped = Arc::new(AtomicUsize::new(0));
        if let Some(ActiveCurtain::Fake(fake)) = curtain.lock().handle.as_mut() {
            let dropped = dropped.clone();
            fake.on_drop = Some(Box::new(move || {
                dropped.fetch_add(1, Ordering::SeqCst);
            }));
        }
        let peer = curtain.begin_stream(
            "off".into(),
            &Config::default(),
            Some("B".into()),
            &f.host.directory,
        );
        settled(&curtain);
        assert!(curtain.snapshot(true).coverage_complete);
        drop(peer);
        settled(&curtain);
        assert_eq!(backend.raises.load(Ordering::SeqCst), 1);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        drop(guard);
        settled(&curtain);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn incomplete_start_warns_or_rejects_before_app_launch() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::session::Role;
        let f = Fixture::new();
        let curtain = PrivacyCurtain::with_backend(Arc::new(FakeBackend {
            raises: AtomicUsize::new(0),
            monitors: 0,
            last_emergency: Mutex::new(None),
        }));
        for required in [false, true] {
            let s = f.session(f.client(0), Role::Stream);
            let config = Config::parse(&format!(
                "privacy_curtain_mode = blank\nprivacy_curtain_required = {required}\n"
            ))
            .unwrap();
            let result = curtain.before_app(&f.host, &s.launch, &config);
            if required {
                assert!(result.unwrap_err().to_string().contains("Privacy curtain"));
                assert!(s.launch.curtain.lock().unwrap().is_none());
            } else {
                result.unwrap();
                assert!(
                    s.launch
                        .warnings
                        .snapshot()
                        .iter()
                        .any(|w| w.code == "privacy_curtain")
                );
            }
            drop(s);
            settled(&curtain);
            assert!(!curtain.snapshot(true).active);
        }
    }

    #[test]
    fn emergency_dismiss_and_live_toggle_work_safely() {
        let dir = TempDir::new("dismiss");
        let backend = Arc::new(FakeBackend {
            raises: AtomicUsize::new(0),
            monitors: 1,
            last_emergency: Mutex::new(None),
        });
        let curtain = PrivacyCurtain::with_backend(backend.clone());
        let config = Config::parse("privacy_curtain_mode = blank\n").unwrap();
        let _guard = curtain.begin_stream("s1".into(), &config, None, dir.path());

        settled(&curtain);
        // Simulate local emergency callback firing from the curtain thread (handle still in slot).
        let cb = backend.last_emergency.lock().unwrap().clone().unwrap();
        cb();
        settled(&curtain);
        let snap = curtain.snapshot(true);
        assert!(!snap.active);
        assert!(snap.emergency_dismissed);
        assert_eq!(snap.monitors_covered, 0);
        assert!(Journal::read(dir.path()).is_none());

        let snap = curtain.set_mode(PrivacyCurtainMode::Poster, dir.path());
        assert!(snap.active);
        assert_eq!(snap.mode, PrivacyCurtainMode::Poster);
        assert_eq!(snap.monitors_covered, 1);
        assert!(!snap.emergency_dismissed);
        settled(&curtain);
        assert_eq!(
            Journal::read(dir.path()).is_some(),
            !cfg!(target_os = "macos")
        );

        curtain.emergency_dismiss(dir.path());
        settled(&curtain);
        let snap = curtain.snapshot(true);
        assert!(!snap.active);
        assert!(snap.emergency_dismissed);
        assert_eq!(snap.monitors_covered, 0);
        assert!(Journal::read(dir.path()).is_none());
    }

    #[test]
    fn partial_coverage_warns_and_local_dismissal_stops_only_a_requesting_stream() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::session::Role;
        let f = Fixture::new();
        let session = f.session(f.client(0), Role::Stream);
        let other = f.session(f.client(0), Role::Stream);
        let curtain = PrivacyCurtain::with_backend(Arc::new(FakeBackend {
            raises: AtomicUsize::new(0),
            monitors: 2,
            last_emergency: Mutex::new(None),
        }));
        let config = Config::parse("privacy_curtain_mode = blank\n").unwrap();
        let dir = &f.host.directory;
        let _on = curtain
            .begin_stream(session.launch.id.clone(), &config, None, dir)
            .watch(&session, true);
        let _off = curtain
            .begin_stream(other.launch.id.clone(), &Config::default(), None, dir)
            .watch(&other, true);
        settled(&curtain);
        let now = Instant::now();
        curtain.tick_at(&f.host, now);
        assert!(curtain.snapshot(true).coverage_complete);
        if let Some(ActiveCurtain::Fake(fake)) = &mut curtain.lock().handle {
            fake.monitors = 1;
        }
        let snap = curtain.snapshot(true);
        assert_eq!((snap.monitors_covered, snap.monitors_total), (1, 2));
        assert!(!snap.active && !snap.coverage_complete);
        curtain.tick_at(&f.host, now);
        assert!(
            session
                .launch
                .warnings
                .snapshot()
                .iter()
                .any(|w| w.code == "privacy_curtain")
        );
        curtain.set_mode_for(Some(&session.launch.id), PrivacyCurtainMode::Off, dir);
        curtain.tick_at(&f.host, now + Duration::from_secs(4));
        assert!(!session.stopping());
        assert!(session.launch.warnings.snapshot().is_empty());
        curtain.set_mode_for(Some(&session.launch.id), PrivacyCurtainMode::Poster, dir);
        let late = f.session(f.client(0), Role::Stream);
        let _late = curtain
            .begin_stream(late.launch.id.clone(), &Config::default(), None, dir)
            .watch(&late, true);
        settled(&curtain);
        curtain.emergency_dismiss(dir);
        curtain.tick_at(&f.host, now + Duration::from_secs(5));
        curtain.tick_at(&f.host, now + Duration::from_secs(8));
        assert!(session.stopping());
        assert!(session.failure().unwrap().contains("Privacy curtain"));
        for peer in [other, late] {
            assert!(!peer.stopping());
            assert!(peer.launch.warnings.snapshot().is_empty());
        }
    }

    /// Linux and macOS: the stream moved to another display, and the cover for it failed.
    #[test]
    fn a_cover_that_failed_for_a_new_target_is_tried_again() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::session::Role;
        struct FailsOnce(AtomicUsize);
        impl Backend for FailsOnce {
            fn raise(
                &self,
                _: &PrivacyCurtain,
                _: &DesiredCurtain,
                _: Arc<dyn Fn() + Send + Sync>,
                _: &dyn Fn() -> bool,
            ) -> anyhow::Result<ActiveCurtain> {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                anyhow::ensure!(n != 1, "display setup busy");
                Ok(ActiveCurtain::Fake(FakeCurtain {
                    monitors: 1,
                    total: 1,
                    fixed: true,
                    exited: None,
                    on_drop: None,
                }))
            }
        }
        let f = Fixture::new();
        let s = f.session(f.client(0), Role::Stream);
        let backend = Arc::new(FailsOnce(AtomicUsize::new(0)));
        let curtain = PrivacyCurtain::with_backend(backend.clone());
        let config = Config::parse("privacy_curtain_mode = blank\n").unwrap();
        let dir = &f.host.directory;
        let _guard = curtain
            .begin_stream(s.launch.id.clone(), &config, Some("A".into()), dir)
            .watch(&s, true);
        settled(&curtain);
        assert!(curtain.snapshot(true).coverage_complete);

        assert!(curtain.lock().state.retarget(&s.launch.id, "B".into()));
        curtain.enqueue(dir);
        settled(&curtain);
        // The cover for A stays up, but nobody is told that the monitors are covered.
        assert!(curtain.lock().handle.is_some());
        assert!(!curtain.snapshot(true).coverage_complete);

        let now = Instant::now();
        curtain.tick_at(&f.host, now);
        settled(&curtain);
        assert_eq!(backend.0.load(Ordering::SeqCst), 3);
        assert!(curtain.snapshot(true).coverage_complete);
        curtain.tick_at(&f.host, now + Duration::from_secs(4));
        settled(&curtain);
        assert_eq!(backend.0.load(Ordering::SeqCst), 3);
        assert!(!s.stopping());
    }

    #[test]
    fn overlapping_apply_drops_replaced_handle_outside_lock_and_checks_full_key() {
        let dir = TempDir::new("overlap");
        let entered = Arc::new(std::sync::Barrier::new(2));
        let proceed = Arc::new(std::sync::Barrier::new(2));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let dropped_outside_lock = Arc::new(std::sync::atomic::AtomicBool::new(false));
        type CallbackLog = Arc<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>>;
        let inner_slot: Arc<Mutex<Option<Arc<Mutex<Inner>>>>> = Arc::new(Mutex::new(None));
        let callbacks: CallbackLog = Arc::new(Mutex::new(vec![]));

        struct SerializingBackend {
            calls: AtomicUsize,
            entered: Arc<std::sync::Barrier>,
            proceed: Arc<std::sync::Barrier>,
            in_flight: Arc<AtomicUsize>,
            max_in_flight: Arc<AtomicUsize>,
            inner_slot: Arc<Mutex<Option<Arc<Mutex<Inner>>>>>,
            dropped_outside_lock: Arc<std::sync::atomic::AtomicBool>,
            callbacks: CallbackLog,
        }

        impl Backend for SerializingBackend {
            fn raise(
                &self,
                _coordinator: &PrivacyCurtain,
                _desired: &DesiredCurtain,
                on_emergency: Arc<dyn Fn() + Send + Sync>,
                _cancelled: &dyn Fn() -> bool,
            ) -> anyhow::Result<ActiveCurtain> {
                let active = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_in_flight.fetch_max(active, Ordering::SeqCst);
                self.callbacks.lock().unwrap().push(on_emergency);
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Pause the first raise while a second thread changes mode; the worker
                    // guarantees the second raise waits until this one finishes and drops first.
                    self.entered.wait();
                    self.proceed.wait();
                }
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                let inner_arc = self.inner_slot.lock().unwrap().clone().unwrap();
                let flag = Arc::clone(&self.dropped_outside_lock);
                Ok(ActiveCurtain::Fake(FakeCurtain {
                    monitors: (n + 1) as u32,
                    total: (n + 1) as u32,
                    fixed: false,
                    exited: None,
                    on_drop: Some(Box::new(move || {
                        // Must not deadlock / fail try_lock when replaced.
                        let _guard = inner_arc
                            .try_lock()
                            .expect("replaced curtain handle must drop outside self.inner");
                        flag.store(true, Ordering::SeqCst);
                    })),
                }))
            }
        }

        let backend = Arc::new(SerializingBackend {
            calls: AtomicUsize::new(0),
            entered: Arc::clone(&entered),
            proceed: Arc::clone(&proceed),
            in_flight: Arc::clone(&in_flight),
            max_in_flight: Arc::clone(&max_in_flight),
            inner_slot: Arc::clone(&inner_slot),
            dropped_outside_lock: Arc::clone(&dropped_outside_lock),
            callbacks: Arc::clone(&callbacks),
        });
        let curtain = PrivacyCurtain::with_backend(backend);
        *inner_slot.lock().unwrap() = Some(Arc::clone(&curtain.inner));
        let config = Config::parse("privacy_curtain_mode = blank\n").unwrap();

        let c1 = curtain.clone_handle();
        let d1 = dir.path().to_path_buf();
        let cfg1 = config.clone();
        let t1 = std::thread::spawn(move || c1.begin_stream("s1".into(), &cfg1, None, &d1));

        entered.wait();
        // Concurrent live mode toggle while t1 is raising: updates state immediately, then
        // queues the latest request until the first raise completes.
        let c2 = curtain.clone_handle();
        let d2 = dir.path().to_path_buf();
        let t2 = std::thread::spawn(move || c2.set_mode(PrivacyCurtainMode::Poster, &d2));
        // Let t2 enter state update before releasing t1.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while curtain.lock().state.desired().mode != PrivacyCurtainMode::Poster
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        proceed.wait();
        let _g1 = t1.join().unwrap();
        let snap = t2.join().unwrap();
        settled(&curtain);

        assert_eq!(
            max_in_flight.load(Ordering::SeqCst),
            1,
            "at most one curtain raise may execute concurrently"
        );
        assert!(dropped_outside_lock.load(Ordering::SeqCst));
        assert!(snap.active);
        assert_eq!(snap.mode, PrivacyCurtainMode::Poster);

        // A stale emergency callback from the superseded curtain must not clobber the live one.
        let stale_cb = callbacks.lock().unwrap()[0].clone();
        stale_cb();
        assert!(curtain.snapshot(true).active);
        assert!(!curtain.snapshot(true).emergency_dismissed);

        // Stale desired key with a different captured_output must be ignored, not clobber
        // the live curtain.
        let before = curtain.snapshot(true).monitors_covered;
        let stale = DesiredCurtain {
            active: true,
            mode: PrivacyCurtainMode::Blank,
            image_path: None,
            captured_output: Some("\\\\.\\DISPLAY99".into()),
            emergency_dismissed: false,
        };
        assert_ne!(curtain.lock().state.desired(), stale);
        curtain.enqueue(dir.path());
        settled(&curtain);
        assert_eq!(curtain.snapshot(true).monitors_covered, before);
    }

    /// Simulates macOS helper behavior when a physical monitor is plugged in mid-stream and when
    /// the stream ends (without touching real displays):
    /// 1. Monitor plug-in causes the helper to exit cleanly (`exited = true`, not emergency-dismissed),
    ///    immediately dropping covered count to 0; the next tick re-raises for the new monitor layout.
    /// 2. Ending the stream drops the active handle immediately so the real picture always returns.
    #[test]
    fn monitor_plug_in_re_raises_for_new_layout_and_stream_end_restores_picture() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::session::Role;
        use std::sync::atomic::AtomicBool;

        struct PlugInBackend {
            raises: AtomicUsize,
            drops: Arc<AtomicUsize>,
            monitors_now: Mutex<u32>,
            exited_flags: Mutex<Vec<Arc<AtomicBool>>>,
            fail_raises: AtomicBool,
        }

        impl Backend for PlugInBackend {
            fn raise(
                &self,
                _coordinator: &PrivacyCurtain,
                _desired: &DesiredCurtain,
                _on_emergency: Arc<dyn Fn() + Send + Sync>,
                _cancelled: &dyn Fn() -> bool,
            ) -> anyhow::Result<ActiveCurtain> {
                self.raises.fetch_add(1, Ordering::SeqCst);
                anyhow::ensure!(
                    !self.fail_raises.load(Ordering::Acquire),
                    "new monitor could not be covered"
                );
                let count = *self.monitors_now.lock().unwrap();
                let exited = Arc::new(AtomicBool::new(false));
                self.exited_flags.lock().unwrap().push(exited.clone());
                let drops = Arc::clone(&self.drops);
                Ok(ActiveCurtain::Fake(FakeCurtain {
                    monitors: count,
                    total: count,
                    fixed: true,
                    exited: Some(exited),
                    on_drop: Some(Box::new(move || {
                        drops.fetch_add(1, Ordering::SeqCst);
                    })),
                }))
            }
        }

        let f = Fixture::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let backend = Arc::new(PlugInBackend {
            raises: AtomicUsize::new(0),
            drops: Arc::clone(&drops),
            monitors_now: Mutex::new(1),
            exited_flags: Mutex::new(Vec::new()),
            fail_raises: AtomicBool::new(false),
        });
        let curtain = PrivacyCurtain::with_backend(backend.clone());
        let config =
            Config::parse("privacy_curtain_mode = blank\nprivacy_curtain_required = true\n")
                .unwrap();
        let session = f.session(f.client(u32::MAX), Role::Stream);
        let guard = curtain
            .begin_stream(
                session.launch.id.clone(),
                &config,
                Some("display-1".into()),
                &f.host.directory,
            )
            .watch(&session, true);
        settled(&curtain);

        let before = curtain.snapshot(true);
        assert!(before.active && before.coverage_complete);
        assert_eq!((before.monitors_covered, before.monitors_total), (1, 1));

        // A second physical monitor is plugged in: the Mac helper exits cleanly (status 0),
        // dropping its panels without marking an emergency dismiss.
        *backend.monitors_now.lock().unwrap() = 2;
        backend.exited_flags.lock().unwrap()[0].store(true, Ordering::Release);
        let mid = curtain.snapshot(true);
        assert!(!mid.active && !mid.emergency_dismissed);
        assert_eq!(mid.monitors_covered, 0);

        // Next host tick notices `needs_retry()` and re-raises covering both physical monitors.
        let t0 = Instant::now();
        curtain.tick_at(&f.host, t0);
        settled(&curtain);
        assert_eq!(backend.raises.load(Ordering::SeqCst), 2);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        let after = curtain.snapshot(true);
        assert!(after.active && after.coverage_complete);
        assert_eq!((after.monitors_covered, after.monitors_total), (2, 2));
        assert!(!session.stopping());

        // If another layout change cannot be covered for 3 s under required coverage, the stream
        // stops and dropping the stream guard tears down the curtain so the real picture returns.
        backend.fail_raises.store(true, Ordering::Release);
        backend.exited_flags.lock().unwrap()[1].store(true, Ordering::Release);
        curtain.tick_at(&f.host, t0 + Duration::from_secs(2));
        settled(&curtain);
        assert!(!session.stopping());
        curtain.tick_at(&f.host, t0 + Duration::from_secs(6));
        settled(&curtain);
        assert!(session.stopping());

        drop(guard);
        settled(&curtain);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
        let ended = curtain.snapshot(true);
        assert_eq!(ended.mode, PrivacyCurtainMode::Off);
        assert!(!ended.active && ended.monitors_covered == 0);
    }
}
