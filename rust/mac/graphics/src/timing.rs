//! Deadline waits, event signals and process scheduling scopes on macOS.

use anyhow::{Result, ensure};
use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Paced waits start with this wake lead and never exceed the maximum.
const PACED_LEAD_INITIAL_US: u32 = 60;
const PACED_LEAD_MAX_US: u32 = 1000;
/// Spin window before a precise deadline.
const SPIN_LEAD: Duration = Duration::from_micros(150);

/// Deadline waits of one media worker, with the wake lateness its paced waits measured (us).
pub struct Timer(AtomicU32);

/// What ended a wait for two signals. Where both are set, it is the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitEnd {
    Deadline,
    Signal,
    Extra,
}

/// An event that stays set until it is reset. Each consumer owns one; publishing before a wait is
/// safe. Backed by a non-blocking pipe so `Timer::until_or_signals` can wait on two independent
/// signals without polling.
pub struct Signal {
    read: OwnedFd,
    write: OwnedFd,
    state: Mutex<()>,
    signaled: AtomicBool,
}

fn set_fd_flags(fd: RawFd) -> Result<()> {
    // SAFETY: `fd` is a freshly created pipe descriptor owned by this function.
    unsafe {
        let fd_flags = libc::fcntl(fd, libc::F_GETFD);
        ensure!(fd_flags >= 0, std::io::Error::last_os_error());
        ensure!(
            libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) >= 0,
            std::io::Error::last_os_error()
        );
        let status = libc::fcntl(fd, libc::F_GETFL);
        ensure!(status >= 0, std::io::Error::last_os_error());
        ensure!(
            libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK) >= 0,
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

impl Signal {
    pub fn new() -> Result<Self> {
        let mut fds = [-1 as RawFd; 2];
        // SAFETY: `fds` is a live 2-element array; both ends are wrapped in `OwnedFd` immediately.
        let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
        ensure!(rc == 0, std::io::Error::last_os_error());
        // SAFETY: `pipe` succeeded and returned two newly allocated descriptors.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        set_fd_flags(read.as_raw_fd())?;
        set_fd_flags(write.as_raw_fd())?;
        Ok(Self {
            read,
            write,
            state: Mutex::new(()),
            signaled: AtomicBool::new(false),
        })
    }

    pub fn set(&self) -> Result<()> {
        let _guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.signaled.load(Ordering::Acquire) {
            let byte = 1u8;
            // SAFETY: writes 1 byte from a live local to the non-blocking pipe write end.
            let written =
                unsafe { libc::write(self.write.as_raw_fd(), (&raw const byte).cast(), 1) };
            if written < 0 {
                let err = std::io::Error::last_os_error();
                ensure!(err.raw_os_error() == Some(libc::EAGAIN), err);
            }
            self.signaled.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Whether the event is set, without waiting.
    pub fn is_set(&self) -> bool {
        self.signaled.load(Ordering::Acquire)
    }

    /// Reset while holding the protected lock, before waiting.
    pub fn reset(&self) -> Result<()> {
        let _guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if self.signaled.load(Ordering::Acquire) {
            let mut drain = [0u8; 64];
            loop {
                // SAFETY: reads into a live local buffer from the non-blocking pipe read end.
                let n = unsafe {
                    libc::read(
                        self.read.as_raw_fd(),
                        drain.as_mut_ptr().cast(),
                        drain.len(),
                    )
                };
                if n > 0 {
                    continue;
                }
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    ensure!(err.raw_os_error() == Some(libc::EAGAIN), err);
                }
                break;
            }
            self.signaled.store(false, Ordering::Release);
        }
        Ok(())
    }
}

fn to_timespec(duration: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: duration.as_secs().min(i32::MAX as u64) as libc::time_t,
        tv_nsec: duration.subsec_nanos() as libc::c_long,
    }
}

/// Sleeps for `duration` using `nanosleep`, returning early on `EINTR` so callers re-check
/// deadlines.
fn sleep_once(duration: Duration) -> Result<()> {
    let req = to_timespec(duration);
    // SAFETY: `req` is a live `timespec`; remaining time pointer is null.
    let rc = unsafe { libc::nanosleep(&req, std::ptr::null_mut()) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        ensure!(err.kind() == std::io::ErrorKind::Interrupted, err);
    }
    Ok(())
}

/// Waits for the first readable descriptor using `pselect` (for fds below `FD_SETSIZE`) or
/// `kqueue`/`kevent` (for high descriptors), with nanosecond timeout precision.
fn wait_fds(fds: &[RawFd], timeout: Duration) -> Result<Option<usize>> {
    ensure!(fds.len() <= 3, "too many wait signals");
    let Some(max_fd) = fds.iter().copied().max() else {
        sleep_once(timeout)?;
        return Ok(None);
    };
    if (max_fd as usize) < libc::FD_SETSIZE {
        // SAFETY: `fd_set` is plain data and all descriptors are verified in `0..FD_SETSIZE`.
        unsafe {
            let mut set: libc::fd_set = std::mem::zeroed();
            libc::FD_ZERO(&mut set);
            for &fd in fds {
                libc::FD_SET(fd, &mut set);
            }
            let ts = to_timespec(timeout);
            let ready = libc::pselect(
                max_fd + 1,
                &mut set,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &ts,
                std::ptr::null(),
            );
            if ready < 0 {
                let err = std::io::Error::last_os_error();
                ensure!(err.kind() == std::io::ErrorKind::Interrupted, err);
                return Ok(None);
            }
            if ready == 0 {
                return Ok(None);
            }
            return Ok(fds.iter().position(|&fd| libc::FD_ISSET(fd, &set)));
        }
    }
    // Fallback for descriptor numbers >= FD_SETSIZE.
    // SAFETY: `kqueue()` allocates a new descriptor owned by `kq` and closed on drop.
    let kq = unsafe {
        let fd = libc::kqueue();
        ensure!(fd >= 0, std::io::Error::last_os_error());
        OwnedFd::from_raw_fd(fd)
    };
    let mut changes = [libc::kevent {
        ident: 0,
        filter: 0,
        flags: 0,
        fflags: 0,
        data: 0,
        udata: std::ptr::null_mut(),
    }; 3];
    for (slot, (index, &fd)) in changes.iter_mut().zip(fds.iter().enumerate()) {
        slot.ident = fd as usize;
        slot.filter = libc::EVFILT_READ;
        slot.flags = libc::EV_ADD | libc::EV_ONESHOT;
        slot.udata = index as *mut libc::c_void;
    }
    let mut events = changes;
    let ts = to_timespec(timeout);
    // SAFETY: `changes` and `events` hold `fds.len()` entries and `ts` lives through the call.
    let ready = unsafe {
        libc::kevent(
            kq.as_raw_fd(),
            changes.as_ptr(),
            fds.len() as libc::c_int,
            events.as_mut_ptr(),
            fds.len() as libc::c_int,
            &ts,
        )
    };
    if ready < 0 {
        let err = std::io::Error::last_os_error();
        ensure!(err.kind() == std::io::ErrorKind::Interrupted, err);
        return Ok(None);
    }
    // Prefer the lowest-indexed ready signal (first signal wins when both are set).
    Ok(events[..ready as usize]
        .iter()
        .map(|ev| ev.udata as usize)
        .min())
}

impl Timer {
    pub fn new() -> Result<Self> {
        Ok(Self(AtomicU32::new(PACED_LEAD_INITIAL_US)))
    }

    pub fn until(&self, deadline: Instant) {
        if self.wait_until(deadline, &[]).is_err() {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
    }

    /// A deadline wait that never returns early and spins for the last moment.
    pub fn until_precise(&self, deadline: Instant) {
        if let Some(wake) = deadline.checked_sub(SPIN_LEAD)
            && Instant::now() < wake
        {
            self.until(wake);
        }
        while Instant::now() < deadline {
            std::hint::spin_loop();
        }
    }

    /// Packet pacing without spinning: wakes early by the lateness this timer has measured.
    pub fn until_paced(&self, deadline: Instant) {
        let _ = self.wait_paced(deadline, None);
    }

    pub fn until_paced_or_signal(&self, deadline: Instant, signal: &Signal) -> Result<bool> {
        self.wait_paced(deadline, Some(signal))
    }

    fn wait_paced(&self, deadline: Instant, signal: Option<&Signal>) -> Result<bool> {
        let now = Instant::now();
        let lead_us = self.0.load(Ordering::Relaxed);
        let lead = Duration::from_micros(u64::from(lead_us));
        let Some(target) = deadline.checked_sub(lead) else {
            return Ok(false);
        };
        if target <= now {
            return Ok(false);
        }
        if let Some(signal) = signal {
            if self.until_or_signal(target, signal)? {
                return Ok(true);
            }
        } else {
            self.until(target);
        }
        let late = Instant::now()
            .saturating_duration_since(target)
            .as_micros()
            .min(u128::from(u32::MAX)) as u32;
        self.0.store(paced_lead(lead_us, late), Ordering::Relaxed);
        Ok(false)
    }

    /// Like [`Self::until_precise`]; a signal ends the wait at any time.
    pub fn until_or_signal_precise(&self, deadline: Instant, signal: &Signal) -> Result<bool> {
        if let Some(wake) = deadline.checked_sub(SPIN_LEAD)
            && Instant::now() < wake
            && self.until_or_signal(wake, signal)?
        {
            return Ok(true);
        }
        while Instant::now() < deadline {
            if signal.is_set() {
                return Ok(true);
            }
            std::hint::spin_loop();
        }
        Ok(signal.is_set())
    }

    /// Waits for `signal` or the deadline; true when the signal ended the wait.
    pub fn until_or_signal(&self, deadline: Instant, signal: &Signal) -> Result<bool> {
        Ok(self.wait_until(deadline, &[signal])? != WaitEnd::Deadline)
    }

    /// Waits for `signal`, `extra` (such as an encoder's output event) or the deadline.
    pub fn until_or_signals(
        &self,
        deadline: Instant,
        signal: &Signal,
        extra: Option<&Signal>,
    ) -> Result<WaitEnd> {
        match extra {
            Some(extra) => self.wait_until(deadline, &[signal, extra]),
            None => self.wait_until(deadline, &[signal]),
        }
    }

    /// A deadline wait that `event`, when there is one, ends early.
    pub fn until_or_event(&self, deadline: Instant, event: Option<&Signal>) -> Result<bool> {
        match event {
            Some(event) => self.until_or_signal(deadline, event),
            None => {
                self.until(deadline);
                Ok(false)
            }
        }
    }

    fn wait_until(&self, deadline: Instant, signals: &[&Signal]) -> Result<WaitEnd> {
        let mut fds = [-1 as RawFd; 3];
        for (fd, signal) in fds.iter_mut().zip(signals) {
            *fd = signal.read.as_raw_fd();
        }
        loop {
            for (index, signal) in signals.iter().enumerate() {
                if signal.is_set() {
                    return Ok(if index == 0 {
                        WaitEnd::Signal
                    } else {
                        WaitEnd::Extra
                    });
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(WaitEnd::Deadline);
            }
            match wait_fds(&fds[..signals.len()], left)? {
                Some(0) => return Ok(WaitEnd::Signal),
                Some(_) => return Ok(WaitEnd::Extra),
                None => {}
            }
        }
    }
}

/// A wait of the calling thread.
pub fn wait(duration: Duration) {
    std::thread::sleep(duration);
}

/// One-eighth exponential average of measured lateness.
fn paced_lead(lead: u32, late_us: u32) -> u32 {
    let late = late_us.min(PACED_LEAD_MAX_US);
    ((lead * 7 + late) / 8).min(PACED_LEAD_MAX_US)
}

/// Does nothing here: `rubylight_mac_display::awake` keeps a Mac's display awake.
pub struct DisplayAwake(());

impl DisplayAwake {
    pub fn enter() -> Result<Self> {
        Ok(Self(()))
    }
}

/// Mach task scheduling policy helpers for non-AppKit host processes.
///
/// When `Rubylight.app` spawns `rubylight-host` via `Foundation.Process`, XNU
/// resets `TASK_CATEGORY_POLICY` on `exec` to `TASK_UNSPECIFIED`, which imposes
/// an effective `THREAD_QOS_LEGACY` ceiling and silently clamps every
/// `QOS_CLASS_USER_INTERACTIVE` thread to priority 31. `NSProcessInfo` latency
/// activities alone do not lift that ceiling; setting `TASK_CATEGORY_POLICY`
/// and `TASK_BASE_QOS_POLICY` directly does, with no extra privileges.
mod task_policy {
    const TASK_CATEGORY_POLICY: libc::c_uint = 1;
    const TASK_BASE_QOS_POLICY: libc::c_uint = 8;

    pub(super) const TASK_UNSPECIFIED: libc::c_int = 0;
    pub(super) const TASK_FOREGROUND_APPLICATION: libc::c_int = 1;
    pub(super) const TASK_DEFAULT_APPLICATION: libc::c_int = 7;

    pub(super) const LATENCY_QOS_TIER_UNSPECIFIED: libc::c_int = 0;
    pub(super) const LATENCY_QOS_TIER_0: libc::c_int = (0xFF << 16) | 1;
    pub(super) const THROUGHPUT_QOS_TIER_UNSPECIFIED: libc::c_int = 0;
    pub(super) const THROUGHPUT_QOS_TIER_0: libc::c_int = (0xFE << 16) | 1;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct TaskCategoryPolicy {
        role: libc::c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct TaskQosPolicy {
        pub(super) latency_tier: libc::c_int,
        pub(super) throughput_tier: libc::c_int,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct SavedPolicy {
        role: libc::c_int,
        qos: TaskQosPolicy,
    }

    unsafe extern "C" {
        static mach_task_self_: libc::mach_port_t;
        fn task_policy_set(
            task: libc::mach_port_t,
            flavor: libc::c_uint,
            policy_info: *mut libc::c_int,
            count: libc::c_uint,
        ) -> libc::kern_return_t;
        fn task_policy_get(
            task: libc::mach_port_t,
            flavor: libc::c_uint,
            policy_info: *mut libc::c_int,
            count: *mut libc::c_uint,
            get_default: *mut libc::c_int,
        ) -> libc::kern_return_t;
    }

    pub(super) fn current_role() -> Option<libc::c_int> {
        let mut policy = TaskCategoryPolicy {
            role: TASK_UNSPECIFIED,
        };
        let mut count = 1u32;
        let mut get_default: libc::c_int = 0;
        // SAFETY: `policy` is a live 1-word `TASK_CATEGORY_POLICY` buffer for our own task.
        let status = unsafe {
            task_policy_get(
                mach_task_self_,
                TASK_CATEGORY_POLICY,
                (&raw mut policy).cast(),
                &mut count,
                &mut get_default,
            )
        };
        (status == libc::KERN_SUCCESS && count >= 1).then_some(policy.role)
    }

    pub(super) fn current_qos() -> Option<TaskQosPolicy> {
        let mut policy = TaskQosPolicy {
            latency_tier: LATENCY_QOS_TIER_UNSPECIFIED,
            throughput_tier: THROUGHPUT_QOS_TIER_UNSPECIFIED,
        };
        let mut count = 2u32;
        let mut get_default: libc::c_int = 0;
        // SAFETY: `policy` is a live 2-word `TASK_BASE_QOS_POLICY` buffer for our own task.
        let status = unsafe {
            task_policy_get(
                mach_task_self_,
                TASK_BASE_QOS_POLICY,
                (&raw mut policy).cast(),
                &mut count,
                &mut get_default,
            )
        };
        (status == libc::KERN_SUCCESS && count >= 2).then_some(policy)
    }

    fn set_role(role: libc::c_int) {
        let mut policy = TaskCategoryPolicy { role };
        // SAFETY: `policy` is a live 1-word `TASK_CATEGORY_POLICY` buffer for our own task.
        let status = unsafe {
            task_policy_set(
                mach_task_self_,
                TASK_CATEGORY_POLICY,
                (&raw mut policy).cast(),
                1,
            )
        };
        if status != libc::KERN_SUCCESS {
            tracing::debug!(status, role, "macOS refused task category policy change");
        }
    }

    fn set_qos(mut qos: TaskQosPolicy) {
        // SAFETY: `qos` is a live 2-word `TASK_BASE_QOS_POLICY` buffer for our own task.
        let status = unsafe {
            task_policy_set(
                mach_task_self_,
                TASK_BASE_QOS_POLICY,
                (&raw mut qos).cast(),
                2,
            )
        };
        if status != libc::KERN_SUCCESS {
            tracing::debug!(
                status,
                latency = qos.latency_tier,
                throughput = qos.throughput_tier,
                "macOS refused task base QoS policy change"
            );
        }
    }

    /// Lift a plain child process from `TASK_UNSPECIFIED` (`THREAD_QOS_LEGACY`
    /// ceiling) to `TASK_DEFAULT_APPLICATION`, matching `Rubylight.app` at idle.
    pub(super) fn ensure_default_application() {
        if current_role() == Some(TASK_UNSPECIFIED) {
            set_role(TASK_DEFAULT_APPLICATION);
        }
    }

    pub(super) fn enter_foreground() -> SavedPolicy {
        // XNU rejects restoring `TASK_UNSPECIFIED` with `KERN_INVALID_ARGUMENT`,
        // so fall back to `TASK_DEFAULT_APPLICATION` on leave.
        let saved_role = match current_role() {
            Some(role) if role != TASK_UNSPECIFIED => role,
            _ => TASK_DEFAULT_APPLICATION,
        };
        let saved_qos = current_qos().unwrap_or(TaskQosPolicy {
            latency_tier: LATENCY_QOS_TIER_UNSPECIFIED,
            throughput_tier: THROUGHPUT_QOS_TIER_UNSPECIFIED,
        });
        set_role(TASK_FOREGROUND_APPLICATION);
        set_qos(TaskQosPolicy {
            latency_tier: LATENCY_QOS_TIER_0,
            throughput_tier: THROUGHPUT_QOS_TIER_0,
        });
        SavedPolicy {
            role: saved_role,
            qos: saved_qos,
        }
    }

    pub(super) fn restore(saved: SavedPolicy) {
        set_role(saved.role);
        set_qos(saved.qos);
    }
}

/// Holds an `NSProcessInfo` `NSActivityUserInitiated | NSActivityLatencyCritical`
/// token and foreground Mach task policy while any stream or control peer is
/// active so macOS neither App Naps the host nor clamps its real-time threads
/// under `THREAD_QOS_LEGACY`.
struct LatencyActivity {
    token:
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
    saved: task_policy::SavedPolicy,
}

// SAFETY: `NSProcessInfo` `beginActivityWithOptions:reason:` and `endActivity:`
// are thread-safe, and the opaque activity token may be ended from any thread.
unsafe impl Send for LatencyActivity {}

impl LatencyActivity {
    fn begin() -> Self {
        let saved = task_policy::enter_foreground();
        let token = objc2::rc::autoreleasepool(|_| {
            use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};
            let options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                options,
                ns_string!("Low-latency game streaming and input delivery"),
            )
        });
        Self { token, saved }
    }
}

impl Drop for LatencyActivity {
    fn drop(&mut self) {
        objc2::rc::autoreleasepool(|_| {
            use objc2_foundation::NSProcessInfo;
            // SAFETY: `self.token` is the activity token returned by `beginActivityWithOptions:reason:`.
            unsafe {
                NSProcessInfo::processInfo().endActivity(&self.token);
            }
        });
        task_policy::restore(self.saved);
    }
}

/// Active latency-critical scopes. Scheduling stays per media thread, while a
/// process-level `NSProcessInfo` activity inhibits macOS App Nap and timer
/// coalescing for the duration of active streams and control peers.
pub struct ProcessPriorityScope(());

static PROCESS_PRIORITY: AtomicUsize = AtomicUsize::new(0);
static LATENCY_ACTIVITY: Mutex<Option<LatencyActivity>> = Mutex::new(None);

impl ProcessPriorityScope {
    pub fn enter() -> Self {
        let mut activity = LATENCY_ACTIVITY
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if PROCESS_PRIORITY.load(Ordering::Acquire) == 0 && activity.is_none() {
            *activity = Some(LatencyActivity::begin());
        }
        PROCESS_PRIORITY.fetch_add(1, Ordering::AcqRel);
        Self(())
    }

    pub fn active() -> usize {
        PROCESS_PRIORITY.load(Ordering::Acquire)
    }
}

impl Drop for ProcessPriorityScope {
    fn drop(&mut self) {
        let mut activity = LATENCY_ACTIVITY
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if PROCESS_PRIORITY.fetch_sub(1, Ordering::AcqRel) == 1 {
            *activity = None;
        }
    }
}

/// Held by each stream; the first one enters and the last one leaves.
pub struct StreamingScope(());

struct Streams {
    count: usize,
    priority: Option<ProcessPriorityScope>,
    first: Option<Box<dyn Send>>,
}

static STREAMS: Mutex<Streams> = Mutex::new(Streams {
    count: 0,
    priority: None,
    first: None,
});

impl StreamingScope {
    pub fn enter() -> Self {
        Self::enter_with(|| None)
    }

    pub fn enter_with(on_first: impl FnOnce() -> Option<Box<dyn Send>>) -> Self {
        let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
        if streams.count == 0 {
            streams.first = on_first();
            streams.priority = Some(ProcessPriorityScope::enter());
        }
        streams.count += 1;
        Self(())
    }

    pub fn active() -> usize {
        STREAMS.lock().unwrap_or_else(PoisonError::into_inner).count
    }
}

impl Drop for StreamingScope {
    fn drop(&mut self) {
        let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
        streams.count -= 1;
        if streams.count == 0 {
            streams.priority = None;
            drop(streams.first.take());
        }
    }
}

/// `CLOCK_MONOTONIC` counts nanoseconds.
pub fn qpc_frequency() -> u64 {
    1_000_000_000
}

/// The monotonic clock in milliseconds.
pub fn qpc_ms() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a live out-parameter for `CLOCK_MONOTONIC`.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0 {
        (ts.tv_sec as f64) * 1000.0 + (ts.tv_nsec as f64) / 1e6
    } else {
        0.0
    }
}

/// Lift a non-AppKit host process out of macOS's `TASK_UNSPECIFIED`
/// (`THREAD_QOS_LEGACY`) ceiling at startup so `/launch`, display setup, and
/// RTSP `PLAY` are not clamped to priority 31 before a stream scope begins.
pub fn disable_power_throttling() {
    task_policy::ensure_default_application();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_signal_ends_a_wait_and_stays_set_until_reset() -> Result<()> {
        let (timer, signal) = (Timer::new()?, Arc::new(Signal::new()?));
        let far = || Instant::now() + Duration::from_secs(20);
        signal.set()?;
        signal.set()?;
        assert!(timer.until_or_signal(far(), &signal)?);
        assert!(timer.until_or_signal(far(), &signal)?);
        signal.reset()?;
        assert!(!signal.is_set());
        assert!(!timer.until_or_signal(Instant::now() + Duration::from_millis(5), &signal)?);
        let other = signal.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            other.set()
        });
        let start = Instant::now();
        let first = Signal::new()?;
        assert_eq!(
            timer.until_or_signals(far(), &first, Some(&signal))?,
            WaitEnd::Extra
        );
        first.set()?;
        assert_eq!(
            timer.until_or_signals(far(), &first, Some(&signal))?,
            WaitEnd::Signal
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        thread.join().unwrap()
    }

    #[test]
    fn no_wait_ends_early_and_clock_advances() -> Result<()> {
        let timer = Timer::new()?;
        let t0 = qpc_ms();
        assert!(t0 > 0.0);
        for us in [50, 300, 2_000] {
            let deadline = Instant::now() + Duration::from_micros(us);
            timer.until(deadline);
            assert!(Instant::now() >= deadline);
            let deadline = Instant::now() + Duration::from_micros(us);
            timer.until_precise(deadline);
            assert!(Instant::now() >= deadline);
        }
        assert!(qpc_ms() >= t0);
        assert_eq!(paced_lead(80, 80), 80);
        assert!(paced_lead(0, u32::MAX) <= PACED_LEAD_MAX_US / 8);
        Ok(())
    }

    #[test]
    fn the_first_stream_enters_and_the_last_one_leaves() {
        struct Guard(Arc<AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let left = Arc::new(AtomicBool::new(false));
        let guard = Guard(left.clone());
        let first = StreamingScope::enter_with(|| Some(Box::new(guard)));
        let second = StreamingScope::enter_with(|| panic!("not the first"));
        drop(first);
        assert!(!left.load(Ordering::SeqCst) && StreamingScope::active() >= 1);
        drop(second);
        assert!(left.load(Ordering::SeqCst));
    }

    #[test]
    fn process_priority_scope_holds_latency_activity_and_mach_task_policy() {
        disable_power_throttling();
        assert_ne!(
            task_policy::current_role(),
            Some(task_policy::TASK_UNSPECIFIED),
            "startup policy lift must exit TASK_UNSPECIFIED"
        );
        let baseline = ProcessPriorityScope::active();
        let role_before = task_policy::current_role();
        let qos_before = task_policy::current_qos();
        let a = ProcessPriorityScope::enter();
        assert_eq!(ProcessPriorityScope::active(), baseline + 1);
        assert!(LATENCY_ACTIVITY.lock().unwrap().is_some());
        assert_eq!(
            task_policy::current_role(),
            Some(task_policy::TASK_FOREGROUND_APPLICATION)
        );
        assert_eq!(
            task_policy::current_qos(),
            Some(task_policy::TaskQosPolicy {
                latency_tier: task_policy::LATENCY_QOS_TIER_0,
                throughput_tier: task_policy::THROUGHPUT_QOS_TIER_0,
            })
        );
        let b = ProcessPriorityScope::enter();
        assert_eq!(ProcessPriorityScope::active(), baseline + 2);
        drop(a);
        assert_eq!(ProcessPriorityScope::active(), baseline + 1);
        assert!(LATENCY_ACTIVITY.lock().unwrap().is_some());
        assert_eq!(
            task_policy::current_role(),
            Some(task_policy::TASK_FOREGROUND_APPLICATION)
        );
        drop(b);
        assert_eq!(ProcessPriorityScope::active(), baseline);
        if baseline == 0 {
            assert!(LATENCY_ACTIVITY.lock().unwrap().is_none());
            assert_eq!(task_policy::current_role(), role_before);
            assert_eq!(task_policy::current_qos(), qos_before);
        }
    }
}
