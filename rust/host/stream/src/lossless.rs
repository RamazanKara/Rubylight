//! Lossless Scaling for a stream, as in Vibepollo: once the game runs, a
//! temporary "Vibeshine" game profile limited to the game's programs is
//! added to Lossless Scaling's settings, Lossless Scaling is restarted, and
//! its hotkey starts scaling the game. When the app stops, Lossless Scaling
//! is closed and the profile removed.
//!
//! The stream's menu starts and ends a [`Session`] while the game runs
//! (`crate::frame_generation`). Then the game is in front already and stays there: Lossless
//! Scaling is asked to open behind it, and the game is raised again only if it was covered.
//!
//! A stream that changes its rate while it runs seldom changes the target ([`Session::follow_later`]):
//! starting Lossless Scaling again leaves the game without generated frames for some seconds.
use anyhow::{Context, Result};
use butterpollo_media_policy::lossless::{Options, Profile};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use xmltree::{Element, EmitterConfig, XMLNode};

/// The profile's title; Vibepollo's, so either host removes the other's.
const TITLE: &str = "Vibeshine";

fn parse(text: &str) -> Result<Element> {
    Ok(Element::parse(
        text.trim_start_matches('\u{feff}').as_bytes(),
    )?)
}
fn write(root: &Element) -> Result<String> {
    let mut bytes = vec![];
    root.write_with_config(
        &mut bytes,
        EmitterConfig::new()
            .perform_indent(true)
            .indent_string("  "),
    )?;
    Ok(String::from_utf8(bytes)?)
}
fn text_of(element: &Element, name: &str) -> String {
    element
        .get_child(name)
        .and_then(|child| child.get_text())
        .map(|t| t.trim().to_owned())
        .unwrap_or_default()
}
fn set(element: &mut Element, name: &str, value: impl ToString) {
    let value = value.to_string();
    if let Some(child) = element.get_mut_child(name) {
        child.children = vec![XMLNode::Text(value)];
    } else {
        let mut child = Element::new(name);
        child.children.push(XMLNode::Text(value));
        element.children.push(XMLNode::Element(child));
    }
}
fn profiles(root: &mut Element) -> Result<&mut Element> {
    root.get_mut_child("GameProfiles")
        .context("Lossless Scaling settings have no game profiles")
}
fn remove_ours(profiles: &mut Element) -> bool {
    let before = profiles.children.len();
    profiles.children.retain(|node| match node {
        XMLNode::Element(profile) => {
            !(profile.name == "Profile" && text_of(profile, "Title") == TITLE)
        }
        _ => true,
    });
    profiles.children.len() != before
}
fn number(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}
/// Settings with our profile for the programs in `filter` (lower-case file
/// names joined with `;`), copied from the default profile.
pub fn with_profile(settings: &str, profile: &Profile, filter: &str) -> Result<String> {
    let mut root = parse(settings)?;
    let list = profiles(&mut root)?;
    remove_ours(list);
    let template = {
        let profiles: Vec<&Element> = list
            .children
            .iter()
            .filter_map(XMLNode::as_element)
            .filter(|p| p.name == "Profile")
            .collect();
        profiles
            .iter()
            .find(|p| text_of(p, "Path").is_empty())
            .or(profiles.first())
            .map(|p| (*p).clone())
            .unwrap_or_else(|| Element::new("Profile"))
    };
    let mut ours = template;
    set(&mut ours, "Title", TITLE);
    set(&mut ours, "Path", filter);
    set(&mut ours, "Filter", filter);
    set(&mut ours, "AutoScale", profile.auto_scale);
    set(&mut ours, "AutoScaleDelay", 0);
    set(&mut ours, "SyncMode", "OFF");
    if let Some(capture) = profile.capture_api {
        set(&mut ours, "CaptureApi", capture);
    }
    if let Some(queue) = profile.queue_target {
        set(&mut ours, "QueueTarget", queue.max(0));
    }
    if let Some(hdr) = profile.hdr {
        set(&mut ours, "HdrSupport", hdr);
    }
    set(&mut ours, "FrameGeneration", profile.frame_generation);
    if let Some(mode) = profile.lsfg3_mode {
        set(&mut ours, "LSFG3Mode1", mode);
    }
    let size = if profile.performance_mode {
        "PERFORMANCE"
    } else {
        "BALANCED"
    };
    set(&mut ours, "LSFGSize", size);
    if profile.scaling_type == "LS1" {
        set(&mut ours, "LS1Type", size);
    }
    set(&mut ours, "MaxFrameLatency", 1);
    set(&mut ours, "LSFGFlowScale", profile.flow_scale);
    if let Some(target) = profile.target_fps {
        set(&mut ours, "LSFG3Target", number(target));
    }
    set(&mut ours, "ScaleFactor", number(profile.scale_factor));
    set(&mut ours, "ScalingType", profile.scaling_type);
    if (profile.scale_factor - 1.).abs() > 0.01 {
        set(&mut ours, "ScalingMode", "Custom");
        set(&mut ours, "ResizeBeforeScaling", true);
    }
    if let Some(sharpness) = profile.sharpness {
        set(&mut ours, "Sharpness", sharpness);
    }
    if let Some(sharpness) = profile.ls1_sharpness {
        set(&mut ours, "LS1Sharpness", sharpness);
    }
    if let Some(kind) = &profile.anime4k_type {
        set(&mut ours, "Anime4kType", kind);
    }
    if let Some(vrs) = profile.anime4k_vrs {
        set(&mut ours, "VRS", vrs);
    }
    list.children.push(XMLNode::Element(ours));
    write(&root)
}
/// Settings without our profile, or `None` when there is none.
pub fn without_profile(settings: &str) -> Result<Option<String>> {
    let mut root = parse(settings)?;
    if !remove_ours(profiles(&mut root)?) {
        return Ok(None);
    }
    write(&root).map(Some)
}
/// The hotkey Lossless Scaling scales with.
pub fn hotkey(settings: &str) -> Option<(Vec<u16>, u16)> {
    let root = parse(settings).ok()?;
    butterpollo_media_policy::lossless::hotkey(
        &text_of(&root, "Hotkey"),
        &text_of(&root, "HotkeyModifierKeys"),
    )
}
/// The game's program names: the programs in `folder` (up to 256), or the
/// programs that are running.
fn filter(folder: Option<&Path>, running: &[String]) -> String {
    const MAX_FILTER_ENTRIES: usize = 50_000;
    let mut names: BTreeSet<String> = running.iter().map(|n| n.to_ascii_lowercase()).collect();
    if let Some(folder) = folder {
        let mut pending = vec![(folder.to_owned(), 0)];
        let mut visited = 0usize;
        'walk: while let Some((dir, depth)) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited > MAX_FILTER_ENTRIES {
                    break 'walk;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if kind.is_dir() && depth < 6 {
                    pending.push((path, depth + 1));
                } else if kind.is_file()
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    && let Some(name) = path.file_name()
                {
                    names.insert(name.to_string_lossy().to_ascii_lowercase());
                }
                if names.len() >= 256 {
                    break 'walk;
                }
            }
        }
    }
    names.into_iter().collect::<Vec<_>>().join(";")
}

const OBSERVATION: Duration = Duration::from_secs(10);
const RUNNING_OBSERVATION: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(250);
/// How long a higher rate has to stand in the middle of a stream before Lossless Scaling is
/// started again for it. Automatic quality climbs one step every 30 seconds at the earliest, so
/// its way back up counts once, at the top, and somebody trying rates in the menu is done.
const HELD: Duration = Duration::from_secs(45);
/// How long somebody who turned generated frames on in the menu waits for them.
const PATIENCE: Duration = Duration::from_secs(30);
const MAX_JOURNAL_BYTES: usize = 64 * 1024;
const MAX_SETTINGS_BYTES: usize = 16 * 1024 * 1024;

/// Serializes startup crash recovery, session profile writes, and teardown cleanup across
/// `Settings.xml` and `.rubylight-lossless.journal.json`. Tracks the count of live applied
/// sessions so startup recovery never tears down an active session.
/// Always acquired before `Session::applied` when both are locked.
static JOURNAL_LOCK: Mutex<usize> = Mutex::new(0);

#[derive(Clone, Debug)]
struct Sample {
    process: butterpollo_session::steam::Process,
    path: String,
    cpu_time: u64,
    working_set: u64,
    windowed: bool,
}
impl Sample {
    fn identity(&self) -> (u32, u64) {
        (self.process.pid, self.process.started)
    }
}
struct Candidate {
    sample: Sample,
    start_cpu: u64,
    peak_working_set: u64,
    first_seen: Duration,
    last_seen: Duration,
}
fn normalized(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}
fn in_folder(path: &str, folder: Option<&str>) -> bool {
    let Some(folder) = folder.filter(|folder| !folder.is_empty()) else {
        return false;
    };
    let folder = normalized(folder);
    let folder = folder.trim_end_matches('\\');
    let path = normalized(path);
    path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|tail| tail.starts_with('\\'))
}
fn name_ignored(name: &str) -> bool {
    const IGNORED: [&str; 5] = [
        "losslessscaling.exe",
        "lossless scaling.exe",
        "playnite.desktopapp.exe",
        "playnite.fullscreenapp.exe",
        "playcaddy.exe",
    ];
    IGNORED
        .iter()
        .any(|ignored| name.eq_ignore_ascii_case(ignored))
}

fn prefilter_process(
    process: &butterpollo_session::steam::Process,
    baseline: &HashSet<(u32, u64)>,
    current: Option<&Sample>,
) -> bool {
    if current.is_none() {
        !baseline.contains(&(process.pid, process.started))
    } else {
        !name_ignored(&process.name)
    }
}

#[cfg(test)]
fn cached_image_path<F: FnOnce(u32) -> Option<String>>(
    cache: &mut HashMap<(u32, u64), String>,
    identity: (u32, u64),
    fetch: F,
) -> Option<String> {
    if let Some(path) = cache.get(&identity) {
        return Some(path.clone());
    }
    let path = fetch(identity.0)?;
    cache.insert(identity, path.clone());
    Some(path)
}

fn cached_image_path_entry<F: FnOnce(u32) -> Option<String>>(
    cache: &mut HashMap<(u32, u64), Option<String>>,
    identity: (u32, u64),
    fetch: F,
) -> Option<String> {
    if let Some(cached) = cache.get(&identity) {
        return cached.clone();
    }
    // Negative-cache `None` so protected/anti-cheat PIDs are not re-probed on every tick.
    let path = fetch(identity.0);
    cache.insert(identity, path.clone());
    path
}

fn eligible(
    sample: &Sample,
    baseline: &HashSet<(u32, u64)>,
    current: Option<&Sample>,
    folder: Option<&str>,
) -> bool {
    if current.is_none() {
        return !baseline.contains(&sample.identity());
    }
    sample.windowed
        && !name_ignored(&sample.process.name)
        && (in_folder(&sample.path, folder)
            || current.is_some_and(|game| normalized(&sample.path) == normalized(&game.path)))
}
fn observe(candidates: &mut BTreeMap<(u32, u64), Candidate>, samples: Vec<Sample>, now: Duration) {
    let alive: HashSet<_> = samples.iter().map(Sample::identity).collect();
    // An exited launcher must not beat its replacement; creation times also distinguish PID reuse.
    candidates.retain(|identity, _| alive.contains(identity));
    for sample in samples {
        let candidate = candidates
            .entry(sample.identity())
            .or_insert_with(|| Candidate {
                start_cpu: sample.cpu_time,
                peak_working_set: 0,
                first_seen: now,
                last_seen: now,
                sample: sample.clone(),
            });
        if candidate.start_cpu == 0 {
            candidate.start_cpu = sample.cpu_time;
        }
        candidate.peak_working_set = candidate.peak_working_set.max(sample.working_set);
        candidate.last_seen = now;
        candidate.sample = sample;
    }
}
fn select_game<'a>(
    candidates: &'a BTreeMap<(u32, u64), Candidate>,
    root_pid: u32,
    folder: Option<&str>,
    executable: Option<&str>,
    windows: Option<&str>,
    cpu_count: u32,
) -> Option<&'a Sample> {
    let scores: Vec<_> = candidates
        .values()
        .filter_map(|candidate| {
            if candidate.start_cpu == 0
                || candidate.sample.cpu_time < candidate.start_cpu
                || candidate.last_seen <= candidate.first_seen
                || candidate.sample.path.is_empty()
            {
                return None;
            }
            let elapsed = (candidate.last_seen - candidate.first_seen)
                .as_secs_f64()
                .max(0.1);
            let cpu = (candidate.sample.cpu_time - candidate.start_cpu) as f64
                / 10_000_000.
                / (elapsed * f64::from(cpu_count));
            let memory = candidate.peak_working_set as f64 / (1024. * 1024.);
            Some((&candidate.sample, cpu, memory))
        })
        .collect();
    let max_cpu = scores.iter().map(|(_, cpu, _)| *cpu).fold(0., f64::max);
    let max_memory = scores
        .iter()
        .map(|(_, _, memory)| *memory)
        .fold(0., f64::max);
    let cpu_weight = if max_cpu < 0.08 { 0.5 } else { 0.7 };
    let mut best = None;
    let mut best_score = -1.;
    for (sample, cpu, memory) in scores {
        let cpu_norm = if max_cpu > 0. { cpu / max_cpu } else { 0. };
        let memory_norm = if max_memory > 0. {
            memory / max_memory
        } else {
            0.
        };
        let preferred = in_folder(&sample.path, folder);
        let mut score = cpu_weight * cpu_norm + (1. - cpu_weight) * memory_norm;
        if preferred {
            score += 0.2;
        }
        if executable.is_some_and(|exe| normalized(exe) == normalized(&sample.path)) {
            score += 0.25;
        }
        if sample.process.pid == root_pid {
            score += if preferred { 0.05 } else { -0.05 };
        }
        score += cpu.min(1.) * 0.15;
        if windows.is_some_and(|path| !path.is_empty()) {
            if in_folder(&sample.path, windows) {
                score -= 0.2;
                if cpu < 0.02 && memory < 48. {
                    score -= 0.05;
                }
            }
        } else if cpu < 0.015 && memory < 32. {
            score -= 0.05;
        }
        if score > best_score {
            best_score = score;
            best = Some(sample);
        }
    }
    best
}
fn retarget<'a>(current: Option<&Sample>, selected: Option<&'a Sample>) -> Option<&'a Sample> {
    selected.filter(|next| current.is_none_or(|game| game.identity() != next.identity()))
}
/// Lossless Scaling for one running app.
#[derive(Clone)]
struct Applied {
    settings: PathBuf,
    program: PathBuf,
    session: u32,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct SettingsJournal {
    program: PathBuf,
    session: u32,
}
/// Where Lossless Scaling is with the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// It waits for the game, or starts.
    Starting,
    /// It was started for the game and told to scale it.
    On,
    /// It does not run for the game.
    Failed(Cause),
}
/// Why Lossless Scaling does not run for the game. A device is told this and nothing else: the
/// error itself can name the PC's user, so it goes to the host's log only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// It has no settings yet.
    NeverOpened,
    /// It has no hotkey Rubylight could press.
    NoHotkey,
    /// Somebody closed it, or it closed itself.
    Closed,
    /// Another window was in front of the game.
    NotInFront,
    /// Anything else.
    NotStarted,
}
impl Cause {
    fn of(error: &anyhow::Error) -> Self {
        error
            .downcast_ref::<Self>()
            .copied()
            .unwrap_or(Self::NotStarted)
    }
}
impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NeverOpened => "Lossless Scaling was never opened on this PC",
            Self::NoHotkey => "Lossless Scaling has no hotkey set that Rubylight can press",
            Self::Closed => "Lossless Scaling closed or was closed on the PC",
            Self::NotInFront => "the game was not in front for Lossless Scaling",
            Self::NotStarted => "Lossless Scaling did not start for the game",
        })
    }
}
impl std::error::Error for Cause {}
/// `error` without the folder of `settings`, which holds the name of the PC's user.
fn without_user(error: &str, settings: Option<&Path>) -> String {
    match settings.and_then(Path::parent).map(Path::to_string_lossy) {
        Some(folder) if !folder.is_empty() => {
            error.replace(&*folder, r"%LOCALAPPDATA%\Lossless Scaling")
        }
        _ => error.to_owned(),
    }
}
/// Told of every change of the [`State`], on the worker's thread.
pub type Told = Box<dyn Fn(&State) + Send>;
/// The game [`Session`] starts Lossless Scaling for.
pub struct Game {
    /// The processes that are not the game's.
    pub baseline: Vec<butterpollo_session::steam::Process>,
    pub root_pid: u32,
    /// Names the game's folder once it is known (it may change).
    pub folder: Box<dyn Fn() -> Option<String> + Send>,
    /// Somebody plays it already, so nothing waits for it to start.
    pub running: bool,
}
/// What Lossless Scaling is to run with, and a change that has yet to last.
struct Wanted {
    now: Options,
    /// It was started with `now`, so another profile starts it again.
    taken: bool,
    /// Its hotkey is the person's to press, so it stays with `now`: started again, it would do
    /// nothing until they press once more.
    by_hand: bool,
    /// Taken once it stood for [`HELD`]; since when it stands.
    next: Option<(Options, Instant)>,
}
impl Wanted {
    fn new(options: Options) -> Self {
        Self {
            now: options,
            taken: false,
            by_hand: false,
            next: None,
        }
    }
    fn leave_to_the_person(&mut self) {
        (self.by_hand, self.next) = (true, None);
    }
    /// `options` are wanted: at once, or once they lasted from `since` on. True when Lossless
    /// Scaling is started again for them now.
    fn follow(&mut self, options: Options, slower: Slower, since: Option<Instant>) -> bool {
        if self.by_hand || self.taken && enough(&self.now.profile, &options.profile, slower) {
            self.next = None;
            return false;
        }
        if let Some(since) = since.filter(|_| self.taken) {
            let known = self.next.as_ref();
            if known.is_none_or(|(next, _)| next.profile != options.profile) {
                self.next = Some((options, since));
            }
            return false;
        }
        (self.now, self.next) = (options, None);
        self.taken
    }
    /// What counts at `now`.
    fn at(&mut self, now: Instant) -> &Options {
        if let Some((next, _)) = self
            .next
            .take_if(|(_, since)| now.saturating_duration_since(*since) >= HELD)
        {
            self.now = next;
        }
        &self.now
    }
}
/// What becomes of frames generated already when a stream shows fewer. They cost the game nothing
/// (its cap stays half of what runs), and starting Lossless Scaling again leaves it without any
/// for some seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slower {
    /// They stay: the stream may soon be back, as after Automatic quality.
    Stays,
    /// Somebody chose that rate and will see it for long: they stay when the stream shows every
    /// second or third of them. 120 on 90 moves unevenly.
    StaysWhenEven,
}
/// Whether Lossless Scaling running with `now` does for `wanted` too.
fn enough(now: &Profile, wanted: &Profile, slower: Slower) -> bool {
    let target = match (now.target_fps, wanted.target_fps) {
        (Some(now), Some(wanted)) => {
            let times = now / wanted;
            wanted <= now && (slower == Slower::Stays || (times - times.round()).abs() < 0.01)
        }
        (now, wanted) => now == wanted,
    };
    target
        && *now
            == Profile {
                target_fps: now.target_fps,
                ..wanted.clone()
            }
}
/// What the worker shares with its [`Session`].
struct Shared {
    stop: AtomicBool,
    wanted: Mutex<Wanted>,
    applied: Mutex<Option<Applied>>,
    state: Mutex<State>,
    told: Mutex<Told>,
}
impl Shared {
    fn tell(&self, state: State) {
        let changed = {
            let mut held = locked(&self.state);
            let changed = *held != state;
            held.clone_from(&state);
            changed
        };
        if changed && !self.stop.load(Ordering::Acquire) {
            locked(&self.told)(&state);
        }
    }
}
fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub struct Session {
    shared: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Session {
    pub fn start(options: Options, configured_program: String, game: Game, told: Told) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            wanted: Mutex::new(Wanted::new(options)),
            applied: Mutex::new(None),
            state: Mutex::new(State::Starting),
            told: Mutex::new(told),
        });
        let worker = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("lossless-scaling".into())
                .spawn(move || {
                    if let Err(error) = run(&configured_program, &game, &shared) {
                        let cause = Cause::of(&error);
                        let settings = butterpollo_win_io::lossless::settings_path();
                        let error = without_user(&format!("{error:#}"), settings.as_deref());
                        tracing::warn!(%error, "Lossless Scaling does not run for the game");
                        shared.tell(State::Failed(cause));
                    }
                })
                .ok()
        };
        Self { shared, worker }
    }
    pub fn state(&self) -> State {
        locked(&self.shared.state).clone()
    }
    /// Takes the options of the stream that shows the game now, or those chosen in its menu.
    /// Lossless Scaling is started again only when what it runs with is not [`enough`] for them;
    /// true then, and it is [`State::Starting`] at once without the news of it.
    pub fn follow(&self, options: Options, slower: Slower) -> bool {
        let again = locked(&self.shared.wanted).follow(options, slower, None);
        let mut state = locked(&self.shared.state);
        let again = again && *state == State::On;
        if again {
            *state = State::Starting;
        }
        again
    }
    /// The stream changed while it runs: as [`Self::follow`], once the change lasts.
    pub fn follow_later(&self, options: Options, slower: Slower) {
        locked(&self.shared.wanted).follow(options, slower, Some(Instant::now()));
    }
    /// Whether it scales the game without generated frames and cannot take them up: Rubylight
    /// cannot press its hotkey.
    pub fn only_scales(&self) -> bool {
        let wanted = locked(&self.shared.wanted);
        wanted.by_hand && !wanted.now.frame_generation
    }
    /// The frame rate it generates up to now; `None` for scaling alone.
    pub fn target_fps(&self) -> Option<f64> {
        locked(&self.shared.wanted).now.profile.target_fps
    }
    /// One in `state` that starts nothing and touches no settings.
    #[cfg(all(test, any(windows, target_os = "linux")))]
    pub(crate) fn standing(options: Options, state: State) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            wanted: Mutex::new(Wanted {
                taken: state != State::Starting,
                ..Wanted::new(options)
            }),
            applied: Mutex::new(None),
            state: Mutex::new(state),
            told: Mutex::new(Box::new(|_| {})),
        });
        Self {
            shared,
            worker: None,
        }
    }
    /// [`Self::standing`], without a hotkey Rubylight could press.
    #[cfg(all(test, any(windows, target_os = "linux")))]
    pub(crate) fn left_to_the_person(self) -> Self {
        locked(&self.shared.wanted).leave_to_the_person();
        self
    }
    #[cfg(all(test, any(windows, target_os = "linux")))]
    pub(crate) fn options(&self) -> Options {
        locked(&self.shared.wanted).now.clone()
    }
    /// Close Lossless Scaling and remove the profile.
    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let Some(applied) = locked(&self.shared.applied).take() else {
            return;
        };
        match cleanup_applied(&applied) {
            Ok(_) => tracing::info!("closed Lossless Scaling and removed the stream's profile"),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "the Lossless Scaling profile could not be removed")
            }
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.finish();
    }
}
fn lossless_processes(program: &Path, session: u32) -> std::collections::BTreeMap<u32, u64> {
    let Ok(program) = std::fs::canonicalize(program) else {
        return BTreeMap::new();
    };
    butterpollo_win_io::process::processes()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            butterpollo_win_io::lossless::PROCESSES
                .iter()
                .any(|n| p.name.eq_ignore_ascii_case(n))
        })
        .filter(|p| {
            butterpollo_win_io::process::process_session(p.pid).ok() == Some(session)
                && butterpollo_win_io::process::image_path(p.pid)
                    .and_then(|path| std::fs::canonicalize(path).ok())
                    .is_some_and(|path| path.as_os_str().eq_ignore_ascii_case(program.as_os_str()))
        })
        .map(|p| (p.pid, p.started))
        .collect()
}
fn close_lossless(program: &Path, session: u32) {
    butterpollo_win_io::process::stop_processes(
        &lossless_processes(program, session),
        Duration::from_secs(4),
    );
}
fn wait(stop: &AtomicBool, duration: Duration) -> bool {
    let until = Instant::now() + duration;
    while Instant::now() < until {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        std::thread::sleep(
            until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100)),
        );
    }
    !stop.load(Ordering::Acquire)
}
trait MonitorOps {
    fn processes(&self) -> Result<Vec<butterpollo_session::steam::Process>>;
    fn image_path(&self, pid: u32) -> Option<String>;
    fn has_window(&self, pid: u32) -> bool;
    fn usage(&self, pid: u32) -> Option<(u64, u64, u64)>;
    fn is_alive(&self, pid: u32, started: u64) -> bool;
    fn wait(&self, stop: &AtomicBool, duration: Duration) -> bool;
    fn apply(&mut self, game: &Sample, folder: Option<&str>) -> Result<()>;
    /// Once per poll: an error when nobody waits any longer.
    fn overdue(&self) -> Result<()> {
        Ok(())
    }
    /// Looks at Lossless Scaling itself, applied before, once per poll: true when it has to be
    /// applied again to the same game.
    fn outdated(&mut self, _processes: &[butterpollo_session::steam::Process]) -> Result<bool> {
        Ok(false)
    }
}

/// How long Lossless Scaling may be gone before it counts as closed. Steam's copy may end and
/// come back once as it starts.
const GONE: Duration = Duration::from_secs(15);

struct WinMonitor<'a> {
    shared: &'a Shared,
    program: &'a Path,
    settings: &'a Path,
    /// The game was running before Lossless Scaling was asked for: from the stream's menu.
    running: bool,
    started: Instant,
    /// It ran for the game once.
    ran: bool,
    /// The profile in Lossless Scaling, and the game it is for.
    last: Option<(Profile, (u32, u64))>,
    /// It is open, and its hotkey waits for the game to be in front.
    pending: Option<Hotkey>,
    /// Since when Lossless Scaling is gone.
    gone: Option<Instant>,
}
impl WinMonitor<'_> {
    fn runs(&mut self) {
        self.ran = true;
        self.shared.tell(State::On);
    }
}

impl MonitorOps for WinMonitor<'_> {
    fn processes(&self) -> Result<Vec<butterpollo_session::steam::Process>> {
        butterpollo_win_io::process::processes()
    }
    fn image_path(&self, pid: u32) -> Option<String> {
        butterpollo_win_io::process::image_path(pid)
    }
    fn has_window(&self, pid: u32) -> bool {
        !butterpollo_win_io::lossless::windows_of(pid).is_empty()
    }
    fn usage(&self, pid: u32) -> Option<(u64, u64, u64)> {
        butterpollo_win_io::process::usage(pid)
            .map(|usage| (usage.started, usage.cpu_time, usage.working_set))
    }
    fn is_alive(&self, pid: u32, started: u64) -> bool {
        butterpollo_win_io::process::creation_time(pid) == started
    }
    fn wait(&self, stop: &AtomicBool, duration: Duration) -> bool {
        wait(stop, duration)
    }
    fn apply(&mut self, game: &Sample, folder: Option<&str>) -> Result<()> {
        let options = {
            let mut wanted = locked(&self.shared.wanted);
            (wanted.taken, wanted.by_hand) = (true, false);
            wanted.at(Instant::now()).clone()
        };
        let played = self.running
            || self
                .last
                .as_ref()
                .is_some_and(|(_, last)| *last == game.identity());
        // Nothing fills the gap the game's cap leaves until it runs again.
        self.shared.tell(State::Starting);
        self.last = Some((options.profile.clone(), game.identity()));
        (self.gone, self.pending) = (None, None);
        let start = Start {
            options: &options,
            program: self.program,
            settings: self.settings,
            asked: self.running && options.frame_generation,
            played,
        };
        match apply_game(
            &start,
            game,
            folder,
            &self.shared.stop,
            &self.shared.applied,
        )? {
            Pressed::Yes => self.runs(),
            Pressed::ByHand => {
                locked(&self.shared.wanted).leave_to_the_person();
                self.runs();
            }
            Pressed::WhenInFront(hotkey) => self.pending = Some(hotkey),
        }
        Ok(())
    }
    fn overdue(&self) -> Result<()> {
        if !self.running || self.ran || self.started.elapsed() < PATIENCE {
            return Ok(());
        }
        // Scaling alone goes on after the switch: nobody waits for that.
        if !locked(&self.shared.wanted).now.frame_generation {
            return Ok(());
        }
        Err(match self.pending {
            Some(_) => Cause::NotInFront,
            None => Cause::NotStarted,
        }
        .into())
    }
    fn outdated(&mut self, processes: &[butterpollo_session::steam::Process]) -> Result<bool> {
        let there = processes.iter().any(|process| {
            butterpollo_win_io::lossless::PROCESSES
                .iter()
                .any(|name| process.name.eq_ignore_ascii_case(name))
        });
        if there {
            self.gone = None;
        } else if self.gone.get_or_insert_with(Instant::now).elapsed() >= GONE {
            return Err(Cause::Closed.into());
        }
        let Some((last, (game, _))) = self.last.as_ref() else {
            return Ok(false);
        };
        if locked(&self.shared.wanted).at(Instant::now()).profile != *last {
            return Ok(true);
        }
        // Whoever left the game for another window finds it with its frames on coming back.
        if let Some(hotkey) = &self.pending
            && press_for(*game, hotkey, &self.shared.stop)
        {
            self.pending = None;
            self.runs();
        }
        Ok(false)
    }
}

fn run(configured_program: &str, game: &Game, shared: &Shared) -> Result<()> {
    let program = butterpollo_win_io::lossless::program(configured_program)
        .context("Lossless Scaling was not found; set its path in Settings")?;
    let settings = butterpollo_win_io::lossless::settings_path().context("no signed-in user")?;
    if let Err(error) = recover_from_journal(&settings) {
        tracing::warn!(error = %format!("{error:#}"), "failed to recover previous Lossless Scaling profile");
    }
    let known: HashSet<(u32, u64)> = game.baseline.iter().map(|p| (p.pid, p.started)).collect();
    let (cpu_count, windows) = butterpollo_win_io::lossless::scoring_environment();
    let mut ops = WinMonitor {
        shared,
        program: &program,
        settings: &settings,
        running: game.running,
        started: Instant::now(),
        ran: false,
        last: None,
        pending: None,
        gone: None,
    };
    // A game that runs is told from its helpers in a moment and has nothing left to start.
    let (observation, launch_delay) = if game.running {
        (RUNNING_OBSERVATION, Duration::ZERO)
    } else {
        let delay = locked(&shared.wanted).now.launch_delay;
        (OBSERVATION, Duration::from_secs(delay))
    };
    monitor_with(
        &known,
        game.root_pid,
        game.folder.as_ref(),
        &shared.stop,
        windows.as_deref(),
        cpu_count,
        observation,
        POLL,
        launch_delay,
        &mut ops,
    )
}

#[allow(clippy::too_many_arguments)]
fn monitor_with(
    known: &HashSet<(u32, u64)>,
    root_pid: u32,
    folder: &(dyn Fn() -> Option<String> + Send),
    stop: &AtomicBool,
    windows: Option<&str>,
    cpu_count: u32,
    observation: Duration,
    poll: Duration,
    launch_delay: Duration,
    ops: &mut impl MonitorOps,
) -> Result<()> {
    let mut current: Option<Sample> = None;
    let mut paths: HashMap<(u32, u64), Option<String>> = HashMap::new();
    loop {
        let folder = folder().filter(|f| !f.trim().is_empty()).or_else(|| {
            current
                .as_ref()
                .and_then(|game| Path::new(&game.path).parent())
                .map(|path| path.to_string_lossy().into_owned())
        });
        let started = Instant::now();
        let mut candidates = BTreeMap::new();
        while started.elapsed() < observation {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let processes = ops.processes()?;
            ops.overdue()?;
            if let Some(game) = &current
                && ops.outdated(&processes)?
                && ops.is_alive(game.process.pid, game.process.started)
            {
                tracing::info!(game = %game.process.name, "the stream changed; starting Lossless Scaling again with its new profile");
                ops.apply(game, folder.as_deref())?;
            }
            let live: HashSet<(u32, u64)> = processes.iter().map(|p| (p.pid, p.started)).collect();
            paths.retain(|identity, _| live.contains(identity));
            let samples = processes
                .into_iter()
                .filter(|p| prefilter_process(p, known, current.as_ref()))
                .filter_map(|process| {
                    let identity = (process.pid, process.started);
                    let path =
                        cached_image_path_entry(&mut paths, identity, |pid| ops.image_path(pid))?;
                    let mut sample = Sample {
                        windowed: true,
                        process,
                        path,
                        cpu_time: 0,
                        working_set: 0,
                    };
                    if !eligible(&sample, known, current.as_ref(), folder.as_deref()) {
                        return None;
                    }
                    if current.is_some() {
                        sample.windowed = ops.has_window(sample.process.pid);
                        if !sample.windowed {
                            return None;
                        }
                    }
                    let (usage_started, cpu_time, working_set) = ops.usage(sample.process.pid)?;
                    if usage_started != sample.process.started {
                        return None;
                    }
                    sample.cpu_time = cpu_time;
                    sample.working_set = working_set;
                    Some(sample)
                })
                .collect();
            observe(&mut candidates, samples, started.elapsed());
            if !ops.wait(stop, poll) {
                return Ok(());
            }
        }
        let selected = select_game(
            &candidates,
            current.as_ref().map_or(root_pid, |game| game.process.pid),
            folder.as_deref(),
            current.as_ref().map(|game| game.path.as_str()),
            windows,
            cpu_count,
        )
        .or_else(|| {
            // The focus selector can still use a window when no CPU samples were usable.
            current
                .as_ref()
                .and_then(|_| candidates.values().next().map(|c| &c.sample))
        });
        let Some(game) = retarget(current.as_ref(), selected).cloned() else {
            continue;
        };
        if current.is_none() && !ops.wait(stop, launch_delay) {
            return Ok(());
        }
        if !ops.is_alive(game.process.pid, game.process.started) {
            continue;
        }
        tracing::info!(game = %game.process.name, pid = game.process.pid, "targeting Lossless Scaling at the game");
        ops.apply(&game, folder.as_deref())?;
        current = Some(game);
    }
}
/// Verifies that no existing component in `path` is a reparse point (junction or
/// symlink) before the host (often running elevated) reads or writes it.
fn refuse_reparse_points(path: &Path) -> Result<()> {
    // Lossless Scaling doesn't exist for macOS: refuse rather than skip the check.
    #[cfg(target_os = "macos")]
    anyhow::bail!(
        "Lossless Scaling isn't available on macOS: {}",
        path.display()
    );
    #[cfg(any(windows, target_os = "linux"))]
    {
        use butterpollo_win_io::os::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

        let mut current = std::path::PathBuf::new();
        for component in path.components() {
            current.push(component);
            if matches!(
                component,
                std::path::Component::Prefix(_) | std::path::Component::RootDir
            ) {
                continue;
            }
            match std::fs::symlink_metadata(&current) {
                Ok(meta) => {
                    anyhow::ensure!(
                        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                        "refusing reparse point in {}",
                        current.display()
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(error).with_context(|| format!("checking {}", current.display()));
                }
            }
        }
        Ok(())
    }
}

/// Runs a Lossless Scaling file operation as the signed-in Windows user so
/// user-controlled AppData folders are never read, replaced, or deleted with
/// SYSTEM privileges; unit tests run against temp directories as themselves.
fn as_user<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    if cfg!(test) {
        return work();
    }
    butterpollo_win_io::user_folder::as_user(work).map_err(|error| anyhow::anyhow!("{error}"))?
}

/// Pins the parent folder of `path` open without sharing deletion so it cannot
/// be renamed or swapped to a junction between `refuse_reparse_points` and the
/// file operation.
fn hold_parent(path: &Path) -> Result<Option<butterpollo_win_io::process::Hold>> {
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(None);
    };
    match butterpollo_win_io::process::Hold::new([parent]) {
        Ok(hold) => Ok(Some(hold)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("opening {}", parent.display())),
    }
}

fn read_bounded(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>> {
    use std::io::Read;

    let file = {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use butterpollo_win_io::os::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        match options.open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
        }
    };
    #[cfg(windows)]
    {
        use butterpollo_win_io::os::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let meta = file
            .metadata()
            .with_context(|| format!("checking {}", path.display()))?;
        anyhow::ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "refusing reparse point in {}",
            path.display()
        );
    }
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    anyhow::ensure!(
        bytes.len() <= max_bytes,
        "{} exceeds {} byte limit",
        path.display(),
        max_bytes
    );
    Ok(Some(bytes))
}

fn read_settings(path: &Path) -> Result<String> {
    as_user(|| {
        let _hold = hold_parent(path)?;
        refuse_reparse_points(path)?;
        let bytes = read_bounded(path, MAX_SETTINGS_BYTES)?
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "settings file missing")
            })
            .with_context(|| format!("reading {}", path.display()))?;
        String::from_utf8(bytes).with_context(|| format!("reading {}", path.display()))
    })
}

fn write_settings(path: &Path, contents: &[u8]) -> Result<()> {
    as_user(|| {
        let _hold = hold_parent(path)?;
        refuse_reparse_points(path)?;
        butterpollo_session::state::atomic_write(path, contents)
    })
}

fn journal_path(settings: &Path) -> PathBuf {
    settings.with_file_name(".rubylight-lossless.journal.json")
}

fn is_lossless_program(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            butterpollo_win_io::lossless::PROCESSES
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
        })
}

fn read_journal(settings: &Path) -> Result<Option<Vec<u8>>> {
    let journal = journal_path(settings);
    as_user(|| {
        let _hold = hold_parent(&journal)?;
        refuse_reparse_points(&journal)?;
        read_bounded(&journal, MAX_JOURNAL_BYTES)
    })
}

fn write_journal(settings: &Path, entry: &SettingsJournal) -> Result<()> {
    let journal = journal_path(settings);
    let bytes = serde_json::to_vec(entry)?;
    as_user(|| {
        let _hold = hold_parent(&journal)?;
        refuse_reparse_points(&journal)?;
        butterpollo_session::state::atomic_write(&journal, &bytes)
    })
}

fn remove_journal(settings: &Path) -> Result<()> {
    let journal = journal_path(settings);
    as_user(|| {
        let _hold = hold_parent(&journal)?;
        refuse_reparse_points(&journal)?;
        butterpollo_session::state::remove_if_there(&journal)
            .with_context(|| format!("removing {}", journal.display()))
    })
}

fn restore_settings_file(settings: &Path) -> Result<()> {
    let text = read_settings(settings)?;
    if let Some(restored) = without_profile(&text)? {
        write_settings(settings, restored.as_bytes())?;
    }
    Ok(())
}

fn cleanup_applied(applied: &Applied) -> Result<()> {
    cleanup_applied_with(applied, &JOURNAL_LOCK, close_lossless)
}

fn cleanup_applied_with(
    applied: &Applied,
    journal_lock: &Mutex<usize>,
    close: impl FnOnce(&Path, u32),
) -> Result<()> {
    let mut active = journal_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *active = active.saturating_sub(1);
    close(&applied.program, applied.session);
    restore_settings_file(&applied.settings)?;
    remove_journal(&applied.settings)
}

fn recover_from_journal(settings: &Path) -> Result<()> {
    let current_session = butterpollo_win_io::process::current_session().ok();
    recover_from_journal_with(settings, current_session, close_lossless)
}

fn recover_from_journal_with(
    settings: &Path,
    current_session: Option<u32>,
    close: impl FnOnce(&Path, u32),
) -> Result<()> {
    recover_from_journal_with_lock(settings, current_session, close, &JOURNAL_LOCK)
}

fn recover_from_journal_with_lock(
    settings: &Path,
    current_session: Option<u32>,
    close: impl FnOnce(&Path, u32),
    journal_lock: &Mutex<usize>,
) -> Result<()> {
    let active = journal_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *active > 0 {
        return Ok(());
    }
    let Some(bytes) = read_journal(settings)? else {
        return Ok(());
    };
    if let Ok(entry) = serde_json::from_slice::<SettingsJournal>(&bytes)
        && is_lossless_program(&entry.program)
        && current_session.is_some_and(|session| entry.session == session)
    {
        close(&entry.program, entry.session);
    }
    restore_settings_file(settings)?;
    remove_journal(settings)
}

fn recover_on_startup_once() -> bool {
    let Some(settings) = butterpollo_win_io::lossless::settings_path() else {
        return false;
    };
    if let Err(error) = recover_from_journal(&settings) {
        tracing::warn!(
            error = %format!("{error:#}"),
            "could not recover orphaned Lossless Scaling profile on startup"
        );
    }
    true
}

/// Removes an orphaned `Settings.xml` profile recorded by a crashed Lossless Scaling session.
pub fn recover_on_startup() {
    let _ = recover_on_startup_once();
}

/// Runs startup orphaned-profile recovery, waiting for an interactive user
/// sign-in when the host boots as SYSTEM at the login screen.
pub async fn recover_on_startup_task(h: crate::state::Shared) {
    loop {
        if h.stop.load(Ordering::Acquire) {
            return;
        }
        let done = tokio::task::spawn_blocking(recover_on_startup_once)
            .await
            .unwrap_or(true);
        if done || !butterpollo_win_io::process::is_system() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn apply_settings_and_journal(
    options: &Options,
    program: &Path,
    settings: &Path,
    session: u32,
    filter_text: &str,
    applied: &Mutex<Option<Applied>>,
) -> Result<String> {
    apply_settings_and_journal_with(
        options,
        program,
        settings,
        session,
        filter_text,
        applied,
        write_settings,
    )
}

fn apply_settings_and_journal_with(
    options: &Options,
    program: &Path,
    settings: &Path,
    session: u32,
    filter_text: &str,
    applied: &Mutex<Option<Applied>>,
    write_fn: impl FnOnce(&Path, &[u8]) -> Result<()>,
) -> Result<String> {
    apply_settings_and_journal_with_lock(
        options,
        program,
        settings,
        session,
        filter_text,
        applied,
        write_fn,
        &JOURNAL_LOCK,
    )
}

#[allow(clippy::too_many_arguments)]
fn apply_settings_and_journal_with_lock(
    options: &Options,
    program: &Path,
    settings: &Path,
    session: u32,
    filter_text: &str,
    applied: &Mutex<Option<Applied>>,
    write_fn: impl FnOnce(&Path, &[u8]) -> Result<()>,
    journal_lock: &Mutex<usize>,
) -> Result<String> {
    let mut active = journal_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let text = read_settings(settings).map_err(|error| {
        let missing = error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        if missing {
            error.context(Cause::NeverOpened)
        } else {
            error
        }
    })?;
    let updated = with_profile(&text, &options.profile, filter_text)?;
    let had_applied = applied
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some();
    write_journal(
        settings,
        &SettingsJournal {
            program: program.to_owned(),
            session,
        },
    )
    .context("could not persist Lossless Scaling crash journal")?;
    if let Err(error) = write_fn(settings, updated.as_bytes()) {
        if !had_applied {
            let _ = remove_journal(settings);
        }
        return Err(error);
    }
    *applied
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Applied {
        settings: settings.to_owned(),
        program: program.to_owned(),
        session,
    });
    if !had_applied {
        *active += 1;
    }
    Ok(updated)
}

/// How Lossless Scaling is started for a game.
struct Start<'a> {
    options: &'a Options,
    program: &'a Path,
    settings: &'a Path,
    /// Somebody turned it on in the stream's menu and is told when it does not come up. From the
    /// console's choice it is started as well as it can be.
    asked: bool,
    /// Somebody plays the game already, so it keeps the front while Lossless Scaling starts.
    played: bool,
}
/// Its hotkey: the modifiers' virtual keys and the key's.
type Hotkey = (Vec<u16>, u16);
/// What became of Lossless Scaling's hotkey.
enum Pressed {
    /// Pressed, or not needed.
    Yes,
    /// It has none that Rubylight could press; the person does.
    ByHand,
    /// Another window is in front of the game.
    WhenInFront(Hotkey),
}

fn apply_game(
    start: &Start<'_>,
    game: &Sample,
    folder: Option<&str>,
    stop: &AtomicBool,
    applied: &Mutex<Option<Applied>>,
) -> Result<Pressed> {
    let Start {
        options,
        program,
        settings,
        asked,
        played,
    } = *start;
    let session = butterpollo_win_io::process::current_session()?;
    close_lossless(program, session);
    if stop.load(Ordering::Acquire) {
        return Ok(Pressed::Yes);
    }
    let filter_text = filter(
        folder
            .map(Path::new)
            .or_else(|| Path::new(&game.path).parent()),
        std::slice::from_ref(&game.process.name),
    );
    let updated =
        apply_settings_and_journal(options, program, settings, session, &filter_text, applied)?;
    if stop.load(Ordering::Acquire) {
        return Ok(Pressed::Yes);
    }
    let spawn = if played {
        butterpollo_win_io::process::Process::spawn_detached_behind
    } else {
        butterpollo_win_io::process::Process::spawn_detached
    };
    spawn(
        program,
        &[],
        butterpollo_win_io::process::Target::User { elevated: false },
    )
    .context("Lossless Scaling could not be started")?;
    let started = Instant::now();
    let (lossless, there) = loop {
        let there = lossless_processes(program, session).keys().next().copied();
        if let Some(pid) = there
            && !butterpollo_win_io::lossless::windows_of(pid).is_empty()
        {
            break (Some(pid), true);
        }
        // Set to start in the tray, it shows no window and still takes its hotkey.
        let patience = if there.is_some() {
            Duration::from_secs(10)
        } else {
            GONE
        };
        if started.elapsed() > patience || !wait(stop, Duration::from_millis(200)) {
            break (None, there.is_some());
        }
    };
    if stop.load(Ordering::Acquire) {
        return Ok(Pressed::Yes);
    }
    if !there {
        if asked {
            return Err(Cause::Closed.into());
        }
        tracing::warn!("Lossless Scaling closed again as it started");
    }
    if options.legacy_auto_detect {
        // Lossless Scaling scales the game by itself (AutoScale).
        return Ok(Pressed::Yes);
    }
    if let Some(pid) = lossless {
        butterpollo_win_io::lossless::minimize(pid);
    }
    let Some(hotkey) = hotkey(&updated) else {
        if asked {
            return Err(Cause::NoHotkey.into());
        }
        tracing::warn!(
            "Lossless Scaling has no usable hotkey; it runs with the game's profile and waits for its hotkey"
        );
        return Ok(Pressed::ByHand);
    };
    for attempt in 1..=3 {
        let (focused, sent) = if played {
            let focused = butterpollo_win_io::lossless::in_front(game.process.pid)
                || butterpollo_win_io::lossless::focus_quietly(game.process.pid);
            (
                focused,
                focused && press_for(game.process.pid, &hotkey, stop),
            )
        } else {
            let focused = butterpollo_win_io::lossless::focus(game.process.pid);
            if !wait(stop, Duration::from_millis(250)) {
                return Ok(Pressed::Yes);
            }
            (
                focused,
                butterpollo_win_io::lossless::press(&hotkey.0, hotkey.1),
            )
        };
        tracing::debug!(attempt, focused, sent, "sent the Lossless Scaling hotkey");
        if (focused && sent) || !wait(stop, Duration::from_millis(500)) {
            return Ok(Pressed::Yes);
        }
    }
    // At a game's start a launcher may still be in front; the game's own window follows.
    Ok(if played {
        Pressed::WhenInFront(hotkey)
    } else {
        Pressed::Yes
    })
}
/// Presses Lossless Scaling's hotkey for the game `pid`, in front for a moment already. It scales
/// the window in front, whichever that is, so nothing is pressed once the game was left.
fn press_for(pid: u32, (modifiers, key): &Hotkey, stop: &AtomicBool) -> bool {
    butterpollo_win_io::lossless::in_front(pid)
        && wait(stop, Duration::from_millis(250))
        && butterpollo_win_io::lossless::in_front(pid)
        && butterpollo_win_io::lossless::press(modifiers, *key)
}

#[cfg(test)]
mod tests;
