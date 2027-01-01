//! Nightjar events to the shared numbered input log. The scheduler retains
//! the first edge which will not fit, including a partial UTF-8 paste.
mod contacts;
mod offline;
use contacts::Contacts;
use nightjar_engine::input::{
    event::{Delivery, InputEvent as E, modifier, touch_event},
    queue::InputEncoder,
};
pub use offline::BeforeOffline;
use rubylight_protocol::{
    input_repeat::trigger_pulled,
    native::{input::*, record::State},
    steam_controller::SteamAttributes,
};

fn unit(value: f32) -> u16 {
    (value.clamp(0., 1.) * 65535. + 0.5) as u16
}

#[derive(Default)]
struct Pad {
    identity: (u16, u16),
    attributes: Option<SteamAttributes>,
    pending_arrival: Option<(u8, u16, u32)>,
    pending_left: bool,
    state: Option<What<'static>>,
    triggers: [bool; 2],
    fingers: Contacts,
}

pub struct Sender {
    pub log: InputSender,
    pub text: Vec<u8>,
    pub state: Vec<u8>,
    surface: u16,
    revision: u16,
    lost: bool,
    offline: bool,
    before_offline: Option<BeforeOffline>,
    position: Option<Place>,
    buttons: u8,
    keys: [Option<(u8, u8)>; 512],
    pads: [Pad; 16],
    screen: Contacts,
    pen: Option<What<'static>>,
    touchpad: Contacts,
    frame: Option<What<'static>>,
    replay: std::collections::VecDeque<(u8, u16, What<'static>)>,
}

impl Sender {
    pub fn new(surface: u16, revision: u16) -> Self {
        let mut log = InputSender::default();
        log.focus(surface, 0, None);
        Self {
            log,
            text: Vec::new(),
            state: Vec::new(),
            surface,
            revision,
            lost: false,
            offline: false,
            before_offline: None,
            position: None,
            buttons: 0,
            keys: [None; 512],
            pads: Default::default(),
            screen: Default::default(),
            pen: None,
            touchpad: Default::default(),
            frame: None,
            replay: Default::default(),
        }
    }

    pub fn lost(&mut self, lease: u16) {
        if self.log.lost(lease).is_some() {
            self.lost = true;
            self.buttons = 0;
            self.keys.fill(None);
            self.screen = Contacts::default();
            self.pen = None;
            self.frame = None;
            self.touchpad = Contacts::default();
            self.replay.retain(|(device, _, _)| *device >= CONTROLLER);
        }
    }

    pub fn restore(&mut self) {
        self.replay.clear();
        let surface = self.surface;
        if !self.lost {
            for (slot, &key) in self.keys.iter().enumerate() {
                if let Some((flags, modifiers)) = key {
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
            self.screen.restore(TOUCH, &mut self.replay);
            if let Some(pen) = self.pen {
                self.replay.push_back((PEN, surface, pen));
            }
            if let Some(frame) = self.frame {
                self.log.state(TOUCHPAD, surface, frame, true);
            }
        }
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
                if self.log.generation(number).is_some() {
                    self.log.state(device, 0, state, true);
                } else {
                    self.replay.push_back((device, 0, state));
                }
            }
            self.pads[slot].fingers.restore(device, &mut self.replay);
        }
        self.replay();
    }

    pub fn replay(&mut self) {
        while self.log.ready()
            && let Some((device, surface, what)) = self.replay.pop_front()
        {
            let taken = self.log.edge(device, surface, what);
            if taken == Taken::Logged
                && matches!(what, What::Arrival { .. })
                && device >= CONTROLLER
            {
                let slot = usize::from(device - CONTROLLER);
                if let Some(a) = self.pads.get_mut(slot).and_then(|p| p.attributes.take()) {
                    self.log
                        .long_edge(device, 0, What::Attributes(&a.encode()), &mut self.text);
                }
            }
        }
    }

    fn emit_arrival(&mut self, number: u8, family: u8, capabilities: u16, buttons: u32) {
        let pad = &mut self.pads[usize::from(number)];
        let (vendor, product) = std::mem::take(&mut pad.identity);
        let device = CONTROLLER + number;
        let what = What::Arrival {
            family,
            capabilities,
            buttons,
            vendor,
            product,
        };
        if self.log.edge(device, 0, what) == Taken::Full {
            self.replay.push_back((device, 0, what));
        } else if let Some(a) = pad.attributes.take() {
            self.log
                .long_edge(device, 0, What::Attributes(&a.encode()), &mut self.text);
        }
    }

    fn arrival(&mut self, number: u8, family: u8, capabilities: u16, buttons: u32) {
        self.emit_arrival(number, family, capabilities, buttons);
        let pad = &mut self.pads[usize::from(number)];
        let attributes = pad.attributes.take();
        *pad = Pad {
            attributes,
            ..Default::default()
        };
    }

    fn pad(&mut self, number: u8, active: u16, buttons: u32, triggers: [u8; 2], sticks: [i16; 4]) {
        let device = CONTROLLER + number;
        if active & (1 << number) == 0 {
            self.log.edge(device, 0, What::Left);
            self.pads[usize::from(number)] = Pad::default();
            return;
        }
        if self.log.generation(number).is_none() {
            self.arrival(number, 0, 0, 0);
        }
        let pad = &mut self.pads[usize::from(number)];
        let what = What::Pad {
            buttons,
            triggers,
            sticks,
        };
        if pad.state == Some(what) {
            return;
        }
        let pulled = std::array::from_fn(|i| trigger_pulled(triggers[i], pad.triggers[i]));
        let edge = match pad.state {
            Some(What::Pad { buttons: old, .. }) => buttons != old || pulled != pad.triggers,
            _ => true,
        };
        if edge {
            if self.log.edge(device, 0, what) == Taken::Full {
                self.replay.push_back((device, 0, what));
            }
        } else {
            self.log.state(device, 0, what, true);
        }
        pad.state = Some(what);
        pad.triggers = pulled;
    }

    pub fn event(&mut self, event: &E, delivery: Delivery) {
        if self.offline {
            self.absorb_offline(event);
            return;
        }
        let surface = self.surface;
        // A deliberate new press takes focus on a device with no mouse.
        // Neither motion nor a release may restore the old lease.
        if self.lost {
            let press = match event {
                E::Keyboard {
                    down: true,
                    key_code,
                    ..
                } => *key_code as u8 != 0,
                E::Touch { event, .. } | E::Pen { event, .. } => *event == touch_event::DOWN,
                E::Touchpad { event, buttons, .. } => *event == touch_event::DOWN || *buttons != 0,
                E::TouchpadFrame {
                    count,
                    buttons,
                    contacts,
                    ..
                } => {
                    *buttons != 0
                        || contacts
                            .iter()
                            .take(usize::from(*count))
                            .any(|c| c.event == touch_event::DOWN)
                }
                _ => false,
            };
            if press {
                self.lost = self.log.focus(surface, 0, None) != Taken::Logged;
            }
        }
        let revision = self.revision;
        let place = |x, y| Place {
            revision,
            x: unit(x),
            y: unit(y),
        };
        let mut edge = |device, what| {
            self.log.edge(device, surface, what);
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
                edge(
                    KEYBOARD,
                    What::Key {
                        key,
                        down,
                        modifiers,
                        flags,
                    },
                );
            }
            E::MouseMove { dx, dy } => {
                self.position = None;
                if !self.lost {
                    self.log.motion(dx.into(), dy.into());
                }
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
                if !self.lost {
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
            }
            E::MouseButton {
                button: button @ 1..=5,
                down,
            } => {
                let bit = 1 << (button - 1);
                if down {
                    self.buttons |= bit;
                } else {
                    self.buttons &= !bit;
                }
                if self.lost && down {
                    self.lost = self.log.focus(surface, button, self.position) != Taken::Logged;
                } else {
                    edge(
                        MOUSE,
                        What::Button {
                            button,
                            down,
                            place: self.position,
                        },
                    );
                }
            }
            E::Scroll { amount } => edge(
                MOUSE,
                What::Wheel {
                    x: 0,
                    y: amount,
                    place: self.position,
                },
            ),
            E::HScroll { amount } => edge(
                MOUSE,
                What::Wheel {
                    x: amount,
                    y: 0,
                    place: self.position,
                },
            ),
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
                self.screen.offer(
                    &mut self.log,
                    TOUCH,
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
                let what = What::Pen {
                    action: event,
                    tool,
                    buttons,
                    tilt,
                    place: place(x, y),
                    pressure: unit(pressure_or_distance),
                    rotation,
                    roll,
                };
                if delivery == Delivery::Reliable || !self.log.state(PEN, surface, what, true) {
                    self.log.edge(PEN, surface, what);
                }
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
                if self.log.generation(a.controller).is_some() {
                    self.log.long_edge(
                        CONTROLLER + a.controller,
                        0,
                        What::Attributes(&a.encode()),
                        &mut self.text,
                    );
                } else {
                    self.pads[a.controller as usize].attributes = Some(a);
                }
            }
            E::ControllerArrival {
                number: n @ 0..16,
                kind,
                capabilities,
                supported_buttons,
            } => self.arrival(n, kind, capabilities, supported_buttons),
            E::Controller {
                number: n @ 0..16,
                active_mask,
                buttons,
                left_trigger,
                right_trigger,
                left_stick: (a, b),
                right_stick: (c, d),
            } => {
                self.pad(
                    n as u8,
                    active_mask,
                    buttons,
                    [left_trigger, right_trigger],
                    [a, b, c, d],
                );
                // A controller can disappear without a final report of its
                // own. Match the application's active mask on every report.
                for (id, pad) in self.pads.iter_mut().enumerate() {
                    if pad.state.is_some() && active_mask & (1 << id) == 0 {
                        let device = CONTROLLER + id as u8;
                        if self.log.edge(device, 0, What::Left) == Taken::Full {
                            self.replay.push_back((device, 0, What::Left));
                        }
                        *pad = Pad::default();
                    }
                }
            }
            E::ControllerMotion {
                number: n @ 0..16,
                motion_type,
                x,
                y,
                z,
            } => {
                self.log.state(
                    CONTROLLER + n,
                    0,
                    What::Motion {
                        sensor: motion_type,
                        xyz: [x, y, z],
                    },
                    delivery == Delivery::Reliable,
                );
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
                self.pads[n as usize].fingers.offer(
                    &mut self.log,
                    CONTROLLER + n,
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
            E::ControllerBattery {
                number,
                state,
                percentage,
            } => {
                if let Some(generation) = self.log.generation(number) {
                    State::Battery {
                        controller: number,
                        generation,
                        state,
                        percent: percentage,
                    }
                    .encode_into(&mut self.state);
                }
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
                self.frame(buttons, width_mm, height_mm);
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
                self.frame(buttons, width_mm, height_mm);
            }
            E::Text(ref bytes) => {
                self.paste(bytes);
            }
            _ => {}
        }
    }

    fn frame(&mut self, buttons: u8, width_mm: u16, height_mm: u16) {
        let contacts = self.touchpad.frame();
        let what = What::Touchpad {
            buttons,
            width_mm,
            height_mm,
            contacts,
        };
        let moved = matches!(self.frame,Some(What::Touchpad{buttons:b,contacts:c,..})
            if b==buttons && c.map(|p| p.map(|a| a.0))==contacts.map(|p|p.map(|a|a.0)));
        if moved {
            self.log.state(TOUCHPAD, self.surface, what, true);
        } else {
            self.log.edge(TOUCHPAD, self.surface, what);
        }
        self.frame = (buttons != 0 || !self.touchpad.is_empty()).then_some(what);
    }

    fn paste(&mut self, bytes: &[u8]) -> usize {
        if self.offline || self.lost {
            return bytes.len();
        }
        let mut used = 0;
        while used < bytes.len() && self.log.ready() && self.text.len() < 8192 {
            let mut end = bytes.len().min(used + MAX_LONG);
            while end < bytes.len() && bytes[end] & 0xc0 == 0x80 {
                end -= 1;
            }
            let Ok(text) = std::str::from_utf8(&bytes[used..end]) else {
                return bytes.len();
            };
            if text.is_empty()
                || self
                    .log
                    .long_edge(KEYBOARD, self.surface, What::Text(text), &mut self.text)
                    == Taken::Full
            {
                break;
            }
            used = end;
        }
        used
    }
}

impl<T> InputEncoder<T> for Sender {
    fn ready(&self) -> bool {
        self.offline
            || (self.log.ready()
                && self.replay.is_empty()
                && self.text.len() < 8192
                && self.state.len() < 1024)
    }
    fn text(&mut self, bytes: &[u8]) -> Option<usize> {
        Some(self.paste(bytes))
    }
    fn encode(&mut self, _: &mut T, event: &E, delivery: Delivery) {
        self.event(event, delivery);
    }
}
