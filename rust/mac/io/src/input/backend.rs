//! Stateful translation from session `Record`s into macOS `PostedEvent`s.

use super::{
    keymap::{ModifierKey, ModifierState, in_layout, key_extra_flags, mac_keycode},
    sink::{EventSink, MouseMoveKind, PostedEvent},
};
use anyhow::{Context, Result};
use butterpollo_session::input_dispatch::{InputGate, Key, Record, Rect};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Sentinel error returned by [`Backend::inject`] when a non-release record is
/// refused by the per-client delivery gate so `worker.rs` suppresses fake
/// Accessibility warnings while `input_dispatch` still rolls back held state.
pub(crate) const REVOKED_INPUT_ERROR: &str = "input revoked";

/// Maximum number of recently posted pointer coordinates retained so asynchronous
/// WindowServer catch-up never snaps the tracked cursor backwards, while staying
/// short enough that a game warping the cursor back to center resyncs cleanly.
const POSTED_TRAIL_LIMIT: usize = 4;

/// Maximum pointer movement in points between successive clicks to count as a multi-click.
const DOUBLE_CLICK_SLOP: f64 = 5.0;
/// Window during which an unchanged live cursor position is treated as asynchronous WindowServer
/// lag rather than a captured/disassociated cursor.
const CURSOR_LAG_WINDOW: Duration = Duration::from_millis(20);
/// Continuous smooth-scroll pixels per full mouse wheel notch (120 units = 3 lines * 10 px).
pub const PIXELS_PER_NOTCH: i32 = 30;
const VOLUME_UP: u16 = 0;
const VOLUME_DOWN: u16 = 1;
const MUTE: u16 = 7;
/// Discrete lines per full mouse wheel notch when `high_resolution_scrolling` is disabled.
const LINES_PER_NOTCH: i32 = 3;

/// Per-button state remembered from mouse-down through drag and mouse-up.
#[derive(Clone, Copy, Debug)]
struct HeldButton {
    click_state: i64,
    event_number: i64,
}

struct BackendState {
    sink: Box<dyn EventSink>,
    /// Whether `high_resolution_scrolling` emits continuous pixel scroll or discrete lines.
    high_res_scroll: bool,
    double_click_interval: Duration,
    /// Clock hook so tests advance time deterministically without sleeping.
    now: fn() -> Instant,
    /// The streamed display in CoreGraphics points.
    display: Option<Rect>,
    /// The bounding box of every display in CoreGraphics points.
    screen: Option<Rect>,
    /// Tracked pointer position in CoreGraphics points.
    cursor: Option<(f64, f64)>,
    /// Recent pointer positions we posted (and the initial live cursor before them),
    /// oldest first with per-entry timestamps, so WindowServer catching up to an
    /// earlier posted move never overwrites `cursor` backwards while stale entries
    /// expire after [`CURSOR_LAG_WINDOW`].
    posted_trail: VecDeque<((f64, f64), Instant)>,
    /// True after an absolute move that skipped reading the pre-move OS cursor until
    /// WindowServer catches up to `posted_trail` or `CURSOR_LAG_WINDOW` elapses.
    awaiting_absolute_sync: bool,
    /// When the last move was posted, to avoid losing deltas at 1000 Hz while WindowServer catches up.
    last_move_at: Option<Instant>,
    modifiers: ModifierState,
    /// Non-modifier macOS keycodes currently held down, to mark repeated `KeyDown`s as autorepeat.
    held_keys: BTreeSet<u16>,
    held_media: BTreeSet<u16>,
    /// Whether a stream keeps the Mac's own sound off ([`crate::audio_route::keeps_quiet`]).
    quiet: fn() -> bool,
    /// Held Moonlight mouse buttons (1..=5) with their click state and event number.
    held_buttons: BTreeMap<u8, HeldButton>,
    last_click_button: Option<u8>,
    last_click_at: Option<Instant>,
    last_click_pos: Option<(f64, f64)>,
    click_count: i64,
    next_event_number: i64,
    /// Sub-pixel continuous scroll remainders (vertical, horizontal) in 1/120th-pixel units.
    scroll_remainder: [i32; 2],
    /// High UTF-16 surrogates awaiting their low surrogate, tracked separately for down and up.
    surrogate_down: Option<u16>,
    surrogate_up: Option<u16>,
    /// Per-client atomic revocation gate checked before every non-release record.
    gate: InputGate,
    /// Revocation epoch captured when the active batch was queued.
    batch_token: u64,
}

/// Thread-safe native delivery backend owned by [`super::Injector`].
pub(crate) struct Backend {
    state: Mutex<BackendState>,
}

impl Backend {
    pub(crate) fn new(
        sink: Box<dyn EventSink>,
        high_res_scroll: bool,
        double_click_interval: Duration,
        now: fn() -> Instant,
        quiet: fn() -> bool,
    ) -> Self {
        let caps_lock = sink.initial_caps_lock();
        Self {
            state: Mutex::new(BackendState {
                sink,
                high_res_scroll,
                double_click_interval,
                now,
                display: None,
                screen: None,
                cursor: None,
                posted_trail: VecDeque::with_capacity(POSTED_TRAIL_LIMIT),
                awaiting_absolute_sync: false,
                last_move_at: None,
                modifiers: ModifierState::with_caps_lock(caps_lock),
                held_keys: BTreeSet::new(),
                held_media: BTreeSet::new(),
                quiet,
                held_buttons: BTreeMap::new(),
                last_click_button: None,
                last_click_at: None,
                last_click_pos: None,
                click_count: 0,
                next_event_number: 1,
                scroll_remainder: [0; 2],
                surrogate_down: None,
                surrogate_up: None,
                gate: InputGate::new(),
                batch_token: 0,
            }),
        }
    }

    /// Installs the per-client atomic revocation gate checked before every non-release record.
    pub(crate) fn set_gate(&self, gate: InputGate) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.batch_token = gate.snapshot();
        state.gate = gate;
    }

    /// Sets the revocation epoch captured when the current worker batch was queued.
    pub(crate) fn set_batch_token(&self, token: u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.batch_token = token;
    }

    /// Sets the streamed display and the bounding box of every display, in CoreGraphics points.
    pub(crate) fn set_geometry(&self, display: Rect, screen: Rect) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.display = Some(display);
        state.screen = Some(screen);
        state.posted_trail.clear();
        state.awaiting_absolute_sync = false;
        state.last_move_at = None;
    }

    /// Reads the live OS cursor position and visibility from the sink.
    pub(crate) fn cursor_reading(&self) -> Option<(bool, (f64, f64))> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let pos = state.sink.cursor_location()?;
        Some((state.sink.cursor_visible(), pos))
    }

    /// Whether somebody uses the Mac's own mouse or keyboard.
    pub(super) fn person_at_the_mac(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.sink.person_at_the_mac()
    }

    /// Clears transient per-stream accumulators (sub-pixel scroll and partial UTF-16 surrogates).
    pub(crate) fn clear_transient(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.scroll_remainder = [0; 2];
        state.surrogate_down = None;
        state.surrogate_up = None;
    }

    /// Delivers `inputs` in order, returning how many succeeded and the first error if any failed.
    pub(crate) fn inject(&self, inputs: &[Record]) -> (usize, Result<()>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if needs_cursor_sync(inputs)
            && inputs
                .iter()
                .any(|&record| state.gate.allows_record(state.batch_token, record))
        {
            state.sync_cursor_before_batch();
        }
        for (index, &record) in inputs.iter().enumerate() {
            if !state.gate.allows_record(state.batch_token, record) {
                return (index, Err(anyhow::anyhow!(REVOKED_INPUT_ERROR)));
            }
            if let Err(error) = state.deliver(record) {
                return (index, Err(error));
            }
        }
        (inputs.len(), Ok(()))
    }
}

/// Only relative moves and mouse clicks before any absolute move need to check
/// the live OS cursor position; an absolute move sets the position itself.
fn needs_cursor_sync(inputs: &[Record]) -> bool {
    for record in inputs {
        match record {
            Record::Absolute { .. } => return false,
            Record::Relative { .. } | Record::Button { .. } => return true,
            _ => {}
        }
    }
    false
}

impl BackendState {
    fn remember_posted(&mut self, pos: (f64, f64), now: Instant) {
        if let Some((last, at)) = self.posted_trail.back_mut()
            && (last.0 - pos.0).abs() <= 0.5
            && (last.1 - pos.1).abs() <= 0.5
        {
            *at = now;
            return;
        }
        if self.posted_trail.len() == POSTED_TRAIL_LIMIT {
            self.posted_trail.pop_front();
        }
        self.posted_trail.push_back((pos, now));
    }

    fn sync_cursor_before_batch(&mut self) {
        let Some(live) = self.sink.cursor_location() else {
            return;
        };
        let now = (self.now)();
        while self
            .posted_trail
            .front()
            .is_some_and(|&(_, at)| now.saturating_duration_since(at) >= CURSOR_LAG_WINDOW)
        {
            self.posted_trail.pop_front();
        }
        let recent = self
            .last_move_at
            .is_some_and(|at| now.saturating_duration_since(at) < CURSOR_LAG_WINDOW);
        if recent && self.cursor.is_some() {
            if let Some(pos) = self
                .posted_trail
                .iter()
                .position(|&(p, _)| (p.0 - live.0).abs() <= 0.5 && (p.1 - live.1).abs() <= 0.5)
            {
                self.awaiting_absolute_sync = false;
                self.posted_trail.drain(..pos);
                return;
            }
            if self.awaiting_absolute_sync {
                return;
            }
        }
        self.awaiting_absolute_sync = false;
        self.cursor = Some(live);
        self.posted_trail.clear();
        self.posted_trail.push_back((live, now));
    }

    fn current_cursor(&mut self) -> (f64, f64) {
        if let Some(pos) = self.cursor {
            return pos;
        }
        if let Some(live) = self.sink.cursor_location() {
            self.cursor = Some(live);
            self.posted_trail.clear();
            self.posted_trail.push_back((live, (self.now)()));
            return live;
        }
        if let Some(display) = self.display {
            let center = (
                f64::from(display.left) + f64::from((display.right - display.left).max(0)) * 0.5,
                f64::from(display.top) + f64::from((display.bottom - display.top).max(0)) * 0.5,
            );
            self.cursor = Some(center);
            return center;
        }
        (0.0, 0.0)
    }

    fn clamp_to_display(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let Some(display) = self.display else {
            return (x, y);
        };
        if display.right <= display.left || display.bottom <= display.top {
            return (x, y);
        }
        let min_x = f64::from(display.left);
        let max_x = f64::from(display.right - 1);
        let min_y = f64::from(display.top);
        let max_y = f64::from(display.bottom - 1);
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }

    fn active_drag(&self) -> (MouseMoveKind, u32, i64) {
        if let Some(left) = self.held_buttons.get(&1) {
            return (MouseMoveKind::LeftDragged, 0, left.click_state);
        }
        if let Some(right) = self.held_buttons.get(&3) {
            return (MouseMoveKind::RightDragged, 1, right.click_state);
        }
        if let Some((&button, held)) = self.held_buttons.iter().next() {
            return (
                MouseMoveKind::OtherDragged,
                moonlight_to_cg_button(button),
                held.click_state,
            );
        }
        (MouseMoveKind::Moved, 0, 0)
    }

    fn deliver(&mut self, record: Record) -> Result<()> {
        match record {
            Record::Relative { x, y } => self.deliver_relative(x, y),
            Record::Absolute { x, y } => self.deliver_absolute(x, y),
            Record::Button { button, down } => self.deliver_button(button, down),
            Record::Scroll { amount, horizontal } => self.deliver_scroll(amount, horizontal),
            Record::Key {
                code,
                extended,
                down,
            } => self.deliver_key(code, extended, down),
            Record::Unicode { unit, down } => self.deliver_unicode(unit, down),
        }
    }

    fn deliver_relative(&mut self, dx: i32, dy: i32) -> Result<()> {
        let current = self.current_cursor();
        self.move_to(
            (current.0 + f64::from(dx), current.1 + f64::from(dy)),
            (dx, dy),
        )
    }

    fn deliver_absolute(&mut self, x: i32, y: i32) -> Result<()> {
        let screen = self.screen.unwrap_or(Rect {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        });
        let span_x = f64::from((screen.right - screen.left - 1).max(0));
        let span_y = f64::from((screen.bottom - screen.top - 1).max(0));
        let gx = f64::from(screen.left) + (f64::from(x.clamp(0, 65535)) / 65535.0) * span_x;
        let gy = f64::from(screen.top) + (f64::from(y.clamp(0, 65535)) / 65535.0) * span_y;
        self.posted_trail.clear();
        self.move_to((gx.round(), gy.round()), (0, 0))?;
        self.awaiting_absolute_sync = true;
        Ok(())
    }

    fn move_to(&mut self, position: (f64, f64), delta: (i32, i32)) -> Result<()> {
        let next = self.clamp_to_display(position);
        let (kind, button, click_state) = self.active_drag();
        let event = PostedEvent::MouseMove {
            kind,
            button,
            position: next,
            delta,
            click_state,
            flags: self.modifiers.flags(),
        };
        self.sink.post(&event)?;
        let now = (self.now)();
        self.cursor = Some(next);
        self.last_move_at = Some(now);
        self.remember_posted(next, now);
        Ok(())
    }

    fn deliver_button(&mut self, button: u8, down: bool) -> Result<()> {
        let cg_button = moonlight_to_cg_button(button);
        let current = self.current_cursor();
        let pos = self.clamp_to_display(current);
        let (click_state, event_number) = if down {
            let now = (self.now)();
            let same_click_series = self.last_click_button == Some(button)
                && self.last_click_at.is_some_and(|at| {
                    now.saturating_duration_since(at) <= self.double_click_interval
                })
                && self.last_click_pos.is_some_and(|(lx, ly)| {
                    (pos.0 - lx).abs() <= DOUBLE_CLICK_SLOP
                        && (pos.1 - ly).abs() <= DOUBLE_CLICK_SLOP
                });
            let count = if same_click_series {
                self.click_count.saturating_add(1)
            } else {
                1
            };
            let number = self.next_event_number;
            self.next_event_number = self.next_event_number.saturating_add(1);
            self.last_click_button = Some(button);
            self.last_click_at = Some(now);
            self.last_click_pos = Some(pos);
            self.click_count = count;
            (count, number)
        } else {
            let held = self
                .held_buttons
                .get(&button)
                .copied()
                .unwrap_or(HeldButton {
                    click_state: 1,
                    event_number: 0,
                });
            (held.click_state, held.event_number)
        };
        let event = PostedEvent::MouseButton {
            button: cg_button,
            down,
            position: pos,
            click_state,
            event_number,
            flags: self.modifiers.flags(),
        };
        self.sink.post(&event)?;
        if down {
            self.held_buttons.insert(
                button,
                HeldButton {
                    click_state,
                    event_number,
                },
            );
        } else {
            self.held_buttons.remove(&button);
        }
        Ok(())
    }

    fn deliver_scroll(&mut self, amount: i32, horizontal: bool) -> Result<()> {
        if amount == 0 {
            return Ok(());
        }
        let (continuous, delta) = if self.high_res_scroll {
            let axis = usize::from(horizontal);
            let scaled =
                self.scroll_remainder[axis].saturating_add(amount.saturating_mul(PIXELS_PER_NOTCH));
            let pixels = scaled / 120;
            self.scroll_remainder[axis] = scaled - pixels * 120;
            if pixels == 0 {
                return Ok(());
            }
            (true, pixels)
        } else {
            let lines = (amount / 120).saturating_mul(LINES_PER_NOTCH);
            if lines == 0 {
                return Ok(());
            }
            (false, lines)
        };
        // Moonlight horizontal scroll follows Windows (`+` = right). CoreGraphics axis 2 uses
        // `+` = left and `-` = right, so horizontal deltas flip sign.
        let (vertical, horizontal_delta) = if horizontal {
            (0, delta.saturating_neg())
        } else {
            (delta, 0)
        };
        self.sink.post(&PostedEvent::Scroll {
            continuous,
            vertical,
            horizontal: horizontal_delta,
            flags: self.modifiers.flags(),
        })
    }

    fn deliver_key(&mut self, code: Key, extended: bool, down: bool) -> Result<()> {
        // The NX_KEYTYPE numbers of IOKit's ev_keymap.h.
        let media = match (code, extended) {
            (Key::Virtual(0xaf), _) | (Key::Scan(0x30), true) => Some(VOLUME_UP),
            (Key::Virtual(0xae), _) | (Key::Scan(0x2e), true) => Some(VOLUME_DOWN),
            (Key::Virtual(0xad), _) | (Key::Scan(0x20), true) => Some(MUTE),
            (Key::Virtual(0xb3), _) | (Key::Scan(0x22), true) => Some(16),
            (Key::Virtual(0xb0), _) | (Key::Scan(0x19), true) => Some(17),
            (Key::Virtual(0xb1), _) | (Key::Scan(0x10), true) => Some(18),
            _ => None,
        };
        if let Some(key) = media {
            let volume = matches!(key, VOLUME_UP | VOLUME_DOWN | MUTE);
            if down && volume && (self.quiet)() {
                return Ok(()); // It would turn the sound on that the stream keeps off here.
            }
            // Held, the volume goes on; the others switch once.
            if down && !matches!(key, VOLUME_UP | VOLUME_DOWN) && self.held_media.contains(&key) {
                return Ok(());
            }
            self.sink.post(&PostedEvent::Media { key, down })?;
            if down {
                self.held_media.insert(key);
            } else {
                self.held_media.remove(&key);
            }
            return Ok(());
        }
        let keycode = mac_keycode(code, extended).with_context(|| {
            format!("client key ({code:?}, extended={extended}) has no macOS mapping")
        })?;
        let keycode = in_layout(keycode);
        if let Some(modifier) = ModifierKey::from_keycode(keycode) {
            let lock = modifier == ModifierKey::CapsLock;
            if lock && down && self.held_keys.contains(&keycode) {
                return Ok(()); // It switches once, however long it is held.
            }
            let mut next = self.modifiers;
            let flags = next.apply(modifier, down);
            self.sink.post(&PostedEvent::FlagsChanged {
                keycode,
                down,
                flags,
            })?;
            self.modifiers = next;
            if lock && down {
                self.held_keys.insert(keycode);
            } else if lock {
                self.held_keys.remove(&keycode);
            }
            return Ok(());
        }
        let autorepeat = down && self.held_keys.contains(&keycode);
        let flags = self.modifiers.flags() | key_extra_flags(keycode);
        self.sink.post(&PostedEvent::Key {
            keycode,
            down,
            autorepeat,
            flags,
        })?;
        if down {
            self.held_keys.insert(keycode);
        } else {
            self.held_keys.remove(&keycode);
        }
        Ok(())
    }

    fn deliver_unicode(&mut self, unit: u16, down: bool) -> Result<()> {
        let slot = if down {
            &mut self.surrogate_down
        } else {
            &mut self.surrogate_up
        };
        if (0xD800..=0xDBFF).contains(&unit) {
            *slot = Some(unit);
            return Ok(());
        }
        let event = if (0xDC00..=0xDFFF).contains(&unit) {
            let Some(high) = slot.take() else {
                return Ok(());
            };
            PostedEvent::Unicode {
                units: [high, unit],
                len: 2,
                down,
            }
        } else {
            *slot = None;
            PostedEvent::Unicode {
                units: [unit, 0],
                len: 1,
                down,
            }
        };
        self.sink.post(&event)
    }
}

/// Converts Moonlight mouse button numbering (`1` left, `2` middle, `3` right, `4` back,
/// `5` forward) to CoreGraphics button indices (`0` left, `1` right, `2` middle, `3` back, `4` forward).
fn moonlight_to_cg_button(button: u8) -> u32 {
    match button {
        1 => 0,
        2 => 2,
        3 => 1,
        4 => 3,
        5 => 4,
        other => u32::from(other),
    }
}
