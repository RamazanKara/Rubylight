//! Check the exact original Windows playback inventory off the control pipe.
//! A stalled scan cannot extend the previous observation. Endpoint and volume
//! notifications invalidate the shared watch independently of this thread.
use super::{ComGuard, PinCore, PinRefusal, Retired, Snapshot, read_snapshot};
use anyhow::{Context, Result, ensure};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, RecvTimeoutError},
};
use std::time::{Duration, Instant};

const READBACK_AGE: Duration = Duration::from_millis(100);
/// From the start of one look to the start of the next. One takes about 35 ms, so its
/// result is there before the one before it is too old.
const RESCAN: Duration = Duration::from_millis(60);
/// A slow PC gets this much rest between two looks.
const REST: Duration = Duration::from_millis(10);
const WAIT_LIMIT: Duration = Duration::from_millis(250);

pub(super) struct Monitor {
    progress: Arc<Progress>,
    // Disconnect before dropping the handle. A stuck OS call must not hold
    // up session teardown. The scanner owns no endpoint or connection.
    _lifetime: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

struct Progress {
    events: Arc<AtomicU64>,
    latest: Mutex<Option<Instant>>,
    changed: Condvar,
}

impl Progress {
    fn record(&self, now: Instant) -> Result<()> {
        let mut latest = self.latest.lock().map_err(|_| PinRefusal::Watch)?;
        ensure!(
            self.events.load(Ordering::SeqCst) == 0,
            PinRefusal::Notification
        );
        *latest = Some(now);
        self.changed.notify_all();
        Ok(())
    }

    fn retire(&self, cause: Retired) {
        cause.set(&self.events);
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.changed.notify_all();
    }

    fn fresh(&self, now: impl Fn() -> Instant, wait: Duration) -> Result<()> {
        let latest = self.latest.lock().map_err(|_| PinRefusal::Watch)?;
        let current = |at: Option<Instant>| {
            at.and_then(|at| now().checked_duration_since(at))
                .is_some_and(|age| age < READBACK_AGE)
        };
        let (latest, _) = self
            .changed
            .wait_timeout_while(latest, wait, |last| {
                self.events.load(Ordering::SeqCst) == 0 && !current(*last)
            })
            .map_err(|_| PinRefusal::Watch)?;
        ensure!(
            current(*latest) && self.events.load(Ordering::SeqCst) == 0,
            PinRefusal::Watch
        );
        Ok(())
    }
}

/// One look at every playback and recording device, compared with the original.
///
/// The original was read twice in a row, so it shows no half-made change. A
/// later look has to equal it in full. A second one right behind it would only
/// be compared with the same original, which the next look does anyway.
fn look(
    original: &mut PinCore,
    events: &AtomicU64,
    read: impl FnOnce() -> Result<Snapshot>,
) -> Result<()> {
    ensure!(
        events.load(Ordering::SeqCst) == original.events,
        PinRefusal::Notification
    );
    let snapshot = read().context(PinRefusal::Inventory)?;
    original.verify(&snapshot, events.load(Ordering::SeqCst))
}

/// How long to rest after a look that took `spent`.
fn rest(spent: Duration) -> Duration {
    RESCAN.saturating_sub(spent).max(REST)
}

struct Retire(Arc<Progress>);

impl Drop for Retire {
    fn drop(&mut self) {
        self.0.retire(Retired::Other);
    }
}

impl Monitor {
    pub(super) fn start(mut original: PinCore, events: Arc<AtomicU64>) -> Result<Self> {
        let progress = Arc::new(Progress {
            events,
            latest: Mutex::new(None),
            changed: Condvar::new(),
        });
        let (lifetime, stop) = mpsc::channel();
        let running = progress.clone();
        let thread = std::thread::Builder::new()
            .name("work-playback-check".into())
            .spawn(move || {
                let retire = Retire(running);
                let state = &retire.0;
                let mut scan = || -> Result<()> {
                    // This apartment gets a data-only copy of the original
                    // pin. Never move a COM interface across apartments.
                    let _com = ComGuard::new()?;
                    loop {
                        let started = Instant::now();
                        look(&mut original, &state.events, read_snapshot)?;
                        state.record(started)?;
                        if !matches!(
                            stop.recv_timeout(rest(started.elapsed())),
                            Err(RecvTimeoutError::Timeout)
                        ) {
                            break;
                        }
                    }
                    Ok(())
                };
                if scan().is_err() {
                    tracing::warn!("Work playback inventory retired");
                }
            })?;
        let monitor = Self {
            progress,
            _lifetime: lifetime,
            thread,
        };
        monitor.check()?;
        Ok(monitor)
    }

    pub(super) fn check(&self) -> Result<()> {
        let result = self.progress.fresh(Instant::now, WAIT_LIMIT);
        let over = self.thread.is_finished();
        if result.is_err() || over {
            self.progress
                .retire(if over { Retired::Other } else { Retired::Late });
            return Err(PinRefusal::Watch.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::valid_snapshot;
    use super::*;

    #[test]
    fn one_look_at_the_devices_renews_the_check_and_any_difference_ends_it() {
        let original = || PinCore::playback(valid_snapshot(), 0).unwrap();
        let events = AtomicU64::new(0);
        let mut pin = original();
        let mut reads = 0;
        for _ in 0..3 {
            look(&mut pin, &events, || {
                reads += 1;
                Ok(valid_snapshot())
            })
            .unwrap();
        }
        assert_eq!(reads, 3, "reading every device costs about 35 ms");

        // A device that changed stays a refusal, also after it changed back.
        let mut changed = valid_snapshot();
        changed.capture.endpoints[0].name.push('x');
        assert!(look(&mut pin, &events, || Ok(changed)).is_err());
        assert!(look(&mut pin, &events, || Ok(valid_snapshot())).is_err());

        // So does a change that Windows reports while the devices are read.
        let mut pin = original();
        let during = look(&mut pin, &events, || {
            events.store(1, Ordering::SeqCst);
            Ok(valid_snapshot())
        });
        assert!(during.is_err());
        assert!(look(&mut original(), &events, || panic!("reported before")).is_err());
    }

    #[test]
    fn the_next_look_is_done_before_the_last_one_is_too_old() {
        for spent in [0, 20, 35, 39].map(Duration::from_millis) {
            assert!(spent + rest(spent) + spent < READBACK_AGE, "{spent:?}");
        }
        assert_eq!(rest(Duration::from_millis(200)), REST);
    }

    fn pending() -> Arc<Progress> {
        Arc::new(Progress {
            events: Arc::new(AtomicU64::new(0)),
            latest: Mutex::new(None),
            changed: Condvar::new(),
        })
    }

    #[test]
    fn only_a_new_scan_can_renew_a_playback_inventory() {
        let p = pending();
        let now = Instant::now();
        assert!(p.fresh(|| now, Duration::ZERO).is_err());
        p.record(now).unwrap();
        for n in [0, 40, 99] {
            p.fresh(|| now + Duration::from_millis(n), Duration::ZERO)
                .unwrap();
        }
        assert!(p.fresh(|| now + READBACK_AGE, Duration::ZERO).is_err());
        p.record(now + READBACK_AGE).unwrap();
        p.fresh(|| now + READBACK_AGE, Duration::ZERO).unwrap();
        p.events.store(1, Ordering::SeqCst);
        assert!(p.fresh(|| now + READBACK_AGE, Duration::ZERO).is_err());
        assert!(p.record(Instant::now()).is_err());
    }

    /// A PC too busy to look in time has changed nothing, and the log says which it was.
    #[test]
    fn a_look_that_is_late_is_told_apart_from_a_change() {
        for over in [false, true] {
            let progress = pending();
            let (lifetime, stop) = mpsc::channel::<()>();
            let monitor = Monitor {
                progress: progress.clone(),
                thread: std::thread::spawn(move || {
                    if !over {
                        let _ = stop.recv();
                    }
                }),
                _lifetime: lifetime,
            };
            while over && !monitor.thread.is_finished() {
                std::thread::yield_now();
            }
            assert!(monitor.check().is_err());
            let cause = Retired::of(progress.events.load(Ordering::SeqCst));
            assert_eq!(cause, if over { Retired::Other } else { Retired::Late });
        }
    }

    #[test]
    fn exiting_scanner_permanently_retires_even_fresh_playback() {
        let p = pending();
        let now = Instant::now();
        p.record(now).unwrap();
        drop(Retire(p.clone()));
        assert!(p.fresh(|| now, Duration::ZERO).is_err());
        assert!(p.record(now).is_err());
    }
}
