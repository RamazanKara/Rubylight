//! ScreenCaptureKit display capture on macOS. Discovery never requests recording access.

mod adapters;
#[path = "../../../linux/graphics/src/capture/ahead.rs"]
pub mod ahead;
mod device;
pub(crate) use device::Loan;
mod exact;
mod output;
mod picture;
pub mod prepared;
mod priority;
mod stream;
mod window;

use anyhow::{Result, bail, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{WarningSink, capture_policy::event_driven_wait_interval};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) use adapters::display_rect;
pub use adapters::{
    Display, Gpu, automatic_switch, display_present, displays, gpu_adapters, gpus,
    missing_gpu_text, primary_display, published_refresh_hz, render_gpu, select_gpu, stream_gpu,
    stream_gpu_vendor,
};
pub use device::Device;
pub use exact::{ExactWindow, SurfaceLoss};
pub use picture::{GpuImage, Image, Pixel, PointerShape, capture_output_rgba};
pub use priority::Priority;
pub use window::{
    WindowTarget, app_window_target, app_windows, app_windows_complete, check_window,
    foreground_window, window_target_rect,
};

/// Sentinel target while waiting for a launched application window.
pub const WAITING_WINDOW: &str = "rubylight:waiting-for-window";

/// How long a capture may take to show its first picture.
pub const WGC_START_TIMEOUT: Duration = Duration::from_secs(8);

// Recheck even on an idle desktop, without a CoreGraphics round trip on each frame.
const MODE_CHECK: Duration = Duration::from_millis(500);

/// When the stream claims its pictures.
pub struct ClaimGrid {
    pub period: Duration,
}

/// COM has no counterpart on macOS; threads that call capture helpers still acquire a guard.
pub struct ComGuard;

impl ComGuard {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {}
}

/// macOS coordinates come directly from CoreGraphics.
pub fn enable_dpi_awareness() {}

/// No portal token directory is used on macOS.
pub fn set_portal_directory(_profile: &Path) {}

/// A matching 8-bit, video-range BT.709 stream may share this capture.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Yuv420 {
    pub(crate) size: (u32, u32),
}

impl Yuv420 {
    pub fn matches(self, size: (u32, u32)) -> bool {
        self.size == size
    }
}

/// Actual pixel dimensions of the prepared output, independent of UI scaling.
pub fn display_pixels(name: &str) -> Option<(u32, u32)> {
    Some(
        rubylight_mac_display::display::find_monitor(name)
            .ok()?
            .pixel_size(),
    )
}

/// Clones follow one shared capture worker through cursor and display changes.
#[derive(Clone, Default)]
pub struct YuvRequest {
    pub wanted: Option<Yuv420>,
    declined: Arc<std::sync::atomic::AtomicBool>,
}

impl YuvRequest {
    fn decline(&self) {
        self.declined
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    fn available(&self) -> bool {
        !self.declined.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// What the host lends to a capture.
#[derive(Clone, Default)]
pub struct CaptureEnv {
    pub yuv: YuvRequest,
    pub user_launcher: Option<Arc<dyn butterpollo_media_policy::user_helper::UserLauncher>>,
}

/// A surface AMD Direct Capture cannot take; Windows-only.
#[derive(Debug)]
pub struct UnsupportedSurfaceFormat(std::convert::Infallible);

impl std::fmt::Display for UnsupportedSurfaceFormat {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {}
    }
}

impl std::error::Error for UnsupportedSurfaceFormat {}

pub fn wgc_captures_displays() -> bool {
    true
}

/// FP16 scRGB row sampling diagnostic (Windows-only).
#[derive(Default)]
pub struct Rows {}

impl Rows {
    pub fn pending(&self) -> bool {
        false
    }

    pub fn copy(&mut self, _image: &GpuImage) -> Result<bool> {
        Ok(false)
    }

    pub fn read(&mut self, _gpu: &Device) -> Result<Option<Vec<[f32; 3]>>> {
        Ok(None)
    }
}

/// A Windows driver diagnostic check; inactive on macOS.
pub const TEN_BIT_WARNING: &str = "The picture's colours are wrong.";

#[derive(Default)]
pub struct TenBitCheck {}

impl TenBitCheck {
    pub fn wants(&self, _image: &GpuImage, _backend: &str, _now: Instant) -> bool {
        false
    }

    pub fn picture(&mut self, _image: &GpuImage, _now: Instant) -> Result<Option<bool>> {
        Ok(None)
    }
}

pub fn wgc_desktop_available() -> bool {
    // This is polled by the host for Windows secure-desktop transitions. Check
    // recording permission only when opening an actual ScreenCaptureKit stream.
    true
}

pub fn run_wgc_worker_with(
    _pipe: &str,
    _parent: u32,
    _launcher: &dyn butterpollo_media_policy::user_helper::UserLauncher,
) -> Result<()> {
    bail!("The capture helper process is only used on Windows")
}

/// ScreenCaptureKit composites the system pointer. Only the visibility policy survives a reopen.
pub struct Pointer(bool);

fn windows_only(kind: &str) -> bool {
    matches!(kind, "ddx" | "dxgi" | "dda" | "amd" | "idd-push")
}

pub struct Capture {
    stream: stream::Stream,
    gpu: Device,
    cursor: bool,
    mode: device::Mode,
    check: device::Pending<Result<()>>,
    returning: device::Pending<(String, bool)>,
    next_check: Instant,
    next_return: Instant,
    format_due: bool,
}

impl Capture {
    pub fn pointer(&self) -> Option<Pointer> {
        Some(Pointer(self.cursor))
    }

    pub fn resume_pointer(&mut self, pointer: Pointer) -> Result<()> {
        self.set_cursor_capture(pointer.0)
    }

    pub fn set_cursor_capture(&mut self, enabled: bool) -> Result<()> {
        if self.cursor != enabled {
            match self.stream.with_cursor(&mut self.gpu, enabled) {
                Ok(stream) => self.stream = stream,
                Err(error) => {
                    // The host logs a failed policy update and continues. Force a reopen
                    // instead of leaking pictures with the wrong pointer policy.
                    self.stream
                        .output
                        .fail(format!("Cannot change cursor capture: {error:#}"));
                    return Err(error);
                }
            }
            self.cursor = enabled;
        }
        Ok(())
    }

    /// This flag only requests a separate cursor plane from a display driver. Like
    /// Linux compositor capture, SCStream uses the OS compositing policy above.
    pub fn set_hardware_cursor(&mut self, _enabled: bool) {}

    pub fn backend(&self) -> &'static str {
        "screencapturekit"
    }

    /// The grid is a driver rate hint. SCStream follows the display, and the host
    /// claims the latest picture at each consumer's own cadence. A second throttle
    /// here can skip every other refresh on a fractional-rate display.
    pub fn set_claim_grid(&mut self, _grid: Arc<Mutex<ClaimGrid>>) {}

    pub fn publication_deadline(&self) -> Option<Instant> {
        Some(self.next_check)
    }

    pub fn frame_signal(&self) -> Option<&crate::timing::Signal> {
        Some(self.stream.output.signal())
    }

    pub fn wait_interval(&self, _idle: Duration, poll: Duration) -> Duration {
        event_driven_wait_interval(false, poll)
    }

    pub fn wait_until(&self, timer: &crate::timing::Timer, deadline: Instant) -> Result<()> {
        timer.until_or_signal(deadline.min(self.next_check), self.stream.output.signal())?;
        Ok(())
    }

    pub fn open_for_stream_with_env(
        name: &str,
        kind: &str,
        hdr: bool,
        config: &Config,
        warnings: Arc<dyn WarningSink>,
        env: &CaptureEnv,
    ) -> Result<Self> {
        for code in ["capture_compute", "capture_adapter", "capture_idd_push"] {
            warnings.clear(code);
        }
        if windows_only(kind) {
            warnings.set(
                "capture_backend",
                "This capture method is unavailable on macOS. Using ScreenCaptureKit.",
            );
        } else {
            warnings.clear("capture_backend");
        }
        Self::open(
            name,
            hdr,
            config,
            dispatch2::DispatchQoS::UserInteractive,
            env.yuv.clone(),
        )
    }

    /// The host uses this shortcut for window overlays on the same display. A display
    /// change needs the full reopen, including a new encoder size and rate.
    pub fn switch_on_device(
        &mut self,
        _name: &str,
        _kind: &str,
        _hdr: bool,
        _config: &Config,
        _warnings: Arc<dyn WarningSink>,
    ) -> Option<Result<Self>> {
        None
    }

    pub fn new(name: &str, kind: &str) -> Result<Self> {
        Self::new_format(name, kind, false)
    }

    pub fn new_format(name: &str, kind: &str, hdr: bool) -> Result<Self> {
        Self::new_options(name, kind, hdr, &Config::parse("")?)
    }

    pub fn new_options(name: &str, kind: &str, hdr: bool, config: &Config) -> Result<Self> {
        ensure!(
            !windows_only(kind),
            "The capture method {kind} is unavailable on macOS"
        );
        Self::open(
            name,
            hdr,
            config,
            dispatch2::DispatchQoS::Default,
            YuvRequest::default(),
        )
    }

    fn open(
        name: &str,
        hdr: bool,
        config: &Config,
        qos: dispatch2::DispatchQoS,
        request: YuvRequest,
    ) -> Result<Self> {
        ensure!(
            name != WAITING_WINDOW
                && !name.starts_with(butterpollo_media_policy::app_window::WINDOW_TARGET_PREFIX),
            "Window capture isn't available on macOS yet."
        );
        ensure!(
            objc2_core_graphics::CGPreflightScreenCaptureAccess(),
            NOT_ALLOWED
        );
        let mut gpu = Device::for_display(
            name,
            config.get("adapter_name", ""),
            config.get("adapter_pnp_id", ""),
        )?;
        // Where HDR can't be captured the pictures say SDR, and the stream falls back with a notice.
        let hdr = hdr && gpu.shows_hdr() && hdr_capture_available();
        gpu.hdr = hdr;
        let mode = device::Mode::current(&gpu)?;
        let cursor = config.boolean("wgc_cursor_capture", true);
        let yuv = request.wanted;
        gpu.request = request;
        gpu.yuv = gpu.matching_format(yuv);
        let stream = stream::Stream::open(mode.display, &mut gpu, cursor, qos)?;
        mode.check()?;
        let path = match (hdr, gpu.yuv, yuv) {
            (true, _, _) => "HDR10, full chroma PQ",
            (_, Some(_), _) => "native 420v, matching BT.709 video",
            (_, None, Some(request)) if request.size != (gpu.display.width, gpu.display.height) => {
                "BGRA for scaling"
            }
            (_, None, Some(_)) => "BGRA after 420v was unavailable",
            _ => "BGRA for other formats or non-video readers",
        };
        tracing::info!(
            display = mode.display,
            path,
            "ScreenCaptureKit capture started"
        );
        Ok(Self {
            stream,
            gpu,
            cursor,
            mode,
            check: device::Pending::default(),
            returning: device::Pending::default(),
            next_check: Instant::now() + MODE_CHECK,
            next_return: Instant::now(),
            format_due: false,
        })
    }

    pub fn next_frame(&mut self) -> Result<Option<Image>> {
        self.next_gpu(0)?
            .map(|picture| picture.readback())
            .transpose()
    }

    /// While showing the fallback display, look for the requested one off the frame path.
    pub fn display_returned(&mut self, output: &str) -> bool {
        if let Some((name, present)) = self.returning.take() {
            return name == output && present;
        }
        let now = Instant::now();
        if now >= self.next_return && !self.returning.busy() {
            self.next_return = now + MODE_CHECK;
            let name = output.to_owned();
            self.returning.start(move || {
                let present = display_present(&name);
                (name, present)
            });
        }
        false
    }

    /// CoreGraphics can spend a second answering during a display change. At most one
    /// check per open capture. A late answer belongs only to that capture.
    fn check_mode(&mut self, now: Instant) -> Result<()> {
        if let Some(result) = self.check.take() {
            result?;
            self.format_due = true;
        }
        if now >= self.next_check {
            self.next_check = now + MODE_CHECK;
            if !self.check.busy() {
                let mode = self.mode;
                self.check.start(move || mode.check());
            }
        }
        Ok(())
    }

    /// Re-evaluate the live subscribers on the existing mode-check cadence.
    /// A size change can leave the display alone while the encoder starts scaling.
    pub fn refresh_format(&mut self, current: impl FnOnce() -> Option<Yuv420>) -> Result<()> {
        if self.gpu.hdr || !self.gpu.request.available() {
            return Ok(());
        }
        self.check_mode(Instant::now())?;
        if self.check.busy() || !std::mem::take(&mut self.format_due) {
            return Ok(());
        }
        let wanted = self.gpu.matching_format(current());
        if self.gpu.yuv != wanted {
            let mut gpu = self.gpu.clone();
            gpu.yuv = wanted;
            let stream = self.stream.with_cursor(&mut gpu, self.cursor)?;
            tracing::info!(
                native = gpu.yuv.is_some(),
                "ScreenCaptureKit format changed with stream size"
            );
            self.stream = stream;
            self.gpu = gpu;
        }
        Ok(())
    }

    pub fn next_gpu(&mut self, origin: u64) -> Result<Option<Arc<GpuImage>>> {
        self.check_mode(Instant::now())?;
        Ok(self.stream.output.take()?.map(|mut picture| {
            picture.origin = origin;
            picture.published = Instant::now();
            Arc::new(picture)
        }))
    }

    pub fn device_removed(&self) -> Option<crate::device_loss::DeviceLost> {
        // A stopped stream or a disconnected monitor is recoverable without a GPU reset.
        crate::device_loss::DeviceLost::capture(&self.gpu)
    }
}

const NOT_ALLOWED: &str = "Allow Rubylight in System Settings > Privacy & Security > Screen & System Audio Recording, then restart Rubylight.";

pub use rubylight_mac_display::hdr_capture_available;

#[cfg(test)]
mod tests;
