//! Compact independent hardware pointer IDs into the sixteen wire slots.
use super::*;
use nightjar_engine::input::event::TouchpadContact;

#[derive(Clone, Default)]
pub(super) struct Contacts {
    slots: [Option<(u16, u32, What<'static>)>; 16],
}

impl Contacts {
    pub(super) fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }
    pub(super) fn absorb(&mut self, surface: u16, id: u32, what: What<'static>) {
        let _ = self.set(surface, id, what);
    }
    pub(super) fn reconcile(
        &self,
        before: &Self,
        device: u8,
        replay: &mut std::collections::VecDeque<(u8, u16, What<'static>)>,
    ) {
        for (old, new) in before.slots.iter().zip(&self.slots) {
            let same = matches!(
                (old, new),
                (Some((os, oid, _)), Some((ns, nid, _))) if (os, oid) == (ns, nid)
            );
            if let Some(&(old_s, _, mut old_w)) = old.as_ref()
                && !same
                && let What::Contact { action, .. } = &mut old_w
                && *action != touch_event::HOVER
            {
                *action = touch_event::UP;
                replay.push_back((device, old_s, old_w));
            }
            if let Some(&(new_s, _, mut new_w)) = new.as_ref() {
                if !same {
                    if let What::Contact { action, .. } = &mut new_w
                        && *action != touch_event::HOVER
                    {
                        *action = touch_event::DOWN;
                        replay.push_back((device, new_s, new_w));
                    }
                } else if matches!(old, Some((_, _, old_w)) if *old_w != new_w) {
                    replay.push_back((device, new_s, new_w));
                }
            }
        }
    }
    fn set(&mut self, surface: u16, id: u32, mut what: What<'static>) -> Option<What<'static>> {
        let What::Contact {
            contact, action, ..
        } = &mut what
        else {
            return None;
        };
        if *action == touch_event::CANCEL_ALL {
            self.slots.fill(None);
            return Some(what);
        }
        let slot = self
            .slots
            .iter()
            .position(|v| v.is_some_and(|(s, i, _)| (s, i) == (surface, id)))
            .or_else(|| {
                (!touch_event::is_end(*action))
                    .then(|| self.slots.iter().position(Option::is_none))
                    .flatten()
            })?;
        *contact = slot as u8;
        self.slots[slot] = (!touch_event::is_end(*action)).then_some((surface, id, what));
        Some(what)
    }
    pub(super) fn offer(
        &mut self,
        log: &mut InputSender,
        device: u8,
        surface: u16,
        id: u32,
        what: What<'static>,
    ) {
        if let Some(what) = self.set(surface, id, what)
            && !log.state(device, surface, what, true)
        {
            log.edge(device, surface, what);
        }
    }
    pub(super) fn restore(
        &self,
        device: u8,
        replay: &mut std::collections::VecDeque<(u8, u16, What<'static>)>,
    ) {
        for &(surface, _, mut what) in self.slots.iter().flatten() {
            if let What::Contact { action, .. } = &mut what
                && *action != touch_event::HOVER
            {
                *action = touch_event::DOWN;
                replay.push_back((device, surface, what));
            }
        }
    }
    pub(super) fn point(&mut self, id: u32, action: u8, x: f32, y: f32) {
        self.set(
            0,
            id,
            What::Contact {
                contact: 0,
                action,
                place: Place {
                    revision: 0,
                    x: unit(x),
                    y: unit(y),
                },
                pressure: 0,
                major: 0,
                minor: 0,
                rotation: 0,
            },
        );
    }
    pub(super) fn update(&mut self, contacts: &[TouchpadContact]) {
        for slot in &mut self.slots {
            if slot.is_some_and(|(_, id, _)| !contacts.iter().any(|c| c.pointer_id == id)) {
                *slot = None;
            }
        }
        for c in contacts {
            self.point(c.pointer_id, c.event, c.x, c.y);
        }
    }
    pub(super) fn frame(&self) -> [Option<(u8, u16, u16)>; 5] {
        let mut contacts = [None; 5];
        for (target, (_, _, what)) in contacts.iter_mut().zip(self.slots.iter().flatten()) {
            if let What::Contact { contact, place, .. } = what {
                *target = Some((*contact, place.x, place.y));
            }
        }
        contacts
    }
}
