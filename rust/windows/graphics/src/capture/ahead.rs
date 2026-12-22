//! Which GPU devices were made before the stream they are for, and still exist: those of a launch
//! ([`super::prepared`]), of the encoder's rehearsal, and those a thread beside a stream still holds
//! ([`on_the_side`]). Windows hands out a stale adapter while
//! the process holds a device older than a display that arrives, so a launch that makes a display
//! waits here for them ([`wait_gone`]). A driver call cannot be interrupted, and one can take
//! seconds: 5.7 in a recorded rehearsal, 16.4 for Quick Sync's conversion (#257).

use std::{
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

struct Contents {
    issued: u64,
    /// Devices that exist or are being made.
    alive: Vec<Alive>,
}
struct Alive {
    id: u64,
    /// Somebody already waited for it in vain.
    given_up: bool,
    /// Held by a thread of [`on_the_side`].
    on_the_side: bool,
}
struct Ahead {
    contents: Mutex<Contents>,
    changed: Condvar,
}
static AHEAD: Ahead = Ahead::new();

/// Take one before making the device and drop it after the device.
#[must_use]
pub struct Early {
    of: &'static Ahead,
    id: u64,
}
impl Drop for Early {
    fn drop(&mut self) {
        self.of.lock().alive.retain(|device| device.id != self.id);
        self.of.changed.notify_all();
    }
}

/// How a wait for older devices ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waited {
    /// Zero when there was nothing to wait for.
    pub took: Duration,
    /// They still existed after the limit. No later wait is held up by the same ones.
    pub gave_up: bool,
}

impl Ahead {
    const fn new() -> Self {
        Self {
            contents: Mutex::new(Contents {
                issued: 0,
                alive: Vec::new(),
            }),
            changed: Condvar::new(),
        }
    }
    fn lock(&self) -> MutexGuard<'_, Contents> {
        self.contents.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn early(&'static self) -> Early {
        self.announce(false)
    }
    fn announce(&'static self, on_the_side: bool) -> Early {
        let mut contents = self.lock();
        contents.issued += 1;
        let id = contents.issued;
        contents.alive.push(Alive {
            id,
            given_up: false,
            on_the_side,
        });
        Early { of: self, id }
    }
    /// Whether a wait would wait: one that a launch gave up on does not count.
    fn any(&self) -> bool {
        self.lock().alive.iter().any(|device| !device.given_up)
    }
    fn on_the_side(
        &'static self,
        name: &str,
        work: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<()> {
        let early = self.announce(true);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                lower_current_thread();
                work();
                // What `work` held is gone with it.
                drop(early);
            })
            .map(drop)
    }
    fn wait_gone(&self, limit: Duration, stop: &dyn Fn() -> bool) -> Waited {
        self.wait(limit, stop, |_| true)
    }
    fn wait(
        &self,
        limit: Duration,
        stop: &dyn Fn() -> bool,
        for_it: impl Fn(&Alive) -> bool,
    ) -> Waited {
        let began = Instant::now();
        let mut waited = Waited {
            took: Duration::ZERO,
            gave_up: false,
        };
        loop {
            let mut contents = self.lock();
            if !contents.alive.iter().any(|d| for_it(d) && !d.given_up) {
                return waited;
            }
            if began.elapsed() >= limit {
                for device in contents.alive.iter_mut().filter(|d| for_it(d)) {
                    device.given_up = true;
                }
                waited.gave_up = true;
                return waited;
            }
            let step = limit
                .saturating_sub(began.elapsed())
                .min(Duration::from_millis(50));
            // `stop` takes locks of its own, so it is asked without this one.
            drop(
                self.changed
                    .wait_timeout(contents, step)
                    .unwrap_or_else(PoisonError::into_inner),
            );
            waited.took = began.elapsed();
            if stop() {
                return waited;
            }
        }
    }
}

/// Announces a device made before its stream.
pub fn early() -> Early {
    AHEAD.early()
}

/// Runs `work`, which owns a device of the running stream, on a thread of its own below normal
/// priority: it runs beside the game. The device counts as an older one until `work` is over. An
/// error means that there is no thread, and `work` is dropped.
pub fn on_the_side(name: &str, work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    AHEAD.on_the_side(name, work)
}

fn lower_current_thread() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: the pseudo handle of the current thread needs no closing, and the call takes no
    // pointers.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// Whether [`wait_gone`] has anything to wait for.
pub fn any() -> bool {
    AHEAD.any()
}

/// Waits until no device made ahead exists, up to `limit` or until `stop`. Without one it returns
/// at once.
pub fn wait_gone(limit: Duration, stop: &dyn Fn() -> bool) -> Waited {
    AHEAD.wait_gone(limit, stop)
}

/// [`wait_gone`] for the threads of [`on_the_side`] alone, for a capture that opens again on a new
/// device: they can still hold its old one. A launch of another client meanwhile has nothing to do
/// with it.
pub fn wait_side_gone(limit: Duration, stop: &dyn Fn() -> bool) -> Waited {
    AHEAD.wait(limit, stop, |device| device.on_the_side)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(30);
    const NOT_AT_ALL: Waited = Waited {
        took: Duration::ZERO,
        gave_up: false,
    };

    fn ahead() -> &'static Ahead {
        Box::leak(Box::new(Ahead::new()))
    }

    #[test]
    fn without_older_devices_a_launch_does_not_wait() {
        let ahead = ahead();
        assert_eq!(ahead.wait_gone(LONG, &|| false), NOT_AT_ALL);
        drop(ahead.early());
        assert_eq!(ahead.wait_gone(LONG, &|| false), NOT_AT_ALL);
    }

    #[test]
    fn a_launch_waits_until_the_last_older_device_is_gone() {
        let ahead = ahead();
        let (first, second) = (ahead.early(), ahead.early());
        let (waiting, waits) = std::sync::mpsc::channel();
        let launch =
            std::thread::spawn(move || ahead.wait_gone(LONG, &|| waiting.send(()).is_err()));
        waits.recv().expect("the launch waits");
        drop(first);
        waits.recv().expect("one is left");
        waits.recv().expect("one is left");
        assert!(!launch.is_finished());
        drop(second);
        let waited = launch.join().expect("the launch went on");
        assert!(waited.took > Duration::ZERO && !waited.gave_up);
    }

    #[test]
    fn a_thread_beside_the_stream_is_waited_for_until_its_device_is_gone() {
        /// Stands for the device: gone when dropped.
        struct Fake(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Fake {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        let ahead = ahead();
        let gone = std::sync::Arc::default();
        let device = Fake(std::sync::Arc::clone(&gone));
        let (go_on, slow) = std::sync::mpsc::channel::<()>();
        let work = move || {
            let _device = device;
            let _ = slow.recv();
        };
        ahead.on_the_side("slow-driver", work).unwrap();
        // Another client's launch is no reason for this stream's capture to wait.
        let launch = ahead.early();
        let side = |device: &Alive| device.on_the_side;
        let (waiting, waits) = std::sync::mpsc::channel();
        let reopen =
            std::thread::spawn(move || ahead.wait(LONG, &|| waiting.send(()).is_err(), side));
        waits.recv().expect("the capture waits");
        waits.recv().expect("the thread is still at it");
        assert!(ahead.any() && !gone.load(std::sync::atomic::Ordering::Acquire));
        drop(go_on);
        let waited = reopen.join().expect("the capture opened again");
        assert!(waited.took > Duration::ZERO && !waited.gave_up);
        assert!(gone.load(std::sync::atomic::Ordering::Acquire));
        assert!(ahead.any(), "the launch's own device is there still");
        drop(launch);
        assert!(!ahead.any());
    }

    #[test]
    fn a_driver_that_hangs_holds_up_one_launch_only_and_for_the_limit() {
        let ahead = ahead();
        let _stuck = ahead.early();
        assert!(ahead.any());
        let limit = Duration::from_millis(60);
        let waited = ahead.wait_gone(limit, &|| false);
        assert!(waited.gave_up && waited.took >= limit);
        assert_eq!(ahead.wait_gone(LONG, &|| false), NOT_AT_ALL);
        assert!(!ahead.any());
        // One made since then is waited for again.
        let _new = ahead.early();
        assert!(ahead.any());
        assert!(ahead.wait_gone(limit, &|| false).gave_up);
    }

    #[test]
    fn a_launch_that_is_stopped_waits_no_longer() {
        let ahead = ahead();
        let _older = ahead.early();
        let waited = ahead.wait_gone(LONG, &|| true);
        assert!(!waited.gave_up && waited.took < LONG);
    }
}
