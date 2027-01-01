//! Test-harness double for the streaming session gate.
use anyhow::{Result, bail};

thread_local! {
    pub static SESSION_ERROR: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

pub fn ensure_streaming_session() -> Result<()> {
    match SESSION_ERROR.get() {
        Some(message) => bail!(message),
        None => Ok(()),
    }
}

pub use crate::clipboard_service::test_support::clipboard;
