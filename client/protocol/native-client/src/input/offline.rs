//! Offline absorption and return reconciliation for [`Sender`].
//!
//! While the path is silent or closed, local releases and held-state updates
//! keep draining from `InputQueue` without writing to the input log or forging
//! a new focus lease. Transient clicks, motion, scroll, and text are dropped.
use super::*;

#[derive(Clone, Default)]
struct PadSnapshot {
    present: bool,
    state: Option<What<'static>>,
    fingers: Contacts,
}

#[derive(Clone)]
pub struct BeforeOffline {
    keys: [Option<(u8, u8)>; 512],
    buttons: u8,
    screen: Contacts,
    pen: Option<What<'static>>,
    frame: Option<What<'static>>,
    pads: [PadSnapshot; 16],
}

impl Sender {
    pub fn offline(&self) -> bool {
        self.offline
    }

    pub fn begin_offline(&mut self) {
        if self.offline {
            return;
        }
        self.offline = true;
        let pads = std::array::from_fn(|i| PadSnapshot {
            present: self.log.generation(i as u8).is_some(),
            state: self.pads[i].state,
            fingers: self.pads[i].fingers.clone(),
        });
        self.before_offline = Some(BeforeOffline {
            keys: self.keys,
            buttons: self.buttons,
            screen: self.screen.clone(),
            pen: self.pen,
            frame: self.frame,
            pads,
        });
    }

    pub fn end_offline(&mut self) -> Option<BeforeOffline> {
        self.offline = false;
        self.before_offline.take()
    }

    pub fn forget_offline_departures(&mut self) {
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            if pad.pending_left {
                self.log.forget_controller(slot as u8);
                pad.pending_left = false;
            }
        }
    }

    /// Reconcile held-state changes absorbed during silence when the host stays
    /// on the same input round (never forging a new focus lease).
    pub fn reconcile(&mut self, before: BeforeOffline) {
        let surface = self.surface;
        if !self.lost {
            for (slot, (&old, &new)) in before.keys.iter().zip(&self.keys).enumerate() {
                if let Some((flags, modifiers)) = old
                    && new.is_none()
                {
                    self.replay.push_back((
                        KEYBOARD,
                        surface,
                        What::Key {
                            key: slot as u8,
                            flags,
                            modifiers,
                            down: false,
                        },
                    ));
                }
            }
            for (slot, (&old, &new)) in before.keys.iter().zip(&self.keys).enumerate() {
                if let Some((flags, modifiers)) = new
                    && old.is_none()
                {
                    self.replay.push_back((
                        KEYBOARD,
                        surface,
                        What::Key {
                            key: slot as u8,
                            flags,
                            modifiers,
                            down: true,
                        },
                    ));
                }
            }
            let mut held = [(0u8, 0u8); HELD_KEYS];
            let mut count = 0;
            let mut more = false;
            for (slot, &key) in self.keys.iter().enumerate() {
                if let Some((flags, _)) = key {
                    if count < HELD_KEYS {
                        held[count] = (slot as u8, flags);
                        count += 1;
                    } else {
                        more = true;
                        break;
                    }
                }
            }
            if count > 0 {
                self.log
                    .state(KEYBOARD, surface, What::HeldKeys { keys: held, more }, true);
            }
            let released = before.buttons & !self.buttons;
            let pressed = self.buttons & !before.buttons;
            for button in 1..=5u8 {
                let bit = 1 << (button - 1);
                if released & bit != 0 {
                    self.replay.push_back((
                        MOUSE,
                        surface,
                        What::Button {
                            button,
                            down: false,
                            place: self.position,
                        },
                    ));
                }
            }
            for button in 1..=5u8 {
                let bit = 1 << (button - 1);
                if pressed & bit != 0 {
                    self.replay.push_back((
                        MOUSE,
                        surface,
                        What::Button {
                            button,
                            down: true,
                            place: self.position,
                        },
                    ));
                }
            }
            if self.buttons != 0 {
                self.log.state(
                    MOUSE,
                    surface,
                    What::Pointer {
                        buttons: self.buttons,
                        place: self.position,
                    },
                    true,
                );
            }
            self.screen
                .reconcile(&before.screen, TOUCH, &mut self.replay);
            match (before.pen, self.pen) {
                (Some(mut old), None) => {
                    if let What::Pen { action, .. } = &mut old {
                        *action = touch_event::UP;
                    }
                    self.replay.push_back((PEN, surface, old));
                }
                (old, Some(pen)) if old != Some(pen) => {
                    self.replay.push_back((PEN, surface, pen));
                }
                _ => {}
            }
            if self.frame != before.frame {
                let neutral = match before.frame {
                    Some(What::Touchpad {
                        width_mm,
                        height_mm,
                        ..
                    }) => What::Touchpad {
                        buttons: 0,
                        width_mm,
                        height_mm,
                        contacts: [None; 5],
                    },
                    _ => What::Touchpad {
                        buttons: 0,
                        width_mm: 0,
                        height_mm: 0,
                        contacts: [None; 5],
                    },
                };
                self.replay
                    .push_back((TOUCHPAD, surface, self.frame.unwrap_or(neutral)));
            }
        }
        self.replay();
        for slot in 0..self.pads.len() {
            let number = slot as u8;
            let device = CONTROLLER + number;
            if self.pads[slot].pending_left {
                self.pads[slot].pending_left = false;
                if self.log.generation(number).is_some()
                    && self.log.edge(device, 0, What::Left) == Taken::Full
                {
                    self.replay.push_back((device, 0, What::Left));
                }
            }
            if let Some((family, capabilities, buttons)) = self.pads[slot].pending_arrival.take() {
                self.emit_arrival(number, family, capabilities, buttons);
            } else if self.log.generation(number).is_some()
                && let Some(a) = self.pads[slot].attributes.take()
            {
                self.log
                    .long_edge(device, 0, What::Attributes(&a.encode()), &mut self.text);
            }
            if let Some(state) = self.pads[slot].state {
                let changed = !before.pads[slot].present || before.pads[slot].state != Some(state);
                if self.log.generation(number).is_some() {
                    let edge = changed
                        && match (before.pads[slot].state, state) {
                            (
                                Some(What::Pad { buttons: old, .. }),
                                What::Pad { buttons: new, .. },
                            ) => old != new,
                            _ => true,
                        };
                    if edge {
                        if self.log.edge(device, 0, state) == Taken::Full {
                            self.replay.push_back((device, 0, state));
                        }
                    } else {
                        self.log.state(device, 0, state, true);
                    }
                } else {
                    self.replay.push_back((device, 0, state));
                }
            }
            self.pads[slot]
                .fingers
                .reconcile(&before.pads[slot].fingers, device, &mut self.replay);
        }
        self.replay();
    }

    pub(super) fn absorb_offline(&mut self, event: &E) {
        let surface = self.surface;
        let revision = self.revision;
        let place = |x, y| Place {
            revision,
            x: unit(x),
            y: unit(y),
        };
        match *event {
            E::Keyboard {
                key_code,
                down,
                modifiers,
                flags,
            } => {
                let key = key_code as u8;
                if key == 0 || self.lost {
                    return;
                }
                let slot =
                    usize::from(key) + 256 * usize::from(modifiers & modifier::EXTENDED != 0);
                self.keys[slot] = down.then_some((flags, modifiers));
            }
            E::MouseMove { .. } => {
                self.position = None;
            }
            E::MousePosition {
                x,
                y,
                width,
                height,
            } => {
                self.position = Some(place(
                    x as f32 / f32::from(width.max(1)),
                    y as f32 / f32::from(height.max(1)),
                ));
            }
            E::MouseButton {
                button: button @ 1..=5,
                down,
            } if !self.lost => {
                let bit = 1 << (button - 1);
                if down {
                    self.buttons |= bit;
                } else {
                    self.buttons &= !bit;
                }
            }
            E::Touch {
                event,
                pointer_id,
                x,
                y,
                pressure_or_distance,
                contact_major,
                contact_minor,
                rotation,
            } if !self.lost => {
                self.screen.absorb(
                    surface,
                    pointer_id,
                    What::Contact {
                        contact: 0,
                        action: event,
                        place: place(x, y),
                        pressure: unit(pressure_or_distance),
                        major: unit(contact_major),
                        minor: unit(contact_minor),
                        rotation,
                    },
                );
            }
            E::Pen {
                event,
                tool,
                buttons,
                tilt,
                x,
                y,
                pressure_or_distance,
                rotation,
                roll,
                ..
            } if !self.lost => {
                self.pen = (!touch_event::is_end(event) && event != touch_event::HOVER).then_some(
                    What::Pen {
                        action: touch_event::DOWN,
                        tool,
                        buttons,
                        tilt,
                        place: place(x, y),
                        pressure: unit(pressure_or_distance),
                        rotation,
                        roll,
                    },
                );
            }
            E::ControllerIdentity {
                number: n @ 0..16,
                vendor,
                product,
            } => self.pads[n as usize].identity = (vendor, product),
            E::SteamAttributes(a) if a.controller < 16 => {
                self.pads[a.controller as usize].attributes = Some(a);
            }
            E::ControllerArrival {
                number: n @ 0..16,
                kind,
                capabilities,
                supported_buttons,
            } => {
                let pad = &mut self.pads[n as usize];
                let identity = pad.identity;
                let attributes = pad.attributes;
                let was_present = self.log.generation(n).is_some() || pad.pending_left;
                *pad = Pad {
                    identity,
                    attributes,
                    pending_arrival: Some((kind, capabilities, supported_buttons)),
                    pending_left: was_present,
                    ..Default::default()
                };
            }
            E::Controller {
                number: n @ 0..16,
                active_mask,
                buttons,
                left_trigger,
                right_trigger,
                left_stick: (a, b),
                right_stick: (c, d),
            } => {
                let number = n as u8;
                if active_mask & (1 << number) == 0 {
                    let pad = &mut self.pads[usize::from(number)];
                    let was_present = self.log.generation(number).is_some() || pad.pending_left;
                    *pad = Pad {
                        pending_left: was_present,
                        ..Default::default()
                    };
                } else {
                    let needs_arrival = self.log.generation(number).is_none()
                        && self.pads[usize::from(number)].pending_arrival.is_none();
                    let pad = &mut self.pads[usize::from(number)];
                    if needs_arrival {
                        pad.pending_arrival = Some((0, 0, 0));
                    }
                    let triggers = [left_trigger, right_trigger];
                    pad.triggers =
                        std::array::from_fn(|i| trigger_pulled(triggers[i], pad.triggers[i]));
                    pad.state = Some(What::Pad {
                        buttons,
                        triggers,
                        sticks: [a, b, c, d],
                    });
                }
                for (id, pad) in self.pads.iter_mut().enumerate() {
                    let present = pad.state.is_some()
                        || pad.pending_arrival.is_some()
                        || self.log.generation(id as u8).is_some();
                    if present && active_mask & (1 << id) == 0 {
                        let was_present =
                            self.log.generation(id as u8).is_some() || pad.pending_left;
                        *pad = Pad {
                            pending_left: was_present,
                            ..Default::default()
                        };
                    }
                }
            }
            E::ControllerTouch {
                number: n @ 0..16,
                event,
                touchpad,
                pointer_id,
                x,
                y,
                pressure,
            } => {
                self.pads[n as usize].fingers.absorb(
                    touchpad.into(),
                    pointer_id,
                    What::Contact {
                        contact: 0,
                        action: event,
                        place: place(x, y),
                        pressure: unit(pressure),
                        major: 0,
                        minor: 0,
                        rotation: 0,
                    },
                );
            }
            E::Touchpad {
                event,
                buttons,
                pointer_id,
                width_mm,
                height_mm,
                x,
                y,
                ..
            } if !self.lost => {
                self.touchpad.point(pointer_id, event, x, y);
                self.frame = (buttons != 0 || !self.touchpad.is_empty()).then(|| What::Touchpad {
                    buttons,
                    width_mm,
                    height_mm,
                    contacts: self.touchpad.frame(),
                });
            }
            E::TouchpadFrame {
                count,
                buttons,
                width_mm,
                height_mm,
                contacts,
                ..
            } if !self.lost => {
                self.touchpad
                    .update(&contacts[..usize::from(count).min(contacts.len())]);
                self.frame = (buttons != 0 || !self.touchpad.is_empty()).then(|| What::Touchpad {
                    buttons,
                    width_mm,
                    height_mm,
                    contacts: self.touchpad.frame(),
                });
            }
            // Transient scroll, text, motion, and battery reports during an outage are dropped.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_protocol::native::{
        datagram::{Part, Side},
        input::{Applies, InputReceiver, Pc},
    };

    #[derive(Default)]
    struct Log {
        focus_calls: usize,
        lost_calls: usize,
        events: Vec<(u8, u16, u16, String)>,
    }
    impl Pc for Log {
        fn focus(&mut self, lease: u16, surface: u16, button: u8, _: Option<Place>) -> bool {
            self.focus_calls += 1;
            self.events
                .push((MOUSE, lease, surface, format!("Focus({button})")));
            true
        }
        fn lost(&mut self, _: u16) {
            self.lost_calls += 1;
        }
        fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies) {
            if how == Applies::Whole {
                self.events.push((
                    device,
                    event.lease,
                    event.surface,
                    format!("{:?}", event.what),
                ));
            }
        }
    }

    fn flush(sender: &mut Sender, rx: &mut InputReceiver, log: &mut Log) {
        let mut out = Vec::new();
        while sender.log.write(10, &mut out) {
            let (head, Part::Input(part)) = Part::decode(&out, Side::Client).unwrap() else {
                panic!("expected input part")
            };
            let _ = rx.part(head.epoch, &part, log);
            let (round, applied) = rx.applied();
            let _ = sender.log.confirmed(10, round, applied, &mut sender.text);
            out.clear();
        }
    }

    #[test]
    fn review_h2_offline_drops_released_and_queued_events_and_never_forges_focus() {
        let mut sender = Sender::new(1, 1);
        let mut rx = InputReceiver::default();
        let mut log = Log::default();

        // Hold key A and mouse button 1 before offline.
        sender.event(
            &E::Keyboard {
                key_code: 0x8041,
                down: true,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::MouseButton {
                button: 1,
                down: true,
            },
            Delivery::Reliable,
        );
        flush(&mut sender, &mut rx, &mut log);
        let focus_before = log.focus_calls;
        log.events.clear();

        // Enter offline (silence/outage/background): release A and mouse button 1,
        // tap B, scroll, move mouse, paste text, and press+hold C.
        sender.begin_offline();
        sender.event(
            &E::Keyboard {
                key_code: 0x8041,
                down: false,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::MouseButton {
                button: 1,
                down: false,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::Keyboard {
                key_code: 0x8042,
                down: true,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::Keyboard {
                key_code: 0x8042,
                down: false,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(&E::MouseMove { dx: 50, dy: -20 }, Delivery::Unreliable);
        sender.event(&E::Scroll { amount: 120 }, Delivery::Reliable);
        assert_eq!(sender.paste(b"stale text during outage"), 24);
        sender.event(
            &E::Keyboard {
                key_code: 0x8043,
                down: true,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        assert!(sender.text.is_empty());

        // New round after >1s silence / reconnect: only C is held and comes back
        // under the same resumed lease; A, B, click, scroll, move, text never appear.
        let _ = sender.end_offline();
        sender.forget_offline_departures();
        sender.log.restart(&mut sender.text);
        sender.restore();
        rx.release();
        flush(&mut sender, &mut rx, &mut log);

        assert_eq!(
            log.focus_calls,
            focus_before + 1,
            "Resume revalidates the existing surface lease once: {:?}",
            log.events
        );
        assert!(
            log.events
                .iter()
                .any(|(_, _, _, w)| w.contains("key: 67") && w.contains("down: true")),
            "still-held C must return: {:?}",
            log.events
        );
        assert!(
            !log.events.iter().any(|(_, _, _, w)| w.contains("key: 65")
                || w.contains("key: 66")
                || w.contains("Wheel")
                || w.contains("Move")
                || w.contains("Text")
                || w.contains("Button")
                || w.contains("Pointer")),
            "released or queued outage events must not replay: {:?}",
            log.events
        );

        // If focus was lost, presses during offline must NEVER forge a new Focus lease.
        log.events.clear();
        let current_lease = rx.resumable_focus().unwrap().0;
        sender.lost(current_lease);
        sender.begin_offline();
        sender.event(
            &E::Keyboard {
                key_code: 0x8044,
                down: true,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::MouseButton {
                button: 1,
                down: true,
            },
            Delivery::Reliable,
        );
        let before = sender.end_offline().unwrap();
        sender.reconcile(before);
        flush(&mut sender, &mut rx, &mut log);
        assert!(
            log.events.is_empty(),
            "lost focus must not forge new focus or send held controls: {:?}",
            log.events
        );
        assert_eq!(log.lost_calls, 0);
    }

    #[test]
    fn review_h2_short_silence_reconciles_release_without_repress_or_replay() {
        let mut sender = Sender::new(1, 1);
        let mut rx = InputReceiver::default();
        let mut log = Log::default();

        sender.event(
            &E::Keyboard {
                key_code: 0x8041,
                down: true,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        flush(&mut sender, &mut rx, &mut log);
        log.events.clear();

        // Short silence (< 1s, same round): release A, tap B, paste text.
        sender.begin_offline();
        sender.event(
            &E::Keyboard {
                key_code: 0x8041,
                down: false,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::Keyboard {
                key_code: 0x8042,
                down: true,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        sender.event(
            &E::Keyboard {
                key_code: 0x8042,
                down: false,
                modifiers: 0,
                flags: 0,
            },
            Delivery::Reliable,
        );
        assert_eq!(sender.paste(b"dropped"), 7);
        let before = sender.end_offline().unwrap();
        sender.reconcile(before);
        flush(&mut sender, &mut rx, &mut log);

        assert!(
            log.events
                .iter()
                .any(|(_, _, _, w)| w.contains("key: 65") && w.contains("down: false")),
            "short silence must release A: {:?}",
            log.events
        );
        assert!(
            !log.events.iter().any(|(_, _, _, w)| (w.contains("key: 65")
                && w.contains("down: true"))
                || w.contains("key: 66")
                || w.contains("Text")),
            "short silence must not repress A or replay B/text: {:?}",
            log.events
        );
    }
}
