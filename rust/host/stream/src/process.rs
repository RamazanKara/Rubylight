//! Application launch, process tracking, foreground focus, and command hooks.
use anyhow::{Result, bail};
use butterpollo_session::state::{App, PrepCommand};
use butterpollo_win_io::process::{CommandCancellation, Process};
#[cfg(test)]
use std::collections::BTreeSet;
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

mod big_picture;
mod commands;
mod focus;
mod frame_generation;
mod launch;
mod lifecycle;
#[cfg(test)]
mod parity_tests;
pub mod split_games;

#[cfg(test)]
use commands::client_stream_environment;
#[cfg(test)]
pub(crate) use commands::expand;
pub use commands::{ClientCommands, MenuRun, app_bool, exit_timeout, pc_command, pc_command_names};
use commands::{StateCommands, directory, inferred_working_dir, start_state_commands};

#[cfg(test)]
use focus::{ExitAction, exit_action, focus_candidates, foreign_game, started_from_desktop};
use focus::{Focus, game_trees, only_opens_launchers};
pub use focus::{FocusSnapshot, ForegroundCheck, ForegroundVerdict, ProcessScan, curtain_window};
pub(crate) use focus::{store_client, watches_program};
pub(crate) use frame_generation::Waits;

pub(crate) use launch::SDL_GAMEPAD_ARG;
#[cfg(target_os = "linux")]
pub(crate) use launch::launch_after_prep;
#[cfg(any(test, feature = "test-support"))]
pub use launch::launch_with_environment;
#[cfg(windows)]
pub(crate) use launch::runs_commands;
pub use launch::{BACKGROUND_ARG, LAUNCH_STOPPED, STEAM_BIG_PICTURE_ARG, launch, opens_desktop};
use launch::{prep_failure, starts_command, wait_failure};
pub(crate) use lifecycle::steam_runs;

fn imported_action(app: &App) -> Result<Option<butterpollo_session::library::Launch>> {
    app.extra
        .get("launcher-launch")
        .filter(|_| {
            app.extra
                .get("launcher-command")
                .and_then(serde_json::Value::as_str)
                == Some(app.cmd.as_str())
        })
        .map(|action| {
            serde_json::from_value::<butterpollo_session::library::Launch>(action.clone())
        })
        .transpose()
        .map_err(Into::into)
}

/// Only claim the dedicated Steam installation, never a library root or a
/// shared games folder passed along with a numeric Steam ID.
fn numeric_steam_folder(app: &App, folder: &str) -> bool {
    if !app.extra.contains_key("steam-install-dir")
        || !Path::new(folder).is_absolute()
        || butterpollo_session::network_path::refused(folder).is_some()
        || folder
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
    {
        return false;
    }
    let key = |path: &str| {
        let mut path = path.trim_end_matches(['/', '\\']).replace('\\', "/");
        if cfg!(windows) {
            path.make_ascii_lowercase();
        }
        path
    };
    let path = key(folder);
    let Some((common, game)) = path.rsplit_once('/') else {
        return false;
    };
    let Some(library) = common.strip_suffix("/steamapps/common") else {
        return false;
    };
    !game.trim().is_empty()
        && !library.is_empty()
        && app
            .extra
            .get("steam-library-path")
            .is_none_or(|saved| saved.as_str().is_some_and(|root| key(root) == library))
}

#[cfg(target_os = "linux")]
pub(crate) fn steam_launch(app: &App) -> Result<bool> {
    Ok(butterpollo_win_io::process::steam_command(
        &app.cmd,
        imported_action(app)?.as_ref(),
    ))
}

pub struct RunningApp {
    pub id: u32,
    pub name: String,
    pub child: Option<Process>,
    /// Whether this app is a "Two games on one TV" split-games pair.
    pair: bool,
    #[cfg(windows)]
    pub(crate) pair_notices: Option<butterpollo_win_io::split_games::Notices>,
    pub owner: String,
    /// The devices that streamed it, its owner among them, each by its first screen's id: the ones
    /// with a stream of it to come back to. Continue here empties it, as the game is one device's
    /// from then on. A guest's place is kept apart ([`crate::multiclient`]).
    pub streamed_by: std::collections::BTreeSet<String>,
    /// The identity of the virtual display the game is on, as streams lease it:
    /// not the owner's as such, since a press moves the owner while the game
    /// stays. None on a physical display, or before a stream showed it (a game
    /// the console started).
    pub display: Option<String>,
    /// The PC's monitor its owner streams or streamed last, which is the one its guests see. None
    /// on a virtual display, or before a stream showed it.
    pub monitor: Option<crate::display_session::PlayersMonitor>,
    /// A Linux preparation command brought this connector online. Keep
    /// selecting it while the game runs, including before the first PLAY.
    #[cfg(target_os = "linux")]
    pub(crate) command_monitor: Option<String>,
    #[cfg(windows)]
    pub(crate) displaced: Option<butterpollo_win_io::window_placement::Displaced>,
    pub generation: String,
    pub background: bool,
    undo: Vec<PrepCommand>,
    working: String,
    environment: BTreeMap<String, String>,
    started: std::time::Instant,
    auto_detach: bool,
    wait_all: bool,
    detached: bool,
    pub allow_client_commands: bool,
    /// The app's own stream-menu commands (`menu-cmd`), listed after the host-wide
    /// `server_cmd` ones, and whether the app hides those (`exclude-global-menu-cmd`).
    pub menu_commands: Vec<butterpollo_input_policy::menu_commands::MenuCommand>,
    pub exclude_global_menu: bool,
    /// The app's menu commands that ran, undone when the app stops.
    menu_undo: butterpollo_input_policy::menu_commands::UndoLog,
    terminate_on_pause: bool,
    /// How long after the last device leaves such an app is closed.
    close_delay: Duration,
    /// When that device left, until the app is told to close or one returns.
    left: Option<Instant>,
    connected: bool,
    state_events: Option<StateCommands>,
    exit_timeout: Duration,
    /// The launching device's game settings files, swapped in; they go back once the app's
    /// processes are closed.
    settings_swap: Option<crate::game_settings::Swap>,
    /// Told once the app's processes have stopped, before its undo commands.
    processes_stopped: Option<std::sync::mpsc::Sender<()>>,
    /// A test's pause before that notice, standing in for a game whose close
    /// takes longer than the shutdown's audio wait.
    #[cfg(test)]
    pub stop_delay: Option<std::time::Duration>,
    /// When the game's programs were last recorded for [`Self::settings_swap`].
    settings_watch: std::time::Instant,
    /// An app launched before anyone signed in, started once a user does.
    pub deferred: Option<(App, HashMap<String, String>)>,
    /// The Windows user SID that a deferred launch is bound to, when known: it never runs
    /// under another Windows user's token.
    pub deferred_sid: Option<String>,
    deferred_check: std::time::Instant,
    /// The device that came back to it by itself after a Windows session switch, and for whom: it
    /// starts for nobody else ([`crate::session_return`]).
    pub returned: Option<(
        String,
        butterpollo_session::session::session_return::Returned,
    )>,
    /// A game Steam starts, followed through its install folder.
    steam: Option<butterpollo_session::steam::Tracker>,
    #[cfg(target_os = "linux")]
    marker: Option<butterpollo_win_io::library::Marker>,
    steam_check: std::time::Instant,
    /// Stream-scoped Steam Big Picture state machine (entered before Steam library games,
    /// closed on terminal app teardown when Steam is still running).
    steam_big_picture: butterpollo_session::steam_big_picture::State,
    /// Profile directory holding `steam-big-picture.json` while stream-scoped Big Picture is active.
    steam_big_picture_dir: Option<std::path::PathBuf>,
    /// The Steam Big Picture entry, which ends when the player closes Big Picture.
    big_picture: Option<big_picture::BigPicture>,
    /// A game Playnite starts.
    playnite: Option<crate::playnite::Launch>,
    /// Playnite's fullscreen mode, closed when the app stops.
    playnite_fullscreen: bool,
    /// Lossless Scaling for the game.
    lossless: Option<crate::lossless::Session>,
    /// The saved choice of generated frames does not run in this game.
    frame_generation_waits: Option<Waits>,
    /// Why Lossless Scaling does not run for this game, though it was asked to.
    frame_generation_failed: Option<crate::lossless::Cause>,
    /// Generated frames were switched on in the stream's menu and have not run since.
    frame_generation_asked: bool,
    /// Whether the app starts a program, and when its own command started, after the
    /// preparation commands (100 ns since 1601, as process creation times).
    launches: bool,
    /// What the app list says of the entry ([`opens_desktop`]), before the host's preparation
    /// commands for every app joined its own.
    opens_desktop: bool,
    #[cfg(any(windows, test))]
    launched_at: u64,
    /// Fullscreen games on the stream's display that another program, such
    /// as a store client, started after the launch (pid → creation time).
    /// Quitting closes them like the app's own processes.
    foreign: BTreeMap<u32, u64>,
    /// Keep [`Self::foreign`] running on stop (natural child exit, issue #197) while
    /// still letting `watch_game` hand its PIDs to swapped settings files.
    keep_foreign: bool,
    /// An orphaned game an earlier host run left running with its settings files still swapped
    /// in (issue #187): this host did not start it, so it only records it, closes it when a
    /// client or the console asks, and has its files put back once it is gone. Its processes
    /// are [`Self::foreign`].
    adopted: bool,
    /// Fullscreen programs on that display found not to be such a game (pid →
    /// program), such as one the desktop started: never closed, and not
    /// looked at again.
    not_foreign: BTreeMap<u32, String>,
    /// The process whose [`ForegroundCheck`] runs.
    foreground_check: Option<u32>,
    /// The game's own process or window has been seen, so a launcher window is no longer
    /// standing in for it (`launcher_watch`).
    game_seen: bool,
    /// Every program the app starts only opens a launcher's own window (Steam Big Picture): the
    /// launcher is the app, so its windows are no prompt standing in for a game.
    launcher_only: bool,
    /// The launched game's window first seen, and the brings-back since (issue #131).
    focus: Option<Focus>,
    /// Detached for an intentional Windows user switch: `Drop`/`stop` leaves the running game,
    /// its undo commands, and its journaled `game_settings` swap untouched.
    detached_for_switch: bool,
}
/// The processes of this host's user session, among which a running app's
/// game processes are found: a launcher may run the same program for several
/// people signed in, and game ownership never crosses this session. Listing
/// them takes milliseconds: list them before locking `current_app`, which
/// console and launch requests wait on.
pub use butterpollo_win_io::process::session_processes;
impl RunningApp {
    /// Attach a swapped game-settings handle in tests.
    #[cfg(test)]
    pub(crate) fn set_settings_swap(&mut self, swap: crate::game_settings::Swap) {
        self.settings_swap = Some(swap);
    }

    /// Take the place of the placeholder a launch before sign-in left, as the same
    /// session: its generation, and the display the game's stream is on.
    pub fn take_place_of(&mut self, placeholder: &mut RunningApp, owner: String) {
        self.generation = placeholder.generation.clone();
        self.owner = owner;
        self.streamed_by = std::mem::take(&mut placeholder.streamed_by);
        self.display = placeholder.display.take();
        self.monitor = placeholder.monitor.take();
    }
    /// Id, name and owner for `app.started`, or none for a placeholder that
    /// waits for a sign-in to start, or a game adopted from an earlier host run (it never
    /// raised `app.started` after this host started).
    pub fn started_event(&self) -> Option<(u32, String, String)> {
        (self.deferred.is_none() && !self.adopted)
            .then(|| (self.id, self.name.clone(), self.owner.clone()))
    }
    /// Only established launch ownership can choose a game-audio target. In
    /// particular, never capture Steam/Playnite itself or an arbitrary foreground
    /// window when its game process has not been identified.
    /// `processes` is [`session_processes`], listed before the caller locked
    /// `current_app`.
    pub fn audio_root(
        &self,
        processes: &[butterpollo_session::steam::Process],
    ) -> Result<butterpollo_session::audio_scope::Identity> {
        butterpollo_session::audio_scope::root(&self.owned_processes(processes)?, processes)
    }
    /// The verified game processes and every process they started, whose
    /// devices game-only audio sets. None for an app without one (Desktop, a
    /// detached command).
    pub fn game_pids(&self) -> Result<Vec<u32>> {
        if !self.has_game_process() {
            return Ok(Vec::new());
        }
        let (owned, processes) = self.game_processes()?;
        Ok(game_trees(&owned, &processes))
    }
    /// The processes whose windows a background stream keeps on its display,
    /// identified as for game-only audio.
    pub fn window_processes(&self) -> Result<std::collections::BTreeSet<u32>> {
        let processes = session_processes()?;
        self.window_processes_in(&processes)
    }
    /// Same as [`window_processes`], using a process list captured outside the
    /// `current_app` lock.
    pub fn window_processes_in(
        &self,
        processes: &[butterpollo_session::steam::Process],
    ) -> Result<std::collections::BTreeSet<u32>> {
        let owned = self.owned_processes(processes)?;
        Ok(butterpollo_session::background::window_owners(
            &owned, processes,
        ))
    }
    /// Its game settings files' swap, for [`crate::game_settings::hand_over`].
    pub fn settings_handle(&self) -> Option<crate::game_settings::Handle> {
        self.settings_swap
            .as_ref()
            .map(crate::game_settings::Swap::handle)
    }
    /// The console put swap `id`'s files back while its adopted game still runs: the swap is
    /// gone from the journal, so stopping the app must not try to finish it again.
    /// The swap taken out and marked released, for the caller to drop after the
    /// locks it held (the `current_app` lock above all) have gone.
    pub(crate) fn released_settings(&mut self, id: &str) -> Option<crate::game_settings::Swap> {
        let mut swap = self.settings_swap.take()?;
        if swap.id() != id {
            self.settings_swap = Some(swap);
            return None;
        }
        swap.released();
        Some(swap)
    }
    /// Completed global and app preparation steps are recorded together for undo.
    /// An undo-only step did not run anything at launch.
    pub(crate) fn ran_prep_command(&self) -> bool {
        self.undo.iter().any(|prep| !prep.r#do.is_empty())
    }

    /// Whether the app is the desktop: it starts nothing, so every stream of it
    /// shows its own display.
    pub fn is_desktop(&self) -> bool {
        !self.launches && !self.has_game_process()
    }
    /// Whether devices may be told that this is the desktop, with no game to quit. A game that
    /// waits for someone to sign in shows it until then, but is none.
    pub fn is_only_desktop(&self) -> bool {
        self.is_desktop() && self.opens_desktop
    }
    /// The verified game processes (pid → creation time) among `processes`
    /// that Quick Suspend starts from; none for Desktop or a detached command.
    /// Exited job PIDs are skipped; live job processes whose creation time
    /// could not be read (protected/PPL) are kept with `started == 0` so
    /// `quick_suspend::policy::plan` reports `ProtectedProcess`.
    pub(crate) fn suspend_roots(
        &self,
        processes: &[butterpollo_session::steam::Process],
    ) -> Result<BTreeMap<u32, u64>> {
        if !self.has_game_process() {
            return Ok(BTreeMap::new());
        }
        if self.steam.is_some() || self.playnite.is_some() {
            return self.owned_processes(processes);
        }
        let mut owned = if let Some(child) = &self.child {
            #[cfg(target_os = "linux")]
            let ids = child.group().members_in(processes);
            #[cfg(any(windows, target_os = "macos"))]
            let ids = child.process_ids()?;
            job_suspend_roots(&ids, processes, inspect_job_pid)
        } else {
            BTreeMap::new()
        };
        owned.extend(
            self.foreign
                .iter()
                .filter(|&(_, &started)| started != 0)
                .map(|(&pid, &started)| (pid, started)),
        );
        Ok(owned)
    }
    /// Whether this app is a "Two games on one TV" split-games pair.
    pub(crate) fn is_pair(&self) -> bool {
        #[cfg(windows)]
        {
            self.pair || self.pair_notices.is_some()
        }
        #[cfg(not(windows))]
        {
            self.pair
        }
    }

    pub(super) fn can_keep_paused(&self) -> bool {
        self.has_game_process()
            && !self.is_pair()
            && !self.background
            && self.settings_swap.is_none()
            && self.deferred.is_none()
            && self.lossless.is_none()
            && !self.adopted
            && !self.terminate_on_pause
    }

    #[cfg(test)]
    pub(crate) fn set_pair_for_test(&mut self) {
        self.pair = true;
    }

    #[cfg(all(test, windows))]
    pub(crate) fn set_game_for_test(&mut self, processes: BTreeMap<u32, u64>) {
        self.foreign = processes;
    }

    pub(crate) fn has_game_process(&self) -> bool {
        self.steam.is_some()
            || self.playnite.is_some()
            || self.child.is_some()
            || !self.foreign.is_empty()
    }
    /// The processes whose windows may come back after a display's departure
    /// minimised them. None for a background game, whose windows stay out of the
    /// PC's way, or an app with no game process to name (Desktop, a detached command).
    pub fn departure_windows(&self) -> Result<std::collections::BTreeSet<u32>> {
        if self.background || !self.has_game_process() {
            return Ok(Default::default());
        }
        self.window_processes()
    }
    /// The verified game processes (pid → creation time) and this session's
    /// process list.
    fn game_processes(
        &self,
    ) -> Result<(BTreeMap<u32, u64>, Vec<butterpollo_session::steam::Process>)> {
        let processes = session_processes()?;
        Ok((self.owned_processes(&processes)?, processes))
    }
    /// The verified game processes (pid → creation time) among `processes`.
    fn owned_processes(
        &self,
        processes: &[butterpollo_session::steam::Process],
    ) -> Result<BTreeMap<u32, u64>> {
        let owned = if let Some(tracker) = &self.steam {
            tracker.tracked.clone()
        } else if let Some(playnite) = &self.playnite {
            playnite.audio_processes(processes)?
        } else {
            let mut owned: BTreeMap<u32, u64> = if let Some(child) = &self.child {
                #[cfg(target_os = "linux")]
                let ids = child.group().members_in(processes);
                #[cfg(any(windows, target_os = "macos"))]
                let ids = child.process_ids()?;
                processes
                    .iter()
                    .filter(|p| ids.contains(&p.pid) && p.started != 0)
                    .map(|p| (p.pid, p.started))
                    .collect()
            } else if self.foreign.is_empty() {
                anyhow::bail!(
                    "this app has no owned game process; game-only audio and background streaming are unavailable for Desktop or detached commands"
                );
            } else {
                BTreeMap::new()
            };
            owned.extend(self.foreign.iter().map(|(&pid, &started)| (pid, started)));
            owned
        };
        Ok(owned)
    }
    /// The app's fields as a launch starts with them, before its preparation and start: a game
    /// this host starts, or one it adopts because a crash left it running ([`Self::adopted`]).
    fn base(app: &App, environment: BTreeMap<String, String>) -> Self {
        Self {
            id: app.id(),
            name: app.name.clone(),
            child: None,
            pair: false,
            #[cfg(windows)]
            pair_notices: None,
            owner: environment
                .get("SUNSHINE_CLIENT_UUID")
                .cloned()
                .unwrap_or_default(),
            streamed_by: Default::default(),
            display: None,
            monitor: None,
            #[cfg(target_os = "linux")]
            command_monitor: None,
            #[cfg(windows)]
            displaced: None,
            generation: uuid::Uuid::new_v4().to_string(),
            background: false,
            undo: vec![],
            working: if app.working_dir.trim().is_empty() {
                inferred_working_dir(&app.cmd, app_bool(app, "elevated", false))
            } else {
                app.working_dir.clone()
            },
            environment,
            started: std::time::Instant::now(),
            auto_detach: app_bool(app, "auto-detach", true),
            wait_all: app_bool(app, "wait-all", true),
            detached: false,
            allow_client_commands: app_bool(app, "allow-client-commands", true),
            menu_commands: app
                .extra
                .get(butterpollo_input_policy::menu_commands::APP_KEY)
                .map(|list| butterpollo_input_policy::menu_commands::entries(list, true))
                .unwrap_or_default(),
            exclude_global_menu: app_bool(
                app,
                butterpollo_input_policy::menu_commands::EXCLUDE_GLOBAL_KEY,
                false,
            ),
            menu_undo: Default::default(),
            terminate_on_pause: app_bool(app, "terminate-on-pause", false),
            close_delay: Duration::ZERO,
            left: None,
            connected: false,
            state_events: None,
            deferred: None,
            deferred_sid: None,
            deferred_check: std::time::Instant::now(),
            returned: None,
            steam: None,
            #[cfg(target_os = "linux")]
            marker: None,
            steam_check: std::time::Instant::now(),
            steam_big_picture: butterpollo_session::steam_big_picture::State::default(),
            steam_big_picture_dir: None,
            big_picture: big_picture::BigPicture::of(app),
            playnite: None,
            playnite_fullscreen: false,
            lossless: None,
            frame_generation_waits: None,
            frame_generation_failed: None,
            frame_generation_asked: false,
            launches: starts_command(app),
            opens_desktop: opens_desktop(app),
            #[cfg(any(windows, test))]
            launched_at: butterpollo_win_io::process::now(),
            foreign: BTreeMap::new(),
            keep_foreign: false,
            adopted: false,
            not_foreign: BTreeMap::new(),
            foreground_check: None,
            game_seen: false,
            launcher_only: only_opens_launchers(app),
            focus: None,
            detached_for_switch: false,
            exit_timeout: exit_timeout(app, &butterpollo_config::config::Config::default()),
            settings_swap: None,
            settings_watch: std::time::Instant::now(),
            processes_stopped: None,
            #[cfg(test)]
            stop_delay: None,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }
    pub fn with_environment(app: &App, environment: BTreeMap<String, String>) -> Result<Self> {
        Self::with_environment_cancellable(app, environment, None)
    }
    /// A game an earlier host run left running with its settings files still swapped in (issue
    /// #187): `processes` are its verified processes (id → creation time), closed as a store
    /// client's game is, and `swap` is the journaled swap to finish once it is gone. Nothing is
    /// prepared or undone: this host did not start it.
    pub fn adopted(
        app: &App,
        owner: String,
        processes: BTreeMap<u32, u64>,
        swap: crate::game_settings::Swap,
    ) -> Self {
        let mut running = Self::base(app, BTreeMap::new());
        running.owner = owner;
        running.foreign = processes;
        running.settings_swap = Some(swap);
        running.adopted = true;
        running
    }
    /// As `with_environment`; `cancel` ends a running preparation command and fails the
    /// launch with [`LAUNCH_STOPPED`] before the next one or the app starts. The commands that
    /// finished are undone, as on any failed launch.
    pub fn with_environment_cancellable(
        app: &App,
        environment: BTreeMap<String, String>,
        cancel: Option<&CommandCancellation>,
    ) -> Result<Self> {
        Self::with_environment_cancellable_grace(app, environment, cancel, Duration::from_secs(5))
    }
    /// As [`Self::with_environment_cancellable`], applying `exit_grace` to any launcher game
    /// process tracker (`game_exit_grace_secs`).
    pub(super) fn with_environment_cancellable_grace(
        app: &App,
        environment: BTreeMap<String, String>,
        cancel: Option<&CommandCancellation>,
        exit_grace: Duration,
    ) -> Result<Self> {
        Self::with_environment_cancellable_options(
            app,
            environment,
            cancel,
            exit_grace,
            None,
            false,
            #[cfg(target_os = "linux")]
            || Ok(()),
            #[cfg(windows)]
            "",
        )
    }
    /// As [`Self::with_environment_cancellable_grace`], optionally entering stream-scoped Steam
    /// Big Picture (persisting a crash journal in `steam_big_picture_dir`) before launching.
    pub(super) fn with_environment_cancellable_options(
        app: &App,
        environment: BTreeMap<String, String>,
        cancel: Option<&CommandCancellation>,
        exit_grace: Duration,
        steam_big_picture_dir: Option<std::path::PathBuf>,
        sdl_gamepad: bool,
        #[cfg(target_os = "linux")] after_prep: impl FnOnce() -> Result<()>,
        #[cfg(windows)] split_output: &str,
    ) -> Result<Self> {
        #[cfg(not(windows))]
        split_games::check_app(app)?;
        #[cfg(windows)]
        let pair = split_games::check_app(app)?;
        let stopped = || cancel.is_some_and(CommandCancellation::requested);
        let mut running = Self::base(app, environment);
        let commands: Vec<PrepCommand> = serde_json::from_value(
            app.extra
                .get("state-cmd")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([])),
        )?;
        if !commands.is_empty() {
            let (sender, receiver) = std::sync::mpsc::channel::<bool>();
            let cancel = Arc::new(CommandCancellation::new()?);
            let stopping = cancel.clone();
            let mut environment = running.environment.clone();
            let working = running.working.clone();
            let worker = std::thread::Builder::new()
                .name("app-state-commands".into())
                .spawn(move || {
                    for active in receiver {
                        if stopping.requested() {
                            break;
                        }
                        environment.insert(
                            "APOLLO_APP_STATUS".into(),
                            if active { "RESUMING" } else { "PAUSING" }.into(),
                        );
                        start_state_commands(&commands, active, &environment, |cmd, elevated| {
                            Process::shell_detached(
                                cmd,
                                directory(&working),
                                elevated,
                                &environment,
                            )
                        });
                    }
                })?;
            running.state_events = Some(StateCommands {
                sender: Some(sender),
                cancel,
                worker: Some(worker),
            });
        }
        for (index, prep) in app.prep.iter().enumerate() {
            if stopped() {
                bail!(LAUNCH_STOPPED);
            }
            if !prep.r#do.is_empty() {
                let began = std::time::Instant::now();
                let child = Process::shell_leaving_children(
                    &prep.r#do,
                    directory(&running.working),
                    prep.elevated,
                    &running.environment,
                )
                .map_err(|error| {
                    prep_failure(&app.name, index, &format!("could not start ({error:#})"))
                })?;
                let waited = match cancel {
                    Some(cancel) => child.wait_cancellable(Duration::from_secs(120), cancel),
                    None => child.wait(Duration::from_secs(120)).map(Some),
                };
                let code = waited.map_err(|error| {
                    tracing::warn!(%error, app = %app.name, "preparation command wait failed");
                    wait_failure(&app.name, index, stopped())
                })?;
                // Ended by a stop: this command's own undo does not run, the earlier ones' do.
                let Some(code) = code else {
                    bail!(LAUNCH_STOPPED);
                };
                // A slow preparation command is often what a launch waits for.
                tracing::info!(
                    app = %app.name,
                    command = index + 1,
                    code,
                    ms = began.elapsed().as_millis() as u64,
                    "preparation command timing"
                );
                // Failed: the launch is cancelled and this command's undo is never queued, so what
                // it started ends with it when `child` drops, like after a stop or a timeout.
                if code != 0 {
                    return Err(prep_failure(
                        &app.name,
                        index,
                        &format!("ended with exit code {code}"),
                    ));
                }
                // Ended by itself with exit code 0: what it started and left running stays
                // (issue 135).
                child.leave_children_running_or_warn();
            }
            running.undo.push(prep.clone());
        }
        if stopped() {
            bail!(LAUNCH_STOPPED);
        }
        // The undo stack is complete. If the requested output never appears,
        // dropping it here restores the desktop before any game is started.
        #[cfg(target_os = "linux")]
        {
            after_prep()?;
            // The Linux display lease installs the cap. A prep command can
            // create its monitor, so only now is the game's cap file known.
            for (name, value) in
                butterpollo_win_io::limiter::game_environment(running.environment.keys())
            {
                running.environment.insert(name.into(), value);
            }
            if stopped() {
                bail!(LAUNCH_STOPPED);
            }
        }
        // A program the preparation commands left running is never taken for a game another
        // program started.
        #[cfg(any(windows, test))]
        {
            running.launched_at = butterpollo_win_io::process::now();
        }
        let imported = imported_action(app)?;
        // Launchers start games outside this app's job. Track only new game
        // processes so closing a stream cannot terminate a shared launcher.
        let folder = app
            .extra
            .get("steam-install-dir")
            .or_else(|| app.extra.get("launcher-install-dir"))
            .and_then(serde_json::Value::as_str)
            .filter(|folder| !folder.trim().is_empty())
            .filter(|folder| {
                // A saved Steam ID may be a JSON number. The command only asks the
                // client to start the game, so its job alone cannot close the game.
                imported.is_some()
                    || (!app.cmd.trim().is_empty()
                        && app.extra.get("steam-id").is_some_and(|id| {
                            id.is_string()
                                || (id
                                    .as_u64()
                                    .is_some_and(|id| (1..=u64::from(u32::MAX)).contains(&id))
                                    && numeric_steam_folder(app, folder))
                        }))
            });
        #[cfg(target_os = "linux")]
        let game_folder = folder
            .filter(|_| {
                imported
                    .as_ref()
                    .is_none_or(butterpollo_win_io::library::shared)
            })
            .and_then(butterpollo_win_io::library::game_folder);
        #[cfg(target_os = "linux")]
        let folder = {
            running.marker = butterpollo_win_io::library::Marker::of(app, imported.as_ref());
            // Some stores install a launcher or emulator in a shared directory. With no
            // dedicated folder, only a new process with the requested game's id is a seed.
            game_folder
                .as_deref()
                .or_else(|| running.marker.is_some().then_some(""))
        };
        // A ROM's folder is shared. With no saved folder a direct import still has the
        // program we start below. In both cases follow only that seed and its children.
        #[cfg(windows)]
        let folder = {
            use butterpollo_session::library::{Launch, Source};
            let source = app
                .extra
                .get("launcher-source")
                .and_then(serde_json::Value::as_str);
            let direct = folder.is_none()
                && [
                    Source::Local.key(),
                    Source::Rom.key(),
                    Source::Emulator.key(),
                ]
                .contains(&source.unwrap_or_default())
                && matches!(&imported, Some(Launch::Program { program, .. }) if focus::watches_program(program));
            if direct
                || (folder.is_some()
                    && matches!(
                        source,
                        Some(s) if s == Source::Rom.key() || s == Source::Emulator.key()
                    ))
            {
                Some("")
            } else {
                folder
            }
        };
        if let Some(folder) = folder {
            match session_processes() {
                Ok(before) => {
                    running.steam = Some(
                        butterpollo_session::steam::Tracker::new(
                            &before,
                            folder,
                            Duration::from_secs(15),
                        )
                        .with_exit_grace(exit_grace),
                    )
                }
                Err(error) => tracing::warn!(%error, "Game tracking unavailable"),
            }
        }
        let headless = cfg!(target_os = "linux") && app_bool(app, "gamescope", false);
        if let Some(dir) = steam_big_picture_dir.filter(|_| !headless) {
            let app_json = serde_json::to_value(app).unwrap_or(serde_json::Value::Null);
            let eligible = butterpollo_session::steam_big_picture::should_enter(
                true,
                &app_json,
                false,
                false,
                running.launcher_only,
            );
            if running
                .steam_big_picture
                .on_launch(eligible, running.id, &running.generation)
                == butterpollo_session::steam_big_picture::Action::Open
            {
                let entered_at_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                let journal = butterpollo_session::steam_big_picture::Journal {
                    app_id: running.id,
                    generation: running.generation.clone(),
                    entered_at_ms,
                };
                if let Err(error) = journal.write(&dir) {
                    tracing::warn!(%error, "could not write Steam Big Picture recovery journal");
                }
                running.steam_big_picture_dir = Some(dir);
                tracing::info!(app = %running.name, "entering stream-scoped Steam Big Picture");
                if let Err(error) = Process::shell_detached(
                    butterpollo_session::steam_big_picture::OPEN_URI,
                    directory(&running.working),
                    false,
                    &running.environment,
                ) {
                    tracing::warn!(%error, app = %running.name, "failed to open Steam Big Picture before launch");
                    // Clear state and journal since opening failed.
                    let _ = running.steam_big_picture.on_terminal_teardown(false);
                    if let Some(journal_dir) = running.steam_big_picture_dir.take() {
                        let _ =
                            butterpollo_session::steam_big_picture::Journal::clear(&journal_dir);
                    }
                }
            }
        }
        // A detached command may be the whole game launch. With a main
        // command, detached helpers keep the original environment.
        #[cfg(windows)]
        if let Some(pair) = pair {
            running.start_pair(&pair, split_output, sdl_gamepad, cancel)?;
            return Ok(running);
        }
        let game_environment = launch::game_environment(
            &running.environment,
            sdl_gamepad
                && running.launches
                && !matches!(
                    imported,
                    Some(butterpollo_session::library::Launch::Uri { .. })
                ),
        );
        #[cfg(target_os = "linux")]
        if headless {
            running.child = Some(Process::gamescope(
                app,
                imported.as_ref(),
                directory(&running.working),
                &game_environment,
                cancel,
            )?);
            running.auto_detach = false;
            running.wait_all = false;
            running.started = std::time::Instant::now();
            return Ok(running);
        }
        if let Some(commands) = app
            .extra
            .get("detached")
            .and_then(serde_json::Value::as_array)
        {
            for command in commands {
                let command = command
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("detached command must be a string"))?;
                Process::shell_detached(
                    command,
                    directory(&running.working),
                    app_bool(app, "elevated", false),
                    if app.cmd.trim().is_empty() {
                        &game_environment
                    } else {
                        &running.environment
                    },
                )?;
            }
        }
        if let Some(action) = imported {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                running.child = butterpollo_win_io::library::launch(
                    &action,
                    directory(&running.working),
                    app_bool(app, "elevated", false),
                    &game_environment,
                )?;
            }
            #[cfg(windows)]
            {
                let started = butterpollo_win_io::library::launch(
                    &action,
                    directory(&running.working),
                    app_bool(app, "elevated", false),
                    &game_environment,
                )?;
                if let butterpollo_session::library::Launch::Program { program, .. } = &action
                    && focus::watches_program(program)
                    && let Some(tracker) = running.steam.as_mut()
                {
                    tracker.seed(started.pid, started.started(), program);
                }
            }
        } else if !app.cmd.is_empty() {
            let target = butterpollo_win_io::process::command_target(&app.cmd);
            // The app starts with the user's token; a SYSTEM host cannot
            // judge a mapped drive or network share the user can open.
            if ((cfg!(windows)
                && target.to_ascii_lowercase().ends_with(".exe")
                && !target.contains(['%', '!', '^']))
                || (cfg!(any(target_os = "linux", target_os = "macos"))
                    && !target.contains(['$', '\\', '`', '*', '?', '[', ';', '|', '&', '>', '<'])))
                && Path::new(target).is_absolute()
                && butterpollo_win_io::files::local_volume(Path::new(target))
                && !Path::new(target).is_file()
            {
                bail!("application executable not found: {target}");
            }
            let command = if let Some(output) = app
                .extra
                .get("output")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
            {
                if output.contains(['\0', '\r', '\n', '"', '%', '!']) {
                    bail!("application output path contains shell metacharacters");
                }
                // Where a program's output goes to be dropped.
                const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
                let output = if output == "null" { NOWHERE } else { output };
                if output != NOWHERE
                    && let Some(parent) = Path::new(output)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                {
                    butterpollo_win_io::process::create_dir_all_for_user(
                        parent,
                        app_bool(app, "elevated", false),
                    )?;
                }
                redirected_command(&app.cmd, output)
            } else {
                app.cmd.clone()
            };
            let elevated = app_bool(app, "elevated", false);
            #[cfg(windows)]
            let game_environment = if elevated
                && Path::new(target).file_name().is_some_and(|name| {
                    name.eq_ignore_ascii_case(butterpollo_session::nucleus::install::EXECUTABLE)
                }) {
                let env = butterpollo_win_io::nucleus::session::split_screen_environment(
                    &game_environment,
                )?;
                if let Some(folder) = Path::new(target).parent() {
                    butterpollo_win_io::nucleus::session::prepare_split_screen_folder(folder);
                }
                std::borrow::Cow::Owned(env)
            } else {
                game_environment
            };
            running.child = Some(Process::shell(
                &command,
                directory(&running.working),
                elevated,
                &game_environment,
            )?);
        }
        running.started = std::time::Instant::now();
        Ok(running)
    }
    /// A Steam game looked for in `install_dir`, with its first look due.
    #[cfg(test)]
    pub fn track_steam(&mut self, install_dir: &str) {
        self.steam = Some(butterpollo_session::steam::Tracker::new(
            &[],
            install_dir,
            Duration::ZERO,
        ));
        self.steam_check = std::time::Instant::now() - Duration::from_secs(2);
    }
    /// As an app that started a program, without starting one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn mark_launching(&mut self) {
        self.launches = true;
    }
    /// The processes the Steam game's tracker follows.
    #[cfg(test)]
    pub fn steam_tracked(&self) -> Vec<u32> {
        self.steam.as_ref().map_or_else(Vec::new, |tracker| {
            tracker.tracked.keys().copied().collect()
        })
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn mark_game_seen(&mut self) {
        self.game_seen = true;
    }
}

/// Classification of a job PID whose creation time was unavailable (`started == 0`)
/// in the process snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobPidState {
    Running(u64),
    Exited,
    Protected,
}

fn inspect_job_pid(pid: u32) -> JobPidState {
    let started = butterpollo_win_io::process::creation_time(pid);
    if started != 0 {
        return JobPidState::Running(started);
    }
    // If `usage` succeeds, `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` succeeded
    // while `creation_time` returned 0, which only happens for an exited zombie process.
    // If `process_session` fails, the PID is already gone. Otherwise it is live and protected.
    if butterpollo_win_io::process::usage(pid).is_some()
        || butterpollo_win_io::process::process_session(pid).is_err()
    {
        JobPidState::Exited
    } else {
        JobPidState::Protected
    }
}

/// Resolves Quick Suspend root PIDs for an owned Windows Job Object: verified
/// running processes keep their start time, exited job PIDs (e.g. bootstrappers)
/// are skipped, and live unreadable/protected PIDs are recorded with `started == 0`
/// so `policy::plan` reports `ProtectedProcess` instead of `NoOwnedProcess`.
fn job_suspend_roots(
    ids: &[u32],
    processes: &[butterpollo_session::steam::Process],
    mut inspect: impl FnMut(u32) -> JobPidState,
) -> BTreeMap<u32, u64> {
    let mut owned = BTreeMap::new();
    for &pid in ids {
        if pid == 0 {
            continue;
        }
        if let Some(p) = processes.iter().find(|p| p.pid == pid)
            && p.started != 0
        {
            owned.insert(pid, p.started);
            continue;
        }
        match inspect(pid) {
            JobPidState::Running(started) if started != 0 => {
                owned.insert(pid, started);
            }
            JobPidState::Running(_) | JobPidState::Exited => {}
            JobPidState::Protected => {
                owned.insert(pid, 0);
            }
        }
    }
    owned
}

/// Wraps `cmd` with output redirection after applying `shell_command` so URI
/// schemes (`steam://`, `ms-settings:`) and `.lnk`/document targets still open
/// through `cmd /c start` instead of having a leading `(` break scheme parsing.
pub(crate) fn redirected_command(cmd: &str, output: &str) -> String {
    let inner = butterpollo_win_io::process::shell_command(cmd);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        // POSIX shells still perform substitutions in double quotes.
        let output = output.replace('\'', "'\\''");
        format!("({inner}) 1>>'{output}' 2>&1")
    }
    #[cfg(windows)]
    format!("({inner}) 1>>\"{output}\" 2>&1")
}

#[cfg(test)]
mod tests;
