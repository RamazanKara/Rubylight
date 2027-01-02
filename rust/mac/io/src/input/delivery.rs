//! Bridges `butterpollo_session::input_dispatch::Target` onto the macOS `CGEvent` backend.

use super::*;
use butterpollo_session::input_dispatch::{
    KeyboardRoute, Mapping, MouseRoute, Record, Rect, Size, Target,
};

impl Target for &mut Injector {
    type Native = Record;
    type Layout = crate::keylayout::Layout;
    type Driver = Gamepads;

    fn state(&self) -> &InputState {
        &self.input
    }

    fn state_mut(&mut self) -> &mut InputState {
        &mut self.input
    }

    fn klid(layout: &Self::Layout) -> u32 {
        layout.klid()
    }

    fn stream(&self) -> Option<Size> {
        self.stream
    }

    fn rect(&self) -> Option<Rect> {
        self.rect
    }

    fn resizing(&self) -> bool {
        self.resizing || self.rect.is_none()
    }

    fn mapping(&mut self) -> Option<Mapping> {
        let display = self.display()?;
        let screen = self.virtual_screen.unwrap_or(display);
        Some(Mapping {
            display,
            screen,
            picture: self.picture(),
        })
    }

    fn flush_touch_moves(&mut self) -> Result<()> {
        Ok(())
    }

    fn pointer_event(&mut self, event: &Event) -> Result<()> {
        match event {
            Event::Touch { .. } => {
                bail!("Native touch input isn't available on macOS; use mouse mode on the client")
            }
            Event::Pen { .. } => {
                bail!("Native pen input isn't available on macOS; use mouse mode on the client")
            }
            Event::Touchpad { .. } => {
                bail!(
                    "Native touchpad input isn't available on macOS; use mouse mode on the client"
                )
            }
            _ => unreachable!("pointer events only"),
        }
    }

    fn qpc() -> i64 {
        (crate::os_helpers::qpc_ms() * 1000.0) as i64
    }

    fn record(record: Record) -> Record {
        record
    }

    fn scancode(key: u16, layout: Option<&Self::Layout>) -> u16 {
        u16::from(
            layout
                .and_then(|layout| layout.scancode(key))
                .or_else(|| crate::keylayout::SCANCODES.get(usize::from(key)).copied())
                .unwrap_or_default(),
        )
    }

    fn moved_to(&mut self, x: i32, y: i32) {
        self.absolute_at = Some([x, y]);
    }

    fn click_at(&self) -> Option<[i32; 2]> {
        Injector::click_at(self)
    }

    // CoreGraphics `CGEventPost` does not generate OS hardware key repeat, so `input_dispatch`
    // drives host repeat timing and calls `due()` for held keys.
    fn virtual_keyboard_ready(&self) -> bool {
        false
    }

    fn key_route(_input: &Record) -> Option<KeyboardRoute> {
        None
    }

    fn release_devices(&mut self, _keys_down: bool, _keep: &mut impl FnMut(&str, Result<()>)) {
        self.backend.clear_transient();
    }

    fn delivery(
        &self,
        inputs: &[Record],
        _: &[MouseRoute],
        _: Option<MouseRoute>,
    ) -> (usize, Option<String>) {
        let (sent, result) = self.backend.inject(inputs);
        (
            sent,
            result.err().map(|error| {
                if error.to_string() == backend::REVOKED_INPUT_ERROR {
                    backend::REVOKED_INPUT_ERROR.to_owned()
                } else {
                    format!("macOS input injection failed: {error:#}")
                }
            }),
        )
    }
}
