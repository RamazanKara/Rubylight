//! Starting programs as the signed-in user, who is the host's own user on Linux.
mod headless;
mod steam_profile;

pub use headless::gamescope_available;

use super::{
    Target, addresses,
    inspect::{find_program, pidfd, wait_fd},
    job::{Job, MARKER},
    shell_command,
};
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// A program and everything it started. Dropping it ends them all, unless they were left
/// running or started detached.
pub struct Process {
    pub(super) handle: Arc<OwnedFd>,
    pub(super) job: Job,
    child: Mutex<Child>,
    gamescope: Option<super::gamescope::Reservation>,
    pub(super) leave: AtomicBool,
    pub pid: u32,
}

/// A process started by [`Process::spawn_piped`]. Dropping the `process` ends it and everything
/// it started.
pub struct PipedChild {
    pub process: Process,
    pub stdin: Option<std::fs::File>,
    pub stdout: Option<std::fs::File>,
    pub stderr: Option<std::fs::File>,
}

/// Variables of this host's own service that a program must not inherit.
const HOST_ONLY: &[&str] = &[
    "NOTIFY_SOCKET",
    "WATCHDOG_PID",
    "WATCHDOG_USEC",
    "LISTEN_FDS",
    "LISTEN_PID",
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    MARKER,
];

pub fn user_environment() -> Result<BTreeMap<String, String>> {
    Ok(std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| !HOST_ONLY.contains(&name.as_str()))
        .chain(
            addresses::newer_desktop()
                .into_iter()
                .filter_map(|(name, value)| Some((name.to_owned(), value.into_string().ok()?))),
        )
        .collect())
}

enum Lifetime<'a> {
    /// Ends with its owner.
    Owned,
    /// An owned compositor, with a private display and startup pipe.
    Gamescope(Job, Option<&'a Path>),
    /// Outlives the host: started in a systemd scope of its own where there is one.
    Detached,
}

type Pipes = (
    Option<std::process::ChildStdin>,
    Option<std::process::ChildStdout>,
    Option<std::process::ChildStderr>,
);

/// What starts the command after it in a systemd scope of its own; empty where the host runs in
/// no unit to leave.
fn scope() -> &'static [&'static str] {
    static SCOPE: LazyLock<Vec<&str>> = LazyLock::new(|| {
        if std::env::var_os("INVOCATION_ID").is_none() || find_program("systemd-run").is_none() {
            return Vec::new();
        }
        let mut scope = vec!["systemd-run", "--user", "--scope", "--quiet", "--collect"];
        // From systemd 254 on it replaces `${NAME}` and `$$` in the command, which are the shell's
        // or part of a file's name.
        const AS_IS: &str = "--expand-environment";
        let known = Command::new(scope[0])
            .arg("--help")
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|help| String::from_utf8_lossy(&help.stdout).contains(AS_IS));
        if known {
            scope.push("--expand-environment=no");
        }
        scope.push("--");
        scope
    });
    &SCOPE
}

/// A command that leaves the host's systemd unit when the host runs in one, so that stopping
/// the unit does not end it.
pub(super) fn outside_unit(program: &std::ffi::OsStr) -> Command {
    let Some((first, rest)) = scope().split_first() else {
        return Command::new(program);
    };
    let mut command = Command::new(first);
    command.args(rest).arg(program);
    command
}
/// `command` for a shell that ends at once and leaves it running, where neither the end of the
/// app that asked for it nor that of the host reaches it: a launcher that was not running yet
/// becomes the one every later game shares.
pub(super) fn not_owned(command: &str) -> String {
    // It may have been written to stay in the background already.
    let command = command.trim_end().trim_end_matches('&');
    format!("{} env -u {MARKER} {command} &", scope().join(" "))
}

impl Process {
    pub(super) fn reap(&self) -> Result<Option<u32>> {
        let mut child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(child.try_wait()?.map(|status| {
            status.code().map_or_else(
                || 128 + status.signal().unwrap_or(0) as u32,
                |code| code as u32,
            )
        }))
    }
    pub(super) fn code_after_exit(&self) -> Result<u32> {
        for _ in 0..200 {
            if let Some(code) = self.reap()? {
                return Ok(code);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        bail!("the process exited but its status could not be read")
    }

    fn start(
        mut command: Command,
        directory: Option<&Path>,
        extras: &BTreeMap<String, String>,
        lifetime: Lifetime<'_>,
        stdio: impl Fn() -> Stdio,
    ) -> Result<(Self, Pipes)> {
        Self::start_with_stdin(command, directory, extras, lifetime, stdio, false)
    }

    fn start_with_stdin(
        mut command: Command,
        directory: Option<&Path>,
        extras: &BTreeMap<String, String>,
        lifetime: Lifetime<'_>,
        stdio: impl Fn() -> Stdio,
        stdin_piped: bool,
    ) -> Result<(Self, Pipes)> {
        let detached = matches!(lifetime, Lifetime::Detached);
        let headless = matches!(lifetime, Lifetime::Gamescope(..));
        for name in HOST_ONLY {
            command.env_remove(name);
        }
        if !headless {
            command.envs(addresses::newer_desktop());
        }
        for (key, value) in extras {
            if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                bail!("invalid process environment variable");
            }
            command.env(key, value);
        }
        command
            .stdin(if stdin_piped { Stdio::piped() } else { stdio() })
            .stdout(stdio())
            .stderr(stdio());
        let mut job = match lifetime {
            Lifetime::Gamescope(job, layer) => {
                if let Some(dir) = layer {
                    headless::private_environment(&mut command, dir, extras)?;
                    // The private compositor passes this pipe to the waiting game wrapper.
                    command.stdin(Stdio::piped());
                }
                job
            }
            _ => Job::new(!detached),
        };
        command.env(MARKER, &job.group.marker);
        if let Some(directory) = directory {
            anyhow::ensure!(
                directory.is_dir(),
                "the working directory {} does not exist",
                directory.display()
            );
            command.current_dir(directory);
        } else if let Some(home) = std::env::home_dir().filter(|home| home.is_dir()) {
            command.current_dir(home);
        }
        if headless {
            command.stderr(Stdio::piped());
            for name in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XAUTHORITY"] {
                command.env_remove(name);
            }
        }
        let procs = job.procs_file();
        // SAFETY: the closure runs between fork and exec and calls only async-signal-safe
        // functions: write, setsid, sigprocmask, signal, setpriority and setrlimit.
        unsafe {
            command.pre_exec(move || {
                if let Some(file) = &procs
                    && libc::write(file.as_raw_fd(), b"0".as_ptr().cast(), 1) != 1
                {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let mut none: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut none);
                libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                // The host's thread may run above normal priority; a game must not inherit it.
                libc::setpriority(libc::PRIO_PROCESS, 0, 0);
                crate::sched::restore_child_limit();
                // Mark every inherited fd above stderr close-on-exec (CLOSE_RANGE_CLOEXEC = 1 << 2);
                // ignore ENOSYS/EINVAL on older kernels. Async-signal-safe single syscall.
                const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
                let _ = libc::syscall(
                    libc::SYS_close_range,
                    3 as libc::c_uint,
                    libc::c_uint::MAX,
                    CLOSE_RANGE_CLOEXEC,
                );
                Ok(())
            });
        }
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {program}"))?;
        let pid = child.id();
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        // The child is not reaped yet, so its id is still its own.
        let handle = pidfd(pid)
            .inspect_err(|_| {
                let _ = child.kill();
                job.kill();
                let _ = child.wait();
            })
            .context("opening the new process")?;
        let handle = Arc::new(handle);
        job.group.leader = Some((pid, handle.clone()));
        Ok((
            Self {
                handle,
                job,
                child: Mutex::new(child),
                gamescope: None,
                leave: AtomicBool::new(detached),
                pid,
            },
            pipes,
        ))
    }

    pub fn spawn_host(
        program: &Path,
        args: &[OsString],
        directory: Option<&Path>,
        target: Target,
    ) -> Result<Self> {
        Self::spawn(program, args, directory, target, &BTreeMap::new(), true)
    }
    pub fn spawn(
        program: &Path,
        args: &[OsString],
        directory: Option<&Path>,
        target: Target,
        extras: &BTreeMap<String, String>,
        _hidden: bool,
    ) -> Result<Self> {
        target.allowed()?;
        let mut command = Command::new(program);
        command.args(args);
        Ok(Self::start(command, directory, extras, Lifetime::Owned, Stdio::null)?.0)
    }
    pub fn spawn_detached(program: &Path, args: &[OsString], target: Target) -> Result<()> {
        target.allowed()?;
        let mut command = outside_unit(program.as_os_str());
        command.args(args);
        Self::start(
            command,
            None,
            &BTreeMap::new(),
            Lifetime::Detached,
            Stdio::null,
        )?
        .0
        .reap_later();
        Ok(())
    }
    /// There is no common compositor request for starting a program minimised.
    pub fn spawn_detached_behind(program: &Path, args: &[OsString], target: Target) -> Result<()> {
        Self::spawn_detached(program, args, target)
    }
    /// Starts a program the host does not own; its id.
    pub(crate) fn launch(
        program: &Path,
        args: &[String],
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
    ) -> Result<u32> {
        Target::User { elevated }.allowed()?;
        let mut command = outside_unit(program.as_os_str());
        command.args(args);
        let process = Self::start(command, directory, extras, Lifetime::Detached, Stdio::null)?.0;
        let pid = process.pid;
        process.reap_later();
        Ok(pid)
    }
    pub fn shell(
        command: &str,
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
    ) -> Result<Self> {
        Self::shell_inner(command, directory, elevated, extras, Lifetime::Owned)
    }
    /// [`Self::shell`] for a command that may leave programs running once it has ended.
    pub fn shell_leaving_children(
        command: &str,
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
    ) -> Result<Self> {
        let process = Self::shell_inner(command, directory, elevated, extras, Lifetime::Detached)?;
        process.leave.store(false, Ordering::Release);
        Ok(process)
    }
    pub fn shell_detached(
        command: &str,
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
    ) -> Result<()> {
        Self::shell_inner(command, directory, elevated, extras, Lifetime::Detached)?.reap_later();
        Ok(())
    }
    fn shell_inner(
        command: &str,
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
        lifetime: Lifetime<'_>,
    ) -> Result<Self> {
        if command.contains('\0') {
            bail!("shell command contains NUL");
        }
        Target::User { elevated }.allowed()?;
        let shell = std::ffi::OsStr::new("/bin/sh");
        let mut line = match lifetime {
            Lifetime::Owned | Lifetime::Gamescope(..) => Command::new(shell),
            Lifetime::Detached => outside_unit(shell),
        };
        line.arg("-c").arg(shell_command(command));
        Ok(Self::start(line, directory, extras, lifetime, Stdio::null)?.0)
    }
    /// Start a contained hook process (own session/process group, stdin piped,
    /// stdout/stderr discarded, close-on-exec on extra descriptors, no shell).
    pub fn spawn_hook(
        program: &Path,
        args: &[OsString],
        directory: Option<&Path>,
        extras: &BTreeMap<String, String>,
    ) -> Result<PipedChild> {
        Target::User { elevated: false }.allowed()?;
        let mut command = Command::new(program);
        command.args(args);
        let (process, (input, _, _)) = Self::start_with_stdin(
            command,
            directory,
            extras,
            Lifetime::Owned,
            Stdio::null,
            true,
        )?;
        Ok(PipedChild {
            process,
            stdin: input.map(|p| std::fs::File::from(OwnedFd::from(p))),
            stdout: None,
            stderr: None,
        })
    }
    /// Start `program` with its standard input, output and error on pipes.
    pub fn spawn_piped(program: &Path, args: &[OsString], target: Target) -> Result<PipedChild> {
        target.allowed()?;
        let mut command = Command::new(program);
        command.args(args);
        let (process, (input, output, error)) = Self::start(
            command,
            program.parent().filter(|p| p.is_dir()),
            &BTreeMap::new(),
            Lifetime::Owned,
            Stdio::piped,
        )?;
        Ok(PipedChild {
            process,
            stdin: input.map(|p| std::fs::File::from(OwnedFd::from(p))),
            stdout: output.map(|p| std::fs::File::from(OwnedFd::from(p))),
            stderr: error.map(|p| std::fs::File::from(OwnedFd::from(p))),
        })
    }
    /// Collect a detached program's exit status when it ends, so it leaves no zombie.
    fn reap_later(self) {
        let _ = std::thread::Builder::new()
            .name("reaper".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                super::control::wait_any(&[self.handle.as_raw_fd()], None);
                let _ = self.reap();
            });
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.leave.load(Ordering::Acquire) {
            let _ = self.reap();
            return;
        }
        let _ = self.terminate();
        if wait_fd(&self.handle, Duration::from_secs(2)) {
            let _ = self.reap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn none() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    #[test]
    fn a_command_reports_its_exit_code_environment_and_folder() {
        let folder = tempfile::tempdir().unwrap();
        let extras = BTreeMap::from([("MY_Var".to_owned(), "seven".to_owned())]);
        let process = Process::shell(
            "test \"$MY_Var\" = seven && touch here && exit 7",
            Some(folder.path()),
            false,
            &extras,
        )
        .unwrap();
        assert_eq!(process.wait(Duration::from_secs(10)).unwrap(), 7);
        assert_eq!(process.exit_code().unwrap(), Some(7));
        assert!(folder.path().join("here").exists());
        let bad = BTreeMap::from([("A=B".to_owned(), String::new())]);
        assert!(Process::shell("true", None, false, &bad).is_err());
        assert!(Process::shell("a\0b", None, false, &none()).is_err());
    }

    #[test]
    fn the_launched_process_is_still_ours_after_it_clears_its_environment() {
        let process = Process::shell("exec env -i /bin/sleep 30", None, false, &none()).unwrap();
        let group = process.group();
        let end = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_link(format!("/proc/{}/exe", process.pid))
            .is_ok_and(|image| image.ends_with("sleep"))
        {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(group.contains(process.pid));
        assert_eq!(process.process_ids().unwrap(), [process.pid]);
        process.stop().unwrap();
        assert!(!group.contains(process.pid));
    }

    #[test]
    fn an_environment_free_child_belongs_to_the_launch_session() {
        let process = Process::shell("env -i /bin/sleep 47 & wait", None, false, &none()).unwrap();
        let other = Process::shell("exec env -i /bin/sleep 47", None, false, &none()).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let child = loop {
            if let Some(pid) = process.process_ids().unwrap().into_iter().find(|pid| {
                *pid != process.pid
                    && super::super::inspect::environment(*pid).is_some_and(|v| v.is_empty())
            }) {
                break pid;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        };
        process.stop().unwrap();
        assert_eq!(super::super::creation_time(child), 0);
        assert!(other.group().contains(other.pid));
        other.stop().unwrap();
    }

    #[test]
    fn stopping_a_command_ends_what_it_started_in_the_background() {
        let process = Process::shell(
            // The final ':' also keeps a shell that would exec its last command alive.
            "setsid sleep 47 & (sleep 48 &) ; sleep 49; :",
            None,
            false,
            &none(),
        )
        .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while process.active_processes().unwrap() < 4 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let ids = process.process_ids().unwrap();
        assert!(ids.len() >= 3, "{ids:?}");
        assert!(process.running_image("sleep").unwrap());
        process.stop().unwrap();
        for pid in ids {
            assert_eq!(super::super::creation_time(pid), 0, "{pid} still runs");
        }
        assert_eq!(process.active_processes().unwrap(), 0);
    }

    #[test]
    fn cancellation_ends_the_command_and_a_timeout_does_not() {
        let cancel = super::super::CommandCancellation::new().unwrap();
        let process = Process::shell("sleep 30", None, false, &none()).unwrap();
        assert!(
            process
                .wait_cancellable(Duration::from_millis(30), &cancel)
                .is_err()
        );
        assert_eq!(process.exit_code().unwrap(), None);
        cancel.cancel().unwrap();
        assert!(cancel.requested());
        assert_eq!(
            process
                .wait_cancellable(Duration::from_secs(5), &cancel)
                .unwrap(),
            None
        );
        assert!(process.exit_code().unwrap().is_some());
    }

    #[test]
    fn children_outlive_a_command_only_when_they_are_left_running() {
        for leave in [false, true] {
            let process =
                Process::shell_leaving_children("sleep 41 & exit 0", None, false, &none()).unwrap();
            if leave {
                process
                    .wait_leaving_children(Duration::from_secs(5))
                    .unwrap();
            } else {
                process.wait(Duration::from_secs(5)).unwrap();
            }
            let ids: Vec<_> = process
                .process_ids()
                .unwrap()
                .into_iter()
                .map(|pid| (pid, super::super::creation_time(pid)))
                .collect();
            assert!(!ids.is_empty());
            drop(process);
            std::thread::sleep(Duration::from_millis(50));
            for (pid, started) in &ids {
                assert_eq!(super::super::creation_time(*pid) == *started, leave);
            }
            super::super::stop_processes(&ids.into_iter().collect(), Duration::from_secs(1));
        }
    }

    /// Starting a program, a process shows no environment for a moment, and half of one when it is
    /// read in pieces. The command's child is looked for right then, again and again.
    #[test]
    fn a_child_that_is_just_starting_its_program_belongs_to_its_command() {
        for look in 0..40 {
            let process =
                Process::shell_leaving_children("sleep 44 & exit 0", None, false, &none()).unwrap();
            process.wait(Duration::from_secs(5)).unwrap();
            let ids = process.process_ids().unwrap();
            assert_eq!(ids.len(), 1, "look {look}");
            process.stop().unwrap();
            assert_eq!(super::super::creation_time(ids[0]), 0, "look {look}");
        }
    }

    /// It showed none for so long that nobody waits for it any more, and starts its program just as
    /// its session ends: it is asked to end like the others, and ended with them.
    #[test]
    fn a_child_that_was_silent_ends_with_its_session() {
        use std::os::{fd::AsRawFd, unix::process::ExitStatusExt};
        let mut rounds = vec![(false, libc::SIGKILL), (true, libc::SIGTERM)];
        let mut late = 0;
        while let Some((graceful, number)) = rounds.pop() {
            let process = Process::shell("sleep 47", None, false, &none()).unwrap();
            if process.job.group.cgroup.is_some() {
                eprintln!("not run: the command has a cgroup of its own");
                return;
            }
            let marker = process.job.group.marker.clone();
            let ((mut hears, says), (waits, mut go)) =
                (std::io::pipe().unwrap(), std::io::pipe().unwrap());
            let child = std::thread::spawn(move || {
                let mut sleep = std::process::Command::new("sleep");
                sleep.arg("48").env(MARKER, marker);
                // SAFETY: only system calls on pipes that live as long as the closure.
                unsafe {
                    sleep.pre_exec(move || {
                        // Its environment is nobody's to read until it starts its program.
                        libc::prctl(libc::PR_SET_DUMPABLE, 0);
                        // Whatever becomes of the test, it is gone after that.
                        libc::alarm(10);
                        let (pid, mut byte) = (libc::getpid(), 0u8);
                        libc::write(says.as_raw_fd(), (&raw const pid).cast(), 4);
                        libc::read(waits.as_raw_fd(), (&raw mut byte).cast(), 1);
                        Ok(())
                    })
                };
                sleep.spawn().unwrap()
            });
            let mut pid = [0; 4];
            std::io::Read::read_exact(&mut hears, &mut pid).unwrap();
            let pid = u32::from_ne_bytes(pid);
            let hidden = std::fs::read(format!("/proc/{pid}/environ")).is_err();
            assert!(!process.process_ids().unwrap().contains(&pid));
            let start = Instant::now();
            let starts = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(5));
                std::io::Write::write_all(&mut go, &[1]).unwrap();
                start.elapsed()
            });
            if graceful {
                process.stop_graceful(Duration::from_secs(4)).unwrap();
            } else {
                process.stop().unwrap();
            }
            let taken = start.elapsed();
            let told = starts.join().unwrap();
            let mut child = child.join().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let ended = child.try_wait().unwrap();
            let _ = child.kill();
            let _ = child.wait();
            if !hidden {
                eprintln!("not run: this user may read every environment");
                return;
            }
            // The last look takes 50 ms, and a busy PC may not start the program within them.
            if told > Duration::from_millis(20) && late < 10 {
                late += 1;
                rounds.push((graceful, number));
                continue;
            }
            assert_eq!(ended.and_then(|status| status.signal()), Some(number));
            assert!(taken < Duration::from_secs(2), "{taken:?}");
        }
    }

    /// One that never shows an environment is waited for once, not on every look.
    #[test]
    fn a_program_without_an_environment_holds_nobody_up() {
        struct Bare(Vec<std::process::Child>);
        impl Drop for Bare {
            fn drop(&mut self) {
                for child in &mut self.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let bare = Bare(
            (0..8)
                .map(|_| {
                    let mut sleep = std::process::Command::new("sleep");
                    sleep.arg("45").env_clear().spawn().unwrap()
                })
                .collect(),
        );
        let process = Process::shell("sleep 46", None, false, &none()).unwrap();
        let ids = || process.process_ids().unwrap();
        assert!(ids().contains(&process.pid));
        let start = Instant::now();
        for _ in 0..20 {
            let ids = ids();
            assert!(ids.contains(&process.pid));
            assert!(bare.0.iter().all(|child| !ids.contains(&child.id())));
        }
        // 20 looks at 50 ms would be a second, and eight times that one after another.
        let taken = start.elapsed();
        assert!(taken < Duration::from_millis(900), "{taken:?}");
    }

    /// A process that does nothing but start programs, until it ends by itself after a while.
    #[test]
    #[ignore = "keeps a processor busy; run after a change to how members are found"]
    fn a_process_between_two_programs_still_belongs_to_its_command() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("again"),
            "[ $1 -lt 20000 ] && exec sh ./again $(($1 + 1))",
        )
        .unwrap();
        let process = Process::shell_leaving_children(
            "sh ./again 0 & exit 0",
            Some(folder.path()),
            false,
            &none(),
        )
        .unwrap();
        process.wait(Duration::from_secs(5)).unwrap();
        for look in 0..100 {
            let ids = process.process_ids().unwrap();
            assert_eq!(ids.len(), 1, "look {look}");
        }
        let id = process.process_ids().unwrap()[0];
        process.stop().unwrap();
        assert_eq!(super::super::creation_time(id), 0, "{id} still runs");
    }

    /// A detached command reads its own variables, in the host's unit (where the tests have an
    /// `INVOCATION_ID`) and out of it.
    #[test]
    fn a_detached_command_reaches_its_shell_as_it_was_written() {
        let folder = tempfile::tempdir().unwrap();
        let process = Process::shell_leaving_children(
            "OWN=a; echo \"${OWN}$$\" >said",
            Some(folder.path()),
            false,
            &none(),
        )
        .unwrap();
        assert_eq!(process.wait(Duration::from_secs(10)).unwrap(), 0);
        let said = std::fs::read_to_string(folder.path().join("said")).unwrap();
        assert_eq!(said, format!("a{}\n", process.pid));
    }

    /// Everything the command started ends with it, but not what [`not_owned`] started.
    #[test]
    fn a_shared_launcher_outlives_the_app_that_started_it() {
        let folder = tempfile::tempdir().unwrap();
        let line = not_owned("sh -c 'echo $$ >pid; exec sleep 43'");
        let process = Process::shell(&line, Some(folder.path()), false, &none()).unwrap();
        assert_eq!(process.wait(Duration::from_secs(5)).unwrap(), 0);
        let end = Instant::now() + Duration::from_secs(5);
        let launcher = loop {
            let text = std::fs::read_to_string(folder.path().join("pid")).unwrap_or_default();
            if let Ok(pid) = text.trim().parse::<u32>() {
                break pid;
            }
            assert!(Instant::now() < end, "the launcher did not start");
            std::thread::sleep(Duration::from_millis(10));
        };
        let started = super::super::creation_time(launcher);
        assert!(!process.process_ids().unwrap().contains(&launcher));
        let stopping = Instant::now();
        process.stop_graceful(Duration::from_secs(5)).unwrap();
        drop(process);
        assert!(stopping.elapsed() < Duration::from_secs(2));
        assert_ne!(started, 0);
        assert_eq!(super::super::creation_time(launcher), started);
        super::super::stop_processes(&[(launcher, started)].into(), Duration::from_secs(1));
    }

    #[test]
    fn a_piped_program_talks_over_its_pipes() {
        use std::io::{Read, Write};
        let mut child =
            Process::spawn_piped(Path::new("/bin/cat"), &[], Target::User { elevated: false })
                .unwrap();
        child.stdin.take().unwrap().write_all(b"hello").unwrap();
        let mut text = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello");
        assert_eq!(child.process.wait(Duration::from_secs(5)).unwrap(), 0);
    }
}
