//! The mode a display has right now.
//!
//! CoreGraphics' public calls answer from a list each process keeps of the displays it knew. Only
//! AppKit's event loop renews that list, and the host has none: once it had asked about any
//! display, a virtual one made later had no mode at all. The window server's own call, which the
//! public ones build on, always answers for this moment.

use super::{CGDirectDisplayID, ModeRef, RawMode, read_mode};
use std::{ffi::CStr, mem::transmute, sync::OnceLock};

/// The window server's description of one mode, 212 bytes long.
#[repr(C)]
#[derive(Clone, Copy)]
struct Description {
    number: u32,
    flags: u32,
    width: u32,
    height: u32,
    _depth_and_layout: [u32; 42],
    /// How many bytes the window server filled in.
    length: u32,
    /// In 65536ths of a hertz.
    refresh: u32,
    _flags_and_number: [u32; 2],
    pixel_width: u32,
    pixel_height: u32,
    _density: f32,
}
const LENGTH: usize = size_of::<Description>();
const _: () = assert!(LENGTH == 212);

type Current = unsafe extern "C" fn(CGDirectDisplayID, *mut i32) -> i32;
type Describe = unsafe extern "C" fn(CGDirectDisplayID, i32, *mut Description, i32) -> i32;

fn find(name: &CStr) -> Option<*mut libc::c_void> {
    // SAFETY: the name is a C string, and CoreGraphics is linked and never unloaded.
    let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

fn calls() -> Option<(Current, Describe)> {
    static CALLS: OnceLock<Option<(Current, Describe)>> = OnceLock::new();
    *CALLS.get_or_init(|| {
        let current = find(c"CGSGetCurrentDisplayMode")?;
        let describe = find(c"CGSGetDisplayModeDescriptionOfLength")?;
        // SAFETY: these are the two functions' signatures, unchanged since macOS 10.8.
        Some(unsafe {
            (
                transmute::<*mut libc::c_void, Current>(current),
                transmute::<*mut libc::c_void, Describe>(describe),
            )
        })
    })
}

fn describe(display: CGDirectDisplayID, number: i32) -> Option<Description> {
    let (_, describe) = calls()?;
    // SAFETY: every field is a number, for which zero is a value.
    let mut mode: Description = unsafe { std::mem::zeroed() };
    // SAFETY: the buffer has the length that is passed with it.
    (unsafe { describe(display, number, &mut mode, LENGTH as i32) } == 0).then_some(mode)
}

fn from_window_server(display: CGDirectDisplayID) -> Option<RawMode> {
    let (current, _) = calls()?;
    let mut number = 0;
    // SAFETY: the out-pointer is a live local.
    if unsafe { current(display, &mut number) } != 0 {
        return None;
    }
    describe(display, number)?.mode()
}

impl Description {
    /// None when a macOS fills this in differently from what is known here.
    fn mode(&self) -> Option<RawMode> {
        let plausible = self.length as usize == LENGTH
            && (1..=16_384).contains(&self.width)
            && (1..=16_384).contains(&self.height)
            && self.pixel_width >= self.width
            && self.pixel_height >= self.height;
        plausible.then(|| RawMode {
            pixel_width: self.pixel_width,
            pixel_height: self.pixel_height,
            logical_width: self.width,
            logical_height: self.height,
            refresh_mhz: ((u64::from(self.refresh) * 1000 + 0x8000) >> 16) as u32,
        })
    }
}

/// Whether the window server drives the display in HDR. None where this macOS doesn't say.
pub(crate) fn hdr_enabled(display: CGDirectDisplayID) -> Option<bool> {
    static ENABLED: OnceLock<Option<unsafe extern "C" fn(CGDirectDisplayID) -> u8>> =
        OnceLock::new();
    let enabled = (*ENABLED.get_or_init(|| {
        let found = find(c"SLSDisplayIsHDRModeEnabled")?;
        // SAFETY: the function takes a display id and returns a byte.
        Some(unsafe {
            transmute::<*mut libc::c_void, unsafe extern "C" fn(CGDirectDisplayID) -> u8>(found)
        })
    }))?;
    // SAFETY: a read-only query; an unknown id answers no.
    Some(unsafe { enabled(display) } != 0)
}

pub(crate) fn current_mode(display: CGDirectDisplayID, builtin: bool) -> Option<RawMode> {
    from_window_server(display)
        .map(|mode| RawMode {
            // Built-in panels may report none; see `refresh_mhz_of`.
            refresh_mhz: if mode.refresh_mhz == 0 && builtin {
                60_000
            } else {
                mode.refresh_mhz
            },
            ..mode
        })
        .or_else(|| ModeRef::copy(display).map(|mode| read_mode(mode.0, builtin)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_server_and_coregraphics_agree_about_the_displays_that_are_on() {
        for display in super::super::display_ids(false).unwrap() {
            let public = ModeRef::copy(display).map(|mode| read_mode(mode.0, false));
            let (Some(public), Some(server)) = (public, from_window_server(display)) else {
                continue;
            };
            let size = |m: &RawMode| {
                (
                    m.pixel_width,
                    m.pixel_height,
                    m.logical_width,
                    m.logical_height,
                )
            };
            assert_eq!(size(&server), size(&public));
            assert!(server.refresh_mhz.abs_diff(public.refresh_mhz) <= 1);
        }
    }

    #[test]
    fn an_unknown_layout_is_not_read_as_a_mode() {
        let known = Description {
            number: 136,
            flags: 0,
            width: 1920,
            height: 1080,
            _depth_and_layout: [0; 42],
            length: LENGTH as u32,
            refresh: 0x003b_f0a4,
            _flags_and_number: [0; 2],
            pixel_width: 3840,
            pixel_height: 2160,
            _density: 2.0,
        };
        assert_eq!(known.mode().map(|m| m.refresh_mhz), Some(59_940));
        for wrong in [
            Description { length: 0, ..known },
            Description { width: 0, ..known },
            Description {
                pixel_width: 960,
                ..known
            },
        ] {
            assert!(wrong.mode().is_none());
        }
    }
}
