//! Worker-side selection of visible top-level main windows
//! of a pinned approved process on the verified child thread desktop.
//!
//! Selection is read-only and worker-local: it enumerates only the verified
//! current thread desktop with a bounded callback, rejects ambiguous, disabled,
//! non-root or changed windows, and returns a normal [`BoundWindow`] through
//! [`WorkerIdentity::bind_window`]. It accepts no HWND or PID, reads no window
//! titles or paths, sends no window messages, logs no identifiers, never
//! changes focus or desktop state, and has no fallback window. Two observations
//! are bracketed by fresh desktop and process guards.
//!
//! [`WorkerIdentity::application_windows`] lists several windows instead. There a
//! window that can't be shown or proven is left out and never hides the others.

use super::{
    BoundEvidence, BoundProcess, BoundWindow, WorkerEvidence, WorkerIdentity,
    desktop_receives_input, user_object_name, valid_process_pid, validate_bound_process_evidence,
    validate_worker_evidence,
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM},
        System::{
            StationsAndDesktops::{EnumDesktopWindows, GetThreadDesktop, HDESK},
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                GA_ROOTOWNER, GW_OWNER, GetAncestor, GetWindow, GetWindowThreadProcessId, IsIconic,
                IsWindowVisible,
            },
        },
    },
    core::BOOL,
};

const MAX_DESKTOP_WINDOWS: usize = 4096;

#[derive(Clone, PartialEq, Eq)]
struct ThreadDesktopGuard {
    handle: usize,
    name: String,
    receives_input: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WindowProbe {
    handle: usize,
    pid: u32,
    thread_id: u32,
    visible: bool,
    root_owner: usize,
    enabled: bool,
    minimized: bool,
    /// It belongs to a window that takes no input meanwhile, as a modal dialog does.
    blocks_owner: bool,
    /// Windows shows it and allows its capture.
    presentable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowDecision {
    Skip,
    Candidate,
}

/// The windows of a program that can be shown, each group in the order of the handles.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shown {
    main: Vec<usize>,
    dialogs: Vec<usize>,
}

/// The windows of one approved process.
#[derive(Default)]
pub struct ApplicationWindows {
    /// The independent ones. One that a dialog blocks is among them.
    pub main: Vec<BoundWindow>,
    /// The dialogs that block another window of the process.
    pub dialogs: Vec<BoundWindow>,
    /// Handles that were there but changed or closed during each look. Nothing of them may
    /// be shown.
    pub unproven: Vec<usize>,
}

/// A window that moves or closes just now needs another look a moment later. A dialog that is
/// left out for good would block its program without anything to see.
const LOOKS: usize = 3;
const LOOK_AGAIN: Duration = Duration::from_millis(10);

struct ApplicationScan {
    expected_pid: u32,
    seen: usize,
    candidate: Option<usize>,
    collect: Option<Shown>,
    ambiguous: bool,
    failure: Option<&'static str>,
}

impl ApplicationScan {
    fn new(expected_pid: u32) -> Self {
        Self {
            expected_pid,
            seen: 0,
            candidate: None,
            collect: None,
            ambiguous: false,
            failure: None,
        }
    }

    fn fail(&mut self, message: &'static str) {
        if self.failure.is_none() {
            self.failure = Some(message);
        }
    }

    fn visit(&mut self, window: WindowProbe) -> bool {
        if self.failure.is_some() || self.ambiguous {
            return false;
        }
        if self.seen >= MAX_DESKTOP_WINDOWS {
            self.fail("workstation desktop window enumeration exceeded its bound");
            return false;
        }
        self.seen += 1;
        if let Some(shown) = &mut self.collect {
            collect_window(&window, self.expected_pid, shown);
            return true;
        }
        match classify_window(&window, self.expected_pid) {
            Ok(WindowDecision::Skip) => true,
            Ok(WindowDecision::Candidate) => {
                if self.candidate.is_some() {
                    self.ambiguous = true;
                    false
                } else {
                    self.candidate = Some(window.handle);
                    true
                }
            }
            Err(error) => {
                self.fail(error);
                false
            }
        }
    }

    fn finish(self) -> std::result::Result<usize, &'static str> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if self.ambiguous {
            return Err("workstation application has multiple visible windows");
        }
        self.candidate
            .ok_or("workstation application has no visible window")
    }
}

impl WorkerIdentity {
    /// Pin each window of the exact approved process that can be shown on its own, and the
    /// dialogs that block one of them.
    pub fn application_windows(&self, process: &BoundProcess) -> Result<ApplicationWindows> {
        self.require_supervised_child()?;
        validate_application_identity(&self.evidence, &process.evidence)?;
        self.recheck_process(process)?;
        let name = application_desktop(&self.evidence)?;
        let before = observe_thread_desktop(name)?;
        let mut result = ApplicationWindows::default();
        for look in 0..LOOKS {
            if look > 0 {
                std::thread::sleep(LOOK_AGAIN);
            }
            let shown = application_handles(&before, name, process.pid())?;
            result = pin_each(shown, |handle, dialog| {
                let pin = self.bind_window(process, handle)?;
                if dialog {
                    ensure!(pin.is_dialog(), "workstation dialog lost its owner");
                } else {
                    pin.require_independent()?;
                }
                pin.recheck_worker(self)?;
                Ok(pin)
            });
            if result.unproven.is_empty() {
                break;
            }
        }
        let after = observe_thread_desktop(name)?;
        validate_thread_desktop_steady(&before, &after, name)?;
        self.recheck_process(process)?;
        Ok(result)
    }

    /// Select the one unambiguous visible top-level application window of a
    /// pinned approved process on this worker's verified thread desktop.
    ///
    /// The process and worker are freshly rechecked before and after two
    /// bounded desktop enumerations bracketed by thread-desktop guards. A
    /// missing, disabled, non-root, malformed, changed or multiple visible
    /// candidate (including owned or modal windows) is refused; there is no
    /// fallback. The returned binding is checked through
    /// [`BoundWindow::recheck_worker`] and [`BoundWindow::recheck`].
    pub fn application_window(&self, process: &BoundProcess) -> Result<BoundWindow> {
        validate_application_identity(&self.evidence, &process.evidence)?;
        let expected_desktop = application_desktop(&self.evidence)?.to_owned();
        self.recheck_process(process)?;
        let guard_before = observe_thread_desktop(&expected_desktop)?;
        let first = enumerate_application_window(&guard_before, &expected_desktop, process.pid())?;
        let window = self.bind_window(process, first)?;
        window.require_main_window()?;
        validate_application_observation(first, window.handle())?;
        window.recheck_worker(self)?;

        let guard_mid = observe_thread_desktop(&expected_desktop)?;
        validate_thread_desktop_steady(&guard_before, &guard_mid, &expected_desktop)?;
        let second = enumerate_application_window(&guard_mid, &expected_desktop, process.pid())?;
        validate_application_observation(window.handle(), second)?;

        let guard_after = observe_thread_desktop(&expected_desktop)?;
        validate_thread_desktop_steady(&guard_before, &guard_after, &expected_desktop)?;
        self.recheck_process(process)?;
        window.recheck()?;
        Ok(window)
    }
}

fn validate_application_identity(worker: &WorkerEvidence, process: &BoundEvidence) -> Result<()> {
    validate_bound_process_evidence(process, worker)?;
    application_desktop(worker)?;
    Ok(())
}

fn application_desktop(worker: &WorkerEvidence) -> Result<&str> {
    validate_worker_evidence(worker)?;
    ensure!(
        worker.desktop.thread_receives_input,
        "workstation application desktop is not interactive"
    );
    worker
        .desktop
        .thread_desktop
        .as_deref()
        .filter(|name| !name.is_empty() && !name.contains('\0'))
        .context("workstation application desktop identity is invalid")
}

fn validate_thread_desktop_guard(guard: &ThreadDesktopGuard, expected: &str) -> Result<()> {
    ensure!(
        valid_handle(guard.handle),
        "workstation worker desktop handle is malformed"
    );
    ensure!(
        !expected.is_empty() && !expected.contains('\0'),
        "workstation worker desktop expectation is invalid"
    );
    ensure!(
        !guard.name.is_empty() && !guard.name.contains('\0'),
        "workstation worker desktop name is invalid"
    );
    ensure!(
        guard.receives_input,
        "workstation worker desktop is not interactive"
    );
    ensure!(
        guard.name.eq_ignore_ascii_case(expected),
        "workstation worker desktop changed"
    );
    Ok(())
}

fn validate_thread_desktop_steady(
    expected: &ThreadDesktopGuard,
    fresh: &ThreadDesktopGuard,
    expected_name: &str,
) -> Result<()> {
    validate_thread_desktop_guard(expected, expected_name)?;
    validate_thread_desktop_guard(fresh, expected_name)?;
    ensure!(
        expected == fresh,
        "workstation worker desktop changed during window selection"
    );
    Ok(())
}

fn validate_application_observation(first: usize, second: usize) -> Result<()> {
    ensure!(
        valid_handle(first) && valid_handle(second),
        "workstation application window identity is malformed"
    );
    ensure!(
        first == second,
        "workstation application window changed during selection"
    );
    Ok(())
}

/// Prove each window. The others don't wait for one that can't be.
fn pin_each(shown: Shown, pin: impl Fn(usize, bool) -> Result<BoundWindow>) -> ApplicationWindows {
    let mut result = ApplicationWindows::default();
    let main = shown.main.into_iter().map(|handle| (handle, false));
    for (handle, dialog) in main.chain(shown.dialogs.into_iter().map(|handle| (handle, true))) {
        match pin(handle, dialog) {
            Ok(pin) if dialog => result.dialogs.push(pin),
            Ok(pin) => result.main.push(pin),
            Err(error) => {
                tracing::debug!("a window of Work is left out: {error:#}");
                result.unproven.push(handle);
            }
        }
    }
    result
}

/// Whether the window belongs to the process. Unclear is an error.
fn belongs(window: &WindowProbe, expected_pid: u32) -> std::result::Result<bool, &'static str> {
    if !valid_process_pid(expected_pid) {
        return Err("workstation application process identity is invalid");
    }
    if !valid_handle(window.handle) || window.thread_id == 0 || !valid_process_pid(window.pid) {
        return Err("workstation desktop window identity is unavailable");
    }
    if window.pid != expected_pid || !window.visible {
        return Ok(false);
    }
    if !valid_handle(window.root_owner) {
        return Err("workstation visible window root owner is unavailable");
    }
    Ok(true)
}

/// Menus, tooltips and palettes belong to a window without blocking it. They have no picture
/// of their own, and like a minimized window they must not hide the others. Neither must one
/// that Windows says nothing about: on a desktop in use some window always closes just then.
fn collect_window(window: &WindowProbe, expected_pid: u32, shown: &mut Shown) {
    if belongs(window, expected_pid) != Ok(true) || window.minimized || !window.presentable {
        return;
    }
    if window.root_owner == window.handle {
        shown.main.push(window.handle);
    } else if window.blocks_owner {
        shown.dialogs.push(window.handle);
    }
}

fn classify_window(
    window: &WindowProbe,
    expected_pid: u32,
) -> std::result::Result<WindowDecision, &'static str> {
    if !belongs(window, expected_pid)? {
        return Ok(WindowDecision::Skip);
    }
    if window.root_owner != window.handle {
        return Err("workstation visible window is not the application root owner");
    }
    if !window.enabled {
        return Err("workstation visible window is disabled");
    }
    Ok(WindowDecision::Candidate)
}

fn observe_thread_desktop(expected: &str) -> Result<ThreadDesktopGuard> {
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { GetCurrentThreadId() };
    // SAFETY: GetThreadDesktop returns a borrowed handle for this live thread
    // and does not change thread or desktop state.
    let desktop = unsafe { GetThreadDesktop(thread_id) }
        .context("workstation worker thread desktop is unavailable")?;
    ensure!(
        !desktop.is_invalid(),
        "workstation worker thread desktop is unavailable"
    );
    let borrowed = HANDLE(desktop.0);
    let name = user_object_name(borrowed)
        .context("workstation worker thread desktop name is unavailable")?;
    let receives_input = desktop_receives_input(borrowed);
    let guard = ThreadDesktopGuard {
        handle: desktop.0 as usize,
        name,
        receives_input,
    };
    validate_thread_desktop_guard(&guard, expected)?;
    Ok(guard)
}

fn enumerate_application_window(
    desktop: &ThreadDesktopGuard,
    expected_desktop: &str,
    expected_pid: u32,
) -> Result<usize> {
    let scan = scan_application(desktop, expected_desktop, expected_pid, false)?;
    scan.finish().map_err(anyhow::Error::msg)
}
fn application_handles(desktop: &ThreadDesktopGuard, name: &str, pid: u32) -> Result<Shown> {
    let mut shown = scan_application(desktop, name, pid, true)?
        .collect
        .context("missing windows")?;
    for handles in [&mut shown.main, &mut shown.dialogs] {
        handles.sort_unstable();
        ensure!(!handles.windows(2).any(|p| p[0] == p[1]));
    }
    Ok(shown)
}
fn scan_application(
    desktop: &ThreadDesktopGuard,
    expected_desktop: &str,
    expected_pid: u32,
    multi: bool,
) -> Result<ApplicationScan> {
    validate_thread_desktop_guard(desktop, expected_desktop)?;
    ensure!(
        valid_process_pid(expected_pid),
        "workstation application process identity is invalid"
    );
    scan_desktop(HDESK(desktop.handle as *mut c_void), expected_pid, multi)
}

fn scan_desktop(hdesk: HDESK, expected_pid: u32, multi: bool) -> Result<ApplicationScan> {
    let mut scan = ApplicationScan::new(expected_pid);
    if multi {
        scan.collect = Some(Shown::default());
    }
    // SAFETY: `hdesk` is the borrowed desktop handle of this thread, the
    // enumeration is synchronous, and `scan` outlives the callback call. The
    // callback catches panics and only reads window metadata.
    let result = unsafe {
        EnumDesktopWindows(
            Some(hdesk),
            Some(visit_application_window),
            LPARAM((&mut scan as *mut ApplicationScan) as isize),
        )
    };
    if let Some(error) = scan.failure {
        anyhow::bail!("{error}");
    }
    if scan.ambiguous {
        anyhow::bail!("workstation application has multiple visible windows");
    }
    result.context("cannot enumerate workstation desktop windows")?;
    Ok(scan)
}

unsafe extern "system" fn visit_application_window(window: HWND, lparam: LPARAM) -> BOOL {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: EnumDesktopWindows passes the live `&mut ApplicationScan`
        // pointer from `enumerate_application_window` for this synchronous
        // callback, and no other reference to it exists during enumeration.
        let scan = unsafe { &mut *(lparam.0 as *mut ApplicationScan) };
        let handle = window.0 as usize;
        if !valid_handle(handle) && scan.collect.is_none() {
            scan.fail("workstation desktop window handle is invalid");
            return false;
        }
        let mut pid = 0u32;
        // SAFETY: `window` is supplied by EnumDesktopWindows, `pid` is a live
        // local out-pointer, and the call only reads owner metadata.
        let thread_id = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if (thread_id == 0 || !valid_process_pid(pid)) && scan.collect.is_none() {
            scan.fail("workstation desktop window identity is unavailable");
            return false;
        }
        // Only query visibility and owner metadata for the chosen process.
        // SAFETY: IsWindowVisible takes a window handle by value.
        let visible = pid == scan.expected_pid && unsafe { IsWindowVisible(window) }.as_bool();
        let (mut blocks_owner, mut presentable) = (false, false);
        let (root, enabled, minimized) = if visible {
            // An owned dialog may be the only visible window. GA_ROOT alone
            // would treat it as a main window if its owner were hidden.
            // SAFETY: GetAncestor reads the owner chain without sending messages.
            let root = unsafe { GetAncestor(window, GA_ROOTOWNER) };
            // SAFETY: IsWindowEnabled takes a window handle by value and only
            // reads its enabled state.
            let enabled = unsafe { IsWindowEnabled(window) }.as_bool();
            // SAFETY: IsIconic takes a window handle by value and only reads its state.
            let minimized = unsafe { IsIconic(window) }.as_bool();
            let root = if root.is_invalid() {
                0
            } else {
                root.0 as usize
            };
            if scan.collect.is_some() {
                blocks_owner = blocks_its_owner(window, pid);
                presentable = super::window::presentable(window, root != handle);
            }
            (root, enabled, minimized)
        } else {
            (handle, true, false)
        };
        scan.visit(WindowProbe {
            handle,
            pid,
            thread_id,
            visible,
            root_owner: root,
            enabled,
            minimized,
            blocks_owner,
            presentable,
        })
    }));
    match outcome {
        Ok(continue_enumeration) => continue_enumeration.into(),
        Err(_) => {
            // SAFETY: The same live `&mut ApplicationScan` pointer is still
            // valid in the catch handler; `fail` only stores a static message.
            let scan = unsafe { &mut *(lparam.0 as *mut ApplicationScan) };
            scan.fail("workstation desktop window enumeration panicked");
            false.into()
        }
    }
}

/// Whether another window of the same process owns this one and takes no input.
fn blocks_its_owner(window: HWND, pid: u32) -> bool {
    // SAFETY: these queries take window handles by value and read their state only. `owner_pid`
    // is a live local out-pointer.
    unsafe {
        let Ok(owner) = GetWindow(window, GW_OWNER) else {
            return false;
        };
        let mut owner_pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut owner_pid)) != 0
            && owner_pid == pid
            && !IsWindowEnabled(owner).as_bool()
    }
}

fn valid_handle(handle: usize) -> bool {
    handle != 0 && handle <= isize::MAX as usize
}

#[cfg(test)]
mod tests {
    use super::super::{DesktopEvidence, LogonEvidence, ProcessEvidence, TokenEvidence};
    use super::*;
    use crate::test_support::refuses_each;

    const PID: u32 = 5050;

    fn valid_worker() -> WorkerEvidence {
        WorkerEvidence {
            parent: 1,
            child: 2,
            process: ProcessEvidence {
                pid: 4242,
                created: 0x1234_5678,
                session_id: 2,
            },
            token: TokenEvidence {
                account_sid: "S-1-5-21-1000-2000-3000-1001".into(),
                authentication_id: 0x1122_3344,
                session_id: 2,
                elevated: false,
                primary: true,
            },
            logon: LogonEvidence {
                session_id: 2,
                time: 0x9876_5432,
            },
            parent_logon: LogonEvidence {
                session_id: 1,
                time: 12345,
            },
            desktop: DesktopEvidence {
                window_station: Some("WinSta0".into()),
                window_station_visible: true,
                thread_desktop: Some("Default".into()),
                thread_receives_input: true,
                input_desktop: Some("Default".into()),
            },
        }
    }

    fn valid_bound(worker: &WorkerEvidence) -> BoundEvidence {
        BoundEvidence {
            process: ProcessEvidence {
                pid: PID,
                created: 0x8765_4321,
                session_id: worker.child,
            },
            token: TokenEvidence {
                account_sid: worker.token.account_sid.clone(),
                authentication_id: worker.token.authentication_id,
                session_id: worker.child,
                elevated: false,
                primary: true,
            },
        }
    }

    fn valid_probe(handle: usize) -> WindowProbe {
        WindowProbe {
            handle,
            pid: PID,
            thread_id: 0x22,
            visible: true,
            root_owner: handle,
            enabled: true,
            minimized: false,
            blocks_owner: false,
            presentable: true,
        }
    }

    fn list(probes: &[WindowProbe]) -> std::result::Result<Shown, &'static str> {
        let mut scan = ApplicationScan::new(PID);
        scan.collect = Some(Shown::default());
        for probe in probes {
            if !scan.visit(*probe) {
                break;
            }
        }
        scan.failure.map_or(Ok(scan.collect.unwrap()), Err)
    }

    fn select(
        probes: &[WindowProbe],
        expected_pid: u32,
    ) -> std::result::Result<usize, &'static str> {
        let mut scan = ApplicationScan::new(expected_pid);
        for probe in probes {
            if !scan.visit(*probe) {
                break;
            }
        }
        scan.finish()
    }

    #[test]
    fn identity_validation_rejects_malformed_and_stale_evidence() {
        let worker = valid_worker();
        let process = valid_bound(&worker);
        validate_application_identity(&worker, &process).unwrap();
        assert_eq!(application_desktop(&worker).unwrap(), "Default");

        refuses_each!(
            process.clone(),
            |checked: &BoundEvidence| validate_application_identity(&worker, checked),
            |stale| [
                stale.process.pid = worker.process.pid,
                stale.process.pid = 0,
                stale.process.created = 0,
                stale.process.session_id = worker.parent,
                stale.token.account_sid = "S-1-5-21-1000-2000-3000-2000".into(),
                stale.token.authentication_id += 1,
                stale.token.session_id = worker.parent,
                stale.token.elevated = true,
                stale.token.primary = false,
            ]
        );

        let mut bad_worker = worker.clone();
        bad_worker.desktop.thread_receives_input = false;
        assert!(validate_application_identity(&bad_worker, &process).is_err());
        assert!(application_desktop(&bad_worker).is_err());
        refuses_each!(
            worker.clone(),
            |checked: &WorkerEvidence| validate_application_identity(checked, &process),
            |bad_worker| [
                bad_worker.desktop.thread_desktop = Some("Winlogon".into()),
                bad_worker.desktop.thread_desktop = None,
                bad_worker.desktop.thread_desktop = Some("Default\0".into()),
            ]
        );
    }

    #[test]
    fn thread_desktop_guard_rejects_malformed_or_changed_observations() {
        let guard = ThreadDesktopGuard {
            handle: 0x4000,
            name: "Default".into(),
            receives_input: true,
        };
        validate_thread_desktop_guard(&guard, "Default").unwrap();
        let mut variant = guard.clone();
        variant.name = "default".into();
        validate_thread_desktop_guard(&variant, "Default").unwrap();
        validate_thread_desktop_steady(&guard, &guard.clone(), "Default").unwrap();

        refuses_each!(
            guard.clone(),
            |checked: &ThreadDesktopGuard| validate_thread_desktop_guard(checked, "Default"),
            |bad| [
                bad.handle = 0,
                bad.handle = usize::MAX,
                bad.handle = (isize::MAX as usize).wrapping_add(1),
                bad.name = String::new(),
                bad.name = "Default\0".into(),
                bad.name = "Winlogon".into(),
                bad.receives_input = false,
            ]
        );
        for expected in ["", "Default\0"] {
            assert!(validate_thread_desktop_guard(&guard, expected).is_err());
        }

        refuses_each!(
            guard.clone(),
            |checked: &ThreadDesktopGuard| validate_thread_desktop_steady(
                &guard, checked, "Default"
            ),
            |value| [
                value.handle += 1,
                value.name = "Other".into(),
                value.receives_input = false,
                value.handle = 0,
            ]
        );
    }

    #[test]
    fn selection_requires_exactly_one_visible_enabled_root_window() {
        assert_eq!(select(&[valid_probe(0x1000)], PID).unwrap(), 0x1000);
        assert!(select(&[], PID).is_err());

        let hidden = WindowProbe {
            visible: false,
            ..valid_probe(0x1000)
        };
        assert!(select(&[hidden], PID).is_err());
        assert_eq!(select(&[hidden, valid_probe(0x1100)], PID).unwrap(), 0x1100);

        let other_process = WindowProbe {
            pid: PID + 1,
            ..valid_probe(0x1000)
        };
        assert!(select(&[other_process], PID).is_err());
        assert_eq!(
            select(&[other_process, valid_probe(0x1100)], PID).unwrap(),
            0x1100
        );
        let other_visible_malformed = WindowProbe {
            pid: PID + 1,
            root_owner: 0,
            enabled: false,
            ..valid_probe(0x1000)
        };
        assert!(select(&[other_visible_malformed], PID).is_err());
        assert_eq!(
            select(&[other_visible_malformed, valid_probe(0x1100)], PID).unwrap(),
            0x1100
        );
        assert!(select(&[valid_probe(0x1000), valid_probe(0x1100)], PID).is_err());
        assert!(select(&[valid_probe(0x1000), valid_probe(0x1000)], PID).is_err());

        let disabled = WindowProbe {
            enabled: false,
            ..valid_probe(0x1000)
        };
        assert!(select(&[disabled], PID).is_err());
        for root in [0, usize::MAX, 0x1100] {
            let bad_root = WindowProbe {
                root_owner: root,
                ..valid_probe(0x1000)
            };
            assert!(select(&[bad_root], PID).is_err());
        }
        for handle in [0, usize::MAX, (isize::MAX as usize).wrapping_add(1)] {
            let bad_handle = valid_probe(handle);
            assert!(select(&[bad_handle], PID).is_err());
        }
        let bad_thread = WindowProbe {
            thread_id: 0,
            ..valid_probe(0x1000)
        };
        assert!(select(&[bad_thread], PID).is_err());
        for pid in [0, u32::MAX] {
            let bad_pid = WindowProbe {
                pid,
                ..valid_probe(0x1000)
            };
            assert!(select(&[bad_pid], PID).is_err());
        }
        for pid in [0, u32::MAX] {
            assert!(select(&[valid_probe(0x1000)], pid).is_err());
        }
    }

    #[test]
    fn a_minimized_window_is_left_out_and_does_not_hide_the_others() {
        let minimized = WindowProbe {
            minimized: true,
            ..valid_probe(0x1000)
        };
        let shown = list(&[minimized, valid_probe(0x1100)]).unwrap();
        assert_eq!(shown.main, [0x1100]);
        // Where exactly one window is asked for, it still counts as one.
        assert!(select(&[minimized, valid_probe(0x1100)], PID).is_err());
    }

    #[test]
    fn a_dialog_joins_the_list_and_nothing_else_of_a_program_refuses_it() {
        let blocked = WindowProbe {
            enabled: false,
            ..valid_probe(0x1000)
        };
        let owned = |handle| WindowProbe {
            root_owner: 0x1000,
            ..valid_probe(handle)
        };
        let dialog = WindowProbe {
            blocks_owner: true,
            ..owned(0x1200)
        };
        // A dialog of the dialog blocks that one as well.
        let question = WindowProbe {
            blocks_owner: true,
            ..owned(0x1300)
        };
        let dialog_behind = WindowProbe {
            enabled: false,
            ..dialog
        };
        let menu = owned(0x1400);
        let empty = WindowProbe {
            presentable: false,
            ..valid_probe(0x1500)
        };
        let other = valid_probe(0x1100);
        assert_eq!(
            list(&[question, dialog_behind, menu, empty, blocked, other]).unwrap(),
            Shown {
                main: vec![0x1000, 0x1100],
                dialogs: vec![0x1300, 0x1200],
            }
        );
        // What isn't proven to be the program's is never listed, and hides nothing.
        for unproven in [
            WindowProbe {
                root_owner: 0,
                ..valid_probe(0x1600)
            },
            WindowProbe {
                thread_id: 0,
                ..valid_probe(0x1600)
            },
            WindowProbe {
                pid: 0,
                ..valid_probe(0x1600)
            },
        ] {
            assert_eq!(list(&[unproven, other]).unwrap().main, [0x1100]);
            assert!(select(&[unproven, other], PID).is_err());
        }
        // A game's only window is still looked for as strictly as before.
        for one in [blocked, dialog, menu] {
            assert!(select(&[one], PID).is_err());
        }
    }

    /// Real windows, as a program with a modal dialog and an open menu has them.
    #[test]
    fn windows_own_answers_tell_a_dialog_from_a_menu() {
        use windows::{
            Win32::UI::{
                Input::KeyboardAndMouse::EnableWindow,
                WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                    SetWindowPos, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
                },
            },
            core::w,
        };
        let open = |owner: Option<HWND>, tool: bool, size: i32| {
            let ex = if tool {
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
            } else {
                Default::default()
            };
            // SAFETY: a plain window of a class of Windows. The test's thread owns it.
            unsafe {
                CreateWindowExW(
                    ex,
                    w!("Static"),
                    w!(""),
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    size,
                    size,
                    owner,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let shown = || {
            // SAFETY: the borrowed desktop of this live thread.
            let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) }.unwrap();
            let scan = scan_desktop(desktop, std::process::id(), true).unwrap();
            let mut shown = scan.collect.unwrap();
            shown.main.sort_unstable();
            shown
        };
        let handle = |window: HWND| window.0 as usize;
        let main = open(None, false, 40);
        let second = open(None, false, 40);
        let empty = open(None, false, 0);
        let palette = open(Some(main), true, 40);
        let owned = open(Some(main), false, 40);
        let mut both = vec![handle(main), handle(second)];
        both.sort_unstable();
        let before = Shown {
            main: both,
            dialogs: vec![],
        };
        assert_eq!(shown(), before);
        let dialog_over =
            |window| super::super::window::blocking_dialog(window, std::process::id());
        // SAFETY: both windows belong to this thread.
        unsafe {
            let _ = EnableWindow(main, false);
        }
        assert_eq!(
            shown(),
            Shown {
                dialogs: vec![handle(owned)],
                main: before.main.clone(),
            }
        );
        assert_eq!(dialog_over(main), Some(handle(owned)));
        assert_eq!(dialog_over(second), None);

        // Outside every screen neither a dialog nor another window has anything to see.
        let to = |window, x| {
            let flags = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER;
            // SAFETY: the windows belong to this thread.
            unsafe { SetWindowPos(window, None, x, 0, 0, 0, flags) }.unwrap();
        };
        for window in [owned, second] {
            to(window, -30_000);
        }
        assert_eq!(
            shown(),
            Shown {
                dialogs: vec![],
                main: vec![handle(main)],
            }
        );
        assert_eq!(dialog_over(main), None);
        for window in [owned, second] {
            to(window, 0);
        }
        assert_eq!(dialog_over(main), Some(handle(owned)));

        // The dialog opens one of its own, such as "Replace the file?". Both are shown, and
        // each closes on its own.
        let question = open(Some(owned), false, 40);
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = EnableWindow(owned, false);
        }
        let mut both_dialogs = vec![handle(owned), handle(question)];
        both_dialogs.sort_unstable();
        let dialogs = || {
            let mut dialogs = shown().dialogs;
            dialogs.sort_unstable();
            dialogs
        };
        assert_eq!(dialogs(), both_dialogs);
        // SAFETY: both windows belong to this thread.
        unsafe {
            let _ = EnableWindow(owned, true);
            DestroyWindow(question).unwrap();
        }
        assert_eq!(dialogs(), [handle(owned)]);
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = EnableWindow(main, true);
        }
        assert_eq!(shown(), before, "it stays open and blocks nothing");
        for window in [owned, palette, empty, second, main] {
            // SAFETY: this thread made them, the owned ones go first.
            unsafe { DestroyWindow(window) }.unwrap();
        }
    }

    #[test]
    fn scan_is_bounded_and_callback_errors_fail_closed() {
        let mut failed = ApplicationScan::new(PID);
        failed.fail("workstation desktop window enumeration panicked");
        assert!(!failed.visit(valid_probe(0x1000)));
        assert!(failed.finish().is_err());

        let mut hidden = Vec::with_capacity(MAX_DESKTOP_WINDOWS);
        for index in 0..MAX_DESKTOP_WINDOWS {
            hidden.push(WindowProbe {
                visible: false,
                ..valid_probe(index + 1)
            });
        }
        assert!(select(&hidden, PID).is_err());
        hidden.push(valid_probe(MAX_DESKTOP_WINDOWS + 1));
        let mut scan = ApplicationScan::new(PID);
        for probe in &hidden {
            if !scan.visit(*probe) {
                break;
            }
        }
        assert_eq!(
            scan.finish(),
            Err("workstation desktop window enumeration exceeded its bound")
        );
    }

    #[test]
    fn observations_require_the_same_valid_window_handle() {
        validate_application_observation(0x1000, 0x1000).unwrap();
        assert!(validate_application_observation(0x1000, 0x1100).is_err());
        for bad in [0, usize::MAX, (isize::MAX as usize).wrapping_add(1)] {
            assert!(validate_application_observation(bad, 0x1000).is_err());
            assert!(validate_application_observation(0x1000, bad).is_err());
        }
    }

    #[test]
    fn errors_do_not_echo_window_identifiers_desktop_names_or_pids() {
        let first = valid_probe(0x2468_1357);
        let second = valid_probe(0x2468_2468);
        let error = select(&[first, second], PID).unwrap_err().to_string();
        assert!(!error.contains("2468"));
        assert!(!error.contains("1357"));
        assert!(!error.contains(&PID.to_string()));

        let changed = validate_application_observation(0x2468_1357, 0x1357_2468)
            .unwrap_err()
            .to_string();
        assert!(!changed.contains("2468"));
        assert!(!changed.contains("1357"));

        let guard = ThreadDesktopGuard {
            handle: 0x2468,
            name: "SecretDesktop".into(),
            receives_input: true,
        };
        let error = validate_thread_desktop_guard(&guard, "Default")
            .unwrap_err()
            .to_string();
        assert!(!error.contains("SecretDesktop"));
        assert!(!error.contains("2468"));
    }
}
