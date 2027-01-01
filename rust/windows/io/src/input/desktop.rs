//! Input desktop attachment and scoped display work.

use super::*;

struct InputDesktop {
    original: HDESK,
    current: HDESK,
}
impl Drop for InputDesktop {
    fn drop(&mut self) {
        // SAFETY: The original desktop handle is borrowed from Windows; the owned current handle is closed after detaching.
        unsafe {
            // Windows refuses to close a handle while a thread is attached to it.
            let _ = SetThreadDesktop(self.original);
            let _ = CloseDesktop(self.current);
        }
    }
}
thread_local! {
    static INPUT_DESKTOP: std::cell::RefCell<Option<InputDesktop>> = const { std::cell::RefCell::new(None) };
}

/// Move the calling thread to the desktop that receives input, which is the
/// secure desktop while a UAC prompt or the lock screen shows. Only a host
/// running as SYSTEM may attach to it; elsewhere this fails harmlessly.
/// Returns whether the thread is now on the input desktop.
pub fn follow_input_desktop() -> bool {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    // SAFETY: The thread-local attachment owns every opened desktop handle, retains the attached one, and closes only detached handles.
    INPUT_DESKTOP.with_borrow_mut(|attachment| unsafe {
        let Ok(desktop) = OpenInputDesktop(
            DF_ALLOWOTHERACCOUNTHOOK,
            false,
            DESKTOP_ACCESS_FLAGS(windows::Win32::Foundation::GENERIC_ALL.0),
        ) else {
            return false;
        };
        let original = GetThreadDesktop(GetCurrentThreadId());
        let Ok(original) = original else {
            let _ = CloseDesktop(desktop);
            return false;
        };
        if SetThreadDesktop(desktop).is_err() {
            let _ = CloseDesktop(desktop);
            return false;
        }
        if let Some(attached) = attachment {
            let previous = std::mem::replace(&mut attached.current, desktop);
            let _ = CloseDesktop(previous);
        } else {
            *attachment = Some(InputDesktop {
                original,
                current: desktop,
            });
        }
        true
    })
}
fn desktop_name(desktop: HDESK) -> Option<String> {
    let mut name = [0u16; 256];
    // SAFETY: The desktop handle is live and the writable UTF-16 buffer is passed with its exact byte capacity.
    unsafe {
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )
    }
    .ok()?;
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..end]))
}
/// The desktop that receives input: "Default", or "Winlogon" while the lock
/// screen, the sign-in screen or a UAC prompt shows. None when this process
/// may not see it, as a host outside the service may not while Windows is locked.
pub fn input_desktop_name() -> Option<String> {
    // SAFETY: The opened desktop handle is used only while live and closed exactly once after querying its name.
    unsafe {
        let desktop =
            OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS).ok()?;
        let name = desktop_name(desktop);
        let _ = CloseDesktop(desktop);
        name
    }
}
fn thread_desktop_name() -> Option<String> {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    // Windows owns the thread's desktop handle; it is not closed here.
    // SAFETY: The current thread ID is valid; Windows owns the returned desktop handle.
    unsafe { GetThreadDesktop(GetCurrentThreadId()) }
        .ok()
        .and_then(desktop_name)
}
fn is_secure_desktop_result(
    opened: std::result::Result<Option<String>, windows::core::Error>,
    interactive_session: bool,
) -> bool {
    match opened {
        Ok(Some(name)) => !name.eq_ignore_ascii_case("default"),
        Ok(None) => false,
        Err(error) => {
            interactive_session
                && error.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult()
        }
    }
}
/// Whether Windows shows the lock screen, the sign-in screen or a UAC prompt.
pub fn secure_desktop_shown() -> bool {
    // SAFETY: The opened desktop handle is used only while live and closed exactly once after querying its name.
    let opened = unsafe {
        OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS).map(|desktop| {
            let name = desktop_name(desktop);
            let _ = CloseDesktop(desktop);
            name
        })
    };
    let interactive_session = crate::process::current_session().is_ok_and(|session| session != 0);
    is_secure_desktop_result(opened, interactive_session)
}
/// Whether the calling thread sees the windows of the player's desktop, after moving it back there
/// if it can. A pool's thread may still be on the secure desktop, where an earlier task followed the
/// input. Every other desktop's window looks gone from there.
pub(crate) fn on_players_desktop() -> bool {
    if secure_desktop_shown() {
        return false;
    }
    keep_on_input_desktop();
    is_players_desktop(thread_desktop_name().as_deref())
}
/// A supervision window must remain on the player's active desktop. Never
/// follow the input thread to a different desktop, such as a lock or UAC screen.
pub fn player_desktop_visible() -> bool {
    is_players_desktop(thread_desktop_name().as_deref())
        && is_players_desktop(input_desktop_name().as_deref())
}
fn is_players_desktop(thread: Option<&str>) -> bool {
    thread.is_some_and(|name| name.eq_ignore_ascii_case("default"))
}
/// Whether Windows refused display configuration to the calling thread's
/// desktop: SetDisplayConfig and QueryDisplayConfig answer ERROR_ACCESS_DENIED.
pub fn desktop_refused(error: &anyhow::Error) -> bool {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::raw_os_error)
            == Some(ERROR_ACCESS_DENIED.0 as i32)
            || cause
                .downcast_ref::<windows::core::Error>()
                .is_some_and(|error| error.code() == ERROR_ACCESS_DENIED.to_hresult())
    })
}
/// Whether a thread on desktop `thread` must move to `input` before
/// configuring displays: Windows refuses QueryDisplayConfig and
/// SetDisplayConfig ("access denied") to a thread on another desktop. A
/// desktop that cannot be named keeps the work where it is.
fn must_follow(thread: Option<&str>, input: Option<&str>) -> bool {
    matches!((thread, input), (Some(thread), Some(input)) if !thread.eq_ignore_ascii_case(input))
}
/// For threads that keep a display's layout: follow the input desktop to the
/// lock screen and back, moving only when it changed.
pub fn keep_on_input_desktop() {
    if must_follow(
        thread_desktop_name().as_deref(),
        input_desktop_name().as_deref(),
    ) {
        follow_input_desktop();
    }
}
/// Run `work` where the windows of the player's programs are, also while the lock screen or a UAC
/// prompt shows: from their desktop every other window looks closed. None if Windows refuses.
pub fn on_default_desktop<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
    if is_players_desktop(thread_desktop_name().as_deref()) {
        return Some(work());
    }
    let run = move || {
        // SAFETY: this new thread owns the opened desktop, has no windows, and lets go of it at
        // its end; a desktop that is still attached is not closed.
        unsafe {
            let desktop = OpenDesktopW(
                windows::core::w!("Default"),
                DF_ALLOWOTHERACCOUNTHOOK,
                false,
                windows::Win32::Foundation::GENERIC_ALL.0,
            )?;
            let _attached = InputDesktop {
                original: GetThreadDesktop(windows::Win32::System::Threading::GetCurrentThreadId())?,
                current: desktop,
            };
            SetThreadDesktop(desktop)?;
            windows::core::Result::Ok(work())
        }
    };
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("default-desktop".into())
            .spawn_scoped(scope, run)
            .map_err(windows::core::Error::from);
        worker.and_then(|worker| {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    })
    .inspect_err(|error| tracing::warn!(%error, "the player's desktop could not be reached"))
    .ok()
}
/// Run display configuration where Windows allows it. While the lock screen
/// or sign-in screen shows, that is only on its desktop, so the work runs on a
/// fresh thread attached there: a thread that ever owned a window, COM's
/// included, cannot change desktops. Otherwise it runs on the calling thread.
pub fn on_input_desktop<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    if !must_follow(
        thread_desktop_name().as_deref(),
        input_desktop_name().as_deref(),
    ) {
        return work();
    }
    let mut work = Some(work);
    let slot = &mut work;
    let done = std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("input-desktop".into())
            .spawn_scoped(scope, move || {
                if !follow_input_desktop() {
                    tracing::warn!("display work could not move to the input desktop");
                }
                slot.take().map(|work| work())
            });
        match worker {
            Ok(worker) => worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(error) => {
                tracing::warn!(%error, "display work could not start on the input desktop");
                None
            }
        }
    });
    match done {
        Some(done) => done,
        // The thread never started, so the work is still here.
        None => work.take().expect("unstarted display work")(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The lock screen has a desktop of its own, as this test's thread has here.
    #[test]
    fn the_players_windows_are_reached_from_another_desktop() {
        let work = || thread_desktop_name().unwrap();
        std::thread::spawn(move || {
            // SAFETY: a fresh thread without windows; it lets go of the desktop before closing it.
            let _attached = unsafe {
                let current = CreateDesktopW(
                    windows::core::w!("rubylight-another-desktop"),
                    windows::core::PCWSTR::null(),
                    None,
                    DESKTOP_CONTROL_FLAGS(0),
                    windows::Win32::Foundation::GENERIC_ALL.0,
                    None,
                )
                .unwrap();
                let thread = windows::Win32::System::Threading::GetCurrentThreadId();
                let original = GetThreadDesktop(thread).unwrap();
                SetThreadDesktop(current).unwrap();
                InputDesktop { original, current }
            };
            assert_eq!(work(), "rubylight-another-desktop");
            let there = on_default_desktop(work).unwrap();
            assert!(there.eq_ignore_ascii_case("default"), "{there}");
            assert_eq!(work(), "rubylight-another-desktop", "this thread stays");
        })
        .join()
        .unwrap();
        // Already there: on the calling thread.
        let me = std::thread::current().id();
        let same = on_default_desktop(|| std::thread::current().id() == me);
        assert_eq!(
            same,
            Some(is_players_desktop(thread_desktop_name().as_deref()))
        );
    }
    #[test]
    fn a_refused_desktop_is_told_apart_from_other_display_errors() {
        // As topology.rs reports it: the os error under the layout's context.
        let refused = anyhow::Error::from(std::io::Error::from_raw_os_error(5))
            .context("Windows refused the display layout (with modes: 5; routes: 1:0>1:4352)")
            .context("cannot activate the saved displays");
        assert!(desktop_refused(&refused));
        let hresult = anyhow::Error::from(windows::core::Error::from_hresult(
            windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult(),
        ))
        .context("cannot read the display layout");
        assert!(desktop_refused(&hresult));
        let invalid = anyhow::Error::from(std::io::Error::from_raw_os_error(87))
            .context("Windows refused the display layout");
        assert!(!desktop_refused(&invalid));
        assert!(!desktop_refused(&anyhow::anyhow!(
            "selected display is not connected"
        )));
    }
    #[test]
    #[ignore = "requires an unlocked Windows desktop"]
    fn input_desktop_handles_close_on_reattachment_and_thread_exit() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::*;
        if std::env::var_os("BUTTERPOLLO_DESKTOP_HANDLE_TEST").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "input::desktop::tests::input_desktop_handles_close_on_reattachment_and_thread_exit",
                    "--ignored",
                ])
                .env("BUTTERPOLLO_DESKTOP_HANDLE_TEST", "1")
                .creation_flags(CREATE_NO_WINDOW.0)
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let run = || {
            std::thread::spawn(|| {
                for _ in 0..8 {
                    assert!(follow_input_desktop());
                }
            })
            .join()
            .unwrap();
        };
        run();
        let handles = || {
            let mut count = 0;
            // SAFETY: GetCurrentProcess returns a valid pseudo-handle and count remains writable throughout the query.
            unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count).unwrap() };
            count
        };
        // A subprocess keeps unrelated parallel tests out of this measurement.
        let before = handles();
        for _ in 0..32 {
            run();
        }
        assert_eq!(handles(), before);
    }
    #[test]
    fn display_work_moves_only_to_a_different_named_input_desktop() {
        assert!(!must_follow(Some("Default"), Some("Default")));
        assert!(!must_follow(Some("Default"), Some("default")));
        assert!(must_follow(Some("Default"), Some("Winlogon")));
        assert!(must_follow(Some("Winlogon"), Some("Default")));
        // A host that may not open the lock screen's desktop stays put.
        assert!(!must_follow(Some("Default"), None));
        assert!(!must_follow(None, Some("Winlogon")));
    }
    #[test]
    fn only_a_thread_on_the_default_desktop_sees_the_players_windows() {
        assert!(is_players_desktop(Some("Default")));
        assert!(is_players_desktop(Some("default")));
        assert!(!is_players_desktop(Some("Winlogon")));
        assert!(!is_players_desktop(None));
    }
    #[test]
    fn display_work_returns_its_result_and_stays_on_the_caller_when_no_move_is_needed() {
        assert_eq!(on_input_desktop(|| 7), 7);
        let caller = std::thread::current().id();
        let ran_on = on_input_desktop(|| std::thread::current().id());
        if !must_follow(
            thread_desktop_name().as_deref(),
            input_desktop_name().as_deref(),
        ) {
            assert_eq!(ran_on, caller);
        }
        let borrowed = String::from("display");
        assert_eq!(on_input_desktop(|| borrowed.len()), 7);
    }
    #[test]
    fn secure_desktop_treats_access_denied_as_secure_only_in_interactive_sessions() {
        let access_denied = || {
            windows::core::Error::from_hresult(
                windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult(),
            )
        };
        let other_error = || {
            windows::core::Error::from_hresult(
                windows::Win32::Foundation::ERROR_INVALID_HANDLE.to_hresult(),
            )
        };
        assert!(!is_secure_desktop_result(Ok(Some("Default".into())), true));
        assert!(is_secure_desktop_result(Ok(Some("Winlogon".into())), true));
        assert!(is_secure_desktop_result(Ok(Some("Winlogon".into())), false));
        assert!(!is_secure_desktop_result(Ok(None), true));
        assert!(is_secure_desktop_result(Err(access_denied()), true));
        assert!(!is_secure_desktop_result(Err(access_denied()), false));
        assert!(!is_secure_desktop_result(Err(other_error()), true));
    }
}
