//! Worker-side clipboard privacy watch and separate opt-in two-session test.
//!
//! [`ClipboardPrivacyWatch`] runs inside an active, verified limited RDP child
//! worker on the live `WinSta0\Default` input desktop. Before reading clipboard
//! settings, it starts a dedicated WinRT UI thread that subscribes to
//! `Windows.ApplicationModel.DataTransfer.Clipboard::{HistoryEnabledChanged,
//! RoamingEnabledChanged}`. It then verifies repeatedly—bracketed by
//! [`WorkerIdentity::recheck`] before and after each check—that both
//! `IsHistoryEnabled` and `IsRoamingEnabled` are positively `false` with no
//! notifications, drift, or query uncertainty.
//!
//! Any notification, transient toggle, setting drift, unknown query result,
//! worker recheck failure, or wrong-thread call permanently invalidates the
//! watch. Dropping the watch revokes both subscriptions before uninitializing
//! WinRT/COM on that UI thread. The caller retains its audio apartment.
//!
//! The read-only watch is diagnostic evidence only. It never proves
//! clipboard isolation, exclusivity, absence of leakage, or workstation
//! authorization. It strictly never reads clipboard data, titles, formats, or
//! owners, never calls `OpenClipboard`, never writes or clears the clipboard,
//! installs no hooks, makes no OS changes, and emits no logs or error details
//! that could leak identifiers or clipboard state.

pub(super) mod bridge;
mod marker;
mod monitor;

pub use marker::DiagnosticMarker;

use crate::workstation::identity::{SettingsWorker, WatchRole, WorkerIdentity, WorkerObservation};
use anyhow::Result;
use butterpollo_media_policy::workstation::playback::PlaybackInvalidator;
use monitor::SettingsMonitor;
use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::ThreadId,
    time::{Duration, Instant},
};
use windows::{
    ApplicationModel::DataTransfer::Clipboard,
    Foundation::EventHandler,
    Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
    core::IInspectable,
};

/// Content-free diagnostic labels for a clipboard privacy watch refusal.
///
/// Each label identifies only the locally assigned failure stage. Unknown
/// errors map to [`Self::Unknown`]; no OS error, worker detail, identifier,
/// metadata or clipboard content is ever included.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardRefusal {
    WorkerIdentity,
    Runtime,
    HistorySubscription,
    RoamingSubscription,
    InvalidSubscriptionToken,
    SettingsQueryUnavailable,
    HistoryEnabled,
    RoamingEnabled,
    Notification,
    Drift,
    WrongThread,
    Invalid,
    Unknown,
}

impl ClipboardRefusal {
    /// Fixed local label for this refusal.
    pub fn code(self) -> &'static str {
        match self {
            Self::WorkerIdentity => "worker_identity",
            Self::Runtime => "runtime",
            Self::HistorySubscription => "history_subscription",
            Self::RoamingSubscription => "roaming_subscription",
            Self::InvalidSubscriptionToken => "invalid_subscription_token",
            Self::SettingsQueryUnavailable => "settings_query_unavailable",
            Self::HistoryEnabled => "history_enabled",
            Self::RoamingEnabled => "roaming_enabled",
            Self::Notification => "notification",
            Self::Drift => "drift",
            Self::WrongThread => "wrong_thread",
            Self::Invalid => "invalid",
            Self::Unknown => "unknown",
        }
    }

    /// Fixed small tag for carrying this refusal across the helper pipe.
    pub const fn tag(self) -> i32 {
        match self {
            Self::WorkerIdentity => 1,
            Self::Runtime => 2,
            Self::HistorySubscription => 3,
            Self::RoamingSubscription => 4,
            Self::InvalidSubscriptionToken => 5,
            Self::SettingsQueryUnavailable => 6,
            Self::HistoryEnabled => 7,
            Self::RoamingEnabled => 8,
            Self::Notification => 9,
            Self::Drift => 10,
            Self::WrongThread => 11,
            Self::Invalid => 12,
            Self::Unknown => 13,
        }
    }

    /// Decode a fixed tag produced by [`Self::tag`].
    pub const fn from_tag(tag: i32) -> Option<Self> {
        match tag {
            1 => Some(Self::WorkerIdentity),
            2 => Some(Self::Runtime),
            3 => Some(Self::HistorySubscription),
            4 => Some(Self::RoamingSubscription),
            5 => Some(Self::InvalidSubscriptionToken),
            6 => Some(Self::SettingsQueryUnavailable),
            7 => Some(Self::HistoryEnabled),
            8 => Some(Self::RoamingEnabled),
            9 => Some(Self::Notification),
            10 => Some(Self::Drift),
            11 => Some(Self::WrongThread),
            12 => Some(Self::Invalid),
            13 => Some(Self::Unknown),
            _ => None,
        }
    }

    /// Whether Windows could not answer the clipboard settings query yet,
    /// as opposed to reporting an enabled setting or a privacy change.
    pub const fn unavailable_yet(self) -> bool {
        matches!(
            self,
            Self::Runtime
                | Self::HistorySubscription
                | Self::RoamingSubscription
                | Self::SettingsQueryUnavailable
        )
    }

    /// Return only a locally typed refusal stage; unknown errors are generic.
    pub fn classify(error: &anyhow::Error) -> Self {
        error
            .downcast_ref::<Self>()
            .copied()
            .unwrap_or(Self::Unknown)
    }
}

impl std::fmt::Display for ClipboardRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "workstation clipboard privacy check failed at {}",
            self.code()
        )
    }
}

impl std::error::Error for ClipboardRefusal {}

fn refuse(refusal: ClipboardRefusal, message: &'static str) -> anyhow::Error {
    anyhow::Error::new(refusal).context(message)
}

fn require(condition: bool, refusal: ClipboardRefusal, message: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(refuse(refusal, message))
    }
}

fn worker_refusal(error: anyhow::Error) -> anyhow::Error {
    error.context(ClipboardRefusal::WorkerIdentity)
}

fn read_refusal(error: anyhow::Error) -> anyhow::Error {
    if ClipboardRefusal::classify(&error) == ClipboardRefusal::Unknown {
        error.context(ClipboardRefusal::SettingsQueryUnavailable)
    } else {
        error
    }
}

/// Opaque read-only worker-side watch confirming that Windows clipboard history
/// and clipboard roaming remain disabled without notifications.
///
/// Retain and call [`Self::recheck`] on the same thread that called
/// [`Self::acquire`]. Success confirms only that the verified worker stayed
/// valid and that `IsHistoryEnabled` and `IsRoamingEnabled` remained `false`
/// without notifications or query errors; it never proves clipboard isolation
/// or authorizes workstation use.
pub struct ClipboardPrivacyWatch {
    owner: ThreadId,
    worker: SettingsWorker,
    state: RefCell<ClipboardWatchCore>,
    events: Arc<AtomicU64>,
    monitor: SettingsMonitor,
    _not_send: PhantomData<Rc<()>>,
}

impl ClipboardPrivacyWatch {
    /// Verify the limited RDP worker on the live default desktop, initialize
    /// WinRT/COM on a dedicated thread, subscribe to `HistoryEnabledChanged` and
    /// `RoamingEnabledChanged` before initial reads, and confirm repeatedly
    /// that both `IsHistoryEnabled` and `IsRoamingEnabled` are `false` with no
    /// notifications and a still-valid worker.
    pub fn acquire(worker: &WorkerIdentity) -> Result<Self> {
        Self::start(SettingsWorker::Verified(worker.clone()), None)
    }

    pub(crate) fn acquire_watched(
        worker: &WorkerIdentity,
        invalidate: PlaybackInvalidator,
    ) -> Result<Self> {
        Self::start(SettingsWorker::Verified(worker.clone()), Some(invalidate))
    }

    /// Probe settings only. This watch cannot be used for a worker feed.
    pub fn observe(worker: &WorkerObservation) -> Result<Self> {
        Self::start(SettingsWorker::Diagnostic(worker.clone()), None)
    }

    fn start(worker: SettingsWorker, invalidate: Option<PlaybackInvalidator>) -> Result<Self> {
        let owner = std::thread::current().id();
        let (state, events, monitor) =
            acquire_with_retry(ACQUIRE_BUDGET, &ACQUIRE_PAUSES, std::thread::sleep, || {
                worker.recheck().map_err(worker_refusal)?;
                let events = Arc::new(AtomicU64::new(0));
                let monitor = SettingsMonitor::start_watched(&events, invalidate.clone())?;
                let state = run_acquire(&events, || worker.recheck(), || monitor.read())?;
                monitor.verified(Instant::now())?;
                Ok((state, events, monitor))
            })?;
        Ok(Self {
            owner,
            worker,
            state: RefCell::new(state),
            events,
            monitor,
            _not_send: PhantomData,
        })
    }

    /// Fast rejection between full worker checks. A notification remains
    /// disqualifying even if both settings are disabled again immediately.
    pub(crate) fn unchanged(&self) -> bool {
        watch_unchanged(
            self.worker.role(),
            WatchRole::VerifiedFeed,
            self.owner,
            std::thread::current().id(),
            || self.monitor.healthy(),
            &self.events,
            &self.state,
        )
    }

    /// Fast read-only notification check for a diagnostic watch on its
    /// acquiring thread. Intended only to bracket fresh full [`Self::recheck`]
    /// calls; a quiet notification counter never proves clipboard state or
    /// grants authority.
    pub fn diagnostic_unchanged(&self) -> bool {
        watch_unchanged(
            self.worker.role(),
            WatchRole::Diagnostic,
            self.owner,
            std::thread::current().id(),
            || self.monitor.healthy(),
            &self.events,
            &self.state,
        )
    }

    /// Re-verify the limited RDP worker before and after re-reading
    /// `IsHistoryEnabled` and `IsRoamingEnabled` and checking the notification
    /// counter. Any notification, drift, unknown setting state, worker failure,
    /// or wrong-thread call permanently invalidates this watch.
    pub fn recheck(&self) -> Result<()> {
        let mut state = self.state.borrow_mut();
        run_recheck(
            self.owner,
            std::thread::current().id(),
            &mut state,
            &self.events,
            || self.worker.recheck(),
            || self.monitor.read(),
        )?;
        self.monitor.verified(std::time::Instant::now())
    }

    /// [`Self::recheck`] for a worker's complete look at itself. While a background game streams,
    /// that look shares its thread with the pictures, and a new reading takes about as long as one
    /// of them. The monitor reads on by itself then, so its last reading counts here for as long as
    /// it does for every picture. All other looks and what a failure does stay the same.
    pub(in crate::workstation) fn recheck_beside_feed(&self) -> Result<()> {
        run_beside_feed(
            self.monitor.reads_ahead(),
            &self.state,
            || self.worker.recheck(),
            || self.maintain_feed(),
            || self.recheck(),
        )
    }

    /// Whether the settings are read on by themselves, for a feed that must not wait for them.
    /// The limit on how old a reading may be stays the same.
    pub(in crate::workstation) fn read_ahead(&self, on: bool) -> Result<()> {
        self.monitor.read_ahead(on)
    }

    /// Only for non-content feed operations bracketed by live worker checks.
    /// A slow or idle monitor must complete fresh reads synchronously.
    /// Clipboard content operations always use `recheck` under their lock.
    pub(in crate::workstation) fn maintain_feed(&self) -> Result<()> {
        if !self.unchanged() {
            return Err(refuse(ClipboardRefusal::Invalid, "clipboard watch lost"));
        }
        if !self.monitor.recent()? {
            self.recheck()?;
        }
        require(
            self.unchanged(),
            ClipboardRefusal::Invalid,
            "clipboard watch lost",
        )
    }
}

/// Initializes the Windows Runtime and its paired single-threaded COM apartment
/// on the acquiring thread and balances it on drop on that same thread.
struct WinRtGuard {
    owner: ThreadId,
    _not_send: PhantomData<Rc<()>>,
}

impl WinRtGuard {
    fn new(owner: ThreadId) -> Result<Self> {
        // SAFETY: `RoInitialize` takes no pointers and initializes both WinRT
        // and COM in the single-threaded apartment on this thread. Both `S_OK`
        // and `S_FALSE` return `Ok(())` and must be balanced by one
        // `RoUninitialize` call on the same thread.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.map_err(|_| {
            refuse(
                ClipboardRefusal::Runtime,
                "cannot initialize Windows Runtime for clipboard privacy watch",
            )
        })?;
        Ok(Self {
            owner,
            _not_send: PhantomData,
        })
    }
}

impl Drop for WinRtGuard {
    fn drop(&mut self) {
        if std::thread::current().id() == self.owner {
            // SAFETY: `WinRtGuard` is `!Send` and `!Sync`, and is constructed
            // only after a successful `RoInitialize` on `self.owner`. All event
            // subscriptions drop before this guard.
            unsafe {
                RoUninitialize();
            }
        }
    }
}

struct SubscriptionGuard<R: FnOnce(i64)> {
    owner: ThreadId,
    token: i64,
    revoke: Option<R>,
    _not_send: PhantomData<Rc<()>>,
}

impl<R: FnOnce(i64)> SubscriptionGuard<R> {
    fn new(owner: ThreadId, token: i64, revoke: R) -> Result<Self> {
        if token == 0 {
            return Err(refuse(
                ClipboardRefusal::InvalidSubscriptionToken,
                "clipboard privacy notification registration returned an invalid token",
            ));
        }
        Ok(Self {
            owner,
            token,
            revoke: Some(revoke),
            _not_send: PhantomData,
        })
    }
}

impl<R: FnOnce(i64)> Drop for SubscriptionGuard<R> {
    fn drop(&mut self) {
        if std::thread::current().id() == self.owner
            && let Some(revoke) = self.revoke.take()
        {
            revoke(self.token);
        }
    }
}

struct ClipboardSubscriptions {
    // Revoked in reverse subscription order while WinRT/COM is active.
    _roaming: SubscriptionGuard<fn(i64)>,
    _history: SubscriptionGuard<fn(i64)>,
}

fn revoke_history_enabled_changed(token: i64) {
    let _ = Clipboard::RemoveHistoryEnabledChanged(token);
}

fn revoke_roaming_enabled_changed(token: i64) {
    let _ = Clipboard::RemoveRoamingEnabledChanged(token);
}

impl ClipboardSubscriptions {
    fn subscribe(
        owner: ThreadId,
        events: &Arc<AtomicU64>,
        invalidate: Option<PlaybackInvalidator>,
    ) -> Result<Self> {
        let history_events = Arc::clone(events);
        let history_invalidate = invalidate.clone();
        let history_handler = EventHandler::<IInspectable>::new(move |_, _| {
            history_events.fetch_add(1, Ordering::SeqCst);
            if let Some(invalidate) = &history_invalidate {
                invalidate.invalidate();
            }
            Ok(())
        });
        let history_token = Clipboard::HistoryEnabledChanged(&history_handler).map_err(|_| {
            refuse(
                ClipboardRefusal::HistorySubscription,
                "cannot subscribe to clipboard history privacy notifications",
            )
        })?;
        let history = SubscriptionGuard::<fn(i64)>::new(
            owner,
            history_token,
            revoke_history_enabled_changed,
        )?;

        let roaming_events = Arc::clone(events);
        let roaming_handler = EventHandler::<IInspectable>::new(move |_, _| {
            roaming_events.fetch_add(1, Ordering::SeqCst);
            if let Some(invalidate) = &invalidate {
                invalidate.invalidate();
            }
            Ok(())
        });
        let roaming_token = Clipboard::RoamingEnabledChanged(&roaming_handler).map_err(|_| {
            refuse(
                ClipboardRefusal::RoamingSubscription,
                "cannot subscribe to clipboard roaming privacy notifications",
            )
        })?;
        let roaming = SubscriptionGuard::<fn(i64)>::new(
            owner,
            roaming_token,
            revoke_roaming_enabled_changed,
        )?;

        Ok(Self {
            _roaming: roaming,
            _history: history,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingState {
    Disabled,
    Enabled,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipboardPrivacySnapshot {
    history: SettingState,
    roaming: SettingState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ClipboardWatchCore {
    baseline: ClipboardPrivacySnapshot,
    events: u64,
    invalid: bool,
}

impl ClipboardWatchCore {
    fn new(baseline: ClipboardPrivacySnapshot, events: u64) -> Result<Self> {
        validate_snapshot(baseline)?;
        Ok(Self {
            baseline,
            events,
            invalid: false,
        })
    }

    fn events(&self) -> u64 {
        self.events
    }

    fn is_invalid(&self) -> bool {
        self.invalid
    }

    fn invalidate(&mut self) {
        self.invalid = true;
    }

    fn verify(&mut self, snapshot: ClipboardPrivacySnapshot, events: u64) -> Result<()> {
        let result = (|| -> Result<()> {
            require(
                !self.invalid,
                ClipboardRefusal::Invalid,
                "workstation clipboard privacy watch is no longer valid",
            )?;
            require(
                events == self.events,
                ClipboardRefusal::Notification,
                "clipboard privacy notifications changed since watch acquisition",
            )?;
            validate_snapshot(snapshot)?;
            require(
                snapshot == self.baseline,
                ClipboardRefusal::Drift,
                "clipboard privacy state changed since watch acquisition",
            )?;
            Ok(())
        })();
        if result.is_err() {
            self.invalid = true;
        }
        result
    }
}

fn watch_unchanged(
    actual_role: WatchRole,
    expected_role: WatchRole,
    owner: ThreadId,
    current_thread: ThreadId,
    monitor_healthy: impl FnOnce() -> bool,
    events: &AtomicU64,
    state: &RefCell<ClipboardWatchCore>,
) -> bool {
    actual_role == expected_role
        && owner == current_thread
        && monitor_healthy()
        && events.load(Ordering::SeqCst) == 0
        && state
            .try_borrow()
            .is_ok_and(|state| !state.is_invalid() && state.events() == 0)
}

fn validate_snapshot(snapshot: ClipboardPrivacySnapshot) -> Result<()> {
    match snapshot.history {
        SettingState::Disabled => {}
        SettingState::Enabled => {
            return Err(refuse(
                ClipboardRefusal::HistoryEnabled,
                "workstation clipboard privacy watch requires clipboard history to be disabled",
            ));
        }
        SettingState::Unknown => {
            return Err(refuse(
                ClipboardRefusal::SettingsQueryUnavailable,
                "workstation clipboard history privacy state is unavailable",
            ));
        }
    }
    match snapshot.roaming {
        SettingState::Disabled => {}
        SettingState::Enabled => {
            return Err(refuse(
                ClipboardRefusal::RoamingEnabled,
                "workstation clipboard privacy watch requires clipboard roaming to be disabled",
            ));
        }
        SettingState::Unknown => {
            return Err(refuse(
                ClipboardRefusal::SettingsQueryUnavailable,
                "workstation clipboard roaming privacy state is unavailable",
            ));
        }
    }
    Ok(())
}

/// Bounded startup retry window for WinRT clipboard queries while a newly
/// signed-in child session is still starting its clipboard service. Fits well
/// inside `Command::Enter`'s 25 s timeout.
const ACQUIRE_BUDGET: Duration = Duration::from_secs(8);
const ACQUIRE_PAUSES: [Duration; 5] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_millis(1000),
    Duration::from_millis(1500),
    Duration::from_millis(1500),
];

/// Retry only initial watch acquisition when Windows could not answer yet.
/// Enabled settings, notifications, drift and worker failures stop at once.
fn acquire_with_retry<T>(
    budget: Duration,
    pauses: &[Duration],
    mut sleep: impl FnMut(Duration),
    mut attempt: impl FnMut() -> Result<T>,
) -> Result<T> {
    let started = Instant::now();
    let mut waits = pauses.iter().copied();
    loop {
        match attempt() {
            Ok(watch) => return Ok(watch),
            Err(error) => {
                if !ClipboardRefusal::classify(&error).unavailable_yet() {
                    return Err(error);
                }
                let Some(pause) = waits.next() else {
                    return Err(error);
                };
                let Some(remaining) = budget.checked_sub(started.elapsed()) else {
                    return Err(error);
                };
                if remaining.is_zero() {
                    return Err(error);
                }
                sleep(pause.min(remaining));
            }
        }
    }
}

fn run_acquire(
    events: &AtomicU64,
    mut recheck_worker: impl FnMut() -> Result<()>,
    read: impl FnMut() -> Result<ClipboardPrivacySnapshot>,
) -> Result<ClipboardWatchCore> {
    // Any notification during registration or bracketing reads is a change.
    let baseline_events = 0;
    require(
        events.load(Ordering::SeqCst) == baseline_events,
        ClipboardRefusal::Notification,
        "clipboard privacy notifications changed during watch acquisition",
    )?;
    recheck_worker().map_err(worker_refusal)?;
    let snapshot = stable_snapshot(events, baseline_events, read)?;
    let core = ClipboardWatchCore::new(snapshot, baseline_events)?;
    recheck_worker().map_err(worker_refusal)?;
    require(
        events.load(Ordering::SeqCst) == baseline_events,
        ClipboardRefusal::Notification,
        "clipboard privacy notifications changed during watch acquisition",
    )?;
    Ok(core)
}

fn run_recheck(
    owner: ThreadId,
    current_thread: ThreadId,
    state: &mut ClipboardWatchCore,
    events: &AtomicU64,
    mut recheck_worker: impl FnMut() -> Result<()>,
    read: impl FnMut() -> Result<ClipboardPrivacySnapshot>,
) -> Result<()> {
    if current_thread != owner {
        state.invalidate();
        return Err(refuse(
            ClipboardRefusal::WrongThread,
            "workstation clipboard privacy watch must be rechecked on its acquiring thread",
        ));
    }
    require(
        !state.is_invalid(),
        ClipboardRefusal::Invalid,
        "workstation clipboard privacy watch is no longer valid",
    )?;
    let result = (|| -> Result<()> {
        let expected_events = state.events();
        require(
            events.load(Ordering::SeqCst) == expected_events,
            ClipboardRefusal::Notification,
            "clipboard privacy notifications changed since watch acquisition",
        )?;
        recheck_worker().map_err(worker_refusal)?;
        let snapshot = stable_snapshot(events, expected_events, read)?;
        let observed_events = events.load(Ordering::SeqCst);
        state.verify(snapshot, observed_events)?;
        recheck_worker().map_err(worker_refusal)?;
        require(
            events.load(Ordering::SeqCst) == expected_events,
            ClipboardRefusal::Notification,
            "clipboard privacy notifications changed during recheck",
        )?;
        Ok(())
    })();
    if result.is_err() {
        state.invalidate();
    }
    result
}

/// While the monitor reads ahead: the worker, the clipboard as a picture looks at it, and the
/// worker again. A failure is final. Otherwise the `full` check with a new reading.
fn run_beside_feed(
    ahead: bool,
    state: &RefCell<ClipboardWatchCore>,
    mut recheck_worker: impl FnMut() -> Result<()>,
    feed: impl FnOnce() -> Result<()>,
    full: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !ahead {
        return full();
    }
    let result = recheck_worker()
        .map_err(worker_refusal)
        .and_then(|()| feed())
        .and_then(|()| recheck_worker().map_err(worker_refusal));
    if result.is_err() {
        state.borrow_mut().invalidate();
    }
    result
}

fn stable_snapshot(
    events: &AtomicU64,
    expected: u64,
    mut read: impl FnMut() -> Result<ClipboardPrivacySnapshot>,
) -> Result<ClipboardPrivacySnapshot> {
    require(
        events.load(Ordering::SeqCst) == expected,
        ClipboardRefusal::Notification,
        "clipboard privacy notifications changed since watch acquisition",
    )?;
    let first = read().map_err(read_refusal)?;
    validate_snapshot(first)?;
    require(
        events.load(Ordering::SeqCst) == expected,
        ClipboardRefusal::Notification,
        "clipboard privacy notifications changed during check",
    )?;
    let second = read().map_err(read_refusal)?;
    validate_snapshot(second)?;
    require(
        events.load(Ordering::SeqCst) == expected,
        ClipboardRefusal::Notification,
        "clipboard privacy notifications changed during check",
    )?;
    require(
        first == second,
        ClipboardRefusal::Drift,
        "clipboard privacy state changed during check",
    )?;
    Ok(first)
}

fn read_setting(query: impl FnOnce() -> windows::core::Result<bool>) -> SettingState {
    match query() {
        Ok(false) => SettingState::Disabled,
        Ok(true) => SettingState::Enabled,
        Err(_) => SettingState::Unknown,
    }
}

fn read_snapshot_with(
    read_history: impl FnMut() -> SettingState,
    read_roaming: impl FnMut() -> SettingState,
) -> Result<ClipboardPrivacySnapshot> {
    let snapshot = read_consistent_settings(read_history, read_roaming)?;
    validate_snapshot(snapshot)?;
    Ok(snapshot)
}

fn read_consistent_settings(
    mut read_history: impl FnMut() -> SettingState,
    mut read_roaming: impl FnMut() -> SettingState,
) -> Result<ClipboardPrivacySnapshot> {
    let history_before = read_history();
    let roaming_before = read_roaming();
    let history_after = read_history();
    let roaming_after = read_roaming();
    require(
        history_before == history_after,
        ClipboardRefusal::Drift,
        "clipboard history privacy state changed during check",
    )?;
    require(
        roaming_before == roaming_after,
        ClipboardRefusal::Drift,
        "clipboard roaming privacy state changed during check",
    )?;
    Ok(ClipboardPrivacySnapshot {
        history: history_before,
        roaming: roaming_before,
    })
}

fn read_snapshot() -> Result<ClipboardPrivacySnapshot> {
    read_snapshot_with(
        || read_setting(Clipboard::IsHistoryEnabled),
        || read_setting(Clipboard::IsRoamingEnabled),
    )
}

/// Only for the paired input diagnostic, which never accesses the clipboard.
/// Proves stability of the two settings, including when enabled. Deliberately
/// separate from the disabled-settings guard required for markers and feeds.
pub struct InputSettingsWatch {
    worker: WorkerObservation,
    events: Arc<AtomicU64>,
    monitor: SettingsMonitor,
    baseline: ClipboardPrivacySnapshot,
    invalid: std::cell::Cell<bool>,
    _not_send: PhantomData<Rc<()>>,
}

fn known_settings(snapshot: ClipboardPrivacySnapshot) -> Result<ClipboardPrivacySnapshot> {
    require(
        ![snapshot.history, snapshot.roaming].contains(&SettingState::Unknown),
        ClipboardRefusal::SettingsQueryUnavailable,
        "input trial cannot verify clipboard settings",
    )?;
    Ok(snapshot)
}

impl InputSettingsWatch {
    pub fn observe(worker: &WorkerObservation) -> Result<Self> {
        worker.recheck().map_err(worker_refusal)?;
        let events = Arc::new(AtomicU64::new(0));
        let monitor = SettingsMonitor::spawn(Arc::clone(&events), || {
            known_settings(read_consistent_settings(
                || read_setting(Clipboard::IsHistoryEnabled),
                || read_setting(Clipboard::IsRoamingEnabled),
            )?)
        })?;
        let baseline = monitor.read()?;
        let watch = Self {
            worker: worker.clone(),
            events,
            monitor,
            baseline,
            invalid: std::cell::Cell::new(false),
            _not_send: PhantomData,
        };
        watch.recheck()?;
        Ok(watch)
    }

    pub fn diagnostic_unchanged(&self) -> bool {
        !self.invalid.get() && self.monitor.healthy() && self.events.load(Ordering::SeqCst) == 0
    }

    pub fn recheck(&self) -> Result<()> {
        require(
            self.diagnostic_unchanged(),
            ClipboardRefusal::Notification,
            "input settings watch retired",
        )?;
        self.invalid.set(true);
        self.worker.recheck().map_err(worker_refusal)?;
        require(
            self.monitor.read()? == self.baseline,
            ClipboardRefusal::Drift,
            "input settings changed",
        )?;
        self.worker.recheck().map_err(worker_refusal)?;
        require(
            self.monitor.healthy() && self.events.load(Ordering::SeqCst) == 0,
            ClipboardRefusal::Notification,
            "input settings watch changed",
        )?;
        self.invalid.set(false);
        Ok(())
    }
}

#[cfg(test)]
mod interactive;

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{bail, ensure};
    use std::cell::Cell;
    use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL, E_INVALIDARG};

    fn disabled_snapshot() -> ClipboardPrivacySnapshot {
        ClipboardPrivacySnapshot {
            history: SettingState::Disabled,
            roaming: SettingState::Disabled,
        }
    }

    fn classified<T>(result: Result<T>) -> ClipboardRefusal {
        let error = result
            .err()
            .expect("expected a clipboard privacy watch refusal");
        ClipboardRefusal::classify(&error)
    }

    #[test]
    fn input_only_stability_cannot_authorize_clipboard_access() {
        use SettingState::*;
        for history in [Disabled, Enabled, Unknown] {
            for roaming in [Disabled, Enabled, Unknown] {
                let pair = ClipboardPrivacySnapshot { history, roaming };
                assert_eq!(
                    known_settings(pair).is_ok(),
                    history != Unknown && roaming != Unknown
                );
                assert_eq!(
                    read_snapshot_with(|| history, || roaming).is_ok(),
                    pair == disabled_snapshot()
                );
                assert_eq!(
                    ClipboardWatchCore::new(pair, 0).is_ok(),
                    pair == disabled_snapshot()
                );
            }
        }
        let mut history = [Enabled, Disabled].into_iter();
        assert_eq!(
            classified(read_consistent_settings(
                || history.next().unwrap(),
                || Enabled
            )),
            ClipboardRefusal::Drift
        );
    }

    fn this_and_another_thread() -> (ThreadId, ThreadId) {
        let other = std::thread::spawn(|| std::thread::current().id());
        (std::thread::current().id(), other.join().unwrap())
    }

    fn valid(_: usize, _: &AtomicU64) -> Result<()> {
        Ok(())
    }

    fn disabled(_: usize, _: &AtomicU64) -> Result<ClipboardPrivacySnapshot> {
        Ok(disabled_snapshot())
    }

    /// Acquires a watch, or rechecks a new one on the thread `recheck`: the refusal, if any, and
    /// how often it checked the worker and read the settings. `worker` and `read` get the number
    /// of their call, from 1, and the notifications, `notified` of which came before. A refused
    /// recheck must stay refused when nothing is wrong any more.
    fn watch(
        recheck: Option<ThreadId>,
        notified: u64,
        worker: impl Fn(usize, &AtomicU64) -> Result<()>,
        read: impl Fn(usize, &AtomicU64) -> Result<ClipboardPrivacySnapshot>,
    ) -> (Option<ClipboardRefusal>, usize, usize) {
        let events = AtomicU64::new(notified);
        let (mut checks, mut reads) = (0, 0);
        let worker = || {
            checks += 1;
            worker(checks, &events)
        };
        let read = || {
            reads += 1;
            read(reads, &events)
        };
        let refusal = |result: Result<()>| result.err().map(|e| ClipboardRefusal::classify(&e));
        let refused = match recheck {
            None => refusal(run_acquire(&events, worker, read).map(drop)),
            Some(thread) => {
                let owner = std::thread::current().id();
                let mut core = ClipboardWatchCore::new(disabled_snapshot(), 0).unwrap();
                let refused = refusal(run_recheck(owner, thread, &mut core, &events, worker, read));
                assert_eq!(core.is_invalid(), refused.is_some());
                let invalid = refused.is_some().then_some(ClipboardRefusal::Invalid);
                let clean = AtomicU64::new(0);
                let again = run_recheck(
                    owner,
                    owner,
                    &mut core,
                    &clean,
                    || Ok(()),
                    || Ok(disabled_snapshot()),
                );
                assert_eq!(refusal(again), invalid);
                assert_eq!(refusal(core.verify(disabled_snapshot(), 0)), invalid);
                refused
            }
        };
        (refused, checks, reads)
    }

    #[test]
    fn a_look_beside_a_games_pictures_reads_nothing_new_and_a_failure_is_final() {
        // Which look fails, none with 9.
        let look = |ahead: bool, fails: usize| {
            let events = AtomicU64::new(0);
            let core = run_acquire(&events, || Ok(()), || Ok(disabled_snapshot())).unwrap();
            let (state, looks) = (RefCell::new(core), RefCell::new(Vec::new()));
            let one = |name: &'static str| {
                looks.borrow_mut().push(name);
                ensure!(looks.borrow().len() != fails, "{name}");
                Ok(())
            };
            let found = run_beside_feed(
                ahead,
                &state,
                || one("worker"),
                || one("feed"),
                || one("full"),
            );
            let invalid = state.borrow().is_invalid();
            (looks.take(), found.is_ok(), invalid)
        };
        let all = ["worker", "feed", "worker"];
        assert_eq!(look(true, 9), (all.to_vec(), true, false));
        for fails in 1..=all.len() {
            assert_eq!(look(true, fails), (all[..fails].to_vec(), false, true));
        }
        // Work, and a game without a stream.
        assert_eq!(look(false, 9), (vec!["full"], true, false));
        assert!(!look(false, 1).1);
    }

    /// Acquiring a watch, and rechecking one on its own thread.
    fn acquire_and_recheck() -> [Option<ThreadId>; 2] {
        [None, Some(std::thread::current().id())]
    }

    #[test]
    fn accepts_repeated_disabled_checks_and_brackets_worker_rechecks() {
        let events = AtomicU64::new(0);
        let calls = [const { Cell::new(0) }; 3];
        let count = |index: usize| calls[index].set(calls[index].get() + 1);
        let worker = || {
            count(0);
            Ok(())
        };
        let read = || {
            read_snapshot_with(
                || {
                    count(1);
                    SettingState::Disabled
                },
                || {
                    count(2);
                    SettingState::Disabled
                },
            )
        };
        let mut core = run_acquire(&events, worker, read).unwrap();
        let owner = std::thread::current().id();
        for round in 1..=4 {
            assert_eq!(
                calls.each_ref().map(Cell::get),
                [2, 4, 4].map(|n| n * round)
            );
            assert!(core.verify(disabled_snapshot(), 0).is_ok());
            assert!(!core.is_invalid());
            run_recheck(owner, owner, &mut core, &events, worker, read).unwrap();
        }
    }

    #[test]
    fn read_setting_distinguishes_disabled_enabled_and_unknown_errors() {
        assert_eq!(read_setting(|| Ok(false)), SettingState::Disabled);
        assert_eq!(read_setting(|| Ok(true)), SettingState::Enabled);
        for code in [E_ACCESSDENIED, E_FAIL, E_INVALIDARG] {
            assert_eq!(
                read_setting(|| Err(windows::core::Error::from_hresult(code))),
                SettingState::Unknown
            );
        }
    }

    #[test]
    fn settings_that_are_not_disabled_are_refused_for_their_reason() {
        use ClipboardRefusal::{
            HistoryEnabled, RoamingEnabled, SettingsQueryUnavailable as Unavailable,
        };
        use SettingState::*;
        for (history, roaming, refusal) in [
            (Enabled, Disabled, HistoryEnabled),
            (Enabled, Enabled, HistoryEnabled),
            (Enabled, Unknown, HistoryEnabled),
            (Disabled, Enabled, RoamingEnabled),
            (Disabled, Unknown, Unavailable),
            (Unknown, Disabled, Unavailable),
            (Unknown, Enabled, Unavailable),
            (Unknown, Unknown, Unavailable),
        ] {
            let bad = ClipboardPrivacySnapshot { history, roaming };
            assert_eq!(classified(validate_snapshot(bad)), refusal);
            assert_eq!(classified(ClipboardWatchCore::new(bad, 0)), refusal);
            for recheck in acquire_and_recheck() {
                // No notification came with it. It shows from the first or the second read.
                for from in [1, 2] {
                    let read = |call: usize, events: &AtomicU64| {
                        if call < from {
                            disabled(call, events)
                        } else {
                            Ok(bad)
                        }
                    };
                    assert_eq!(watch(recheck, 0, valid, read), (Some(refusal), 1, from));
                }
            }
        }
    }

    #[test]
    fn a_setting_that_changes_while_it_is_read_is_drift() {
        use SettingState::*;
        for recheck in acquire_and_recheck() {
            for (history, roaming) in [
                ([Disabled, Enabled], [Disabled; 2]),
                ([Disabled; 2], [Disabled, Unknown]),
            ] {
                let read = |_: usize, _: &AtomicU64| {
                    let (mut history, mut roaming) = (history.into_iter(), roaming.into_iter());
                    read_snapshot_with(|| history.next().unwrap(), || roaming.next().unwrap())
                };
                let drift = Some(ClipboardRefusal::Drift);
                assert_eq!(watch(recheck, 0, valid, read), (drift, 1, 1));
            }
        }
    }

    #[test]
    fn a_notification_at_any_point_is_refused() {
        let refusal = Some(ClipboardRefusal::Notification);
        for recheck in acquire_and_recheck() {
            // One before it starts, or two that end where they began: nothing is asked.
            for notified in [1, 2] {
                assert_eq!(watch(recheck, notified, valid, disabled), (refusal, 0, 0));
            }
            for at in [1, 2] {
                let read = |call: usize, events: &AtomicU64| {
                    events.fetch_add(u64::from(call == at), Ordering::SeqCst);
                    disabled(call, events)
                };
                assert_eq!(watch(recheck, 0, valid, read), (refusal, 1, at));
            }
            for (at, reads) in [(1, 0), (2, 2)] {
                let worker = |call: usize, events: &AtomicU64| {
                    events.fetch_add(u64::from(call == at), Ordering::SeqCst);
                    Ok(())
                };
                assert_eq!(watch(recheck, 0, worker, disabled), (refusal, at, reads));
            }
        }
    }

    #[test]
    fn a_lost_worker_a_failed_read_and_the_wrong_thread_are_refused() {
        for recheck in acquire_and_recheck() {
            for (at, reads) in [(1, 0), (2, 2)] {
                let worker = |call: usize, _: &AtomicU64| {
                    ensure!(call != at, "worker lost");
                    Ok(())
                };
                let lost = Some(ClipboardRefusal::WorkerIdentity);
                assert_eq!(watch(recheck, 0, worker, disabled), (lost, at, reads));
            }
            let unavailable = Some(ClipboardRefusal::SettingsQueryUnavailable);
            let read = |_: usize, _: &AtomicU64| bail!("clipboard query failed");
            assert_eq!(watch(recheck, 0, valid, read), (unavailable, 1, 1));
        }
        let (_, other) = this_and_another_thread();
        assert_eq!(
            watch(Some(other), 0, valid, disabled),
            (Some(ClipboardRefusal::WrongThread), 0, 0)
        );
    }

    #[test]
    fn subscription_guard_rejects_zero_token_and_revokes_in_reverse_on_owner_thread() {
        let (owner, other) = this_and_another_thread();
        let revoked = &RefCell::new(Vec::new());
        let subscribe = |owner, token| {
            SubscriptionGuard::new(owner, token, move |token| revoked.borrow_mut().push(token))
        };

        // Zero token is rejected without invoking revoke.
        assert_eq!(
            classified(subscribe(owner, 0)),
            ClipboardRefusal::InvalidSubscriptionToken
        );
        assert!(revoked.take().is_empty());

        // Two subscriptions drop in reverse order on the owner thread.
        {
            let _history = subscribe(owner, 11).unwrap();
            let _roaming = subscribe(owner, 22).unwrap();
        }
        assert_eq!(revoked.take(), [22, 11]);

        // Failed second subscription immediately revokes the first.
        let partial: Result<()> = (|| {
            let _history = subscribe(owner, 33)?;
            let _roaming = subscribe(owner, 0)?;
            Ok(())
        })();
        assert!(partial.is_err());
        assert_eq!(revoked.take(), [33]);

        // Guard whose owner does not match the dropping thread skips revoke.
        drop(subscribe(other, 44).unwrap());
        assert!(revoked.take().is_empty());
    }

    #[test]
    fn refusal_codes_are_fixed_labels_and_unknown_errors_are_generic() {
        let cases = [
            (ClipboardRefusal::WorkerIdentity, "worker_identity"),
            (ClipboardRefusal::Runtime, "runtime"),
            (
                ClipboardRefusal::HistorySubscription,
                "history_subscription",
            ),
            (
                ClipboardRefusal::RoamingSubscription,
                "roaming_subscription",
            ),
            (
                ClipboardRefusal::InvalidSubscriptionToken,
                "invalid_subscription_token",
            ),
            (
                ClipboardRefusal::SettingsQueryUnavailable,
                "settings_query_unavailable",
            ),
            (ClipboardRefusal::HistoryEnabled, "history_enabled"),
            (ClipboardRefusal::RoamingEnabled, "roaming_enabled"),
            (ClipboardRefusal::Notification, "notification"),
            (ClipboardRefusal::Drift, "drift"),
            (ClipboardRefusal::WrongThread, "wrong_thread"),
            (ClipboardRefusal::Invalid, "invalid"),
            (ClipboardRefusal::Unknown, "unknown"),
        ];
        for (refusal, code) in cases {
            assert_eq!(refusal.code(), code);
            assert_eq!(ClipboardRefusal::from_tag(refusal.tag()), Some(refusal));
            let error = refuse(refusal, "fixed clipboard privacy refusal");
            assert_eq!(ClipboardRefusal::classify(&error), refusal);
            assert_eq!(ClipboardRefusal::classify(&error).code(), code);
        }
        assert_eq!(ClipboardRefusal::from_tag(0), None);
        assert_eq!(ClipboardRefusal::from_tag(99), None);

        let unknown = anyhow::anyhow!("account S-1-5-21-secret clipboard content metadata");
        assert_eq!(
            ClipboardRefusal::classify(&unknown),
            ClipboardRefusal::Unknown
        );
        assert_eq!(
            ClipboardRefusal::classify(&unknown.context("identifier detail")),
            ClipboardRefusal::Unknown
        );
    }

    /// Fault 5 replay: during a slow child logon Windows' WinRT clipboard
    /// service may not answer immediately while both settings are off.
    /// Transient query unavailability is retried boundedly; enabled settings
    /// and privacy/identity failures stop at once.
    #[test]
    fn acquire_retries_when_windows_cannot_be_asked_yet_but_never_when_setting_is_on() {
        let pauses = [
            Duration::from_millis(10),
            Duration::from_millis(20),
            Duration::from_millis(40),
        ];
        // Transient unavailability clears on attempt 3.
        for transient in [
            ClipboardRefusal::Runtime,
            ClipboardRefusal::HistorySubscription,
            ClipboardRefusal::RoamingSubscription,
            ClipboardRefusal::SettingsQueryUnavailable,
        ] {
            assert!(transient.unavailable_yet(), "{transient:?}");
            let (mut tries, mut slept) = (0, Vec::new());
            let found = acquire_with_retry(
                Duration::from_secs(5),
                &pauses,
                |d| slept.push(d),
                || {
                    tries += 1;
                    if tries < 3 {
                        Err(refuse(transient, "not ready yet"))
                    } else {
                        Ok("ready")
                    }
                },
            );
            assert_eq!(found.unwrap(), "ready");
            assert_eq!(tries, 3);
            assert_eq!(slept, [pauses[0], pauses[1]]);
        }

        // Exhausted retries return the exact refusal.
        let (mut tries, mut slept) = (0, Vec::new());
        let failed: Result<()> = acquire_with_retry(
            Duration::from_secs(5),
            &pauses,
            |d| slept.push(d),
            || {
                tries += 1;
                Err(refuse(
                    ClipboardRefusal::SettingsQueryUnavailable,
                    "still unavailable",
                ))
            },
        );
        assert_eq!(
            classified(failed),
            ClipboardRefusal::SettingsQueryUnavailable
        );
        assert_eq!(tries, pauses.len() + 1);
        assert_eq!(slept, pauses);

        // Zero budget stops after the first attempt.
        let mut tries = 0;
        let zero: Result<()> = acquire_with_retry(
            Duration::ZERO,
            &pauses,
            |_| panic!("must not sleep past budget"),
            || {
                tries += 1;
                Err(refuse(ClipboardRefusal::Runtime, "timed out"))
            },
        );
        assert_eq!(classified(zero), ClipboardRefusal::Runtime);
        assert_eq!(tries, 1);

        // Enabled settings, notifications, drift and worker failures stop at once.
        for final_refusal in [
            ClipboardRefusal::HistoryEnabled,
            ClipboardRefusal::RoamingEnabled,
            ClipboardRefusal::Notification,
            ClipboardRefusal::Drift,
            ClipboardRefusal::WorkerIdentity,
            ClipboardRefusal::InvalidSubscriptionToken,
            ClipboardRefusal::WrongThread,
            ClipboardRefusal::Invalid,
            ClipboardRefusal::Unknown,
        ] {
            assert!(!final_refusal.unavailable_yet(), "{final_refusal:?}");
            let mut tries = 0;
            let stopped: Result<()> = acquire_with_retry(
                Duration::from_secs(5),
                &pauses,
                |_| panic!("must not retry {final_refusal:?}"),
                || {
                    tries += 1;
                    Err(refuse(final_refusal, "final refusal"))
                },
            );
            assert_eq!(classified(stopped), final_refusal);
            assert_eq!(tries, 1);
        }
    }

    #[test]
    fn clipboard_notification_checks_require_the_original_role_thread_and_live_monitor() {
        use WatchRole::{Diagnostic, VerifiedFeed};
        let (owner, other) = this_and_another_thread();
        let events = AtomicU64::new(0);
        let state = RefCell::new(ClipboardWatchCore::new(disabled_snapshot(), 0).unwrap());
        let check = |actual, expected, thread, healthy| {
            watch_unchanged(actual, expected, owner, thread, || healthy, &events, &state)
        };
        assert!(!check(Diagnostic, VerifiedFeed, owner, true));
        assert!(!check(VerifiedFeed, Diagnostic, owner, true));
        for role in [Diagnostic, VerifiedFeed] {
            assert!(check(role, role, owner, true));
            assert!(!check(role, role, other, true));
            assert!(!check(role, role, owner, false));
            events.store(1, Ordering::SeqCst);
            assert!(!check(role, role, owner, true));
            events.store(0, Ordering::SeqCst);
            let _guard = state.borrow_mut();
            assert!(!check(role, role, owner, true));
        }
        state.borrow_mut().invalidate();
        assert!(!check(Diagnostic, Diagnostic, owner, true));
        assert!(!check(VerifiedFeed, VerifiedFeed, owner, true));
    }

    #[test]
    fn prior_clipboard_events_cannot_be_a_new_quiet_baseline() {
        let owner = std::thread::current().id();
        let state = RefCell::new(ClipboardWatchCore::new(disabled_snapshot(), 1).unwrap());
        for role in [WatchRole::VerifiedFeed, WatchRole::Diagnostic] {
            assert!(!watch_unchanged(
                role,
                role,
                owner,
                owner,
                || true,
                &AtomicU64::new(0),
                &state
            ));
        }
    }
}
