//! Window-addressed input inside the supervised child. A focus transition
//! never redirects a release to the new foreground window.

mod desktop;

use super::dropdown::DropDown;
use super::keys::{Control, Message, Modifiers, SharedKeys, key};
use super::pointer::Pointer;
use super::*;
use butterpollo_session::workstation::{
    presentation::feed::input::{
        Endpoint, Event, PEN_BUTTON_BARREL, PEN_BUTTON_ERASER, PEN_BUTTON_TIP, PEN_FLAG_IN_RANGE,
        PEN_FLAG_INVERTED as WIRE_PEN_FLAG_INVERTED,
    },
    provider::ProviderError,
    supervisor::InputStop,
};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{LPARAM, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Controls::{
            CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
            POINTER_FEEDBACK_NONE, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
        },
        Input::{
            KeyboardAndMouse::{
                GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
            },
            Pointer::{
                InjectSyntheticPointerInput, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
                POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_FLAGS,
                POINTER_INFO, POINTER_PEN_INFO,
            },
        },
        WindowsAndMessaging::*,
    },
};

/// These move the focus in most dialogs, as Alt with a letter does.
const ENTER: u16 = 0x28;
const TAB: u16 = 0x2b;
const KEYPAD_ENTER: u16 = 0x58;

struct Held {
    control: Control,
    target: ObservedWindow,
    up: Message,
}
impl Held {
    fn virtual_key(&self) -> u16 {
        match self.control {
            // WM_KEYUP carries it.
            Control::Key(_) => self.up.1 as u16,
            Control::Button(1) => VK_LBUTTON.0,
            Control::Button(2) => VK_MBUTTON.0,
            Control::Button(3) => VK_RBUTTON.0,
            Control::Button(4) => VK_XBUTTON1.0,
            Control::Button(_) => VK_XBUTTON2.0,
        }
    }
}
/// What the mouse does at a point.
#[derive(Clone, Copy)]
enum Mouse {
    Moves,
    /// A button goes down.
    Presses,
    /// The wheel turns.
    Turns,
    ComesUp(u16),
}
/// State tracked for one isolated child-session `PT_PEN` synthetic pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PenState {
    in_range: bool,
    in_contact: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    last_virtual: (i32, i32),
}

/// Verified child window/control hit and coordinates saved for an active
/// synthetic pen pointer so release frames are never injected into a moved or
/// replaced target.
#[derive(Clone, PartialEq, Eq)]
struct PenTarget {
    x: u32,
    y: u32,
    hit: ObservedWindow,
}

#[derive(Debug, PartialEq, Eq)]
enum PenReleaseOutcome {
    InjectedLift,
    SkippedStaleTarget,
    Idle,
}

fn virtual_screen_origin() -> (i32, i32) {
    // SAFETY: GetSystemMetrics takes only scalar metric constants and returns
    // the virtual screen's top-left origin in physical pixels.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        )
    }
}

/// Convert physical screen coordinates into coordinates relative to the virtual
/// screen origin (`SM_XVIRTUALSCREEN`, `SM_YVIRTUALSCREEN`) as required by
/// `InjectSyntheticPointerInput`.
fn to_virtual_screen_point(
    screen_x: i32,
    screen_y: i32,
    origin_x: i32,
    origin_y: i32,
) -> Result<POINT> {
    let x = screen_x
        .checked_sub(origin_x)
        .context("virtual screen x coordinate overflowed")?;
    let y = screen_y
        .checked_sub(origin_y)
        .context("virtual screen y coordinate overflowed")?;
    Ok(POINT { x, y })
}

impl PenState {
    fn is_active(&self) -> bool {
        self.in_range || self.in_contact
    }

    /// Build the exact Win32 `POINTER_PEN_INFO` frames and resulting next state
    /// for one validated `Event::Pen` sample at verified child screen coordinates
    /// relative to `(origin_x, origin_y)`.
    #[allow(clippy::too_many_arguments)]
    fn plan(
        self,
        screen_x: i32,
        screen_y: i32,
        origin_x: i32,
        origin_y: i32,
        pressure: u16,
        tilt_x: i8,
        tilt_y: i8,
        buttons: u8,
        flags: u8,
    ) -> Result<(Vec<(POINTER_PEN_INFO, PenState)>, PenState)> {
        let location = to_virtual_screen_point(screen_x, screen_y, origin_x, origin_y)?;
        Ok(self.plan_virtual(location, pressure, tilt_x, tilt_y, buttons, flags))
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_virtual(
        self,
        location: POINT,
        pressure: u16,
        tilt_x: i8,
        tilt_y: i8,
        buttons: u8,
        flags: u8,
    ) -> (Vec<(POINTER_PEN_INFO, PenState)>, PenState) {
        // Derive pen contact strictly from PEN_BUTTON_TIP. Eraser hover or
        // nonzero hover pressure must stay hover-in-range without contact.
        let next_contact = (buttons & PEN_BUTTON_TIP) != 0;
        let next_in_range = (flags & PEN_FLAG_IN_RANGE) != 0 || next_contact;
        let mut pen_flags = PEN_FLAG_NONE;
        if buttons & PEN_BUTTON_BARREL != 0 {
            pen_flags |= PEN_FLAG_BARREL;
        }
        if flags & WIRE_PEN_FLAG_INVERTED != 0 {
            pen_flags |= PEN_FLAG_INVERTED;
        }
        if next_contact && (buttons & PEN_BUTTON_ERASER != 0 || flags & WIRE_PEN_FLAG_INVERTED != 0)
        {
            pen_flags |= PEN_FLAG_ERASER;
        }
        let mut pen_mask = PEN_MASK_TILT_X | PEN_MASK_TILT_Y;
        let win_pressure = if next_contact {
            pen_mask |= PEN_MASK_PRESSURE;
            u32::from(pressure)
        } else {
            0
        };
        let frame = |pointer_flags: POINTER_FLAGS,
                     pf: u32,
                     pm: u32,
                     pr: u32,
                     tx: i32,
                     ty: i32|
         -> POINTER_PEN_INFO {
            POINTER_PEN_INFO {
                pointerInfo: POINTER_INFO {
                    pointerType: PT_PEN,
                    pointerId: 1,
                    pointerFlags: pointer_flags,
                    ptPixelLocation: location,
                    ..Default::default()
                },
                penFlags: pf,
                penMask: pm,
                pressure: pr,
                tiltX: tx,
                tiltY: ty,
                ..Default::default()
            }
        };

        let mut steps = Vec::new();
        let final_state = match (self.in_contact, next_contact, self.in_range, next_in_range) {
            // Transition into contact (either from idle or from hover).
            (false, true, _, _) => {
                let st = PenState {
                    in_range: true,
                    in_contact: true,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(
                        POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
                        pen_flags,
                        pen_mask,
                        win_pressure,
                        i32::from(tilt_x),
                        i32::from(tilt_y),
                    ),
                    st,
                ));
                st
            }
            // Continuing drag in contact.
            (true, true, _, _) => {
                let st = PenState {
                    in_range: true,
                    in_contact: true,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(
                        POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
                        pen_flags,
                        pen_mask,
                        win_pressure,
                        i32::from(tilt_x),
                        i32::from(tilt_y),
                    ),
                    st,
                ));
                st
            }
            // Lift contact while remaining in hover range.
            (true, false, _, true) => {
                let st = PenState {
                    in_range: true,
                    in_contact: false,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(
                        POINTER_FLAG_UP | POINTER_FLAG_INRANGE,
                        pen_flags,
                        pen_mask,
                        0,
                        i32::from(tilt_x),
                        i32::from(tilt_y),
                    ),
                    st,
                ));
                st
            }
            // Lift contact and leave range cleanly (UP in range -> UPDATE out of range).
            (true, false, _, false) => {
                let hover = PenState {
                    in_range: true,
                    in_contact: false,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(
                        POINTER_FLAG_UP | POINTER_FLAG_INRANGE,
                        PEN_FLAG_NONE,
                        PEN_MASK_NONE,
                        0,
                        0,
                        0,
                    ),
                    hover,
                ));
                let idle = PenState {
                    in_range: false,
                    in_contact: false,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(POINTER_FLAG_UPDATE, PEN_FLAG_NONE, PEN_MASK_NONE, 0, 0, 0),
                    idle,
                ));
                idle
            }
            // Hover enter or hover move.
            (false, false, _, true) => {
                let st = PenState {
                    in_range: true,
                    in_contact: false,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(
                        POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE,
                        pen_flags,
                        pen_mask,
                        0,
                        i32::from(tilt_x),
                        i32::from(tilt_y),
                    ),
                    st,
                ));
                st
            }
            // Leave hover range.
            (false, false, true, false) => {
                let idle = PenState {
                    in_range: false,
                    in_contact: false,
                    last_virtual: (location.x, location.y),
                };
                steps.push((
                    frame(POINTER_FLAG_UPDATE, PEN_FLAG_NONE, PEN_MASK_NONE, 0, 0, 0),
                    idle,
                ));
                idle
            }
            // Already out of range and not in contact: nothing to inject.
            (false, false, false, false) => self,
        };
        (steps, final_state)
    }

    /// Clean lift frames at a freshly revalidated virtual-screen point so no
    /// stuck pen contact or hover state is left in the child session.
    fn release_frames_at(self, location: POINT) -> Vec<(POINTER_PEN_INFO, PenState)> {
        if !self.is_active() {
            return Vec::new();
        }
        self.plan_virtual(location, 0, 0, 0, 0, 0).0
    }

    #[cfg(test)]
    fn release_frames(self) -> Vec<(POINTER_PEN_INFO, PenState)> {
        let (x, y) = self.last_virtual;
        self.release_frames_at(POINT { x, y })
    }
}

/// Revalidate the pinned window and saved hit target before injecting any
/// synthetic pen lift/out-of-range frames. If revalidation fails, skip
/// injection so no pointer event can leak to a stale or moved target, and
/// unconditionally destroy the synthetic pointer device so Windows cleanly
/// terminates the pointer.
fn release_pen_with<C, E>(
    ctx: &mut C,
    state: PenState,
    has_device: bool,
    revalidate: impl FnOnce(&C) -> std::result::Result<POINT, E>,
    inject: impl FnOnce(&mut C, Vec<(POINTER_PEN_INFO, PenState)>) -> Result<()>,
    destroy: impl FnOnce(&mut C),
) -> Result<PenReleaseOutcome> {
    let outcome = if !state.is_active() {
        Ok(PenReleaseOutcome::Idle)
    } else {
        match revalidate(ctx) {
            Ok(location) => {
                let steps = state.release_frames_at(location);
                inject(ctx, steps).map(|()| PenReleaseOutcome::InjectedLift)
            }
            Err(_) => Ok(PenReleaseOutcome::SkippedStaleTarget),
        }
    };
    if has_device || state.is_active() {
        destroy(ctx);
    }
    outcome
}

type ApprovedWindow = Box<dyn Fn(&BoundWindow) -> bool + Send>;

/// Shares the capture's process and worker pins. Keyboard and mouse use
/// window-addressed Win32 messages; native stylus uses one lazily-created
/// child-session `PT_PEN` synthetic pointer device destroyed on release/drop.
pub struct WindowInput {
    window: BoundWindow,
    held: Vec<Held>,
    shared: SharedKeys,
    desktop_origin: Option<(i32, i32)>,
    approved: Option<ApprovedWindow>,
    // Raw `HSYNTHETICPOINTERDEVICE` stored as `usize` because `WindowInput`
    // implements `Endpoint: Send` while strictly enforcing single-thread access.
    pen_device: Option<usize>,
    pen_state: PenState,
    pen_target: Option<PenTarget>,
    pointer: Pointer,
    retired: bool,
    thread: std::thread::ThreadId,
    /// Why the last event didn't arrive or the last look failed.
    stop: Option<InputStop>,
}

/// How long a program may take to accept the keyboard. The pictures of Work's other windows wait
/// for it, so a program that is busy for longer gets the keyboard with the next request.
pub(super) const KEYBOARD_LIMIT: Duration = Duration::from_millis(100);

/// Wait until `done`, but no longer than `limit`.
pub(super) fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() && start.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl BoundWindow {
    /// Only a new controller input binding may request activation. A
    /// background video subscription must never move keyboard focus.
    pub fn activate_for_control(&self) -> Result<()> {
        self.worker.require_supervised_child()?;
        self.recheck_worker(&self.worker)?;
        if self.is_blocked() {
            // Its dialog keeps the focus. Every key and click asks for the focus again and
            // is refused while the dialog is open.
            return Ok(());
        }
        if !self.is_dialog() {
            self.require_independent()?;
        }
        let root = hwnd_of(self.handle());
        // SAFETY: this exact root belongs to the pinned child process
        // and input desktop. Windows can deny foreground transfer.
        unsafe {
            if GetForegroundWindow() != root {
                // Windows denied the child's window the foreground.
                ensure!(SetForegroundWindow(root).as_bool(), InputStop::NotInFront);
            }
        }
        // The window is in front at once, but Windows gives it the keyboard only when its
        // program handles the change. A check in this instant would always come too early.
        wait_until(KEYBOARD_LIMIT, || self.seems_to_have_keyboard());
        self.recheck_worker(&self.worker)?;
        self.check_input_target()
    }

    /// A quick look that only says when the real check is worth it.
    fn seems_to_have_keyboard(&self) -> bool {
        let root = hwnd_of(self.handle());
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a live local with `cbSize` set. Both calls only read and send no
        // messages.
        unsafe {
            GetForegroundWindow() == root
                && GetGUIThreadInfo(self.evidence.thread_id, &mut info).is_ok()
                && info.hwndActive == root
                && !info.hwndFocus.is_invalid()
        }
    }

    /// The program takes input, or its own open menu does. The first press then closes the menu.
    pub(in super::super) fn check_input_target(&self) -> Result<()> {
        if self.own_menu()?.is_some() {
            return Ok(());
        }
        self.check_keyboard_target()
    }

    pub fn private_input(&self) -> Result<WindowInput> {
        self.recheck()?;
        self.worker.require_supervised_child()?;
        Ok(WindowInput {
            window: self.clone_pinned_window()?,
            held: vec![],
            shared: SharedKeys::default(),
            desktop_origin: None,
            approved: None,
            pen_device: None,
            pen_state: PenState::default(),
            pen_target: None,
            pointer: Pointer::default(),
            retired: false,
            thread: std::thread::current().id(),
            stop: None,
        })
    }
    pub fn request_close(&self) -> Result<()> {
        self.worker.require_supervised_child()?;
        self.recheck_worker(&self.worker)?;
        self.require_independent()?;
        ensure!(!self.is_blocked(), "a dialog is open");
        // SAFETY: the freshly validated root is the only recipient. WM_CLOSE
        // allows the application to refuse or ask about unsaved changes.
        unsafe { PostMessageW(Some(hwnd_of(self.handle())), WM_CLOSE, WPARAM(0), LPARAM(0))? };
        Ok(())
    }
}

fn packed(x: i32, y: i32) -> Result<isize> {
    Ok((i16::try_from(x)? as u16 as u32 | ((i16::try_from(y)? as u16 as u32) << 16)) as isize)
}
/// The mouse as this control counts its place.
fn place_in(control: &ObservedWindow, p: &PointerObservation) -> Result<isize> {
    let is_open_list = |open: DropDown| open.is_list(Some(control));
    if p.hit.is_none() && p.focus.drop_down.is_some_and(is_open_list) {
        // An open list may hang over the program's edge. Its lines out there don't count yet, so a
        // drag that ends beside the program chooses none. This is how Windows tells it so.
        return packed(-1, -1);
    }
    let mut pt = POINT {
        x: p.screen_x,
        y: p.screen_y,
    };
    // SAFETY: this is a live local point, and the call only reads the control's place.
    ensure!(unsafe { ScreenToClient(hwnd_of(control.handle), &mut pt) }.as_bool());
    packed(pt.x, pt.y)
}
fn button(code: u16, down: bool, point: isize, mask: usize) -> Result<Message> {
    let (press, release, extra) = match code {
        1 => (WM_LBUTTONDOWN, WM_LBUTTONUP, 0),
        2 => (WM_MBUTTONDOWN, WM_MBUTTONUP, 0),
        3 => (WM_RBUTTONDOWN, WM_RBUTTONUP, 0),
        4 | 5 => (WM_XBUTTONDOWN, WM_XBUTTONUP, usize::from(code - 3) << 16),
        _ => anyhow::bail!("unsupported button"),
    };
    Ok(Message(
        if down { press } else { release },
        mask | extra,
        point,
    ))
}
fn mask(button: u16) -> usize {
    match button {
        1 => 1,
        2 => 16,
        3 => 2,
        4 => 32,
        5 => 64,
        _ => 0,
    }
}

impl WindowInput {
    /// Coordinates for the full desktop are relative to its monitor.
    pub fn for_monitor(mut self, origin: (i32, i32)) -> Self {
        self.desktop_origin = Some(origin);
        self
    }

    fn refresh_desktop(&mut self) -> Result<()> {
        if self.desktop_origin.is_some() && self.held.is_empty() && !self.pen_state.is_active() {
            ensure!(!self.retired && self.thread == std::thread::current().id());
            // SAFETY: read-only query of the current foreground HWND.
            if unsafe { GetForegroundWindow() } == hwnd_of(self.window.handle())
                && self.window.check_input_target().is_ok()
            {
                return Ok(());
            }
            self.window = self.window.worker.desktop_foreground()?;
        }
        Ok(())
    }

    /// Follow changes of focus only among approved instances. A shell window
    /// or an arbitrary program in the same child is never a substitute.
    pub fn restrict_to(mut self, approved: impl Fn(&BoundWindow) -> bool + Send + 'static) -> Self {
        self.approved = Some(Box::new(approved));
        self
    }

    fn check(&self) -> Result<()> {
        if let Some(approved) = &self.approved {
            ensure!(approved(&self.window), InputStop::NotInFront);
        }
        ensure!(!self.retired && self.thread == std::thread::current().id());
        self.window.recheck().context(InputStop::WindowChanged)?;
        self.window.worker.require_supervised_child()
    }
    /// The target is still the same control of the approved window, in the window's own thread.
    /// On the full desktop it may also be the open list of the field with the keyboard.
    fn check_target(&self, target: &ObservedWindow) -> Result<()> {
        #[cfg(test)]
        form_tests::between_the_looks();
        self.check()?;
        let within = target.root == self.window.handle()
            || self.shows_lists() && self.window.has_open_list(target)?;
        ensure!(
            within
                && target.pid == self.window.pid()
                && target.thread_id == self.window.evidence.thread_id
                && observe_window_metadata(target.handle)? == *target
        );
        Ok(())
    }
    fn post(&mut self, target: &ObservedWindow, message: Message) -> Result<()> {
        self.check_target(target)?;
        self.shared.aim(target.handle, target.thread_id);
        // SAFETY: only scalar messages to the saved process, GUI thread and
        // control. Never dispatch to NULL, broadcast, or a new focus owner.
        unsafe {
            PostMessageW(
                Some(hwnd_of(target.handle)),
                message.0,
                WPARAM(message.1),
                LPARAM(message.2),
            )?
        };
        self.shared.posted(message.0);
        Ok(())
    }
    /// The control as it is now, if it still takes input and belongs to the approved window.
    fn eligible(&self, handle: usize, drop_down: Option<DropDown>) -> Result<ObservedWindow> {
        let now = observe_window_metadata(handle)?;
        validate_mouse_window(&now, &self.window.evidence, drop_down, "held control")?;
        Ok(now)
    }
    /// The focus is at this control of the approved window. Held keys go on there and come up
    /// there. The control that had them before gets its release, so nothing stays down in it.
    /// Shift, Ctrl and Alt are held for the whole window and only move along.
    fn follow_focus(&mut self, focus: &ObservedWindow) {
        for held in &mut self.held {
            let Control::Key(code) = held.control else {
                continue;
            };
            let before = std::mem::replace(&mut held.target, focus.clone());
            if before.handle != focus.handle && Modifiers::of([code]) == Modifiers::default() {
                // It may be gone by now, and then nothing is held in it.
                let _ = release_at_changed_window(&before, held.up);
                self.shared.posted(held.up.0);
            }
        }
    }
    /// Whether this is a control and not the window itself. A program that draws everything
    /// itself, as games do, has no other control to move to, so nothing waits for it.
    fn is_within(&self, target: &ObservedWindow) -> bool {
        target.handle != self.window.handle()
    }
    fn is_held(&self, control: Control) -> bool {
        self.held.iter().any(|held| held.control == control)
    }
    fn holds_button(&self) -> bool {
        let mut held = self.held.iter();
        held.any(|held| matches!(held.control, Control::Button(_)))
    }
    fn modifiers(&self) -> Modifiers {
        Modifiers::of(self.held.iter().filter_map(|held| match held.control {
            Control::Key(code) => Some(code),
            Control::Button(_) => None,
        }))
    }
    fn held_mask(&self) -> usize {
        self.held.iter().fold(0, |bits, held| {
            bits | match held.control {
                Control::Button(n) => mask(n),
                Control::Key(0xe0 | 0xe4) => 8,
                Control::Key(0xe1 | 0xe5) => 4,
                _ => 0,
            }
        })
    }
    fn apply(
        &mut self,
        control: Control,
        down: bool,
        target: ObservedWindow,
        pressed: Message,
        up: Message,
    ) -> Result<()> {
        let found = self.held.iter().position(|h| h.control == control);
        if found.is_some() {
            ensure!(
                !down || matches!(control, Control::Key(_)),
                InputStop::Protocol
            );
        } else {
            ensure!(down, InputStop::Protocol)
        }
        self.post(&target, if down { pressed } else { up })?;
        if let Some(i) = found {
            if !down {
                self.held.remove(i);
            }
        } else {
            self.held.push(Held {
                control,
                target,
                up,
            });
        }
        Ok(())
    }
    fn checked_pointer(&self, x: u32, y: u32) -> Result<PointerObservation> {
        let (x, y) = match self.desktop_origin {
            Some(origin) => from_desktop(&self.window.evidence.client, origin, (x, y))?,
            None => (x, y),
        };
        let p = self.window.observe_checked_pointer(x, y)?;
        ensure!(p.hit.is_some(), InputStop::PointerCovered);
        Ok(p)
    }

    /// The same for the mouse. On the full desktop it may leave the program while a button is held.
    /// It then goes along right outside the program's edge with nothing under it. So only the
    /// control that has the mouse or got the press hears of it, and letting go out there doesn't
    /// press what lies at the edge. The same goes for a button that comes up because the input ends.
    fn checked_mouse(&mut self, x: u32, y: u32) -> Result<PointerObservation> {
        let seen = self.checked_pointer(x, y);
        let beside = seen.as_ref().is_err_and(is_beside);
        let Some(origin) = self
            .desktop_origin
            .filter(|_| beside && self.holds_button())
        else {
            return seen;
        };
        let client = self.window.evidence.client.clone();
        let (screen_x, screen_y) = beside_edge(&client, origin, (x, y))?;
        let mut focus = self.window.observe_checked_focus()?;
        // An open list may hang over the edge there. It counts as in the way, because this isn't
        // the line that the person points at.
        let at = POINT {
            x: screen_x,
            y: screen_y,
        };
        let _ = dropdown::observe_hit(at, &mut focus, &self.window.evidence);
        let p = PointerObservation {
            focus,
            client,
            screen_x,
            screen_y,
            hit: None,
        };
        for held in &mut self.held {
            // A control that is gone has nothing to come up in.
            if let (Control::Button(_), Ok(place)) = (held.control, place_in(&held.target, &p)) {
                held.up.2 = place;
            }
        }
        Ok(p)
    }

    /// Where the pen goes. Windows itself takes it to whatever is there, so on the full desktop a
    /// pen in contact stays where it left the program.
    fn pen_point(&self, x: u32, y: u32) -> (u32, u32) {
        let draws = self.desktop_origin.is_some() && self.pen_state.in_contact;
        let last = self.pen_target.as_ref().filter(|_| draws);
        let left = |_: &&PenTarget| {
            let seen = self.checked_pointer(x, y);
            seen.as_ref().is_err_and(is_beside)
        };
        last.filter(left).map_or((x, y), |last| (last.x, last.y))
    }

    /// Only the full desktop shows the open list of a drop-down field. The picture of a window
    /// lacks it, and whoever points there means what the picture shows.
    fn shows_lists(&self) -> bool {
        self.desktop_origin.is_some()
    }

    /// The person points at an open list that they see.
    fn is_on_list(&self, p: &PointerObservation) -> bool {
        let open = p.focus.drop_down.filter(|_| self.shows_lists());
        open.is_some_and(|open| open.is_list(p.hit.as_ref()))
    }

    /// The open list that keeps the mouse from what the person means.
    fn list_in_the_way(&self, p: &PointerObservation) -> Option<DropDown> {
        p.focus.drop_down.filter(|_| !self.is_on_list(p))
    }

    /// The control that gets the mouse at this point: as Windows does it, the one that captured
    /// it, else the one under it. A button comes up at the control that got its press.
    ///
    /// Beside an open list a press first closes the list, and on its field that is all it does.
    /// A move means nothing there: it would choose something that nobody sees.
    fn point(
        &mut self,
        x: u32,
        y: u32,
        mouse: Mouse,
    ) -> Result<Option<(ObservedWindow, isize, isize)>> {
        let mut p = self.checked_mouse(x, y)?;
        let holds = matches!(mouse, Mouse::Presses) || self.holds_button();
        if holds && self.is_on_list(&p) {
            self.pointer.bring(p.screen_x, p.screen_y);
        }
        if let Some(open) = self.list_in_the_way(&p) {
            match mouse {
                Mouse::Moves => return Ok(None),
                Mouse::Presses | Mouse::Turns => {
                    open.close()?;
                    if open.is_field(p.hit.as_ref()) {
                        return Ok(None);
                    }
                    p = self.checked_mouse(x, y)?;
                    ensure!(p.focus.drop_down.is_none(), InputStop::PointerCovered);
                }
                Mouse::ComesUp(_) => p.focus.capture = None,
            }
        }
        let drop_down = p.focus.drop_down;
        let pressed = |held: &Held| self.eligible(held.target.handle, drop_down);
        let mut held = self.held.iter();
        // Only without a capture: the control that got the press may be gone by now.
        let hit = match (&p.focus.capture, mouse) {
            (Some(capture), _) => Some(capture.clone()),
            (None, Mouse::ComesUp(code)) => held
                .find(|held| held.control == Control::Button(code))
                .map(pressed)
                .transpose()?
                .or_else(|| p.hit.clone()),
            // A busy program may not have read the press yet. Its control has to learn that the
            // mouse has left, or it takes letting go out there for a click.
            (None, Mouse::Moves) if p.hit.is_none() => held
                .rfind(|held| matches!(held.control, Control::Button(_)))
                .and_then(|held| pressed(held).ok()),
            (None, _) => p.hit.clone(),
        };
        // Beside the program nobody may be left who wants to hear of it.
        let Some(hit) = hit else {
            return Ok(None);
        };
        let place = place_in(&hit, &p)?;
        Ok(Some((hit, place, packed(p.screen_x, p.screen_y)?)))
    }

    fn inject_pen_steps(&mut self, steps: Vec<(POINTER_PEN_INFO, PenState)>) -> Result<()> {
        if steps.is_empty() {
            return Ok(());
        }
        ensure!(self.thread == std::thread::current().id());
        let raw = match self.pen_device {
            Some(raw) => raw,
            None => {
                // SAFETY: called on the child worker thread; the returned
                // handle is stored and destroyed in release()/Drop.
                let device = unsafe {
                    CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_NONE)
                        .context("native PT_PEN device unavailable")?
                };
                let raw = device.0 as usize;
                self.pen_device = Some(raw);
                raw
            }
        };
        let device = HSYNTHETICPOINTERDEVICE(raw as *mut _);
        for (pen, next_state) in steps {
            let frame = [POINTER_TYPE_INFO {
                r#type: PT_PEN,
                Anonymous: POINTER_TYPE_INFO_0 { penInfo: pen },
            }];
            // SAFETY: `device` is owned by this thread-pinned `WindowInput` and
            // `frame` is initialized as a single `PT_PEN` entry.
            unsafe {
                InjectSyntheticPointerInput(device, &frame)
                    .context("native PT_PEN injection failed")?;
            }
            self.pen_state = next_state;
        }
        Ok(())
    }

    fn destroy_pen_device(&mut self) {
        if let Some(raw) = self.pen_device.take() {
            // SAFETY: this `WindowInput` uniquely owns the detached handle.
            unsafe {
                DestroySyntheticPointerDevice(HSYNTHETICPOINTERDEVICE(raw as *mut _));
            }
        }
        self.pen_state = PenState::default();
        self.pen_target = None;
    }

    fn revalidate_pen_release_target(&self) -> Result<POINT> {
        self.check()?;
        let saved = self.pen_target.as_ref().context("missing pen target")?;
        let fresh = self.checked_pointer(saved.x, saved.y)?;
        let hit = fresh.hit.context(InputStop::PointerCovered)?;
        ensure!(
            hit == saved.hit
                && hit.pid == self.window.pid()
                && hit.root == self.window.handle()
                && hit.thread_id == self.window.evidence.thread_id
                && observe_window_metadata(hit.handle)? == saved.hit,
            "pen release target changed"
        );
        let (origin_x, origin_y) = virtual_screen_origin();
        to_virtual_screen_point(fresh.screen_x, fresh.screen_y, origin_x, origin_y)
    }

    fn release_pen_device(&mut self) -> Result<PenReleaseOutcome> {
        ensure!(self.thread == std::thread::current().id());
        let state = self.pen_state;
        let has_device = self.pen_device.is_some();
        release_pen_with(
            self,
            state,
            has_device,
            |input| input.revalidate_pen_release_target(),
            |input, steps| input.inject_pen_steps(steps),
            |input| input.destroy_pen_device(),
        )
    }

    /// What the pen meets at this point. Windows itself takes it to whatever is there, also to a
    /// list that nobody sees, so such a list is closed first.
    fn pen_place(&self, x: u32, y: u32) -> Result<PointerObservation> {
        let p = self.checked_pointer(x, y)?;
        let Some(open) = p.focus.drop_down.filter(|_| !self.shows_lists()) else {
            return Ok(p);
        };
        open.close()?;
        let p = self.checked_pointer(x, y)?;
        ensure!(p.focus.drop_down.is_none(), InputStop::PointerCovered);
        Ok(p)
    }

    #[allow(clippy::too_many_arguments)]
    fn pen(
        &mut self,
        x: u32,
        y: u32,
        pressure: u16,
        tilt_x: i8,
        tilt_y: i8,
        buttons: u8,
        flags: u8,
    ) -> Result<()> {
        self.check()?;
        let p = self.pen_place(x, y)?;
        let hit = p.hit.context(InputStop::PointerCovered)?;
        let (origin_x, origin_y) = virtual_screen_origin();
        let (steps, _) = self.pen_state.plan(
            p.screen_x, p.screen_y, origin_x, origin_y, pressure, tilt_x, tilt_y, buttons, flags,
        )?;
        if steps.is_empty() {
            return Ok(());
        }
        self.check()?;
        self.pen_target = Some(PenTarget { x, y, hit });
        let result = self.inject_pen_steps(steps);
        if result.is_err() || !self.pen_state.is_active() {
            self.destroy_pen_device();
        }
        result
    }
    pub fn wheel(&mut self, x: u32, y: u32, delta: i16, horizontal: bool) -> Result<()> {
        self.refresh_desktop()?;
        self.check()?;
        ensure!(delta != 0);
        let Some((target, _, point)) = self.point(x, y, Mouse::Turns)? else {
            return Ok(());
        };
        self.post(
            &target,
            Message(
                if horizontal {
                    WM_MOUSEHWHEEL
                } else {
                    WM_MOUSEWHEEL
                },
                self.held_mask() | ((delta as u16 as usize) << 16),
                point,
            ),
        )
    }
    pub fn send(&mut self, event: Event) -> Result<()> {
        let sent = self.send_checked(event);
        if let Err(error) = &sent {
            if self.only_roams(event, error) {
                return Ok(());
            }
            self.stop = Some(stop_of(error).unwrap_or(InputStop::NotDelivered));
            // The key that it was shown for may never have arrived.
            self.shared.let_go();
        }
        sent
    }
    /// A mere move on the full desktop that reached nobody. While nothing is held it may fail for
    /// any reason, also in the moment in which the program in front changes. While something is
    /// held the pointer may only be beside the program.
    fn only_roams(&self, event: Event, error: &anyhow::Error) -> bool {
        matches!(event, Event::Move { .. })
            && self.desktop_origin.is_some()
            && !self.retired
            && !self.pen_state.is_active()
            && (self.held.is_empty() || is_beside(error))
    }
    fn send_checked(&mut self, event: Event) -> Result<()> {
        if !matches!(event, Event::Release) {
            self.refresh_desktop()?;
        }
        self.check()?;
        event
            .validate()
            .map_err(|_| anyhow::anyhow!("invalid input"))?;
        match event {
            Event::Key { code, down } => {
                let control = Control::Key(code);
                let repeat = self.is_held(control);
                // The press may have been lost on the way, and then nothing is held here.
                if self.shared.swallows(control, down, repeat) || !down && !repeat {
                    return Ok(());
                }
                if down && !repeat {
                    self.shared.wait_until_moved();
                }
                let target = self
                    .window
                    .observe_checked_focus()?
                    .focus
                    .context("missing focus")?;
                let thread = target.thread_id;
                let before = self.modifiers();
                let now = before.after(code, down);
                let up = key(code, false, true, before.after(code, false), thread)?;
                let pressed = key(code, true, repeat, now, thread)?;
                self.check_target(&target)?;
                self.follow_focus(&target);
                if !self.shared.show(target.handle, thread, now) {
                    self.shared.mute(control);
                    return Ok(());
                }
                let within = self.is_within(&target);
                self.apply(control, down, target, pressed, up)?;
                if within && down && (matches!(code, TAB | ENTER | KEYPAD_ENTER) || now.alt()) {
                    self.shared.may_move();
                }
                Ok(())
            }
            Event::Move { x, y } => {
                // A control can go between the two looks at it, as a list closes with the click on a
                // line. The pointer then moves over what is there now.
                let mut moved = Ok(());
                for _ in 0..LOOKS {
                    let Some((target, point, _)) = self.point(x, y, Mouse::Moves)? else {
                        return Ok(());
                    };
                    moved = self.post(&target, Message(WM_MOUSEMOVE, self.held_mask(), point));
                    if moved.is_ok() {
                        break;
                    }
                }
                moved
            }
            Event::Button {
                x,
                y,
                button: code,
                down,
            } => {
                let control = Control::Button(code);
                let held = self.is_held(control);
                if self.shared.swallows(control, down, held) || !down && !held {
                    return Ok(());
                }
                let mouse = if down {
                    self.shared.wait_until_moved();
                    Mouse::Presses
                } else {
                    Mouse::ComesUp(code)
                };
                let Some((target, point, _)) = self.point(x, y, mouse)? else {
                    return Ok(());
                };
                let held = self.held_mask();
                let within = self.is_within(&target);
                self.apply(
                    control,
                    down,
                    target,
                    button(code, true, point, held | mask(code))?,
                    button(code, false, point, held & !mask(code))?,
                )?;
                if within {
                    self.shared.may_move();
                }
                if self.pointer.is_away() && !self.holds_button() {
                    // Until the list has read that the button is up, it still looks for the pointer.
                    self.shared.wait_until_moved();
                    self.pointer.returns();
                }
                Ok(())
            }
            Event::Wheel { x, y, dx, dy } => {
                if dy != 0 {
                    self.wheel(x, y, dy, false)?;
                }
                if dx != 0 {
                    self.wheel(x, y, dx, true)?;
                }
                Ok(())
            }
            Event::Pen {
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                buttons,
                flags,
            } => {
                let (x, y) = self.pen_point(x, y);
                self.pen(x, y, pressure, tilt_x, tilt_y, buttons, flags)
            }
            Event::Release => self.release(),
        }
    }
    /// Whether the approved window still takes what is held. Held keys follow its focus.
    pub fn current(&mut self) -> bool {
        if self.held.is_empty() && !self.pen_state.is_active() {
            return true;
        }
        let focus = match self.window.observe_checked_focus() {
            Ok(FocusObservation {
                focus: Some(focus), ..
            }) => focus,
            seen => {
                let stop = seen.err().and_then(|error| stop_of(&error));
                self.stop = Some(stop.unwrap_or(InputStop::NoKeyboardFocus));
                return false;
            }
        };
        self.follow_focus(&focus);
        true
    }
    /// Release everything at the exact windows that got it. `Ok` means that nothing is held
    /// any more, also if such a window was closed or resized in the meantime.
    pub fn release(&mut self) -> Result<()> {
        let released = self.release_held();
        self.retired = true;
        released
    }

    fn release_held(&mut self) -> Result<()> {
        let pen_result = if self.pen_device.is_some() || self.pen_state.is_active() {
            self.release_pen_device()
        } else {
            self.pen_state = PenState::default();
            self.pen_target = None;
            Ok(PenReleaseOutcome::Idle)
        };
        // First of all, and also if the window is gone or anything below fails.
        self.shared.let_go();
        self.shared.unmute_all();
        let held = std::mem::take(&mut self.held);
        let mut keys: Vec<u16> = held.iter().map(Held::virtual_key).collect();
        let mut window_changed = false;
        if matches!(pen_result, Ok(PenReleaseOutcome::SkippedStaleTarget)) {
            window_changed = true;
            // Windows turns pen contact into mouse buttons for most programs.
            keys.extend([VK_LBUTTON.0, VK_RBUTTON.0]);
        }
        let held_result = release_all(held, |target, up| {
            if self.post(target, up).is_ok() {
                return Ok(());
            }
            window_changed = true;
            ensure!(self.thread == std::thread::current().id());
            self.window.worker.require_supervised_child()?;
            release_at_changed_window(target, up)
        });
        self.pointer.returns();
        pen_result?;
        held_result?;
        if window_changed {
            wait_until_up(&keys, KEY_STATE_LIMIT, |key| {
                // SAFETY: reads the state of one key and takes only its number.
                unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
            })?;
            // Without the live input desktop every key reads as up.
            self.window.worker.require_supervised_child()?;
        }
        Ok(())
    }
}

/// The fixed reason in an error. Its text never leaves the worker.
pub fn stop_of(error: &anyhow::Error) -> Option<InputStop> {
    error.downcast_ref::<InputStop>().copied()
}

/// The pointer isn't over the window, and nothing else is wrong.
fn is_beside(error: &anyhow::Error) -> bool {
    stop_of(error).is_some_and(InputStop::is_beside)
}

/// How long Windows may take to show that nothing is held any more. A busy PC needs a while, and
/// Work ends without that proof. Shorter than the 2 seconds the host waits for the answer.
const KEY_STATE_LIMIT: Duration = Duration::from_secs(1);

fn wait_until_up(
    keys: &[u16],
    limit: Duration,
    mut is_down: impl FnMut(u16) -> bool,
) -> Result<()> {
    let start = Instant::now();
    while keys.iter().any(|&key| is_down(key)) {
        ensure!(start.elapsed() < limit, "workstation input is still held");
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

/// Release a control at a window that was closed, moved, resized or hidden after it got the
/// press. A press is a message to this one window, so it ends with the window. No other
/// window ever gets the release.
fn release_at_changed_window(target: &ObservedWindow, up: Message) -> Result<()> {
    if !window_exists(target)? {
        return Ok(());
    }
    // SAFETY: only scalar messages, to the exact window and thread checked above.
    let posted = unsafe {
        PostMessageW(
            Some(hwnd_of(target.handle)),
            up.0,
            WPARAM(up.1),
            LPARAM(up.2),
        )
    };
    // It can close between the check and the message.
    if posted.is_err() && window_exists(target)? {
        posted?;
    }
    Ok(())
}

/// Whether the window that got the press still exists. Its process stays pinned, so nobody
/// else can have its process ID. A handle that now names another window proves nothing.
fn window_exists(target: &ObservedWindow) -> Result<bool> {
    let window = hwnd_of(target.handle);
    let mut pid = 0;
    // SAFETY: fills one local and reads only the window's owner. A closed window returns 0.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    if thread == 0 {
        // SAFETY: takes the handle by value and only looks it up.
        let exists = unsafe { IsWindow(Some(window)) }.as_bool();
        ensure!(!exists, "workstation input window owner is unavailable");
        return Ok(false);
    }
    ensure!(
        (thread, pid) == (target.thread_id, target.pid),
        "workstation input window was replaced"
    );
    Ok(true)
}

/// Loss of focus alone is safe. Loss of the worker or child identity forbids every
/// release, and no release ever goes to a replacement target.
fn release_all(
    mut held: Vec<Held>,
    mut post: impl FnMut(&ObservedWindow, Message) -> Result<()>,
) -> Result<()> {
    let mut result = Ok(());
    while let Some(h) = held.pop() {
        if let Err(e) = post(&h.target, h.up) {
            result = Err(e)
        }
    }
    result
}

impl Drop for WindowInput {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
impl Endpoint for WindowInput {
    fn recheck_input(&mut self) -> Result<bool, ProviderError> {
        if let Err(error) = self.refresh_desktop().and_then(|()| self.check()) {
            self.stop = Some(stop_of(&error).unwrap_or(InputStop::NotInFront));
            return Ok(false);
        }
        Ok(self.current())
    }
    fn stopped_by(&self) -> Option<InputStop> {
        self.stop
    }
    fn deliver(&mut self, event: Event) -> Result<bool, ProviderError> {
        if self.send(event).is_ok() {
            return Ok(true);
        }
        if self.menu_open()? {
            // It opened just now. The caller asks for it again.
            return Ok(false);
        }
        self.release().map_err(|_| ProviderError::Unavailable)?;
        Ok(false)
    }
    fn menu_open(&mut self) -> Result<bool, ProviderError> {
        if menu::foreground_menu().is_none() {
            return Ok(false);
        }
        // On the full desktop another window may be in front by now. Without one that takes
        // input the caller's own checks refuse.
        let _ = self.refresh_desktop();
        if self.check().is_err() || !self.window.own_menu().is_ok_and(|menu| menu.is_some()) {
            return Ok(false);
        }
        self.release_held()
            .map_err(|_| ProviderError::Unavailable)?;
        Ok(true)
    }
    fn close_menu(&mut self) -> Result<(), ProviderError> {
        // A menu that is still open after this swallows the next press as well.
        let _ = self.check().and_then(|()| self.window.close_own_menu());
        Ok(())
    }
    fn release_pen(&mut self) -> Result<bool, ProviderError> {
        match self.release_pen_device() {
            Ok(PenReleaseOutcome::InjectedLift | PenReleaseOutcome::Idle) => Ok(true),
            Ok(PenReleaseOutcome::SkippedStaleTarget) => Ok(self.check().is_ok()),
            Err(_) => Err(ProviderError::Unavailable),
        }
    }
    fn close(mut self: Box<Self>) -> Result<(), ProviderError> {
        self.release().map_err(|_| ProviderError::Unavailable)
    }
}

#[cfg(test)]
mod form_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::Pointer::POINTER_FLAG_NONE;

    #[test]
    fn a_window_that_comes_to_the_front_gets_a_moment_to_take_the_keyboard() {
        // The program handles the change a little later.
        let mut looks = 0;
        wait_until(Duration::from_secs(10), || {
            looks += 1;
            looks == 4
        });
        assert_eq!(looks, 4);

        // It had the keyboard already.
        let mut looks = 0;
        wait_until(Duration::from_secs(10), || {
            looks += 1;
            true
        });
        assert_eq!(looks, 1);

        // It hangs, and the pictures of the other windows wait no longer than this.
        let began = Instant::now();
        wait_until(Duration::from_millis(20), || false);
        assert!(began.elapsed() >= Duration::from_millis(20));
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn release_attempts_every_original_recipient_even_after_focus_changes() {
        let target = ObservedWindow {
            handle: 21,
            root: 20,
            pid: 8,
            thread_id: 17,
            enabled: true,
            visible: true,
            iconic: false,
            style: 0,
            ex_style: 0,
            cloaked: 0,
        };
        let items = vec![
            Held {
                control: Control::Key(4),
                target: target.clone(),
                up: key(4, false, true, Modifiers::default(), 0).unwrap(),
            },
            Held {
                control: Control::Button(1),
                target: ObservedWindow {
                    handle: 22,
                    ..target.clone()
                },
                up: button(1, false, 0, 0).unwrap(),
            },
        ];
        let mut attempts = vec![];
        let result = release_all(items, |pin, msg| {
            attempts.push((pin.handle, msg.0));
            ensure!(pin == &target, "window changed");
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(attempts, [(22, WM_LBUTTONUP), (21, WM_KEYUP)]);
    }
    /// A hidden window of this test, never shown or activated.
    struct TestWindow(windows::Win32::Foundation::HWND);
    impl TestWindow {
        fn new() -> Self {
            // SAFETY: a static control without a parent, owned by this thread.
            Self(unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    windows::core::w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    8,
                    8,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap()
            })
        }

        fn target(&self) -> ObservedWindow {
            let handle = self.0.0 as usize;
            ObservedWindow {
                handle,
                root: handle,
                pid: std::process::id(),
                // SAFETY: no inputs or resource ownership.
                thread_id: unsafe { windows::Win32::System::Threading::GetCurrentThreadId() },
                enabled: true,
                visible: false,
                iconic: false,
                style: WS_POPUP.0,
                ex_style: WS_EX_NOACTIVATE.0,
                cloaked: 0,
            }
        }

        /// The key messages waiting for this window.
        fn keys(&self) -> Vec<(u32, usize)> {
            let mut keys = vec![];
            let mut message = MSG::default();
            // SAFETY: reads this thread's own queue into a live local.
            while unsafe {
                PeekMessageW(
                    &mut message,
                    Some(self.0),
                    WM_KEYFIRST,
                    WM_KEYLAST,
                    PM_REMOVE,
                )
            }
            .as_bool()
            {
                keys.push((message.message, message.wParam.0));
            }
            keys
        }
    }
    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: this test owns the window on the creating thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    #[test]
    fn a_resized_window_still_gets_its_release_and_a_closed_one_needs_none() {
        let (window, other) = (TestWindow::new(), TestWindow::new());
        let target = window.target();
        let up = key(4, false, true, Modifiers::default(), 0).unwrap();

        // SAFETY: this test owns the window on the creating thread.
        unsafe {
            SetWindowPos(
                window.0,
                None,
                5,
                5,
                300,
                200,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .unwrap();
        release_at_changed_window(&target, up).unwrap();
        assert_eq!(window.keys(), [(WM_KEYUP, up.1)]);

        // Another owner behind the same handle is never taken for this window.
        for replaced in [
            ObservedWindow {
                pid: target.pid + 1,
                ..target.clone()
            },
            ObservedWindow {
                thread_id: target.thread_id + 1,
                ..target.clone()
            },
        ] {
            assert!(release_at_changed_window(&replaced, up).is_err());
        }
        assert!(window.keys().is_empty());

        drop(window);
        release_at_changed_window(&target, up).unwrap();
        assert!(other.keys().is_empty(), "no other window gets the key");
    }

    #[test]
    fn a_release_counts_only_once_windows_shows_every_key_up() {
        let held = Held {
            control: Control::Button(4),
            target: TestWindow::new().target(),
            up: button(4, false, 0, 0).unwrap(),
        };
        assert_eq!(held.virtual_key(), VK_XBUTTON1.0);
        let held = Held {
            // Enter, the same in every keyboard layout.
            control: Control::Key(0x28),
            up: key(0x28, false, true, Modifiers::default(), 0).unwrap(),
            ..held
        };
        assert_eq!(held.virtual_key(), 0x0d);

        let mut asked = 0;
        wait_until_up(&[1, 2], Duration::from_secs(5), |key| {
            asked += 1;
            key == 2 && asked < 6
        })
        .unwrap();
        assert!(asked >= 6);
        assert!(wait_until_up(&[1, 2], Duration::from_millis(10), |key| key == 2).is_err());

        // A busy PC shows it late. That ends nothing.
        let start = Instant::now();
        wait_until_up(&[1], KEY_STATE_LIMIT, |_| {
            start.elapsed() < Duration::from_millis(300)
        })
        .unwrap();
    }

    #[test]
    fn child_messages_preserve_signed_coordinates_and_button_release() {
        assert_eq!(packed(-1, -2).unwrap() as u32, 0xfffe_ffff);
        assert!(packed(32768, 0).is_err());
        assert_eq!(button(4, false, 0, 0).unwrap().0, WM_XBUTTONUP);
        assert_eq!(button(5, false, 0, 0).unwrap().1, 2 << 16);
        assert!(button(6, true, 0, 0).is_err());
        assert_eq!(
            key(4, false, true, Modifiers::default(), 0).unwrap().2 as u32,
            0xc01e0001
        );
        assert!(key(256, true, false, Modifiers::default(), 0).is_err());
    }

    #[test]
    fn pen_state_machine_transitions_hover_down_drag_barrel_eraser_up_exit_and_release_lift() {
        // Idle receiving out-of-range produces no frames.
        let state = PenState::default();
        let (steps, state) = state.plan(100, 200, 0, 0, 0, 0, 0, 0, 0).unwrap();
        assert!(steps.is_empty());
        assert!(!state.is_active());

        // 1. Hover enter with tilt.
        let (steps, state) = state
            .plan(120, 240, 0, 0, 0, 15, -20, 0, PEN_FLAG_IN_RANGE)
            .unwrap();
        assert_eq!(steps.len(), 1);
        let hover = steps[0].0;
        assert_eq!(hover.pointerInfo.pointerType, PT_PEN);
        assert_eq!(hover.pointerInfo.pointerId, 1);
        assert_eq!(hover.pointerInfo.ptPixelLocation.x, 120);
        assert_eq!(hover.pointerInfo.ptPixelLocation.y, 240);
        assert_eq!(
            hover.pointerInfo.pointerFlags,
            POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE
        );
        assert_eq!(hover.penFlags, PEN_FLAG_NONE);
        assert_eq!(hover.penMask, PEN_MASK_TILT_X | PEN_MASK_TILT_Y);
        assert_eq!(hover.pressure, 0);
        assert_eq!((hover.tiltX, hover.tiltY), (15, -20));
        assert!(state.in_range && !state.in_contact);

        // 2. Tip down with pressure + tilt.
        let (steps, state) = state
            .plan(
                125,
                245,
                0,
                0,
                512,
                10,
                -12,
                PEN_BUTTON_TIP,
                PEN_FLAG_IN_RANGE,
            )
            .unwrap();
        assert_eq!(steps.len(), 1);
        let down = steps[0].0;
        assert_eq!(
            down.pointerInfo.pointerFlags,
            POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT
        );
        assert_eq!(down.penFlags, PEN_FLAG_NONE);
        assert_eq!(
            down.penMask,
            PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y
        );
        assert_eq!(down.pressure, 512);
        assert_eq!((down.tiltX, down.tiltY), (10, -12));
        assert!(state.in_range && state.in_contact);

        // 3. Drag with barrel button held.
        let (steps, state) = state
            .plan(
                140,
                260,
                0,
                0,
                900,
                -5,
                30,
                PEN_BUTTON_TIP | PEN_BUTTON_BARREL,
                PEN_FLAG_IN_RANGE,
            )
            .unwrap();
        assert_eq!(steps.len(), 1);
        let drag = steps[0].0;
        assert_eq!(
            drag.pointerInfo.pointerFlags,
            POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT
        );
        assert_eq!(drag.penFlags, PEN_FLAG_BARREL);
        assert_eq!(drag.pressure, 900);
        assert_eq!((drag.tiltX, drag.tiltY), (-5, 30));

        // 4. Lift to hover (still in range, inverted eraser end).
        let (steps, state) = state
            .plan(
                142,
                262,
                0,
                0,
                0,
                0,
                0,
                0,
                PEN_FLAG_IN_RANGE | WIRE_PEN_FLAG_INVERTED,
            )
            .unwrap();
        assert_eq!(steps.len(), 1);
        let up = steps[0].0;
        assert_eq!(
            up.pointerInfo.pointerFlags,
            POINTER_FLAG_UP | POINTER_FLAG_INRANGE
        );
        assert_eq!(up.penFlags, PEN_FLAG_INVERTED);
        assert_eq!(up.pressure, 0);
        assert!(state.in_range && !state.in_contact);

        // 5. Eraser down (inverted + eraser button + tip contact).
        let (steps, state) = state
            .plan(
                145,
                265,
                0,
                0,
                700,
                4,
                8,
                PEN_BUTTON_TIP | PEN_BUTTON_ERASER,
                PEN_FLAG_IN_RANGE | WIRE_PEN_FLAG_INVERTED,
            )
            .unwrap();
        assert_eq!(steps.len(), 1);
        let erase = steps[0].0;
        assert_eq!(
            erase.pointerInfo.pointerFlags,
            POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT
        );
        assert_eq!(erase.penFlags, PEN_FLAG_INVERTED | PEN_FLAG_ERASER);
        assert_eq!(erase.pressure, 700);
        assert!(state.in_contact);

        // 6. Release lift while in contact emits UP in range -> UPDATE out of range.
        let lift = state.release_frames();
        assert_eq!(lift.len(), 2);
        assert_eq!(
            lift[0].0.pointerInfo.pointerFlags,
            POINTER_FLAG_UP | POINTER_FLAG_INRANGE
        );
        assert_eq!(lift[0].0.pointerInfo.ptPixelLocation.x, 145);
        assert_eq!(lift[0].0.pointerInfo.ptPixelLocation.y, 265);
        assert_eq!(lift[1].0.pointerInfo.pointerFlags, POINTER_FLAG_UPDATE);
        assert!(!lift[1].1.is_active());

        // 7. Hover exit (in range -> out of range) emits single out-of-range UPDATE.
        let (_, hovering) = PenState::default()
            .plan(50, 60, 0, 0, 0, 0, 0, 0, PEN_FLAG_IN_RANGE)
            .unwrap();
        let (exit, idle) = hovering.plan(50, 60, 0, 0, 0, 0, 0, 0, 0).unwrap();
        assert_eq!(exit.len(), 1);
        assert_eq!(exit[0].0.pointerInfo.pointerFlags, POINTER_FLAG_UPDATE);
        assert!(!idle.is_active());

        // Release while hovering emits single out-of-range UPDATE; release while idle emits none.
        let hover_lift = hovering.release_frames();
        assert_eq!(hover_lift.len(), 1);
        assert_eq!(
            hover_lift[0].0.pointerInfo.pointerFlags,
            POINTER_FLAG_UPDATE
        );
        assert!(idle.release_frames().is_empty());
    }

    #[test]
    fn eraser_hover_and_hover_pressure_never_generate_pen_contact() {
        // Eraser button held while hovering (no PEN_BUTTON_TIP), even with nonzero hover pressure.
        let (steps, state) = PenState::default()
            .plan(
                320,
                180,
                0,
                0,
                256,
                5,
                -5,
                PEN_BUTTON_ERASER,
                PEN_FLAG_IN_RANGE | WIRE_PEN_FLAG_INVERTED,
            )
            .unwrap();
        assert_eq!(steps.len(), 1);
        let hover = steps[0].0;
        assert_eq!(
            hover.pointerInfo.pointerFlags,
            POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE
        );
        assert_eq!(
            hover.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT,
            POINTER_FLAG_NONE
        );
        assert_eq!(
            hover.pointerInfo.pointerFlags & POINTER_FLAG_DOWN,
            POINTER_FLAG_NONE
        );
        assert_eq!(hover.penFlags, PEN_FLAG_INVERTED);
        assert_eq!(hover.penMask, PEN_MASK_TILT_X | PEN_MASK_TILT_Y);
        assert_eq!(hover.pressure, 0);
        assert!(state.in_range && !state.in_contact);

        // Nonzero hover pressure without PEN_BUTTON_TIP also stays hover-only.
        let (steps, state) = state
            .plan(330, 190, 0, 0, 512, 0, 0, 0, PEN_FLAG_IN_RANGE)
            .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(
            steps[0].0.pointerInfo.pointerFlags,
            POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE
        );
        assert_eq!(steps[0].0.pressure, 0);
        assert!(state.in_range && !state.in_contact);

        // Out-of-range eraser button without PEN_BUTTON_TIP and without IN_RANGE exits hover cleanly.
        let (steps, idle) = state
            .plan(330, 190, 0, 0, 512, 0, 0, PEN_BUTTON_ERASER, 0)
            .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].0.pointerInfo.pointerFlags, POINTER_FLAG_UPDATE);
        assert!(!idle.is_active());
    }

    #[test]
    fn virtual_screen_origin_conversion_handles_negative_and_positive_origins() {
        // Secondary monitor to the left/above primary -> negative virtual screen origin.
        let pt = to_virtual_screen_point(-1800, -900, -1920, -1080).unwrap();
        assert_eq!((pt.x, pt.y), (120, 180));

        // Primary monitor point when virtual screen starts at (-1920, -1080).
        let pt = to_virtual_screen_point(100, 200, -1920, -1080).unwrap();
        assert_eq!((pt.x, pt.y), (2020, 1280));

        // Positive origin offset.
        let pt = to_virtual_screen_point(500, 400, 100, 50).unwrap();
        assert_eq!((pt.x, pt.y), (400, 350));

        // Overflow fails closed.
        assert!(to_virtual_screen_point(i32::MAX, 0, -1, 0).is_err());
        assert!(to_virtual_screen_point(0, i32::MIN, 0, 1).is_err());

        // Plan embeds virtual-screen-relative coordinates in POINTER_INFO.ptPixelLocation.
        let (steps, state) = PenState::default()
            .plan(
                -1500,
                -200,
                -1920,
                -1080,
                600,
                0,
                0,
                PEN_BUTTON_TIP,
                PEN_FLAG_IN_RANGE,
            )
            .unwrap();
        assert_eq!(steps[0].0.pointerInfo.ptPixelLocation.x, 420);
        assert_eq!(steps[0].0.pointerInfo.ptPixelLocation.y, 880);
        assert_eq!(state.last_virtual, (420, 880));
    }

    #[test]
    fn pen_release_skips_injection_on_target_change_and_unconditionally_destroys_device() {
        let (_, active_contact) = PenState::default()
            .plan(120, 240, 0, 0, 512, 0, 0, PEN_BUTTON_TIP, PEN_FLAG_IN_RANGE)
            .unwrap();

        struct FakeCtx {
            injected: Vec<POINTER_PEN_INFO>,
            destroyed: usize,
        }

        // 1. Valid target revalidation injects lift frames at fresh virtual coordinates and destroys device.
        let mut ctx = FakeCtx {
            injected: Vec::new(),
            destroyed: 0,
        };
        let outcome = release_pen_with(
            &mut ctx,
            active_contact,
            true,
            |_| Ok::<_, ()>(POINT { x: 2040, y: 1320 }),
            |c, steps| {
                c.injected.extend(steps.into_iter().map(|(info, _)| info));
                Ok(())
            },
            |c| c.destroyed += 1,
        )
        .unwrap();
        assert_eq!(outcome, PenReleaseOutcome::InjectedLift);
        assert_eq!(ctx.injected.len(), 2);
        assert_eq!(ctx.injected[0].pointerInfo.ptPixelLocation.x, 2040);
        assert_eq!(ctx.injected[0].pointerInfo.ptPixelLocation.y, 1320);
        assert_eq!(ctx.destroyed, 1);

        // 2. Target moved / focus changed -> ZERO frames injected, device unconditionally destroyed!
        let mut stale = FakeCtx {
            injected: Vec::new(),
            destroyed: 0,
        };
        let outcome = release_pen_with(
            &mut stale,
            active_contact,
            true,
            |_| Err("window moved or focus changed"),
            |c, steps| {
                c.injected.extend(steps.into_iter().map(|(info, _)| info));
                Ok(())
            },
            |c| c.destroyed += 1,
        )
        .unwrap();
        assert_eq!(outcome, PenReleaseOutcome::SkippedStaleTarget);
        assert!(
            stale.injected.is_empty(),
            "stale target must never receive synthetic lift packets"
        );
        assert_eq!(
            stale.destroyed, 1,
            "synthetic pointer device must be destroyed unconditionally"
        );

        // 3. Injection failure after valid revalidation still destroys device unconditionally.
        let mut failed = FakeCtx {
            injected: Vec::new(),
            destroyed: 0,
        };
        let result = release_pen_with(
            &mut failed,
            active_contact,
            true,
            |_| Ok::<_, ()>(POINT { x: 100, y: 200 }),
            |_, _| anyhow::bail!("inject failed"),
            |c| c.destroyed += 1,
        );
        assert!(result.is_err());
        assert_eq!(failed.destroyed, 1);

        // 4. Idle state with leftover device injects nothing and still destroys device.
        let mut idle_dev = FakeCtx {
            injected: Vec::new(),
            destroyed: 0,
        };
        let outcome = release_pen_with(
            &mut idle_dev,
            PenState::default(),
            true,
            |_| Ok::<_, ()>(POINT { x: 0, y: 0 }),
            |c, steps| {
                c.injected.extend(steps.into_iter().map(|(info, _)| info));
                Ok(())
            },
            |c| c.destroyed += 1,
        )
        .unwrap();
        assert_eq!(outcome, PenReleaseOutcome::Idle);
        assert!(idle_dev.injected.is_empty());
        assert_eq!(idle_dev.destroyed, 1);
    }
}
