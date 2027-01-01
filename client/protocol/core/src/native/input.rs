//! Input: the events, and in [`log`] both ends that repeat them until they are applied.
//!
//! The rules and the code are [`crate::input_repeat`]'s: an *edge* (a key, a click, a finger down)
//! has the next number of its device and stands at the front of every datagram until the PC
//! confirms it; a *state* (a position, a stick) is only worth its newest value and names how many
//! edges of its device came before it; relative motion travels as a running total. Limits are its
//! [`LOG_ENTRIES`](crate::input_repeat::LOG_ENTRIES) and
//! [`LOG_BYTES`](crate::input_repeat::LOG_BYTES). What differs:
//!
//! - There is no second way for edges that fit the log. The datagram right after one is its first
//!   copy, the next follow 2 and 4 ms later. With the log full an edge has to wait
//!   ([`InputSender::edge`]), and no state travels while an edge has no room.
//! - Its channels are devices: [`CONTROLLERS`], [`KEYBOARD`], [`MOUSE`], [`PEN`], [`TOUCH`],
//!   [`TOUCHPAD`], and [`CONTROLLER`] + n for everything a controller has.
//! - A long edge (text, a controller's attributes) takes its device's number and travels on the
//!   text stream ([`super::record::Long`]). The device's later edges wait for it, and it for the
//!   earlier ones.
//!
//! # Rounds
//!
//! Each round (`epoch`) starts its counts anew. Nightjar sends [the roster](What::Controllers),
//! arrivals and attributes, then [resumes](What::Resume) the last focus if still known and sends
//! what is held. Remove absent controllers. Only the PC can restore a grant, for the matching
//! previous lease and the same surface incarnation. A lost, refused or unseen click cannot be
//! restored, even if the notification is still in flight. A fresh PC needs a deliberate focus.
//!
//! - After 1 s of silence the PC releases all input and names the new round in feedback.
//! - Near counter exhaustion Nightjar holds new edges and motion until the log drains. This may
//!   take several confirmations. A device whose last edge was long gets a one-byte marker
//!   (`00`, no lease or surface). Confirming it confirms that edge. Held input survives a
//!   successful renewal. If draining takes a second, start recovery even with partial progress.
//! - After 1 s without progress on pending datagrams Nightjar starts a new round prefixed with
//!   [a release](What::Reset). A second consecutive stall ends the connection with
//!   [INPUT_STALLED](super::stream::close::INPUT_STALLED).
//!
//! Older rounds' datagrams and records are dropped. 0 is none. A change of address is no reason.
//!
//! # Part
//!
//! After the part's head: `number: u32`, which datagram of this round it is, from 1, then
//! [`crate::input_repeat`]'s body: the number of edges, the edges, the states. The confirmation
//! counts in the same numbers.
//!
//! # Event
//!
//! Except for the one-byte marker, `kind: u8`, `lease: u16`, `surface: u16`, then by kind.
//! A *place* is `revision: u16` of the
//! surface's transform, `x: u16`, `y: u16` from 0 at its left and upper edge to 65535 at the other.
//!
//! | Kind | Event | Is | Fields |
//! |---|---|---|---|
//! | 0 | marker | edge | exactly one byte `00` in all |
//! | 1 | [`What::Key`] | edge | key u8 (Windows virtual key), flags u8, modifiers u8, down u8 |
//! | 2 | [`What::Text`] | edge | UTF-8 to the end |
//! | 3 | [`What::Button`] | edge | button u8, flags u8 (1 down, 2 has a place), place |
//! | 4 | [`What::Wheel`] | edge | x i16, y i16 in 1/120 notch, flags u8 (2 has a place), place |
//! | 5 | [`What::Focus`] | edge | keyboard edges before it u32, button u8 (0 none), flags u8 (2 has a place), place |
//! | 6 | [`What::Contact`] | both | contact u8, action u8, place, pressure, major, minor, rotation u16 each |
//! | 7 | [`What::Pen`] | both | action u8, tool u8, buttons u8, tilt u8, place, pressure, rotation, roll u16 each |
//! | 8 | [`What::Touchpad`] | both | buttons u8, width and height in mm u16 each, 5 × (contact u8, 0 to 15 and each once, 255 for none, x u16, y u16) |
//! | 9 | [`What::Arrival`] | edge | family u8, capabilities u16, buttons u32, vendor u16, product u16 |
//! | 10 | [`What::Left`] | edge | none |
//! | 11 | [`What::Pad`] | both | buttons u32, triggers 2 × u8, sticks 4 × i16 |
//! | 12 | [`What::Motion`] | state | sensor u8, 3 × f32 |
//! | 13 | [`What::HeldKeys`] | state | 16 × (key u8, flags u8), key 0 for none, flags u8 (1: more are down) |
//! | 14 | [`What::Pointer`] | state | buttons u8, flags u8 (2 has a place), place |
//! | 15 | [`What::Move`] | neither | never sent: what the total gained |
//! | 16 | [`What::Controllers`] | edge | u16, a bit for each controller that is there |
//! | 17 | [`What::Attributes`] | long edge | [`crate::steam_controller::SteamAttributes`], its packet |
//! | 18 | [Resume](What::Resume) | edge | previous lease u16 |
//! | 19 | [Reset](What::Reset) | edge | none |
//!
//! Numbers that Moonlight's input packets have as well (keys, buttons, actions, tools, families,
//! capabilities) mean the same here. A contact is a slot, 0 to 15: Nightjar gives each finger that
//! is down one of its own, on a touch screen and on a touchpad, whatever number the hardware has
//! for it. The PC never sees that number.
//!
//! # Lease
//!
//! One lease for keyboard, mouse, pen and touch. A deliberate click elsewhere is one edge on
//! [`MOUSE`] with the next lease number, the new surface and the button ([`What::Focus`]). For
//! Nightjar it counts at once: all that follows has its lease, and no state taken under the one
//! before is sent any more. It names how many keyboard edges came before it and waits for them, so
//! what was typed before the click lands in the old window. In its turn the PC decides, by surface,
//! button, place and the place's revision. Then, for what carries
//!
//! - the last focus's lease, while its surface has the focus: applied;
//! - a newer one: that focus is still on its way. It waits, neither counted nor confirmed;
//! - any other, or the last one's when the PC refused it or its surface is gone: dropped and
//!   confirmed, but for what it lets go of. A release, or a state that no longer holds something,
//!   still ends that ([`Applies::Releases`]).
//!
//! After a refusal nothing has the focus, not the surface before either. The PC tells it
//! ([`super::record::Urgent::FocusLost`]) for Nightjar to show. Only a deliberate focus or click
//! may ask again. An automatic resume names the last lease, even if its decision is still in
//! flight. The PC may restore only its previous grant on that same surface. It never replays
//! the click. Motion and held keys follow that decision, including across a renewal.
//!
//! For a controller `lease` is the generation its arrival began, and `surface` is the touchpad a
//! contact is on, otherwise 0. What carries another generation is dropped: the controller it came
//! from was unplugged and holds nothing.

use alloc::vec::Vec;

use super::{Fields, MAX_CONTROLLERS};
use crate::direct_input::StreamKey;
use crate::input_repeat::{MAX_LOGGED_BYTES, Packets};
use crate::steam_controller::SteamAttributes;

mod log;
pub use self::log::{Applies, Confirmed, InputReceiver, InputSender, LongRead, Pc, Taken};

/// The set of controllers.
pub const CONTROLLERS: u8 = 0x01;

pub const KEYBOARD: u8 = 0x02;
pub const MOUSE: u8 = crate::input_repeat::MOUSE_CHANNEL;
pub const PEN: u8 = 0x04;
pub const TOUCH: u8 = 0x05;
/// A physical touchpad, whole frames of it.
pub const TOUCHPAD: u8 = 0x06;
/// The first controller's device.
pub const CONTROLLER: u8 = 0x10;

/// Fingers one surface has: slots for them.
pub const MAX_CONTACTS: u8 = 16;
/// Fingers in a touchpad's frame.
pub const TOUCHPAD_CONTACTS: usize = 5;
/// Keys a state holds.
pub const HELD_KEYS: usize = 16;
/// Text an edge in the log takes; longer text is a long edge.
pub const MAX_SHORT_TEXT: usize = MAX_LOGGED_BYTES - HEAD_BYTES;
/// Text or other bytes of one long edge.
pub const MAX_LONG: usize = 1 << 10;
/// A whole long edge.
pub const MAX_LONG_EVENT: usize = HEAD_BYTES + MAX_LONG;

const HEAD_BYTES: usize = 5;
const DOWN: u8 = 1;
const PLACED: u8 = 2;
const MORE: u8 = 1;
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

/// The entire payload of a log entry that only confirms a preceding long edge.
pub const MARKER: [u8; 1] = [event::NOTHING];

mod event {
    pub const NOTHING: u8 = 0;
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
    pub const CONTROLLERS: u8 = 16;
    pub const ATTRIBUTES: u8 = 17;
    pub const RESUME: u8 = 18;
    pub const RESET: u8 = 19;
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
    /// The lease and the surface are the new ones. With a button it is the click as well.
    Focus {
        /// Edges of the keyboard before it.
        keyboard: u32,
        button: u8,
        place: Option<Place>,
    },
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
    HeldKeys {
        /// Each with its flags; key 0 for none.
        keys: [(u8, u8); HELD_KEYS],
        /// More are down than fit, so one that is missing here may be held as well.
        more: bool,
    },
    /// Buttons held, as bits from button 1, and an absolute pointer's place.
    Pointer {
        buttons: u8,
        place: Option<Place>,
    },
    Move {
        dx: i16,
        dy: i16,
    },
    /// The controllers that are there, as bits. The others are unplugged.
    Controllers(u16),
    /// Restore a grant at a round boundary. The event header carries the new lease.
    Resume(u16),
    /// Release all held input before rebuilding the roster after a stall.
    Reset,
    Attributes(&'a [u8]),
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
            What::Focus { .. } => event::FOCUS,
            What::Contact { .. } => event::CONTACT,
            What::Pen { .. } => event::PEN,
            What::Touchpad { .. } => event::TOUCHPAD,
            What::Arrival { .. } => event::ARRIVAL,
            What::Left => event::LEFT,
            What::Pad { .. } => event::PAD,
            What::Motion { .. } => event::MOTION,
            What::HeldKeys { .. } => event::HELD_KEYS,
            What::Pointer { .. } => event::POINTER,
            What::Move { .. } => event::MOVE,
            What::Controllers(_) => event::CONTROLLERS,
            What::Resume(_) => event::RESUME,
            What::Reset => event::RESET,
            What::Attributes(_) => event::ATTRIBUTES,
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
            What::Focus {
                keyboard,
                button,
                place,
            } => {
                out.extend_from_slice(&keyboard.to_le_bytes());
                out.extend_from_slice(&[button, placed(place)]);
                put_place(out, place);
            }
            What::Resume(previous) => out.extend_from_slice(&previous.to_le_bytes()),
            What::Left | What::Reset => {}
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
            What::HeldKeys { keys, more } => {
                for (key, flags) in keys {
                    out.extend_from_slice(&[key, flags]);
                }
                out.push(u8::from(more));
            }
            What::Pointer { buttons, place } => {
                out.extend_from_slice(&[buttons, placed(place)]);
                put_place(out, place);
            }
            What::Move { dx, dy } => {
                out.extend_from_slice(&dx.to_le_bytes());
                out.extend_from_slice(&dy.to_le_bytes());
            }
            What::Controllers(there) => out.extend_from_slice(&there.to_le_bytes()),
            What::Attributes(bytes) => out.extend_from_slice(bytes),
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
            event::RESET => What::Reset,
            event::RESUME => What::Resume(f.u16()?),
            event::FOCUS => {
                let (keyboard, button, flags) = (f.u32()?, f.u8()?, f.u8()?);
                What::Focus {
                    keyboard,
                    button,
                    place: place(&mut f).filter(|_| flags & PLACED != 0),
                }
            }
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
                What::HeldKeys {
                    keys,
                    more: f.u8()? & MORE != 0,
                }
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
            event::CONTROLLERS => What::Controllers(f.u16()?),
            event::ATTRIBUTES => What::Attributes(core::mem::take(&mut f.0)),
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
            What::Resume(previous) => previous != 0 && self.lease != 0,
            What::Reset => self.lease == 0 && self.surface == 0,
            What::Text(text) => (1..=MAX_LONG).contains(&text.len()),
            What::Button { button, .. } => matches!(button, 1..=5),
            What::Focus { button, .. } => button <= 5,
            What::Contact {
                contact, action, ..
            } => contact < MAX_CONTACTS && action <= action::CANCEL_ALL,
            What::Pen { action, tool, .. } => action <= action::CANCEL_ALL && tool <= 2,
            What::Touchpad { contacts, .. } => {
                let mut seen = 0u16;
                contacts.iter().flatten().all(|(contact, ..)| {
                    let slot = 1u16.checked_shl(u32::from(*contact)).unwrap_or(0);
                    let new = slot != 0 && seen & slot == 0;
                    seen |= slot;
                    new
                })
            }
            What::Motion { sensor, xyz } => {
                matches!(sensor, 1 | 2) && xyz.iter().all(|value| value.is_finite())
            }
            What::Attributes(bytes) => {
                bytes.len() <= MAX_LONG && SteamAttributes::decode(bytes).is_ok()
            }
            _ => true,
        }
    }

    /// Whether `device` has such events.
    pub fn belongs_to(&self, device: u8) -> bool {
        let controller = (CONTROLLER..CONTROLLER + MAX_CONTROLLERS).contains(&device);
        match self.what {
            What::Controllers(_) | What::Reset => device == CONTROLLERS,
            What::Key { .. } | What::Text(_) | What::HeldKeys { .. } => device == KEYBOARD,
            What::Button { .. }
            | What::Wheel { .. }
            | What::Resume(_)
            | What::Focus { .. }
            | What::Pointer { .. }
            | What::Move { .. } => device == MOUSE,
            What::Pen { .. } => device == PEN,
            What::Contact { .. } => device == TOUCH || controller,
            What::Touchpad { .. } => device == TOUCHPAD,
            What::Arrival { .. }
            | What::Left
            | What::Pad { .. }
            | What::Motion { .. }
            | What::Attributes(_) => controller,
        }
    }

    fn can_be_edge(&self) -> bool {
        !matches!(
            self.what,
            What::Motion { .. } | What::HeldKeys { .. } | What::Pointer { .. } | What::Move { .. }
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
            | What::HeldKeys { .. }
            | What::Pointer { .. } => true,
            _ => false,
        }
    }

    /// Whether something held may end with it, so that it counts under any lease.
    fn lets_go(&self) -> bool {
        match self.what {
            What::Key { down, .. } | What::Button { down, .. } => !down,
            What::Contact { action, .. } | What::Pen { action, .. } => {
                !matches!(action, action::HOVER | action::DOWN | action::MOVE)
            }
            What::Touchpad { .. } | What::HeldKeys { .. } | What::Pointer { .. } => true,
            _ => false,
        }
    }
}

const NO_CONTACT: u8 = 0xFF;

fn float(f: &mut Fields<'_>) -> Option<f32> {
    f.u32().map(f32::from_bits)
}

/// What [`crate::input_repeat`] has to know about events.
struct Events;

impl Packets for Events {
    const STATES_WAIT: bool = true;

    fn key(device: u8, packet: &[u8]) -> StreamKey {
        key(device, packet)
    }

    fn follow(device: u8, edge: &[u8], state: StreamKey, packet: &mut [u8]) -> bool {
        follow(device, edge, state, packet)
    }

    fn joins(_: &[u8]) -> Option<u8> {
        None
    }

    /// The receiver puts in whose it is.
    fn moved(dx: i16, dy: i16) -> impl AsRef<[u8]> {
        let ([a, b], [c, d]) = (dx.to_le_bytes(), dy.to_le_bytes());
        [event::MOVE, 0, 0, 0, 0, a, b, c, d]
    }
}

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
/// all, or the state was another controller's. Those of another lease went with the focus.
fn follow(device: u8, edge: &[u8], state: StreamKey, packet: &mut [u8]) -> bool {
    let field = |at: usize| edge.get(HEAD_BYTES + at).copied().unwrap_or(0);
    match edge.first() {
        Some(&(event::ARRIVAL | event::LEFT)) => false,
        Some(&event::KEY) => {
            let (key, flags, down) = (field(0), field(1), field(3) & DOWN != 0);
            let (held, more) = packet[HEAD_BYTES..].as_chunks_mut::<2>();
            if let Some(slot) = held.iter_mut().find(|slot| slot[0] == key) {
                *slot = if down { [key, flags] } else { [0, 0] };
            } else if down && let Some(slot) = held.iter_mut().find(|slot| slot[0] == 0) {
                *slot = [key, flags];
            } else if down {
                more[0] |= MORE;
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
