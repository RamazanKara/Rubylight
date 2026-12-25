//! Which swap chain the display driver takes a virtual display's pictures from Windows with:
//! D3D11, or the D3D12 one of Windows 11 24H2 (`virtual_display_d3d12`).
//!
//! With D3D12 the driver has a queue of its own for the copy, which does not wait behind a game that
//! fills the card. That is a compute queue (`CAP_COMPUTE_COPY`), as for the host's colour conversion.
//! Drivers before 8.1.4 used the card's copy engine, which is made for transfers over the bus and not
//! within the card's memory.
//!
//! Automatic goes by the card's maker ([`Card::automatic`]):
//!
//! - NVIDIA and AMD: D3D12, on every graphics card. Measured on an RX 7900 XT.
//! - Radeon RX 9000 (RDNA 4): only with a driver that copies on a compute queue. The copy engine is
//!   far slower there in 4K HDR. Two owners of an RX 9070 XT compared: 18 instead of 5 ms for a
//!   picture (issue #256), and 28 to 59 instead of 0.3 ms for the median copy on the desktop
//!   (issue #370). Both are figures of the copy engine; none exist for the compute queue.
//! - Radeon graphics built into the processor: D3D11.
//! - Intel and all others: D3D11. No figures exist for them.
//!
//! A card that turns out to copy slowly with D3D12 goes back to D3D11 by itself
//! ([`Trouble::SlowCopies`]): the driver says how long the card worked on a copy, which stays short
//! beside a full card (`display_copy_times::SlowCopies`).
//!
//! Automatic also stays on D3D11 wherever something is not certain. On uses D3D12 on any card. The
//! choice is made when a display is created. A display that fails with D3D12 is created again on D3D11
//! and stays there until the host restarts ([`Ledger`]).
//!
//! The copy's GPU priority is chosen with it ([`CopyPriority`]): the driver always copies first on
//! AMD, and on NVIDIA when the host asks for it.

use crate::encoder_gpu::{AMD_VENDOR, is_amd_or_nvidia, is_nvidia};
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

/// PCI device IDs of RDNA 4: Navi 48 (0x7550 and 0x7551: RX 9070, Radeon AI PRO R9700 and R9600D) and Navi 44
/// (0x7590: RX 9060). The PCI ID database has no other chip in between; AMD's next one starts at
/// 0x75a0.
const RDNA4: std::ops::RangeInclusive<u32> = 0x7550..=0x759f;

/// A graphics card as Windows lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    /// A Radeon built into the processor, also where Windows does not say. Not asked for others.
    pub integrated: bool,
    pub luid: (u32, i32),
}
impl Card {
    /// Whether Automatic uses D3D12 on this card, by its PCI IDs and never by its name. `compute`:
    /// the driver copies on a compute queue.
    pub fn automatic(&self, compute: bool) -> bool {
        is_amd_or_nvidia(self.vendor) && !self.integrated && (compute || !self.rdna4())
    }
    fn rdna4(&self) -> bool {
        self.vendor == AMD_VENDOR && RDNA4.contains(&self.device)
    }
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
    /// Windows renders the display on another card than the one Automatic decided for.
    OtherCard,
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
            Self::OtherCard => {
                "Windows draws the virtual display on another graphics card than expected, so the display uses D3D11 until Rubylight restarts. Choose the card under Graphics card."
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
    /// Automatic uses D3D12 on this card.
    ForCard(String),
    /// Automatic keeps this card on D3D11.
    NotForCard(String),
    /// Automatic keeps Radeon graphics built into the processor on D3D11.
    BuiltIn(String),
    /// Automatic keeps a Radeon RX 9000 on D3D11 with a driver that has only the copy engine.
    CopyEngineOnly(String),
    UnknownCard,
    OldWindows,
    Driver,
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
            Why::ForCard(gpu) => format!("The virtual display uses D3D12: Automatic turns it on for this graphics card ({gpu})."),
            Why::NotForCard(gpu) => format!("The virtual display uses D3D11: Automatic turns D3D12 on for NVIDIA and Radeon cards only, and this PC draws it on {gpu}."),
            Why::BuiltIn(gpu) => format!("The virtual display uses D3D11: Automatic leaves D3D12 off for Radeon graphics built into the processor, and this PC draws it on {gpu}."),
            Why::CopyEngineOnly(gpu) => format!("The virtual display uses D3D11: the installed display driver is too old to use D3D12 on Radeon RX 9000 cards, and this PC draws it on {gpu}."),
            Why::UnknownCard => "The virtual display uses D3D11: it is not certain which graphics card draws it. Choose one under Graphics card.".into(),
            Why::OldWindows => "The virtual display uses D3D11: D3D12 needs Windows 11 24H2 or later here.".into(),
            Why::Driver => "The virtual display uses D3D11: the installed display driver does not offer D3D12 on this PC.".into(),
            Why::Trouble(trouble) => trouble.warning().into(),
        }
    }
}

/// What the PC can do.
#[derive(Clone, Copy, Debug)]
pub struct Pc<'a> {
    /// The Windows build; None when it could not be read.
    pub build: Option<u32>,
    /// The installed display driver offers D3D12, which it asks Windows for.
    pub driver: bool,
    /// The driver copies D3D12 pictures on a compute queue, not on the copy engine.
    pub compute: bool,
    /// The card that will render the display ([`rendering`]).
    pub card: Option<&'a Card>,
}

/// The swap chain for a display about to be created. A person's choice wins wherever the PC can
/// honour it. Automatic turns D3D12 on only when everything about the PC is known.
pub fn decide(choice: Choice, pc: Pc<'_>, trouble: Option<Trouble>) -> Decision {
    let old = |unknown| pc.build.map_or(unknown, |build| build < FIRST_BUILD);
    let why = match (choice, trouble) {
        (Choice::Off, _) => Why::SetOff,
        (_, Some(trouble)) => Why::Trouble(trouble),
        (_, None) if old(false) => Why::OldWindows,
        (_, None) if !pc.driver => Why::Driver,
        (Choice::On, None) => Why::SetOn,
        (Choice::Automatic, None) if old(true) => Why::OldWindows,
        (Choice::Automatic, None) => match pc.card {
            Some(card) if card.automatic(pc.compute) => Why::ForCard(card.name.clone()),
            Some(card) if card.integrated => Why::BuiltIn(card.name.clone()),
            Some(card) if card.rdna4() => Why::CopyEngineOnly(card.name.clone()),
            Some(card) => Why::NotForCard(card.name.clone()),
            None => Why::UnknownCard,
        },
    };
    Decision {
        d3d12: matches!(why, Why::SetOn | Why::ForCard(_)),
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
    /// The swap chain refused the driver's D3D12 queue. Windows then hands out another one at once.
    pub refused: bool,
    /// As [`Pc::compute`].
    pub compute: bool,
    pub pictures: u64,
}

/// Watches a display on D3D12 until its first picture.
///
/// Windows draws every new swap chain once, also for a desktop on which nothing moves and for the
/// lock screen, so a display that is drawn and stays without a picture has failed. The time runs
/// only while Windows draws, or after a refusal that no new swap chain followed.
#[derive(Debug, Default)]
pub struct FirstPicture {
    card_seen: bool,
    since: Option<Instant>,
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
    /// The display as it is `now`. `cards` lists the PC's cards, and is empty when they could not
    /// be listed.
    pub fn see(
        &mut self,
        why: &Why,
        sight: Sight,
        cards: impl FnOnce() -> Vec<Card>,
        now: Instant,
    ) -> Option<Trouble> {
        if self.done || sight.renders == (0, 0) {
            return None;
        }
        let by_card = matches!(why, Why::ForCard(_));
        if !std::mem::replace(&mut self.card_seen, true) && by_card {
            let cards = cards();
            let known = |card: &Card| card.luid == sight.renders && card.automatic(sight.compute);
            if !cards.is_empty() && !cards.iter().any(known) {
                self.done = true;
                return Some(Trouble::OtherCard);
            }
        }
        if sight.pictures > 0 {
            self.done = true;
            return None;
        }
        if !sight.drawn && !sight.refused {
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
    /// Why the display `id` stays on D3D11, about to be created on `card` where that is known.
    pub fn trouble(&self, id: u64, card: Option<(u32, i32)>) -> Option<Trouble> {
        let own = self.displays.get(&id).and_then(|record| record.trouble);
        let slow = card.is_some_and(|card| self.slow_cards.contains(&card));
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
