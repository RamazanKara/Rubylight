//! Which pads belong to this session, their player numbers, and XInput's requests to them.
//! Nothing here knows Windows: [`Bus`] lists and opens devices.

use rubylight_vgamepad_proto::xinput::{
    host::{IOCTL_PAD_INFO, PadIdentity},
    wire::{self, Battery, PadState},
};
use std::time::{Duration, Instant};

/// The players XInput knows.
pub const SLOTS: u32 = 4;

/// `ERROR_BAD_ARGUMENTS`: no such player, or a request XInput does not know.
pub const BAD_ARGUMENTS: u32 = 160;
/// `ERROR_DEVICE_NOT_CONNECTED`: the player has no pad.
pub const DEVICE_NOT_CONNECTED: u32 = 1167;

/// How the path of every pad of Rubylight's driver begins: the enumerator the host creates its
/// software devices under.
const OURS: &str = r"\\?\swd#rubylightxinput#";

/// A game asks for players without a pad every frame. Listing the devices takes far longer than
/// a pad's answer, so it happens this often at most.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// A pad that is not this session's is not asked again while it stays. Its name can come back
/// as another pad between two looks, so what is remembered is forgotten this often.
const FORGET_EVERY: Duration = Duration::from_secs(30);

/// The request of XInput 1.1 and later for pad 0 of a device, which has no other.
const PAD_0: [u8; 3] = [0x01, 0x01, 0];

/// Whether `path` names a pad of Rubylight's driver. Windows doesn't promise the case of a path.
pub fn is_rubylight_pad(path: &[u16]) -> bool {
    let mut units = path.iter().copied();
    OURS.bytes().all(|expected| {
        units.next().is_some_and(|unit| {
            u8::try_from(unit).is_ok_and(|unit| unit.eq_ignore_ascii_case(&expected))
        })
    })
}

/// One open device.
pub trait Pad {
    /// One request and the length of its answer. `None` when the device refused or is gone.
    fn ask(&self, code: u32, input: &[u8], reply: &mut [u8]) -> Option<usize>;
}

/// Where the pads are.
pub trait Bus {
    type Pad: Pad;

    /// The Windows session of this process.
    fn session(&self) -> Option<u32>;
    /// The paths of the XInput devices that are there now, without a terminator.
    fn paths(&self) -> Option<Vec<Vec<u16>>>;
    /// Opens one for reading and for rumble. `None` when the driver refuses, as it does with a
    /// pad kept to another session.
    fn open(&self, path: &[u16]) -> Option<Self::Pad>;
}

/// `XINPUT_CAPABILITIES` and what `XInputGetCapabilitiesEx` adds to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub kind: u8,
    pub subtype: u8,
    pub flags: u16,
    /// Every button and axis the pad has, as a state with all of them set.
    pub pad: PadState,
    pub motors: [u8; 2],
    pub vendor: u16,
    pub product: u16,
    pub revision: u16,
}

struct Slot<P> {
    path: Vec<u16>,
    pad: P,
    /// What the game last asked of the large and the small motor.
    motors: [u8; 2],
}

/// The pads of this session, numbered as players.
pub struct Pads<B: Bus> {
    bus: B,
    slots: [Option<Slot<B::Pad>>; SLOTS as usize],
    looked: Option<Instant>,
    /// Pads of Rubylight's driver that are not this session's, and since when they are
    /// remembered.
    others: Vec<Vec<u16>>,
    remembered: Option<Instant>,
    /// `XInputEnable(FALSE)`: the game is in the background. It reads a pad at rest and the
    /// motors stand still.
    enabled: bool,
}

impl<B: Bus> Pads<B> {
    pub fn new(bus: B) -> Self {
        Self {
            bus,
            slots: [const { None }; SLOTS as usize],
            looked: None,
            others: Vec::new(),
            remembered: None,
            enabled: true,
        }
    }

    /// The packet number and state of `player`'s pad, Guide included.
    pub fn state(&mut self, player: u32, now: Instant) -> Result<(u32, PadState), u32> {
        let enabled = self.enabled;
        self.with(player, now, |slot| {
            let mut reply = [0; wire::STATE_LEN];
            let len = slot.pad.ask(wire::GET_STATE, &PAD_0, &mut reply)?;
            // Byte 2 says whether the pad is connected, the packet number follows the two
            // bytes after it, and the pad's own report begins with its type and length.
            if len != wire::STATE_LEN || reply[2] != 1 {
                return None;
            }
            let packet = u32::from_le_bytes([reply[5], reply[6], reply[7], reply[8]]);
            let state: &[u8; PadState::LEN] = reply[11..11 + PadState::LEN].try_into().ok()?;
            let state = PadState::from_bytes(state);
            Some((packet, if enabled { state } else { PadState::default() }))
        })
    }

    /// `XInputSetState`: both motors, each 0 to 65535.
    pub fn rumble(&mut self, player: u32, large: u16, small: u16, now: Instant) -> Result<(), u32> {
        let enabled = self.enabled;
        self.with(player, now, |slot| {
            slot.motors = [(large >> 8) as u8, (small >> 8) as u8];
            let motors = if enabled { slot.motors } else { [0; 2] };
            set_motors(&slot.pad, motors)
        })
    }

    pub fn capabilities(&mut self, player: u32, now: Instant) -> Result<Capabilities, u32> {
        self.with(player, now, |slot| {
            let mut reply = [0; wire::CAPABILITIES_LEN];
            let len = (slot.pad).ask(wire::GET_CAPABILITIES, &PAD_0, &mut reply)?;
            if len != wire::CAPABILITIES_LEN {
                return None;
            }
            let word = |at: usize| u16::from_le_bytes([reply[at], reply[at + 1]]);
            let pad: &[u8; PadState::LEN] = reply[16..16 + PadState::LEN].try_into().ok()?;
            Some(Capabilities {
                kind: reply[2],
                subtype: reply[3],
                flags: word(4),
                pad: PadState::from_bytes(pad),
                motors: [reply[34], reply[35]],
                vendor: word(6),
                product: word(8),
                revision: word(10),
            })
        })
    }

    /// `XInputGetBatteryInformation` for the pad (`headset` false) or its headset.
    pub fn battery(&mut self, player: u32, headset: bool, now: Instant) -> Result<Battery, u32> {
        self.with(player, now, |slot| {
            let mut reply = [0; wire::BATTERY_LEN];
            let request = [0x02, 0x01, 0, u8::from(headset)];
            let len = slot.pad.ask(wire::GET_BATTERY, &request, &mut reply)?;
            (len == wire::BATTERY_LEN).then_some(Battery {
                kind: reply[2],
                level: reply[3],
            })
        })
    }

    /// Whether `player` has a pad. Asks the pad nothing.
    pub fn connected(&mut self, player: u32, now: Instant) -> Result<(), u32> {
        self.with(player, now, |_| Some(()))
    }

    /// `XInputEnable`.
    pub fn enable(&mut self, enabled: bool) {
        if std::mem::replace(&mut self.enabled, enabled) == enabled {
            return;
        }
        for slot in self.slots.iter_mut() {
            let lost = slot.as_ref().is_some_and(|slot| {
                let motors = if enabled { slot.motors } else { [0; 2] };
                set_motors(&slot.pad, motors).is_none()
            });
            if lost {
                *slot = None;
            }
        }
    }

    /// `ask` for the pad of `player`. A pad that gives no answer is gone, and its player has
    /// none until the devices are listed again.
    fn with<T>(
        &mut self,
        player: u32,
        now: Instant,
        ask: impl FnOnce(&mut Slot<B::Pad>) -> Option<T>,
    ) -> Result<T, u32> {
        let index = usize::try_from(player)
            .ok()
            .filter(|index| *index < self.slots.len())
            .ok_or(BAD_ARGUMENTS)?;
        if self.slots[index].is_none() {
            self.look(now);
        }
        let slot = self.slots[index].as_mut().ok_or(DEVICE_NOT_CONNECTED)?;
        let answer = ask(slot);
        if answer.is_none() {
            self.slots[index] = None;
        }
        answer.ok_or(DEVICE_NOT_CONNECTED)
    }

    /// Lists the devices, lets go of pads that are gone and gives new ones the lowest free
    /// player numbers, in the order of the player lights the host set. A pad keeps its number
    /// as long as it is there.
    fn look(&mut self, now: Instant) {
        if (self.looked).is_some_and(|looked| now.saturating_duration_since(looked) < LOOK_EVERY) {
            return;
        }
        self.looked = Some(now);
        let (Some(session), Some(paths)) = (self.bus.session(), self.bus.paths()) else {
            return;
        };
        for slot in self.slots.iter_mut() {
            let gone =
                (slot.as_ref()).is_some_and(|slot| !paths.iter().any(|p| same(p, &slot.path)));
            if gone {
                *slot = None;
            }
        }
        let forget = (self.remembered)
            .is_none_or(|since| now.saturating_duration_since(since) >= FORGET_EVERY);
        if forget {
            self.others.clear();
            self.remembered = Some(now);
        }
        (self.others).retain(|other| paths.iter().any(|path| same(path, other)));
        let mut new = Vec::new();
        for path in paths {
            let known = (self.slots.iter().flatten()).any(|slot| same(&slot.path, &path))
                || self.others.iter().any(|other| same(other, &path));
            if known || !is_rubylight_pad(&path) {
                continue;
            }
            // The driver refuses the pad of another game here.
            let Some(pad) = self.bus.open(&path) else {
                self.others.push(path);
                continue;
            };
            let mut reply = [0; PadIdentity::LEN];
            let identity = pad
                .ask(IOCTL_PAD_INFO, &[], &mut reply)
                .and_then(|len| PadIdentity::from_bytes(reply.get(..len)?));
            match identity {
                Some(identity) if identity.session == Some(session) => {
                    new.push((identity.player, path, pad));
                }
                // A pad for every session is a stream's at the PC: not this game's.
                Some(_) => self.others.push(path),
                // No answer says nothing about whose it is.
                None => {}
            }
        }
        new.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut new = new.into_iter();
        for slot in self.slots.iter_mut().filter(|slot| slot.is_none()) {
            let Some((_, path, pad)) = new.next() else {
                break;
            };
            *slot = Some(Slot {
                path,
                pad,
                motors: [0; 2],
            });
        }
    }
}

fn set_motors(pad: &impl Pad, [large, small]: [u8; 2]) -> Option<()> {
    // Pad 0, no light, both motors, and that only the motors change.
    let request = [0, 0, large, small, wire::SET_MOTORS];
    pad.ask(wire::SET_STATE, &request, &mut []).map(|_| ())
}

fn same(a: &[u16], b: &[u16]) -> bool {
    let lower = |unit: &u16| u8::try_from(*unit).map_or(*unit, |c| c.to_ascii_lowercase().into());
    a.len() == b.len() && a.iter().map(lower).eq(b.iter().map(lower))
}

#[cfg(test)]
mod tests;
