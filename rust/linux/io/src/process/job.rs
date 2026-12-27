//! Everything one command started, as Windows' job objects group it.
use super::inspect::{creation_time, environment, pidfd, pids, signal, stat, wait_fd};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, Write},
    os::{
        fd::OwnedFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// The variable that marks the processes of a command where the host has no cgroup of its own.
/// Its value names the host process and the command.
pub(super) const MARKER: &str = "RUBYLIGHT_JOB";

/// The host's own cgroup, when this user may make cgroups below it (a systemd unit with
/// `Delegate=yes`).
static DELEGATED: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let own = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let own = own.lines().find_map(|line| line.strip_prefix("0::"))?;
    // Only in a unit made for this host: moving a game out of a terminal's or the login
    // session's scope would take it from what systemd tracks there.
    if !own.ends_with("/rubylight.service") {
        return None;
    }
    let root = Path::new("/sys/fs/cgroup").join(own.trim_start_matches('/'));
    // Permission to create a subgroup alone is insufficient to move a child into it.
    File::options()
        .write(true)
        .open(root.join("cgroup.procs"))
        .ok()?;
    let probe = root.join(format!("rubylight-probe-{}", std::process::id()));
    std::fs::create_dir(&probe).ok()?;
    let _ = std::fs::remove_dir(&probe);
    Some(root)
});

/// A read-only membership check for a particular launch. Holding one for a
/// process lookup cannot keep the command, cgroup or compositor lease alive.
#[derive(Clone)]
pub struct Group {
    pub(super) marker: String,
    pub(super) leader: Option<(u32, Arc<OwnedFd>)>,
    pub(super) cgroup: Option<PathBuf>,
    children: Arc<Mutex<BTreeMap<u32, OwnedFd>>>,
    since: u64,
}

pub(super) struct Job {
    pub group: Group,
    /// Only a private compositor needs a cross-host lease and crash cleanup.
    compositor: Option<File>,
}

impl Group {
    /// The live processes of the command.
    pub fn members(&self) -> Vec<u32> {
        self.live(false)
    }
    /// The same before it counts as ended: with none left, a process that showed no environment
    /// earlier is waited for once more.
    fn left(&self) -> Vec<u32> {
        let found = self.live(false);
        if found.is_empty() && self.cgroup.is_none() {
            return self.live(true);
        }
        found
    }
    fn live(&self, patient: bool) -> Vec<u32> {
        let mut found = Vec::new();
        if let Some(cgroup) = &self.cgroup {
            collect(cgroup, &mut found);
        } else {
            found = self.marked(pids().unwrap_or_default(), patient);
        }
        found.retain(|pid| stat(*pid).is_some_and(|s| !matches!(s.state, 'Z' | 'X')));
        found
    }
    /// The caller already has this login's process list. Where a user service has no
    /// cgroup, only processes started since the launch can have inherited the marker.
    pub fn members_in(&self, processes: &[butterpollo_session::steam::Process]) -> Vec<u32> {
        if let Some(group) = &self.cgroup {
            let mut ids = Vec::new();
            collect(group, &mut ids);
            return ids;
        }
        self.marked(
            processes
                .iter()
                .filter(|p| p.started >= self.since)
                .map(|p| p.pid)
                .collect(),
            false,
        )
    }

    /// Verify membership *after* obtaining a pidfd. The process read during enumeration
    /// may have exited and its numeric id may now name an unrelated program.
    pub fn contains(&self, pid: u32) -> bool {
        if let Some(cgroup) = &self.cgroup {
            return std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|groups| {
                groups
                    .lines()
                    .filter_map(|line| line.strip_prefix("0::"))
                    .any(|path| {
                        Path::new("/sys/fs/cgroup")
                            .join(path.trim_start_matches('/'))
                            .starts_with(cgroup)
                    })
            });
        }
        !self.marked(vec![pid], false).is_empty()
    }

    /// Those of `pids` that are the command's, by its marker. While a process starts another
    /// program its environment is empty or denied for a moment, and it is asked again: missed
    /// there, the last one of a command would outlive its session. `patient` also waits for those
    /// that stayed silent before.
    fn marked(&self, pids: Vec<u32>, patient: bool) -> Vec<u32> {
        const PATIENCE: Duration = Duration::from_millis(50);
        /// Processes that showed none for that long, and when they started. Some never do: they
        /// are looked at on every pass, but waited for only once.
        static SILENT: Mutex<BTreeSet<(u32, u64)>> = Mutex::new(BTreeSet::new());
        let silent = || SILENT.lock().unwrap_or_else(PoisonError::into_inner);
        let mut looks: Vec<_> = pids.iter().map(|pid| self.look(*pid)).collect();
        // Nobody else's process is the command's, nor an older one. An ended one has no time.
        let mut open: Vec<_> = (0..pids.len())
            .filter(|at| looks[*at].is_none() && ours(pids[*at]))
            .map(|at| (at, creation_time(pids[at])))
            .filter(|(at, started)| {
                *started >= self.since.max(1)
                    && (patient || !silent().contains(&(pids[*at], *started)))
            })
            .collect();
        let end = Instant::now() + PATIENCE;
        while !open.is_empty() {
            if Instant::now() >= end {
                let mut silent = silent();
                if silent.len() > 1024 {
                    silent.clear();
                }
                silent.extend(open.iter().map(|(at, started)| (pids[*at], *started)));
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
            open.retain(|(at, started)| {
                looks[*at] = self.look(pids[*at]);
                looks[*at].is_none() && creation_time(pids[*at]) == *started
            });
        }
        // One that shows its environment again is waited for the next time it doesn't.
        silent().retain(|(pid, _)| {
            let at = pids.iter().position(|id| id == pid);
            // The command's own first process is known without one.
            let first = self.leader.as_ref().is_some_and(|(id, _)| id == pid);
            first || at.is_none_or(|at| looks[at].is_none())
        });
        pids.into_iter()
            .zip(looks)
            .filter_map(|(pid, look)| (look == Some(true)).then_some(pid))
            .collect()
    }

    /// Whether `pid` is the command's, or None while it shows no environment.
    fn look(&self, pid: u32) -> Option<bool> {
        // A launcher may discard its environment entirely.
        if self
            .leader
            .as_ref()
            .is_some_and(|(id, fd)| *id == pid && super::inspect::alive(fd))
        {
            return Some(true);
        }
        let marked = environment(pid)
            .filter(|raw| !raw.is_empty())
            .map(|raw| has_marker(&raw, &self.marker));
        if marked == Some(true) {
            return marked;
        }
        let Some((id, leader)) = &self.leader else {
            return marked;
        };
        // Keep a pin for an unmarked child: signalling its parent first may
        // otherwise make the session unverifiable halfway through shutdown.
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        if children.get(&pid).is_some_and(super::inspect::alive) {
            return Some(true);
        }
        // SAFETY: getsid only reads a process's session. Recheck after pinning
        // and verify the original leader last, before trusting the session id.
        let belongs = || unsafe { libc::getsid(pid as i32) } == *id as i32;
        if belongs()
            && let Ok(handle) = pidfd(pid)
            && belongs()
            && super::inspect::alive(leader)
        {
            children.retain(|_, fd| super::inspect::alive(fd));
            children.insert(pid, handle);
            return Some(true);
        }
        marked
    }
}

/// Whether an environment names the command `marker`. A shell reading its variables ends each name
/// where its `=` was, for a moment. An entry cut off by the read limit doesn't count.
fn has_marker(raw: &[u8], marker: &str) -> bool {
    let mut named = false;
    raw.split_inclusive(|b| *b == 0).any(|entry| {
        let Some(entry) = entry.strip_suffix(&[0]) else {
            return false;
        };
        if std::mem::replace(&mut named, entry == MARKER.as_bytes()) && entry == marker.as_bytes() {
            return true;
        }
        let value = entry
            .strip_prefix(MARKER.as_bytes())
            .and_then(|rest| rest.strip_prefix(b"="));
        value == Some(marker.as_bytes())
    })
}

/// Whether `pid` runs as this user: only then may it be signalled.
fn ours(pid: u32) -> bool {
    // SAFETY: signal 0 is never delivered, it only checks the permission.
    i32::try_from(pid).is_ok_and(|pid| pid > 0 && unsafe { libc::kill(pid, 0) } == 0)
}

// The lease has no app settings. Allow the normal exit_timeout default before forcing a stop.
const CRASH_GRACE: Duration = Duration::from_secs(10);

impl Job {
    /// `grouped`: the command joins a cgroup of its own where the host can make one. One started
    /// in a systemd scope is found by its marker instead.
    pub fn new(grouped: bool) -> Self {
        Self::create(grouped, "")
    }

    fn create(grouped: bool, prefix: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        static STARTED: LazyLock<u64> = LazyLock::new(|| creation_time(std::process::id()));
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let me = std::process::id();
        let marker = format!("{prefix}{me}.{:x}.{id}", *STARTED);
        let cgroup = DELEGATED.as_ref().filter(|_| grouped).and_then(|root| {
            let path = root.join(format!("rubylight-app-{marker}"));
            std::fs::create_dir(&path).ok()?;
            Some(path)
        });
        Self {
            group: Group {
                marker,
                leader: None,
                children: Default::default(),
                cgroup,
                // /proc rounds the process start down to a clock tick. Leave one second.
                since: super::inspect::now().saturating_sub(10_000_000),
            },
            compositor: None,
        }
    }

    /// A crashed host can leave Steam running in an unreachable private compositor.
    /// Retire only that exact job on the next launch. Never stop a desktop client by name.
    pub fn gamescope() -> Result<Self> {
        Self::gamescope_at(&crate::runtime_dir()?.join("gamescope-owner"))
    }

    fn gamescope_at(lease: &Path) -> Result<Self> {
        let mut file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(lease)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1,
            "Invalid gamescope lease"
        );
        file.try_lock()
            .context("Another host owns the gamescope session")?;
        let mut prior = String::new();
        (&file).take(128).read_to_string(&mut prior)?;
        if let Some((pid, started)) = owner(&prior) {
            ensure!(
                creation_time(pid) != started,
                "Another host owns the gamescope session"
            );
            let cgroup = DELEGATED
                .as_ref()
                .map(|root| root.join(format!("rubylight-app-{prior}")))
                .filter(|dir| dir.is_dir());
            let old = Self {
                group: Group {
                    marker: prior,
                    leader: None,
                    children: Default::default(),
                    cgroup,
                    since: started,
                },
                compositor: None,
            };
            ensure!(
                old.retire(CRASH_GRACE),
                "The previous gamescope session has not stopped"
            );
        }
        let mut job = Self::create(true, "gamescope-");
        file.rewind()?;
        file.set_len(0)?;
        file.write_all(job.group.marker.as_bytes())?;
        job.compositor = Some(file);
        Ok(job)
    }
    /// Give the previous session time to save before forcing a stuck launcher to exit.
    fn retire(&self, grace: Duration) -> bool {
        if self.signal(libc::SIGTERM) {
            tracing::warn!("closing the private gamescope left by a previous host");
        }
        if self.wait_empty(grace) {
            return true;
        }
        tracing::warn!("a program of the previous host's gamescope did not close; ending it");
        self.kill();
        self.wait_empty(Duration::from_secs(5))
    }
    /// The file a child writes its own id to before it becomes the program.
    pub fn procs_file(&mut self) -> Option<File> {
        let group = self.group.cgroup.as_ref()?;
        let file = File::options()
            .write(true)
            .open(group.join("cgroup.procs"))
            .ok();
        if file.is_none() {
            // A restricted user service can still manage games by their marker.
            let _ = std::fs::remove_dir(group);
            self.group.cgroup = None;
        }
        file
    }
    pub fn members(&self) -> Vec<u32> {
        self.group.members()
    }
    pub fn wait_empty(&self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        while let Some(pid) = self.group.left().into_iter().next() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // A game saving on exit can take seconds. Wait for a member to leave before
            // enumerating /proc again, including on hosts without delegated cgroups.
            if let Ok(handle) = pidfd(pid)
                && self.group.contains(pid)
            {
                if !wait_fd(&handle, left) {
                    return false;
                }
            } else {
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
        }
        true
    }
    /// To every process, also one that is just starting its program: it would be waited for later
    /// without having been asked.
    pub fn signal(&self, number: i32) -> bool {
        self.signal_to(self.group.live(true), number)
    }
    fn signal_to(&self, members: Vec<u32>, number: i32) -> bool {
        let mut sent = false;
        for pid in members {
            if let Ok(handle) = pidfd(pid)
                && self.group.contains(pid)
            {
                sent |= signal(&handle, number).is_ok();
            }
        }
        sent
    }
    /// End every process. One that starts another while this runs is caught on the next pass.
    pub fn kill(&self) {
        if let Some(cgroup) = &self.group.cgroup
            && std::fs::write(cgroup.join("cgroup.kill"), "1").is_ok()
        {
            return;
        }
        for _ in 0..8 {
            let left = self.group.left();
            if left.is_empty() {
                return;
            }
            self.signal_to(left, libc::SIGKILL);
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(file) = &self.compositor {
            let _ = file.set_len(0);
        }
        if let Some(cgroup) = &self.group.cgroup {
            // Fails while programs left running are still in it; systemd removes it with the unit.
            let _ = std::fs::remove_dir(cgroup);
        }
    }
}

/// Only an exact private scope created by this host format is eligible for recovery.
fn owner(marker: &str) -> Option<(u32, u64)> {
    let (host, rest) = marker.strip_prefix("gamescope-")?.split_once('.')?;
    let (start, serial) = rest.split_once('.')?;
    let (host, start, serial) = (
        host.parse::<u32>().ok()?,
        u64::from_str_radix(start, 16).ok()?,
        serial.parse::<u64>().ok()?,
    );
    (host > 1 && start != 0 && marker == format!("gamescope-{host}.{start:x}.{serial}"))
        .then_some((host, start))
}

fn collect(cgroup: &Path, found: &mut Vec<u32>) {
    if let Ok(text) = std::fs::read_to_string(cgroup.join("cgroup.procs")) {
        found.extend(text.lines().filter_map(|line| line.parse::<u32>().ok()));
    }
    for entry in std::fs::read_dir(cgroup).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect(&entry.path(), found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_recovery_allows_the_default_time_to_save() {
        assert_eq!(CRASH_GRACE, Duration::from_secs(10));
    }

    #[test]
    fn relaunch_waits_for_a_game_saving_past_five_seconds() {
        let directory = tempfile::tempdir().unwrap();
        let lease = directory.path().join("gamescope-owner");
        let started = super::super::inspect::now().saturating_sub(10_000_000);
        let marker = format!("gamescope-{}.{started:x}.{}", u32::MAX, std::process::id());
        std::fs::write(&lease, &marker).unwrap();
        let mut game = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "trap 'exec sleep 6' TERM; echo; while :; do sleep 0.1; done",
            ])
            .env(MARKER, marker)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        game.stdout.take().unwrap().read_exact(&mut [0]).unwrap();
        let relaunched = Job::gamescope_at(&lease);
        let status = game.try_wait().unwrap();
        if status.is_none() {
            let _ = game.kill();
            game.wait().unwrap();
        }
        let _owner = relaunched.unwrap();
        assert!(status.is_some_and(|exit| exit.success()));
    }

    #[test]
    fn the_marker_is_found_whole_and_while_a_shell_reads_it() {
        for (raw, found) in [
            (&b"A=1\0RUBYLIGHT_JOB=7.a.1\0B=2\0"[..], true),
            (b"A\x001\0RUBYLIGHT_JOB\x007.a.1\0B=2\0", true),
            (b"RUBYLIGHT_JOB=7.a.12\0", false),
            (b"A=1\0RUBYLIGHT_JOB=7.a.1", false),
            (b"RUBYLIGHT_JOB\x007.a.1", false),
            (b"RUBYLIGHT_JOB\x007.a.12\0", false),
            (b"RUBYLIGHT_JOB\0A=1\x007.a.1\0", false),
            (b"MY_RUBYLIGHT_JOB=7.a.1\0OTHER=7.a.1\x007.a.1\0", false),
            (b"", false),
        ] {
            assert_eq!(has_marker(raw, "7.a.1"), found, "{:?}", raw.escape_ascii());
        }
    }

    /// A host that crashed left a launcher that ignores the request to close.
    #[test]
    fn what_a_crashed_host_left_is_ended_even_when_it_ignores_the_request() {
        let marker = format!("gamescope-test.{}", std::process::id());
        let start = |marker: &str| {
            let mut child = std::process::Command::new("/bin/sh")
                .args(["-c", "trap '' TERM; echo; while :; do sleep 0.1; done"])
                .env(MARKER, marker)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            // It ignores the signal from here on.
            let mut ready = [0];
            let mut output = child.stdout.take().unwrap();
            output.read_exact(&mut ready).unwrap();
            (child, output)
        };
        let since = super::super::inspect::now().saturating_sub(10_000_000);
        let ((mut left, _left), (mut other, _other)) = (start(&marker), start("somebody else's"));
        let old = Job {
            group: Group {
                marker,
                leader: None,
                children: Default::default(),
                cgroup: None,
                since,
            },
            compositor: None,
        };
        assert!(old.retire(Duration::from_millis(200)));
        assert!(!left.wait().unwrap().success());
        assert!(other.try_wait().unwrap().is_none(), "not the host's");
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
