//! Shared-memory ring header, texture slots, exclusive monitor locks,
//! fence transport checks, and failure tracking for `idd_push`.

use super::{Fences, Remote, VddOwned};
use crate::capture::{Device, Pixel};
use crate::compute::Access;
use anyhow::{Result, bail};
use rubylight_vdisplay_proto::control::{
    CAP_COMPUTE_COPY, MONITOR_D3D12, MONITOR_SWAP_CHAIN, MonitorStatus,
};
use rubylight_vdisplay_proto::ring::{self, Counters, Header, Layout};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::{Interface, PCWSTR};

/// Shapes a ring may be rebuilt to before the first frame, when the driver reports the
/// surface differs from the guess it was opened with.
pub(super) const RESHAPES_BEFORE_FIRST_FRAME: u32 = 3;
/// The driver stamps its swap-chain loop every pass (at most 125 ms apart while idle). This
/// much silence after frames flowed means the loop stopped.
pub(super) const DRAIN_STALL: Duration = Duration::from_secs(3);
/// Across ring attempts, leave three of the video loop’s ten seconds for WGC.
pub(super) const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(7);
/// A live producer that acquires frames but cannot publish through fences gets the
/// standard transport sooner. A display Windows has not started composing keeps its
/// full startup allowance above.
pub(super) const FENCE_HANDOFF_TIMEOUT: Duration = Duration::from_secs(2);
/// How often the driver's frame counters are logged (`idd_push=debug`).
pub(super) const COUNTERS_EVERY: Duration = Duration::from_secs(5);

/// Rings of one monitor that may fail before their first frame before its captures use WGC.
pub(super) const FAILURES_BEFORE_WGC: u32 = 2;

/// The monitors this process captures from. The driver keeps one ring per monitor, so a
/// second capture registering its own would take the frames from the first.
pub(super) static CAPTURING: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// This process's capture of one monitor, released on drop.
pub(super) struct Exclusive(u64);

impl Exclusive {
    pub(super) fn claim(session_id: u64) -> Option<Self> {
        let mut capturing = CAPTURING.lock().unwrap();
        if capturing.contains(&session_id) {
            return None;
        }
        capturing.push(session_id);
        Some(Self(session_id))
    }
}

impl Drop for Exclusive {
    fn drop(&mut self) {
        CAPTURING.lock().unwrap().retain(|&id| id != self.0);
    }
}

/// Monitors whose rings failed before delivering a frame, in which [`FenceScope`], and how
/// often. A failure the driver reports after the ring was accepted (textures that do not
/// open, a surface that never settles, no frame at all) would repeat on every reopen, so after
/// [`FAILURES_BEFORE_WGC`] the monitor's captures use WGC until a ring delivers a frame or the
/// scope changes: the display is recreated, the driver restarts, or it renders on another
/// adapter. Session ids alone are persistent client identities, so a recreated display keeps
/// its id and starts clean only by its new registration.
#[derive(Default)]
pub(super) struct Failures(pub(super) Vec<(FenceScope, u32, Instant)>);

impl Failures {
    pub(super) fn since(&self, scope: FenceScope, now: Instant) -> Instant {
        self.0
            .iter()
            .find(|(at, _, _)| *at == scope)
            .map_or(now, |entry| entry.2)
    }

    pub(super) fn failed(&mut self, scope: FenceScope, since: Instant, now: Instant) -> u32 {
        let count = if now.saturating_duration_since(since) >= FIRST_FRAME_TIMEOUT {
            FAILURES_BEFORE_WGC
        } else {
            self.0
                .iter()
                .find(|(at, _, _)| *at == scope)
                .map_or(1, |entry| entry.1 + 1)
        };
        self.delivered(scope.session);
        self.0.push((scope, count, since));
        count
    }

    pub(super) fn delivered(&mut self, session_id: u64) {
        self.0.retain(|(at, _, _)| at.session != session_id);
    }

    /// The failures that send this monitor's captures to WGC in `scope`, if it has them.
    pub(super) fn excluded(&self, scope: FenceScope) -> Option<u32> {
        self.0
            .iter()
            .find(|(at, count, _)| *at == scope && *count >= FAILURES_BEFORE_WGC)
            .map(|(_, count, _)| *count)
    }
}

pub(super) static FAILURES: Mutex<Failures> = Mutex::new(Failures(Vec::new()));

/// A capture reopen shares this identity; a real display recreation, driver restart or
/// render-adapter change does not. Session ids alone are persistent client identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FenceScope {
    pub(super) session: u64,
    pub(super) registration: u64,
    pub(super) driver_pid: u32,
    pub(super) adapter: (u32, i32),
}

impl FenceScope {
    pub(super) fn new(monitor: &VddOwned, adapter: (u32, i32)) -> Self {
        Self {
            session: monitor.session_id,
            registration: monitor.registration,
            driver_pid: monitor.wudf_pid,
            adapter,
        }
    }
}

const QUEUE_STUCK: &str = "compute queue cannot be reused";
const ORDERING_LOST: &str = "lost GPU ordering";
const NOT_PUBLISHED: &str = "could not publish acquired frames";
const NOT_OPENED: &str = "could not open shared resources";

/// Whether D3D11 may help against a [`fence_failure_reason`]: the driver's copies, or the reads that
/// wait for them, do not finish, or it can't open what the host shares.
pub(super) fn d3d11_may_help(reason: &str) -> bool {
    [QUEUE_STUCK, ORDERING_LOST, NOT_PUBLISHED, NOT_OPENED].contains(&reason)
}

pub(super) fn fence_failure_reason(
    status: u32,
    started: bool,
    elapsed: Duration,
    counters: Counters,
    ordering_failed: bool,
    queue_stuck: bool,
) -> Option<&'static str> {
    if queue_stuck {
        return Some(QUEUE_STUCK);
    }
    if ordering_failed {
        return Some(ORDERING_LOST);
    }
    if status == ring::STATUS_OPEN_FAILED {
        return Some(if started {
            "shared resources stopped opening"
        } else {
            NOT_OPENED
        });
    }
    // Shape changes and device/adapter loss follow their existing recovery paths.
    if !started && matches!(status, ring::STATUS_WAITING | ring::STATUS_STREAMING) {
        if elapsed >= FENCE_HANDOFF_TIMEOUT && counters.acquired > 0 && counters.pushed == 0 {
            return Some(NOT_PUBLISHED);
        }
        if elapsed >= FIRST_FRAME_TIMEOUT {
            return Some("did not deliver a frame");
        }
    }
    None
}

/// Microseconds from QPC `from` to `to`, zero when `to` is earlier or either is missing.
pub(super) fn qpc_micros(from: u64, to: u64, frequency: i64) -> u64 {
    if from == 0 || to <= from || frequency <= 0 {
        return 0;
    }
    ((to - from) as u128 * 1_000_000 / frequency as u128) as u64
}

/// Whether this capture should come from the driver: asked for by name, or automatic on a
/// display this host created. `capture = wgc` or `ddx` keeps those.
pub(in crate::capture) fn wanted(kind: &str, capture_setting: &str, own_display: bool) -> bool {
    kind == "idd-push" || (matches!(capture_setting.trim(), "" | "auto") && own_display)
}

/// The ring to open: the surface the driver last composed when it reported one, otherwise
/// the monitor's mode in the format its colour state suggests.
pub(super) fn ring_shape(status: &MonitorStatus, hdr: bool) -> (u32, u32, u32) {
    if status.surface_width > 0
        && status.surface_height > 0
        && ring::supported_format(status.surface_format)
    {
        return (
            status.surface_width,
            status.surface_height,
            status.surface_format,
        );
    }
    let format = if hdr {
        ring::FORMAT_RGBA16F
    } else {
        ring::FORMAT_BGRA8
    };
    (status.width, status.height, format)
}

/// The generation after `previous`: never 0 and within the publish token's 24 bits, so a
/// frame an earlier ring of the monitor left in its header is never taken from this one.
pub(super) fn next_generation(previous: u32) -> u32 {
    (previous % ring::Token::GENERATION_MASK) + 1
}

/// What the header's driver status means for this capture.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Fine,
    /// Retire the ring before its sequence or GPU fence could wrap.
    Renew,
    /// Rebuild the ring at the surface's real `(width, height, format)`.
    Reshape(u32, u32, u32),
    /// The driver lost its GPU device: a typed device loss, not a generic
    /// reopen, so capture recovery treats it like any other loss.
    DeviceLost,
    Fail(String),
}

pub(super) fn verdict(status: (u32, u32), surface: (u32, u32, u32), started: bool) -> Verdict {
    match status.0 {
        ring::STATUS_WAITING | ring::STATUS_STREAMING => Verdict::Fine,
        ring::STATUS_RENEW_REQUIRED => Verdict::Renew,
        ring::STATUS_SIZE_MISMATCH | ring::STATUS_FORMAT_MISMATCH => {
            let (width, height, format) = surface;
            if started {
                // As with WGC, a size or colour-space change reopens the capture, so the
                // encoder is rebuilt for it.
                Verdict::Fail(format!(
                    "the Rubylight display changed to {width}x{height} format {format}"
                ))
            } else if width > 0 && height > 0 && ring::supported_format(format) {
                Verdict::Reshape(width, height, format)
            } else {
                Verdict::Fail(format!(
                    "the Rubylight display composes an unsupported surface ({width}x{height} format {format})"
                ))
            }
        }
        ring::STATUS_OPEN_FAILED => Verdict::Fail(format!(
            "the Rubylight display driver could not open the shared textures ({:#010x})",
            status.1
        )),
        ring::STATUS_WRONG_ADAPTER => Verdict::Fail(
            "the Rubylight display renders on another GPU than the capture opened on; select that GPU or let Windows choose".into(),
        ),
        ring::STATUS_DEVICE_LOST => Verdict::DeviceLost,
        other => Verdict::Fail(format!("unknown Rubylight display driver status {other}")),
    }
}

/// Whether the driver's drain loop has gone quiet: `beat` and `now` are QPC values.
pub(super) fn stalled(beat: u64, now: i64, frequency: i64, limit: Duration) -> bool {
    if beat == 0 || now <= 0 || frequency <= 0 {
        return false;
    }
    let age = now.saturating_sub(beat as i64).max(0) as f64 / frequency as f64;
    age > limit.as_secs_f64()
}

pub(super) fn qpc_now() -> i64 {
    let mut now = 0;
    // SAFETY: QueryPerformanceCounter writes only to the live local.
    let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    now
}

/// The shared header: an unnamed section mapped here, its handle duplicated to the driver.
pub(super) struct Section {
    pub(super) handle: OwnedHandle,
    base: *mut std::ffi::c_void,
}

// SAFETY: the view is only read and written through atomics (`Header`), from any thread, and
// unmapped once, in Drop; the handle is owned.
unsafe impl Send for Section {}
// SAFETY: as above.
unsafe impl Sync for Section {}

impl Section {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: an unnamed, pagefile-backed section of SECTION_BYTES; the handle is owned
        // below and the view unmapped in Drop.
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                ring::SECTION_BYTES as u32,
                PCWSTR::null(),
            )?;
            let handle = OwnedHandle::from_raw_handle(handle.0);
            let view = MapViewOfFile(
                HANDLE(handle.as_raw_handle()),
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                ring::SECTION_BYTES,
            );
            anyhow::ensure!(!view.Value.is_null(), "map the frame ring header");
            Ok(Self {
                handle,
                base: view.Value,
            })
        }
    }

    pub(super) fn header(&self) -> Header<'_> {
        // SAFETY: the view is page-aligned and SECTION_BYTES long, so it holds HEADER_WORDS
        // aligned u64 words; both processes access them only atomically.
        let words = unsafe {
            std::slice::from_raw_parts(self.base.cast::<AtomicU64>(), ring::HEADER_WORDS)
        };
        Header::new(words).expect("a section holds a whole header")
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        // SAFETY: this value's own single view; the handle closes after, as a field.
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.base });
        }
    }
}

pub(super) struct Slot {
    /// Shared with each image lent from this slot without per-frame `Arc` allocation.
    pub(super) texture: Arc<ID3D11Texture2D>,
    pub(super) shared: OwnedHandle,
    /// Immutable `(width, height, pixel)` validated once when the ring was created.
    pub(super) shape: (u32, u32, Pixel),
}

pub(super) fn ring_pixel(format: DXGI_FORMAT) -> Result<Pixel> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM => Ok(Pixel::Bgra8),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Ok(Pixel::RgbaF16),
        format => bail!("unsupported Rubylight frame ring format {format:?}"),
    }
}

/// Whether a display asked for with D3D12 (`asked`) is on it as far as the driver says: with `flags`
/// of its status, D3D11 where the card has no D3D12. Older drivers, without `CAP_COMPUTE_COPY`, don't
/// tell, and nothing is known before Windows assigned a swap chain.
pub(super) fn on_d3d12(asked: bool, caps: u32, flags: u32) -> bool {
    let told = caps & CAP_COMPUTE_COPY != 0 && flags & MONITOR_SWAP_CHAIN != 0;
    asked && (!told || flags & MONITOR_D3D12 != 0)
}

/// How the driver and the host get at the ring's textures. In turns needs a driver that brings
/// them back to `COMMON` itself: one that copies on a compute queue (`CAP_COMPUTE_COPY`) and says that
/// this display's swap chain is on D3D12, and a Radeon. Microsoft doesn't say that D3D11 may read such
/// a texture beside D3D12: on Radeons that is a few samples and tested, but Quick Sync and NVIDIA's
/// video effects read the whole picture with D3D11. All others keep simultaneous access.
pub(super) fn ring_access(vendor: u32, caps: u32, flags: u32) -> Access {
    let radeon = butterpollo_media_policy::encoder_gpu::is_amd(vendor);
    if radeon && caps & CAP_COMPUTE_COPY != 0 && flags & MONITOR_D3D12 != 0 {
        Access::InTurns
    } else {
        Access::Simultaneous
    }
}

/// `share` a texture for `access`, or for simultaneous access, then and from then on, where the card
/// refuses the other.
pub(super) fn share_or_simultaneous<T>(
    access: &mut Access,
    mut share: impl FnMut(Access) -> Result<T>,
) -> Result<T> {
    match share(*access) {
        Err(error) if *access == Access::InTurns => {
            tracing::warn!(
                error = format!("{error:#}"),
                "no ring texture without simultaneous access; sharing one with it"
            );
            *access = Access::Simultaneous;
            share(*access)
        }
        shared => shared,
    }
}

/// One fence ring: its header, D3D12-owned shared textures, and written/released fences.
/// The driver holds duplicates of every handle until the ring is replaced or cleared.
pub(super) struct Ring {
    pub(super) section: Arc<Section>,
    pub(super) slots: Vec<Slot>,
    pub(super) layout: Layout,
    pub(super) fences: Arc<Fences>,
}

impl Ring {
    /// A fence ring: its textures and fences are created on the compute device's D3D12, the
    /// textures opened on the capture's D3D11 device for its copies and readers. Only one side
    /// ever holds a slot, by its state in the header and the two fences, so either `access` does.
    pub(super) fn fenced(
        gpu: &Device,
        compute: Arc<crate::compute::Compute>,
        layout: Layout,
        mut access: Access,
        read_in_place: bool,
        remote: Option<Arc<Remote>>,
    ) -> Result<Self> {
        let format = DXGI_FORMAT(layout.format as i32);
        let pixel = ring_pixel(format)?;
        let shape = (layout.width, layout.height, pixel);
        let section = Arc::new(Section::new()?);
        section.header().init(layout);
        let device: ID3D11Device1 = gpu.device.cast()?;
        // Build the owner before importing textures: a later allocation/open failure must
        // remove every preceding import from Compute's cache as this partially built ring
        // drops, just as a complete ring does.
        let fences = Fences::new(gpu, compute.clone(), section.clone(), read_in_place, remote)?;
        let mut ring = Self {
            section,
            slots: Vec::with_capacity(layout.slot_count as usize),
            layout,
            fences: Arc::new(fences),
        };
        for _ in 0..layout.slot_count {
            let (texture, shared) = share_or_simultaneous(&mut access, |access| {
                compute.share_texture(&device, layout.width, layout.height, format, access)
            })?;
            ring.fences.imports.lock().unwrap().push(texture.clone());
            ring.slots.push(Slot {
                texture: Arc::new(texture),
                shared,
                shape,
            });
        }
        Ok(ring)
    }
}

/// Handle values duplicated into the driver's process for one request, closed there again
/// unless the driver adopted them.
pub(super) struct Delivery<'a> {
    pub(super) remote: &'a Remote,
    pub(super) values: Vec<u64>,
    pub(super) adopted: bool,
}

impl Delivery<'_> {
    pub(super) fn send(&mut self, handle: HANDLE) -> Result<u64> {
        let value = self.remote.duplicate(handle)?;
        self.values.push(value);
        Ok(value)
    }
}

impl Drop for Delivery<'_> {
    fn drop(&mut self) {
        if !self.adopted {
            for value in self.values.drain(..) {
                self.remote.close(value);
            }
        }
    }
}
