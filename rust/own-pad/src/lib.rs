//! The pads of this Windows session, and no other controller.
//!
//! Rubylight's XInput pad driver can keep a pad to one Windows session and tells a reader whose
//! pad it is (`rubylight-vgamepad-proto`, `xinput`). [`Pads`] lists the XInput devices, opens
//! only Rubylight's own and keeps those that are for the session of this process. It numbers
//! them from 0 the way XInput numbers players, and speaks to them the way XInput does. A
//! controller at the PC and every other vendor's device are never opened. A pad of Rubylight's
//! for another stream is opened to ask whose it is and closed again, and is never read. So the
//! first pad of the session is always player 1.
//!
//! A game that has this library has no other XInput controller, also when it runs at the PC
//! or in an ordinary stream: the library reads nothing but a pad kept to its session, which
//! only a background game has.
//!
//! `butterpollo-own-pad-xinput` puts the XInput API of Windows in front of this for a game.
//! The host reads through the same code what such a game will read ([`only_pad`]).
//!
//! The idea of an XInput library of a game's own, which shows that game only its own player's
//! pad at slot 0, is Nonary's (Chase Payne): the `session-xinput` crate of
//! <https://github.com/Nonary/Multiseat> (MIT), read at commit de43c95. That library reads a
//! report its host shares with it. This one asks Rubylight's driver, and no code was taken.
#![warn(clippy::undocumented_unsafe_blocks, clippy::missing_safety_doc)]

mod pads;
#[cfg(windows)]
mod windows_bus;

pub use pads::{
    BAD_ARGUMENTS, Bus, Capabilities, DEVICE_NOT_CONNECTED, Pad, Pads, SLOTS, is_rubylight_pad,
};
pub use rubylight_vgamepad_proto::xinput::wire::{Battery, GUIDE, PadState};
#[cfg(windows)]
pub use windows_bus::{Windows, stay_loaded};

/// The names Windows has shipped its XInput library under since Windows Vista. A game loads one
/// of them, and a library of that name beside the game comes before the one of Windows.
pub const LIBRARY_NAMES: [&str; 3] = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"];

/// What a game with the library reads from the only pad of this session. `None` with any other
/// number of them, or when the pad gave no answer.
#[cfg(windows)]
pub fn only_pad() -> Option<PadState> {
    let now = std::time::Instant::now();
    let mut pads = Pads::new(Windows);
    let (_, state) = pads.state(0, now).ok()?;
    (1..SLOTS)
        .all(|other| pads.state(other, now) == Err(DEVICE_NOT_CONNECTED))
        .then_some(state)
}
