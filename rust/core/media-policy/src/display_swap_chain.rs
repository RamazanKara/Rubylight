//! Which swap chain the display driver takes a virtual display's pictures from Windows with:
//! D3D11, or the D3D12 one of Windows 11 24H2 (`virtual_display_d3d12`).
//!
//! With D3D12 the driver has a queue of its own for the copy, which does not wait behind a game that
//! fills the card. That is a compute queue (`CAP_COMPUTE_COPY`), as for the host's colour conversion.
//! Drivers before 8.1.4 used the card's copy engine, which is made for transfers over the bus and not
//! within the card's memory.
//!
//! Automatic is D3D12 on every graphics card, built into the processor or not, as long as the driver
//! copies on the compute queue. Beside a game that fills the card, a 4K HDR copy took 0.3 ms on an
//! RX 7900 XT and 2.6 ms on a Radeon 780M, where D3D11's took 34 ms. The copy engine of older drivers
//! needed 28 to 59 ms on an RX 9070 XT (issues #256 and #370), so Automatic never uses that.
//!
//! A card that turns out to copy slowly with D3D12 goes back to D3D11 by itself
//! ([`Trouble::SlowCopies`]): the driver says how long the card worked on a copy, which stays short
//! beside a full card (`display_copy_times::SlowCopies`).
//!
//! Automatic stays on D3D11 where Windows or the driver is too old, or no card is known. The choice is
//! made when a display is created. A display that fails with D3D12 is created again on D3D11
//! and stays there until the host restarts ([`Ledger`]).
//!
//! The copy's GPU priority is chosen with it ([`CopyPriority`]): the driver always copies first on
//! AMD, and on NVIDIA when the host asks for it.

use crate::encoder_gpu::is_nvidia;
use butterpollo_config::config::Config;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// The setting that chooses the swap chain.
pub const SETTING: &str = "virtual_display_d3d12";
/// Windows 11 24H2, the first Windows with D3D12 swap chains for display drivers (IddCx 1.11).
pub const FIRST_BUILD: u32 = 26100;
/// How long a display may stay without its first picture after Windows gave it a swap chain.
/// Windows often assigns the first one twice, which took well under a second.
pub const FIRST_PICTURE: Duration = Duration::from_secs(3);
/// An encoder that stops answering this soon after a display was created with the highest copy
/// priority ends that priority. Later, a game or the graphics driver is the likelier cause.
const SOON: Duration = Duration::from_secs(10 * 60);
/// The capture and every stream's encoder report the same loss, usually moments apart. A thread that
/// was kept in the graphics driver does it seconds later.
const SAME_LOSS: Duration = Duration::from_secs(10);

/// A graphics card as Windows lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub vendor: u32,
    pub luid: (u32, i32),
}

/// The card that will render a virtual display: the only one in the PC, or the one the display
/// driver took as its render adapter (`accepted`). None when Windows picks among several.
pub fn rendering(cards: &[Card], accepted: Option<(u32, i32)>) -> Option<&Card> {
    match cards {
        [only] => Some(only),
        several => several.iter().find(|card| Some(card.luid) == accepted),
    }
}

/// The GPU priority the display driver is asked to copy a display's pictures at on an NVIDIA card,
/// beside a game that may fill it. AMD and Intel cards don't depend on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopyPriority {
    /// The setting is off, no NVIDIA card can draw the display, or the driver doesn't offer more: it
    /// is older or was told not to, or it lost the card with it before this host started.
    #[default]
    Normal,
    Highest,
    /// Normal, because of what happened while a display was copied at the highest.
    Lowered(Lowered),
}
/// What ended the highest copy priority until the host restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lowered {
    /// The card was reset or lost.
    CardReset,
    /// The encoder stopped returning pictures, or the whole card stopped answering.
    EncoderStopped,
}
impl CopyPriority {
    /// Whether the setting allows the highest: High GPU priority for capture.
    pub fn wanted(config: &Config) -> bool {
        config.boolean("capture_gpu_priority", true)
    }
    /// For a display that `card` will draw, or one of `cards` where that is not certain. `wanted`:
    /// [`Self::wanted`]; `driver`: the display driver can; `lowered`: [`Ledger::lowered`].
    pub fn choose(
        wanted: bool,
        driver: bool,
        card: Option<&Card>,
        cards: &[Card],
        lowered: Option<Lowered>,
    ) -> Self {
        let nvidia = card.map_or_else(
            || cards.iter().any(|card| is_nvidia(card.vendor)),
            |card| is_nvidia(card.vendor),
        );
        // After a lost card the driver offers it no longer, and the stream has to say why.
        match lowered {
            _ if !(wanted && nvidia) => Self::Normal,
            Some(lowered) => Self::Lowered(lowered),
            None if driver => Self::Highest,
            None => Self::Normal,
        }
    }
    /// The warning on the stream's card.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::Normal | Self::Highest => None,
            Self::Lowered(Lowered::CardReset) => Some(
                "The graphics card was reset while the virtual display's picture was copied at the highest GPU priority, so it is copied at normal priority until Rubylight restarts. If this happens again, turn off High GPU priority for capture.",
            ),
            Self::Lowered(Lowered::EncoderStopped) => Some(
                "The encoder stopped answering while the virtual display's picture was copied at the highest GPU priority, so it is copied at normal priority until Rubylight restarts. If this happens again, turn off High GPU priority for capture.",
            ),
        }
    }
}

/// What the setting asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    #[default]
    Automatic,
    On,
    Off,
}
impl Choice {
    /// `true` and `false`, as saved before Automatic existed, are On and Off.
    pub fn of(config: &Config) -> Self {
        match crate::encoder_policy::tristate(config, SETTING, None) {
            None => Self::Automatic,
            Some(true) => Self::On,
            Some(false) => Self::Off,
        }
    }
}

/// What went wrong with a display on D3D12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Windows assigned a swap chain, and no picture came.
    NoPicture,
    /// The driver took pictures, and their copies did not finish.
    CopyTimeout,
    /// The graphics device was lost twice.
    DeviceLost,
    /// The card worked far too long on every copy, for seconds.
    SlowCopies,
}
impl Trouble {
    /// The warning on the stream's card.
    pub fn warning(self) -> &'static str {
        match self {
            Self::NoPicture => {
                "The virtual display stayed black with D3D12, so it uses D3D11 until Rubylight restarts. If this happens again, set D3D12 for virtual displays to Off."
            }
            Self::CopyTimeout => {
                "With D3D12 the virtual display's picture stopped arriving, so the display uses D3D11 until Rubylight restarts. If this happens again, set D3D12 for virtual displays to Off."
            }
            Self::DeviceLost => {
                "The graphics card was reset twice while the virtual display used D3D12, so the display uses D3D11 until Rubylight restarts. If this happens again, set D3D12 for virtual displays to Off."
            }
            Self::SlowCopies => {
                "This graphics card copies the virtual display's picture too slowly with D3D12, so the display uses D3D11 until Rubylight restarts. To keep it that way, set D3D12 for virtual displays to Off."
            }
        }
    }
}

/// Why a display has the swap chain it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    SetOn,
    SetOff,
    Automatic,
    /// Windows lists no graphics card.
    NoCard,
    OldWindows,
    /// The installed display driver has no D3D12.
    Driver,
    /// It has only the copy engine's, which Automatic doesn't use.
    OldDriver,
    Trouble(Trouble),
}

/// The swap chain of one display, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub d3d12: bool,
    pub why: Why,
    pub priority: CopyPriority,
}
impl Decision {
    /// The log's name of the swap chain.
    pub fn path(&self) -> &'static str {
        path(self.d3d12)
    }
    /// What went wrong, when the display went back to D3D11.
    pub fn trouble(&self) -> Option<Trouble> {
        match self.why {
            Why::Trouble(trouble) => Some(trouble),
            _ => None,
        }
    }
    /// What the console says: which one is active, and why.
    pub fn sentence(&self) -> String {
        match &self.why {
            Why::SetOn => "The virtual display uses D3D12 because it is set to On.".into(),
            Why::SetOff => "The virtual display uses D3D11 because D3D12 is set to Off.".into(),
            Why::Automatic => "The virtual display uses D3D12: Automatic turns it on for every graphics card.".into(),
            Why::NoCard => "The virtual display uses D3D11: Windows lists no graphics card.".into(),
            Why::OldWindows => "The virtual display uses D3D11: D3D12 needs Windows 11 24H2 or later here.".into(),
            Why::Driver => "The virtual display uses D3D11: the installed display driver does not offer D3D12 on this PC.".into(),
            Why::OldDriver => "The virtual display uses D3D11: the installed display driver is from an older version of Rubylight.".into(),
            Why::Trouble(trouble) => trouble.warning().into(),
        }
    }
}

/// What the PC can do.
#[derive(Clone, Copy, Debug)]
pub struct Pc {
    /// The Windows build; None when it could not be read.
    pub build: Option<u32>,
    /// The installed display driver offers D3D12, which it asks Windows for.
    pub driver: bool,
    /// The driver copies D3D12 pictures on a compute queue, not on the copy engine.
    pub compute: bool,
    /// Windows lists a graphics card.
    pub card: bool,
}

/// The swap chain for a display about to be created. A person's choice wins wherever the PC can
/// honour it.
pub fn decide(choice: Choice, pc: Pc, trouble: Option<Trouble>) -> Decision {
    let old = |unknown| pc.build.map_or(unknown, |build| build < FIRST_BUILD);
    let why = match (choice, trouble) {
        (Choice::Off, _) => Why::SetOff,
        (_, Some(trouble)) => Why::Trouble(trouble),
        (_, None) if old(false) => Why::OldWindows,
        (_, None) if !pc.driver => Why::Driver,
        (Choice::On, None) => Why::SetOn,
        (Choice::Automatic, None) if old(true) => Why::OldWindows,
        (Choice::Automatic, None) if !pc.compute => Why::OldDriver,
        (Choice::Automatic, None) if !pc.card => Why::NoCard,
        (Choice::Automatic, None) => Why::Automatic,
    };
    Decision {
        d3d12: matches!(why, Why::SetOn | Why::Automatic),
        why,
        priority: CopyPriority::Normal,
    }
}

/// What the driver says about a display that waits for its first picture.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sight {
    /// The card of the last swap chain; zero before Windows gave the display one.
    pub renders: (u32, i32),
    /// Windows draws on the display now. It does not on one that is switched off, as on a locked
    /// PC with its screen off (issue #117).
    pub drawn: bool,
    /// The swap chain refused the driver's D3D12 queue. Windows then hands out another one at once,
    /// and this stays true.
    pub refused: bool,
    pub pictures: u64,
}

/// Watches a display on D3D12 until its first picture.
///
/// Windows draws every new swap chain once, also for a desktop on which nothing moves and for the
/// lock screen, so a display that is drawn and stays without a picture has failed. The time runs
/// only while Windows draws, or after a refusal that no new swap chain followed.
#[derive(Debug, Default)]
pub struct FirstPicture {
    since: Option<Instant>,
    /// Another swap chain followed the refusal. A display that is dark later was switched off.
    followed: bool,
    done: bool,
}
impl FirstPicture {
    /// For a display just created; one on D3D11 needs no watch.
    pub fn new(decision: &Decision) -> Self {
        Self {
            done: !decision.d3d12,
            ..Self::default()
        }
    }
    /// Whether the driver's status still has to be read.
    pub fn waiting(&self) -> bool {
        !self.done
    }
    /// The display as it is `now`.
    pub fn see(&mut self, sight: Sight, now: Instant) -> Option<Trouble> {
        if self.done || sight.renders == (0, 0) {
            return None;
        }
        if sight.pictures > 0 {
            self.done = true;
            return None;
        }
        self.followed |= sight.drawn && sight.refused;
        if !sight.drawn && (!sight.refused || self.followed) {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(now);
        if now.duration_since(since) < FIRST_PICTURE {
            return None;
        }
        self.done = true;
        Some(Trouble::NoPicture)
    }
}

/// What a stream that shows a display saw of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    CopyTimeout,
    DeviceLost,
    /// The stream's encoder stopped for good, or its card answers nothing.
    EncoderStopped,
    /// The card with this LUID copies far too slowly.
    SlowCopies((u32, i32)),
}

/// The displays that failed on D3D12 since the host started, by their stable id, the cards that
/// copy too slowly with it, and what ended the highest copy priority.
#[derive(Debug, Default)]
pub struct Ledger {
    displays: BTreeMap<u64, Record>,
    slow_cards: BTreeSet<(u32, i32)>,
    lowered: Option<Lowered>,
}

#[derive(Debug, Default)]
struct Record {
    /// The display as it was created last, 0 once it is removed; an event about an earlier one says
    /// nothing about it.
    registration: u64,
    d3d12: bool,
    /// Since when the driver copies it at [`CopyPriority::Highest`].
    raised: Option<Instant>,
    /// The first report of a lost device.
    lost: Option<Instant>,
    trouble: Option<Trouble>,
}

/// The log's name of a swap chain.
pub fn path(d3d12: bool) -> &'static str {
    if d3d12 { "D3D12" } else { "D3D11" }
}

impl Ledger {
    pub const fn new() -> Self {
        Self {
            displays: BTreeMap::new(),
            slow_cards: BTreeSet::new(),
            lowered: None,
        }
    }
    /// The display `id` was created as `decision` says.
    pub fn created(&mut self, id: u64, registration: u64, decision: &Decision, now: Instant) {
        let record = self.displays.entry(id).or_default();
        record.registration = registration;
        record.d3d12 = decision.d3d12;
        record.raised = (decision.priority == CopyPriority::Highest).then_some(now);
    }
    /// What ended the highest copy priority. Once is enough: no display is asked to be copied like
    /// that again until the host restarts.
    pub fn lowered(&self) -> Option<Lowered> {
        self.lowered
    }
    /// The display created as `registration` is gone. Only what went wrong with it stays known, for
    /// the next one with its id.
    pub fn removed(&mut self, registration: u64) {
        self.displays.retain(|_, it| {
            if it.registration == registration {
                (it.registration, it.d3d12, it.raised) = (0, false, None);
            }
            it.registration != 0 || it.trouble.is_some() || it.lost.is_some()
        });
    }
    /// Whether the display created as `registration` is on D3D12.
    pub fn on_d3d12(&self, registration: u64) -> bool {
        self.displays
            .values()
            .any(|record| record.registration == registration && record.d3d12)
    }
    /// Why the display `id` stays on D3D11, about to be created on `card`. Where Windows picks the
    /// card, one that copies too slowly counts for all.
    pub fn trouble(&self, id: u64, card: Option<(u32, i32)>) -> Option<Trouble> {
        let own = self.displays.get(&id).and_then(|record| record.trouble);
        let slow = card.map_or(!self.slow_cards.is_empty(), |card| {
            self.slow_cards.contains(&card)
        });
        own.or(slow.then_some(Trouble::SlowCopies))
    }
    /// Why the display `id`, still on D3D12, has to be created again.
    pub fn leaves(&self, id: u64) -> Option<Trouble> {
        self.displays
            .get(&id)
            .filter(|record| record.d3d12)
            .and_then(|record| record.trouble)
    }
    /// The display `id` failed on D3D12.
    pub fn failed(&mut self, id: u64, trouble: Trouble) {
        if let Some(record) = self.displays.get_mut(&id).filter(|record| record.d3d12) {
            record.trouble.get_or_insert(trouble);
        }
    }
    /// A stream's event about the display created as `registration`. One lost device is a reset that
    /// can have any cause; for D3D12 the second one counts. A display that is copied first
    /// keeps that until it is created again.
    pub fn report(&mut self, registration: u64, event: Event, now: Instant) {
        let Some(record) = self
            .displays
            .values_mut()
            .find(|record| record.registration == registration)
        else {
            return;
        };
        if let Some(since) = record.raised {
            let soon = now.saturating_duration_since(since) < SOON;
            let ends = match event {
                Event::DeviceLost => Some(Lowered::CardReset),
                Event::EncoderStopped if soon => Some(Lowered::EncoderStopped),
                _ => None,
            };
            self.lowered = self.lowered.or(ends);
        }
        if !record.d3d12 {
            return;
        }
        let trouble = match event {
            Event::EncoderStopped => return,
            Event::CopyTimeout => Trouble::CopyTimeout,
            Event::SlowCopies(card) => {
                self.slow_cards.insert(card);
                Trouble::SlowCopies
            }
            Event::DeviceLost => {
                // The first report stays: a card reset every few seconds must count as well.
                let first = *record.lost.get_or_insert(now);
                if now.saturating_duration_since(first) < SAME_LOSS {
                    return;
                }
                Trouble::DeviceLost
            }
        };
        record.trouble.get_or_insert(trouble);
    }
}

#[cfg(test)]
mod tests;
