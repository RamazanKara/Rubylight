//! The memory layouts the card's driver can draw to. EGL is asked in the way Xwayland uses it, so
//! that the answer fits Mesa and NVIDIA's own driver.
use anyhow::{Context, Result, ensure};
use libloading::{Library, Symbol};
use std::{
    ffi::{c_char, c_int, c_uint, c_void},
    fs::File,
    os::fd::AsRawFd,
};

/// `DRM_FORMAT_MOD_INVALID`: the driver knows the layout and tells nobody.
pub(super) const UNTOLD: u64 = 0x00ff_ffff_ffff_ffff;

const fn fourcc(name: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*name)
}
/// The pixel formats of X visuals and of what games present.
const FORMATS: [u32; 9] = [
    fourcc(b"XR24"),
    fourcc(b"AR24"),
    fourcc(b"XB24"),
    fourcc(b"AB24"),
    fourcc(b"XR30"),
    fourcc(b"AR30"),
    fourcc(b"XB30"),
    fourcc(b"AB30"),
    fourcc(b"RG16"),
];

const EGL_PLATFORM_GBM: c_uint = 0x31D7;
type Display = *mut c_void;
type GetPlatformDisplay =
    unsafe extern "C" fn(platform: c_uint, native: *mut c_void, *const isize) -> Display;
type Initialize = unsafe extern "C" fn(Display, *mut c_int, *mut c_int) -> c_uint;
type Terminate = unsafe extern "C" fn(Display) -> c_uint;
type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type QueryModifiers = unsafe extern "C" fn(
    Display,
    format: c_int,
    room: c_int,
    modifiers: *mut u64,
    external_only: *mut c_uint,
    count: *mut c_int,
) -> c_uint;
type CreateDevice = unsafe extern "C" fn(c_int) -> *mut c_void;
type DestroyDevice = unsafe extern "C" fn(*mut c_void);

/// Every pixel format with a layout the card draws to.
pub(super) fn drawn(card: &File) -> Result<Vec<(u32, u64)>> {
    // SAFETY: both libraries belong to the graphics driver and are what any program that draws
    // loads. Each function has the type that egl.h, eglext.h and gbm.h give it. `card` stays open
    // longer than the device made of it, and the device longer than its display.
    unsafe {
        let gbm = Library::new("libgbm.so.1").context("libgbm.so.1 is missing")?;
        let egl = Library::new("libEGL.so.1").context("libEGL.so.1 is missing")?;
        let create: Symbol<CreateDevice> = gbm.get(b"gbm_create_device\0")?;
        let destroy: Symbol<DestroyDevice> = gbm.get(b"gbm_device_destroy\0")?;
        let display: Symbol<GetPlatformDisplay> = egl.get(b"eglGetPlatformDisplay\0")?;
        let initialize: Symbol<Initialize> = egl.get(b"eglInitialize\0")?;
        let terminate: Symbol<Terminate> = egl.get(b"eglTerminate\0")?;
        let find: Symbol<GetProcAddress> = egl.get(b"eglGetProcAddress\0")?;

        let device = create(card.as_raw_fd());
        ensure!(!device.is_null(), "the driver has no GBM");
        let shown = display(EGL_PLATFORM_GBM, device, std::ptr::null());
        let ready =
            !shown.is_null() && initialize(shown, std::ptr::null_mut(), std::ptr::null_mut()) != 0;
        let mut found = vec![];
        if ready {
            let query = find(c"eglQueryDmaBufModifiersEXT".as_ptr());
            // A null pointer is the driver's way to say that it doesn't have the function.
            let query: Option<QueryModifiers> = std::mem::transmute(query);
            for format in FORMATS {
                let layouts = query.map_or_else(Vec::new, |query| of(query, shown, format));
                found.extend(layouts.into_iter().map(|layout| (format, layout)));
                found.push((format, UNTOLD));
            }
            terminate(shown);
        }
        destroy(device);
        // Drivers leave threads and exit handlers behind that need their code.
        std::mem::forget((gbm, egl));
        ensure!(ready, "the driver has no EGL on GBM");
        Ok(found)
    }
}

/// # Safety
/// `query` is the driver's `eglQueryDmaBufModifiersEXT` and `display` is initialized.
unsafe fn of(query: QueryModifiers, display: Display, format: u32) -> Vec<u64> {
    let mut count = 0;
    // SAFETY: with no room the driver only counts.
    let known = unsafe {
        query(
            display,
            format as c_int,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut count,
        )
    };
    let room = usize::try_from(count).unwrap_or(0).min(512);
    if known == 0 || room == 0 {
        return vec![];
    }
    let (mut layouts, mut external) = (vec![0u64; room], vec![0 as c_uint; room]);
    // SAFETY: both lists have the room that is stated.
    let known = unsafe {
        query(
            display,
            format as c_int,
            room as c_int,
            layouts.as_mut_ptr(),
            external.as_mut_ptr(),
            &mut count,
        )
    };
    if known == 0 {
        return vec![];
    }
    layouts.truncate(usize::try_from(count).unwrap_or(0));
    drawable(&layouts, &external)
}

/// A layout that is "external only" can be shown and not drawn to.
fn drawable(layouts: &[u64], external: &[c_uint]) -> Vec<u64> {
    layouts
        .iter()
        .zip(external)
        .filter(|(layout, external)| **external == 0 && **layout != UNTOLD)
        .map(|(layout, _)| *layout)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_layouts_that_can_be_drawn_to_are_named() {
        assert_eq!(
            drawable(&[0, 7, UNTOLD, 9], &[0, 1, 0, 0]),
            [0, 9],
            "7 is for showing only, and the untold one is added once for each format"
        );
        assert_eq!(FORMATS[0], 0x3432_5258);
    }
}
