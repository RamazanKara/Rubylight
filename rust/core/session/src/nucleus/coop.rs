//! A Nucleus session: one game whose instances Nucleus starts together, one
//! slot per instance. A background stream is a session with one private
//! slot; a co-op session has a slot per player, and devices join free slots.
//!
//! Each slot owns a virtual pad by XInput index, which the profile gives the
//! slot's instance alone, so a device's controller reaches only its own
//! instance. A device that drops keeps its slot for [`GRACE`].
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// How long a dropped device keeps its slot, and an empty session runs.
pub const GRACE: Duration = Duration::from_secs(120);
/// XInput has four user indices, so at most four players have a pad.
pub const MAX_PLAYERS: usize = 4;
/// The device permission to join someone's co-op session (a paired
/// client's extra field, "Can join co-op games" on the device's page).
pub const DEVICE_KEY: &str = "coop_join";

/// Whether this device may join co-op sessions. Joining is a launch of the
/// co-op entry, so it needs `launches` (Launch apps), and "Play games"
/// includes it: a device whose page never set it joins, `true` or `"true"`
/// keeps it in, and an explicit `false` (or any other value) keeps it out.
pub fn may_join(extra: &BTreeMap<String, serde_json::Value>, launches: bool) -> bool {
    launches
        && match extra.get(DEVICE_KEY) {
            // null is how the console clears it.
            None | Some(serde_json::Value::Null) => true,
            Some(v) => v == true || v == "true",
        }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One device streams a game in the background of the PC.
    Background,
    /// Several devices each play their own instance.
    Coop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "reason", content = "detail")]
pub enum End {
    /// Ended from the console or by the host.
    Ended,
    /// Every player left and none returned within [`GRACE`].
    Empty,
    /// An instance or Nucleus exited while the session ran.
    Crashed(String),
    /// Nucleus did not start the game.
    Failed(String),
}
impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ended => f.write_str("ended"),
            Self::Empty => f.write_str("every player left"),
            Self::Crashed(why) => write!(f, "the game stopped: {why}"),
            Self::Failed(why) => write!(f, "the game did not start: {why}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Nucleus is starting the instances.
    Starting,
    Running,
    Ended(End),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seat {
    /// The paired device's id.
    pub device: String,
    pub name: String,
    /// Since when the device's stream is gone; None while it streams.
    pub away_since: Option<Instant>,
    /// The seat can expire while the other players keep playing.
    pub ended_at: std::sync::Arc<std::sync::OnceLock<Instant>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The XInput user index of the slot's virtual pad.
    pub pad: u8,
    /// The instance's game window, once found.
    pub window: Option<u64>,
    pub seat: Option<Seat>,
}

/// Why a device may not take a slot. The text is what the client shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Full { title: String },
    Ended { title: String },
    Private { title: String },
    Kicked { title: String },
    NotPermitted,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full { title } => write!(f, "Every player slot of the {title} co-op session is taken"),
            Self::Ended { title } => write!(f, "The {title} co-op session has ended"),
            Self::Private { title } => write!(
                f,
                "{title} is streaming in the background for another device; it cannot be joined"
            ),
            Self::Kicked { title } => write!(
                f,
                "This device was removed from the {title} co-op session; it can join the next one"
            ),
            Self::NotPermitted => f.write_str(
                "This device may not join co-op games: turn on “Can join co-op games” for it in the Rubylight console",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    /// A free slot.
    Seated(usize),
    /// The device's own slot, which it kept while away.
    Returned(usize),
}
impl Joined {
    pub fn slot(self) -> usize {
        match self {
            Self::Seated(slot) | Self::Returned(slot) => slot,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A device away for longer than [`GRACE`] lost its slot.
    Freed {
        slot: usize,
        device: String,
    },
    Ended(End),
}

/// A player as the console and the native API show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlayerView {
    pub slot: usize,
    pub device: Option<String>,
    pub name: Option<String>,
    pub away: bool,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: u32,
    pub kind: Kind,
    /// Nucleus' GUID of the game.
    pub game: String,
    pub title: String,
    owner: Option<String>,
    pub slots: Vec<Slot>,
    pub phase: Phase,
    kicked: BTreeSet<String>,
    ready_since: Option<Instant>,
    empty_since: Option<Instant>,
}

impl Session {
    /// A device starts in the first slot. A console start leaves every slot
    /// free and gives no device the owner's exception to join permissions.
    pub fn new<'a>(
        id: u32,
        kind: Kind,
        game: &str,
        title: &str,
        pads: &[u8],
        owner: impl Into<Option<(&'a str, &'a str)>>,
    ) -> Result<Self, String> {
        if pads.is_empty() || pads.len() > MAX_PLAYERS {
            return Err(format!(
                "a session has 1 to {MAX_PLAYERS} players, not {}",
                pads.len()
            ));
        }
        let owner = owner.into();
        if kind == Kind::Background && (pads.len() != 1 || owner.is_none()) {
            return Err("a background stream has one player".into());
        }
        let unique: BTreeSet<_> = pads.iter().collect();
        if unique.len() != pads.len() || pads.iter().any(|&p| usize::from(p) >= MAX_PLAYERS) {
            return Err(format!(
                "each player needs an XInput pad of its own, not {pads:?}"
            ));
        }
        let mut slots: Vec<Slot> = pads
            .iter()
            .map(|&pad| Slot {
                pad,
                window: None,
                seat: None,
            })
            .collect();
        slots[0].seat = owner.map(|(device, name)| Seat {
            device: device.into(),
            name: name.into(),
            away_since: None,
            ended_at: Default::default(),
        });
        Ok(Self {
            id,
            kind,
            game: game.into(),
            title: title.into(),
            owner: owner.map(|(device, _)| device.to_owned()),
            slots,
            phase: Phase::Starting,
            kicked: BTreeSet::new(),
            ready_since: None,
            empty_since: None,
        })
    }

    pub fn ended(&self) -> bool {
        matches!(self.phase, Phase::Ended(_))
    }

    pub fn slot_of(&self, device: &str) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.seat.as_ref().is_some_and(|seat| seat.device == device))
    }

    /// The owner may return even with Join co-op disabled. This is the
    /// same permission for the Resume button and the actual admission.
    pub fn allows_join(&self, device: &str, permitted: bool) -> bool {
        permitted || self.owner.as_deref() == Some(device)
    }

    /// Take a slot, or return to the device's own. `permitted` is the
    /// device's Join co-op permission; only the session's owner needs none to
    /// return, so taking the permission away also keeps a joined player from
    /// coming back. A device without it learns nothing of the session, not even
    /// its title.
    pub fn join(&mut self, device: &str, name: &str, permitted: bool) -> Result<Joined, Refused> {
        let seated = self.slot_of(device);
        if !self.allows_join(device, permitted) {
            return Err(Refused::NotPermitted);
        }
        let title = self.title.clone();
        if self.ended() {
            return Err(Refused::Ended { title });
        }
        if let Some(slot) = seated {
            // A Join can beat the next tick to a vacated seat. It must
            // not reset an already expired reservation or Resume.
            if self.kind == Kind::Coop
                && self
                    .rejoin_left(slot, Instant::now())
                    .is_some_and(|left| left.is_zero())
            {
                return Err(Refused::Ended { title });
            }
            if let Some(seat) = self.slots[slot].seat.as_mut() {
                seat.away_since = None;
                seat.name = name.into();
            }
            self.empty_since = None;
            return Ok(Joined::Returned(slot));
        }
        if self.kind == Kind::Background {
            return Err(Refused::Private { title });
        }
        if self.kicked.contains(device) {
            return Err(Refused::Kicked { title });
        }
        if !permitted {
            return Err(Refused::NotPermitted);
        }
        let Some(slot) = self.slots.iter().position(|s| s.seat.is_none()) else {
            return Err(Refused::Full { title });
        };
        self.slots[slot].seat = Some(Seat {
            device: device.into(),
            name: name.into(),
            away_since: None,
            ended_at: Default::default(),
        });
        self.empty_since = None;
        Ok(Joined::Seated(slot))
    }

    /// The device's stream ended; it keeps its slot for [`GRACE`].
    pub fn leave(&mut self, device: &str, now: Instant) {
        if let Some(slot) = self.slot_of(device)
            && let Some(seat) = self.slots[slot].seat.as_mut()
        {
            seat.away_since.get_or_insert(now);
        }
    }

    /// Remove a player; they cannot rejoin this session. Returns the device.
    pub fn kick(&mut self, slot: usize) -> Option<String> {
        let seat = self.slots.get_mut(slot)?.seat.take()?;
        self.kicked.insert(seat.device.clone());
        Some(seat.device)
    }

    /// The devices removed from this session, which cannot rejoin it.
    pub fn kicked(&self) -> impl Iterator<Item = &str> {
        self.kicked.iter().map(String::as_str)
    }

    /// The instances' `windows` so far, in slot order. A player whose window
    /// is there plays while Nucleus still starts the others, which takes
    /// minutes with a slow game (#516).
    pub fn show(&mut self, windows: &[Option<u64>]) {
        if self.ended() {
            return;
        }
        for (slot, window) in self.slots.iter_mut().zip(windows) {
            slot.window = *window;
        }
    }

    /// Nucleus started the instances; `windows` in slot order.
    pub fn running(&mut self, windows: &[Option<u64>]) {
        if self.ended() {
            return;
        }
        self.show(windows);
        self.phase = Phase::Running;
    }

    /// Whether a player has their game: seated, with its window there.
    pub fn plays(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.seat.is_some() && slot.window.is_some())
    }

    /// End the session; the first reason stays.
    pub fn end(&mut self, why: End) -> bool {
        self.end_at(why, Instant::now())
    }

    fn end_at(&mut self, why: End, now: Instant) -> bool {
        if self.ended() {
            return false;
        }
        self.phase = Phase::Ended(why);
        for seat in self.slots.iter().filter_map(|s| s.seat.as_ref()) {
            let _ = seat.ended_at.set(now);
        }
        true
    }

    /// How much longer the away device in `slot` keeps it: None for a free
    /// slot or a device that streams, zero once the next tick frees it.
    pub fn rejoin_left(&self, slot: usize, now: Instant) -> Option<Duration> {
        let since = self.slots.get(slot)?.seat.as_ref()?.away_since?;
        Some(GRACE.saturating_sub(now.saturating_duration_since(since)))
    }

    /// Console launches have no owner and never grant owner privileges.
    pub fn started_on_pc(&self) -> bool {
        self.owner.is_none()
    }

    /// Time left on the session's own grace period when nobody is playing.
    pub fn empty_left(&self, now: Instant) -> Option<Duration> {
        self.empty_since
            .map(|since| GRACE.saturating_sub(now.saturating_duration_since(since)))
    }

    /// Free slots of devices away too long; end a session left empty.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.ended() {
            return events;
        }
        // When the last player left, before their slots are freed.
        let last_left = self
            .slots
            .iter()
            .filter_map(|s| s.seat.as_ref()?.away_since)
            .max();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot
                .seat
                .as_ref()
                .and_then(|s| s.away_since)
                .is_some_and(|since| now.duration_since(since) >= GRACE)
            {
                let seat = slot.seat.take().unwrap();
                let _ = seat.ended_at.set(now);
                events.push(Event::Freed {
                    slot: index,
                    device: seat.device,
                });
            }
        }
        // Join reserves a seat while the helper is still starting. That
        // reservation can expire, but the game gets its own full grace
        // period from the first running tick, even if everybody left early.
        let since = if self.started_on_pc() {
            if self.phase != Phase::Running {
                return events;
            }
            let ready = *self.ready_since.get_or_insert(now);
            last_left.unwrap_or(now).max(ready)
        } else {
            last_left.unwrap_or(now)
        };
        let streaming = self.slots.iter().any(|s| {
            s.seat
                .as_ref()
                .is_some_and(|seat| seat.away_since.is_none())
        });
        if streaming {
            self.empty_since = None;
        } else {
            let empty_since = *self.empty_since.get_or_insert(since);
            if now.duration_since(empty_since) >= GRACE && self.end_at(End::Empty, now) {
                events.push(Event::Ended(End::Empty));
            }
        }
        events
    }

    /// The pad a device's controller input goes to: its slot's, while it
    /// streams. None for every other device and once the session ended.
    pub fn route(&self, device: &str) -> Option<u8> {
        if self.ended() {
            return None;
        }
        let slot = &self.slots[self.slot_of(device)?];
        slot.seat
            .as_ref()
            .filter(|seat| seat.away_since.is_none())
            .map(|_| slot.pad)
    }

    pub fn players(&self) -> Vec<PlayerView> {
        self.slots
            .iter()
            .enumerate()
            .map(|(slot, s)| PlayerView {
                slot,
                device: s.seat.as_ref().map(|seat| seat.device.clone()),
                name: s.seat.as_ref().map(|seat| seat.name.clone()),
                away: s
                    .seat
                    .as_ref()
                    .is_some_and(|seat| seat.away_since.is_some()),
            })
            .collect()
    }
}

/// What a launch does while a session may be running. Nucleus runs one
/// game at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Admit {
    Start,
    /// Join the running co-op session of the same game, or return to the
    /// device's own background stream of it.
    Join(u32),
    /// Another session holds Nucleus; the text says which.
    Busy(String),
}

/// `device` is the launching device: the owner of a background stream
/// returns to it, nobody else does.
pub fn admit<'a>(
    current: Option<&Session>,
    game: &str,
    kind: Kind,
    device: impl Into<Option<&'a str>>,
) -> Admit {
    let Some(session) = current.filter(|s| !s.ended()) else {
        return Admit::Start;
    };
    let returns = device
        .into()
        .is_some_and(|device| match (kind, session.kind) {
            (Kind::Coop, Kind::Coop) => true,
            (Kind::Background, Kind::Background) => session.slot_of(device).is_some(),
            _ => false,
        });
    if returns && session.game == game {
        return Admit::Join(session.id);
    }
    let what = match session.kind {
        Kind::Background => "a background stream",
        Kind::Coop => "a co-op session",
    };
    Admit::Busy(format!(
        "The co-op helper is running {} for {what}; it runs one game at a time. End it in the web console first",
        session.title
    ))
}

/// How many players a new co-op session gets: the handler's maximum, capped
/// by the setting and by the XInput indices the PC's own pads leave free.
pub fn players(handler_max: u32, setting: u32, free_pads: usize) -> Result<usize, String> {
    if free_pads == 0 {
        return Err("All four XInput controller slots are taken by controllers on the PC: disconnect one to stream through the co-op helper".into());
    }
    let count = (handler_max as usize)
        .min(setting.clamp(1, MAX_PLAYERS as u32) as usize)
        .min(free_pads);
    Ok(count.max(1))
}

/// The XInput index a new virtual pad took: the one index connected now
/// that was not before. None when none or several changed.
pub fn new_pad(before: [bool; MAX_PLAYERS], after: [bool; MAX_PLAYERS]) -> Option<u8> {
    let mut added = (0..MAX_PLAYERS).filter(|&i| after[i] && !before[i]);
    let first = added.next()?;
    added.next().is_none().then_some(first as u8)
}

#[cfg(test)]
mod tests;
