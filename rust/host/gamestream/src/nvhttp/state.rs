//! What Moonlight's routes keep from one request to the next, beside the host itself.

use super::serverinfo::ServerInfoCache;
use axum::extract::FromRef;
use butterpollo_crypto::pairing::Pairings;
use butterpollo_stream::state::Shared;
use std::sync::{Arc, Mutex};

/// One for both ports: a device may pair over either, and asks both for `/serverinfo`.
#[derive(Clone)]
pub struct GamestreamState {
    pub host: Shared,
    /// Plain `/pair` handshakes that are not finished.
    pub pairings: Arc<Mutex<Pairings>>,
    pub serverinfo_cache: Arc<Mutex<ServerInfoCache>>,
}
impl GamestreamState {
    pub fn new(host: Shared) -> Self {
        Self {
            host,
            pairings: Arc::default(),
            serverinfo_cache: Arc::default(),
        }
    }
}
impl FromRef<GamestreamState> for Shared {
    fn from_ref(state: &GamestreamState) -> Self {
        state.host.clone()
    }
}
