//! Local host admission only. The paired caller cannot supply a display
//! label, reply to a question or elect to skip a required prompt.

use crate::state::Shared;
use butterpollo_session::workstation::provider::{
    Coordinator, CoordinatorError, StartAttempt, WorkstationProvider, approval::PendingApproval,
};
use std::sync::{Arc, atomic::Ordering};

use butterpollo_session::workstation::access::{AccessError, Grant, Snapshot};
use butterpollo_session::workstation::provider::approval::recently_declined;

#[cfg(test)]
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
    let idle = host
        .sessions
        .try_lock()
        .ok()
        .and_then(|mut s| s.watch_idle());
    move |host| {
        idle.as_ref().is_some_and(|watch| watch.current())
            && !host.sessions.is_poisoned()
            && !host.stop.load(Ordering::Acquire)
            && !host.restart.load(Ordering::Acquire)
            && initial.is_some()
            && current(host) == initial
    }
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
    let local = local_turn(host);
    let host = Arc::downgrade(host);
    let available = move || host.upgrade().is_some_and(|host| local(&host));
    let Some((request, pending)) = coordinator.prepare_local_approval(attempt, available)? else {
        return Ok(None);
    };
    if request.cooling_down() || butterpollo_win_io::workstation::approval::show(request).is_err() {
        coordinator.cancel_start(attempt)?;
        return Err(CoordinatorError::ConfirmationRequired);
    }
    Ok(Some(pending))
}

#[derive(Debug, PartialEq, Eq)]
pub enum DesktopConsent {
    Allowed,
    CoolingDown,
}

/// Called before either console writer takes its management or pairing lock.
/// An ordinary stream starting even briefly invalidates this exact question.
/// The writer still checks the same journal revision and certificate-derived ID.
pub fn confirm_desktop(
    host: &Shared,
    revision: u64,
    id: &str,
    grant: Grant,
    caller: std::sync::Weak<()>,
) -> Result<DesktopConsent, AccessError> {
    let local = local_turn(host);
    let pairs = || host.paired.try_read().map_err(|_| AccessError::Unavailable);
    let paired = pairs()?.watch_pairing();
    let access = host.work_access.watch_changes();
    let h = host.clone();
    ask_desktop(
        revision,
        id,
        grant,
        || host.work_access.snapshot(&pairs()?.clients),
        move || caller.strong_count() != 0 && paired() && access() && local(&h),
        #[cfg(windows)]
        |request| butterpollo_win_io::workstation::approval::show(request).is_ok(),
        #[cfg(not(windows))]
        |_| false,
    )
}

fn ask_desktop(
    revision: u64,
    id: &str,
    grant: Grant,
    read: impl Fn() -> Result<Snapshot, AccessError>,
    current: impl Fn() -> bool + Send + Sync + 'static,
    show: impl FnOnce(butterpollo_session::workstation::provider::approval::ApprovalRequest) -> bool,
) -> Result<DesktopConsent, AccessError> {
    let question = || {
        let snapshot = read()?;
        if snapshot.revision != revision {
            return Err(AccessError::Conflict);
        }
        let device = snapshot
            .devices
            .iter()
            .find(|d| d.enabled && d.id == id)
            .ok_or(AccessError::Conflict)?;
        let label = device.name.to_lowercase();
        let duplicate = snapshot
            .devices
            .iter()
            .any(|d| d.id != id && d.name.to_lowercase() == label);
        Ok((device.name.clone(), duplicate, device.grant))
    };
    let (name, duplicate, saved) = question()?;
    // The writer repeats the revision check under its journal lock. A
    // denial can delay another request, never taking permissions away.
    if grant.strictly_narrows(saved) {
        return Ok(DesktopConsent::Allowed);
    }
    if recently_declined(id) {
        return Ok(DesktopConsent::CoolingDown);
    }
    let allowed = butterpollo_session::workstation::provider::approval::confirm_desktop(
        &name, id, duplicate, current, show,
    );
    (allowed && question()? == (name, duplicate, saved))
        .then_some(DesktopConsent::Allowed)
        .ok_or(AccessError::Invalid)
}
