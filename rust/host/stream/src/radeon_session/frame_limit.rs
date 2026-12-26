//! The NVIDIA driver's Max Frame Rate for the length of a stream, where RTSS is missing or did
//! not take the stream's cap (`butterpollo_win_io::limiter`, which says what is wanted).
//!
//! One thread of its own follows what the limiter wants, so neither the start nor the end of a
//! stream waits for the driver. It writes through the worker that owns the driver's settings
//! panel: the original is journaled before the write, the write is read back, and the original
//! goes back only while the setting still holds what the host wrote. The journal entry belongs to
//! [`SESSION`], which no device has.
//!
//! What the driver can and can't do:
//! - Whole frames a second up to 1023, so a fraction is rounded (`framegen::driver_cap`).
//! - The setting is the PC's, not one game's: it is there for every program on the NVIDIA card.
//!   A limit in a program's own driver profile wins over it, as everywhere in NVIDIA's settings.
//! - NVIDIA doesn't say whether a running game reads a changed limit. Players report that many
//!   need a restart, so the limit is set before the game starts, and stays set for [`LINGER`] when
//!   a stream only reconnects.
//! - V-Sync, Low Latency Mode and Smooth Motion stay as the user set them. With G-SYNC a limit at
//!   the stream's rate is far below the refresh of a virtual display, where it belongs.
//! - Reflex and the frames DLSS generates: the limit is the stream's full rate. Whether the driver
//!   counts the frames a game shows, as RTSS does, or only those it draws itself, none is halved.
//!   The base rate of Lossless Scaling is never set here.
//! - The driver says whether it stored the limit, not whether a game keeps to it.
//!
//! Two rare cases are left as they are:
//! - Two hosts that stream at once from profiles of their own have a journal each but share the
//!   driver's one setting. The second finds the first one's limit and takes it for the user's.
//! - Resetting the display memory during a stream also drops the entry that keeps the crash watcher
//!   there for this limit. If the host then dies, the limit goes back at the next host's start.
use super::{Inner, WorkerRef, locked};
use butterpollo_media_policy::framegen::driver_cap::Standing;
use butterpollo_win_graphics::radeon::{Change, RestoreReport, model::Value};
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// The journal's session id of the stream's frame limit.
pub use butterpollo_win_graphics::nvidia_settings::{
    FRAME_LIMIT as SETTING, FRAME_LIMIT_SESSION as SESSION,
};

/// How long the limit stays after the last stream that wanted it: a device that reconnects, or
/// changes its rate, leaves the driver alone.
const LINGER: Duration = Duration::from_secs(2);
/// When a refused write is tried again: another program may have the settings open.
const RETRIES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
/// How often a restore that failed is tried again, beside the worker's own retries.
const RESTORE_AGAIN: Duration = Duration::from_secs(60);
/// How long the worker may take to read the settings.
const READ_WAIT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy)]
pub(super) struct Timing {
    linger: Duration,
    retries: [Duration; 2],
    restore_again: Duration,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            linger: LINGER,
            retries: RETRIES,
            restore_again: RESTORE_AGAIN,
        }
    }
}

/// A limit that was asked for, and what became of it.
pub type Report = Option<(u32, Standing)>;

/// Where the thread asks and answers.
pub struct Limiter {
    /// The limit the driver should hold now.
    pub wanted: Box<dyn Fn() -> Option<u32> + Send>,
    /// What became of the limit asked for. `None`: the driver has the user's own back.
    pub report: Box<dyn Fn(Report) + Send>,
    /// Tells the crash watcher that the driver's settings are the host's until it says otherwise.
    pub watch: Box<dyn Fn(bool) -> anyhow::Result<()> + Send>,
}

#[derive(Default)]
struct Asked {
    /// Counts the calls of [`FrameLimit::look`].
    looks: u64,
    /// A setting a device had chosen went back: what stood in the way may be gone.
    again: bool,
    stop: bool,
    stopped: bool,
}
#[derive(Default)]
struct Signal {
    asked: Mutex<Asked>,
    told: Condvar,
}

/// The thread that holds the driver's limit, seen from the rest of the host.
#[derive(Clone, Default)]
pub struct FrameLimit(Arc<Signal>);
impl FrameLimit {
    fn tell(&self, change: impl FnOnce(&mut Asked)) {
        change(&mut locked(&self.0.asked));
        self.0.told.notify_all();
    }
    /// What the limiter wants may have changed. Only wakes the thread.
    #[cfg(any(windows, test))]
    pub fn look(&self) {
        self.tell(|asked| asked.looks += 1);
    }
    /// A driver setting of a device went back.
    pub(super) fn look_again(&self) {
        self.tell(|asked| {
            asked.looks += 1;
            asked.again = true;
        });
    }
    /// Puts the user's limit back and ends the thread, waiting at most `wait`.
    pub(super) fn stop(&self, wait: Duration) {
        self.tell(|asked| asked.stop = true);
        let asked = locked(&self.0.asked);
        let (asked, _) = self
            .0
            .told
            .wait_timeout_while(asked, wait, |asked| !asked.stopped)
            .unwrap_or_else(PoisonError::into_inner);
        if !asked.stopped {
            tracing::error!(
                wait_seconds = wait.as_secs(),
                "the NVIDIA driver's frame limit was still being put back at shutdown; it stays journaled and the crash watcher or the next host start puts it back"
            );
        }
    }
    /// Waits for the next look, or until `until`. True when the thread should end.
    fn wait(&self, seen: &mut u64, again: &mut bool, until: Option<Instant>) -> bool {
        let mut asked = locked(&self.0.asked);
        while !asked.stop && asked.looks == *seen {
            let left = until.map(|at| at.saturating_duration_since(Instant::now()));
            asked = match left {
                Some(left) if left.is_zero() => break,
                Some(left) => {
                    let waited = self.0.told.wait_timeout(asked, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => {
                    let waited = self.0.told.wait(asked);
                    waited.unwrap_or_else(PoisonError::into_inner)
                }
            };
        }
        *seen = asked.looks;
        *again |= std::mem::take(&mut asked.again);
        asked.stop
    }
}

impl Inner {
    /// Follows the limiter from now on. Once per host, and only where the driver is NVIDIA's.
    pub fn follow_frame_limit(&self, limiter: Limiter) {
        self.follow_with(limiter, Timing::default());
    }
    pub(super) fn follow_with(&self, limiter: Limiter, timing: Timing) {
        let Some(worker) = self.worker.get().cloned() else {
            return;
        };
        let signal = FrameLimit::default();
        if self.frame_limit.set(signal.clone()).is_err() {
            return;
        }
        let thread = Follower {
            worker,
            limiter,
            timing,
            wrote: false,
        };
        let theirs = signal.clone();
        let spawned = std::thread::Builder::new()
            .name("driver-frame-limit".into())
            .spawn(move || {
                thread.run(&theirs);
                theirs.tell(|asked| asked.stopped = true);
            });
        if let Err(error) = spawned {
            signal.tell(|asked| asked.stopped = true);
            tracing::error!(%error, "the thread for the NVIDIA driver's frame limit could not start; without RTSS games run unlimited");
        }
    }
    pub(super) fn stop_frame_limit(&self, wait: Duration) {
        if let Some(limit) = self.frame_limit.get() {
            limit.stop(wait);
        }
    }
}

struct Follower {
    worker: WorkerRef,
    limiter: Limiter,
    timing: Timing,
    /// Whether the driver may hold a limit of ours.
    wrote: bool,
}

impl Follower {
    fn run(mut self, signal: &FrameLimit) {
        // What was last done about which limit, and how often it was refused.
        let (mut done, mut refused) = (None, 0);
        let (mut seen, mut again) = (0, false);
        let mut until = None;
        // When the limit nobody wants any more goes back.
        let mut leave: Option<Instant> = None;
        loop {
            let stop = signal.wait(&mut seen, &mut again, until.take());
            if stop {
                self.release();
                return;
            }
            let Some(fps) = (self.limiter.wanted)() else {
                (done, refused) = (None, 0);
                if !self.wrote {
                    (self.limiter.report)(None);
                    continue;
                }
                let now = Instant::now();
                let at = *leave.get_or_insert(now + self.timing.linger);
                if now < at {
                    until = Some(at);
                } else if !self.release() {
                    let next = now + self.timing.restore_again;
                    (leave, until) = (Some(next), Some(next));
                }
                continue;
            };
            leave = None;
            let changed = std::mem::take(&mut again) || done != Some(fps);
            if changed {
                refused = 0;
            } else if refused == 0 {
                continue;
            }
            done = Some(fps);
            let standing = self.hold(fps).unwrap_or_else(Standing::Failed);
            if let Standing::Failed(error) = &standing {
                let next = self.timing.retries.get(refused).copied();
                refused = if next.is_some() { refused + 1 } else { 0 };
                until = next.map(|wait| Instant::now() + wait);
                tracing::warn!(fps, %error, retry = next.is_some(), "the NVIDIA driver did not take the stream's frame limit; games run unlimited");
            } else {
                refused = 0;
            }
            (self.limiter.report)(Some((fps, standing)));
        }
    }

    /// Lets the driver hold games to `fps`, unless a limit that isn't the host's stands there.
    fn hold(&mut self, fps: u32) -> Result<Standing, String> {
        let panel = self
            .worker
            .panel(None, READ_WAIT)
            .map_err(|error| format!("the NVIDIA driver's settings could not be read: {error}"))?
            .ok_or("this PC has no NVIDIA graphics card")?;
        let setting = panel.settings.iter().find(|setting| setting.id == SETTING);
        let Some(&Value::Int(now)) = setting.and_then(|setting| setting.value.as_ref()) else {
            return Err("the NVIDIA driver lists no Max Frame Rate".into());
        };
        let own = |now: i64| Standing::Holds {
            fps: u32::try_from(now).unwrap_or(0),
            own: true,
        };
        match panel.pending.iter().find(|entry| entry.id == SETTING) {
            // A device chose a limit in its menu or in the game's profile, or somebody changed
            // ours on the PC. Either is a choice, no limit included.
            Some(entry) if entry.session != SESSION || !entry.holds(&Value::Int(now)) => {
                tracing::info!(
                    now,
                    wanted = fps,
                    "a frame limit chosen in the NVIDIA driver's settings stays"
                );
                return Ok(own(now));
            }
            Some(_) => {}
            None if (1..=i64::from(fps)).contains(&now) => {
                tracing::info!(
                    now,
                    wanted = fps,
                    "the user's own frame limit in the NVIDIA driver stays"
                );
                return Ok(own(now));
            }
            None => {}
        }
        // The crash watcher first: from the write on, somebody has to put the limit back.
        if !self.wrote {
            (self.limiter.watch)(true)
                .map_err(|error| format!("the change could not be noted for a crash: {error:#}"))?;
            self.wrote = true;
        }
        let change = Change {
            id: SETTING.into(),
            value: Value::Int(i64::from(fps)),
        };
        self.worker
            .apply(SESSION, panel.gpu.id, vec![change])
            .map_err(|error| error.to_string())?;
        tracing::info!(
            fps,
            "the NVIDIA driver's frame limit is set to the stream's rate"
        );
        Ok(Standing::Holds { fps, own: false })
    }

    /// Puts the user's limit back. False while it could not: it stays journaled.
    fn release(&mut self) -> bool {
        if self.wrote {
            let restored = self.worker.restore_session(SESSION);
            if !restored.as_ref().is_ok_and(RestoreReport::is_clean) {
                // The worker logged which setting and why.
                return false;
            }
            self.wrote = false;
            if let Err(error) = (self.limiter.watch)(false) {
                tracing::warn!(error = %format!("{error:#}"), "the crash watcher still looks after the NVIDIA driver's frame limit");
            }
            tracing::info!("the NVIDIA driver has the user's frame limit back");
        }
        (self.limiter.report)(None);
        true
    }
}

/// Follows the limiter with the real one.
#[cfg(windows)]
pub fn follow(h: &crate::state::Shared) {
    use butterpollo_win_graphics::radeon::Driver;
    use butterpollo_win_io::limiter;
    if h.radeon.driver() != Driver::Nvidia {
        // An earlier host may have controlled NVIDIA's driver and left its limit there. Where this
        // one does, its worker puts it back. Nobody waits for the driver, which may hang.
        let directory = h.directory.clone();
        let spawned = std::thread::Builder::new()
            .name("frame-limit-recovery".into())
            .spawn(move || {
                let recovered =
                    butterpollo_win_graphics::nvidia_settings::recover_frame_limit(&directory);
                if let Err(error) = recovered {
                    tracing::warn!(error = %format!("{error:#}"), "a frame limit an earlier run left in the NVIDIA driver could not be put back; it stays journaled for the next start");
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "the thread for a frame limit left in the NVIDIA driver could not start");
        }
        return;
    }
    let host = Arc::downgrade(h);
    let report = move |report: Report| {
        match report {
            Some((fps, standing)) => limiter::report_driver(fps, standing),
            None => limiter::driver_released(),
        }
        if let Some(h) = host.upgrade() {
            crate::runtime::refresh_limiter_warnings(&h);
        }
    };
    h.radeon.follow_frame_limit(Limiter {
        wanted: Box::new(limiter::driver_wanted),
        report: Box::new(report),
        watch: Box::new(butterpollo_win_display::display_recovery::driver_limit),
    });
    let Some(signal) = h.radeon.frame_limit.get().cloned() else {
        return;
    };
    let host = Arc::downgrade(h);
    limiter::set_driver(limiter::Driver {
        // A graphics card that answers nothing would keep the worker, and the game's start.
        usable: Box::new(move || host.upgrade().is_some_and(|h| !h.cards.answers_nothing())),
        changed: Box::new(move || signal.look()),
    });
}

#[cfg(test)]
mod tests;
