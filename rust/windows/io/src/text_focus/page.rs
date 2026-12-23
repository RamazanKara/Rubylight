//! The pages of Chrome, Edge and the programs made with them (Electron, WebView2), which tell UI
//! Automation of a focus only once somebody asked about the page itself.
use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        UI::{
            Accessibility::IUIAutomation,
            WindowsAndMessaging::{EnumChildWindows, GetClassNameW, IsWindow, IsWindowVisible},
        },
    },
    core::BOOL,
};

/// The window Chromium keeps over each page for programs like this one.
const CLASS: &str = "Chrome_RenderWidgetHostHWND";

/// The pages that were asked, by window, so that each is asked once.
#[derive(Default)]
pub(super) struct Pages(Vec<isize>);

impl Pages {
    /// Asks the pages `window` shows. Chromium describes a page only from its first question on,
    /// as that costs it some work, and a question about its address bar is not one: whoever used
    /// that first never heard of the page's text fields (Rubylight#338). So this is only for
    /// a watcher that a touch device wants ([`super::Watcher::for_touch`]).
    pub(super) unsafe fn ask(&mut self, automation: &IUIAutomation, window: isize) {
        // SAFETY: only reads whether a window lives; one that is gone fails.
        self.0
            .retain(|&page| unsafe { IsWindow(Some(HWND(page as _))) }.as_bool());
        for page in shown(window) {
            if self.0.contains(&page) {
                continue;
            }
            // SAFETY: the caller is on the watcher's thread, with COM initialized.
            match unsafe { question(automation, page) } {
                Ok(kind) => {
                    tracing::debug!(kind, "asked a browser's page for its text fields");
                    self.0.push(page);
                }
                // Still loading, or gone: the next focus or tap asks again.
                Err(error) => {
                    tracing::debug!(error = %format!("{error:#}"), "a browser's page did not answer")
                }
            }
        }
    }
}

/// The control type of the page in `page`. Its window alone is the browser's own part; the
/// document in it is what has to be asked.
unsafe fn question(automation: &IUIAutomation, page: isize) -> Result<i32> {
    // SAFETY: the caller is on the watcher's thread, with COM initialized; a window that is gone
    // fails.
    unsafe {
        let window = automation.ElementFromHandle(HWND(page as _))?;
        let document = automation
            .RawViewWalker()?
            .GetFirstChildElement(&window)
            .context("no document yet")?;
        Ok(document.CurrentControlType()?.0)
    }
}

fn shown(window: isize) -> Vec<isize> {
    unsafe extern "system" fn each(child: HWND, pages: LPARAM) -> BOOL {
        let mut class = [0u16; 32];
        // SAFETY: `pages` is the vector below, alive for the whole enumeration; the rest reads
        // a window into a live local.
        unsafe {
            let len = GetClassNameW(child, &mut class).max(0) as usize;
            if String::from_utf16_lossy(&class[..len]) == CLASS && IsWindowVisible(child).as_bool()
            {
                (*(pages.0 as *mut Vec<isize>)).push(child.0 as isize);
            }
        }
        true.into()
    }
    let mut pages = Vec::new();
    // SAFETY: the callback only uses `pages`, which outlives this synchronous call.
    unsafe {
        let _ = EnumChildWindows(
            Some(HWND(window as _)),
            Some(each),
            LPARAM(&raw mut pages as isize),
        );
    }
    pages
}
