//! Running application exit polling, game-settings process watching, menu undo, and teardown.

use super::commands::{MenuRun, directory, expand};
use super::focus::{
    ExitAction, ProcessLookup, ProcessScan, SETTINGS_WATCH, exit_action, watches_program,
};
use super::{RunningApp, session_processes};
use anyhow::Result;
use butterpollo_session::{
    session::session_return::Owner,
    state::{App, PrepCommand},
    steam::Tracked,
    tray::QuitGame,
};
use butterpollo_win_io::process::Process;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

type Watched = butterpollo_session::game_settings::Watched;

/// The app lock protects these inputs. Read process state only after releasing it.
pub(crate) struct WatchGamePrecheck {
    generation: String,
    pids: std::collections::BTreeMap<u32, Option<u64>>,
    extra: Vec<Watched>,
    #[cfg(target_os = "linux")]
    group: Option<butterpollo_win_io::process::Group>,
}

impl WatchGamePrecheck {
    pub(crate) fn resolve(
        mut self,
        _scan: Option<&ProcessScan>,
        image_path: &impl Fn(u32) -> Option<String>,
    ) -> (String, Vec<Watched>) {
        #[cfg(target_os = "linux")]
        if let Some(group) = self.group {
            let ids =
                _scan.map_or_else(|| group.members(), |scan| group.members_in(&scan.processes));
            for pid in ids {
                self.pids.entry(pid).or_default();
            }
        }
        self.pids.remove(&std::process::id());
        self.extra
            .extend(self.pids.into_iter().filter_map(|(pid, expected_started)| {
                let started = butterpollo_win_io::process::creation_time(pid);
                if started == 0 || expected_started.is_some_and(|exp| exp != started) {
                    return None;
                }
                let program = image_path(pid)?;
                // Re-check creation time after reading `image_path` to guard against
                // PID reuse between the two queries.
                if butterpollo_win_io::process::creation_time(pid) != started {
                    return None;
                }
                watches_program(&program).then_some(Watched {
                    pid,
                    started,
                    program,
                })
            }));
        (self.generation, self.extra)
    }
}

impl RunningApp {
    fn collect_watch_inputs(&self) -> WatchGamePrecheck {
        let mut pids = std::collections::BTreeMap::new();
        #[cfg(windows)]
        if let Some(child) = &self.child
            && let Ok(ids) = child.process_ids()
        {
            pids.extend(ids.into_iter().map(|pid| (pid, None)));
        }
        if let Some(tracker) = &self.steam {
            for (&pid, &started) in &tracker.tracked {
                pids.insert(pid, Some(started));
            }
        }
        for (&pid, &started) in &self.foreign {
            pids.insert(pid, Some(started));
        }
        // A game started through Playnite is no process of this app's: its launch finds
        // them, in the game's folder (issue #82).
        let extra = self
            .playnite
            .as_ref()
            .map(|launch| {
                launch
                    .take_game_processes()
                    .into_iter()
                    .filter(|process| watches_program(&process.program))
                    .collect()
            })
            .unwrap_or_default();
        WatchGamePrecheck {
            generation: self.generation.clone(),
            pids,
            extra,
            #[cfg(target_os = "linux")]
            group: self.child.as_ref().map(Process::group),
        }
    }

    /// Record the programs of the game as the host sees it (the app's processes, the Steam
    /// game, the game Playnite started, a store game it noticed) for its settings files: they
    /// stay while one of these still runs, also after a host crash. Launchers and store
    /// clients are left out; they stay open after a game.
    pub(super) fn watch_game(&mut self) {
        if self.settings_swap.is_none() {
            return;
        }
        self.settings_watch = std::time::Instant::now();
        let (_, processes) = self
            .collect_watch_inputs()
            .resolve(None, &butterpollo_win_io::process::image_path);
        if let Some(swap) = &mut self.settings_swap {
            swap.watch(processes);
        }
    }

    pub(crate) fn precheck_watch_game(&mut self) -> Option<WatchGamePrecheck> {
        if self.adopted
            || self.settings_swap.is_none()
            || self.settings_watch.elapsed() < SETTINGS_WATCH
        {
            return None;
        }
        self.settings_watch = std::time::Instant::now();
        Some(self.collect_watch_inputs())
    }

    pub(crate) fn precheck_adopted(
        &mut self,
    ) -> Option<(String, Vec<butterpollo_session::game_settings::Watched>)> {
        if !self.adopted || self.steam_check.elapsed() < Duration::from_secs(1) {
            return None;
        }
        self.steam_check = std::time::Instant::now();
        Some((self.generation.clone(), self.adopted_watched()))
    }

    fn adopted_watched(&self) -> Vec<butterpollo_session::game_settings::Watched> {
        self.foreign
            .iter()
            .map(
                |(&pid, &started)| butterpollo_session::game_settings::Watched {
                    pid,
                    started,
                    program: String::new(),
                },
            )
            .collect()
    }

    /// Whether a game adopted from an earlier host run still runs. Its recorded processes are
    /// its identity (id and creation time, as for its settings files), so a later process with a
    /// reused id is not taken for it.
    fn adopted_running(&self) -> bool {
        let processes = self.adopted_watched();
        crate::game_settings::verified_running(&processes)
    }
    /// Tell `stopped` once this app's processes have stopped, before its undo
    /// commands run. Used at shutdown to release the game's audio route right
    /// after it closes without waiting for slow undos.
    pub fn notify_when_processes_stop(&mut self, stopped: std::sync::mpsc::Sender<()>) {
        self.processes_stopped = Some(stopped);
    }
    /// Leave externally launched games in [`Self::foreign`] running when [`Self::stop`] runs.
    pub fn leave_foreign_running(&mut self) {
        self.keep_foreign = true;
    }
    /// A store starts its game itself: one that appeared since the last look, up to a second
    /// ago, is closed with the app too. An app that ended by itself closes nothing new.
    fn look_for_game(&mut self) {
        if self.steam.is_none() || self.keep_foreign {
            return;
        }
        match session_processes() {
            Ok(processes) => {
                let scan = self
                    .unlooked(&processes)
                    .read(processes, butterpollo_win_io::process::image_path);
                self.track(&scan);
            }
            Err(error) => {
                tracing::warn!(%error, "a game that has just started may stay open");
            }
        }
    }
    /// Prepares this running app before `WTSDisconnectSession`: records live game PIDs,
    /// clears `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so an early service kill cannot take the
    /// game along, and flushes the `game_settings` journal to disk.
    pub fn prepare_detach_for_user_switch(&mut self) {
        self.watch_game();
        if let Some(child) = &self.child {
            let _ = child.detach_job();
        }
        if let Some(swap) = self.settings_swap.as_mut() {
            swap.flush_pending();
        }
    }

    /// Re-arms `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` if `WTSDisconnectSession` failed.
    pub fn rearm_job_after_failed_switch(&self) {
        if let Some(child) = &self.child {
            let _ = child.rearm_job();
        }
    }

    /// Detaches this running app for an intentional Windows user switch: clears
    /// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` on the child job, flushes recorded game PIDs into
    /// `game-settings/journal.json` without restoring under the running game, and prevents
    /// `Drop`/`stop` from terminating the game or running undo commands.
    pub fn detach_for_user_switch(&mut self) {
        self.prepare_detach_for_user_switch();
        if let Some(swap) = self.settings_swap.as_mut() {
            swap.detach_for_user_switch();
        }
        self.detached_for_switch = true;
    }

    pub fn stop(&mut self) {
        if self.detached_for_switch {
            return;
        }
        self.look_for_game();
        // What runs now is what the files wait for, should it outlive the stop below.
        self.watch_game();
        self.state_events.take();
        self.frame_generation_waits = None;
        if let Some(lossless) = self.lossless.take() {
            lossless.stop();
        }
        // The private compositor and every game inside it shut down as one owned job.
        // A store tracker is needed only for a desktop client that we leave running.
        #[cfg(target_os = "linux")]
        if self.child.as_ref().is_some_and(Process::is_gamescope) {
            self.steam = None;
        }
        if let Some(mut tracker) = self.steam.take() {
            // A seed may come from outside the session-filtered scan.
            let own = butterpollo_win_io::process::current_session();
            tracker.tracked.retain(|&pid, _| {
                own.as_ref().is_ok_and(|session| {
                    butterpollo_win_io::process::process_session(pid)
                        .as_ref()
                        .ok()
                        == Some(session)
                })
            });
            butterpollo_win_io::process::stop_processes(&tracker.tracked, self.exit_timeout);
        }
        let foreign = std::mem::take(&mut self.foreign);
        if !self.keep_foreign && !foreign.is_empty() {
            butterpollo_win_io::process::stop_processes(&foreign, self.exit_timeout);
        }
        if let Some(launch) = self.playnite.take() {
            launch.stop(self.exit_timeout);
        }
        self.playnite_fullscreen = false;
        if self.steam_big_picture.is_active() {
            let steam_running = steam_runs();
            match self.steam_big_picture.on_terminal_teardown(steam_running) {
                butterpollo_session::steam_big_picture::Action::Close => {
                    tracing::info!(app = %self.name, "closing stream-scoped Steam Big Picture");
                    if let Err(error) = Process::shell_detached(
                        butterpollo_session::steam_big_picture::CLOSE_URI,
                        directory(&self.working),
                        false,
                        &self.environment,
                    ) {
                        tracing::warn!(%error, app = %self.name, "failed to close Steam Big Picture");
                    }
                }
                butterpollo_session::steam_big_picture::Action::SkipSteamNotRunning => {
                    tracing::info!(
                        app = %self.name,
                        "Steam is no longer running; skipping Steam Big Picture close"
                    );
                }
                _ => {}
            }
            if let Some(dir) = self.steam_big_picture_dir.take()
                && let Err(error) = butterpollo_session::steam_big_picture::Journal::clear(&dir)
            {
                tracing::warn!(%error, "could not clear Steam Big Picture recovery journal");
            }
        }
        if let Some(child) = self.child.take()
            && let Err(error) = child.stop_graceful(self.exit_timeout)
        {
            tracing::warn!(%error, "application could not exit gracefully");
            let _ = child.stop();
        }
        #[cfg(test)]
        if let Some(delay) = self.stop_delay.take() {
            std::thread::sleep(delay);
        }
        if let Some(stopped) = self.processes_stopped.take() {
            let _ = stopped.send(());
        }
        // Menu commands ran after the preparation, so they are undone before it.
        for index in self.menu_undo.take() {
            let Some(command) = self.menu_commands.get(index) else {
                continue;
            };
            match expand(&command.undo, &self.environment)
                .and_then(|undo| {
                    Process::shell_leaving_children(
                        &undo,
                        directory(&self.working),
                        command.elevated,
                        &self.environment,
                    )
                })
                .and_then(|p| p.wait_leaving_children(Duration::from_secs(20)))
            {
                Ok(0) => {}
                Ok(code) => {
                    tracing::warn!(code, command = %command.name, "menu command undo failed")
                }
                Err(e) => {
                    tracing::warn!(error = %e, command = %command.name, "menu command undo failed")
                }
            }
        }
        for prep in self.undos(steam_runs) {
            if !prep.undo.is_empty() {
                match Process::shell_leaving_children(
                    &prep.undo,
                    directory(&self.working),
                    prep.elevated,
                    &self.environment,
                )
                .and_then(|p| p.wait_leaving_children(Duration::from_secs(20)))
                {
                    Ok(0) => {}
                    Ok(code) => tracing::warn!(code, "undo command failed"),
                    Err(e) => tracing::warn!(error=%e,"undo command failed"),
                }
            }
        }
        // The game is closed: its settings files become the device's copies and the PC's own
        // go back.
        drop(self.settings_swap.take());
    }
    /// The undo commands in their order, each once. One that only closes Big Picture would start
    /// a Steam the player has quit.
    pub(super) fn undos(&mut self, steam_runs: impl FnOnce() -> bool) -> Vec<PrepCommand> {
        let closes = |prep: &PrepCommand| {
            butterpollo_session::steam_big_picture::command::closes(&prep.undo)
        };
        let mut undo: Vec<_> = self.undo.drain(..).rev().collect();
        if undo.iter().any(closes) && !steam_runs() {
            undo.retain(|prep| !closes(prep));
        }
        undo
    }
    /// App menu command `index`, ready to start with the app's environment, and
    /// recorded so its undo runs when the app stops. None for an index the app
    /// does not have, an empty command, or one whose variables cannot be expanded.
    pub fn menu_command(&mut self, index: usize) -> Option<MenuRun> {
        let command = self.menu_commands.get(index)?;
        if command.cmd.trim().is_empty() {
            return None;
        }
        let cmd = match expand(&command.cmd, &self.environment) {
            Ok(cmd) => cmd,
            Err(error) => {
                tracing::warn!(%error, command = %command.name, "menu command not run");
                return None;
            }
        };
        let run = MenuRun {
            cmd,
            elevated: command.elevated,
            environment: self.environment.clone(),
            working: self.working.clone(),
        };
        self.menu_undo.record(index, command);
        Some(run)
    }
    /// The deferred app and the signed-in account SID observed when it became ready, once a
    /// user has signed in (checked once a second). An account Windows signs in for itself is no
    /// user yet, and a device that came back by itself or is bound to a SID has its game started
    /// only for that account; [`crate::session_return`] ends the others.
    pub fn take_ready_deferred(
        &mut self,
        owner: impl FnOnce() -> Owner,
    ) -> Option<(App, HashMap<String, String>, String)> {
        if self.deferred.is_none() || self.deferred_check.elapsed() < Duration::from_secs(1) {
            return None;
        }
        self.deferred_check = std::time::Instant::now();
        let owner = owner();
        let Owner::Account(sid) = &owner else {
            return None;
        };
        if self.waits_for_another(&owner) {
            return None;
        }
        let sid = sid.clone();
        self.deferred.take().map(|(app, args)| (app, args, sid))
    }
    /// Whether its device came back for, or its deferred launch is bound to, somebody else
    /// than `owner`.
    pub fn waits_for_another(&self, owner: &Owner) -> bool {
        self.returned
            .as_ref()
            .is_some_and(|(_, returned)| returned.ends_for(owner))
            || self.deferred_sid.as_deref().is_some_and(
                |expected| matches!(owner, Owner::Account(actual) if actual != expected),
            )
    }
    /// The Windows user SID this deferred launch is bound to, if any (from [`Self::deferred_sid`]
    /// or [`Self::returned`]).
    pub fn deferred_expected_sid(&self) -> Option<String> {
        self.deferred_sid
            .clone()
            .or_else(|| self.returned.as_ref().and_then(|(_, r)| r.0.clone()))
    }
    /// The next [`Self::take_ready_deferred`] looks without waiting out its second.
    #[cfg(test)]
    pub(crate) fn look_for_sign_in_now(&mut self) {
        self.deferred_check -= Duration::from_secs(2);
    }
    /// Whether the next [`Self::exited`] wants the PC's process list: a Steam
    /// game is looked for in it once a second. The caller reads the list
    /// without `current_app` held, since reading it takes a creation-time query
    /// per process (8 ms on an idle PC, more on one loading a game) and the
    /// stream and input threads look at the app too.
    pub fn wants_processes(&self) -> bool {
        self.playnite.is_none()
            && self.steam.is_some()
            && self.steam_check.elapsed() >= Duration::from_secs(1)
    }
    /// The processes in `processes` whose program path the Steam game's
    /// tracker has not read yet, for [`ProcessScan::paths`].
    pub(crate) fn unlooked(
        &self,
        processes: &[butterpollo_session::steam::Process],
    ) -> ProcessLookup {
        let ids = self
            .steam
            .as_ref()
            .map_or_else(Vec::new, |tracker| tracker.unchecked(processes));
        ProcessLookup {
            ids,
            // A second copy of the game on the login desktop is never part of a private session.
            #[cfg(target_os = "linux")]
            group: self
                .child
                .as_ref()
                .filter(|child| child.is_gamescope())
                .map(Process::group),
            #[cfg(target_os = "linux")]
            marker: self.marker.clone(),
        }
    }
    /// A process list asked for by [`Self::wants_processes`] could not be
    /// read: the next try is a second away, as after a look.
    pub fn scan_failed(&mut self) {
        self.steam_check = std::time::Instant::now();
    }
    /// `scan` is read for a [`Self::wants_processes`] that said yes; without
    /// one, a Steam game is looked for next time.
    pub fn exited(&mut self, scan: Option<&ProcessScan>) -> Result<bool> {
        if self.adopted {
            // Not started by this host: it is gone once none of its recorded processes runs,
            // and then its settings files go back.
            return Ok(!self.adopted_running());
        }
        if self.settings_swap.is_some() && self.settings_watch.elapsed() >= SETTINGS_WATCH {
            self.watch_game();
        }
        self.exited_after_watch(scan, None)
    }

    /// Read together with the return count while the caller holds `current_app`.
    pub(crate) fn tray_game(&self, returns: u64) -> Option<QuitGame> {
        Some(QuitGame {
            generation: self.generation.parse().ok()?,
            returns,
        })
    }

    /// Exit check using `watched` / `adopted_running` pre-collected without holding `current_app`.
    pub(crate) fn exited_prechecked(
        &mut self,
        scan: Option<&ProcessScan>,
        watched: Option<Vec<butterpollo_session::game_settings::Watched>>,
        adopted_running: Option<bool>,
        returns: u64,
    ) -> Result<bool> {
        if self.adopted {
            return Ok(matches!(adopted_running, Some(false)));
        }
        if let Some(processes) = watched
            && let Some(swap) = &mut self.settings_swap
        {
            swap.watch(processes);
        }
        self.exited_after_watch(scan, self.tray_game(returns))
    }

    /// Follow the store's game in `scan`; none for an app without one.
    fn track(&mut self, scan: &ProcessScan) -> Option<Tracked> {
        let tracker = self.steam.as_mut()?;
        #[cfg(target_os = "linux")]
        for process in &scan.processes {
            if scan.marked.contains(&process.pid) {
                tracker.seed(process.pid, process.started, &process.name);
            }
        }
        // Every path the tracker asks for was read with the scan.
        let path = |pid| scan.paths.get(&pid).cloned().flatten();
        Some(tracker.update(&scan.processes, path))
    }
    fn exited_after_watch(
        &mut self,
        scan: Option<&ProcessScan>,
        game: Option<QuitGame>,
    ) -> Result<bool> {
        #[cfg(target_os = "linux")]
        if let Some(child) = self.child.as_ref().filter(|child| child.is_gamescope())
            && child.exit_code()?.is_some()
        {
            return Ok(true);
        }
        if self.big_picture_closed() {
            return Ok(true);
        }
        if let Some(launch) = &self.playnite {
            return Ok(launch.finished());
        }
        if self.steam.is_some() {
            let Some(scan) = scan.filter(|_| self.steam_check.elapsed() >= Duration::from_secs(1))
            else {
                return Ok(false);
            };
            self.steam_check = std::time::Instant::now();
            match self.track(scan).unwrap_or(Tracked::Waiting) {
                Tracked::Waiting => return Ok(false),
                Tracked::Running => {
                    self.game_seen = true;
                    return Ok(false);
                }
                Tracked::Exited => {
                    tracing::info!(app = %self.name, "the game exited");
                    return Ok(true);
                }
                Tracked::Unknown => {
                    if !self.detached {
                        tracing::info!(app = %self.name, "waiting for the game to appear; tracking continues while the stream stays open");
                        self.detached = true;
                    }
                    return Ok(false);
                }
            }
        }
        if self.detached {
            return Ok(false);
        }
        let Some(child) = self.child.as_ref() else {
            return Ok(false);
        };
        let code = child.exit_code()?;
        // The job's children only matter once the main program has exited. On desktops
        // without delegated cgroups this also saves a full /proc scan on every poll.
        let waiting = code.is_some() && self.wait_all && child.active_processes()? != 0;
        match exit_action(self.auto_detach, self.started.elapsed(), code, waiting) {
            ExitAction::Running => Ok(false),
            ExitAction::Detached(error) => {
                self.detached = true;
                tracing::info!(app=%self.name,"application launcher exited; retaining its streaming session");
                if let Some(code) = error {
                    butterpollo_win_io::tray::launch_error(&self.name, code, game);
                }
                Ok(false)
            }
            ExitAction::Finished => {
                if code.is_some_and(super::focus::missing_command) {
                    butterpollo_win_io::tray::launch_error(&self.name, 9009, game);
                }
                Ok(true)
            }
        }
    }
    /// Return true, once, when an app that closes on pause has had no game
    /// transport for its close delay.
    pub fn connection_state(&mut self, connected: bool, now: Instant) -> bool {
        if self.connected != connected {
            self.connected = connected;
            self.left = (!connected && self.terminate_on_pause).then_some(now);
            // An app closed at once runs no pause command; one that waits does.
            let closing = self.left.is_some() && self.close_delay.is_zero();
            if !closing && let Some(events) = &self.state_events {
                events.send(connected);
            }
        }
        self.left
            .take_if(|left| now.saturating_duration_since(*left) >= self.close_delay)
            .is_some()
    }
}

/// Whether Steam runs. No test may command the one of the PC it runs on.
pub(crate) fn steam_runs() -> bool {
    !cfg!(any(test, feature = "test-support")) && butterpollo_win_io::steam::is_running()
}

impl Drop for RunningApp {
    fn drop(&mut self) {
        self.stop();
    }
}
