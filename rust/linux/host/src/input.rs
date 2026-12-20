//! What the client's player does, done to the app.

use crate::{
    ei::Ei,
    keys, media,
    pad::{Held, Pad},
    scale::Fit,
};
use anyhow::Result;
use evdev::KeyCode;
use rubylight_wire::input::Input as Event;
use std::{collections::HashSet, path::Path};

/// Controllers per client: Moonlight numbers them 0 to 15.
const PADS: usize = 16;

/// A controller's number on its client, always below `PADS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControllerId(u8);

impl ControllerId {
    pub(crate) fn new(number: u16) -> Option<Self> {
        u8::try_from(number)
            .ok()
            .filter(|number| usize::from(*number) < PADS)
            .map(Self)
    }

    fn index(self) -> usize {
        self.0.into()
    }
}

/// Which controllers a client says are plugged in; bit n is controller n.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mask(u16);

impl Mask {
    const fn contains(self, id: ControllerId) -> bool {
        self.0 >> id.0 & 1 != 0
    }

    /// Those in `self` and not in `other`.
    const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    const fn with(self, id: ControllerId) -> Self {
        Self(self.0 | 1 << id.0)
    }

    fn ids(self) -> impl Iterator<Item = ControllerId> {
        (0..)
            .take(PADS)
            .filter_map(ControllerId::new)
            .filter(move |id| self.contains(*id))
    }
}

/// What a controller's motors should do now.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rumble {
    pub(crate) controller: u8,
    pub(crate) strong: u16,
    pub(crate) weak: u16,
}

pub(crate) struct Input {
    ei: Ei,
    fit: Fit,
    keys: HashSet<KeyCode>,
    buttons: HashSet<KeyCode>,
    pads: [Option<Pad>; PADS],
    /// Controllers that could not be made, until they leave, so that failing is said once.
    refused: Mask,
}

impl Input {
    pub(crate) fn new(socket: &Path, fit: Fit) -> Result<Self> {
        Ok(Self {
            ei: Ei::connect(socket)?,
            fit,
            keys: HashSet::new(),
            buttons: HashSet::new(),
            pads: Default::default(),
            refused: Mask::default(),
        })
    }

    /// What to wait on for news from the app.
    pub(crate) fn descriptors(&self) -> impl Iterator<Item = libc::pollfd> {
        let pads = self.pads.iter().flatten().map(media::readable);
        std::iter::once(media::readable(&self.ei)).chain(pads)
    }

    /// Handles news from the app. Fails once it is gone.
    pub(crate) fn update(&mut self) -> Result<()> {
        self.ei.update()
    }

    pub(crate) fn rumbles(&mut self) -> Vec<Rumble> {
        let mut rumbles = Vec::new();
        for (controller, slot) in (0..).zip(&mut self.pads) {
            let Some(pad) = slot else { continue };
            match pad.rumble() {
                Ok(Some(motors)) => rumbles.push(Rumble {
                    controller,
                    strong: motors.strong,
                    weak: motors.weak,
                }),
                Ok(None) => {}
                Err(error) => tracing::warn!("rumble: {error:#}"),
            }
        }
        rumbles
    }

    pub(crate) fn apply(&mut self, event: Event) {
        match event {
            Event::Relative { x, y } => self.ei.point(x.into(), y.into()),
            Event::Absolute {
                x,
                y,
                width,
                height,
            } => {
                let (x, y) = self.fit.point((x, y), (width, height));
                self.ei.point_at(x, y);
            }
            Event::MouseButton { button, down } => {
                if let Some(button) = keys::mouse(button) {
                    hold(&mut self.buttons, button, down);
                    self.ei.button(button.0, down);
                }
            }
            Event::Scroll {
                amount,
                horizontal: true,
            } => self.ei.scroll(amount.into(), 0),
            // Clients have up as positive.
            Event::Scroll { amount, .. } => self.ei.scroll(0, -i32::from(amount)),
            Event::Keyboard { key, down, .. } => {
                let [key, _] = key.to_le_bytes();
                if let Some(key) = keys::linux(key) {
                    // Linux repeats held keys by itself.
                    if hold(&mut self.keys, key, down) {
                        self.ei.key(key.0, down);
                    }
                }
            }
            Event::Controller {
                id,
                active,
                buttons,
                left_trigger,
                right_trigger,
                sticks,
            } => {
                let held = Held {
                    buttons,
                    left_trigger,
                    right_trigger,
                    sticks,
                };
                match ControllerId::new(id) {
                    Some(id) => self.controller(id, Mask(active), held),
                    None => tracing::warn!(controller = id, "controller number out of range"),
                }
            }
            // Made on arrival, so a game that looks for controllers once finds it.
            Event::Arrival { id, .. } => {
                if let Some(id) = ControllerId::new(id.into()) {
                    self.pad(id);
                }
            }
            // The rest has no place on an Xbox one.
            _ => {}
        }
    }

    fn controller(&mut self, id: ControllerId, active: Mask, held: Held) {
        let present = self.present();
        for gone in present.without(active).ids() {
            if let Some(slot) = self.pads.get_mut(gone.index())
                && slot.take().is_some()
            {
                tracing::info!(controller = gone.0, "controller left");
            }
        }
        self.refused = self.refused.without(self.refused.without(active));
        if !active.contains(id) {
            return;
        }
        if let Some(pad) = self.pad(id)
            && let Err(error) = pad.hold(held)
        {
            tracing::warn!(controller = id.0, "{error:#}");
        }
    }

    fn present(&self) -> Mask {
        self.pads
            .iter()
            .zip(0..)
            .filter(|(pad, _)| pad.is_some())
            .filter_map(|(_, number)| ControllerId::new(number))
            .fold(Mask::default(), Mask::with)
    }

    /// The controller's pad, made first if it has none.
    fn pad(&mut self, id: ControllerId) -> Option<&mut Pad> {
        let refused = self.refused.contains(id);
        let slot = self.pads.get_mut(id.index())?;
        if slot.is_none() && !refused {
            match Pad::new() {
                Ok(pad) => {
                    tracing::info!(controller = id.0, "controller joined");
                    *slot = Some(pad);
                }
                Err(error) => {
                    tracing::warn!(
                        controller = id.0,
                        "no gamepad for the controller: {error:#}"
                    );
                    self.refused = self.refused.with(id);
                }
            }
        }
        slot.as_mut()
    }

    /// Lets go of everything, or it would stay held in the app.
    pub(crate) fn release(&mut self) {
        for key in self.keys.drain() {
            self.ei.key(key.0, false);
        }
        for button in self.buttons.drain() {
            self.ei.button(button.0, false);
        }
        self.pads = Default::default();
        self.refused = Mask::default();
    }
}

/// Notes that `key` is held or not. False if it was so before.
fn hold(held: &mut HashSet<KeyCode>, key: KeyCode, down: bool) -> bool {
    if down {
        held.insert(key)
    } else {
        held.remove(&key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Every controller in a mask has a number the host can hold, and no other.
        #[test]
        fn mask_lists_exactly_its_members(bits in any::<u16>()) {
            let mask = Mask(bits);
            let listed: Vec<u8> = mask.ids().map(|id| id.0).collect();
            let expected: Vec<u8> = (0..16).filter(|n| bits >> n & 1 != 0).collect();
            prop_assert_eq!(listed, expected);
        }

        /// What leaves is what was there and is not active; nothing active ever leaves.
        #[test]
        fn leaving_is_present_minus_active(present in any::<u16>(), active in any::<u16>()) {
            let gone = Mask(present).without(Mask(active));
            for id in Mask(u16::MAX).ids() {
                prop_assert_eq!(
                    gone.contains(id),
                    Mask(present).contains(id) && !Mask(active).contains(id)
                );
            }
        }

        /// Numbers from the wire are controllers exactly when below sixteen.
        #[test]
        fn numbers_are_checked(number in any::<u16>()) {
            prop_assert_eq!(ControllerId::new(number).is_some(), number < 16);
        }
    }
}
