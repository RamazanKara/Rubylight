//! Work, a desktop of its own beside the one at the screen. It isn't available on macOS yet: there
//! is no worker, so every probe answers no and every operation says so.
use anyhow::{Result, anyhow};
use serde::Serialize;

pub mod approval;
#[path = "../../../linux/io/src/workstation/controllers.rs"]
pub mod controllers;
#[path = "../../../linux/io/src/workstation/desktop.rs"]
pub mod desktop;
pub mod identity;
pub mod supervisor;
#[path = "../../../linux/io/src/workstation/webauthn.rs"]
pub mod webauthn;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedIn {
    pub since: i64,
    pub locked: bool,
}

/// Which login is at the screen only matters to Work.
pub fn signed_in_at_the_screen() -> Option<SignedIn> {
    None
}
pub mod rdp {
    //! Windows' own remote desktop service.
    pub fn check() -> anyhow::Result<()> {
        Err(super::unsupported())
    }
}
pub mod refusal {
    //! Typed diagnostics from the shared session policy.
    use butterpollo_session::workstation::supervisor::{Refusal, RefusalReason, RefusalStep};

    pub fn classify(error: &anyhow::Error, fallback: RefusalReason) -> Refusal {
        error.downcast_ref().copied().unwrap_or_else(|| Refusal {
            reason: error
                .downcast_ref::<RefusalReason>()
                .copied()
                .unwrap_or(fallback),
            step: error.downcast_ref::<RefusalStep>().copied(),
            status: error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error),
        })
    }
}

pub(crate) use std::convert::Infallible as Never;

pub(crate) fn unsupported() -> anyhow::Error {
    anyhow!("The second desktop isn't available on macOS yet")
}

/// No Windows build: every check of one fails.
pub fn windows_build() -> Option<u32> {
    None
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    Home,
    Pro,
    Education,
    Enterprise,
}
pub fn windows_edition() -> Option<Edition> {
    None
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Active,
    Connected,
    ConnectQuery,
    Shadow,
    Disconnected,
    Idle,
    Listen,
    Reset,
    Down,
    Init,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionProtocol {
    Console,
    RemoteDesktop,
    Other,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionInfo {
    pub session_id: u32,
    pub connection_status: ConnectionStatus,
    pub connection_status_code: i32,
    pub protocol: SessionProtocol,
    pub protocol_type: Option<u16>,
    pub is_console_session: bool,
    pub belongs_to_console_account: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inventory {
    pub console_session_id: Option<u32>,
    pub current_session_id: u32,
    pub child_sessions_enabled: Option<bool>,
    pub child_session_id: Option<u32>,
    pub child_session_id_known: bool,
    pub sessions: Vec<SessionInfo>,
}
pub fn inventory() -> Result<Inventory> {
    Err(unsupported())
}
impl Inventory {
    pub fn check_child_parent(&self) -> Result<()> {
        Err(unsupported())
    }
}
