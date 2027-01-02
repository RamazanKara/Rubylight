//! Waiting for, stopping and cancelling owned processes, and the host's own stop signal.
use super::spawn::Process;
use anyhow::{Result, bail};
use std::{
    os::fd::{AsRawFd, OwnedFd},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicI32, Ordering},
    },
    time::{Duration, Instant},
};

/// A manual-reset event: a pipe that is readable once set, because nobody reads it.
#[derive(Clone)]
pub(crate) struct Event(Arc<(OwnedFd, OwnedFd)>);
impl Event {
    pub fn new() -> Result<Self> {
        let (read, write) = super::launch::pipe()?;
        for end in [&read, &write] {
            // SAFETY: the descriptor is open and the flags are plain numbers.
            let set = unsafe { libc::fcntl(end.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) == 0 };
            if !set {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(Self(Arc::new((read, write))))
    }
    pub fn set(&self) {
        // SAFETY: one live byte is written to an open pipe; a full one is readable already.
        unsafe { libc::write(self.0.1.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }
    pub fn requested(&self) -> bool {
        wait_fd(&self.0.0, Duration::ZERO)
    }
    pub fn fd(&self) -> i32 {
        self.0.0.as_raw_fd()
    }
}

/// Whether `fd` becomes readable within `timeout`.
pub(super) fn wait_fd(fd: &impl AsRawFd, timeout: Duration) -> bool {
    wait_any(&[fd.as_raw_fd()], Some(timeout)).is_some()
}

/// Which of `fds` is ready first, or none within `timeout`.
pub(crate) fn wait_any<const N: usize>(fds: &[i32; N], timeout: Option<Duration>) -> Option<usize> {
    let end = timeout.map(|t| Instant::now() + t);
    let mut polls = fds.map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    loop {
        let left = end.map(|e| e.saturating_duration_since(Instant::now()));
        let ms = left.map_or(-1, |l| {
            l.as_micros().div_ceil(1000).min(i32::MAX as u128 - 1) as i32
        });
        // SAFETY: the array is live and its length is passed.
        let ready = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, ms) };
        if ready > 0 {
            return polls.iter().position(|p| p.revents != 0);
        }
        if left.is_some_and(|l| l.is_zero()) {
            return None;
        }
        if ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return None;
        }
    }
}

impl Process {
    /// Whether this process runs as root.
    pub fn elevated(&self) -> Result<bool> {
        Ok(super::inspect::owner(self.pid)
            .ok_or_else(|| std::io::Error::from_raw_os_error(libc::ESRCH))?
            == 0)
    }
    /// macOS lets no program copy descriptors out of another.
    pub fn duplicate_resource(&self, _handle: usize) -> Result<OwnedFd> {
        bail!("a descriptor of a running process cannot be copied on macOS")
    }
    /// Windows hosts put handles into a running child; macOS has no such call.
    pub fn duplicate_into_raw(&self, _handle: usize) -> Result<u64> {
        bail!("a running process cannot be given a descriptor on macOS")
    }
    pub fn active_processes(&self) -> Result<u32> {
        Ok(self.job.members().len() as u32)
    }
    pub fn process_ids(&self) -> Result<Vec<u32>> {
        Ok(self.job.members())
    }
    /// Snapshot membership criteria for a process lookup outside the running-app lock.
    pub fn group(&self) -> super::Group {
        self.job.group.clone()
    }
    pub fn wait(&self, timeout: Duration) -> Result<u32> {
        if !wait_fd(&*self.handle, timeout) {
            bail!("process timed out after {} ms", timeout.as_millis());
        }
        self.code_after_exit()
    }
    /// Wait without polling; cancellation terminates everything this command started before the
    /// owner can run its undo commands.
    pub fn wait_cancellable(
        &self,
        timeout: Duration,
        cancel: &CommandCancellation,
    ) -> Result<Option<u32>> {
        match wait_any(&[cancel.0.fd(), self.handle.as_raw_fd()], Some(timeout)) {
            Some(0) => {
                self.stop()?;
                Ok(None)
            }
            Some(_) => self.code_after_exit().map(Some),
            None => bail!("process timed out after {} ms", timeout.as_millis()),
        }
    }
    /// macOS has no way to ask whether a program pumps its window's messages.
    pub fn wait_input_idle(&self, _timeout: Duration) -> bool {
        false
    }
    /// Let what the command started and left running outlive this `Process`.
    pub fn leave_children_running(&self) -> Result<()> {
        self.leave_children_running_or_warn();
        Ok(())
    }
    /// Wait up to `timeout` for a command that may leave programs running: one that ended by
    /// itself leaves them; otherwise the error, and dropping `self` ends them all.
    pub fn wait_leaving_children(&self, timeout: Duration) -> Result<u32> {
        let code = self.wait(timeout)?;
        self.leave_children_running_or_warn();
        Ok(code)
    }
    pub fn leave_children_running_or_warn(&self) {
        self.leave.store(true, Ordering::Release);
    }
    /// End everything the command started, without waiting for it to be gone.
    pub fn detach_job(&self) -> Result<()> {
        Ok(())
    }
    pub fn rearm_job(&self) -> Result<()> {
        Ok(())
    }
    pub fn terminate(&self) -> Result<()> {
        self.job.kill();
        let _ = self.handle.signal(libc::SIGKILL);
        Ok(())
    }
    pub fn stop(&self) -> Result<()> {
        self.terminate()?;
        if !wait_fd(&*self.handle, Duration::from_secs(5)) {
            bail!("process did not exit after termination");
        }
        self.code_after_exit()?;
        if self.job.wait_empty(Duration::from_secs(5)) {
            self.leave.store(true, Ordering::Release);
        }
        Ok(())
    }
    /// Ask every process of the command to end (`SIGTERM`), then end what is left.
    pub fn stop_graceful(&self, timeout: Duration) -> Result<()> {
        self.job.signal(libc::SIGTERM);
        let end = Instant::now() + timeout;
        let exited = wait_fd(&*self.handle, timeout);
        self.exit_code()?;
        if exited
            && self
                .job
                .wait_empty(end.saturating_duration_since(Instant::now()))
        {
            self.leave.store(true, Ordering::Release);
            return Ok(());
        }
        self.stop()
    }
    /// Whether a process of the command whose program is `image` still runs.
    pub fn running_image(&self, image: &str) -> Result<bool> {
        Ok(!self.image_ids(image).is_empty())
    }
    fn image_ids(&self, image: &str) -> Vec<u32> {
        let wanted = |path: &str| {
            path.eq_ignore_ascii_case(image)
                || path
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(image))
        };
        self.job
            .members()
            .into_iter()
            .filter(|pid| super::image_path(*pid).is_some_and(|path| wanted(&path)))
            .collect()
    }
    /// Ask the command's `image` processes to end and wait up to `timeout`. Nothing is forced,
    /// and the other processes are not asked.
    pub fn close_image(&self, image: &str, timeout: Duration) -> Result<bool> {
        for pid in self.image_ids(image) {
            self.job.signal_one(pid, libc::SIGTERM);
        }
        let end = Instant::now() + timeout;
        while self.running_image(image)? {
            if Instant::now() >= end {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(true)
    }
    pub fn shutdown_host(&self) -> Result<HostShutdown> {
        self.handle.signal(libc::SIGTERM)?;
        match self.wait(Duration::from_secs(30)) {
            Ok(code) => Ok(HostShutdown::Graceful(code)),
            Err(_) => {
                self.stop()?;
                Ok(HostShutdown::Forced)
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HostShutdown {
    Graceful(u32),
    Forced,
}

/// A shared, manual-reset event for cancelling owned application commands.
pub struct CommandCancellation(Event);
impl CommandCancellation {
    pub fn new() -> Result<Self> {
        Ok(Self(Event::new()?))
    }
    pub fn cancel(&self) -> Result<()> {
        self.0.set();
        Ok(())
    }
    pub fn requested(&self) -> bool {
        self.0.requested()
    }
}

static STOP: OnceLock<Event> = OnceLock::new();
static STOP_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_terminate(_: libc::c_int) {
    // SAFETY: write is async-signal-safe, the pipe lives in a static and never closes, and errno
    // is put back for the code this interrupted.
    unsafe {
        let errno = *libc::__error();
        libc::write(STOP_FD.load(Ordering::Relaxed), [1u8].as_ptr().cast(), 1);
        *libc::__error() = errno;
    }
}

/// Ask this host to stop as its supervisor would (`SIGTERM`).
pub fn request_stop() {
    if let Some(event) = STOP.get() {
        event.set();
    }
}

/// The host's stop request: `SIGTERM` from whoever started the host, or `SIGINT` from the
/// terminal it runs in. So a macOS host always has a supervisor that can ask.
pub struct StopSignal(Event);
impl StopSignal {
    pub fn new(_source: Option<&str>) -> Result<Self> {
        if let Some(event) = STOP.get() {
            return Ok(Self(event.clone()));
        }
        let made = Event::new()?;
        let event = STOP.get_or_init(|| made);
        STOP_FD.store(event.0.1.as_raw_fd(), Ordering::Release);
        // SAFETY: the action is fully initialized and its handler is async-signal-safe.
        let installed = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_terminate as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            [libc::SIGTERM, libc::SIGINT]
                .into_iter()
                .all(|number| libc::sigaction(number, &action, std::ptr::null_mut()) == 0)
        };
        anyhow::ensure!(
            installed,
            "installing the stop signal handlers: {}",
            std::io::Error::last_os_error()
        );
        Ok(Self(event.clone()))
    }
    pub fn requested(&self) -> bool {
        self.0.requested()
    }
    /// Whether a supervisor can ask for the stop.
    pub fn supervised(&self) -> bool {
        true
    }
    /// Block until the stop is asked for.
    pub fn wait(&self) {
        wait_any(&[self.0.fd()], None);
    }
}

#[test]
fn a_stop_signal_is_heard_and_stays_heard() {
    let stop = StopSignal::new(None).unwrap();
    assert!(!stop.requested());
    let mut signals = [libc::SIGINT, libc::SIGTERM].into_iter();
    // SAFETY: both signals have a handler now, so they end nothing.
    assert!(signals.all(|number| unsafe { libc::raise(number) } == 0));
    stop.wait();
    assert!(stop.requested() && StopSignal::new(None).unwrap().requested());
}
