//! Which process tree is the game Steam launched.
use std::collections::{BTreeMap, HashMap};

/// A process as the Steam tracker sees it.
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Creation time, which tells a reused process ID apart.
    pub started: u64,
    pub name: String,
}
/// What the tracker knows about a game started through Steam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tracked {
    /// No game process yet.
    Waiting,
    Running,
    /// Its processes have all exited.
    Exited,
    /// None appeared in time; the stream stays until the user ends it.
    Unknown,
}
/// Finds the processes of a game Steam starts: new processes whose program
/// lies in the game's install folder, and their children.
pub struct Tracker {
    baseline: HashMap<u32, u64>,
    install_dir: String,
    deadline: std::time::Instant,
    /// pid → creation time.
    pub tracked: BTreeMap<u32, u64>,
    /// The running processes whose program was looked at. A number is the look at which its path
    /// could not be read for the first time.
    pub(super) checked: HashMap<(u32, u64), Option<u32>>,
    /// How often [`Self::update`] ran.
    looks: u32,
    seen: bool,
    /// Since when no tracked process is left, and how long that may last:
    /// a game that restarts itself through Steam has none for a moment.
    empty_since: Option<std::time::Instant>,
    pub(super) grace: std::time::Duration,
}
/// Children a game starts that are not the game: a browser it opens, a store
/// client. Following them kept the app running after the game, and quitting
/// the app closed them.
const NOT_THE_GAME: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "opera.exe",
    "brave.exe",
    "iexplore.exe",
    "upc.exe",
    "ubisoftconnect.exe",
    "epicgameslauncher.exe",
    "eadesktop.exe",
    "battle.net.exe",
    "battle.net launcher.exe",
    "agent.exe",
    "ealauncher.exe",
    "playcaddy.exe",
    "eabackgroundservice.exe",
    "galaxyclientservice.exe",
    "galaxycommunication.exe",
    "upcwebcore.exe",
    "epicwebhelper.exe",
    "origin.exe",
    "galaxyclient.exe",
    "playnite.desktopapp.exe",
    "playnite.fullscreenapp.exe",
    "werfault.exe",
];
const STEAM_PROCESSES: &[&str] = &[
    "steam.exe",
    "steamwebhelper.exe",
    "steamservice.exe",
    "steamerrorreporter.exe",
    "steamerrorreporter64.exe",
    "gameoverlayui.exe",
    "gameoverlayui64.exe",
];

/// A persistent launcher or a browser opened by the game outlives that game.
fn ignored(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    #[cfg(target_os = "linux")]
    if matches!(
        name.as_str(),
        "steam"
            | "steam.sh"
            | "steamwebhelper"
            | "steam-runtime-launcher-service"
            | "steam-launch-wrapper"
            | "pressure-vessel-wrap"
            | "pressure-vessel-adverb"
            | "pv-adverb"
            | "srt-bwrap"
            | "srt-logger"
            | "bwrap"
            | "flatpak"
            | "xdg-dbus-proxy"
            | "reaper"
            | "fossilize_replay"
            | "gameoverlayui"
            | "heroic"
            | "lutris"
            | "lutris-wrapper"
            | "bottles"
            | "firefox"
            | "firefox-bin"
            | "firefox-esr"
            | "chrome"
            | "chromium"
            | "brave"
            | "msedge"
            | "xdg-open"
            | "gamescope"
            | "gamescope-wl"
            | "gamescopereaper"
            | "xwayland"
            | "wineserver"
            | "wineboot.exe"
            | "services.exe"
            | "winedevice.exe"
            | "plugplay.exe"
            | "svchost.exe"
            | "rpcss.exe"
            | "explorer.exe"
            | "conhost.exe"
            | "start.exe"
    ) {
        return true;
    }
    STEAM_PROCESSES.contains(&name.as_str()) || NOT_THE_GAME.contains(&name.as_str())
}
/// Folders of a game with the installers Steam runs before the game's first start. Taken for the
/// game, their end ended the stream before the game was there.
const INSTALLERS: &[&str] = &[
    "_commonredist",
    "_redist",
    "commonredist",
    "redist",
    "redistributables",
    "redists",
];
impl Tracker {
    /// `before` is the process list taken just before the launch. Without an `install_dir` only
    /// what is seeded counts, and what that starts.
    pub fn new(before: &[Process], install_dir: &str, wait: std::time::Duration) -> Self {
        Self {
            baseline: before.iter().map(|p| (p.pid, p.started)).collect(),
            install_dir: normalized(install_dir),
            deadline: std::time::Instant::now() + wait,
            tracked: BTreeMap::new(),
            checked: HashMap::new(),
            looks: 0,
            seen: false,
            empty_since: None,
            grace: std::time::Duration::from_secs(10),
        }
    }
    /// How long the game may have no process before it counts as exited.
    pub fn with_exit_grace(mut self, grace: std::time::Duration) -> Self {
        self.grace = grace;
        self
    }
    /// Record a direct game or emulator process started by the host (for example a ROM or local
    /// game folder launch) before the first process poll, ignoring store clients and launchers.
    /// Does not set `seen` yet so a fast-exiting bootstrapper still gets the full discovery
    /// deadline before being treated as exited.
    pub fn seed(&mut self, pid: u32, started: u64, program: &str) {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        if pid == 0 || started == 0 || ignored(name) {
            return;
        }
        self.tracked.insert(pid, started);
    }
    /// The processes in `now` whose program path the next [`Self::update`]
    /// asks for. A caller reads their paths before it takes whatever guards
    /// the tracker.
    pub fn unchecked(&self, now: &[Process]) -> Vec<u32> {
        now.iter()
            .filter(|process| self.asks(process))
            .map(|process| process.pid)
            .collect()
    }
    /// Whether the path of `process` is wanted: once, or until it can be read. The tries grow
    /// rarer: one failed read must not hide a game for good, and a program that never shows
    /// its path must not cost one every second.
    fn asks(&self, process: &Process) -> bool {
        let due = match self.checked.get(&(process.pid, process.started)) {
            None => true,
            Some(None) => false,
            Some(Some(missed)) => (self.looks - missed).is_power_of_two(),
        };
        due && self.may_be_new(process)
    }
    /// Whether `process` started after the launch, is not followed yet and is no store client.
    fn may_be_new(&self, process: &Process) -> bool {
        process.pid != 0
            && process.started != 0
            && self.tracked.get(&process.pid) != Some(&process.started)
            && self.baseline.get(&process.pid) != Some(&process.started)
            && !ignored(&process.name)
    }
    /// Whether the program at `path` belongs to the game's folder.
    fn inside(&self, path: &str) -> bool {
        let path = normalized(path);
        let separator = if self.install_dir.starts_with('/') {
            '/'
        } else {
            '\\'
        };
        !self.install_dir.is_empty()
            && path
                .strip_prefix(&self.install_dir)
                .and_then(|tail| tail.strip_prefix(separator))
                .is_some_and(|tail| {
                    !tail.is_empty()
                        && !tail.split(separator).any(|folder| {
                            folder == ".."
                                || INSTALLERS
                                    .iter()
                                    .any(|skip| folder.eq_ignore_ascii_case(skip))
                        })
                })
    }
    /// Update from the current process list; `image` gives a process's full
    /// program path, for the processes [`Self::unchecked`] names.
    pub fn update(
        &mut self,
        now: &[Process],
        mut image: impl FnMut(u32) -> Option<String>,
    ) -> Tracked {
        let alive: HashMap<u32, u64> = now
            .iter()
            .filter(|p| p.pid != 0 && p.started != 0)
            .map(|p| (p.pid, p.started))
            .collect();
        let mut ended = BTreeMap::new();
        self.tracked.retain(|&pid, &mut started| {
            let runs = alive.get(&pid) == Some(&started);
            if !runs {
                ended.insert(pid, started);
            }
            runs
        });
        self.checked
            .retain(|(pid, started), _| alive.get(pid) == Some(started));
        for process in now {
            if !self.asks(process) {
                continue;
            }
            let key = (process.pid, process.started);
            if let Some(path) = image(process.pid) {
                self.checked.insert(key, None);
                if self.inside(&path) {
                    self.tracked.insert(process.pid, process.started);
                }
            } else {
                self.checked.entry(key).or_insert(Some(self.looks));
            }
        }
        self.looks += 1;
        // Without a folder to find it in, the program a starter handed over to between two looks
        // is known by that starter alone. An id that went to another process since proves only
        // the children older than that process.
        let handed_over = |process: &Process| {
            self.install_dir.is_empty()
                && ended
                    .get(&process.parent)
                    .is_some_and(|&parent| process.started >= parent)
                && now
                    .iter()
                    .find(|p| p.pid == process.parent)
                    .is_none_or(|heir| process.started < heir.started)
        };
        loop {
            let mut added = vec![];
            for process in now {
                let child = self
                    .tracked
                    .get(&process.parent)
                    .is_some_and(|&parent| process.started >= parent)
                    || handed_over(process);
                if child && self.may_be_new(process) {
                    added.push((process.pid, process.started));
                }
            }
            if added.is_empty() {
                break;
            }
            self.tracked.extend(added);
        }
        if !self.tracked.is_empty() {
            self.seen = true;
            self.empty_since = None;
            Tracked::Running
        } else if self.seen {
            let since = *self.empty_since.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() >= self.grace {
                Tracked::Exited
            } else {
                Tracked::Running
            }
        } else if std::time::Instant::now() >= self.deadline {
            Tracked::Unknown
        } else {
            Tracked::Waiting
        }
    }
}
fn normalized(path: &str) -> String {
    // Two games can be installed in distinct Linux folders differing only in case.
    // Keep Windows paths (including UNC) on their own case-insensitive rules.
    #[cfg(target_os = "linux")]
    if crate::network_path::posix_absolute(path) {
        return path.trim_end_matches('/').to_owned();
    }
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Whether `name` is a known launcher or browser helper rather than a game process.
pub fn is_not_the_game(name: &str) -> bool {
    NOT_THE_GAME
        .iter()
        .any(|client| name.eq_ignore_ascii_case(client))
}
