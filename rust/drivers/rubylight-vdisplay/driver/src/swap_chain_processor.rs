//! The swap-chain worker: one thread per assignment that drains the IddCx swap chain (so the
//! virtual monitor stays a live display) and pushes each composed frame into the monitor's
//! frame ring.
//!
//! From punktfunk's pf-vdisplay `swap_chain_processor.rs` by Enrico Bühler (unom), MIT OR
//! Apache-2.0, with the encode pool replaced by [`OpenRing12`] / [`OpenRing11`].
//!
//! Dual-mode:
//! - On IddCx 1.11 (`DeviceBackend::D3d12`), binds the `ID3D12Device` with
//!   `IddCxSwapChainSetDevice2` and copies or converts `pD3D12Surface` on its own compute queue
//!   (`Copier`, `GLOBAL_REALTIME` with `HIGH` fallback), beside the 3D queue a game may fill.
//! - On IddCx 1.10 (`DeviceBackend::D3d11`), binds `IDXGIDevice` with `IddCxSwapChainSetDevice`
//!   and passes the exact 1.10 `IDARG_IN_RELEASEANDACQUIREBUFFER2` prefix size.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use rubylight_vdisplay_proto::ring;
use wdk_sys::iddcx::{
    IDARG_IN_RELEASEANDACQUIREBUFFER2, IDARG_IN_SETREALTIMEGPUPRIORITY,
    IDARG_IN_SWAPCHAINSETDEVICE, IDARG_IN_SWAPCHAINSETDEVICE2,
    IDARG_IN_SWAPCHAINSETDEVICE2__bindgen_ty_1, IDARG_OUT_RELEASEANDACQUIREBUFFER2,
    IDDCX_METADATA2_VALID_FLAGS, IDDCX_SWAPCHAIN, IDDCX_SWAPCHAIN_DEVICE_TYPE,
};
use wdk_sys::{HANDLE, NTSTATUS};
use windows::Win32::Foundation::{HANDLE as WHANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Query,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_COLOR_SPACE_TYPE, DXGI_FORMAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIResource};
use windows::Win32::System::Threading::{SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::core::Interface;

use crate::copier::{Copier, CopyError};
use crate::direct_3d_device::{DeviceBackend, Direct3DDevice};
use crate::frame_retry::{
    BurstPacer, DirectCadence, PendingFrame, RetainedSnapshotPolicy, SeedGate, burst_min_interval,
};
use crate::frame_ring::{Frame, OpenRing11, OpenRing12, Pushed, RingHandles, qpc_now, shape12};
use crate::monitor::Monitor;
use crate::worker::{Mmcss, OwnedHandle, Sendable, wait_pace};

/// `E_PENDING`: the swap chain is valid but DWM composed nothing new.
const E_PENDING: u32 = 0x8000_000A;
/// Idle wait. Rings and stops arrive on the wake event; the timeout only keeps the ring's
/// heartbeat ticking over a desktop that composes nothing, so the host can tell an idle
/// desktop from a stalled worker.
const IDLE_WAIT_MS: u32 = 125;

fn hr_success(hr: NTSTATUS) -> bool {
    hr >= 0
}

/// Raise the swap chain's processing queue/device to realtime GPU priority (default on), so a
/// GPU-saturating game does not starve the copy every frame depends on. `RLVD_NO_RT_GPU`
/// (any value, then a device restart) turns it and the D3D11 GPU thread priority off.
pub fn rt_gpu_enabled() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::log::knob("RLVD_NO_RT_GPU").is_none())
}

/// Pace sustained over-rate swap-chain bursts (quarantined: default off). `RLVD_BURST_PACE=1`
/// opts in; `RLVD_NO_BURST_PACE` overrides and forces it off.
fn burst_pace_from_knobs(opt_in: Option<&str>, opt_out: Option<&str>) -> bool {
    if opt_out.is_some() {
        return false;
    }
    opt_in.is_some_and(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    })
}

fn burst_pace_enabled() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        burst_pace_from_knobs(
            crate::log::knob("RLVD_BURST_PACE").as_deref(),
            crate::log::knob("RLVD_NO_BURST_PACE").as_deref(),
        )
    })
}

pub struct SwapChainProcessor {
    terminate: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    /// Auto-reset event that ends the worker's idle wait. Closes as a field after `Drop`
    /// joined the worker, so [`Self::wake`] never signals a closed handle.
    wake: Option<OwnedHandle>,
    thread: Option<JoinHandle<()>>,
}

struct RunningGuard(Arc<AtomicBool>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl SwapChainProcessor {
    pub fn new() -> Self {
        let wake = OwnedHandle::event(false);
        if wake.is_none() {
            dbglog!("[rlvd] swap-chain: wake event creation failed; timeout-only idle wait");
        }
        Self {
            terminate: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            wake,
            thread: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn wake(&self) {
        if let Some(h) = &self.wake {
            // SAFETY: our own event, closed only after `Drop` joined the worker.
            let _ = unsafe { SetEvent(h.as_raw()) };
        }
    }

    /// Start the worker for a fresh assignment. It owns `swap_chain` and deletes it before
    /// returning; `monitor` is a weak link, so the worker never keeps its monitor alive.
    pub fn run(
        &mut self,
        swap_chain: crate::wdf::SwapChain,
        device: Arc<Direct3DDevice>,
        available_buffer_event: HANDLE,
        monitor: Weak<Monitor>,
    ) {
        let wake = self.wake.as_ref().map(|h| Sendable(h.as_raw()));
        let available_buffer_event = Sendable(available_buffer_event);
        let terminate = self.terminate.clone();
        let running = self.running.clone();
        running.store(true, Ordering::Release);
        let target_id = monitor.upgrade().map_or(0, |m| m.target_id());
        let spawned = thread::Builder::new()
            .name("rlvd-swapchain".into())
            .spawn(move || {
                let _running = RunningGuard(running);
                let wake = wake;
                let available_buffer_event = available_buffer_event;
                let _mmcss = Mmcss::distribution("swap-chain");
                match &device.backend {
                    DeviceBackend::D3d12(d3d12) => Self::run_d3d12(
                        swap_chain.raw(),
                        &device,
                        d3d12,
                        (wake.map(|w| w.0), available_buffer_event.0),
                        &terminate,
                        &monitor,
                        target_id,
                    ),
                    DeviceBackend::D3d11 {
                        device: d3d11,
                        context,
                    } => Self::run_d3d11(
                        swap_chain.raw(),
                        &device,
                        d3d11,
                        context,
                        (wake.map(|w| w.0), available_buffer_event.0),
                        &terminate,
                        &monitor,
                        target_id,
                    ),
                }
                dbglog!(
                    "[rlvd] swap-chain worker done (target={target_id}); deleting the swap chain"
                );
                drop(swap_chain);
            });
        match spawned {
            Ok(join_handle) => self.thread = Some(join_handle),
            Err(e) => {
                self.running.store(false, Ordering::Release);
                dbglog!("[rlvd] swap-chain worker did not start: {e}; deleting the swap chain");
                // Spawn dropped the closure, including its sole swap-chain owner.
            }
        }
    }

    /// IddCx 1.11 D3D12 swap-chain drain loop.
    fn run_d3d12(
        swap_chain: IDDCX_SWAPCHAIN,
        device: &Arc<Direct3DDevice>,
        d3d12: &ID3D12Device,
        events: (Option<WHANDLE>, HANDLE),
        terminate: &AtomicBool,
        monitor: &Weak<Monitor>,
        target_id: u32,
    ) {
        let (wake, available_buffer_event) = events;
        let queue = crate::copier::queue();
        let realtime = crate::copier::realtime(queue, device.vendor_id(), device.raised());
        let mut copier = match Copier::new(d3d12, queue, realtime) {
            Ok(c) => c,
            Err(e) => {
                dbglog!(
                    "[rlvd] swap-chain (D3D12): Copier::new failed ({e:?}, target={target_id})"
                );
                return;
            }
        };
        let set_device = IDARG_IN_SWAPCHAINSETDEVICE2 {
            Type: IDDCX_SWAPCHAIN_DEVICE_TYPE::IDDCX_SWAPCHAIN_DEVICE_TYPE_D3D12,
            Device: IDARG_IN_SWAPCHAINSETDEVICE2__bindgen_ty_1 {
                pD3d12Device: d3d12.as_raw().cast(),
            },
        };
        // SAFETY: `swap_chain` is live, `IddCxSwapChainSetDevice2` availability was verified in
        // `DriverEntry`, and `set_device` points at local storage.
        let hr = unsafe { wdk_iddcx::IddCxSwapChainSetDevice2(swap_chain, &set_device) };
        if !hr_success(hr) {
            dbglog!(
                "[rlvd] swap-chain (D3D12): SetDevice2 failed ({hr:#x}, target={target_id}); waiting for a fresh swap chain"
            );
            return;
        }

        let burst_pace = burst_pace_enabled();
        let pace_timer = if burst_pace {
            let timer = OwnedHandle::high_res_timer();
            dbglog!(
                "[rlvd] swap-chain (D3D12): burst pacing enabled via RLVD_BURST_PACE (high_res_timer={}, target={target_id})",
                timer.is_some()
            );
            timer
        } else {
            None
        };

        let Some(worker_guard) = WorkerRingGuard::enter(monitor) else {
            return;
        };
        let worker_id = worker_guard.worker_id;
        // For the last picture: an ordinary wait ends with a 15.6 ms tick, up to that much too late.
        let last_timer = OwnedHandle::high_res_timer();
        let mut rings = RingState12::default();
        let mut pacer = BurstPacer::default();
        let mut logged_frame = false;

        loop {
            if terminate.load(Ordering::Relaxed) {
                break;
            }
            // Live query, not only the cached flag: an idle worker must notice a removed
            // adapter itself instead of freezing on a heartbeat-alive header while the
            // device is gone (#263).
            if !device.is_alive() {
                dbglog!(
                    "[rlvd] swap-chain (D3D12): device epoch {} {} (target={target_id}); exiting for reassignment",
                    device.epoch(),
                    if device.is_hardware_removed() {
                        "removed"
                    } else {
                        "retired"
                    }
                );
                break;
            }
            let Some(owner) = monitor.upgrade() else {
                break;
            };
            if rings.refresh(&owner, device, d3d12, &mut copier, worker_id) {
                pacer.on_idle();
            }
            drop(owner);
            if device.is_retired() {
                break;
            }
            rings.beat();

            if copier.full() {
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }
            let mut in_args = IDARG_IN_RELEASEANDACQUIREBUFFER2::default();
            #[allow(clippy::cast_possible_truncation)]
            {
                in_args.Size = size_of::<IDARG_IN_RELEASEANDACQUIREBUFFER2>() as u32;
            }
            in_args.AcquireSystemMemoryBuffer = 0;
            in_args.pD3D12CommandQueue = copier.queue().as_raw().cast();
            // This call gives the surfaces before it back to Windows. A picture that is skipped
            // submits nothing, so without this the last converted one would stay referenced here.
            copier.release_completed();
            let mut buffer = IDARG_OUT_RELEASEANDACQUIREBUFFER2::default();
            buffer.MetaData.Size = size_of_val(&buffer.MetaData) as u32;
            // SAFETY: `swap_chain` is live, in/out point at local storage, and `copier.queue()`
            // outlives every acquire of this worker.
            let hr: NTSTATUS = unsafe {
                wdk_iddcx::IddCxSwapChainReleaseAndAcquireBuffer2(
                    swap_chain,
                    &mut in_args,
                    &mut buffer,
                )
            };

            if (hr as u32) == E_PENDING {
                // Release completed copy-list references (including DWM swap-chain surfaces)
                // before idling so idle desktops do not pin swap-chain buffers indefinitely.
                copier.release_completed();
                let Some(owner) = monitor.upgrade() else {
                    break;
                };
                if rings.retry(&owner, device, d3d12, &mut copier) {
                    break;
                }
                let mut wait_ms = rings.wait_ms();
                let last_due = rings.direct_cadence.last_due_in(Instant::now());
                let armed = last_due.and_then(|left| last_timer.as_ref().filter(|t| t.arm(left)));
                if let Some(left) = last_due
                    && armed.is_none()
                {
                    let left = u32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(wait_ms);
                    wait_ms = wait_ms.min(left.max(1));
                }
                drop(owner);
                let surface = WHANDLE(available_buffer_event.cast());
                let timer = armed.map(OwnedHandle::as_raw);
                let mut events = [surface; 3];
                let mut count = 0;
                for event in [wake, Some(surface), timer].into_iter().flatten() {
                    events[count] = event;
                    count += 1;
                }
                // SAFETY: `surface` is live for this assignment; `wake` and the timer outlive the wait.
                let waited = unsafe { WaitForMultipleObjects(&events[..count], false, wait_ms) };
                if waited == WAIT_TIMEOUT || (waited.0 - WAIT_OBJECT_0.0) < count as u32 {
                    continue;
                }
                dbglog!(
                    "[rlvd] swap-chain (D3D12): idle wait -> {:#x} (target={target_id}); exiting",
                    waited.0
                );
                break;
            } else if hr_success(hr) {
                let acquire_at = Instant::now();
                // Windows took the skipped picture back when it handed over this one.
                rings.direct_cadence.acquired();
                let meta = &buffer.MetaData;
                let frame = Frame {
                    present_qpc: meta.PresentDisplayQPCTime,
                    acquire_qpc: qpc_now(),
                    frame_number: u64::from(meta.PresentationFrameNumber),
                };
                let dxgi = meta.pSurface as *mut core::ffi::c_void;
                // SAFETY: non-null `pSurface` carries an acquire reference adopted once.
                let dxgi = (!dxgi.is_null()).then(|| unsafe { IDXGIResource::from_raw(dxgi) });
                let d3d12_flag =
                    IDDCX_METADATA2_VALID_FLAGS::IDDCX_METADATA2_VALID_FLAGS_D3D12_SURFACE;
                let raw = meta.pD3D12Surface as *mut core::ffi::c_void;
                let surface = (meta.ValidFlags & d3d12_flag != 0 && !raw.is_null())
                    // SAFETY: non-null `pD3D12Surface` with D3D12_SURFACE flag carries one reference.
                    .then(|| unsafe { ID3D12Resource::from_raw(raw) });
                if !logged_frame {
                    // SAFETY: plain descriptor query on the live surface.
                    let flags = surface.as_ref().map(|s| unsafe { s.GetDesc() }.Flags.0);
                    dbglog!(
                        "[rlvd] swap-chain (D3D12): first frame acquired (target={target_id}, d3d12={}, dxgi={}, flags={flags:x?})",
                        surface.is_some(),
                        dxgi.is_some()
                    );
                    logged_frame = true;
                }
                drop(dxgi);
                let mut lost = false;
                if let Some(surface) = &surface
                    && let Some(owner) = monitor.upgrade()
                {
                    lost = rings.push(
                        &owner,
                        device,
                        d3d12,
                        &mut copier,
                        surface,
                        (meta.HwProtectedSurface == 0)
                            .then_some(DXGI_COLOR_SPACE_TYPE(meta.SurfaceColorSpace as i32)),
                        frame,
                        acquire_at,
                    );
                } else if surface.is_none() {
                    rings.readable_source = None;
                    rings.retained.latest = false;
                    rings.retained.gate.acquired();
                    if let Some(h) = &rings.handles {
                        h.cancel_preparation();
                        if h.is_direct() {
                            h.reject_direct(0);
                            rings.retained.forget();
                        }
                    }
                }
                // The copier keeps its own references until the GPU is done, and the cadence keeps
                // a skipped picture until the next acquisition.
                drop(surface);
                // SAFETY: `swap_chain` is live.
                let hr = unsafe { wdk_iddcx::IddCxSwapChainFinishedProcessingFrame(swap_chain) };
                if !hr_success(hr) || lost {
                    break;
                }
                if burst_pace && !terminate.load(Ordering::Relaxed) {
                    let (active_consumer, rate_mhz) = if rings.is_open() {
                        (true, rings.stream_rate_mhz())
                    } else {
                        (false, 0)
                    };
                    let min_interval = burst_min_interval(active_consumer, rate_mhz);
                    let wait = pacer.on_frame(acquire_at, Instant::now(), min_interval);
                    if !wait.is_zero() {
                        // SAFETY: `wake` outlives this thread.
                        unsafe { wait_pace(wake, pace_timer.as_ref(), wait) };
                    }
                }
            } else {
                dbglog!(
                    "[rlvd] swap-chain (D3D12): acquire -> {:#010x} (target={target_id}); exiting",
                    hr as u32
                );
                break;
            }
        }
        rings.teardown(device, d3d12, copier);
        drop(worker_guard);
    }

    /// IddCx 1.10 D3D11 fallback swap-chain drain loop.
    #[allow(clippy::too_many_arguments)]
    fn run_d3d11(
        swap_chain: IDDCX_SWAPCHAIN,
        device: &Arc<Direct3DDevice>,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        events: (Option<WHANDLE>, HANDLE),
        terminate: &AtomicBool,
        monitor: &Weak<Monitor>,
        target_id: u32,
    ) {
        let (wake, available_buffer_event) = events;
        let dxgi_device = match d3d11.cast::<IDXGIDevice>() {
            Ok(d) => d,
            Err(e) => {
                dbglog!("[rlvd] swap-chain (D3D11): ID3D11Device is not an IDXGIDevice: {e:?}");
                return;
            }
        };
        let set_device = IDARG_IN_SWAPCHAINSETDEVICE {
            pDevice: dxgi_device.as_raw().cast(),
        };
        // SAFETY: the swap chain is live; `set_device` points at local storage.
        let hr = unsafe { wdk_iddcx::IddCxSwapChainSetDevice(swap_chain, &set_device) };
        if !hr_success(hr) {
            dbglog!(
                "[rlvd] swap-chain (D3D11): SetDevice failed ({hr:#x}, target={target_id}); waiting for a fresh swap chain"
            );
            return;
        }
        // `GPU thread` is what the card's driver granted this device; a refusal of either leaves
        // the copies at the priority they have.
        let thread = device.thread_priority();
        if device.raised() {
            let rt = IDARG_IN_SETREALTIMEGPUPRIORITY {
                pDevice: dxgi_device.as_raw().cast(),
            };
            // SAFETY: the bound swap chain and its device, alive across the synchronous call.
            let hr = unsafe { wdk_iddcx::IddCxSetRealtimeGPUPriority(swap_chain, &rt) };
            dbglog!(
                "[rlvd] swap-chain (D3D11): realtime GPU priority -> {hr:#x} (vendor={:#x}, GPU thread {thread:?}, target={target_id}; RLVD_NO_RT_GPU disables)",
                device.vendor_id()
            );
        } else {
            dbglog!(
                "[rlvd] swap-chain (D3D11): normal GPU priority (vendor={:#x}, GPU thread {thread:?}, target={target_id})",
                device.vendor_id()
            );
        }
        drop(dxgi_device);

        // On IddCx 1.10 OSes, pass the exact 1.10 prefix size of `IDARG_IN_RELEASEANDACQUIREBUFFER2`
        // (excluding the trailing 1.11 `pD3D12CommandQueue` field).
        // SAFETY: IddCx loaded the driver.
        let acquire_in_size = if unsafe { wdk_iddcx::client_newer_than_framework() } {
            core::mem::offset_of!(IDARG_IN_RELEASEANDACQUIREBUFFER2, pD3D12CommandQueue) as u32
        } else {
            size_of::<IDARG_IN_RELEASEANDACQUIREBUFFER2>() as u32
        };

        let burst_pace = burst_pace_enabled();
        let pace_timer = if burst_pace {
            let timer = OwnedHandle::high_res_timer();
            dbglog!(
                "[rlvd] swap-chain (D3D11): burst pacing enabled via RLVD_BURST_PACE (high_res_timer={}, target={target_id})",
                timer.is_some()
            );
            timer
        } else {
            None
        };

        let Some(worker_guard) = WorkerRingGuard::enter(monitor) else {
            return;
        };
        let worker_id = worker_guard.worker_id;
        let mut rings = RingState11::default();
        let mut pacer = BurstPacer::default();
        let mut logged_frame = false;

        loop {
            if terminate.load(Ordering::Relaxed) {
                break;
            }
            // Live query, not only the cached flag: an idle worker must notice a removed
            // adapter itself instead of freezing on a heartbeat-alive header while the
            // device is gone (#263).
            if !device.is_alive() {
                dbglog!(
                    "[rlvd] swap-chain (D3D11): device epoch {} {} (target={target_id}); exiting for reassignment",
                    device.epoch(),
                    if device.is_hardware_removed() {
                        "removed"
                    } else {
                        "retired"
                    }
                );
                break;
            }
            let Some(owner) = monitor.upgrade() else {
                break;
            };
            if rings.refresh(&owner, device, d3d11, context, worker_id) {
                pacer.on_idle();
            }
            drop(owner);
            if device.is_retired() {
                break;
            }
            rings.beat();

            let mut in_args = IDARG_IN_RELEASEANDACQUIREBUFFER2 {
                Size: acquire_in_size,
                AcquireSystemMemoryBuffer: 0,
                ..Default::default()
            };
            let mut buffer = IDARG_OUT_RELEASEANDACQUIREBUFFER2::default();
            // SAFETY: the swap chain is live; in/out point at local storage.
            let hr: NTSTATUS = unsafe {
                wdk_iddcx::IddCxSwapChainReleaseAndAcquireBuffer2(
                    swap_chain,
                    &mut in_args,
                    &mut buffer,
                )
            };

            if (hr as u32) == E_PENDING {
                let Some(owner) = monitor.upgrade() else {
                    break;
                };
                if rings.retry(&owner, device, d3d11, context) {
                    break;
                }
                let wait_ms = rings.wait_ms();
                drop(owner);
                let surface = WHANDLE(available_buffer_event.cast());
                // SAFETY: `surface` is live for this assignment; `w` outlives this thread.
                let waited = unsafe {
                    match wake {
                        Some(w) => WaitForMultipleObjects(&[w, surface], false, wait_ms),
                        None => WaitForSingleObject(surface, wait_ms),
                    }
                };
                if waited == WAIT_OBJECT_0
                    || waited == WAIT_TIMEOUT
                    || waited.0 == WAIT_OBJECT_0.0 + 1
                {
                    continue;
                }
                dbglog!(
                    "[rlvd] swap-chain (D3D11): idle wait -> {:#x} (target={target_id}); exiting",
                    waited.0
                );
                break;
            } else if hr_success(hr) {
                let acquire_at = Instant::now();
                let frame = Frame {
                    present_qpc: buffer.MetaData.PresentDisplayQPCTime,
                    acquire_qpc: qpc_now(),
                    frame_number: u64::from(buffer.MetaData.PresentationFrameNumber),
                };
                if !logged_frame {
                    dbglog!("[rlvd] swap-chain (D3D11): first frame acquired (target={target_id})");
                    logged_frame = true;
                }
                let mut lost = false;
                let raw = buffer.MetaData.pSurface as *mut core::ffi::c_void;
                if !raw.is_null() {
                    // SAFETY: `raw` is the live surface IddCx handed over with one reference.
                    let res = unsafe { IDXGIResource::from_raw(raw) };
                    if let Ok(tex) = res.cast::<ID3D11Texture2D>()
                        && let Some(owner) = monitor.upgrade()
                    {
                        lost = rings.push(&owner, device, d3d11, context, &tex, frame, acquire_at);
                    }
                }
                // SAFETY: the swap chain is live.
                let hr = unsafe { wdk_iddcx::IddCxSwapChainFinishedProcessingFrame(swap_chain) };
                if !hr_success(hr) || lost {
                    break;
                }
                if burst_pace && !terminate.load(Ordering::Relaxed) {
                    let (active_consumer, rate_mhz) = if rings.is_open() {
                        (true, rings.stream_rate_mhz())
                    } else {
                        (false, 0)
                    };
                    let min_interval = burst_min_interval(active_consumer, rate_mhz);
                    let wait = pacer.on_frame(acquire_at, Instant::now(), min_interval);
                    if !wait.is_zero() {
                        // SAFETY: `wake` outlives this thread.
                        unsafe { wait_pace(wake, pace_timer.as_ref(), wait) };
                    }
                }
            } else {
                break;
            }
        }
        rings.teardown(device);
        drop(worker_guard);
    }
}

impl Drop for SwapChainProcessor {
    fn drop(&mut self) {
        if let Some(handle) = self.thread.take() {
            self.terminate.store(true, Ordering::Relaxed);
            self.wake();
            // Never strand IddCx's control queue behind a faulting worker. We
            // cannot detach it while it borrows framework handles. The INF
            // requires ProcessSharingDisabled, so only this driver is lost.
            use std::os::windows::io::AsRawHandle;
            // SAFETY: the join handle owns this thread handle until join.
            if unsafe { WaitForSingleObject(WHANDLE(handle.as_raw_handle()), 5000) }
                != WAIT_OBJECT_0
            {
                dbglog!("[rlvd] swap-chain worker did not stop in 5 s; ending isolated driver");
                std::process::abort();
            }
            let _ = handle.join();
        }
    }
}

/// Tracks one swap-chain worker's presence in `Monitor`'s ring-clear handoff.
struct WorkerRingGuard {
    monitor: Weak<Monitor>,
    worker_id: u64,
}

impl WorkerRingGuard {
    fn enter(monitor: &Weak<Monitor>) -> Option<Self> {
        let owner = monitor.upgrade()?;
        let worker_id = owner.enter_ring_worker();
        Some(Self {
            monitor: monitor.clone(),
            worker_id,
        })
    }
}

impl Drop for WorkerRingGuard {
    fn drop(&mut self) {
        if let Some(owner) = self.monitor.upgrade() {
            owner.exit_ring_worker(self.worker_id);
        }
    }
}

// ---------------------------------------------------------------------------
// D3D12 worker ring & retained state
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RingState12 {
    seen: Option<u64>,
    handles: Option<Arc<RingHandles>>,
    open: Option<OpenRing12>,
    /// Shape of the last readable acquisition, even when the sparse
    /// retained snapshot belongs to an older desktop picture.
    readable_source: Option<(u32, u32, u32)>,
    retained: Retained12,
    /// Stream-rate cadence gate used exclusively while `handles` is a direct-conversion ring.
    direct_cadence: DirectCadence<Skipped12>,
    /// Set when `close_open_ring` already spent its bounded drain budget without completing.
    drain_failed: bool,
}

/// A picture the cadence passed over. The driver owns the swap chain's surface until Windows hands
/// over a newer one, so it is converted from there if that never happens.
struct Skipped12 {
    surface: ID3D12Resource,
    desc: D3D12_RESOURCE_DESC,
    frame: Frame,
}

#[derive(Default)]
struct Retained12 {
    texture: Option<(ID3D12Resource, D3D12_RESOURCE_DESC)>,
    /// An RGB snapshot loses its original IddCx color space and access flags.
    direct_eligible: bool,
    /// The snapshot is the last acquisition. Continuous motion deliberately skips snapshots, and
    /// an older one waits at a live switch between RGB and converted output (`gate`).
    latest: bool,
    gate: SeedGate,
    pending: PendingFrame,
    last_published: Option<Instant>,
    last_retained: Option<Instant>,
}

fn direct_color(format: u32, color: Option<DXGI_COLOR_SPACE_TYPE>) -> bool {
    matches!(
        (format, color),
        (
            ring::FORMAT_BGRA8,
            Some(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709)
        ) | (
            ring::FORMAT_RGBA16F,
            Some(DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709)
        )
    )
}

impl Retained12 {
    /// Whether a snapshot may go into a ring: a converting one takes only what the shader may read,
    /// and nothing after a newer picture it could not read.
    fn may_seed(&self, direct: bool, readable: bool) -> bool {
        !direct || (self.direct_eligible && readable)
    }

    /// Windows' newest picture can't be read, so an older one must not follow it.
    fn forget(&mut self) {
        self.pending.clear();
        self.last_retained = None;
        self.latest = false;
        self.gate.acquired();
    }

    fn matches_shape(&self, desc: &D3D12_RESOURCE_DESC) -> bool {
        self.texture
            .as_ref()
            .is_some_and(|(_, d)| shape12(d) == shape12(desc))
    }

    fn texture(
        &mut self,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Option<&ID3D12Resource> {
        if !self
            .texture
            .as_ref()
            .is_some_and(|(_, d)| shape12(d) == (width, height, format.0 as u32))
        {
            if self.texture.is_some() {
                let _ = copier.drain_gpu(d3d12);
            }
            self.texture = None;
            self.pending.clear();
            self.last_retained = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: u64::from(width),
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_NONE,
            };
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let mut texture: Option<ID3D12Resource> = None;
            // SAFETY: plain default-heap 2D texture on the live D3D12 device.
            let made = unsafe {
                d3d12.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut texture,
                )
            };
            if let Err(e) = made {
                dbglog!("[rlvd] swap-chain (D3D12): retained texture failed: {e:?}");
                return None;
            }
            self.texture = texture.map(|t| (t, desc));
        }
        self.texture.as_ref().map(|(t, _)| t)
    }

    fn can_retain(desc: &D3D12_RESOURCE_DESC) -> bool {
        desc.SampleDesc.Count == 1 && desc.DepthOrArraySize == 1 && desc.MipLevels <= 1
    }

    fn keep(
        &mut self,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        surface: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        frame: Frame,
        now: Instant,
    ) {
        self.pending.clear();
        self.last_retained = None;
        if !Self::can_retain(desc) {
            return;
        }
        let (width, height, _) = shape12(desc);
        let Some(texture) = self.texture(d3d12, copier, width, height, desc.Format) else {
            return;
        };
        match copier.copy(&[(texture, surface)], None) {
            Ok(()) => {
                self.latest = true;
                self.pending.set(frame);
                self.last_retained = Some(now);
            }
            // A card that can't keep up says so for almost every picture.
            Err(CopyError::Busy) => {}
            Err(e) => dbglog!("[rlvd] swap-chain (D3D12): keeping retained frame failed: {e:?}"),
        }
    }

    fn seed(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        ring: &mut OpenRing12,
    ) {
        let (Some((texture, desc)), Some(current)) = (&self.texture, self.pending.current()) else {
            return;
        };
        if !ring.fits(desc) {
            return;
        }
        let now = qpc_now();
        let frame = Frame {
            present_qpc: now,
            acquire_qpc: now,
            frame_number: current.frame_number,
        };
        self.pending.set(frame);
        let pushed = self
            .pending
            .retry(|frame| ring.seed(device, d3d12, copier, texture, desc, frame));
        dbglog!("[rlvd] frame ring (D3D12) seeded with retained frame: {pushed:?}");
    }

    fn fits(&self, ring: &OpenRing12) -> bool {
        !self.gate.is_waiting()
            && self.pending.is_pending()
            && self
                .texture
                .as_ref()
                .is_some_and(|(_, desc)| ring.fits(desc))
    }

    fn retry(
        &mut self,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        ring: &mut OpenRing12,
    ) -> Option<Pushed> {
        if !self.fits(ring) {
            return None;
        }
        let (texture, desc) = self.texture.as_ref()?;
        self.pending
            .retry(|frame| ring.retry(device, d3d12, copier, texture, desc, frame))
    }
}

impl RingState12 {
    fn close_open_ring(
        &mut self,
        monitor: &Monitor,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
    ) -> bool {
        monitor.stats.ring_open_gen.store(0, Ordering::Release);
        let drained = if self.open.is_some() {
            copier.drain_gpu(d3d12)
        } else {
            true
        };
        self.open = None;
        self.handles = None;
        self.direct_cadence.reset();
        drained
    }

    fn teardown(&mut self, device: &Arc<Direct3DDevice>, d3d12: &ID3D12Device, mut copier: Copier) {
        if let Some(h) = &self.handles {
            h.cancel_preparation();
        }
        // Always drain or verify confirmed hardware removal before dropping D3D12
        // textures, command allocators, and fences — never skip GPU draining merely
        // because `device` was software-retired (`retire_pool` or a drain timeout).
        let drained = if self.drain_failed {
            copier.try_complete_or_removed(d3d12)
        } else {
            copier.drain_gpu(d3d12)
        };
        self.open = None;
        self.handles = None;
        self.direct_cadence.reset();
        self.retained.texture = None;
        if copier.compiling() || (!drained && !device.is_hardware_removed()) {
            crate::copier::defer_drop(copier, Arc::clone(device), d3d12.clone());
        }
    }

    fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn stream_rate_mhz(&self) -> u32 {
        self.handles
            .as_ref()
            .map_or(0, |h| h.header().stream_rate_mhz())
    }

    fn refresh(
        &mut self,
        monitor: &Monitor,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        worker_id: u64,
    ) -> bool {
        let sequence = monitor.ring_gen.load(Ordering::Acquire);
        if self.seen == Some(sequence) {
            // This handshake belongs to the old RGB generation. Publish as
            // usual until compilation finishes, even for an idle desktop.
            if let Some(h) = &self.handles
                && self.open.is_some()
                && !h.is_direct()
                && h.header().direct_setup() == ring::DirectSetup::Requested
            {
                if self.readable_source != Some((h.width, h.height, h.format)) {
                    h.header().direct_prepared(false);
                } else if let Some(ready) =
                    copier.warm_direct(d3d12, sequence, h.format == ring::FORMAT_RGBA16F)
                {
                    h.header().direct_prepared(ready);
                }
            }
            return false;
        }
        let (seq, handles) = monitor.ring();
        self.seen = Some(seq);
        if let (Some(open), Some(h)) = (&self.open, &handles)
            && open.is(h)
        {
            monitor.note_ring_settled(worker_id, Some(h.generation), seq);
            return true;
        }
        // Check both sides. A transition may go through a clear with no active ring.
        self.retained
            .gate
            .replacing(self.handles.iter().chain(&handles).any(|h| h.is_direct()));
        if !self.close_open_ring(monitor, d3d12, copier) {
            self.drain_failed = true;
            if !device.is_hardware_removed() {
                device.retire();
            }
            return true;
        }
        monitor.note_ring_settled(worker_id, None, seq);
        self.handles = handles;
        let Some(h) = &self.handles else {
            return true;
        };
        match OpenRing12::open(h.clone(), device, d3d12, copier) {
            Ok(mut open) => {
                // Opening resources may have overlapped a host timeout or mode switch.
                if monitor.ring_gen.load(Ordering::Acquire) != seq {
                    return true;
                }
                dbglog!(
                    "[rlvd] frame ring {} open (D3D12): {} x {}x{} format {} (target={})",
                    h.generation,
                    h.slot_count,
                    h.width,
                    h.height,
                    h.format,
                    monitor.target_id()
                );
                monitor
                    .stats
                    .ring_open_gen
                    .store(h.generation, Ordering::Release);
                let readable = self.readable_source == Some((h.width, h.height, h.format));
                let seeds = self.retained.may_seed(h.is_direct(), readable);
                if !seeds && self.retained.pending.current().is_some() {
                    h.reject_direct(h.format);
                }
                let at_once = self
                    .retained
                    .gate
                    .opened(self.retained.latest, Instant::now());
                if at_once && seeds {
                    self.retained.seed(device, d3d12, copier, &mut open);
                }
                let generation = h.generation;
                self.direct_cadence.reset();
                self.open = Some(open);
                monitor.note_ring_settled(worker_id, Some(generation), seq);
            }
            Err((status, detail)) => {
                dbglog!(
                    "[rlvd] frame ring {} (D3D12) did not open: status {status} detail {detail:#x}",
                    h.generation
                );
                h.open_failed(status, detail);
            }
        }
        true
    }

    fn beat(&self) {
        if let Some(h) = &self.handles {
            h.header().beat(qpc_now());
        }
    }

    fn retry(
        &mut self,
        monitor: &Monitor,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
    ) -> bool {
        if self.seen != Some(monitor.ring_gen.load(Ordering::Acquire)) {
            return false;
        }
        let Some(open) = &mut self.open else {
            return false;
        };
        if self.retained.gate.take_due(Instant::now()) {
            // The desktop stayed still since the ring changed, so nothing newer is lost.
            self.retained.seed(device, d3d12, copier, open);
        }
        match self.retained.retry(device, d3d12, copier, open) {
            Some(Pushed::Published) => {
                monitor.stats.pushed.fetch_add(1, Ordering::AcqRel);
            }
            Some(Pushed::DeviceLost) => return true,
            _ => {}
        }
        let now = Instant::now();
        let Some(Skipped12 {
            surface,
            desc,
            frame,
        }) = self.direct_cadence.take_last(now)
        else {
            return false;
        };
        // Motion stopped on a skipped picture.
        match open.last(device, d3d12, copier, &surface, &desc, frame) {
            Pushed::Published => {
                monitor.stats.pushed.fetch_add(1, Ordering::AcqRel);
                self.retained.last_published = Some(now);
            }
            // No room for it: keep a copy, which is tried again like any other.
            Pushed::Dropped | Pushed::Mismatch => {
                self.direct_cadence.on_not_published();
                self.retained.direct_eligible = true;
                self.retained
                    .keep(d3d12, copier, &surface, &desc, frame, now);
            }
            Pushed::DeviceLost => return true,
        }
        // Windows was told already that every read of this picture is on the queue, so it waits for
        // none of these before it draws there again. The desktop stands still: wait for them here.
        if copier.drain_gpu(d3d12) {
            return false;
        }
        self.drain_failed = true;
        if !device.is_hardware_removed() {
            device.retire();
        }
        true
    }

    fn wait_ms(&self) -> u32 {
        if self.retained.gate.is_waiting() {
            self.retained.gate.wait_ms(Instant::now(), IDLE_WAIT_MS)
        } else if self
            .open
            .as_ref()
            .is_some_and(|open| self.retained.fits(open))
        {
            self.retained.pending.wait_ms()
        } else {
            IDLE_WAIT_MS
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        monitor: &Monitor,
        device: &Direct3DDevice,
        d3d12: &ID3D12Device,
        copier: &mut Copier,
        surface: &ID3D12Resource,
        color: Option<DXGI_COLOR_SPACE_TYPE>,
        frame: Frame,
        now: Instant,
    ) -> bool {
        // SAFETY: plain descriptor query on the live swap-chain surface.
        let desc = unsafe { surface.GetDesc() };
        let (width, height, format) = shape12(&desc);
        let stats = &monitor.stats;
        stats.surface_size.store(
            u64::from(width) | (u64::from(height) << 32),
            Ordering::Release,
        );
        stats.surface_format.store(format, Ordering::Release);
        stats.acquired.fetch_add(1, Ordering::AcqRel);
        let eligible =
            direct_color(format, color) && crate::copier::direct::Direct::shader_readable(&desc);
        self.readable_source = eligible.then_some((width, height, format));
        if let Some(h) = &self.handles
            && self.readable_source != Some((h.width, h.height, h.format))
        {
            h.cancel_preparation();
        }
        self.retained.latest = false;
        self.retained.gate.acquired();
        if !eligible && let Some(h) = self.handles.as_ref().filter(|h| h.is_direct()) {
            h.header().set_surface(width, height, format);
            h.reject_direct(format);
            if color.is_none() {
                // Never use a hardware-protected image as a shader input or a retry source.
                self.retained.forget();
                return false;
            }
        }
        let current = self.seen == Some(monitor.ring_gen.load(Ordering::Acquire));
        let Some(open) = self.open.as_mut().filter(|_| current) else {
            if let Some(h) = &self.handles {
                h.header().set_surface(width, height, format);
            }
            self.retained.direct_eligible = eligible;
            self.retained
                .keep(d3d12, copier, surface, &desc, frame, now);
            return false;
        };
        let is_direct = self.handles.as_ref().is_some_and(|h| h.is_direct());
        let should_retain = RetainedSnapshotPolicy::should_snapshot(
            self.retained.matches_shape(&desc),
            self.retained.pending.is_pending(),
            now,
            self.retained.last_published,
            self.retained.last_retained,
        ) || RetainedSnapshotPolicy::converting(
            open.header().direct_setup().is_preparing(),
            is_direct,
            now,
            self.retained.last_retained,
        );
        // Only force off-cadence conversion for urgent snapshot retention (shape change,
        // pending seed, or no retained snapshot yet). Periodic 250 ms snapshot refreshes
        // piggyback on the next on-cadence conversion instead of causing a 4 Hz phase jump.
        let force_convert = !self.retained.matches_shape(&desc)
            || self.retained.pending.is_pending()
            || self.retained.last_retained.is_none();
        let rate_mhz = open.header().stream_rate_mhz();
        if is_direct
            && open.fits(&desc)
            && !self.direct_cadence.on_acquire(now, rate_mhz, force_convert)
        {
            let header = open.header();
            header.set_surface(width, height, format);
            header.count_acquired();
            let surface = surface.clone();
            self.direct_cadence.hold(
                now,
                rate_mhz,
                Skipped12 {
                    surface,
                    desc,
                    frame,
                },
            );
            return false;
        }
        let snapshot = if should_retain && open.fits(&desc) && Retained12::can_retain(&desc) {
            self.retained
                .texture(d3d12, copier, width, height, desc.Format)
        } else {
            None
        };
        let snapshot_copied = snapshot.is_some();
        match open.push(device, d3d12, copier, surface, &desc, frame, snapshot) {
            Pushed::Published => {
                stats.pushed.fetch_add(1, Ordering::AcqRel);
                self.retained.last_published = Some(now);
                if snapshot_copied {
                    self.retained.latest = true;
                    self.retained.direct_eligible = eligible;
                    self.retained.pending.mark_published(frame);
                    self.retained.last_retained = Some(now);
                } else if should_retain {
                    self.retained.pending.clear();
                    self.retained.last_retained = None;
                }
                false
            }
            Pushed::Dropped | Pushed::Mismatch => {
                if is_direct {
                    self.direct_cadence.on_not_published();
                }
                self.retained.direct_eligible = eligible;
                self.retained
                    .keep(d3d12, copier, surface, &desc, frame, now);
                false
            }
            Pushed::DeviceLost => {
                open.header().set_status(ring::STATUS_DEVICE_LOST, 0);
                true
            }
        }
    }
}

// ---------------------------------------------------------------------------
// D3D11 fallback worker ring & retained state
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RingState11 {
    seen: Option<u64>,
    handles: Option<Arc<RingHandles>>,
    open: Option<OpenRing11>,
    drain_query: Option<ID3D11Query>,
    retained: Retained11,
}

#[derive(Default)]
struct Retained11 {
    texture: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
    pending: PendingFrame,
    last_published: Option<Instant>,
    last_retained: Option<Instant>,
}

impl Retained11 {
    fn matches_shape(&self, desc: &D3D11_TEXTURE2D_DESC) -> bool {
        self.texture.as_ref().is_some_and(|(_, d)| {
            (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format)
        })
    }

    fn texture(
        &mut self,
        d3d11: &ID3D11Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Option<&ID3D11Texture2D> {
        if !self
            .texture
            .as_ref()
            .is_some_and(|(_, d)| (d.Width, d.Height, d.Format) == (width, height, format))
        {
            self.texture = None;
            self.pending.clear();
            self.last_retained = None;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: 0,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            // SAFETY: `desc` describes a plain single-sample texture; `texture` is a live local.
            let made = unsafe { d3d11.CreateTexture2D(&desc, None, Some(&mut texture)) };
            if let Err(e) = made {
                dbglog!("[rlvd] swap-chain (D3D11): retained texture failed: {e:?}");
                return None;
            }
            self.texture = texture.map(|t| (t, desc));
        }
        self.texture.as_ref().map(|(t, _)| t)
    }

    fn keep(
        &mut self,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
        now: Instant,
    ) {
        self.keep_with(d3d11, context, surface, desc, frame, true, now);
    }

    fn keep_published(
        &mut self,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
        now: Instant,
    ) {
        self.keep_with(d3d11, context, surface, desc, frame, false, now);
    }

    #[allow(clippy::too_many_arguments)]
    fn keep_with(
        &mut self,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        frame: Frame,
        pending: bool,
        now: Instant,
    ) {
        self.pending.clear();
        self.last_retained = None;
        if desc.SampleDesc.Count != 1 || desc.ArraySize != 1 || desc.MipLevels > 1 {
            return;
        }
        let Some(texture) = self.texture(d3d11, desc.Width, desc.Height, desc.Format) else {
            return;
        };
        // SAFETY: both textures live on this device with matching shape; flushing submits the
        // retained copy before `run_d3d11` hands `surface` back to DWM via
        // `IddCxSwapChainFinishedProcessingFrame`.
        unsafe {
            context.CopyResource(texture, surface);
            context.Flush();
        }
        if pending {
            self.pending.set(frame);
        } else {
            self.pending.mark_published(frame);
        }
        self.last_retained = Some(now);
    }

    fn take_from(
        &mut self,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        ring: &OpenRing11,
        handles: &RingHandles,
    ) {
        self.pending.clear();
        self.last_retained = None;
        let format = DXGI_FORMAT(handles.format as i32);
        let Some(texture) = self.texture(d3d11, handles.width, handles.height, format) else {
            return;
        };
        if let Some(frame) = ring.copy_newest(context, texture) {
            self.pending.set(frame);
            self.last_retained = Some(Instant::now());
        }
    }

    fn seed(
        &mut self,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        ring: &mut OpenRing11,
    ) {
        let (Some((texture, desc)), Some(current)) = (&self.texture, self.pending.current()) else {
            return;
        };
        if !ring.fits(desc) {
            return;
        }
        let now = qpc_now();
        let frame = Frame {
            present_qpc: now,
            acquire_qpc: now,
            frame_number: current.frame_number,
        };
        self.pending.set(frame);
        let pushed = self
            .pending
            .retry(|frame| ring.seed(device, d3d11, context, texture, desc, frame));
        dbglog!("[rlvd] frame ring (D3D11) seeded with retained frame: {pushed:?}");
    }

    fn fits(&self, ring: &OpenRing11) -> bool {
        self.pending.is_pending()
            && self
                .texture
                .as_ref()
                .is_some_and(|(_, desc)| ring.fits(desc))
    }

    fn retry(
        &mut self,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        ring: &mut OpenRing11,
    ) -> Option<Pushed> {
        if !self.fits(ring) {
            return None;
        }
        let (texture, desc) = self.texture.as_ref()?;
        self.pending
            .retry(|frame| ring.retry(device, d3d11, context, texture, desc, frame))
    }
}

impl RingState11 {
    fn close_open_ring(&mut self, monitor: Option<&Monitor>, device: &Direct3DDevice) -> bool {
        if let Some(m) = monitor {
            m.stats.ring_open_gen.store(0, Ordering::Release);
        }
        let drained = if self.open.is_some() {
            device.drain_d3d11_gpu(&mut self.drain_query)
        } else {
            true
        };
        self.open = None;
        self.handles = None;
        drained
    }

    fn teardown(&mut self, device: &Direct3DDevice) {
        let _ = self.close_open_ring(None, device);
        self.drain_query = None;
    }

    fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn stream_rate_mhz(&self) -> u32 {
        self.handles
            .as_ref()
            .map_or(0, |h| h.header().stream_rate_mhz())
    }

    fn refresh(
        &mut self,
        monitor: &Monitor,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        worker_id: u64,
    ) -> bool {
        if self.seen == Some(monitor.ring_gen.load(Ordering::Acquire)) {
            // The assignment may have fallen back to D3D11 after the host
            // chose D3D12. Leave the working RGB generation in place.
            if let Some(h) = &self.handles {
                h.cancel_preparation();
            }
            return false;
        }
        let (seq, handles) = monitor.ring();
        self.seen = Some(seq);
        if let (Some(open), Some(h)) = (&self.open, &handles)
            && open.is(h)
        {
            monitor.note_ring_settled(worker_id, Some(h.generation), seq);
            return true;
        }
        if handles.is_some()
            && let (Some(open), Some(old)) = (&self.open, &self.handles)
            && !open.is_fenced()
            && self.retained.pending.current().is_none()
        {
            self.retained.take_from(d3d11, context, open, old);
        }
        if !self.close_open_ring(Some(monitor), device) {
            if !device.is_hardware_removed() {
                device.retire();
            }
            return true;
        }
        monitor.note_ring_settled(worker_id, None, seq);
        self.handles = handles;
        let Some(h) = &self.handles else {
            return true;
        };
        h.cancel_preparation();
        match OpenRing11::open(h.clone(), device, d3d11, context) {
            Ok(mut open) => {
                dbglog!(
                    "[rlvd] frame ring {} open (D3D11): {} x {}x{} format {} (target={})",
                    h.generation,
                    h.slot_count,
                    h.width,
                    h.height,
                    h.format,
                    monitor.target_id()
                );
                if monitor.ring_gen.load(Ordering::Acquire) == seq {
                    monitor
                        .stats
                        .ring_open_gen
                        .store(h.generation, Ordering::Release);
                }
                self.retained.seed(device, d3d11, context, &mut open);
                let generation = h.generation;
                self.open = Some(open);
                monitor.note_ring_settled(worker_id, Some(generation), seq);
            }
            Err((status, detail)) => {
                dbglog!(
                    "[rlvd] frame ring {} (D3D11) did not open: status {status} detail {detail:#x}",
                    h.generation
                );
                h.open_failed(status, detail);
            }
        }
        true
    }

    fn beat(&self) {
        if let Some(h) = &self.handles {
            h.header().beat(qpc_now());
        }
    }

    fn retry(
        &mut self,
        monitor: &Monitor,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
    ) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        match self.retained.retry(device, d3d11, context, open) {
            Some(Pushed::Published) => {
                monitor.stats.pushed.fetch_add(1, Ordering::AcqRel);
                false
            }
            Some(Pushed::DeviceLost) => true,
            _ => false,
        }
    }

    fn wait_ms(&self) -> u32 {
        if self
            .open
            .as_ref()
            .is_some_and(|open| self.retained.fits(open))
        {
            self.retained.pending.wait_ms()
        } else {
            IDLE_WAIT_MS
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        monitor: &Monitor,
        device: &Direct3DDevice,
        d3d11: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surface: &ID3D11Texture2D,
        frame: Frame,
        now: Instant,
    ) -> bool {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `surface` is live; `desc` is a live local.
        unsafe { surface.GetDesc(&mut desc) };
        let stats = &monitor.stats;
        stats.surface_size.store(
            u64::from(desc.Width) | (u64::from(desc.Height) << 32),
            Ordering::Release,
        );
        stats
            .surface_format
            .store(desc.Format.0 as u32, Ordering::Release);
        stats.acquired.fetch_add(1, Ordering::AcqRel);
        let Some(open) = &mut self.open else {
            if let Some(h) = &self.handles {
                h.header()
                    .set_surface(desc.Width, desc.Height, desc.Format.0 as u32);
            }
            self.retained
                .keep(d3d11, context, surface, &desc, frame, now);
            return false;
        };
        match open.push(device, d3d11, context, surface, &desc, frame) {
            Pushed::Published => {
                stats.pushed.fetch_add(1, Ordering::AcqRel);
                let should_retain = RetainedSnapshotPolicy::should_snapshot(
                    self.retained.matches_shape(&desc),
                    self.retained.pending.is_pending(),
                    now,
                    self.retained.last_published,
                    self.retained.last_retained,
                );
                self.retained.last_published = Some(now);
                if should_retain {
                    self.retained
                        .keep_published(d3d11, context, surface, &desc, frame, now);
                }
                false
            }
            Pushed::Dropped | Pushed::Mismatch => {
                self.retained
                    .keep(d3d11, context, surface, &desc, frame, now);
                false
            }
            Pushed::DeviceLost => {
                open.header().set_status(ring::STATUS_DEVICE_LOST, 0);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::burst_pace_from_knobs;

    #[test]
    fn a_switch_keeps_the_snapshot_and_a_converting_ring_takes_only_a_readable_one() {
        let frame = super::Frame {
            present_qpc: 1,
            acquire_qpc: 2,
            frame_number: 3,
        };
        let mut saved = super::Retained12::default();
        saved.pending.mark_published(frame);
        saved.gate.replacing(true);
        assert!(!saved.gate.opened(saved.latest, super::Instant::now()));
        assert_eq!(saved.pending.current(), Some(frame));
        assert!(saved.may_seed(false, false));
        assert!(!saved.may_seed(true, true), "unknown color");
        saved.direct_eligible = true;
        assert!(saved.may_seed(true, true));
        assert!(!saved.may_seed(true, false), "protected since then");
        saved.forget();
        assert_eq!(saved.pending.current(), None);
        assert!(!saved.gate.is_waiting());
    }

    #[test]
    fn direct_color_requires_the_matching_surface_metadata() {
        use super::{
            DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709 as LINEAR,
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 as SDR, direct_color, ring,
        };
        assert!(direct_color(ring::FORMAT_BGRA8, Some(SDR)));
        assert!(direct_color(ring::FORMAT_RGBA16F, Some(LINEAR)));
        assert!(!direct_color(ring::FORMAT_BGRA8, Some(LINEAR)));
        assert!(!direct_color(ring::FORMAT_RGBA16F, Some(SDR)));
        assert!(!direct_color(ring::FORMAT_BGRA8, None));
    }

    #[test]
    fn burst_pace_is_quarantined_off_by_default_and_requires_explicit_opt_in() {
        assert!(!burst_pace_from_knobs(None, None));
        assert!(!burst_pace_from_knobs(Some(""), None));
        assert!(!burst_pace_from_knobs(Some("0"), None));
        assert!(!burst_pace_from_knobs(Some("false"), None));
        assert!(!burst_pace_from_knobs(Some("off"), None));
        assert!(burst_pace_from_knobs(Some("1"), None));
        assert!(burst_pace_from_knobs(Some("true"), None));
        assert!(!burst_pace_from_knobs(Some("1"), Some("1")));
    }

    #[test]
    fn retained12_accepts_only_single_sample_single_mip_2d_surfaces() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE,
            D3D12_TEXTURE_LAYOUT_UNKNOWN,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

        let mut desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: 1920,
            Height: 1080,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(87),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        assert!(super::Retained12::can_retain(&desc));
        desc.SampleDesc.Count = 4;
        assert!(!super::Retained12::can_retain(&desc));
        desc.SampleDesc.Count = 1;
        desc.DepthOrArraySize = 2;
        assert!(!super::Retained12::can_retain(&desc));
        desc.DepthOrArraySize = 1;
        desc.MipLevels = 2;
        assert!(!super::Retained12::can_retain(&desc));
    }

    #[test]
    fn switching_keeps_retaining_snapshots_during_direct_handoff() {
        let now = super::Instant::now();
        for setup in [
            super::ring::DirectSetup::Requested,
            super::ring::DirectSetup::Ready,
            super::ring::DirectSetup::Switching,
        ] {
            assert!(
                super::RetainedSnapshotPolicy::converting(
                    setup.is_preparing(),
                    false,
                    now,
                    Some(now)
                ),
                "{setup:?} must retain fresh snapshots"
            );
        }
        for setup in [
            super::ring::DirectSetup::Idle,
            super::ring::DirectSetup::Unavailable,
        ] {
            assert!(
                !super::RetainedSnapshotPolicy::converting(
                    setup.is_preparing(),
                    false,
                    now,
                    Some(now)
                ),
                "{setup:?} must not add extra RGB snapshot copies"
            );
        }
    }
}

#[test]
fn rapid_replacement_and_removal_join_every_worker_once() {
    use std::sync::atomic::AtomicUsize;
    let finished = Arc::new(AtomicUsize::new(0));
    let mut slot = None;
    for id in 0..256 {
        drop(slot.take());
        assert_eq!(finished.load(Ordering::Acquire), id);
        let mut processor = SwapChainProcessor::new();
        let stop = processor.terminate.clone();
        let count = finished.clone();
        processor.thread = Some(thread::spawn(move || {
            // Alternate an early drain failure with waiting for unassign.
            if id % 2 == 0 {
                while !stop.load(Ordering::Relaxed) {
                    thread::yield_now();
                }
            }
            count.fetch_add(1, Ordering::Release);
        }));
        slot = Some(processor);
        if id % 3 == 0 {
            drop(slot.take());
        }
    }
    drop(slot);
    assert_eq!(finished.load(Ordering::Acquire), 256);
}
