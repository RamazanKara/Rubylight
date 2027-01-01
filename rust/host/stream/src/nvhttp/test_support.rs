//! Test-harness doubles: the streaming session gate, and the ports as the host serves them.
use super::{GamestreamState, http_router, https_routes};
use crate::{paired_https, state::Shared};
use anyhow::{Result, bail};
use axum::Router;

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

/// A host with what its Moonlight routes remember.
pub struct Fixture {
    host: crate::state::test_support::Fixture,
    pub gamestream: GamestreamState,
}
impl Fixture {
    pub fn new() -> Self {
        Self::with(crate::state::test_support::Fixture::new())
    }
    /// The host from the profile in `directory`.
    pub fn load(directory: std::path::PathBuf) -> Self {
        Self::with(crate::state::test_support::Fixture::load(directory))
    }
    pub fn profile() -> std::path::PathBuf {
        crate::state::test_support::Fixture::profile()
    }
    fn with(host: crate::state::test_support::Fixture) -> Self {
        let gamestream = GamestreamState::new(host.host.clone());
        Self { host, gamestream }
    }
}
impl From<crate::state::test_support::Fixture> for Fixture {
    fn from(host: crate::state::test_support::Fixture) -> Self {
        Self::with(host)
    }
}
impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}
impl std::ops::Deref for Fixture {
    type Target = crate::state::test_support::Fixture;
    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

/// For a test whose requests need nothing of each other.
impl From<Shared> for GamestreamState {
    fn from(host: Shared) -> Self {
        Self::new(host)
    }
}

/// The HTTP or the HTTPS port.
pub fn router(state: impl Into<GamestreamState>, https: bool) -> Router {
    router_with(state, https, None)
}

/// [`router`] with `extra` beside Moonlight's routes on HTTPS, as the native API is.
pub fn router_with(
    state: impl Into<GamestreamState>,
    https: bool,
    extra: Option<Router<Shared>>,
) -> Router {
    let state = state.into();
    if https {
        let host = state.host.clone();
        let more = extra.unwrap_or_default().merge(https_routes(state));
        paired_https::router(host, more)
    } else {
        http_router(state)
    }
}
