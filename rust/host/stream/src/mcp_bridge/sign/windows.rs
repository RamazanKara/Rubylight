//! An unowned, nonactivating popup in the corner of the local desktop. The
//! read-only label is click-through. Only End has a pointer target.
use super::{super::windows_capture, NoticeImage};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::*,
        },
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

struct Part {
    hwnd: HWND,
    rect: RECT,
}

impl Drop for Part {
    fn drop(&mut self) {
        // SAFETY: this worker owns the window and created it on this thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Part {
    fn open(x: i32, y: i32, width: i32, height: i32, label: bool) -> Option<Self> {
        let mut flags = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        if label {
            flags |= WS_EX_TRANSPARENT;
        }
        // SAFETY: STATIC is a system class. The handle is thread-local and dropped on failure.
        unsafe {
            let hwnd = CreateWindowExW(
                flags,
                w!("STATIC"),
                w!("Rubylight"),
                WS_POPUP | WINDOW_STYLE(0x100),
                x,
                y,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let part = Self {
                hwnd,
                rect: RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                },
            };
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).ok()?;
            // Require exclusion, even on an earlier Windows version. Never risk putting
            // the owner's indicator or another player's settings in a captured frame.
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).ok()?;
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .ok()?;
            let _ = UpdateWindow(hwnd);
            Some(part)
        }
    }

    fn draw(&self, image: &NoticeImage, left: i32) -> bool {
        let width = self.rect.right - self.rect.left;
        let height = self.rect.bottom - self.rect.top;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: image.width as i32,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the source is top-down BGRX with a DWORD-aligned stride. Both
        // source slices belong to the same image, alive until the synchronous return.
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            if dc.is_invalid() {
                return false;
            }
            let n = StretchDIBits(
                dc,
                0,
                0,
                width,
                height,
                left,
                0,
                width,
                height,
                Some(image.pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            let _ = ReleaseDC(Some(self.hwnd), dc);
            n > 0
        }
    }

    fn unobscured(&self) -> bool {
        // SAFETY: no foreign window data is dereferenced. All rectangles are values.
        unsafe {
            let mut cloaked = 0u32;
            let mut affinity = 0;
            let mut alpha = 0;
            let mut rect = RECT::default();
            if !IsWindowVisible(self.hwnd).as_bool()
                || IsIconic(self.hwnd).as_bool()
                || GetLayeredWindowAttributes(self.hwnd, None, Some(&mut alpha), None).is_err()
                || alpha == 0
                // No custom region yields ERROR. Only NULLREGION means an empty region.
                || GetWindowRgnBox(self.hwnd, &mut rect) == NULLREGION
                || DwmGetWindowAttribute(
                    self.hwnd,
                    DWMWA_CLOAKED,
                    std::ptr::from_mut(&mut cloaked).cast(),
                    4,
                )
                .is_err()
                || cloaked != 0
                || GetWindowDisplayAffinity(self.hwnd, &mut affinity).is_err()
                || affinity != WDA_EXCLUDEFROMCAPTURE.0
                || GetWindowRect(self.hwnd, &mut rect).is_err()
                || rect != self.rect
            {
                return false;
            }
            let mut above = self.hwnd;
            for _ in 0..128 {
                let Ok(next) = GetWindow(above, GW_HWNDPREV) else {
                    return true;
                };
                above = next;
                if !IsWindowVisible(above).as_bool() || IsIconic(above).as_bool() {
                    continue;
                }
                let mut other = RECT::default();
                if GetWindowRect(above, &mut other).is_err()
                    || (other.left < rect.right
                        && other.right > rect.left
                        && other.top < rect.bottom
                        && other.bottom > rect.top)
                {
                    return false;
                }
            }
            false
        }
    }
}

pub(super) struct Notice {
    label: Part,
    end: Part,
    image: NoticeImage,
}

impl Notice {
    pub(super) fn open(control: bool, locale: &str) -> Option<Self> {
        if !butterpollo_win_io::input::player_desktop_visible() {
            return None;
        }
        let monitor = windows_capture::resolve_active_or_primary_monitor(None)?;
        monitor.hmonitor?;
        let dark = windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_u32("AppsUseLightTheme"))
            .is_ok_and(|v| v == 0);
        let image = NoticeImage::draw(control, dark, monitor.dpi_scale_pct as f32 / 100.0, locale);
        let screen = monitor.rect;
        if screen.width < image.width + 24 || screen.height < image.height + 24 {
            return None;
        }
        let x = screen.left + (screen.width - image.width - 12) as i32;
        let y = screen.top + 12;
        let button = image.button as i32;
        let label = Part::open(x, y, button, image.height as i32, true)?;
        let end = Part::open(
            x + button,
            y,
            image.width as i32 - button,
            image.height as i32,
            false,
        )?;
        let mut notice = Self { label, end, image };
        if !notice.draw() || !notice.visible() {
            return None;
        }
        Some(notice)
    }

    fn draw(&self) -> bool {
        self.label.draw(&self.image, 0) && self.end.draw(&self.image, self.image.button as i32)
    }

    pub(super) fn visible(&mut self) -> bool {
        let mut msg = MSG::default();
        // SAFETY: this queue only contains the two windows we own. Terminate on
        // close, a display change, or a button press before another heartbeat.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if matches!(
                    msg.message,
                    WM_QUIT | WM_DISPLAYCHANGE | WM_CLOSE | WM_DPICHANGED
                ) || (msg.hwnd == self.end.hwnd && msg.message == WM_LBUTTONDOWN)
                {
                    return false;
                }
                DispatchMessageW(&msg);
                if msg.message == WM_PAINT && !self.draw() {
                    return false;
                }
            }
        }
        butterpollo_win_io::input::player_desktop_visible()
            && self.label.unobscured()
            && self.end.unobscured()
    }
}
