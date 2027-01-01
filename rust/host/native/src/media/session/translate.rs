//! Translate only events admitted by the shared focus and generation gate.
//! The last check of device rights belongs to the injector, including on replay.
use rubylight_native::wire::input::*;
use rubylight_protocol::{
    controller_identity::ControllerIdentity, steam_controller::SteamAttributes,
};
use rubylight_wire::input::{Contact, Input};

pub(super) trait Target {
    fn submit(&mut self, event: Input) -> bool;
    fn release(&mut self);
    fn lost(&mut self, lease: u16);
}

// One slot per virtual key and extended variant. A compact held-key
// report can repair a missed release without replaying repeated key downs.
struct Keys([Option<(u8, u8)>; 512]);
impl Default for Keys {
    fn default() -> Self {
        Self([None; 512])
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Report {
    buttons: u32,
    triggers: [u8; 2],
    sticks: [i16; 4],
}
#[derive(Clone, Copy)]
struct Setup {
    family: u8,
    capabilities: u16,
    buttons: u32,
    vendor: u16,
    product: u16,
}

// Retain the last report only for comparison. An automatic arrival in
// the same generation must stay neutral if the PC locked during silence.
#[derive(Clone, Copy, Default)]
pub(super) struct PadState {
    last: Option<Report>,
    generation: Option<u16>,
    suspended: bool,
}

impl PadState {
    pub(super) fn suspend(&mut self) {
        self.suspended = self.generation.is_some();
    }
}

#[derive(Default)]
struct Pad {
    state: PadState,
    setup: Option<Setup>,
    attributes: Option<SteamAttributes>,
}

#[derive(Default)]
pub(super) struct Devices {
    reports: [Pad; 16],
    keys: Keys,
    pub pads: [Option<u16>; 16],
    buttons: u8,
    place: Option<Place>,
    fingers: u16,
    pub dropped: u64,
}

impl Devices {
    pub(super) fn previous(&self) -> [PadState; 16] {
        self.reports.each_ref().map(|pad| pad.state)
    }
    pub(super) fn returning(previous: [PadState; 16]) -> Self {
        Self {
            reports: previous.map(|state| Pad {
                state,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    // An automatic input round after silence may restore the held state.
    // On a host revocation, keep the old generation neutral even if the
    // client's round confirmation beats the reliable focus notification.
    pub(super) fn release(&mut self, revoke: bool) {
        if revoke {
            for pad in &mut self.reports {
                pad.state.suspended = pad.state.generation.is_some();
            }
        }
        self.pads.fill(None);
        self.keys = Keys::default();
        self.buttons = 0;
        self.place = None;
        self.fingers = 0;
    }
}

pub(super) struct Apply<'a, T> {
    pub target: T,
    pub surface: u16,
    pub transform: u16,
    pub devices: &'a mut Devices,
}

fn normal(value: u16) -> f32 {
    f32::from(value) / 65535.
}

impl<T: Target> Apply<'_, T> {
    fn emit(&mut self, event: Input) -> bool {
        let accepted = self.target.submit(event);
        if !accepted {
            self.rejected();
        }
        accepted
    }
    fn key(&mut self, key: u8, modifiers: u8, flags: u8, down: bool) {
        if self.emit(Input::Keyboard {
            key: key.into(),
            modifiers,
            flags,
            down,
        }) {
            // EXTENDED is encoded in the modifier byte for keypad Enter.
            let slot = usize::from(key) + 256 * usize::from(modifiers & 0x10 != 0);
            self.devices.keys.0[slot] = down.then_some((modifiers, flags));
        }
    }
    fn held(&mut self, keys: [(u8, u8); HELD_KEYS], more: bool) {
        if !more {
            for i in 0..self.devices.keys.0.len() {
                if let Some((modifiers, flags)) = self.devices.keys.0[i]
                    && !keys.iter().any(|&(key, _)| key == i as u8)
                {
                    self.key(i as u8, modifiers, flags, false);
                }
            }
        }
        for (key, flags) in keys {
            let i = usize::from(key);
            if key != 0
                && self.devices.keys.0[i].is_none()
                && self.devices.keys.0[i + 256].is_none()
            {
                self.key(key, 0, flags, true);
            }
        }
    }
    fn position(&mut self, place: Option<Place>) -> bool {
        let Some(p) = place else { return true };
        if p.revision != self.transform {
            self.rejected();
            return false;
        }
        if self.devices.place == place {
            return true;
        }
        let scale = |v: u16| ((u32::from(v) * 32767 + 32767) / 65535) as i16;
        if !self.emit(Input::Absolute {
            x: scale(p.x),
            y: scale(p.y),
            width: 32767,
            height: 32767,
        }) {
            return false;
        }
        self.devices.place = place;
        true
    }
    fn button(&mut self, button: u8, down: bool) -> bool {
        if !self.emit(Input::MouseButton { button, down }) {
            return false;
        }
        let bit = 1 << (button - 1);
        if down {
            self.devices.buttons |= bit;
        } else {
            self.devices.buttons &= !bit;
        }
        true
    }
    fn mask(&self) -> u16 {
        self.devices
            .pads
            .iter()
            .enumerate()
            .fold(0, |mask, (i, p)| mask | (u16::from(p.is_some()) << i))
    }
    fn attach(&mut self, id: u8, generation: u16, setup: Setup) {
        if (setup.vendor, setup.product) != (0, 0) {
            self.emit(Input::ControllerIdentity(ControllerIdentity {
                controller: id,
                vendor: setup.vendor,
                product: setup.product,
            }));
        }
        if self.emit(Input::Arrival {
            id,
            kind: setup.family,
            capabilities: setup.capabilities,
            buttons: setup.buttons,
        }) {
            self.devices.pads[id as usize] = Some(generation);
            self.devices.reports[id as usize].state.generation = Some(generation);
        }
    }
    fn left(&mut self, id: u8) {
        self.devices.reports[id as usize] = Pad::default();
        if self.devices.pads[id as usize].take().is_some() {
            self.emit(Input::Controller {
                id: id.into(),
                active: self.mask(),
                buttons: 0,
                left_trigger: 0,
                right_trigger: 0,
                sticks: [0; 4],
            });
        }
    }
}

impl<T: Target> Pc for Apply<'_, T> {
    fn lost(&mut self, lease: u16) {
        self.target.lost(lease);
        self.devices.keys = Keys::default();
        self.devices.buttons = 0;
        self.devices.fingers = 0;
        self.devices.place = None;
        self.rejected();
    }
    fn rejected(&mut self) {
        self.devices.dropped = self.devices.dropped.saturating_add(1);
    }
    fn focus(&mut self, lease: u16, surface: u16, button: u8, place: Option<Place>) -> bool {
        if lease == 0
            || surface != self.surface
            || place.is_some_and(|p| p.revision != self.transform)
        {
            self.lost(lease);
            return false;
        }
        // The surface can take keyboard or pen focus even when mouse
        // injection is forbidden. The click itself still needs that right.
        if self.position(place) && button != 0 {
            self.button(button, true);
        }
        true
    }
    fn apply(&mut self, device: u8, event: &Event<'_>, how: Applies) {
        let id = device.wrapping_sub(CONTROLLER);
        let controller = id < 16;
        if how != Applies::Whole
            || (device != CONTROLLERS && !controller && event.surface != self.surface)
        {
            self.rejected();
            return;
        }
        let suspended = controller && {
            let state = self.devices.reports[id as usize].state;
            state.suspended && state.generation == Some(event.lease)
        };
        if controller
            && (event.lease == 0
                || self.devices.pads[id as usize] != Some(event.lease)
                    && !matches!(event.what, What::Arrival { .. })
                    && !(suspended
                        && matches!(
                            event.what,
                            What::Attributes(_) | What::Left | What::Pad { .. }
                        )))
        {
            self.rejected();
            return;
        }
        let input = match event.what {
            What::Reset => {
                self.target.release();
                self.devices.release(false);
                return;
            }
            What::Controllers(mask) => {
                for n in 0..16 {
                    if mask & (1 << n) == 0 {
                        self.left(n);
                    }
                }
                return;
            }
            What::Move { dx, dy } => {
                self.devices.place = None;
                Input::Relative { x: dx, y: dy }
            }
            What::Button {
                button,
                down,
                place,
            } => {
                if self.position(place) {
                    self.button(button, down);
                }
                return;
            }
            What::Wheel { x, y, place } => {
                if self.position(place) {
                    for (amount, horizontal) in [(x, true), (y, false)] {
                        if amount != 0 {
                            self.emit(Input::Scroll { amount, horizontal });
                        }
                    }
                }
                return;
            }
            What::Pointer { buttons, place } => {
                if self.position(place) {
                    for i in 0..5 {
                        if (self.devices.buttons ^ buttons) & (1 << i) != 0 {
                            self.button(i + 1, buttons & (1 << i) != 0);
                        }
                    }
                }
                return;
            }
            What::Key {
                key,
                modifiers,
                flags,
                down,
            } => return self.key(key, modifiers, flags, down),
            What::HeldKeys { keys, more } => return self.held(keys, more),
            What::Text(text) => Input::Text(text.to_owned()),
            What::Arrival {
                family,
                capabilities,
                buttons,
                vendor,
                product,
            } => {
                if self.devices.pads[id as usize] == Some(event.lease) {
                    return;
                }
                let setup = Setup {
                    family,
                    capabilities,
                    buttons,
                    vendor,
                    product,
                };
                if suspended {
                    // Hold the automatic arrival until the player changes
                    // a button, trigger or stick on this particular pad.
                    self.devices.reports[id as usize].setup = Some(setup);
                } else {
                    self.left(id);
                    self.attach(id, event.lease, setup);
                }
                return;
            }
            What::Attributes(bytes) => {
                let Ok(attributes) = SteamAttributes::decode(bytes) else {
                    self.rejected();
                    return;
                };
                if attributes.controller != id {
                    self.rejected();
                    return;
                }
                if suspended {
                    self.devices.reports[id as usize].attributes = Some(attributes);
                    return;
                }
                Input::SteamAttributes(attributes)
            }
            What::Left => {
                self.left(id);
                return;
            }
            What::Pad {
                buttons,
                triggers: [left_trigger, right_trigger],
                sticks,
            } => {
                let report = Report {
                    buttons,
                    triggers: [left_trigger, right_trigger],
                    sticks,
                };
                if suspended {
                    let pad = &self.devices.reports[id as usize];
                    if pad.state.last == Some(report) {
                        return;
                    }
                    let Some(setup) = pad.setup else {
                        return;
                    };
                    let attributes = pad.attributes;
                    self.attach(id, event.lease, setup);
                    if self.devices.pads[id as usize].is_none() {
                        return;
                    }
                    self.devices.reports[id as usize] = Pad::default();
                    if let Some(a) = attributes {
                        self.emit(Input::SteamAttributes(a));
                    }
                }
                self.devices.reports[id as usize].state = PadState {
                    last: Some(report),
                    generation: Some(event.lease),
                    suspended: false,
                };
                Input::Controller {
                    id: id.into(),
                    active: self.mask(),
                    buttons,
                    left_trigger,
                    right_trigger,
                    sticks,
                }
            }
            What::Motion { sensor, xyz } => Input::Motion {
                id,
                kind: sensor,
                xyz,
            },
            What::Contact {
                contact,
                action,
                place,
                pressure,
                major,
                minor,
                rotation,
            } => {
                let (x, y, pressure) = (normal(place.x), normal(place.y), normal(pressure));
                if controller {
                    let Ok(touchpad) = event.surface.try_into() else {
                        self.rejected();
                        return;
                    };
                    Input::ControllerTouch {
                        id,
                        event: action,
                        touchpad,
                        pointer: contact.into(),
                        x,
                        y,
                        pressure,
                    }
                } else {
                    if place.revision != self.transform {
                        self.rejected();
                        return;
                    }
                    Input::Touch {
                        event: action,
                        id: contact.into(),
                        x,
                        y,
                        pressure,
                        major: normal(major),
                        minor: normal(minor),
                        rotation,
                    }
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
                if place.revision != self.transform {
                    self.rejected();
                    return;
                }
                Input::Pen {
                    event: action,
                    tool,
                    buttons,
                    tilt,
                    x: normal(place.x),
                    y: normal(place.y),
                    pressure: normal(pressure),
                    rotation,
                    roll,
                }
            }
            What::Touchpad {
                buttons,
                width_mm,
                height_mm,
                contacts,
            } => {
                let mut out = [Contact {
                    event: 0,
                    id: 0,
                    x: 0.,
                    y: 0.,
                }; 5];
                let next = contacts
                    .iter()
                    .flatten()
                    .fold(0u16, |mask, (id, _, _)| mask | (1 << id));
                let mut lifted = self.devices.fingers & !next;
                let mut count = 0;
                // The physical touchpad takes deltas. Release missing slots
                // first, also when a complete five-finger frame replaces them.
                while lifted != 0 {
                    let id = lifted.trailing_zeros();
                    lifted &= lifted - 1;
                    out[count].id = id;
                    out[count].event = action::UP;
                    count += 1;
                }
                let frame = |contacts, contacts_len| Input::Touchpad {
                    frame: true,
                    buttons,
                    width_mm,
                    height_mm,
                    contacts,
                    contacts_len,
                };
                if count + contacts.iter().flatten().count() > out.len() {
                    if !self.emit(frame(out, count as u8)) {
                        return;
                    }
                    self.devices.fingers &= next;
                    count = 0;
                }
                for (id, x, y) in contacts.into_iter().flatten() {
                    let event = if self.devices.fingers & (1 << id) == 0 {
                        action::DOWN
                    } else {
                        action::MOVE
                    };
                    out[count] = Contact {
                        event,
                        id: id.into(),
                        x: normal(x),
                        y: normal(y),
                    };
                    count += 1;
                }
                if self.emit(frame(out, count as u8)) {
                    self.devices.fingers = next
                }
                return;
            }
            What::Focus { .. } | What::Resume(_) => return,
        };
        self.emit(input);
    }
}
