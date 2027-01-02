//! PlayCaddy fullscreen entry management, status, and stream launch lifecycle.

use crate::state::Shared;
use anyhow::{Context, Result};
use butterpollo_session::{
    library,
    playcaddy::{self, Settings},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static RUNNING: AtomicBool = AtomicBool::new(false);

struct RunningGuard(&'static AtomicBool);
impl RunningGuard {
    fn acquire(flag: &'static AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(flag))
    }
}
impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Reconciles the managed `PlayCaddy (Fullscreen)` entry when PlayCaddy is installed.
/// Deferred while streaming.
pub fn watch(h: &Shared) {
    if crate::updater::streaming(h) {
        return;
    }
    let settings = Settings::from_config(&h.config.read().unwrap());
    let Some(_running) = RunningGuard::acquire(&RUNNING) else {
        return;
    };
    #[cfg(windows)]
    let found = if settings.enabled {
        let running = butterpollo_win_io::playcaddy::running();
        butterpollo_win_io::playcaddy::installation_found(
            &h.directory,
            running.as_ref().map(|(_, program)| program.as_path()),
        )
    } else {
        Some(false)
    };
    #[cfg(not(windows))]
    let found = Some(false);
    refresh_fullscreen(h, &settings, found, cfg!(windows));
}

fn refresh_fullscreen(h: &Shared, settings: &Settings, found: Option<bool>, supported: bool) {
    if supported && settings.enabled && found.is_none() {
        return;
    }
    let found = found.unwrap_or(false);
    let wants =
        |document: &Value| supported && playcaddy::wants_fullscreen(settings, found, document);
    h.reload_apps();
    let wanted = wants(&h.app_document.read().unwrap());
    if playcaddy::fullscreen_entry_due(&h.apps.read().unwrap(), wanted)
        && let Err(error) = crate::steam::update_library(h, |apps, doc| {
            playcaddy::fullscreen_entry(apps, wants(doc))
        })
    {
        tracing::warn!(%error, "the PlayCaddy fullscreen app could not be updated");
    }
}

fn entry_present(h: &Shared) -> bool {
    h.apps
        .read()
        .unwrap()
        .iter()
        .any(|app| serde_json::to_value(app).is_ok_and(|v| playcaddy::is_entry(&v)))
}

/// `GET /api/playcaddy/status`.
pub fn status(h: &Shared) -> Value {
    let settings = Settings::from_config(&h.config.read().unwrap());
    let active = butterpollo_win_io::playcaddy::running().is_some();
    let available = active || butterpollo_win_io::playcaddy::install_dir(&h.directory).is_some();
    json!({
        "status": true,
        "supported": cfg!(windows),
        "enabled": settings.enabled,
        "available": available,
        "active": active,
        "entry_present": entry_present(h),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Quit {
    Leave,
    Restore,
    Close,
}

fn on_quit(borrowed: bool, shutting_down: bool, active_desktop: bool, still_running: bool) -> Quit {
    if shutting_down {
        Quit::Leave
    } else if borrowed && active_desktop && still_running {
        Quit::Restore
    } else {
        Quit::Close
    }
}

fn parent_folder(exe: &Path) -> Option<&str> {
    let raw = exe.to_str()?;
    let trimmed = raw.trim_end_matches(['\\', '/']);
    trimmed
        .rsplit_once(['\\', '/'])
        .map(|(dir, _)| dir)
        .filter(|dir| !dir.is_empty())
}

fn same_install_dir(exe: &Path, expected_dir: Option<&Path>) -> bool {
    let Some(expected) = expected_dir else {
        return true;
    };
    let b = expected.to_string_lossy();
    let matched = parent_folder(exe).is_some_and(|a| library::same_folder(a, &b));
    matched
        || exe
            .parent()
            .and_then(|actual| actual.canonicalize().ok())
            .zip(expected.canonicalize().ok())
            .is_some_and(|(ca, cb)| {
                library::same_folder(&ca.to_string_lossy(), &cb.to_string_lossy())
            })
}

const START_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const EXIT_GRACE: Duration = Duration::from_secs(5);
const FOCUS_ATTEMPTS: usize = 6;

/// Pure step state for monitoring a PlayCaddy Fullscreen session (process + close-to-tray).
#[derive(Debug, Default)]
struct MonitorState {
    seen_process: bool,
    seen_window: bool,
    gone_since: Option<Instant>,
    focus_attempts: usize,
    focused: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Continue,
    Focus(u32),
    Exit,
    KeepOpenUnobserved,
}

impl MonitorState {
    fn new(background: bool) -> Self {
        Self {
            focused: background,
            ..Self::default()
        }
    }

    fn tick(
        &mut self,
        now: Instant,
        started: Instant,
        running: Option<u32>,
        window_visible: bool,
        new_game_running: bool,
    ) -> Step {
        if let Some(pid) = running {
            self.seen_process = true;
            if window_visible {
                self.seen_window = true;
                self.gone_since = None;
                if !self.focused && self.focus_attempts < FOCUS_ATTEMPTS {
                    self.focus_attempts += 1;
                    return Step::Focus(pid);
                }
                return Step::Continue;
            }
            // Window hid (e.g. Close to tray) while no game launched from PlayCaddy is running.
            if self.seen_window && !new_game_running {
                let since = *self.gone_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= EXIT_GRACE {
                    return Step::Exit;
                }
            } else {
                self.gone_since = None;
            }
            return Step::Continue;
        }
        if self.seen_process {
            if !new_game_running {
                let since = *self.gone_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= EXIT_GRACE {
                    return Step::Exit;
                }
            } else {
                self.gone_since = None;
            }
            return Step::Continue;
        }
        if now.saturating_duration_since(started) >= START_TIMEOUT {
            return Step::KeepOpenUnobserved;
        }
        Step::Continue
    }
}

/// A PlayCaddy Fullscreen session started for a stream.
pub struct Launch {
    program: PathBuf,
    data_dir: Option<String>,
    restore_desktop: bool,
    finished: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Launch {
    /// Launches `PlayCaddy.exe --fullscreen` in the streaming user's session.
    pub fn start(
        h: &Shared,
        environment: &BTreeMap<String, String>,
        background: bool,
    ) -> Result<Self> {
        let program = butterpollo_win_io::playcaddy::install_dir(&h.directory)
            .and_then(|dir| butterpollo_win_io::playcaddy::executable(&dir))
            .context(
                "PlayCaddy launch failed: PlayCaddy.exe was not found; open PlayCaddy once or check its installation",
            )?;
        let baseline: HashSet<(u32, u64)> = butterpollo_win_io::playcaddy::session_processes()
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.pid, p.started))
            .collect();
        let data_dir = butterpollo_win_io::playcaddy::data_dir(&program);
        let restore_desktop = butterpollo_win_io::playcaddy::running()
            .is_some_and(|(pid, _)| butterpollo_win_io::playcaddy::menu_visible(pid));
        tracing::info!(
            executable = %program.display(),
            data_dir = data_dir.as_deref().unwrap_or("<default>"),
            restore_desktop,
            "PlayCaddy fullscreen launch prepared"
        );
        butterpollo_win_io::playcaddy::launch_fullscreen(
            &program,
            data_dir.as_deref(),
            environment,
        )
        .context("starting PlayCaddy in Fullscreen mode")?;
        let finished = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (finished, stop) = (finished.clone(), stop.clone());
            let dir = program.parent().map(Path::to_path_buf);
            std::thread::Builder::new()
                .name("playcaddy-launch".into())
                .spawn(move || monitor(dir.as_deref(), background, baseline, &finished, &stop))
                .context("starting the PlayCaddy launch monitor")?
        };
        Ok(Self {
            program,
            data_dir,
            restore_desktop,
            finished,
            stop,
            worker: Some(worker),
        })
    }

    /// Whether PlayCaddy closed and the stream should end.
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    /// Ends the PlayCaddy session, returning to Desktop mode only when PlayCaddy
    /// was already open before the stream and is still running.
    pub fn stop(mut self, timeout: Duration) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let still_running = butterpollo_win_io::playcaddy::running()
            .is_some_and(|(_, exe)| same_install_dir(&exe, self.program.parent()));
        let action = on_quit(
            self.restore_desktop,
            butterpollo_win_io::playcaddy::shutting_down(),
            butterpollo_win_io::playcaddy::can_restore_desktop(),
            still_running,
        );
        if action == Quit::Leave {
            return;
        }
        if action == Quit::Restore {
            if let Err(error) = butterpollo_win_io::playcaddy::launch_desktop(
                &self.program,
                self.data_dir.as_deref(),
                &BTreeMap::new(),
            ) {
                tracing::warn!(%error, "could not return PlayCaddy to Desktop mode");
            }
            return;
        }
        let Ok(processes) = butterpollo_win_io::playcaddy::session_processes() else {
            return;
        };
        let matching = processes
            .iter()
            .filter(|p| {
                p.name
                    .eq_ignore_ascii_case(butterpollo_win_io::playcaddy::PROCESS)
            })
            .filter(|p| {
                butterpollo_win_io::process::image_path(p.pid)
                    .is_some_and(|path| same_install_dir(Path::new(&path), self.program.parent()))
            })
            .map(|p| (p.pid, p.started))
            .collect();
        butterpollo_win_io::process::stop_processes(&matching, timeout);
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn has_new_game_process(baseline: &HashSet<(u32, u64)>) -> bool {
    let Ok(processes) = butterpollo_win_io::playcaddy::session_processes() else {
        return false;
    };
    processes.iter().any(|p| {
        p.started != 0
            && !baseline.contains(&(p.pid, p.started))
            && !p
                .name
                .eq_ignore_ascii_case(butterpollo_win_io::playcaddy::PROCESS)
            && !butterpollo_session::steam::is_not_the_game(&p.name)
            && butterpollo_win_io::lossless::windows_of(p.pid)
                .into_iter()
                .next()
                .is_some()
    })
}

fn monitor(
    dir: Option<&Path>,
    background: bool,
    baseline: HashSet<(u32, u64)>,
    finished: &AtomicBool,
    stop: &AtomicBool,
) {
    let started = Instant::now();
    let mut state = MonitorState::new(background);

    while !stop.load(Ordering::Acquire) {
        // Process enumeration failure is inconclusive: never count it as PlayCaddy closing.
        if let Ok(found) = butterpollo_win_io::playcaddy::running_checked() {
            let running = found
                .filter(|(_, exe)| same_install_dir(exe, dir))
                .map(|(pid, _)| pid);
            let visible = running.is_some_and(butterpollo_win_io::playcaddy::menu_visible);
            let game_up = if running.is_none() || !visible {
                has_new_game_process(&baseline)
            } else {
                false
            };
            match state.tick(Instant::now(), started, running, visible, game_up) {
                Step::Continue => {}
                Step::Focus(pid) => {
                    if butterpollo_win_io::playcaddy::focus_menu(pid) {
                        state.focused = true;
                    }
                }
                Step::Exit => {
                    finished.store(true, Ordering::Release);
                    return;
                }
                Step::KeepOpenUnobserved => {
                    tracing::warn!(
                        "PlayCaddy did not appear within 30 seconds; leaving the stream open"
                    );
                    return;
                }
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_policy_restores_borrowed_desktop_only_when_active_and_still_running() {
        assert_eq!(on_quit(true, false, true, true), Quit::Restore);
        assert_eq!(on_quit(true, false, true, false), Quit::Close);
        assert_eq!(on_quit(true, false, false, true), Quit::Close);
        assert_eq!(on_quit(true, true, true, true), Quit::Leave);
        assert_eq!(on_quit(false, false, true, true), Quit::Close);
    }

    #[test]
    fn same_install_dir_matches_windows_paths_case_insensitively() {
        assert!(same_install_dir(
            Path::new(r"c:\users\player\appdata\local\programs\playcaddy\PlayCaddy.exe"),
            Some(Path::new(
                r"C:\Users\Player\AppData\Local\Programs\PlayCaddy\"
            )),
        ));
        assert!(!same_install_dir(
            Path::new(r"D:\Other\PlayCaddy.exe"),
            Some(Path::new(r"C:\Apps\PlayCaddy")),
        ));
    }

    #[test]
    fn monitor_waits_for_visible_window_before_spending_focus_and_handles_close_to_tray() {
        let t0 = Instant::now();
        let mut st = MonitorState::new(false);

        // Process spawned, window not yet visible: focus attempts must NOT be spent.
        assert_eq!(st.tick(t0, t0, Some(10), false, false), Step::Continue);
        assert_eq!(st.focus_attempts, 0);

        // Window becomes visible -> triggers focus attempt 1.
        assert_eq!(
            st.tick(t0 + Duration::from_secs(1), t0, Some(10), true, false),
            Step::Focus(10)
        );
        assert_eq!(st.focus_attempts, 1);
        st.focused = true;

        // Window hides (close to tray) while a game is running -> keeps stream open.
        assert_eq!(
            st.tick(t0 + Duration::from_secs(2), t0, Some(10), false, true),
            Step::Continue
        );
        assert_eq!(
            st.tick(t0 + Duration::from_secs(20), t0, Some(10), false, true),
            Step::Continue
        );

        // Game ends and window stays hidden -> exits after EXIT_GRACE.
        let hide_at = t0 + Duration::from_secs(21);
        assert_eq!(st.tick(hide_at, t0, Some(10), false, false), Step::Continue);
        assert_eq!(
            st.tick(hide_at + EXIT_GRACE, t0, Some(10), false, false),
            Step::Exit
        );
    }

    #[test]
    fn monitor_leaves_stream_open_on_start_timeout() {
        let t0 = Instant::now();
        let mut st = MonitorState::new(false);
        assert_eq!(
            st.tick(t0 + START_TIMEOUT, t0, None, false, false),
            Step::KeepOpenUnobserved
        );
    }

    #[test]
    fn refresh_fullscreen_adds_and_removes_entry_idempotently() {
        let f = crate::state::test_support::Fixture::new();
        let on = Settings { enabled: true };
        let off = Settings { enabled: false };

        refresh_fullscreen(&f.host, &on, Some(true), true);
        assert!(
            f.host
                .apps
                .read()
                .unwrap()
                .iter()
                .any(|app| app.name == playcaddy::NAME)
        );
        let version = f.host.config_version.load(Ordering::Acquire);

        // Repeat tick and inconclusive lookup (`None`) keep the tile without rewriting apps.
        refresh_fullscreen(&f.host, &on, Some(true), true);
        refresh_fullscreen(&f.host, &on, None, true);
        assert_eq!(f.host.config_version.load(Ordering::Acquire), version);
        assert!(
            f.host
                .apps
                .read()
                .unwrap()
                .iter()
                .any(|app| app.name == playcaddy::NAME)
        );

        refresh_fullscreen(&f.host, &off, Some(false), true);
        assert!(
            !f.host
                .apps
                .read()
                .unwrap()
                .iter()
                .any(|app| app.name == playcaddy::NAME)
        );
    }

    #[test]
    fn status_reports_enabled_and_entry_presence() {
        let f = crate::state::test_support::Fixture::new();
        let st = status(&f.host);
        assert_eq!(st["status"], true);
        assert_eq!(st["enabled"], true);
        assert_eq!(st["entry_present"], false);
        assert_eq!(st["supported"], cfg!(windows));
    }
}
