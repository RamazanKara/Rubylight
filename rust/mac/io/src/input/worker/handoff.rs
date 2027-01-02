//! Orders guest releases before admitting the next holder's input across
//! macOS desktop input workers without blocking the ENet control thread.

use super::*;
use std::cell::RefCell;
use std::sync::{Condvar, Mutex, PoisonError};

pub(super) struct Release {
    deadline: Instant,
    done: Mutex<bool>,
    wake: Condvar,
}

/// Ensures waiting peers wake immediately even if a worker panics or drops
/// before executing its handoff release.
pub(super) struct ReleaseGuard(Arc<Release>);

impl ReleaseGuard {
    pub(super) fn finish(self) {
        self.0.finish();
    }
}

impl Drop for ReleaseGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

#[derive(Default)]
struct Transfers {
    generation: u64,
    waiting: Vec<Weak<Release>>,
}

thread_local! {
    static TRANSFERS: RefCell<Transfers> = RefCell::default();
}

impl Release {
    fn register() -> Arc<Self> {
        let release = Arc::new(Self {
            deadline: Instant::now() + Duration::from_millis(100),
            done: Mutex::new(false),
            wake: Condvar::new(),
        });
        TRANSFERS.with_borrow_mut(|list| {
            list.generation = list.generation.wrapping_add(1);
            list.waiting.retain(|entry| entry.strong_count() > 0);
            list.waiting.push(Arc::downgrade(&release));
        });
        release
    }

    fn finish(&self) {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    pub(super) fn wait(&self) -> bool {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let (done, _) = self
            .wake
            .wait_timeout_while(
                self.done.lock().unwrap_or_else(PoisonError::into_inner),
                left,
                |done| !*done,
            )
            .unwrap_or_else(PoisonError::into_inner);
        *done
    }
}

impl Desktop {
    pub(super) fn follow_transfers(&mut self) {
        TRANSFERS.with_borrow(|list| {
            if self.generation == list.generation {
                return;
            }
            self.generation = list.generation;
            let Some(queue) = self.queue.upgrade() else {
                return;
            };
            for release in list.waiting.iter().filter_map(Weak::upgrade) {
                queue.push(Work::WaitRelease(release));
            }
        });
    }
}

impl Injector {
    /// Revoke pending desktop input before releasing held controls. Shared
    /// keyboard state survives a pointer-only transfer.
    pub fn release_for_handoff(&mut self, keyboard: bool) {
        let release = if keyboard {
            Self::release_keyboard_mouse
        } else {
            Self::release_mouse
        };
        let Some(worker) = &self.desktop else {
            release(self);
            return;
        };
        worker.gate.revoke(keyboard);
        self.hand_over(keyboard);
    }

    /// Drops what this worker still has queued and lets the next holder wait for its releases.
    pub(in crate::input) fn hand_over(&self, keyboard: bool) {
        let Some(worker) = &self.desktop else {
            return;
        };
        let Some(queue) = worker.queue.upgrade() else {
            return;
        };
        let notice = ReleaseGuard(Release::register());
        queue.revoke(keyboard, Some(notice));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_release_has_one_deadline_for_all_waiters() {
        let release = Release {
            deadline: Instant::now(),
            done: Mutex::new(false),
            wake: Condvar::new(),
        };
        assert!(!release.wait());
        release.finish();
        assert!(release.wait());
    }

    #[test]
    fn dropped_handoff_release_wakes_waiter_immediately() {
        let release = Arc::new(Release {
            deadline: Instant::now() + Duration::from_millis(100),
            done: Mutex::new(false),
            wake: Condvar::new(),
        });
        let guard = ReleaseGuard(release.clone());
        let waiter = std::thread::spawn(move || {
            let started = Instant::now();
            let finished = release.wait();
            (finished, started.elapsed())
        });
        std::thread::sleep(Duration::from_millis(5));
        drop(guard);
        let (finished, elapsed) = waiter.join().unwrap();
        assert!(finished);
        assert!(
            elapsed < Duration::from_millis(50),
            "dropped ReleaseGuard must wake waiter immediately instead of timing out: {elapsed:?}"
        );
    }
}
