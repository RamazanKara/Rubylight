//! WDDM scheduling applies to this process only; no system HAGS setting changes.

use anyhow::{Context, Result, bail};
use libloading::Library;
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::Win32::{Foundation::LUID, System::Threading::GetCurrentProcess};
use windows::{
    Win32::Graphics::{
        Direct3D11::ID3D11Device,
        Dxgi::{IDXGIDevice, IDXGIDevice1},
    },
    core::Interface,
};
#[repr(C)]
struct Open {
    luid: LUID,
    adapter: u32,
}
#[repr(C)]
struct Query {
    adapter: u32,
    kind: u32,
    data: *mut std::ffi::c_void,
    size: u32,
}
#[repr(C)]
struct Close {
    adapter: u32,
}
/// High GPU scheduling fallback when realtime is unavailable or disabled.
const HIGH: i32 = 4;
/// Realtime GPU scheduling, for NVIDIA (default) and opt-in AMD capture/encode pipelines.
const REALTIME: i32 = 5;
/// Config key enabling opt-in realtime WDDM/D3D12/Vulkan GPU priority on AMD adapters.
pub const AMD_REALTIME_KEY: &str = "amd_realtime_gpu_priority";
/// Config key for the highest D3D11 GPU thread priority on the capture's device, on by default.
pub const CAPTURE_PRIORITY_KEY: &str = "capture_gpu_priority";
/// The highest D3D11 GPU thread priority (`IDXGIDevice::SetGPUThreadPriority`, -7 to 7).
const HIGHEST_THREAD: i32 = 7;
/// What a D3D11 device has when nobody asks for more.
const NORMAL_THREAD: i32 = 0;
/// `KMTQAITYPE_WDDM_2_7_CAPS`, whose bit 1 says hardware-accelerated GPU
/// scheduling is on.
const WDDM_2_7_CAPS: u32 = 70;

/// Whether the user opted into realtime GPU scheduling (`REALTIME` WDDM class and
/// `GLOBAL_REALTIME` D3D12/Vulkan queues) on AMD adapters. Off by default because
/// realtime priority on RDNA 4 / Adrenalin 26.11.2 causes severe 4K HDR capture,
/// conversion, and encode slowdowns (#256).
pub fn amd_realtime(config: &butterpollo_config::config::Config) -> bool {
    config.boolean(AMD_REALTIME_KEY, false)
}

/// The process's GPU scheduling class. AMD adapters stay at high (class 4) by
/// default and request realtime (class 5) only when `amd_realtime` is enabled
/// (`amd_realtime_gpu_priority = true`, #256). NVIDIA adapters request realtime
/// by default (including under Windows Hardware-Accelerated GPU Scheduling,
/// where class 4 lets GPU-heavy games and frame generation stall NVENC on every
/// other frame, #255: 7.8.0 had class 4 there and 7.8.1 took it back).
///
/// Realtime has a price beside a game that fills the GPU: the game loses some
/// frames and other programs can stop drawing (docs/nvenc.md has the numbers).
/// `nvenc_realtime_hags = false` lowers NVIDIA to high (class 4) for whom that
/// matters more. It counts unless HAGS is known to be off: `hags` is `None`
/// when Windows didn't say, and the user's choice stands then. Where realtime
/// is refused, [`apply_priority`] falls back to high.
fn priority(vendor: u32, hags: Option<bool>, realtime_hags: bool, amd_realtime: bool) -> i32 {
    if (butterpollo_media_policy::encoder_gpu::is_amd(vendor) && amd_realtime)
        || (butterpollo_media_policy::encoder_gpu::is_nvidia(vendor)
            && (hags == Some(false) || realtime_hags))
    {
        REALTIME
    } else {
        HIGH
    }
}

/// The GPU thread priority of a D3D11 device the host creates. This is the only place that
/// decides it.
///
/// `capture` is the `capture_gpu_priority` setting for the device a capture runs on, which also
/// does the D3D11 colour conversion and RTX Video. It is on by default, so that device has the
/// highest priority on every GPU make, NVIDIA included. Rubylight 8.0.0 said it had limited this
/// to AMD, but only [`raise_new_device`] did (#315). Whether the priority causes the idle load
/// and flicker reported there is not known, so the default stays and the setting turns it off.
///
/// Any other device (`None`) has the highest priority on AMD only, as in the virtual display
/// driver (`rubylight-vdisplay/driver/src/direct_3d_device.rs`, #263).
fn thread_priority(vendor: u32, capture: Option<bool>) -> i32 {
    if capture.unwrap_or_else(|| butterpollo_media_policy::encoder_gpu::is_amd(vendor)) {
        HIGHEST_THREAD
    } else {
        NORMAL_THREAD
    }
}

/// Best effort: a driver that refuses keeps the device's priority.
fn set_thread_priority(device: &ID3D11Device, priority: i32) {
    let result = device.cast::<IDXGIDevice>().and_then(|dxgi| {
        // SAFETY: `dxgi` is the live D3D11 device, and the call only affects how the GPU
        // schedules work submitted through it.
        unsafe { dxgi.SetGPUThreadPriority(priority) }
    });
    if let Err(error) = result {
        tracing::debug!(%error, priority, "the D3D11 device keeps its GPU thread priority");
    }
}

/// The priority of a device just created, before anything is known about its use. A capture's
/// device gets its own from [`configure`].
pub(crate) fn raise_new_device(device: &ID3D11Device, vendor: u32) {
    let priority = thread_priority(vendor, None);
    if priority != NORMAL_THREAD {
        set_thread_priority(device, priority);
    }
}

/// Default process GPU scheduling class for `vendor` and HAGS state.
#[cfg(test)]
fn default_priority(vendor: u32, hags: Option<bool>) -> i32 {
    priority(vendor, hags, true, false)
}
/// Whether hardware-accelerated GPU scheduling is on for the adapter `luid`, or `None` when
/// Windows doesn't answer.
///
/// # Safety
/// The symbols are gdi32's D3DKMT exports with these signatures.
unsafe fn hags(
    luid: LUID,
    open: unsafe extern "system" fn(*mut Open) -> i32,
    query: unsafe extern "system" fn(*mut Query) -> i32,
    close: unsafe extern "system" fn(*mut Close) -> i32,
) -> Option<bool> {
    let mut adapter = Open { luid, adapter: 0 };
    // SAFETY: Per the contract; every pointer is a live local, and the adapter handle is closed
    // once after the query.
    unsafe {
        if open(&mut adapter) < 0 {
            return None;
        }
        let mut caps = 0u32;
        let mut info = Query {
            adapter: adapter.adapter,
            kind: WDDM_2_7_CAPS,
            data: (&mut caps as *mut u32).cast(),
            size: 4,
        };
        let result = query(&mut info);
        close(&mut Close {
            adapter: adapter.adapter,
        });
        (result >= 0).then_some(caps & 2 != 0)
    }
}
type SetClass = unsafe extern "system" fn(*mut std::ffi::c_void, i32) -> i32;
type GetClass = unsafe extern "system" fn(*mut std::ffi::c_void, *mut i32) -> i32;
/// The class of a process nobody changed.
const NORMAL: i32 = 2;

/// This process's class in the graphics kernel.
trait Kernel {
    /// The class now, if Windows tells.
    fn class(&self) -> Option<i32>;
    /// Sets the class; an NTSTATUS.
    fn set_class(&self, class: i32) -> i32;
}
/// gdi32's D3DKMT exports.
struct Gdi {
    set: SetClass,
    get: Option<GetClass>,
    /// Outlives the functions above.
    library: Library,
}
impl Gdi {
    fn open() -> Result<Self> {
        let directory = std::env::var_os("SystemRoot").context("Windows directory missing")?;
        // SAFETY: gdi32 is a system library, the exports have these signatures, and the copied
        // function pointers are kept beside the library.
        unsafe {
            let library =
                Library::new(std::path::PathBuf::from(directory).join("System32/gdi32.dll"))?;
            let set = *library.get::<SetClass>(b"D3DKMTSetProcessSchedulingPriorityClass\0")?;
            let get = library
                .get::<GetClass>(b"D3DKMTGetProcessSchedulingPriorityClass\0")
                .ok()
                .map(|get| *get);
            Ok(Self { set, get, library })
        }
    }
    /// Whether hardware-accelerated GPU scheduling is on for `vendor`'s adapter `luid`, or `None`
    /// when Windows doesn't say. Asked only where the class or the log needs it.
    fn hags(&self, vendor: u32, luid: LUID) -> Option<bool> {
        use butterpollo_media_policy::encoder_gpu::{is_amd, is_nvidia};
        if !is_nvidia(vendor) && !is_amd(vendor) {
            return None;
        }
        // SAFETY: the exports have these signatures and the library outlives the calls.
        unsafe {
            let (Ok(open), Ok(query), Ok(close)) = (
                self.library
                    .get::<unsafe extern "system" fn(*mut Open) -> i32>(
                        b"D3DKMTOpenAdapterFromLuid\0",
                    ),
                self.library
                    .get::<unsafe extern "system" fn(*mut Query) -> i32>(
                        b"D3DKMTQueryAdapterInfo\0",
                    ),
                self.library
                    .get::<unsafe extern "system" fn(*mut Close) -> i32>(b"D3DKMTCloseAdapter\0"),
            ) else {
                return None;
            };
            hags(luid, *open, *query, *close)
        }
    }
    /// [`Self::hags`] for the adapter of `gpu`.
    fn device_hags(&self, gpu: &crate::capture::Device) -> Option<bool> {
        // SAFETY: the D3D11 device is live; its adapter and the description are owned.
        let desc = unsafe {
            let adapter = gpu.device.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?;
            adapter.GetDesc().ok()?
        };
        self.hags(gpu.vendor, desc.AdapterLuid)
    }
}
/// Whether hardware-accelerated GPU scheduling is known to be on for the adapter of `gpu`.
pub(crate) fn hardware_scheduled(gpu: &crate::capture::Device) -> bool {
    Gdi::open().is_ok_and(|kernel| kernel.device_hags(gpu) == Some(true))
}
impl Kernel for Gdi {
    fn class(&self) -> Option<i32> {
        let mut class = NORMAL;
        // SAFETY: the export has this signature and `class` is a live local.
        (unsafe { (self.get?)(GetCurrentProcess().0, &mut class) } >= 0).then_some(class)
    }
    fn set_class(&self, class: i32) -> i32 {
        // SAFETY: the export has this signature and takes the process's pseudo handle.
        unsafe { (self.set)(GetCurrentProcess().0, class) }
    }
}

struct ProcessPriority {
    /// The class before it was raised, while it is raised.
    previous: Option<i32>,
    configured: Option<i32>,
    /// The highest class given to those who hold it now. A second device's launch on another
    /// graphics card, or after a changed setting, does not lower it for a running stream.
    held: Option<i32>,
    /// How many [`Raised`] exist. The last one gives the class back.
    holders: usize,
    /// A denied realtime class has been warned about.
    realtime_warned: bool,
}
impl ProcessPriority {
    const fn new() -> Self {
        Self {
            previous: None,
            configured: None,
            held: None,
            holders: 0,
            realtime_warned: false,
        }
    }
    /// Raises the class to `wanted`, or to high where realtime is denied, but never below what a
    /// holder was given. Returns the class set.
    fn raise(&mut self, kernel: &impl Kernel, wanted: i32) -> Result<i32> {
        let before = self
            .previous
            .unwrap_or_else(|| kernel.class().unwrap_or(NORMAL));
        let class = apply_priority(
            |class| kernel.set_class(class),
            self.held.map_or(wanted, |held| wanted.max(held)),
            &mut self.realtime_warned,
        )?;
        self.previous = Some(before);
        self.configured = Some(class);
        if self.holders > 0 {
            self.held = Some(class);
        }
        Ok(class)
    }
    /// [`Self::raise`] for a new holder.
    fn raise_and_hold(&mut self, kernel: &impl Kernel, wanted: i32) -> Result<i32> {
        let class = self.raise(kernel, wanted)?;
        self.holders += 1;
        self.held = Some(class);
        Ok(class)
    }
    /// A stream holds the class, which returns to what the last capture had; the stream's own
    /// capture may still ask for less, after a changed setting. It counts even when Windows
    /// refuses. `kernel` is only asked for when there is something to set.
    fn hold_for_stream<K: Kernel>(&mut self, kernel: impl FnOnce() -> Result<K>) -> Result<()> {
        self.holders += 1;
        let Some(class) = self.configured else {
            return Ok(());
        };
        let kernel = kernel()?;
        let before = self
            .previous
            .unwrap_or_else(|| kernel.class().unwrap_or(NORMAL));
        let code = kernel.set_class(class);
        if code < 0 {
            bail!("resuming GPU process scheduling priority was denied ({code:#x})");
        }
        self.previous = Some(before);
        Ok(())
    }
    /// One [`Raised`] is gone; the last one gives back the class from before.
    fn let_go<K: Kernel>(&mut self, kernel: impl FnOnce() -> Result<K>) -> Result<()> {
        self.holders = self.holders.saturating_sub(1);
        if self.holders > 0 {
            return Ok(());
        }
        self.held = None;
        let Some(class) = self.previous else {
            return Ok(());
        };
        let code = kernel()?.set_class(class);
        if code < 0 {
            bail!("restoring GPU process scheduling priority was denied ({code:#x})");
        }
        self.previous = None;
        Ok(())
    }
}
static PROCESS_PRIORITY: Mutex<ProcessPriority> = Mutex::new(ProcessPriority::new());

fn state() -> MutexGuard<'static, ProcessPriority> {
    PROCESS_PRIORITY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Keeps the process's class raised. Streams and the devices made ahead of one each hold it; the
/// class from before returns with the last of them.
pub(crate) struct Raised(());
impl Drop for Raised {
    fn drop(&mut self) {
        if let Err(error) = state().let_go(Gdi::open) {
            tracing::debug!(%error, "restoring GPU process scheduling failed");
        }
    }
}

/// Whether the class is raised now. A stream's queue is made while it is
/// ([`crate::compute::Compute`]), as in a capture that makes its own.
pub(crate) fn raised() -> bool {
    state().previous.is_some()
}

/// For a stream's life. A reconnect may reuse a capture after the last stream gave the class back,
/// so what the last capture had returns at once.
pub(crate) fn for_stream() -> Raised {
    if let Err(error) = state().hold_for_stream(Gdi::open) {
        tracing::debug!(%error, "resuming GPU process scheduling failed");
    }
    Raised(())
}

/// For devices made ahead of their stream on `vendor`'s adapter `luid`: the class [`configure`]
/// would set, before there is a device.
pub(crate) fn raise_ahead(
    vendor: u32,
    luid: LUID,
    config: &butterpollo_config::config::Config,
) -> Result<Raised> {
    let kernel = Gdi::open()?;
    let wanted = wanted(vendor, kernel.hags(vendor, luid), config);
    let mut state = state();
    let class = state.raise_and_hold(&kernel, wanted)?;
    tracing::info!(
        vendor = format!("{vendor:#x}"),
        wanted,
        priority = class,
        "GPU process scheduling raised for devices made ahead"
    );
    Ok(Raised(()))
}

fn wanted(vendor: u32, hags: Option<bool>, config: &butterpollo_config::config::Config) -> i32 {
    priority(
        vendor,
        hags,
        config.boolean("nvenc_realtime_hags", true),
        amd_realtime(config),
    )
}

/// Set the scheduling class `wanted` through `set`, which returns an
/// NTSTATUS. Realtime needs administrator rights, which the capture helper in
/// the user's session lacks: a denied realtime falls back to high, the next
/// best rather than the default, and warns once per process (`warned`) with
/// the status. Returns the class set.
fn apply_priority(mut set: impl FnMut(i32) -> i32, wanted: i32, warned: &mut bool) -> Result<i32> {
    let code = set(wanted);
    if code >= 0 {
        return Ok(wanted);
    }
    if wanted <= HIGH {
        bail!("GPU process scheduling priority was denied ({code:#x})");
    }
    let fallback = set(HIGH);
    if fallback < 0 {
        bail!("GPU process scheduling priority was denied ({fallback:#x})");
    }
    if !std::mem::replace(warned, true) {
        tracing::warn!(
            status = format!("{code:#x}"),
            "Windows refused realtime GPU scheduling (it can need administrator rights), so the host runs at high, where encoding can fall behind a game that fills the GPU"
        );
    }
    Ok(HIGH)
}

pub fn configure(
    gpu: &crate::capture::Device,
    config: &butterpollo_config::config::Config,
) -> Result<()> {
    // These device settings are independent of the privileged process
    // scheduling class. Preserve them even if that later request is denied.
    let thread_priority =
        thread_priority(gpu.vendor, Some(config.boolean(CAPTURE_PRIORITY_KEY, true)));
    // Also when it is normal: `raise_new_device` may have raised this device.
    set_thread_priority(&gpu.device, thread_priority);
    // SAFETY: the D3D11 device is live and the call takes a plain number.
    if let Err(error) = unsafe { gpu.device.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1) } {
        tracing::debug!(%error, "capture GPU frame latency remains at its default");
    }
    let kernel = Gdi::open()?;
    let hags = kernel.device_hags(gpu);
    let wanted = wanted(gpu.vendor, hags, config);
    let priority = state().raise(&kernel, wanted)?;
    tracing::info!(
        vendor = format!("{:#x}", gpu.vendor),
        // Absent when Windows didn't say.
        hags,
        amd_realtime = amd_realtime(config),
        realtime_hags = config.boolean("nvenc_realtime_hags", true),
        wanted,
        priority,
        thread_priority,
        "GPU process scheduling configured"
    );
    Ok(())
}
/// Held by tests that change this process's class or make queues that depend on it.
#[cfg(test)]
pub(crate) static CLASS_TESTS: Mutex<()> = Mutex::new(());
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amd_stays_high_by_default_and_requests_realtime_only_when_opted_in() {
        assert_eq!(HIGH, 4);
        assert_eq!(REALTIME, 5);
        assert!(!amd_realtime(&butterpollo_config::config::Config::default()));
        let opted_in =
            butterpollo_config::config::Config::parse("amd_realtime_gpu_priority = true\n")
                .unwrap();
        assert!(amd_realtime(&opted_in));
        for hags in [None, Some(false), Some(true)] {
            for realtime_hags in [false, true] {
                assert_eq!(priority(0x1002, hags, realtime_hags, false), HIGH);
                assert_eq!(priority(0x1002, hags, realtime_hags, true), REALTIME);
            }
        }
        for vendor in [0x8086, 0] {
            for hags in [None, Some(false), Some(true)] {
                for realtime_hags in [false, true] {
                    for amd_rt in [false, true] {
                        assert_eq!(priority(vendor, hags, realtime_hags, amd_rt), HIGH);
                    }
                }
            }
        }
    }
    #[test]
    fn nvidia_requests_realtime_under_hags_by_default_and_high_when_disabled() {
        assert_eq!(REALTIME, 5);
        assert!(butterpollo_config::config::Config::default().boolean("nvenc_realtime_hags", true));
        for hags in [None, Some(false), Some(true)] {
            assert_eq!(default_priority(0x10de, hags), REALTIME);
            assert_eq!(default_priority(0x1002, hags), HIGH);
        }
        for amd_rt in [false, true] {
            assert_eq!(priority(0x10de, Some(false), true, amd_rt), REALTIME);
            assert_eq!(priority(0x10de, Some(false), false, amd_rt), REALTIME);
            assert_eq!(priority(0x10de, Some(true), true, amd_rt), REALTIME);
            assert_eq!(priority(0x10de, Some(true), false, amd_rt), HIGH);
        }
    }
    #[test]
    fn nvidia_stays_high_when_realtime_is_off_and_windows_does_not_say_whether_hags_is_on() {
        unsafe extern "system" fn opened(_: *mut Open) -> i32 {
            0
        }
        unsafe extern "system" fn refused_open(_: *mut Open) -> i32 {
            -1
        }
        unsafe extern "system" fn refused(_: *mut Query) -> i32 {
            -1
        }
        unsafe extern "system" fn off(_: *mut Query) -> i32 {
            0
        }
        unsafe extern "system" fn on(query: *mut Query) -> i32 {
            // SAFETY: `hags` passes a live query whose data is one u32.
            unsafe { *(*query).data.cast::<u32>() = 2 };
            0
        }
        unsafe extern "system" fn closed(_: *mut Close) -> i32 {
            0
        }
        // SAFETY: the stand-ins have the exports' signatures.
        let class = |open, query| unsafe {
            let hags = hags(LUID::default(), open, query, closed);
            (hags, priority(0x10de, hags, false, false))
        };
        assert_eq!(class(refused_open, on), (None, HIGH));
        assert_eq!(class(opened, refused), (None, HIGH));
        assert_eq!(class(opened, on), (Some(true), HIGH));
        assert_eq!(class(opened, off), (Some(false), REALTIME));
    }
    #[test]
    fn capture_devices_are_raised_on_every_gpu_unless_the_setting_is_off() {
        use butterpollo_config::config::Config;
        let setting = |text: &str| {
            Some(
                Config::parse(text)
                    .unwrap()
                    .boolean(CAPTURE_PRIORITY_KEY, true),
            )
        };
        for vendor in [0x10de, 0x1002, 0x8086, 0] {
            assert_eq!(thread_priority(vendor, setting("")), 7);
            assert_eq!(
                thread_priority(vendor, setting("capture_gpu_priority = false\n")),
                0
            );
        }
        // A device no capture runs on.
        assert_eq!(thread_priority(0x1002, None), 7);
        for vendor in [0x10de, 0x8086, 0] {
            assert_eq!(thread_priority(vendor, None), 0);
        }
    }
    #[test]
    fn the_setting_reaches_the_capture_device() -> Result<()> {
        let _com = crate::capture::ComGuard::new()?;
        let Ok(gpu) = crate::capture::Device::new("") else {
            // No hardware adapter here.
            return Ok(());
        };
        let device = gpu.device.cast::<IDXGIDevice>()?;
        let read = || {
            // SAFETY: only reads the live device's own priority.
            unsafe { device.GetGPUThreadPriority() }
        };
        // SAFETY: only sets the live device's own priority.
        if unsafe { device.SetGPUThreadPriority(HIGHEST_THREAD) }.is_err() {
            // The driver refuses, so there is nothing to compare.
            return Ok(());
        }
        for (setting, wanted) in [(false, NORMAL_THREAD), (true, HIGHEST_THREAD)] {
            set_thread_priority(&gpu.device, thread_priority(gpu.vendor, Some(setting)));
            assert_eq!(read()?, wanted, "vendor {:#x}", gpu.vendor);
        }
        Ok(())
    }
    #[test]
    fn denied_realtime_falls_back_to_high_and_warns_once() -> Result<()> {
        const ACCESS_DENIED: i32 = 0xc000_0022_u32 as i32;
        let deny_realtime = |class| if class == REALTIME { ACCESS_DENIED } else { 0 };
        let mut warned = false;
        let mut calls = Vec::new();
        let class = apply_priority(
            |class| {
                calls.push(class);
                deny_realtime(class)
            },
            REALTIME,
            &mut warned,
        )?;
        assert_eq!((class, warned), (HIGH, true));
        assert_eq!(calls, [REALTIME, HIGH]);
        // Later denials keep high without a second warning.
        assert_eq!(apply_priority(deny_realtime, REALTIME, &mut warned)?, HIGH);
        assert!(warned);
        // Realtime allowed, or high wanted: one call and no warning.
        let mut fresh = false;
        assert_eq!(apply_priority(|_| 0, REALTIME, &mut fresh)?, REALTIME);
        assert_eq!(apply_priority(|_| 0, HIGH, &mut fresh)?, HIGH);
        assert!(!fresh);
        // High denied too fails loudly with the status.
        for wanted in [HIGH, REALTIME] {
            let error = apply_priority(|_| ACCESS_DENIED, wanted, &mut fresh).unwrap_err();
            assert!(format!("{error}").contains("0xc0000022"), "{error}");
        }
        assert!(!fresh);
        Ok(())
    }
    /// A process whose class only the code under test changes.
    struct Fake {
        class: std::cell::Cell<i32>,
        sets: std::cell::RefCell<Vec<i32>>,
    }
    impl Fake {
        fn new(class: i32) -> Self {
            Self {
                class: std::cell::Cell::new(class),
                sets: Default::default(),
            }
        }
    }
    impl Kernel for &Fake {
        fn class(&self) -> Option<i32> {
            Some(self.class.get())
        }
        fn set_class(&self, class: i32) -> i32 {
            self.class.set(class);
            self.sets.borrow_mut().push(class);
            0
        }
    }
    #[test]
    fn a_launch_nobody_streams_gives_the_class_back() -> Result<()> {
        // Not the default, so that a guess instead of the class from before shows.
        let process = &Fake::new(3);
        let mut state = ProcessPriority::new();
        state.raise_and_hold(&process, HIGH)?;
        assert_eq!(process.class.get(), HIGH);
        state.let_go(|| Ok(process))?;
        assert_eq!(process.class.get(), 3);
        assert!(state.previous.is_none());
        Ok(())
    }
    #[test]
    fn the_class_stays_raised_from_the_launch_to_the_end_of_the_last_stream() -> Result<()> {
        let process = &Fake::new(3);
        let mut state = ProcessPriority::new();
        // The launch's devices, then the stream, whose capture takes them and asks once more.
        state.raise_and_hold(&process, HIGH)?;
        state.hold_for_stream(|| Ok(process))?;
        state.let_go(|| Ok(process))?;
        state.raise(&process, HIGH)?;
        assert_eq!(*process.sets.borrow(), [HIGH, HIGH, HIGH]);
        // The next launch makes its devices before this stream ends, and is given up later.
        state.raise_and_hold(&process, HIGH)?;
        state.let_go(|| Ok(process))?;
        assert_eq!(process.class.get(), HIGH, "the launch still needs it");
        state.let_go(|| Ok(process))?;
        assert_eq!(process.class.get(), 3);
        assert_eq!(
            process.sets.borrow().iter().filter(|c| **c == 3).count(),
            1,
            "given back once"
        );
        // A reconnect to the capture that is still there.
        state.hold_for_stream(|| Ok(process))?;
        assert_eq!(process.class.get(), HIGH);
        state.let_go(|| Ok(process))?;
        assert_eq!(process.class.get(), 3);
        Ok(())
    }
    #[test]
    fn another_devices_launch_never_lowers_the_class_of_a_running_stream() -> Result<()> {
        let process = &Fake::new(NORMAL);
        let mut state = ProcessPriority::new();
        // A stream on a card with realtime, then a launch and its capture that want high.
        state.hold_for_stream(|| Ok(process))?;
        assert_eq!(state.raise(&process, REALTIME)?, REALTIME);
        assert_eq!(state.raise_and_hold(&process, HIGH)?, REALTIME);
        assert_eq!(state.raise(&process, HIGH)?, REALTIME);
        assert!(process.sets.borrow().iter().all(|c| *c == REALTIME));
        state.let_go(|| Ok(process))?;
        state.let_go(|| Ok(process))?;
        assert_eq!(process.class.get(), NORMAL);
        // Realtime was turned off since: the next stream starts with what the last one had, and
        // its own capture lowers it.
        state.hold_for_stream(|| Ok(process))?;
        assert_eq!(process.class.get(), REALTIME);
        assert_eq!(state.raise(&process, HIGH)?, HIGH);
        assert_eq!(process.class.get(), HIGH);
        Ok(())
    }
    #[test]
    fn d3dkmt_structs_match_the_kernel_layout() {
        assert_eq!(std::mem::size_of::<Open>(), 12);
        assert_eq!(std::mem::size_of::<Query>(), 24);
        assert_eq!(std::mem::offset_of!(Query, data), 8);
        assert_eq!(std::mem::offset_of!(Query, size), 16);
        assert_eq!(std::mem::size_of::<Close>(), 4);
    }
    #[test]
    #[ignore = "requires a native D3D11 GPU"]
    fn live_adapter_configures_amd_high_by_default_and_realtime_when_opted_in() -> Result<()> {
        let _alone = CLASS_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        let _com = crate::capture::ComGuard::new()?;
        let gpu = crate::capture::Device::new("")?;
        let held = for_stream();
        let default_cfg = butterpollo_config::config::Config::default();
        configure(&gpu, &default_cfg)?;
        let device = gpu.device.cast::<IDXGIDevice>()?;
        let thread = || {
            // SAFETY: only reads the live device's own priority.
            unsafe { device.GetGPUThreadPriority() }
        };
        assert_eq!(thread()?, HIGHEST_THREAD);
        let default_class = state().configured;
        if butterpollo_media_policy::encoder_gpu::is_amd(gpu.vendor) {
            assert_eq!(default_class, Some(HIGH));
        }
        let opted_in =
            butterpollo_config::config::Config::parse("amd_realtime_gpu_priority = true\n")?;
        configure(&gpu, &opted_in)?;
        let opted_in_class = state().configured;
        if butterpollo_media_policy::encoder_gpu::is_amd(gpu.vendor) {
            assert!(
                matches!(opted_in_class, Some(HIGH) | Some(REALTIME)),
                "unexpected opted-in AMD priority class: {opted_in_class:?}"
            );
        }
        let off = butterpollo_config::config::Config::parse("capture_gpu_priority = false\n")?;
        configure(&gpu, &off)?;
        assert_eq!(thread()?, NORMAL_THREAD);
        drop(held);
        assert!(!raised());
        Ok(())
    }
}
