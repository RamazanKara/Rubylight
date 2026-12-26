//! Display and streamed-window rectangle lookup and coordinate mapping for [`Injector`].

use super::*;
use rubylight_linux_desktop::windows::WAITING;

/// A display looked up on its own thread.
pub(super) struct Lookup {
    pub(super) output: String,
    pub(super) started: std::time::Instant,
    /// None once its result was used.
    pub(super) thread: Option<std::thread::JoinHandle<Result<RECT>>>,
}

/// How often a display's rectangle is read again, and a missing display
/// looked up again: the lookup enumerates every display.
pub(super) const RECT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
/// How often a streamed window's rectangle is read again: a window is moved
/// and resized far more often than a display.
pub(super) const WINDOW_RECT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
/// The start of a window capture target (`capture::WindowTarget`).
const WINDOW_PREFIX: &str = "window:";
/// How often absolute input ignored for a missing display is reported.
const MISSING_DISPLAY_WARNING: std::time::Duration = std::time::Duration::from_secs(10);

fn window_target(output: &str) -> bool {
    output == WAITING || output.starts_with(WINDOW_PREFIX)
}

/// A compositor query can wait on X11 or a desktop socket. Reuse one worker for the
/// lifetime of the exact window. Dropping its channels discards any outstanding answer.
pub(super) struct WindowLookup {
    request: async_channel::Sender<()>,
    result: async_channel::Receiver<Option<Found>>,
    pending: bool,
}

/// A streamed window's place on the desktop.
pub(super) struct Found {
    window: RECT,
    desktop: RECT,
    /// The display most of the window is on.
    on: (String, RECT),
}
impl Found {
    fn new(window: RECT, outputs: &[rubylight_linux_desktop::Output]) -> Option<Self> {
        let shown = |on: RECT| {
            let width = window.right.min(on.right) - window.left.max(on.left);
            let height = window.bottom.min(on.bottom) - window.top.max(on.top);
            i64::from(width.max(0)) * i64::from(height.max(0))
        };
        let on = outputs.iter().max_by_key(|o| shown(o.rect))?;
        (shown(on.rect) > 0).then(|| Self {
            window,
            desktop: rubylight_linux_desktop::bounds(outputs),
            on: (on.name.clone(), on.rect),
        })
    }
}

impl WindowLookup {
    fn new(output: String) -> std::io::Result<Self> {
        let (request, read) = async_channel::bounded(1);
        let (send, result) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("input window".into())
            .spawn(move || {
                while read.recv_blocking().is_ok() && !send.is_closed() {
                    let found = current_rect(&output).and_then(|window| {
                        Found::new(window, &rubylight_linux_desktop::outputs().ok()?)
                    });
                    if send.send_blocking(found).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            request,
            result,
            pending: false,
        })
    }
}

/// How long the rectangle of `output` is used before it is read again.
pub(super) fn rect_interval(output: &str) -> std::time::Duration {
    if output.starts_with(WINDOW_PREFIX) {
        WINDOW_RECT_INTERVAL
    } else {
        RECT_INTERVAL
    }
}

#[derive(Clone, Copy)]
pub struct RectHooks {
    pub window_rect: fn(&str) -> Option<RECT>,
    pub display_name_for_id: fn(&str) -> Option<String>,
}
static RECT_HOOKS: std::sync::OnceLock<RectHooks> = std::sync::OnceLock::new();
pub fn set_rect_hooks(hooks: RectHooks) {
    let _ = RECT_HOOKS.set(hooks);
}

/// Look up an output by connector name or saved ID, defaulting to the first display.
pub(super) fn display_rect(output: &str) -> Result<RECT> {
    // The app's window streamed in place of a display: input maps onto the
    // window's captured area, wherever it is (butterpollo_media_policy::app_window).
    if window_target(output) {
        return current_rect(output).ok_or_else(|| anyhow::anyhow!("input window missing"));
    }
    // Capture may still be resolving a saved ID to a connector name.
    let name = RECT_HOOKS
        .get()
        .and_then(|hooks| (hooks.display_name_for_id)(output))
        .unwrap_or_else(|| output.to_owned());
    rubylight_linux_desktop::outputs()?
        .into_iter()
        .find(|found| output.is_empty() || found.name.eq_ignore_ascii_case(&name))
        .map(|found| found.rect)
        .ok_or_else(|| anyhow::anyhow!("input display missing"))
}

/// The rectangle after a periodic re-read (`read`): a display that could not be read keeps its
/// last one (a mode change mid-read), but a streamed window that is closed, minimised or replaced
/// has none, so input waits instead of landing on whatever is there now.
pub(super) fn reread_rect(output: &str, last: Option<RECT>, read: Option<RECT>) -> Option<RECT> {
    match read {
        Some(rect) => Some(rect),
        None if window_target(output) => None,
        None => last,
    }
}

/// Query the compositor for the current desktop or window rectangle.
pub(super) fn current_rect(name: &str) -> Option<RECT> {
    if name == WAITING {
        return None;
    }
    if name.starts_with(WINDOW_PREFIX) {
        return RECT_HOOKS.get().and_then(|hooks| (hooks.window_rect)(name));
    }
    rubylight_linux_desktop::outputs()
        .ok()?
        .into_iter()
        .find(|found| found.name.eq_ignore_ascii_case(name))
        .map(|found| found.rect)
}

/// The virtual screen, the rectangle around every display.
pub(super) fn virtual_screen() -> RECT {
    rubylight_linux_desktop::outputs()
        .map(|outputs| rubylight_linux_desktop::bounds(&outputs))
        .unwrap_or_default()
}

/// Where a capture last saw the desktop's cursor, in its logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorAt {
    pub showing: bool,
    pub x: f64,
    pub y: f64,
}
/// Wayland tells no client where the cursor is; the capture of an output with its cursor kept
/// apart does. `None` while nothing captures that way.
static CURSOR: std::sync::OnceLock<fn(&str) -> Option<CursorAt>> = std::sync::OnceLock::new();
pub fn set_cursor_source(source: fn(&str) -> Option<CursorAt>) {
    let _ = CURSOR.set(source);
}
pub(super) fn cursor_at(output: &str) -> Option<CursorAt> {
    if gamescope::reserved() {
        return None;
    }
    CURSOR.get().and_then(|source| source(output))
}

/// The desktop cursor as fractions of the stream, for a client that follows it (automatic mouse
/// mode, `butterpollo_input_policy::client_cursor::OsCursor`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OsCursorReading {
    /// The compositor visibly shows a cursor.
    pub showing: bool,
    /// Its hotspot as fractions of the whole stream, bars included; None off the streamed
    /// display.
    pub position: Option<(f64, f64)>,
    /// The range `ClipCursor` confines the hotspot to, as the inclusive top-left and
    /// bottom-right points across the stream (`display_policy::clip_in_stream`); None while
    /// it is not confined.
    pub clip: Option<[(f64, f64); 2]>,
}

impl Injector {
    /// The stream's size, so absolute input skips the bars around a display of
    /// another shape, as the encoder adds them.
    pub fn set_stream_size(&mut self, width: u32, height: u32) {
        self.stream = (width > 0 && height > 0).then_some((width, height));
    }
    /// Where the display's picture sits in the stream, when it does not fill it.
    pub(super) fn picture(&self) -> Option<(Size, Picture)> {
        bounds(self.rect?).picture(self.stream)
    }
    pub(super) fn on_display(&self, x: f32, y: f32) -> (f32, f32) {
        input_dispatch::on_display(x, y, self.picture())
    }
    pub(super) fn click_at(&self) -> Option<POINT> {
        if self.resizing || self.game.is_some() || self.input.has_errors() {
            return None;
        }
        if self.input.absolute {
            return self.absolute_at;
        }
        let at = cursor_at(&self.output)?;
        Some(POINT {
            x: at.x as i32,
            y: at.y as i32,
        })
    }
    /// The host cursor as fractions of the whole stream, bars included, or
    /// None off the stream's display or before it is known. The couch menu
    /// reads it only when a relative mouse's hold or click needs a position
    /// (docs/couch-menu-design.md 3.2).
    pub fn pointer_in_stream(&mut self) -> Option<(f32, f32)> {
        self.settle_lookup(false);
        let rect = self.rect?;
        if self.game.is_some() {
            return None;
        }
        let at = cursor_at(&self.output)?;
        let point = POINT {
            x: at.x as i32,
            y: at.y as i32,
        };
        bounds(rect).cursor([point.x, point.y], self.picture())
    }
    /// The cursor as last reported by the stream’s capture.
    pub fn os_cursor(&mut self) -> Option<OsCursorReading> {
        if self.resizing {
            return None;
        }
        self.settle_lookup(false);
        let rect = self.rect?;
        if self.game.is_some() {
            return None;
        }
        let at = cursor_at(&self.output)?;
        let point = POINT {
            x: at.x as i32,
            y: at.y as i32,
        };
        // A Wayland game confines its pointer with a protocol only it and the compositor see.
        Some(OsCursorReading {
            showing: at.showing,
            position: bounds(rect)
                .cursor([point.x, point.y], self.picture())
                .map(|(x, y)| (f64::from(x), f64::from(y))),
            clip: None,
        })
    }
    /// Map absolute input onto `output` from now on: the stream's display can
    /// be created, recreated or renamed after input began.
    pub fn set_output(&mut self, output: &str) {
        if self.game.is_some() {
            return;
        }
        // A window switch must never keep routing input to the previous picture.
        // Match exact window tokens case-sensitively and detach old work without joining.
        if window_target(output) || window_target(&self.output) || self.paused_input.is_some() {
            let output = if output.is_empty() { WAITING } else { output };
            if output != self.output {
                self.lookup = None;
                self.window_lookup = None;
                self.pause_input();
                output.clone_into(&mut self.output);
                self.resolve_rect();
            }
            return;
        }
        if output.is_empty() {
            return;
        }
        if self
            .lookup
            .as_ref()
            .is_some_and(|lookup| !lookup.output.eq_ignore_ascii_case(output))
        {
            self.lookup = None;
        }
        self.settle_lookup(false);
        let renamed = !output.eq_ignore_ascii_case(&self.output);
        if self.rect.is_none() {
            // Until the display exists, follow the session's name, and look
            // the same name up again only every RECT_INTERVAL.
            if renamed || self.rect_read.elapsed() >= RECT_INTERVAL {
                self.output = output.to_owned();
                self.resolve_rect();
            }
            return;
        }
        // The rectangle and the name change together once it is found; a
        // name not found is looked up again every RECT_INTERVAL.
        if renamed
            && self.lookup.as_ref().is_none_or(|lookup| {
                !lookup.output.eq_ignore_ascii_case(output)
                    || lookup.started.elapsed() >= RECT_INTERVAL
            })
        {
            self.look_up(output);
        }
    }
    /// While the display changes its size, a position on it means nothing: lets go of the mouse
    /// buttons, touches and pen, and drops what comes with a position until the change is over.
    /// On a desktop, keys and relative movement go on. A window needs a fresh identity
    /// check before any input resumes. Controllers keep working in both cases.
    pub fn hold_positions(&mut self, hold: bool) {
        if hold == self.resizing {
            return;
        }
        self.resizing = hold;
        if self.game.is_none() && (window_target(&self.output) || self.paused_input.is_some()) {
            self.lookup = None;
            self.window_lookup = None;
            self.pause_input();
            if !hold {
                self.resolve_rect();
            }
            return;
        }
        if hold {
            self.release_mouse();
            self.absolute_at = None;
            return;
        }
        if self.game.is_some() {
            return;
        }
        // A lookup from before may have read the earlier size.
        if let Some(lookup) = self.lookup.take().filter(|l| l.thread.is_some()) {
            self.look_up(&lookup.output);
        }
        self.rect_read = std::time::Instant::now();
        self.rect = reread_rect(&self.output, self.rect, current_rect(&self.output));
        self.virtual_screen = None;
    }
    /// Reuse the normal event policy so keys, text, pointers and gestures all pause
    /// together. A controller remains usable while the application opens its window.
    fn pause_input(&mut self) {
        if self.paused_input.is_some() {
            return;
        }
        self.release_keyboard_mouse();
        self.paused_input = Some((self.input.policy.keyboard, self.input.policy.mouse));
        self.input.policy.keyboard = false;
        self.input.policy.mouse = false;
        self.rect = None;
        self.virtual_screen = None;
        self.window_on = None;
        self.input.absolute = false;
        self.absolute_at = None;
    }

    fn resume_input(&mut self) {
        if let Some((keyboard, mouse)) = self.paused_input.take() {
            self.input.policy.keyboard = keyboard;
            self.input.policy.mouse = mouse;
        }
    }

    /// Start a new target or retry one that was missing.
    pub(super) fn resolve_rect(&mut self) {
        self.rect_read = Instant::now();
        if window_target(&self.output) {
            self.pause_input();
            if self.output != WAITING && !self.resizing {
                self.request_window();
            }
        } else {
            let output = self.output.clone();
            self.look_up(&output);
        }
    }

    fn request_window(&mut self) {
        if self.window_lookup.is_none() {
            match WindowLookup::new(self.output.clone()) {
                Ok(worker) => self.window_lookup = Some(worker),
                Err(error) => {
                    tracing::warn!(%error, "could not start input window lookup");
                    return;
                }
            }
        }
        let worker = self.window_lookup.as_mut().unwrap();
        worker.pending = worker.request.try_send(()).is_ok();
        if !worker.pending {
            self.window_lookup = None;
            self.pause_input();
        }
    }

    fn refresh_window(&mut self) {
        let expired = self.rect_read.elapsed() >= WINDOW_RECT_INTERVAL;
        if let Some(worker) = &mut self.window_lookup
            && worker.pending
        {
            match worker.result.try_recv() {
                Err(async_channel::TryRecvError::Empty) => {
                    // A hung compositor cannot keep a stale window interactive indefinitely.
                    if expired {
                        self.pause_input();
                    }
                    return;
                }
                Err(async_channel::TryRecvError::Closed) => {
                    self.window_lookup = None;
                    self.pause_input();
                }
                Ok(found) => {
                    worker.pending = false;
                    // A late answer may predate a suspension or a window replacement.
                    if let Some(found) = found
                        && !expired
                    {
                        let (rect, screen) = (Some(found.window), Some(found.desktop));
                        if self.rect != rect || self.virtual_screen != screen {
                            self.absolute_at = None;
                        }
                        self.rect = rect;
                        self.virtual_screen = screen;
                        self.window_on = Some(found.on);
                        self.resume_input();
                    } else {
                        self.pause_input();
                    }
                }
            }
        }
        if expired {
            self.rect_read = Instant::now();
            self.request_window();
        }
    }

    pub(super) fn refresh_rect(&mut self) {
        if self.output == WAITING || self.resizing {
            return;
        }
        if self.output.starts_with(WINDOW_PREFIX) {
            self.refresh_window();
            return;
        }
        self.settle_lookup(false);
        if self.rect_read.elapsed() >= rect_interval(&self.output) {
            if self.rect.is_none() {
                self.resolve_rect();
            } else {
                self.rect_read = Instant::now();
                self.rect = reread_rect(&self.output, self.rect, current_rect(&self.output));
                self.virtual_screen = None;
            }
        }
    }
    /// Look `output` up on another thread, unless it is being looked up: the
    /// lookup enumerates every display, which took 1.5-2.5 ms and once 18 ms
    /// on the input thread.
    pub(super) fn look_up(&mut self, output: &str) {
        if self.lookup.as_ref().is_some_and(|lookup| {
            lookup.thread.is_some() && lookup.output.eq_ignore_ascii_case(output)
        }) {
            return;
        }
        let name = output.to_owned();
        let thread = std::thread::Builder::new()
            .name("display lookup".into())
            .spawn(move || display_rect(&name));
        self.lookup = Some(Lookup {
            output: output.to_owned(),
            started: std::time::Instant::now(),
            thread: None,
        });
        match thread {
            Ok(thread) => self.lookup.as_mut().unwrap().thread = Some(thread),
            Err(error) if self.paused_input.is_some() => {
                self.found(output.to_owned(), Err(error.into()))
            }
            Err(_) => self.found(output.to_owned(), display_rect(output)),
        }
    }
    /// Use the result of a lookup that finished; with `wait`, of one still
    /// running.
    pub(super) fn settle_lookup(&mut self, wait: bool) {
        let Some(lookup) = &mut self.lookup else {
            return;
        };
        let Some(thread) = lookup.thread.take_if(|thread| wait || thread.is_finished()) else {
            return;
        };
        let output = lookup.output.clone();
        if let Ok(rect) = thread.join() {
            self.found(output, rect);
        }
    }
    fn found(&mut self, output: String, rect: Result<RECT>) {
        match rect {
            Ok(rect) => {
                tracing::debug!(output, "input display found");
                self.rect = Some(rect);
                self.absolute_at = None;
                self.output = output;
                self.rect_read = std::time::Instant::now();
                // Displays came or went: `os_cursor` reads the virtual screen again.
                self.virtual_screen = None;
                self.resume_input();
            }
            Err(error) => tracing::debug!(%error, output, "input display unavailable"),
        }
    }
    /// The display's rectangle. Until the display exists, absolute mouse,
    /// touch and pen input is ignored, and that is reported now and then.
    pub(super) fn display(&mut self) -> Option<RECT> {
        if self.resizing || self.paused_input.is_some() {
            return None;
        }
        // Wait only for the initial display lookup; once a display rectangle is
        // known, rename/refresh lookups settle asynchronously so they never block
        // the ENet control thread.
        self.settle_lookup(self.rect.is_none());
        if self.rect.is_none()
            && self
                .display_warned
                .is_none_or(|at| at.elapsed() >= MISSING_DISPLAY_WARNING)
        {
            self.display_warned = Some(std::time::Instant::now());
            tracing::warn!(
                output = %self.output,
                "input display not found yet; absolute mouse, touch and pen input is ignored"
            );
        }
        self.rect
    }
}

#[test]
fn window_input_waits_for_a_live_target_and_releases_on_loss() {
    thread_local! { static SENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    let mut i = Injector::new(WAITING, "auto").unwrap();
    i.inject = |events| {
        SENT.set(SENT.get() + events.len());
        events.len()
    };
    let events = [
        Event::Keyboard {
            key: 0x7b,
            modifiers: 0,
            flags: 0,
            down: true,
        },
        Event::MouseButton {
            button: 2,
            down: true,
        },
        Event::Relative { x: 1, y: 1 },
        Event::Absolute {
            x: 20,
            y: 30,
            width: 100,
            height: 100,
        },
    ];
    assert!(i.apply_all(&events).is_empty());
    assert_eq!(SENT.get(), 0);
    assert!(i.lookup.is_none() && i.window_lookup.is_none());

    i.set_output("window:0x10010/1234@first");
    let (request, reads) = async_channel::bounded(1);
    let (send, result) = async_channel::bounded(1);
    i.window_lookup = Some(WindowLookup {
        request,
        result,
        pending: true,
    });
    let rect = RECT {
        right: 100,
        bottom: 100,
        ..RECT::default()
    };
    let display = rubylight_linux_desktop::Output {
        rect,
        ..Default::default()
    };
    let found = || Found::new(rect, std::slice::from_ref(&display));
    let mut last = 0;
    for closed in [true, false] {
        assert!(i.apply_all(&events).is_empty());
        assert_eq!(SENT.get(), last);
        send.try_send(found()).unwrap();
        i.refresh().unwrap();
        assert!(i.apply_all(&events).is_empty());
        assert!(i.input.held_counts() == (1, 1));
        let held = SENT.get();
        i.rect_read -= WINDOW_RECT_INTERVAL;
        i.refresh().unwrap();
        reads.try_recv().unwrap();
        if closed {
            send.try_send(None).unwrap();
            i.refresh().unwrap();
            i.rect_read -= WINDOW_RECT_INTERVAL;
            i.refresh().unwrap();
            reads.try_recv().unwrap();
        } else {
            // A successful reply for the previous window cannot revive it.
            send.try_send(found()).unwrap();
            i.set_output(WAITING);
            assert!(send.is_closed());
        }
        assert!(i.input.held_counts() == (0, 0));
        assert!(i.rect.is_none() && i.virtual_screen.is_none() && i.absolute_at.is_none());
        assert!(i.window_on.is_none());
        last = SENT.get();
        assert_eq!(last, held + 2);
    }
    i.hold_positions(true);
    i.hold_positions(false);
    i.rect_read -= RECT_INTERVAL;
    i.refresh().unwrap();
    assert!(i.apply_all(&events).is_empty());
    assert_eq!(SENT.get(), last);
    assert!(i.lookup.is_none() && i.window_lookup.is_none());
}

/// A window doesn't fill the display it is on, and the display need not be the whole desktop.
#[test]
fn touch_and_pen_land_in_the_streamed_window_wherever_it_is() {
    use rubylight_linux_desktop::Output;
    let area = |left, top, width, height| RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };
    let display = |name: &str, rect| Output {
        name: name.into(),
        rect,
        ..Default::default()
    };
    let (first, second) = (area(0, 0, 1920, 1080), area(1920, 0, 1280, 720));
    let one = [display("one", first)];
    let two = [display("one", first), display("two", second)];
    // Windows of a single display and of two; the last one reaches from one display to the other
    // and further down than it.
    for (outputs, window, on) in [
        (&one[..], area(0, 0, 960, 540), first),
        (&one[..], area(900, 500, 960, 540), first),
        (&two[..], area(100, 200, 640, 480), first),
        (&two[..], area(1700, 300, 1280, 720), second),
    ] {
        let found = Found::new(window, outputs).unwrap();
        assert_eq!(found.on.1, on);
        for kept in [touch_pen::Place::Output, touch_pen::Place::Desktop] {
            let covers = match kept {
                touch_pen::Place::Output => found.on.1,
                touch_pen::Place::Desktop => found.desktop,
            };
            let mut i = Injector::new(WAITING, "auto").unwrap();
            i.set_output("window:0x10010/1234@first");
            i.resume_input();
            i.rect = Some(found.window);
            i.virtual_screen = Some(found.desktop);
            i.window_on = Some(found.on.clone());
            let recorded = i.record_contacts(&found.on.0, kept);
            for (x, y) in [(0., 0.), (0.5, 0.5), (1., 1.)] {
                let contact = |event| Event::Touch {
                    event,
                    id: 1,
                    x,
                    y,
                    pressure: 0.5,
                    major: 0.,
                    minor: 0.,
                    rotation: u16::MAX,
                };
                let stroke = |event| Event::Pen {
                    event,
                    tool: 1,
                    buttons: 0,
                    x,
                    y,
                    pressure: 0.5,
                    rotation: u16::MAX,
                    tilt: u8::MAX,
                    roll: u16::MAX,
                };
                let events = [contact(1), contact(2), stroke(1), stroke(2)];
                assert!(i.apply_all(&events).is_empty());
                let on_desktop = |at: f32, from: i32, to: i32, first: i32, last: i32| {
                    let at = from as f32 + at * (to - from - 1) as f32;
                    at.clamp(first as f32, (last - 1) as f32)
                };
                let wanted = [
                    on_desktop(x, window.left, window.right, covers.left, covers.right),
                    on_desktop(y, window.top, window.bottom, covers.top, covers.bottom),
                ];
                for (device, recorded) in ["touch", "pen"].into_iter().zip(&recorded) {
                    let last = |axis| {
                        let events = recorded.events().into_iter().rev();
                        let mut axes = events.filter(|event| (event.0, event.1) == (3, axis));
                        axes.next().unwrap().2
                    };
                    let (at_x, at_y) = (last(0), last(1));
                    let at = |axis: i32, first: i32, last: i32| {
                        first as f32 + axis as f32 / 65535. * (last - first) as f32
                    };
                    let got = [
                        at(at_x, covers.left, covers.right),
                        at(at_y, covers.top, covers.bottom),
                    ];
                    assert!(
                        (0..2).all(|n| (got[n] - 0.5 - wanted[n]).abs() < 1.),
                        "{device} {kept:?} in {window:?} at {x}, {y}: {got:?}, not {wanted:?}"
                    );
                }
            }
        }
    }
}
