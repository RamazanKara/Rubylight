//! Input event dispatch and shared per-session injection state.

use anyhow::{Context, Result, bail};
use butterpollo_input_policy::hid_keymap::HidKey;
use butterpollo_input_policy::input::Input as Event;
use butterpollo_input_policy::input_policy::{VHF_AUTO, gamepad_profile};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::*,
        Foundation::*,
        Storage::FileSystem::*,
        System::StationsAndDesktops::*,
        UI::{
            Controls::*,
            Input::{KeyboardAndMouse::*, Pointer::*},
            WindowsAndMessaging::*,
        },
    },
    core::{GUID, PCWSTR},
};

mod administrator;
mod desktop;
mod device_removal;
mod display_rect;
mod gamepad_backend;
mod gamepad_signal;
mod gamepads;
mod keyboard_scale;
mod lock_curtain;
mod mouse_removal;
mod private_pad;
mod touch_pen;
mod unseen_pads;
mod usbip_pad;
mod usbip_started;
mod vhf_input;
mod vigem;
mod virtual_hid;
mod virtual_route;
mod worker;
mod xinput_pad;
mod xinputhid_target;

pub use administrator::{administrator_needed, limit_gamepad};
pub use butterpollo_session::gamepad_thread::PadReport;
pub(crate) use desktop::on_players_desktop;
pub use desktop::{
    desktop_refused, follow_input_desktop, input_desktop_name, keep_on_input_desktop,
    on_default_desktop, on_input_desktop, secure_desktop_shown,
};
pub use device_removal::remove_virtual_devices_at_host_end;
use display_rect::{Lookup, current_rect, rect_interval, reread_rect};
pub use display_rect::{OsCursorReading, RectHooks, set_rect_hooks};
#[cfg(test)]
use display_rect::{RECT_INTERVAL, WINDOW_RECT_INTERVAL, confines, display_rect};
pub use gamepad_backend::{GamepadDriver, gamepad_driver, gamepad_driver_problem};
pub use gamepads::GamepadThread;
/// Gated fake pads for other modules' tests.
#[cfg(test)]
pub(crate) use gamepads::fake as fake_pads;
pub use gamepads::{Gamepads, open_interface};
pub use lock_curtain::raise_sign_in_before_plug;
pub use private_pad::PrivatePads;
pub(crate) use private_pad::{XUSB, ours as own_pad, owner as pad_owner};
use touch_pen::{inject_pointer, refresh_due};
pub use unseen_pads::xbox_driver_missing;
pub use usbip_pad::UsbipDriver;
pub use usbip_pad::invalidate_usbip_cache;
pub(crate) use usbip_pad::usbip_exe;
pub(crate) use virtual_hid::recover_mouse_keys;
pub(crate) use xinput_pad::interfaces as device_interfaces;
pub use xinput_pad::keep_stream_pads_to_this_session;
pub use xinputhid_target::ensure_live_dwm;

mod delivery;
use butterpollo_session::input_dispatch::HELD_KEY_ROUTES;
use butterpollo_session::input_dispatch::{
    self, Dispatch, Key, KeyboardRoute, Mapping, MouseRoute, Picture, Record, Size, State, Target,
};
use delivery::bounds;
use delivery::inject;
pub fn capabilities(config: &butterpollo_config::config::Config) -> u32 {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let mut flags = 0;
    if config.boolean("mouse", true)
        && config.boolean("native_pen_touch", true)
        // SAFETY: The module and symbol names are terminated static strings; the returned address is only checked for presence.
        && unsafe {
            GetModuleHandleW(windows::core::w!("user32.dll")).is_ok_and(|module| {
                GetProcAddress(module, windows::core::s!("CreateSyntheticPointerDevice")).is_some()
            })
        }
    {
        flags |= 1;
    }
    if config.boolean("controller", true)
        && !matches!(
            config.get("gamepad", "auto"),
            "disabled" | "vhf_xbox" | "vhf_xbox_one" | "vigem_x360" | "xinput_x360"
        )
    {
        // Stock moonlight-common-c gates BOTH controller touchpad AND controller motion
        // (`LiSendControllerMotionEvent`, InputStream.c) on `LI_FF_CONTROLLER_TOUCH_EVENTS` (0x02).
        // Keep it advertised for Switch / Switch 2 profiles so stock Moonlight sends gyro and
        // accelerometer reports; touchpad events on Switch pads are ignored by `Gamepads`.
        // The virtual DualShock 4 and DualSense have one touch surface, so a client's second
        // touchpad (a Steam Deck's right trackpad) is placed on its right half.
        flags |= 2;
    }
    if config.boolean("mouse", true)
        && config.boolean("native_touchpad", true)
        && (vhf_input::touchpad_available() || usbip_pad::usbip_available_cached())
        && crate::process::is_console_session_for_virtual_hid_quiet()
        && !mouse_removal::breaks_this_pc()
    {
        // A tablet's physical touchpad, as Moonlight V+'s and Foundation Sunshine's packets
        // carry it: one contact (LI_FF_TOUCHPAD_EVENTS) or a whole frame
        // (LI_FF_TOUCHPAD_FRAME_EVENTS) each. Replays on the first-party VHF Precision
        // Touchpad (or usbip-win2 fallback); without either, or in a Remote Desktop /
        // non-console session where virtual HID targets the console, the client keeps its
        // touchpad a mouse.
        flags |= 0x10 | 0x20;
    }
    flags
}

type InputState = State<INPUT, crate::keylayout::Layout, Gamepads>;
pub struct Injector {
    desktop: Option<worker::Desktop>,
    delivery_errors: worker::DeliveryErrors,
    input: InputState,
    touches: BTreeMap<u32, POINTER_TOUCH_INFO>,
    /// The pass's touch moves not yet injected, by client id: they go out in one frame.
    touch_moves: BTreeMap<u32, POINTER_TOUCH_INFO>,
    touch_device: Option<HSYNTHETICPOINTERDEVICE>,
    pen_device: Option<HSYNTHETICPOINTERDEVICE>,
    pen: POINTER_PEN_INFO,
    /// When touch contacts and the pen were last injected.
    touch_refreshed: std::time::Instant,
    pen_refreshed: std::time::Instant,
    /// The display's desktop rectangle, None until the display exists.
    rect: Option<RECT>,
    /// The display absolute input maps onto, and when its rectangle was read.
    output: String,
    /// The stream's size: clients place absolute input on the whole stream,
    /// including the bars around a display of another shape.
    stream: Option<(u32, u32)>,
    rect_read: std::time::Instant,
    /// The display is changing its size ([`Self::hold_positions`]).
    resizing: bool,
    lookup: Option<Lookup>,
    /// The virtual screen (every display), which an unconfined cursor's clip covers: read by
    /// `os_cursor` once after each read of the display's rectangle, not on every call.
    virtual_screen: Option<RECT>,
    /// When absolute input was last reported ignored for a missing display.
    display_warned: Option<std::time::Instant>,
    cursor_retry: Option<Instant>,
    /// SendInput, or a stand-in in tests.
    inject: fn(&[INPUT]) -> usize,
    /// `inject_pointer` for touch frames, or a stand-in in tests.
    inject_touch: unsafe fn(HSYNTHETICPOINTERDEVICE, &[POINTER_TYPE_INFO]) -> Result<()>,
    /// This stream holds a share of the virtual mouse (`mouse_mode` auto or virtual_mouse):
    /// mouse input goes to it while it is plugged in.
    virtual_mouse: bool,
    /// True when the virtual mouse is backed by the first-party VHF driver instead of usbip-win2.
    vhf_mouse: bool,
    /// True when physical keyboard input is routed through the first-party VHF keyboard child.
    vhf_keyboard: bool,
    /// True when the virtual Precision Touchpad is backed by the first-party VHF driver.
    vhf_touchpad: bool,
    /// Timestamp when mid-stream VHF Precision Touchpad recovery started, allowing
    /// transient `NoDriver`/open errors during PnP restart to settle before falling back.
    vhf_touchpad_recovery_since: Option<Instant>,
    /// Whether mouse input last went to the virtual mouse, to log when that changes.
    virtual_mouse_routed: std::sync::atomic::AtomicBool,
    /// This stream holds a cursor-suppression wake reference (`virtual_hid::acquire_cursor_wake`).
    cursor_wake: bool,
    /// Keyboard input arrived since the last relative mouse move (or stream start), so Windows'
    /// "hide pointer while typing" (`SPI_GETMOUSEVANISH`) may have hidden the OS cursor and the
    /// next absolute mouse move should issue a one-shot zero-drift wake if the cursor is hidden.
    vanish_wake_pending: std::cell::Cell<virtual_hid::VanishWake>,
    /// This stream holds a share of the virtual touchpad (`native_touchpad`).
    touchpad: bool,
    /// Last button state delivered, to keep a held click across stale contact lifts.
    touchpad_buttons: u8,
    /// The touchpad's plugging was reported.
    touchpad_reported: bool,
    /// The code of the warning last set for the touchpad, so each packet need not look it up.
    touchpad_warned: Option<&'static str>,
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
        let mut injector = Self::prepare(output, profile, config, warnings)?;
        injector.start_virtual_devices();
        Ok(injector)
    }
    fn prepare(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
        warnings: std::sync::Arc<butterpollo_session::session::Warnings>,
    ) -> Result<Self> {
        let profile = gamepad_profile(profile);
        let policy = mouse_removal::for_this_pc_reported(
            butterpollo_input_policy::input_policy::Policy::resolve(config)?,
            &warnings,
        );
        Ok(Self::with_policy(output, profile, policy, warnings))
    }
    fn with_policy(
        output: &str,
        profile: u16,
        policy: butterpollo_input_policy::input_policy::Policy,
        warnings: std::sync::Arc<butterpollo_session::session::Warnings>,
    ) -> Self {
        // Keyboard, relative mouse and controllers must work before the
        // stream's display exists: a controller's arrival is sent only once.
        let mut injector = Self {
            desktop: None,
            delivery_errors: Default::default(),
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
            touches: BTreeMap::new(),
            touch_moves: BTreeMap::new(),
            touch_device: None,
            pen_device: None,
            pen: Default::default(),
            touch_refreshed: std::time::Instant::now(),
            pen_refreshed: std::time::Instant::now(),
            rect: None,
            output: output.to_owned(),
            stream: None,
            rect_read: std::time::Instant::now(),
            resizing: false,
            lookup: None,
            virtual_screen: None,
            display_warned: None,
            cursor_retry: None,
            inject,
            inject_touch: inject_pointer,
            virtual_mouse: false,
            vhf_mouse: false,
            vhf_keyboard: false,
            vhf_touchpad: false,
            vhf_touchpad_recovery_since: None,
            virtual_mouse_routed: std::sync::atomic::AtomicBool::new(false),
            cursor_wake: false,
            vanish_wake_pending: std::cell::Cell::new(virtual_hid::VanishWake::Armed),
            touchpad: false,
            touchpad_buttons: 0,
            touchpad_reported: false,
            touchpad_warned: None,
        };
        injector.look_up(output);
        injector
    }
    pub fn set_client_controller_allowed(&mut self, allowed: bool) {
        if let Some(worker) = &mut self.desktop
            && worker.allowed != allowed
        {
            worker.allowed = allowed;
            worker.update(move |i| i.set_client_controller_allowed(allowed));
        }
        self.input.set_client_controller_allowed(allowed)
    }
    pub fn set_keyboard_layout(&mut self, layout: Option<crate::keylayout::Layout>) {
        if let Some(worker) = &self.desktop {
            worker.update(move |i| i.set_keyboard_layout(layout));
        } else {
            self.input.set_keyboard_layout(layout);
        }
    }
    pub fn follow_keyboard_layout(&mut self) {
        Dispatch(self).follow_keyboard_layout()
    }
    pub fn flush_virtual_left_release(&mut self) -> Result<()> {
        Dispatch(self).flush_virtual_left_release()
    }
    pub fn flush_suspended(&mut self) -> Result<()> {
        if let Some(worker) = &self.desktop {
            worker.refresh(true, &self.input.warnings);
            return Ok(());
        }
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
    pub fn feedback_allowed(&self, kind: u16) -> bool {
        self.input.feedback_allowed(kind)
    }
    pub fn use_gamepads(&mut self, gamepads: std::sync::Arc<GamepadThread>) {
        if let Some(worker) = &self.desktop
            && self.input.policy.guide_button_hotkey.is_some()
        {
            let pads = std::sync::Arc::downgrade(&gamepads);
            worker.update(move |i| i.input.share_for_guide(pads));
        }
        self.input.use_gamepads(gamepads)
    }
    pub fn detach_gamepads(&mut self) {
        self.input.detach_gamepads()
    }
    pub fn release_mouse(&mut self) {
        if let Some(worker) = &self.desktop {
            worker.update(Injector::release_mouse);
            return;
        }
        Dispatch(self).release_mouse()
    }
    pub fn release_keyboard_mouse(&mut self) {
        if let Some(worker) = &self.desktop {
            worker.update(Injector::release_keyboard_mouse);
            return;
        }
        Dispatch(self).release_keyboard_mouse()
    }
    /// Let go of everything held. A paste still being typed finishes first.
    pub fn release_all(&mut self) {
        if let Some(worker) = &self.desktop {
            worker.update(Injector::release_keyboard_mouse);
            self.input.release_gamepads();
            return;
        }
        Dispatch(self).release_all()
    }
    /// [`Self::release_all`] for a device that may not control the PC any more,
    /// or a paused game: what still waits is dropped too.
    pub fn revoke_all(&mut self) {
        if self.desktop.is_some() {
            self.release_for_handoff(true);
            self.input.release_gamepads();
            return;
        }
        Dispatch(self).release_all()
    }
    pub fn apply(&mut self, e: &Event) -> Result<()> {
        self.apply_all(std::slice::from_ref(e))
            .pop()
            .map_or(Ok(()), Err)
    }
    pub fn apply_all(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        let Some(_turn) = crate::workstation::approval::try_console_input() else {
            return vec![anyhow::anyhow!("local approval is open")];
        };
        self.dispatch_pass(events)
    }
    pub fn next_due(&self) -> Option<std::time::Instant> {
        self.input.next_due()
    }
    pub fn due(&mut self) -> Result<()> {
        let Some(_turn) = crate::workstation::approval::try_console_input() else {
            anyhow::bail!("local approval is open");
        };
        Dispatch(self).due()
    }
    pub fn refresh(&mut self) -> Result<()> {
        if let Some(worker) = &self.desktop {
            worker.refresh(false, &self.input.warnings);
        }
        // Every step runs even when an earlier one fails; the first error is
        // reported. A failed step is not retried before its next due time.
        let mut first = None;
        let mut keep = |result: Result<()>| {
            if let Err(error) = result {
                first.get_or_insert(error);
            }
        };
        keep(self.due());
        let now = std::time::Instant::now();
        // A game can change its display's resolution or position mid-stream,
        // and the stream's display can appear after input began.
        self.settle_lookup(false);
        if !self.resizing && self.rect_read.elapsed() >= rect_interval(&self.output) {
            if self.rect.is_none() {
                self.resolve_rect();
            } else {
                self.rect_read = now;
                self.rect = reread_rect(&self.output, self.rect, current_rect(&self.output));
                // With it, `os_cursor` reads the virtual screen again on its next call.
                self.virtual_screen = None;
            }
        }
        if refresh_due(&mut self.touch_refreshed, now) {
            keep(self.inject_touches());
        }
        if refresh_due(&mut self.pen_refreshed, now)
            && self.pen.pointerInfo.pointerFlags != POINTER_FLAG_NONE
            && let Some(device) = self.pen_device
        {
            // SAFETY: The injector still owns the pen device and the borrowed frame is initialized as pen input.
            keep(unsafe {
                inject_pointer(
                    device,
                    &[POINTER_TYPE_INFO {
                        r#type: PT_PEN,
                        Anonymous: POINTER_TYPE_INFO_0 { penInfo: self.pen },
                    }],
                )
            });
        }
        first.map_or(Ok(()), Err)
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
        if self.desktop.is_some() {
            // A disconnect can give another peer the very next click.
            self.release_for_handoff(true);
            return;
        }
        if let Err(error) = Dispatch(&mut *self).release_pointers() {
            tracing::warn!(%error, "input cleanup incomplete during teardown");
        }
        // SAFETY: These synthetic device handles are owned by the injector and taken so each is destroyed exactly once.
        unsafe {
            if let Some(device) = self.touch_device.take() {
                DestroySyntheticPointerDevice(device);
            }
            if let Some(device) = self.pen_device.take() {
                DestroySyntheticPointerDevice(device);
            }
        }
        // After the buttons and keys above were released through them.
        if self.vhf_keyboard {
            vhf_input::VHF_KEYBOARD.release();
        }
        if self.virtual_mouse {
            if self.vhf_mouse {
                vhf_input::VHF_MOUSE.release();
            } else {
                virtual_hid::MOUSE.release();
            }
        }
        if self.cursor_wake {
            virtual_hid::release_cursor_wake();
        }
        if self.touchpad {
            if self.vhf_touchpad {
                vhf_input::VHF_TOUCHPAD.release();
            } else {
                virtual_hid::TOUCHPAD.release();
            }
        }
    }
}

#[cfg(test)]
#[path = "input/native_touch_tests.rs"]
mod native_touch_tests;

#[cfg(test)]
mod tests;
