//! XTEST for the entire, explicitly selected private desktop. An X11 grab can
//! redirect even a checked, focused press. A window grant never opens this route.

use super::{
    BoundWindow, WorkerIdentity,
    modifiers::{self, Change},
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_session::workstation::{
    presentation::feed::input::{Endpoint, Event},
    provider::ProviderError,
    supervisor::InputStop,
};
use smallvec::SmallVec;
use x11rb::{
    connection::Connection,
    cookie::VoidCookie,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
            MOTION_NOTIFY_EVENT,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

pub fn stop_of(error: &anyhow::Error) -> Option<InputStop> {
    error.downcast_ref().copied()
}

impl BoundWindow {
    pub fn check_keyboard_target(&self) -> Result<()> {
        bail!(InputStop::NotDelivered)
    }
    pub fn pin_keyboard_target(&self) -> Result<FocusPin> {
        bail!(InputStop::NotDelivered)
    }
    pub fn pin_pointer_target(&self, _x: u32, _y: u32) -> Result<FocusPin> {
        bail!(InputStop::NotDelivered)
    }
    pub fn pin_desktop_pointer(&self, _origin: (i32, i32), _x: u32, _y: u32) -> Result<FocusPin> {
        bail!(InputStop::NotDelivered)
    }
    pub fn activate_for_control(&self) -> Result<()> {
        bail!(InputStop::NotDelivered)
    }
    pub fn private_input(&self) -> Result<WindowInput> {
        bail!(InputStop::NotDelivered)
    }
}

pub struct FocusPin(WorkerIdentity);

impl WorkerIdentity {
    pub fn pin_desktop_input(&self) -> Result<FocusPin> {
        self.recheck()?;
        Ok(FocusPin(self.clone()))
    }
    pub fn desktop_input(&self) -> Result<WindowInput> {
        let target = self.pin_desktop_input()?;
        let (connection, _) = self.display().connect()?;
        connection
            .xtest_get_version(2, 2)?
            .reply()
            .context(InputStop::NotDelivered)?;
        target.recheck()?;
        Ok(WindowInput {
            target,
            sets_modifiers: modifiers::set_here(&connection)?,
            connection,
            held: SmallVec::new(),
            scroll: [0; 2],
            stopped: None,
        })
    }
}

impl FocusPin {
    pub fn recheck(&self) -> Result<()> {
        self.0.recheck().context(InputStop::WindowChanged)
    }

    pub fn recheck_pointer(&self, x: u32, y: u32) -> Result<()> {
        self.recheck()?;
        let (w, h) = self.0.display().size();
        ensure!(
            x < w && y < h && x <= i16::MAX as u32 && y <= i16::MAX as u32,
            InputStop::PointerOutside
        );
        Ok(())
    }
}

pub struct WindowInput {
    target: FocusPin,
    connection: RustConnection,
    // Release type, X keycode or button, and the modifiers set for it, in order of press.
    held: SmallVec<[(u8, u8, u8); 8]>,
    sets_modifiers: bool,
    scroll: [i32; 2],
    stopped: Option<InputStop>,
}

impl WindowInput {
    pub fn for_monitor(mut self, origin: (i32, i32)) -> Self {
        if origin != (0, 0) {
            self.stopped = Some(InputStop::WindowChanged);
        }
        self
    }

    pub fn current(&self) -> bool {
        self.stopped.is_none() && self.target.recheck().is_ok()
    }

    pub fn wheel(&mut self, x: u32, y: u32, delta: i16, horizontal: bool) -> Result<()> {
        let (dx, dy) = if horizontal { (delta, 0) } else { (0, delta) };
        self.send(Event::Wheel { x, y, dx, dy })
    }

    pub fn send(&mut self, event: Event) -> Result<()> {
        if let Some(reason) = self.stopped {
            bail!(reason);
        }
        if let Err(error) = self.send_checked(event) {
            self.stopped = Some(stop_of(&error).unwrap_or(InputStop::NotDelivered));
            self.release()?;
            return Err(error);
        }
        Ok(())
    }

    fn send_checked(&mut self, event: Event) -> Result<()> {
        ensure!(event.validate().is_ok(), InputStop::Protocol);
        let change = match event {
            Event::Key { code, down } => {
                self.target.recheck()?;
                let key = crate::input::hid_evdev(code as u8)
                    .and_then(|code| u8::try_from(code + 8).ok())
                    .filter(|key| {
                        (self.connection.setup().min_keycode..=self.connection.setup().max_keycode)
                            .contains(key)
                    })
                    .context(InputStop::NotDelivered)?;
                Some((KEY_RELEASE_EVENT, key, down))
            }
            Event::Button { button, down, .. } => {
                let button = match button {
                    1..=3 => button as u8,
                    4 => 8,
                    5 => 9,
                    _ => bail!(InputStop::Protocol),
                };
                Some((BUTTON_RELEASE_EVENT, button, down))
            }
            Event::Move { .. } | Event::Wheel { .. } => None,
            Event::Release => return self.release_held(),
            Event::Pen { .. } => bail!(InputStop::NotDelivered),
        };
        let c = &self.connection;
        // Submit motion and all its button events together. Checking the first
        // cookie synchronizes the whole batch in one round trip.
        let mut batch = SmallVec::<[VoidCookie<'_, RustConnection>; 3]>::new();
        let mut released = None;
        let mut modifiers = Change::default();
        if let Some((up, detail, down)) = change {
            let position = (self.held.iter()).position(|key| (key.0, key.1) == (up, detail));
            if down == position.is_some() {
                // X handles keyboard repeat. A stray release must not affect
                // another input source on that desktop.
                ensure!(!down || up == KEY_RELEASE_EVENT, InputStop::Protocol);
                return Ok(());
            }
            released = position;
            if down && up == KEY_RELEASE_EVENT && self.sets_modifiers {
                modifiers = modifiers::pressing(c, detail)?;
            }
        }
        if let Event::Button { x, y, .. } | Event::Wheel { x, y, .. } | Event::Move { x, y } = event
        {
            self.target.recheck_pointer(x, y)?;
            batch.push(c.xtest_fake_input(
                MOTION_NOTIFY_EVENT,
                0,
                0,
                self.target.0.display().root(),
                x as i16,
                y as i16,
                0,
            )?);
        }
        if let Some((up, detail, down)) = change {
            if down {
                self.held.push((up, detail, modifiers.held));
            }
            let kind = match (up, down) {
                (KEY_RELEASE_EVENT, true) => KEY_PRESS_EVENT,
                (_, true) => BUTTON_PRESS_EVENT,
                (_, false) => up,
            };
            batch.push(c.xtest_fake_input(kind, detail, 0, 0, 0, 0, 0)?);
        }
        if let Event::Wheel { dx, dy, .. } = event {
            for (axis, delta, positive, negative) in [(0, dx, 7, 6), (1, dy, 4, 5)] {
                let units = self.scroll[axis] + i32::from(delta);
                self.scroll[axis] = units % 120;
                let button = if units > 0 { positive } else { negative };
                for _ in 0..(units / 120).abs() {
                    batch.push(c.xtest_fake_input(BUTTON_PRESS_EVENT, button, 0, 0, 0, 0, 0)?);
                    batch.push(c.xtest_fake_input(BUTTON_RELEASE_EVENT, button, 0, 0, 0, 0, 0)?);
                }
            }
        }
        for request in batch {
            request.check()?;
        }
        if let Some(index) = released {
            let (.., mods) = self.held.remove(index);
            modifiers = Change::without(mods & !still(&self.held));
        }
        modifiers.apply(&self.connection)?;
        // An error after submission is an uncertain outcome. Preserve it as
        // such rather than returning a typed pre-delivery refusal.
        self.target.0.recheck()
    }

    fn release_held(&mut self) -> Result<()> {
        self.scroll = [0; 2];
        // Use the original private connection even if the worker has been
        // revoked. Never reconnect, look up a new display or retry a release.
        let mut result = Ok(());
        let mods = still(&self.held);
        for (kind, detail, _) in self.held.drain(..).rev() {
            let sent = self
                .connection
                .xtest_fake_input(kind, detail, 0, 0, 0, 0, 0)
                .map_err(anyhow::Error::from)
                .and_then(|request| Ok(request.check()?));
            result = result.and(sent);
        }
        result.and(Change::without(mods).apply(&self.connection))
    }

    pub fn release(&mut self) -> Result<()> {
        self.stopped.get_or_insert(InputStop::WindowChanged);
        self.release_held()
    }
}

/// The modifiers that keys still held keep on.
fn still(held: &[(u8, u8, u8)]) -> u8 {
    held.iter().fold(0, |all, (.., mods)| all | mods)
}

impl Drop for WindowInput {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

impl Endpoint for WindowInput {
    fn recheck_input(&mut self) -> Result<bool, ProviderError> {
        if self.current() {
            return Ok(true);
        }
        self.release().map_err(|_| ProviderError::Unavailable)?;
        Ok(false)
    }

    fn deliver(&mut self, event: Event) -> Result<bool, ProviderError> {
        match self.send(event) {
            Ok(()) => Ok(true),
            Err(error) if stop_of(&error).is_some() => Ok(false),
            Err(_) => Err(ProviderError::Unavailable),
        }
    }

    fn stopped_by(&self) -> Option<InputStop> {
        self.stopped
    }

    fn release_pen(&mut self) -> Result<bool, ProviderError> {
        // XTEST has no stylus contact to clear.
        Ok(true)
    }

    fn close(mut self: Box<Self>) -> Result<(), ProviderError> {
        self.release().map_err(|_| ProviderError::Unavailable)
    }
}
