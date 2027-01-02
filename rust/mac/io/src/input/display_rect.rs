//! Display rectangle lookup, coordinate mapping, and OS cursor readings on macOS.

use super::*;
use butterpollo_session::input_dispatch::{Picture, Rect, Size};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGError, CGGetActiveDisplayList, CGGetOnlineDisplayList,
    CGMainDisplayID,
};
use std::{
    sync::{OnceLock, mpsc},
    time::{Duration, Instant},
};

/// Only the current request has a receiver. A late reply cannot undo a rename or resize.
pub(super) struct Lookup {
    pub(super) output: String,
    pub(super) started: Instant,
    /// Desktop events starting with an absolute move that needs new bounds.
    positions: Vec<Event>,
    /// `None` once its result has been consumed.
    pub(super) reply: Option<mpsc::Receiver<Result<DisplayGeometry>>>,
}

/// Resolved target display rectangle and whole-desktop bounding box, both in CoreGraphics points.
#[derive(Clone, Copy, Debug)]
pub(super) struct DisplayGeometry {
    pub(super) display: Rect,
    pub(super) screen: Rect,
}

/// One CoreGraphics display entry in global points.
#[derive(Clone, Copy, Debug)]
pub(super) struct OutputInfo {
    pub(super) id: u32,
    pub(super) primary: bool,
    pub(super) rect: Rect,
}

pub(super) type DisplayEnumerator = fn() -> Result<Vec<OutputInfo>>;

/// How often a display's rectangle is re-read, and a missing display retried.
pub(super) const RECT_INTERVAL: Duration = Duration::from_millis(500);
/// How long a first click may be saved while fresh bounds arrive.
pub(super) const FIRST_POSITION_WAIT: Duration = Duration::from_millis(100);
/// How often absolute input ignored for a missing display is reported.
const MISSING_DISPLAY_WARNING: Duration = Duration::from_secs(10);
/// Window capture prefix (`capture::WindowTarget`), unsupported on macOS.
const WINDOW_PREFIX: &str = "window:";
const WAITING: &str = "waiting";

#[derive(Clone, Copy)]
pub struct RectHooks<R = Rect> {
    pub window_rect: fn(&str) -> Option<R>,
    pub display_name_for_id: fn(&str) -> Option<String>,
}

static DISPLAY_NAME_FOR_ID: OnceLock<fn(&str) -> Option<String>> = OnceLock::new();

pub fn set_rect_hooks<R>(hooks: RectHooks<R>) {
    let _ = DISPLAY_NAME_FOR_ID.set(hooks.display_name_for_id);
}

/// Where capture last saw the desktop's cursor, in CoreGraphics logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorAt {
    pub showing: bool,
    pub x: f64,
    pub y: f64,
}

static CURSOR: OnceLock<fn(&str) -> Option<CursorAt>> = OnceLock::new();

pub fn set_cursor_source(source: fn(&str) -> Option<CursorAt>) {
    let _ = CURSOR.set(source);
}

pub(super) fn cursor_at(output: &str) -> Option<CursorAt> {
    CURSOR.get().and_then(|source| source(output))
}

/// The desktop cursor as fractions of the stream, for a client that follows it (automatic mouse
/// mode, `butterpollo_input_policy::client_cursor::OsCursor`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OsCursorReading {
    /// The compositor visibly shows a cursor.
    pub showing: bool,
    /// Its hotspot as fractions of the whole stream, bars included; `None` off the streamed display.
    pub position: Option<(f64, f64)>,
    /// Confined hotspot range, if any (`None` on macOS).
    pub clip: Option<[(f64, f64); 2]>,
}

fn cg_display_ids(online: bool) -> Result<Vec<CGDirectDisplayID>> {
    let mut count = 0u32;
    // SAFETY: passing a null buffer queries the display count into `count`.
    let err = unsafe {
        if online {
            CGGetOnlineDisplayList(0, std::ptr::null_mut(), &mut count)
        } else {
            CGGetActiveDisplayList(0, std::ptr::null_mut(), &mut count)
        }
    };
    if err != CGError::Success {
        bail!(
            "CoreGraphics display count query failed with error {}",
            err.0
        );
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let capacity = count.saturating_add(4);
    let mut ids = vec![0u32; capacity as usize];
    let mut actual = 0u32;
    // SAFETY: `ids` has `capacity` writable elements and `actual` is a live out-pointer.
    let err = unsafe {
        if online {
            CGGetOnlineDisplayList(capacity, ids.as_mut_ptr(), &mut actual)
        } else {
            CGGetActiveDisplayList(capacity, ids.as_mut_ptr(), &mut actual)
        }
    };
    if err != CGError::Success {
        bail!(
            "CoreGraphics display list query failed with error {}",
            err.0
        );
    }
    ids.truncate(actual as usize);
    Ok(ids)
}

/// Enumerates live CoreGraphics displays and their bounds in logical points.
pub(super) fn live_outputs() -> Result<Vec<OutputInfo>> {
    let mut ids = cg_display_ids(false)?;
    if ids.is_empty() {
        ids = cg_display_ids(true)?;
    }
    let main_id = CGMainDisplayID();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let bounds = CGDisplayBounds(id);
        let left = bounds.origin.x.round() as i32;
        let top = bounds.origin.y.round() as i32;
        let width = bounds.size.width.round().max(0.0) as i32;
        let height = bounds.size.height.round().max(0.0) as i32;
        out.push(OutputInfo {
            id,
            primary: id == main_id,
            rect: Rect {
                left,
                top,
                right: left.saturating_add(width),
                bottom: top.saturating_add(height),
            },
        });
    }
    Ok(out)
}

/// Bounding rectangle covering every listed display.
pub(super) fn virtual_screen_of(outputs: &[OutputInfo]) -> Rect {
    let Some(first) = outputs.first() else {
        return Rect::default();
    };
    outputs.iter().skip(1).fold(first.rect, |acc, item| Rect {
        left: acc.left.min(item.rect.left),
        top: acc.top.min(item.rect.top),
        right: acc.right.max(item.rect.right),
        bottom: acc.bottom.max(item.rect.bottom),
    })
}

/// Parses a macOS display id from `"display-<id>"`, `"cg:<id>"`, or a bare numeric id.
pub(super) fn parse_display_id(name: &str) -> Option<u32> {
    let trimmed = name.trim();
    if let Some(rest) = trimmed
        .strip_prefix("display-")
        .or_else(|| trimmed.strip_prefix("DISPLAY-"))
        .or_else(|| trimmed.strip_prefix("cg:"))
        .or_else(|| trimmed.strip_prefix("CG:"))
    {
        return rest.parse::<u32>().ok();
    }
    trimmed.parse::<u32>().ok()
}

/// Resolves `output` against `enumerate()`, returning both the display's rectangle and the
/// virtual screen bounding box in CoreGraphics points.
pub(super) fn resolve_output_geometry(
    output: &str,
    enumerate: DisplayEnumerator,
) -> Result<DisplayGeometry> {
    if output == WAITING || output.starts_with(WINDOW_PREFIX) {
        bail!("window capture input target isn't available on macOS yet");
    }
    let outputs = enumerate()?;
    anyhow::ensure!(!outputs.is_empty(), "no macOS displays are available");
    let screen = virtual_screen_of(&outputs);
    if output.is_empty() {
        let picked = outputs
            .iter()
            .find(|o| o.primary)
            .or_else(|| outputs.first())
            .expect("non-empty checked above");
        return Ok(DisplayGeometry {
            display: picked.rect,
            screen,
        });
    }
    let resolved = DISPLAY_NAME_FOR_ID
        .get()
        .and_then(|hook| hook(output))
        .unwrap_or_else(|| output.to_owned());
    let wanted_id = parse_display_id(&resolved).or_else(|| parse_display_id(output));
    let picked = wanted_id
        .and_then(|id| outputs.iter().find(|o| o.id == id))
        .ok_or_else(|| anyhow::anyhow!("input display {output:?} not found"))?;
    Ok(DisplayGeometry {
        display: picked.rect,
        screen,
    })
}

impl Injector {
    /// Sets the encoded stream dimensions so absolute input skips letterbox bars.
    pub fn set_stream_size(&mut self, width: u32, height: u32) {
        let next = (width > 0 && height > 0).then_some((width, height));
        if self.stream == next {
            return;
        }
        self.stream = next;
        if let Some(worker) = &self.desktop {
            worker.update_state(|state| state.stream_size = Some((width, height)));
        }
    }

    /// Where the display's picture sits in the stream when aspect ratios differ.
    pub(super) fn picture(&self) -> Option<(Size, Picture)> {
        self.rect?.picture(self.stream)
    }

    pub(super) fn click_at(&self) -> Option<[i32; 2]> {
        if self.resizing || self.input.has_errors() {
            return None;
        }
        if self.input.absolute {
            return self.absolute_at;
        }
        let (_, (x, y)) = self.current_cursor_reading()?;
        Some([x.floor() as i32, y.floor() as i32])
    }

    fn current_cursor_reading(&self) -> Option<(bool, (f64, f64))> {
        if let Some(at) = cursor_at(&self.output) {
            return Some((at.showing, (at.x, at.y)));
        }
        self.backend.cursor_reading()
    }

    /// The host cursor as fractions of the whole stream, bars included, or `None` when off the
    /// streamed display or before its rectangle is known.
    pub fn pointer_in_stream(&mut self) -> Option<(f32, f32)> {
        self.settle_lookup();
        let rect = self.rect?;
        let (_, (x, y)) = self.current_cursor_reading()?;
        rect.cursor([x.floor() as i32, y.floor() as i32], self.picture())
    }

    /// The OS cursor visibility and position as fractions of the stream.
    pub fn os_cursor(&mut self) -> Option<OsCursorReading> {
        if self.resizing {
            return None;
        }
        self.settle_lookup();
        let rect = self.rect?;
        let (showing, (x, y)) = self.current_cursor_reading()?;
        Some(OsCursorReading {
            showing,
            position: rect
                .cursor([x.floor() as i32, y.floor() as i32], self.picture())
                .map(|(fx, fy)| (f64::from(fx), f64::from(fy))),
            clip: None,
        })
    }

    /// Whether the cursor is off the stream's display; `None` while that cannot be told, or
    /// while somebody at the Mac uses it.
    pub fn pointer_elsewhere(&mut self) -> Option<bool> {
        let elsewhere = self.os_cursor()?.position.is_none();
        (!elsewhere || !self.backend.person_at_the_mac()).then_some(elsewhere)
    }

    /// Maps absolute input and relative clamping onto `output` from now on: the stream's display
    /// may be created, recreated, or switched while streaming.
    pub fn set_output(&mut self, output: &str) {
        if output.is_empty() {
            return;
        }
        if let Some(worker) = &mut self.desktop
            && !worker.output.eq_ignore_ascii_case(output)
        {
            output.clone_into(&mut worker.output);
            let owned = output.to_owned();
            worker.update_state(|state| state.output = Some(owned));
        }
        if self
            .lookup
            .as_ref()
            .is_some_and(|lookup| !lookup.output.eq_ignore_ascii_case(output))
        {
            self.finish_unmapped();
            self.lookup = None;
        }
        self.settle_lookup();
        let renamed = !output.eq_ignore_ascii_case(&self.output);
        if self.rect.is_none() {
            if renamed || self.rect_read.elapsed() >= RECT_INTERVAL {
                output.clone_into(&mut self.output);
                self.resolve_rect();
            }
            return;
        }
        if renamed
            && self.lookup.as_ref().is_none_or(|lookup| {
                !lookup.output.eq_ignore_ascii_case(output)
                    || lookup.started.elapsed() >= RECT_INTERVAL
            })
        {
            self.look_up(output);
        }
    }

    /// Suspends absolute positioning while the display changes modes: releases mouse buttons and
    /// drops positioned events until `hold` clears, then refreshes the display bounds.
    pub fn hold_positions(&mut self, hold: bool) {
        if hold == self.resizing {
            return;
        }
        self.resizing = hold;
        if let Some(worker) = &self.desktop {
            worker.update_state(|state| {
                if hold {
                    state.release_mouse_on_hold = true;
                }
                state.hold_positions = Some(hold);
            });
        }
        if hold {
            if self.desktop.is_none() {
                self.release_mouse();
            }
            self.absolute_at = None;
            return;
        }
        // A pending query may still refer to the pre-resize coordinates.
        let output = self
            .lookup
            .take()
            .filter(|l| l.reply.is_some())
            .map_or_else(|| self.output.clone(), |l| l.output);
        self.rect = None;
        self.absolute_at = None;
        self.output = output;
        self.resolve_rect();
    }

    pub(super) fn resolve_rect(&mut self) {
        self.rect_read = Instant::now();
        let output = self.output.clone();
        self.look_up(&output);
    }

    pub(super) fn refresh_rect(&mut self) {
        if self.resizing {
            return;
        }
        self.settle_lookup();
        if self.rect_read.elapsed() >= RECT_INTERVAL {
            self.resolve_rect();
        }
    }

    fn look_up(&mut self, output: &str) {
        if self.lookup.as_ref().is_some_and(|lookup| {
            lookup.reply.is_some() && lookup.output.eq_ignore_ascii_case(output)
        }) {
            return;
        }
        let name = output.to_owned();
        let enumerate = self.enumerate;
        let (send, reply) = mpsc::channel();
        // Dispatch reuses its worker pool for periodic refreshes.
        self.display_queue.exec_async(move || {
            let _ = send.send(resolve_output_geometry(&name, enumerate));
        });
        self.lookup = Some(Lookup {
            output: output.to_owned(),
            started: Instant::now(),
            reply: Some(reply),
            positions: Vec::new(),
        });
    }

    /// Finish key releases before discarding a stale mouse mapping.
    pub(super) fn finish_unmapped(&mut self) {
        if let Some(lookup) = &mut self.lookup {
            let positions = std::mem::take(&mut lookup.positions);
            self.flush_positions(&positions);
        }
    }

    pub(super) fn discard_positions(&mut self) {
        if let Some(lookup) = &mut self.lookup {
            lookup.positions.clear();
        }
    }

    /// Relative input needs no bounds. Once an absolute move needs them, preserve
    /// the entire following desktop sequence, including modifiers and releases.
    pub(super) fn apply_positions(&mut self, events: &[Event]) -> Vec<anyhow::Error> {
        self.apply_positions_if_current(events, || true)
            .unwrap_or_default()
    }

    pub(super) fn apply_positions_if_current(
        &mut self,
        events: &[Event],
        current: impl FnOnce() -> bool,
    ) -> Option<Vec<anyhow::Error>> {
        self.settle_lookup();
        if self.rect.is_none()
            && !self.resizing
            && let Some(lookup) = &mut self.lookup
            && lookup.reply.is_some()
            && lookup.started.elapsed() < FIRST_POSITION_WAIT
        {
            if !current() {
                return None;
            }
            let from = if lookup.positions.is_empty() {
                events
                    .iter()
                    .position(|event| matches!(event, Event::Absolute { .. }))
                    .unwrap_or(events.len())
            } else {
                0
            };
            if from < events.len() {
                if lookup.positions.len() + events.len() - from > 128 {
                    // Dispatch in order without a mapping. The shared input policy drops
                    // unpositioned presses but still sends key and button releases.
                    let pending = std::mem::take(&mut lookup.positions);
                    let mut dispatch = Dispatch(self);
                    let mut errors = dispatch.apply_all(&pending);
                    errors.extend(dispatch.apply_all(events));
                    return Some(errors);
                }
                let mut ready = events[..from].to_vec();
                for event in &events[from..] {
                    if butterpollo_session::input_dispatch::is_gamepad_event(event) {
                        ready.push(event.clone());
                    } else {
                        lookup.positions.push(event.clone());
                    }
                }
                return Some(Dispatch(self).apply_all(&ready));
            }
            return Some(Dispatch(self).apply_all(events));
        }
        Dispatch(self).apply_if_current(events, current)
    }

    /// Next wake deadline for the desktop input worker: held-key repeats,
    /// deferred synthetic releases, or a pending first-click display lookup.
    pub(super) fn worker_next_due(&self) -> Option<Instant> {
        let lookup_due = self
            .lookup
            .as_ref()
            .filter(|l| l.reply.is_some() && !l.positions.is_empty())
            .map(|l| {
                (Instant::now() + Duration::from_millis(5)).min(l.started + FIRST_POSITION_WAIT)
            });
        match (self.input.next_due(), lookup_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn settle_lookup(&mut self) {
        let Some(lookup) = &mut self.lookup else {
            return;
        };
        let Some(reply) = &lookup.reply else { return };
        let timely = lookup.started.elapsed() < FIRST_POSITION_WAIT;
        let result = match reply.try_recv() {
            Err(mpsc::TryRecvError::Empty) if timely || lookup.positions.is_empty() => return,
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("display lookup ended")))
            }
            Ok(result) => Some(result),
        };
        let positions = std::mem::take(&mut lookup.positions);
        let output = lookup.output.clone();
        if result.is_some() {
            lookup.reply = None;
        }
        if !timely {
            self.flush_positions(&positions);
        }
        if let Some(result) = result {
            self.found(output, result);
        }
        if timely {
            self.flush_positions(&positions);
        }
    }

    fn flush_positions(&mut self, positions: &[Event]) {
        if positions.is_empty() {
            return;
        }
        for error in Dispatch(self).apply_all(positions) {
            tracing::warn!(%error, "could not send the first input events");
        }
    }

    fn apply_geometry(&mut self, output: String, geom: DisplayGeometry) {
        self.rect = Some(geom.display);
        self.virtual_screen = Some(geom.screen);
        self.absolute_at = None;
        self.output = output;
        self.rect_read = Instant::now();
        self.backend.set_geometry(geom.display, geom.screen);
    }

    fn found(&mut self, output: String, geom: Result<DisplayGeometry>) {
        match geom {
            Ok(geom) => {
                tracing::debug!(output, ?geom, "input display found");
                self.apply_geometry(output, geom);
            }
            Err(error) => tracing::debug!(%error, output, "input display unavailable"),
        }
    }

    /// Called under the shared input lock. Only use previously resolved bounds.
    pub(super) fn display(&mut self) -> Option<Rect> {
        if self.resizing {
            return None;
        }
        if self.rect.is_none()
            && self
                .lookup
                .as_ref()
                .is_some_and(|l| l.reply.is_none() || l.started.elapsed() >= FIRST_POSITION_WAIT)
            && self
                .display_warned
                .is_none_or(|at| at.elapsed() >= MISSING_DISPLAY_WARNING)
        {
            self.display_warned = Some(Instant::now());
            tracing::warn!(
                output = %self.output,
                "input display not found yet; absolute mouse input is ignored"
            );
        }
        self.rect
    }
}
