//! Shift, Ctrl, Alt, AltGr and Caps Lock for keys sent with XTEST. An X server works out what they
//! do by itself. Xwayland leaves that to its Wayland compositor from version 26 on, so a Ctrl from
//! XTEST changes nothing there. Whoever sends the key also sets the state, on the same connection,
//! and the key that follows can't overtake it.
use anyhow::{Context, Result};
use x11rb::{
    connection::RequestConnection,
    protocol::{
        xkb::{Action, ConnectionExt as _, Group, MapPart, SAType, VMod},
        xproto::ModMask,
    },
    rust_connection::RustConnection,
};

/// `XkbUseCoreKbd`
const KEYBOARD: u16 = 0x100;

/// What a key does to the modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    /// While it is held, like Ctrl.
    Held(u8),
    /// From one press to the next, like Caps Lock.
    Locked(u8),
}
impl Effect {
    fn of(action: &Action) -> Option<Self> {
        let mods = || u8::try_from(u16::from(action.as_setmods().mask)).unwrap_or(0);
        match action.as_setmods().type_ {
            SAType::SET_MODS | SAType::LATCH_MODS => Some(Self::Held(mods())),
            SAType::LOCK_MODS => Some(Self::Locked(mods())),
            _ => None,
        }
    }
}

/// Only for Xwayland. Older versions set the same state once more.
pub(super) fn set_here(c: &RustConnection) -> Result<bool> {
    let here = c.extension_information("XWAYLAND")?.is_some();
    if here {
        let xkb = c.xkb_use_extension(1, 0)?.reply()?;
        anyhow::ensure!(xkb.supported, "Xwayland has no keyboard extension");
    }
    Ok(here)
}

/// Before a key goes down: what it adds to the state and, for a lock, takes from it. Asked for each
/// press, because a program in Work can change the keyboard layout.
pub(super) fn pressing(c: &RustConnection, key: u8) -> Result<Change> {
    let actions = c
        .xkb_get_map(
            KEYBOARD,
            MapPart::default(),
            MapPart::KEY_ACTIONS,
            0,
            0,
            0,
            0,
            key,
            1,
            0,
            0,
            VMod::default(),
            0,
            0,
            0,
            0,
            0,
            0,
        )?
        .reply()?
        .map
        .key_actions
        .context("the X server names no key actions")?;
    Ok(match actions.acts_rtrn_acts.first().and_then(Effect::of) {
        None => Change::default(),
        Some(Effect::Held(mods)) => Change {
            affect: mods,
            to: mods,
            held: mods,
        },
        Some(Effect::Locked(mods)) => {
            let now = c.xkb_get_state(KEYBOARD)?.reply()?.locked_mods;
            Change {
                affect: mods,
                to: mods & !(u16::from(now) as u8),
                held: 0,
            }
        }
    })
}

#[derive(Clone, Copy, Default)]
pub(super) struct Change {
    affect: u8,
    to: u8,
    /// Has to go when the key comes up.
    pub held: u8,
}
impl Change {
    pub fn without(held: u8) -> Self {
        Self {
            affect: held,
            to: 0,
            held: 0,
        }
    }
    pub fn apply(self, c: &RustConnection) -> Result<()> {
        if self.affect != 0 {
            c.xkb_latch_lock_state(
                KEYBOARD,
                ModMask::from(self.affect),
                ModMask::from(self.to),
                false,
                Group::M1,
                ModMask::default(),
                false,
                0,
            )?
            .check()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::x11_utils::TryParse;

    #[test]
    fn a_key_holds_or_locks_what_its_action_names() {
        let effect = |bytes: [u8; 8]| Effect::of(&Action::try_parse(&bytes).unwrap().0);
        assert_eq!(effect([1, 1, 4, 4, 0, 0, 0, 0]), Some(Effect::Held(4)));
        // AltGr in a layout where it only is a virtual modifier.
        assert_eq!(effect([1, 1, 128, 0, 0, 4, 0, 0]), Some(Effect::Held(128)));
        assert_eq!(effect([3, 0, 2, 2, 0, 0, 0, 0]), Some(Effect::Locked(2)));
        assert_eq!(effect([0; 8]), None);
    }
}
