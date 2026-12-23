//! A classic menu of the bound window's own program.
//!
//! Such a menu runs a loop of its own in the program's thread and takes the keyboard and mouse
//! until it is closed. This module only recognizes it and asks its window to close it. The menu
//! of another program or thread is never touched.

use super::*;
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_CANCELMODE},
};

const MENU_FLAGS: u32 = GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0 | GUI_SYSTEMMENUMODE.0;

/// The window that a menu open in `thread` belongs to. No message is sent, so a program that
/// hangs can't hold this up.
fn menu_of(thread: u32) -> Option<usize> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: only reads the thread's GUI state into a live local with `cbSize` set.
    unsafe { GetGUIThreadInfo(thread, &mut info) }.ok()?;
    let owner = handle_usize(info.hwndMenuOwner);
    (info.flags.0 & MENU_FLAGS != 0 && owner != 0).then_some(owner)
}

/// The foreground window and the window that a menu open there belongs to. Ordinary input costs
/// only this cheap look.
pub(super) fn foreground_menu() -> Option<(usize, usize)> {
    // SAFETY: both calls only read which window is in front and whose it is.
    let (foreground, thread) = unsafe {
        let foreground = GetForegroundWindow();
        (foreground, GetWindowThreadProcessId(foreground, None))
    };
    // Zero would mean whichever thread is in front.
    (thread != 0)
        .then(|| menu_of(thread))
        .flatten()
        .map(|owner| (handle_usize(foreground), owner))
}

/// Windows shares the menu state between threads with attached input, so the owner is checked.
fn is_own(expected: &WindowEvidence, owner: &ObservedWindow) -> bool {
    owner.pid == expected.process.pid && owner.thread_id == expected.thread_id
}

/// Only posted: a program that hangs takes it later, and nobody waits for it.
fn ask_to_close(owner: usize) -> Result<()> {
    // SAFETY: a message without pointers to one window. It only ends modes such as a menu.
    unsafe { PostMessageW(Some(hwnd_of(owner)), WM_CANCELMODE, WPARAM(0), LPARAM(0)) }?;
    Ok(())
}

impl BoundWindow {
    /// The window of this program's own thread that has a classic menu open while this one is
    /// in front.
    pub(super) fn own_menu(&self) -> Result<Option<usize>> {
        let Some((foreground, owner)) = foreground_menu() else {
            return Ok(None);
        };
        if foreground != self.evidence.handle {
            return Ok(None);
        }
        self.guarded_target_check(|bound| {
            // It may have closed since.
            let owner = observe_window_metadata(owner).ok();
            Ok(owner
                .filter(|owner| is_own(&bound.evidence, owner))
                .map(|owner| owner.handle))
        })
    }

    /// Ask that window to close the menu.
    pub(super) fn close_own_menu(&self) -> Result<()> {
        self.own_menu()?.map_or(Ok(()), ask_to_close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DestroyMenu, DestroyWindow,
                MF_STRING, SetTimer, TPM_LEFTALIGN, TrackPopupMenu, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
        core::w,
    };

    static HANGS: AtomicBool = AtomicBool::new(false);

    /// Runs in the program's own menu loop.
    unsafe extern "system" fn hang(_: HWND, _: u32, _: usize, _: u32) {
        let began = Instant::now();
        while HANGS.load(Ordering::SeqCst) && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A window that opens a menu in a thread of its own, as another program does, and says when
    /// the menu is closed.
    fn open_menu() -> (usize, u32, mpsc::Receiver<()>) {
        let (says, hears) = mpsc::channel();
        let (closes, closed) = mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: this thread makes the window and the menu, and removes both.
            unsafe {
                let window = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("Static"),
                    w!(""),
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    40,
                    40,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let menu = CreatePopupMenu().unwrap();
                AppendMenuW(menu, MF_STRING, 1, w!("Copy")).unwrap();
                SetTimer(Some(window), 1, 10, Some(hang));
                says.send((handle_usize(window), GetCurrentThreadId()))
                    .unwrap();
                let _ = TrackPopupMenu(menu, TPM_LEFTALIGN, 0, 0, None, window, None);
                let _ = DestroyMenu(menu);
                let _ = DestroyWindow(window);
            }
            closes.send(()).unwrap();
        });
        let (window, thread) = hears.recv().unwrap();
        let began = Instant::now();
        while menu_of(thread).is_none() {
            assert!(began.elapsed() < Duration::from_secs(10), "no menu opened");
            std::thread::sleep(Duration::from_millis(5));
        }
        (window, thread, closed)
    }

    /// One test, as both parts share the timer's flag.
    #[test]
    fn a_menu_is_closed_by_a_message_that_a_hanging_program_delays_for_nobody() {
        // SAFETY: takes no arguments.
        assert_eq!(menu_of(unsafe { GetCurrentThreadId() }), None);
        for hangs in [false, true] {
            let (window, thread, closed) = open_menu();
            HANGS.store(hangs, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(menu_of(thread), Some(window));

            let began = Instant::now();
            ask_to_close(window).unwrap();
            assert!(!hangs || menu_of(thread).is_some());
            assert!(began.elapsed() < Duration::from_millis(500));
            if hangs {
                assert!(closed.recv_timeout(Duration::from_millis(200)).is_err());
                HANGS.store(false, Ordering::SeqCst);
            }
            closed.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(menu_of(thread), None);
        }
    }

    #[test]
    fn a_menu_of_another_program_or_thread_is_not_the_windows_own() {
        let expected = super::super::tests::valid_evidence();
        let owner = super::super::tests::valid_observed(expected.handle);
        assert!(is_own(&expected, &owner));
        // Programs also open one for a helper window beside the one in front.
        let helper = ObservedWindow {
            handle: owner.handle + 16,
            root: owner.handle + 16,
            visible: false,
            ..owner.clone()
        };
        assert!(is_own(&expected, &helper));
        for other in [
            ObservedWindow {
                pid: owner.pid + 1,
                ..owner.clone()
            },
            ObservedWindow {
                thread_id: owner.thread_id + 1,
                ..owner
            },
        ] {
            assert!(!is_own(&expected, &other));
        }
    }
}
