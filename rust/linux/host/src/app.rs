//! The apps that can be streamed, and the one that runs: in its own headless gamescope, with
//! its own sound output.

use crate::{
    audio::{SINK, Sink, Speakers},
    capture::{self, Capture},
    cover::Cover,
    library, lock,
    video::Feed,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{HashSet, VecDeque},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

/// Something a client can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) title: String,
    /// What clients call it. Positive, and the same after a restart.
    pub(crate) id: u32,
    command: Vec<String>,
    store: Store,
    pub(crate) cover: Option<Cover>,
}

/// The program a game comes from. Steam and Heroic run only once per user, so one that is open
/// on the desktop would take the request instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Store {
    Steam,
    Heroic,
    None,
}

const STEAM: &str = "/usr/bin/steam";
const HEROIC: &str = "/usr/bin/heroic";
const STEAM_ICON: &str = "/usr/share/icons/hicolor/256x256/apps/steam.png";
const HEROIC_ICON: &str = "/usr/share/icons/hicolor/128x128/apps/com.heroicgameslauncher.hgl.png";
/// The numbers of the entries that are not games end here.
const RESERVED: u32 = 2000;

impl Entry {
    fn fixed(id: u32, title: &str, command: &[&str], store: Store) -> Self {
        Self {
            title: title.to_owned(),
            id,
            command: command.iter().map(|&part| part.to_owned()).collect(),
            store,
            cover: None,
        }
    }

    /// A game, whose number comes from `key`, its name in its store.
    pub(crate) fn game(
        key: &str,
        title: String,
        command: Vec<String>,
        store: Store,
        cover: Option<Cover>,
    ) -> Self {
        // FNV-1a, so that the number does not depend on the other games.
        let hash = key.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        Self {
            title,
            id: RESERVED + hash % (i32::MAX.cast_unsigned() - RESERVED),
            command,
            store,
            cover,
        }
    }

    pub(crate) fn uuid(&self) -> uuid::Uuid {
        uuid::Uuid::from_u128(0x5a0c_9f3e_51f1_4c58_8ac7_0000_0000_0000 | u128::from(self.id))
    }
}

/// What can be started on this PC: the stores, `home`'s installed games, and a test that needs
/// neither, so that the list is never empty.
pub(crate) fn entries(home: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    if Path::new(STEAM).exists() {
        let command = [STEAM, "-steamos3", "steam://open/bigpicture"];
        entries.push(Entry {
            cover: Some(Cover::Icon(STEAM_ICON.into())),
            ..Entry::fixed(1001, "Steam", &command, Store::Steam)
        });
    }
    if Path::new(HEROIC).exists() {
        let command = [HEROIC, "--fullscreen"];
        entries.push(Entry {
            cover: Some(Cover::Icon(HEROIC_ICON.into())),
            ..Entry::fixed(1002, "Heroic", &command, Store::Heroic)
        });
    }
    let mut used = HashSet::new();
    for game in library::games(home) {
        if used.insert(game.id) {
            entries.push(game);
        } else {
            tracing::warn!(title = game.title, "left out: another game has its number");
        }
    }
    entries.push(Entry::fixed(
        1003,
        "Picture test",
        &["/usr/bin/vkcube"],
        Store::None,
    ));
    entries
}

/// The picture an app draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mode {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fps: u32,
}

impl Mode {
    /// How often gamescope shows a new picture. It hands frames to the capture only then, so
    /// at twice the client's rate a frame waits half as long. The app is held to `fps` (Proton
    /// games through their Direct3D layer); one that draws faster anyway is paced to the
    /// client's rate before it is encoded.
    pub(crate) fn refresh(self) -> u32 {
        // Measured at 60; higher rates are left as they are.
        if self.fps <= 60 {
            self.fps * 2
        } else {
            self.fps
        }
    }
}

/// The app that runs. It keeps running when its client leaves, and ends when this is dropped.
pub(crate) struct App {
    pub(crate) entry: Entry,
    pub(crate) mode: Mode,
    /// Where gamescope's picture is in PipeWire.
    pub(crate) node: u32,
    /// Where gamescope takes mouse and keyboard input.
    pub(crate) input: PathBuf,
    pub(crate) sink: Sink,
    unit: String,
    gamescope: Mutex<Child>,
    /// Kept from one stream to the next, because gamescope can crash when a capture ends,
    /// and the app with it.
    capture: Mutex<Option<Capture>>,
    output: Output,
}

/// The last lines gamescope and the app wrote.
type Output = Arc<Mutex<VecDeque<String>>>;

/// How many of them are kept.
const LINES: usize = 20;

#[derive(Default)]
struct Started {
    node: Option<u32>,
    display: Option<String>,
}

impl App {
    /// Starts `entry` and waits until its picture is there.
    pub(crate) fn start(entry: Entry, mode: Mode, speakers: Speakers) -> Result<Self> {
        let runtime = PathBuf::from(
            std::env::var_os("XDG_RUNTIME_DIR").context("no desktop session: XDG_RUNTIME_DIR")?,
        );
        free_the_display()?;
        if entry.store == Store::Heroic {
            close_heroic()?;
        }
        if entry.store == Store::Steam && !running("steam")?.is_empty() {
            tracing::info!("closing the Steam that is already open");
            close_steam();
            ensure!(
                wait(Duration::from_secs(60), || {
                    running("steam").is_ok_and(|found| found.is_empty())
                }),
                "Steam is open on the desktop and did not close"
            );
        }
        let sink = Sink::open(speakers)?;
        let unit = scope_name(std::process::id());
        let (width, height, refresh, fps) = (
            mode.width.to_string(),
            mode.height.to_string(),
            mode.refresh().to_string(),
            mode.fps.to_string(),
        );
        let mut command = Command::new("systemd-run");
        command
            .args(["--user", "--scope", "--collect", "--quiet"])
            .args(["--property", "TimeoutStopSec=10", "--unit", &unit])
            .args(["gamescope", "--backend", "headless"])
            .args(["-W", &width, "-H", &height, "-w", &width, "-h", &height])
            .args(["-r", &refresh, "--framerate-limit", &fps]);
        if entry.store == Store::Steam {
            command.arg("-e");
        }
        let mut gamescope = command
            .args(["--", "env"])
            // The sound output, for programs that use PulseAudio and PipeWire.
            .args([
                format!("PULSE_SINK={SINK}"),
                format!("PIPEWIRE_NODE={SINK}"),
            ])
            // gamescope's limit did not hold a game on NVIDIA: at a 120 Hz refresh Crash drew
            // as fast as it could (GPU 97% against 41% at 60). Proton's Direct3D layers hold
            // it to the client's rate instead. A game's own launch options still come later
            // and win.
            .args([
                format!("DXVK_FRAME_RATE={fps}"),
                format!("VKD3D_FRAME_RATE={fps}"),
            ])
            .args(&entry.command)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start gamescope")?;
        let output = gamescope.stderr.take().context("no gamescope output")?;
        // From here on, dropping this ends what was started.
        let mut app = Self {
            entry,
            mode,
            node: 0,
            input: PathBuf::new(),
            sink,
            unit,
            gamescope: Mutex::new(gamescope),
            capture: Mutex::default(),
            output: Output::default(),
        };
        let (found, starting) = mpsc::channel();
        std::thread::Builder::new()
            .name("app-output".to_owned())
            .spawn({
                let lines = app.output.clone();
                move || read(output, &found, &lines)
            })?;
        let mut started = Started::default();
        let deadline = Instant::now() + Duration::from_secs(15);
        let (node, display) = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match starting.recv_timeout(left) {
                Ok(Line::Node(node)) => started.node = Some(node),
                Ok(Line::Display(display)) => started.display = Some(display),
                Err(mpsc::RecvTimeoutError::Timeout) => bail!("gamescope did not start in time"),
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("gamescope ended early"),
            }
            if let (Some(node), Some(display)) = (started.node, &started.display) {
                break (node, display.clone());
            }
        };
        app.node = node;
        app.input = runtime.join(format!("{display}-ei"));
        tracing::info!(title = app.entry.title, ?mode, node, input = %app.input.display(), "app started");
        Ok(app)
    }

    /// The app's frames.
    pub(crate) fn picture(&self) -> Result<Arc<Feed>> {
        let mut capture = lock(&self.capture);
        if let Some(running) = &*capture {
            let Some(reason) = running.feed().closed() else {
                return Ok(running.feed());
            };
            tracing::warn!("capturing the app anew, the last capture failed: {reason}");
            // Ends before the next one starts.
            *capture = None;
        }
        let format = capture::Format {
            width: self.mode.width,
            height: self.mode.height,
            fps: self.mode.refresh(),
        };
        let started = Capture::start(self.node, format)?;
        Ok(capture.insert(started).feed())
    }

    pub(crate) fn runs(&self) -> bool {
        matches!(lock(&self.gamescope).try_wait(), Ok(None))
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.node == 0 || !self.runs() {
            let lines = lock(&self.output);
            let lines = lines.iter().map(String::as_str).collect::<Vec<_>>();
            tracing::warn!(
                "the app ended by itself; its last output:\n{}",
                lines.join("\n")
            );
        }
        if self.entry.store == Store::Steam && self.runs() {
            // Lets Steam save and upload what it has to.
            close_steam();
            wait(Duration::from_secs(20), || !self.runs());
        }
        // Also ends what the app left behind. Fails when nothing is left.
        let _ = Command::new("systemctl")
            .args(["--user", "stop", &self.unit])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let gamescope = lock(&self.gamescope).wait();
        tracing::info!(title = self.entry.title, ?gamescope, "app ended");
    }
}

enum Line {
    Node(u32),
    Display(String),
}

/// Finds in a line of gamescope's output what a stream needs.
fn parse(line: &str) -> Option<Line> {
    if let Some((_, node)) = line.split_once("stream available on node ID: ") {
        return node.trim().parse().ok().map(Line::Node);
    }
    let (_, display) = line.split_once("Running compositor on wayland display '")?;
    let (display, _) = display.split_once('\'')?;
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    (!display.is_empty() && display.chars().all(plain)).then(|| Line::Display(display.to_owned()))
}

/// Reads the output to its end, or the app would stop once nobody does.
fn read(output: impl std::io::Read, found: &mpsc::Sender<Line>, lines: &Output) {
    let mut output = BufReader::new(output);
    let mut line = Vec::new();
    while let Ok(1..) = output.read_until(b'\n', &mut line) {
        let text = String::from_utf8_lossy(&line);
        if let Some(line) = parse(&text) {
            // Nobody listens any more once the app has started.
            let _ = found.send(line);
        } else {
            tracing::debug!("{}", text.trim_end());
        }
        let mut lines = lock(lines);
        if lines.len() == LINES {
            lines.pop_front();
        }
        lines.push_back(text.trim_end().to_owned());
        drop(lines);
        line.clear();
    }
}

fn close_steam() {
    let asked = Command::new(STEAM)
        .arg("-shutdown")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match asked {
        Ok(mut asked) => {
            // Reaps it; whether Steam closes is checked by the caller.
            std::thread::spawn(move || asked.wait());
        }
        Err(error) => tracing::warn!("could not ask Steam to close: {error}"),
    }
}

/// Closes a Heroic that is open on the desktop, unless it is installing something.
fn close_heroic() -> Result<()> {
    let open = || processes(|process| command_has(process, &["heroic-games-launcher/app.asar"]));
    let found = open()?;
    if found.is_empty() {
        return Ok(());
    }
    let installing = processes(|process| {
        command_has(process, &["gogdl", "download"])
            || command_has(process, &["legendary", "install"])
    })?;
    ensure!(
        installing.is_empty(),
        "Heroic is installing a game; try again once it is done"
    );
    tracing::info!("closing the Heroic that is already open");
    // Some of them end by themselves once the first one does.
    let _ = Command::new("kill")
        .args(found.iter().map(u32::to_string))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(
        wait(Duration::from_secs(15), || open()
            .is_ok_and(|found| found.is_empty())),
        "Heroic is open on the desktop and did not close"
    );
    Ok(())
}

/// Whether the command line of the process in `/proc` has all of `parts`.
fn command_has(process: &Path, parts: &[&str]) -> bool {
    std::fs::read(process.join("cmdline")).is_ok_and(|line| {
        let line = String::from_utf8_lossy(&line);
        parts.iter().all(|part| line.contains(part))
    })
}

/// This user's processes called `name`.
fn running(name: &str) -> Result<Vec<u32>> {
    processes(|process| {
        std::fs::read_to_string(process.join("comm")).is_ok_and(|comm| comm.trim_end() == name)
    })
}

/// This user's processes whose folder in `/proc` `wanted` accepts.
fn processes(wanted: impl Fn(&Path) -> bool) -> Result<Vec<u32>> {
    use std::os::unix::fs::MetadataExt;
    let me = std::fs::metadata("/proc/self")?.uid();
    let mut found = Vec::new();
    for process in std::fs::read_dir("/proc")?.flatten() {
        let Some(id) = process.file_name().to_str().and_then(|id| id.parse().ok()) else {
            continue;
        };
        // A process that ended meanwhile is not running.
        let mine = process.metadata().is_ok_and(|process| process.uid() == me);
        if mine && wanted(&process.path()) {
            found.push(id);
        }
    }
    Ok(found)
}

/// The unit named by a line of `/proc/<pid>/cgroup` (`hierarchy:controllers:path`) when the
/// process runs in one of our `rubylight-app-*.scope` units.
fn app_scope(line: &str) -> Option<&str> {
    let path = line.splitn(3, ':').nth(2)?;
    path.split('/').find(|part| {
        part.strip_prefix("rubylight-app-")
            .and_then(|rest| rest.strip_suffix(".scope"))
            .is_some_and(|id| !id.is_empty())
    })
}

/// The unit among `cgroup`'s lines that is one of ours.
fn scope_in(cgroup: &str) -> Option<&str> {
    cgroup.lines().find_map(app_scope)
}

/// The name of a new app scope: it carries the host process that owns it, so that another
/// host running beside this one, or this one, never takes it for a crash's leftover.
fn scope_name(host: u32) -> String {
    format!(
        "rubylight-app-{host}-{}.scope",
        uuid::Uuid::new_v4().simple()
    )
}

/// The host process named in an app scope's unit; `None` for a scope named by an earlier
/// build, which did not record it.
fn scope_host(unit: &str) -> Option<u32> {
    let id = unit
        .strip_prefix("rubylight-app-")?
        .strip_suffix(".scope")?;
    id.split_once('-')?.0.parse().ok()
}

/// Whose a running gamescope is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    /// It ended while it was looked at.
    Gone,
    /// Not in one of our scopes, or its scope cannot be read: someone's own session.
    Foreign,
    /// In this app scope.
    Scope(String),
}

/// Whose the gamescope with process id `pid` is.
fn owner(pid: u32) -> Owner {
    match std::fs::read_to_string(format!("/proc/{pid}/cgroup")) {
        Ok(cgroup) => scope_in(&cgroup).map_or(Owner::Foreign, |unit| Owner::Scope(unit.into())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Owner::Gone,
        Err(_) => Owner::Foreign,
    }
}

/// What a launch does about the gamescopes that run.
#[derive(Debug, PartialEq, Eq)]
enum Room {
    /// Someone's own session runs: the launch is refused.
    Taken,
    /// Stop these scopes, left by a host that is not running any more, then wait until no
    /// gamescope runs (the others are this host's own app still ending).
    Free { stop: Vec<String> },
}

/// Decides [`Room`] from the owners of the gamescopes that run. `alive` says whether a
/// host process other than this one, `me`, still runs.
fn room(owners: &[Owner], me: u32, alive: impl Fn(u32) -> bool) -> Room {
    let mut stop = Vec::new();
    for owner in owners {
        match owner {
            Owner::Gone => {}
            Owner::Foreign => return Room::Taken,
            Owner::Scope(unit) => match scope_host(unit) {
                Some(host) if host == me => {}
                Some(host) if alive(host) => return Room::Taken,
                // A crashed host's, or one named by an earlier build: only one host ran then.
                Some(_) | None => stop.push(unit.clone()),
            },
        }
    }
    stop.sort();
    stop.dedup();
    Room::Free { stop }
}

/// Whether process `pid` runs and is a host like this one.
fn host_alive(pid: u32) -> bool {
    let comm = |pid: &str| std::fs::read_to_string(format!("/proc/{pid}/comm"));
    match (comm(&pid.to_string()), comm("self")) {
        (Ok(theirs), Ok(mine)) => theirs == mine,
        // A host that cannot be checked is taken to run: its game is not stopped.
        (Err(error), _) => error.kind() != std::io::ErrorKind::NotFound,
        (_, Err(_)) => true,
    }
}

/// This user's gamescope processes.
fn gamescopes() -> Result<Vec<u32>> {
    let mut pids = running("gamescope-wl")?;
    pids.extend(running("gamescope")?);
    Ok(pids)
}

/// Warns about app scopes left by a host that crashed. Stops nothing: a game may be in one.
pub(crate) fn warn_orphans() {
    let Ok(pids) = gamescopes() else {
        return;
    };
    let owners = pids.into_iter().map(owner).collect::<Vec<_>>();
    if let Room::Free { stop } = room(&owners, std::process::id(), host_alive)
        && !stop.is_empty()
    {
        tracing::warn!(
            "app scopes from an earlier run are still alive and will be stopped at the next launch: {}",
            stop.join(", ")
        );
    }
}

/// Makes room for a launch. A gamescope that is not in one of our scopes, or in the scope of
/// another host that runs, is someone's own session and refuses the launch. One in the scope
/// of a host that crashed is stopped; one of this host's own app that is still ending is
/// waited for.
fn free_the_display() -> Result<()> {
    let pids = gamescopes()?;
    if pids.is_empty() {
        return Ok(());
    }
    let owners = pids.into_iter().map(owner).collect::<Vec<_>>();
    let Room::Free { stop } = room(&owners, std::process::id(), host_alive) else {
        bail!("another game session is open on this PC");
    };
    // All at once, so that several leftovers take no longer than one.
    let mut stopping = Vec::new();
    for unit in stop {
        // The systemctl run that `Drop` uses: the service's own user and session.
        let child = Command::new("systemctl")
            .args(["--user", "stop", &unit])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("could not run systemctl to stop an earlier game session")?;
        stopping.push((unit, child));
    }
    let began = Instant::now();
    for (unit, mut child) in stopping {
        let stopped = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if began.elapsed() <= Duration::from_secs(20) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        tracing::warn!(
            unit,
            stopped,
            "stopping a game session left by an earlier run"
        );
    }
    ensure!(
        wait(Duration::from_secs(15), || {
            gamescopes().is_ok_and(|found| found.is_empty())
        }),
        "an earlier game session did not stop"
    );
    Ok(())
}

/// Waits until `done`; false if that takes longer than `time`.
fn wait(time: Duration, done: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    while !done() {
        if began.elapsed() > time {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// The app shared by the streams that show it.
pub(crate) type SharedApp = Arc<App>;

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// A cgroup file names exactly the `rubylight-app-*.scope` unit placed in it, the
        /// host in a new scope's name is read back, and segments that only look like one of
        /// ours never match.
        #[test]
        fn scope_in_finds_only_our_units(
            host in any::<u32>(),
            parent in "(/[a-z0-9@.-]{1,12}){0,3}",
            other in prop::collection::vec(
                prop_oneof![
                    "[a-z0-9@.-]{1,20}",
                    "[a-z]{1,4}-rubylight-app-[0-9a-f]{1,8}\\.scope",
                    "rubylight-app-[0-9a-f]{1,8}\\.scope[.a-z]{1,3}",
                    Just("rubylight-app-.scope".to_owned()),
                ],
                0..5,
            ),
        ) {
            let unit = scope_name(host);
            prop_assert_eq!(scope_host(&unit), Some(host));
            let ours = format!("0::{parent}/{unit}/sub");
            prop_assert_eq!(scope_in(&ours), Some(unit.as_str()));
            let two = format!("1:name=x:/a\n{ours}");
            prop_assert_eq!(scope_in(&two), Some(unit.as_str()));
            let none = format!("0::/{}", other.join("/"));
            prop_assert_eq!(scope_in(&none), None);
        }

        /// A launch is refused whenever a gamescope is someone else's, and never stops the
        /// scope of this host or of another host that runs; every other scope of ours is
        /// stopped.
        #[test]
        fn room_never_stops_a_running_hosts_game(
            me in 1u32..6,
            alive in prop::collection::vec(any::<bool>(), 8),
            owners in prop::collection::vec(
                prop_oneof![
                    Just(Owner::Gone),
                    Just(Owner::Foreign),
                    (0u32..8).prop_map(|host| Owner::Scope(scope_name(host))),
                    "[0-9a-f]{32}".prop_map(|id| Owner::Scope(format!("rubylight-app-{id}.scope"))),
                ],
                0..6,
            ),
        ) {
            let runs = |host: u32| alive[host as usize % alive.len()];
            let foreign = owners.iter().any(|owner| match owner {
                Owner::Gone => false,
                Owner::Foreign => true,
                Owner::Scope(unit) => scope_host(unit).is_some_and(|host| host != me && runs(host)),
            });
            match room(&owners, me, runs) {
                Room::Taken => prop_assert!(foreign),
                Room::Free { stop } => {
                    prop_assert!(!foreign);
                    for owner in &owners {
                        if let Owner::Scope(unit) = owner {
                            prop_assert_eq!(scope_host(unit) != Some(me), stop.contains(unit));
                        }
                    }
                }
            }
        }
    }
}
