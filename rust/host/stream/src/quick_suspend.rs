//! Quick Suspend on the host: a device or the console pauses the running
//! game's process tree and resumes it later, also from another device.
//!
//! A suspend picks the processes (`butterpollo_session::quick_suspend::policy`),
//! writes the write-ahead journal and starts the watchdog
//! (`butterpollo_win_io::process::suspend_watch`) before the first process is
//! suspended, and resumes what it suspended if any process refuses. A resume
//! undoes it from the journal; so does the end of the session, the game's
//! stop, the grace period running out, the next stream of the game and a
//! clean shutdown (`resume_for`). The stream stays connected meanwhile and
//! shows the game's last frame; a device that asked learns the state from
//! `0x554B` (`stream::control::quick_suspend`) or the native API.
//!
//! Lock order: the tracker's lock is taken after `launch_transition` and the
//! session mutex and before `current_app`; nothing calls in while holding it.
pub mod switch;

use crate::state::Host;
use butterpollo_session::{
    quick_suspend::{
        Journal, Record, Recovery, Thaw, journal,
        policy::{self, Refused},
        recover,
    },
    state::Client,
};
use butterpollo_win_io::process::{suspend, suspend_watch};
use rubylight_native_api::quick_suspend::{QuickSuspendStatus, SuspendState};
use rubylight_protocol::quick_suspend::{HostState, Name, Reason, State};
use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// The suspended game, if any, and a count of state changes the control
/// streams follow.
#[derive(Default)]
pub struct Tracker {
    suspended: Mutex<Option<Suspended>>,
    /// The one journal belongs to this game until the foreground game exits.
    /// When both are needed, always take `suspended` before `parked`.
    parked: Mutex<Option<Box<switch::Parked>>>,
    /// Whether `suspended` holds a game, for [`Self::suspended_now`].
    paused: AtomicBool,
    revision: AtomicU64,
    /// A Quit waiting for a second launch must never follow it back to the first game.
    returns: AtomicU64,
}

struct Suspended {
    /// A failed freeze or thaw keeps only records still needing recovery.
    /// That recovery journal cannot hold a whole game for a second launch.
    complete: bool,
    journal: Journal,
    /// The processes that were suspended.
    count: usize,
    /// The device (or the console) that suspended it.
    by: String,
    /// Generation of the running app frozen by this entry.
    generation: String,
}

impl Tracker {
    fn lock(&self) -> MutexGuard<'_, Option<Suspended>> {
        self.suspended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    /// Moves on every change of the state, for the control streams to push it.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    /// Capture before asking a launch to stop, compare under the launch lock.
    /// A change means the previous game has taken over from the one being quit.
    pub fn returns(&self) -> u64 {
        self.returns.load(Ordering::Acquire)
    }
    /// `slot`, still locked, holds another state now.
    fn changed(&self, slot: &Option<Suspended>) -> u64 {
        self.paused.store(slot.is_some(), Ordering::Release);
        self.revision.fetch_add(1, Ordering::AcqRel) + 1
    }
    /// Whether a game is suspended, once a suspend or resume in progress is through: what decides
    /// whether an app or its display stays must not miss one that is just being suspended.
    pub fn suspended(&self) -> bool {
        self.lock().is_some()
    }
    /// [`Self::suspended`] as of the last suspend or resume that finished, without waiting for one
    /// in progress. For the threads that carry the devices' input: a suspend or resume holds the
    /// lock while it writes the journal and the watchdog process starts or ends.
    pub fn suspended_now(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
    #[cfg(test)]
    pub(crate) fn set_suspended_for_test(&self, title: &str) {
        let mut slot = self.lock();
        *slot = Some(Suspended {
            complete: true,
            journal: Journal::new((1, 1), title, 1),
            count: 1,
            by: "test".into(),
            generation: String::new(),
        });
        let _ = self.changed(&slot);
    }
    #[cfg(test)]
    pub(crate) fn clear_suspended_for_test(&self) {
        let mut slot = self.lock();
        *slot = None;
        let _ = self.changed(&slot);
    }
}

/// How long a Quick-Suspended game keeps its retained virtual display while
/// disconnected (`dd_paused_virtual_display_timeout_secs`; 0 = indefinitely). Displays stay as they
/// are until then: changing them under a game whose threads are suspended can cost it its swap
/// chain or its Direct3D device when it resumes.
/// A Mac's other displays come back all the same (`display_session/pause.rs`).
pub(crate) fn paused_display_timeout(
    config: &butterpollo_config::config::Config,
) -> Option<std::time::Duration> {
    let seconds = config
        .integer("dd_paused_virtual_display_timeout_secs", 7200)
        .max(0);
    (seconds != 0).then(|| std::time::Duration::from_secs(seconds as u64))
}

/// Who asks.
#[derive(Clone, Copy)]
pub enum Who<'a> {
    /// A paired device: the session's owner, or one with Host control.
    Device(&'a Client),
    /// The console's administrator.
    Console,
}

/// The game's state as a device or the console sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub reason: Reason,
    /// Plain English for `reason`, None with [`Reason::None`]. It may name any program of the PC:
    /// for the console only.
    pub message: Option<String>,
    /// The same for a device, without any program's name but an anti-cheat's.
    pub device_message: Option<String>,
    /// The anti-cheat's name, only with [`Reason::AntiCheatDetected`].
    pub anti_cheat: Option<String>,
    pub app_title: Option<String>,
    pub suspended_count: u16,
    pub suspended_since_unix_ms: u64,
    pub suspended_by: Option<String>,
}

impl Status {
    fn new(state: State, reason: Reason, app_title: Option<String>) -> Self {
        let refused = (reason != Reason::None).then_some(Refused {
            reason,
            program: None,
        });
        Self {
            state,
            reason,
            message: refused.as_ref().map(policy::message),
            device_message: refused.as_ref().map(policy::message_for_device),
            anti_cheat: None,
            app_title,
            suspended_count: 0,
            suspended_since_unix_ms: 0,
            suspended_by: None,
        }
    }
    fn refused(refused: &Refused, app_title: Option<String>) -> Self {
        Self {
            message: Some(policy::message(refused)),
            device_message: Some(policy::message_for_device(refused)),
            anti_cheat: (refused.reason == Reason::AntiCheatDetected)
                .then(|| refused.program.clone())
                .flatten(),
            ..Self::new(State::Refused, refused.reason, app_title)
        }
    }
    /// The `0x554B` state report answering `request_id` (0: no request).
    pub fn wire(&self, request_id: u32) -> HostState {
        HostState {
            flags: 0,
            request_id,
            state: self.state,
            reason: self.reason,
            suspended_count: self.suspended_count,
            suspended_since_unix_ms: self.suspended_since_unix_ms,
            anti_cheat: Name::new(self.anti_cheat.as_deref().unwrap_or_default()),
        }
    }
    /// The native API's answer to a device.
    pub fn for_device(&self) -> QuickSuspendStatus {
        QuickSuspendStatus {
            message: self.device_message.clone(),
            ..self.for_console()
        }
    }
    /// The console's answer, in the native API's form.
    pub fn for_console(&self) -> QuickSuspendStatus {
        QuickSuspendStatus {
            state: match self.state {
                State::Unavailable => SuspendState::Unavailable,
                State::Ready => SuspendState::Ready,
                State::Suspended => SuspendState::Suspended,
                State::Resuming => SuspendState::Resuming,
                State::Refused => SuspendState::Refused,
            },
            reason: self.reason.as_str().to_owned(),
            message: self.message.clone(),
            anti_cheat: self.anti_cheat.clone(),
            app_title: self.app_title.clone(),
            suspended_count: u32::from(self.suspended_count),
            suspended_since_unix_ms: (self.state == State::Suspended)
                .then_some(self.suspended_since_unix_ms),
            suspended_by: self.suspended_by.clone(),
            pause_and_play: None,
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

fn enabled(h: &Host) -> bool {
    crate::extensions::quick_suspend(&h.config.read().unwrap_or_else(PoisonError::into_inner))
}

fn suspended_status(suspended: &Suspended) -> Status {
    Status {
        suspended_count: suspended.count.min(usize::from(u16::MAX)) as u16,
        suspended_since_unix_ms: suspended.journal.since_unix_ms,
        suspended_by: Some(suspended.by.clone()),
        ..Status::new(
            State::Suspended,
            Reason::None,
            Some(suspended.journal.app_title.clone()),
        )
    }
}

/// The running game's title, whether it has a process Quick Suspend could
/// start from, and whether it is a split-games pair.
fn running_game(h: &Host) -> Option<(String, bool, bool)> {
    let app = h.current_app.lock().unwrap_or_else(PoisonError::into_inner);
    let app = app.as_ref()?;
    Some((app.name.clone(), app.has_game_process(), app.is_pair()))
}

/// The state now. Suspended stays visible while the setting is off, so the
/// game can still be resumed.
pub fn status(h: &Host) -> Status {
    status_with_revision(h).0
}

/// The state now paired with the revision captured under the tracker lock, so
/// control-stream answers never stamp an older snapshot with a newer concurrent
/// transition's revision.
pub(crate) fn status_with_revision(h: &Host) -> (Status, u64) {
    let (suspended, revision) = {
        let slot = h.quick_suspend.lock();
        (
            slot.as_ref().map(suspended_status),
            h.quick_suspend.revision(),
        )
    };
    if let Some(status) = suspended {
        return (status, revision);
    }
    let game = running_game(h);
    let title = game.as_ref().map(|(title, _, _)| title.clone());
    if switch::occupied(h) {
        return (
            Status::new(State::Unavailable, Reason::SessionBusy, title),
            revision,
        );
    }
    if !enabled(h) {
        return (
            Status::new(State::Unavailable, Reason::DisabledForApp, title),
            revision,
        );
    }
    let status = match game {
        None => Status::new(State::Unavailable, Reason::NoSession, None),
        Some((_, _, true)) => Status::new(State::Unavailable, Reason::CoopSession, title),
        Some((_, false, false)) => Status::new(State::Unavailable, Reason::NoOwnedProcess, title),
        Some((_, true, false)) => Status::new(State::Ready, Reason::None, title),
    };
    (status, revision)
}

/// Whether `who` may suspend or resume the session's game: the console, a
/// device with Host control, or the device that owns the session and may
/// launch apps.
fn permitted(h: &Host, who: Who<'_>) -> Result<String, Reason> {
    let owner = session_owner_for(h, who);
    permitted_for_owner(who, owner.as_deref())
}

fn session_owner_for(h: &Host, who: Who<'_>) -> Option<String> {
    match who {
        Who::Device(client) if !butterpollo_session::native::host_control(client) => {
            let app_owner = h
                .current_app
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .filter(|app| !app.owner.is_empty())
                .map(|app| app.owner.clone());
            app_owner.or_else(|| h.with_session(|machine, _, _| machine.owner().map(str::to_owned)))
        }
        _ => None,
    }
}

fn permitted_for_owner(who: Who<'_>, owner: Option<&str>) -> Result<String, Reason> {
    let client = match who {
        Who::Console => return Ok("the console".into()),
        Who::Device(client) => client,
    };
    if butterpollo_session::native::host_control(client) {
        return Ok(client.name.clone());
    }
    let owns = owner.is_some_and(|owner| crate::device_access::same_device(owner, &client.uuid));
    if owns && client.allows(butterpollo_session::native::LAUNCH) {
        Ok(client.name.clone())
    } else {
        Err(Reason::NotOwner)
    }
}

/// Whether a pending launch is still waiting for its client (matches `Launch::live`).
fn pending_live(launch: &crate::state::Launch) -> bool {
    if launch.preparing.load(Ordering::Acquire) {
        return true;
    }
    let age = launch.created.elapsed();
    let leased = launch.claimed_until.is_some_and(|until| {
        std::time::Instant::now() < until && age < butterpollo_session::session::CLAIM_LIMIT
    });
    age < butterpollo_session::session::LAUNCH_WAIT || leased
}

/// Guests or a co-op session share the game: pausing it would pause theirs.
fn shared(h: &Host) -> Option<Reason> {
    if h.current_app
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(crate::process::RunningApp::is_pair)
    {
        return Some(Reason::CoopSession);
    }
    let session_reason = {
        let sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let active = sessions.active.values().map(|session| &session.launch);
        let pending = sessions
            .pending
            .values()
            .filter(|launch| pending_live(launch));
        let mut launches = active.chain(pending);
        if launches.clone().any(|launch| launch.nucleus.is_some()) {
            Some(Reason::CoopSession)
        } else if launches.any(|launch| launch.guest().is_some()) {
            Some(Reason::GuestsActive)
        } else {
            None
        }
    };
    if session_reason.is_some() {
        return session_reason;
    }
    let browser_guests = h.webrtc_service().is_some_and(|svc| {
        svc.guests_status()
            .get("guests")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
    });
    browser_guests.then_some(Reason::GuestsActive)
}

fn refusal(reason: Reason) -> Refused {
    Refused {
        reason,
        program: None,
    }
}

/// Only offer a Couch menu action to a device allowed to perform it.
/// A game already paused must still be resumable after a settings change.
pub(crate) fn menu_paused(h: &Host, client: &Client) -> Option<bool> {
    if !enabled(h) && !h.quick_suspend.suspended_now() {
        return None;
    }
    permitted(h, Who::Device(client)).ok()?;
    match status(h).state {
        State::Ready if shared(h).is_none() => Some(false),
        State::Suspended => Some(true),
        _ => None,
    }
}

/// Suspend the running game for `who`. A repeat while suspended answers the
/// state; a refusal changes nothing and says why.
pub fn suspend(h: &Host, who: Who<'_>) -> Status {
    suspend_with_revision(h, who).0
}

/// Like [`suspend`], returning the revision corresponding to the reported state.
pub(crate) fn suspend_with_revision(h: &Host, who: Who<'_>) -> (Status, u64) {
    let revision_before = h.quick_suspend.revision();
    let title = running_game(h).map(|(title, _, _)| title);
    let outcome = (|| -> Result<(Status, u64), Refused> {
        if !enabled(h) {
            return Err(refusal(Reason::DisabledForApp));
        }
        let by = permitted(h, who).map_err(refusal)?;
        // A launch or a session end must not run beside it.
        let _transition = h.transition().map_err(|_| refusal(Reason::SessionBusy))?;
        if let Some(reason) = shared(h) {
            return Err(refusal(reason));
        }
        if h.stop.load(Ordering::Acquire) {
            return Err(refusal(Reason::SessionBusy));
        }
        let mut slot = h.quick_suspend.lock();
        if switch::occupied(h) {
            return Err(refusal(Reason::SessionBusy));
        }
        if let Some(suspended) = slot.as_ref() {
            return Ok((suspended_status(suspended), h.quick_suspend.revision()));
        }
        let check_post_freeze_stop = |generation: &str| {
            let stopping = h.with_session(|machine, _, _| {
                machine.state() == rubylight_native_api::session::State::Stopping
            });
            let app_gone_or_replaced = {
                let current = h.current_app.lock().unwrap_or_else(PoisonError::into_inner);
                current
                    .as_ref()
                    .is_none_or(|app| app.generation != generation)
            };
            h.stop.load(Ordering::Acquire) || stopping || app_gone_or_replaced
        };
        let suspended = match freeze(h, by, &mut suspend::Thaw) {
            Ok(suspended) => suspended,
            Err((refused, Some(leftover))) => {
                let generation = leftover.generation.clone();
                *slot = Some(*leftover);
                let _ = h.quick_suspend.changed(&slot);
                drop(slot);
                if check_post_freeze_stop(&generation) {
                    thaw(h, "the session ends");
                }
                return Err(refused);
            }
            Err((refused, None)) => return Err(refused),
        };
        let generation = suspended.generation.clone();
        let answer = suspended_status(&suspended);
        *slot = Some(suspended);
        let revision = h.quick_suspend.changed(&slot);
        drop(slot);
        // A teardown or host shutdown that runs without `launch_transition` may have
        // entered Stopping (or already finished and cleared `current_app`) while we froze:
        // thaw immediately so frozen PIDs are never orphaned on an idle or stopping host.
        if check_post_freeze_stop(&generation) {
            thaw(h, "the session ends");
            return Err(refusal(Reason::SessionBusy));
        }
        Ok((answer, revision))
    })();
    outcome.unwrap_or_else(|refused| {
        tracing::info!(
            reason = refused.reason.as_str(),
            program = refused.program.as_deref().unwrap_or(""),
            "Quick Suspend refused"
        );
        (Status::refused(&refused, title), revision_before)
    })
}

fn filter_session_processes(
    all: &[butterpollo_session::steam::Process],
    mut same_session: impl FnMut(u32) -> bool,
) -> Vec<butterpollo_session::steam::Process> {
    all.iter()
        .filter(|process| same_session(process.pid))
        .cloned()
        .collect()
}

/// Pick, journal and suspend the game's processes. What was suspended is
/// resumed again when a later process refuses. If any process cannot be resumed
/// during rollback, the still-frozen remainder is returned alongside the
/// refusal so the caller stores it in the tracker slot for later resume retries.
fn freeze(
    h: &Host,
    by: String,
    thaw: &mut impl Thaw,
) -> Result<Suspended, (Refused, Option<Box<Suspended>>)> {
    let os = |error: anyhow::Error| {
        tracing::warn!(error = %format!("{error:#}"), "Quick Suspend failed");
        (refusal(Reason::IoOrOsError), None)
    };
    leftovers(h, thaw).map_err(|refused| (refused, None))?;
    // Listed once before `current_app` is locked, as every owner of that lock does.
    let (plan, title, generation) = process_plan(h).map_err(|r| (r, None))?;
    let mut journal = Journal::new(suspend_watch::me(), &title, now_ms());
    journal.processes = plan
        .targets
        .iter()
        .map(|target| Record {
            pid: target.pid,
            started: target.started,
            name: target.name.clone(),
        })
        .collect();
    // Write-ahead: on disk, and the watchdog running, before the first suspend.
    suspend_watch::lock(&h.directory)
        .and_then(|_lock| journal::save(&h.directory, &journal))
        .map_err(os)?;
    if let Err(error) = suspend_watch::watch(&h.directory) {
        forget(h);
        return Err(os(error));
    }
    let mut done: Vec<&Record> = Vec::new();
    for record in &journal.processes {
        match suspend::suspend(record.pid, record.started) {
            Ok(()) => done.push(record),
            // It exited since the list: nothing to pause.
            Err(suspend::SuspendError::Gone) => {}
            Err(error) => {
                tracing::warn!(pid = record.pid, program = record.name, %error, "Quick Suspend: a process refused; resuming the rest");
                let mut undone = journal.clone();
                undone.processes = done.iter().map(|record| (*record).clone()).collect();
                let recovery = recover(&undone, thaw);
                let leftover = if settle(h, &undone, &recovery, "a suspend failed partway") {
                    None
                } else {
                    let mut remaining = undone;
                    remaining.processes = recovery
                        .failed
                        .iter()
                        .map(|(record, _)| record.clone())
                        .collect();
                    let count = remaining.processes.len();
                    Some(Box::new(Suspended {
                        complete: false,
                        journal: remaining,
                        count,
                        by,
                        generation,
                    }))
                };
                let reason = match error {
                    suspend::SuspendError::Protected => Reason::ProtectedProcess,
                    _ => Reason::IoOrOsError,
                };
                return Err((
                    Refused {
                        reason,
                        program: Some(record.name.clone()),
                    },
                    leftover,
                ));
            }
        }
    }
    if done.is_empty() {
        forget(h);
        return Err((refusal(Reason::NoOwnedProcess), None));
    }
    let count = done.len();
    tracing::info!(
        game = title,
        processes = count,
        by,
        left_running = plan.left_running.join(", "),
        "Quick Suspend: the game is suspended"
    );
    Ok(Suspended {
        complete: true,
        journal,
        count,
        by,
        generation,
    })
}

/// The same ownership, process identity and anti-cheat checks gate the offer and the pause.
fn process_plan(h: &Host) -> Result<(policy::Plan, String, String), Refused> {
    let current_session =
        butterpollo_win_io::process::current_session().map_err(|_| refusal(Reason::IoOrOsError))?;
    let all = butterpollo_win_io::process::processes().map_err(|_| refusal(Reason::IoOrOsError))?;
    let session = filter_session_processes(&all, |pid| {
        butterpollo_win_io::process::process_session(pid).ok() == Some(current_session)
    });
    let (roots, title, generation) = {
        let app = h.current_app.lock().unwrap_or_else(PoisonError::into_inner);
        let app = app.as_ref().ok_or_else(|| refusal(Reason::NoSession))?;
        let roots = app
            .suspend_roots(&session)
            .map_err(|_| refusal(Reason::NoOwnedProcess))?;
        (roots, app.name.clone(), app.generation.clone())
    };
    let plan = plan_for_roots(&roots, &all, std::process::id())?;
    Ok((plan, title, generation))
}

/// A live protected root that has not appeared in the snapshot yet still
/// reports [`Reason::ProtectedProcess`].
fn plan_for_roots(
    roots: &std::collections::BTreeMap<u32, u64>,
    all: &[butterpollo_session::steam::Process],
    host_pid: u32,
) -> Result<policy::Plan, Refused> {
    match policy::plan(roots, all, host_pid) {
        Ok(plan) => Ok(plan),
        Err(refused)
            if refused.reason == Reason::NoOwnedProcess
                && roots.iter().any(|(&pid, &started)| {
                    started == 0 && !all.iter().any(|p| p.pid == pid && p.started != 0)
                }) =>
        {
            let program = roots
                .iter()
                .filter(|&(_, &started)| started == 0)
                .find_map(|(&pid, _)| all.iter().find(|p| p.pid == pid).map(|p| p.name.clone()));
            Err(Refused {
                reason: Reason::ProtectedProcess,
                program,
            })
        }
        Err(refused) => Err(refused),
    }
}

/// A journal an earlier resume left behind (what it could not resume) is
/// tried again before anything else is suspended; while any of it stays
/// suspended nothing new is, so its records are never written over.
fn leftovers(h: &Host, thaw: &mut impl Thaw) -> Result<(), Refused> {
    let left = suspend_watch::lock(&h.directory).and_then(|_lock| journal::load(&h.directory));
    let left = match left {
        Ok(Some(left)) => left,
        Ok(None) => return Ok(()),
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "Quick Suspend: the journal cannot be read");
            return Err(refusal(Reason::IoOrOsError));
        }
    };
    let recovery = recover(&left, thaw);
    if settle(h, &left, &recovery, "a suspend starts") {
        Ok(())
    } else {
        Err(Refused {
            reason: Reason::IoOrOsError,
            program: recovery
                .failed
                .first()
                .map(|(record, _)| record.name.clone()),
        })
    }
}

/// After a resume of `journal`'s processes: when every one runs again the
/// journal goes, and the watchdog with it; otherwise what failed stays on
/// disk, with the watchdog, for it and the next start, and the console says
/// so. True when every process runs again.
fn settle(h: &Host, journal: &Journal, recovery: &Recovery, why: &str) -> bool {
    if recovery.complete() {
        forget(h);
        return true;
    }
    let mut left = journal.clone();
    left.processes = recovery
        .failed
        .iter()
        .map(|(record, _)| record.clone())
        .collect();
    for (record, error) in &recovery.failed {
        tracing::error!(
            pid = record.pid,
            program = record.name,
            error,
            why,
            "Quick Suspend: a process could not be resumed; the watchdog and the next start try again"
        );
    }
    let saved =
        suspend_watch::lock(&h.directory).and_then(|_lock| journal::save(&h.directory, &left));
    if let Err(error) = saved {
        tracing::error!(error = %format!("{error:#}"), "Quick Suspend: the journal could not be updated");
    }
    h.warnings.event(
        "quick_suspend_resume",
        "A paused game could not be resumed completely; Rubylight tries again when it starts.",
        std::time::Duration::from_secs(600),
    );
    false
}

/// Clear the journal and let the watchdog go: nothing is suspended.
fn forget(h: &Host) {
    let removed = suspend_watch::lock(&h.directory).and_then(|_lock| journal::remove(&h.directory));
    match removed {
        Ok(()) => suspend_watch::release(),
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "Quick Suspend: the journal could not be removed; the next start clears it")
        }
    }
}

/// Resume the suspended game for `who`. Without one it answers the state; a
/// process that stays suspended answers a refusal naming it.
pub fn resume(h: &Host, who: Who<'_>) -> Status {
    resume_with_revision(h, who).0
}

/// Like [`resume`], returning the revision corresponding to the reported state.
pub(crate) fn resume_with_revision(h: &Host, who: Who<'_>) -> (Status, u64) {
    resume_with_rev(h, who, &mut suspend::Thaw)
}

#[cfg(test)]
fn resume_with(h: &Host, who: Who<'_>, thaw: &mut impl Thaw) -> Status {
    resume_with_rev(h, who, thaw).0
}

#[derive(Debug, PartialEq, Eq)]
enum ThawError {
    Denied(Reason),
    Failed(String),
}

fn resume_with_rev(h: &Host, who: Who<'_>, thaw: &mut impl Thaw) -> (Status, u64) {
    let revision_before = h.quick_suspend.revision();
    let title = || running_game(h).map(|(title, _, _)| title);
    // Read the session owner before locking `quick_suspend` (lock order:
    // `session` before `quick_suspend`), then check permission inside
    // `thaw_with` while holding `quick_suspend` so a concurrent suspend cannot
    // race between a `suspended()` check and thawing.
    let owner = session_owner_for(h, who);
    match thaw_with(h, "resumed", Some((who, owner.as_deref())), thaw) {
        Ok(()) => status_with_revision(h),
        Err(ThawError::Denied(reason)) => {
            (Status::refused(&refusal(reason), title()), revision_before)
        }
        Err(ThawError::Failed(failed)) => {
            let refused = Refused {
                reason: Reason::IoOrOsError,
                program: Some(failed),
            };
            (Status::refused(&refused, title()), revision_before)
        }
    }
}

/// Resume the suspended game because `why` (the session ends, the game stops,
/// a stream of it starts, the host shuts down). Nothing when none is.
pub fn resume_for(h: &Host, why: &str) {
    thaw(h, why);
}

fn thaw(h: &Host, why: &str) {
    let _ = thaw_with(h, why, None, &mut suspend::Thaw);
}

/// Resume the suspended game, if any. `Err(ThawError::Denied(_))` leaves the
/// suspended state untouched when `caller` may not resume it;
/// `Err(ThawError::Failed(_))` names a process that stays suspended, kept in
/// the journal for the watchdog and the next start, and still shown as
/// suspended so a resume or the end of the session tries again.
fn thaw_with(
    h: &Host,
    why: &str,
    caller: Option<(Who<'_>, Option<&str>)>,
    thaw: &mut impl Thaw,
) -> Result<(), ThawError> {
    let mut slot = h.quick_suspend.lock();
    if slot.is_none() {
        // This is a live journal, not a leftover from a previous host. Automatic
        // resume belongs to the foreground game; it must not wake the other one.
        if switch::occupied(h) {
            return if caller.is_none() {
                Ok(())
            } else {
                Err(ThawError::Denied(Reason::SessionBusy))
            };
        }
        if !h
            .directory
            .join(butterpollo_session::quick_suspend::FILE)
            .exists()
        {
            return Ok(());
        }
        if let Some((who, owner)) = caller {
            permitted_for_owner(who, owner).map_err(ThawError::Denied)?;
        }
        return match leftovers(h, thaw) {
            Ok(()) => Ok(()),
            Err(refused) => Err(ThawError::Failed(refused.program.unwrap_or_default())),
        };
    }
    if let Some((who, owner)) = caller {
        permitted_for_owner(who, owner).map_err(ThawError::Denied)?;
    }
    let Some(mut suspended) = slot.take() else {
        return Ok(());
    };
    let recovery = recover(&suspended.journal, thaw);
    let outcome = if settle(h, &suspended.journal, &recovery, why) {
        tracing::info!(
            game = suspended.journal.app_title,
            processes = recovery.resumed.len(),
            why,
            "Quick Suspend: the game runs again"
        );
        Ok(())
    } else {
        let failed = recovery
            .failed
            .first()
            .map(|(record, _)| record.name.clone())
            .unwrap_or_default();
        suspended.journal.processes = recovery
            .failed
            .iter()
            .map(|(record, _)| record.clone())
            .collect();
        suspended.complete = false;
        suspended.count = suspended.journal.processes.len();
        *slot = Some(suspended);
        Err(ThawError::Failed(failed))
    };
    let _ = h.quick_suspend.changed(&slot);
    drop(slot);
    outcome
}

/// Housekeeping: a suspended game whose processes all ended (closed from the
/// PC's task manager, or the PC's session ended) is suspended no more.
pub fn tick(h: &Host) {
    let mut slot = h.quick_suspend.lock();
    let ended = slot.as_ref().is_some_and(|suspended| {
        !suspended
            .journal
            .processes
            .iter()
            .any(|record| suspend::alive(record.pid, record.started))
    });
    if ended {
        slot.take();
        forget(h);
        let _ = h.quick_suspend.changed(&slot);
        drop(slot);
        tracing::info!("Quick Suspend: the suspended game ended");
    }
}

#[cfg(test)]
mod tests;
