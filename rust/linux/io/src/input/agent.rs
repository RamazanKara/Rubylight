//! Dedicated input devices for an approved MCP session. The host checks authorization, local
//! preemption and the selected output again before each action, including after device setup.
pub mod notice;
mod wayland_notice;
use super::{Record, device::Devices};
use anyhow::{Context, Result, ensure};
use butterpollo_session::mcp_bridge::{DesktopRect, TextKeyEvent};
use rubylight_linux_desktop::{self as desktop, RECT, gamescope};

/// Fail closed on a seat switch, a locked screen, an unknown login or a headless game.
/// The login must belong to this user even when the host runs from a user service.
pub fn check_desktop() -> Result<()> {
    ensure!(
        !gamescope::reserved(),
        "desktop control is unavailable during a gamescope session"
    );
    let session = crate::process::login_session()?;
    let (uid, _): (u32, zbus::zvariant::OwnedObjectPath) = session.get_property("User")?;
    // SAFETY: geteuid has no preconditions.
    let own = unsafe { libc::geteuid() };
    ensure!(
        uid == own
            && session.get_property::<bool>("Active")?
            && !session.get_property::<bool>("LockedHint")?
            && matches!(
                session.get_property::<String>("Type")?.as_str(),
                "x11" | "wayland"
            ),
        "an active, unlocked graphical login is required"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub monitor: DesktopRect,
    pub desktop: DesktopRect,
    pub pixels: (u32, u32),
    global: u32,
    generation: u64,
}

impl Target {
    /// A named output must still exist. Choose the primary only for an unnamed desktop.
    pub fn find(name: &str) -> Result<Self> {
        ensure!(!gamescope::reserved(), "the desktop is not being streamed");
        let (outputs, generation) = desktop::outputs_generation()?;
        let output = if name.is_empty() {
            outputs
                .iter()
                .find(|o| o.primary)
                .or_else(|| outputs.iter().find(|o| (o.rect.left, o.rect.top) == (0, 0)))
                .or_else(|| outputs.first())
        } else {
            outputs.iter().find(|o| o.name == name)
        }
        .context("no matching desktop output")?;
        ensure!(
            !output.name.is_empty()
                && outputs.iter().filter(|o| o.name == output.name).count() == 1,
            "the desktop output is ambiguous"
        );
        let rect = |r: RECT| DesktopRect {
            left: r.left,
            top: r.top,
            width: r.right.abs_diff(r.left),
            height: r.bottom.abs_diff(r.top),
        };
        let pixels = output.pixels();
        ensure!(
            pixels.0 > 0
                && pixels.1 > 0
                && output.rect.left < output.rect.right
                && output.rect.top < output.rect.bottom,
            "invalid desktop output size"
        );
        Ok(Self {
            name: output.name.clone(),
            monitor: rect(output.rect),
            desktop: rect(desktop::bounds(&outputs)),
            pixels,
            global: output.global,
            generation,
        })
    }
}

/// Owned exclusively by the approved agent, independent of streamed keyboards and mice.
pub struct Input(Devices);
impl Input {
    pub fn open() -> Result<Self> {
        check_desktop()?;
        Devices::separate_desktop().map(Self)
    }

    fn send(&self, input: Record) -> Result<()> {
        self.0.inject(&[input]).1
    }

    pub fn pointer(&self, (x, y): (i32, i32)) -> Result<()> {
        self.send(Record::Absolute { x, y })
    }

    pub fn button(&self, button: u8, down: bool) -> Result<()> {
        self.send(Record::Button { button, down })
    }

    pub fn scroll(&self, x: i32, y: i32) -> Result<()> {
        for (amount, horizontal) in [(y, false), (x, true)] {
            if amount != 0 {
                let value = amount.checked_mul(120).context("invalid wheel delta")?;
                self.send(Record::Scroll {
                    amount: value,
                    horizontal,
                })?;
            }
        }
        Ok(())
    }

    pub fn key(&self, event: TextKeyEvent) -> Result<()> {
        self.send(match event {
            TextKeyEvent::VirtualKey { vk, down } => {
                ensure!(
                    crate::keylayout::evdev_of_vk(vk, None).is_some(),
                    "unmapped virtual key"
                );
                Record::virtual_key(vk, down)
            }
            TextKeyEvent::Unicode { code_unit, down } => Record::Unicode {
                unit: code_unit,
                down,
            },
        })
    }
}
