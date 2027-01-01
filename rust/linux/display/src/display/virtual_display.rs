//! Virtual displays: KWin's own on KDE, else the kernel driver's, else the compositor's own. Before
//! Plasma 6.6, whose KWin gives its own any mode, the driver's go first there too.
//!
//! KWin copies every picture for the driver's display through the processor whenever the PC has
//! a real graphics card, and draws its own virtual displays on that card. The other desktops
//! hand the driver their finished pictures without a copy.
//!
//! One display serves every stream that names the same id. It appears on the compositor's event
//! and goes the moment its last lease ends; nothing here waits a fixed time.
use super::{Monitor, Timing, Topology, modes};
use crate::{
    compositor::{self, Headless},
    lock_unpoisoned,
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_media_policy::{display_policy::virtual_identity, hdr_calibration};
use rubylight_linux_desktop::{self as desktop, Change, Mode};
use rubylight_linux_screencast::VirtualOutput;
use rubylight_linux_vdisplay as driver;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

/// Linux has no build that lacks what the driver needs, so there is no number to compare.
pub fn windows_build() -> Option<u32> {
    None
}
/// Whether this system can have virtual displays at all.
pub fn virtual_display_os() -> bool {
    true
}
/// Whether KWin gives this program displays of its own. Asked again until it does: the host may
/// start before the desktop.
fn kwin_makes_displays() -> bool {
    static YES: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if YES.get().is_some() {
        return true;
    }
    let yes = desktop::desktop_names().iter().any(|name| name == "kde")
        && desktop::connect().is_ok_and(|connection| VirtualOutput::available(&connection));
    if yes {
        let _ = YES.set(());
    }
    yes
}
/// What KWin before Plasma 6.6 makes its virtual displays at, in millihertz. It gives them no
/// other mode.
const KWIN_REFRESH: u32 = 60_000;
/// The only refresh rate virtual displays have here: an older KWin's, unless the driver, which
/// has any, is installed.
pub fn virtual_display_only_refresh() -> Option<u32> {
    only_refresh(kwin_makes_displays(), desktop::kwin_takes_modes(), || {
        driver::Driver::open().is_ok()
    })
}
fn only_refresh(kwins: bool, takes_modes: bool, driver: impl FnOnce() -> bool) -> Option<u32> {
    (kwins && !takes_modes && !driver()).then_some(KWIN_REFRESH)
}
fn desktop_makes_displays() -> bool {
    kwin_makes_displays() || compositor::makes_displays()
}
pub fn virtual_display_available() -> bool {
    desktop_makes_displays() || driver::Driver::open().is_ok()
}
pub fn virtual_display_installed() -> bool {
    std::path::Path::new(driver::CONTROL_NODE).exists() || desktop_makes_displays()
}
pub fn ensure_virtual_display_available() -> bool {
    virtual_display_available()
}
pub fn virtual_display_status() -> serde_json::Value {
    let version = |version: &str| {
        serde_json::json!({"capable":true,"ready":true,"reason":"","protocol":"rubylight",
            "driver_version":version})
    };
    // In the order `plug` asks them.
    let kwins = kwin_makes_displays();
    if kwins && desktop::kwin_takes_modes() {
        return version("KWin");
    }
    match driver::Driver::open() {
        Ok(driver) => version(&driver.info().version),
        Err(_) if kwins => version("KWin"),
        Err(_) if compositor::makes_displays() => version("compositor"),
        Err(error) => {
            serde_json::json!({"capable":false,"ready":false,"reason":error.to_string(),"protocol":"rubylight"})
        }
    }
}

#[derive(Clone, Debug)]
pub struct VirtualOptions {
    pub peak_nits: u32,
    pub hdr_volume: Option<hdr_calibration::HdrCalibrationVolume>,
    pub render_adapter: Option<RenderAdapter>,
    pub render_resolver: Option<RenderResolver>,
    /// Take a live display as it is.
    pub joins: bool,
    pub mode_list_mhz: u32,
    /// Windows' settle time after a hotplug; Linux compositors say when they are done.
    pub skip_hotplug_settle: bool,
    /// Alternate screen sizes offered by a folding device.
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
            mode_list_mhz: 0,
            skip_hotplug_settle: false,
            screens: None,
        }
    }
}
/// The GPU a display is rendered on. The compositor chooses it on Linux; the encoder's is
/// chosen by the same setting.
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

enum Source {
    Driver(driver::Display),
    Kwin(VirtualOutput),
    /// Held: dropping it removes the display.
    Compositor(Headless),
}
impl Source {
    /// The mode a display asked for in `mode` has: an older KWin's own run at one rate.
    fn shown(&self, mode: Timing) -> Timing {
        match self {
            Self::Kwin(_) => kwin_shows(mode, desktop::kwin_takes_modes()),
            _ => mode,
        }
    }
    fn driver(&self) -> Option<&driver::Display> {
        match self {
            Self::Driver(display) => Some(display),
            _ => None,
        }
    }
}
fn kwin_shows(mode: Timing, takes_modes: bool) -> Timing {
    let rate = if takes_modes { mode.2 } else { KWIN_REFRESH };
    (mode.0, mode.1, rate)
}
/// What a desktop may lose of a rate, in millihertz, when it works it out of a pixel clock. The
/// rates streams ask for are further apart.
const ROUNDED: u32 = 15;
fn same(wanted: Timing, shown: Timing) -> bool {
    (wanted.0, wanted.1) == (shown.0, shown.1) && wanted.2.abs_diff(shown.2) <= ROUNDED
}
/// Output events may trail a successful mode set. A compositor that
/// omits the rate can only confirm the size.
fn visible(wanted: Timing, shown: Timing, kwin: bool) -> bool {
    // Older KWin output management takes a requested rate, not an
    // exact modeline. Allow the 1000/1001 variants and pixel-clock
    // rounding on readback. Keep mode selection itself exact.
    let tolerance = if kwin {
        // Plasma 6.7 OutputModeline::custom uses libxcvt with reduced
        // blanking, rounding the pixel clock down in 250 kHz steps.
        // Active pixels bound the error even without blanking totals.
        let pixels = (u64::from(wanted.0) * u64::from(wanted.1)).max(1);
        let step = 250_000_000_u64.div_ceil(pixels) as u32;
        (wanted.2 / 800).max(step).clamp(ROUNDED, 500)
    } else {
        ROUNDED
    };
    (shown.0, shown.1) == (wanted.0, wanted.1)
        && (shown.2 == 0 || shown.2.abs_diff(wanted.2) <= tolerance)
}

pub struct VirtualDisplay {
    pub name: String,
    source: Source,
    identity: [u8; 16],
    pub(super) options: VirtualOptions,
    pub(super) resizing: bool,
    mode: Timing,
    /// Raised whenever the display is another one than before.
    pub(super) generation: u64,
}
/// The names of this process' virtual displays, with the driver's handle for capture.
static LIVE: Mutex<BTreeMap<String, Option<driver::Display>>> = Mutex::new(BTreeMap::new());
pub(super) fn is_own(name: &str) -> bool {
    lock_unpoisoned(&LIVE).contains_key(name)
}
/// The driver's display behind the connector `name`, to capture its frames directly.
pub fn virtual_source(name: &str) -> Option<driver::Display> {
    lock_unpoisoned(&LIVE).get(name).cloned().flatten()
}

/// How long a compositor may take to light a display it was told of.
const APPEAR: Duration = Duration::from_secs(5);
/// How long it may leave the display off before it is asked to switch it on.
const LEFT_OFF: Duration = Duration::from_millis(250);
/// How long it may take to read a display's modes again. After that the display is plugged in anew.
const READ: Duration = Duration::from_millis(500);
const UNCHANGED: &str = "the desktop did not take the virtual display's new mode";

fn config(
    identity: [u8; 16],
    mode: Timing,
    options: &VirtualOptions,
    features: driver::Features,
) -> driver::DisplayConfig {
    let mode = driver::Mode::new(mode.0, mode.1, mode.2);
    let mut config = driver::DisplayConfig::for_client(identity, "Rubylight", mode);
    // Mutter can include its cursor in the first modeset, before capture opens.
    if features.contains(driver::Features::CURSOR) {
        config.properties |= driver::Properties::CURSOR;
    }
    if features.contains(driver::Features::HDR) {
        let caps = driver::edid::HdrCaps {
            max_nits: options.peak_nits,
            ..Default::default()
        };
        config.edid = driver::edid::Edid::for_client(identity, "Rubylight", mode)
            .with_hdr(caps)
            .build();
        config.properties |= driver::Properties::HDR;
    }
    config
}
impl VirtualDisplay {
    pub fn create(stable_id: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        let rate = fps.checked_mul(1000).context("refresh overflow")?;
        Self::create_rate(stable_id, width, height, rate)
    }
    pub fn create_rate(stable_id: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        Self::create_options(stable_id, width, height, fps, VirtualOptions::default())
    }
    /// `fps` in millihertz.
    pub fn create_options(
        stable_id: &str,
        width: u32,
        height: u32,
        fps: u32,
        options: VirtualOptions,
    ) -> Result<Self> {
        ensure!(
            width > 0 && height > 0 && fps > 0,
            "invalid virtual display mode"
        );
        let started = Instant::now();
        let identity = virtual_identity(stable_id);
        let mode = (width, height, fps);
        let (source, name) = plug(identity, mode, &options)?;
        let mode = source.shown(mode);
        let plugged = started.elapsed();
        let handle = source.driver().cloned();
        lock_unpoisoned(&LIVE).insert(name.clone(), handle);
        let mut display = Self {
            name,
            source,
            identity,
            options,
            mode,
            generation: 0,
            resizing: false,
        };
        display.light()?;
        let output = display.name.as_str();
        tracing::info!(
            output,
            width,
            height,
            refresh_mhz = mode.2,
            plugged_ms = plugged.as_secs_f64() * 1000.,
            ready_ms = started.elapsed().as_secs_f64() * 1000.,
            "virtual display is on"
        );
        Ok(display)
    }
    /// Waits until the compositor shows the display, in its mode.
    fn light(&mut self) -> Result<()> {
        let name = self.name.clone();
        let on = |timeout| {
            desktop::wait_outputs(timeout, |all| all.iter().any(|output| output.name == name))
        };
        let size = Mode {
            width: self.mode.0,
            height: self.mode.1,
            refresh_mhz: self.mode.2,
        };
        if on(LEFT_OFF)?.is_none() {
            desktop::unretire(&name);
            // Some desktops remember a display as off.
            let head = desktop::heads()?.into_iter().find(|h| h.name == name);
            if head.is_some_and(|head| !head.enabled) {
                desktop::apply(&[Change {
                    enabled: Some(true),
                    mode: Some(size),
                    ..Change::of(&name)
                }])?;
            }
            on(APPEAR)?.with_context(|| {
                format!("the desktop did not switch the virtual display {name} on")
            })?;
        }
        if !self.shows(self.mode) {
            self.list(size)?;
            desktop::apply(&[Change {
                mode: Some(size),
                ..Change::of(&name)
            }])?;
        }
        ensure!(self.wait_rate(self.mode, READ)?, UNCHANGED);
        Ok(())
    }
    /// Makes the desktop list `mode`. The driver's displays say their modes themselves, which the
    /// desktop reads a moment after it is told.
    fn list(&self, mode: Mode) -> Result<()> {
        let timing = |mode: &Mode| (mode.width, mode.height, mode.refresh_mhz);
        let end = Instant::now() + READ;
        loop {
            let head = desktop::heads()?.into_iter().find(|h| h.name == self.name);
            if head.is_some_and(|head| {
                let mut modes = head.modes.iter();
                modes.any(|known| same(timing(&mode), timing(known)))
            }) {
                return Ok(());
            }
            match self.source {
                Source::Kwin(_) => return desktop::add_mode(&self.name, mode),
                Source::Driver(_) if !compositor::makes_displays() && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => return Ok(()),
            }
        }
    }
    /// Confirm the watcher used by capture has caught up with the mode set.
    fn wait_rate(&self, mode: Timing, timeout: Duration) -> Result<bool> {
        let shown = desktop::wait_outputs(timeout, |all| {
            let mut own = all.iter().filter(|output| output.name == self.name);
            own.any(|output| {
                let shown = (output.mode.0, output.mode.1, output.refresh_mhz);
                visible(mode, shown, matches!(self.source, Source::Kwin(_)))
                    || (mode.0, mode.1) == output.mode
                        && matches!(&self.source, Source::Compositor(made) if made.near(mode.2, shown.2))
            })
        })?;
        Ok(shown.is_some())
    }
    fn shows(&self, mode: Timing) -> bool {
        modes::mode(&self.name).is_ok_and(|now| {
            visible(
                mode,
                (now.dmPelsWidth, now.dmPelsHeight, now.refresh_mhz),
                matches!(self.source, Source::Kwin(_)),
            )
        })
    }
    /// Checks that the display is still there and makes it again when it is not. True when it
    /// is a new one.
    pub fn feed(&mut self) -> Result<()> {
        let gone = match &self.source {
            Source::Driver(display) => match display.state() {
                Err(driver::Error::Gone) => true,
                state => {
                    state?;
                    false
                }
            },
            _ => !desktop::heads()?.iter().any(|h| h.name == self.name),
        };
        if !gone {
            return Ok(());
        }
        tracing::warn!(output = %self.name, "the virtual display is gone; making it again");
        lock_unpoisoned(&LIVE).remove(&self.name);
        let (source, name) = plug(self.identity, self.mode, &self.options)?;
        let handle = source.driver().cloned();
        lock_unpoisoned(&LIVE).insert(name.clone(), handle);
        self.mode = source.shown(self.mode);
        self.source = source;
        self.name = name;
        self.generation = self.generation.wrapping_add(1);
        self.light()
    }
    pub(super) fn modes(&self) -> Timing {
        self.mode
    }
    /// Gives the live display another mode.
    pub(super) fn retime(&mut self, mode: Timing) -> Result<()> {
        if self.mode == mode && self.shows(mode) {
            ensure!(self.wait_rate(mode, READ)?, UNCHANGED);
            return Ok(());
        }
        if let Source::Driver(display) = &self.source {
            let wanted = driver::Mode::new(mode.0, mode.1, mode.2);
            // wlroots reads a mode list only when a monitor is plugged in, but takes a mode of
            // its own making; the others read it again when told.
            let wlroots = compositor::makes_displays();
            if !wlroots {
                display.set_mode(wanted, false)?;
            }
        }
        self.list(Mode {
            width: mode.0,
            height: mode.1,
            refresh_mhz: mode.2,
        })?;
        let taken = desktop::apply(&[Change {
            mode: Some(Mode {
                width: mode.0,
                height: mode.1,
                refresh_mhz: mode.2,
            }),
            ..Change::of(&self.name)
        }]);
        if let Source::Driver(display) = &self.source {
            // A desktop that has not read the new mode yet refuses it, or takes the nearest one it
            // knows. Plugged in anew, the display has no other.
            if taken.is_err() || !self.wait_rate(mode, READ)? {
                tracing::info!(output = %self.name, ?mode, ?taken, "the desktop does not take the virtual display's new mode; plugging it in anew");
                display.set_mode(driver::Mode::new(mode.0, mode.1, mode.2), true)?;
                ensure!(self.wait_rate(mode, APPEAR)?, UNCHANGED);
            }
        } else {
            taken?;
            ensure!(self.wait_rate(mode, READ)?, UNCHANGED);
        }
        self.mode = mode;
        Ok(())
    }
    pub(super) fn driver(&self) -> Option<&driver::Display> {
        self.source.driver()
    }
    /// Whether the desktop shows the display.
    pub fn active(&self) -> Result<bool> {
        Ok(self.monitor()?.is_some())
    }
    pub(super) fn monitor(&self) -> Result<Option<Monitor>> {
        Ok(Topology::query()?
            .monitors()
            .into_iter()
            .find(|monitor| monitor.display_name == self.name))
    }
    /// The driver keeps no log of its own: the kernel's has its messages.
    pub fn drain_log(&self) {}
}
impl Drop for VirtualDisplay {
    fn drop(&mut self) {
        lock_unpoisoned(&LIVE).remove(&self.name);
        let started = Instant::now();
        // Capture may hold its handle a moment longer; the monitor goes now.
        let result = match &self.source {
            Source::Driver(display) => display.clone().remove(),
            Source::Kwin(output) => {
                output.close();
                Ok(())
            }
            Source::Compositor(_) => Ok(()),
        };
        if !matches!(self.source, Source::Compositor(_)) {
            desktop::retire(&self.name);
            tracing::info!(output = %self.name, took_ms = started.elapsed().as_secs_f64() * 1000., ?result, "virtual display is off");
        } else {
            tracing::info!(output = %self.name, "virtual display is off");
        }
    }
}
/// Makes the display where its pictures reach the encoder fastest.
fn plug(identity: [u8; 16], mode: Timing, options: &VirtualOptions) -> Result<(Source, String)> {
    let from_kwin = || {
        let output = kwin(identity, mode)?;
        let name = output.name().to_owned();
        tracing::info!(output = %name, reason = "KWin draws its own on the graphics card and copies the driver's through the processor", "the virtual display is KWin's; it shows 8 bits per colour and no HDR");
        anyhow::Ok((Source::Kwin(output), name))
    };
    let kwins = kwin_makes_displays();
    if kwins && desktop::kwin_takes_modes() {
        match from_kwin() {
            Ok(made) => return Ok(made),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "KWin made no virtual display; using the driver's");
            }
        }
    }
    let refused = match driver::Driver::open() {
        Ok(opened) => {
            match opened.create(&config(identity, mode, options, opened.info().features)) {
                Ok(display) => {
                    let name = display.id().connector.clone();
                    return Ok((Source::Driver(display), name));
                }
                Err(error) => error,
            }
        }
        Err(error) => error,
    };
    if kwins && !desktop::kwin_takes_modes() {
        return from_kwin().with_context(|| format!("the driver made none either: {refused}"));
    }
    if !matches!(refused, driver::Error::NotInstalled) || !compositor::makes_displays() {
        bail!("the virtual display could not be made: {refused}");
    }
    let headless = Headless::create()?;
    let name = headless.name.clone();
    Ok((Source::Compositor(headless), name))
}
/// A client keeps its display's name, by which KWin remembers its place.
fn kwin(identity: [u8; 16], mode: Timing) -> Result<VirtualOutput> {
    let id: String = identity[..4].iter().map(|b| format!("{b:02x}")).collect();
    let name = format!("rubylight-{id}");
    let size = (mode.0, mode.1);
    Ok(VirtualOutput::create(
        &desktop::connect()?,
        &name,
        "Rubylight",
        size,
    )?)
}

pub(super) type DisplayLease = Arc<Mutex<VirtualDisplay>>;
type Slot = Arc<Mutex<Weak<Mutex<VirtualDisplay>>>>;
/// The displays streams lease, by id. A slot is locked while its display is made, so another
/// id's stream never waits for it.
static LEASES: Mutex<BTreeMap<String, Slot>> = Mutex::new(BTreeMap::new());

/// The display `id` for a stream at this mode, and whether it was there already.
pub(super) fn lease(
    id: &str,
    mode: Timing,
    options: &VirtualOptions,
) -> Result<(DisplayLease, bool)> {
    let slot = lock_unpoisoned(&LEASES)
        .entry(id.to_owned())
        .or_default()
        .clone();
    let mut slot = lock_unpoisoned(&slot);
    if let Some(display) = slot.upgrade() {
        let mut shared = lock_unpoisoned(&display);
        ensure!(!shared.resizing, "the virtual display is changing size");
        if !options.joins {
            let now = shared.modes();
            ensure!(
                (now.0, now.1) == (mode.0, mode.1),
                "another stream uses this virtual display at {}x{}",
                now.0,
                now.1
            );
            // A faster refresh serves the streams on it too.
            if mode.2 > now.2
                && let Err(error) = shared.retime(mode)
            {
                tracing::warn!(error = %format!("{error:#}"), "the shared virtual display keeps its refresh");
            }
        }
        drop(shared);
        return Ok((display, true));
    }
    let made = VirtualDisplay::create_options(id, mode.0, mode.1, mode.2, options.clone())?;
    let display = Arc::new(Mutex::new(made));
    *slot = Arc::downgrade(&display);
    Ok((display, false))
}
/// The mode the live display `id` runs at, for a stream that joins it.
pub fn joinable_mode(id: &str) -> Option<Timing> {
    let slot = lock_unpoisoned(&LEASES).get(id)?.clone();
    let display = lock_unpoisoned(&slot).upgrade()?;
    let mode = lock_unpoisoned(&display).modes();
    Some(mode)
}

#[test]
fn the_driver_gets_the_cursor_request_before_lighting_the_display() {
    use driver::{Features, Properties};
    let make = |features| {
        config(
            [1; 16],
            (1920, 1080, 60_000),
            &VirtualOptions::default(),
            features,
        )
        .properties
    };
    assert_eq!(make(Features::empty()), Properties::empty());
    assert_eq!(make(Features::HDR), Properties::HDR);
    assert_eq!(make(Features::CURSOR), Properties::CURSOR);
    assert_eq!(
        make(Features::CURSOR | Features::HDR | Features::COLOR),
        Properties::CURSOR | Properties::HDR
    );
}

#[test]
fn an_older_kwin_has_one_rate_unless_the_driver_is_there() {
    assert_eq!(only_refresh(true, false, || false), Some(60_000));
    assert_eq!(only_refresh(true, false, || true), None);
    assert_eq!(only_refresh(true, true, || false), None);
    assert_eq!(only_refresh(false, false, || false), None);
    let asked = (2560, 1440, 120_000);
    assert_eq!(kwin_shows(asked, false), (2560, 1440, 60_000));
    assert_eq!(kwin_shows(asked, true), asked);
}
#[test]
fn a_rounded_rate_is_the_same_and_the_nearest_other_one_is_not() {
    let mode = |rate| (640, 480, rate);
    assert!(same(mode(60_000), mode(59_986)));
    for (asked, other) in [(24_000, 23_980), (60_000, 59_940), (120_000, 60_000)] {
        assert!(!same(mode(asked), mode(other)));
    }
    assert!(!same(mode(60_000), (800, 600, 60_000)));
}

#[test]
fn the_right_size_does_not_confirm_a_new_refresh_rate() {
    let desired = (1920, 1080, 480_000);
    let updates = [(1920, 1080, 60_000), (1920, 1080, 479_995)];
    assert_eq!(
        updates
            .into_iter()
            .find(|&shown| visible(desired, shown, false)),
        Some(updates[1])
    );
    for (asked, shown) in [(120_000, 119_880), (144_000, 143_860), (60_000, 59_930)] {
        assert!(visible((1920, 1080, asked), (1920, 1080, shown), true));
        assert!(!visible((1920, 1080, asked), (1920, 1080, shown), false));
        assert!(!visible(
            (1920, 1080, asked),
            (1920, 1080, asked - 1000),
            true
        ));
    }
    assert!(visible(desired, (1920, 1080, 0), false));
    assert!(!visible(desired, (1280, 720, 0), true));
}

#[test]
fn plasma_virtual_outputs_take_the_requested_or_cvt_rounded_deck_rate() {
    // Plasma 6.6 keeps 90000 mHz. 6.7 uses libxcvt_gen_mode_info
    // and OutputModeline::custom's integer mHz from the pixel clock.
    for (height, clock_khz, vtotal, reported) in
        [(720, 97_250_u64, 752, 89_807), (800, 108_000, 835, 89_820)]
    {
        assert_eq!(
            (clock_khz * 1_000_000 / 1440 + vtotal / 2) / vtotal,
            u64::from(reported)
        );
        let wanted = (1280, height, 90_000);
        assert!(visible(wanted, wanted, true));
        assert!(visible(wanted, (1280, height, reported), true));
        assert!(!visible(wanted, (1280, height, 89_000), true));
        assert!(!visible(wanted, (1280, height, reported), false));
    }
}
