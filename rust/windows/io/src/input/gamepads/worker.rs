//! Native wake sources, scheduling and controller driver for the shared worker.
use super::{Gamepads, PadMemory};
use crate::input::{
    Event, gamepad_backend,
    gamepad_signal::{self, Signal, WaitSource},
};
use anyhow::Result;
use butterpollo_input_policy::{haptics, input_policy::Policy, steam_feedback::SteamHaptic};
use butterpollo_session::{
    gamepad_thread::{Driver, Pads},
    session::Warnings,
};
use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

impl Driver for Gamepads {
    type Signal = Signal;
    type Source = WaitSource;

    fn signal() -> io::Result<Signal> {
        Signal::new()
    }
    fn notify(signal: &Signal) -> io::Result<()> {
        signal.set()
    }
    fn sources(signal: &Signal) -> Vec<WaitSource> {
        vec![signal.source()]
    }
    fn wait(_: &Signal, handles: &mut [WaitSource], timeout: Option<Duration>) -> io::Result<()> {
        gamepad_signal::wait(handles, timeout)
    }
    fn with_priority(run: impl FnOnce()) {
        #[cfg(not(test))]
        let _priority = crate::os_helpers::InputPriority::enter();
        run();
    }
    fn open(profile: u16, policy: Policy, warnings: Arc<Warnings>) -> Result<Self> {
        Self::open_options(profile, policy, warnings)
    }
    fn unavailable(error: &anyhow::Error) -> String {
        gamepad_backend::unavailable(error)
    }
    #[cfg(windows)]
    fn open_warning(error: &anyhow::Error) -> (&'static str, String) {
        gamepad_backend::open_warning(error)
    }
    #[cfg(windows)]
    fn refusal(gone: &str, next: &str) -> String {
        format!(
            "The virtual gamepad driver (Rubylight Virtual Gamepad) keeps refusing the host's connection (0x80070006){gone}. {next}. If controllers stay unavailable, disable and re-enable Rubylight Virtual Gamepad under System devices in Device Manager, or run Rubylight setup again."
        )
    }
    #[cfg(windows)]
    const REFUSAL_CODES: &'static str = " (0x80070006/0x80070103/0x8007050B)";
    #[cfg(windows)]
    fn drop_dead_handles() {
        crate::input::vhf_input::drop_dead_handles();
    }
}

impl Pads<WaitSource> for Gamepads {
    fn warnings(&mut self, warnings: Arc<Warnings>) {
        self.set_warnings(warnings);
    }
    fn set_policy(&mut self, policy: Policy) -> Result<()> {
        Gamepads::set_policy(self, policy)
    }
    fn set_haptics(&mut self, enabled: bool) {
        Gamepads::set_haptics(self, enabled);
    }
    fn reset_feedback_state(&mut self) {
        Gamepads::reset_feedback_state(self);
    }
    fn apply(&mut self, event: &Event) -> Result<()> {
        let applied = Gamepads::apply(self, event);
        self.note(applied)
    }
    fn refresh(&mut self) -> Result<()> {
        let refreshed = Gamepads::refresh(self);
        self.note(refreshed)
    }
    #[cfg(windows)]
    fn look_at_pads(&mut self) {
        Gamepads::look_at_pads(self)
    }
    fn motion_requests(&mut self) -> Vec<(u8, u16)> {
        Gamepads::motion_requests(self)
    }
    fn feedback(&mut self) -> Vec<(u16, u16, Vec<u8>)> {
        Gamepads::feedback(self)
    }
    fn feedback_drained(&mut self) -> usize {
        self.take_feedback_drained()
    }
    fn wait_handles(&self, handles: &mut Vec<WaitSource>) {
        Gamepads::wait_handles(self, handles);
    }
    fn feedback_ready(&self) -> bool {
        Gamepads::feedback_ready(self)
    }
    fn haptics(&mut self) -> Vec<haptics::Frame> {
        Gamepads::haptics(self)
    }
    fn speaker(&mut self) -> Vec<haptics::Frame> {
        Gamepads::speaker(self)
    }
    fn audio_out_ready(&self) -> bool {
        Gamepads::audio_out_ready(self)
    }
    fn steam_haptics(&mut self) -> Vec<SteamHaptic> {
        self.take_steam_haptics()
    }
    fn audio(&mut self, id: u16, kind: u16, payload: &[u8]) {
        Gamepads::audio(self, id, kind, payload);
    }
    fn audio_ready(&self) -> u16 {
        Gamepads::audio_ready(self)
    }
    fn steam_pads(&self) -> u16 {
        Gamepads::steam_pads(self)
    }
    fn vhf_xbox_pads(&self) -> u16 {
        Gamepads::vhf_xbox_pads(self)
    }
    fn unstarted(&self) -> u16 {
        Gamepads::unstarted(self)
    }
    fn failed(&self) -> u16 {
        Gamepads::failed(self)
    }
    fn start_failure(&self) -> Option<(Instant, String)> {
        Gamepads::start_failure(self)
    }
    fn motion_supported(&self, id: u16) -> bool {
        Gamepads::motion_supported(self, id)
    }
    fn motion_capabilities(&self, id: u16, arrival_capabilities: u16) -> u16 {
        Gamepads::motion_capabilities(self, id, arrival_capabilities)
    }
    fn motion_rate_hz(&self, id: u16) -> u16 {
        Gamepads::motion_rate_hz(self, id)
    }
    fn plugged(&self) -> bool {
        self.converted_stops != 0
            || !self.active.is_empty()
            || !self.decks.is_empty()
            || !self.dualsenses.is_empty()
            || !self.switch2s.is_empty()
            || !self.vhid_pads.is_empty()
    }
    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        Gamepads::set_wake(self, wake);
    }
    fn attach_ready(&self) -> bool {
        Gamepads::attach_ready(self)
    }
    fn release_all(&mut self) -> Result<()> {
        let released = Gamepads::release_all(self);
        self.note(released)
    }
    fn set_guide_override(&mut self, pressed: bool) -> Result<()> {
        let res = Gamepads::set_guide_override(self, pressed);
        self.note(res)
    }
    fn lost(&self) -> bool {
        Gamepads::lost(self)
    }
    fn driver_present(&self) -> bool {
        Gamepads::driver_present(self)
    }
    fn recover_driver() -> bool {
        gamepad_backend::recover_driver()
    }
    fn recovering_driver() -> bool {
        gamepad_backend::recovery_in_progress()
    }
    #[cfg(windows)]
    fn refused_for_good(error: &anyhow::Error) -> bool {
        gamepad_backend::refused_for_good(error)
    }
    fn memory(&self) -> PadMemory {
        Gamepads::memory(self)
    }
    fn remember(&mut self, memory: PadMemory) {
        Gamepads::remember(self, memory);
    }
    #[cfg(windows)]
    fn refresh_sign_in_keyboard(&mut self) {
        Gamepads::refresh_sign_in_keyboard(self);
    }
    #[cfg(windows)]
    fn refresh_due_keyboard(&mut self) {
        Gamepads::refresh_due_keyboard(self);
    }
}

#[cfg(test)]
#[cfg_attr(target_os = "linux", path = "worker/recovery_tests.rs")]
mod recovery_tests;
#[cfg(test)]
#[cfg_attr(target_os = "linux", path = "worker/tests.rs")]
pub(crate) mod tests;
