//! The full check of a session's boundaries, taken beside its pictures and sound.
//!
//! One check asks a helper at the PC and the worker several times over and takes some
//! 50 ms. Pictures come every 16 ms, so they can't wait for one each. With a watch a
//! thread of its own checks everything every [`PLAYBACK_VERIFY_INTERVAL`], the rule that
//! Work's sound follows. Nothing passes once the last good check is older than
//! [`PLAYBACK_FENCE_BOUND`], and any failed check or reported change stops all of it at
//! once. A check that succeeds but shows a changed boundary is refused by the next one who
//! asks, still within that time. A check that itself took longer than that counts only for
//! whoever waited for it. Grants, connections and the worker's own check of the window stay
//! with every single picture: they cost next to nothing.
//!
//! [`PLAYBACK_FENCE_BOUND`]: butterpollo_media_policy::workstation::playback::PLAYBACK_FENCE_BOUND

use super::{
    Coordinator, CoordinatorError, IsolationEvidence, ProviderError, ProviderSession,
    WorkstationProvider,
};
use butterpollo_media_policy::workstation::playback::{
    PLAYBACK_FENCE_BOUND, PLAYBACK_VERIFY_INTERVAL, PlaybackGate,
};
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError, Weak},
    time::{Duration, Instant},
};

/// Without anybody asking for this long, the PC is left in peace.
const UNASKED: Duration = Duration::from_secs(1);
/// Whoever else needs the provider gets it between two slow checks.
const REST: Duration = Duration::from_millis(10);

fn locked<T: ?Sized>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The provider, which the coordinator and its watch use in turns. The watch never waits
/// for the coordinator while it has the provider.
pub(super) struct Shared<P>(Arc<Mutex<P>>);

impl<P> Shared<P> {
    pub(super) fn new(provider: P) -> Self {
        Self(Arc::new(Mutex::new(provider)))
    }

    pub(super) fn get(&self) -> MutexGuard<'_, P> {
        locked(&self.0)
    }

    /// None while the watch has it, which then takes a full check at this very moment.
    pub(super) fn get_now(&self) -> Option<MutexGuard<'_, P>> {
        match self.0.try_lock() {
            Ok(provider) => Some(provider),
            Err(TryLockError::Poisoned(provider)) => Some(provider.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

/// One finished check. `epoch` is the gate's from before it began, so a change reported
/// meanwhile makes it worthless.
struct Look {
    epoch: u64,
    began: Instant,
    at: Instant,
    seen: Result<IsolationEvidence, ProviderError>,
}

struct Board {
    look: Option<Look>,
    asked: Instant,
    over: bool,
}

/// Whether a check that took this long may speak for the pictures after it. What it read at
/// its start is too old for that, though it does for the one who waited for it.
fn quick(began: Instant, at: Instant) -> bool {
    at.saturating_duration_since(began) < PLAYBACK_FENCE_BOUND
}

type Shelf = (Mutex<Board>, Condvar);

pub(super) struct Watch {
    session: ProviderSession,
    shelf: Arc<Shelf>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Never wait for the thread: a helper that hangs must not hold up a sign-out.
        locked(&self.shelf.0).over = true;
        self.shelf.1.notify_all();
    }
}

impl Watch {
    /// What the thread found since the last call.
    fn ask(&self) -> Option<Look> {
        let mut board = locked(&self.shelf.0);
        let slept = board.asked.elapsed() >= UNASKED;
        board.asked = Instant::now();
        if slept {
            self.shelf.1.notify_all();
        }
        board.look.take()
    }
}

/// The end of the thread counts as a failed check, also when the check itself crashed.
struct Lost<'a>(&'a PlaybackGate<()>, &'a Shelf);

impl Drop for Lost<'_> {
    fn drop(&mut self) {
        self.0.invalidate();
        let mut board = locked(&self.1.0);
        board.over = true;
        if !matches!(board.look, Some(Look { seen: Err(_), .. })) {
            let now = Instant::now();
            board.look = Some(Look {
                epoch: 0,
                began: now,
                at: now,
                seen: Err(ProviderError::Unavailable),
            });
        }
    }
}

/// True when the next check is due, false when nobody wants another one.
fn wait(shelf: &Shelf, began: Option<Instant>) -> bool {
    let due = began.map_or_else(Instant::now, |began| {
        (began + PLAYBACK_VERIFY_INTERVAL).max(Instant::now() + REST)
    });
    let mut board = locked(&shelf.0);
    loop {
        if board.over {
            return false;
        }
        let left = due.saturating_duration_since(Instant::now());
        if board.asked.elapsed() >= UNASKED {
            board = shelf.1.wait(board).unwrap_or_else(PoisonError::into_inner);
        } else if left.is_zero() {
            return true;
        } else {
            board = shelf
                .1
                .wait_timeout(board, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

fn look_after<P: WorkstationProvider>(
    provider: &Weak<Mutex<P>>,
    session: &ProviderSession,
    gate: &PlaybackGate<()>,
    shelf: &Shelf,
) {
    let _lost = Lost(gate, shelf);
    let mut began = None;
    while wait(shelf, began) {
        let Some(provider) = provider.upgrade() else {
            return;
        };
        let start = Instant::now();
        began = Some(start);
        let epoch = gate.begin_verify();
        let seen = locked(&provider).observe(session);
        let failed = seen.is_err();
        if failed {
            // Before anybody can hear of it.
            gate.invalidate();
        }
        locked(&shelf.0).look = Some(Look {
            epoch,
            began: start,
            at: Instant::now(),
            seen,
        });
        if failed {
            return;
        }
    }
}

impl<P: WorkstationProvider> Coordinator<P> {
    /// From now on [`Self::recent_isolation`] answers from checks that a thread of its own
    /// takes. Ends with this session, or with the first check that fails.
    pub(in crate::workstation) fn watch_isolation(&mut self) -> Result<(), CoordinatorError>
    where
        P: Send + 'static,
    {
        let session = self
            .provider_session
            .clone()
            .ok_or(CoordinatorError::NotOwned)?;
        let shelf = Arc::new((
            Mutex::new(Board {
                look: None,
                asked: Instant::now(),
                over: false,
            }),
            Condvar::new(),
        ));
        let provider = Arc::downgrade(&self.provider.0);
        let (own, gate, board) = (session.clone(), self.playback_gate.clone(), shelf.clone());
        std::thread::Builder::new()
            .name("work-isolation".into())
            .spawn(move || look_after(&provider, &own, &gate, &board))
            .map_err(|_| CoordinatorError::Provider(ProviderError::Unavailable))?;
        self.watch = Some(Watch { session, shelf });
        Ok(())
    }

    /// Like [`Self::watch_isolation`], for a session that already has a watch or whose
    /// watch ended with a failed check it has recovered from.
    pub fn keep_isolation_watched(&mut self) -> Result<(), CoordinatorError>
    where
        P: Send + 'static,
    {
        if self.watched() {
            // Takes a failed check first. It must not get lost with the old watch.
            self.recent_isolation()?;
            if self
                .watch
                .as_ref()
                .is_some_and(|watch| !locked(&watch.shelf.0).over)
            {
                return Ok(());
            }
        }
        self.watch_isolation()
    }

    /// For the host's own regular looks: a good check from a moment ago will do. Unlike
    /// [`Self::recent_isolation`] it doesn't keep the watch awake.
    pub fn still_isolated(&mut self) -> Result<(), CoordinatorError> {
        if !self.watched() || !self.playback_gate.is_valid(Instant::now()) {
            return self.recheck_isolation();
        }
        self.ensure_clean()?;
        self.reap_connections()?;
        self.check_live_grant()
    }

    /// Whether [`Self::recent_isolation`] said yes in the last moments and nothing was
    /// reported since, without asking the coordinator.
    pub(in crate::workstation) fn lately_isolated(
        &self,
    ) -> impl Fn() -> bool + Send + 'static + use<P> {
        let gate = self.playback_gate.clone();
        move || gate.is_valid(Instant::now())
    }

    /// Whether a watch checks this session, and not every caller for itself.
    pub(in crate::workstation) fn watched(&self) -> bool {
        self.watch
            .as_ref()
            .is_some_and(|watch| Some(&watch.session) == self.provider_session.as_ref())
    }

    /// Every boundary was found in order less than
    /// [`PLAYBACK_FENCE_BOUND`](butterpollo_media_policy::workstation::playback::PLAYBACK_FENCE_BOUND)
    /// ago, and nothing was reported since. Checks them here and now without a watch, or
    /// when its last good check is too old.
    pub(in crate::workstation) fn recent_isolation(&mut self) -> Result<(), CoordinatorError> {
        if !self.watched() {
            return self.recheck_isolation();
        }
        self.lasting_isolation().map(|_| ())
    }

    /// Like [`Self::recent_isolation`]. False if the answer is good for this one time only,
    /// because the check for it was too slow.
    pub(super) fn lasting_isolation(&mut self) -> Result<bool, CoordinatorError> {
        self.ensure_clean()?;
        self.reap_connections()?;
        if let Some(look) = self.watch.as_ref().and_then(Watch::ask) {
            let evidence = match look.seen {
                Ok(evidence) => evidence,
                Err(error) => {
                    self.block_current()?;
                    return Err(CoordinatorError::Provider(error));
                }
            };
            // Somebody may have checked for themselves since, and the policy
            // takes no evidence older than what it has.
            if self
                .policy
                .as_ref()
                .is_none_or(|policy| evidence.sample > policy.last_sample)
            {
                self.accept_observation(evidence)?;
            }
            if quick(look.began, look.at) {
                // Refused if a change was reported meanwhile.
                let _ = self.playback_gate.publish(look.epoch, (), look.at);
            }
        }
        let lasts = self.playback_gate.is_valid(Instant::now()) || self.check_for_all()?;
        self.check_live_grant()?;
        Ok(lasts)
    }

    /// A full check here and now. True if those after it may rely on it as well.
    pub(super) fn check_for_all(&mut self) -> Result<bool, CoordinatorError> {
        let (epoch, began) = (self.playback_gate.begin_verify(), Instant::now());
        self.recheck_isolation()?;
        let at = Instant::now();
        let lasts = quick(began, at);
        let unchanged = if lasts {
            self.playback_gate.publish(epoch, (), at)
        } else {
            self.playback_gate.begin_verify() == epoch
        };
        if !unchanged {
            return Err(CoordinatorError::Provider(ProviderError::Unavailable));
        }
        Ok(lasts)
    }

    /// Whether a failed check or a reported change took the last good check back, however
    /// fresh or old that one is.
    #[cfg(test)]
    pub(in crate::workstation) fn taken_back(&self) -> impl Fn() -> bool + Send + 'static + use<P> {
        let gate = self.playback_gate.clone();
        move || !gate.is_valid_within(Instant::now(), Duration::from_secs(3600))
    }
}
