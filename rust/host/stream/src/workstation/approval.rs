//! Local host admission only. The paired caller cannot supply a display
//! label, reply to a question or elect to skip a required prompt.

use crate::state::Shared;
use butterpollo_session::workstation::provider::{
    Coordinator, CoordinatorError, StartAttempt, WorkstationProvider, approval::PendingApproval,
};
use std::sync::{Arc, atomic::Ordering};

pub(super) fn local_only(host: &Shared) -> bool {
    crate::mcp_bridge::active_bridge(host).is_none_or(|bridge| {
        bridge
            .dispatcher()
            .console_idle(butterpollo_session::mcp_bridge::unix_time_ms())
    })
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
    let host = Arc::downgrade(host);
    let available = move || {
        idle.as_ref().is_some_and(|watch| watch.current())
            && host.upgrade().is_some_and(|host| {
                !host.stop.load(Ordering::Acquire)
                    && !host.restart.load(Ordering::Acquire)
                    && !host.sessions.is_poisoned()
                    && local_only(&host)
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
pub fn confirm_desktop(host: &Shared, revision: u64, id: &str) -> bool {
    let Some(snapshot) = host
        .paired
        .read()
        .ok()
        .and_then(|paired| host.work_access.snapshot(&paired.clients).ok())
    else {
        return false;
    };
    let Some(device) = snapshot.devices.iter().find(|d| d.enabled && d.id == id) else {
        return false;
    };
    if revision != snapshot.revision {
        return false;
    }
    let Some(idle) = host
        .sessions
        .try_lock()
        .ok()
        .and_then(|mut s| s.watch_idle())
    else {
        return false;
    };
    let host = host.clone();
    butterpollo_session::workstation::provider::approval::confirm_desktop(
        &device.name,
        move || {
            idle.current()
                && local_only(&host)
                && !host.sessions.is_poisoned()
                && !host.stop.load(Ordering::Acquire)
                && !host.restart.load(Ordering::Acquire)
        },
        |request| butterpollo_win_io::workstation::approval::show(request).is_ok(),
    )
}
