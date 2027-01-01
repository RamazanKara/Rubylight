//! The host's virtual display leases and the single thread that owns their native objects.

pub(super) mod owner;
mod pick;
pub(super) mod platform;

use super::Timing;
use crate::lock;
use anyhow::{Context, Result};
use butterpollo_media_policy::{hdr_calibration, screen_change::Size};
use owner::{Identity, Owner, View, device_id, identity};
use platform::Mac;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    time::{Duration, Instant},
};

pub(crate) use owner::VENDOR;
pub use pick::pick_display_mode;
const UNAVAILABLE: &str = "This version of macOS does not provide virtual displays";
const COMMAND_BUDGET: Duration = Duration::from_secs(8);
const SHUTDOWN_BUDGET: Duration = Duration::from_millis(1900);

pub fn windows_build() -> Option<u32> {
    None
}
pub fn virtual_display_os() -> bool {
    platform::available()
}
/// Whether a virtual display can have HDR on this Mac.
pub fn virtual_display_hdr() -> bool {
    platform::offers_hdr()
}
pub fn virtual_display_only_refresh() -> Option<u32> {
    None
}
pub fn virtual_display_available() -> bool {
    virtual_display_os()
}
pub fn virtual_display_installed() -> bool {
    virtual_display_available()
}
pub fn ensure_virtual_display_available() -> bool {
    virtual_display_available()
}

pub fn virtual_display_status() -> serde_json::Value {
    let available = virtual_display_available();
    serde_json::json!({
        "capable": available,
        "ready": available,
        "reason": if available { "" } else { UNAVAILABLE },
        "protocol": "rubylight",
    })
}

pub fn joinable_mode(id: &str) -> Option<Timing> {
    lock(&LIVE).get(&identity(id)).map(|view| view.mode)
}

/// Whether `client`'s last stream still has the display, and its next one gets other HDR.
pub fn left_with_other_hdr(id: &str, client: &str, hdr: bool) -> bool {
    let (client, hdr) = (identity(client), hdr && virtual_display_hdr());
    lock(&LIVE)
        .get(&identity(id))
        .is_some_and(|view| view.left_with_other_hdr(client, hdr))
}

pub(super) fn set_mode(id: &str, mode: Timing) -> Result<()> {
    let key = lock(&LIVE)
        .keys()
        .copied()
        .find(|&key| device_id(key) == id)
        .context("the virtual display is gone")?;
    call(&owner()?, move |owner| owner.set_mode(key, mode))
}

pub(super) fn set_dense(id: &str, dense: bool) -> Result<()> {
    let key = lock(&LIVE)
        .keys()
        .copied()
        .find(|&key| device_id(key) == id)
        .context("the virtual display is gone")?;
    call(&owner()?, move |owner| owner.set_dense(key, dense))
}

/// Whether the display is one of this host's that has HDR.
pub(super) fn has_hdr(id: u32) -> bool {
    lock(&LIVE)
        .values()
        .any(|view| view.id == id && view.look.hdr)
}

pub(crate) fn owned_device_id(id: u32, serial: u32) -> Option<String> {
    lock(&LIVE)
        .iter()
        .find(|(_, view)| view.id == id && view.serial == serial)
        .map(|(&key, _)| device_id(key))
}

#[derive(Clone, Debug)]
pub struct VirtualOptions {
    pub peak_nits: u32,
    pub hdr_volume: Option<hdr_calibration::HdrCalibrationVolume>,
    pub render_adapter: Option<RenderAdapter>,
    pub render_resolver: Option<RenderResolver>,
    pub joins: bool,
    /// Two pixels per point, as on a Retina screen, instead of what macOS picks for the size.
    pub dense: bool,
    pub mode_list_mhz: u32,
    pub relaunch_client: Option<String>,
    /// The device the stream is for, also where its next start may not take the display over.
    pub device: Option<String>,
    pub skip_hotplug_settle: bool,
    pub screens: Option<[(u32, u32); 2]>,
}

impl Default for VirtualOptions {
    fn default() -> Self {
        Self {
            peak_nits: 1000,
            hdr_volume: None,
            render_adapter: None,
            render_resolver: None,
            joins: false,
            dense: false,
            mode_list_mhz: 0,
            relaunch_client: None,
            device: None,
            skip_hotplug_settle: false,
            screens: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderAdapter {
    pub name: String,
    pub luid: (u32, i32),
}

pub fn configured_render_adapter_with(
    config: &butterpollo_config::config::Config,
    select: impl FnOnce(&str, &str) -> Result<Option<RenderAdapter>>,
) -> Option<RenderAdapter> {
    select(
        config.get("adapter_name", ""),
        config.get("adapter_pnp_id", ""),
    )
    .inspect_err(|error| {
        tracing::warn!(error = %format!("{error:#}"), "the selected GPU was not found");
    })
    .ok()
    .flatten()
}

type Resolve = dyn Fn() -> Result<Option<RenderAdapter>> + Send + Sync;

#[derive(Clone)]
pub struct RenderResolver(#[allow(dead_code)] Arc<Resolve>);

impl RenderResolver {
    pub fn new(
        resolve: impl Fn() -> Result<Option<RenderAdapter>> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(resolve))
    }
}

impl std::fmt::Debug for RenderResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RenderResolver")
    }
}

type Command = Box<dyn FnOnce(&mut Owner<Mac>) + Send>;
static OWNER: Mutex<Option<Sender<Command>>> = Mutex::new(None);
static OWNER_STOPPED: AtomicBool = AtomicBool::new(false);
static LIVE: Mutex<BTreeMap<Identity, View>> = Mutex::new(BTreeMap::new());

fn publish(owner: &Owner<Mac>) {
    *lock(&LIVE) = owner.view();
}

fn owner() -> Result<Sender<Command>> {
    let mut sender = lock(&OWNER);
    if let Some(sender) = sender.as_ref() {
        return Ok(sender.clone());
    }
    let (tx, rx) = mpsc::channel::<Command>();
    std::thread::Builder::new()
        .name("mac-display-owner".into())
        .spawn(move || {
            let mut owner = Owner::new(Mac);
            loop {
                let command = if owner.settled() {
                    match rx.recv() {
                        Ok(command) => Some(command),
                        Err(_) => break,
                    }
                } else {
                    match rx.recv_timeout(owner.wait_interval()) {
                        Ok(command) => Some(command),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                };
                if let Some(command) = command {
                    command(&mut owner);
                }
                owner.maintain();
                if owner.stopped() {
                    OWNER_STOPPED.store(true, Ordering::Release);
                    break;
                }
            }
        })?;
    *sender = Some(tx.clone());
    Ok(tx)
}

fn call<T: Send + 'static>(
    tx: &Sender<Command>,
    operation: impl FnOnce(&mut Owner<Mac>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (reply, result) = mpsc::sync_channel(1);
    let deadline = Instant::now() + COMMAND_BUDGET;
    tx.send(Box::new(move |owner| {
        if Instant::now() < deadline {
            let value = operation(owner);
            publish(owner);
            let _ = reply.send(value);
        }
    }))
    .map_err(|_| anyhow::anyhow!("the macOS display owner has stopped"))?;
    result
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .context("the macOS display owner did not answer in time")?
}

pub(crate) fn on_owner<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    call(&owner()?, move |_| operation())
}

pub(crate) fn post_on_owner(operation: impl FnOnce() + Send + 'static) {
    if let Some(tx) = lock(&OWNER).clone() {
        let _ = tx.send(Box::new(move |_| operation()));
    }
}

/// Releases every virtual display while the screen output is awake and waits at most 1.9 s.
/// An asleep output is left for the next natural wake.
pub fn shutdown_virtual_displays() -> bool {
    let Some(tx) = lock(&OWNER).clone() else {
        return true;
    };
    if OWNER_STOPPED.load(Ordering::Acquire) {
        return true;
    }
    let (done, result) = mpsc::sync_channel(1);
    let deadline = Instant::now() + SHUTDOWN_BUDGET;
    if tx
        .send(Box::new(move |owner| {
            owner.stop();
            publish(owner);
            while !owner.settled() && Instant::now() < deadline {
                std::thread::sleep(owner::POLL);
                owner.maintain();
            }
            let _ = done.send(owner.settled());
        }))
        .is_err()
    {
        return OWNER_STOPPED.load(Ordering::Acquire);
    }
    result
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(false)
}

struct Lease {
    tx: Sender<Command>,
    key: Identity,
    device: Option<Identity>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let (key, device) = (self.key, self.device);
        let _ = self.tx.send(Box::new(move |owner| {
            owner.release(key, device);
            publish(owner);
        }));
    }
}

pub struct VirtualDisplay {
    pub name: String,
    lease: Arc<Lease>,
    id: u32,
}

impl VirtualDisplay {
    pub fn create(stable_id: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        Self::create_rate(
            stable_id,
            width,
            height,
            fps.checked_mul(1000).context("refresh overflow")?,
        )
    }

    pub fn create_rate(stable_id: &str, width: u32, height: u32, millihertz: u32) -> Result<Self> {
        Self::create_options(
            stable_id,
            width,
            height,
            millihertz,
            VirtualOptions::default(),
        )
    }

    pub fn create_options(
        stable_id: &str,
        width: u32,
        height: u32,
        millihertz: u32,
        options: VirtualOptions,
    ) -> Result<Self> {
        Self::acquire(stable_id, (width, height, millihertz), false, options)
            .map(|(display, _, _)| display)
    }

    pub(super) fn acquire(
        stable_id: &str,
        mode: Timing,
        hdr: bool,
        options: VirtualOptions,
    ) -> Result<(Self, View, bool)> {
        anyhow::ensure!(virtual_display_available(), UNAVAILABLE);
        let tx = owner()?;
        let key = identity(stable_id);
        let release_tx = tx.clone();
        let device = options.device.as_deref().map(identity);
        // Construct the public lease only if acquire succeeded. If the caller timed out, the
        // unsent lease is dropped here and its release is queued back to the owner.
        call(&tx, move |owner| {
            let (view, attached) = owner.acquire(key, mode, hdr, &options)?;
            let lease = Arc::new(Lease {
                tx: release_tx,
                key,
                device,
            });
            let display = Self {
                name: format!("display-{}", view.id),
                lease,
                id: view.id,
            };
            Ok((display, view, attached))
        })
    }

    pub(super) fn view(&self) -> Option<View> {
        lock(&LIVE).get(&self.lease.key).copied()
    }

    pub(super) fn device_id(&self) -> String {
        device_id(self.lease.key)
    }

    pub fn feed(&mut self) -> Result<()> {
        let view = self.view().context("the virtual display is gone")?;
        let view = if crate::cg::is_owned_online(view.id, view.serial) {
            view
        } else {
            self.request(Owner::feed)?
        };
        if self.id != view.id {
            self.id = view.id;
            self.name = format!("display-{}", view.id);
        }
        Ok(())
    }

    pub fn active(&self) -> Result<bool> {
        let Some(view) = self.view() else {
            return Ok(false);
        };
        Ok(crate::cg::is_owned_online(view.id, view.serial) && crate::cg::display_active(view.id))
    }

    pub(super) fn request<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Owner<Mac>, Identity) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let key = self.lease.key;
        call(&self.lease.tx, move |owner| operation(owner, key))
    }

    pub(super) fn lists(&self, sizes: [Size; 2]) -> bool {
        self.view().is_some_and(|view| owner::lists(view, sizes))
    }

    pub(super) fn reserve(&self, sizes: [Size; 2]) -> Result<Option<Reservation>> {
        let lease = self.lease.clone();
        self.request(move |owner, key| Ok(owner.reserve(key, sizes)?.then(|| Reservation(lease))))
    }
}

pub(super) struct Reservation(Arc<Lease>);

impl Reservation {
    pub fn view(&self) -> Option<View> {
        lock(&LIVE).get(&self.0.key).copied()
    }

    pub fn reshape(&self, size: Size) -> Result<()> {
        let key = self.0.key;
        call(&self.0.tx, move |owner| owner.reshape(key, size, true))
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let key = self.0.key;
        let _ = self.0.tx.send(Box::new(move |owner| {
            owner.unreserve(key);
            publish(owner);
        }));
    }
}

#[test]
#[ignore = "requires permission to wake the Mac's output and change its live display topology"]
#[allow(clippy::print_stdout)]
fn live_virtual_display_create_resize_release() -> Result<()> {
    use crate::{
        awake, cg,
        display::{find_monitor, geometry},
    };
    use anyhow::ensure;

    let awake = awake::Hold::new()?;
    // As a host does at its start. CoreGraphics then knows no later display's mode.
    crate::display::monitors()?;
    let started = Instant::now();
    let display = VirtualDisplay::create_rate("rubylight-live-display-check", 2560, 1440, 120_000)?;
    let device_id = display.device_id();
    let id = display.id;
    println!(
        "created display {id} at 2560×1440 @ 120 Hz in {:?}",
        started.elapsed()
    );
    // Input maps the pointer with these two calls, so they have to follow the display.
    let points = || {
        let (mut ids, mut count) = ([0; 32], 0);
        // SAFETY: the list has the length passed with it, and both pointers are live locals.
        unsafe {
            objc2_core_graphics::CGGetActiveDisplayList(32, ids.as_mut_ptr(), &mut count);
        }
        let size = objc2_core_graphics::CGDisplayBounds(id).size;
        ids[..count as usize]
            .contains(&id)
            .then_some((size.width as u32, size.height as u32))
    };
    let checked = (|| -> Result<()> {
        ensure!(
            points() == Some((2560, 1440)),
            "input would use {:?}",
            points()
        );
        let initial = find_monitor(&device_id)?;
        ensure!(
            initial.core_graphics_id() == id
                && initial.is_rubylight()
                && find_monitor(&display.name)?.device_id == device_id,
            "could not resolve the owned virtual display"
        );
        ensure!(
            initial.pixel_size() == (2560, 1440) && initial.refresh_mhz() == 120_000,
            "unexpected initial timing"
        );
        let started = Instant::now();
        display.request(|owner, key| owner.set_mode(key, (1920, 1080, 60_000)))?;
        let resized = find_monitor(&device_id)?;
        let geometry = geometry(&resized).context("resized display has no geometry")?;
        ensure!(
            resized.core_graphics_id() == id,
            "resize replaced the virtual display"
        );
        ensure!(
            (geometry.width, geometry.height) == (1920, 1080) && resized.refresh_mhz() == 60_000,
            "unexpected resized timing"
        );
        display.request(|owner, key| owner.set_mode(key, (3840, 2160, 120_000)))?;
        ensure!(
            points() == Some((1920, 1080)),
            "input would use {:?} for a 4K display at double density",
            points()
        );
        println!(
            "changed the same display to 1920×1080 @ 60 Hz in {:?}",
            started.elapsed()
        );
        Ok(())
    })();

    let started = Instant::now();
    drop(display);
    ensure!(
        shutdown_virtual_displays(),
        "the virtual display owner did not finish removal"
    );
    ensure!(
        !cg::online_displays()?.iter().any(|d| d.id == id),
        "the virtual display is still online"
    );
    println!(
        "released display {id} and observed its removal in {:?}",
        started.elapsed()
    );
    drop(awake);
    checked
}

/// A tablet's display at two pixels a point: the picture has every pixel asked for, input the
/// points, and the scale and the size change on the same display.
#[test]
#[ignore = "requires permission to wake the Mac's output and change its live display topology"]
#[allow(clippy::print_stdout)]
fn live_virtual_display_two_pixels_a_point() -> Result<()> {
    use crate::display::{find_monitor, geometry, output_scale};

    let awake = crate::awake::Hold::new()?;
    crate::display::monitors()?;
    let options = VirtualOptions {
        dense: true,
        ..VirtualOptions::default()
    };
    let started = Instant::now();
    let display =
        VirtualDisplay::create_options("rubylight-live-dense", 2752, 2064, 120_000, options)?;
    println!("created at two pixels a point in {:?}", started.elapsed());
    let shows = |pixels: (u32, u32), scale: u32| -> Result<()> {
        let monitor = find_monitor(&display.device_id())?;
        let geometry = geometry(&monitor).context("the display has no geometry")?;
        let points = objc2_core_graphics::CGDisplayBounds(display.id).size;
        let got = (
            monitor.core_graphics_id(),
            monitor.pixel_size(),
            (geometry.width, geometry.height),
            (points.width as u32, points.height as u32),
            output_scale(&display.name)?,
        );
        let points = (pixels.0 * 100 / scale, pixels.1 * 100 / scale);
        let wanted = (display.id, pixels, pixels, points, scale);
        anyhow::ensure!(got == wanted, "{got:?} instead of {wanted:?}");
        Ok(())
    };
    let checked = (|| -> Result<()> {
        shows((2752, 2064), 200)?;
        display.request(|owner, key| owner.set_mode(key, (2560, 1664, 60_000)))?;
        shows((2560, 1664), 200)?;
        set_dense(&display.device_id(), false)?;
        shows((2560, 1664), 100)?;
        set_dense(&display.device_id(), true)?;
        shows((2560, 1664), 200)
    })();
    drop(display);
    let removed = shutdown_virtual_displays();
    drop(awake);
    checked?;
    anyhow::ensure!(removed, "the display was not removed");
    Ok(())
}

/// Phones held upright, and one turned during its stream, at two pixels a point.
#[test]
#[ignore = "requires permission to wake the Mac's output and change its live display topology"]
#[allow(clippy::print_stdout)]
fn live_upright_virtual_display_two_pixels_a_point() -> Result<()> {
    use crate::display::{find_monitor, output_scale};

    let awake = crate::awake::Hold::new()?;
    crate::display::monitors()?;
    let mut failed = Vec::new();
    for (width, height) in [(1170, 2532), (1080, 2400), (1440, 3088), (2160, 3840)] {
        let options = VirtualOptions {
            dense: true,
            ..VirtualOptions::default()
        };
        let checked = (|| -> Result<()> {
            let display = VirtualDisplay::create_options(
                "rubylight-live-upright",
                width,
                height,
                60_000,
                options,
            )?;
            for (width, height) in [(width, height), (height, width), (width, height)] {
                display.request(move |owner, key| owner.set_mode(key, (width, height, 60_000)))?;
                let monitor = find_monitor(&display.device_id())?;
                let points = objc2_core_graphics::CGDisplayBounds(display.id).size;
                let points = (points.width as u32, points.height as u32);
                println!(
                    "{width}x{height}: pixels {:?} points {points:?}",
                    monitor.pixel_size()
                );
                anyhow::ensure!(
                    monitor.pixel_size() == (width, height)
                        && points == (width / 2, height / 2)
                        && output_scale(&display.name)? == 200,
                    "not at two pixels a point"
                );
            }
            Ok(())
        })();
        if let Err(error) = checked {
            failed.push(format!("{width}x{height}: {error:#}"));
        }
    }
    let removed = shutdown_virtual_displays();
    drop(awake);
    anyhow::ensure!(removed && failed.is_empty(), "{removed} {failed:?}");
    Ok(())
}

/// Each size and refresh a Nightjar or Moonlight client commonly asks for, one display at a time.
#[test]
#[ignore = "requires permission to wake the Mac's output and change its live display topology"]
#[allow(clippy::print_stdout)]
fn live_virtual_display_common_modes() -> Result<()> {
    let awake = crate::awake::Hold::new()?;
    crate::display::monitors()?;
    let mut failed = 0;
    for (width, height, mhz) in [
        (1280, 800, 60_000),
        (2560, 1440, 240_000),
        (3024, 1964, 120_000),
        (3440, 1440, 120_000),
        (3840, 1600, 60_000),
        (5120, 1440, 120_000),
        (3840, 2160, 60_000),
        (3840, 2160, 120_000),
        (5120, 2880, 60_000),
        (7680, 4320, 60_000),
    ] {
        for hdr in [false, virtual_display_hdr()] {
            let started = Instant::now();
            let shown = VirtualDisplay::acquire(
                "rubylight-live-common-modes",
                (width, height, mhz),
                hdr,
                VirtualOptions::default(),
            );
            let got = shown.as_ref().map(|(_, view, _)| (view.id, view.look.hdr));
            println!(
                "{width}x{height}@{mhz}, HDR {hdr}: {got:?} in {:?}",
                started.elapsed()
            );
            failed += usize::from(got.map_or(true, |(_, has)| has != hdr));
            drop(shown);
        }
    }
    let removed = shutdown_virtual_displays();
    drop(awake);
    anyhow::ensure!(
        removed && failed == 0,
        "{failed} modes failed, removed: {removed}"
    );
    Ok(())
}
