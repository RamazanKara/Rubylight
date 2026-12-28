//! A stream that gives way to its own successor. A PC can be set to quit the game when everyone
//! leaves, so a reconnect that nobody asked for must not leave: the old stream stays open until the
//! PC has answered the new one's request, which takes its place there (Rubylight 8.0.2 and later).
//! It ends before the new stream opens a decoder or a sound device.

use super::{Session, Teardown, spawn_background_checked};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The longest an old stream waits for a request that is never made or never answered, as when the
/// PC is out of reach.
const LONGEST: Duration = Duration::from_secs(20);

/// Keeps the old stream open until [`HandOver::release`].
#[derive(Clone, Debug, Default)]
pub struct HandOver(Arc<(Mutex<bool>, Condvar)>);

impl HandOver {
    fn released(&self) -> MutexGuard<'_, bool> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The PC has answered, or nobody will ask it: the old stream ends now.
    pub fn release(&self) {
        *self.released() = true;
        self.0.1.notify_all();
    }

    pub(super) fn wait(&self, longest: Duration) {
        let waited = self
            .0
            .1
            .wait_timeout_while(self.released(), longest, |released| !*released);
        drop(waited);
    }

    /// Stops `session` on a thread of its own once it is released, or after [`LONGEST`].
    pub(super) fn reap(self, session: Session) -> Teardown {
        self.then(LONGEST, move || session.stop_checked())
    }

    fn then(self, longest: Duration, stop: impl FnOnce() -> bool + Send + 'static) -> Teardown {
        spawn_background_checked(move || {
            self.wait(longest);
            stop()
        })
    }
}

/// The old streams that a start takes over from, with what lets them go.
#[derive(Default)]
pub struct Previous(Mutex<Option<(HandOver, Vec<Teardown>)>>);

impl Previous {
    pub fn keep(&self, hand_over: HandOver, streams: Vec<Teardown>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((hand_over, streams));
    }

    /// Lets them go. Only the first call returns them, to be waited for.
    pub fn end(&self) -> Option<Vec<Teardown>> {
        let (hand_over, streams) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        hand_over.release();
        Some(streams)
    }
}

impl Drop for Previous {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    fn old_stream(hand_over: &HandOver, longest: Duration) -> (Arc<AtomicBool>, Teardown) {
        let ended = Arc::new(AtomicBool::new(false));
        let ends = ended.clone();
        let teardown = hand_over.clone().then(longest, move || {
            ends.store(true, Ordering::Release);
            true
        });
        (ended, teardown)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    #[test]
    fn the_old_stream_stays_open_until_the_pc_answered() {
        let hand_over = HandOver::default();
        let (ended, teardown) = old_stream(&hand_over, Duration::from_secs(60));
        let previous = Previous::default();
        previous.keep(hand_over, vec![teardown]);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!ended.load(Ordering::Acquire), "the PC still sees a stream");
        let mut streams = previous.end().expect("the old stream");
        assert!(streams[0].join_until(soon()));
        assert!(ended.load(Ordering::Acquire));
        assert!(previous.end().is_none(), "waited for once");
    }

    #[test]
    fn a_start_that_never_asks_lets_the_old_stream_go() {
        let hand_over = HandOver::default();
        let (ended, mut teardown) = old_stream(&hand_over, Duration::from_secs(60));
        let previous = Previous::default();
        previous.keep(hand_over, Vec::new());
        drop(previous);
        assert!(teardown.join_until(soon()));
        assert!(ended.load(Ordering::Acquire));
        // Nobody holds it at all: it ends by itself.
        let (ended, mut teardown) = old_stream(&HandOver::default(), Duration::from_millis(20));
        assert!(teardown.join_until(soon()));
        assert!(ended.load(Ordering::Acquire));
    }
}
