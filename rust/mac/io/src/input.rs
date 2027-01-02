//! macOS keyboard and mouse input injection over CoreGraphics `CGEvent`.
//!
//! Opening an injector checks `CGPreflightPostEventAccess` and never prompts for Accessibility.

use anyhow::{Result, bail};
use butterpollo_input_policy::{
    input::Input as Event,
    input_policy::{Policy, gamepad_profile},
};
use butterpollo_session::input_dispatch::{self, Dispatch, Record, Rect, State};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub mod agent;
mod backend;
mod delivery;
#[path = "../../../linux/io/src/input/desktop.rs"]
mod desktop;
mod display_rect;
mod gamepads;
mod keymap;
mod sink;
mod usb_helper;
mod worker;

pub use backend::PIXELS_PER_NOTCH;
pub use butterpollo_session::gamepad_thread::PadReport;
pub use desktop::*;
pub use display_rect::{CursorAt, OsCursorReading, RectHooks, set_cursor_source, set_rect_hooks};
pub use gamepads::{GamepadThread, Gamepads};
pub(crate) use keymap::layout_told;
pub use usb_helper::{
    UsbipDriver, clean_up_after_earlier_hosts, invalidate_usbip_cache, watch_mac_usb,
};

/// macOS does not use the Windows `rubylight_vhid` UMDF2 HID minidriver.
pub fn vhid_driver_present() -> bool {
    false
}

use backend::Backend;
use display_rect::{DisplayEnumerator, Lookup};
use sink::{CgEventSink, EventSink, system_double_click_interval};

/// Removes every virtual controller and forwarded USB device, waiting at most `within` for
/// the ones already leaving.
pub fn remove_virtual_devices_at_host_end(within: Duration) {
    usb_helper::remove_all(within);
}

/// Whether controllers can work, without attaching one: the helper app is installed and is the
/// one its author signed. Every `gamepad` choice is a DualSense on a Mac.
pub fn check_controller(_pad: &str) -> Result<()> {
    anyhow::ensure!(UsbipDriver::find().is_some(), gamepads::MISSING);
    Ok(())
}

/// Advertised input capability bits: macOS delivers mouse and keyboard via `CGEvent`, with no
/// native pen/touch or native touchpad. Controllers carry motion and their touchpad when the
/// helper app is there to make them.
pub fn capabilities(config: &butterpollo_config::config::Config) -> u32 {
    capabilities_with(config, || UsbipDriver::find().is_some())
}

fn capabilities_with(
    config: &butterpollo_config::config::Config,
    helper: impl FnOnce() -> bool,
) -> u32 {
    // Stock Moonlight sends controller touch and motion only with this bit.
    if config.boolean("controller", true) && helper() {
        2
    } else {
        0
    }
}

/// Explanation shown when native touch, pen, or touchpad capabilities are absent.
pub fn pointing_fallback() -> &'static str {
    "Touch, pen and touchpad gestures use mouse mode on macOS; native touch and pen input isn't available."
}

type InputState = State<Record, crate::keylayout::Layout, Gamepads>;

/// Per-stream macOS input injector backed by `input_dispatch::State` and CoreGraphics `CGEvent`.
pub struct Injector {
    input: InputState,
    backend: Backend,
    desktop: Option<worker::Desktop>,
    delivery_errors: worker::DeliveryErrors,
    rect: Option<Rect>,
    virtual_screen: Option<Rect>,
    output: String,
    stream: Option<(u32, u32)>,
    resizing: bool,
    rect_read: Instant,
    display_queue: dispatch2::DispatchRetained<dispatch2::DispatchQueue>,
    lookup: Option<Lookup>,
    display_warned: Option<Instant>,
    absolute_at: Option<[i32; 2]>,
    enumerate: DisplayEnumerator,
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
        warnings: Arc<butterpollo_session::session::Warnings>,
    ) -> Result<Self> {
        Self::open_with(
            output,
            profile,
            config,
            warnings,
            crate::permission::post_events,
            || Ok(Box::new(CgEventSink::open()?)),
            display_rect::live_outputs,
            system_double_click_interval(),
            Instant::now,
            input_dispatch::DEFAULT_SYNTHETIC_TAP_HOLD,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn open_with(
        output: &str,
        profile: &str,
        config: &butterpollo_config::config::Config,
        warnings: Arc<butterpollo_session::session::Warnings>,
        has_permission: fn() -> bool,
        make_sink: impl FnOnce() -> Result<Box<dyn EventSink>>,
        enumerate: DisplayEnumerator,
        double_click_interval: Duration,
        now: fn() -> Instant,
        synthetic_tap_hold: Duration,
    ) -> Result<Self> {
        let profile = gamepad_profile(profile);
        let policy = Policy::resolve(config)?;
        if (policy.keyboard || policy.mouse) && !has_permission() {
            bail!("{}", crate::permission::ACCESSIBILITY);
        }
        let high_res_scroll = policy.high_resolution_scrolling;
        let sink = make_sink()?;
        let backend = Backend::new(
            sink,
            high_res_scroll,
            double_click_interval,
            now,
            crate::audio_route::keeps_quiet,
        );
        let mut injector = Self {
            input: State::new(
                policy,
                profile,
                warnings,
                crate::text_focus::tapped,
                synthetic_tap_hold,
            ),
            backend,
            desktop: None,
            delivery_errors: worker::DeliveryErrors::default(),
            rect: None,
            virtual_screen: None,
            output: output.to_owned(),
            stream: None,
            resizing: false,
            rect_read: Instant::now(),
            display_queue: dispatch2::DispatchQueue::new(
                "org.rubylight.input.display",
                dispatch2::DispatchQueueAttr::SERIAL,
            ),
            lookup: None,
            display_warned: None,
            absolute_at: None,
            enumerate,
        };
        injector.resolve_rect();
        Ok(injector)
    }

    pub fn note_client_cursor_enabled(&self) {}

    pub fn set_client_controller_allowed(&mut self, allowed: bool) {
        if let Some(worker) = &mut self.desktop
            && worker.allowed != allowed
        {
            worker.allowed = allowed;
            worker.update_state(|state| state.allowed = Some(allowed));
        }
        self.input.set_client_controller_allowed(allowed)
    }

    pub fn set_keyboard_layout(&mut self, layout: Option<crate::keylayout::Layout>) {
        if let Some(worker) = &self.desktop {
            worker.update_state(|state| state.layout = Some(layout));
        } else {
            self.input.set_keyboard_layout(layout);
        }
    }

    pub fn follow_keyboard_layout(&mut self) {
        if self.desktop.is_none() {
            Dispatch(self).follow_keyboard_layout();
        }
    }

    pub fn flush_virtual_left_release(&mut self) -> Result<()> {
        if self.desktop.is_none() {
            return Dispatch(self).flush_virtual_left_release();
        }
        Ok(())
    }

    pub fn flush_suspended(&mut self) -> Result<()> {
        if let Some(worker) = &self.desktop {
            worker.refresh(true, &self.input.warnings);
            return Ok(());
        }
        self.discard_positions();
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

    pub fn set_feedback_waker(&mut self, waker: Arc<std::net::UdpSocket>) {
        self.input.set_feedback_waker(waker)
    }

    pub fn set_forward_rumble(&mut self, forward_rumble: bool) {
        self.input.set_forward_rumble(forward_rumble)
    }

    pub fn feedback_allowed(&self, kind: u16) -> bool {
        self.input.feedback_allowed(kind)
    }

    pub fn use_gamepads(&mut self, gamepads: Arc<GamepadThread>) {
        if let Some(worker) = &self.desktop
            && self.input.policy.guide_button_hotkey.is_some()
        {
            let pads = Arc::downgrade(&gamepads);
            worker.update_state(|state| state.guide_pads = Some(pads));
        }
        self.input.use_gamepads(gamepads)
    }

    pub fn detach_gamepads(&mut self) {
        self.input.detach_gamepads()
    }

    pub fn release_mouse(&mut self) {
        if let Some(worker) = &self.desktop {
            worker.enqueue_release(false);
            return;
        }
        self.finish_unmapped();
        Dispatch(self).release_mouse()
    }

    pub fn release_keyboard_mouse(&mut self) {
        if let Some(worker) = &self.desktop {
            worker.enqueue_release(true);
            return;
        }
        self.discard_positions();
        Dispatch(self).release_keyboard_mouse()
    }

    pub fn release_all(&mut self) {
        if let Some(worker) = &self.desktop {
            worker.enqueue_release(true);
            self.input.release_gamepads();
            return;
        }
        self.discard_positions();
        Dispatch(self).release_all()
    }
    /// Drops queued desktop input and releases held controls (used on pause,
    /// disconnect, or revoked access).
    pub fn revoke_all(&mut self) {
        if self.desktop.is_some() {
            self.release_for_handoff(true);
            self.input.release_gamepads();
            return;
        }
        self.release_all();
    }

    pub fn apply(&mut self, e: &Event) -> Result<()> {
        self.apply_all(std::slice::from_ref(e))
            .pop()
            .map_or(Ok(()), Err)
    }

    pub fn apply_all(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        self.dispatch_pass(events)
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.input.next_due()
    }

    pub fn due(&mut self) -> Result<()> {
        self.settle_lookup();
        if self.desktop.is_some() {
            return Ok(());
        }
        Dispatch(self).due()
    }

    pub fn refresh(&mut self) -> Result<()> {
        if let Some(worker) = &self.desktop {
            worker.refresh(false, &self.input.warnings);
        }
        self.refresh_rect();
        self.due()
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        if let Some(worker) = &self.desktop {
            // The session may go on with a connection that came back: only this worker ends.
            worker.gate.close();
            self.hand_over(true);
            return;
        }
        if let Err(error) = Dispatch(&mut *self).release_pointers() {
            tracing::warn!(%error, "input cleanup incomplete during teardown");
        }
    }
}

#[cfg(test)]
mod tests;
