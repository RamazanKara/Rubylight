//! A session's game instances: which processes Nucleus started for which
//! player, each instance's game window, and keeping those windows parked
//! beside the PC's desktop at their stream's size.
use anyhow::Result;
use butterpollo_session::audio_scope::Identity;
use butterpollo_session::nucleus::window::{self, Rect, Window};
use butterpollo_session::steam::Process;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

/// What a session reads and changes on the desktop: Win32 on the PC, fakes
/// in tests.
pub trait Desktop: Send {
    fn processes(&mut self) -> Result<Vec<Process>>;
    fn image_path(&mut self, pid: u32) -> Option<String>;
    /// Every top-level window.
    fn windows(&mut self) -> Result<Vec<Window>>;
    fn monitors(&mut self) -> Result<Vec<Rect>>;
    /// The virtual screen: the rectangle around every monitor.
    fn virtual_screen(&mut self) -> Rect;
    /// Move and size a window without activating it.
    fn place(&mut self, window: u64, to: Rect) -> Result<()>;
    /// Take away a window's title bar and sizing border, so its stream
    /// shows only the game.
    fn unframe(&mut self, window: u64) -> Result<()>;
    /// Have Windows draw a window where no monitor is, too; it looks the same.
    fn layer(&mut self, window: u64) -> Result<()>;
    /// Keep Windows from throttling these background processes; the ones
    /// no longer listed get their settings back.
    fn unthrottle(&mut self, processes: &BTreeSet<u32>);
    /// The visible child window with this text in a window of `processes`:
    /// the profile's entry in Nucleus' list. An error when several match.
    fn label(&mut self, processes: &BTreeSet<u32>, text: &str) -> Result<Option<u64>>;
    /// The visible button a WinForms window of `processes` calls `name` in
    /// its program: Nucleus' Play shows only a picture.
    fn button(&mut self, processes: &BTreeSet<u32>, name: &str) -> Result<Option<u64>>;
    /// Click it as the mouse would; refused while another window covers it.
    fn click(&mut self, label: u64) -> Result<()>;
    /// The foreground window and its process.
    fn foreground(&mut self) -> Option<(u64, u32)>;
    /// Recheck after the asynchronous move. A window on screen retains focus.
    fn parked(&mut self, game: (u64, u32), monitors: &[Rect]) -> bool {
        self.windows().is_ok_and(|windows| {
            windows.iter().any(|w| {
                (w.id, w.pid) == game && w.visible && !window::on_monitor(w.rect, monitors)
            })
        })
    }
    /// Only while the same game is still in front, give the foreground
    /// back to the PC's last window or, if gone, the Windows desktop.
    fn return_focus(&mut self, game: (u64, u32), previous: Option<(u64, u32)>);
    /// Bring a window to the front, activated: whether it is in front.
    fn to_front(&mut self, window: u64) -> bool;
    /// Whether nobody uses the PC: no local input for a while, or only the
    /// desktop or taskbar in front. A window taken to the front then takes
    /// nobody's focus.
    fn pc_idle(&mut self) -> bool;
    /// The visible message boxes (`#32770` dialogs) of `processes`, and those
    /// Windows shows for any program (hard errors): with no processes, those
    /// alone.
    fn message_boxes(&mut self, processes: &BTreeSet<u32>) -> Result<Vec<MessageBox>>;
    /// Close the WinForms form of `processes` shown with `ShowDialog`, as
    /// its close button does: the visible, enabled one whose owner it
    /// disabled. The ones closed, with what they said.
    fn close_forms(&mut self, processes: &BTreeSet<u32>) -> Result<Vec<MessageBox>>;
    /// The process showing `window`.
    fn owner(&mut self, window: u64) -> Result<u32>;
    /// Whether Windows forces process `pid` to load its images at random
    /// addresses (Exploit protection's "Force randomization for images",
    /// Mandatory ASLR).
    fn forced_aslr(&mut self, pid: u32) -> Result<bool>;
}

/// A message box on the desktop: its window, its caption and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageBox {
    pub window: u64,
    pub caption: String,
    pub text: String,
}

impl MessageBox {
    /// What it says on one line, as a failure quotes it: `caption: text`,
    /// spaces collapsed and cut to a few sentences.
    pub fn summary(&self) -> String {
        const LIMIT: usize = 300;
        let plain = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let (caption, text) = (plain(&self.caption), plain(&self.text));
        let line = match (caption.is_empty(), text.is_empty()) {
            (false, false) => format!("{caption}: {text}"),
            (true, _) => text,
            (false, true) => caption,
        };
        match line.char_indices().nth(LIMIT) {
            Some((at, _)) => format!("{}...", line[..at].trim_end()),
            None => line,
        }
    }
}

/// Passes in a row a window may leave its place before the keeper stops
/// moving it back on every pass (a game that re-centres itself on every
/// frame must not be fought for the whole stream). A game busy loading moves
/// late, so this allows several seconds.
const TRIES: u32 = 20;
/// After [`TRIES`], how many passes apart a window that keeps returning to
/// the PC's monitors, or minimising itself, is put back: never left there,
/// where the PC's keyboard and mouse reach it (#56).
const BACKOFF: u32 = 8;

/// Which Nucleus instance folder a process runs from: Nucleus starts
/// instance k from `...\Instance<k>\...` when it copies or links the game.
pub fn instance_number(path: &str) -> Option<usize> {
    let path = path.replace('/', "\\");
    let mut folders: Vec<&str> = path.split('\\').collect();
    folders.pop();
    folders.iter().find_map(|folder| {
        let rest = folder
            .get(..8)?
            .eq_ignore_ascii_case("instance")
            .then(|| &folder[8..])?;
        (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())).then(|| rest.parse().ok())?
    })
}

fn identity(process: &Process) -> Identity {
    Identity {
        pid: process.pid,
        started: process.started,
    }
}

/// `root` and every process it started, by pid. A parent started after its
/// "child" is a reused pid, not a parent.
pub fn tree(processes: &[Process], root: Identity) -> BTreeSet<Identity> {
    let mut found = BTreeSet::from([root]);
    let mut pending = vec![root];
    while let Some(parent) = pending.pop() {
        for child in processes {
            let child_id = identity(child);
            if child.parent == parent.pid
                && child.started >= parent.started
                && child.pid != parent.pid
                && found.insert(child_id)
            {
                pending.push(child_id);
            }
        }
    }
    found
}

/// Live processes in `processes` that are in `seeds` or descended from any
/// identity in `seeds` (including multi-hop spawns whose root exited before
/// this pass). Rejects PID reuse: a child older than its parent, or spawned
/// after another live process reused the parent's PID, is never included.
fn live_descendants(processes: &[Process], seeds: &BTreeSet<Identity>) -> BTreeSet<Identity> {
    let mut by_parent: HashMap<u32, Vec<&Process>> = HashMap::with_capacity(processes.len());
    let mut by_pid: HashMap<u32, Vec<u64>> = HashMap::with_capacity(processes.len());
    for process in processes {
        by_parent.entry(process.parent).or_default().push(process);
        by_pid.entry(process.pid).or_default().push(process.started);
    }
    let mut known = seeds.clone();
    let mut pending: Vec<Identity> = seeds.iter().copied().collect();
    while let Some(parent) = pending.pop() {
        let Some(children) = by_parent.get(&parent.pid) else {
            continue;
        };
        let reused_at = by_pid.get(&parent.pid).and_then(|starts| {
            starts
                .iter()
                .copied()
                .filter(|&started| started != parent.started)
                .min()
        });
        for &child in children {
            let child_id = identity(child);
            if child.started >= parent.started
                && child.pid != parent.pid
                && reused_at.is_none_or(|reused| child.started < reused)
                && known.insert(child_id)
            {
                pending.push(child_id);
            }
        }
    }
    processes
        .iter()
        .map(identity)
        .filter(|id| known.contains(id))
        .collect()
}

#[derive(Debug)]
struct Slot {
    root: Option<Identity>,
    /// The instance's processes at the last pass.
    tree: BTreeSet<Identity>,
    window: Option<u64>,
    /// The last one there was: on a locked PC none is seen.
    last: Option<u64>,
    requested_size: Option<(u32, u32)>,
    /// Outer rectangle a layered game restored around its parked picture.
    reframe: Option<Rect>,
    tries: u32,
    stuck: bool,
    gone: bool,
    /// Its stream got no new pictures of its last window ([`Keeper::still`]).
    still: bool,
    /// If it is layered already, it is told so once more.
    again: bool,
    /// In how many passes in a row this window was not layered after that.
    bare: u32,
}

/// What one pass found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// Each slot's game window.
    pub windows: Vec<Option<u64>>,
    /// Each slot's instance root.
    pub roots: Vec<Option<Identity>>,
    /// Each slot's instance: its root and every process it started.
    pub trees: Vec<BTreeSet<Identity>>,
    /// Slots whose instance exited in this pass.
    pub gone: Vec<usize>,
    /// Slots whose window keeps its own place or size off the PC's monitors,
    /// from this pass on left there.
    pub stuck: Vec<usize>,
}

/// Finds a session's instances and keeps their windows parked.
pub struct Keeper {
    /// The handler's executable names, lower case.
    executables: Vec<String>,
    /// Nucleus' `content` folder, lower case with a trailing backslash: the
    /// copies of the game it starts live below it.
    content: String,
    /// When Nucleus started (FILETIME): an older process is not an instance.
    since: u64,
    slots: Vec<Slot>,
    pc: Option<PcFocus>,
}

/// Only pad players, with no handler that locks the PC's input. The helper
/// can bring a game to the front as it installs hooks. Parking it without
/// activation leaves that invisible window receiving the PC's keys (#516).
#[derive(Default)]
struct PcFocus {
    previous: Option<(u64, u32)>,
    attempted: Option<(u64, u32)>,
    returns: Vec<Instant>,
}

impl PcFocus {
    fn on_pc(&mut self, front: (u64, u32)) {
        // Our own successful return is not the player choosing another app.
        if self.previous != Some(front) {
            self.returns.clear();
            self.previous = Some(front);
        }
        self.attempted = None;
    }

    fn try_return(&mut self, game: (u64, u32), now: Instant) -> bool {
        // One try per activation, including when Windows refuses. A game
        // insisting on focus three times in ten seconds wins until the
        // player switches apps. Time alone never restarts that fight.
        if self.attempted == Some(game) || self.returns.len() == 3 {
            return false;
        }
        self.attempted = Some(game);
        self.returns
            .retain(|at| now.duration_since(*at) < Duration::from_secs(10));
        self.returns.push(now);
        true
    }
}

impl Keeper {
    /// Remember the person's window before the helper opens.
    pub fn keep_pc_focus(&mut self, previous: Option<(u64, u32)>) {
        self.pc = Some(PcFocus {
            previous,
            ..Default::default()
        });
    }

    pub fn new(players: usize, executables: &[String], content: &str, since: u64) -> Self {
        let mut content = content.replace('/', "\\").to_lowercase();
        if !content.ends_with('\\') {
            content.push('\\');
        }
        Self {
            executables: executables.iter().map(|e| e.to_lowercase()).collect(),
            content,
            since,
            pc: None,
            slots: (0..players)
                .map(|_| Slot {
                    root: None,
                    tree: BTreeSet::new(),
                    window: None,
                    last: None,
                    requested_size: None,
                    reframe: None,
                    tries: 0,
                    stuck: false,
                    gone: false,
                    still: false,
                    again: false,
                    bare: 0,
                })
                .collect(),
        }
    }

    /// The stream of slot `slot` gets no new pictures of its window. Beside
    /// the desktop, Windows draws a window only when its game presents with
    /// the flip model; an older game's (most of Direct3D 9's) it draws there
    /// only once the window is layered (#516). So from the next pass on it is,
    /// where it stands and at its size. A game that merely loads loses nothing.
    /// Said again, its window is layered anew: Windows stops its picture with the
    /// PC's screens, and goes on only then. One that needed it and isn't seen now,
    /// as the PC is locked, gets it once it is back.
    pub fn still(&mut self, slot: usize) {
        if let Some(slot) = self.slots.get_mut(slot)
            && (slot.still || slot.window.is_some())
        {
            slot.again = true;
            if std::mem::replace(&mut slot.still, true) {
                return;
            }
            let window = slot.window;
            tracing::info!(
                window,
                "The stream gets no new pictures of the co-op instance window; it is made layered, so that Windows draws it beside the PC's desktop"
            );
        }
    }

    /// Every instance's processes at the last pass (pid → start time), to
    /// stop with the session.
    pub fn processes(&self) -> BTreeMap<u32, u64> {
        self.slots
            .iter()
            .flat_map(|s| s.tree.iter().map(|id| (id.pid, id.started)))
            .collect()
    }

    fn is_game(&self, process: &Process) -> bool {
        self.executables
            .iter()
            .any(|e| process.name.eq_ignore_ascii_case(e))
    }

    /// Instances started since the last pass: the handler's executables in
    /// Nucleus' job, or below its `content` folder, that no known instance
    /// started, and whose ancestors are not instances themselves (a game
    /// that restarts itself stays one instance). Each with its instance
    /// folder's number when it has one, oldest first.
    fn discover(
        &self,
        processes: &[Process],
        job: &BTreeSet<u32>,
        desktop: &mut dyn Desktop,
    ) -> Vec<(Identity, Option<usize>)> {
        let known: BTreeSet<Identity> = self
            .slots
            .iter()
            .flat_map(|s| s.tree.iter().copied())
            .collect();
        let mut found: BTreeMap<Identity, Option<usize>> = BTreeMap::new();
        for process in processes {
            let id = identity(process);
            if !self.is_game(process) || known.contains(&id) || process.started < self.since {
                continue;
            }
            let path = desktop.image_path(process.pid);
            let below_content = path.as_deref().is_some_and(|p| {
                p.replace('/', "\\")
                    .to_lowercase()
                    .starts_with(&self.content)
            });
            if job.contains(&process.pid) || below_content {
                found.insert(id, path.as_deref().and_then(instance_number));
            }
        }
        let by_pid: BTreeMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
        let mut roots: Vec<(Identity, Option<usize>)> = found
            .iter()
            .filter(|(id, _)| {
                // Walk the ancestors; one that is a found or known instance owns this one.
                let mut current = by_pid.get(&id.pid).copied();
                for _ in 0..64 {
                    let Some(process) = current else { break };
                    let Some(parent) = by_pid.get(&process.parent).copied() else {
                        break;
                    };
                    if parent.started > process.started || parent.pid == process.pid {
                        break;
                    }
                    let parent_id = identity(parent);
                    if found.contains_key(&parent_id) || known.contains(&parent_id) {
                        return false;
                    }
                    current = Some(parent);
                }
                true
            })
            .map(|(id, number)| (*id, *number))
            .collect();
        roots.sort_by_key(|(id, _)| (id.started, id.pid));
        roots
    }

    /// One pass: follow the instances, choose their windows, park them at
    /// `sizes` (each slot's stream size). An error when a window cannot be
    /// parked at all (the stream is too large to fit beside the desktop).
    pub fn pass(
        &mut self,
        desktop: &mut dyn Desktop,
        job: &BTreeSet<u32>,
        sizes: &[(u32, u32)],
    ) -> Result<Pass> {
        let processes = desktop.processes()?;
        let alive: BTreeSet<Identity> = processes.iter().map(identity).collect();
        let mut pass = Pass::default();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let Some(root) = slot.root else { continue };
            if slot.gone || alive.contains(&root) {
                continue;
            }
            // A launcher that started the game and exited leaves the game,
            // including children and multi-hop descendants spawned before the
            // root exited within the same polling pass.
            let descendants = live_descendants(&processes, &slot.tree);
            let heir = processes
                .iter()
                .filter(|p| descendants.contains(&identity(p)))
                .min_by_key(|p| {
                    let game = self
                        .executables
                        .iter()
                        .any(|e| p.name.eq_ignore_ascii_case(e));
                    (!game, p.started, p.pid)
                })
                .map(identity);
            match heir {
                Some(heir) => {
                    slot.root = Some(heir);
                    slot.tree = descendants;
                }
                None => {
                    slot.gone = true;
                    slot.window = None;
                    slot.tree.clear();
                    pass.gone.push(index);
                }
            }
        }
        for (root, number) in self.discover(&processes, job, desktop) {
            let free = |slot: &Slot| slot.root.is_none();
            let index = number
                .filter(|&k| self.slots.get(k).is_some_and(free))
                .or_else(|| self.slots.iter().position(free));
            match index {
                Some(index) => {
                    tracing::info!(slot = index, pid = root.pid, "Co-op instance started");
                    self.slots[index].root = Some(root);
                }
                None => {
                    tracing::debug!(
                        pid = root.pid,
                        "The co-op helper started more instances than players"
                    )
                }
            }
        }
        let windows = desktop.windows()?;
        let monitors = desktop.monitors()?;
        let screen = desktop.virtual_screen();
        let mut processes_of_instances = BTreeSet::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let Some(root) = slot.root.filter(|_| !slot.gone) else {
                pass.windows.push(None);
                pass.roots.push(None);
                pass.trees.push(BTreeSet::new());
                continue;
            };
            let mut seeds = std::mem::take(&mut slot.tree);
            seeds.insert(root);
            slot.tree = live_descendants(&processes, &seeds);
            let pids: BTreeSet<u32> = slot.tree.iter().map(|id| id.pid).collect();
            processes_of_instances.extend(pids.iter().copied());
            let current = slot
                .window
                .and_then(|id| windows.iter().find(|w| w.id == id));
            // A game that minimised itself when it lost the focus stays its
            // instance's window, and is restored below; not once the
            // instance shows another (a launcher that minimised itself).
            let usable = current.is_some_and(|w| {
                !w.owned
                    && !w.tool
                    && pids.contains(&w.pid)
                    && (w.visible || (w.minimized && window::pick(&windows, &pids).is_none()))
            });
            if !usable {
                let picked = window::pick(&windows, &pids);
                if picked != slot.window {
                    tracing::info!(slot = index, window = ?picked, "Co-op instance window");
                    slot.tries = 0;
                    slot.stuck = false;
                }
                if picked.is_some() && picked != slot.last {
                    slot.last = picked;
                    slot.reframe = None;
                    slot.still = false;
                    slot.again = false;
                    slot.bare = 0;
                }
                slot.window = picked;
            }
            pass.windows.push(slot.window);
            pass.roots.push(Some(root));
            pass.trees.push(slot.tree.clone());
            let Some(window) = slot
                .window
                .and_then(|id| windows.iter().find(|w| w.id == id))
            else {
                continue;
            };
            if !slot.still || window.layered {
                slot.bare = 0;
                if std::mem::take(&mut slot.again)
                    && let Err(error) = desktop.layer(window.id)
                {
                    tracing::debug!(%error, slot = index, "The co-op instance window could not be layered anew");
                }
            } else {
                slot.again = false;
                slot.bare = slot.bare.saturating_add(1);
                if slot.bare == TRIES + 1 {
                    tracing::warn!(
                        slot = index,
                        "The co-op instance window does not stay layered; made so every {BACKOFF} passes"
                    );
                }
                // A change of its style interrupts the game each time.
                if (slot.bare <= TRIES || (slot.bare - TRIES - 1).is_multiple_of(BACKOFF))
                    && let Err(error) = desktop.layer(window.id)
                {
                    tracing::debug!(%error, slot = index, "The co-op instance window could not be made layered");
                }
            }
            let Some(&(width, height)) = sizes.get(index).or(sizes.first()) else {
                continue;
            };
            // A game that resisted the PC's initial size may accept the
            // player's. Give each new request its own placement attempts.
            if slot.requested_size != Some((width, height)) {
                slot.requested_size = Some((width, height));
                slot.reframe = None;
                slot.stuck = false;
                slot.tries = 0;
            }
            // Spaced for the widest stream so windows of different sizes
            // never overlap.
            let widest = sizes.iter().map(|s| s.0).max().unwrap_or(width);
            let mut parked =
                window::parking(screen, index, (widest, height)).map_err(anyhow::Error::msg)?;
            parked.width = i32::try_from(width).map_err(anyhow::Error::msg)?;
            // A frame showed a title bar around Split Fiction's picture (#56).
            if !window.minimized
                && !window.framed
                && !window::strayed(window.rect, parked, &monitors)
            {
                slot.tries = 0;
                continue;
            }
            // Minimised or on a monitor, the stream shows nothing and the
            // PC's keyboard and mouse reach the game: it always goes back.
            let in_sight = window.minimized || window::on_monitor(window.rect, &monitors);
            // Some older games put exactly the same border back at each
            // movie transition (#516). Forcing another resize can blank
            // their device. A settled pass between transitions resets the
            // ordinary retry count, so remember the frame across those passes.
            if !in_sight
                && window.layered
                && window.framed
                && window::framed_in_place(window.rect, parked)
            {
                if slot.tries == 0 && slot.reframe == Some(window.rect) {
                    continue;
                }
                slot.reframe = Some(window.rect);
            } else {
                slot.reframe = None;
            }
            if slot.stuck {
                if !in_sight {
                    continue;
                }
                slot.stuck = false;
                slot.tries = 0;
            }
            slot.tries = slot.tries.saturating_add(1);
            if slot.tries > TRIES {
                if !in_sight {
                    slot.stuck = true;
                    pass.stuck.push(index);
                    tracing::warn!(slot = index, rect = ?window.rect, framed = window.framed, "The co-op instance window keeps its own place, size or frame beside the PC's desktop; left there");
                    continue;
                }
                if slot.tries == TRIES + 1 {
                    tracing::warn!(slot = index, rect = ?window.rect, minimized = window.minimized, "The co-op instance window keeps returning to the PC's monitors or minimising; put back every {BACKOFF} passes");
                }
                if !(slot.tries - TRIES - 1).is_multiple_of(BACKOFF) {
                    continue;
                }
            }
            // Without its frame first: the place's size is then the game's.
            if window.framed
                && let Err(error) = desktop.unframe(window.id)
            {
                tracing::debug!(%error, slot = index, "The co-op instance window's frame could not be taken away");
            }
            if let Err(error) = desktop.place(window.id, parked) {
                tracing::debug!(%error, slot = index, "The co-op instance window could not be moved");
            }
        }
        if let Some(pc) = &mut self.pc
            && let Some(front @ (id, pid)) = desktop.foreground()
        {
            let usable = |target: (u64, u32)| {
                !job.contains(&target.1)
                    && !processes_of_instances.contains(&target.1)
                    && windows.iter().any(|w| {
                        (w.id, w.pid) == target
                            && w.visible
                            && !w.tool
                            && window::on_monitor(w.rect, &monitors)
                    })
            };
            if usable(front) {
                pc.on_pc(front);
            } else if !pass.windows.contains(&Some(id)) || !processes_of_instances.contains(&pid) {
                pc.attempted = None;
            } else if pc.attempted != Some(front)
                && desktop.parked(front, &monitors)
                && pc.try_return(front, Instant::now())
            {
                desktop.return_focus(front, pc.previous.filter(|&target| usable(target)));
                if desktop.foreground().is_some_and(|now| now != front) {
                    pc.attempted = None;
                }
            }
        }
        desktop.unthrottle(&processes_of_instances);
        Ok(pass)
    }
}

#[cfg(test)]
pub(crate) mod tests;
