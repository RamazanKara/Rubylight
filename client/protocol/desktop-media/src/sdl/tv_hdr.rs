//! Apple TV's HDR. tvOS has no extended-range layer: an HDR renderer presents HDR10 (PQ)
//! (`vendor/sdl3-src/patches/tvos-pq-present.patch`) and asks the TV for that mode
//! (`AVDisplayManager`). Whoever makes a renderer calls [`prepare`], so the mode follows it.

#[cfg(target_os = "tvos")]
use sdl3_sys::everything::*;

/// The patched SDL's window property: the next Metal renderer presents linear output as PQ.
const PQ_PRESENT: &std::ffi::CStr = c"SDL.window.metal.pq_present";

/// The renderer's headroom: PQ's whole range over its 203-nit white, so SDL passes HDR through
/// and the TV tone maps.
#[cfg(target_os = "tvos")]
const HEADROOM: f32 = 10_000.0 / 203.0;

/// What tvOS says of the TV.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tv {
    /// The TV and its connection take HDR.
    eligible: bool,
    /// Match Content is on: an app may ask for another mode.
    matching: bool,
    /// Above 1 with the output already in HDR; 1 proves nothing.
    headroom: f32,
}

/// Whether the output is fixed to HDR, as far as is known. The headroom can stop saying so while
/// HDR shows, so it is remembered until [`forget`]; with Match Content on it may be only a mode
/// an app asked for, so nothing is.
const fn fixed_hdr(tv: Tv, was: bool) -> bool {
    !tv.matching && (was || tv.headroom > 1.0)
}

/// Whether an HDR picture reaches the TV as HDR: by a mode switch, or the output already is HDR.
const fn reachable(tv: Tv, fixed: bool) -> bool {
    tv.eligible && (tv.matching || fixed)
}

#[cfg(target_os = "tvos")]
static FIXED_HDR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app left the foreground, where the TV's video settings can be changed.
#[cfg(target_os = "tvos")]
pub(super) fn forget() {
    FIXED_HDR.store(false, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(target_os = "tvos")]
unsafe extern "C" {
    fn nj_tv_display(
        ui_window: *mut std::ffi::c_void,
        eligible: *mut bool,
        matching: *mut bool,
        headroom: *mut f32,
    );
    fn nj_tv_set_hdr(ui_window: *mut std::ffi::c_void, hdr: bool);
}

#[cfg(target_os = "tvos")]
fn read(window: *mut SDL_Window) -> Tv {
    let ui_window = crate::ios_bridge::uikit_window(window);
    let mut tv = Tv::default();
    if !ui_window.is_null() {
        // SAFETY: the app's live UIWindow, on the main thread; the three places are written.
        unsafe {
            nj_tv_display(
                ui_window,
                &mut tv.eligible,
                &mut tv.matching,
                &mut tv.headroom,
            )
        };
    }
    tv
}

/// [`reachable`] for the TV `window` is on. Main thread only.
#[cfg(target_os = "tvos")]
pub(super) fn can_show_hdr(window: *mut SDL_Window) -> bool {
    let tv = read(window);
    let fixed = fixed_hdr(tv, FIXED_HDR.load(std::sync::atomic::Ordering::Relaxed));
    FIXED_HDR.store(fixed, std::sync::atomic::Ordering::Relaxed);
    reachable(tv, fixed)
}

/// Sets the window and the TV's mode up for the renderer about to be made: HDR when `hdr` and the
/// TV can show it, else SDR. Returns whether it is HDR. Main thread only.
#[cfg(target_os = "tvos")]
pub(super) fn prepare(window: *mut SDL_Window, hdr: bool) -> bool {
    let shown = hdr && can_show_hdr(window);
    if hdr {
        let tv = read(window);
        eprintln!(
            "nightjar: Apple TV HDR {}: eligible {}, match content {}, headroom {:.2}",
            if shown { "asked for" } else { "not available" },
            tv.eligible,
            tv.matching,
            tv.headroom
        );
    }
    // SAFETY: a live window on the main thread; SDL's property names are constants.
    unsafe {
        let props = SDL_GetWindowProperties(window);
        SDL_SetBooleanProperty(props, PQ_PRESENT.as_ptr(), shown);
        SDL_SetFloatProperty(props, SDL_PROP_WINDOW_SDR_WHITE_LEVEL_FLOAT, 1.0);
        SDL_SetFloatProperty(
            props,
            SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT,
            if shown { HEADROOM } else { 1.0 },
        );
        SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN, shown);
    }
    let ui_window = crate::ios_bridge::uikit_window(window);
    // SAFETY: the app's live UIWindow, or null, on the main thread.
    unsafe { nj_tv_set_hdr(ui_window, shown) };
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_needs_a_tv_that_takes_it_and_a_way_into_the_mode() {
        let tv = |eligible, matching, headroom| Tv {
            eligible,
            matching,
            headroom,
        };
        let shows = |tv, was| reachable(tv, fixed_hdr(tv, was));
        assert!(shows(tv(true, true, 1.0), false), "a mode switch");
        assert!(
            shows(tv(true, false, 1.2), false),
            "the output is HDR already"
        );
        assert!(shows(tv(true, false, 1.0), true), "it was HDR before");
        assert!(!shows(tv(true, false, 1.0), false));
        assert!(!shows(tv(false, true, 1.2), true));
        assert!(
            !fixed_hdr(tv(true, true, 1.2), true),
            "a mode asked for is not the output's own"
        );
    }

    #[test]
    fn the_patch_has_the_property_asked_for_and_is_built_for_apple_tv() {
        let patch = include_str!("../../../vendor/sdl3-src/patches/tvos-pq-present.patch");
        assert!(patch.contains(&format!("\"{}\"", PQ_PRESENT.to_str().unwrap())));
        assert!(include_str!("../../ios-deps.sh").contains("tvos-pq-present.patch"));
        assert!(!include_str!("../../macos-deps.sh").contains("tvos-pq-present.patch"));
    }
}
