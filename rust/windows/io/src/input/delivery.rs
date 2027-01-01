//! Lower the shared input batch into native records and deliver it on this stream's devices.
use super::*;

pub(super) fn bounds(r: RECT) -> input_dispatch::Rect {
    input_dispatch::Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

impl Target for &mut Injector {
    type Native = INPUT;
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
    fn rect(&self) -> Option<input_dispatch::Rect> {
        self.rect.map(bounds)
    }
    fn resizing(&self) -> bool {
        self.resizing
    }
    fn mapping(&mut self) -> Option<Mapping> {
        let display = bounds(self.display()?);
        let screen = bounds(
            *self
                .virtual_screen
                .get_or_insert_with(display_rect::virtual_screen),
        );
        Some(Mapping {
            display,
            screen,
            picture: self.picture(),
        })
    }
    fn flush_touch_moves(&mut self) -> Result<()> {
        Injector::flush_touch_moves(self)
    }
    fn pointer_event(&mut self, event: &Event) -> Result<()> {
        match *event {
            Event::Touch {
                event,
                id,
                x,
                y,
                pressure,
                major,
                minor,
                rotation,
            } => self.touch(event, id, x, y, pressure, major, minor, rotation),
            Event::Pen {
                event,
                tool,
                buttons,
                x,
                y,
                pressure,
                rotation,
                tilt,
                roll,
            } => self.pen(event, tool, buttons, x, y, pressure, rotation, tilt, roll),
            Event::Touchpad {
                buttons,
                width_mm,
                height_mm,
                ref contacts,
                contacts_len,
                ..
            } => {
                self.touchpad_buttons = buttons;
                self.touchpad_packet(
                    buttons,
                    width_mm,
                    height_mm,
                    &contacts[..usize::from(contacts_len)],
                );
                Ok(())
            }
            _ => unreachable!("pointer events only"),
        }
    }

    fn qpc() -> i64 {
        virtual_hid::qpc()
    }
    fn scancode(key: u16, layout: Option<&Self::Layout>) -> u16 {
        match layout.and_then(|layout| layout.scancode(key)) {
            Some(scan) => u16::from(scan),
            // SAFETY: MapVirtualKeyW maps an integer VK with no borrowed pointers.
            None => unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) as u16 },
        }
    }
    fn click_at(&self) -> Option<[i32; 2]> {
        let mut at = POINT::default();
        // SAFETY: GetCursorPos fills the live point on success.
        unsafe { GetCursorPos(&mut at) }.ok().map(|()| [at.x, at.y])
    }
    fn key_route(input: &INPUT) -> Option<KeyboardRoute> {
        if input.r#type != INPUT_KEYBOARD {
            return None;
        }
        // SAFETY: a keyboard record contains an initialized keyboard union member.
        virtual_route::vhf_keyboard_event(unsafe { &input.Anonymous.ki })
            .map(|(key, _)| KeyboardRoute::Hid(key))
    }
    fn virtual_mouse_ready(&self) -> bool {
        Injector::virtual_mouse_ready(self)
    }
    fn virtual_keyboard_ready(&self) -> bool {
        Injector::virtual_keyboard_ready(self)
    }
    fn release_devices(&mut self, keys_down: bool, keep: &mut impl FnMut(&str, Result<()>)) {
        keep("touch contacts", self.cancel_touches());
        keep("pen", self.cancel_pen());
        if keys_down && self.vhf_keyboard {
            self.input.if_keyboard_idle(|| {
                let _ = vhf_input::VHF_KEYBOARD.release_all();
            });
        }
        self.touchpad_buttons = 0;
        if self.touchpad {
            if self.vhf_touchpad {
                vhf_input::VHF_TOUCHPAD.release_all(Instant::now());
            } else {
                virtual_hid::TOUCHPAD.with(|pad| pad.release_all(Instant::now()));
            }
        }
    }
    fn record(record: Record) -> INPUT {
        match record {
            Record::Relative { x, y } => Injector::mouse(x, y, 0, MOUSEEVENTF_MOVE),
            Record::Absolute { x, y } => Injector::mouse(
                x,
                y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ),
            Record::Button { button, down } => Injector::button(button, down),
            Record::Scroll { amount, horizontal } => Injector::mouse(
                0,
                0,
                amount as u32,
                if horizontal {
                    MOUSEEVENTF_HWHEEL
                } else {
                    MOUSEEVENTF_WHEEL
                },
            ),
            Record::Unicode { unit, down } => keyboard(0, unit, KEYEVENTF_UNICODE, down),
            Record::Key {
                code,
                extended,
                down,
            } => {
                let mut flags = if extended {
                    KEYEVENTF_EXTENDEDKEY
                } else {
                    KEYBD_EVENT_FLAGS(0)
                };
                match code {
                    Key::Virtual(vk) => keyboard(vk, 0, flags, down),
                    Key::Scan(scan) => {
                        flags |= KEYEVENTF_SCANCODE;
                        keyboard(0, scan, flags, down)
                    }
                }
            }
        }
    }
    fn delivery(
        &self,
        inputs: &[INPUT],
        routes: &[MouseRoute],
        forced: Option<MouseRoute>,
    ) -> (usize, Option<String>) {
        let sent = self.deliver(inputs, routes, forced);
        butterpollo_input_policy::local_use::sent();
        let refused = (sent < inputs.len()).then(|| {
            format!(
                "Windows input injection failed: {}",
                std::io::Error::last_os_error()
            )
        });
        (sent, refused)
    }
}
fn keyboard(vk: u16, scan: u16, mut flags: KEYBD_EVENT_FLAGS, down: bool) -> INPUT {
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
impl Injector {
    pub(super) fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }
    pub(super) fn button(button: u8, down: bool) -> INPUT {
        let flag = match (button, down) {
            (1, true) => MOUSEEVENTF_LEFTDOWN,
            (1, false) => MOUSEEVENTF_LEFTUP,
            (2, true) => MOUSEEVENTF_MIDDLEDOWN,
            (2, false) => MOUSEEVENTF_MIDDLEUP,
            (3, true) => MOUSEEVENTF_RIGHTDOWN,
            (3, false) => MOUSEEVENTF_RIGHTUP,
            (_, true) => MOUSEEVENTF_XDOWN,
            (_, false) => MOUSEEVENTF_XUP,
        };
        Self::mouse(
            0,
            0,
            if button >= 4 {
                u32::from(button - 3)
            } else {
                0
            },
            flag,
        )
    }
}
/// Inject input, following the input desktop when Windows refuses it: a UAC
/// prompt or the lock screen runs on the secure desktop. Returns how many
/// inputs Windows took, which it takes in order.
pub(super) fn inject(inputs: &[INPUT]) -> usize {
    let Some(_turn) = crate::workstation::approval::try_console_input() else {
        return 0;
    };
    // SAFETY: The INPUT slice is initialized, remains live throughout SendInput, and uses the exact INPUT structure size.
    let send = |inputs: &[INPUT]| unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    let mut sent = send(inputs) as usize;
    if sent < inputs.len() && follow_input_desktop() {
        sent += send(&inputs[sent..]) as usize;
    }
    sent
}
