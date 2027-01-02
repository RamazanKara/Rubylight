//! Linux session input on uinput, Wayland, and a private gamescope seat.

use anyhow::{Context, Result, bail};
use butterpollo_input_policy::input::Input as Event;
use butterpollo_input_policy::input_policy::{VHF_AUTO, gamepad_profile};
use rubylight_linux_desktop::{POINT, RECT, game_mode, gamescope};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

pub mod agent;
mod desktop;
mod device;
mod display_rect;
mod ei;
#[path = "../../../windows/io/src/input/gamepad_backend.rs"]
mod gamepad_backend;
mod gamepad_signal;
#[path = "../../../windows/io/src/input/gamepads.rs"]
mod gamepads;
mod mouse_removal;
mod reconnect;
mod seat_pads;
mod touch_pen;
mod typing;
mod uinput;
mod usbip_pad;
mod vgamepad;
#[path = "../../../windows/io/src/input/vhid_pad.rs"]
mod vhid_pad;
mod wayland;

pub use butterpollo_session::gamepad_thread::PadReport;
pub use desktop::{
    PrivatePads, desktop_refused, ensure_live_dwm, follow_input_desktop, input_desktop_name,
    keep_on_input_desktop, on_input_desktop, raise_sign_in_before_plug, secure_desktop_shown,
};
pub use display_rect::{CursorAt, OsCursorReading, RectHooks, set_cursor_source, set_rect_hooks};
use display_rect::{Lookup, WindowLookup};
pub use gamepads::GamepadThread;
pub use gamepads::Gamepads;
pub use seat_pads::enable_seat_contract;
pub use usbip_pad::{UsbipDriver, invalidate_usbip_cache};
pub use vhid_pad::driver_present as vhid_driver_present;

pub(crate) use device::{hid_evdev, nudge};

mod delivery;
use butterpollo_session::input_dispatch::{
    self, Dispatch, Key, KeyboardRoute, Mapping, MouseRoute, Picture, Record, Size, State, Target,
};
use delivery::bounds;
/// uinput and UHID disappear with their last session descriptor. USB/IP
/// also has a kernel-side socket reference and needs an explicit shutdown.
pub fn remove_virtual_devices_at_host_end(_: std::time::Duration) {
    crate::process::end_seat();
    UsbipDriver::revoke();
}

/// Check the requested profile without opening a virtual device or changing the host.
pub fn check_controller(pad: &str) -> Result<()> {
    use butterpollo_input_policy::input_policy::{
        USBIP_DUALSENSE, USBIP_SWITCH2, VHF_AUTO, gamepad_profile,
    };
    let profile = gamepad_profile(pad);
    match profile {
        USBIP_DUALSENSE | USBIP_SWITCH2 => {
            anyhow::ensure!(
                !seat_pads::enabled(),
                "USB controllers are not available inside a managed seat; choose Auto or Xbox"
            );
            anyhow::ensure!(
                UsbipDriver::find().is_some(),
                "USB controllers need access to the Linux USB/IP virtual host controller"
            );
        }
        0 | VHF_AUTO => anyhow::ensure!(
            vgamepad::available(),
            if seat_pads::enabled() {
                "controllers need the seat controller service (/run/rubylight/pads.sock) to be running"
            } else {
                "controllers need access to /dev/uinput or /dev/uhid in an active local session"
            }
        ),
        _ => vgamepad::check_profile(profile)?,
    }
    Ok(())
}

/// Whether touch, pen and touchpad gestures arrive as such. In Game Mode they act as a mouse:
/// Gamescope ignores pens, and turns every touch screen the way the built-in one is mounted.
fn pointing() -> bool {
    !seat_pads::enabled() && !gamescope::reserved() && !game_mode::active() && uinput::available()
}

pub fn capabilities(config: &butterpollo_config::config::Config) -> u32 {
    let usb = matches!(config.get("gamepad", "auto"), "usbip_ds5" | "usbip_switch2")
        && UsbipDriver::find().is_some();
    capabilities_with(config, pointing(), vgamepad::hid_available(), usb)
}

fn capabilities_with(
    config: &butterpollo_config::config::Config,
    pointing: bool,
    hid: bool,
    usb: bool,
) -> u32 {
    let mut flags = 0;
    if pointing && config.boolean("mouse", true) {
        if config.boolean("native_pen_touch", true) {
            flags |= 1;
        }
        if config.boolean("native_touchpad", true) {
            flags |= 0x10 | 0x20;
        }
    }
    // Stock Moonlight gates both controller touch and motion on this bit. An
    // evdev-only Xbox pad cannot accept either kind of report.
    let motion = match config.get("gamepad", "auto") {
        "disabled" | "vhf_xbox" | "vhf_xbox_one" | "x360" | "vigem_x360" | "xinput_x360" => false,
        "usbip_ds5" | "usbip_switch2" => usb,
        _ => hid,
    };
    if motion && config.boolean("controller", true) {
        flags |= 2;
    }
    flags
}

/// A headless game has only its private keyboard and pointer. Never direct a
/// native touch surface to the login desktop as a substitute.
pub fn pointing_fallback() -> &'static str {
    if gamescope::reserved() {
        "Headless gamescope accepts mouse input. Use the client's mouse mode for touch, pen and touchpad gestures."
    } else {
        "Touch, pen and touchpad gestures use mouse mode. For native input, load the uinput module and give the host user access to /dev/uinput, then reconnect."
    }
}
type InputState = State<Record, crate::keylayout::Layout, Gamepads>;
pub struct Injector {
    input: InputState,
    touch: touch_pen::Touch,
    pen: touch_pen::Pen,
    rect: Option<RECT>,
    output: String,
    stream: Option<(u32, u32)>,
    resizing: bool,
    rect_read: std::time::Instant,
    lookup: Option<Lookup>,
    window_lookup: Option<WindowLookup>,
    /// Configured keyboard and mouse permissions while a captured window is missing.
    paused_input: Option<(bool, bool)>,
    virtual_screen: Option<RECT>,
    /// The display a streamed window is on.
    window_on: Option<(String, RECT)>,
    display_warned: Option<std::time::Instant>,
    /// Embedded Wayland cursors have no independent coordinates. The address of
    /// a tap is still known after an absolute mouse move.
    absolute_at: Option<POINT>,
    #[cfg(test)]
    inject: fn(&[Record]) -> usize,
    /// The virtual touchpad, plugged with its first packet.
    touchpad: Option<touch_pen::Touchpad>,
    touchpad_refused: bool,
    /// Keeps the shared keyboard and mouse plugged while any stream has input.
    devices: Option<device::Lease>,
    /// Keeps the route reserved even with only gamepads or a failed EIS handshake.
    game: Option<gamescope::Session>,
}

impl Injector {
    pub fn new(output: &str, profile: &str) -> Result<Self> {
        Self::new_options(
            output,
            profile,
            &butterpollo_config::config::Config::default(),
        )
    }
    pub fn new_options(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
    ) -> Result<Self> {
        Self::new_options_reported(output, profile, config, Default::default())
    }
    pub fn new_options_reported(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
        warnings: std::sync::Arc<butterpollo_session::session::Warnings>,
    ) -> Result<Self> {
        let game = gamescope::current()?;
        if (output == gamescope::OUTPUT) != game.is_some() {
            bail!("the requested input display is unavailable");
        }
        if crate::process::boot::private_only()
            && config.boolean("controller", true)
            && !vgamepad::available()
        {
            warnings.set(
                "gamepad_before_login",
                crate::process::boot::GAMEPAD_WARNING,
            );
        }
        let game_rect = game.as_ref().map(|g| RECT {
            left: 0,
            top: 0,
            right: g.width as i32,
            bottom: g.height as i32,
        });
        let profile = gamepad_profile(profile);
        let policy = butterpollo_input_policy::input_policy::Policy::resolve(config)?;
        // The desktop needs a moment to open a new device, so it is plugged before the first
        // event and not by it.
        let devices = if (policy.keyboard || policy.mouse) && !cfg!(test) {
            match device::acquire(game.as_ref()) {
                Ok(lease) => {
                    warnings.clear("input_devices");
                    Some(lease)
                }
                Err(error) => {
                    warnings.set(
                        "input_devices",
                        format!("Keyboard and mouse input is unavailable: {error:#}"),
                    );
                    None
                }
            }
        } else {
            None
        };
        let mut injector = Self {
            input: State::new(
                policy,
                profile,
                warnings,
                crate::text_focus::tapped,
                if cfg!(test) {
                    Duration::ZERO
                } else {
                    input_dispatch::DEFAULT_SYNTHETIC_TAP_HOLD
                },
            ),
            touch: Default::default(),
            pen: Default::default(),
            rect: game_rect,
            output: output.to_owned(),
            stream: None,
            resizing: false,
            rect_read: std::time::Instant::now(),
            lookup: None,
            window_lookup: None,
            paused_input: None,
            virtual_screen: game_rect,
            window_on: None,
            display_warned: None,
            absolute_at: None,
            #[cfg(test)]
            inject: |_| 0,
            touchpad: None,
            touchpad_refused: false,
            devices,
            game,
        };
        if injector.game.is_some() {
            return Ok(injector);
        }
        if injector.input.policy.mouse
            && injector.input.policy.native_pen_touch
            && !cfg!(test)
            && pointing()
        {
            for (device, code, ready) in [
                (
                    "Touch screen",
                    "input_touch",
                    injector.touch.prepare(output),
                ),
                ("Pen", "input_pen", injector.pen.prepare(output)),
            ] {
                match ready {
                    Ok(()) => injector.input.warnings.clear(code),
                    Err(error) => injector.input.warnings.set(code, format!("{device} unavailable ({error:#}). Use mouse mode or reconnect after checking /dev/uinput access.")),
                };
            }
        }
        injector.resolve_rect();
        Ok(injector)
    }
    /// The Windows host wakes a hidden cursor here; compositors show theirs again on motion.
    pub fn note_client_cursor_enabled(&self) {}
    pub fn set_client_controller_allowed(&mut self, allowed: bool) {
        self.input.set_client_controller_allowed(allowed)
    }
    pub fn set_keyboard_layout(&mut self, layout: Option<crate::keylayout::Layout>) {
        self.input.set_keyboard_layout(layout)
    }
    pub fn follow_keyboard_layout(&mut self) {
        Dispatch(self).follow_keyboard_layout()
    }
    pub fn flush_virtual_left_release(&mut self) -> Result<()> {
        Dispatch(self).flush_virtual_left_release()
    }
    pub fn flush_suspended(&mut self) -> Result<()> {
        Dispatch(self).flush_suspended()
    }
    pub fn controller_audio(&self, id: u16, kind: u16, payload: &[u8]) {
        self.input.controller_audio(id, kind, payload)
    }
    pub fn controller_audio_ready(&self, id: u16) -> bool {
        self.input.controller_audio_ready(id)
    }
    pub fn gamepad_reports(&self) -> impl Iterator<Item = PadReport> + '_ {
        self.input.gamepad_reports()
    }
    pub fn set_feedback_waker(&mut self, waker: std::sync::Arc<std::net::UdpSocket>) {
        self.input.set_feedback_waker(waker)
    }
    pub fn set_forward_rumble(&mut self, forward_rumble: bool) {
        self.input.set_forward_rumble(forward_rumble)
    }
    pub fn feedback_allowed(&self, kind: u16) -> bool {
        self.input.feedback_allowed(kind)
    }
    pub fn use_gamepads(&mut self, gamepads: std::sync::Arc<GamepadThread>) {
        self.input.use_gamepads(gamepads)
    }
    pub fn detach_gamepads(&mut self) {
        self.input.detach_gamepads()
    }
    pub fn release_mouse(&mut self) {
        Dispatch(self).release_mouse()
    }
    pub fn release_keyboard_mouse(&mut self) {
        Dispatch(self).release_keyboard_mouse()
    }
    pub fn release_all(&mut self) {
        Dispatch(self).release_all()
    }

    /// Nothing waits here: input is injected as it comes.
    pub fn revoke_all(&mut self) {
        self.release_all();
    }
    pub fn apply(&mut self, e: &Event) -> Result<()> {
        Dispatch(self).apply(e)
    }
    pub fn apply_all(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        Dispatch(self).apply_all(events)
    }
    pub fn next_due(&self) -> Option<std::time::Instant> {
        self.input.next_due()
    }
    pub fn due(&mut self) -> Result<()> {
        Dispatch(self).due()
    }
    pub fn refresh(&mut self) -> Result<()> {
        if self.game.is_none() {
            self.refresh_rect();
        }
        let result = self.due();
        if let Some(devices) = &self.devices {
            devices.refresh()?;
        }
        result
    }
    fn tell_contact(&mut self, event: u8, at: POINT, alone: bool) {
        let corner = self.virtual_screen.unwrap_or_default();
        let height = self.rect.map_or(0, |rect| rect.bottom - rect.top);
        self.input.tell_contact(
            event,
            [at.x + corner.left, at.y + corner.top],
            alone,
            height,
        );
    }
}
impl Drop for Injector {
    fn drop(&mut self) {
        if let Err(error) = Dispatch(&mut *self).release_pointers() {
            tracing::warn!(%error, "input cleanup incomplete during teardown");
        }
    }
}

#[cfg(test)]
use display_rect::{
    RECT_INTERVAL, WINDOW_RECT_INTERVAL, current_rect, display_rect, rect_interval, reread_rect,
};
#[cfg(test)]
mod tests;
