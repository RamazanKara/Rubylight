//! Display and GPU descriptor attached to a capture or probe session.

use super::adapters::{self, Display};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::hdr::Metadata;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

/// Eight capture surfaces must also serve the latest picture, the callback
/// and viewers waiting to submit. Reserve at most three for all encoders.
#[derive(Clone, Default)]
pub(crate) struct SurfaceBudget(Arc<AtomicUsize>);

impl SurfaceBudget {
    pub(crate) fn lend(&self) -> Option<Arc<Loan>> {
        self.0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 3).then_some(n + 1)
            })
            .ok()?;
        Some(Arc::new(Loan {
            budget: self.clone(),
            returned: AtomicBool::new(false),
        }))
    }
}

/// The callback, a dropped ticket and worker shutdown can race to return a loan.
pub(crate) struct Loan {
    budget: SurfaceBudget,
    returned: AtomicBool,
}

impl Loan {
    pub(crate) fn finish(&self, abandoned: bool) {
        if !self.returned.swap(true, Ordering::Relaxed) {
            // A stuck driver may still own the surface. Retire direct lending
            // from this pool before releasing our slot. A new capture gets a
            // fresh budget, while other viewers can still use private copies.
            if abandoned {
                self.budget.0.fetch_add(3, Ordering::Relaxed);
            }
            self.budget.0.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Loan {
    fn drop(&mut self) {
        self.finish(false);
    }
}

#[derive(Clone)]
pub struct Device {
    pub display: Arc<Display>,
    pub vendor: u32,
    pub(crate) luid: (u32, i32),
    refresh_mhz: u32,
    display_id: u32,
    pub(super) hdr: bool,
    pub(crate) yuv: Option<super::Yuv420>,
    pub(crate) surfaces: SurfaceBudget,
    pub(super) request: super::YuvRequest,
    /// Whether a virtual display has HDR. `None` for a monitor.
    virtual_hdr: Option<bool>,
}

impl Device {
    pub(super) fn matching_format(&self, wanted: Option<super::Yuv420>) -> Option<super::Yuv420> {
        wanted.filter(|y| {
            !self.hdr
                && self.request.available()
                && y.matches((self.display.width, self.display.height))
        })
    }

    /// A virtual display has HDR when its stream asked for it. An ordinary monitor shows nothing
    /// above white. One nobody told of counts as able, as without the menu bar app.
    pub(super) fn shows_hdr(&self) -> bool {
        use rubylight_mac_display::display::headroom;
        self.virtual_hdr
            .unwrap_or_else(|| headroom::shows_hdr(self.display_id) != Some(false))
    }

    pub fn for_display(name: &str, adapter_name: &str, pnp_id: &str) -> Result<Self> {
        // Bind size, identity and refresh to the same topology snapshot during a mode change.
        let monitors = rubylight_mac_display::display::monitors()?;
        let displays = adapters::describe(&monitors);
        let mut display = adapters::select_display(&displays, name)?
            .cloned()
            .context("No display is available for capture")?;
        let gpu = adapters::stream_choice(adapter_name, pnp_id)?;
        if let Some(gpu) = &gpu {
            display.adapter.clone_from(&gpu.name);
        }
        let monitor = &monitors[display.output_index as usize];
        Ok(Self {
            vendor: gpu.as_ref().map_or(0, |gpu| gpu.vendor),
            luid: gpu.as_ref().map_or((0, 0), |gpu| gpu.luid),
            display: Arc::new(display),
            refresh_mhz: monitor.refresh_mhz(),
            display_id: monitor.core_graphics_id(),
            virtual_hdr: monitor.is_rubylight().then_some(monitor.hdr_enabled),
            hdr: false,
            yuv: None,
            surfaces: SurfaceBudget::default(),
            request: super::YuvRequest::default(),
        })
    }

    pub fn for_probe(_name: &str, adapter_name: &str, pnp_id: &str) -> Result<Self> {
        let gpu = adapters::stream_choice(adapter_name, pnp_id)?;
        Ok(Self {
            display: Arc::new(Display {
                adapter: gpu.as_ref().map(|gpu| gpu.name.clone()).unwrap_or_default(),
                ..Display::default()
            }),
            vendor: gpu.as_ref().map_or(0, |gpu| gpu.vendor),
            luid: gpu.as_ref().map_or((0, 0), |gpu| gpu.luid),
            ..Self::none()
        })
    }

    pub fn none() -> Self {
        Self {
            display: Arc::default(),
            vendor: 0,
            luid: (0, 0),
            refresh_mhz: 0,
            display_id: 0,
            virtual_hdr: None,
            hdr: false,
            yuv: None,
            surfaces: SurfaceBudget::default(),
            request: super::YuvRequest::default(),
        }
    }

    pub fn expect_menu(&self, _expected: bool) {}

    pub fn luid(&self) -> Result<(u32, i32)> {
        Ok(self.luid)
    }

    /// Stable identifier for every capture on the same GPU.
    pub fn key(&self) -> usize {
        (self.luid.0 as usize) << 16 | self.luid.1 as u16 as usize
    }

    pub fn hdr_metadata(&self) -> Metadata {
        Metadata::default()
    }

    pub fn sdr_white_nits(&self) -> f32 {
        203.0
    }

    pub fn refresh_hz(&self) -> Option<u32> {
        (self.refresh_mhz > 0).then(|| self.refresh_mhz.saturating_add(500) / 1000)
    }

    pub fn display_in_hdr(&self) -> Option<bool> {
        Some(self.hdr)
    }
}

/// SCStream keeps scaling to its configured size after a mode change. Watch the actual
/// display mode independently, including refresh-only changes and display rotation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Mode {
    pub(super) display: u32,
    width: usize,
    height: usize,
    refresh_mhz: u32,
    rotation: i32,
}

impl Mode {
    pub(super) fn current(gpu: &Device) -> Result<Self> {
        let mode = Self::read(gpu.display_id)?;
        ensure!(
            (mode.width, mode.height) == (gpu.display.width as usize, gpu.display.height as usize)
                && (mode.refresh_mhz == 0 || mode.refresh_mhz == gpu.refresh_mhz),
            "The display mode changed while opening capture"
        );
        Ok(mode)
    }

    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            Self::read(self.display)? == *self,
            "The captured display changed mode"
        );
        Ok(())
    }

    fn read(display: u32) -> Result<Self> {
        use objc2_core_graphics::CGDisplayRotation;
        ensure!(
            rubylight_mac_display::display::is_active(display),
            "The captured display is no longer active"
        );
        let (width, height, refresh_mhz) = rubylight_mac_display::display::current_timing(display)
            .context("The captured display lost its mode")?;
        Ok(Self {
            display,
            width: width as usize,
            height: height as usize,
            refresh_mhz,
            rotation: CGDisplayRotation(display).round() as i32,
        })
    }
}

#[test]
fn hdr_needs_a_display_that_shows_it() {
    let shows = |display_id, virtual_hdr| {
        Device {
            display_id,
            virtual_hdr,
            ..Device::none()
        }
        .shows_hdr()
    };
    rubylight_mac_display::display::headroom::told("1=2.0 5=1.0 7=2.0");
    assert!(shows(1, None));
    assert!(!shows(5, None), "an ordinary monitor");
    assert!(!shows(7, Some(false)), "a virtual display in SDR");
    // The menu bar app may still tell of it as it was before.
    assert!(shows(5, Some(true)), "a virtual display with HDR");
    assert!(shows(9, None), "nobody told of it");
}

/// One CoreGraphics read on a system worker. Dropping a capture never waits for the read.
pub(super) struct Pending<T>(Option<mpsc::Receiver<T>>);

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> Pending<T> {
    pub(super) fn busy(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn start(&mut self, read: impl FnOnce() -> T + Send + 'static) {
        use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};
        let (send, receive) = mpsc::channel();
        self.0 = Some(receive);
        DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::Utility,
        ))
        .exec_async(move || {
            let _ = send.send(read());
        });
    }

    pub(super) fn take(&mut self) -> Option<T> {
        let reply = self.0.as_ref()?.try_recv();
        if matches!(reply, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.0 = None;
        reply.ok()
    }
}

#[test]
fn a_slow_mode_read_never_holds_a_frame_or_capture_shutdown() {
    use std::time::{Duration, Instant};
    let (release, wait) = mpsc::channel();
    let (started, ready) = mpsc::channel();
    let mut pending: Pending<Result<()>> = Pending::default();
    let limit = Duration::from_secs(3);
    pending.start(move || {
        started.send(()).unwrap();
        let _ = wait.recv_timeout(limit);
        anyhow::bail!("mode changed")
    });
    ready.recv_timeout(limit).unwrap();
    let now = Instant::now();
    for _ in 0..1000 {
        assert!(pending.take().is_none() && pending.busy());
    }
    assert!(now.elapsed() < Duration::from_millis(100));
    release.send(()).unwrap();
    loop {
        if let Some(result) = pending.take() {
            assert!(result.is_err() && !pending.busy());
            break;
        }
        assert!(now.elapsed() < limit);
        std::thread::yield_now();
    }
    let (release, wait) = mpsc::channel::<()>();
    pending.start(move || {
        let _ = wait.recv_timeout(limit);
        Ok(())
    });
    drop(pending);
    release.send(()).unwrap();
}
