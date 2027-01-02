//! Read-only CoreGraphics display discovery and optional IOKit display name lookup.
//!
//! Every call here reads display metadata only and triggers no macOS permission prompt.

use anyhow::{Result, bail};
use objc2_core_graphics::{
    CGDisplayIsAsleep, CGGetDisplayTransferByFormula, CGSetDisplayTransferByFormula,
};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
};

mod current;
pub(crate) use current::{current_mode, hdr_enabled};

pub type CGDirectDisplayID = u32;
type CGError = i32;
type CGDisplayModeRef = *mut c_void;
type CFTypeRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CFIndex = isize;
type CFTypeID = usize;

const K_CG_ERROR_SUCCESS: CGError = 0;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;
const KERN_SUCCESS: i32 = 0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    fn CGGetOnlineDisplayList(
        max_displays: u32,
        online_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    fn CGMainDisplayID() -> CGDirectDisplayID;
    fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    fn CGDisplayCopyDisplayMode(display: CGDirectDisplayID) -> CGDisplayModeRef;
    fn CGDisplayCopyAllDisplayModes(
        display: CGDirectDisplayID,
        options: CFDictionaryRef,
    ) -> CFArrayRef;
    fn CGDisplayModeRelease(mode: CGDisplayModeRef);
    fn CGDisplayModeGetPixelWidth(mode: CGDisplayModeRef) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: CGDisplayModeRef) -> usize;
    fn CGDisplayModeGetWidth(mode: CGDisplayModeRef) -> usize;
    fn CGDisplayModeGetHeight(mode: CGDisplayModeRef) -> usize;
    fn CGDisplayModeGetRefreshRate(mode: CGDisplayModeRef) -> f64;
    fn CGDisplayRotation(display: CGDirectDisplayID) -> f64;
    fn CGDisplayIsBuiltin(display: CGDirectDisplayID) -> u32;
    fn CGDisplayIsActive(display: CGDirectDisplayID) -> i32;
    fn CGDisplayIsOnline(display: CGDirectDisplayID) -> i32;
    fn CGDisplayMirrorsDisplay(display: CGDirectDisplayID) -> CGDirectDisplayID;
    fn CGDisplayVendorNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplayModelNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplaySerialNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplayUnitNumber(display: CGDirectDisplayID) -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(array: CFArrayRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: CFIndex) -> *const c_void;
    fn CFDictionaryGetValue(dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFStringCreateWithCString(
        alloc: CFTypeRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> bool;
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFNumberGetValue(number: CFTypeRef, the_type: CFIndex, value_ptr: *mut c_void) -> bool;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: *mut c_void,
        existing: *mut u32,
    ) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOObjectRelease(object: u32) -> i32;
}

/// Owned `CGDisplayModeRef`, released on drop.
struct ModeRef(CGDisplayModeRef);
impl ModeRef {
    fn copy(display: CGDirectDisplayID) -> Option<Self> {
        // SAFETY: `CGDisplayCopyDisplayMode` returns an owned mode reference or null.
        let ptr = unsafe { CGDisplayCopyDisplayMode(display) };
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }
}
impl Drop for ModeRef {
    fn drop(&mut self) {
        // SAFETY: `self.0` is non-null and owned by this wrapper.
        unsafe { CGDisplayModeRelease(self.0) };
    }
}

/// Owned CoreFoundation object, released on drop.
struct CfRef(CFTypeRef);
impl CfRef {
    fn take(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }
    fn cf_string(text: &str) -> Option<Self> {
        let cstr = CString::new(text).ok()?;
        // SAFETY: `cstr` is NUL-terminated UTF-8 and lives through the call.
        let ptr = unsafe {
            CFStringCreateWithCString(ptr::null(), cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        Self::take(ptr)
    }
}
impl Drop for CfRef {
    fn drop(&mut self) {
        // SAFETY: `self.0` is non-null and owned by this wrapper.
        unsafe { CFRelease(self.0) };
    }
}

/// Owned IOKit object handle, released on drop.
struct IoObject(u32);
impl IoObject {
    fn take(handle: u32) -> Option<Self> {
        if handle == 0 {
            None
        } else {
            Some(Self(handle))
        }
    }
}
impl Drop for IoObject {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid non-zero IOKit object owned by this wrapper.
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}

/// One display mode as reported by CoreGraphics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RawMode {
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub refresh_mhz: u32,
}

/// Live properties of one macOS display.
#[derive(Clone, Debug)]
pub(crate) struct DisplayInfo {
    pub id: CGDirectDisplayID,
    pub rubylight: bool,
    pub device_id: String,
    pub display_name: String,
    pub friendly_name: String,
    pub primary: bool,
    pub active: bool,
    pub x: i32,
    pub y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub scale: f64,
    pub refresh_mhz: u32,
    pub rotation: u16,
}

pub(crate) fn display_ids(online: bool) -> Result<Vec<CGDirectDisplayID>> {
    let mut count = 0u32;
    // SAFETY: passing null fills `count` with the current number of displays.
    let err = unsafe {
        if online {
            CGGetOnlineDisplayList(0, ptr::null_mut(), &mut count)
        } else {
            CGGetActiveDisplayList(0, ptr::null_mut(), &mut count)
        }
    };
    if err != K_CG_ERROR_SUCCESS {
        bail!(
            "CoreGraphics {} failed with error {err}",
            if online {
                "CGGetOnlineDisplayList"
            } else {
                "CGGetActiveDisplayList"
            }
        );
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    // Leave slack in case a display is plugged in between the two calls.
    let capacity = count.saturating_add(4);
    let mut ids = vec![0u32; capacity as usize];
    let mut actual = 0u32;
    // SAFETY: `ids` has space for `capacity` entries and `actual` is a live out-pointer.
    let err = unsafe {
        if online {
            CGGetOnlineDisplayList(capacity, ids.as_mut_ptr(), &mut actual)
        } else {
            CGGetActiveDisplayList(capacity, ids.as_mut_ptr(), &mut actual)
        }
    };
    if err != K_CG_ERROR_SUCCESS {
        bail!("CoreGraphics display list query failed with error {err}");
    }
    ids.truncate(actual as usize);
    Ok(ids)
}

#[derive(Clone, Copy)]
pub(crate) struct OnlineDisplay {
    pub id: CGDirectDisplayID,
    pub vendor: u32,
    pub serial: u32,
}

pub(crate) fn online_displays() -> Result<Vec<OnlineDisplay>> {
    Ok(display_ids(true)?
        .into_iter()
        .map(|id| {
            // SAFETY: These are read-only properties of a display id.
            let (vendor, serial) =
                unsafe { (CGDisplayVendorNumber(id), CGDisplaySerialNumber(id)) };
            OnlineDisplay { id, vendor, serial }
        })
        .collect())
}

pub(crate) fn output_awake() -> Result<bool> {
    let online = online_displays()?;
    let has_physical_output = online
        .iter()
        .any(|d| d.vendor != crate::display::VIRTUAL_VENDOR);
    // A virtual output can report awake with the physical outputs asleep.
    Ok(online.is_empty()
        || online.iter().any(|d| {
            (!has_physical_output || d.vendor != crate::display::VIRTUAL_VENDOR)
                && !CGDisplayIsAsleep(d.id)
        }))
}

/// CoreGraphics answers -1 for a display it does not know, such as one that was just removed.
pub(crate) fn display_active(display: CGDirectDisplayID) -> bool {
    // SAFETY: CGDisplayIsActive accepts a numeric display id and reads its state.
    unsafe { CGDisplayIsActive(display) > 0 }
}

/// Shows a display in black without changing its picture. macOS undoes it when this process ends.
pub(crate) fn darken(display: CGDirectDisplayID) {
    CGSetDisplayTransferByFormula(display, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0);
}

/// Whether a display repeats another one and is black, as [`darken`] makes it.
pub(crate) fn dark_mirror(display: CGDirectDisplayID) -> bool {
    // SAFETY: The id is only looked up.
    unsafe { CGDisplayMirrorsDisplay(display) != 0 && dark(display) }
}

/// Whether a display is black, as [`darken`] makes it.
pub(crate) fn dark(display: CGDirectDisplayID) -> bool {
    let (mut low, mut gamma, mut brightest) = ([0.0; 3], [0.0; 3], [1.0; 3]);
    let [low_r, low_g, low_b] = &mut low;
    let [gamma_r, gamma_g, gamma_b] = &mut gamma;
    let [red, green, blue] = &mut brightest;
    // SAFETY: The id is only looked up, and every pointer is to a live, writable float.
    let read = unsafe {
        CGGetDisplayTransferByFormula(
            display, low_r, red, gamma_r, low_g, green, gamma_g, low_b, blue, gamma_b,
        )
    };
    read.0 == K_CG_ERROR_SUCCESS && brightest == [0.0; 3]
}

/// -1 as in `display_active`.
fn display_online(display: CGDirectDisplayID) -> bool {
    // SAFETY: CGDisplayIsOnline accepts a numeric display id and reads its state.
    unsafe { CGDisplayIsOnline(display) > 0 }
}

pub(crate) fn is_owned_online(display: CGDirectDisplayID, serial: u32) -> bool {
    display_online(display)
        // SAFETY: These CoreGraphics properties accept the numeric display id.
        && unsafe {
            CGDisplayVendorNumber(display) == crate::display::VIRTUAL_VENDOR
                && CGDisplaySerialNumber(display) == serial
        }
}

/// Pixels per point of the mode a display shows.
pub(crate) fn current_density(display: CGDirectDisplayID) -> Option<u32> {
    current::current_mode(display, false).map(|mode| mode.pixel_width / mode.logical_width.max(1))
}

pub(crate) fn current_virtual_timing(display: CGDirectDisplayID) -> Option<(u32, u32, u32)> {
    if !display_online(display) {
        return None;
    }
    let raw = current_mode(display, false)?;
    Some((raw.pixel_width, raw.pixel_height, raw.refresh_mhz))
}

fn refresh_mhz_of(mode: CGDisplayModeRef, builtin: bool) -> u32 {
    // SAFETY: `mode` is a valid display mode reference provided by the caller.
    let hz = unsafe { CGDisplayModeGetRefreshRate(mode) };
    if hz.is_finite() && hz > 0.0 {
        (hz * 1000.0).round().clamp(1.0, f64::from(u32::MAX)) as u32
    } else if builtin {
        // Built-in LCD panels on macOS often report 0.0 Hz from CGDisplayModeGetRefreshRate.
        60_000
    } else {
        0
    }
}

fn read_mode(mode: CGDisplayModeRef, builtin: bool) -> RawMode {
    // SAFETY: `mode` is a valid display mode reference provided by the caller.
    let (pw, ph, lw, lh) = unsafe {
        (
            CGDisplayModeGetPixelWidth(mode),
            CGDisplayModeGetPixelHeight(mode),
            CGDisplayModeGetWidth(mode),
            CGDisplayModeGetHeight(mode),
        )
    };
    RawMode {
        pixel_width: u32::try_from(pw).unwrap_or(u32::MAX),
        pixel_height: u32::try_from(ph).unwrap_or(u32::MAX),
        logical_width: u32::try_from(lw).unwrap_or(u32::MAX),
        logical_height: u32::try_from(lh).unwrap_or(u32::MAX),
        refresh_mhz: refresh_mhz_of(mode, builtin),
    }
}

/// Every mode CoreGraphics lists for `display`.
pub(crate) fn display_modes(display: CGDirectDisplayID) -> Vec<RawMode> {
    // SAFETY: plain CoreGraphics queries on a display id.
    let builtin = unsafe { CGDisplayIsBuiltin(display) != 0 };
    // SAFETY: null options requests the default mode list; returned CFArray is owned.
    let Some(array) = CfRef::take(unsafe { CGDisplayCopyAllDisplayModes(display, ptr::null()) })
    else {
        return Vec::new();
    };
    // SAFETY: `array.0` is a valid CFArrayRef.
    let count = unsafe { CFArrayGetCount(array.0) };
    let mut modes = Vec::with_capacity(count.max(0) as usize);
    for idx in 0..count {
        // SAFETY: `idx` is within `0..count`; element is borrowed for the lifetime of `array`.
        let ptr = unsafe { CFArrayGetValueAtIndex(array.0, idx) };
        if !ptr.is_null() {
            modes.push(read_mode(ptr.cast_mut(), builtin));
        }
    }
    modes
}

/// Normalizes a CoreGraphics rotation angle in degrees to 0, 90, 180, or 270.
fn normalize_rotation(degrees: f64) -> u16 {
    if !degrees.is_finite() {
        return 0;
    }
    let quarter = ((degrees / 90.0).round() as i32).rem_euclid(4);
    (quarter * 90) as u16
}

/// Computes display scale as a ratio (`pixel_width / logical_width`), defaulting to 1.0.
fn compute_scale(pixel_width: u32, logical_width: u32) -> f64 {
    if pixel_width > 0 && logical_width > 0 {
        f64::from(pixel_width) / f64::from(logical_width)
    } else {
        1.0
    }
}

struct IoDisplayProduct {
    vendor: u32,
    product: u32,
    serial: u32,
    name: String,
}

fn cf_string_to_rust(ptr: CFTypeRef) -> Option<String> {
    // SAFETY: `cf_dict_get` gives live, non-null values; the type id check ensures it is a
    // CFString before reading.
    unsafe {
        if CFGetTypeID(ptr) != CFStringGetTypeID() {
            return None;
        }
        let mut buf = [0u8; 256];
        if !CFStringGetCString(
            ptr,
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
        ) {
            return None;
        }
        let text = CStr::from_ptr(buf.as_ptr().cast::<c_char>())
            .to_str()
            .ok()?
            .trim()
            .to_owned();
        (!text.is_empty()).then_some(text)
    }
}

fn cf_dict_get(dict: CFDictionaryRef, key: &str) -> Option<CFTypeRef> {
    // SAFETY: callers pass a live, non-null object; its type id is checked before it is passed to
    // `CFDictionaryGetValue`.
    unsafe {
        if CFGetTypeID(dict) != CFDictionaryGetTypeID() {
            return None;
        }
        let key_ref = CfRef::cf_string(key)?;
        let value = CFDictionaryGetValue(dict, key_ref.0);
        (!value.is_null()).then_some(value)
    }
}

fn cf_number_u32(ptr: CFTypeRef) -> Option<u32> {
    let mut value = 0i64;
    // SAFETY: `cf_dict_get` gives live, non-null values. Checks the CFNumber type id and writes
    // into a live `i64`.
    let ok = unsafe {
        CFGetTypeID(ptr) == CFNumberGetTypeID()
            && CFNumberGetValue(ptr, K_CF_NUMBER_SINT64_TYPE, (&raw mut value).cast())
    };
    ok.then_some(value as u32)
}

/// Reads display product names from Apple Silicon's `IOMobileFramebuffer` registry entries.
/// Returns empty when inaccessible (e.g. under a restricted sandbox or headless host).
fn iokit_display_products() -> Vec<IoDisplayProduct> {
    // SAFETY: `IOServiceMatching` returns a dictionary consumed by `IOServiceGetMatchingServices`.
    let matching = unsafe { IOServiceMatching(c"IOMobileFramebuffer".as_ptr()) };
    if matching.is_null() {
        return Vec::new();
    }
    let mut iterator = 0u32;
    // SAFETY: `matching` is consumed unconditionally; `iterator` is owned on KERN_SUCCESS.
    let kr = unsafe { IOServiceGetMatchingServices(0, matching, &mut iterator) };
    if kr != KERN_SUCCESS {
        return Vec::new();
    }
    let Some(iter) = IoObject::take(iterator) else {
        return Vec::new();
    };
    let Some(attr_key) = CfRef::cf_string("DisplayAttributes") else {
        return Vec::new();
    };
    let mut products = Vec::new();
    loop {
        // SAFETY: `iter.0` is a live IOKit iterator.
        let Some(service) = IoObject::take(unsafe { IOIteratorNext(iter.0) }) else {
            break;
        };
        // SAFETY: `IORegistryEntryCreateCFProperty` returns an owned CF object or null.
        let Some(attrs) = CfRef::take(unsafe {
            IORegistryEntryCreateCFProperty(service.0, attr_key.0, ptr::null(), 0)
        }) else {
            continue;
        };
        let Some(product_attrs) = cf_dict_get(attrs.0, "ProductAttributes") else {
            continue;
        };
        let Some(name) = cf_dict_get(product_attrs, "ProductName").and_then(cf_string_to_rust)
        else {
            continue;
        };
        let vendor = cf_dict_get(product_attrs, "LegacyManufacturerID")
            .and_then(cf_number_u32)
            .unwrap_or(0);
        let product = cf_dict_get(product_attrs, "ProductID")
            .and_then(cf_number_u32)
            .unwrap_or(0);
        let serial = cf_dict_get(product_attrs, "SerialNumber")
            .and_then(cf_number_u32)
            .unwrap_or(0);
        products.push(IoDisplayProduct {
            vendor,
            product,
            serial,
            name,
        });
    }
    products
}

fn friendly_name_for(
    id: CGDirectDisplayID,
    builtin: bool,
    vendor: u32,
    model: u32,
    serial: u32,
    products: &[IoDisplayProduct],
) -> String {
    if let Some(found) = products
        .iter()
        .find(|p| p.vendor == vendor && p.product == model && (p.serial == serial || serial == 0))
        .or_else(|| {
            products
                .iter()
                .find(|p| vendor != 0 && model != 0 && p.vendor == vendor && p.product == model)
        })
    {
        return found.name.clone();
    }
    if builtin {
        "Built-in Display".to_owned()
    } else {
        format!("Display {id}")
    }
}

fn make_device_id(
    id: CGDirectDisplayID,
    vendor: u32,
    model: u32,
    serial: u32,
    unit: u32,
) -> String {
    if vendor != 0 || model != 0 {
        // 0x0101_0101 is a common EDID placeholder serial shared across identical monitors.
        if serial != 0 && serial != 0x0101_0101 {
            format!("cg:{vendor:04x}:{model:04x}:{serial:08x}")
        } else {
            format!("cg:{vendor:04x}:{model:04x}:u{unit}")
        }
    } else {
        format!("cg:{id}")
    }
}

/// Queries live displays. When `include_all` is false, prefers `CGGetActiveDisplayList` and falls
/// back to non-mirrored online displays when every display is asleep (DPMS off).
pub(crate) fn query_displays(include_all: bool) -> Result<Vec<DisplayInfo>> {
    if include_all {
        return Ok(describe_displays(display_ids(true)?, true));
    }
    let active = describe_displays(display_ids(false)?, false);
    if !active.is_empty() {
        return Ok(active);
    }
    let mut online = display_ids(true)?;
    // SAFETY: CGDisplayMirrorsDisplay takes a display id and returns 0 when unmirrored.
    online.retain(|&id| unsafe { CGDisplayMirrorsDisplay(id) == 0 });
    Ok(describe_displays(online, false))
}

/// A display that is on, with no more than it takes to recognise it: its product name and its mode
/// cost several calls each.
pub(crate) struct Shown {
    pub primary: bool,
    device_id: String,
    path: String,
    display_name: String,
}

impl Shown {
    /// As `display::Monitor::matches`.
    pub(crate) fn matches(&self, hint: &str) -> bool {
        [&self.device_id, &self.path, &self.display_name]
            .iter()
            .any(|value| value.eq_ignore_ascii_case(hint))
    }
}

/// The displays of [`query_displays`] without `include_all`.
pub(crate) fn shown_displays() -> Result<Vec<Shown>> {
    let known = |ids: Vec<CGDirectDisplayID>| -> Vec<_> {
        ids.into_iter()
            .filter_map(|id| Some((id, id_of(id)?)))
            .collect()
    };
    let mut ids = known(display_ids(false)?);
    if ids.is_empty() {
        let mut online = display_ids(true)?;
        // SAFETY: as in `query_displays`.
        online.retain(|&id| unsafe { CGDisplayMirrorsDisplay(id) == 0 });
        ids = known(online);
    }
    // SAFETY: `CGMainDisplayID` is a read-only CoreGraphics query.
    let main = unsafe { CGMainDisplayID() };
    let mut shown: Vec<Shown> = Vec::with_capacity(ids.len());
    for (id, mut device_id) in ids {
        if shown.iter().any(|other| other.device_id == device_id) {
            device_id = format!("{device_id}:{id}");
        }
        shown.push(Shown {
            primary: id == main,
            device_id,
            path: format!("cg:{id}"),
            display_name: format!("display-{id}"),
        });
    }
    Ok(shown)
}

/// The device id of `describe_displays`; `None` for a virtual display that is not this host's.
pub(crate) fn id_of(id: CGDirectDisplayID) -> Option<String> {
    // SAFETY: read-only CoreGraphics queries on a display id.
    let (vendor, model, serial, unit) = unsafe {
        (
            CGDisplayVendorNumber(id),
            CGDisplayModelNumber(id),
            CGDisplaySerialNumber(id),
            CGDisplayUnitNumber(id),
        )
    };
    if vendor == crate::display::VIRTUAL_VENDOR {
        crate::display::owned_device_id(id, serial)
    } else {
        Some(make_device_id(id, vendor, model, serial, unit))
    }
}

fn describe_displays(ids: Vec<CGDirectDisplayID>, include_all: bool) -> Vec<DisplayInfo> {
    if ids.is_empty() {
        return Vec::new();
    }
    // SAFETY: `CGMainDisplayID` is a read-only CoreGraphics query.
    let main_id = unsafe { CGMainDisplayID() };
    let products = iokit_display_products();
    let or = |value: u32, fallback: u32| if value > 0 { value } else { fallback };
    let mut infos = Vec::with_capacity(ids.len());
    for id in ids {
        // SAFETY: all calls below are read-only CoreGraphics queries on a display id.
        let (bounds, rotation_deg, builtin, is_active, vendor, model, serial, unit) = unsafe {
            (
                CGDisplayBounds(id),
                CGDisplayRotation(id),
                CGDisplayIsBuiltin(id) != 0,
                CGDisplayIsActive(id) > 0,
                CGDisplayVendorNumber(id),
                CGDisplayModelNumber(id),
                CGDisplaySerialNumber(id),
                CGDisplayUnitNumber(id),
            )
        };
        let rubylight = vendor == crate::display::VIRTUAL_VENDOR;
        let (device_id, friendly_name) = if rubylight {
            // WindowServer may retain an unplug from a previous run until the next wake.
            let Some(device_id) = crate::display::owned_device_id(id, serial) else {
                continue;
            };
            (device_id, "Rubylight".to_owned())
        } else {
            (
                make_device_id(id, vendor, model, serial, unit),
                friendly_name_for(id, builtin, vendor, model, serial, &products),
            )
        };
        let bounds_w = bounds.size.width.round().max(0.0) as u32;
        let bounds_h = bounds.size.height.round().max(0.0) as u32;
        let (logical_width, logical_height, pixel_width, pixel_height, refresh_mhz) =
            if let Some(raw) = current_mode(id, builtin) {
                let lw = or(raw.logical_width, bounds_w);
                let lh = or(raw.logical_height, bounds_h);
                let pw = or(raw.pixel_width, lw);
                let ph = or(raw.pixel_height, lh);
                (lw, lh, pw, ph, raw.refresh_mhz)
            } else {
                (bounds_w, bounds_h, bounds_w, bounds_h, 0)
            };
        let scale = compute_scale(pixel_width, logical_width);
        infos.push(DisplayInfo {
            id,
            rubylight,
            device_id,
            display_name: format!("display-{id}"),
            friendly_name,
            primary: id == main_id,
            active: is_active || !include_all,
            x: bounds.origin.x.round() as i32,
            y: bounds.origin.y.round() as i32,
            logical_width: or(bounds_w, logical_width),
            logical_height: or(bounds_h, logical_height),
            pixel_width,
            pixel_height,
            scale,
            refresh_mhz,
            rotation: normalize_rotation(rotation_deg),
        });
    }
    // Disambiguate any identical displays whose hardware ids match.
    let mut seen = std::collections::BTreeSet::new();
    for info in &mut infos {
        if !seen.insert(info.device_id.clone()) {
            info.device_id = format!("{}:{}", info.device_id, info.id);
            seen.insert(info.device_id.clone());
        }
    }
    infos.sort_by_key(|d| (!d.primary, d.x, d.y, d.id));
    infos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_macos_does_not_know_is_neither_active_nor_online() {
        assert!(!display_active(0xfff0));
        assert!(!display_online(0xfff0));
        assert_eq!(current_virtual_timing(0xfff0), None);
    }

    #[test]
    fn rotation_and_scale_helpers_normalize_values() {
        assert_eq!(normalize_rotation(0.0), 0);
        assert_eq!(normalize_rotation(90.0), 90);
        assert_eq!(normalize_rotation(180.0), 180);
        assert_eq!(normalize_rotation(270.0), 270);
        assert_eq!(normalize_rotation(-90.0), 270);
        assert_eq!(normalize_rotation(360.0), 0);
        assert_eq!(normalize_rotation(f64::NAN), 0);
        assert_eq!(compute_scale(3840, 1920), 2.0);
        assert_eq!(compute_scale(1920, 1920), 1.0);
        assert_eq!(compute_scale(0, 0), 1.0);
    }

    #[test]
    fn coregraphics_lists_displays_without_error() {
        let displays = query_displays(false).expect("CoreGraphics display query must succeed");
        let all = query_displays(true).expect("CoreGraphics online display query must succeed");
        assert!(all.len() >= displays.len());
        assert!(
            displays.iter().filter(|d| d.primary).count() <= 1,
            "at most one primary display"
        );
        for display in &displays {
            assert!(!display.display_name.is_empty());
            assert!(!display.device_id.is_empty());
            assert!(!display.friendly_name.is_empty());
            assert!(display.pixel_width > 0 && display.pixel_height > 0);
            assert!(display.logical_width > 0 && display.logical_height > 0);
            assert!(display.scale >= 0.5 && display.scale <= 10.0);
        }
    }
}
