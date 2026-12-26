//! Workstation reads one private X root or one named Composite pixmap. Once a check fails,
//! release that connection permanently, even if a later window reuses the same XID.
use super::{
    Device, GpuImage, compositor,
    route::{self, Import, Maker},
    source::Frame,
    x11,
};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use rubylight_linux_desktop::x11::PrivateDisplay;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// Numeric status codes shared with the host's window capture diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceLoss {
    Retired = 1,
    Target,
    Size,
    Closed,
}

impl std::fmt::Display for SurfaceLoss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "captured surface lost: {self:?}")
    }
}

pub struct ExactWindow<'a> {
    display: PrivateDisplay,
    capture: Option<Box<x11::Capture>>,
    gpu: Device,
    desktop: bool,
    trouble: Option<anyhow::Error>,
    verify: Box<dyn Fn() -> Result<()> + 'a>,
}

impl<'a> ExactWindow<'a> {
    /// XShm timestamps are taken locally after the server completes its copy.
    pub const MAX_CAPTURE_LEAD: Duration = Duration::ZERO;

    pub fn open(
        window: usize,
        process: u32,
        size: (u32, u32),
        hdr: bool,
        config: &Config,
        verify: impl Fn() -> Result<()> + 'a,
    ) -> Result<Self> {
        ensure!(window != 0 && process != 0);
        let display = PrivateDisplay::current()?;
        Self::start(
            display,
            Some((window as u64, process)),
            size,
            hdr,
            config,
            verify,
        )
    }

    pub fn open_child_monitor(
        device: &str,
        monitor: usize,
        size: (u32, u32),
        hdr: bool,
        config: &Config,
        verify: impl Fn() -> Result<()> + 'a,
    ) -> Result<Self> {
        let display = PrivateDisplay::current()?;
        ensure!(
            monitor == display.root() as usize
                && device == display.name()
                && size == display.size(),
            "private monitor changed"
        );
        Self::start(display, None, size, hdr, config, verify)
    }

    /// Whether this process's private X server draws on the graphics card and the encoder reads
    /// its pictures there.
    pub fn try_desktop(server: u32, config: &Config) -> Result<()> {
        let display = PrivateDisplay::pin(server)?;
        let size = display.size();
        let mut desktop = Self::start(display, None, size, false, config, || Ok(()))?;
        desktop.off_card().map_or(Ok(()), Err)?;
        desktop.stays_on_card()
    }

    fn start(
        display: PrivateDisplay,
        target: Option<(u64, u32)>,
        size: (u32, u32),
        hdr: bool,
        config: &Config,
        verify: impl Fn() -> Result<()> + 'a,
    ) -> Result<Self> {
        ensure!(!hdr, "the private X server supports SDR only");
        verify()?;
        let mut capture = x11::Capture::private(&display, target).context(SurfaceLoss::Target)?;
        let (gpu, trouble) = if super::for_cpu(config) {
            (Device::none(), None)
        } else {
            match Self::card(&display, &mut capture, config) {
                Ok(gpu) => (gpu, None),
                Err(error) => (Device::none(), Some(error)),
            }
        };
        ensure!(capture.size() == size, SurfaceLoss::Size);
        let mut feed = Self {
            display,
            capture: Some(Box::new(capture)),
            gpu,
            desktop: target.is_none(),
            trouble,
            verify: Box::new(verify),
        };
        feed.recheck()?;
        Ok(feed)
    }

    /// The graphics card that encodes, with the pictures in its memory where it draws them too.
    fn card(
        display: &PrivateDisplay,
        capture: &mut x11::Capture,
        config: &Config,
    ) -> Result<Device> {
        let gpu = Device::for_probe(
            "",
            config.get("adapter_name", ""),
            config.get("adapter_pnp_id", ""),
        )?;
        if display.on_card() {
            ensure!(
                route::import(gpu.key(), Maker::Capture) != Import::Refused,
                "the encoder can't read the desktop's memory on the graphics card"
            );
            capture.stay_on(Path::new(gpu.render_node()?))?;
        }
        Ok(gpu)
    }

    /// Why the pictures are in memory, from the start or by now, although the graphics card should
    /// encode them. The processor has to do it then.
    pub fn off_card(&mut self) -> Option<anyhow::Error> {
        self.trouble.take()
    }

    /// From now on the pictures are in memory, where the processor encodes them. The next one is
    /// there at once.
    pub fn leave_card(&mut self) -> Result<()> {
        self.checked(|_, capture| {
            capture.leave_card();
            Ok(())
        })?;
        self.gpu = Device::none();
        Ok(())
    }

    fn checked<T>(
        &mut self,
        work: impl FnOnce(&Self, &mut x11::Capture) -> Result<T>,
    ) -> Result<T> {
        let mut capture = self.capture.take().context(SurfaceLoss::Retired)?;
        let result = work(self, &mut capture)?;
        self.capture = Some(capture);
        Ok(result)
    }

    pub fn recheck(&mut self) -> Result<()> {
        self.checked(|feed, capture| {
            (feed.verify)()?;
            feed.display.check().context(SurfaceLoss::Target)?;
            capture.events().context(SurfaceLoss::Closed)
        })
    }

    pub fn refresh(&mut self) -> Result<()> {
        self.recheck()?;
        self.capture
            .as_mut()
            .context(SurfaceLoss::Retired)?
            .refresh();
        Ok(())
    }

    /// Whether a picture goes from the X server to the encoder without leaving the graphics card.
    fn stays_on_card(&mut self) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(5);
        let image = loop {
            if let Some(image) = self.next_gpu(1)? {
                break image;
            }
            ensure!(Instant::now() < until, "the X server gave no picture");
            std::thread::sleep(Duration::from_millis(1));
        };
        self.off_card().map_or(Ok(()), Err)?;
        ensure!(
            image.texture.on_gpu(),
            "the X server doesn't draw on the graphics card"
        );
        crate::encoder::imports(&image)
    }

    pub fn damage_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        self.capture.as_ref()?.damage_fd()
    }

    pub fn arrived(&mut self) -> Option<bool> {
        // Loss needs a look too. The next check reports that the surface was retired.
        Some(
            self.checked(|feed, capture| {
                feed.display.check()?;
                Ok(capture.arrived()?)
            })
            .unwrap_or(true),
        )
    }

    /// The worker surrounds this call with binding checks and discards a failed result. Where the
    /// graphics card stops taking pictures, they come from memory, and [`Self::off_card`] says why.
    pub fn next_gpu_between_checks(&mut self, origin: u64) -> Result<Option<Arc<GpuImage>>> {
        let mut trouble = None;
        let image = self.checked(|feed, capture| {
            let taken = match capture.take_dirty() {
                // Without the window or the X server, the way through memory fails too.
                Err(error) if capture.on_card() => {
                    capture.leave_card();
                    trouble = Some(
                        error.context("the desktop's picture can't stay on the graphics card"),
                    );
                    capture.take_dirty()
                }
                taken => taken,
            };
            let Some(frame) = taken.context(SurfaceLoss::Closed)? else {
                return Ok(None);
            };
            let gpu = match &trouble {
                Some(_) => &Device::none(),
                None => &feed.gpu,
            };
            let mut image = compositor::picture(Frame::X11(frame), gpu, feed.desktop);
            ensure!(
                image.wgc_stamp.is_some(),
                "missing private capture timestamp"
            );
            image.origin = origin;
            image.published = Instant::now();
            Ok(Some(Arc::new(image)))
        })?;
        if trouble.is_some() {
            self.gpu = Device::none();
            self.trouble = trouble;
        }
        Ok(image)
    }

    pub fn next_gpu(&mut self, origin: u64) -> Result<Option<Arc<GpuImage>>> {
        self.recheck()?;
        let frame = self.next_gpu_between_checks(origin)?;
        self.recheck()?;
        Ok(frame)
    }
}
