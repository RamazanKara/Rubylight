//! Consent on the installed host's unlocked physical console. This is a
//! local question only. No pairing or Windows credentials are entered here.

mod console;

use butterpollo_session::workstation::provider::approval::ApprovalRequest;
use console::Console;
use std::{
    cell::{Cell, RefCell},
    sync::{
        Mutex,
        atomic::{AtomicIsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::{
            DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK, DrawTextW, GetDC,
            GetMonitorInfoW, HGDIOBJ, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
            ReleaseDC, SelectObject,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{EnableWindow, GetFocus},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

// The named resource is embedded only in the host, never the launcher.
const TEXT: i32 = 101;
const ALLOW: i32 = 1001;
const TICK: usize = 1;

struct Dialog {
    request: ApprovalRequest,
    console: Console,
    window: Cell<Option<HWND>>,
    registered: Cell<bool>,
    allowed: Cell<bool>,
    visible: Cell<Option<Instant>>,
}

thread_local! {
    // One fresh thread per modal dialog. No raw application pointer passes
    // through a window message and no callback can reach another request.
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
}

// Positive counts belong to injectors. Only an idle console can show a
// question (-1). A new stream cancels it (-2) and keeps its first batch.
#[derive(Default)]
struct Gate(AtomicIsize);

pub struct Turn<'a>(&'a AtomicIsize, bool);

impl Gate {
    fn enter(&self) -> Option<Turn<'_>> {
        self.0
            .fetch_update(Ordering::Acquire, Ordering::Relaxed, |n| {
                (n >= 0).then_some(n + 1)
            })
            .ok()?;
        Some(Turn(&self.0, false))
    }

    fn reserve(&self) -> Option<Turn<'_>> {
        self.0
            .compare_exchange(0, -1, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        Some(Turn(&self.0, true))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if self.1 {
            self.0.store(0, Ordering::Release);
        } else {
            self.0.fetch_sub(1, Ordering::Release);
        }
    }
}

static CONSOLE: Gate = Gate(AtomicIsize::new(0));
static QUESTION: Gate = Gate(AtomicIsize::new(0));
static POPUP: Mutex<()> = Mutex::new(());

// Only the two dedicated UI threads wait on each other. Pairing never
// reserves the input gate. Both revalidate their request after waiting.
pub(crate) fn popup_turn() -> std::sync::MutexGuard<'static, ()> {
    POPUP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Both the button before sign-in and Windows' own dialog live in the
/// limited owner helper. Reserve here in the host, before sending Open.
/// Without a successful reply, stop the helper and wait for its exit
/// before the first queued stream input can pass.
pub(crate) struct PasswordPrompt<F: FnOnce()> {
    close: Option<F>,
    _input: Turn<'static>,
    _popup: std::sync::MutexGuard<'static, ()>,
    _question: Turn<'static>,
}

impl<F: FnOnce()> PasswordPrompt<F> {
    pub(crate) fn try_open(close: F) -> Option<Self> {
        let question = QUESTION.reserve()?;
        // Never queue a sign-in behind a pairing request.
        let popup = match POPUP.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        Some(Self {
            _input: CONSOLE.reserve()?,
            _popup: popup,
            _question: question,
            close: Some(close),
        })
    }

    pub(crate) fn cancelled(&self) -> bool {
        CONSOLE.0.load(Ordering::Acquire) != -1
    }

    pub(crate) fn answered(mut self) {
        self.close = None;
    }
}

impl<F: FnOnce()> Drop for PasswordPrompt<F> {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            close();
        }
    }
}

pub fn showing() -> bool {
    QUESTION.0.load(Ordering::Acquire) != 0
}

pub fn try_console_input() -> Option<Turn<'static>> {
    CONSOLE.enter()
}

#[cfg(test)]
pub(crate) fn try_local_approval() -> Option<Turn<'static>> {
    CONSOLE.reserve()
}

// Publishing and clearing the handle use the same lock as posting, so
// WM_DESTROY cannot retire it halfway through a wake. Injectors take this
// lock only on the first attempt to cancel an open question.
static LIVE_WINDOW: Mutex<Option<isize>> = Mutex::new(None);

pub(crate) fn set_live_window(hwnd: Option<HWND>) {
    *LIVE_WINDOW.lock().unwrap_or_else(|e| e.into_inner()) = hwnd.map(|h| h.0 as isize);
}

fn wake_dialog() {
    let live = LIVE_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(raw) = *live {
        let hwnd = HWND(raw as *mut _);
        // SAFETY: The guard keeps the target alive. Both messages carry
        // no data and are asynchronous, including during a modal move.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(hwnd), WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

pub(crate) fn stream_input() -> Turn<'static> {
    loop {
        if let Some(turn) = CONSOLE.enter() {
            return turn;
        }
        if CONSOLE
            .0
            .compare_exchange(-1, -2, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            wake_dialog();
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn armed(visible: Option<Instant>, now: Instant) -> bool {
    visible.is_some_and(|start| now.duration_since(start) >= Duration::from_millis(700))
}

#[test]
fn password_window_refuses_an_approval_until_the_helper_has_closed() {
    let closed = Cell::new(false);
    let password = PasswordPrompt::try_open(|| {
        // The helper may still own the foreground while it is stopping.
        assert!(try_console_input().is_none());
        assert!(QUESTION.reserve().is_none());
        assert!(POPUP.try_lock().is_err());
        closed.set(true);
    })
    .unwrap();
    assert!(showing());
    assert!(QUESTION.reserve().is_none());
    assert!(POPUP.try_lock().is_err());
    assert!(try_console_input().is_none());
    drop(password);
    assert!(closed.get());
    assert!(QUESTION.reserve().is_some());
    assert!(try_console_input().is_some());
}

#[test]
fn desktop_permission_refuses_a_password_window_even_before_it_gets_the_foreground() {
    let question = QUESTION.reserve().unwrap();
    assert!(PasswordPrompt::try_open(|| panic!("no helper was asked")).is_none());
    drop(question);
    let turn = try_console_input().unwrap();
    assert!(PasswordPrompt::try_open(|| panic!("input in progress")).is_none());
    drop(turn);
    let pairing = popup_turn();
    assert!(PasswordPrompt::try_open(|| panic!("pairing in progress")).is_none());
    drop(pairing);
    let password = PasswordPrompt::try_open(|| panic!("the helper already answered")).unwrap();
    password.answered();
    assert!(!showing());
    assert!(try_console_input().is_some());
}

#[test]
fn desktop_permission_excludes_program_input_and_never_queues_it() {
    let gate = Gate::default();
    let injection = gate.enter().unwrap();
    assert!(gate.reserve().is_none());
    drop(injection);
    let dialog = gate.reserve().unwrap();
    assert!(gate.enter().is_none());
    assert!(gate.reserve().is_none());
    assert!(
        std::panic::catch_unwind(move || {
            let _dialog = dialog;
            panic!("host changed while showing the question");
        })
        .is_err()
    );
    assert!(gate.enter().is_some());
    assert!(gate.reserve().is_some());
}

#[test]
fn desktop_permission_waits_for_the_pairing_popup_and_arms_after_visibility() {
    let _turn = popup_turn();
    assert!(POPUP.try_lock().is_err());
    let visible = Instant::now();
    assert!(!armed(None, visible));
    assert!(!armed(Some(visible), visible + Duration::from_millis(699)));
    assert!(armed(Some(visible), visible + Duration::from_millis(700)));
}

/// The caller retains PendingApproval. Dropping it dismisses this window.
/// A missing resource, unavailable console or thread failure always denies.
pub fn show(request: ApprovalRequest) -> std::io::Result<()> {
    let question = QUESTION.reserve().ok_or(std::io::ErrorKind::WouldBlock)?;
    std::thread::Builder::new()
        .name("workstation-approval".into())
        .spawn(move || {
            let _question = question;
            let _popup = popup_turn();
            if !request.current() || request.cooling_down() {
                return;
            }
            let Ok(console) = Console::capture() else {
                return;
            };
            // SAFETY: None selects the current process module; no ownership transfer.
            let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
                return;
            };
            let Some(_window) = CONSOLE.reserve() else {
                return;
            };
            DIALOG.with(|slot| {
                let dialog = Dialog {
                    request,
                    console,
                    window: Cell::new(None),
                    registered: Cell::new(false),
                    allowed: Cell::new(false),
                    visible: Cell::new(None),
                };
                if slot.replace(Some(dialog)).is_some() {
                    return;
                }
                // SAFETY: The dialog procedure runs synchronously on this new
                // thread with the named resource in our own executable.
                let result = unsafe {
                    DialogBoxParamW(
                        Some(module.into()),
                        w!("WORK_APPROVAL"),
                        None,
                        Some(dialog_proc),
                        LPARAM(0),
                    )
                };
                if let Some(dialog) = slot.take()
                    && result == ALLOW as isize
                    && dialog.allowed.get()
                    && dialog.current()
                {
                    dialog.request.allow_once();
                }
            });
        })
        .map(drop)
}

impl Dialog {
    fn current(&self) -> bool {
        CONSOLE.0.load(Ordering::Acquire) == -1
            && self.request.current()
            && self.console.recheck().is_ok()
            && CONSOLE.0.load(Ordering::Acquire) == -1
    }

    fn initialize(&self, hwnd: HWND) -> bool {
        if self.window.get().is_some() {
            return false;
        }
        self.window.set(Some(hwnd));
        set_live_window(Some(hwnd));
        // A stream may already have cancelled us before the handle existed.
        if !self.current() {
            return false;
        }
        // SAFETY: hwnd is our live top-level dialog, on the creating thread.
        unsafe {
            if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_err() {
                return false;
            }
            self.registered.set(true);
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err()
                || !excluded(hwnd)
                || SetTimer(Some(hwnd), TICK, 200, None) == 0
            {
                return false;
            }
        }
        let text =
            format!("{}\n\n{}", self.request.question(), self.request.body()).replace('\n', "\r\n");
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let len = wide.len();
        wide.push(0);
        // SAFETY: The template has a static control with id TEXT. The
        // NUL-terminated buffer stays alive throughout the synchronous call.
        unsafe {
            (!self.request.persistent() || SetDlgItemTextW(hwnd, ALLOW, w!("Save")).is_ok())
                && SetDlgItemTextW(hwnd, TEXT, PCWSTR(wide.as_ptr())).is_ok()
                && GetDlgItem(Some(hwnd), TEXT)
                    .is_ok_and(|control| text_fits(control, &mut wide[..len]))
        }
    }

    fn handle(&self, hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
        if message == WM_INITDIALOG {
            if !self.initialize(hwnd) || !on_screen(hwnd) {
                deny(hwnd);
            }
            return 1; // First tab stop and default button are both Deny.
        }
        if self.window.get() != Some(hwnd) {
            return 0;
        }
        match message {
            WM_APP if !self.current() => deny(hwnd),
            WM_TIMER if w.0 == TICK => {
                // SAFETY: Both windows belong to the live modal dialog.
                let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
                if !self.current() || !excluded(hwnd) || !visible {
                    deny(hwnd);
                } else if self.visible.get().is_none() {
                    self.visible.set(Some(Instant::now()));
                } else if armed(self.visible.get(), Instant::now()) {
                    // SAFETY: The button belongs to this live dialog.
                    unsafe {
                        if let Ok(button) = GetDlgItem(Some(hwnd), ALLOW) {
                            let _ = EnableWindow(button, true);
                        }
                    }
                }
            }
            WM_CLOSE | WM_COMMAND if message == WM_CLOSE || w.0 == IDCANCEL.0 as usize => {
                self.request.decline();
                deny(hwnd);
            }
            WM_COMMAND => {
                // A close/escape, menu command or default Enter never grants
                // access. Require the exact focused Allow once button.
                // SAFETY: All HWNDs come from this live modal dialog.
                let explicit = unsafe {
                    armed(self.visible.get(), Instant::now())
                        && w.0 == ALLOW as usize
                        && l.0 != 0
                        && GetForegroundWindow() == hwnd
                        && GetDlgItem(Some(hwnd), ALLOW)
                            .is_ok_and(|button| button.0 as isize == l.0 && button == GetFocus())
                };
                if explicit && on_screen(hwnd) && excluded(hwnd) && self.current() {
                    self.allowed.set(true);
                    // SAFETY: We are inside our modal dialog's procedure.
                    if unsafe { EndDialog(hwnd, ALLOW as isize) }.is_err() {
                        self.allowed.set(false);
                        deny(hwnd);
                    }
                } else {
                    deny(hwnd);
                }
            }
            WM_WTSSESSION_CHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => deny(hwnd),
            WM_DESTROY => {
                set_live_window(None);
                // SAFETY: Stop only our own timer and successful registration.
                unsafe {
                    let _ = KillTimer(Some(hwnd), TICK);
                    if self.registered.replace(false) {
                        let _ = WTSUnRegisterSessionNotification(hwnd);
                    }
                }
                self.window.set(None);
                return 0;
            }
            _ => return 0,
        }
        1
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    std::panic::catch_unwind(|| {
        DIALOG.with(|slot| {
            slot.borrow()
                .as_ref()
                .map_or(0, |d| d.handle(hwnd, message, w, l))
        })
    })
    .unwrap_or_else(|_| {
        deny(hwnd);
        1
    })
}

fn deny(hwnd: HWND) {
    // SAFETY: Called only on the owning thread during our modal procedure.
    let _ = unsafe { EndDialog(hwnd, IDCANCEL.0 as isize) };
}

fn excluded(hwnd: HWND) -> bool {
    let mut affinity = 0;
    // SAFETY: Live dialog and writable output for the duration of the call.
    unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.is_ok()
        && affinity == WDA_EXCLUDEFROMCAPTURE.0
}

fn on_screen(hwnd: HWND) -> bool {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut rect = RECT::default();
    // SAFETY: Both APIs fill the provided stack structures synchronously.
    unsafe {
        if GetWindowRect(hwnd, &mut rect).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL), &mut info).as_bool()
        {
            return false;
        }
    }
    let area = info.rcWork;
    rect.left >= area.left
        && rect.top >= area.top
        && rect.right <= area.right
        && rect.bottom <= area.bottom
}

/// Refuse clipped permissions, including with larger accessibility fonts.
fn text_fits(control: HWND, text: &mut [u16]) -> bool {
    let mut rect = RECT::default();
    // SAFETY: The child static belongs to this dialog. Borrow its actual
    // font, restore the DC's old font and release the DC on every path.
    unsafe {
        if GetClientRect(control, &mut rect).is_err() {
            return false;
        }
        let mut needed = rect;
        let font = SendMessageW(control, WM_GETFONT, None, None);
        if font.0 == 0 {
            return false;
        }
        let dc = GetDC(Some(control));
        if dc.is_invalid() {
            return false;
        }
        let old = SelectObject(dc, HGDIOBJ(font.0 as _));
        let fits = if old.is_invalid() {
            false
        } else {
            let height = DrawTextW(
                dc,
                text,
                &mut needed,
                DT_EDITCONTROL | DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            height > 0 && needed.right <= rect.right && needed.bottom <= rect.bottom
        };
        ReleaseDC(Some(control), dc);
        fits
    }
}
