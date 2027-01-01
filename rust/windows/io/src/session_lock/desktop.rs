//! Secure desktops can replace Default without a WTS lock (notably UAC).
//! An out-of-context WinEvent hook runs on the lock watch's message thread.
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::{EVENT_SYSTEM_DESKTOPSWITCH, WINEVENT_OUTOFCONTEXT},
    },
};

thread_local! {
    static PRIVATE: RefCell<Option<Arc<AtomicBool>>>=const {RefCell::new(None)};
}

pub(super) struct Watch(HWINEVENTHOOK);

impl Watch {
    pub(super) fn open(private: Arc<AtomicBool>) -> anyhow::Result<Self> {
        // SAFETY: the process-local callback lives for the program's lifetime.
        // This thread owns the registration and pumps its messages until Drop.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_DESKTOPSWITCH,
                EVENT_SYSTEM_DESKTOPSWITCH,
                None,
                Some(switched),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        anyhow::ensure!(!hook.is_invalid(), "desktop switch subscription failed");
        PRIVATE.with(|slot| *slot.borrow_mut() = Some(private));
        refresh();
        Ok(Self(hook))
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        PRIVATE.with(|slot| {
            if let Some(value) = slot.borrow_mut().take() {
                value.store(true, Ordering::Release)
            }
        });
        // SAFETY: this registration belongs to the calling thread.
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

unsafe extern "system" fn switched(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // Refuse private data from the instant Windows reports the change.
    PRIVATE.with(|slot| {
        if let Some(value) = slot.borrow().as_ref() {
            value.store(true, Ordering::Release)
        }
    });
    refresh();
}

// The existing screen-saver timer also retries a transient query failure.
pub(super) fn refresh() {
    PRIVATE.with(|slot| {
        if let Some(value) = slot.borrow().as_ref() {
            let private = crate::input::input_desktop_name()
                .is_none_or(|name| !name.eq_ignore_ascii_case("default"));
            value.store(private, Ordering::Release);
        }
    })
}
