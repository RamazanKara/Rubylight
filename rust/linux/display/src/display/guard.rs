//! A stream's hold on its display: a virtual one it keeps on, or a physical one whose settings
//! it changes and gives back.
use super::{
    Monitor, Timing, Topology, VirtualOptions,
    modes::{self, set_timing},
    node_of, timing_matches, timing_matches_exact,
    virtual_display::{self, DisplayLease},
};
use crate::lock_unpoisoned;
use anyhow::{Context, Result};
use butterpollo_media_policy::{
    display_policy::{NOMINAL_RATE_TOLERANCE_MHZ, rotation_code, rotation_degrees},
    framegen::Rate,
    topology::Node,
};
use rubylight_linux_desktop::{self as desktop, Change, Head};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// The driver's view of a virtual display while a stream waits for its first frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayStatus {
    /// The compositor renders to it.
    pub swap_chain: bool,
    /// The host takes frames from the driver itself.
    pub ring: bool,
    pub frames_acquired: u64,
    pub frames_pushed: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayDiagnostics {
    pub status: DisplayStatus,
    pub ccd_active: Option<bool>,
}
/// A physical display streams changed: what it was, and what they made of it.
struct Changed {
    users: usize,
    before: Head,
    /// Every change asked for, also one the desktop refused or did not answer in time: it may
    /// have made it all the same.
    asked: Vec<Change>,
}
impl Changed {
    fn change(&mut self, change: Change, apply: impl FnOnce(&Change) -> Result<()>) -> Result<()> {
        let result = apply(&change);
        if result.is_ok() {
            // It shows this from here on. An older one found on it later is the user's.
            for older in &mut self.asked {
                older.mode = older.mode.filter(|_| change.mode.is_none());
                older.transform = older.transform.filter(|_| change.transform.is_none());
                older.scale = older.scale.filter(|_| change.scale.is_none());
                older.hdr = older.hdr.filter(|_| change.hdr.is_none());
            }
        }
        if !self.asked.contains(&change) {
            self.asked.push(change);
        }
        result
    }
    /// What undoes the changes the display shows now; what the user changed since stays.
    fn undo(&self, now: &Head) -> Change {
        let before = &self.before;
        let shown = |is: &dyn Fn(&Change) -> bool| self.asked.iter().any(is);
        let mode = shown(&|asked| {
            let mode = asked.mode;
            mode.is_some()
                && Change {
                    mode,
                    ..Default::default()
                }
                .met_by(now)
        });
        let transform = shown(&|asked| asked.transform == Some(now.transform));
        let scale = shown(&|asked| {
            asked
                .scale
                .is_some_and(|scale| (scale - now.scale).abs() < 0.005)
        });
        let hdr = shown(&|asked| asked.hdr.is_some() && asked.hdr == now.hdr);
        Change {
            mode: before.mode.filter(|_| mode),
            transform: transform.then_some(before.transform),
            scale: scale.then_some(before.scale),
            hdr: before.hdr.filter(|_| hdr),
            ..Change::of(&before.name)
        }
    }
}
static PHYSICAL: Mutex<BTreeMap<String, Changed>> = Mutex::new(BTreeMap::new());
/// Displays held now, by device id.
static HELD: Mutex<Vec<String>> = Mutex::new(vec![]);

pub struct Guard {
    pub output: String,
    pub(super) virtual_display: Option<DisplayLease>,
    attached_existing: bool,
    identity: String,
    generation: u64,
    hdr: Option<bool>,
    /// A virtual display's HDR state before this stream changed it.
    hdr_before: Option<bool>,
    /// The mode this guard's own virtual display goes back to.
    pub(super) mode: Arc<Mutex<Timing>>,
}
/// Active virtual monitor, expected timing, and expected HDR state.
pub type VirtualWarmState<'a> = (&'a Monitor, Timing, Option<bool>);

pub(super) fn choose(monitors: &[Monitor], output: &str) -> Option<Monitor> {
    let output = rubylight_linux_desktop::game_mode::display(output);
    if output.is_empty() {
        let primary = monitors.iter().find(|monitor| monitor.primary);
        return primary.or(monitors.first()).cloned();
    }
    monitors.iter().find(|m| m.matches(output)).cloned()
}
/// The modes a display lists, at the size it shows them: turned upright, the other way round.
fn listed(head: &Head) -> impl Iterator<Item = ((u32, u32), u32)> {
    let turned = head.transform & 1 == 1;
    head.modes.iter().map(move |mode| {
        let size = (mode.width, mode.height);
        (
            if turned { (size.1, size.0) } else { size },
            mode.refresh_mhz,
        )
    })
}
/// The size a stream gets: the one it asks for, where the display lists it.
fn stream_size(head: &Head, size: Option<(u32, u32)>, current: Timing) -> (u32, u32) {
    size.filter(|size| listed(head).any(|mode| mode.0 == *size))
        .unwrap_or((current.0, current.1))
}
/// The highest rate at that size.
pub(super) fn highest(head: &Head, size: Option<(u32, u32)>, current: Timing) -> u32 {
    let size = stream_size(head, size, current);
    let rates = listed(head).filter(|mode| mode.0 == size);
    rates.map(|mode| mode.1).max().unwrap_or(current.2)
}
/// The mode a stream gets, always one the display lists: the size and the refresh rate it asks
/// for, each where the display has it. Otherwise the display keeps its own, or takes the highest
/// rate the size has. (`physical_mode` compares with the whole hertz that Windows lists.)
fn stream_mode(
    head: &Head,
    size: Option<(u32, u32)>,
    refresh: Option<u32>,
    current: Timing,
) -> Timing {
    let size = stream_size(head, size, current);
    let near = |wanted: u32| {
        listed(head)
            .filter(|mode| mode.0 == size)
            .map(|mode| mode.1)
            .filter(|rate| rate.abs_diff(wanted) <= NOMINAL_RATE_TOLERANCE_MHZ)
            .min_by_key(|rate| rate.abs_diff(wanted))
    };
    let rate = refresh.and_then(near).unwrap_or_else(|| {
        if size == (current.0, current.1) {
            current.2
        } else {
            near(current.2).unwrap_or_else(|| highest(head, Some(size), current))
        }
    });
    (size.0, size.1, rate)
}
impl Guard {
    #[allow(clippy::too_many_arguments)] // Native display lease parameters.
    pub fn new_virtual_options(
        output: &str,
        virtual_mode: bool,
        stable_id: &str,
        width: u32,
        height: u32,
        rate: Rate,
        hdr: Option<bool>,
        physical_resolution: Option<(u32, u32)>,
        physical_refresh: Option<Rate>,
        options: &VirtualOptions,
    ) -> Result<Self> {
        let guard = if virtual_mode {
            Self::virtual_guard(stable_id, (width, height, rate.0), hdr, options)?
        } else {
            Self::physical_guard(output, physical_resolution, physical_refresh, hdr)?
        };
        lock_unpoisoned(&HELD).push(guard.identity.clone());
        Ok(guard)
    }
    fn virtual_guard(
        id: &str,
        mode: Timing,
        hdr: Option<bool>,
        options: &VirtualOptions,
    ) -> Result<Self> {
        let (lease, attached_existing) = virtual_display::lease(id, mode, options)?;
        let (monitor, generation, mode) = {
            let display = lock_unpoisoned(&lease);
            let monitor = display
                .monitor()?
                .context("the virtual display is not on")?;
            (monitor, display.generation, display.modes())
        };
        if !attached_existing
            && let Some(hdr) = hdr.filter(|hdr| *hdr != monitor.hdr_enabled)
            && let Err(error) = modes::set_hdr(&monitor, hdr)
        {
            tracing::warn!(output = %monitor.display_name, error = %format!("{error:#}"), "the virtual display stays SDR");
        }
        Ok(Self {
            output: monitor.display_name.clone(),
            virtual_display: Some(lease),
            attached_existing,
            identity: monitor.device_id,
            generation,
            hdr,
            hdr_before: None,
            mode: Arc::new(Mutex::new(mode)),
        })
    }
    fn physical_guard(
        output: &str,
        resolution: Option<(u32, u32)>,
        refresh: Option<Rate>,
        hdr: Option<bool>,
    ) -> Result<Self> {
        let monitors = super::monitors()?;
        let monitor = choose(&monitors, output).with_context(|| {
            if output.is_empty() {
                "no display is on".to_owned()
            } else {
                format!("the display {output} is not on")
            }
        })?;
        let current = modes::of(&monitor.head).context("the display has no mode")?;
        let current = (
            current.dmPelsWidth,
            current.dmPelsHeight,
            current.refresh_mhz,
        );
        let guard = Self {
            output: monitor.display_name.clone(),
            virtual_display: None,
            attached_existing: false,
            identity: monitor.device_id.clone(),
            generation: 0,
            hdr,
            hdr_before: None,
            mode: Arc::new(Mutex::new(current)),
        };
        let first = {
            let mut changed = lock_unpoisoned(&PHYSICAL);
            let entry = changed
                .entry(guard.output.clone())
                .or_insert_with(|| Changed {
                    users: 0,
                    before: monitor.head.clone(),
                    asked: vec![],
                });
            entry.users += 1;
            entry.users == 1
        };
        // A display another stream is on keeps the settings that one gave it.
        if first {
            if resolution.is_some() || refresh.is_some() {
                let refresh = refresh.map(|rate| rate.0);
                let wanted = stream_mode(&monitor.head, resolution, refresh, current);
                let listed = resolution.is_none_or(|size| size == (wanted.0, wanted.1))
                    && refresh
                        .is_none_or(|rate| rate.abs_diff(wanted.2) <= NOMINAL_RATE_TOLERANCE_MHZ);
                if !listed {
                    tracing::info!(output = %guard.output, ?resolution, ?refresh, mode = ?wanted, "the display doesn't list the mode the stream asks for; it shows this one");
                }
                if !timing_matches_exact(wanted, current) {
                    let changed = guard.change(|change, monitor| {
                        let (width, height) = if monitor.head.transform & 1 == 1 {
                            (wanted.1, wanted.0)
                        } else {
                            (wanted.0, wanted.1)
                        };
                        change.mode = Some(desktop::Mode {
                            width,
                            height,
                            refresh_mhz: wanted.2,
                        });
                    });
                    if let Err(error) = changed {
                        tracing::warn!(output = %guard.output, mode = ?wanted, error = %format!("{error:#}"), "the display keeps its mode");
                    }
                }
            }
            if let Some(hdr) = hdr.filter(|hdr| *hdr != monitor.hdr_enabled) {
                if monitor.hdr_supported {
                    guard.change(|change, _| change.hdr = Some(hdr))?;
                } else {
                    tracing::warn!(output = %guard.output, "this desktop offers no HDR for the display");
                }
            }
        }
        Ok(guard)
    }
    /// Changes the physical display, recording what it was so that it comes back, after a crash
    /// too.
    fn change(&self, edit: impl FnOnce(&mut Change, &Monitor)) -> Result<()> {
        let monitor = modes::find(&self.output)?;
        let mut all = lock_unpoisoned(&PHYSICAL);
        let entry = all
            .get_mut(&self.output)
            .context("the display is not held")?;
        crate::display_recovery::display_changing(&self.identity, &entry.before)?;
        let mut change = Change::of(&self.output);
        edit(&mut change, &monitor);
        entry.change(change, |change| {
            desktop::apply(std::slice::from_ref(change))
        })
    }
    /// Give this running stream's display another HDR state (`requested`, or without one what it
    /// had before the stream) when the stream is its sole user; teardown, or recovery after a
    /// crash, puts the user's back. False when it keeps another state.
    pub fn switch_hdr(&mut self, requested: Option<bool>) -> Result<bool> {
        if self.hdr == requested {
            return Ok(true);
        }
        let monitor = modes::find(&self.output)?;
        let original = lock_unpoisoned(&PHYSICAL)
            .get(&self.output)
            .and_then(|entry| entry.before.hdr)
            .or(self.hdr_before);
        let alone = self
            .virtual_display
            .as_ref()
            .is_some_and(|lease| std::sync::Arc::strong_count(lease) == 1);
        if let Some(hdr) = requested
            .or(original)
            .filter(|hdr| *hdr != monitor.hdr_enabled)
        {
            if !monitor.hdr_supported {
                tracing::warn!(output = %self.output, "this desktop offers no HDR for the display");
                return Ok(false);
            }
            if self.sole_user() {
                self.change(|change, _| change.hdr = Some(hdr))?;
            } else if alone {
                modes::set_hdr(&monitor, hdr)?;
                self.hdr_before.get_or_insert(monitor.hdr_enabled);
            } else {
                tracing::warn!(output = %self.output, "another stream uses the display; it keeps its HDR state");
                return Ok(false);
            }
        }
        // A display that is switched on again later gets this state back.
        self.hdr = requested;
        Ok(true)
    }
    fn sole_user(&self) -> bool {
        self.virtual_display.is_none()
            && lock_unpoisoned(&PHYSICAL)
                .get(&self.output)
                .is_some_and(|entry| entry.users == 1)
    }
    /// Turn this stream's physical display to `degrees` clockwise when the stream is its sole
    /// user; teardown, or recovery after a crash, turns it back.
    pub fn rotate(&mut self, degrees: u16) -> Result<()> {
        let turn = rotation_code(degrees).context("unknown display rotation")? - 1;
        if self.sole_user() {
            self.change(|change, _| change.transform = Some(turn))?;
        }
        Ok(())
    }
    /// Give this stream's physical display a scale (0 leaves it) when the stream is its sole
    /// user.
    pub fn scale(&mut self, configured: i64) -> Result<()> {
        if configured == 0 || !self.sole_user() {
            return Ok(());
        }
        let mode = modes::mode(&self.output)?;
        let percent = modes::scale_percent(configured, mode.dmPelsWidth, mode.dmPelsHeight)?;
        self.change(|change, _| change.scale = Some(f64::from(percent) / 100.))
    }
    /// Set the stream's mode on an owned virtual display again, after a step that may have
    /// given it another, such as a layout.
    pub fn apply_stream_mode(&self, stage: &str) {
        let Some(lease) = self
            .virtual_display
            .as_ref()
            .filter(|_| !self.attached_existing)
        else {
            return;
        };
        let mode = *lock_unpoisoned(&self.mode);
        let display = lock_unpoisoned(lease);
        let result = match display.monitor() {
            Ok(Some(monitor)) => {
                let now = modes::of(&monitor.head);
                let shown = now.is_some_and(|now| {
                    timing_matches(mode, (now.dmPelsWidth, now.dmPelsHeight, now.refresh_mhz))
                });
                if shown {
                    Ok(())
                } else {
                    set_timing(&monitor, mode)
                }
            }
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::warn!(output = %self.output, stage, error = %format!("{error:#}"), "the virtual display did not take its mode");
        }
    }
    pub fn is_virtual(&self) -> bool {
        self.virtual_display.is_some()
    }
    fn set_rate(&self, rate: Rate, lower: bool) -> Option<u32> {
        let lease = self.virtual_display.as_ref()?;
        // The registry holds a weak one, so every strong count is a stream's.
        let shared = std::sync::Arc::strong_count(lease) > 1;
        let mut display = lock_unpoisoned(lease);
        let now = display.modes();
        if rate.0 <= now.2 && (shared || !lower) || rate.0 == now.2 {
            return Some(now.2);
        }
        match display.retime((now.0, now.1, rate.0)) {
            Ok(()) => {
                *lock_unpoisoned(&self.mode) = (now.0, now.1, rate.0);
                Some(rate.0)
            }
            Err(error) => {
                tracing::warn!(output = %self.output, refresh_mhz = rate.0, error = %format!("{error:#}"), "the virtual display keeps its refresh");
                None
            }
        }
    }
    /// Raise this guard's own virtual display to at least `rate` in place; the refresh it has
    /// now, in millihertz.
    pub fn raise_virtual_rate(&self, rate: Rate) -> Option<u32> {
        self.set_rate(rate, false)
    }
    /// Retime an exclusively owned virtual display in place, downwards too.
    pub fn retime_virtual_rate(&self, rate: Rate) -> Option<u32> {
        self.set_rate(rate, true)
    }
    pub fn virtual_current_mode(&self) -> Option<Timing> {
        let lease = self.virtual_display.as_ref()?;
        Some(lock_unpoisoned(lease).modes())
    }
    /// Give this guard's own virtual display another size at the stream's refresh in place.
    pub fn reshape_virtual(&self, width: u32, height: u32) -> Result<()> {
        let lease = self
            .virtual_display
            .as_ref()
            .context("this stream has no virtual display")?;
        anyhow::ensure!(
            std::sync::Arc::strong_count(lease) == 1,
            "another stream uses this virtual display"
        );
        let mut display = lock_unpoisoned(lease);
        let mode = (width, height, display.modes().2);
        display.retime(mode)?;
        *lock_unpoisoned(&self.mode) = mode;
        Ok(())
    }
    pub fn attached_existing(&self) -> bool {
        self.attached_existing
    }
    pub fn virtual_current_size(&self) -> Option<(u32, u32)> {
        self.virtual_current_mode().map(|mode| (mode.0, mode.1))
    }
    /// The resolution this guard sets on its own virtual display; `None` for a shared one or
    /// one that shows another.
    pub fn virtual_size(&self) -> Option<(u32, u32)> {
        let lease = self.virtual_display.as_ref()?;
        if self.attached_existing || std::sync::Arc::strong_count(lease) > 1 {
            return None;
        }
        let mode = *lock_unpoisoned(&self.mode);
        let shown = modes::mode(&self.output).ok()?;
        ((shown.dmPelsWidth, shown.dmPelsHeight) == (mode.0, mode.1)).then_some((mode.0, mode.1))
    }
    pub fn adopt_virtual_size(&self, width: u32, height: u32) {
        let mut mode = lock_unpoisoned(&self.mode);
        (mode.0, mode.1) = (width, height);
    }
    /// True when the display was made again: capture and the stream's layout follow it.
    pub fn feed(&mut self) -> Result<bool> {
        let Some(lease) = &self.virtual_display else {
            return Ok(false);
        };
        let (generation, name) = {
            let mut display = lock_unpoisoned(lease);
            display.feed()?;
            (display.generation, display.name.clone())
        };
        if generation == self.generation {
            return Ok(false);
        }
        self.generation = generation;
        self.output = name;
        let monitor = modes::find(&self.output)?;
        let old = std::mem::replace(&mut self.identity, monitor.device_id.clone());
        let mut held = lock_unpoisoned(&HELD);
        if let Some(entry) = held.iter_mut().find(|id| **id == old) {
            entry.clone_from(&self.identity);
        }
        drop(held);
        if let Some(hdr) = self.hdr.filter(|hdr| *hdr != monitor.hdr_enabled) {
            let _ = modes::set_hdr(&monitor, hdr);
        }
        Ok(true)
    }
    pub fn diagnostics(&self, _stage: &str) -> Result<Option<DisplayDiagnostics>> {
        let Some(lease) = &self.virtual_display else {
            return Ok(None);
        };
        let display = lock_unpoisoned(lease);
        let active = display.active().ok();
        Ok(self.status_of(&display).map(|status| DisplayDiagnostics {
            status,
            ccd_active: active,
        }))
    }
    fn status_of(&self, display: &super::VirtualDisplay) -> Option<DisplayStatus> {
        let source = display.driver()?;
        let (state, stats) = (source.state().ok()?, source.stats().ok()?);
        Some(DisplayStatus {
            swap_chain: state.active,
            ring: stats.acquired > 0,
            frames_acquired: stats.commits,
            frames_pushed: stats.frames,
        })
    }
    pub fn monitor_status(&self) -> Option<DisplayStatus> {
        self.status_of(&lock_unpoisoned(self.virtual_display.as_ref()?))
    }
    pub fn drain_display_log(&self) {
        if let Some(lease) = &self.virtual_display {
            lock_unpoisoned(lease).drain_log();
        }
    }
    /// A paused game retains its display for reconnect. The driver's displays last as long as
    /// their owner, so there is nothing to renew.
    pub fn keep_alive(&mut self) -> Result<()> {
        Ok(())
    }
    /// Repair and publish a paused display before its stream resumes.
    pub fn resume(&mut self) -> Result<bool> {
        let made = self.feed()?;
        self.apply_stream_mode("resume");
        Ok(made)
    }
    /// The state a paused virtual display must still have for a resume that changes nothing.
    pub fn virtual_warm_state<'a>(&self, monitors: &'a [Monitor]) -> Option<VirtualWarmState<'a>> {
        let lease = self.virtual_display.as_ref()?;
        if lock_unpoisoned(lease).generation != self.generation {
            return None;
        }
        let monitor = monitors.iter().find(|m| m.display_name == self.output)?;
        Some((monitor, *lock_unpoisoned(&self.mode), self.hdr))
    }
    pub fn renew_virtual(&mut self) -> Result<()> {
        self.keep_alive()
    }
    pub(super) fn owns(&self, monitor: &Monitor) -> bool {
        self.is_virtual() && self.output == monitor.display_name
    }
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        {
            let mut held = lock_unpoisoned(&HELD);
            if let Some(at) = held.iter().position(|id| *id == self.identity) {
                held.swap_remove(at);
            }
        }
        if self.virtual_display.is_some() {
            return;
        }
        let entry = {
            let mut all = lock_unpoisoned(&PHYSICAL);
            let Some(entry) = all.get_mut(&self.output) else {
                return;
            };
            entry.users -= 1;
            if entry.users > 0 {
                return;
            }
            all.remove(&self.output)
        };
        let Some(entry) = entry else {
            return;
        };
        if let Err(error) = give_back(&entry) {
            tracing::warn!(output = %self.output, error = %format!("{error:#}"), "the display's own settings could not be restored; the next start tries again");
        } else if let Err(error) = crate::display_recovery::release(&self.identity) {
            tracing::warn!(error = %format!("{error:#}"), "the display recovery journal could not be cleared");
        }
    }
}
fn give_back(entry: &Changed) -> Result<()> {
    let heads = desktop::heads()?;
    let now = heads
        .iter()
        .find(|head| head.name == entry.before.name)
        .context("the display is not connected")?;
    desktop::apply(&[entry.undo(now)])
}
/// The displays that are on, with those moved for remote monitors in their own places.
pub fn baseline_nodes() -> Result<Vec<Node>> {
    let mut nodes: Vec<_> = super::monitors()?.iter().map(node_of).collect();
    super::topology::own_places(&mut nodes);
    Ok(nodes)
}
/// The displays streams, paused games and remote monitors hold now, by device id.
pub fn leased_displays() -> Vec<String> {
    lock_unpoisoned(&HELD).clone()
}
/// The rotation in degrees and the desktop size of the display a physical stream on `output`
/// gets.
pub fn stream_display_rotation(output: &str) -> Result<(u16, (u32, u32))> {
    let monitors = Topology::query()?.monitors();
    let chosen = choose(&monitors, output).context("display unavailable")?;
    let mode = modes::of(&chosen.head).context("the display has no mode")?;
    Ok((
        rotation_degrees((chosen.head.transform & 3) + 1).context("unknown display rotation")?,
        (mode.dmPelsWidth, mode.dmPelsHeight),
    ))
}

#[test]
fn a_stream_gets_a_mode_the_display_lists() {
    let head = |transform, modes: &[Timing]| Head {
        transform,
        modes: (modes.iter())
            .map(|&(width, height, refresh_mhz)| desktop::Mode {
                width,
                height,
                refresh_mhz,
            })
            .collect(),
        ..Default::default()
    };
    let current = (2560, 1440, 143_998);
    let list = [
        (2560, 1440, 59_951),
        (2560, 1440, 119_998),
        current,
        (1920, 1080, 60_000),
        (1920, 1080, 59_940),
        (1920, 1080, 120_000),
        (1920, 1080, 119_880),
    ];
    let mode = |size, refresh| stream_mode(&head(0, &list), size, Some(refresh), current);
    assert_eq!(mode(None, 60_000), (2560, 1440, 59_951));
    assert_eq!(mode(None, 144_000), current);
    let full_hd = Some((1920, 1080));
    for rate in [59_940, 60_000, 119_880, 120_000] {
        assert_eq!(mode(full_hd, rate), (1920, 1080, rate));
    }
    // It has no 90 Hz and no such size, and its own rate doesn't exist at the smaller one.
    assert_eq!(mode(None, 90_000), current);
    assert_eq!(mode(Some((2560, 1600)), 90_000), current);
    assert_eq!(mode(full_hd, 90_000), (1920, 1080, 120_000));
    let best = |size| highest(&head(0, &list), size, current);
    assert_eq!(best(full_hd), 120_000);
    // A phone's size, which the display doesn't have, leaves it its own size.
    assert_eq!(best(Some((2400, 1080))), 143_998);
    // Turned, it shows its sizes the other way round.
    let upright = (1440, 2560, 143_998);
    let mode = |size, refresh| stream_mode(&head(1, &list), size, Some(refresh), upright);
    assert_eq!(mode(Some((1080, 1920)), 60_000), (1080, 1920, 60_000));
    assert_eq!(mode(full_hd, 60_000), (1440, 2560, 59_951));
    // A display without a list stays as it is, and so does one in a mode of its own.
    let own = (2560, 1440, 60_000);
    let mode = stream_mode(&head(0, &list), None, Some(90_000), own);
    assert_eq!(mode, own);
    assert_eq!(
        stream_mode(&head(0, &[]), full_hd, Some(60_000), current),
        current
    );
}
#[test]
fn a_change_the_desktop_answered_too_late_is_undone() {
    let mode = |refresh_mhz| {
        Some(desktop::Mode {
            width: 2560,
            height: 1440,
            refresh_mhz,
        })
    };
    let before = Head {
        name: "DP-1".into(),
        enabled: true,
        mode: mode(143_998),
        scale: 1.25,
        hdr: Some(false),
        ..Default::default()
    };
    let mut entry = Changed {
        users: 1,
        before: before.clone(),
        asked: vec![],
    };
    let slower = Change {
        mode: mode(59_951),
        ..Change::of("DP-1")
    };
    // The desktop makes the change and its answer is lost.
    let mut now = before.clone();
    let late = entry.change(slower.clone(), |change| {
        now.mode = change.mode;
        anyhow::bail!("KWin did not answer in time")
    });
    assert!(late.is_err());
    let back = Change {
        mode: before.mode,
        ..Change::of("DP-1")
    };
    assert_eq!(entry.undo(&now), back);
    // It refuses the change, or the user has chosen another mode since: both stay.
    assert_eq!(entry.undo(&before), Change::of("DP-1"));
    now.mode = mode(119_998);
    assert_eq!(entry.undo(&now), Change::of("DP-1"));
    // HDR goes on, and the way back to SDR is refused first.
    let hdr = |on| Change {
        hdr: Some(on),
        ..Change::of("DP-1")
    };
    now = Head {
        hdr: Some(true),
        ..before.clone()
    };
    entry.change(hdr(true), |_| Ok(())).unwrap();
    let refused = entry.change(hdr(false), |_| anyhow::bail!("refused"));
    assert!(refused.is_err());
    assert_eq!(entry.undo(&now).hdr, Some(false));
    // Once the stream is back in SDR, HDR is the user's.
    entry.change(hdr(false), |_| Ok(())).unwrap();
    assert_eq!(entry.undo(&now).hdr, None);
}
