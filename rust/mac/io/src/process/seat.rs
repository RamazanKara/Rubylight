//! Whether this login has the Mac's screen, and whether it is locked, from the window server's
//! session record. Reading it asks the user for no permission.
use anyhow::{Context, Result};
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use std::{
    ffi::{CStr, c_void},
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod notifications;

type Ref = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: Ref, text: *const libc::c_char, encoding: u32) -> Ref;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> u8;
    fn CFRelease(value: Ref);
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> Ref;
}
const UTF8: u32 = 0x0800_0100;

/// A Core Foundation object this module created.
struct Owned(Ref);
impl Owned {
    fn new(value: Ref) -> Option<Self> {
        // Lazily: an `Owned` made from null would release it.
        (!value.is_null()).then(|| Self(value))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the object came from a create or copy call and is released once.
        unsafe { CFRelease(self.0) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Login {
    on_console: bool,
    locked: bool,
}
/// None without a graphical login, as in a host started over SSH.
fn login() -> Option<Login> {
    // SAFETY: the dictionary and key outlive their use, and only a boolean is read as one.
    unsafe {
        let session = Owned::new(CGSessionCopyCurrentDictionary())?;
        let flag = |name: &CStr| -> Option<bool> {
            let key = Owned::new(CFStringCreateWithCString(
                std::ptr::null(),
                name.as_ptr(),
                UTF8,
            ))?;
            let value = CFDictionaryGetValue(session.0, key.0);
            (!value.is_null() && CFGetTypeID(value) == CFBooleanGetTypeID())
                .then(|| CFBooleanGetValue(value) != 0)
        };
        Some(Login {
            on_console: flag(c"kCGSSessionOnConsoleKey").unwrap_or(false),
            // The key is only there while the screen is locked.
            locked: flag(c"CGSSessionScreenIsLocked").unwrap_or(false),
        })
    }
}

pub(super) fn locked() -> Result<bool> {
    Ok(login()
        .context("this process has no graphical login")?
        .locked)
}

/// Cached console-ownership state read lock-free on the hot input path.
const CONSOLE_UNKNOWN: u8 = 0;
const CONSOLE_NONE: u8 = 1;
const CONSOLE_HERE: u8 = 2;
const CONSOLE_AWAY: u8 = 3;

const FRESH: Duration = Duration::from_millis(500);

struct ConsoleCache {
    state: AtomicU8,
    watches: AtomicUsize,
    refreshing: AtomicBool,
    refreshed_at: Mutex<Option<Instant>>,
}

struct RefreshGuard(&'static AtomicBool);

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl ConsoleCache {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(CONSOLE_UNKNOWN),
            watches: AtomicUsize::new(0),
            refreshing: AtomicBool::new(false),
            refreshed_at: Mutex::new(None),
        }
    }

    fn encode(login: Option<Login>) -> u8 {
        match login {
            None => CONSOLE_NONE,
            Some(Login {
                on_console: true, ..
            }) => CONSOLE_HERE,
            Some(Login {
                on_console: false, ..
            }) => CONSOLE_AWAY,
        }
    }

    fn store(&self, login: Option<Login>) -> u8 {
        let encoded = Self::encode(login);
        self.state.store(encoded, Ordering::Release);
        *self
            .refreshed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        encoded
    }

    /// Reads the cached console state without blocking on WindowServer once
    /// initialized. Even while `SeatWatch` is subscribed, any sample older than
    /// [`FRESH`] schedules a single background refresh so a missed notification
    /// cannot leave the cache stale indefinitely.
    fn read(
        &'static self,
        fetch: fn() -> Option<Login>,
        schedule: impl FnOnce(Box<dyn FnOnce() + Send>),
    ) -> u8 {
        let current = self.state.load(Ordering::Acquire);
        if current == CONSOLE_UNKNOWN {
            return self.store(fetch());
        }
        let stale = self
            .refreshed_at
            .try_lock()
            .map(|at| at.is_none_or(|t| t.elapsed() >= FRESH))
            .unwrap_or(false);
        if stale && !self.refreshing.swap(true, Ordering::AcqRel) {
            let guard = RefreshGuard(&self.refreshing);
            schedule(Box::new(move || {
                let _guard = guard;
                self.store(fetch());
            }));
        }
        current
    }

    /// Reads the console state with a hard [`FRESH`] (500 ms) upper bound.
    /// Used off the control thread (on the `desktop-input` worker) before
    /// discrete clicks, keys, text, or scrolls so they never act on a seat
    /// answer older than 500 ms, even if a `SeatWatch` notification was missed.
    fn read_fresh(&'static self, fetch: fn() -> Option<Login>) -> u8 {
        let current = self.state.load(Ordering::Acquire);
        let stale = current == CONSOLE_UNKNOWN
            || self
                .refreshed_at
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none_or(|t| t.elapsed() >= FRESH);
        if stale {
            return self.store(fetch());
        }
        current
    }
}

static CONSOLE_CACHE: ConsoleCache = ConsoleCache::new();

fn refresh_queue() -> &'static DispatchRetained<DispatchQueue> {
    static QUEUE: OnceLock<DispatchRetained<DispatchQueue>> = OnceLock::new();
    QUEUE
        .get_or_init(|| DispatchQueue::new("org.rubylight.seat.refresh", DispatchQueueAttr::SERIAL))
}

/// Refreshes the cached console state directly (called by `SeatWatch` on its own thread).
fn refresh_cache() -> Option<Login> {
    let now = login();
    CONSOLE_CACHE.store(now);
    now
}

fn cached_console() -> u8 {
    CONSOLE_CACHE.read(login, |task| {
        refresh_queue().exec_async(task);
    })
}

/// Another user was switched to. A host without a graphical login has none to lose.
/// Returns the last cached answer without blocking and refreshes in the background once
/// the sample is 500 ms old.
pub fn console_moved_on() -> bool {
    cached_console() == CONSOLE_AWAY
}
/// Same as [`console_moved_on`], but synchronously refreshes from WindowServer whenever
/// the cached answer is 500 ms or older. Used by the `desktop-input` worker before
/// discrete clicks, keys, text, or scrolls.
pub(crate) fn console_moved_on_fresh() -> bool {
    CONSOLE_CACHE.read_fresh(login) == CONSOLE_AWAY
}
pub fn is_console_session_for_virtual_hid_quiet() -> bool {
    cached_console() == CONSOLE_HERE
}

enum Event {
    Changed,
    Stop,
}

/// Tells when another user is switched to, until it is dropped. A locked screen is not one.
pub struct SeatWatch(mpsc::Sender<Event>, Option<std::thread::JoinHandle<()>>);

impl SeatWatch {
    pub fn start(on_leave: impl Fn() + Send + 'static) -> Result<Self> {
        let (sender, events) = mpsc::channel();
        let subscribe = sender.clone();
        CONSOLE_CACHE.watches.fetch_add(1, Ordering::AcqRel);
        let thread = std::thread::Builder::new()
            .name("login-seat".into())
            .spawn(move || {
                struct WatchGuard;
                impl Drop for WatchGuard {
                    fn drop(&mut self) {
                        CONSOLE_CACHE.watches.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _guard = WatchGuard;
                let subscription = notifications::subscribe(subscribe);
                if subscription.is_none() {
                    tracing::warn!(
                        "console notifications unavailable, polling login state every 500 ms"
                    );
                }
                watch(
                    &events,
                    subscription.is_some(),
                    Duration::from_millis(500),
                    refresh_cache,
                    on_leave,
                );
            })
            .inspect_err(|_| {
                CONSOLE_CACHE.watches.fetch_sub(1, Ordering::AcqRel);
            })?;
        Ok(Self(sender, Some(thread)))
    }
}

/// Ten seconds of the 500 ms looks that [`SeatWatch::start`] takes.
const LOOKS_AFTER_CHANGE: u32 = 20;

fn watch(
    events: &mpsc::Receiver<Event>,
    subscribed: bool,
    every: Duration,
    login: impl Fn() -> Option<Login>,
    on_leave: impl Fn(),
) {
    let active = || login().is_some_and(|session| session.on_console);
    let mut was_active = active();
    // Console ownership and the WindowServer session dictionary can change in either
    // order, the latter late behind the switch animation or on a busy Mac. Look again
    // for a while after each notification, then sleep indefinitely.
    let mut looks = 0;
    loop {
        let event = if subscribed && looks == 0 {
            events
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            events.recv_timeout(every)
        };
        looks = match event {
            Ok(Event::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Ok(Event::Changed) => LOOKS_AFTER_CHANGE,
            Err(mpsc::RecvTimeoutError::Timeout) => looks.saturating_sub(1),
        };
        let now_active = active();
        if was_active && !now_active {
            on_leave();
        }
        was_active = now_active;
    }
}

impl Drop for SeatWatch {
    fn drop(&mut self) {
        let _ = self.0.send(Event::Stop);
        if let Some(thread) = self.1.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn each_switch_to_another_user_is_told_once() {
        const TICK: Duration = Duration::from_millis(5);
        let away = Arc::new(AtomicBool::new(false));
        let (told, left) = mpsc::channel();
        let reads = away.clone();
        let (stop, events) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            watch(
                &events,
                false,
                TICK,
                move || {
                    Some(Login {
                        on_console: !reads.load(Ordering::Acquire),
                        locked: false,
                    })
                },
                move || told.send(()).unwrap(),
            )
        });
        let watch = SeatWatch(stop, Some(worker));
        for _ in 0..2 {
            assert!(left.recv_timeout(TICK * 10).is_err());
            away.store(true, Ordering::Release);
            left.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(left.recv_timeout(TICK * 10).is_err());
            away.store(false, Ordering::Release);
        }
        drop(watch);
        assert_eq!(left.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn notifications_wake_an_idle_watch_and_confirm_a_late_session_change() {
        let (sender, events) = mpsc::channel();
        let (seen, reads) = mpsc::channel();
        let (left, exits) = mpsc::channel();
        let away = Arc::new(AtomicBool::new(false));
        let state = away.clone();
        let worker = std::thread::spawn(move || {
            watch(
                &events,
                true,
                Duration::from_millis(50),
                || {
                    let value = state.load(Ordering::Acquire);
                    seen.send(value).unwrap();
                    Some(Login {
                        on_console: !value,
                        locked: false,
                    })
                },
                || left.send(()).unwrap(),
            )
        });
        let _watch = SeatWatch(sender.clone(), Some(worker));
        let next = || reads.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(!next());
        assert!(reads.recv_timeout(Duration::from_millis(120)).is_err());
        sender.send(Event::Changed).unwrap();
        assert!(!next());
        away.store(true, Ordering::Release);
        assert!(next());
        exits.recv_timeout(Duration::from_secs(3)).unwrap();
        sender.send(Event::Changed).unwrap();
        assert!(next());
        assert!(next());
        assert!(exits.try_recv().is_err());
    }

    #[test]
    fn a_session_that_changes_long_after_its_notification_is_told_once() {
        // Six looks are three seconds of the real watch.
        const LATE: u32 = 6;
        let (sender, events) = mpsc::channel();
        let (seen, reads) = mpsc::channel();
        let (left, exits) = mpsc::channel();
        let count = std::cell::Cell::new(0);
        let worker = std::thread::spawn(move || {
            watch(
                &events,
                true,
                Duration::from_millis(5),
                || {
                    count.set(count.get() + 1);
                    seen.send(()).unwrap();
                    Some(Login {
                        on_console: count.get() <= 2 + LATE,
                        locked: false,
                    })
                },
                || left.send(()).unwrap(),
            )
        });
        let _watch = SeatWatch(sender.clone(), Some(worker));
        sender.send(Event::Changed).unwrap();
        // At the start, at the notification and for ten seconds after it. Then it sleeps.
        for _ in 0..2 + LOOKS_AFTER_CHANGE {
            reads.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        assert!(reads.recv_timeout(Duration::from_millis(120)).is_err());
        assert!(exits.try_recv().is_ok());
        assert!(exits.try_recv().is_err());
    }

    #[test]
    fn switching_to_the_login_window_ends_streams_once_but_locking_does_not() {
        let (sender, events) = mpsc::channel();
        let here = Some(Login {
            on_console: true,
            locked: false,
        });
        let locked = Some(Login {
            on_console: true,
            locked: true,
        });
        let away = Some(Login {
            on_console: false,
            locked: false,
        });
        let (send, states) = mpsc::channel();
        for state in [None, here, locked, None, away, here, away] {
            send.send(state).unwrap();
            sender.send(Event::Changed).unwrap();
        }
        send.send(away).unwrap();
        sender.send(Event::Stop).unwrap();
        let exits = std::cell::Cell::new(0);
        watch(
            &events,
            true,
            Duration::from_secs(5),
            || states.try_recv().unwrap(),
            || exits.set(exits.get() + 1),
        );
        assert_eq!(exits.get(), 2);
    }

    #[test]
    fn a_missing_session_record_is_none_and_releases_nothing() {
        assert!(Owned::new(std::ptr::null()).is_none());
    }

    #[test]
    fn stale_console_read_refreshes_asynchronously_without_blocking_caller() {
        static TEST_CACHE: ConsoleCache = ConsoleCache::new();
        static SLOW_FETCH_ENTERED: AtomicBool = AtomicBool::new(false);
        fn slow_moved_on() -> Option<Login> {
            SLOW_FETCH_ENTERED.store(true, Ordering::Release);
            std::thread::sleep(Duration::from_millis(60));
            Some(Login {
                on_console: false,
                locked: false,
            })
        }

        TEST_CACHE.store(Some(Login {
            on_console: true,
            locked: false,
        }));
        // Backdate the cached sample past `FRESH` so the next read triggers refresh.
        *TEST_CACHE.refreshed_at.lock().unwrap() =
            Some(Instant::now() - FRESH - Duration::from_millis(10));

        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        let value = TEST_CACHE.read(slow_moved_on, move |task| {
            let handle = std::thread::spawn(task);
            let _ = tx.send(handle);
        });
        assert_eq!(value, CONSOLE_HERE);
        assert!(
            started.elapsed() < Duration::from_millis(20),
            "console_moved_on must not wait for a slow WindowServer refresh: {:?}",
            started.elapsed()
        );

        let handle = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        handle.join().unwrap();
        assert!(SLOW_FETCH_ENTERED.load(Ordering::Acquire));
        assert_eq!(
            TEST_CACHE.read(slow_moved_on, |_| panic!(
                "fresh cache must not re-schedule"
            )),
            CONSOLE_AWAY
        );
    }

    #[test]
    fn watch_active_still_refreshes_stale_cache_when_notification_missed() {
        static TEST_CACHE: ConsoleCache = ConsoleCache::new();
        fn away() -> Option<Login> {
            Some(Login {
                on_console: false,
                locked: false,
            })
        }

        TEST_CACHE.store(Some(Login {
            on_console: true,
            locked: false,
        }));
        TEST_CACHE.watches.store(1, Ordering::Release);
        *TEST_CACHE.refreshed_at.lock().unwrap() = Some(Instant::now() - Duration::from_secs(60));

        let scheduled = Arc::new(AtomicBool::new(false));
        let flag = scheduled.clone();
        let _ = TEST_CACHE.read(away, move |task| {
            flag.store(true, Ordering::Release);
            task();
        });
        assert!(
            scheduled.load(Ordering::Acquire),
            "stale cache must refresh even while SeatWatch is subscribed"
        );
        assert_eq!(TEST_CACHE.state.load(Ordering::Acquire), CONSOLE_AWAY);
    }

    #[test]
    fn refreshing_flag_resets_if_async_refresh_panics() {
        static TEST_CACHE: ConsoleCache = ConsoleCache::new();
        fn panicking() -> Option<Login> {
            panic!("simulated seat fetch panic");
        }
        fn away() -> Option<Login> {
            Some(Login {
                on_console: false,
                locked: false,
            })
        }

        TEST_CACHE.store(Some(Login {
            on_console: true,
            locked: false,
        }));
        *TEST_CACHE.refreshed_at.lock().unwrap() = Some(Instant::now() - Duration::from_secs(5));

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = TEST_CACHE.read(panicking, |task| task());
        }));
        let scheduled = Arc::new(AtomicBool::new(false));
        let flag = scheduled.clone();
        let _ = TEST_CACHE.read(away, move |task| {
            flag.store(true, Ordering::Release);
            task();
        });
        assert!(
            scheduled.load(Ordering::Acquire),
            "refreshing flag must recover after a panic"
        );
        assert_eq!(TEST_CACHE.state.load(Ordering::Acquire), CONSOLE_AWAY);
    }

    #[test]
    fn stale_console_cache_refuses_click_after_500ms_and_with_watch_active() {
        static TEST_CACHE: ConsoleCache = ConsoleCache::new();
        fn away() -> Option<Login> {
            Some(Login {
                on_console: false,
                locked: false,
            })
        }

        TEST_CACHE.store(Some(Login {
            on_console: true,
            locked: false,
        }));
        TEST_CACHE.watches.store(1, Ordering::Release);
        *TEST_CACHE.refreshed_at.lock().unwrap() = Some(Instant::now() - Duration::from_secs(10));

        assert_eq!(
            TEST_CACHE.read_fresh(away),
            CONSOLE_AWAY,
            "discrete clicks/keys must refresh synchronously once the seat answer is >= 500 ms old"
        );
    }
}
