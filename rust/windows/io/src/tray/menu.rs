//! Native tray popup. A higher-integrity foreground window blocks the player's
//! controller software from sending mouse and keyboard input (Windows UIPI).
use super::*;
use crate::process::{Process, Target};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

pub(super) const MENU_TIMER: usize = 2;
const MENU_DATA: &str = "RUBYLIGHT_TRAY_MENU";
// Distinguish a choice from cancellation, startup errors and ordinary exit codes.
const CHOICE: u32 = 0x5740_0000;

pub(super) fn ends_popup(session_change: u32) -> bool {
    matches!(
        session_change,
        WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT | WTS_SESSION_LOGOFF
    )
}

#[derive(Serialize, Deserialize)]
enum Row {
    Separator,
    Text {
        label: String,
        id: usize,
        checked: bool,
    },
    Submenu(String, Vec<Row>),
}

// Only the host knows the mapping, including the exact game generation and
// bitrate values. Disabled entries never get a command number.
struct Command {
    action: Action,
    label: String,
}

fn rows(items: Vec<Item>, commands: &mut Vec<Command>) -> Vec<Row> {
    items
        .into_iter()
        .map(|item| match item {
            Item::Separator => Row::Separator,
            Item::Header(label) => Row::Text {
                label: status::menu_label(&label),
                id: 0,
                checked: false,
            },
            Item::Entry {
                label,
                action,
                enabled,
                checked,
            } => {
                let text = with_mnemonic(&label, action);
                let id = if enabled {
                    commands.push(Command { action, label });
                    commands.len()
                } else {
                    0
                };
                Row::Text {
                    label: text,
                    id,
                    checked,
                }
            }
            Item::Submenu { label, items } => {
                Row::Submenu(status::menu_label(&label), rows(items, commands))
            }
        })
        .collect()
}

unsafe fn populate(menu: HMENU, rows: &[Row]) {
    // SAFETY: Caller owns the popup; labels stay live through AppendMenuW and submenus free with parent.
    unsafe {
        for row in rows {
            let (flags, id, label) = match row {
                Row::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    continue;
                }
                Row::Text { label, id, checked } => (
                    MF_STRING
                        | if *id == 0 {
                            MF_GRAYED
                        } else {
                            MENU_ITEM_FLAGS(0)
                        }
                        | if *checked {
                            MF_CHECKED
                        } else {
                            MENU_ITEM_FLAGS(0)
                        },
                    *id,
                    label,
                ),
                Row::Submenu(label, children) => {
                    let Ok(sub) = CreatePopupMenu() else { continue };
                    populate(sub, children);
                    (MF_POPUP, sub.0 as usize, label)
                }
            };
            let text: Vec<u16> = label.encode_utf16().chain(Some(0)).collect();
            if AppendMenuW(menu, flags, id, PCWSTR(text.as_ptr())).is_err() && flags == MF_POPUP {
                let _ = DestroyMenu(HMENU(id as *mut _));
            }
        }
    }
}

unsafe fn track(hwnd: HWND, point: POINT, rows: &[Row]) -> Result<u32> {
    enable_dark_menus(true);
    // SAFETY: The calling thread owns hwnd and this popup for the entire modal loop.
    unsafe {
        let menu = CreatePopupMenu()?;
        populate(menu, rows);
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let id = TrackPopupMenu(menu, flags, point.x, point.y, None, hwnd, None).0;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        Ok(id as u32)
    }
}

unsafe extern "system" fn menu_window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: `run_menu` pins `Cell<bool>` on its stack for `track()` and clears GWLP_USERDATA.
    unsafe {
        if msg == WM_WTSSESSION_CHANGE && ends_popup(w.0 as u32) {
            let cancelled = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Cell<bool>;
            if !cancelled.is_null() {
                (*cancelled).set(true);
            }
            let _ = EndMenu();
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn prepare_menu_window(point: POINT, enable_dark: impl FnOnce()) -> Result<(HWND, bool)> {
    // Opt into dark menus before creating the first window (needed on Windows 10 1809).
    enable_dark();
    // SAFETY: Invisible top-level window placed at `point` for mixed-DPI monitor matching.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(menu_window),
            hInstance: HINSTANCE(module.0),
            lpszClassName: w!("ButterpolloTrayMenu"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            bail!("cannot register tray popup window");
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("ButterpolloTrayMenu"),
            w!("Rubylight"),
            WS_POPUP,
            point.x,
            point.y,
            0,
            0,
            None,
            None,
            Some(HINSTANCE(module.0)),
            None,
        )?;
        Ok((
            hwnd,
            WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_ok(),
        ))
    }
}

/// One popup in the player's session. No profile, service or action dispatch.
pub fn run_menu() -> Result<u32> {
    let (x, y, rows): (i32, i32, Vec<Row>) = serde_json::from_str(&std::env::var(MENU_DATA)?)?;
    let point = POINT { x, y };
    let (hwnd, registered) = prepare_menu_window(point, || enable_dark_menus(true))?;
    let cancelled = Cell::new(false);
    // SAFETY: `cancelled` stays pinned on this stack for `track`; unregister and destroy below.
    let result = unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            (&cancelled as *const Cell<bool>) as isize,
        );
        let result = track(hwnd, point, &rows);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        if registered {
            let _ = WTSUnRegisterSessionNotification(hwnd);
        }
        let _ = DestroyWindow(hwnd);
        result
    };
    Ok(CHOICE.wrapping_add(if cancelled.get() { 0 } else { result? }))
}

struct Pending<P = Process> {
    process: P,
    point: POINT,
    commands: Vec<Command>,
}

enum Phase<P = Process> {
    Idle,
    Helper(Pending<P>),
    /// `(is_question, cancelled)` while an in-process menu or host `MessageBoxW` runs.
    Modal(bool, bool),
}

pub(super) struct Popup<P = Process> {
    phase: Phase<P>,
    closed: bool,
    launch_error: Option<String>,
    crash: Option<String>,
}

impl<P> Default for Popup<P> {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            closed: false,
            launch_error: None,
            crash: None,
        }
    }
}

enum Click<P> {
    Focus,
    Ignore,
    Open(Option<Pending<P>>),
}
enum Poll {
    Wait,
    Stop,
    Action(Action, Option<String>),
    Fallback(POINT, Option<String>),
}
enum Dismiss<P> {
    Nothing,
    Kill(Pending<P>),
    EndMenu,
    CloseQuestion,
}

fn dedup(slot: &mut Option<String>, cause: String) -> bool {
    if slot.as_deref() == Some(cause.as_str()) {
        return false;
    }
    *slot = Some(cause);
    true
}

impl<P> Popup<P> {
    fn take_helper(&mut self) -> Pending<P> {
        let Phase::Helper(old) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            unreachable!()
        };
        old
    }
    fn on_click(&mut self) -> Click<P> {
        if self.closed {
            return Click::Ignore;
        }
        match &self.phase {
            Phase::Modal(true, _) => Click::Focus,
            Phase::Modal(false, _) => Click::Ignore,
            Phase::Idle => Click::Open(None),
            Phase::Helper(_) => Click::Open(Some(self.take_helper())),
        }
    }
    fn on_launched(&mut self, pending: Pending<P>) -> Option<Pending<P>> {
        if self.closed {
            return Some(pending);
        }
        self.launch_error = None;
        self.phase = Phase::Helper(pending);
        None
    }
    fn note_launch_error(&mut self, error: &anyhow::Error) -> bool {
        dedup(&mut self.launch_error, format!("{error:#}"))
    }
    fn on_poll(&mut self, exit: impl FnOnce(&P) -> Result<Option<u32>>) -> Poll {
        let Phase::Helper(pending) = &self.phase else {
            return Poll::Stop;
        };
        let outcome = exit(&pending.process);
        if matches!(outcome, Ok(None)) {
            return Poll::Wait;
        }
        let pending = self.take_helper();
        let (cause, msg) = match outcome {
            Ok(Some(CHOICE)) => {
                self.crash = None;
                return Poll::Stop;
            }
            Ok(Some(code)) => match from_exit(&pending.commands, code) {
                Some(cmd) => {
                    self.crash = None;
                    return Poll::Action(cmd.action, extra_question(cmd));
                }
                None => (
                    format!("exit code {code:#x}"),
                    format!(
                        "the user's menu exited unexpectedly ({code:#x}), using the tray window"
                    ),
                ),
            },
            Err(error) => (
                format!("{error:#}"),
                format!("could not read the user's menu choice, using the tray window: {error:#}"),
            ),
            Ok(None) => unreachable!(),
        };
        Poll::Fallback(pending.point, dedup(&mut self.crash, cause).then_some(msg))
    }
    fn begin_modal(&mut self, question: bool) -> bool {
        if self.closed {
            return false;
        }
        self.phase = Phase::Modal(question, false);
        true
    }
    fn finish_modal(&mut self) -> bool {
        !matches!(
            std::mem::replace(&mut self.phase, Phase::Idle),
            Phase::Modal(_, true)
        ) && !self.closed
    }
    fn dismiss(&mut self, permanent: bool) -> Dismiss<P> {
        self.closed |= permanent;
        match &mut self.phase {
            Phase::Idle => Dismiss::Nothing,
            Phase::Helper(_) => Dismiss::Kill(self.take_helper()),
            Phase::Modal(question, cancelled) => {
                *cancelled = true;
                if *question {
                    Dismiss::CloseQuestion
                } else {
                    Dismiss::EndMenu
                }
            }
        }
    }
}

fn launch(hwnd: HWND, point: POINT, rows: &[Row], target: Target) -> Result<Process> {
    let exe = std::env::current_exe()?;
    let extras = [(
        MENU_DATA.into(),
        serde_json::to_string(&(point.x, point.y, rows))?,
    )]
    .into();
    let child = Process::spawn_before_resume(
        &exe,
        &["--tray-menu".into()],
        exe.parent(),
        target,
        &extras,
        true,
        |pid| {
            // SAFETY: The child exists (suspended) and is in our job; grant foreground
            // rights before ResumeThread so SetForegroundWindow cannot race.
            unsafe {
                let _ = AllowSetForegroundWindow(pid);
            }
        },
    )?;
    // SAFETY: Poll only while the popup exists; terminate the child if SetTimer fails.
    if unsafe { SetTimer(Some(hwnd), MENU_TIMER, 50, None) } == 0 {
        let _ = child.terminate();
        bail!("cannot watch the tray popup");
    }
    Ok(child)
}

fn from_exit(commands: &[Command], code: u32) -> Option<&Command> {
    selected(commands, code.checked_sub(CHOICE)?)
}

fn selected(commands: &[Command], id: u32) -> Option<&Command> {
    commands.get(id.checked_sub(1)? as usize)
}

fn extra_question(command: &Command) -> Option<String> {
    match command.action {
        // Fixed pages, live bitrate (clamped to the active stream), or already confirmed in host.
        Action::Open
        | Action::EnterPin
        | Action::PairDevice
        | Action::ShowUpdate
        | Action::ShowProblem
        | Action::RestoreSettings
        | Action::AdjustBitrateKbps(_)
        | Action::SetBitrateKbps(_)
        | Action::StopSessions
        | Action::QuitApp(_)
        | Action::Restart
        | Action::Quit => None,
        // A forged number must not trigger maintenance, cut off Work, or export settings.
        Action::CheckUpdates | Action::DisconnectWork | Action::BackupSettings => Some(format!(
            "{}?",
            command.label.split('\t').next().unwrap_or_default()
        )),
    }
}

unsafe fn prompt_window(hwnd: HWND, close: bool) -> bool {
    // SAFETY: Only queries and touches an owned modal MessageBoxW belonging to this thread.
    unsafe {
        let popup = GetWindow(hwnd, GW_ENABLEDPOPUP)
            .ok()
            .filter(|&w| !w.is_invalid() && w != hwnd)
            .or_else(|| {
                let last = GetLastActivePopup(hwnd);
                (!last.is_invalid() && last != hwnd).then_some(last)
            });
        let Some(dialog) = popup else { return false };
        if close {
            let no = GetDlgItem(Some(dialog), IDNO.0).map_or(0, |b| b.0 as isize);
            let _ = PostMessageW(
                Some(dialog),
                WM_COMMAND,
                WPARAM(IDNO.0 as usize),
                LPARAM(no),
            );
        } else {
            let _ = ShowWindow(dialog, SW_SHOW);
            let _ = BringWindowToTop(dialog);
            let _ = SetForegroundWindow(dialog);
        }
        true
    }
}

unsafe fn with_popup<R>(state: *mut State, f: impl FnOnce(&mut Popup) -> R) -> R {
    // SAFETY: `state` lives until the message loop ends; the borrow never crosses a modal call.
    let mut popup = unsafe { (*state).popup.borrow_mut() };
    f(&mut popup)
}

unsafe fn stop_helper(hwnd: HWND, old: Pending) {
    // SAFETY: Caller owns the tray window on this thread.
    unsafe {
        let _ = KillTimer(Some(hwnd), MENU_TIMER);
    }
    let _ = old.process.terminate();
}

unsafe fn confirm_and_send(hwnd: HWND, state: *mut State, action: Action, question: Question) {
    // SAFETY: Caller passes the live tray window and State on the tray thread;
    // `with_popup` borrows never cross `confirm_owned`.
    unsafe {
        let accepted = match question {
            Question::Skip => return,
            Question::None => !with_popup(state, |p| p.closed),
            Question::Ask(text) => {
                if !with_popup(state, |p| p.begin_modal(true)) {
                    return;
                }
                let yes = confirm_owned(Some(hwnd), &text);
                let kept = with_popup(state, Popup::finish_modal);
                kept && yes
            }
        };
        if accepted {
            let _ = (*state).sender.send(action);
        }
    }
}

unsafe fn run_fallback(
    hwnd: HWND,
    state: *mut State,
    point: POINT,
    rows: &[Row],
    commands: &[Command],
) {
    // SAFETY: Caller passes the live tray window and State on the tray thread;
    // `with_popup` borrows never cross the modal `track` or `confirm_and_send` calls.
    unsafe {
        if !with_popup(state, |p| p.begin_modal(false)) {
            return;
        }
        let tracked = track(hwnd, point, rows);
        if !with_popup(state, Popup::finish_modal) {
            return;
        }
        if let Ok(id) = tracked
            && let Some(command) = selected(commands, id)
        {
            let question = destructive_question(command.action);
            confirm_and_send(hwnd, state, command.action, question);
        }
    }
}

/// The caller passes the live tray window and its State. Never borrow State
/// over a call that can re-enter the window procedure.
pub(super) unsafe fn show_context_menu(hwnd: HWND, state: *mut State, point: POINT) {
    // SAFETY: The tray owns State until its message loop exits; every `with_popup`
    // borrow finishes before any Win32 call that can re-enter `window()`.
    unsafe {
        match with_popup(state, Popup::on_click) {
            Click::Focus => {
                let _ = prompt_window(hwnd, false);
                return;
            }
            Click::Ignore => return,
            Click::Open(Some(old)) => stop_helper(hwnd, old),
            Click::Open(None) => {}
        }
        let mut commands = Vec::new();
        let rows = rows(app().menu((*state).hide_controls), &mut commands);
        let attempt = match user_helper_target() {
            Ok(None) => None,
            Ok(Some(target)) => Some(launch(hwnd, point, &rows, target)),
            Err(error) => Some(Err(error)),
        };
        if let Some(result) = attempt {
            match result {
                Ok(process) => {
                    let pending = Pending {
                        process,
                        point,
                        commands,
                    };
                    if let Some(aborted) = with_popup(state, |p| p.on_launched(pending)) {
                        stop_helper(hwnd, aborted);
                    }
                    return;
                }
                Err(error) => {
                    if with_popup(state, |p| p.note_launch_error(&error)) {
                        tracing::warn!(%error, "could not start the user's menu, using the tray window");
                    }
                }
            }
        }
        run_fallback(hwnd, state, point, &rows, &commands);
    }
}

pub(super) unsafe fn poll(hwnd: HWND, state: *mut State) {
    // SAFETY: Only the tray thread polls the pending helper; every `with_popup`
    // borrow finishes before modal confirmation or fallback tracking.
    unsafe {
        let outcome = with_popup(state, |p| p.on_poll(Process::exit_code));
        if matches!(outcome, Poll::Wait) {
            return;
        }
        let _ = KillTimer(Some(hwnd), MENU_TIMER);
        match outcome {
            Poll::Wait | Poll::Stop => {}
            Poll::Action(action, extra) => {
                let question = extra.map_or_else(|| destructive_question(action), Question::Ask);
                confirm_and_send(hwnd, state, action, question);
            }
            Poll::Fallback(point, warn) => {
                if let Some(message) = warn {
                    tracing::warn!("{message}");
                }
                let mut commands = Vec::new();
                let rows = rows(app().menu((*state).hide_controls), &mut commands);
                run_fallback(hwnd, state, point, &rows, &commands);
            }
        }
    }
}

pub(super) unsafe fn dismiss(hwnd: HWND, state: *mut State, permanent: bool) {
    // SAFETY: Only the tray thread updates popup state and dismisses its owned UI.
    unsafe {
        match with_popup(state, |p| p.dismiss(permanent)) {
            Dismiss::Nothing => {}
            Dismiss::Kill(old) => stop_helper(hwnd, old),
            Dismiss::EndMenu => {
                let _ = EndMenu();
            }
            Dismiss::CloseQuestion => {
                let _ = prompt_window(hwnd, true);
            }
        }
    }
}

#[cfg(test)]
mod tests;
