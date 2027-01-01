//! Native tray popup. A higher-integrity foreground window blocks the player's
//! controller software from sending mouse and keyboard input (Windows UIPI).
use super::*;
use crate::process::{Process, Target};
use serde::{Deserialize, Serialize};

pub(super) const MENU_TIMER: usize = 2;
const MENU_DATA: &str = "RUBYLIGHT_TRAY_MENU";
// Distinguish a choice from cancellation, startup errors and ordinary exit codes.
const CHOICE: u32 = 0x5740_0000;

fn menu_target(elevated: bool) -> Option<Target> {
    elevated.then_some(Target::User { elevated: false })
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
    // SAFETY: The caller owns the popup. Each label stays alive through AppendMenuW
    // and each successfully attached submenu is freed with its parent.
    unsafe {
        for row in rows {
            let (flags, id, label) = match row {
                Row::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    continue;
                }
                Row::Text { label, id, checked } => {
                    let mut flags = MF_STRING;
                    if *id == 0 {
                        flags |= MF_GRAYED;
                    }
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    (flags, *id, label)
                }
                Row::Submenu(label, children) => {
                    let Ok(submenu) = CreatePopupMenu() else {
                        continue;
                    };
                    populate(submenu, children);
                    (MF_POPUP, submenu.0 as usize, label)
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
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        Ok(id as u32)
    }
}

/// One popup in the player's session. No profile, service or action dispatch.
pub fn run_menu() -> Result<u32> {
    let (x, y, rows): (i32, i32, Vec<Row>) = serde_json::from_str(&std::env::var(MENU_DATA)?)?;
    // SAFETY: An invisible top-level window of a system class, owned and
    // destroyed by this thread. TrackPopupMenu runs its own message loop.
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Rubylight"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?;
        let result = track(hwnd, POINT { x, y }, &rows);
        let _ = DestroyWindow(hwnd);
        Ok(CHOICE.wrapping_add(result?))
    }
}

pub(super) struct Pending {
    process: Process,
    commands: Vec<Command>,
}

fn launch(hwnd: HWND, point: POINT, rows: &[Row], target: Target) -> Result<Process> {
    let data = serde_json::to_string(&(point.x, point.y, rows))?;
    let child = Process::spawn(
        &std::env::current_exe()?,
        &["--tray-menu".into()],
        None,
        target,
        &[(MENU_DATA.into(), data)].into(),
        true,
    )?;
    // SAFETY: The child is still owned by this job. Poll only while the popup
    // exists so the tray keeps dispatching notifications and shutdown messages.
    unsafe {
        let _ = AllowSetForegroundWindow(child.pid);
        if SetTimer(Some(hwnd), MENU_TIMER, 50, None) == 0 {
            bail!("cannot watch the tray popup");
        }
    }
    Ok(child)
}

fn from_exit(commands: &[Command], code: u32) -> Option<&Command> {
    selected(commands, code.checked_sub(CHOICE)?)
}

fn selected(commands: &[Command], id: u32) -> Option<&Command> {
    commands.get(id.checked_sub(1)? as usize)
}

/// The caller passes the live tray window and its State. Never borrow State
/// over a call that can re-enter the window procedure.
pub(super) unsafe fn show_context_menu(hwnd: HWND, state: *mut State, point: POINT) {
    // SAFETY: The tray owns State until its message loop exits.
    unsafe {
        if (*state).popup.is_some() {
            return;
        }
        let mut commands = Vec::new();
        let items = app().menu((*state).hide_controls);
        let rows = rows(items, &mut commands);
        if let Some(target) = menu_target(crate::process::elevated().unwrap_or(true)) {
            match launch(hwnd, point, &rows, target) {
                Ok(process) => {
                    (*state).popup = Some(Pending { process, commands });
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "could not start the user's menu, using the tray window")
                }
            }
        }
        if let Ok(id) = track(hwnd, point, &rows)
            && let Some(command) = selected(&commands, id)
            && confirm_destructive_owned(Some(hwnd), command.action)
        {
            let _ = (*state).sender.send(command.action);
        }
    }
}

fn extra_question(command: &Command) -> Option<String> {
    match command.action {
        // Only open fixed pages in the player's own browser.
        Action::Open
        | Action::EnterPin
        | Action::PairDevice
        | Action::ShowUpdate
        | Action::ShowProblem
        | Action::RestoreSettings => None,
        // Already confirmed in the host, with a fresh check of the game.
        Action::StopSessions | Action::QuitApp(_) | Action::Restart | Action::Quit => None,
        // A forged number must not change host state or export settings.
        Action::AdjustBitrateKbps(_) | Action::SetBitrateKbps(_) => {
            Some(format!("Live bitrate: {}?", command.label))
        }
        Action::CheckUpdates | Action::DisconnectWork | Action::BackupSettings => Some(format!(
            "{}?",
            command.label.split('\t').next().unwrap_or_default()
        )),
    }
}

pub(super) unsafe fn poll(hwnd: HWND, state: *mut State) {
    // SAFETY: Only the tray thread accesses the pending job. Take the result
    // before showing a reentrant message box so a choice is consumed once.
    unsafe {
        let Some(popup) = &(*state).popup else { return };
        let code = match popup.process.exit_code() {
            Ok(None) => return,
            Ok(Some(code)) => code,
            Err(error) => {
                tracing::warn!(%error, "could not read the user's menu choice");
                0
            }
        };
        let _ = KillTimer(Some(hwnd), MENU_TIMER);
        let Some(popup) = (*state).popup.take() else {
            return;
        };
        let Some(command) = from_exit(&popup.commands, code) else {
            return;
        };
        let confirmed = match extra_question(command) {
            Some(text) => confirm_owned(Some(hwnd), &text),
            None => confirm_destructive_owned(Some(hwnd), command.action),
        };
        if confirmed {
            let _ = (*state).sender.send(command.action);
        }
    }
}

#[cfg(test)]
mod tests;
