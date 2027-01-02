//! Host startup loading, running-app shutdown, audio route release, and paused display
//! grace-period reaping.

use super::*;
use crate::library::legacy_cleanup::{
    ExclusiveAppsHandle, open_exclusive_apps_handle, rewrite_exclusive_with_backup,
};

#[cfg(test)]
type AfterAttemptHook = Arc<dyn Fn(usize) + Send + Sync>;

/// A worker must never keep the host alive between attempts.
#[derive(Default)]
pub(super) struct LegacyCleanupRetry {
    host: std::sync::Weak<Host>,
    running: std::sync::atomic::AtomicBool,
    pending_generation: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    policy: Mutex<Option<(Duration, usize)>>,
    #[cfg(test)]
    after_attempt_hook: Mutex<Option<AfterAttemptHook>>,
}

/// RAII guard clearing the host's `legacy_cleanup_retry_running` flag when a
/// retry worker exits, and respawning once if entries arrived during a clean
/// drain OR if `pending_generation` advanced between loop exit and clearing
/// `running` (SeqCst-paired with `bump_legacy_cleanup_pending_generation`).
struct LegacyCleanupRetryGuard {
    host: std::sync::Weak<Host>,
    seen_generation: u64,
    interval: Duration,
    max_attempts: usize,
    recheck_on_drop: bool,
}

/// A Mac's programs stay on the output they had, which the stream only mutes. Unmuting it costs a
/// paused game nothing, and somebody at the Mac hears it again.
fn holds_sink_while_paused(config: &butterpollo_config::config::Config) -> bool {
    config.boolean("hold_sink_while_paused", !cfg!(target_os = "macos"))
}

impl Drop for LegacyCleanupRetryGuard {
    fn drop(&mut self) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        host.legacy_cleanup_retry
            .running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        if self.recheck_on_drop || host.legacy_cleanup_generation() != self.seen_generation {
            host.ensure_legacy_cleanup_retry_with(self.interval, self.max_attempts);
        }
    }
}

/// How long the audio route may hold while the game closes, counted from the
/// stop's call; main's passed deadline can make it shorter. Past it the route
/// goes back even if the game ignores close.
pub(super) const AUDIO_RELEASE_WAIT: Duration = Duration::from_secs(6);

/// A client's display lease and when it last stopped being streamed.
pub type RetainedDisplay = (Arc<crate::display_session::Ready>, Option<Instant>);

/// The display a stream launch resumes: only this client's own retained
/// display, and only in the mode it asks for. Reuse leaves the entry (and the
/// display) untouched; a retained display in another mode is removed and
/// handed back so the caller drops it, restoring Windows, outside the lock.
pub fn take_retained<L: Clone>(
    displays: &mut BTreeMap<String, (L, Option<Instant>)>,
    client: &str,
    matches: impl FnOnce(&L) -> bool,
) -> Result<L, Option<L>> {
    match displays.get(client) {
        Some((lease, _)) if matches(lease) => Ok(lease.clone()),
        Some(_) => Err(displays.remove(client).map(|(lease, _)| lease)),
        None => Err(None),
    }
}

/// Why the running app is stopped, and the client that asked: each stop logs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppStop<'a> {
    /// A client's `/cancel`, Moonlight's Quit.
    Cancel(&'a str),
    /// A client's launch with the Terminate control.
    Terminate(&'a str),
    /// WebRTC's stop-host-session or switch-session.
    WebRtc(&'a str),
    /// Close game from the session controls.
    CloseGame(&'a str),
    /// A client's launch of another app (confirmed, when the host asks).
    Replaced(&'a str),
    /// Close in the web UI.
    WebUi,
    /// Quit app in the tray.
    Tray,
    /// The app exited by itself.
    Exited,
    /// Every stream disconnected while `terminate-on-pause` is enabled.
    Paused,
    /// A stream teardown wedged past its bound and was reaped by the
    /// session tick; the app it streamed is stopped so the session settles.
    TeardownWedged,
    /// The deferred app failed to start.
    LaunchFailed,
    /// Its device came back by itself, and another Windows account signed in.
    OtherAccount,
    /// The host shuts down; `deadline` is the end of its stop wait, less the
    /// margin main keeps for the route to go back.
    Shutdown { deadline: Instant },
    #[cfg(any(test, feature = "test-support"))]
    Test,
}
impl<'a> AppStop<'a> {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Cancel(_) => "cancel",
            Self::Terminate(_) => "terminate",
            Self::WebRtc(_) => "webrtc",
            Self::CloseGame(_) => "close game",
            Self::Replaced(_) => "replaced",
            Self::WebUi => "web ui",
            Self::Tray => "tray",
            Self::Exited => "exited",
            Self::Paused => "paused",
            Self::TeardownWedged => "wedged stream teardown",
            Self::LaunchFailed => "launch failed",
            Self::OtherAccount => "another Windows account signed in",
            Self::Shutdown { .. } => "shutdown",
            #[cfg(any(test, feature = "test-support"))]
            Self::Test => "test",
        }
    }
    /// The uuid of the client that asked, as the app's owner is.
    pub fn client(self) -> Option<&'a str> {
        match self {
            Self::Cancel(client)
            | Self::Terminate(client)
            | Self::WebRtc(client)
            | Self::CloseGame(client)
            | Self::Replaced(client) => Some(client),
            _ => None,
        }
    }
}

/// Drops `displays` first so Windows restores display topology (e.g. turning
/// HDMI monitors back on after Exclusive mode) before releasing `audio`.
pub(crate) fn drop_displays_then_audio<D, A>(
    take_displays: impl FnOnce() -> D,
    take_audio: impl FnOnce() -> A,
) {
    let displays = take_displays();
    drop(displays);
    let audio = take_audio();
    drop(audio);
}

/// The fields that say which launch a running app is: the app, its owning
/// client and the per-launch generation. A new launch of even the same app
/// by the same client gets a fresh generation, so equality means "the same
/// app slot, untouched".
pub(crate) type AppIdentity = (u32, String, String);

pub(crate) fn app_identity(app: &crate::process::RunningApp) -> AppIdentity {
    (app.id, app.owner.clone(), app.generation.clone())
}

/// Which running app a stop may end: any, or exactly the one identified when
/// the stop was decided (a reaped wedged teardown must not stop a new
/// launch's game that replaced it while the stop settled).
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum ExpectedApp {
    Any,
    Identity(Option<AppIdentity>),
}

impl Host {
    pub fn stop_app(&self, why: AppStop<'_>) {
        self.stop_app_expected(why, ExpectedApp::Any);
    }

    /// Host-shutdown app handling called by `server.rs`. On a normal shutdown this ends co-op
    /// and stops the running app; on an intentional Windows user switch (`user_switch`) it
    /// detaches the running app so the user's game, unsaved work, and journaled `game_settings`
    /// swap stay alive in their disconnected Windows session without running undo commands.
    pub fn stop_app_for_shutdown(&self, deadline: Instant) {
        if self.user_switch.is_switching() {
            if let Some(mut app) = self.current_app.lock().unwrap().take() {
                app.detach_for_user_switch();
                drop(app);
            }
            self.notes.end_launch();
            self.curtain.end_app();
            return;
        }
        self.nucleus.end_all();
        self.stop_app(AppStop::Shutdown { deadline });
    }

    /// [`stop_app`] that only ends the app still identified by `expected`:
    /// checked before anything is torn down, and rechecked where the app is
    /// taken, after the settle and party-audio teardown that precede it.
    /// Returns whether the stop went ahead.
    pub(crate) fn stop_app_if(&self, why: AppStop<'_>, expected: Option<AppIdentity>) -> bool {
        self.stop_app_expected(why, ExpectedApp::Identity(expected))
    }

    fn stop_app_expected(&self, why: AppStop<'_>, expected: ExpectedApp) -> bool {
        // A guarded stop whose app has already been replaced must not reach
        // the settle, party-audio teardown or session teardown below: those
        // belong to the new launch. Peek first; the take below rechecks.
        if let ExpectedApp::Identity(want) = &expected {
            let current = self.current_app.lock().unwrap().as_ref().map(app_identity);
            if current.as_ref() != want.as_ref() {
                tracing::warn!(
                    reason = why.reason(),
                    "the running app changed before it could be stopped; leaving the new app alone"
                );
                return false;
            }
        }
        if matches!(why, AppStop::Shutdown { .. } | AppStop::OtherAccount) {
            crate::quick_suspend::switch::close(self, why);
        }
        // Shutdown's whole stop runs under main's wait: the audio route may hold
        // only the earlier of its own wait and the deadline main passed, which
        // already leaves main's margin for the route to go back.
        let audio_deadline = match why {
            AppStop::Shutdown { deadline } => {
                Some((Instant::now() + AUDIO_RELEASE_WAIT).min(deadline))
            }
            _ => None,
        };
        // A game moved by Continue here whose new device's stream has arrived saves its settings
        // files for that device, also when it closes before the next housekeeping tick settles
        // the move. Callers that end the streams first settle before they do: a stopped stream
        // no longer counts as arrived.
        self.settle_move();
        self.party_audio.teardown(&self.directory);
        let teardown = self.session_teardown(crate::session_control::Scope::Game);
        // Stopping the app waits for it to exit, up to its exit timeout and
        // undo commands: never under the lock every serverinfo request takes.
        // A guarded stop rechecks the app it meant to stop here, after the
        // settle above: a new launch may have replaced it meanwhile, and
        // stopping that game would kill the new launch's game.
        let mut app = {
            let mut slot = self.current_app.lock().unwrap();
            let mismatch = match &expected {
                ExpectedApp::Any => false,
                ExpectedApp::Identity(want) => {
                    want.as_ref() != slot.as_ref().map(app_identity).as_ref()
                }
            };
            let taken = (!mismatch).then(|| slot.take()).flatten();
            drop(slot);
            if mismatch {
                tracing::warn!(
                    reason = why.reason(),
                    "the running app changed before it could be stopped; leaving the new app alone"
                );
                drop(teardown);
                self.device_guests.wake_sweeper();
                return false;
            }
            taken
        };
        if app.is_some() {
            self.sessions.lock().unwrap().retire_game();
        }
        // The launcher watch and launch curtain are over with the app they watched:
        // clear them here rather than waiting for a tick to notice the app slot is
        // empty, which on a resting host never comes.
        self.notes.end_launch();
        self.curtain.end_app();
        // At shutdown the wait runs under a budget. The display layout goes
        // back before the game is asked to close; its audio route stays until
        // its processes have stopped (before its undo commands), or until its
        // part of the wait runs out, for a game that ignores close.
        if let Some(deadline) = audio_deadline {
            let displays = std::mem::take(&mut *self.app_display.lock().unwrap());
            drop(displays);
            if let Some(mut running) = app.take() {
                let (stopped, stopped_rx) = std::sync::mpsc::channel();
                running.notify_when_processes_stop(stopped);
                std::thread::scope(|scope| {
                    scope.spawn(move || self.release_audio_by(stopped_rx, deadline));
                    self.end_app(Some(running), why);
                    drop_displays_then_audio(
                        || std::mem::take(&mut *self.app_display.lock().unwrap()),
                        || self.app_audio.lock().unwrap().take(),
                    );
                });
            } else {
                let audio = self.app_audio.lock().unwrap().take();
                drop(audio);
                self.end_app(None, why);
            }
            drop(teardown);
            self.device_guests.wake_sweeper();
            return true;
        }
        self.end_app(app, why);
        let failed = why == AppStop::LaunchFailed;
        let keeps_sound = crate::quick_suspend::switch::keeps_sound(self, failed);
        drop_displays_then_audio(
            || std::mem::take(&mut *self.app_display.lock().unwrap()),
            || {
                let mut route = self.app_audio.lock().unwrap();
                if keeps_sound { None } else { route.take() }
            },
        );
        drop(teardown);
        crate::quick_suspend::switch::restore(self, failed);
        self.device_guests.wake_sweeper();
        true
    }

    /// Releases the app's audio route once its processes have stopped, or at
    /// `deadline` when the game ignores close, whichever comes first. Only the
    /// deadline warns: a normal close releases by its notice.
    pub(super) fn release_audio_by(
        &self,
        stopped: std::sync::mpsc::Receiver<()>,
        deadline: Instant,
    ) {
        let timed_out = matches!(
            stopped.recv_timeout(deadline.saturating_duration_since(Instant::now())),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        let audio = self.app_audio.lock().unwrap().take();
        if timed_out && audio.is_some() {
            tracing::warn!(
                "the game's processes had not stopped when the shutdown's audio wait ran out; releasing its audio route"
            );
        }
        drop(audio);
    }

    /// Whether any retained stream display or remote monitor still needs teardown.
    pub fn has_displays_to_release(&self) -> bool {
        !self
            .app_display
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
            || !self
                .monitors
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
            || !self.monitors_creating.is_empty()
            || self.monitors_ending.any()
    }

    /// Releases retained stream displays and remote monitors outside locks so
    /// physical monitors restore and virtual displays unplug before Windows
    /// tears down the desktop session.
    pub fn release_displays_for_shutdown(self: &Arc<Self>) {
        let displays = std::mem::take(
            &mut *self
                .app_display
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        drop(displays);
        crate::remote_display::disconnect(self, None);
        // Windows may stop the audio service as soon as WM_ENDSESSION returns.
        // Give back the speakers after waking the monitors, before waiting for
        // scale changes or a game which may ignore its close request.
        #[cfg(windows)]
        {
            let audio = self.app_audio.lock().unwrap().take();
            drop(audio);
        }
        // Also what a stream that just ended still does: Windows would keep the scales as they are.
        #[cfg(windows)]
        butterpollo_win_display::display_recovery::join_pending_restore();
        // macOS removes a virtual display some time after its last user let go, and one the host
        // leaves behind stays until the next wake.
        #[cfg(target_os = "macos")]
        if !butterpollo_win_display::display::shutdown_virtual_displays() {
            tracing::warn!(
                "a virtual display was not removed in time; macOS removes it when the screen next turns on"
            );
        }
    }

    /// Stops `app`, taken out of `current_app`: logs why, waits for it to
    /// exit and raises app.stopped. Never under the `current_app` lock.
    pub fn end_app(&self, mut app: Option<crate::process::RunningApp>, why: AppStop<'_>) {
        let mut stopped = None;
        if let Some(app) = app.as_mut() {
            if why == AppStop::Exited {
                // Natural exit of a launcher/wrapper (e.g. MoonDeckStream.exe after --no-quit-after)
                // must not kill externally launched games observed in `foreign` (issue #197).
                app.leave_foreign_running();
            }
            tracing::info!(
                reason = why.reason(),
                by = why.client(),
                app = %app.name,
                app_id = app.id,
                owner = %app.owner,
                "stopping the application"
            );
            // A placeholder that never started raised no app.started.
            stopped = app.started_event();
        }
        // Its game-only audio goes back while the game still runs, and is not
        // routed again until it stopped.
        let closing = app
            .as_ref()
            .and_then(|app| crate::stream::put_back(&self.directory, || app.game_pids()));
        drop(app);
        drop(closing);
        if let Some((id, name, owner)) = stopped {
            self.webhook(
                "app.stopped",
                json!({
                    "app": {"id": id, "name": name},
                    "device": self.webhook_device(&owner),
                    "reason": why.reason(),
                    "by": self.webhook_device(why.client().unwrap_or("")),
                }),
            );
        }
    }

    pub fn reap_paused_display(&self) {
        self.settle_move();
        // Release expired displays FIRST so monitors power back on (e.g. HDMI
        // audio endpoints begin re-enumerating) before audio defaults restore.
        self.reap_expired_displays();
        self.reap_idle_audio();
    }

    fn reap_idle_audio(&self) {
        self.reap_idle_audio_at(Instant::now());
    }

    pub(super) fn reap_idle_audio_at(&self, now: Instant) {
        // With `hold_sink_while_paused` (on by default, nightjar#7) a game left
        // running keeps the virtual speakers as the default until a device
        // returns, somebody uses the PC itself, End session or the game stops,
        // avoiding Windows endpoint churn across reconnects and keeping PC
        // speakers silent while nobody is there.
        // When not held, wait out `dd_config_revert_delay` before tearing down
        // so a rapid disconnect/reconnect reuses the active route in <1 ms.
        // Desktop never stops, so it holds them only for a program that plays
        // (`desktop_sound`).
        let (hold, revert_delay) = {
            let config = self.config.read().unwrap();
            (
                holds_sink_while_paused(&config),
                config.dd_config_revert_delay(),
            )
        };
        let app = self.current_app.lock().unwrap();
        let held_for_app = hold && app.is_some();
        let on_desktop = app.as_ref().is_some_and(|app| app.is_desktop());
        drop(app);
        let (idle, active) = {
            let audio = self.app_audio.lock().unwrap();
            let mut idle_since = self.app_audio_idle_since.lock().unwrap();
            let idle = match audio.as_ref() {
                Some(route) if Arc::strong_count(route) == 1 => {
                    let started = match idle_since.as_ref() {
                        Some((prev, since))
                            if prev.strong_count() > 0
                                && std::ptr::eq(prev.as_ptr(), Arc::as_ptr(route)) =>
                        {
                            *since
                        }
                        _ => {
                            *idle_since = Some((Arc::downgrade(route), now));
                            now
                        }
                    };
                    let idle = now.saturating_duration_since(started);
                    Some((Arc::downgrade(route), idle))
                }
                _ => {
                    *idle_since = None;
                    None
                }
            };
            (idle, audio.is_some())
        };
        let mut sound = self.desktop_sound.lock().unwrap();
        // A watch's thread is joined as it drops: outside the lock.
        let Some((idle_route, idle)) = idle else {
            let ended = std::mem::take(&mut *sound);
            if active {
                sound.slept = ended.slept;
            }
            drop(sound);
            drop(ended);
            return;
        };
        if held_for_app
            && let Some(reason) = sound.release_reason(&*self.lost_connections.pc(), now)
        {
            tracing::info!(reason, "the PC gets its own speakers back");
        } else {
            let held = held_for_app && (!on_desktop || sound.holds(now, idle, revert_delay));
            if held || idle < revert_delay {
                return;
            }
        }
        let ended = std::mem::take(&mut *sound);
        drop(sound);
        drop(ended);
        let audio = {
            let mut audio = self.app_audio.lock().unwrap();
            // A stream may have taken it since.
            if audio.as_ref().is_some_and(|route| {
                Arc::strong_count(route) == 1
                    && std::ptr::eq(idle_route.as_ptr(), Arc::as_ptr(route))
            }) {
                *self.app_audio_idle_since.lock().unwrap() = None;
                audio.take()
            } else {
                None
            }
        };
        drop(audio);
    }

    /// Looks which programs play on the virtual speakers after a disconnect from Desktop, for the
    /// next [`Self::reap_paused_display`] (`desktop_sound`). It asks Windows, so housekeeping calls
    /// it before it takes `launch_transition`, and no lock is held meanwhile.
    pub fn listen_after_desktop(&self) {
        self.listen_after_desktop_at(
            Instant::now(),
            butterpollo_win_io::audio_app_route::players_on,
        );
    }

    /// `players` reads which programs have their sound open on a device.
    pub(super) fn listen_after_desktop_at(
        &self,
        now: Instant,
        players: impl FnOnce(&str) -> Result<Vec<butterpollo_win_io::audio_app_route::Player>>,
    ) {
        let delay = {
            let config = self.config.read().unwrap();
            if !holds_sink_while_paused(&config) {
                return;
            }
            config.dd_config_revert_delay()
        };
        if !self
            .current_app
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|app| app.is_desktop())
        {
            return;
        }
        // Only `reap_idle_audio` says since when they are idle: speakers a launch has just taken
        // have no stream yet either.
        let left = {
            let audio = self.app_audio.lock().unwrap();
            let idle_since = self.app_audio_idle_since.lock().unwrap();
            match (audio.as_ref(), idle_since.as_ref()) {
                (Some(route), Some((idle, since)))
                    if Arc::strong_count(route) == 1
                        && std::ptr::eq(idle.as_ptr(), Arc::as_ptr(route)) =>
                {
                    Some((route.sink.clone(), *since, idle.clone()))
                }
                _ => None,
            }
        };
        let Some((sink, since, _idle)) = left else {
            return;
        };
        if !self.desktop_sound.lock().unwrap().due(now) {
            return;
        }
        // Nothing is known to play on a device that cannot be read, such as one that is gone.
        let players = players(&sink).unwrap_or_else(|error| {
            tracing::debug!(error = %format!("{error:#}"), "could not read what plays on the virtual speakers");
            vec![]
        });
        #[cfg(windows)]
        let players = {
            let mut players = players;
            if let Some(route) = _idle.upgrade() {
                route.exclude_voice(&mut players);
            }
            players
        };
        self.desktop_sound.lock().unwrap().note(
            now,
            now.saturating_duration_since(since),
            delay,
            &players,
        );
    }

    fn reap_expired_displays(&self) {
        self.follow_lost_connections(Instant::now());
        // A stream that moved to another device, which runs now, gives its display up at once.
        let moved = self.moves.displays_to_release();
        {
            let mut displays = self.app_display.lock().unwrap();
            if displays.is_empty() {
                return;
            }
            let mut any_paused = false;
            for (lease, paused) in displays.values_mut() {
                if Arc::strong_count(lease) > 1 {
                    *paused = None;
                } else {
                    any_paused = true;
                }
            }
            if !any_paused && moved.is_empty() {
                return;
            }
        }
        let config = self.config_snapshot();
        // A press waiting for its stream keeps the displays it displaced; their grace starts
        // over if it fails.
        let held = self.moves.displays_held();
        // A game Quick Suspend paused keeps its displays and session for the
        // paused-display timeout, as `keep_while_paused` does, so it stays
        // paused until it is resumed, a stream of it starts or it is closed.
        let suspended = self.quick_suspend.suspended();
        let expired: Vec<String> = {
            let mut displays = self.app_display.lock().unwrap();
            let mut expired = vec![];
            for (owner, (lease, paused)) in displays.iter_mut() {
                if Arc::strong_count(lease) > 1 || (held.contains(owner) && !moved.contains(owner))
                {
                    *paused = None;
                } else if moved.contains(owner)
                    || lease.kept_for(&config, suspended).is_some_and(|delay| {
                        paused.get_or_insert_with(Instant::now).elapsed() >= delay
                    })
                {
                    expired.push(owner.clone());
                }
            }
            expired
        };
        if expired.is_empty() {
            return;
        }
        self.moves.released(&expired);
        // The grace period ran out: the session ends as End session does,
        // while the display is still held so the state shows the suspension.
        let teardown = self.session_teardown(crate::session_control::Scope::Displays(&expired));
        let released: Vec<_> = {
            let mut displays = self.app_display.lock().unwrap();
            let mut released = vec![];
            for owner in &expired {
                // A stream that took the display back in the meantime keeps it.
                if displays
                    .get(owner)
                    .is_some_and(|(lease, _)| Arc::strong_count(lease) == 1)
                {
                    released.extend(displays.remove(owner));
                }
            }
            released
        };
        // Display leases restore Windows settings; do that outside the lock.
        drop(released);
        drop(teardown);
    }

    pub fn load(directory: PathBuf, assets: PathBuf, port: Option<u16>) -> Result<Shared> {
        std::fs::create_dir_all(&directory)?;
        let config_path = directory.join("sunshine.conf");
        // Before the first save. A restore keeps the names this PC's settings give the files.
        if let Ok(config) = Config::load(&config_path) {
            ProfileFiles::new(&config, &directory).keep_private(&directory);
        }
        // A restore the console staged applies before anything is read
        // (docs/configuration.md, "Settings backup and restore").
        let restored = crate::settings_backup::apply_staged(&directory);
        let warnings = Warnings::default();
        crate::host_warnings::restore(&directory, &warnings);
        // An ordinary restart must keep the last outcome, even if the configuration cannot load.
        match restored {
            Ok(true) => crate::host_warnings::withdraw(&directory, &warnings, "settings_restore"),
            Ok(false) => {}
            Err(message) => {
                crate::host_warnings::notice(&directory, &warnings, "settings_restore", &message);
            }
        }
        let (mut config, retired) = Config::load_retiring(&config_path)?;
        if let Some(warning) = butterpollo_config::config::retired_warning(&retired) {
            // Written back, so the file no longer has them; the notice is saved
            // until the console dismisses it. A file that cannot be written
            // keeps the old values and warns again on the next start.
            if let Err(error) = butterpollo_session::state::atomic_write(
                &config_path,
                Config::load(&config_path)?.text().as_bytes(),
            ) {
                tracing::warn!(error = %format!("{error:#}"), "the replaced settings could not be saved");
            }
            crate::host_warnings::notice(&directory, &warnings, "settings_retired", &warning);
        }
        match butterpollo_session::webhook::migrate_from_config(&mut config, &directory) {
            Ok(true) => {
                if let Err(error) =
                    butterpollo_session::state::atomic_write(&config_path, config.text().as_bytes())
                {
                    tracing::warn!(error = %format!("{error:#}"), "migrated webhook secrets could not be saved back to config");
                }
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "webhook secrets could not be migrated");
            }
        }
        if let Err(error) = crate::wake_relay::migrate(&directory) {
            tracing::warn!(error = %format!("{error:#}"), "wake-relay.json could not be migrated");
        }
        if let Some(warning) = butterpollo_win_io::limiter::take_stale_nvidia(&directory) {
            crate::host_warnings::notice(&directory, &warnings, "nvidia_limiter_retired", &warning);
        }
        if let Some(port) = port {
            config.values.insert("port".into(), port.to_string());
        }
        config.ports()?;
        let files = ProfileFiles::new(&config, &directory);
        // Again, for settings that could not be read before the restore.
        files.keep_private(&directory);
        let ProfileFiles {
            paired: paired_path,
            credentials: credentials_path,
            apps: apps_path,
            aliases: aliases_path,
            certificate,
            key,
        } = files;
        let aliases = butterpollo_session::state::load_json(&aliases_path, json!({"root":{}}))?;
        let mut paired = PairedState::load(&paired_path)?;
        // Vibepollo keeps the shared virtual display's GUID in
        // vibeshine_state.json; reuse it so Windows keeps that display's
        // settings.
        if paired.document["root"]["shared_virtual_display_guid"]
            .as_str()
            .is_none()
            && let Some(id) = aliases["root"]["shared_virtual_display_guid"]
                .as_str()
                .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        {
            paired.document["root"]["shared_virtual_display_guid"] = id.into();
        }
        // Once per host: an "extended" device layout from before the marker that names what
        // a stream's layout replaced is either one a stream learned (2.4.1 to 2.5.9) or a
        // pick made in Devices before 3.0.0, which look the same. A host that asks for the
        // primary wins over it, as the stream was after the main screen (issue #33);
        // otherwise it stays, learned over the host's layout, so the device follows that
        // layout until you change it and an app that asks for the primary still gets it. The
        // console names the devices that changed.
        if paired.document["root"]["legacy_extended_layout_migrated"].as_bool() != Some(true) {
            let host_layout = crate::display_session::legacy_host_layout(&config);
            let changed = crate::display_session::migrate_legacy_extended_layouts(
                &mut paired.clients,
                host_layout,
            );
            paired.document["root"]["legacy_extended_layout_migrated"] = true.into();
            if !changed.is_empty() {
                crate::host_warnings::notice(
                    &directory,
                    &warnings,
                    "display_layout_learned",
                    &crate::display_session::legacy_layout_notice(&changed, host_layout),
                );
            }
        }
        // Profiles migrated by earlier releases stamped `LEARNED_OVER = "exclusive"`
        // onto legacy `"extended"` entries instead of clearing them (#216). Clear
        // those stale non-user entries once when the host uses `"exclusive"` so
        // physical monitors turn off cleanly.
        if paired.document["root"]["legacy_exclusive_extended_cleared"].as_bool() != Some(true) {
            let host_layout = crate::display_session::legacy_host_layout(&config);
            let mut cleared = Vec::new();
            if host_layout == "exclusive" {
                for client in &mut paired.clients {
                    let layout = client
                        .extra
                        .get("virtual_display_layout")
                        .and_then(serde_json::Value::as_str);
                    let over = client
                        .extra
                        .get(crate::display_session::LEARNED_OVER)
                        .and_then(serde_json::Value::as_str);
                    let chosen = client
                        .extra
                        .get(crate::display_session::SET_BY_USER)
                        .and_then(serde_json::Value::as_bool)
                        == Some(true);
                    if layout == Some("extended") && over == Some("exclusive") && !chosen {
                        client.extra.remove("virtual_display_layout");
                        client.extra.remove(crate::display_session::LEARNED_OVER);
                        cleared.push(client.name.clone());
                    }
                }
            }
            paired.document["root"]["legacy_exclusive_extended_cleared"] = true.into();
            if !cleared.is_empty() {
                crate::host_warnings::notice(
                    &directory,
                    &warnings,
                    "display_layout_learned",
                    &crate::display_session::legacy_layout_notice(&cleared, host_layout),
                );
            }
        }
        // Once per host: your own devices follow Keyboard and Mouse for USB, except where USB
        // was on and you had chosen who may use it.
        if paired.keep_usb_answers(config.usb_forwarding()) {
            tracing::info!(
                was_on = config.usb_forwarding(),
                "USB devices: every pairing keeps what it had"
            );
        }
        paired.save(&paired_path)?;
        let identity = Identity::load(&certificate, &key)?;
        let console =
            butterpollo_crypto::crypto::ConsoleCertificate::load(&directory.join("credentials"))?;
        let initial_apps_stamp = file_stamp(&apps_path);
        let mut app_document = load_library(
            &apps_path,
            // Vibepollo's default library.
            json!({"env":{},"apps":[
                {"name":"Desktop","image-path":"desktop.png","allow-client-commands":false},
                {"name":"Steam Big Picture","prep-cmd":[{"do":"","undo":"steam://close/bigpicture","elevated":false}],
                 "detached":["steam://open/bigpicture"],"image-path":"steam.png"}
            ]}),
        )?;
        let legacy_migration = crate::library::legacy_cleanup::migrate_startup(
            &directory,
            &apps_path,
            &mut app_document,
            normalize_library,
        );
        // Revalidate and merge latest `apps.json` through one exclusive handle
        // before committing, and remove legacy `neural.json` via its open handle
        // ONLY after `apps.json` has been durably written.
        let apps_stamp = legacy_migration
            .commit(&mut app_document)?
            .unwrap_or(initial_apps_stamp);
        let pending_legacy_cleanup = crate::library::legacy_cleanup::has_pending(&app_document);
        let mut apps: Vec<App> =
            serde_json::from_value(app_document.get("apps").cloned().unwrap_or(json!([])))?;
        // A reset may have completed while the library was being prepared.
        // Load the account and its sessions together before saving any aliases.
        let guard = Credentials::lock(&credentials_path)?;
        let credentials = Credentials::load(&credentials_path)?;
        let credentials_stamp = file_stamp(&credentials_path);
        let mut aliases = butterpollo_session::state::load_json(&aliases_path, json!({"root":{}}))?;
        butterpollo_session::catalog::assign(
            &mut apps,
            &mut aliases,
            assets.parent().unwrap_or(&assets),
        )?;
        crate::host_warnings::network_covers(&warnings, &apps);
        butterpollo_session::state::write_json(&aliases_path, &aliases)?;
        drop(guard);
        let web_sessions = web_sessions::load(
            &aliases,
            credentials
                .as_ref()
                .map(|c| c.username.as_str())
                .unwrap_or(""),
        );
        let session = crate::session_control::Control::new(&directory);
        let encoder_starts = super::encoder_starts::EncoderStarts::new(directory.clone());
        let session_return = crate::session_return::Returns::new(&directory);
        let session_history = crate::session_history::History::load(&directory);
        let stream_tips = crate::stream_tips::StreamTips::load(&directory);
        let steam_account = crate::steam_account::Keeper::load(&directory);
        let hub = crate::hub_store::HubStore::load(&directory, &warnings);
        let work_access = butterpollo_session::workstation::access::AccessStore::new(&directory);
        if let Err(error) = butterpollo_win_io::audio_party_route::recover(&directory) {
            tracing::warn!(%error, "party-audio startup speaker recovery failed");
        }
        #[cfg(windows)]
        butterpollo_win_io::workstation::session_rate::recover(&directory);
        if let Some(journal) = butterpollo_session::steam_big_picture::Journal::read(&directory) {
            let _ = butterpollo_session::steam_big_picture::Journal::clear(&directory);
            let steam_running = crate::process::steam_runs();
            match butterpollo_session::steam_big_picture::State::on_startup_recovery(
                true,
                steam_running,
            ) {
                butterpollo_session::steam_big_picture::Action::Close => {
                    tracing::info!(
                        app_id = journal.app_id,
                        "recovering from crash during stream-scoped Steam Big Picture; closing Big Picture"
                    );
                    if let Ok(env) = butterpollo_win_io::process::user_environment()
                        && let Err(error) = butterpollo_win_io::process::Process::shell_detached(
                            butterpollo_session::steam_big_picture::CLOSE_URI,
                            None,
                            false,
                            &env,
                        )
                    {
                        tracing::warn!(%error, "crash-recovery Steam Big Picture close failed");
                    }
                }
                butterpollo_session::steam_big_picture::Action::SkipSteamNotRunning => {
                    tracing::info!(
                        app_id = journal.app_id,
                        "cleared stale Steam Big Picture journal; Steam is not running"
                    );
                }
                _ => {}
            }
        }
        crate::privacy_curtain::PrivacyCurtain::recover_on_startup(&directory);
        let maintain_wake = Arc::new(tokio::sync::Notify::new());
        let device_guests = crate::multiclient::DeviceGuests::default();
        // A launch or a stream that starts ends the maintenance loop's idle wait and wakes the
        // parked guest sweeper thread.
        let page_changes = Arc::new([const { std::sync::atomic::AtomicU64::new(0) }; 8]);
        let sessions = Sessions::default().with_waker({
            let events = page_changes.clone();
            let wake = maintain_wake.clone();
            let guest_wake = device_guests.sweeper_waker();
            move || {
                wake.notify_one();
                guest_wake();
                events[rubylight_protocol::native::record::resource::SESSION as usize]
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
            }
        });
        let webhooks = crate::webhooks::Webhooks::new(crate::webhooks::Policy::DEFAULT)?;
        let hooks = Arc::new(crate::hooks::Hooks::new(directory.clone()));
        let host = Arc::new_cyclic(|weak| Self {
            #[cfg(any(test, feature = "test-support"))]
            reconnect_fixture: std::sync::OnceLock::new(),
            #[cfg(any(test, feature = "test-support"))]
            teardown_wait: Mutex::new(None),
            directory,
            config_path,
            private_networks_error: Mutex::new(None),
            paired_path,
            credentials_path,
            apps_path,
            aliases_path,
            aliases: Mutex::new(aliases),
            started_config: config.clone(),
            config: RwLock::new(config),
            config_snapshot: Mutex::new(None),
            config_version: Default::default(),
            config_save: Mutex::new(()),
            port_override: port,
            native_play_port: Default::default(),
            page_changes,
            identity,
            console,
            paired: RwLock::new(paired),
            access_cleanup: Mutex::new(()),
            keyframe_loss_epochs: Default::default(),
            audio_memory: Default::default(),
            credentials: RwLock::new(credentials),
            credentials_stamp: Mutex::new(credentials_stamp),
            app_document: RwLock::new(app_document),
            apps: RwLock::new(apps),
            apps_stamp: Mutex::new(apps_stamp),
            legacy_cleanup_retry: LegacyCleanupRetry {
                host: weak.clone(),
                ..Default::default()
            },
            sessions: Mutex::new(sessions),
            controller_sessions: Default::default(),
            hardware_metrics: Mutex::new(None),
            pake_sessions: Mutex::new(crate::pairing::pake::PakeStore::default()),
            pins: Mutex::new(BTreeMap::new()),
            approvals: Default::default(),
            webrtc_clients_epoch: Arc::new(tokio::sync::watch::channel(0).0),
            webrtc_links: Default::default(),
            guest_net: Default::default(),
            webrtc_service: Mutex::new(None),
            invites: Default::default(),
            otp: Mutex::new(OneTimePins::default()),
            web_sessions: Mutex::new(web_sessions),
            rotated_web_sessions: Mutex::new(HashMap::new()),
            stop: std::sync::atomic::AtomicBool::new(false),
            restart: std::sync::atomic::AtomicBool::new(false),
            stop_reason: Mutex::new(None),
            maintain_wake,
            codecs: std::sync::atomic::AtomicU32::new(0),
            encoder_probe_error: Mutex::new(None),
            encoder_mb_rates: Default::default(),
            packed_modes: std::sync::atomic::AtomicU8::new(0),
            nvidia_enhancements: std::sync::atomic::AtomicU8::new(0),
            vdisplay_hardware_cursor: std::sync::atomic::AtomicBool::new(false),
            vdisplay_second_size: std::sync::atomic::AtomicBool::new(false),
            offers_gf16: std::sync::atomic::AtomicBool::new(false),
            nvidia_enhancement_errors: Mutex::new(Vec::new()),
            packed_publish: Mutex::new(()),
            packed_probe_pending: std::sync::atomic::AtomicU8::new(0),
            packed_session_waits: std::sync::atomic::AtomicU8::new(0),
            packed_failures: Default::default(),
            packed_requested: Default::default(),
            packed_codec_missing: std::sync::atomic::AtomicU8::new(0),
            pyrowave_gate: codec_probe::new_pyrowave_gate(),
            pyrowave_retrying: Default::default(),
            pyrowave_crashes: Default::default(),
            packed_reprobing: std::sync::atomic::AtomicBool::new(false),
            optional_probe: Mutex::new(()),
            #[cfg(windows)]
            display_codecs: Default::default(),
            focus_support: Mutex::new(std::array::from_fn(|_| {
                butterpollo_media_policy::encoder_focus::Support::NotProbed
            })),
            probing_codecs: std::sync::atomic::AtomicBool::new(true),
            codec_probe_requested: std::sync::atomic::AtomicBool::new(false),
            startup_codecs: tokio::sync::watch::channel(false).0,
            startup_packed: tokio::sync::watch::channel(false).0,
            warnings,
            current_app: Mutex::new(None),
            launch_transition: Mutex::new(()),
            launch_epoch: Default::default(),
            session_switches: Default::default(),
            launch_cancel: Mutex::new(None),
            power: Default::default(),
            bandwidth_probes: Default::default(),
            auto_rate: Default::default(),
            pyrowave_probes: Mutex::new(butterpollo_media_policy::bandwidth_probe::Limiter::new(
                butterpollo_media_policy::bandwidth_probe::PYROWAVE,
            )),
            file_transfers: Default::default(),
            usb: Default::default(),
            usb_setup: Default::default(),
            quick_suspend: Default::default(),
            curtain: Default::default(),
            frame_generation: Default::default(),
            privacy_curtain: Default::default(),
            dvr: Default::default(),
            session: Mutex::new(session),
            session_history,
            timing_reports: Default::default(),
            stream_tips,
            graphics_check: Default::default(),
            hub,
            mcp_installations: Default::default(),
            work_access,
            workspaces: Default::default(),
            work_runtime: Default::default(),
            work_setup: Default::default(),
            background_games: Default::default(),
            party_audio: Arc::new(crate::stream::party_audio::PartyHub::new()),
            confirmations: Mutex::new(Default::default()),
            app_audio: Mutex::new(None),
            app_audio_idle_since: Mutex::new(None),
            desktop_sound: Default::default(),
            retry_until: Mutex::new(None),
            app_display: Mutex::new(BTreeMap::new()),
            lost_connections: Default::default(),
            monitor_targets: Mutex::new(HashMap::new()),
            monitor_overrides: Mutex::new(HashMap::new()),
            monitors: Mutex::new(BTreeMap::new()),
            monitors_creating: Default::default(),
            monitors_ending: Default::default(),
            updates: Mutex::new(
                json!({"status":true,"checking":false,"check_failed":false,"checked_at":0,"releases":[]}),
            ),
            assets,
            metadata: Mutex::new(None),
            client_agents: Mutex::new(BTreeMap::new()),
            last_failures: Mutex::new(BTreeMap::new()),
            probed_encoder: Mutex::new(""),
            rehearsal_note: Default::default(),
            encoder_starts,
            session_return,
            user_switch: crate::user_switch::UserSwitch::default(),
            pending_session_recovery: std::sync::atomic::AtomicBool::new(false),
            codec_missing: Mutex::new(Vec::new()),
            cards: Default::default(),
            radeon: crate::radeon_session::Radeon::default(),
            game_files: crate::game_files::GameFiles::default(),
            notes: crate::session_notes::SessionNotes::default(),
            steam_account,
            moves: crate::continue_here::Moves::default(),
            wake: Default::default(),
            webhooks,
            hooks,
            nucleus: crate::nucleus::Registry::on_pc(),
            nvidia_component: Default::default(),
            #[cfg(windows)]
            gamepad_driver: Default::default(),
            device_guests,
        });
        // An offline change to stream tips must undo any pending Auto limit too.
        crate::stream_tips::settings_saved(&host);
        if pending_legacy_cleanup {
            host.ensure_legacy_cleanup_retry();
        }
        Ok(host)
    }

    fn legacy_cleanup_generation(&self) -> u64 {
        self.legacy_cleanup_retry
            .pending_generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Advance this host's monotonic pending-cleanup generation so an already
    /// running background retry worker (even on its final attempt) knows newly
    /// arrived unresolved entries need a fresh retry budget.
    pub(super) fn bump_legacy_cleanup_pending_generation(&self) {
        self.legacy_cleanup_retry
            .pending_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Idempotently ensure a bounded background legacy cleanup retry worker is
    /// running for this host whenever unresolved pending removals exist — both
    /// at startup and whenever an external `apps.json` reload introduces new
    /// unresolved entries after an empty startup or after a previous worker
    /// drained and exited.
    pub(crate) fn ensure_legacy_cleanup_retry(&self) -> bool {
        #[cfg(test)]
        if let Some((interval, max_attempts)) = *self.legacy_cleanup_retry.policy.lock().unwrap() {
            return self.ensure_legacy_cleanup_retry_with(interval, max_attempts);
        }
        let (interval, max_attempts) = (
            crate::library::legacy_cleanup::RETRY_INTERVAL,
            crate::library::legacy_cleanup::RETRY_MAX_ATTEMPTS,
        );
        self.ensure_legacy_cleanup_retry_with(interval, max_attempts)
    }

    pub(crate) fn ensure_legacy_cleanup_retry_with(
        &self,
        interval: Duration,
        max_attempts: usize,
    ) -> bool {
        if self.stop.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        if !crate::library::legacy_cleanup::has_pending(&self.app_document.read().unwrap()) {
            return false;
        }
        let retry = &self.legacy_cleanup_retry;
        if retry
            .running
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_err()
        {
            return false;
        }
        let host = retry.host.clone();
        let seen_generation = self.legacy_cleanup_generation();
        let guard = move |host| LegacyCleanupRetryGuard {
            host,
            seen_generation,
            interval,
            max_attempts,
            recheck_on_drop: false,
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(Self::run_legacy_cleanup_retry_async_inner(
                host.clone(),
                interval,
                max_attempts,
                guard(host),
            ));
            true
        } else {
            match std::thread::Builder::new()
                .name("legacy-cleanup-retry".into())
                .spawn(move || {
                    Self::run_legacy_cleanup_retry_blocking_inner(
                        host.clone(),
                        interval,
                        max_attempts,
                        Some(guard(host)),
                    )
                }) {
                Ok(_) => true,
                Err(error) => {
                    retry
                        .running
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                    tracing::warn!(%error, "could not start legacy game-folder cleanup retry thread");
                    false
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_legacy_cleanup_retry_policy(&self, interval: Duration, max_attempts: usize) {
        *self.legacy_cleanup_retry.policy.lock().unwrap() = Some((interval, max_attempts));
    }

    #[cfg(test)]
    pub(crate) fn set_legacy_cleanup_after_attempt_hook(&self, hook: Option<AfterAttemptHook>) {
        *self.legacy_cleanup_retry.after_attempt_hook.lock().unwrap() = hook;
    }

    #[cfg(test)]
    fn legacy_cleanup_after_attempt_hook(&self) -> Option<AfterAttemptHook> {
        self.legacy_cleanup_retry
            .after_attempt_hook
            .lock()
            .unwrap()
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn legacy_cleanup_retry_running(&self) -> bool {
        self.legacy_cleanup_retry
            .running
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Run one unlocked pass over pending legacy game-folder removals and
    /// persist any resolved entries under `apps.write()` through a single
    /// non-write-shared open file handle (`open_for_verified_rewrite`),
    /// eliminating the read-to-replace TOCTOU window completely.
    pub(crate) fn retry_legacy_cleanup(&self) -> crate::library::legacy_cleanup::RetryOutcome {
        self.retry_legacy_cleanup_with(
            crate::library::legacy_cleanup::attempt_entries,
            open_exclusive_apps_handle,
        )
    }

    pub(crate) fn retry_legacy_cleanup_with<H: ExclusiveAppsHandle>(
        &self,
        attempt: impl FnOnce(&[Value]) -> Vec<Value>,
        open_exclusive: impl FnOnce(&std::path::Path) -> std::io::Result<H>,
    ) -> crate::library::legacy_cleanup::RetryOutcome {
        use crate::library::legacy_cleanup::{self, RetryOutcome};
        if self.stop.load(std::sync::atomic::Ordering::Acquire) {
            return RetryOutcome::Stopped;
        }
        if let Err(error) = self.reload_apps_checked() {
            tracing::warn!(
                error = %format!("{error:#}"),
                file = %self.apps_path.display(),
                "aborting legacy game-folder cleanup pass because apps.json could not be reloaded"
            );
            return RetryOutcome::StillPending;
        }
        let pending = {
            let document = self.app_document.read().unwrap();
            legacy_cleanup::pending_entries(&document)
        };
        if pending.is_empty() {
            return RetryOutcome::Drained;
        }
        // Run filesystem / user-impersonated cleanup with no Host locks held.
        let resolved = attempt(&pending);
        if resolved.is_empty() {
            return if self.stop.load(std::sync::atomic::Ordering::Acquire) {
                RetryOutcome::Stopped
            } else {
                RetryOutcome::StillPending
            };
        }
        // Acquire `apps.write()` and open `apps.json` through ONE exclusive
        // handle (`FILE_SHARE_READ` only — no `FILE_SHARE_WRITE`, no
        // `FILE_SHARE_DELETE`, `FILE_FLAG_OPEN_REPARSE_POINT`). Hold that exact
        // handle across read, JSON parse/validation, merge, in-place rewrite +
        // `sync_all`, stamp refresh, and in-memory update so no concurrent
        // external editor or atomic rename can slip in between read and commit.
        let mut apps = self.apps.write().unwrap();
        let in_memory_doc = self.app_document.read().unwrap().clone();
        let in_memory_pending = legacy_cleanup::pending_entries(&in_memory_doc);
        let mut handle = match open_exclusive(&self.apps_path) {
            Ok(handle) => handle,
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    kind = ?error.kind(),
                    file = %self.apps_path.display(),
                    "aborting legacy cleanup save because apps.json could not be opened exclusively"
                );
                return RetryOutcome::StillPending;
            }
        };
        struct PersistedApps {
            document: Value,
            apps: Vec<App>,
            stamp: Option<FileStamp>,
            still_pending: bool,
            has_new_pending: bool,
        }
        let persisted = (|| -> Result<PersistedApps> {
            let original_bytes = handle
                .read_to_end()
                .with_context(|| format!("reading {}", self.apps_path.display()))?;
            let json = butterpollo_session::state::json_bytes(&original_bytes)
                .context("the app library is empty or not text")?;
            let disk_doc: Value = serde_json::from_slice(json)
                .with_context(|| format!("parsing {}", self.apps_path.display()))?;
            if !disk_doc.is_object() {
                anyhow::bail!("the app library must be a JSON object");
            }
            let _: Vec<App> =
                serde_json::from_value(disk_doc.get("apps").cloned().unwrap_or(json!([])))?;

            let mut document = disk_doc.clone();
            let _ = legacy_cleanup::preserve_pending_without_io(
                &mut document,
                &in_memory_pending,
                normalize_library,
            );
            let _ = legacy_cleanup::apply_resolved(&mut document, &resolved);
            let still_pending = legacy_cleanup::has_pending(&document);
            let has_new_pending = legacy_cleanup::pending_entries(&document)
                .iter()
                .any(|entry| !in_memory_pending.contains(entry));
            let disk_changed = document != disk_doc;
            let memory_changed = document != in_memory_doc;

            let mut next: Vec<App> =
                serde_json::from_value(document.get("apps").cloned().unwrap_or(json!([])))?;
            if disk_changed || memory_changed {
                let serialized = if disk_changed {
                    Some(serde_json::to_vec_pretty(&document)?)
                } else {
                    None
                };
                self.assign_apps(&mut next)?;
                if let Some(new_bytes) = serialized {
                    rewrite_exclusive_with_backup(
                        &self.apps_path,
                        &mut handle,
                        &original_bytes,
                        &new_bytes,
                    )?;
                }
            }
            let stamp = handle.current_stamp(&self.apps_path);
            Ok(PersistedApps {
                document,
                apps: next,
                stamp,
                still_pending,
                has_new_pending,
            })
        })();

        match persisted {
            Ok(PersistedApps {
                document,
                apps: next,
                stamp,
                still_pending,
                has_new_pending,
            }) => {
                if document != in_memory_doc {
                    *apps = next;
                    *self.app_document.write().unwrap() = document;
                    self.config_version
                        .fetch_add(1, std::sync::atomic::Ordering::Release);
                }
                self.note_apps_persisted(stamp);
                drop(handle);
                drop(apps);
                if has_new_pending {
                    self.bump_legacy_cleanup_pending_generation();
                }
                if self.stop.load(std::sync::atomic::Ordering::Acquire) {
                    RetryOutcome::Stopped
                } else if still_pending {
                    RetryOutcome::StillPending
                } else {
                    RetryOutcome::Drained
                }
            }
            Err(error) => {
                drop(handle);
                drop(apps);
                tracing::warn!(
                    error = %format!("{error:#}"),
                    file = %self.apps_path.display(),
                    "could not persist drained legacy game-folder cleanup state"
                );
                RetryOutcome::StillPending
            }
        }
    }

    async fn run_legacy_cleanup_retry_async_inner(
        host: std::sync::Weak<Self>,
        interval: Duration,
        max_attempts: usize,
        mut guard: LegacyCleanupRetryGuard,
    ) {
        use crate::library::legacy_cleanup::{self, RetryOutcome};
        use std::sync::atomic::Ordering;
        const POLL_STEP: Duration = Duration::from_millis(500);
        let step = interval.min(POLL_STEP).max(Duration::from_millis(1));
        #[cfg(test)]
        let mut total_attempts = 0usize;
        loop {
            let Some(seen_gen) = host.upgrade().map(|h| h.legacy_cleanup_generation()) else {
                return;
            };
            guard.seen_generation = seen_gen;
            for attempt in 1..=max_attempts {
                let mut slept = Duration::ZERO;
                while slept < interval {
                    let Some(h) = host.upgrade() else { return };
                    if h.stop.load(Ordering::Acquire) {
                        return;
                    }
                    if !legacy_cleanup::has_pending(&h.app_document.read().unwrap()) {
                        guard.recheck_on_drop = true;
                        return;
                    }
                    drop(h);
                    let chunk = (interval - slept).min(step);
                    tokio::time::sleep(chunk).await;
                    slept += chunk;
                }
                let Some(h) = host.upgrade() else { return };
                if h.stop.load(Ordering::Acquire) {
                    return;
                }
                #[cfg(test)]
                {
                    total_attempts += 1;
                }
                #[cfg(test)]
                let attempt_number = total_attempts;
                let outcome = tokio::task::spawn_blocking(move || {
                    let outcome = h.retry_legacy_cleanup();
                    #[cfg(test)]
                    if outcome == RetryOutcome::StillPending
                        && let Some(hook) = h.legacy_cleanup_after_attempt_hook()
                    {
                        hook(attempt_number);
                    }
                    outcome
                })
                .await
                .unwrap_or(RetryOutcome::Stopped);
                match outcome {
                    RetryOutcome::Drained => {
                        tracing::info!(attempt, "pending legacy game-folder cleanup drained");
                        guard.recheck_on_drop = true;
                        return;
                    }
                    RetryOutcome::Stopped => return,
                    RetryOutcome::StillPending => {}
                }
            }
            let Some(h) = host.upgrade() else { return };
            if h.stop.load(Ordering::Acquire) {
                return;
            }
            if h.legacy_cleanup_generation() == seen_gen {
                let reload_host = Arc::clone(&h);
                let _ =
                    tokio::task::spawn_blocking(move || reload_host.reload_apps_checked()).await;
            }
            let current_gen = h.legacy_cleanup_generation();
            if current_gen != seen_gen
                && legacy_cleanup::has_pending(&h.app_document.read().unwrap())
            {
                tracing::info!(
                    previous_generation = seen_gen,
                    current_generation = current_gen,
                    "new pending legacy game-folder removals arrived; starting fresh retry budget"
                );
                continue;
            }
            tracing::info!(
                attempts = max_attempts,
                "pending legacy game-folder cleanup retry budget exhausted; remaining entries stay persisted for next startup"
            );
            return;
        }
    }

    #[cfg(test)]
    pub(crate) fn run_legacy_cleanup_retry_blocking(
        host: std::sync::Weak<Self>,
        interval: Duration,
        max_attempts: usize,
    ) {
        Self::run_legacy_cleanup_retry_blocking_inner(host, interval, max_attempts, None);
    }

    fn run_legacy_cleanup_retry_blocking_inner(
        host: std::sync::Weak<Self>,
        interval: Duration,
        max_attempts: usize,
        mut guard: Option<LegacyCleanupRetryGuard>,
    ) {
        use crate::library::legacy_cleanup::{self, RetryOutcome};
        use std::sync::atomic::Ordering;
        const POLL_STEP: Duration = Duration::from_millis(500);
        let step = interval.min(POLL_STEP).max(Duration::from_millis(1));
        #[cfg(test)]
        let mut total_attempts = 0usize;
        loop {
            let Some(seen_gen) = host.upgrade().map(|h| h.legacy_cleanup_generation()) else {
                return;
            };
            if let Some(g) = guard.as_mut() {
                g.seen_generation = seen_gen;
            }
            for attempt in 1..=max_attempts {
                let mut slept = Duration::ZERO;
                while slept < interval {
                    let Some(h) = host.upgrade() else { return };
                    if h.stop.load(Ordering::Acquire) {
                        return;
                    }
                    if !legacy_cleanup::has_pending(&h.app_document.read().unwrap()) {
                        if let Some(g) = guard.as_mut() {
                            g.recheck_on_drop = true;
                        }
                        return;
                    }
                    drop(h);
                    let chunk = (interval - slept).min(step);
                    std::thread::sleep(chunk);
                    slept += chunk;
                }
                let Some(h) = host.upgrade() else { return };
                if h.stop.load(Ordering::Acquire) {
                    return;
                }
                #[cfg(test)]
                {
                    total_attempts += 1;
                }
                let outcome = h.retry_legacy_cleanup();
                #[cfg(test)]
                if outcome == RetryOutcome::StillPending
                    && let Some(hook) = h.legacy_cleanup_after_attempt_hook()
                {
                    hook(total_attempts);
                }
                match outcome {
                    RetryOutcome::Drained => {
                        tracing::info!(attempt, "pending legacy game-folder cleanup drained");
                        if let Some(g) = guard.as_mut() {
                            g.recheck_on_drop = true;
                        }
                        return;
                    }
                    RetryOutcome::Stopped => return,
                    RetryOutcome::StillPending => {}
                }
            }
            let Some(h) = host.upgrade() else { return };
            if h.stop.load(Ordering::Acquire) {
                return;
            }
            if h.legacy_cleanup_generation() == seen_gen {
                let _ = h.reload_apps_checked();
            }
            let current_gen = h.legacy_cleanup_generation();
            if current_gen != seen_gen
                && legacy_cleanup::has_pending(&h.app_document.read().unwrap())
            {
                tracing::info!(
                    previous_generation = seen_gen,
                    current_generation = current_gen,
                    "new pending legacy game-folder removals arrived; starting fresh retry budget"
                );
                continue;
            }
            tracing::info!(
                attempts = max_attempts,
                "pending legacy game-folder cleanup retry budget exhausted; remaining entries stay persisted for next startup"
            );
            return;
        }
    }

    /// Reset only web console credentials and persisted browser/API token revocations
    /// inside `directory` without running full [`Host::load`] startup recovery, staged
    /// backup restoration, Big Picture close, privacy-curtain cleanup, or party-audio
    /// recovery against a live host.
    pub fn reset_credentials_in_profile(
        directory: &std::path::Path,
        displayed: Option<&Credentials>,
        username: String,
        password: &str,
    ) -> Result<()> {
        let config = Config::load(&directory.join("sunshine.conf"))?;
        let files = ProfileFiles::new(&config, directory);
        // The Windows dialog supplies the account it displayed. A command-line
        // reset observes its starting account here, before deriving a new hash.
        let previous = match displayed {
            Some(account) => Some(account.clone()),
            None => Credentials::load(&files.credentials)?,
        };
        let credentials = Credentials::new(username, password)?;
        std::fs::create_dir_all(directory)?;
        files.keep_private(directory);
        let _guard = Credentials::lock_if_current(&files.credentials, previous.as_ref())?;

        // Clear browser sessions and API tokens in `aliases` before updating
        // `credentials` so a running host polling `reload_credentials` observes
        // the revocation in the same order as `Host::revoke_sign_ins`.
        let mut aliases =
            butterpollo_session::state::load_json(&files.aliases, json!({"root":{}}))?;
        auth::clear_sign_ins(&mut aliases);
        butterpollo_session::state::write_json(&files.aliases, &aliases)?;
        auth::write_credentials(
            &files.credentials,
            files.credentials == files.paired,
            &credentials,
        )
    }
}

#[cfg(test)]
mod drop_outside_lock_tests {
    use super::*;

    /// A lease stand-in whose `Drop` asserts a shared mutex is NOT held when it drops.
    #[derive(Clone)]
    struct LockCheckingLease {
        guard_lock: Arc<Mutex<()>>,
        dropped: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Drop for LockCheckingLease {
        fn drop(&mut self) {
            // Only assert when the last strong handle drops, mirroring `Arc<Ready>` / `Arc<Route>`.
            if Arc::strong_count(&self.dropped) == 2 {
                assert!(
                    self.guard_lock.try_lock().is_ok(),
                    "retained lease dropped while its container mutex was still held"
                );
                self.dropped
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
    }

    #[test]
    fn take_retained_hands_back_replaced_lease_so_drop_happens_outside_lock() {
        let guard_lock = Arc::new(Mutex::new(()));
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let lease = LockCheckingLease {
            guard_lock: guard_lock.clone(),
            dropped: dropped.clone(),
        };
        let mut displays = BTreeMap::from([("client-a".to_owned(), (lease, None))]);

        let replaced = {
            let _held = guard_lock.lock().unwrap();
            take_retained(&mut displays, "client-a", |_| false)
        };
        assert!(!dropped.load(std::sync::atomic::Ordering::Acquire));
        drop(replaced);
        assert!(dropped.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn app_display_and_app_audio_mutations_drop_previous_values_outside_mutexes() {
        // Guard all 6 STR-03 sites so a future cleanup cannot regress back to dropping
        // `Arc<Ready>` / `Arc<Route>` under `app_display` or `app_audio`.
        let lifecycle = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let stop_app = &lifecycle[lifecycle.find("pub fn stop_app(").unwrap()
            ..lifecycle.find("fn release_audio_by(").unwrap()];
        assert!(
            !stop_app.contains("app_display.lock().unwrap().clear()"),
            "stop_app must take displays out of app_display before dropping"
        );
        assert!(
            !stop_app.contains("*self.app_audio.lock().unwrap() = None"),
            "stop_app must take audio out of app_audio before dropping"
        );

        let launch = include_str!("../launch.rs").replace("\r\n", "\n");
        assert!(
            !launch.contains("let _ = h.app_display.lock().unwrap().remove("),
            "launch.rs must bind and drop removed app_display outside the lock"
        );

        let launch_steps = include_str!("../launch/steps.rs").replace("\r\n", "\n");
        assert!(
            !launch_steps.contains("*h.app_audio.lock().unwrap() = Some("),
            "launch/steps.rs must replace app_audio and drop previous outside the lock"
        );
        let retain = &launch_steps[launch_steps.find("fn retain_display(").unwrap()..];
        let retain = &retain[..retain.find("\n}\n").unwrap()];
        assert!(
            retain.contains("let previous = h\n        .app_display")
                && retain.contains("drop(previous);")
                && launch_steps.matches(".insert(launch.client.uuid").count() == 1,
            "launch/steps.rs must bind app_display.insert return value and drop outside the lock"
        );

        let setup = include_str!("../stream/video/setup.rs").replace("\r\n", "\n");
        assert!(
            setup.contains("let previous = {\n                let mut displays = h.app_display.lock().unwrap();")
                && setup.contains("drop(previous);"),
            "stream/video/setup.rs must bind app_display.insert return value and drop outside the lock"
        );

        let audio = include_str!("../stream/audio.rs").replace("\r\n", "\n");
        assert!(
            !audio.contains("*h.app_audio.lock().unwrap() = Some("),
            "stream/audio.rs must replace app_audio and drop previous outside the lock"
        );

        // #217: displays must drop strictly before audio in stop_app, reap_paused_display,
        // runtime::release_displays, and launch/steps.rs (AppStop::Replaced).
        assert!(
            stop_app.contains("drop_displays_then_audio("),
            "stop_app must drop displays before audio via drop_displays_then_audio"
        );
        let runtime = include_str!("../runtime.rs").replace("\r\n", "\n");
        let release_displays = &runtime[runtime.find("pub fn release_displays(").unwrap()
            ..runtime.find("struct RestoreHotkey").unwrap()];
        assert!(
            !release_displays.contains("drop((audio, displays))")
                && release_displays.contains("drop_displays_then_audio("),
            "runtime::release_displays must drop displays before audio via drop_displays_then_audio"
        );
        assert!(
            !launch_steps.contains("drop((audio, displays))")
                && launch_steps.contains("drop_displays_then_audio("),
            "launch/steps.rs must drop displays before audio via drop_displays_then_audio"
        );
        let reap = &lifecycle[lifecycle.find("pub fn reap_paused_display(").unwrap()
            ..lifecycle.find("fn reap_idle_audio(").unwrap()];
        let displays_pos = reap
            .find("self.reap_expired_displays()")
            .expect("reap_paused_display must call reap_expired_displays");
        let audio_pos = reap
            .find("self.reap_idle_audio()")
            .expect("reap_paused_display must call reap_idle_audio");
        assert!(
            displays_pos < audio_pos,
            "reap_paused_display must release expired displays before audio"
        );
    }

    #[test]
    fn drop_displays_then_audio_drops_displays_strictly_before_audio() {
        struct DropTag {
            name: &'static str,
            order: Arc<Mutex<Vec<&'static str>>>,
        }
        impl Drop for DropTag {
            fn drop(&mut self) {
                self.order.lock().unwrap().push(self.name);
            }
        }
        let order = Arc::new(Mutex::new(Vec::new()));
        let d_order = order.clone();
        let a_order = order.clone();
        drop_displays_then_audio(
            || DropTag {
                name: "display",
                order: d_order,
            },
            || DropTag {
                name: "audio",
                order: a_order,
            },
        );
        assert_eq!(*order.lock().unwrap(), vec!["display", "audio"]);
    }

    #[test]
    fn stop_app_and_reap_paused_display_release_both_displays_and_audio() {
        let f = crate::state::test_support::Fixture::new();
        *f.host.app_audio.lock().unwrap() = Some(Arc::new(
            butterpollo_win_io::audio_route::Route::detached(&f.host.directory),
        ));
        f.host.stop_app(AppStop::Test);
        assert!(f.host.app_display.lock().unwrap().is_empty());
        assert!(f.host.app_audio.lock().unwrap().is_none());

        // With hold_sink_while_paused=true and a running app, reap_paused_display keeps
        // app_audio while clearing expired displays; without an app, app_audio is cleared too.
        *f.host.config.write().unwrap() =
            Config::parse("hold_sink_while_paused=true\ndd_config_revert_delay=0").unwrap();
        let mut game = butterpollo_session::state::App::desktop();
        game.cmd = "game.exe".into();
        let mut running =
            crate::process::RunningApp::with_environment(&game, Default::default()).unwrap();
        running.owner = "owner".into();
        *f.host.current_app.lock().unwrap() = Some(running);
        *f.host.app_audio.lock().unwrap() = Some(Arc::new(
            butterpollo_win_io::audio_route::Route::detached(&f.host.directory),
        ));
        f.host.reap_paused_display();
        assert!(f.host.app_audio.lock().unwrap().is_some());
        *f.host.current_app.lock().unwrap() = None;
        f.host.reap_paused_display();
        assert!(f.host.app_audio.lock().unwrap().is_none());
    }

    #[test]
    fn a_guarded_stop_leaves_a_replaced_app_and_its_audio_alone() {
        let f = crate::state::test_support::Fixture::new();
        let mut running = crate::process::RunningApp::with_environment(
            &butterpollo_session::state::App::desktop(),
            Default::default(),
        )
        .unwrap();
        running.owner = "owner".into();
        running.generation = "new-launch".into();
        let expected = app_identity(&running);
        *f.host.app_audio.lock().unwrap() = Some(Arc::new(
            butterpollo_win_io::audio_route::Route::detached(&f.host.directory),
        ));
        *f.host.current_app.lock().unwrap() = Some(running);
        // A party-audio recovery journal is only consumed by party teardown's
        // speaker recovery: its survival proves a mismatched guarded stop
        // returned before reaching that teardown.
        let journal = butterpollo_win_io::audio_party_route::journal_path(&f.host.directory);
        std::fs::write(&journal, "not a journal").unwrap();
        // The reaper decided on the previous launch's app: a new launch's
        // app (same app and owner, fresh generation) is not stopped, and
        // its audio route is not released under it.
        let stale = (expected.0, expected.1.clone(), "old-launch".to_string());
        assert!(!f.host.stop_app_if(AppStop::Test, Some(stale)));
        assert!(
            journal.exists(),
            "a mismatched guarded stop must not reach party-audio teardown"
        );
        assert_eq!(
            f.host
                .current_app
                .lock()
                .unwrap()
                .as_ref()
                .map(app_identity),
            Some(expected.clone())
        );
        assert!(f.host.app_audio.lock().unwrap().is_some());
        // Expecting no app does not stop one either.
        assert!(!f.host.stop_app_if(AppStop::Test, None));
        assert!(journal.exists());
        assert!(f.host.current_app.lock().unwrap().is_some());
        // The app the stop was decided on is stopped, with its route.
        assert!(f.host.stop_app_if(AppStop::Test, Some(expected)));
        assert!(
            !journal.exists(),
            "party-audio teardown consumes the journal on a stop that goes ahead"
        );
        assert!(f.host.current_app.lock().unwrap().is_none());
        assert!(f.host.app_audio.lock().unwrap().is_none());
    }

    #[test]
    fn release_displays_for_shutdown_clears_retained_displays() {
        let f = crate::state::test_support::Fixture::new();
        assert!(!f.host.has_displays_to_release());
        let config = f.host.config_snapshot();
        let display = crate::display_session::test_support::retained_display(&f.host, &config);
        f.host
            .app_display
            .lock()
            .unwrap()
            .insert("client-1".into(), (display, None));
        assert!(f.host.has_displays_to_release());
        *f.host.app_audio.lock().unwrap() = Some(Arc::new(
            butterpollo_win_io::audio_route::Route::detached(&f.host.directory),
        ));
        f.host.release_displays_for_shutdown();
        #[cfg(windows)]
        assert!(f.host.app_audio.lock().unwrap().is_none());
        assert!(!f.host.has_displays_to_release());
        assert!(f.host.app_display.lock().unwrap().is_empty());
    }

    #[test]
    fn reap_idle_audio_honors_revert_delay_grace_window_for_rapid_reconnects() {
        let f = crate::state::test_support::Fixture::new();
        *f.host.config.write().unwrap() =
            Config::parse("hold_sink_while_paused=false\ndd_config_revert_delay=80").unwrap();
        let route = Arc::new(butterpollo_win_io::audio_route::Route::detached(
            &f.host.directory,
        ));
        *f.host.app_audio.lock().unwrap() = Some(route.clone());

        // While a stream still shares the route, idle grace does not start.
        f.host.reap_paused_display();
        assert!(f.host.app_audio.lock().unwrap().is_some());
        assert!(f.host.app_audio_idle_since.lock().unwrap().is_none());

        // Stream drops its handle -> first reap starts grace timer and keeps the route.
        drop(route);
        f.host.reap_paused_display();
        assert!(
            f.host.app_audio.lock().unwrap().is_some(),
            "idle audio route must stay alive during dd_config_revert_delay grace window"
        );
        assert!(f.host.app_audio_idle_since.lock().unwrap().is_some());

        // Reconnect before grace expires -> timer resets.
        let reconnected = f.host.app_audio.lock().unwrap().clone().unwrap();
        f.host.reap_paused_display();
        assert!(f.host.app_audio_idle_since.lock().unwrap().is_none());
        drop(reconnected);

        // Disconnect again and wait past the grace window -> route is reaped cleanly.
        f.host.reap_paused_display();
        assert!(f.host.app_audio.lock().unwrap().is_some());
        std::thread::sleep(Duration::from_millis(100));
        f.host.reap_paused_display();
        assert!(
            f.host.app_audio.lock().unwrap().is_none(),
            "idle audio route must be reaped once dd_config_revert_delay elapses"
        );
    }
}
