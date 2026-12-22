//! Keeps a device's display for a while after its connection was lost.
//!
//! Nightjar tries to come back for up to a minute after a dropout. Without this the display went
//! [`Config::dd_config_revert_delay`] after the loss, in the middle of that, and a game that does
//! not survive losing its monitor closed. Only a lost control connection counts: a device that
//! leaves says so. The wait is over at once when somebody uses the PC itself, who must not sit
//! before dark monitors, when Windows locks or slept, and when another device takes over.
//!
//! The control loop only marks the display ([`Host::note_lost_connection`]). Housekeeping asks
//! Windows and ends the wait ([`Host::follow_lost_connections`]), before it looks which displays
//! have run out.

use super::*;
use butterpollo_config::config::LOST_CONNECTION_HOLD;
use butterpollo_session::{session::Role, state::device_uuid};
use std::sync::atomic::{AtomicBool, Ordering};

/// On a display: whether its device's connection was lost, and since when.
#[derive(Default)]
pub(crate) struct Loss(Mutex<LossState>);

#[derive(Default)]
struct LossState {
    lost_at: Option<Instant>,
    /// The log said that the display is kept.
    told: bool,
    /// How long the PC had slept when the stream started. A connection that ended because the PC
    /// slept was not lost.
    slept: Option<Duration>,
}

impl Loss {
    /// A stream runs on the display.
    pub(crate) fn streams(&self, slept: Option<Duration>) {
        *locked(&self.0) = LossState {
            slept,
            ..Default::default()
        };
    }
    /// Whether the display waits for its device to come back.
    pub(crate) fn waits(&self) -> bool {
        locked(&self.0).lost_at.is_some()
    }
    pub(crate) fn mark(&self, now: Instant) {
        let mut state = locked(&self.0);
        state.lost_at = Some(now);
        state.told = false;
    }
    /// Ends the wait: whether there was one, and whether the log knows of it.
    fn end(&self) -> Option<bool> {
        let mut state = locked(&self.0);
        state.lost_at.take().map(|_| state.told)
    }
    /// Why the wait ends for this display alone.
    fn over(&self, now: Instant, slept: Option<Duration>) -> Option<&'static str> {
        /// The two clocks are read one after the other.
        const CLOCK_SLACK: Duration = Duration::from_secs(1);
        let state = locked(&self.0);
        let lost_at = state.lost_at?;
        let (Some(before), Some(slept)) = (state.slept, slept) else {
            return Some("Windows does not say whether the PC slept");
        };
        if slept.saturating_sub(before) > CLOCK_SLACK {
            Some("the PC slept")
        } else if now.saturating_duration_since(lost_at) >= LOST_CONNECTION_HOLD {
            Some("the device did not come back")
        } else {
            None
        }
    }
    /// Whether the log has yet to say that the display is kept; it does once.
    fn tell(&self) -> bool {
        let mut state = locked(&self.0);
        state.lost_at.is_some() && !std::mem::replace(&mut state.told, true)
    }
}

/// What the wait has to know about the PC, so that tests need no Windows session.
pub(crate) trait Pc: Send + Sync {
    /// Whether somebody has to sign in at the PC, None when Windows does not say.
    fn locked(&self) -> Option<bool>;
    /// How long the PC has slept since it started.
    fn slept(&self) -> Option<Duration>;
    /// Sets `used` when somebody uses the PC's own keyboard, mouse, touch screen or pen, until
    /// the returned watch is dropped.
    fn watch(&self, used: Arc<AtomicBool>) -> Result<Box<dyn Watching>>;
}
pub(crate) trait Watching: Send {
    /// Whether it would notice somebody now.
    fn sees(&self) -> bool;
}

struct Windows;
impl Pc for Windows {
    fn locked(&self) -> Option<bool> {
        butterpollo_win_io::process::session_locked()
            .inspect_err(|error| tracing::debug!("the lock state could not be read: {error:#}"))
            .ok()
    }
    fn slept(&self) -> Option<Duration> {
        butterpollo_win_io::wake::slept_ms()
            .ok()
            .map(Duration::from_millis)
    }
    fn watch(&self, used: Arc<AtomicBool>) -> Result<Box<dyn Watching>> {
        let watch = butterpollo_win_io::local_input::watch_anyone(move || {
            used.store(true, Ordering::Release);
        })?;
        Ok(Box::new(watch))
    }
}
impl Watching for butterpollo_win_io::local_input::RawInputSubscription {
    fn sees(&self) -> bool {
        self.is_healthy()
    }
}

/// The host's side: who watches the PC while a display waits.
pub struct LostConnections {
    pc: Mutex<Arc<dyn Pc>>,
    watch: Mutex<Option<Watch>>,
}
struct Watch {
    used: Arc<AtomicBool>,
    watching: Box<dyn Watching>,
}
impl Default for LostConnections {
    fn default() -> Self {
        Self {
            pc: Mutex::new(Arc::new(Windows)),
            watch: Mutex::new(None),
        }
    }
}
impl LostConnections {
    fn pc(&self) -> Arc<dyn Pc> {
        locked(&self.pc).clone()
    }
    /// How long the PC has slept, for [`Loss::streams`].
    pub(crate) fn slept(&self) -> Option<Duration> {
        self.pc().slept()
    }
    #[cfg(test)]
    pub(crate) fn use_pc(&self, pc: Arc<dyn Pc>) {
        *locked(&self.pc) = pc;
    }
    /// Whether the PC's keyboard and mouse are still watched. A display that went another way than
    /// by its wait's end leaves that to the next housekeeping.
    pub(crate) fn watching(&self) -> bool {
        locked(&self.watch).is_some()
    }
    /// Why no display waits any longer, whatever its device does.
    fn over(&self, pc: &dyn Pc) -> Option<&'static str> {
        match pc.locked() {
            Some(false) => {}
            Some(true) => return Some("Windows is locked"),
            None => return Some("Windows does not say whether it is locked"),
        }
        let mut watch = locked(&self.watch);
        if watch.is_none() {
            let used = Arc::new(AtomicBool::new(false));
            match pc.watch(used.clone()) {
                Ok(watching) => *watch = Some(Watch { used, watching }),
                Err(error) => {
                    tracing::warn!("the PC's own keyboard and mouse cannot be watched: {error:#}");
                    return Some("nobody would notice someone at the PC");
                }
            }
        }
        let watch = watch.as_ref()?;
        if watch.used.load(Ordering::Acquire) {
            Some("somebody uses the PC")
        } else if !watch.watching.sees() {
            Some("nobody would notice someone at the PC")
        } else {
            None
        }
    }
}

impl Host {
    /// The control connection of `launch`'s stream was lost: its display waits for the device,
    /// unless a setting of the user's says how long displays stay. Quick, and asks Windows
    /// nothing: the control loop carries every device's input.
    pub(crate) fn note_lost_connection(&self, launch: &Launch) {
        if launch.role != Role::Stream || launch.guest().is_some() || launch.runs_apart() {
            return;
        }
        let config = self.config_snapshot();
        // The lease is never cloned here: dropping the last one restores Windows.
        if let Some((lease, _)) = locked(&self.app_display).get(&launch.client.uuid)
            && lease.waits_longer_after_loss(&config)
        {
            lease.loss.mark(Instant::now());
        }
    }

    /// A stream of `launch` runs on `display`: that display waits no longer, and neither do those
    /// of devices it takes over from. A guest joins and takes over from nobody, and a device's two
    /// screens drop out together and come back one after the other.
    pub(crate) fn stream_took_display(
        &self,
        launch: &Launch,
        display: &crate::display_session::Ready,
    ) {
        display.loss.streams(self.lost_connections.slept());
        if launch.guest().is_some() {
            return;
        }
        for (device, (lease, _)) in locked(&self.app_display).iter() {
            if device_uuid(device) != device_uuid(&launch.client.uuid) {
                self.end_wait(device, lease, "another device streams now");
            }
        }
    }

    /// Ends the waits that are over. Housekeeping calls it before it looks which displays have
    /// run out, so a wait that ends here ends the display in the same pass.
    pub(super) fn follow_lost_connections(&self, now: Instant) {
        let waits = locked(&self.app_display)
            .values()
            .any(|(lease, _)| lease.loss.waits());
        if !waits {
            // Dropped outside the lock: its thread is joined.
            let watch = locked(&self.lost_connections.watch).take();
            drop(watch);
            return;
        }
        let pc = self.lost_connections.pc();
        let over = self.lost_connections.over(&*pc);
        let slept = pc.slept();
        for (device, (lease, _)) in locked(&self.app_display).iter() {
            if let Some(reason) = over.or_else(|| lease.loss.over(now, slept)) {
                self.end_wait(device, lease, reason);
            } else if lease.loss.tell() {
                tracing::info!(
                    device = %device,
                    seconds = LOST_CONNECTION_HOLD.as_secs(),
                    "the connection was lost: the display stays for the device to come back"
                );
            }
        }
    }

    fn end_wait(&self, device: &str, lease: &crate::display_session::Ready, reason: &str) {
        match lease.loss.end() {
            Some(true) => {
                tracing::info!(device = %device, reason, "the display no longer waits for the device")
            }
            Some(false) => {
                tracing::info!(device = %device, reason, "the connection was lost: the display does not wait for the device")
            }
            None => {}
        }
    }
}

fn locked<T: ?Sized>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
