//! The four private CoreGraphics classes are resolved lazily on the display owner thread.
//!
//! Design references, no source copied (see NOTICE): Chromium's `virtual_display_util_mac.mm`
//! (BSD-3-Clause), LizardByte's libvirtualdisplay (MIT) and BetterDisplay's public discussions.

use super::{
    Timing, UNAVAILABLE,
    owner::{Look, Platform, VENDOR},
    pick,
};
use crate::{awake, cg};
use anyhow::{Context, Result, ensure};
use dispatch2::DispatchQueue;
use objc2::{
    msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool},
    sel,
};
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::{NSArray, NSString};
use std::time::Instant;

pub(super) const MAX_PIXELS: u32 = 8192;

/// Pixels per point. macOS starts a display this wide at half its size, so it gets the same pixels
/// at double density, as on a 4K screen. Choosing the full size afterwards is no way out: such a
/// display stays connected when it is released, and the next one never comes on. A smaller one is
/// `dense` when the device or the console asks for it and macOS takes it there, upright or not. It
/// lists that mode for every size, but refused to change to it at 1560x1080 and 1920x1040.
pub(in crate::display) fn density((width, height, _): Timing, dense: bool) -> u32 {
    let halves = width.is_multiple_of(2) && height.is_multiple_of(2);
    let room = width.max(height) >= 1600 && width.min(height) >= 1050;
    if (dense && room || width >= 3840) && halves {
        2
    } else {
        1
    }
}

struct Classes {
    descriptor: &'static AnyClass,
    display: &'static AnyClass,
    settings: &'static AnyClass,
    mode: &'static AnyClass,
}

impl Classes {
    fn get() -> Option<Self> {
        let descriptor = AnyClass::get(c"CGVirtualDisplayDescriptor")?;
        let display = AnyClass::get(c"CGVirtualDisplay")?;
        let settings = AnyClass::get(c"CGVirtualDisplaySettings")?;
        let mode = AnyClass::get(c"CGVirtualDisplayMode")?;
        for (class, selectors) in [
            (
                descriptor,
                &[
                    sel!(setVendorID:),
                    sel!(setProductID:),
                    sel!(setSerialNum:),
                    sel!(setName:),
                    sel!(setMaxPixelsWide:),
                    sel!(setMaxPixelsHigh:),
                    sel!(setSizeInMillimeters:),
                    sel!(setRedPrimary:),
                    sel!(setGreenPrimary:),
                    sel!(setBluePrimary:),
                    sel!(setWhitePoint:),
                    sel!(setQueue:),
                ][..],
            ),
            (
                display,
                &[
                    sel!(initWithDescriptor:),
                    sel!(displayID),
                    sel!(applySettings:),
                ][..],
            ),
            (settings, &[sel!(setModes:), sel!(setHiDPI:)][..]),
            (mode, &[sel!(initWithWidth:height:refreshRate:)][..]),
        ] {
            for &selector in selectors {
                class.instance_method(selector)?;
            }
        }
        Some(Self {
            descriptor,
            display,
            settings,
            mode,
        })
    }
}

pub(super) fn available() -> bool {
    Classes::get().is_some()
}

/// PQ. macOS takes no other value of a mode's transfer function for HDR.
const PQ: u32 = 1;

/// Whether a virtual display can have HDR here, and its HDR be captured.
pub(super) fn offers_hdr() -> bool {
    let has = |class: &AnyClass, selector| class.instance_method(selector).is_some();
    crate::hdr_capture_available()
        && Classes::get().is_some_and(|classes| {
            has(
                classes.mode,
                sel!(initWithWidth:height:refreshRate:transferFunction:),
            ) && has(classes.settings, sel!(setIsReference:))
        })
}

pub(in crate::display) struct Mac;

impl Platform for Mac {
    type Display = Retained<AnyObject>;
    type Hold = awake::Hold;

    fn hold(&self) -> Result<Self::Hold> {
        awake::Hold::prevent_idle_sleep()
    }

    fn awake(&self) -> Result<bool> {
        cg::output_awake()
    }

    fn can_relaunch(&self) -> bool {
        let state = awake::state();
        !state.locked && !state.asleep
    }

    fn online(&self) -> Result<Vec<cg::OnlineDisplay>> {
        cg::online_displays()
    }

    fn create(&self, serial: u32) -> Result<(u32, Self::Display)> {
        let classes = Classes::get().context(UNAVAILABLE)?;
        autoreleasepool(|_| {
            let name = NSString::from_str("Rubylight");
            let queue = DispatchQueue::new("Rubylight virtual display", None);
            // SAFETY: Classes::get checked the private selectors. The scalar, CGPoint and
            // CGSize arguments use their Objective-C ABI. On macOS a dispatch queue is an
            // Objective-C object. The descriptor retains the name and queue.
            unsafe {
                let descriptor: Option<Retained<AnyObject>> = msg_send![classes.descriptor, new];
                let descriptor =
                    descriptor.context("macOS could not allocate a display descriptor")?;
                let queue_object = (&*queue as *const DispatchQueue).cast::<AnyObject>();
                let _: () = msg_send![&*descriptor, setVendorID: VENDOR];
                let _: () = msg_send![&*descriptor, setProductID: 2u32];
                let _: () = msg_send![&*descriptor, setSerialNum: serial];
                let _: () = msg_send![&*descriptor, setName: &*name];
                let _: () = msg_send![&*descriptor, setQueue: queue_object];
                let _: () = msg_send![&*descriptor, setMaxPixelsWide: MAX_PIXELS];
                let _: () = msg_send![&*descriptor, setMaxPixelsHigh: MAX_PIXELS];
                // A 27-inch monitor. At 1600x900 macOS took the display for a TV, kept it off as an
                // "independent output" and remembered that for its serial number.
                let _: () =
                    msg_send![&*descriptor, setSizeInMillimeters: CGSize::new(600.0, 340.0)];
                let _: () = msg_send![&*descriptor, setRedPrimary: CGPoint::new(0.64, 0.33)];
                let _: () = msg_send![&*descriptor, setGreenPrimary: CGPoint::new(0.30, 0.60)];
                let _: () = msg_send![&*descriptor, setBluePrimary: CGPoint::new(0.15, 0.06)];
                let _: () = msg_send![&*descriptor, setWhitePoint: CGPoint::new(0.3127, 0.3290)];
                let display: Allocated<AnyObject> = msg_send![classes.display, alloc];
                let display: Option<Retained<AnyObject>> =
                    msg_send![display, initWithDescriptor: &*descriptor];
                let display = display.context("macOS refused to create the virtual display")?;
                let id: u32 = msg_send![&*display, displayID];
                Ok((id, display))
            }
        })
    }

    fn offers_hdr(&self) -> bool {
        offers_hdr()
    }

    fn has_hdr(&self, id: u32) -> Option<bool> {
        cg::hdr_enabled(id)
    }

    fn beyond_white(&self, id: u32) -> Option<bool> {
        crate::display::headroom::shows_hdr(id)
    }

    fn apply(&self, display: &Self::Display, mode: Timing, look: Look) -> Result<()> {
        let density = density(mode, look.dense);
        let (width, height, mhz) = mode;
        let classes = Classes::get().context(UNAVAILABLE)?;
        autoreleasepool(|_| {
            // SAFETY: Classes::get checked these selectors, offers_hdr the two for HDR, and display
            // is the retained object from create(). The mode and array remain alive through applySettings:.
            unsafe {
                let mode: Allocated<AnyObject> = msg_send![classes.mode, alloc];
                let (width, height) = (width / density, height / density);
                let hertz = f64::from(mhz) / 1000.0;
                let mode: Option<Retained<AnyObject>> = if look.hdr {
                    msg_send![mode, initWithWidth: width, height: height, refreshRate: hertz, transferFunction: PQ]
                } else {
                    msg_send![mode, initWithWidth: width, height: height, refreshRate: hertz]
                };
                let modes = NSArray::from_retained_slice(&[
                    mode.context("macOS refused the virtual display mode")?
                ]);
                let settings: Option<Retained<AnyObject>> = msg_send![classes.settings, new];
                let settings =
                    settings.context("macOS could not allocate virtual display settings")?;
                let _: () = msg_send![&*settings, setModes: &*modes];
                let _: () = msg_send![&*settings, setHiDPI: density - 1];
                if look.hdr {
                    // Programs may go to ten times white, 1000 nits in the capture, instead of five.
                    let _: () = msg_send![&*settings, setIsReference: true];
                }
                let applied: Bool = msg_send![&**display, applySettings: &*settings];
                ensure!(
                    applied.as_bool(),
                    "macOS refused to apply the virtual display settings"
                );
                crate::display_arrangement::virtual_changed();
                Ok(())
            }
        })
    }

    fn pick(&self, id: u32, mode: Timing, dense: bool, until: Instant) -> Result<()> {
        pick::pick(id, mode, density(mode, dense), until)
            .inspect(|()| crate::display_arrangement::virtual_changed())
    }

    fn visible(&self, id: u32) -> bool {
        cg::display_active(id)
    }

    fn shown(&self, id: u32) -> Option<Timing> {
        cg::current_virtual_timing(id)
    }

    fn dots(&self, id: u32) -> Option<u32> {
        cg::current_density(id)
    }

    fn release(&self, display: Self::Display) {
        autoreleasepool(|_| drop(display));
        crate::display_arrangement::virtual_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::density;

    #[test]
    fn displays_macos_would_halve_are_dense_instead() {
        for ((w, h), dots) in [
            ((1920, 1080), 1),
            ((3440, 1440), 1),
            ((3840, 1600), 2),
            ((3840, 2160), 2),
            ((7680, 4320), 2),
            ((3841, 2160), 1),
        ] {
            assert_eq!(density((w, h, 60_000), false), dots, "{w}x{h}");
        }
        assert_eq!(density((2752, 2064, 120_000), true), 2);
        assert_eq!(density((2751, 2064, 120_000), true), 1);
    }
}
