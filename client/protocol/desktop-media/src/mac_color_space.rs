//! The color space of a Mac's display, for the Metal layer an SDR picture is drawn into (#315).
//!
//! SDL leaves such a layer without one, and macOS then matches no colors: the picture's values go to
//! the display as they are. A layer that names its display's own space asks for the same, with nothing
//! left for macOS to assume. It is never sRGB: that would change the colors on every display with a
//! wider range than sRGB.
//!
//! On Intel Macs only, where a full-screen picture was seen to jump between two brightness curves. On
//! Apple silicon a real Mac first has to show that the name costs no time in full screen.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;

use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

use crate::mac_layer::CGColorSpace;

/// Whether an SDR picture's layer names its display's color space on this Mac.
pub const NAMED: bool = cfg!(target_arch = "x86_64");

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayCopyColorSpace(display: u32) -> *mut CGColorSpace;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFEqual(one: *const c_void, other: *const c_void) -> u8;
    fn CFRetain(object: *const c_void) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

/// A color space, held until it is dropped.
pub struct ColorSpace(NonNull<CGColorSpace>);

impl ColorSpace {
    /// The one of the display holding the global point `(x, y)`, from the profile chosen for it.
    pub fn of_display_at(x: f64, y: f64) -> Option<Self> {
        let display = crate::mac_display::display_at(x, y)?;
        // SAFETY: a CoreGraphics query; what it returns is ours to release.
        NonNull::new(unsafe { CGDisplayCopyColorSpace(display) }).map(Self)
    }

    /// The one `layer` has, None without any.
    ///
    /// # Safety
    /// `layer` is a live `CAMetalLayer`, and this is the thread that draws into it.
    pub unsafe fn of_layer(layer: NonNull<c_void>) -> Option<Self> {
        let layer = layer.cast::<AnyObject>().as_ptr();
        // SAFETY: the caller's layer. It owns the space, so it is retained for this value.
        unsafe {
            let space: *mut CGColorSpace = msg_send![layer, colorspace];
            let space = NonNull::new(space)?;
            CFRetain(space.as_ptr().cast());
            Some(Self(space))
        }
    }

    /// Makes `space` the one of `layer`, or none, for the pictures drawn from now on.
    ///
    /// # Safety
    /// As for [`Self::of_layer`].
    pub unsafe fn set(space: Option<&Self>, layer: NonNull<c_void>) {
        let layer = layer.cast::<AnyObject>().as_ptr();
        let space = space.map_or(std::ptr::null_mut(), |space| space.0.as_ptr());
        // SAFETY: the caller's layer, which retains the space.
        unsafe {
            let () = msg_send![layer, setColorspace: space];
        }
    }

    /// The name macOS shows for it.
    pub fn name(&self) -> String {
        // SAFETY: AppKit's own wrapper around a live color space, released once; its name is copied
        // before the pool that owns it ends.
        let name = autoreleasepool(|_| unsafe {
            let space: *mut AnyObject = msg_send![class!(NSColorSpace), alloc];
            let space: *mut AnyObject = msg_send![space, initWithCGColorSpace: self.0.as_ptr()];
            if space.is_null() {
                return None;
            }
            let name: *mut AnyObject = msg_send![space, localizedName];
            let text: *const c_char = if name.is_null() {
                std::ptr::null()
            } else {
                msg_send![name, UTF8String]
            };
            let text =
                (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned());
            let () = msg_send![space, release];
            text
        });
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| "without a name".to_owned())
    }
}

impl PartialEq for ColorSpace {
    fn eq(&self, other: &Self) -> bool {
        // SAFETY: two live CoreFoundation objects.
        unsafe { CFEqual(self.0.as_ptr().cast(), other.0.as_ptr().cast()) != 0 }
    }
}

impl Drop for ColorSpace {
    fn drop(&mut self) {
        // SAFETY: this value's own reference, released once.
        unsafe { CFRelease(self.0.as_ptr().cast()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The main display holds the point (1, 1). A layer needs no window for this.
    #[test]
    fn a_layer_takes_its_display_s_color_space_and_asks_for_no_second_change() {
        let display = ColorSpace::of_display_at(1.0, 1.0).expect("the main display's color space");
        // SAFETY: a layer made and released here, seen by this thread only.
        autoreleasepool(|_| unsafe {
            let made: *mut AnyObject = msg_send![class!(CAMetalLayer), new];
            let layer = NonNull::new(made).expect("a Metal layer").cast::<c_void>();
            assert!(
                ColorSpace::of_layer(layer).is_none(),
                "a new layer has none"
            );
            ColorSpace::set(Some(&display), layer);
            let given = ColorSpace::of_layer(layer).expect("the layer's color space");
            assert_eq!(given.name(), display.name());
            assert!(
                Some(given) == ColorSpace::of_display_at(1.0, 1.0),
                "nothing left to change"
            );
            ColorSpace::set(None, layer);
            assert!(
                ColorSpace::of_layer(layer).is_none(),
                "a display without one takes it away"
            );
            let () = msg_send![made, release];
        });
    }
}
