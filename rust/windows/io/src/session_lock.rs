//! The lock of this Windows session, heard by a hidden window on a thread of its own.
//!
//! Windows sends the news as WM_WTSSESSION_CHANGE to every window that registered for it, a
//! message-only one too. Somebody who only wants to know the state now and then asks
//! [`session_locked`](crate::process::session_locked) instead.
mod desktop;
use crate::{
    process::{current_session, session_locked},
    wake::last_input_tick,
};
use anyhow::{Context, Result, ensure};
use std::{
    cell::{Cell, RefCell},
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{
                HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
                UnregisterPowerSettingNotification,
            },
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
            SystemInformation::GetTickCount,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, GUID, w},
};

/// What the watch knows about the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// It was locked already when the watch began. Nobody locked it just now.
    Found,
    Locked(By),
    Unlocked,
}

/// Who locked the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// Somebody at the PC, or at a device that streams its desktop: Windows counts the keys
    /// that a stream sends as input, too.
    Person,
    /// Windows, after a while without input, also when somebody ends the screen saver or wakes
    /// the display and has to sign in then. So does a lock from afar, or because a phone left.
    Itself,
}

/// Input this shortly before the lock was the one that locked the PC.
const BY_HAND_MS: u32 = 10_000;

/// A lock this shortly after a dark display is the sign-in that follows it. Nobody sees the
/// desktop again and locks it by hand in that time.
const WOKE_MS: u32 = 3_000;

/// The same after the last look that found a screen saver. Windows locks the PC about 200 ms
/// after its end.
const SAVER_MS: u32 = LOOK_MS + 1_000;

/// How much later than the lock itself the news of the display may have come.
const LATE_MS: u32 = 1_000;

/// Shorter than this, Windows ends a screen saver without a sign-in.
const GRACE_MS: u32 = 5_000;

/// A display that is dark for so long was not turned off to lock the PC right after it.
const DARK_MS: u32 = 3_000;

/// How often the watch looks for the screen saver, which tells nobody that it ends.
const LOOK_MS: u32 = 500;

/// By Windows' clock of milliseconds, which starts again every 49 days. A message that comes late
/// has the time of the lock all the same. Input after the lock hides the one before it, and
/// without an answer of Windows nothing is known either: both count as a person.
fn by(locked: u32, last_input: Option<u32>, unattended: Option<Seen>) -> By {
    let woke = unattended.is_some_and(|seen| {
        locked.wrapping_add(LATE_MS).wrapping_sub(seen.at) <= seen.counts_ms + LATE_MS
    });
    let idle = last_input.map_or(0, |input| locked.wrapping_sub(input));
    let after_the_lock = idle > u32::MAX / 2;
    if !woke && (after_the_lock || idle <= BY_HAND_MS) {
        By::Person
    } else {
        By::Itself
    }
}

/// The last time nobody was there, and for how long a lock after it is Windows' own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    at: u32,
    counts_ms: u32,
}

/// What [`by`] knows about a PC that nobody looks at. All times are of its clock.
#[derive(Clone, Copy, Debug, Default)]
struct Unattended {
    /// Since when the display is off.
    dark: Option<u32>,
    /// Since when a screen saver runs.
    saver: Option<u32>,
    seen: Option<Seen>,
}

impl Unattended {
    /// `state` is Windows' value: 0 is off, 1 on and 2 dimmed.
    fn display(&mut self, state: u32, now: u32) {
        if state == 0 {
            self.dark.get_or_insert(now);
        } else {
            self.look(now);
            self.dark = None;
        }
    }

    fn saver(&mut self, runs: bool, now: u32) {
        if runs {
            self.saver.get_or_insert(now);
            self.look(now);
        } else {
            self.saver = None;
        }
    }

    fn look(&mut self, now: u32) {
        // A late message can be about a time before `since`.
        let for_long = |since: Option<u32>, ms| {
            since.is_some_and(|at| (ms..=u32::MAX / 2).contains(&now.wrapping_sub(at)))
        };
        let counts_ms = if for_long(self.dark, DARK_MS) {
            WOKE_MS
        } else if for_long(self.saver, GRACE_MS) {
            SAVER_MS
        } else {
            return;
        };
        self.seen = Some(Seen { at: now, counts_ms });
    }
}

/// Whether a screen saver runs. Whether it ends with the sign-in is a setting of the person, and
/// the host runs as SYSTEM, which has its own. Without an answer there is none.
fn screen_saver_runs() -> bool {
    #[cfg(any(test, feature = "test-session-lock"))]
    if let Some(runs) = pretended::SAVER.get() {
        return runs;
    }
    let mut runs = BOOL(0);
    // SAFETY: Windows writes one BOOL to a live local.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some((&raw mut runs).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_ok() && runs.as_bool()
}

/// `GUID_SESSION_DISPLAY_STATUS`: the display of this session, not of the PC.
const DISPLAY: GUID = GUID::from_u128(0x2b84c20e_ad23_4ddf_93db_05ffbd7efca5);

/// The display's state that a message brought.
fn display_state(w: WPARAM, l: LPARAM) -> Option<u32> {
    if w.0 as u32 != PBT_POWERSETTINGCHANGE || l.0 == 0 {
        return None;
    }
    // SAFETY: with this event Windows points to a setting that lives as long as the message,
    // and the value is read only if it is as long as a DWORD.
    unsafe {
        let setting = l.0 as *const POWERBROADCAST_SETTING;
        ((*setting).PowerSetting == DISPLAY && (*setting).DataLength as usize >= size_of::<u32>())
            .then(|| (&raw const (*setting).Data).cast::<u32>().read_unaligned())
    }
}

/// When the message that is handled right now was sent, by the clock of [`by`].
fn sent_at() -> u32 {
    // SAFETY: these calls only read this thread's message state and a clock.
    unsafe {
        if InSendMessage().as_bool() {
            // Handled while its sender waits, so it is from now.
            GetTickCount()
        } else {
            GetMessageTime() as u32
        }
    }
}

/// `session` is the watch's own one. Another person's session can be locked as well. A lock of
/// one that is `locked` already is none.
fn news(
    session: u32,
    kind: usize,
    about: isize,
    locked: bool,
    who: impl FnOnce() -> By,
) -> Option<Lock> {
    if about as u32 != session {
        return None;
    }
    match kind as u32 {
        WTS_SESSION_LOCK if !locked => Some(Lock::Locked(who())),
        WTS_SESSION_UNLOCK => Some(Lock::Unlocked),
        _ => None,
    }
}

/// Whether this WTS event for `session` moved the user off the active desktop
/// (`Some(true)`) or brought them back (`Some(false)`).
fn session_away(session: u32, kind: usize, about: isize) -> Option<bool> {
    if about as u32 != session {
        return None;
    }
    match kind as u32 {
        WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT | WTS_SESSION_LOGOFF => Some(true),
        WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => Some(false),
        _ => None,
    }
}

type Handler = Box<dyn FnMut(Lock) + Send>;
type AwayHandler = Box<dyn FnMut(bool) + Send>;

thread_local! {
    /// The session and the handler of the window on this thread.
    static WATCH: RefCell<Option<(u32, Handler, Option<AwayHandler>)>> = const { RefCell::new(None) };
    /// Windows can say it again of a session that is locked already. That locks nothing.
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static UNATTENDED: Cell<Unattended> = const {
        Cell::new(Unattended {
            dark: None,
            saver: None,
            seen: None,
        })
    };
}

fn unattended(change: impl FnOnce(&mut Unattended)) -> Option<Seen> {
    let mut now = UNATTENDED.get();
    change(&mut now);
    UNATTENDED.set(now);
    now.seen
}

/// Who locked the PC with the message that is handled right now.
fn who() -> By {
    let (locked, input) = (sent_at(), last_input());
    let seen = unattended(|now| {
        now.saver(screen_saver_runs(), locked);
        now.look(locked);
    });
    let ago = |at: Option<u32>| at.map(|at| locked.wrapping_sub(at) as i32);
    let who = by(locked, input, seen);
    tracing::info!(
        ?who,
        input_ms_ago = ago(input),
        unattended_ms_ago = ago(seen.map(|seen| seen.at)),
        "this PC was locked"
    );
    who
}

#[cfg(any(test, feature = "test-session-lock"))]
mod pretended {
    use super::*;
    /// `w` is how long ago the last input is said to be, or [`UNKNOWN`].
    pub(super) const IDLE: u32 = WM_APP;
    pub(super) const UNKNOWN: usize = usize::MAX;
    /// `w` is whether the screen saver is said to run.
    pub(super) const RUNS: u32 = WM_APP + 1;
    thread_local! {
        pub(super) static INPUT: Cell<Option<usize>> = const { Cell::new(None) };
        pub(super) static SAVER: Cell<Option<bool>> = const { Cell::new(None) };
    }
}

/// When this session last had input, if Windows says so.
fn last_input() -> Option<u32> {
    #[cfg(any(test, feature = "test-session-lock"))]
    if let Some(idle) = pretended::INPUT.get() {
        return (idle != pretended::UNKNOWN).then(|| sent_at().wrapping_sub(idle as u32));
    }
    last_input_tick()
        .inspect_err(|error| tracing::debug!("the last input could not be read: {error:#}"))
        .ok()
}

unsafe extern "system" fn window(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    #[cfg(any(test, feature = "test-session-lock"))]
    if message == pretended::IDLE {
        pretended::INPUT.set(Some(w.0));
        return LRESULT(0);
    }
    #[cfg(any(test, feature = "test-session-lock"))]
    if message == pretended::RUNS {
        pretended::SAVER.set(Some(w.0 != 0));
        return LRESULT(0);
    }
    match message {
        WM_WTSSESSION_CHANGE => {}
        WM_TIMER => {
            desktop::refresh();
            unattended(|now| now.saver(screen_saver_runs(), sent_at()));
            return LRESULT(0);
        }
        WM_POWERBROADCAST => {
            if let Some(state) = display_state(w, l) {
                unattended(|now| now.display(state, sent_at()));
            }
            return LRESULT(1);
        }
        // SAFETY: The arguments are the ones Windows passed to this window procedure.
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    WATCH.with(|watch| {
        // A handler shows no window and dispatches no message, so it is never called again
        // while it runs.
        if let Ok(mut watch) = watch.try_borrow_mut()
            && let Some((session, handler, away)) = watch.as_mut()
        {
            if let Some(lock) = news(*session, w.0, l.0, LOCKED.get(), who) {
                LOCKED.set(lock != Lock::Unlocked);
                if lock == Lock::Unlocked {
                    desktop::refresh();
                }
                handler(lock);
            }
            if let Some(left) = session_away(*session, w.0, l.0) {
                desktop::refresh();
                if let Some(away) = away {
                    away(left);
                }
            }
        }
    });
    LRESULT(0)
}

/// Tells about every lock and unlock of this process's session until it is dropped.
pub struct SessionLockWatch {
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl SessionLockWatch {
    /// `tell` runs on the watch's thread, once for each change and in their order.
    pub fn start(tell: impl FnMut(Lock) + Send + 'static) -> Result<Self> {
        Self::open(tell, None, None)
    }

    /// Require a known WTS state, desktop-switch subscription, and session
    /// disconnect/connect notifications (`away(true)` when switched away).
    pub fn start_known(
        tell: impl FnMut(Lock) + Send + 'static,
        private: Arc<AtomicBool>,
        away: impl FnMut(bool) + Send + 'static,
    ) -> Result<Self> {
        Self::open(tell, Some(private), Some(Box::new(away)))
    }

    fn open(
        tell: impl FnMut(Lock) + Send + 'static,
        private: Option<Arc<AtomicBool>>,
        away: Option<AwayHandler>,
    ) -> Result<Self> {
        let session = current_session()?;
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("session-lock".into())
            .spawn(move || run(session, Box::new(tell), &ready, private, away))?;
        let window = started
            .recv_timeout(Duration::from_secs(10))
            .context("the lock watch did not start")??;
        Ok(Self {
            window,
            thread: Some(thread),
        })
    }

    /// Send the watch what Windows sends it for `session`, and wait until it was handled. `idle`
    /// is how long ago the last input was then, or `None` if Windows doesn't say.
    #[cfg(any(test, feature = "test-session-lock"))]
    pub fn pretend(&self, locked: bool, session: u32, idle: Option<Duration>) {
        let idle = idle.map_or(pretended::UNKNOWN, |idle| idle.as_millis() as usize);
        let kind = if locked {
            WTS_SESSION_LOCK
        } else {
            WTS_SESSION_UNLOCK
        };
        // SAFETY: the window lives as long as this watch, and the messages have no pointers.
        unsafe {
            let window = HWND(self.window as _);
            SendMessageW(window, pretended::IDLE, Some(WPARAM(idle)), None);
            SendMessageW(
                window,
                WM_WTSSESSION_CHANGE,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(session as isize)),
            );
        }
    }
}

#[cfg(test)]
impl SessionLockWatch {
    fn pretend_screen_saver(&self, runs: bool) {
        let window = HWND(self.window as _);
        // SAFETY: a message without pointers to a window that lives as long as this watch.
        unsafe { SendMessageW(window, pretended::RUNS, Some(WPARAM(runs.into())), None) };
    }
}

impl Drop for SessionLockWatch {
    fn drop(&mut self) {
        // SAFETY: a posted message has no pointers. One for a window that is gone fails.
        unsafe {
            let _ = PostMessageW(Some(HWND(self.window as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        // The handler itself may hold the last reference to whoever owns the watch.
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

struct Window {
    hwnd: HWND,
    /// `None` if Windows doesn't tell about the display. The lock is still heard then.
    display: Option<HPOWERNOTIFY>,
}

impl Window {
    fn open() -> Result<Self> {
        // SAFETY: this thread registers the class and creates, uses and destroys the window.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window),
                hInstance: HINSTANCE(GetModuleHandleW(None)?.0),
                lpszClassName: w!("ButterpolloSessionLock"),
                ..Default::default()
            };
            ensure!(RegisterClassW(&class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(class.hInstance),
                None,
            )?;
            let mut window = Self {
                hwnd,
                display: None,
            };
            WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)?;
            window.display = RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &DISPLAY,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
            .inspect_err(|error| tracing::debug!("the display's state is unknown: {error}"))
            .ok();
            if SetTimer(Some(hwnd), 1, LOOK_MS, None) == 0 {
                tracing::debug!("no timer to look for the screen saver");
            }
            Ok(window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the thread that made the window ends its registrations and the window, and
        // its timer with it.
        unsafe {
            if let Some(display) = self.display.take() {
                let _ = UnregisterPowerSettingNotification(display);
            }
            let _ = WTSUnRegisterSessionNotification(self.hwnd);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn run(
    session: u32,
    mut tell: Handler,
    ready: &mpsc::SyncSender<Result<isize>>,
    private: Option<Arc<AtomicBool>>,
    away: Option<AwayHandler>,
) {
    let window = match Window::open() {
        Ok(window) => window,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let desktop = match private.map(desktop::Watch::open).transpose() {
        Ok(watch) => watch,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let initial = desktop.is_some();
    // Asked after the registration, so no change falls in between. One that came meanwhile
    // waits in the queue and is told after this.
    match session_locked() {
        Ok(true) => {
            LOCKED.set(true);
            tell(Lock::Found);
        }
        Ok(false) if initial => tell(Lock::Unlocked),
        Ok(false) => {}
        Err(error) if initial => {
            let _ = ready.send(Err(error));
            return;
        }
        Err(error) => tracing::debug!("the lock state could not be read: {error:#}"),
    }
    WATCH.with(|watch| *watch.borrow_mut() = Some((session, tell, away)));
    if ready.send(Ok(window.hwnd.0 as isize)).is_ok() {
        // SAFETY: `message` is a live local for every call. WM_CLOSE only comes from Drop and
        // ends the loop before the window is destroyed.
        unsafe {
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 && message.message != WM_CLOSE {
                DispatchMessageW(&message);
            }
        }
    }
    drop(window);
    WATCH.with(|watch| watch.borrow_mut().take());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_the_lock_of_the_own_session_counts() {
        let news = |kind: u32, about| news(2, kind as usize, about, false, || By::Person);
        assert_eq!(news(WTS_SESSION_LOCK, 2), Some(Lock::Locked(By::Person)));
        assert_eq!(news(WTS_SESSION_UNLOCK, 2), Some(Lock::Unlocked));
        assert_eq!(news(WTS_SESSION_LOCK, 3), None);
        let again = |kind: u32| super::news(2, kind as usize, 2, true, || By::Person);
        assert_eq!(again(WTS_SESSION_LOCK), None, "it is locked already");
        assert_eq!(again(WTS_SESSION_UNLOCK), Some(Lock::Unlocked));
        for other in [
            WTS_CONSOLE_CONNECT,
            WTS_CONSOLE_DISCONNECT,
            WTS_REMOTE_CONNECT,
            WTS_REMOTE_DISCONNECT,
            WTS_SESSION_LOGON,
            WTS_SESSION_LOGOFF,
        ] {
            assert_eq!(news(other, 2), None);
        }
    }

    #[test]
    fn session_switch_events_only_count_for_the_own_session() {
        let away = |kind: u32, about| session_away(2, kind as usize, about);
        assert_eq!(away(WTS_CONSOLE_DISCONNECT, 2), Some(true));
        assert_eq!(away(WTS_REMOTE_DISCONNECT, 2), Some(true));
        assert_eq!(away(WTS_SESSION_LOGOFF, 2), Some(true));
        assert_eq!(away(WTS_CONSOLE_CONNECT, 2), Some(false));
        assert_eq!(away(WTS_REMOTE_CONNECT, 2), Some(false));
        assert_eq!(away(WTS_CONSOLE_DISCONNECT, 3), None);
        assert_eq!(away(WTS_SESSION_LOCK, 2), None);
        assert_eq!(away(WTS_SESSION_UNLOCK, 2), None);
    }

    #[test]
    fn a_lock_right_after_input_is_a_persons() {
        let locked = 50_000_000;
        for (idle, who) in [
            (0, By::Person),
            (600, By::Person),
            (BY_HAND_MS, By::Person),
            (BY_HAND_MS + 1, By::Itself),
            (15 * 60_000, By::Itself),
        ] {
            assert_eq!(by(locked, Some(locked - idle), None), who, "{idle} ms");
            // Windows' clock began again between the two.
            let early = idle.saturating_sub(1);
            assert_eq!(
                by(early, Some(early.wrapping_sub(idle)), None),
                who,
                "{idle} ms"
            );
        }
        // Windows doesn't say, or somebody was at the PC again before the message was handled.
        assert_eq!(by(locked, None, None), By::Person);
        assert_eq!(by(locked, Some(locked + 3_000), None), By::Person);
    }

    #[test]
    fn the_sign_in_after_a_screen_saver_or_a_dark_display_is_nobodys_lock() {
        let locked = 50_000_000;
        for counts_ms in [WOKE_MS, SAVER_MS] {
            // Somebody moved the mouse just now.
            let seen = |at| Some(Seen { at, counts_ms });
            let after = |ms: u32| by(locked, Some(locked - 200), seen(locked - ms));
            assert_eq!(after(0), By::Itself);
            assert_eq!(after(counts_ms), By::Itself);
            // Somebody came back and then locked the PC by hand.
            assert_eq!(after(counts_ms + 1), By::Person);
            let before_zero = seen(0u32.wrapping_sub(400));
            assert_eq!(by(100, Some(50), before_zero), By::Itself);

            // Windows said a moment later that the display is on.
            let late = |ms: u32| by(locked, Some(locked), seen(locked + ms));
            assert_eq!(late(LATE_MS), By::Itself);
            assert_eq!(late(LATE_MS + 1), By::Person);
        }
    }

    #[test]
    fn only_a_display_or_a_screen_saver_after_a_while_means_that_nobody_is_there() {
        let seen = |at, counts_ms| Some(Seen { at, counts_ms });
        let mut now = Unattended::default();
        // Windows tells the state at the start, and a dimmed display is not off.
        for state in [1, 2, 1] {
            now.display(state, 1_000);
        }
        now.look(9_000);
        assert_eq!(now.seen, None);
        // Somebody turns it off and locks the PC then.
        now.display(0, 10_000);
        now.look(10_000 + DARK_MS - 1);
        assert_eq!(now.seen, None);
        // A lock from before that is handled only now.
        now.look(9_900);
        assert_eq!(now.seen, None);
        // Windows locks it before it says that the display is on again.
        now.look(10_000 + DARK_MS);
        assert_eq!(now.seen, seen(13_000, WOKE_MS));
        now.display(0, 14_000);
        now.display(1, 60_000);
        assert_eq!(now.seen, seen(60_000, WOKE_MS));
        now.display(1, 70_000);
        now.look(70_000);
        assert_eq!(now.seen, seen(60_000, WOKE_MS), "it was on all the time");

        let mut now = Unattended::default();
        // Ended at once, which Windows lets pass without a sign-in.
        now.saver(true, 20_000);
        now.saver(true, 20_000 + GRACE_MS - 1);
        now.saver(false, 25_000);
        assert_eq!(now.seen, None);
        now.saver(true, 30_000);
        now.saver(true, 30_000 + GRACE_MS);
        now.saver(false, 36_000);
        now.look(50_000);
        assert_eq!(now.seen, seen(35_000, SAVER_MS));
    }

    /// What Windows sends when the display of the session changes.
    fn display(watch: &SessionLockWatch, state: u32) {
        #[repr(C)]
        struct Setting(GUID, u32, u32);
        let setting = Setting(DISPLAY, 4, state);
        // SAFETY: the setting outlives the call, and has the layout of Windows' own one.
        unsafe {
            SendMessageW(
                HWND(watch.window as _),
                WM_POWERBROADCAST,
                Some(WPARAM(PBT_POWERSETTINGCHANGE as usize)),
                Some(LPARAM((&raw const setting) as isize)),
            );
        }
    }

    #[test]
    fn the_watch_remembers_the_screen_saver_and_the_display_for_a_moment() {
        let (heard, told) = mpsc::channel();
        let watch = SessionLockWatch::start(move |lock| {
            let _ = heard.send(lock);
        })
        .unwrap();
        let session = current_session().unwrap();
        let now = Some(Duration::ZERO);
        let lock = || {
            watch.pretend(false, session, now);
            watch.pretend(true, session, now);
            told.try_iter().last().unwrap()
        };
        // SAFETY: a message without pointers.
        let look = || unsafe {
            SendMessageW(HWND(watch.window as _), WM_TIMER, Some(WPARAM(1)), None);
        };
        let wait = |ms: u32| thread::sleep(Duration::from_millis(u64::from(ms) + 200));
        // The machine that runs this may have a display that is off.
        display(&watch, 1);
        wait(WOKE_MS);
        assert_eq!(lock(), Lock::Locked(By::Person));
        watch.pretend_screen_saver(true);
        look();
        assert_eq!(lock(), Lock::Locked(By::Person), "it just began");
        wait(GRACE_MS);
        look();
        watch.pretend_screen_saver(false);
        assert_eq!(lock(), Lock::Locked(By::Itself));

        wait(SAVER_MS);
        assert_eq!(lock(), Lock::Locked(By::Person));
        display(&watch, 0);
        assert_eq!(lock(), Lock::Locked(By::Person));
        wait(DARK_MS);
        assert_eq!(lock(), Lock::Locked(By::Itself), "still dark");
        display(&watch, 1);
        assert_eq!(lock(), Lock::Locked(By::Itself));
    }

    #[test]
    fn a_message_that_waited_has_the_time_of_the_lock() {
        let (busy, handling) = mpsc::channel();
        let (heard, told) = mpsc::channel();
        let watch = SessionLockWatch::start(move |lock| {
            if lock == Lock::Unlocked {
                let _ = busy.send(());
                thread::sleep(Duration::from_millis(400));
            }
            let _ = heard.send((lock, sent_at()));
        })
        .unwrap();
        let session = current_session().unwrap() as isize;
        let post = |kind: u32| {
            // SAFETY: a posted message has no pointers.
            unsafe {
                PostMessageW(
                    Some(HWND(watch.window as _)),
                    WM_WTSSESSION_CHANGE,
                    WPARAM(kind as usize),
                    LPARAM(session),
                )
            }
            .unwrap();
        };
        post(WTS_SESSION_UNLOCK);
        handling.recv_timeout(Duration::from_secs(5)).unwrap();
        // SAFETY: only reads a clock.
        let locked = unsafe { GetTickCount() };
        post(WTS_SESSION_LOCK);
        let at = loop {
            let (lock, at) = told.recv_timeout(Duration::from_secs(5)).unwrap();
            if matches!(lock, Lock::Locked(_)) {
                break at;
            }
        };
        assert!(at.wrapping_sub(locked) < 200, "{at} for {locked}");
    }

    #[test]
    fn a_message_of_windows_reaches_the_handler_until_the_watch_is_dropped() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let watch = {
            let told = told.clone();
            SessionLockWatch::start(move |lock| told.lock().unwrap().push(lock)).unwrap()
        };
        let session = current_session().unwrap();
        let long = Some(Duration::from_secs(600));
        // A build machine may be locked.
        watch.pretend(false, session, long);
        told.lock().unwrap().clear();
        watch.pretend(true, session, None);
        watch.pretend(true, session, None);
        watch.pretend(true, session + 1, None);
        watch.pretend(false, session, long);
        watch.pretend(true, session, long);
        drop(watch);
        assert_eq!(
            *told.lock().unwrap(),
            [
                Lock::Locked(By::Person),
                Lock::Unlocked,
                Lock::Locked(By::Itself)
            ]
        );
        assert_eq!(Arc::strong_count(&told), 1);
    }

    #[test]
    fn the_handler_may_drop_the_watch_itself() {
        let slot = Arc::new(Mutex::new(None::<SessionLockWatch>));
        let (done, dropped) = mpsc::channel();
        let watch = {
            let slot = slot.clone();
            SessionLockWatch::start(move |lock| {
                if matches!(lock, Lock::Locked(_)) {
                    drop(slot.lock().unwrap().take());
                    let _ = done.send(());
                }
            })
            .unwrap()
        };
        let window = watch.window;
        *slot.lock().unwrap() = Some(watch);
        // A build machine may be locked, so it is unlocked first.
        for kind in [WTS_SESSION_UNLOCK, WTS_SESSION_LOCK] {
            // SAFETY: a posted message has no pointers.
            unsafe {
                PostMessageW(
                    Some(HWND(window as _)),
                    WM_WTSSESSION_CHANGE,
                    WPARAM(kind as usize),
                    LPARAM(current_session().unwrap() as isize),
                )
                .unwrap();
            }
        }
        dropped.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
