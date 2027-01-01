//! Local host admission only. The paired caller cannot supply a display
//! label, reply to a question or elect to skip a required prompt.

use crate::state::Shared;
use butterpollo_session::workstation::provider::{
    Coordinator, CoordinatorError, StartAttempt, WorkstationProvider, approval::PendingApproval,
};
use std::sync::{Arc, atomic::Ordering};

#[cfg(windows)]
use butterpollo_session::workstation::access::{AccessError, Snapshot};

#[cfg(all(test, windows))]
mod tests;

/// One uninterrupted local turn, even if an assistant obtained and gave
/// back control between two checks, or the bridge was replaced.
pub(crate) fn local_turn(host: &Shared) -> impl Fn(&Shared) -> bool + use<> {
    let current = |host: &Shared| {
        let turn = match crate::mcp_bridge::active_bridge(host) {
            None => None,
            Some(bridge) => Some(
                bridge
                    .dispatcher()
                    .console_idle_generation(butterpollo_session::mcp_bridge::unix_time_ms())?,
            ),
        };
        Some((host.mcp_installations.load(Ordering::Acquire), turn))
    };
    let initial = current(host);
    move |host| initial.is_some() && current(host) == initial
}

/// Call after reserving a paired start, resume, handoff or viewer. Return
/// immediately so no locks are held while the user reads the question.
/// Poll the handle before completing the same admission. Drop it on loss
/// of the requesting connection. Only Ok(None) needs no local answer.
pub fn prompt<P: WorkstationProvider>(
    host: &Shared,
    coordinator: &mut Coordinator<P>,
    attempt: StartAttempt,
) -> Result<Option<PendingApproval>, CoordinatorError> {
    // Neither a presentation in the isolated child nor the request itself
    // is a console stream. A regular host stream can capture or control the
    // console, so an intervening launch permanently invalidates the question.
    let idle = host
        .sessions
        .try_lock()
        .ok()
        .and_then(|mut s| s.watch_idle());
    let local = local_turn(host);
    let host = Arc::downgrade(host);
    let available = move || {
        idle.as_ref().is_some_and(|watch| watch.current())
            && host.upgrade().is_some_and(|host| {
                !host.stop.load(Ordering::Acquire)
                    && !host.restart.load(Ordering::Acquire)
                    && !host.sessions.is_poisoned()
                    && local(&host)
            })
    };
    let Some((request, pending)) = coordinator.prepare_local_approval(attempt, available)? else {
        return Ok(None);
    };
    if butterpollo_win_io::workstation::approval::show(request).is_err() {
        coordinator.cancel_start(attempt)?;
        return Err(CoordinatorError::ConfirmationRequired);
    }
    Ok(Some(pending))
}

/// Called before either console writer takes its management or pairing lock.
/// An ordinary stream starting even briefly invalidates this exact question.
/// The writer still checks the same journal revision and certificate-derived ID.
#[cfg(windows)]
pub fn confirm_desktop(
    host: &Shared,
    revision: u64,
    id: &str,
    caller: std::sync::Weak<()>,
) -> Result<(), AccessError> {
    let idle = host
        .sessions
        .try_lock()
        .ok()
        .and_then(|mut s| s.watch_idle())
        .ok_or(AccessError::Invalid)?;
    let local = local_turn(host);
    let host = host.clone();
    ask_desktop(
        revision,
        id,
        move || {
            if caller.strong_count() == 0
                || !idle.current()
                || !local(&host)
                || host.sessions.is_poisoned()
                || host.stop.load(Ordering::Acquire)
                || host.restart.load(Ordering::Acquire)
            {
                return Err(AccessError::Invalid);
            }
            let paired = host
                .paired
                .try_read()
                .map_err(|_| AccessError::Unavailable)?;
            host.work_access.snapshot(&paired.clients)
        },
        |request| butterpollo_win_io::workstation::approval::show(request).is_ok(),
    )
}

#[cfg(windows)]
fn ask_desktop(
    revision: u64,
    id: &str,
    read: impl Fn() -> Result<Snapshot, AccessError> + Send + Sync + 'static,
    show: impl FnOnce(butterpollo_session::workstation::provider::approval::ApprovalRequest) -> bool,
) -> Result<(), AccessError> {
    let key = id.to_owned();
    let question = move || {
        let snapshot = read()?;
        if snapshot.revision != revision {
            return Err(AccessError::Conflict);
        }
        let device = snapshot
            .devices
            .iter()
            .find(|d| d.enabled && d.id == key)
            .ok_or(AccessError::Conflict)?;
        let duplicate = snapshot
            .devices
            .iter()
            .any(|d| d.id != key && d.name.eq_ignore_ascii_case(&device.name));
        Ok((device.name.clone(), duplicate))
    };
    let (name, duplicate) = question()?;
    let expected = (name.clone(), duplicate);
    let allowed = butterpollo_session::workstation::provider::approval::confirm_desktop(
        &name,
        id.get(..8).ok_or(AccessError::Invalid)?,
        duplicate,
        move || question().is_ok_and(|current| current == expected),
        show,
    );
    allowed.then_some(()).ok_or(AccessError::Invalid)
}
