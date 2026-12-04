//! A cursor the device draws itself (`rubylight_protocol::cursor_shape`, control messages
//! 0x5540, 0x5541 and 0x5542).
//!
//! Between a device's enable and disable the stream leaves the pointer out of the video
//! and notes it here each picture; the control loop sends the pointer's shape when it
//! changed, at most one message per [`INTERVAL`] with the newest winning. A shape is sent
//! once a session: one the device still caches is shown again by id. When the client opted in
//! via a v2 request (`want_position`), the control loop also sends unreliable normalized
//! cursor positions (`0x5542`) whenever visibility or position changes.
//!
//! A request that also sets `want_state` (automatic mouse mode, `CursorShapeVersion` 3) gets a
//! [`CursorState`] in place of each position: visibility, position, the clip and whether the
//! cursor is in the video. The frame path notes what the capture shows
//! ([`ClientCursor::note_frame`]), the control loop notes Windows' own cursor once a pass
//! ([`ClientCursor::note_os`]), and [`derive_state`] combines the two. A change of position
//! alone goes unreliable; any other change, and the first state of a session, goes unreliable
//! and reliable with the same seq.
//!
//! An unchanged state goes again, unreliable, when the PC holds its cursor against the client's
//! mouse ([`ClientCursor::note_mouse_input`]): after the client's input, a frame shows the
//! visible cursor where none of the client's latest absolute positions put it, or the input was
//! relative. A game that puts its cursor back on one spot (re-centring) still reaches the client
//! as moves then, and an echo of the client's own input never does. The host tells the two
//! apart because it holds no network delay: its short memory of injected positions is enough,
//! as in the reference host (Nonary/vibeshine#367).
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::input::Input;
use rubylight_protocol::cursor_shape::{
    CACHE_ENTRIES, CURSOR_POSITION_BYTES, LEGACY_MAX_EDGE, MAX_SCALE, MIN_SCALE,
};
pub use rubylight_protocol::cursor_shape::{
    CURSOR_POSITION_MESSAGE_TYPE, CURSOR_SHAPE_MESSAGE_TYPE, CURSOR_SHAPE_REQUEST_MESSAGE_TYPE,
    CursorImage, CursorPosition, CursorShape, CursorShapeRequest, CursorState,
};

/// Changes closer than this are coalesced: at most about 60 messages a second.
pub const INTERVAL: Duration = Duration::from_millis(16);

/// How many of the client's latest absolute positions count as where its own input put the
/// cursor. The reference host kept 8 against Windows' cursor; 16 also covers a frame captured
/// just before the newest input arrived.
pub const INJECTED_POSITIONS: usize = 16;

/// How close the cursor lands to an injected position to be that position's, in picture pixels,
/// at least: the rounding between the client's reference size, the desktop, `SendInput` and the
/// capture. A quarter of a percent of the picture's longer side when that is more.
const INJECTED_TOLERANCE_PIXELS: f64 = 3.0;
const INJECTED_TOLERANCE_FRACTION: f64 = 0.0025;

/// The pointer as the capture supplies it.
#[derive(Clone, Copy)]
pub struct Pointer<'a> {
    pub width: u32,
    pub height: u32,
    /// The point that clicks, from the image's top left.
    pub hotspot: [i32; 2],
    /// Desktop Duplication's logic alpha (0 transparent, 128 inverts the screen by the
    /// pixel's color, 255 opaque) for monochrome and masked shapes; straight alpha otherwise.
    pub logic: bool,
    /// `width * height` RGBA pixels, rows top to bottom.
    pub pixels: &'a Arc<[u8]>,
}

/// Windows' own cursor, as the control loop reads it for a state session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OsCursor {
    /// Windows shows a cursor (`GetCursorInfo`: showing or suppressed, with an image).
    pub showing: bool,
    /// Its hotspot across the picture, normalized like [`CursorPosition`]; None off the
    /// streamed display.
    pub position: Option<(u16, u16)>,
    /// The range `ClipCursor` confines the hotspot to, `[left, top, right, bottom]`, inclusive
    /// and normalized like the position; None while it is not confined.
    pub clip: Option<[u16; 4]>,
}

impl OsCursor {
    /// From the fractions of the whole stream (bars included) the injector reads: a position,
    /// and a clip's inclusive top-left and bottom-right points.
    pub fn from_fractions(
        showing: bool,
        position: Option<(f64, f64)>,
        clip: Option<[(f64, f64); 2]>,
    ) -> Self {
        Self {
            showing,
            position: position.map(|(x, y)| (normalize_fraction(x), normalize_fraction(y))),
            clip: clip.map(|[(left, top), (right, bottom)]| {
                [left, top, right, bottom].map(normalize_fraction)
            }),
        }
    }
}

/// A fraction of the stream as `0..=65535`, clamped.
pub fn normalize_fraction(fraction: f64) -> u16 {
    if fraction.is_nan() {
        return 0;
    }
    (fraction.clamp(0., 1.) * f64::from(u16::MAX)).round() as u16
}

/// What the newest frame showed of the pointer, for a state session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCursor {
    /// The capture gave the pointer apart from the picture, so it is left out of the video.
    pub separated: bool,
    /// The capture shows the pointer (always false while not separated).
    pub visible: bool,
    /// The shape it shows draws nothing (sent as HIDE on 0x5541), as games that hide the
    /// cursor with an empty image do: Windows still shows a cursor, yet none can be seen.
    /// Worked out on the control thread once a shape; never set by the frame path.
    pub blank: bool,
    /// Its hotspot across the picture, normalized: the newest the frames gave.
    pub position: (u16, u16),
}

/// The state a state session reports (its seq 0), from the newest frame, Windows' cursor as
/// last read (None before the first read: not showing, no clip) and where the cursor was last
/// visible:
///
/// - A frame whose pointer is not separated is in the video: `composited`, visible while
///   Windows shows a cursor on the streamed display, at Windows' position.
/// - A separated pointer the capture shows is visible at the frame's position, unless its shape
///   draws nothing: hidden then, whatever Windows says.
/// - A separated pointer the capture hides while Windows shows a cursor on the streamed
///   display is a software-drawn cursor the capture cannot see: visible and `composited`, at
///   Windows' position.
/// - Otherwise the cursor is hidden.
///
/// A hidden cursor keeps the last visible position. The clip is always Windows'.
pub fn derive_state(
    frame: FrameCursor,
    os: Option<OsCursor>,
    last_visible: (u16, u16),
) -> CursorState {
    let os = os.unwrap_or_default();
    let os_shown = os.position.filter(|_| os.showing);
    let (visible, composited, (x_norm, y_norm)) = if !frame.separated {
        (os_shown.is_some(), true, os_shown.unwrap_or(last_visible))
    } else if frame.visible && !frame.blank {
        (true, false, frame.position)
    } else if frame.visible {
        (false, false, last_visible)
    } else if let Some(position) = os_shown {
        (true, true, position)
    } else {
        (false, false, last_visible)
    };
    CursorState {
        visible,
        composited,
        x_norm,
        y_norm,
        clip: os.clip,
        seq: 0,
    }
}

/// One stream's client-drawn cursor: the stream notes the pointer, the control loop takes
/// the messages.
#[derive(Default)]
pub struct ClientCursor {
    /// Between an enable and a disable: the stream leaves the pointer out of the video.
    active: AtomicBool,
    /// The session asked for cursor state, read without the lock: the control loop then
    /// reads Windows' cursor and takes a state every pass.
    state_session: AtomicBool,
    /// Whether a pointer change waits to be sent, read without the lock: the
    /// control loop takes the lock only when this says so. Set under the lock
    /// by `note`, and cleared under it by `take` once the change is sent, so a
    /// note cannot land behind the clear.
    dirty: AtomicBool,
    /// Whether a cursor position update (0x5542) waits to be sent, read without the lock.
    pos_dirty: AtomicBool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: Option<Session>,
    /// Monotonically increasing sequence number for `0x5542` across the whole
    /// stream lifetime so disable/re-enable cycles never reset below in-flight
    /// unreliable packets. Positions and states share it.
    pos_seq: u32,
}

/// The stream's next `0x5542` seq.
fn next_seq(pos_seq: &mut u32) -> u32 {
    *pos_seq = pos_seq.wrapping_add(1);
    *pos_seq
}

struct Session {
    /// The control peer that enabled it.
    owner: usize,
    max_edge: u16,
    /// Client opted into host cursor position sync (0x5542) via v2 request.
    want_position: bool,
    /// The pointer as last noted (None: hidden), once one was.
    noted: Option<Option<Noted>>,
    /// Something was noted since the last message.
    dirty: bool,
    sent_at: Option<Instant>,
    /// The ids this session sent, least recently used first, with each image's hash.
    sent: Vec<(u32, u64)>,
    /// What the device shows now.
    shown: Option<Shown>,
    /// The display the scale was read for, and its scale in percent.
    scale: Option<(String, u16)>,
    /// Whether the pending shape waits for its display's scale, read elsewhere: no
    /// deadline then, as the reader wakes the caller once it is known.
    scale_pending: bool,
    /// Latest normalized cursor state `(visible, x_norm, y_norm)`.
    last_pos: Option<(bool, u16, u16)>,
    /// Whether `last_pos` has not been emitted yet.
    pos_dirty: bool,
    /// With `want_position`: the client asked for [`CursorState`] in place of positions.
    want_state: bool,
    /// The newest frame's pointer, once a frame was noted (state sessions).
    frame: Option<FrameCursor>,
    /// Windows' cursor as last read, once it was (state sessions).
    os: Option<OsCursor>,
    /// Where the cursor was last visible: a hidden cursor's state keeps it.
    last_visible: (u16, u16),
    /// The state last sent.
    sent_state: Option<CursorState>,
    /// The next state goes out both ways even if unchanged (the stream changed display).
    resend_state: bool,
    /// Whether the noted shape draws nothing, for the shape it was worked out for.
    blank: Option<BlankShape>,
    /// The client's latest absolute positions as injected, normalized like positions, newest
    /// last (state sessions).
    injected: VecDeque<(u16, u16)>,
    /// The client's mouse input since the last state was taken (state sessions).
    motion: Option<Motion>,
    /// The picture the newest frame was normalized across, for the injected tolerance.
    picture: (u32, u32),
}

/// The client's mouse input since the last state was taken.
#[derive(Clone, Copy, Debug)]
struct Motion {
    /// Some of it was relative: wherever the cursor is, the client did not place it.
    relative: bool,
    /// When the latest mouse input finished injecting on the host.
    injected_at: Instant,
    /// A genuinely new capture sample acquired at or after `injected_at` was noted since.
    fresh: bool,
}

impl Session {
    /// After the client's mouse input, whether an unchanged `state` shows the PC holding the
    /// cursor against it: a fresh frame has a visible, separated cursor where none of the
    /// client's latest absolute positions put it, or the input was relative.
    fn held_by_pc(&self, state: &CursorState) -> bool {
        let Some(motion) = self.motion.filter(|motion| motion.fresh) else {
            return false;
        };
        if !state.visible || state.composited {
            return false;
        }
        if motion.relative {
            return true;
        }
        let (tx, ty) = injected_tolerance(self.picture);
        !self
            .injected
            .iter()
            .any(|&(x, y)| x.abs_diff(state.x_norm) <= tx && y.abs_diff(state.y_norm) <= ty)
    }
}

/// [`INJECTED_TOLERANCE_PIXELS`] per axis in normalized units across `picture`.
fn injected_tolerance(picture: (u32, u32)) -> (u16, u16) {
    let longer = f64::from(picture.0.max(picture.1));
    let pixels = INJECTED_TOLERANCE_PIXELS.max(longer * INJECTED_TOLERANCE_FRACTION);
    let axis = |extent: u32| {
        let span = f64::from(extent.saturating_sub(1).max(1));
        (pixels * f64::from(u16::MAX) / span)
            .ceil()
            .min(f64::from(u16::MAX)) as u16
    };
    (axis(picture.0), axis(picture.1))
}

/// Whether a shape draws nothing, and the shape: its pixels (kept, so their identity stays
/// theirs) and what else decides it.
struct BlankShape {
    pixels: Arc<[u8]>,
    width: u32,
    height: u32,
    logic: bool,
    blank: bool,
}

impl Session {
    fn new(owner: usize, request: &CursorShapeRequest) -> Self {
        Self {
            owner,
            max_edge: request.max_edge,
            want_position: request.want_position,
            noted: None,
            dirty: false,
            sent_at: None,
            sent: Vec::new(),
            shown: None,
            scale: None,
            scale_pending: false,
            last_pos: None,
            pos_dirty: false,
            want_state: request.want_position && request.want_state,
            frame: None,
            os: None,
            last_visible: (0, 0),
            sent_state: None,
            resend_state: false,
            blank: None,
            injected: VecDeque::with_capacity(INJECTED_POSITIONS),
            motion: None,
            picture: (0, 0),
        }
    }
}

#[derive(Clone)]
struct Noted {
    width: u32,
    height: u32,
    hotspot: [i32; 2],
    logic: bool,
    pixels: Arc<[u8]>,
    output: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Hide,
    Default,
    Id(u32),
}

impl ClientCursor {
    /// A request from the device (0x5540) on control peer `owner`: Some(enabled) when it
    /// was valid, and offered unless it disables. Every enable starts a fresh session; a
    /// disable ends the peer's own, offered or not, so the pointer goes back into the video.
    pub fn on_request(&self, payload: &[u8], offered: bool, owner: usize) -> Option<bool> {
        let request =
            CursorShapeRequest::decode(payload).filter(|request| offered || !request.enabled)?;
        let mut state = self.state.lock().unwrap();
        if request.enabled {
            state.session = Some(Session::new(owner, &request));
            self.pos_dirty.store(false, Ordering::Release);
        } else if state.session.as_ref().is_some_and(|s| s.owner == owner) {
            state.session = None;
            self.dirty.store(false, Ordering::Release);
            self.pos_dirty.store(false, Ordering::Release);
        }
        self.active
            .store(state.session.is_some(), Ordering::Release);
        self.state_session.store(
            state.session.as_ref().is_some_and(|s| s.want_state),
            Ordering::Release,
        );
        Some(request.enabled)
    }

    /// Control peer `owner` went: its session ends, and the pointer is drawn into the
    /// video again. Another peer's session stays.
    pub fn end(&self, owner: usize) {
        let mut state = self.state.lock().unwrap();
        if state.session.as_ref().is_some_and(|s| s.owner == owner) {
            state.session = None;
            self.active.store(false, Ordering::Release);
            self.state_session.store(false, Ordering::Release);
            self.dirty.store(false, Ordering::Release);
            self.pos_dirty.store(false, Ordering::Release);
        }
    }

    /// Whether the stream leaves the pointer out of the video.
    pub fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Whether the session asked for cursor state: the control loop then reads Windows' cursor
    /// ([`Self::note_os`]) and takes a state ([`Self::take_state`]) every pass.
    pub fn state_session(&self) -> bool {
        self.state_session.load(Ordering::Acquire)
    }

    /// The stream's pointer for the picture it encodes on `output` (None: hidden). True when
    /// it changed, so the control loop should run.
    pub fn note(&self, pointer: Option<Pointer<'_>>, output: &str) -> bool {
        self.note_with_position(pointer, output, None, (0, 0))
    }

    /// Notes both the pointer's shape and its hotspot screen position within `picture`
    /// (`(width, height)`), for a capture that gave the pointer apart from the picture.
    /// Returns `true` when either a shape or a position update is queued so the control loop
    /// should wake.
    pub fn note_with_position(
        &self,
        pointer: Option<Pointer<'_>>,
        output: &str,
        hotspot_pos: Option<[i32; 2]>,
        picture: (u32, u32),
    ) -> bool {
        self.note_frame(pointer, output, hotspot_pos, picture, true, None)
    }

    /// [`Self::note_with_position`] for a frame whose capture `separated` the pointer from the
    /// picture, or did not (it is in the video then, and `pointer` is None). A state session
    /// records both for [`derive_state`]. `captured_at` is `Some(acquired)` only when this frame
    /// is a genuinely new capture sample (`None` when an earlier image is re-encoded). Returns
    /// `true` when a shape, a position or the frame's part of a state changed, so the control
    /// loop should wake.
    pub fn note_frame(
        &self,
        pointer: Option<Pointer<'_>>,
        output: &str,
        hotspot_pos: Option<[i32; 2]>,
        picture: (u32, u32),
        separated: bool,
        captured_at: Option<Instant>,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(session) = state.session.as_mut() else {
            return false;
        };
        let mut changed = false;
        if session.want_state {
            let visible = separated && pointer.is_some();
            let position = match hotspot_pos {
                Some([x, y]) if visible && picture.0 > 0 && picture.1 > 0 => (
                    CursorPosition::normalize(x, picture.0),
                    CursorPosition::normalize(y, picture.1),
                ),
                // Without a position of its own the frame keeps the newest one.
                _ => session
                    .frame
                    .map_or(session.last_visible, |frame| frame.position),
            };
            if picture.0 > 0 && picture.1 > 0 {
                session.picture = picture;
            }
            // Only a genuinely new capture sample acquired at or after the client's mouse input
            // finished injecting can prove the PC held the cursor against that input. Reused
            // frames (`captured_at == None`) and captures acquired before injection must not mark
            // `motion.fresh`, or `held_by_pc()` would resend a stale pre-input position and warp
            // the client pointer backwards.
            if let (Some(motion), Some(at)) = (session.motion.as_mut(), captured_at)
                && at >= motion.injected_at
            {
                motion.fresh = true;
            }
            // Whether its shape draws nothing is the control thread's work, once a shape.
            let frame = FrameCursor {
                separated,
                visible,
                blank: false,
                position,
            };
            if session.frame != Some(frame) {
                session.frame = Some(frame);
                changed = true;
            }
        } else if session.want_position
            && (hotspot_pos.is_none() || (picture.0 > 0 && picture.1 > 0))
        {
            let next_pos = match hotspot_pos {
                Some([x, y]) => (
                    true,
                    CursorPosition::normalize(x, picture.0),
                    CursorPosition::normalize(y, picture.1),
                ),
                None => {
                    let (_, lx, ly) = session.last_pos.unwrap_or((false, 0, 0));
                    (false, lx, ly)
                }
            };
            if session.last_pos != Some(next_pos) {
                session.last_pos = Some(next_pos);
                session.pos_dirty = true;
                self.pos_dirty.store(true, Ordering::Release);
                changed = true;
            }
        }
        let same = match (&session.noted, &pointer) {
            (Some(None), None) => true,
            (Some(Some(noted)), Some(pointer)) => {
                Arc::ptr_eq(&noted.pixels, pointer.pixels)
                    && (noted.width, noted.height, noted.hotspot, noted.logic)
                        == (
                            pointer.width,
                            pointer.height,
                            pointer.hotspot,
                            pointer.logic,
                        )
                    && noted.output == output
            }
            _ => false,
        };
        if same {
            return changed;
        }
        session.noted = Some(pointer.map(|pointer| Noted {
            width: pointer.width,
            height: pointer.height,
            hotspot: pointer.hotspot,
            logic: pointer.logic,
            pixels: pointer.pixels.clone(),
            output: output.to_owned(),
        }));
        session.dirty = true;
        self.dirty.store(true, Ordering::Release);
        // Due again: the next take asks for the scale anew.
        session.scale_pending = false;
        true
    }

    /// Tells the active cursor session the stream switched to `output`, so the
    /// next take asks for that display's scale and refreshes the shape if needed. A state
    /// session's next state goes out both ways, with its clip mapped onto the new display.
    pub fn follow_output(&self, output: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(session) = state.session.as_mut() else {
            return false;
        };
        let resend = session.want_state;
        session.resend_state |= resend;
        let Some(Some(noted)) = session.noted.as_mut() else {
            return resend;
        };
        if noted.output == output {
            return resend;
        }
        noted.output = output.to_owned();
        session.dirty = true;
        session.scale_pending = false;
        self.dirty.store(true, Ordering::Release);
        true
    }

    /// When a coalesced change is due, for the control loop's wait.
    pub fn next_due(&self) -> Option<Instant> {
        if !self.dirty.load(Ordering::Acquire) {
            return None;
        }
        let state = self.state.lock().unwrap();
        let session = state
            .session
            .as_ref()
            .filter(|s| s.dirty && !s.scale_pending)?;
        session.sent_at.map(|at| at + INTERVAL)
    }

    /// The message to send control peer `owner` now (0x5541), if any: only the peer that
    /// enabled the session gets its shapes. `scale` gives a display's scale in percent, once
    /// a display a session; None while it is still being read, and the shape waits for the
    /// caller's next pass.
    pub fn take(
        &self,
        owner: usize,
        now: Instant,
        scale: impl FnOnce(&str) -> Option<anyhow::Result<u32>>,
    ) -> Option<Vec<u8>> {
        let mut state = self.state.lock().unwrap();
        let taken = take_shape(&mut state, owner, now, scale);
        if !state.session.as_ref().is_some_and(|s| s.dirty) {
            self.dirty.store(false, Ordering::Release);
        }
        taken
    }

    /// Whether the control loop should look for a shape.
    pub fn queued(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    /// Whether the control loop should send a cursor position (0x5542).
    pub fn pos_queued(&self) -> bool {
        self.pos_dirty.load(Ordering::Acquire)
    }

    /// Takes the newest cursor position (0x5542) for control peer `owner`, if any.
    pub fn take_position(&self, owner: usize) -> Option<[u8; CURSOR_POSITION_BYTES]> {
        let mut state = self.state.lock().unwrap();
        let (visible, x_norm, y_norm) = {
            let session = state.session.as_mut().filter(|s| s.owner == owner)?;
            if !session.want_position || !session.pos_dirty {
                return None;
            }
            session.pos_dirty = false;
            self.pos_dirty.store(false, Ordering::Release);
            session.last_pos?
        };
        let seq = next_seq(&mut state.pos_seq);
        Some(
            CursorPosition {
                visible,
                x_norm,
                y_norm,
                seq,
            }
            .encode(),
        )
    }

    /// The mouse input the stream just injected at `injected_at`, for a state session: the
    /// client's absolute positions, normalized like positions, are where its own input puts the
    /// cursor, and any mouse input (relative too) lets a later post-injection capture sample say
    /// whether the PC holds the cursor elsewhere ([`Self::take_state`]). Input without mouse
    /// motion changes nothing.
    pub fn note_mouse_input<'a>(
        &self,
        inputs: impl IntoIterator<Item = &'a Input>,
        injected_at: Instant,
    ) {
        let mut mouse = inputs
            .into_iter()
            .filter(|input| matches!(input, Input::Absolute { .. } | Input::Relative { .. }))
            .peekable();
        if mouse.peek().is_none() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        let Some(session) = state.session.as_mut().filter(|s| s.want_state) else {
            return;
        };
        let mut relative = false;
        for input in mouse {
            match *input {
                Input::Absolute {
                    x,
                    y,
                    width,
                    height,
                } => {
                    if session.injected.len() == INJECTED_POSITIONS {
                        session.injected.pop_front();
                    }
                    session
                        .injected
                        .push_back(injected_position(x, y, width, height));
                }
                _ => relative = true,
            }
        }
        match session.motion.as_mut() {
            Some(motion) => {
                motion.relative |= relative;
                if injected_at >= motion.injected_at {
                    motion.injected_at = injected_at;
                    motion.fresh = false;
                }
            }
            None => {
                session.motion = Some(Motion {
                    relative,
                    injected_at,
                    fresh: false,
                });
            }
        }
    }

    /// Windows' cursor as the control loop read it for control peer `owner`'s state session;
    /// another peer's reading, or one for a session without state, is ignored. A failed read
    /// is not noted: the last one stands.
    pub fn note_os(&self, owner: usize, os: OsCursor) {
        let mut state = self.state.lock().unwrap();
        if let Some(session) = state
            .session
            .as_mut()
            .filter(|s| s.owner == owner && s.want_state)
        {
            session.os = Some(os);
        }
    }

    /// The state (0x5542 version 2) to send control peer `owner` now, if its state session's
    /// state changed since the last one sent (any field), or is unchanged while the PC holds
    /// the cursor against the client's mouse input ([`Self::note_mouse_input`]), and whether it
    /// also goes reliably: the first after an enable, the first after the stream changed
    /// display, and any change beyond the position. Nothing before the session's first frame.
    pub fn take_state(&self, owner: usize) -> Option<(Vec<u8>, bool)> {
        let mut state = self.state.lock().unwrap();
        let State { session, pos_seq } = &mut *state;
        let session = session
            .as_mut()
            .filter(|s| s.owner == owner && s.want_state)?;
        let mut frame = session.frame?;
        frame.blank = frame.visible
            && match &session.noted {
                Some(Some(noted)) => shape_blank(&mut session.blank, noted),
                _ => false,
            };
        let mut next = derive_state(frame, session.os, session.last_visible);
        // Only a state that shows the cursor moves where a hidden one stays.
        if next.visible {
            session.last_visible = (next.x_norm, next.y_norm);
        }
        let reliable = match session.sent_state {
            Some(sent) if !session.resend_state => {
                if (CursorState { seq: 0, ..sent }) == next {
                    // The PC holds its cursor against the client's input: the client hears that
                    // spot again. A fresh frame that shows nothing new ends the wait.
                    if !session.held_by_pc(&next) {
                        if session.motion.is_some_and(|motion| motion.fresh) {
                            session.motion = None;
                        }
                        return None;
                    }
                }
                sent.changes_more_than_position(&next)
            }
            _ => true,
        };
        next.seq = next_seq(pos_seq);
        session.sent_state = Some(next);
        session.resend_state = false;
        // A state that went covers the input before it, fresh or not: the next is judged anew.
        session.motion = None;
        Some((next.encode().to_vec(), reliable))
    }
}

/// An absolute position as the client sent it (`x` across `width`, the reference size less
/// one), normalized as positions are: the client normalizes what it sends the same way.
fn injected_position(x: i16, y: i16, width: i16, height: i16) -> (u16, u16) {
    let extent = |size: i16| u32::try_from(i32::from(size) + 1).unwrap_or(0);
    (
        CursorPosition::normalize(i32::from(x), extent(width)),
        CursorPosition::normalize(i32::from(y), extent(height)),
    )
}

/// The message to send control peer `owner` now; see [`ClientCursor::take`].
fn take_shape(
    state: &mut State,
    owner: usize,
    now: Instant,
    scale: impl FnOnce(&str) -> Option<anyhow::Result<u32>>,
) -> Option<Vec<u8>> {
    let session = state.session.as_mut().filter(|s| s.owner == owner)?;
    if !session.dirty
        || session
            .sent_at
            .is_some_and(|at| now.saturating_duration_since(at) < INTERVAL)
    {
        return None;
    }
    let noted = session.noted.clone().flatten();
    if let Some(noted) = &noted
        && session
            .scale
            .as_ref()
            .is_none_or(|(output, _)| *output != noted.output)
    {
        let Some(percent) = scale(&noted.output) else {
            session.scale_pending = true;
            return None;
        };
        let percent = match percent {
            Ok(percent) => percent,
            Err(error) => {
                tracing::warn!(output = %noted.output, error = %format!("{error:#}"), "display scale unavailable for the client cursor; sent at 100%");
                100
            }
        };
        session.scale = Some((noted.output.clone(), clamp_scale(percent)));
    }
    session.dirty = false;
    session.scale_pending = false;
    let shape = match noted {
        None => CursorShape::Hide,
        Some(noted) => {
            let display_scale = session.scale.as_ref().map_or(MIN_SCALE, |s| s.1);
            let keep_original = session.max_edge > LEGACY_MAX_EDGE;
            match image(&noted, session.max_edge, display_scale, keep_original) {
                Converted::Hidden => CursorShape::Hide,
                Converted::Unusable(why) => {
                    tracing::warn!(
                        width = noted.width,
                        height = noted.height,
                        why,
                        "pointer shape not sent; the device draws its own"
                    );
                    CursorShape::Default
                }
                Converted::Image(image) => session.define(image),
            }
        }
    };
    let shown = match &shape {
        CursorShape::Hide => Shown::Hide,
        CursorShape::Default => Shown::Default,
        CursorShape::Show { id } | CursorShape::Image { id, .. } => Shown::Id(*id),
    };
    // A change back to what the device shows sends nothing.
    if session.shown == Some(shown) && !matches!(shape, CursorShape::Image { .. }) {
        return None;
    }
    session.shown = Some(shown);
    session.sent_at = Some(now);
    shape.encode()
}

impl Session {
    /// SHOW for an id the device still caches with this image, IMAGE otherwise; the id
    /// becomes the most recently used.
    fn define(&mut self, image: CursorImage) -> CursorShape {
        let hash = hash(&image);
        let id = ((hash as u32) ^ ((hash >> 32) as u32)).max(1);
        let cached = self.sent.iter().position(|&(sent, _)| sent == id);
        let same = cached.is_some_and(|at| self.sent[at].1 == hash);
        if let Some(at) = cached {
            self.sent.remove(at);
        }
        self.sent.push((id, hash));
        if self.sent.len() > CACHE_ENTRIES {
            self.sent.remove(0);
        }
        if same {
            CursorShape::Show { id }
        } else {
            CursorShape::Image { id, image }
        }
    }
}

fn clamp_scale(percent: u32) -> u16 {
    percent.clamp(u32::from(MIN_SCALE), u32::from(MAX_SCALE)) as u16
}

/// FNV-1a over the image as sent.
fn hash(image: &CursorImage) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let fields = [
        image.width,
        image.height,
        image.hotspot_x,
        image.hotspot_y,
        image.scale,
        image.original_width,
        image.original_height,
    ];
    for byte in fields
        .iter()
        .flat_map(|field| field.to_le_bytes())
        .chain(image.pixels.iter().copied())
    {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

enum Converted {
    Image(CursorImage),
    /// Nothing of the pointer is visible.
    Hidden,
    Unusable(&'static str),
}

/// Draws the white outline around the black glyph that inverting pixels became. The outline
/// follows the glyph's whole opaque silhouette, not only the inverting pixels: Windows'
/// inverted cursor schemes surround an inverting body (`AND=1, XOR=1`) with an opaque black
/// border (`AND=0, XOR=0`), and a ring drawn under that border would not be seen (issue 192).
fn outline(rgba: &mut [u8], width: usize, height: usize, inverting: &[bool]) {
    // Only the black glyph needs the ring: inversion and the opaque black border of Windows'
    // inverted schemes. A white or coloured cursor is already visible.
    let black: Vec<bool> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[3] != 0 && pixel[..3] == [0, 0, 0])
        .collect();
    let mut glyph = vec![false; width * height];
    let mut stack: Vec<usize> = inverting
        .iter()
        .enumerate()
        .filter_map(|(at, &inverting)| inverting.then_some(at))
        .collect();
    for &at in &stack {
        glyph[at] = true;
    }
    while let Some(at) = stack.pop() {
        let (x, y) = (at % width, at / width);
        for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
            for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                let neighbor = ny * width + nx;
                if !glyph[neighbor] && black[neighbor] {
                    glyph[neighbor] = true;
                    stack.push(neighbor);
                }
            }
        }
    }
    for y in 0..height {
        for x in 0..width {
            let at = y * width + x;
            if rgba[at * 4 + 3] != 0 {
                continue;
            }
            let touches = (y.saturating_sub(1)..(y + 2).min(height)).any(|ny| {
                (x.saturating_sub(1)..(x + 2).min(width)).any(|nx| glyph[ny * width + nx])
            });
            if touches {
                rgba[at * 4..at * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
}

/// The pointer as straight-alpha RGBA at its own size: pixels that invert the screen become
/// black with a white outline around the glyph. `Unusable` when it is out of bounds, and
/// `Hidden` when nothing of it is visible: the one rule by which a shape is sent as HIDE
/// (0x5541) and a state reports the cursor hidden ([`shape_blank`]).
fn straight(noted: &Noted) -> Result<Vec<u8>, Converted> {
    let (width, height) = (noted.width as usize, noted.height as usize);
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return Err(Converted::Unusable("size"));
    }
    if noted.pixels.len() != width * height * 4 {
        return Err(Converted::Unusable("pixel count"));
    }
    let mut rgba = noted.pixels.to_vec();
    if noted.logic {
        let inverting: Vec<bool> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[3] == 128 && p[..3] != [0, 0, 0])
            .collect();
        for (at, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = match pixel[3] {
                255 => [pixel[0], pixel[1], pixel[2], 255],
                128 if inverting[at] => [0, 0, 0, 255],
                _ => [0; 4],
            };
        }
        outline(&mut rgba, width, height, &inverting);
    }
    if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        return Err(Converted::Hidden);
    }
    Ok(rgba)
}

/// Whether `noted` draws nothing ([`straight`]'s `Hidden`), worked out once a shape: `known`
/// keeps the answer for the shape it was worked out for, the same pixels by identity.
fn shape_blank(known: &mut Option<BlankShape>, noted: &Noted) -> bool {
    if let Some(known) = known
        && Arc::ptr_eq(&known.pixels, &noted.pixels)
        && (known.width, known.height, known.logic) == (noted.width, noted.height, noted.logic)
    {
        return known.blank;
    }
    #[cfg(test)]
    tests::BLANK_SCANS.with(|scans| scans.set(scans.get() + 1));
    let blank = matches!(straight(noted), Err(Converted::Hidden));
    *known = Some(BlankShape {
        pixels: noted.pixels.clone(),
        width: noted.width,
        height: noted.height,
        logic: noted.logic,
        blank,
    });
    blank
}

/// The pointer as straight-alpha RGBA, at most `max_edge` on a side. Pixels that invert the
/// screen become black with a white outline around the glyph; a shape larger than `max_edge`
/// is shrunk, and its hotspot and scale with it. A client that asked for more than
/// [`LEGACY_MAX_EDGE`] also gets the full extent in `original_width`/`original_height`, so it
/// can draw the pointer at the size the host drew it.
fn image(noted: &Noted, max_edge: u16, display_scale: u16, keep_original: bool) -> Converted {
    let rgba = match straight(noted) {
        Ok(rgba) => rgba,
        Err(converted) => return converted,
    };
    let (width, height) = (noted.width as usize, noted.height as usize);
    let hotspot = [
        noted.hotspot[0].clamp(0, width as i32 - 1) as usize,
        noted.hotspot[1].clamp(0, height as i32 - 1) as usize,
    ];
    let edge = usize::from(max_edge.max(1));
    let longer = width.max(height);
    let (image_width, image_height, pixels, scale, original) = if longer <= edge {
        (width, height, rgba, display_scale, (0, 0))
    } else {
        let to_width = (width * edge / longer).max(1);
        let to_height = (height * edge / longer).max(1);
        let scale = (u32::from(display_scale) * edge as u32 / longer as u32) as u16;
        (
            to_width,
            to_height,
            shrink(&rgba, (width, height), (to_width, to_height)),
            scale.max(MIN_SCALE),
            if keep_original {
                (width, height)
            } else {
                (0, 0)
            },
        )
    };
    let at =
        |point: usize, from: usize, to: usize| ((point * to + from / 2) / from).min(to - 1) as u16;
    Converted::Image(CursorImage {
        width: image_width as u16,
        height: image_height as u16,
        hotspot_x: at(hotspot[0], width, image_width),
        hotspot_y: at(hotspot[1], height, image_height),
        scale,
        original_width: original.0 as u16,
        original_height: original.1 as u16,
        pixels,
    })
}

/// Box-filters straight-alpha RGBA from `from` to the smaller `to`, weighting color by alpha.
fn shrink(rgba: &[u8], from: (usize, usize), to: (usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(to.0 * to.1 * 4);
    for ty in 0..to.1 {
        let (y0, y1) = (
            ty * from.1 / to.1,
            ((ty + 1) * from.1 / to.1).max(ty * from.1 / to.1 + 1),
        );
        for tx in 0..to.0 {
            let (x0, x1) = (
                tx * from.0 / to.0,
                ((tx + 1) * from.0 / to.0).max(tx * from.0 / to.0 + 1),
            );
            let (mut color, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &rgba[(y * from.0 + x) * 4..][..4];
                    let a = u64::from(p[3]);
                    for channel in 0..3 {
                        color[channel] += u64::from(p[channel]) * a;
                    }
                    alpha += a;
                    count += 1;
                }
            }
            // A fully transparent box has no color.
            let channel = |c: u64| (c + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
            out.extend([
                channel(color[0]),
                channel(color[1]),
                channel(color[2]),
                ((alpha + count / 2) / count) as u8,
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests;
