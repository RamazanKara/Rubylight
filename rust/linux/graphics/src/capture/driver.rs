//! Takes the frames of a Rubylight virtual display straight from its kernel driver: the buffer
//! the compositor or a full-screen game drew, without a copy and without the compositor's help.
use super::{
    ClaimGrid, Device, GpuImage, Picture, Pixel, for_cpu, instant,
    route::{self, Import, Maker},
    slot::{Runner, Slot},
};
use crate::{cursor::Cursor, timing::Signal};
use anyhow::{Context, Result, anyhow, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::hdr::Metadata;
use rubylight_linux_vdisplay::{self as vdisplay, Properties, Reconfigure};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

/// CTA-861 transfer functions.
const PQ: u8 = 2;

pub struct Session {
    runner: Runner,
    wanted: Arc<AtomicBool>,
    display: vdisplay::Display,
    /// Of the newest picture with new desktop pixels.
    origin: u64,
}
impl Session {
    /// `None` when `name` is no display of the driver.
    pub fn open(name: &str, _hdr: bool, config: &Config) -> Result<Option<Self>> {
        let Some(display) = rubylight_linux_display::display::virtual_source(name) else {
            return Ok(None);
        };
        let device = Device::for_display(
            name,
            config.get("adapter_name", ""),
            config.get("adapter_pnp_id", ""),
        )?;
        let software = for_cpu(config);
        // Keep the plane armed across the first frame and capture restarts.
        let cursor_requested = display.state()?.properties.contains(Properties::CURSOR);
        let wanted = Arc::new(AtomicBool::new(cursor_requested));
        let (source, shared) = (display.clone(), wanted.clone());
        let open = move |slot: &Slot| {
            let mut state = State {
                display: source,
                device,
                software,
                wanted: shared,
                cursor_requested,
                cursor: None,
                cursor_visible: false,
                cursor_serial: 0,
                image_serial: 0,
            };
            state.start(slot)?;
            Ok(state)
        };
        let runner = Runner::start("display-capture", open, |slot, state, _| state.run(slot))?;
        Ok(Some(Self {
            runner,
            wanted,
            display,
            origin: 0,
        }))
    }
    pub fn take(&mut self, origin: u64) -> Result<Option<GpuImage>> {
        let mut image = self.runner.take()?;
        if let Some(image) = &mut image {
            image.keep_origin(&mut self.origin, origin);
        }
        Ok(image)
    }
    pub fn signal(&self) -> &Signal {
        self.runner.signal()
    }
    pub fn set_hardware_cursor(&self, enabled: bool) {
        if self.wanted.swap(enabled, Ordering::AcqRel) != enabled {
            self.runner.wake();
        }
    }
    /// Nothing here asks the grid when a picture is due: the desktop hands its pictures over.
    pub fn set_claim_grid(&self, _grid: Arc<Mutex<ClaimGrid>>) {}
    pub fn hardware_cursor(&self) -> bool {
        self.wanted.load(Ordering::Acquire)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(stats) = self.display.stats() {
            tracing::info!(
                frames = stats.frames,
                acquired = stats.acquired,
                dropped = stats.dropped,
                overruns = stats.overruns,
                vblanks_missed = stats.vblanks_missed,
                "display capture ended"
            );
        }
    }
}

struct State {
    display: vdisplay::Display,
    device: Device,
    software: bool,
    wanted: Arc<AtomicBool>,
    cursor_requested: bool,
    cursor: Option<Cursor>,
    cursor_visible: bool,
    cursor_serial: u64,
    /// The newest shape that was fetched.
    image_serial: u64,
}
impl State {
    fn start(&mut self, slot: &Slot) -> Result<()> {
        self.follow_state()?;
        // What is on the display now, so that a still desktop shows at once.
        if let Some(frame) = self.display.acquire_latest()? {
            self.publish(frame, slot)?;
        }
        Ok(())
    }
    fn run(&mut self, slot: &Slot) -> Result<()> {
        while !slot.stopped() {
            self.follow_cursor_mode()?;
            slot.wait(self.display.poll_fd());
            if slot.stopped() {
                break;
            }
            let ready = self.display.wait(Some(std::time::Duration::ZERO))?;
            if ready.gone {
                return Err(anyhow!("the virtual display was removed"));
            }
            let moved = ready.state && self.follow_state()?;
            if ready.frame
                && let Some(frame) = self.display.acquire()?
            {
                self.publish(frame, slot)?;
            } else if moved
                && self.cursor_requested
                && let Some(frame) = self.display.acquire_latest()?
            {
                // The same frame again under the moved pointer.
                self.publish(frame, slot)?;
            }
        }
        Ok(())
    }
    /// Tells the display whether its pointer is wanted apart from the picture.
    fn follow_cursor_mode(&mut self) -> Result<()> {
        let wanted = self.wanted.load(Ordering::Acquire);
        if wanted == self.cursor_requested {
            return Ok(());
        }
        let now = self.display.state()?.properties;
        let properties = if wanted {
            now | Properties::CURSOR
        } else {
            now.without(Properties::CURSOR)
        };
        if properties != now {
            self.display.configure(&Reconfigure {
                properties: Some(properties),
                ..Reconfigure::default()
            })?;
        }
        self.cursor_requested = wanted;
        Ok(())
    }
    fn clear_cursor(&mut self) {
        self.device.update(|shown| shown.cursor = None);
        self.cursor = None;
        self.cursor_visible = false;
        self.cursor_serial = 0;
        self.image_serial = 0;
    }
    /// Reads mode, colour and pointer. Whether the pointer changed.
    fn follow_state(&mut self) -> Result<bool> {
        let state = self
            .display
            .state()
            .context("the virtual display's state cannot be read")?;
        let refresh = state.mode.map_or(0, |mode| mode.refresh_mhz());
        let hdr = state.hdr.filter(|hdr| hdr.eotf == PQ);
        self.device.update(|shown| {
            shown.refresh_mhz = refresh;
            shown.hdr = Some(hdr.is_some());
            shown.metadata = hdr.map_or_else(Metadata::default, |hdr| Metadata {
                primaries: hdr.primaries,
                white: hdr.white_point,
                maximum_nits: hdr.max_mastering_luminance,
                minimum: hdr.min_mastering_luminance,
                max_cll: hdr.max_cll,
                max_fall: hdr.max_fall,
                full_frame_nits: 0,
            });
        });
        if !self.cursor_requested || !state.properties.contains(Properties::CURSOR) {
            let changed = self.cursor.is_some();
            self.clear_cursor();
            return Ok(changed);
        }
        if state.cursor_serial == self.cursor_serial {
            return Ok(false);
        }
        let now = self.display.cursor(self.image_serial)?;
        self.cursor_serial = state.cursor_serial.max(now.serial);
        if now.image_serial == 0 {
            self.clear_cursor();
            self.cursor_serial = now.serial;
            return Ok(true);
        }
        if let Some(image) = &now.image {
            let hotspot = now.hotspot.unwrap_or_default();
            self.cursor = Some(Cursor::from_premultiplied(
                (image.width, image.height, image.stride),
                &image.pixels,
                [now.x, now.y],
                [hotspot.0, hotspot.1],
            ));
            self.image_serial = now.image_serial;
        } else if let Some(cursor) = &mut self.cursor {
            cursor.position = [now.x, now.y];
        }
        self.cursor_visible = now.visible && self.cursor.is_some();
        let hotspot = now.hotspot.unwrap_or_else(|| {
            self.cursor
                .as_ref()
                .map(|cursor| (cursor.hotspot[0], cursor.hotspot[1]))
                .unwrap_or_default()
        });
        self.device.update(|published| {
            published.cursor = state.mode.map(|mode| {
                self.device.screen_cursor(
                    self.cursor_visible,
                    [now.x, now.y],
                    [hotspot.0, hotspot.1],
                    (mode.width, mode.height),
                )
            });
        });
        Ok(true)
    }
    fn publish(&mut self, frame: vdisplay::Frame, slot: &Slot) -> Result<()> {
        let detected = Instant::now();
        let info = frame.info();
        let repeated = info.repeated;
        let stamp = instant(info.commit_ns, detected).filter(|_| !repeated);
        let pixel = match info.hdr {
            Some(hdr) if hdr.eotf == PQ => Pixel::Rgba10Pq,
            _ => Pixel::Bgra8,
        };
        let picture = Picture::driver(frame);
        // The compositor can still copy such a picture for the encoder: this capture ends, and
        // the one that replaces it goes through the compositor.
        let refused = route::import(self.device.key(), Maker::Display) == Import::Refused;
        ensure!(
            picture.readable() || !(self.software || refused),
            "the desktop draws the display in a layout the encoder cannot read"
        );
        let mut image = GpuImage::new(self.device.clone(), picture, pixel);
        image.detected = detected;
        image.captured = stamp.unwrap_or(detected);
        image.wgc_stamp = stamp;
        image.desktop_updated = !repeated;
        // A compositor can draw the pointer itself despite an available plane.
        // Only a shape from this display establishes separate cursor delivery.
        image.separated_cursor = self.cursor.is_some();
        if self.cursor_visible {
            image.cursor.clone_from(&self.cursor);
        }
        slot.put(image);
        Ok(())
    }
}
