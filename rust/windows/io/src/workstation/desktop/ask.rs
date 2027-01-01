//! Our own small window before Windows asks for the password.
//!
//! Windows gives the keyboard only to a program in which somebody has just pressed something.
//! Without a press here its window opens without the keyboard, and the password lands in whatever
//! is in front. So nothing is connected before a press in this window brought us the front.
//! It asks for nothing itself: the password goes into Windows' window alone.
use super::{at, wide};
use anyhow::{Context, Result};
use butterpollo_session::workstation::supervisor::{Asking, RefusalStep};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            Gdi::*,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED},
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, GetDpiForSystem,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PCWSTR, w},
};

/// What the window says, in the language of whoever sits at the PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    pub title: String,
    pub text: String,
    pub button: String,
}

/// How the helper asks: the words of its window, and whom it tells where the question stands.
#[derive(Clone)]
pub(in super::super) struct Question {
    pub words: Words,
    pub tell: Arc<dyn Fn(Asking) + Send + Sync>,
}

/// How a look at the window ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Pressed,
    Closed,
    Late,
    Locked,
}

const BUTTON: i32 = IDOK.0;
const CLASS: PCWSTR = w!("RubylightWorkPassword");
/// How long the front may take to arrive after a press.
const ARRIVES: Duration = Duration::from_millis(200);

// Sizes at 96 dots per inch.
const WIDTH: i32 = 420;
const EDGE: i32 = 24;
const BUTTON_HEIGHT: i32 = 36;

thread_local! {
    static ENDED: Cell<Option<End>> = const { Cell::new(None) };
    static LOOK: Cell<Option<Look>> = const { Cell::new(None) };
}

/// Ask for the press, for at most `limit`. Success means that `control`, and nobody else, is in
/// front now, and that a person at this PC wanted it so.
pub(super) fn ask(words: &Words, control: HWND, limit: Duration) -> Result<()> {
    let until = Instant::now() + limit;
    let locked = || crate::process::session_locked().unwrap_or(true);
    let window = Window::open(words, locked)?;
    press(|| window.wait(until), || window.hand_over(control))
        .map_err(|step| at(step, "nobody let Windows ask for the password"))
}

/// A press counts only once it brought us the front. If a notification or another program got
/// there first, the window stays and waits for the next one.
fn press(
    mut wait: impl FnMut() -> End,
    mut front: impl FnMut() -> bool,
) -> Result<(), RefusalStep> {
    loop {
        return Err(match wait() {
            End::Pressed if front() => return Ok(()),
            End::Pressed => continue,
            End::Closed => RefusalStep::PasswordClosed,
            End::Late => RefusalStep::PasswordLate,
            End::Locked => RefusalStep::PasswordLocked,
        });
    }
}

/// Whether what is typed now goes to `window`, or to the one Windows opens for it.
pub(super) fn is_in_front(window: HWND) -> bool {
    // SAFETY: this only reads which window is in front.
    unsafe { GetForegroundWindow() == window }
}

/// The language this account reads Windows in, such as `de-DE`.
pub(in super::super) fn language() -> String {
    use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
    let mut name = [0u16; 85];
    // SAFETY: the buffer has the documented largest size of a locale's name.
    let length =
        unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), Some(&mut name), 0) };
    let length = usize::try_from(length).unwrap_or(0).saturating_sub(1);
    String::from_utf16_lossy(&name[..length])
}

/// The colours of this window, light or dark like the person's other programs.
#[derive(Clone, Copy)]
struct Look {
    back: HBRUSH,
    background: COLORREF,
    text: COLORREF,
    accent: COLORREF,
    pressed: COLORREF,
    button: HFONT,
}

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    COLORREF(red as u32 | (green as u32) << 8 | (blue as u32) << 16)
}

fn dark_apps() -> bool {
    let mut light = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: both names are static, and `light` and `size` are valid for the number Windows
    // writes.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && light == 0
}

/// Lays this thread's new windows out in real pixels while it lives.
struct Sharp(DPI_AWARENESS_CONTEXT);
impl Sharp {
    fn new() -> Self {
        // SAFETY: this changes only the calling thread and is taken back on drop.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE) })
    }
}
impl Drop for Sharp {
    fn drop(&mut self) {
        // SAFETY: the context came from this thread. An empty one changes nothing.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct Window {
    hwnd: HWND,
    fonts: [HFONT; 2],
    back: HBRUSH,
}

impl Window {
    fn open(words: &Words, locked: impl FnOnce() -> bool) -> Result<Self> {
        let _sharp = Sharp::new();
        ENDED.set(None);
        // SAFETY: the class, the windows, the fonts and the brush belong to this thread. Every
        // string outlives its call, and the children die with their parent.
        unsafe {
            let module = HINSTANCE(GetModuleHandleW(None)?.0);
            let dots = GetDpiForSystem().cast_signed().max(96);
            let px = |size: i32| size * dots / 96;
            let font = |size: i32, weight: i32| {
                CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    w!("Segoe UI"),
                )
            };
            let dark = dark_apps();
            let (background, text) = if dark {
                (rgb(32, 32, 32), rgb(255, 255, 255))
            } else {
                (rgb(255, 255, 255), rgb(26, 26, 26))
            };
            // The button of the console's page, which the person may have just come from.
            let (accent, pressed) = if dark {
                (rgb(0xce, 0x1e, 0x49), rgb(0xb1, 0x17, 0x3d))
            } else {
                (rgb(0xc8, 0x19, 0x42), rgb(0xa5, 0x12, 0x36))
            };
            let mut window = Self {
                hwnd: HWND::default(),
                fonts: [font(20, FW_SEMIBOLD.0 as i32), font(15, FW_NORMAL.0 as i32)],
                back: CreateSolidBrush(background),
            };
            let [heading, plain] = window.fonts;
            LOOK.set(Some(Look {
                back: window.back,
                background,
                text,
                accent,
                pressed,
                button: plain,
            }));
            let icon = LoadIconW(Some(module), PCWSTR(std::ptr::without_provenance(1)))
                .unwrap_or_default();
            // A second window of this thread finds the class there.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: module,
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            });
            let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
            let extended = WS_EX_TOPMOST | WS_EX_APPWINDOW;
            window.hwnd = CreateWindowExW(
                extended,
                CLASS,
                w!("Rubylight"),
                style,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module),
                None,
            )
            .context("creating the window before the password")?;
            let hwnd = window.hwnd;
            let shade = BOOL::from(dark);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const shade).cast(),
                size_of::<BOOL>() as u32,
            );
            // A PC that is locked can't be asked.
            WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)
                .context("watching for the lock screen")?;
            // Nor one that was locked before: the window would wait unseen behind the lock screen,
            // and the Enter after a PIN would press its button.
            if locked() {
                return Err(at(RefusalStep::PasswordLocked, "the PC is locked"));
            }

            let inner = px(WIDTH - 2 * EDGE);
            let (_, title_height) = measure(hwnd, heading, &words.title, inner);
            let (_, text_height) = measure(hwnd, plain, &words.text, inner);
            let (button_text, _) = measure(hwnd, plain, &words.button, inner);
            let button_width = (button_text + px(2 * EDGE)).clamp(px(120), inner);
            let child = |class: PCWSTR, text: &str, style: u32, id: i32, place: RECT, font| {
                let child = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    PCWSTR(wide(text).as_ptr()),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                    place.left,
                    place.top,
                    place.right,
                    place.bottom,
                    Some(hwnd),
                    Some(HMENU(std::ptr::without_provenance_mut(id as usize))),
                    Some(module),
                    None,
                )?;
                let font: HFONT = font;
                SendMessageW(child, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
                anyhow::Ok(())
            };
            // Left, top, width and height.
            let place = |left, top, right, bottom| RECT {
                left,
                top,
                right,
                bottom,
            };
            // SS_NOPREFIX: plain words, no underlined letters.
            const PLAIN: u32 = 0x80;
            let edge = px(EDGE);
            let mut top = edge;
            let area = place(edge, top, inner, title_height);
            child(w!("STATIC"), &words.title, PLAIN, 100, area, heading)?;
            top += title_height + px(8);
            let area = place(edge, top, inner, text_height);
            child(w!("STATIC"), &words.text, PLAIN, 101, area, plain)?;
            top += text_height + px(20);
            let left = edge + inner - button_width;
            let area = place(left, top, button_width, px(BUTTON_HEIGHT));
            let style_of_button = BS_OWNERDRAW.cast_unsigned() | WS_TABSTOP.0;
            child(
                w!("BUTTON"),
                &words.button,
                style_of_button,
                BUTTON,
                area,
                plain,
            )?;
            top += px(BUTTON_HEIGHT) + edge;

            // In the middle of the main display, where Windows' own window opens after it.
            let mut frame = place(0, 0, px(WIDTH), top);
            AdjustWindowRectEx(&mut frame, style, false, extended)?;
            let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
                width,
                height,
                // Whoever is typing something else right now goes on doing so.
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            Ok(window)
        }
    }

    fn wait(&self, until: Instant) -> End {
        loop {
            let mut message = MSG::default();
            // SAFETY: only this thread's queue is drained, into a live local.
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    if message.message == WM_QUIT {
                        // Somebody ended this thread's loop. The next one has to hear it too.
                        PostQuitMessage(0);
                        return End::Late;
                    }
                    if !IsDialogMessageW(self.hwnd, &message).as_bool() {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            if let Some(end) = ENDED.take() {
                return end;
            }
            if Instant::now() >= until {
                return End::Late;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Pass the front on to `control` and hide, or stay if it went to somebody else.
    fn hand_over(&self, control: HWND) -> bool {
        // SAFETY: both windows belong to this thread.
        unsafe {
            let _ = ShowWindow(control, SW_SHOWNA);
            let _ = SetForegroundWindow(control);
            let until = Instant::now() + ARRIVES;
            while !is_in_front(control) && Instant::now() < until {
                super::pump_messages();
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            super::pump_messages();
            if ENDED.get().is_none() && is_in_front(control) {
                return true;
            }
            let _ = ShowWindow(control, SW_HIDE);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        false
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: all of it was made on this thread and goes once. The window is first, since it
        // draws with the others.
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
                let _ = DestroyWindow(self.hwnd);
            }
            LOOK.set(None);
            for font in self.fonts {
                let _ = DeleteObject(font.into());
            }
            let _ = DeleteObject(self.back.into());
        }
    }
}

/// How much room `text` takes at most `width` wide.
fn measure(hwnd: HWND, font: HFONT, text: &str, width: i32) -> (i32, i32) {
    let mut area = RECT {
        right: width,
        ..Default::default()
    };
    let mut text: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: the window is live, and its drawing context goes back with the font it had.
    unsafe {
        let canvas = GetDC(Some(hwnd));
        let before = SelectObject(canvas, font.into());
        DrawTextW(
            canvas,
            &mut text,
            &mut area,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
        );
        SelectObject(canvas, before);
        ReleaseDC(Some(hwnd), canvas);
    }
    (area.right, area.bottom)
}

fn draw_button(look: Look, item: &DRAWITEMSTRUCT) {
    // SAFETY: Windows lends the canvas for this call. What is selected into it is taken out
    // again before it is deleted.
    unsafe {
        let canvas = item.hDC;
        let mut area = item.rcItem;
        FillRect(canvas, &area, look.back);
        let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
        let colour = if pressed { look.pressed } else { look.accent };
        let (brush, pen) = (CreateSolidBrush(colour), CreatePen(PS_SOLID, 1, colour));
        let before = (
            SelectObject(canvas, brush.into()),
            SelectObject(canvas, pen.into()),
            SelectObject(canvas, look.button.into()),
        );
        let round = (area.bottom - area.top) / 4;
        let _ = RoundRect(
            canvas,
            area.left,
            area.top,
            area.right,
            area.bottom,
            round,
            round,
        );
        SetBkMode(canvas, TRANSPARENT);
        SetTextColor(canvas, rgb(255, 255, 255));
        let mut text = [0u16; 128];
        let length = GetWindowTextW(item.hwndItem, &mut text);
        DrawTextW(
            canvas,
            &mut text[..usize::try_from(length).unwrap_or(0)],
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        if item.itemState.0 & (ODS_FOCUS.0 | ODS_NOFOCUSRECT.0) == ODS_FOCUS.0 {
            let _ = InflateRect(&mut area, -3, -3);
            let _ = DrawFocusRect(canvas, &area);
        }
        SelectObject(canvas, before.0);
        SelectObject(canvas, before.1);
        SelectObject(canvas, before.2);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let end = |end| {
        ENDED.set(Some(end));
        LRESULT(0)
    };
    match message {
        WM_COMMAND if wparam.0 == BUTTON as usize => return end(End::Pressed),
        WM_COMMAND if wparam.0 == IDCANCEL.0 as usize => return end(End::Closed),
        WM_CLOSE => return end(End::Closed),
        WM_WTSSESSION_CHANGE
            if matches!(
                wparam.0 as u32,
                WTS_SESSION_LOCK
                    | WTS_CONSOLE_DISCONNECT
                    | WTS_REMOTE_DISCONNECT
                    | WTS_SESSION_LOGOFF
            ) =>
        {
            return end(End::Locked);
        }
        _ => {}
    }
    // SAFETY: Windows passes its own canvas, rectangle or button for the length of this call.
    unsafe {
        let Some(look) = LOOK.get() else {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        };
        let canvas = HDC(wparam.0 as *mut _);
        match message {
            WM_ERASEBKGND => {
                let mut area = RECT::default();
                let _ = GetClientRect(hwnd, &mut area);
                FillRect(canvas, &area, look.back);
                LRESULT(1)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                SetTextColor(canvas, look.text);
                SetBkColor(canvas, look.background);
                LRESULT(look.back.0 as isize)
            }
            WM_DRAWITEM => {
                if let Some(item) = (lparam.0 as *const DRAWITEMSTRUCT).as_ref() {
                    draw_button(look, item);
                }
                LRESULT(1)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What happened at the window, and whether each press brought us the front.
    fn pressed(ends: &[End], fronts: &[bool]) -> (Result<(), RefusalStep>, usize) {
        let (mut ends, mut fronts) = (ends.iter().copied(), fronts.iter().copied());
        let mut asked = 0;
        let result = press(
            || ends.next().expect("a look too many"),
            || {
                asked += 1;
                fronts.next().expect("a front nobody asked for")
            },
        );
        (result, asked)
    }

    #[test]
    fn only_a_press_that_brought_the_front_lets_windows_ask() {
        use End::*;
        assert_eq!(pressed(&[Pressed], &[true]), (Ok(()), 1));
        // A notification took the front at the moment of the press, twice.
        assert_eq!(
            pressed(&[Pressed, Pressed, Pressed], &[false, false, true]),
            (Ok(()), 3)
        );
        for (end, step) in [
            (Closed, RefusalStep::PasswordClosed),
            (Late, RefusalStep::PasswordLate),
            (Locked, RefusalStep::PasswordLocked),
        ] {
            assert_eq!(pressed(&[end], &[]), (Err(step), 0), "{end:?}");
            assert_eq!(pressed(&[Pressed, end], &[false]), (Err(step), 1));
        }
    }

    #[test]
    fn nothing_opens_behind_the_lock_screen() {
        let words = Words {
            title: "title".into(),
            text: "text".into(),
            button: "button".into(),
        };
        let error = Window::open(&words, || true).err().expect("a window");
        assert_eq!(
            error.downcast_ref::<RefusalStep>(),
            Some(&RefusalStep::PasswordLocked)
        );
    }

    /// Shows the window for a moment on a desktop that somebody looks at.
    #[test]
    #[ignore = "opens a window on the local desktop"]
    fn the_window_comes_without_the_front_and_goes_when_nobody_answers() {
        let words = Words {
            title: "Windows needs your password".into(),
            text: "Windows asks for your password in its own window.".into(),
            button: "Enter the password".into(),
        };
        // SAFETY: this only reads which window is in front.
        let before = unsafe { GetForegroundWindow() };
        let error = ask(&words, HWND::default(), Duration::from_secs(5)).unwrap_err();
        assert_eq!(
            error.downcast_ref::<RefusalStep>(),
            Some(&RefusalStep::PasswordLate)
        );
        assert!(is_in_front(before));
    }
}
