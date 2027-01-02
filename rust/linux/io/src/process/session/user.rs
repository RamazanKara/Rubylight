//! The host's user, account and session number, which Linux and macOS answer alike.
use super::SYSTEM;
use anyhow::{Result, bail};
use butterpollo_session::{nucleus::elevation::Account, session::session_return::Owner};

pub(in crate::process) fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

/// The account ids the host shows and compares are written as Windows writes them. Root is
/// `S-1-5-18` (Windows' SYSTEM), and any other Unix user has Samba's `S-1-22-1-UID`.
pub fn sid_of(uid: u32) -> String {
    if uid == 0 {
        "S-1-5-18".into()
    } else {
        format!("S-1-22-1-{uid}")
    }
}
pub(in crate::process) fn uid_of(sid: &str) -> Option<u32> {
    if sid == "S-1-5-18" {
        return Some(0);
    }
    sid.strip_prefix("S-1-22-1-")?.parse().ok()
}

/// The host runs as the user it streams, never as a machine service.
pub fn is_system() -> bool {
    false
}
pub fn user_sid() -> Option<String> {
    Some(sid_of(uid()))
}
pub fn own_sid() -> Result<String> {
    Ok(sid_of(uid()))
}

pub enum Target {
    /// The signed-in user. `elevated` is what the app's setting asks for. The host cannot give a
    /// program more rights than its own, so it gets the user's rights either way.
    User {
        elevated: bool,
    },
    Account(String),
    SystemSession(u32),
}
impl Target {
    pub(in crate::process) fn allowed(&self) -> Result<()> {
        match self {
            Self::User { .. } => Ok(()),
            Self::Account(sid) if *sid == own_sid()? => Ok(()),
            Self::Account(_) => bail!("the host can only start programs as its own user"),
            Self::SystemSession(_) => bail!("{SYSTEM} has no system session to start programs in"),
        }
    }
}

/// Whether this process runs as root.
pub fn elevated() -> Result<bool> {
    Ok(uid() == 0)
}
pub fn user_runs_elevated() -> Result<bool> {
    elevated()
}
pub fn user_account() -> Result<Account> {
    Ok(if elevated()? {
        Account::Elevates
    } else {
        Account::Standard
    })
}

/// The one session number the host uses for its user's login.
pub(super) const SESSION: u32 = 1;
/// The host stays with its login, even when the foreground user changes.
pub fn serve_console() {}
pub fn own_session_owner() -> Owner {
    Owner::Account(sid_of(uid()))
}
pub fn session_owner(session: u32) -> Owner {
    if session == SESSION {
        own_session_owner()
    } else {
        Owner::Unknown
    }
}
pub fn console_session() -> u32 {
    SESSION
}
pub fn current_session() -> Result<u32> {
    Ok(SESSION)
}
#[derive(serde::Serialize)]
pub struct ConsoleRecovery {
    pub session_id: u32,
    pub console_session_id: u32,
    pub can_reattach: bool,
    pub reason: String,
}
pub fn console_recovery() -> Result<ConsoleRecovery> {
    Ok(ConsoleRecovery {
        session_id: SESSION,
        console_session_id: SESSION,
        can_reattach: false,
        reason: format!("{SYSTEM} has no detached console to bring back"),
    })
}
pub fn reattach_console(_expected_session: u32, _expected_console: u32) -> Result<()> {
    bail!("{SYSTEM} has no detached console to bring back")
}
pub fn fast_user_switching_unavailable() -> Option<String> {
    Some(format!(
        "Switch user is only available on Windows, not {SYSTEM}."
    ))
}
pub fn disconnect_console_to_signin() -> Result<()> {
    bail!("Switch user is only available on Windows, not {SYSTEM}.")
}
pub fn boot_uptime_secs() -> u64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|s| s.max(0.0) as u64)
        .unwrap_or(0)
}
/// No user is signed in. Never the case here: the host runs in the user's session.
#[derive(Debug)]
pub struct NoSignedInUser;
impl std::fmt::Display for NoSignedInUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no user is signed in")
    }
}
impl std::error::Error for NoSignedInUser {}
pub fn is_no_signed_in_user(error: &anyhow::Error) -> bool {
    error.downcast_ref::<NoSignedInUser>().is_some()
}
pub fn signed_in_user_state() -> Result<bool> {
    Ok(true)
}
pub fn user_signed_in() -> bool {
    true
}
