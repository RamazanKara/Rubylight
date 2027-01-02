//! Single-use consent for a Work grant or one browser visit. Only the
//! question crosses the private helper socket. The ticket stays here.
use crate::{local_input, pairing_popup, process};
use butterpollo_session::workstation::provider::approval::ApprovalRequest;
use std::sync::atomic::{AtomicBool, Ordering};

static OPEN: AtomicBool = AtomicBool::new(false);

/// Host capture and control must remain unavailable until the helper exits.
pub fn showing() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// Windows' controller code, which this crate shares, takes a turn so that no stream can press a
/// button in the question's window. Here only a key on the PC's own keyboard answers, so a
/// controller has nothing to wait for.
pub(crate) struct Turn;

pub(crate) fn stream_input() -> Turn {
    Turn
}

struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::Release);
    }
}

fn local_seat() -> bool {
    process::is_console_session_for_virtual_hid_quiet()
        && pairing_popup::interactive_session()
        && process::login_session()
            .and_then(|session| Ok(!session.get_property::<bool>("Remote")?))
            .unwrap_or(false)
}

/// Preflight the same optional UI runtime and user-level local monitor that
/// the actual prompt uses. The helper must still prove a physical keypress.
pub fn available() -> bool {
    local_seat()
        && pairing_popup::approval_available()
        && local_input::subscribe_raw_input(|_| {}).is_ok_and(|monitor| monitor.has_f8())
}

pub fn show(request: ApprovalRequest) -> std::io::Result<()> {
    if OPEN.swap(true, Ordering::AcqRel) {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    let slot = Slot;
    std::thread::Builder::new()
        .name("work-approval".into())
        .spawn(move || {
            let _slot = slot;
            let current =
                || request.current() && process::is_console_session_for_virtual_hid_quiet();
            if current()
                && available()
                && pairing_popup::confirm(request.question(), request.body(), current)
                    .unwrap_or(false)
                && local_seat()
                && current()
            {
                request.allow_once();
            }
            // Every other path drops the request, including a failed spawn.
        })
        .map(|_| ())
}
