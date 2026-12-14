//! "Send system keys" on macOS: while the stream holds the keyboard ([`hold`]: input captured,
//! the setting on, its window in front), the Mac's own shortcuts go to the PC as the keys they
//! are. Command goes as the Windows key, which a Mac PC reads as Command, so Command+Q quits
//! the PC's app and Command+Space opens the PC's Spotlight. `macos_system_keys.m` explains how:
//!
//! - Command shortcuts of the menu bar (Command+Q, Command+W, Command+H, Command+M): a local
//!   event monitor keeps them from the menu after SDL has queued the key.
//! - WindowServer's global shortcuts (Command+Tab, Command+Space, Mission Control, Spaces, the
//!   screenshot keys, input sources): off for the whole login session while held.
//!
//! The global shortcuts belong to the session, not the window, so they follow the window's focus
//! through [`hold`], and a main loop that stopped beating ([`super::alive`]) for
//! [`super::ALIVE_MS`] gives them back to the Mac until it beats again, as the Windows hook lets
//! keys through. A watcher thread checks while they are off; WindowServer itself gives them back
//! when the process ends.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn nj_macos_install_menu_key_monitor(held: extern "C" fn() -> bool);
    fn nj_macos_set_global_hotkeys(on: bool) -> i32;
}

/// The stream holds the keyboard ([`hold`]).
static WANTED: AtomicBool = AtomicBool::new(false);
/// The main loop's last beat, in [`now_ms`] milliseconds.
static BEAT: AtomicU64 = AtomicU64::new(0);

/// The global shortcuts as the last change left them.
struct Global {
    /// Off: they go to the PC.
    off: bool,
    /// The watcher thread runs.
    watching: bool,
    /// WindowServer refused to turn them off, or this macOS lacks the call: they stay the Mac's.
    unavailable: bool,
    /// WindowServer refused to turn them back on, said once; the watcher keeps asking.
    refused: bool,
}

static GLOBAL: Mutex<Global> = Mutex::new(Global { off: false, watching: false, unavailable: false, refused: false });

/// How often the watcher looks at the beat while the global shortcuts are off.
const WATCH_MS: u64 = 250;

fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn global() -> MutexGuard<'static, Global> {
    GLOBAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn beating() -> bool {
    super::beating(now_ms(), BEAT.load(Ordering::Acquire))
}

/// The main loop beats once per pass.
pub fn alive() {
    BEAT.store(now_ms(), Ordering::Release);
}

/// Whether the menu bar's Command shortcuts go to the PC now; AppKit asks at each press with
/// Command held, on the main thread.
extern "C" fn menu_keys_held() -> bool {
    WANTED.load(Ordering::Acquire) && beating()
}

/// The stream holds the keyboard, or no longer does: `held` is the grab with its window in front
/// (a session's shortcuts must not stay off for another app). From the main loop.
pub fn hold(held: bool) {
    static MONITOR: Once = Once::new();
    if held {
        alive();
        // SAFETY: the main thread; the callback reads two atomics.
        MONITOR.call_once(|| unsafe { nj_macos_install_menu_key_monitor(menu_keys_held) });
    }
    WANTED.store(held, Ordering::Release);
    let mut global = global();
    if held && !global.watching && !global.unavailable {
        match std::thread::Builder::new().name("nightjar-mac-keys".into()).spawn(watch) {
            Ok(_) => global.watching = true,
            Err(error) => {
                // Without the watcher a frozen stream would keep them: leave them on.
                eprintln!("nightjar: system keys: Command+Tab and the Mac's other shortcuts stay with this Mac: watcher thread: {error}");
                global.unavailable = true;
            }
        }
    }
    follow(&mut global);
}

/// The watcher: gives the global shortcuts back while the main loop is stopped, takes them again
/// when it beats, and ends once they are on and nothing holds them.
fn watch() {
    loop {
        std::thread::sleep(Duration::from_millis(WATCH_MS));
        let mut global = global();
        follow(&mut global);
        if !super::mac_global_shortcuts_watched(global.off, WANTED.load(Ordering::Acquire)) {
            global.watching = false;
            return;
        }
    }
}

/// Turns the global shortcuts on or off as [`super::mac_global_shortcuts`] says.
fn follow(global: &mut Global) {
    if global.unavailable {
        return;
    }
    let Some(off) = super::mac_global_shortcuts(global.off, WANTED.load(Ordering::Acquire), beating()) else {
        return;
    };
    // SAFETY: looks the private calls up once, then one WindowServer request; any thread.
    match unsafe { nj_macos_set_global_hotkeys(!off) } {
        0 => {
            global.off = off;
            global.refused = false;
            eprintln!(
                "nightjar: system keys: Command+Tab, Command+Space and the Mac's other shortcuts {}",
                if off { "go to the PC" } else { "are this Mac's again" }
            );
        }
        -1 => {
            global.unavailable = true;
            eprintln!("nightjar: system keys: this macOS has no CGSSetGlobalHotKeyOperatingMode; Command+Tab and Command+Space stay with this Mac");
        }
        error if off => {
            global.unavailable = true;
            eprintln!("nightjar: system keys: WindowServer kept Command+Tab and Command+Space with this Mac (CGError {error})");
        }
        error => {
            // Still off: the watcher asks again at its next look.
            if !std::mem::replace(&mut global.refused, true) {
                eprintln!("nightjar: system keys: WindowServer has not given Command+Tab and Command+Space back yet (CGError {error}); asking again");
            }
        }
    }
}
