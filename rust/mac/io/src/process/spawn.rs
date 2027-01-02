//! Starting programs as the signed-in user, who is the host's own user on macOS.
use super::{
    Target,
    control::wait_fd,
    handle::Handle,
    job::{Group, Job, MARKER},
    launch::{Child, Launch, Stream, pipe},
    shell_command,
};
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    os::fd::AsRawFd,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// A program and everything it started. Dropping it ends them all, unless they were left
/// running or started detached.
pub struct Process {
    pub(super) handle: Arc<Handle>,
    pub(super) job: Job,
    child: Arc<Child>,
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

/// Variables of this host's own start that a program must not inherit.
const HOST_ONLY: &[&str] = &["XPC_SERVICE_NAME", "XPC_FLAGS", MARKER];

pub fn user_environment() -> Result<BTreeMap<String, String>> {
    Ok(std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| !HOST_ONLY.contains(&name.as_str()))
        .collect())
}

const NOTHING: [Stream; 3] = [Stream::Null, Stream::Null, Stream::Null];

enum Lifetime {
    /// Ends with its owner.
    Owned,
    /// Outlives the host.
    Detached,
}

/// The code of a program that ended. macOS reports an exit a moment before the status can be
/// collected.
fn collect(group: &Group, child: &Child) -> Result<u32> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(code) = group.collect(child)? {
            return Ok(code);
        }
        if Instant::now() >= end {
            bail!("the process exited but its status could not be read");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Process {
    /// The exit code once the program ended.
    pub fn exit_code(&self) -> Result<Option<u32>> {
        if !wait_fd(&*self.handle, Duration::ZERO) {
            return Ok(None);
        }
        self.code_after_exit().map(Some)
    }
    /// The code of a program whose handle is ready.
    pub(super) fn code_after_exit(&self) -> Result<u32> {
        collect(&self.job.group, &self.child)
    }

    fn start(
        program: &Path,
        arguments: &[OsString],
        directory: Option<&Path>,
        extras: &BTreeMap<String, String>,
        lifetime: Lifetime,
        streams: [Stream; 3],
    ) -> Result<Self> {
        let detached = matches!(lifetime, Lifetime::Detached);
        let mut job = Job::new();
        let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os()
            .filter(|(name, _)| !HOST_ONLY.iter().any(|own| name == own))
            .collect();
        for (key, value) in extras {
            if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                bail!("invalid process environment variable");
            }
            environment.insert(key.into(), value.into());
        }
        environment.insert(MARKER.into(), job.group.marker.clone().into());
        if let Some(directory) = directory {
            anyhow::ensure!(
                directory.is_dir(),
                "the working directory {} does not exist",
                directory.display()
            );
        }
        let home = std::env::home_dir().filter(|home| home.is_dir());
        let child = Launch {
            program,
            arguments,
            directory: directory.or(home.as_deref()),
            environment: environment.into_iter().collect(),
            streams,
        }
        .start()
        .with_context(|| format!("starting {}", program.display()))?;
        let pid = child.pid;
        // The host may run above normal priority; a game must not inherit it.
        // SAFETY: setpriority takes no pointers, and the child is not reaped, so its id is its own.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, pid, 0) };
        let handle = Handle::child(pid)
            .inspect_err(|_| child.end())
            .context("opening the new process")?;
        let handle = Arc::new(handle);
        job.lead(pid, handle.clone());
        Ok(Self {
            handle,
            job,
            child: Arc::new(child),
            leave: AtomicBool::new(detached),
            pid,
        })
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
        Self::start(program, args, directory, extras, Lifetime::Owned, NOTHING)
    }
    pub fn spawn_detached(program: &Path, args: &[OsString], target: Target) -> Result<()> {
        target.allowed()?;
        Self::start(
            program,
            args,
            None,
            &BTreeMap::new(),
            Lifetime::Detached,
            NOTHING,
        )?;
        Ok(())
    }
    /// macOS has no request for starting a program minimised.
    pub fn spawn_detached_behind(program: &Path, args: &[OsString], target: Target) -> Result<()> {
        Self::spawn_detached(program, args, target)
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
        Self::shell(command, directory, elevated, extras)
    }
    pub fn shell_detached(
        command: &str,
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
    ) -> Result<()> {
        Self::shell_inner(command, directory, elevated, extras, Lifetime::Detached)?;
        Ok(())
    }
    fn shell_inner(
        command: &str,
        directory: Option<&Path>,
        elevated: bool,
        extras: &BTreeMap<String, String>,
        lifetime: Lifetime,
    ) -> Result<Self> {
        if command.contains('\0') {
            bail!("shell command contains NUL");
        }
        Target::User { elevated }.allowed()?;
        let line = ["-c".into(), shell_command(command).into()];
        Self::start(
            Path::new("/bin/sh"),
            &line,
            directory,
            extras,
            lifetime,
            NOTHING,
        )
    }
    /// Start a contained hook process with stdin piped and stdout/stderr discarded.
    pub fn spawn_hook(
        program: &Path,
        args: &[OsString],
        directory: Option<&Path>,
        extras: &BTreeMap<String, String>,
    ) -> Result<PipedChild> {
        Target::User { elevated: false }.allowed()?;
        let (input, stdin) = pipe()?;
        let process = Self::start(
            program,
            args,
            directory,
            extras,
            Lifetime::Owned,
            [Stream::Pipe(input), Stream::Null, Stream::Null],
        )?;
        Ok(PipedChild {
            process,
            stdin: Some(File::from(stdin)),
            stdout: None,
            stderr: None,
        })
    }
    /// Start `program` with its standard input, output and error on pipes.
    pub fn spawn_piped(program: &Path, args: &[OsString], target: Target) -> Result<PipedChild> {
        target.allowed()?;
        let (input, stdin) = pipe()?;
        let (stdout, output) = pipe()?;
        let (stderr, error) = pipe()?;
        let process = Self::start(
            program,
            args,
            program.parent().filter(|p| p.is_dir()),
            &BTreeMap::new(),
            Lifetime::Owned,
            [input, output, error].map(Stream::Pipe),
        )?;
        Ok(PipedChild {
            process,
            stdin: Some(File::from(stdin)),
            stdout: Some(File::from(stdout)),
            stderr: Some(File::from(stderr)),
        })
    }
    /// Collect the program's exit status when it ends, so it leaves no zombie.
    fn reap_later(&self) {
        let (handle, group, child) = (
            self.handle.clone(),
            self.job.group.clone(),
            self.child.clone(),
        );
        let started = std::thread::Builder::new()
            .name("reaper".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                super::control::wait_any(&[handle.as_raw_fd()], None);
                let _ = collect(&group, &child);
            });
        if let Err(error) = started {
            tracing::warn!(%error, "an ended program stays listed until the host exits");
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let patience = if self.leave.load(Ordering::Acquire) {
            Duration::ZERO
        } else {
            let _ = self.terminate();
            Duration::from_secs(2)
        };
        if wait_fd(&*self.handle, patience) {
            let _ = self.code_after_exit();
        } else {
            self.reap_later();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        while super::super::image_path(process.pid).as_deref() != Some("/bin/sleep") {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(group.contains(process.pid));
        assert_eq!(process.process_ids().unwrap(), [process.pid]);
        process.stop().unwrap();
        assert!(!group.contains(process.pid));
    }

    #[test]
    fn stopping_a_command_ends_what_it_started_in_the_background() {
        let process = Process::shell(
            // The final ':' also keeps a shell that would exec its last command alive.
            "/usr/bin/perl -e 'use POSIX; setsid; exec \"sleep 47\"' & (sleep 48 &) ; sleep 49; :",
            None,
            false,
            &none(),
        )
        .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        // A process exists before it runs its program.
        while (process.active_processes().unwrap() < 4 || !process.running_image("sleep").unwrap())
            && Instant::now() < end
        {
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

    #[test]
    fn a_program_left_running_leaves_no_zombie_when_it_ends() {
        let process = Process::shell("exec sleep 40", None, false, &none()).unwrap();
        let (pid, started) = (process.pid, super::super::creation_time(process.pid));
        process.leave_children_running().unwrap();
        drop(process);
        assert_eq!(super::super::creation_time(pid), started);
        super::super::stop_processes(&[(pid, started)].into(), Duration::from_secs(5));
        let ours = || {
            // SAFETY: the out-pointer is a live local, and the child's status is left in place.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
                libc::waitid(libc::P_PID, pid, &mut info, flags) == 0
            }
        };
        let end = Instant::now() + Duration::from_secs(5);
        while ours() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The command's child is looked for right when it starts its program, again and again.
    #[test]
    fn a_child_that_is_just_starting_its_program_belongs_to_its_command() {
        for look in 0..40 {
            let process =
                Process::shell_leaving_children("sleep 44 & exit 0", None, false, &none()).unwrap();
            assert_eq!(process.wait(Duration::from_secs(5)).unwrap(), 0);
            let ids = process.process_ids().unwrap();
            assert_eq!(ids.len(), 1, "look {look}");
            process.stop().unwrap();
            assert_eq!(super::super::creation_time(ids[0]), 0, "look {look}");
        }
    }

    /// A program that made itself a session of its own, and whose parent is gone by the time
    /// anybody looks, still carries the marker.
    #[test]
    fn a_program_that_left_the_session_unseen_is_found_by_its_marker() {
        let folder = tempfile::tempdir().unwrap();
        // macOS hides the environment of its own programs, so a copy of this test plays the part.
        let program = folder.path().join("program");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let line = format!(
            "/usr/bin/perl -e 'use POSIX; exit if fork; setsid; exec @ARGV' {} {} --exact --ignored",
            super::super::inspect::quoted(program.to_str().unwrap()),
            "process::spawn::tests::waits_for_the_test_that_started_it",
        );
        let process = Process::shell(&line, None, false, &none()).unwrap();
        process.wait(Duration::from_secs(10)).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let ids = loop {
            let ids = process.process_ids().unwrap();
            if !ids.is_empty() {
                break ids;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        };
        process.stop().unwrap();
        assert_eq!(super::super::creation_time(ids[0]), 0);
    }
    #[test]
    #[ignore = "started by the test above"]
    fn waits_for_the_test_that_started_it() {
        std::thread::sleep(Duration::from_secs(20));
    }

    /// Apple's fork handlers abort the child when another thread is just setting up what they use.
    #[test]
    fn starting_a_program_does_not_fork_the_host() {
        use std::cell::Cell;
        thread_local!(static FORKS: Cell<u32> = const { Cell::new(0) });
        // Called on the thread that forks.
        unsafe extern "C" fn forking() {
            FORKS.set(FORKS.get() + 1);
        }
        // SAFETY: the handler lives as long as the program and only counts.
        let added = unsafe { libc::pthread_atfork(Some(forking), None, None) };
        assert_eq!(added, 0);
        let process = Process::shell("exit 6", None, false, &none()).unwrap();
        assert_eq!(process.wait(Duration::from_secs(10)).unwrap(), 6);
        assert_eq!(FORKS.get(), 0);
    }

    #[test]
    fn a_program_inherits_no_descriptor_of_the_host() {
        let folder = tempfile::tempdir().unwrap();
        let secret = std::fs::File::create(folder.path().join("secret")).unwrap();
        // As a socket is before its second step.
        // SAFETY: the descriptor is open.
        let kept = unsafe { libc::fcntl(secret.as_raw_fd(), libc::F_SETFD, 0) };
        assert_eq!(kept, 0);
        let line = format!("test ! -e /dev/fd/{}", secret.as_raw_fd());
        let process = Process::shell(&line, None, false, &none()).unwrap();
        assert_eq!(process.wait(Duration::from_secs(10)).unwrap(), 0);
    }

    #[test]
    fn a_command_that_ended_at_once_still_owns_what_it_left() {
        for _ in 0..20 {
            let process =
                Process::shell_leaving_children("sleep 45 & exit 3", None, false, &none()).unwrap();
            assert_eq!(process.wait(Duration::from_secs(5)).unwrap(), 3);
            let ids = process.process_ids().unwrap();
            assert_eq!(ids.len(), 1);
            drop(process);
            let end = Instant::now() + Duration::from_secs(2);
            while super::super::creation_time(ids[0]) != 0 {
                assert!(Instant::now() < end);
            }
        }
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
