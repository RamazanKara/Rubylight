//! The host's side of a worker's services. No worker ever connects.
use super::{AppVideo, share::Documents};
use crate::{user_folder::ExpectedUser, workstation::unsupported};
use anyhow::Result;
use butterpollo_session::workstation::{
    IsolationEvidence,
    provider::ProviderSession,
    supervisor::{extras::Without, rpc},
};
pub use rpc::{Answer, HelperStep, LastWords, Operation, PlaybackPacket, Process, during, fenced};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

pub mod bulk {
    //! What a worker and the host hand each other in parts.
    use crate::workstation::unsupported;
    use anyhow::Result;
    use std::path::PathBuf;

    pub use butterpollo_session::workstation::supervisor::rpc::bulk::*;

    pub fn paths(_paths: &[PathBuf]) -> Result<Payload> {
        Err(unsupported())
    }
    pub fn into_paths(_data: Payload) -> Result<Vec<PathBuf>> {
        Err(unsupported())
    }
}

type LeftOut =
    std::collections::BTreeMap<u64, Option<butterpollo_session::workstation::store_app::Refusal>>;

#[derive(Clone, Default)]
pub struct WorkerLink {
    missing: Arc<Mutex<LeftOut>>,
    without: Without,
}
impl WorkerLink {
    pub fn in_profile(_profile: &Path) -> Self {
        Self::default()
    }
    pub fn with_video(self, _video: AppVideo) -> Self {
        self
    }
    pub fn for_game(self, _app: u32) -> Self {
        self
    }
    pub fn left_out(&self) -> LeftOut {
        self.missing.lock().unwrap().clone()
    }
    pub fn without(&self) -> Without {
        self.without.clone()
    }
    pub fn leave_out(&self, ids: LeftOut) {
        *self.missing.lock().unwrap() = ids;
    }
    pub fn security_keys(
        &self,
        _s: &ProviderSession,
    ) -> Option<Arc<crate::workstation::webauthn::Bridge>> {
        None
    }
    pub fn interrupt_keys(&self) {}
    pub fn documents(&self, _s: &ProviderSession) -> Result<Arc<Documents>> {
        Err(unsupported())
    }
    pub fn console_user(&self, _s: &ProviderSession) -> Option<ExpectedUser> {
        None
    }
    pub fn confirm_exit(&self, _s: &ProviderSession) -> Result<bool> {
        Err(unsupported())
    }
    pub fn interrupt(&self) {}
    pub fn call(
        &self,
        _s: &ProviderSession,
        _op: Operation,
        _allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        Err(unsupported())
    }
    pub fn call_ref(
        &self,
        _s: &ProviderSession,
        _op: &Operation,
        _allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        Err(unsupported())
    }
    pub fn observe(&self, _s: &ProviderSession) -> Result<IsolationEvidence> {
        Err(unsupported())
    }
    pub fn call_playback(
        &self,
        _s: &ProviderSession,
        _op: Operation,
        _allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        Err(unsupported())
    }
    pub fn call_microphone(
        &self,
        _s: &ProviderSession,
        _samples: &[i16],
        _started: Instant,
        _allowed: &dyn Fn() -> bool,
    ) -> Result<bool> {
        Err(unsupported())
    }
}
