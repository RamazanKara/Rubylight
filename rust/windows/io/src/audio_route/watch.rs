//! Event-driven background retry for audio defaults that could not be restored at
//! stream end (for example, an HDMI TV/receiver that was powered off while Windows
//! kept `Steam Streaming Speakers` as default, issue #200).
//!
//! When no audio restore journal is pending, the watcher thread parks indefinitely
//! with no `IMMNotificationClient` callback registered and zero CPU/timer cost.
//! Once a restore fails (or starts pending on boot), the watcher registers
//! `EndpointWatch`, debounces endpoint arrivals/state changes/manual default
//! switches, retries recovery, clears crash-recovery hooks on success, and drops
//! the listener as soon as no pending journal remains.

use super::{
    has_pending_playback, hooks,
    microphone::{microphone_pending, recover_microphone},
    notify::EndpointWatch,
    recover,
};
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

/// Coalesce rapid HDMI/EDID audio endpoint bursts into a single restore pass.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// Graduated settle retry delays after a display/endpoint transition or event
/// (~15.75 s total) before falling back to `SAFETY_POLL`. HDMI/GPU audio
/// endpoints often take 1.5-4 s after display wake to pass EDID/ELD handshake
/// and accept `IPolicyConfig::SetDefaultEndpoint`, frequently without a second
/// `IMMNotificationClient` notification event.
const SETTLE_SCHEDULE: &[Duration] = &[
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
/// Safety-net poll while a restore is pending in case Windows missed an endpoint
/// event or a stream was active when the endpoint returned.
const SAFETY_POLL: Duration = Duration::from_secs(30);

struct WatchSignal {
    pending: AtomicBool,
    transition_fired: AtomicBool,
    event_fired: AtomicBool,
    stop: AtomicBool,
    thread: Mutex<Option<Thread>>,
}

impl WatchSignal {
    fn new(initially_pending: bool) -> Self {
        Self {
            pending: AtomicBool::new(initially_pending),
            transition_fired: AtomicBool::new(initially_pending),
            event_fired: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            thread: Mutex::new(None),
        }
    }

    fn unpark(&self) {
        if let Some(thread) = self.thread.lock().unwrap().as_ref() {
            thread.unpark();
        }
    }

    fn arm(&self) {
        self.pending.store(true, Ordering::Release);
        self.transition_fired.store(true, Ordering::Release);
        self.unpark();
    }

    fn notify_resolved(&self) {
        self.unpark();
    }

    fn notify_endpoint_event(&self) {
        self.event_fired.store(true, Ordering::Release);
        self.unpark();
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.unpark();
    }
}

static ACTIVE_WATCH: Mutex<Option<Arc<WatchSignal>>> = Mutex::new(None);

/// Notify the host's pending-audio watcher (if running) that a playback or
/// microphone default restore did not complete and should retry when the
/// previous endpoint returns.
pub(super) fn arm_pending_restore() {
    if let Some(signal) = ACTIVE_WATCH.lock().unwrap().as_ref() {
        signal.arm();
    }
}

/// Wake the host's pending-audio watcher (if running) after a restore succeeds so
/// it can immediately drop its endpoint notification registration and sleep.
pub(super) fn notify_restore_resolved() {
    if let Some(signal) = ACTIVE_WATCH.lock().unwrap().as_ref() {
        signal.notify_resolved();
    }
}

fn has_pending_restore(directory: &Path) -> bool {
    has_pending_playback(directory)
        || microphone_pending(directory)
            .map(|pending| pending.is_some())
            .unwrap_or(false)
}

fn try_recover_once(directory: &Path) -> bool {
    if has_pending_playback(directory) {
        match recover(directory) {
            Ok(()) => {
                let _ = hooks::mark_audio(false);
            }
            Err(error) => {
                tracing::debug!(
                    error = %format!("{error:#}"),
                    "deferred playback audio restore still waiting for previous device"
                );
            }
        }
    }
    let mic_pending = microphone_pending(directory)
        .map(|pending| pending.is_some())
        .unwrap_or(false);
    if mic_pending {
        match recover_microphone(directory) {
            Ok(()) => {
                let _ = hooks::mark_microphone(false);
            }
            Err(error) => {
                tracing::debug!(
                    error = %format!("{error:#}"),
                    "deferred microphone restore still waiting for previous device"
                );
            }
        }
    }
    !has_pending_restore(directory)
}

struct WatchTimings {
    debounce: Duration,
    settle_schedule: &'static [Duration],
    safety_poll: Duration,
}

impl Default for WatchTimings {
    fn default() -> Self {
        Self {
            debounce: DEBOUNCE,
            settle_schedule: SETTLE_SCHEDULE,
            safety_poll: SAFETY_POLL,
        }
    }
}

/// Background watcher that retries deferred audio/microphone default restores
/// whenever Windows notifies of endpoint arrivals, state changes, or manual
/// default switches. Dropping it stops and joins the watcher thread cleanly.
pub struct PendingRestoreWatch {
    signal: Arc<WatchSignal>,
    join: Option<JoinHandle<()>>,
}

impl PendingRestoreWatch {
    /// Start watching `directory` for pending audio/microphone restores.
    /// When nothing is pending, the thread parks with no COM callbacks active.
    pub fn start(directory: PathBuf) -> Self {
        let initially_pending = has_pending_restore(&directory);
        let signal = Arc::new(WatchSignal::new(initially_pending));
        *ACTIVE_WATCH.lock().unwrap() = Some(signal.clone());
        let thread_signal = signal.clone();
        let join = thread::Builder::new()
            .name("audio-restore-watch".into())
            .spawn(move || {
                *thread_signal.thread.lock().unwrap() = Some(thread::current());
                let _com = match crate::os_helpers::ComGuard::new() {
                    Ok(com) => Some(com),
                    Err(error) => {
                        tracing::warn!(
                            error = %format!("{error:#}"),
                            "audio restore watcher could not initialize COM; falling back to periodic checks"
                        );
                        None
                    }
                };
                run_watch_loop(
                    &thread_signal,
                    WatchTimings::default(),
                    || has_pending_restore(&directory),
                    || try_recover_once(&directory),
                    EndpointWatch::new,
                );
            });
        let join = match join {
            Ok(handle) => Some(handle),
            Err(error) => {
                tracing::warn!(%error, "could not start deferred audio restore watcher thread");
                None
            }
        };
        Self { signal, join }
    }
}

impl Drop for PendingRestoreWatch {
    fn drop(&mut self) {
        {
            let mut active = ACTIVE_WATCH.lock().unwrap();
            if active
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &self.signal))
            {
                *active = None;
            }
        }
        self.signal.stop();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run_watch_loop<W>(
    signal: &Arc<WatchSignal>,
    timings: WatchTimings,
    mut is_pending: impl FnMut() -> bool,
    mut try_recover: impl FnMut() -> bool,
    mut register: impl FnMut(super::notify::Wake) -> Result<W>,
) {
    let mut registration: Option<W> = None;
    let mut settle_index: usize = 0;
    let mut next_settle_deadline: Option<Instant> = None;
    let mut was_pending = false;

    while !signal.stop.load(Ordering::Acquire) {
        let pending = signal.pending.load(Ordering::Acquire) || is_pending();
        if !pending {
            registration = None;
            settle_index = 0;
            next_settle_deadline = None;
            was_pending = false;
            signal.transition_fired.store(false, Ordering::Release);
            signal.event_fired.store(false, Ordering::Release);
            thread::park();
            continue;
        }
        signal.pending.store(true, Ordering::Release);
        if !was_pending {
            was_pending = true;
            settle_index = 0;
            next_settle_deadline = None;
        }

        if registration.is_none() {
            let wake_signal = signal.clone();
            match register(Arc::new(move || wake_signal.notify_endpoint_event())) {
                Ok(watch) => {
                    registration = Some(watch);
                }
                Err(error) => {
                    tracing::warn!(
                        error = %format!("{error:#}"),
                        "could not register audio endpoint watcher; retrying on safety poll"
                    );
                }
            }
        }

        if signal.transition_fired.swap(false, Ordering::AcqRel) {
            settle_index = 0;
            next_settle_deadline = None;
        }

        if signal.event_fired.swap(false, Ordering::AcqRel) {
            // Coalesce bursty HDMI/driver endpoint events before calling Policy.
            // Do NOT blindly overwrite `event_fired` after `park_timeout`: if a
            // new event arrives late in the coalesce window or past the cap, it
            // stays armed for the next pass instead of being dropped.
            if !timings.debounce.is_zero() {
                let debounce_cap = Instant::now() + timings.debounce.saturating_mul(4);
                loop {
                    thread::park_timeout(timings.debounce);
                    if signal.stop.load(Ordering::Acquire) {
                        break;
                    }
                    if Instant::now() >= debounce_cap
                        || !signal.event_fired.swap(false, Ordering::AcqRel)
                    {
                        break;
                    }
                }
            }
            if signal.stop.load(Ordering::Acquire) {
                break;
            }
            settle_index = 0;
            next_settle_deadline = None;
        }

        if try_recover() {
            tracing::info!("deferred audio default restore completed");
            signal.pending.store(false, Ordering::Release);
            signal.transition_fired.store(false, Ordering::Release);
            registration = None;
            settle_index = 0;
            next_settle_deadline = None;
            was_pending = false;
            continue;
        }

        let wait = match next_settle_deadline {
            None => {
                if let Some(&delay) = timings.settle_schedule.get(settle_index) {
                    next_settle_deadline = Some(Instant::now() + delay);
                    delay
                } else {
                    timings.safety_poll
                }
            }
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    settle_index = settle_index.saturating_add(1);
                    if let Some(&delay) = timings.settle_schedule.get(settle_index) {
                        next_settle_deadline = Some(now + delay);
                        delay
                    } else {
                        next_settle_deadline = None;
                        timings.safety_poll
                    }
                } else {
                    deadline - now
                }
            }
        };

        if !signal.event_fired.load(Ordering::Acquire)
            && !signal.transition_fired.load(Ordering::Acquire)
            && !signal.stop.load(Ordering::Acquire)
        {
            thread::park_timeout(wait);
        }
    }
    drop(registration);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct FakeRegistration {
        active: Arc<AtomicBool>,
    }

    impl Drop for FakeRegistration {
        fn drop(&mut self) {
            self.active.store(false, Ordering::Release);
        }
    }

    #[test]
    fn watcher_registers_only_while_pending_retries_on_event_and_disarms_on_success() {
        let signal = Arc::new(WatchSignal::new(false));
        let registered = Arc::new(AtomicBool::new(false));
        let register_count = Arc::new(AtomicUsize::new(0));
        let recover_attempts = Arc::new(AtomicUsize::new(0));
        let allow_success = Arc::new(AtomicBool::new(false));
        let wake_slot: Arc<Mutex<Option<super::super::notify::Wake>>> = Arc::new(Mutex::new(None));

        let t_signal = signal.clone();
        let t_registered = registered.clone();
        let t_reg_count = register_count.clone();
        let t_attempts = recover_attempts.clone();
        let t_allow = allow_success.clone();
        let t_wake = wake_slot.clone();

        let join = thread::spawn(move || {
            const SCHEDULE: &[Duration] = &[Duration::from_millis(30), Duration::from_millis(60)];
            *t_signal.thread.lock().unwrap() = Some(thread::current());
            let pending_flag = Arc::new(AtomicBool::new(false));
            let p_check = pending_flag.clone();
            run_watch_loop(
                &t_signal,
                WatchTimings {
                    debounce: Duration::from_millis(10),
                    settle_schedule: SCHEDULE,
                    safety_poll: Duration::from_secs(5),
                },
                move || p_check.load(Ordering::Acquire),
                move || {
                    t_attempts.fetch_add(1, Ordering::AcqRel);
                    let ok = t_allow.load(Ordering::Acquire);
                    if ok {
                        pending_flag.store(false, Ordering::Release);
                    }
                    ok
                },
                move |wake| {
                    t_reg_count.fetch_add(1, Ordering::AcqRel);
                    t_registered.store(true, Ordering::Release);
                    *t_wake.lock().unwrap() = Some(wake);
                    Ok(FakeRegistration {
                        active: t_registered.clone(),
                    })
                },
            );
        });

        // Give the thread a moment to park idle: no listener should register.
        thread::sleep(Duration::from_millis(30));
        assert!(!registered.load(Ordering::Acquire));
        assert_eq!(register_count.load(Ordering::Acquire), 0);

        // Arm pending restore (e.g. HDMI TV was off at stream end).
        signal.arm();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !registered.load(Ordering::Acquire) || recover_attempts.load(Ordering::Acquire) == 0 {
            assert!(
                Instant::now() < deadline,
                "watcher did not arm and try recovery"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(register_count.load(Ordering::Acquire), 1);

        // Simulate HDMI TV turning back on -> endpoint notification fires.
        allow_success.store(true, Ordering::Release);
        let wake = wake_slot.lock().unwrap().clone().unwrap();
        wake();

        // Watcher retries, succeeds, and drops its endpoint registration.
        let deadline = Instant::now() + Duration::from_secs(2);
        while registered.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "watcher did not disarm after recovery"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!signal.pending.load(Ordering::Acquire));

        signal.stop();
        join.join().unwrap();
    }

    #[test]
    fn graduated_settle_recovers_delayed_hdmi_endpoint_without_second_event() {
        assert_eq!(
            SETTLE_SCHEDULE,
            [
                Duration::from_millis(250),
                Duration::from_millis(500),
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
            ]
        );
        let signal = Arc::new(WatchSignal::new(false));
        let registered = Arc::new(AtomicBool::new(false));
        let recover_attempts = Arc::new(AtomicUsize::new(0));
        let t_signal = signal.clone();
        let t_registered = registered.clone();
        let t_attempts = recover_attempts.clone();

        let join = thread::spawn(move || {
            const SCHEDULE: &[Duration] = &[
                Duration::from_millis(10),
                Duration::from_millis(20),
                Duration::from_millis(40),
                Duration::from_millis(80),
            ];
            *t_signal.thread.lock().unwrap() = Some(thread::current());
            let pending_flag = Arc::new(AtomicBool::new(true));
            let p_check = pending_flag.clone();
            run_watch_loop(
                &t_signal,
                WatchTimings {
                    debounce: Duration::from_millis(10),
                    settle_schedule: SCHEDULE,
                    safety_poll: Duration::from_secs(30),
                },
                move || p_check.load(Ordering::Acquire),
                move || {
                    let attempt = t_attempts.fetch_add(1, Ordering::AcqRel) + 1;
                    // Succeed only on the 4th attempt (simulating delayed HDMI
                    // endpoint readiness with ZERO IMMNotificationClient events).
                    let ok = attempt >= 4;
                    if ok {
                        pending_flag.store(false, Ordering::Release);
                    }
                    ok
                },
                move |_wake| {
                    t_registered.store(true, Ordering::Release);
                    Ok(FakeRegistration {
                        active: t_registered.clone(),
                    })
                },
            );
        });

        thread::sleep(Duration::from_millis(20));
        signal.arm();
        let deadline = Instant::now() + Duration::from_secs(2);
        while registered.load(Ordering::Acquire) || recover_attempts.load(Ordering::Acquire) < 4 {
            assert!(
                Instant::now() < deadline,
                "graduated settle schedule did not recover before safety_poll (attempts={})",
                recover_attempts.load(Ordering::Acquire)
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!signal.pending.load(Ordering::Acquire));
        assert_eq!(recover_attempts.load(Ordering::Acquire), 4);

        signal.stop();
        join.join().unwrap();
    }

    #[test]
    fn events_arriving_during_debounce_are_not_lost_and_recover() {
        let signal = Arc::new(WatchSignal::new(false));
        let registered = Arc::new(AtomicBool::new(false));
        let recover_attempts = Arc::new(AtomicUsize::new(0));
        let allow_success = Arc::new(AtomicBool::new(false));
        let wake_slot: Arc<Mutex<Option<super::super::notify::Wake>>> = Arc::new(Mutex::new(None));

        let t_signal = signal.clone();
        let t_registered = registered.clone();
        let t_attempts = recover_attempts.clone();
        let t_allow = allow_success.clone();
        let t_wake = wake_slot.clone();

        let join = thread::spawn(move || {
            const SCHEDULE: &[Duration] = &[Duration::from_secs(10)];
            *t_signal.thread.lock().unwrap() = Some(thread::current());
            let pending_flag = Arc::new(AtomicBool::new(true));
            let p_check = pending_flag.clone();
            run_watch_loop(
                &t_signal,
                WatchTimings {
                    debounce: Duration::from_millis(25),
                    settle_schedule: SCHEDULE,
                    safety_poll: Duration::from_secs(30),
                },
                move || p_check.load(Ordering::Acquire),
                move || {
                    t_attempts.fetch_add(1, Ordering::AcqRel);
                    let ok = t_allow.load(Ordering::Acquire);
                    if ok {
                        pending_flag.store(false, Ordering::Release);
                    }
                    ok
                },
                move |wake| {
                    t_registered.store(true, Ordering::Release);
                    *t_wake.lock().unwrap() = Some(wake);
                    Ok(FakeRegistration {
                        active: t_registered.clone(),
                    })
                },
            );
        });

        thread::sleep(Duration::from_millis(15));
        signal.arm();
        let deadline = Instant::now() + Duration::from_secs(2);
        while recover_attempts.load(Ordering::Acquire) == 0 || wake_slot.lock().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }

        // First endpoint event enters the 25 ms debounce window.
        let wake = wake_slot.lock().unwrap().clone().unwrap();
        wake();
        // A second event arrives mid-debounce once the endpoint becomes ready:
        // it must not be cleared before recovery runs.
        thread::sleep(Duration::from_millis(8));
        allow_success.store(true, Ordering::Release);
        wake();

        let deadline = Instant::now() + Duration::from_secs(2);
        while registered.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "event arriving during debounce was lost"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!signal.pending.load(Ordering::Acquire));

        signal.stop();
        join.join().unwrap();
    }
}
