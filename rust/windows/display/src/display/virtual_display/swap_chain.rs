//! The swap chain of the host's virtual displays (`butterpollo_media_policy::display_swap_chain`):
//! chosen when a display is created, watched until its first picture, and D3D11 after trouble.
//!
//! The driver keeps a display's swap chain for as long as the display exists. So a display that
//! leaves D3D12 is removed here, and the heartbeat, which finds its lease missing,
//! creates it again as after a driver restart.
use super::*;
use butterpollo_media_policy::display_swap_chain::{
    Card, Choice, CopyPriority, Decision, Event, FirstPicture, Ledger, Pc, Sight, decide, rendering,
};
use rubylight_vdisplay_proto::control::MONITOR_SWAP_CHAIN;
use std::sync::{Arc, Mutex};

static LEDGER: Mutex<Ledger> = Mutex::new(Ledger::new());

/// A stream's trouble with the display created as `registration`; the display's next heartbeat
/// acts on it.
pub fn report_swap_chain(registration: u64, event: Event) {
    crate::lock_unpoisoned(&LEDGER).report(registration, event, Instant::now());
}
/// The display created as `registration` is gone.
pub(super) fn removed(registration: u64) {
    crate::lock_unpoisoned(&LEDGER).removed(registration);
}
/// Whether the display created as `registration` is on D3D12.
pub fn on_d3d12(registration: u64) -> bool {
    crate::lock_unpoisoned(&LEDGER).on_d3d12(registration)
}

/// Lists the PC's graphics cards as they are now; empty when Windows does not.
#[derive(Clone)]
pub struct CardList(Arc<dyn Fn() -> Vec<Card> + Send + Sync>);
impl CardList {
    pub fn new(list: impl Fn() -> Vec<Card> + Send + Sync + 'static) -> Self {
        Self(Arc::new(list))
    }
}
impl Default for CardList {
    fn default() -> Self {
        Self::new(Vec::new)
    }
}
impl std::fmt::Debug for CardList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CardList")
    }
}

/// What a display's swap chain follows from: the settings, and the PC's cards.
#[derive(Clone, Debug, Default)]
pub struct SwapChainOptions {
    pub choice: Choice,
    /// The setting allows the highest priority for the driver's copies on an NVIDIA card
    /// ([`CopyPriority::wanted`]).
    pub raise_copies: bool,
    pub cards: CardList,
}

/// The swap chain Automatic chooses on this PC, for the settings page: `card` is the one a
/// display would render on.
pub fn automatic_swap_chain(driver: bool, compute: bool, card: Option<&Card>) -> Decision {
    let pc = Pc {
        build: windows_build(),
        driver,
        compute,
        card,
    };
    decide(Choice::Automatic, pc, None)
}

/// One display's swap chain.
pub(super) struct SwapChain {
    pub(super) decision: Decision,
    first: FirstPicture,
    chosen: Instant,
}
impl SwapChain {
    /// Chooses for the display `id`, about to be created. `accepted`: the driver took the
    /// options' render adapter.
    pub(super) fn choose(
        id: u64,
        driver: &Control,
        options: &VirtualOptions,
        accepted: bool,
    ) -> Self {
        let cards = (options.swap_chain.cards.0)();
        let adapter = options.render_adapter.as_ref().filter(|_| accepted);
        let pc = Pc {
            build: windows_build(),
            driver: driver.supports_d3d12_swap_chain(),
            compute: driver.copies_on_compute(),
            card: rendering(&cards, adapter.map(|adapter| adapter.luid)),
        };
        let (trouble, lowered) = {
            let ledger = crate::lock_unpoisoned(&LEDGER);
            let card = pc.card.map(|card| card.luid);
            (ledger.trouble(id, card), ledger.lowered())
        };
        let priority = CopyPriority::choose(
            options.swap_chain.raise_copies,
            driver.knows_copy_priority(),
            pc.card,
            &cards,
            lowered,
        );
        let decision = Decision {
            priority,
            ..decide(options.swap_chain.choice, pc, trouble)
        };
        tracing::info!(
            swap_chain = decision.path(),
            setting = ?options.swap_chain.choice,
            driver_copies_on_compute = pc.compute,
            nvidia_copy_priority = ?priority,
            "{}",
            decision.sentence()
        );
        Self {
            first: FirstPicture::new(&decision),
            decision,
            chosen: Instant::now(),
        }
    }
    /// What the driver is asked for: D3D12, and the highest copy priority on NVIDIA.
    pub(super) fn asks(&self) -> (bool, bool) {
        let Decision {
            d3d12, priority, ..
        } = self.decision;
        (d3d12, priority == CopyPriority::Highest)
    }
    /// The display `id` exists with this swap chain.
    pub(super) fn created(&self, id: u64, registration: u64) {
        crate::lock_unpoisoned(&LEDGER).created(id, registration, &self.decision, Instant::now());
    }
}

impl VirtualDisplay {
    /// The display's swap chain, and why it has that one.
    pub fn swap_chain(&self) -> &Decision {
        &self.swap_chain.decision
    }
    /// Removes a display that failed on D3D12; the heartbeat then creates it again.
    pub(super) fn leave_d3d12(&mut self) {
        if self.swap_chain.first.waiting()
            && let Ok(status) = self.status()
        {
            let chosen = self.swap_chain.chosen;
            let sight = Sight {
                renders: (status.render_luid_low, status.render_luid_high),
                drawn: status.flags & MONITOR_SWAP_CHAIN != 0,
                refused: rubylight_vdd::d3d12_refused(status.target_id, chosen),
                compute: self.driver.copies_on_compute(),
                pictures: status.frames_acquired,
            };
            let trouble = self.swap_chain.first.see(
                &self.swap_chain.decision.why,
                sight,
                || (self.options.swap_chain.cards.0)(),
                Instant::now(),
            );
            if let Some(trouble) = trouble {
                crate::lock_unpoisoned(&LEDGER).failed(self.id, trouble);
            }
        }
        let Some(trouble) = crate::lock_unpoisoned(&LEDGER).leaves(self.id) else {
            return;
        };
        // What the driver has to say about it comes before the display goes.
        self.drain_log();
        tracing::warn!(output = %self.name, ?trouble, "the virtual display failed with D3D12; creating it again with D3D11");
        DisplayProvider::remove(&self.driver, self.id);
    }
}
