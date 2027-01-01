//! Native notification-area UI, owned by its Windows message thread.
use anyhow::{Context, Result, bail};
use butterpollo_session::tray::NoticeAction;
#[cfg(test)]
use butterpollo_session::tray::{Icon, TEST_GAME};
use std::{
    mem::size_of,
    path::PathBuf,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            LibraryLoader::{
                GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
            },
            Threading::GetCurrentThreadId,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PCSTR, PCWSTR, w},
};

// WM_DISPLAYCHANGE is delivered to the existing top-level window on its own thread.
static DISPLAY_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn display_changes() -> u64 {
    DISPLAY_CHANGES.load(std::sync::atomic::Ordering::Acquire)
}

mod icon;
mod notices;
pub use butterpollo_session::tray::{Action, status};

use icon::Icons;
#[path = "../../../core/src/tray/mod.rs"]
mod shared;
use notices::SHOWN;
pub use notices::launch_error;
use shared::ShownState;
use shared::notifications::{NOTICES, show_held};
pub use shared::notifications::{
    notices_due, notify, notify_guest_join, notify_pairing, release_overdue_notices,
    request_ended as guest_join_ended, request_ended as pairing_request_ended, try_notify,
};
#[cfg(test)]
use shared::{notifications::launch_error_notice, tooltip_text_with_work};
pub use shared::{set_live_bitrate, show_app, show_problem, show_update, show_workstation};
pub use status::WorkStatus;
use status::{Item, Status};

/// Retries adding the icon while the taskbar does not accept it yet.
const RETRY_TIMER: usize = 1;
/// The running app changed; see [`show_app`].
const APP_CHANGED: u32 = WM_APP + 2;
/// Keyboard activation of the tray icon (Enter/Space): the `NIN_SELECT`
/// value with the `NINF_KEY` bit set. The `windows` crate (0.62) exports
/// `NIN_SELECT` and `NINF_KEY` but not this combination (ShellAPI.h:
/// `NIN_KEYSELECT (NIN_SELECT | NINF_KEY)`), so spell it from them; as a
/// named constant it is a value pattern in the callback match below.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
struct State {
    sender: mpsc::Sender<Action>,
    icon: NOTIFYICONDATAW,
    /// The brand icon and one badged copy per status, at the current small-icon size.
    icons: Icons,
    /// The icon file used when the executable carries no icon.
    icon_file: PathBuf,
    taskbar: u32,
    hide_controls: bool,
    added: AddLog,
}

/// Best-effort Win32 dark popup menu opt-in on Windows 10 1809+ (`uxtheme.dll`
/// ordinals 135 `SetPreferredAppMode(AllowDark)` and 136 `FlushMenuThemes`).
fn enable_dark_menus(flush: bool) {
    let Some(build) = crate::os_helpers::windows_build() else {
        return;
    };
    if build < 17763 {
        return;
    }
    type PreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushThemes = unsafe extern "system" fn();
    // SAFETY: `uxtheme.dll` is loaded from System32 and stays loaded for the process;
    // ordinal 135 on build >= 17763 accepts `1` (AllowDark / TRUE) and ordinal 136 on
    // build >= 18362 takes no arguments and flushes cached menu visuals.
    unsafe {
        let Ok(uxtheme) = GetModuleHandleW(w!("uxtheme.dll"))
            .or_else(|_| LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32))
        else {
            return;
        };
        if let Some(proc) = GetProcAddress(uxtheme, PCSTR(std::ptr::without_provenance(135))) {
            let set_mode =
                std::mem::transmute::<unsafe extern "system" fn() -> isize, PreferredAppMode>(proc);
            let _ = set_mode(1);
        }
        if flush
            && build >= 18362
            && let Some(proc) = GetProcAddress(uxtheme, PCSTR(std::ptr::without_provenance(136)))
        {
            let flush_fn =
                std::mem::transmute::<unsafe extern "system" fn() -> isize, FlushThemes>(proc);
            flush_fn();
        }
    }
}

#[cfg(test)]
fn tooltip_text(summary: Option<&str>, status: Status, app: Option<&str>) -> String {
    tooltip_text_with_work(summary, status, app, None)
}

/// How long the taskbar may refuse the icon before the log says so again.
const ADD_REFUSED_LONG: Duration = Duration::from_secs(60);
/// What the log says of the attempts to add the icon: Windows refusing it, once, and again once
/// it keeps refusing, and the icon going in.
#[derive(Default)]
struct AddLog {
    refused_since: Option<Instant>,
    retry_since: Option<Instant>,
    warned_long: bool,
    warned_with_taskbar: bool,
    added_once: bool,
}
#[derive(Debug, PartialEq, Eq)]
enum AddReport {
    Refused,
    StillRefused,
    /// Added, the first time or after Windows refused it for this long.
    Added(Option<Duration>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AddOutcome {
    Added,
    Retry,
    GiveUp,
}
impl AddLog {
    fn is_added(&self) -> bool {
        self.added_once && self.refused_since.is_none()
    }
    fn note_still_refused(&mut self, taskbar: bool) {
        if taskbar {
            self.warned_with_taskbar = true;
        }
    }
    /// Allow a fresh retry window once Explorer broadcasts `TaskbarCreated`.
    fn on_taskbar_created(&mut self) {
        self.retry_since = None;
        if self.warned_long && !self.warned_with_taskbar {
            self.refused_since = None;
            self.warned_long = false;
        }
    }
    fn gave_up(&self, now: Instant) -> bool {
        self.retry_since
            .is_some_and(|since| now.saturating_duration_since(since) >= ADD_REFUSED_LONG)
    }
    fn attempt(&mut self, added: bool, now: Instant) -> Option<AddReport> {
        if added {
            self.retry_since = None;
            let refused = self.refused_since.take().map(|since| now - since);
            self.warned_long = false;
            self.warned_with_taskbar = false;
            let first = !std::mem::replace(&mut self.added_once, true);
            return (first || refused.is_some()).then_some(AddReport::Added(refused));
        }
        self.retry_since.get_or_insert(now);
        match self.refused_since {
            None => {
                self.refused_since = Some(now);
                Some(AddReport::Refused)
            }
            Some(since) if !self.warned_long && now - since >= ADD_REFUSED_LONG => {
                self.warned_long = true;
                Some(AddReport::StillRefused)
            }
            Some(_) => None,
        }
    }
}
/// Add the icon, and log what [`AddLog`] says of the attempt.
unsafe fn add_icon(state: &mut State, on_taskbar: bool) -> AddOutcome {
    // Explorer can broadcast `TaskbarCreated` just after our 3 s timer already
    // added the icon; `NIM_ADD` on an already-registered icon fails with
    // `0x80004005`, so check `NIM_MODIFY` first when we believe it is present.
    if on_taskbar && state.added.is_added() {
        // SAFETY: the caller passes the live State of the tray window, whose icon data is complete.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &state.icon).as_bool() } {
            return AddOutcome::Added;
        }
    }
    // SAFETY: the caller passes the live State of the tray window, whose icon data is complete.
    let (added, error) = unsafe {
        let added = Shell_NotifyIconW(NIM_ADD, &state.icon).as_bool();
        (added, (!added).then(|| GetLastError()))
    };
    let report = state.added.attempt(added, Instant::now());
    let session = crate::process::current_session().ok();
    // Explorer's taskbar on this desktop: without it nothing can show an icon.
    // SAFETY: both strings are static and NUL-terminated.
    let taskbar = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.is_ok();
    match report {
        // Initial refusals (e.g. 0x80004005 before the taskbar is ready) are retried
        // every 3 s, so keep them at DEBUG until retries give up.
        Some(AddReport::Refused) if !taskbar => tracing::debug!(
            error = ?error,
            session_id = session,
            "no taskbar yet for the tray icon; adding it when the taskbar starts"
        ),
        Some(AddReport::Refused) => tracing::debug!(
            error = ?error,
            session_id = session,
            taskbar,
            "Windows refused the tray icon; adding it again every 3 s and when the taskbar starts"
        ),
        Some(AddReport::StillRefused) if !taskbar => {
            state.added.note_still_refused(false);
            tracing::info!(
                error = ?error,
                session_id = session,
                "still no taskbar for the tray icon after a minute; stopping 3 s retries until the taskbar starts"
            );
        }
        Some(AddReport::StillRefused) => {
            state.added.note_still_refused(true);
            tracing::warn!(
                error = ?error,
                session_id = session,
                taskbar,
                "Windows still refuses the tray icon after a minute although the taskbar is there; stopping 3 s retries until the taskbar restarts"
            );
        }
        Some(AddReport::Added(refused)) => tracing::info!(
            session_id = session,
            refused_s = refused.map(|refused| refused.as_secs()),
            "tray icon added"
        ),
        None => {}
    }
    if added {
        AddOutcome::Added
    } else if state.added.gave_up(Instant::now()) {
        AddOutcome::GiveUp
    } else {
        AddOutcome::Retry
    }
}
impl State {
    /// Show the running app's state in the icon and its tooltip.
    fn show(&mut self) {
        let app = app();
        self.icon.hIcon = self.icons.get(app.badge_status());
        let tip = app.tooltip();
        // Cut at a character boundary: 127 UTF-16 units, never half of a
        // surrogate pair.
        let mut tip_units = 0usize;
        let tip: String = tip
            .chars()
            .take_while(|c| {
                tip_units += c.len_utf16();
                tip_units <= 127
            })
            .collect();
        let tip: Vec<u16> = tip.encode_utf16().collect();
        self.icon.szTip = [0; 128];
        self.icon.szTip[..tip.len()].copy_from_slice(&tip);
    }
    /// Load the icons again at the size Windows uses for `dpi` (or the taskbar's
    /// current DPI when `None`), as after a DPI/display change or Explorer restart.
    fn reload_icons(&mut self, dpi: Option<u32>) {
        match Icons::load_for_dpi(&self.icon_file, dpi) {
            // The old set goes once the new one is in the icon data.
            Ok(icons) => drop(std::mem::replace(&mut self.icons, icons)),
            Err(error) => tracing::debug!(%error, "kept the tray icons"),
        }
        self.show();
    }
}
static APP: std::sync::LazyLock<Mutex<ShownState>> = std::sync::LazyLock::new(Default::default);
fn app() -> std::sync::MutexGuard<'static, ShownState> {
    APP.lock().unwrap()
}
/// Have the tray's thread show the current status.
fn refresh() {
    if let Some(window) = *SHOWN.lock().unwrap() {
        // SAFETY: The tray publishes its HWND under SHOWN; this asynchronous message
        // contains only integer values and borrows no Rust data after the call returns.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(window as *mut _)),
                APP_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}
/// The label with its mnemonic underlined: a fixed item's letter is
/// escaped first (an interpolated `&` in an app name stays literal), then
/// `&` goes before the action's letter. Bitrate entries get none.
fn with_mnemonic(label: &str, action: Action) -> String {
    let escaped: Vec<char> = label.replace('&', "&&").chars().collect();
    let key = match action {
        Action::Open => 'O',
        Action::PairDevice => 'P',
        Action::EnterPin => 'E',
        Action::StopSessions => 'S',
        Action::DisconnectWork => 'D',
        Action::QuitApp(_) => 'Q',
        Action::CheckUpdates => 'C',
        Action::ShowUpdate => 'N',
        Action::ShowProblem => 'L',
        Action::BackupSettings => 'B',
        Action::RestoreSettings => 'R',
        Action::Restart => 't',
        Action::Quit => 'u',
        _ => return escaped.into_iter().collect(),
    };
    let mut escaped = escaped;
    if let Some(at) = escaped.iter().position(|c| c.eq_ignore_ascii_case(&key)) {
        escaped.insert(at, '&');
    }
    escaped.into_iter().collect()
}

/// What Quit asks. `installed`: the service runs the host, and its Start menu entry starts it;
/// a portable copy has only its own program.
fn quit_question(installed: bool) -> String {
    let start = if installed {
        "open Rubylight from the Start menu"
    } else {
        "open Start Rubylight.exe"
    };
    format!("Quit Rubylight? Running streams will end.\n\nTo start it again, {start}.")
}

/// Ask before a destructive tray action runs. The default button is No
/// (and focused), so an accidental Enter says no. True for non-destructive actions.
#[cfg(test)]
fn confirm_destructive(action: Action) -> bool {
    confirm_destructive_owned(None, action)
}

fn confirm_destructive_owned(owner: Option<HWND>, action: Action) -> bool {
    let text: String = match action {
        Action::StopSessions => "Stop all streams and restore the displays?".to_owned(),
        Action::QuitApp(game) => {
            let Some(text) = app().quit_question(game) else {
                return false;
            };
            text
        }
        Action::Restart => "Restart Rubylight? Running streams will end.".to_owned(),
        Action::Quit => quit_question(crate::process::is_system()),
        _ => return true,
    };
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: both strings are NUL-terminated and live through the modal call.
    let choice = unsafe {
        MessageBoxW(
            owner,
            PCWSTR(text.as_ptr()),
            w!("Rubylight"),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND,
        )
    };
    choice == IDYES
}

/// Populate a Win32 popup menu (including checked entries and nested submenus),
/// recording each enabled entry's [`Action`] at `command_id - 1`.
unsafe fn populate_menu(menu: HMENU, items: &[Item], actions: &mut Vec<Action>) {
    // SAFETY: Caller passes a live `HMENU` created by `CreatePopupMenu`; any child
    // submenus attached via `MF_POPUP` are owned and freed by the parent `DestroyMenu`.
    unsafe {
        for item in items {
            match item {
                Item::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                Item::Header(label) => {
                    let label: Vec<u16> = status::menu_label(label)
                        .encode_utf16()
                        .chain(Some(0))
                        .collect();
                    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(label.as_ptr()));
                }
                Item::Entry {
                    action,
                    label,
                    enabled,
                    checked,
                } => {
                    let mut flags = if *enabled {
                        MF_STRING
                    } else {
                        MF_STRING | MF_GRAYED
                    };
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    let id = if *enabled {
                        actions.push(*action);
                        actions.len()
                    } else {
                        0
                    };
                    let label: Vec<u16> = with_mnemonic(label, *action)
                        .encode_utf16()
                        .chain(Some(0))
                        .collect();
                    let _ = AppendMenuW(menu, flags, id, PCWSTR(label.as_ptr()));
                }
                Item::Submenu { label, items: sub } => {
                    if let Ok(submenu) = CreatePopupMenu() {
                        populate_menu(submenu, sub, actions);
                        let label: Vec<u16> = status::menu_label(label)
                            .encode_utf16()
                            .chain(Some(0))
                            .collect();
                        if AppendMenuW(menu, MF_POPUP, submenu.0 as usize, PCWSTR(label.as_ptr()))
                            .is_err()
                        {
                            let _ = DestroyMenu(submenu);
                        }
                    }
                }
            }
        }
    }
}

/// Show the tray menu at `point` and send the chosen action, after its
/// confirmation when destructive. `state` is the window's live State.
unsafe fn show_context_menu(hwnd: HWND, state: *mut State, point: POINT) {
    // SAFETY: the caller passes the tray window and its State.
    unsafe {
        enable_dark_menus(true);
        let hide_controls = (*state).hide_controls;
        if let Ok(menu) = CreatePopupMenu() {
            let items = app().menu(hide_controls);
            let mut actions = Vec::new();
            populate_menu(menu, &items, &mut actions);
            // These calls can re-enter `window`; keep only copied values
            // and the raw state pointer across them.
            let _ = SetForegroundWindow(hwnd);
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            )
            .0;
            let action = usize::try_from(id)
                .ok()
                .and_then(|id| actions.get(id.checked_sub(1)?).copied());
            if let Some(action) = action
                && confirm_destructive_owned(Some(hwnd), action)
            {
                let s = &*state;
                let _ = s.sender.send(action);
            }
            let _ = DestroyMenu(menu);
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

/// The tray icon's screen centre via `Shell_NotifyIconGetRect`, used when the
/// context menu is opened from the keyboard so it anchors to the tray icon
/// rather than wherever the mouse happens to sit.
fn icon_anchor_point(hwnd: HWND, icon_id: u32) -> Option<POINT> {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: icon_id,
        ..Default::default()
    };
    // SAFETY: `id` is fully initialised with its exact `cbSize` and read synchronously.
    let rect = unsafe { Shell_NotifyIconGetRect(&id) }.ok()?;
    Some(POINT {
        x: rect.left + (rect.right - rect.left) / 2,
        y: rect.top + (rect.bottom - rect.top) / 2,
    })
}

/// The point a `WM_CONTEXTMENU` carries in `lparam` (screen coordinates,
/// -1, -1 from the keyboard), falling back to the tray icon's anchor or cursor.
fn context_point(hwnd: HWND, icon_id: u32, lparam: LPARAM) -> POINT {
    let (lx, ly) = (
        (lparam.0 & 0xffff) as u16 as i16 as i32,
        ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32,
    );
    if lx == -1 && ly == -1 {
        if let Some(anchor) = icon_anchor_point(hwnd, icon_id) {
            return anchor;
        }
        let mut point = POINT::default();
        // SAFETY: a plain POINT out-parameter.
        unsafe {
            let _ = GetCursorPos(&mut point);
        }
        point
    } else {
        POINT { x: lx, y: ly }
    }
}

unsafe extern "system" fn window(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Windows supplies CREATESTRUCTW for WM_NCCREATE. The tray thread
    // keeps its boxed State alive until message dispatch ends and clears
    // GWLP_USERDATA before destroying the window. State borrows stay within
    // handlers and do not cross the reentrant popup-menu calls.
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if !state.is_null() {
            // The keyboard's context menu arrives as its own message,
            // carrying the point (or -1, -1 from the keyboard).
            if message == WM_CONTEXTMENU {
                let icon_id = (*state).icon.uID;
                show_context_menu(hwnd, state, context_point(hwnd, icon_id, lparam));
                return LRESULT(0);
            }
            // Refresh Win32 popup menu theme cache when Windows switches Light/Dark mode.
            if message == WM_SETTINGCHANGE {
                enable_dark_menus(true);
                return LRESULT(0);
            }
            // A display or DPI change redraws the badges at the new DPI size.
            if message == WM_DPICHANGED || message == WM_DISPLAYCHANGE {
                if message == WM_DISPLAYCHANGE {
                    DISPLAY_CHANGES.fetch_add(1, std::sync::atomic::Ordering::Release);
                }
                let dpi = (message == WM_DPICHANGED)
                    .then_some((wparam.0 & 0xffff) as u32)
                    .filter(|&d| d > 0);
                let s = &mut *state;
                s.reload_icons(dpi);
                let _ = Shell_NotifyIconW(NIM_MODIFY, &s.icon);
                return LRESULT(0);
            }
            let taskbar = (*state).taskbar;
            // Explorer announces a new taskbar (at sign-in, or after it
            // restarts); until the icon is in, retry every few seconds.
            if message == taskbar || (message == WM_TIMER && wparam.0 == RETRY_TIMER) {
                let s = &mut *state;
                if message == taskbar {
                    // A new taskbar may come with another DPI: badge the icon afresh.
                    s.reload_icons(None);
                    s.added.on_taskbar_created();
                } else {
                    s.show();
                }
                match add_icon(s, message == taskbar) {
                    AddOutcome::Added | AddOutcome::GiveUp => {
                        let _ = KillTimer(Some(hwnd), RETRY_TIMER);
                    }
                    AddOutcome::Retry if message == taskbar => {
                        SetTimer(Some(hwnd), RETRY_TIMER, 3000, None);
                    }
                    AddOutcome::Retry => {}
                }
                return LRESULT(0);
            }
            if message == APP_CHANGED {
                let s = &mut *state;
                s.show();
                let _ = Shell_NotifyIconW(NIM_MODIFY, &s.icon);
                return LRESULT(0);
            }
            if message == WM_APP + 1 {
                match (lparam.0 & 0xffff) as u32 {
                    NIN_BALLOONUSERCLICK => {
                        let (action, held) = NOTICES.lock().unwrap().clicked(Instant::now());
                        match action {
                            Some(NoticeAction::EnterPin) => {
                                let _ = (*state).sender.send(Action::EnterPin);
                            }
                            Some(NoticeAction::GuestJoin) => {
                                let _ = (*state).sender.send(Action::Open);
                            }
                            Some(NoticeAction::QuitApp(game)) => {
                                let _ = (*state).sender.send(Action::QuitApp(Some(game)));
                            }
                            None => {}
                        }
                        show_held(held);
                    }
                    NIN_BALLOONTIMEOUT => {
                        let held = NOTICES.lock().unwrap().timed_out(Instant::now());
                        show_held(held);
                    }
                    WM_LBUTTONDBLCLK | NIN_SELECT | NIN_KEYSELECT => {
                        let _ = (*state).sender.send(Action::Open);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        // A right-click shows at the cursor; a context
                        // menu that arrives as a callback carries no point.
                        let mut point = POINT::default();
                        let _ = GetCursorPos(&mut point);
                        show_context_menu(hwnd, state, point);
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}
pub struct Tray {
    id: u32,
    worker: Option<thread::JoinHandle<()>>,
}
impl Tray {
    pub fn new(icon: PathBuf, port: u16) -> Result<(Self, mpsc::Receiver<Action>)> {
        Self::new_options(icon, port, false)
    }
    pub fn new_options(
        icon: PathBuf,
        _port: u16,
        hide_controls: bool,
    ) -> Result<(Self, mpsc::Receiver<Action>)> {
        let (sender, receiver) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("tray".into()).spawn(move || {
            let result = (|| -> Result<()> {
                enable_dark_menus(true);
                // SAFETY: This thread creates, dispatches and destroys the window;
                // sized structures and terminated strings remain live through calls.
                // The boxed State outlives GWLP_USERDATA, owned icons are destroyed
                // once after the window, and the shared fallback icon is never freed.
                unsafe {
                    let module = GetModuleHandleW(None)?;
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(window),
                        hInstance: HINSTANCE(module.0),
                        lpszClassName: w!("ButterpolloRustTray"),
                        ..Default::default()
                    };
                    if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                        bail!("cannot register tray window");
                    }
                    let icons = Icons::load(&icon)?;
                    let mut state = Box::new(State {
                        sender,
                        icon: NOTIFYICONDATAW {
                            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                            uID: 1,
                            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                            uCallbackMessage: WM_APP + 1,
                            hIcon: icons.get(Status::Idle),
                            ..Default::default()
                        },
                        icons,
                        icon_file: icon,
                        taskbar: RegisterWindowMessageW(w!("TaskbarCreated")),
                        hide_controls,
                        added: AddLog::default(),
                    });
                    state.show();
                    let hwnd = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("ButterpolloRustTray"),
                        w!("Butterpollo Rust"),
                        WINDOW_STYLE(0),
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(HINSTANCE(module.0)),
                        Some((&mut *state as *mut State).cast()),
                    )?;
                    state.icon.hWnd = hwnd;
                    // The service starts the host elevated, and Windows keeps
                    // Explorer's messages from an elevated window unless they
                    // are allowed: the TaskbarCreated broadcast after sign-in
                    // never arrived, so an icon that the not-yet-ready taskbar
                    // refused at boot never appeared.
                    for message in [
                        state.taskbar,
                        WM_APP + 1,
                        WM_DPICHANGED,
                        WM_DISPLAYCHANGE,
                        WM_SETTINGCHANGE,
                        WM_CONTEXTMENU,
                    ] {
                        let _ = ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, None);
                    }
                    if add_icon(&mut state, false) == AddOutcome::Retry {
                        SetTimer(Some(hwnd), RETRY_TIMER, 3000, None);
                    }
                    *SHOWN.lock().unwrap() = Some(hwnd.0 as isize);
                    let _ = ready.send(Ok(GetCurrentThreadId()));
                    let mut message = MSG::default();
                    loop {
                        let status = GetMessageW(&mut message, None, 0, 0).0;
                        if status <= 0 {
                            break;
                        }
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                    *SHOWN.lock().unwrap() = None;
                    let _ = Shell_NotifyIconW(NIM_DELETE, &state.icon);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(hwnd);
                    // The icons go with the state, after the window.
                    drop(state);
                    Ok(())
                }
            })();
            if let Err(e) = result {
                let _ = ready.send(Err(e.to_string()));
            }
        })?;
        let id = started
            .recv_timeout(std::time::Duration::from_secs(10))
            .context("tray startup timed out")?
            .map_err(|e| anyhow::anyhow!(e))?;
        Ok((
            Self {
                id,
                worker: Some(worker),
            },
            receiver,
        ))
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: id identifies the worker's message queue; WM_QUIT carries no borrowed
        // pointers, and the worker is joined before its owner finishes dropping.
        unsafe {
            let _ = PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(worker) = self.worker.take() {
            // Bounded join, mirroring the host side's 2 s shutdown budget for the
            // tray: a worker stuck past it is abandoned (detached), not joined
            // without limit. The icon was already deleted above.
            let started = Instant::now();
            while !worker.is_finished() && started.elapsed() < Duration::from_secs(2) {
                thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            } else {
                tracing::warn!("the tray thread did not end within 2 s; it is left running");
            }
        }
    }
}

/// The console's Devices page with a waiting device's PIN field focused.
pub const PAGE_ENTER_PIN: &str = "/devices?pair=pin";
/// The console's Devices page at the QR code that pairs a device.
pub const PAGE_PAIR_QR: &str = "/devices?pair=qr";
/// The console's Troubleshoot page at the settings backup.
pub const PAGE_BACKUP: &str = "/troubleshoot#backup";

/// The console's Home, which leads with what needs a look.
pub const PAGE_HOME: &str = "/";
/// The console's Settings page at Updates: what a check found, and installing it.
pub const PAGE_UPDATES: &str = "/settings/pc#updates";

fn console_url(port: u16, page: &str) -> String {
    format!("https://localhost:{port}{page}")
}

pub fn open_web(port: u16) -> Result<()> {
    open_web_page(port, PAGE_HOME)
}

/// Open a page of the console in the signed-in user's browser. `page` is one
/// of the `PAGE_` paths.
pub fn open_web_page(port: u16, page: &str) -> Result<()> {
    if !matches!(
        page,
        PAGE_HOME | PAGE_ENTER_PIN | PAGE_PAIR_QR | PAGE_BACKUP | PAGE_UPDATES
    ) {
        bail!("not a console page: {page}");
    }
    if crate::process::is_system() {
        return crate::process::Process::spawn_detached(
            &std::env::current_exe()?,
            &[
                "--open-web".into(),
                port.to_string().into(),
                "--open-web-page".into(),
                page.into(),
            ],
            crate::process::Target::User { elevated: false },
        );
    }
    let url: Vec<u16> = format!("{}\0", console_url(port, page))
        .encode_utf16()
        .collect();
    // SAFETY: The verb and URL are terminated UTF-16 strings that remain live for
    // ShellExecuteW; the unused optional pointer arguments are null.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(url.as_ptr()),
            None,
            None,
            // The pairing QR fills a maximized window; the rest open as asked.
            if page == PAGE_PAIR_QR {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            },
        )
    };
    if result.0 as usize <= 32 {
        bail!("Windows could not open the web interface");
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod work_tests {
    use super::*;

    fn find_entry(items: &[Item], target: Action) -> Option<(&str, bool)> {
        items.iter().find_map(|item| match item {
            Item::Entry {
                action,
                label,
                enabled,
                ..
            } if *action == target => Some((label.as_str(), *enabled)),
            _ => None,
        })
    }

    #[test]
    fn shown_state_tracks_work_repaints_only_on_change_and_keeps_gaming_independent() {
        let mut state = ShownState::default();
        assert_eq!(state.badge_status(), Status::Idle);
        assert_eq!(state.tooltip(), "Rubylight — Ready");
        assert!(!state.set_work(None));

        let active = WorkStatus {
            controller: true,
            viewers: 1,
            approval_required: false,
            shortcut: true,
            ..Default::default()
        };
        assert!(state.set_work(Some(active)));
        assert!(!state.set_work(Some(active)));
        assert_eq!(state.badge_status(), Status::Streaming);
        assert_eq!(
            state.tooltip(),
            "Rubylight — Work: 1 device in control, 1 viewer"
        );

        // Work alone must not make gaming controls or live bitrate available.
        let idle_menu = state.menu(false);
        assert_eq!(
            find_entry(&idle_menu, Action::QuitApp(None)),
            Some(("No app running", false))
        );
        assert_eq!(
            find_entry(&idle_menu, Action::StopSessions),
            Some(("Stop streams and restore displays", false))
        );
        assert_eq!(
            find_entry(&idle_menu, Action::DisconnectWork),
            Some(("Disconnect Work\tCtrl+Alt+Shift+End", true))
        );
        assert!(
            !idle_menu
                .iter()
                .any(|item| matches!(item, Item::Submenu { .. }))
        );

        // Simultaneous gaming preserves Work status and keeps both controls distinct.
        assert!(
            state
                .set_app(
                    Icon::Streaming,
                    Some(("Portal 2", TEST_GAME)),
                    Some("Portal 2 on Handheld"),
                )
                .0
        );
        state.set_live_bitrate(Some(status::LiveBitrate {
            current_kbps: 50_000,
            ceiling_kbps: 100_000,
        }));
        assert_eq!(state.badge_status(), Status::Streaming);
        assert_eq!(
            state.tooltip(),
            "Rubylight — Portal 2 on Handheld · Work: 1 device in control, 1 viewer"
        );
        let both_menu = state.menu(false);
        assert!(
            both_menu
                .iter()
                .any(|item| matches!(item, Item::Submenu { .. }))
        );
        assert_eq!(
            find_entry(&both_menu, Action::QuitApp(Some(TEST_GAME))),
            Some(("Quit Portal 2", true))
        );
        assert_eq!(
            find_entry(&both_menu, Action::StopSessions),
            Some(("Stop streams and restore displays", true))
        );
        assert_eq!(
            find_entry(&both_menu, Action::DisconnectWork),
            Some(("Disconnect Work\tCtrl+Alt+Shift+End", true))
        );

        // Gaming paused and launch failure states are never masked by active Work.
        assert!(
            !state
                .set_app(Icon::Paused, Some(("Portal 2", TEST_GAME)), None)
                .0
        );
        assert_eq!(state.badge_status(), Status::Attention);
        assert_eq!(
            state.tooltip(),
            "Rubylight — Needs attention: Portal 2 is paused · Work: 1 device in control, 1 viewer"
        );

        assert!(
            !state
                .set_app(Icon::Streaming, Some(("Portal 2", TEST_GAME)), None)
                .0
        );
        state.set_launch_failed(TEST_GAME);
        assert_eq!(state.badge_status(), Status::Error);
        assert_eq!(
            state.tooltip(),
            "Rubylight — Needs attention: Portal 2 closed right after it started · Work: 1 device in control, 1 viewer"
        );

        // Ending the gaming app leaves Work intact and hides gaming controls again.
        assert!(state.set_app(Icon::Idle, None, None).0);
        assert_eq!(state.badge_status(), Status::Streaming);
        assert_eq!(
            state.tooltip(),
            "Rubylight — Work: 1 device in control, 1 viewer"
        );

        // Disconnect in progress disables Disconnect Work while keeping status truthful.
        let stopping = WorkStatus {
            stopping: true,
            approval_required: true,
            shortcut: true,
            ..active
        };
        assert!(state.set_work(Some(stopping)));
        assert!(!state.set_work(Some(stopping)));
        assert_eq!(state.badge_status(), Status::Streaming);
        assert_eq!(
            state.tooltip(),
            "Rubylight — Work: 1 device in control, 1 viewer, disconnecting, further approval at PC"
        );
        let stopping_menu = state.menu(false);
        assert_eq!(
            find_entry(&stopping_menu, Action::DisconnectWork),
            Some(("Disconnect Work\tCtrl+Alt+Shift+End", false))
        );

        // Hidden controls still render status while removing Disconnect Work.
        let hidden_menu = state.menu(true);
        assert_eq!(find_entry(&hidden_menu, Action::DisconnectWork), None);
        assert_eq!(find_entry(&hidden_menu, Action::StopSessions), None);

        // Clearing Work restores the exact idle tooltip, icon badge, and menu.
        assert!(state.set_work(None));
        assert!(!state.set_work(None));
        assert_eq!(state.badge_status(), Status::Idle);
        assert_eq!(state.tooltip(), "Rubylight — Ready");
        assert_eq!(state.menu(false), status::menu(Status::Idle, None, false));
    }

    #[test]
    fn work_tooltip_and_mnemonic_follow_workstation_rules() {
        let pending = WorkStatus {
            pending: true,
            ..Default::default()
        };
        assert_eq!(
            tooltip_text_with_work(
                Some("Monitor or input session"),
                Status::Idle,
                None,
                Some(pending),
            ),
            "Rubylight — Monitor or input session · Work: request pending"
        );
        assert!(
            !tooltip_text_with_work(None, Status::Idle, None, Some(pending)).contains("approval")
        );
        assert_eq!(
            tooltip_text_with_work(
                None,
                Status::Idle,
                None,
                Some(WorkStatus {
                    approval_required: true,
                    ..pending
                }),
            ),
            "Rubylight — Work: request pending, further approval at PC"
        );
        assert_eq!(
            with_mnemonic("Disconnect Work", Action::DisconnectWork),
            "&Disconnect Work"
        );
        assert_eq!(
            with_mnemonic(
                "Disconnect Work\tCtrl+Alt+Shift+End",
                Action::DisconnectWork,
            ),
            "&Disconnect Work\tCtrl+Alt+Shift+End"
        );
    }

    #[test]
    fn show_workstation_is_idempotent_when_idle_and_does_not_touch_notices() {
        assert!(confirm_destructive(Action::DisconnectWork));
        let before_due = notices_due();
        show_workstation(None);
        assert_eq!(APP.lock().unwrap().work, None);
        assert_eq!(notices_due(), before_due);
        let work = WorkStatus {
            controller: true,
            ..Default::default()
        };
        show_workstation(Some(work));
        assert_eq!(APP.lock().unwrap().work, Some(work));
        show_workstation(Some(work));
        assert_eq!(APP.lock().unwrap().work, Some(work));
        show_workstation(None);
        assert_eq!(APP.lock().unwrap().work, None);
        assert_eq!(notices_due(), before_due);
    }
}
