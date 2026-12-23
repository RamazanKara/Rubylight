//! The swap chain of the host's virtual displays (`butterpollo_media_policy::display_swap_chain`):
//! chosen when a display is created, watched until its first picture, and D3D11 after trouble.
//!
//! The driver keeps a display's swap chain for as long as the display exists. So a display that
//! leaves the D3D12 copy queue is removed here, and the heartbeat, which finds its lease missing,
//! creates it again as after a driver restart.
use super::*;
use butterpollo_media_policy::display_swap_chain::{
    Decision, Event, FirstPicture, Ledger, Pc, Sight, decide,
};
use rubylight_vdisplay_proto::control::MONITOR_SWAP_CHAIN;
use std::sync::Mutex;

static LEDGER: Mutex<Ledger> = Mutex::new(Ledger::new());

/// A capture's trouble with the display created as `registration`; the display's next heartbeat
/// acts on it.
pub fn report_swap_chain(registration: u64, event: Event) {
    crate::lock_unpoisoned(&LEDGER).report(registration, event, Instant::now());
}

/// One display's swap chain.
pub(super) struct SwapChain {
    pub(super) decision: Decision,
    first: FirstPicture,
    chosen: Instant,
}
impl SwapChain {
    /// Chooses for the display `id`, about to be created.
    pub(super) fn choose(id: u64, driver: &Control, options: &VirtualOptions) -> Self {
        let pc = Pc {
            build: windows_build(),
            driver: driver.supports_d3d12_swap_chain(),
        };
        let trouble = crate::lock_unpoisoned(&LEDGER).trouble(id);
        let decision = decide(options.swap_chain, pc, trouble);
        tracing::info!(swap_chain = decision.path(), "{}", decision.sentence());
        Self {
            first: FirstPicture::new(&decision),
            decision,
            chosen: Instant::now(),
        }
    }
    /// The display `id` exists with this swap chain.
    pub(super) fn created(&self, id: u64, registration: u64) {
        crate::lock_unpoisoned(&LEDGER).created(id, registration, self.decision.d3d12);
    }
}

impl VirtualDisplay {
    /// The display's swap chain, and why it has that one.
    pub fn swap_chain(&self) -> &Decision {
        &self.swap_chain.decision
    }
    /// Removes a display that failed on the D3D12 copy queue; the heartbeat then creates it again.
    pub(super) fn leave_copy_queue(&mut self) {
        if self.swap_chain.first.waiting()
            && let Ok(status) = self.status()
        {
            let chosen = self.swap_chain.chosen;
            let sight = Sight {
                drawn: status.flags & MONITOR_SWAP_CHAIN != 0,
                refused: rubylight_vdd::copy_queue_refused(status.target_id, chosen),
                pictures: status.frames_acquired,
            };
            if let Some(trouble) = self.swap_chain.first.see(sight, Instant::now()) {
                crate::lock_unpoisoned(&LEDGER).failed(self.id, trouble);
            }
        }
        let Some(trouble) = crate::lock_unpoisoned(&LEDGER).leaves(self.id) else {
            return;
        };
        // What the driver has to say about it comes before the display goes.
        self.drain_log();
        tracing::warn!(output = %self.name, ?trouble, "the virtual display failed with the D3D12 copy queue; creating it again with D3D11");
        DisplayProvider::remove(&self.driver, self.id);
    }
}
