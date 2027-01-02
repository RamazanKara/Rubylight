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
        Foundation::{GetLastError, HWND, LPARAM, RECT, WPARAM},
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
    let Some(question) = QUESTION.reserve() else {
        tracing::warn!(
            gate = QUESTION.0.load(Ordering::Acquire),
            "workstation approval refused: another question is already open"
        );
        return Err(std::io::ErrorKind::WouldBlock.into());
    };
    let spawn = std::thread::Builder::new()
        .name("workstation-approval".into())
        .spawn(move || {
            let _question = question;
            let _popup = popup_turn();
            if !request.current() {
                tracing::warn!(
                    "workstation approval skipped: request expired or became unavailable before opening"
                );
                return;
            }
            if request.cooling_down() {
                tracing::warn!("workstation approval skipped: device is in decline cooldown");
                return;
            }
            let console = match Console::capture() {
                Ok(console) => console,
                Err(error) => {
                    tracing::warn!(%error, "workstation approval skipped: console check failed");
                    return;
                }
            };
            // SAFETY: None selects the current process module; no ownership transfer.
            let module = match unsafe { GetModuleHandleW(None) } {
                Ok(module) => module,
                Err(error) => {
                    tracing::warn!(%error, "workstation approval skipped: host module handle unavailable");
                    return;
                }
            };
            let Some(_window) = CONSOLE.reserve() else {
                tracing::warn!(
                    gate = CONSOLE.0.load(Ordering::Acquire),
                    "workstation approval skipped: console input gate is busy"
                );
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
                    tracing::warn!("workstation approval skipped: dialog slot already occupied");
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
                if result == -1 {
                    // SAFETY: Called immediately after DialogBoxParamW failed on this thread.
                    let err = unsafe { GetLastError() };
                    tracing::warn!(
                        error = err.0,
                        "workstation approval skipped: DialogBoxParamW failed"
                    );
                }
                if let Some(dialog) = slot.take()
                    && result == ALLOW as isize
                {
                    if dialog.allowed.get() && dialog.current("final_accept") {
                        dialog.request.allow_once();
                    } else {
                        tracing::warn!(
                            allowed = dialog.allowed.get(),
                            "workstation approval answer dropped on final verification"
                        );
                    }
                }
            });
        });
    if let Err(error) = &spawn {
        tracing::warn!(%error, "workstation approval refused: could not spawn dialog thread");
    }
    spawn.map(drop)
}

impl Dialog {
    fn current(&self, stage: &'static str) -> bool {
        let gate = CONSOLE.0.load(Ordering::Acquire);
        if gate != -1 {
            tracing::warn!(
                stage,
                gate,
                "workstation approval invalidated: console gate interrupted"
            );
            return false;
        }
        if !self.request.current() {
            tracing::warn!(
                stage,
                "workstation approval invalidated: request is no longer current"
            );
            return false;
        }
        if let Err(error) = self.console.recheck() {
            tracing::warn!(stage, %error, "workstation approval invalidated: console recheck failed");
            return false;
        }
        let after = CONSOLE.0.load(Ordering::Acquire);
        if after != -1 {
            tracing::warn!(
                stage,
                gate = after,
                "workstation approval invalidated: console gate changed"
            );
            return false;
        }
        true
    }

    fn initialize(&self, hwnd: HWND) -> bool {
        if self.window.get().is_some() {
            tracing::warn!("workstation approval init failed: duplicate WM_INITDIALOG");
            return false;
        }
        self.window.set(Some(hwnd));
        set_live_window(Some(hwnd));
        // A stream may already have cancelled us before the handle existed.
        if !self.current("init") {
            return false;
        }
        // SAFETY: hwnd is our live top-level dialog, on the creating thread.
        unsafe {
            if let Err(error) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                tracing::warn!(%error, "workstation approval init failed: WTSRegisterSessionNotification");
                return false;
            }
            self.registered.set(true);
            if let Err(error) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
                tracing::warn!(%error, "workstation approval init failed: SetWindowDisplayAffinity");
                return false;
            }
            if !excluded(hwnd) {
                tracing::warn!("workstation approval init failed: display affinity did not stick");
                return false;
            }
            if SetTimer(Some(hwnd), TICK, 200, None) == 0 {
                let err = GetLastError();
                tracing::warn!(error = err.0, "workstation approval init failed: SetTimer");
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
            if self.request.persistent()
                && let Err(error) = SetDlgItemTextW(hwnd, ALLOW, w!("Save"))
            {
                tracing::warn!(%error, "workstation approval init failed: Save button text");
                return false;
            }
            if let Err(error) = SetDlgItemTextW(hwnd, TEXT, PCWSTR(wide.as_ptr())) {
                tracing::warn!(%error, "workstation approval init failed: prompt body text");
                return false;
            }
            let Ok(control) = GetDlgItem(Some(hwnd), TEXT) else {
                tracing::warn!("workstation approval init failed: prompt text control missing");
                return false;
            };
            if !text_fits(control, &mut wide[..len]) {
                tracing::warn!("workstation approval init failed: prompt text did not fit");
                return false;
            }
            true
        }
    }

    fn handle(&self, hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
        if message == WM_INITDIALOG {
            if !self.initialize(hwnd) {
                deny(hwnd);
            } else if !on_screen(hwnd) {
                tracing::warn!("workstation approval init failed: dialog not on screen");
                deny(hwnd);
            } else if !reveal(hwnd) {
                tracing::warn!(
                    "workstation approval init failed: dialog stayed hidden after reveal"
                );
                deny(hwnd);
            }
            return 1; // First tab stop and default button are both Deny.
        }
        if self.window.get() != Some(hwnd) {
            return 0;
        }
        match message {
            WM_APP if !self.current("wake") => deny(hwnd),
            WM_TIMER if w.0 == TICK => {
                // SAFETY: Both windows belong to the live modal dialog.
                let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
                let is_excluded = excluded(hwnd);
                if !self.current("timer") || !is_excluded || !visible {
                    if !is_excluded || !visible {
                        tracing::warn!(
                            excluded = is_excluded,
                            visible,
                            "workstation approval dismissed on timer"
                        );
                    }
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
                tracing::info!("workstation approval declined by user");
                self.request.decline();
                deny(hwnd);
            }
            WM_COMMAND => {
                // A close/escape, menu command or default Enter never grants
                // access. Require the exact focused Allow once button.
                let is_armed = armed(self.visible.get(), Instant::now());
                let is_allow = w.0 == ALLOW as usize && l.0 != 0;
                // SAFETY: All HWNDs come from this live modal dialog.
                let (is_foreground, is_focused) = unsafe {
                    (
                        GetForegroundWindow() == hwnd,
                        GetDlgItem(Some(hwnd), ALLOW)
                            .is_ok_and(|button| button.0 as isize == l.0 && button == GetFocus()),
                    )
                };
                let explicit = is_armed && is_allow && is_foreground && is_focused;
                let is_on_screen = on_screen(hwnd);
                let is_excluded = excluded(hwnd);
                if explicit && is_on_screen && is_excluded && self.current("command") {
                    self.allowed.set(true);
                    // SAFETY: We are inside our modal dialog's procedure.
                    if let Err(error) = unsafe { EndDialog(hwnd, ALLOW as isize) } {
                        tracing::warn!(%error, "workstation approval EndDialog failed");
                        self.allowed.set(false);
                        deny(hwnd);
                    }
                } else {
                    tracing::warn!(
                        is_armed,
                        is_allow,
                        is_foreground,
                        is_focused,
                        is_on_screen,
                        is_excluded,
                        "workstation approval command rejected"
                    );
                    deny(hwnd);
                }
            }
            WM_WTSSESSION_CHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
                tracing::warn!(
                    message,
                    "workstation approval dismissed on desktop or session change"
                );
                deny(hwnd);
            }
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
        tracing::warn!("workstation approval dismissed after panic in dialog procedure");
        deny(hwnd);
        1
    })
}

fn deny(hwnd: HWND) {
    // SAFETY: Called only on the owning thread during our modal procedure.
    let _ = unsafe { EndDialog(hwnd, IDCANCEL.0 as isize) };
}

/// Hosts launched by the service start with `STARTF_USESHOWWINDOW` +
/// `SW_HIDE`, so Windows turns the process's first `ShowWindow` call into a
/// hide and leaves a hidden modal dialog invisible until the timer denies it.
/// Call `ShowWindow` once to consume that startup override and once more if
/// the window stayed hidden.
fn reveal(hwnd: HWND) -> bool {
    // SAFETY: `hwnd` is a live window created on the calling thread.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        IsWindowVisible(hwnd).as_bool()
    }
}

#[test]
#[ignore = "invoked as a child process by approval_reveal_survives_sw_hide_startup_info"]
fn probe_approval_reveal_child() {
    use windows::Win32::System::Threading::{GetStartupInfoW, STARTF_USESHOWWINDOW, STARTUPINFOW};
    let Some(out_path) = std::env::var_os("RUBYLIGHT_TEST_APPROVAL_REVEAL_OUT") else {
        return;
    };
    let mut si = STARTUPINFOW::default();
    // SAFETY: `si` is a live writable STARTUPINFOW; GetStartupInfoW never fails.
    unsafe { GetStartupInfoW(&mut si) };
    // SAFETY: Create a hidden top-level WS_POPUP window (matching WORK_APPROVAL's
    // template without WS_VISIBLE), run `reveal`, and destroy it before exit.
    let visible = unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("STATIC"),
            w!("RubylightApprovalRevealProbe"),
            WS_POPUP | WS_CAPTION,
            100,
            100,
            240,
            120,
            None,
            None,
            None,
            None,
        )
        .expect("CreateWindowExW failed");
        let vis = reveal(hwnd);
        let _ = DestroyWindow(hwnd);
        vis
    };
    let out = std::path::PathBuf::from(&out_path);
    let tmp = out.with_extension("tmp");
    let has_show = (si.dwFlags & STARTF_USESHOWWINDOW).0 != 0;
    std::fs::write(&tmp, format!("{has_show} {} {visible}", si.wShowWindow)).unwrap();
    std::fs::rename(&tmp, &out).unwrap();
}

#[test]
fn approval_reveal_survives_sw_hide_startup_info() {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION,
            STARTF_USESHOWWINDOW, STARTUPINFOW, WaitForSingleObject,
        },
    };
    use windows::core::PWSTR;

    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("approval_reveal.txt");
    let exe = std::env::current_exe().unwrap();
    let program: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut cmdline: Vec<u16> = format!(
        "\"{}\" --exact --ignored --nocapture --test-threads=1 workstation::approval::probe_approval_reveal_child",
        exe.display()
    )
    .encode_utf16()
    .chain(Some(0))
    .collect();
    let mut vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("RUBYLIGHT_TEST_APPROVAL_REVEAL_OUT"))
        .collect();
    vars.push((
        std::ffi::OsString::from("RUBYLIGHT_TEST_APPROVAL_REVEAL_OUT"),
        out.as_os_str().to_os_string(),
    ));
    vars.sort_by(|(a, _), (b, _)| {
        a.to_string_lossy()
            .to_uppercase()
            .cmp(&b.to_string_lossy().to_uppercase())
    });
    let mut env_block: Vec<u16> = Vec::new();
    for (k, v) in vars {
        env_block.extend(k.encode_wide());
        env_block.push(b'=' as u16);
        env_block.extend(v.encode_wide());
        env_block.push(0);
    }
    env_block.push(0);

    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_HIDE.0 as u16,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: All pointers reference live NUL-terminated buffers and stack structs.
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            Some(env_block.as_ptr().cast()),
            None,
            &startup,
            &mut info,
        )
        .expect("CreateProcessW failed");
        let wait = WaitForSingleObject(info.hProcess, 15_000);
        let mut exit_code = 1u32;
        let got_exit = GetExitCodeProcess(info.hProcess, &mut exit_code);
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
        assert_eq!(wait.0, 0, "child probe timed out");
        got_exit.expect("GetExitCodeProcess failed");
        assert_eq!(exit_code, 0, "child probe exited with {exit_code}");
    }

    let text = std::fs::read_to_string(&out).expect("child probe wrote no output");
    let mut parts = text.split_whitespace();
    let has_show: bool = parts.next().unwrap().parse().unwrap();
    let show_window: u16 = parts.next().unwrap().parse().unwrap();
    let visible: bool = parts.next().unwrap().parse().unwrap();
    assert!(
        has_show && show_window == 0,
        "child did not receive STARTF_USESHOWWINDOW+SW_HIDE: {text}"
    );
    assert!(
        visible,
        "reveal(hwnd) left the approval dialog hidden under SW_HIDE startup info: {text}"
    );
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
