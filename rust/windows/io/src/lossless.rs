//! Lossless Scaling on this PC: where it is, its settings file, and the
//! window and keyboard steps that start scaling a game.

use std::path::{Path, PathBuf};
use windows::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VIRTUAL_KEY,
        },
        WindowsAndMessaging::{
            BringWindowToTop, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow,
            GetWindowLongPtrW, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic,
            IsWindowVisible, SW_RESTORE, SW_SHOWMINNOACTIVE, SetForegroundWindow, ShowWindow,
            WS_EX_TOOLWINDOW,
        },
    },
};

pub const PROCESSES: [&str; 2] = ["LosslessScaling.exe", "Lossless Scaling.exe"];

/// Inputs to Vibepollo's CPU normalization and Windows-process penalty.
pub fn scoring_environment() -> (u32, Option<String>) {
    use windows::Win32::System::SystemInformation::{
        GetSystemInfo, GetWindowsDirectoryW, SYSTEM_INFO,
    };
    let mut system = SYSTEM_INFO::default();
    let mut directory = [0u16; 260];
    // SAFETY: both output buffers are valid for the synchronous calls, and the directory slice
    // carries its capacity.
    let length = unsafe {
        GetSystemInfo(&mut system);
        GetWindowsDirectoryW(Some(&mut directory)) as usize
    };
    (
        system.dwNumberOfProcessors.max(1),
        (length > 0 && length < directory.len())
            .then(|| String::from_utf16_lossy(&directory[..length])),
    )
}

fn program_in(folder: &Path) -> Option<PathBuf> {
    let direct = PROCESSES
        .iter()
        .map(|name| folder.join(name))
        .find(|p| p.is_file());
    direct.or_else(|| {
        std::fs::read_dir(folder)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .find_map(|sub| {
                PROCESSES
                    .iter()
                    .map(|name| sub.join(name))
                    .find(|p| p.is_file())
            })
    })
}
/// The Lossless Scaling program: `configured` (the program or its folder)
/// when set, else the running copy, a Steam library or the usual folders.
/// A configured path that does not exist is not replaced by a guess.
pub fn program(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim().trim_matches('"');
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return if path.is_file() {
            Some(path)
        } else {
            program_in(&path)
        };
    }
    if let Some(running) = crate::process::processes().ok().and_then(|list| {
        list.into_iter()
            .find(|p| PROCESSES.iter().any(|n| p.name.eq_ignore_ascii_case(n)))
            .and_then(|p| crate::process::image_path(p.pid))
    }) {
        return Some(PathBuf::from(running));
    }
    let mut folders: Vec<PathBuf> = vec![];
    for root in crate::steam::roots() {
        let Some(apps) = butterpollo_session::steam::steamapps(&root) else {
            continue;
        };
        folders.push(apps.join("common"));
        if let Ok(text) = std::fs::read_to_string(apps.join("libraryfolders.vdf")) {
            let folders_vdf = butterpollo_session::steam::Vdf::parse(&text);
            let list = folders_vdf.get("libraryfolders").unwrap_or(&folders_vdf);
            for (_, folder) in list.entries() {
                if let Some(path) = folder
                    .get("path")
                    .or(Some(folder))
                    .and_then(butterpollo_session::steam::Vdf::text)
                {
                    folders.push(Path::new(path).join("steamapps").join("common"));
                }
            }
        }
    }
    let user = crate::process::user_environment().unwrap_or_default();
    for variable in ["PROGRAMFILES", "PROGRAMFILES(X86)"] {
        if let Some(folder) = std::env::var_os(variable) {
            folders.push(PathBuf::from(folder));
        }
    }
    if let Some(local) = user.get("LOCALAPPDATA") {
        folders.push(PathBuf::from(local).join("Programs"));
    }
    folders
        .iter()
        .map(|folder| folder.join("Lossless Scaling"))
        .find_map(|folder| program_in(&folder))
}
/// The signed-in user's Lossless Scaling settings file.
pub fn settings_path() -> Option<PathBuf> {
    let user = crate::process::user_environment().ok()?;
    Some(
        PathBuf::from(user.get("LOCALAPPDATA")?)
            .join("Lossless Scaling")
            .join("settings.xml"),
    )
}
/// Visible top-level windows of `pid` on the signed-in user's input desktop.
pub fn windows_of(pid: u32) -> Vec<HWND> {
    crate::input::follow_input_desktop();
    struct Search {
        pid: u32,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: EnumWindows passes the `&mut Search` from windows_of as `data`, which outlives
        // the enumeration and is not otherwise used during it.
        unsafe {
            let search = &mut *(data.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == search.pid
                && IsWindowVisible(window).as_bool()
                && GetWindow(window, GW_OWNER).map_or(true, |owner| owner.is_invalid())
            {
                search.found.push(window);
            }
            windows::core::BOOL(1)
        }
    }
    let mut search = Search { pid, found: vec![] };
    // SAFETY: `search` outlives the synchronous EnumWindows call that reads it through `visit`.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&mut search as *mut Search) as isize));
    }
    search.found
}
/// Minimize `pid`'s windows without activating them.
pub fn minimize(pid: u32) {
    for window in windows_of(pid) {
        // SAFETY: ShowWindow only takes a window handle by value; a stale handle just fails.
        unsafe {
            let _ = ShowWindow(window, SW_SHOWMINNOACTIVE);
        }
    }
}
/// The top-level windows minimised now, by handle, on the input desktop.
pub fn minimized_windows() -> std::collections::BTreeSet<isize> {
    crate::input::follow_input_desktop();
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: EnumWindows passes the set from minimized_windows as `data`, which outlives the
        // enumeration and is not otherwise used during it. IsIconic takes the handle by value.
        unsafe {
            let found = &mut *(data.0 as *mut std::collections::BTreeSet<isize>);
            if IsIconic(window).as_bool() {
                found.insert(window.0 as isize);
            }
            windows::core::BOOL(1)
        }
    }
    let mut found = std::collections::BTreeSet::new();
    // SAFETY: `found` outlives the synchronous EnumWindows call that fills it through `visit`.
    unsafe {
        let _ = EnumWindows(
            Some(visit),
            LPARAM((&mut found as *mut std::collections::BTreeSet<isize>) as isize),
        );
    }
    found
}
/// The minimised windows that were not minimised `before` a display left.
fn newly_minimized(
    windows: impl IntoIterator<Item = isize>,
    minimized: impl Fn(isize) -> bool,
    before: &std::collections::BTreeSet<isize>,
) -> Vec<isize> {
    windows
        .into_iter()
        .filter(|window| !before.contains(window) && minimized(*window))
        .collect()
}
/// Bring back `pid`'s windows that a display's departure minimised, the last one
/// in front; true when there was one. Windows minimises what sits on a display
/// that is removed; a window already minimised `before` that was the user's doing.
pub fn restore_minimized(pid: u32, before: &std::collections::BTreeSet<isize>) -> bool {
    let minimized = newly_minimized(
        windows_of(pid).into_iter().map(|window| window.0 as isize),
        // SAFETY: IsIconic only takes a window handle by value; a stale handle just fails.
        |window| unsafe { IsIconic(HWND(window as _)).as_bool() },
        before,
    );
    for window in &minimized {
        to_front_quietly(HWND(*window as _));
    }
    !minimized.is_empty()
}
/// Whether a window of `pid` is in front now.
pub fn in_front(pid: u32) -> bool {
    crate::input::follow_input_desktop();
    let mut owner = 0;
    // SAFETY: GetForegroundWindow takes nothing, the handle goes by value (a stale one just
    // fails), and `owner` is a live out-pointer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut owner)) };
    owner != 0 && owner == pid
}
/// Bring `pid`'s main window to the front; true when it is in front.
pub fn focus(pid: u32) -> bool {
    let Some(window) = windows_of(pid).into_iter().next() else {
        return false;
    };
    to_front(window)
}
/// Pick the best window from top-level candidates (`window`, `minimized`, `eligible` — titled,
/// uncloaked, non-tool): prefers eligible+minimized, then eligible, then minimized, else first.
fn pick_focus_window<W: Copy>(
    windows: impl IntoIterator<Item = W>,
    inspect: impl Fn(W) -> (bool, bool),
) -> Option<W> {
    let items: Vec<(W, bool, bool)> = windows
        .into_iter()
        .map(|w| {
            let (minimized, eligible) = inspect(w);
            (w, minimized, eligible)
        })
        .collect();
    items
        .iter()
        .find(|&&(_, minimized, eligible)| eligible && minimized)
        .or_else(|| items.iter().find(|&&(_, _, eligible)| eligible))
        .or_else(|| items.iter().find(|&&(_, minimized, _)| minimized))
        .or_else(|| items.first())
        .map(|&(w, _, _)| w)
}
/// Bring `pid`'s minimised or main titled window to the front without tapping Alt,
/// matching the unowned top-level windows launch focus inspects; true when it is in front.
pub fn focus_quietly(pid: u32) -> bool {
    let Some(window) = pick_focus_window(windows_of(pid), |window| {
        // SAFETY: `window` is taken by value and `cloaked` is a live u32 out-pointer.
        unsafe {
            let minimized = IsIconic(window).as_bool();
            let titled = GetWindowTextLengthW(window) > 0;
            let tool = (GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0) != 0;
            let mut cloaked = 0u32;
            let _ =
                DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
            (minimized, titled && !tool && cloaked == 0)
        }
    }) else {
        return false;
    };
    to_front_quietly(window)
}
/// Bring `window` to the front, activated; true when it is in front.
pub(crate) fn to_front(window: HWND) -> bool {
    raise(window, 0x12)
}
/// [`to_front`] without an Alt tap, which an app that keeps the front would
/// take for its menu: a key with no meaning (unassigned virtual-key 0xE8)
/// gives this process the last input all the same.
pub fn to_front_quietly(window: HWND) -> bool {
    raise(window, 0xE8)
}
fn raise(window: HWND, tap: u16) -> bool {
    crate::input::follow_input_desktop();
    // SAFETY: these calls take window handles by value, and a stale handle just fails.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        // Windows lets the process that sent the last input take the
        // foreground; a key tap makes that this one.
        send(&[key(tap, false), key(tap, true)]);
        let _ = SetForegroundWindow(window);
        let _ = BringWindowToTop(window);
        GetForegroundWindow() == window
    }
}
fn key(code: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(code),
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn send(inputs: &[INPUT]) -> bool {
    let Some(_turn) = crate::workstation::approval::try_console_input() else {
        return false;
    };
    // SAFETY: `inputs` outlives the call, its length is passed by the slice, and the size is
    // INPUT's.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) as usize == inputs.len() };
    if sent {
        // Not somebody at the PC: the player's first tap still brings the pointer to the stream.
        butterpollo_input_policy::local_use::sent();
    }
    sent
}
/// Press `modifiers` and `code`, then release them in reverse.
pub fn press(modifiers: &[u16], code: u16) -> bool {
    crate::input::follow_input_desktop();
    let mut inputs: Vec<INPUT> = modifiers.iter().map(|m| key(*m, false)).collect();
    inputs.push(key(code, false));
    inputs.push(key(code, true));
    inputs.extend(modifiers.iter().rev().map(|m| key(*m, true)));
    send(&inputs)
}
#[cfg(test)]
mod tests {
    use super::*;
    /// A test must not type, so this only reads that the keys are noted as the host's.
    #[test]
    fn the_keys_for_a_window_are_not_somebody_at_the_pc() {
        let source = include_str!("lossless.rs");
        let send = source.split("\nfn send(").nth(1).unwrap();
        assert!(send[..send.find("\n}").unwrap()].contains("local_use::sent()"));
    }
    #[test]
    fn a_window_minimised_before_a_display_left_stays_down() {
        let before = [1, 2].into_iter().collect();
        // 1: the user's, before; 3: the departure's; 4: never minimised; 2 is gone.
        let minimized = |window| window == 1 || window == 3;
        assert_eq!(newly_minimized([1, 3, 4], minimized, &before), [3]);
    }
    #[test]
    fn focus_quietly_prefers_titled_uncloaked_windows_over_untitled_helpers() {
        // (id, minimized, eligible): 1 is an untitled DX/helper window ahead of 2 (titled game).
        let windows = [(1, false, false), (2, false, true)];
        assert_eq!(
            pick_focus_window(windows, |w| (w.1, w.2)).map(|w| w.0),
            Some(2)
        );
        // When both an untitled helper and a titled window exist and only the titled one is
        // minimised, pick the minimised titled window.
        let mixed = [(1, true, false), (2, true, true), (3, false, true)];
        assert_eq!(
            pick_focus_window(mixed, |w| (w.1, w.2)).map(|w| w.0),
            Some(2)
        );
        // If no titled window exists at all, fall back to a minimised or first candidate.
        assert_eq!(
            pick_focus_window([(1, false, false), (2, true, false)], |w| (w.1, w.2)).map(|w| w.0),
            Some(2)
        );
        assert_eq!(
            pick_focus_window(Vec::<(u32, bool, bool)>::new(), |w| (w.1, w.2)),
            None
        );
    }
}
