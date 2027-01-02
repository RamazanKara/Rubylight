//! Session input ownership, ordering, and delivery to a native batch sink.

use crate::gamepad_thread::{Driver, GamepadThread, PadReport};
use crate::session::Warnings;
use anyhow::{Result, bail};
use butterpollo_input_policy::{hid_keymap::HidKey, input::Input as Event, input_policy::Policy};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

mod batch;
pub use batch::is_gamepad_event;
mod coordinates;
use butterpollo_input_policy::keyboard_layout::SCANCODES;
pub use coordinates::{Mapping, Picture, Rect, Size, on_display};
mod keyboard_mouse;
mod tap;
use keyboard_mouse::{
    EXPLICIT_EXTENDED_KEY, is_lock, is_modifier, keyboard_identity, mapped_keyboard_identity,
};

/// A mapped key is either a set-1 scan code or a virtual key, never both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Virtual(u16),
    Scan(u16),
}

/// Delivery units in chronological order. Each platform lowers directly into
/// its native batch representation as the event is staged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    Key {
        code: Key,
        extended: bool,
        down: bool,
    },
    Unicode {
        unit: u16,
        down: bool,
    },
    Relative {
        x: i32,
        y: i32,
    },
    Absolute {
        x: i32,
        y: i32,
    },
    Button {
        button: u8,
        down: bool,
    },
    Scroll {
        amount: i32,
        horizontal: bool,
    },
}

impl Record {
    pub fn virtual_key(vk: u16, down: bool) -> Self {
        Self::Key {
            code: Key::Virtual(vk),
            extended: keyboard_mouse::legacy_extended_key(vk),
            down,
        }
    }

    /// True for key, button, and unicode releases, which always pass revocation
    /// gates so held controls never stay stuck down.
    pub fn is_release(self) -> bool {
        matches!(
            self,
            Self::Key { down: false, .. }
                | Self::Button { down: false, .. }
                | Self::Unicode { down: false, .. }
        )
    }

    /// True for keyboard and text records, which survive mouse-only pointer handoffs.
    pub fn is_keyboard(self) -> bool {
        matches!(self, Self::Key { .. } | Self::Unicode { .. })
    }
}

/// Per-client atomic revocation gate read directly by a desktop input worker
/// before every non-release press, text unit, scroll, or move. Releases always
/// pass so held controls never stay stuck down.
///
/// Packing of `epoch`: high 32 bits = keyboard+mouse epoch, low 32 bits = mouse-only epoch.
#[derive(Clone, Default)]
pub struct InputGate {
    inner: Arc<InputGateInner>,
    /// Set when the one worker this handle was made for has closed ([`Self::for_worker`]).
    closed: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
struct InputGateInner {
    epoch: std::sync::atomic::AtomicU64,
    stopped: std::sync::atomic::AtomicBool,
    access_end: std::sync::atomic::AtomicU64,
}

impl InputGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// The same session's gate for one worker. A control connection may come back while its
    /// session goes on, so closing a worker must not stop the one that follows it.
    pub fn for_worker(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            closed: Default::default(),
        }
    }

    /// Stops non-release input of this handle's worker alone.
    pub fn close(&self) {
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Captures the current epoch when a desktop batch is queued.
    pub fn snapshot(&self) -> u64 {
        self.inner.epoch.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Revokes queued and in-flight input (`keyboard == true`: keyboard and mouse;
    /// `keyboard == false`: pointer/mouse only).
    pub fn revoke(&self, keyboard: bool) {
        use std::sync::atomic::Ordering;
        let _ = self
            .inner
            .epoch
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                let kbm = (cur >> 32) as u32;
                let mouse = cur as u32;
                let (next_kbm, next_mouse) = if keyboard {
                    (kbm.wrapping_add(1), mouse.wrapping_add(1))
                } else {
                    (kbm, mouse.wrapping_add(1))
                };
                Some((u64::from(next_kbm) << 32) | u64::from(next_mouse))
            });
    }

    /// Permanently stops the session's non-release input delivery (kick, revoke, expiry,
    /// Leave, or session stop).
    pub fn stop(&self) {
        use std::sync::atomic::Ordering;
        self.inner.stopped.store(true, Ordering::Release);
        self.revoke(true);
    }

    pub fn is_stopped(&self) -> bool {
        use std::sync::atomic::Ordering;
        if self.inner.stopped.load(Ordering::Acquire) || self.closed.load(Ordering::Acquire) {
            return true;
        }
        let end = self.inner.access_end.load(Ordering::Acquire);
        end != 0 && crate::state::access::now() >= end
    }

    /// Mirrors `Session::access_end` (`None` or `Some(0)` clears the deadline).
    pub fn set_access_end(&self, end: Option<u64>) {
        use std::sync::atomic::Ordering;
        self.inner
            .access_end
            .store(end.map_or(0, |e| e.max(1)), Ordering::Release);
    }

    /// Returns whether `record` queued under `token` is permitted right now.
    /// Releases always return `true`.
    pub fn allows_record(&self, token: u64, record: Record) -> bool {
        if record.is_release() {
            return true;
        }
        if self.is_stopped() {
            return false;
        }
        let current = self.inner.epoch.load(std::sync::atomic::Ordering::Acquire);
        if (current >> 32) != (token >> 32) {
            return false;
        }
        if !record.is_keyboard() && (current as u32) != (token as u32) {
            return false;
        }
        true
    }
}

/// Native input surfaces. Control owns one state per stream. Targets supply
/// only device operations and the platform's cached display information.
pub trait Target: Sized {
    type Native: Copy;
    type Layout: Clone + std::fmt::Debug;
    type Driver: Driver;
    fn state(&self) -> &State<Self::Native, Self::Layout, Self::Driver>;
    fn state_mut(&mut self) -> &mut State<Self::Native, Self::Layout, Self::Driver>;
    fn record(record: Record) -> Self::Native;
    fn scancode(key: u16, layout: Option<&Self::Layout>) -> u16;
    fn klid(layout: &Self::Layout) -> u32;
    /// A native key repeats in the OS. A virtual HID key may need software
    /// repeat if its driver went away during delivery.
    fn key_route(input: &Self::Native) -> Option<KeyboardRoute>;
    fn virtual_mouse_ready(&self) -> bool {
        false
    }
    fn virtual_keyboard_ready(&self) -> bool;
    fn delivery(
        &self,
        inputs: &[Self::Native],
        routes: &[MouseRoute],
        forced: Option<MouseRoute>,
    ) -> (usize, Option<String>);
    fn qpc() -> i64;
    fn stream(&self) -> Option<Size>;
    fn rect(&self) -> Option<Rect>;
    fn resizing(&self) -> bool;
    fn mapping(&mut self) -> Option<Mapping>;
    fn moved_to(&mut self, _x: i32, _y: i32) {}
    fn click_at(&self) -> Option<[i32; 2]>;
    fn pointer_event(&mut self, event: &Event) -> Result<()>;
    fn flush_touch_moves(&mut self) -> Result<()>;
    fn release_devices(&mut self, keys_down: bool, keep: &mut impl FnMut(&str, Result<()>));
}

#[derive(Clone, Copy)]
pub enum KeyboardRoute {
    Native,
    Hid(HidKey),
}
impl KeyboardRoute {
    fn repeats(self) -> bool {
        match self {
            Self::Native => true,
            Self::Hid(key) => HELD_KEY_ROUTES.lock().unwrap().get(&key) != Some(&false),
        }
    }
}

static HELD: std::sync::Mutex<BTreeMap<(bool, u32), usize>> =
    std::sync::Mutex::new(BTreeMap::new());
/// Process-global delivery route for currently pressed physical keys (`true` = VHF keyboard,
/// `false` = `SendInput`), shared across all concurrent client instances so multi-client
/// key-ups always release on the exact route that pressed the key (lock order: `SEND_ORDER` ->
/// `HELD` -> `HELD_KEY_ROUTES`).
pub static HELD_KEY_ROUTES: std::sync::Mutex<BTreeMap<HidKey, bool>> =
    std::sync::Mutex::new(BTreeMap::new());
/// Separates virtual-mouse button identities from SendInput button identities in [`HELD`]
/// so mixed-mode multi-client streams never suppress or misroute each other's presses.
const VIRTUAL_BUTTON_FLAG: u32 = 1 << 16;
/// Keeps sends in the order of their HELD updates without holding HELD through
/// SendInput, which another injector's thread waited behind: a delayed send holds it
/// from its update to its send, and a pass's send waits for it. Taken before HELD.
static SEND_ORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Minimum hold duration for zero-gap synthetic key taps (e.g. Xbox Moonlight's on-screen
/// keyboard sending `KeyDown` + `KeyUp` back-to-back with 0 ms delay), ensuring frame-polled
/// games and overlays (`GetAsyncKeyState`, DirectInput, VHF HID) observe the press.
pub const DEFAULT_SYNTHETIC_TAP_HOLD: Duration = Duration::from_millis(12);
/// Releases arriving faster than this after key-down cannot come from a physical switch
/// and are treated as programmatic zero-gap taps.
const SYNTHETIC_TAP_THRESHOLD: Duration = Duration::from_millis(5);

struct DeferredKeyRelease {
    key: u32,
    flags: u8,
    due: Instant,
}

/// A key or button release that could not be delivered during a pass (a refused
/// key-up/button-up or a compensating release after a partial synthetic chord)
/// and must still be retried on disconnect cleanup.
struct PendingCleanup<R> {
    keyboard: bool,
    /// Held identity `(keyboard, id)` for ordinary keys/buttons; `None` for
    /// synthetic chord modifiers whose hold check uses `modifier_mask`.
    id: Option<u32>,
    /// `MODIFIER_*` mask for synthetic chord modifiers so disconnect cleanup
    /// never releases a modifier another client now holds.
    modifier_mask: u8,
    input: R,
    route: MouseRoute,
}

/// State retained across passes. Record storage stays in the target format.
pub struct State<R, L, D: Driver> {
    keys: BTreeSet<u32>,
    key_sources: BTreeMap<u32, u32>,
    /// When each held host key actually went down, to detect zero-gap synthetic taps.
    key_pressed_at: BTreeMap<u32, Instant>,
    /// Key releases deferred to maintain [`Self::synthetic_tap_hold`], stored in key-up arrival order.
    deferred_key_releases: VecDeque<DeferredKeyRelease>,
    /// Hold window applied to zero-gap synthetic taps (`0` in tests unless opted in).
    synthetic_tap_hold: Duration,
    buttons: BTreeSet<u8>,
    /// Subset of `buttons` pressed via the virtual mouse, so releases always return
    /// to the exact route that pressed them even if readiness changes or another client
    /// uses SendInput.
    virtual_buttons: BTreeSet<u8>,
    /// Touches on their way to mouse input, with a mouse or trackpad touch profile.
    touch_profile: butterpollo_input_policy::touch_profile::TouchProfile,
    /// The press that may become a tap, and who hears of one.
    pub tap: butterpollo_input_policy::text_input::Tap,
    pub tapped: fn([i32; 2]),
    /// The controllers' thread: a controller session's ([`Self::use_gamepads`]), or one of
    /// its own started with the first controller event.
    gamepads: Option<Arc<GamepadThread<D>>>,
    guide_pads: Option<std::sync::Weak<GamepadThread<D>>>,
    /// The `gamepad` profile its own thread opens.
    gamepad_profile: u16,
    /// What wakes the control socket wait, for whichever thread the controllers get.
    feedback_waker: Option<Arc<std::net::UdpSocket>>,
    pub policy: butterpollo_input_policy::input_policy::Policy,
    /// The layout that gives keys the client did not normalize their scan codes (None:
    /// the host's), and the one asked for since. It takes over once no key is held, so
    /// a release sends its press's scan code.
    layout: Option<L>,
    next_layout: Option<L>,
    key_flags: BTreeMap<u32, u8>,
    /// Repeating key, its flags, the modifiers pressed around it at key-down
    /// and when it repeats.
    repeat: Option<(u32, u8, u8, std::time::Instant)>,
    /// Repeatable keys held below the active repeater, oldest first: the last
    /// resumes repeating when the active key is released.
    repeat_stack: Vec<(u32, u8, u8, std::time::Instant)>,
    scroll: [i32; 2],
    haptics: bool,
    /// Whether the client last moved the mouse by absolute position, and a
    /// left-button release held back meanwhile.
    pub absolute: bool,
    left_release: Option<std::time::Instant>,
    left_release_virtual: bool,
    pending: Pending<R>,
    /// Refused releases and partial-chord compensations waiting for disconnect cleanup.
    pending_cleanup: Vec<PendingCleanup<R>>,
    pub warnings: Arc<Warnings>,
    /// Keyboard-to-Guide-button hotkey state (`guide_button_hotkey`).
    guide_hotkey: butterpollo_input_policy::guide_hotkey::GuideHotkeyState,
    /// Whether the connected paired client/guest has Controllers permission (`1 << 8`).
    client_controller_allowed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseRoute {
    /// Moves, scrolls, and unowned pairs: virtual mouse when ready, otherwise SendInput.
    #[default]
    Auto,
    /// Pressed via SendInput; must release via SendInput.
    Injection,
    /// Pressed via the virtual mouse; must release via the virtual mouse.
    Virtual,
}

/// Keyboard and mouse input of one pass of the control loop, sent in one
/// SendInput call: a call cost 31-36 us whether it carried one input or
/// eight.
struct Pending<R> {
    inputs: Vec<R>,
    /// Required routes by input index. A missing suffix means automatic routing.
    routes: Vec<MouseRoute>,
    /// Each event's `[start, end)` range in `inputs`, and what it presses or lets go of.
    events: Vec<(usize, usize, Staged)>,
    /// Why events of the pass failed.
    errors: Vec<anyhow::Error>,
    /// Left button transitions in this pass.
    clicks: Vec<bool>,
    /// Reusable scratch buffer for gamepad/motion/arrival events batched in one pass.
    pad_batch: Vec<Event>,
}
impl<R> Default for Pending<R> {
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            routes: Vec::new(),
            events: Vec::new(),
            errors: Vec::new(),
            clicks: Vec::new(),
            pad_batch: Vec::new(),
        }
    }
}
impl<R> Pending<R> {
    fn push_auto(&mut self, input: R) {
        self.inputs.push(input);
    }
    fn push_routed(&mut self, input: R, route: MouseRoute) {
        // Leave the common motion-only and keystroke-only passes tagless.
        self.routes.resize(self.inputs.len(), MouseRoute::Auto);
        self.inputs.push(input);
        self.routes.push(route);
    }
}

/// What an event of the pass does to a key or button.
enum Staged {
    Press(Press),
    /// One input, for a key or button already forgotten as held.
    Release {
        keyboard: bool,
        id: u32,
    },
    Other,
}

/// A key or button press, recorded as held once the target takes it.
struct Press {
    keyboard: bool,
    id: u32,
    /// Unmapped keyboard identity; unused for mouse presses.
    source: u32,
    flags: u8,
    /// Whether it was counted in HELD, to count it out if the target refuses it.
    counted: bool,
    /// The modifiers pressed around a key that repeats.
    repeat: Option<u8>,
    /// Temporary `MODIFIER_*` keys wrapped around this key-down in `inputs[start..end]`.
    synthetic_modifiers: u8,
    /// The key meant for the virtual keyboard, which repeats what it takes by itself.
    virtual_key: Option<KeyboardRoute>,
}

impl<R, L, D: Driver> State<R, L, D> {
    pub fn new(
        policy: Policy,
        profile: u16,
        warnings: Arc<Warnings>,
        tapped: fn([i32; 2]),
        synthetic_tap_hold: Duration,
    ) -> Self {
        Self {
            keys: BTreeSet::new(),
            key_sources: BTreeMap::new(),
            key_pressed_at: BTreeMap::new(),
            deferred_key_releases: VecDeque::new(),
            synthetic_tap_hold,
            buttons: BTreeSet::new(),
            virtual_buttons: BTreeSet::new(),
            touch_profile: Default::default(),
            tap: Default::default(),
            tapped,
            gamepads: None,
            guide_pads: None,
            gamepad_profile: profile,
            feedback_waker: None,
            policy,
            layout: None,
            next_layout: None,
            key_flags: BTreeMap::new(),
            repeat: None,
            repeat_stack: Vec::new(),
            scroll: [0; 2],
            haptics: true,
            absolute: false,
            left_release: None,
            left_release_virtual: false,
            pending: Pending::default(),
            pending_cleanup: Vec::new(),
            warnings,
            guide_hotkey: Default::default(),
            client_controller_allowed: true,
        }
    }
    pub fn has_errors(&self) -> bool {
        !self.pending.errors.is_empty()
    }
    /// Clear the physical keyboard device only after the last shared key-up.
    pub fn if_keyboard_idle(&self, release: impl FnOnce()) {
        let _order = SEND_ORDER.lock().unwrap();
        if !HELD.lock().unwrap().keys().any(|(kbd, _)| *kbd) {
            release();
            HELD_KEY_ROUTES.lock().unwrap().retain(|_, vhf| !*vhf);
        }
    }
    #[cfg(feature = "test-internals")]
    pub fn held_counts(&self) -> (usize, usize) {
        (self.keys.len(), self.buttons.len())
    }
    #[cfg(feature = "test-internals")]
    pub fn layout(&self) -> Option<&L> {
        self.layout.as_ref()
    }
    /// Updates whether the paired client/guest holds Controllers permission (`1 << 8`).
    /// If permission is revoked while `guide_button_hotkey` is held, releases Guide cleanly.
    pub fn set_client_controller_allowed(&mut self, allowed: bool) {
        self.client_controller_allowed = allowed;
        if !allowed && self.guide_hotkey.release() {
            self.set_guide(false);
        }
    }
    /// The keyboard layout keys the client did not normalize go with (None: the host's),
    /// read by the control loop from the device's report (0x553E) and `keyboard_layout`.
    /// It takes over at [`Dispatch::follow_keyboard_layout`].
    pub fn set_keyboard_layout(&mut self, layout: Option<L>) {
        self.next_layout = layout;
    }
    pub fn next_due(&self) -> Option<std::time::Instant> {
        self.left_release
            .into_iter()
            .chain(self.repeat.map(|(_, _, _, due)| due))
            .chain(self.deferred_key_releases.iter().map(|entry| entry.due))
            .min()
    }
    /// The controllers' thread, started here when the injector has none yet: making an
    /// injector starts no thread a controller session's would replace at once.
    fn gamepads(&mut self) -> std::io::Result<&Arc<GamepadThread<D>>> {
        if self.gamepads.is_none() {
            let gamepads = GamepadThread::new(
                self.gamepad_profile,
                self.policy.clone(),
                self.warnings.clone(),
            )?;
            if let Some(waker) = &self.feedback_waker {
                gamepads.set_feedback_waker(waker.clone());
            }
            if !self.haptics {
                gamepads.set_haptics(false);
            }
            self.gamepads = Some(Arc::new(gamepads));
        }
        Ok(self.gamepads.as_ref().expect("started above"))
    }
    /// Feedback and motion-sensor requests from the virtual gamepads for the
    /// client, collected since the last call.
    pub fn controller_audio(&self, id: u16, kind: u16, payload: &[u8]) {
        if let Some(gamepads) = &self.gamepads {
            gamepads.audio(id, kind, payload);
        }
    }
    pub fn controller_audio_ready(&self, id: u16) -> bool {
        self.gamepads
            .as_ref()
            .is_some_and(|gamepads| gamepads.controller_audio_ready(id))
    }
    pub fn gamepad_reports(&self) -> impl Iterator<Item = PadReport> + '_ {
        self.gamepads.iter().flat_map(|gamepads| gamepads.reports())
    }
    /// Wake the control socket wait when the driver posts feedback. The socket
    /// must be connected and nonblocking before accepting controller input.
    pub fn set_feedback_waker(&mut self, waker: Arc<std::net::UdpSocket>) {
        if let Some(gamepads) = &self.gamepads {
            gamepads.set_feedback_waker(waker.clone());
        }
        self.feedback_waker = Some(waker);
    }
    pub fn set_forward_rumble(&mut self, forward_rumble: bool) {
        self.policy.forward_rumble = forward_rumble;
    }
    pub fn feedback_allowed(&self, kind: u16) -> bool {
        // 0x5504: Steam Controller haptics, withheld like rumble; its
        // settings (0x5505) are not feedback a player feels.
        !matches!(kind, 0x010b | 0x5500 | 0x5503 | 0x5504 | 0x5601)
            || (self.policy.forward_rumble && self.haptics)
    }
    /// The driver worker keeps ownership of its slots until unplug completes.
    /// Disconnecting a peer must not wait for that driver on the control thread.
    pub fn use_gamepads(&mut self, gamepads: Arc<GamepadThread<D>>) {
        if let Some(own) = self.gamepads.take() {
            drop(own.stop());
        }
        gamepads.activate();
        if let Some(waker) = &self.feedback_waker {
            gamepads.set_feedback_waker(waker.clone());
        }
        if !self.haptics {
            gamepads.set_haptics(false);
        }
        self.gamepads = Some(gamepads);
    }
    /// The desktop worker may use the controller thread's Guide override.
    /// Its owner alone activates, parks and changes the feedback waker.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn share_for_guide(&mut self, pads: std::sync::Weak<GamepadThread<D>>) {
        if let Some(extra) = self.gamepads.take() {
            extra.set_guide_override(false);
            drop(extra.stop());
        }
        self.guide_pads = Some(pads);
        if self.guide_hotkey.is_pressed() {
            self.set_guide(true);
        }
    }
    fn set_guide(&self, pressed: bool) {
        if let Some(pads) = &self.guide_pads {
            if let Some(pads) = pads.upgrade() {
                pads.set_guide_override(pressed);
            }
        } else if let Some(pads) = &self.gamepads {
            pads.set_guide_override(pressed);
        }
    }
    pub fn release_gamepads(&self) {
        if let Some(gamepads) = &self.gamepads {
            gamepads.release_all();
        }
    }
    pub fn detach_gamepads(&mut self) {
        if let Some(gamepads) = &self.gamepads {
            gamepads.park();
            if Arc::strong_count(gamepads) == 1 {
                drop(gamepads.stop());
            }
        }
    }
}
/// A temporary borrow of the injector for one control operation. Owning the
/// borrow here lets the native target consult the same batch during delivery.
pub struct Dispatch<T: Target>(pub T);
impl<T: Target> std::ops::Deref for Dispatch<T> {
    type Target = State<T::Native, T::Layout, T::Driver>;
    fn deref(&self) -> &Self::Target {
        self.0.state()
    }
}
impl<T: Target> std::ops::DerefMut for Dispatch<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.state_mut()
    }
}

impl<T: Target> Dispatch<T> {
    /// Each pass: the layout set last takes over once no key is held, so a release sends
    /// its press's scan code.
    pub fn follow_keyboard_layout(&mut self) {
        let klid = |layout: &Option<T::Layout>| layout.as_ref().map(T::klid);
        if self.keys.is_empty() && klid(&self.layout) != klid(&self.next_layout) {
            self.layout = self.next_layout.clone();
            tracing::info!(layout = ?self.layout, "keys follow a keyboard layout");
        }
    }
    /// Compatibility wrapper for callers that still invoke this before [`Self::due`].
    /// [`Self::due`] now releases both virtual and injected deferred left-button releases
    /// under a single timestamp.
    pub fn flush_virtual_left_release(&mut self) -> Result<()> {
        if self.left_release_virtual
            && self
                .left_release
                .is_some_and(|due| std::time::Instant::now() >= due)
        {
            return self.release_deferred_left(false);
        }
        Ok(())
    }
    /// While Quick Suspend freezes the game, clears pending key repeats so `next_due()` never
    /// spins on past-due repeats, and releases any due deferred left-button click across both
    /// virtual and `SendInput` routes.
    pub fn flush_suspended(&mut self) -> Result<()> {
        self.repeat = None;
        self.repeat_stack.clear();
        let mut first = None;
        if self
            .left_release
            .is_some_and(|due| std::time::Instant::now() >= due)
            && let Err(error) = self.release_deferred_left(false)
        {
            first.get_or_insert(error);
        }
        if let Err(error) = self.release_due_deferred_keys() {
            first.get_or_insert(error);
        }
        first.map_or(Ok(()), Err)
    }
    fn flush_and_sync(&mut self) {
        let order = SEND_ORDER.lock().unwrap();
        self.flush_and_sync_locked(&order);
    }
    fn flush_and_sync_locked(&mut self, order: &std::sync::MutexGuard<'_, ()>) {
        self.flush_locked(order);
        let state = self.0.state_mut();
        state
            .virtual_buttons
            .retain(|button| state.buttons.contains(button));
    }
    fn release_button_on_route(&self, button: u8, was_virtual: bool, teardown: bool) -> Result<()> {
        let order = SEND_ORDER.lock().unwrap();
        self.release_button_on_route_locked(&order, button, was_virtual, teardown)
    }
    fn release_button_on_route_locked(
        &self,
        order: &std::sync::MutexGuard<'_, ()>,
        button: u8,
        was_virtual: bool,
        teardown: bool,
    ) -> Result<()> {
        let held_id = u32::from(button) | if was_virtual { VIRTUAL_BUTTON_FLAG } else { 0 };
        let up = Self::button(button, false);
        if teardown {
            self.release_owned_locked(order, false, held_id, up)
        } else {
            self.held_locked(order, false, held_id, false, true, up)
        }
    }
    fn release_deferred_left(&mut self, teardown: bool) -> Result<()> {
        let order = SEND_ORDER.lock().unwrap();
        self.release_deferred_left_locked(&order, teardown)
    }
    fn release_deferred_left_locked(
        &mut self,
        order: &std::sync::MutexGuard<'_, ()>,
        teardown: bool,
    ) -> Result<()> {
        if self.left_release.take().is_none() {
            return Ok(());
        }
        let was_virtual = std::mem::take(&mut self.left_release_virtual);
        let held_id = 1u32 | if was_virtual { VIRTUAL_BUTTON_FLAG } else { 0 };
        let result = self.release_button_on_route_locked(order, 1, was_virtual, teardown);
        if !teardown {
            if result.is_err() {
                self.record_pending_cleanup(PendingCleanup {
                    keyboard: false,
                    id: Some(held_id),
                    modifier_mask: 0,
                    input: Self::button(1, false),
                    route: if was_virtual {
                        MouseRoute::Virtual
                    } else {
                        MouseRoute::Injection
                    },
                });
            } else {
                self.clear_pending_cleanup(false, held_id);
            }
        }
        result
    }
    /// Lets go of the mouse buttons, deferred left click, touches, pen and touchpad this
    /// injector holds while keeping its held keyboard keys and controllers: used when
    /// pointer ownership changes hands (`butterpollo_session::multiclient::Kbm`) so bumping
    /// the mouse during shared-keyboard co-op never drops held movement keys.
    pub fn release_mouse(&mut self) {
        if let Err(error) = self.release_pointers_with(false) {
            tracing::warn!(%error, "mouse release incomplete");
        }
    }
    /// Lets go of the keys, mouse buttons and touches this injector holds and keeps its
    /// controllers: used when a guest loses keyboard-and-mouse permission.
    pub fn release_keyboard_mouse(&mut self) {
        if let Err(error) = self.release_pointers_with(true) {
            tracing::warn!(%error, "keyboard and mouse release incomplete");
        }
    }
    pub fn release_all(&mut self) {
        self.release_gamepads();
        if let Err(error) = self.release_pointers_with(true) {
            tracing::warn!(%error, "input cleanup incomplete");
        }
    }
    pub fn release_pointers(&mut self) -> Result<()> {
        self.release_pointers_with(true)
    }
    fn release_pointers_with(&mut self, release_keys: bool) -> Result<()> {
        self.flush_and_sync();
        let mut failures: Vec<_> = std::mem::take(&mut self.pending.errors)
            .into_iter()
            .map(|error| format!("pending input: {error:#}"))
            .collect();
        let mut keep = |what: &str, result: Result<()>| {
            if let Err(error) = result {
                failures.push(format!("{what}: {error:#}"));
            }
        };
        self.scroll = [0; 2];
        if release_keys {
            self.repeat = None;
            self.repeat_stack.clear();
            // Every deferred key is still present in `self.keys` and `HELD` and will be
            // released in the loop below.
            self.deferred_key_releases.clear();
            self.key_pressed_at.clear();
            if self.guide_hotkey.release() {
                self.set_guide(false);
            }
        }
        // The buttons a touch held are released below with the rest.
        self.tap.cancel();
        self.touch_profile = Default::default();
        if self.left_release.is_some() {
            keep("deferred left button", self.release_deferred_left(true));
        }
        let had_keys = !self.keys.is_empty();
        if release_keys {
            for key in &self.keys {
                keep(
                    &format!("key {key}"),
                    self.release_owned(
                        true,
                        *key,
                        self.key_scan(*key, false, self.key_flags.get(key).copied().unwrap_or(0)),
                    ),
                );
            }
            self.keys.clear();
            self.key_sources.clear();
            self.key_flags.clear();
        }
        for &button in &self.buttons {
            let was_virtual = self.virtual_buttons.contains(&button);
            keep(
                &format!("mouse button {button}"),
                self.release_button_on_route(button, was_virtual, true),
            );
        }
        self.buttons.clear();
        self.virtual_buttons.clear();
        let mut remaining_cleanup = Vec::new();
        let mut had_pending_key_cleanup = false;
        for entry in std::mem::take(&mut self.pending_cleanup) {
            if entry.keyboard && !release_keys {
                remaining_cleanup.push(entry);
                continue;
            }
            if entry.keyboard {
                had_pending_key_cleanup = true;
            }
            let what = match (entry.keyboard, entry.id) {
                (true, Some(key)) => format!("pending key {key}"),
                (true, None) => format!("pending modifier {:#x}", entry.modifier_mask),
                (false, Some(button)) => format!("pending mouse button {button}"),
                (false, None) => "pending mouse release".into(),
            };
            keep(&what, self.release_pending_cleanup(&entry));
        }
        self.pending_cleanup = remaining_cleanup;
        // Lift contacts that are still down before their devices go away,
        // attempting every release even if an earlier device refused it.
        let keys_down = release_keys && (had_keys || had_pending_key_cleanup);
        self.0.release_devices(keys_down, &mut keep);
        if !failures.is_empty() {
            bail!("{}", failures.join("; "));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
