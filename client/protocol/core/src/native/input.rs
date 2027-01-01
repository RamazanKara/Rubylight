//! Input: the events, and both ends of the log that repeats them until they are applied.
//!
//! The rules and the code are [`crate::input_repeat`]'s: an *edge* (a key, a click, a finger down)
//! has the next number of its device and stands at the front of every datagram until the PC
//! confirms it; a *state* (a position, a stick) is only worth its newest value and names how many
//! edges of its device came before it; relative motion travels as a running total. Limits are its
//! [`LOG_ENTRIES`](crate::input_repeat::LOG_ENTRIES) and
//! [`LOG_BYTES`](crate::input_repeat::LOG_BYTES). What differs:
//!
//! - There is no second way for edges. The datagram right after one is its first copy, the next
//!   follow 2 and 4 ms later. With the log full an edge has to wait ([`InputSender::edge`]).
//! - Its channels are devices: [`KEYBOARD`], [`MOUSE`], [`PEN`], [`TOUCH`], [`TOUCHPAD`], and
//!   [`CONTROLLER`] + n for everything a controller has.
//! - The part's `epoch` is the **round**. After 1.0 s of silence the PC releases what is held and
//!   starts the next round ([`InputReceiver::release`]); its feedback names it. Datagrams of an older
//!   round are dropped. Nightjar starts afresh with it: first the focus edge with the lease it has,
//!   then a state of everything held. Nobody else numbers rounds, and 0 is none.
//! - Long text takes its number here and travels on the text stream ([`super::record::Text`]). The
//!   keyboard's later edges wait for it.
//!
//! # Part
//!
//! After the part's head: `number: u32`, which datagram of this round it is, from 1, then
//! [`crate::input_repeat`]'s body: the number of edges, the edges, the states. The confirmation
//! counts in the same numbers.
//!
//! # Event
//!
//! `kind: u8`, `lease: u16`, `surface: u16`, then by kind. A *place* is `revision: u16` of the
//! surface's transform, `x: u16`, `y: u16` from 0 at its left and upper edge to 65535 at the other.
//!
//! | Kind | Event | Is | Fields |
//! |---|---|---|---|
//! | 1 | [`What::Key`] | edge | key u8 (Windows virtual key), flags u8, modifiers u8, down u8 |
//! | 2 | [`What::Text`] | edge | UTF-8 to the end |
//! | 3 | [`What::Button`] | edge | button u8, flags u8 (1 down, 2 has a place), place |
//! | 4 | [`What::Wheel`] | edge | x i16, y i16 in 1/120 notch, flags u8 (2 has a place), place |
//! | 5 | [`What::Focus`] | edge | none: lease and surface are the new ones |
//! | 6 | [`What::Contact`] | both | contact u8, action u8, place, pressure, major, minor, rotation u16 each |
//! | 7 | [`What::Pen`] | both | action u8, tool u8, buttons u8, tilt u8, place, pressure, rotation, roll u16 each |
//! | 8 | [`What::Touchpad`] | both | buttons u8, width and height in mm u16 each, 5 × (contact u8, x u16, y u16) |
//! | 9 | [`What::Arrival`] | edge | family u8, capabilities u16, buttons u32, vendor u16, product u16 |
//! | 10 | [`What::Left`] | edge | none |
//! | 11 | [`What::Pad`] | both | buttons u32, triggers 2 × u8, sticks 4 × i16 |
//! | 12 | [`What::Motion`] | state | sensor u8, 3 × f32 |
//! | 13 | [`What::HeldKeys`] | state | 16 × (key u8, flags u8), key 0 for none |
//! | 14 | [`What::Pointer`] | state | buttons u8, flags u8 (2 has a place), place |
//! | 15 | [`What::Move`] | neither | never sent: what the total gained |
//!
//! Numbers that Moonlight's input packets have as well (keys, buttons, actions, tools, families,
//! capabilities) mean the same here.
//!
//! # Lease
//!
//! One lease for keyboard, mouse, pen and touch. A deliberate click elsewhere sends a focus edge on
//! [`MOUSE`] with the next lease number and the new surface, then the click with it. The PC takes
//! the edge or refuses it ([`super::record::Urgent::Focus`]), and [`Leases`] drops all that
//! carries a lease it didn't take. For a controller `lease` is the generation its arrival began, and
//! `surface` is the touchpad a contact is on, otherwise 0.

use alloc::vec::Vec;

use super::datagram::{PartHead, kind};
use super::{Fields, MAX_CONTROLLERS};
use crate::direct_input::StreamKey;
use crate::input_repeat::{Confirm, DecodeError, MAX_EVENT_BYTES, MAX_LOGGED_BYTES};
use crate::input_repeat::{Packets, Receiver, Sender};

pub const KEYBOARD: u8 = 0x02;
pub const MOUSE: u8 = crate::input_repeat::MOUSE_CHANNEL;
pub const PEN: u8 = 0x04;
pub const TOUCH: u8 = 0x05;
/// A physical touchpad, whole frames of it.
pub const TOUCHPAD: u8 = 0x06;
/// The first controller's device.
pub const CONTROLLER: u8 = 0x10;

/// Fingers one surface has.
pub const MAX_CONTACTS: u8 = 16;
/// Fingers in a touchpad's frame.
pub const TOUCHPAD_CONTACTS: usize = 5;
/// Keys a state holds.
pub const HELD_KEYS: usize = 16;
/// Text an edge takes; longer text goes over the text stream.
pub const MAX_SHORT_TEXT: usize = MAX_LOGGED_BYTES - HEAD_BYTES;
/// Text one record there takes.
pub const MAX_LONG_TEXT: usize = MAX_EVENT_BYTES - HEAD_BYTES;

const HEAD_BYTES: usize = 5;
const DOWN: u8 = 1;
const PLACED: u8 = 2;
/// [`What::Contact`]'s and [`What::Pen`]'s actions.
pub mod action {
    pub const HOVER: u8 = 0;
    pub const DOWN: u8 = 1;
    pub const UP: u8 = 2;
    pub const MOVE: u8 = 3;
    pub const CANCEL: u8 = 4;
    pub const BUTTON: u8 = 5;
    pub const LEAVE: u8 = 6;
    pub const CANCEL_ALL: u8 = 7;
}

mod event {
    pub const KEY: u8 = 1;
    pub const TEXT: u8 = 2;
    pub const BUTTON: u8 = 3;
    pub const WHEEL: u8 = 4;
    pub const FOCUS: u8 = 5;
    pub const CONTACT: u8 = 6;
    pub const PEN: u8 = 7;
    pub const TOUCHPAD: u8 = 8;
    pub const ARRIVAL: u8 = 9;
    pub const LEFT: u8 = 10;
    pub const PAD: u8 = 11;
    pub const MOTION: u8 = 12;
    pub const HELD_KEYS: u8 = 13;
    pub const POINTER: u8 = 14;
    pub const MOVE: u8 = 15;
}

/// A point on a surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The surface's transform it was made with. Input for an old one is dropped.
    pub revision: u16,
    pub x: u16,
    pub y: u16,
}

/// Something a device did, or how it stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What<'a> {
    Key {
        key: u8,
        flags: u8,
        modifiers: u8,
        down: bool,
    },
    Text(&'a str),
    /// A mouse button. An absolute pointer names where; a relative one has its total.
    Button {
        button: u8,
        down: bool,
        place: Option<Place>,
    },
    Wheel {
        x: i16,
        y: i16,
        place: Option<Place>,
    },
    Focus,
    Contact {
        contact: u8,
        action: u8,
        place: Place,
        pressure: u16,
        major: u16,
        minor: u16,
        rotation: u16,
    },
    Pen {
        action: u8,
        tool: u8,
        buttons: u8,
        tilt: u8,
        place: Place,
        pressure: u16,
        rotation: u16,
        roll: u16,
    },
    /// Every finger on the touchpad: its id and its place, 0 to 65535.
    Touchpad {
        buttons: u8,
        width_mm: u16,
        height_mm: u16,
        contacts: [Option<(u8, u16, u16)>; TOUCHPAD_CONTACTS],
    },
    Arrival {
        family: u8,
        capabilities: u16,
        buttons: u32,
        vendor: u16,
        product: u16,
    },
    Left,
    Pad {
        buttons: u32,
        triggers: [u8; 2],
        sticks: [i16; 4],
    },
    Motion {
        sensor: u8,
        xyz: [f32; 3],
    },
    HeldKeys([(u8, u8); HELD_KEYS]),
    /// Buttons held, as bits from button 1, and an absolute pointer's place.
    Pointer {
        buttons: u8,
        place: Option<Place>,
    },
    Move {
        dx: i16,
        dy: i16,
    },
}

/// One event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event<'a> {
    pub lease: u16,
    pub surface: u16,
    pub what: What<'a>,
}

fn put_place(out: &mut Vec<u8>, place: Option<Place>) {
    let place = place.unwrap_or_default();
    for value in [place.revision, place.x, place.y] {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

fn place(f: &mut Fields<'_>) -> Option<Place> {
    Some(Place {
        revision: f.u16()?,
        x: f.u16()?,
        y: f.u16()?,
    })
}

fn placed(place: Option<Place>) -> u8 {
    if place.is_some() { PLACED } else { 0 }
}

impl<'a> Event<'a> {
    /// Appends the event's bytes.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        let kind = match self.what {
            What::Key { .. } => event::KEY,
            What::Text(_) => event::TEXT,
            What::Button { .. } => event::BUTTON,
            What::Wheel { .. } => event::WHEEL,
            What::Focus => event::FOCUS,
            What::Contact { .. } => event::CONTACT,
            What::Pen { .. } => event::PEN,
            What::Touchpad { .. } => event::TOUCHPAD,
            What::Arrival { .. } => event::ARRIVAL,
            What::Left => event::LEFT,
            What::Pad { .. } => event::PAD,
            What::Motion { .. } => event::MOTION,
            What::HeldKeys(_) => event::HELD_KEYS,
            What::Pointer { .. } => event::POINTER,
            What::Move { .. } => event::MOVE,
        };
        out.push(kind);
        out.extend_from_slice(&self.lease.to_le_bytes());
        out.extend_from_slice(&self.surface.to_le_bytes());
        match self.what {
            What::Key {
                key,
                flags,
                modifiers,
                down,
            } => out.extend_from_slice(&[key, flags, modifiers, u8::from(down)]),
            What::Text(text) => out.extend_from_slice(text.as_bytes()),
            What::Button {
                button,
                down,
                place,
            } => {
                out.extend_from_slice(&[button, u8::from(down) | placed(place)]);
                put_place(out, place);
            }
            What::Wheel { x, y, place } => {
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
                out.push(placed(place));
                put_place(out, place);
            }
            What::Focus | What::Left => {}
            What::Contact {
                contact,
                action,
                place,
                pressure,
                major,
                minor,
                rotation,
            } => {
                out.extend_from_slice(&[contact, action]);
                put_place(out, Some(place));
                for value in [pressure, major, minor, rotation] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            What::Pen {
                action,
                tool,
                buttons,
                tilt,
                place,
                pressure,
                rotation,
                roll,
            } => {
                out.extend_from_slice(&[action, tool, buttons, tilt]);
                put_place(out, Some(place));
                for value in [pressure, rotation, roll] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            What::Touchpad {
                buttons,
                width_mm,
                height_mm,
                contacts,
            } => {
                out.push(buttons);
                out.extend_from_slice(&width_mm.to_le_bytes());
                out.extend_from_slice(&height_mm.to_le_bytes());
                for contact in contacts {
                    let (id, x, y) = contact.unwrap_or((NO_CONTACT, 0, 0));
                    out.push(id);
                    out.extend_from_slice(&x.to_le_bytes());
                    out.extend_from_slice(&y.to_le_bytes());
                }
            }
            What::Arrival {
                family,
                capabilities,
                buttons,
                vendor,
                product,
            } => {
                out.push(family);
                out.extend_from_slice(&capabilities.to_le_bytes());
                out.extend_from_slice(&buttons.to_le_bytes());
                out.extend_from_slice(&vendor.to_le_bytes());
                out.extend_from_slice(&product.to_le_bytes());
            }
            What::Pad {
                buttons,
                triggers,
                sticks,
            } => {
                out.extend_from_slice(&buttons.to_le_bytes());
                out.extend_from_slice(&triggers);
                for value in sticks {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            What::Motion { sensor, xyz } => {
                out.push(sensor);
                for value in xyz {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            What::HeldKeys(keys) => {
                for (key, flags) in keys {
                    out.extend_from_slice(&[key, flags]);
                }
            }
            What::Pointer { buttons, place } => {
                out.extend_from_slice(&[buttons, placed(place)]);
                put_place(out, place);
            }
            What::Move { dx, dy } => {
                out.extend_from_slice(&dx.to_le_bytes());
                out.extend_from_slice(&dy.to_le_bytes());
            }
        }
    }

    /// `None` for a kind this version doesn't know, a wrong length or a value out of range. Such
    /// an edge still counts, and does nothing.
    pub fn decode(packet: &'a [u8]) -> Option<Self> {
        let mut f = Fields(packet);
        let (kind, lease, surface) = (f.u8()?, f.u16()?, f.u16()?);
        let what = match kind {
            event::KEY => What::Key {
                key: f.u8()?,
                flags: f.u8()?,
                modifiers: f.u8()?,
                down: f.u8()? & DOWN != 0,
            },
            event::TEXT => {
                let text = core::str::from_utf8(core::mem::take(&mut f.0)).ok()?;
                What::Text(Some(text).filter(|text| !text.is_empty())?)
            }
            event::BUTTON => {
                let (button, flags) = (f.u8()?, f.u8()?);
                What::Button {
                    button,
                    down: flags & DOWN != 0,
                    place: place(&mut f).filter(|_| flags & PLACED != 0),
                }
            }
            event::WHEEL => {
                let (x, y, flags) = (f.i16()?, f.i16()?, f.u8()?);
                What::Wheel {
                    x,
                    y,
                    place: place(&mut f).filter(|_| flags & PLACED != 0),
                }
            }
            event::FOCUS => What::Focus,
            event::CONTACT => What::Contact {
                contact: f.u8()?,
                action: f.u8()?,
                place: place(&mut f)?,
                pressure: f.u16()?,
                major: f.u16()?,
                minor: f.u16()?,
                rotation: f.u16()?,
            },
            event::PEN => What::Pen {
                action: f.u8()?,
                tool: f.u8()?,
                buttons: f.u8()?,
                tilt: f.u8()?,
                place: place(&mut f)?,
                pressure: f.u16()?,
                rotation: f.u16()?,
                roll: f.u16()?,
            },
            event::TOUCHPAD => {
                let (buttons, width_mm, height_mm) = (f.u8()?, f.u16()?, f.u16()?);
                let mut contacts = [None; TOUCHPAD_CONTACTS];
                for contact in &mut contacts {
                    let (id, x, y) = (f.u8()?, f.u16()?, f.u16()?);
                    *contact = (id != NO_CONTACT).then_some((id, x, y));
                }
                What::Touchpad {
                    buttons,
                    width_mm,
                    height_mm,
                    contacts,
                }
            }
            event::ARRIVAL => What::Arrival {
                family: f.u8()?,
                capabilities: f.u16()?,
                buttons: f.u32()?,
                vendor: f.u16()?,
                product: f.u16()?,
            },
            event::LEFT => What::Left,
            event::PAD => What::Pad {
                buttons: f.u32()?,
                triggers: f.array()?,
                sticks: [f.i16()?, f.i16()?, f.i16()?, f.i16()?],
            },
            event::MOTION => What::Motion {
                sensor: f.u8()?,
                xyz: [float(&mut f)?, float(&mut f)?, float(&mut f)?],
            },
            event::HELD_KEYS => {
                let mut keys = [(0, 0); HELD_KEYS];
                for key in &mut keys {
                    *key = (f.u8()?, f.u8()?);
                }
                What::HeldKeys(keys)
            }
            event::POINTER => {
                let (buttons, flags) = (f.u8()?, f.u8()?);
                What::Pointer {
                    buttons,
                    place: place(&mut f).filter(|_| flags & PLACED != 0),
                }
            }
            event::MOVE => What::Move {
                dx: f.i16()?,
                dy: f.i16()?,
            },
            _ => return None,
        };
        let event = Self {
            lease,
            surface,
            what,
        };
        (f.0.is_empty() && event.in_range()).then_some(event)
    }

    fn in_range(&self) -> bool {
        match self.what {
            What::Key { key, .. } => key != 0,
            What::Button { button, .. } => matches!(button, 1..=5),
            What::Contact {
                contact, action, ..
            } => contact < MAX_CONTACTS && action <= action::CANCEL_ALL,
            What::Pen { action, tool, .. } => action <= action::CANCEL_ALL && tool <= 2,
            What::Motion { sensor, .. } => matches!(sensor, 1 | 2),
            _ => true,
        }
    }

    /// Whether `device` has such events.
    pub fn belongs_to(&self, device: u8) -> bool {
        let controller = (CONTROLLER..CONTROLLER + MAX_CONTROLLERS).contains(&device);
        match self.what {
            What::Key { .. } | What::Text(_) | What::HeldKeys(_) => device == KEYBOARD,
            What::Button { .. }
            | What::Wheel { .. }
            | What::Focus
            | What::Pointer { .. }
            | What::Move { .. } => device == MOUSE,
            What::Pen { .. } => device == PEN,
            What::Contact { .. } => device == TOUCH || controller,
            What::Touchpad { .. } => device == TOUCHPAD,
            What::Arrival { .. } | What::Left | What::Pad { .. } | What::Motion { .. } => {
                controller
            }
        }
    }

    fn can_be_edge(&self) -> bool {
        !matches!(
            self.what,
            What::Motion { .. } | What::HeldKeys(_) | What::Pointer { .. } | What::Move { .. }
        )
    }

    fn can_be_state(&self) -> bool {
        match self.what {
            What::Contact { action, .. } | What::Pen { action, .. } => {
                matches!(action, action::HOVER | action::MOVE)
            }
            What::Touchpad { .. }
            | What::Pad { .. }
            | What::Motion { .. }
            | What::HeldKeys(_)
            | What::Pointer { .. } => true,
            _ => false,
        }
    }
}

const NO_CONTACT: u8 = 0xFF;

fn float(f: &mut Fields<'_>) -> Option<f32> {
    f.u32()
        .map(f32::from_bits)
        .filter(|value| value.is_finite())
}

/// What [`crate::input_repeat`] has to know about events.
static EVENTS: Packets = Packets {
    key,
    follow,
    joins: |_| None,
    moved: |dx, dy, apply| {
        let ([a, b], [c, d]) = (dx.to_le_bytes(), dy.to_le_bytes());
        // The receiver knows the lease: that of the mouse's last focus edge.
        apply(&[event::MOVE, 0, 0, 0, 0, a, b, c, d]);
    },
};

fn key(device: u8, packet: &[u8]) -> StreamKey {
    let Some(&kind) = packet.first() else {
        return StreamKey::Other;
    };
    let field = |at: usize| packet.get(HEAD_BYTES + at).copied().unwrap_or(0);
    let controller = device.wrapping_sub(CONTROLLER);
    match kind {
        event::PAD if controller < MAX_CONTROLLERS => StreamKey::Controller(controller),
        event::MOTION if controller < MAX_CONTROLLERS => StreamKey::ControllerMotion {
            controller,
            motion_type: field(0),
        },
        // The finger, and for a controller its touchpad.
        event::CONTACT => StreamKey::Native {
            device,
            item: 1 + field(0) % MAX_CONTACTS + MAX_CONTACTS * (packet.get(3).unwrap_or(&0) % 8),
        },
        event::PEN | event::TOUCHPAD | event::HELD_KEYS | event::POINTER => {
            StreamKey::Native { device, item: 0 }
        }
        _ => StreamKey::Other,
    }
}

/// Brings a state that still waits up to date with an edge after it. False when the edge says it
/// all, or the state was another lease's or controller's.
fn follow(device: u8, edge: &[u8], state: StreamKey, packet: &mut [u8]) -> bool {
    let field = |at: usize| edge.get(HEAD_BYTES + at).copied().unwrap_or(0);
    match edge.first() {
        Some(&(event::FOCUS | event::ARRIVAL | event::LEFT)) => false,
        Some(&event::KEY) => {
            let (key, flags, down) = (field(0), field(1), field(3) & DOWN != 0);
            let (held, _) = packet[HEAD_BYTES..].as_chunks_mut::<2>();
            if let Some(slot) = held.iter_mut().find(|slot| slot[0] == key) {
                *slot = if down { [key, flags] } else { [0, 0] };
            } else if down && let Some(slot) = held.iter_mut().find(|slot| slot[0] == 0) {
                *slot = [key, flags];
            }
            true
        }
        Some(&event::BUTTON) => {
            let (bit, flags) = (1u8 << (field(0).wrapping_sub(1) % 8), field(1));
            let held = &mut packet[HEAD_BYTES..];
            if flags & DOWN != 0 {
                held[0] |= bit;
            } else {
                held[0] &= !bit;
            }
            if flags & PLACED != 0 {
                held[1] |= PLACED;
                held[2..8].copy_from_slice(&edge[HEAD_BYTES + 2..HEAD_BYTES + 8]);
            }
            true
        }
        Some(&event::CONTACT) if field(1) == action::CANCEL_ALL => {
            !matches!(state, StreamKey::Native { .. })
        }
        _ => key(device, edge) != state,
    }
}

/// The body of an input part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputPart<'a> {
    pub number: u32,
    /// For [`InputReceiver::part`].
    pub body: &'a [u8],
}

impl<'a> InputPart<'a> {
    pub fn decode(body: &'a [u8]) -> Option<Self> {
        let mut f = Fields(body);
        let number = f.u32().filter(|number| *number != 0)?;
        Some(Self { number, body: f.0 })
    }
}

/// What became of an edge or text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// It is in the log.
    Logged,
    /// Long text: its record was appended for the text stream.
    OnStream,
    /// The log is full. Keep it and all that comes after it, and offer them again after the next
    /// confirmation.
    Full,
    /// Not an edge of that device, or out of range. Never offer it again.
    Refused,
}

/// What a confirmation said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmed {
    /// The datagrams up to it are done with, or it is an old one.
    Here,
    /// The PC released everything: this sender began that round, empty. Send the focus edge with
    /// the lease there is, then what is held.
    NewRound,
}

/// Nightjar's end.
pub struct InputSender {
    round: u16,
    number: u32,
    log: Sender,
    /// An edge was logged since the last datagram.
    edges: bool,
    packet: Vec<u8>,
    message: Vec<u8>,
    body: Vec<u8>,
}

impl Default for InputSender {
    fn default() -> Self {
        Self::start(1)
    }
}

impl InputSender {
    fn start(round: u16) -> Self {
        Self {
            round,
            number: 0,
            log: Sender::carrying(&EVENTS),
            edges: false,
            packet: Vec::with_capacity(MAX_LOGGED_BYTES),
            message: Vec::new(),
            body: Vec::with_capacity(256),
        }
    }

    /// Numbers an edge and logs it.
    pub fn edge(&mut self, device: u8, event: &Event<'_>) -> Taken {
        self.packet.clear();
        event.encode_into(&mut self.packet);
        if !event.belongs_to(device)
            || !event.can_be_edge()
            || self.packet.len() > MAX_LOGGED_BYTES
            || Event::decode(&self.packet).is_none()
        {
            return Taken::Refused;
        }
        if !self.log.log_has_room() {
            return Taken::Full;
        }
        self.message.clear();
        self.log.transition(device, &self.packet, &mut self.message);
        self.edges = true;
        Taken::Logged
    }

    /// Sets the newest value of a state. `repeat` keeps it in every datagram until it is
    /// confirmed; a sensor's reading goes without. False for an event that is no state of `device`.
    pub fn state(&mut self, device: u8, event: &Event<'_>, repeat: bool) -> bool {
        if !event.belongs_to(device) || !event.can_be_state() {
            return false;
        }
        self.packet.clear();
        event.encode_into(&mut self.packet);
        Event::decode(&self.packet).is_some() && self.log.state(device, &self.packet, repeat)
    }

    /// Adds relative mouse motion.
    pub fn motion(&mut self, dx: i32, dy: i32) {
        self.log.motion(dx, dy);
    }

    /// Typed text: an edge, or with more than [`MAX_SHORT_TEXT`] bytes a record for the text
    /// stream, appended to `stream`. Cut what is longer than [`MAX_LONG_TEXT`].
    pub fn text(&mut self, lease: u16, surface: u16, text: &str, stream: &mut Vec<u8>) -> Taken {
        if text.is_empty() || text.len() > MAX_LONG_TEXT {
            return Taken::Refused;
        }
        let event = Event {
            lease,
            surface,
            what: What::Text(text),
        };
        if text.len() <= MAX_SHORT_TEXT {
            return self.edge(KEYBOARD, &event);
        }
        self.packet.clear();
        event.encode_into(&mut self.packet);
        self.message.clear();
        // Too long for the log, so this only numbers it.
        self.log
            .transition(KEYBOARD, &self.packet, &mut self.message);
        super::record::Text {
            round: self.round,
            number: self.log.count(KEYBOARD),
            lease,
            surface,
            text,
        }
        .encode_into(stream);
        Taken::OnStream
    }

    /// Whether something was added that no datagram has carried: send one now.
    pub fn fresh(&self) -> bool {
        self.log.fresh()
    }

    /// How long after the last datagram to send the next; `None` with nothing to repeat.
    pub fn repeat_after_ms(&self) -> Option<u32> {
        self.log.repeat_after_ms()
    }

    /// Appends the next datagram's sealed part, head and all. False, with `out` as it was, when
    /// there is nothing to send.
    pub fn write(&mut self, out: &mut Vec<u8>) -> bool {
        let Some(number) = self.number.checked_add(1) else {
            return false;
        };
        if !self.log.write(number, &mut self.body) {
            return false;
        }
        self.number = number;
        if core::mem::take(&mut self.edges) {
            self.log.left_alone();
        }
        let head = PartHead {
            kind: kind::INPUT,
            epoch: self.round,
            ..Default::default()
        };
        out.extend_from_slice(&head.encode());
        out.extend_from_slice(&number.to_le_bytes());
        out.extend_from_slice(&self.body);
        true
    }

    /// The PC's feedback: its round and the newest datagram it applied completely.
    pub fn confirmed(&mut self, round: u16, number: u32) -> Confirmed {
        if round == self.round {
            self.log.confirmed(number.min(self.number));
        } else if super::datagram::newer(round, self.round) && round != 0 {
            *self = Self::start(round);
            return Confirmed::NewRound;
        }
        Confirmed::Here
    }
}

/// What became of a record from the text stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRead {
    /// Applied, or of an older round or already there: read on.
    Done,
    /// Edges before it are still missing. Keep it, read no further, and offer it again after the
    /// next datagram.
    Early,
}

/// The PC's end.
pub struct InputReceiver {
    round: u16,
    log: Receiver,
    /// Lease and surface of the last focus edge, taken or not: relative motion since is its.
    focus: (u16, u16),
}

impl Default for InputReceiver {
    fn default() -> Self {
        Self::start(1)
    }
}

impl InputReceiver {
    fn start(round: u16) -> Self {
        Self {
            round,
            log: Receiver::carrying(&EVENTS),
            focus: (0, 0),
        }
    }

    /// Applies a part that was opened for the first time, `epoch` from its head. `apply` gets each
    /// device's events in order; ask [`Leases`] about every one. `Ok(None)` for a part of another
    /// round: send feedback now, it names the round that holds.
    pub fn part(
        &mut self,
        epoch: u16,
        part: &InputPart<'_>,
        mut apply: impl FnMut(u8, &Event<'_>),
    ) -> Result<Option<Confirm>, DecodeError> {
        if epoch != self.round {
            return Ok(None);
        }
        let focus = &mut self.focus;
        self.log
            .datagram_on(part.number, part.body, |device, packet| {
                hand_over(focus, device, packet, &mut apply);
            })
            .map(Some)
    }

    /// Applies text from the text stream when its turn has come.
    pub fn text(
        &mut self,
        text: &super::record::Text<'_>,
        mut apply: impl FnMut(u8, &Event<'_>),
    ) -> TextRead {
        let count = self.log.count(KEYBOARD);
        if text.round != self.round {
            // A round this end hasn't begun can't be: it numbers them.
            return TextRead::Done;
        }
        if text.number <= count {
            return TextRead::Done;
        }
        if text.number - 1 != count {
            return TextRead::Early;
        }
        let event = Event {
            lease: text.lease,
            surface: text.surface,
            what: What::Text(text.text),
        };
        let focus = &mut self.focus;
        let mut packet = Vec::with_capacity(HEAD_BYTES + text.text.len());
        event.encode_into(&mut packet);
        self.log.next(KEYBOARD, &packet, &mut |device, packet| {
            hand_over(focus, device, packet, &mut apply);
        });
        TextRead::Done
    }

    /// Nothing was heard for 1.0 s and the caller let go of everything held: begins the next
    /// round.
    pub fn release(&mut self) {
        *self = Self::start(self.round.checked_add(1).unwrap_or(1));
    }

    /// For the feedback: the round, and the newest datagram applied completely.
    pub fn applied(&self) -> (u16, u32) {
        (self.round, self.log.confirmed())
    }
}

fn hand_over(
    focus: &mut (u16, u16),
    device: u8,
    packet: &[u8],
    apply: &mut impl FnMut(u8, &Event<'_>),
) {
    let Some(mut event) = Event::decode(packet).filter(|event| event.belongs_to(device)) else {
        return;
    };
    match event.what {
        What::Focus => *focus = (event.lease, event.surface),
        What::Move { .. } => (event.lease, event.surface) = *focus,
        _ => {}
    }
    apply(device, &event);
}

/// Whether an event counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admitted {
    Yes,
    /// A focus edge that was refused. Say so on urgent.
    Refused,
    /// It belongs to a lease or controller that isn't there (any more).
    No,
}

/// Which lease holds, and each controller's generation. They outlive a round.
#[derive(Clone, Debug, Default)]
pub struct Leases {
    lease: u16,
    controllers: [Option<u16>; MAX_CONTROLLERS as usize],
}

impl Leases {
    /// Judges an event in its order. `may_focus` says whether this device may have the surface a
    /// focus edge names. Lease 0 holds until the first one.
    pub fn admit(
        &mut self,
        device: u8,
        event: &Event<'_>,
        may_focus: impl FnOnce(u16) -> bool,
    ) -> Admitted {
        let held = match usize::from(device.wrapping_sub(CONTROLLER)) {
            slot if slot < self.controllers.len() => {
                let controller = &mut self.controllers[slot];
                let same = *controller == Some(event.lease);
                match event.what {
                    What::Arrival { .. } => {
                        *controller = Some(event.lease);
                        true
                    }
                    What::Left if same => {
                        *controller = None;
                        true
                    }
                    _ => same,
                }
            }
            _ if event.what == What::Focus => {
                if !may_focus(event.surface) {
                    return Admitted::Refused;
                }
                self.lease = event.lease;
                true
            }
            _ => event.lease == self.lease,
        };
        if held { Admitted::Yes } else { Admitted::No }
    }
}

#[cfg(test)]
mod tests;
