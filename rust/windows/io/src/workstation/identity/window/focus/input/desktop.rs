//! Input to the single captured desktop of a supervised child. Never enter
//! the console injector, switch desktops, use virtual HID or retarget on loss.

use super::{Endpoint, Event, InputStop, ProviderError, WindowInput};
use crate::workstation::identity::{ChildDisplayPin, WorkerIdentity, supervised::Relationship};
use anyhow::{Context, Result, ensure};
use butterpollo_input_policy::hid_keymap::keyboard_scancode;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[cfg(test)]
mod tests;

fn check_child(worker: &WorkerIdentity) -> Result<()> {
    // Even the test worker (which is allowed to post messages to its own
    // windows) must never be able to inject into the real console.
    ensure!(matches!(worker.relationship, Relationship::Supervised(_)));
    worker.require_supervised_child()
}

impl ChildDisplayPin {
    /// The caller has separately checked the controller's whole-desktop grant.
    pub fn desktop_input(&self, worker: &WorkerIdentity) -> Result<Box<dyn Endpoint>> {
        check_child(worker)?;
        let (_, monitor, _) = self.monitor(worker)?;
        let display = Self::desktop(worker)?;
        ensure!(display.monitor(worker)?.1 == monitor && display.topology() == self.topology());
        let panel = self.topology().displays()[0];
        let input = DesktopInput {
            worker: worker.clone(),
            display,
            thread: std::thread::current().id(),
            size: (panel.width, panel.height),
            origin: (panel.x, panel.y),
            held: HeldInput::default(),
            pen: None,
        };
        input.check()?;
        Ok(Box::new(input))
    }
}

struct DesktopInput {
    worker: WorkerIdentity,
    display: ChildDisplayPin,
    thread: std::thread::ThreadId,
    size: (u32, u32),
    origin: (i32, i32),
    held: HeldInput,
    pen: Option<WindowInput>,
}

// Aim at the centre of each pixel's interval in Windows' 16-bit coordinate space.
fn absolute(pixel: u32, length: u32) -> Result<i32> {
    ensure!(pixel < length && length <= 65_536);
    Ok(((u64::from(pixel) * 65_536 + 32_768) / u64::from(length)) as i32)
}

fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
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

fn plan(event: Event, size: (u32, u32)) -> Result<Vec<INPUT>> {
    ensure!(event.validate().is_ok());
    let mut batch = Vec::with_capacity(3);
    match event {
        Event::Key { code, down } => {
            let (scan, extended) =
                keyboard_scancode(u8::try_from(code)?).context("unknown usage")?;
            let mut flags = KEYEVENTF_SCANCODE;
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                flags |= KEYEVENTF_KEYUP;
            }
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: scan,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            });
        }
        Event::Move { x, y } | Event::Button { x, y, .. } | Event::Wheel { x, y, .. } => {
            batch.push(mouse(
                absolute(x, size.0)?,
                absolute(y, size.1)?,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ));
            match event {
                Event::Button { button, down, .. } => {
                    let (press, release, data) = match button {
                        1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                        2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                        3 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                        4 | 5 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, u32::from(button - 3)),
                        _ => anyhow::bail!("unknown button"),
                    };
                    batch.push(mouse(0, 0, data, if down { press } else { release }));
                }
                Event::Wheel { dx, dy, .. } => {
                    for (ticks, flags) in [(dy, MOUSEEVENTF_WHEEL), (dx, MOUSEEVENTF_HWHEEL)] {
                        if ticks != 0 {
                            batch.push(mouse(0, 0, ticks as u32, flags));
                        }
                    }
                }
                _ => {}
            }
        }
        _ => anyhow::bail!("unsupported input"),
    }
    Ok(batch)
}

#[derive(Default)]
struct HeldInput(Vec<Event>);

impl HeldInput {
    fn accept(&mut self, event: Event) {
        let (release, pressed) = match event {
            Event::Key { code, down } => (Event::Key { code, down: false }, down),
            Event::Button { x, y, button, down } => (
                Event::Button {
                    x,
                    y,
                    button,
                    down: false,
                },
                down,
            ),
            _ => return,
        };
        self.0.retain(|prior| match (*prior, release) {
            (Event::Button { button: a, .. }, Event::Button { button: b, .. }) => a != b,
            _ => *prior != release,
        });
        if pressed {
            self.0.push(release);
        }
    }

    fn take_releases(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.0).into_iter().rev().collect()
    }
}

impl DesktopInput {
    fn check(&self) -> Result<()> {
        ensure!(self.thread == std::thread::current().id());
        self.display.check_desktop(&self.worker)
    }

    fn inject(&self, batch: &[INPUT]) -> Result<()> {
        self.check()?;
        // SAFETY: the initialized records live through this synchronous call.
        // Our limited process remains in the verified RDP child and its thread
        // is on the live Default desktop. Never attach to a new input desktop.
        let sent = unsafe { SendInput(batch, size_of::<INPUT>() as i32) };
        ensure!(sent as usize == batch.len(), InputStop::NotDelivered);
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        let mut failed = self
            .pen
            .take()
            .is_some_and(|mut pen| pen.release().is_err());
        for up in self.held.take_releases() {
            let batch = plan(up, self.size)?;
            // Release in place. A move back to the start would undo the drag.
            failed |= self.inject(&batch[batch.len() - 1..]).is_err();
        }
        ensure!(!failed);
        Ok(())
    }
}

// A held native pen still belongs to the foreground window, even while
// a mouse can cross it. A negative check closes the route.
fn recheck(display: Result<()>, pen: Option<&mut impl Endpoint>) -> Result<bool, ProviderError> {
    if display.is_err() {
        return Ok(false);
    }
    pen.map_or(Ok(true), Endpoint::recheck_input)
}

impl Endpoint for DesktopInput {
    fn recheck_input(&mut self) -> Result<bool, ProviderError> {
        recheck(self.check(), self.pen.as_mut())
    }

    fn deliver(&mut self, event: Event) -> Result<bool, ProviderError> {
        if let Event::Pen { x, y, .. } = event {
            // Keep the existing native pen's target and tablet permission.
            if x >= self.size.0 || y >= self.size.1 || self.check().is_err() {
                return Ok(false);
            }
            if self.pen.is_none() {
                let Ok(pen) = self
                    .worker
                    .desktop_foreground()
                    .and_then(|w| w.private_input())
                else {
                    return Ok(false);
                };
                self.pen = Some(pen.for_monitor(self.origin));
            }
            return self.pen.as_mut().unwrap().deliver(event);
        }
        let Ok(batch) = plan(event, self.size) else {
            return Ok(false);
        };
        // The only state transition is the last record. On partial acceptance
        // retain the prior state and retire this route without replaying it.
        self.inject(&batch)
            .map_err(|_| ProviderError::Unavailable)?;
        self.held.accept(event);
        Ok(true)
    }

    fn release_pen(&mut self) -> Result<bool, ProviderError> {
        self.pen
            .take()
            .map_or(Ok(true), |mut pen| pen.release_pen())
    }

    fn close(mut self: Box<Self>) -> Result<(), ProviderError> {
        self.release().map_err(|_| ProviderError::Unavailable)
    }
}

impl Drop for DesktopInput {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
