//! What this Mac runs: macOS version, kernel release, chip, memory and GPU name via `sysctl`
//! and read-only IOKit properties. No macOS permission is needed.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
    sync::OnceLock,
};

/// Apple Inc.'s PCI-SIG vendor ID.
const APPLE_VENDOR: u32 = 0x106B;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const KERN_SUCCESS: i32 = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFStringGetCString(
        string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: *const c_void) -> isize;
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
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
        key: *const c_void,
        allocator: *const c_void,
        options: u32,
    ) -> *const c_void;
    fn IOObjectRelease(object: u32) -> i32;
}

struct CfRef(*const c_void);
impl CfRef {
    fn take(ptr: *const c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }
    fn cf_string(text: &str) -> Option<Self> {
        let cstr = CString::new(text).ok()?;
        // SAFETY: `cstr` is a NUL-terminated UTF-8 buffer alive for the call.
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
        // SAFETY: `self.0` is a valid non-zero IOKit handle owned by this wrapper.
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}

fn sysctl_string(name: &str) -> Option<String> {
    let cname = CString::new(name).ok()?;
    let mut size = 0usize;
    // SAFETY: first call with null output buffer queries the required byte length.
    if unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            ptr::null_mut(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    } != 0
        || size == 0
    {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` has length `size` and receives the sysctl string value.
    if unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    buf.truncate(size);
    while buf.last() == Some(&0) {
        buf.pop();
    }
    let text = String::from_utf8(buf).ok()?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Only a positive answer relaxes the hardware encoder test.
#[cfg(test)]
pub(crate) fn virtual_machine() -> bool {
    let mut present = 0i32;
    let mut size = size_of::<i32>();
    // SAFETY: the kernel returns an int in the supplied, sized buffer.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.hv_vmm_present".as_ptr(),
            (&raw mut present).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    rc == 0 && size == size_of::<i32>() && present == 1
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let cname = CString::new(name).ok()?;
    let mut value = 0u64;
    let mut size = size_of::<u64>();
    // SAFETY: `value` is a live `u64` matching `size`.
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            (&raw mut value).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && size == size_of::<u64>()).then_some(value)
}

fn cf_text_or_data(ptr: *const c_void) -> Option<String> {
    // SAFETY: the caller owns the live, non-null `ptr`; its type id is checked before access.
    unsafe {
        let tid = CFGetTypeID(ptr);
        if tid == CFStringGetTypeID() {
            let mut buf = [0u8; 256];
            if !CFStringGetCString(
                ptr,
                buf.as_mut_ptr().cast::<c_char>(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            ) {
                return None;
            }
            let text = CStr::from_ptr(buf.as_ptr().cast::<c_char>())
                .to_str()
                .ok()?
                .trim()
                .to_owned();
            return (!text.is_empty()).then_some(text);
        }
        if tid == CFDataGetTypeID() {
            let len = CFDataGetLength(ptr);
            let bytes_ptr = CFDataGetBytePtr(ptr);
            if len <= 0 || bytes_ptr.is_null() {
                return None;
            }
            let raw = std::slice::from_raw_parts(bytes_ptr, len as usize);
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            let text = std::str::from_utf8(&raw[..end]).ok()?.trim().to_owned();
            return (!text.is_empty()).then_some(text);
        }
        None
    }
}

/// Reads the GPU model name from IOKit's `IOAccelerator` registry entries, when accessible.
fn iokit_gpu_name() -> Option<String> {
    accelerator_property("model", |value| cf_text_or_data(value.0))
}

/// Some drivers omit this dictionary or some of its entries. Never substitute
/// renderer utilisation or shared memory use for whole-device utilisation.
pub(crate) fn gpu_usage() -> Option<f64> {
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
    accelerator_property("PerformanceStatistics", |value| {
        // SAFETY: IOKit returned an owned CF object kept alive by value.
        let property = unsafe { &*value.0.cast::<CFType>() };
        let stats = property.downcast_ref::<CFDictionary>()?;
        let key = CFString::from_str("Device Utilization %");
        // SAFETY: IORegistry dictionaries have CFString keys and CF property list values.
        let stats =
            unsafe { &*(std::ptr::from_ref(stats).cast::<CFDictionary<CFString, CFType>>()) };
        let number = stats.get(&key)?.downcast::<CFNumber>().ok()?.as_f64()?;
        (0.0..=100.0).contains(&number).then_some(number)
    })
}

fn accelerator_property<T>(key: &str, read: impl Fn(&CfRef) -> Option<T>) -> Option<T> {
    // SAFETY: `IOServiceMatching` returns a dictionary consumed by `IOServiceGetMatchingServices`.
    let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iterator = 0u32;
    // SAFETY: `matching` is consumed unconditionally; `iterator` is owned on KERN_SUCCESS.
    if unsafe { IOServiceGetMatchingServices(0, matching, &mut iterator) } != KERN_SUCCESS {
        return None;
    }
    let iter = IoObject::take(iterator)?;
    let key = CfRef::cf_string(key)?;
    loop {
        // SAFETY: `iter.0` is a live IOKit iterator.
        let service = IoObject::take(unsafe { IOIteratorNext(iter.0) })?;
        // SAFETY: `IORegistryEntryCreateCFProperty` returns an owned CF object or null.
        let Some(value) = CfRef::take(unsafe {
            IORegistryEntryCreateCFProperty(service.0, key.0, ptr::null(), 0)
        }) else {
            continue;
        };
        if let Some(sample) = read(&value) {
            return Some(sample);
        }
    }
}

/// macOS marketing version, such as `"27.3"`.
pub fn macos_version() -> Option<String> {
    sysctl_string("kern.osproductversion")
}

/// macOS build version, such as `"26C62"`.
pub fn build_version() -> Option<String> {
    sysctl_string("kern.osversion")
}

/// Running Darwin kernel release, such as `"27.3.0"`.
pub fn kernel() -> Option<String> {
    sysctl_string("kern.osrelease")
}

/// CPU/SoC brand string, such as `"Apple M6"`.
pub fn chip() -> Option<String> {
    sysctl_string("machdep.cpu.brand_string")
}

/// Hardware model identifier, such as `"Mac18,5"`.
pub fn model() -> Option<String> {
    sysctl_string("hw.model")
}

/// Installed physical RAM in bytes (`hw.memsize`).
pub fn memory_bytes() -> Option<u64> {
    sysctl_u64("hw.memsize")
}

/// Human-readable GPU name: IOKit `IOAccelerator` model when accessible, else Apple Silicon's
/// chip brand string, else hardware model.
pub fn gpu_name() -> Option<String> {
    iokit_gpu_name().or_else(chip).or_else(model)
}

/// The adapter selected for a capture.
pub fn capture_gpu(gpu: &crate::capture::Device) -> butterpollo_media_policy::encoder_start::Gpu {
    butterpollo_media_policy::encoder_start::Gpu {
        card: gpu.display.adapter.clone(),
        driver: cached().gpu_driver.clone().unwrap_or_default(),
    }
}

/// Windows' hardware-accelerated GPU scheduling switch has no macOS equivalent.
pub fn hardware_scheduling() -> Option<bool> {
    None
}

/// Static host facts read once per process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostSystemInfo {
    pub os: Option<String>,
    pub gpu: Option<String>,
    pub gpu_driver: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gpu {
    pub card: u32,
    pub vendor: u32,
    pub device: u32,
    pub name: String,
    pub driver: String,
    pub memory_bytes: u64,
}

/// Stable fingerprint of the machine's GPU and macOS build for codec-probe gating.
pub fn adapters() -> String {
    gpus()
        .into_iter()
        .map(|gpu| {
            format!(
                "mac:{}:{:04x}:{:04x}:{}:{}",
                gpu.card, gpu.vendor, gpu.device, gpu.name, gpu.driver
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub fn gpus() -> Vec<Gpu> {
    let Some(name) = gpu_name() else {
        return Vec::new();
    };
    let driver = format_driver(macos_version().as_deref(), build_version().as_deref())
        .or_else(kernel)
        .unwrap_or_default();
    vec![Gpu {
        card: 0,
        vendor: APPLE_VENDOR,
        device: 0,
        name,
        driver,
        memory_bytes: memory_bytes().unwrap_or(0),
    }]
}

fn format_driver(version: Option<&str>, build: Option<&str>) -> Option<String> {
    match (version, build) {
        (Some(v), Some(b)) => Some(format!("macOS {v} ({b})")),
        (Some(v), None) => Some(format!("macOS {v}")),
        (None, Some(b)) => Some(format!("macOS ({b})")),
        (None, None) => None,
    }
}

fn format_os(
    version: Option<&str>,
    build: Option<&str>,
    kernel: Option<&str>,
    memory: Option<u64>,
) -> Option<String> {
    let Some(mut base) = format_driver(version, build) else {
        return kernel.map(|k| format!("Darwin {k}"));
    };
    if let Some(k) = kernel {
        base.push_str(&format!(" Darwin {k}"));
    }
    if let Some(bytes) = memory {
        let gib = bytes / (1024 * 1024 * 1024);
        if gib > 0 {
            base.push_str(&format!(" ({gib} GB)"));
        }
    }
    Some(base)
}

/// macOS version, chip/GPU and driver version, read once.
pub fn cached() -> &'static HostSystemInfo {
    static INFO: OnceLock<HostSystemInfo> = OnceLock::new();
    INFO.get_or_init(|| {
        let version = macos_version();
        let build = build_version();
        let kern = kernel();
        let mem = memory_bytes();
        HostSystemInfo {
            os: format_os(version.as_deref(), build.as_deref(), kern.as_deref(), mem),
            gpu: gpu_name(),
            gpu_driver: format_driver(version.as_deref(), build.as_deref()).or(kern),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysctl_reports_macos_version_chip_and_memory() {
        let info = cached();
        let os = info.os.as_deref().expect("macOS version should be known");
        assert!(os.contains("macOS"), "{os}");
        assert!(kernel().is_some(), "Darwin kernel release should be known");
        assert!(
            chip().is_some() || model().is_some(),
            "chip or hardware model should be known"
        );
        let mem = memory_bytes().expect("hw.memsize should be readable");
        assert!(mem >= 1024 * 1024 * 1024, "unexpectedly small RAM: {mem}");
        let gpu = info.gpu.as_deref().expect("GPU name should be known");
        assert!(!gpu.is_empty());
        assert!(!adapters().is_empty());
    }
}
