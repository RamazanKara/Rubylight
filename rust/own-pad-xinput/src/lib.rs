//! The XInput library of Windows, for a game that is to read only the pad of its own session.
//!
//! Windows loads a library from the folder of a program before its own. A copy of this one
//! beside a game, under the names in `butterpollo_own_pad::LIBRARY_NAMES`, therefore answers
//! the game's XInput calls. It shows the game the pads Rubylight keeps to the Windows session
//! the game runs in, from player 1 on, and nothing else: no controller at the PC and no pad of
//! another stream. Nobody but the owner of the PC puts it there. Rubylight only notices it.
//!
//! `butterpollo-own-pad-xinput-9` builds this same source for the name `xinput9_1_0.dll`,
//! whose functions have other numbers in Windows (`build.rs`).
//!
//! What stays as it was: a game that reads controllers through DirectInput, Raw Input, HID or
//! GameInput never asks this library, and still sees every controller Windows shows it.
//! `XInputGetKeystroke` reports no key, as with a pad nobody touches, and a pad has no headset.
//!
//! The idea is Nonary's (Chase Payne): the `session-xinput` library of
//! <https://github.com/Nonary/Multiseat> (MIT), read at commit de43c95. No code was taken.
//!
//! Every entry point is called by the game with the pointers the XInput API describes, null
//! included. Each `unsafe` block relies on that contract and checks for null first.
#![warn(clippy::undocumented_unsafe_blocks, clippy::missing_safety_doc)]

// Its tests run on every system. Only the Windows build has the functions that call it.
#[cfg_attr(not(windows), allow(dead_code))]
mod shape;

#[cfg(windows)]
mod api;
