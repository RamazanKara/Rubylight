//! Which paired devices may attach USB devices to this PC.
//!
//! The owner's own devices follow Keyboard and Mouse: a device that types and clicks on the PC
//! already controls it. The owner's answer on a device's page, yes or no, wins over that. Guests
//! that came by an invite, and browsers, only ever have the owner's yes, and only with keyboard
//! and mouse beside it.
use super::{Client, PairedState};
use serde_json::Value;

/// The `extra` key of the owner's answer for one device.
pub const USB_ANSWER_KEY: &str = "allow_usb";
/// The `extra` key of the USB models a device brought so far, which are no news to the person at
/// the PC.
pub const USB_MODELS_KEY: &str = "usb_models";
/// Mouse and keyboard, the permission bits an unanswered device follows.
pub const KEYBOARD_MOUSE: u32 = (1 << 11) | (1 << 12);
/// Root key of the paired state: the answers of before the rule above were kept
/// ([`PairedState::keep_usb_answers`]).
const ANSWERS_KEPT: &str = "usb_answers_kept";

impl Client {
    /// The owner's answer for this device; none when never asked. Only a JSON `true` is a yes.
    pub fn usb_answer(&self) -> Option<bool> {
        match self.extra.get(USB_ANSWER_KEY) {
            None | Some(Value::Null) => None,
            Some(answer) => Some(answer == &Value::Bool(true)),
        }
    }
    /// Whether this is a device of the owner's: paired with a certificate, and not by an invite.
    pub fn is_own_device(&self) -> bool {
        !self.cert.trim().is_empty() && !self.extra.contains_key(crate::invites::MARKER)
    }
    /// Whether this device may use USB devices on the PC.
    pub fn allows_usb(&self) -> bool {
        let keyboard_mouse = self.allows(KEYBOARD_MOUSE);
        self.active()
            && match self.usb_answer() {
                Some(true) => self.is_own_device() || keyboard_mouse,
                Some(false) => false,
                None => self.is_own_device() && keyboard_mouse,
            }
    }
}

impl PairedState {
    /// Once per PC, before a device without an answer follows Keyboard and Mouse: where USB was
    /// on (`was_on`), the owner had chosen who may use it, so every other pairing keeps its no.
    /// Returns whether this changed the state.
    pub fn keep_usb_answers(&mut self, was_on: bool) -> bool {
        let root = &mut self.document["root"];
        if root[ANSWERS_KEPT].as_bool() == Some(true) {
            return false;
        }
        root[ANSWERS_KEPT] = true.into();
        if was_on {
            for client in &mut self.clients {
                let yes = client.usb_answer() == Some(true);
                client.extra.insert(USB_ANSWER_KEY.into(), yes.into());
            }
        }
        true
    }
}
