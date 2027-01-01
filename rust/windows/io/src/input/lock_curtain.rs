//! Raises the sign-in screen before the first virtual controller plugs in at the lock screen.
//!
//! The sign-in screen's touch keyboard (TabTip, running as SYSTEM) starts when a gamepad
//! arrives, and settles at its start whether it serves the sign-in screen in full: only when
//! the sign-in screen (LogonUI) is in front at that moment does it watch for gamepad A there,
//! which is what brings up the gamepad PIN numpad. Started while the lock screen's curtain
//! (the clock and picture, LockApp on the normal desktop) is in front, it never does, and the
//! numpad never comes for that touch keyboard's whole life.
//!
//! So when a stream's first controller would plug in while the curtain shows, the host first
//! lifts the curtain with a Ctrl tap (it types nothing) and waits for the sign-in screen to
//! come to the front; the controller plugs in once it has, or after a few seconds regardless.

use std::time::{Duration, Instant};

/// How long the host waits for the sign-in screen after lifting the curtain.
const RAISE_TIMEOUT: Duration = Duration::from_secs(4);
/// How often the host looks while it waits.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// Time for the sign-in screen to settle in front before the controller arrives.
const SETTLE: Duration = Duration::from_millis(400);
/// After a try, the host does not try again for this long (a curtain that would not lift).
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// The sign-in screen's top-level window class.
const LOGON_WINDOW_CLASS: &str = "LogonUI Logon Window";
/// The curtain's process.
const CURTAIN_PROCESS: &str = "LockApp.exe";

/// What is in front where input goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Front {
    /// The lock screen's curtain on the normal desktop.
    Curtain,
    /// The sign-in screen on the secure desktop.
    SignIn,
    /// Anything else.
    Other,
}

/// What is in front, from the input desktop's name, the foreground window's top-level class
/// and its process's file name.
pub(super) fn front(
    input_desktop: Option<&str>,
    class: Option<&str>,
    process: Option<&str>,
) -> Front {
    match input_desktop {
        Some(desktop) if desktop.eq_ignore_ascii_case("Winlogon") => {
            if class == Some(LOGON_WINDOW_CLASS) {
                Front::SignIn
            } else {
                Front::Other
            }
        }
        Some(desktop) if desktop.eq_ignore_ascii_case("Default") => {
            if process.is_some_and(|p| p.eq_ignore_ascii_case(CURTAIN_PROCESS)) {
                Front::Curtain
            } else {
                Front::Other
            }
        }
        _ => Front::Other,
    }
}

/// The first Windows build whose sign-in screen can have the gamepad PIN numpad (24H2).
const NUMPAD_BUILD: u32 = 26100;

/// Whether lifting the curtain can bring the numpad: only the service's host, which is SYSTEM,
/// sees the sign-in screen come. Any other would wait the whole time for nothing.
pub(super) fn can_help(system: bool, build: Option<u32>) -> bool {
    system && build.is_some_and(|build| build >= NUMPAD_BUILD)
}

/// When the host last lifted the curtain.
static LAST_TRY: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// Whether a try is due now, given when the last one was.
pub(super) fn try_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.duration_since(last) >= RETRY_AFTER)
}

/// Before the first controller plugs in: when the curtain is in front, lift it and wait for
/// the sign-in screen. Returns at once otherwise. This crate's tests only count the calls: a
/// PC that runs them may be locked.
#[cfg(windows)]
pub fn raise_sign_in_before_plug() {
    #[cfg(test)]
    tests::ASKED.with(|asked| asked.set(asked.get() + 1));
    let windows = crate::os_helpers::windows_build();
    if cfg!(test) || !can_help(crate::process::is_system(), windows) || look() != Front::Curtain {
        return;
    }
    {
        let mut last = LAST_TRY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        if !try_due(*last, now) {
            return;
        }
        *last = Some(now);
    }
    let started = Instant::now();
    let tapped = tap_ctrl();
    while started.elapsed() < RAISE_TIMEOUT {
        std::thread::sleep(LOOK_EVERY);
        if look() == Front::SignIn {
            std::thread::sleep(SETTLE);
            tracing::info!(
                waited_ms = started.elapsed().as_millis() as u64,
                "lifted the lock screen's curtain before plugging in the controller, so the sign-in screen's touch keyboard starts with the sign-in screen in front and offers the gamepad PIN numpad"
            );
            return;
        }
    }
    tracing::warn!(
        tapped,
        "the lock screen's curtain did not give way to the sign-in screen; plugging in the controller anyway (the gamepad PIN numpad may not come until the next sign-in)"
    );
}

/// Whether the sign-in screen's touch keyboard is of any use now: its numpad exists on this
/// Windows, this host may touch the sign-in screen, and somebody has to sign in. On an unlocked
/// PC no controller waits for that keyboard, and none is unplugged for it.
#[cfg(windows)]
pub(super) fn sign_in_matters() -> bool {
    #[cfg(test)]
    if let Some(matters) = super::keyboard_scale::tests::pc(|pc| pc.matters) {
        return matters;
    }
    can_help(
        crate::process::is_system(),
        crate::os_helpers::windows_build(),
    ) && (!crate::process::user_signed_in() || crate::process::session_locked().unwrap_or(false))
}

/// Whether the sign-in screen is in front where input goes now: a touch keyboard started now
/// serves it in full (the gamepad PIN numpad among it).
#[cfg(windows)]
pub(super) fn sign_in_in_front() -> bool {
    #[cfg(test)]
    if let Some(in_front) = super::keyboard_scale::tests::pc(|pc| pc.in_front) {
        return in_front;
    }
    look() == Front::SignIn
}

/// Presses and releases Ctrl where input goes now, the secure desktop included. It lifts the
/// curtain and types nothing into the PIN box. No other key, and not for other modules: this
/// also reaches the sign-in screen. On a thread of its own, so the caller's keeps its desktop.
#[cfg(windows)]
fn tap_ctrl() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL,
    };
    let send = |flags: KEYBD_EVENT_FLAGS| {
        let ki = KEYBDINPUT {
            wVk: VK_CONTROL,
            dwFlags: flags,
            ..Default::default()
        };
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki },
        };
        super::inject(&[input]) == 1
    };
    std::thread::spawn(move || {
        let Some(_turn) = crate::workstation::approval::try_console_input() else {
            return false;
        };
        let down = send(KEYBD_EVENT_FLAGS(0));
        std::thread::sleep(Duration::from_millis(40));
        let up = send(KEYEVENTF_KEYUP);
        // Not somebody at the PC.
        butterpollo_input_policy::local_use::sent();
        down && up
    })
    .join()
    .unwrap_or(false)
}

/// What is in front where input goes now.
#[cfg(windows)]
fn look() -> Front {
    let desktop = super::input_desktop_name();
    let (class, process) = super::on_input_desktop(foreground_class_and_process);
    front(desktop.as_deref(), class.as_deref(), process.as_deref())
}

/// The foreground window's top-level class and its process's file name.
#[cfg(windows)]
fn foreground_class_and_process() -> (Option<String>, Option<String>) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    };
    // SAFETY: GetForegroundWindow has no preconditions; a null window is handled below.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return (None, None);
    }
    // SAFETY: `foreground` came from GetForegroundWindow; GetAncestor tolerates a window that
    // has since closed, and none of these calls sends a message.
    let root = unsafe { GetAncestor(foreground, GA_ROOT) };
    let root = if root.0.is_null() { foreground } else { root };
    let mut buffer = [0u16; 256];
    // SAFETY: `buffer` is a live, writable buffer of the length passed.
    let copied = unsafe { GetClassNameW(root, &mut buffer) };
    let class = (copied > 0).then(|| String::from_utf16_lossy(&buffer[..copied as usize]));
    let mut pid = 0;
    // SAFETY: `pid` is a live out-pointer.
    unsafe { GetWindowThreadProcessId(root, Some(&mut pid)) };
    let process = crate::process::image_path(pid).map(|path| {
        path.rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_owned()
    });
    (class, process)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        /// How often this thread asked for the sign-in screen.
        pub(in crate::input) static ASKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn the_curtain_is_lockapp_in_front_on_the_normal_desktop() {
        assert_eq!(
            front(
                Some("Default"),
                Some("Windows.UI.Core.CoreWindow"),
                Some("LockApp.exe")
            ),
            Front::Curtain
        );
        assert_eq!(
            front(Some("default"), None, Some("lockapp.exe")),
            Front::Curtain
        );
        assert_eq!(
            front(Some("Default"), Some("Shell_TrayWnd"), Some("explorer.exe")),
            Front::Other
        );
    }

    #[test]
    fn the_sign_in_screen_is_logonui_in_front_on_the_secure_desktop() {
        assert_eq!(
            front(
                Some("Winlogon"),
                Some(LOGON_WINDOW_CLASS),
                Some("LogonUI.exe")
            ),
            Front::SignIn
        );
        assert_eq!(
            front(
                Some("Winlogon"),
                Some("Credential Dialog Xaml Host"),
                Some("consent.exe")
            ),
            Front::Other
        );
        assert_eq!(front(None, Some(LOGON_WINDOW_CLASS), None), Front::Other);
    }

    #[test]
    fn only_the_services_host_on_a_windows_with_the_numpad_lifts_the_curtain() {
        assert!(can_help(true, Some(26100)));
        assert!(can_help(true, Some(26200)));
        assert!(!can_help(false, Some(26200)), "sees no sign-in screen");
        assert!(!can_help(true, Some(19045)), "Windows 10");
        assert!(!can_help(true, Some(22631)), "Windows 11 23H2");
        assert!(!can_help(true, None));
    }

    #[test]
    fn a_try_waits_a_minute_after_the_last() {
        let now = Instant::now();
        assert!(try_due(None, now));
        assert!(!try_due(Some(now), now + Duration::from_secs(5)));
        assert!(try_due(Some(now), now + RETRY_AFTER));
    }
}
