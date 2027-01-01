//! Displays through `wlr-output-management`: sway, Hyprland, niri, river, COSMIC and others.
use crate::{
    Output,
    heads::{APPLY, Change, Head, Mode, from_output, name_primary, nearest},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::ObjectId,
    delegate_noop, event_created_child,
    protocol::wl_registry::{self, WlRegistry},
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

struct KnownHead {
    proxy: ZwlrOutputHeadV1,
    head: Head,
    modes: Vec<ZwlrOutputModeV1>,
    current: Option<ObjectId>,
}
struct KnownMode {
    proxy: ZwlrOutputModeV1,
    mode: Mode,
    preferred: bool,
}
/// How long a layout may keep changing, and a change that was taken may be on its way.
const SETTLE: Duration = Duration::from_millis(500);
/// A `Done` that is missing for this long does not come any more.
const OVERDUE: Duration = Duration::from_millis(300);
/// The outputs of a changed layout arrive together: after this long without another, all are here.
const QUIET: Duration = Duration::from_millis(30);
/// Outputs that have not changed by then stay as they are.
const SAME: Duration = Duration::from_millis(100);
/// The list of displays and the outputs come over two connections. This long one may be ahead before
/// the outputs are read again.
const AHEAD: Duration = Duration::from_millis(10);
/// How often Hyprland is asked for a frame while it has not answered.
const FRAME: Duration = Duration::from_millis(50);

/// What the compositor said last, complete as of `serial`.
#[derive(Default)]
struct State {
    manager: Option<ZwlrOutputManagerV1>,
    heads: Vec<KnownHead>,
    modes: Vec<KnownMode>,
    serial: u32,
    published: Vec<Head>,
    /// When the last event came that no `Done` has followed yet.
    pending: Option<Instant>,
    /// What Hyprland took without an answer, and will still do.
    queued: Vec<Change>,
    /// The displays that went off with the one they mirror, and that one.
    mirrors: Vec<(String, String)>,
    closed: bool,
}
impl State {
    fn read(&self) -> Vec<Head> {
        let mode = |id: &ObjectId| self.modes.iter().find(|mode| mode.proxy.id() == *id);
        let mut heads: Vec<Head> = self
            .heads
            .iter()
            .map(|known| {
                let own: Vec<_> = known.modes.iter().filter_map(|m| mode(&m.id())).collect();
                let current = known.current.as_ref().and_then(mode).map(|mode| mode.mode);
                Head {
                    modes: own.iter().map(|mode| mode.mode).collect(),
                    preferred: own.iter().find(|m| m.preferred).map(|m| m.mode),
                    // A custom mode is not among the head's own.
                    mode: current.filter(|_| known.head.enabled),
                    ..known.head.clone()
                }
            })
            .collect();
        name_primary(&mut heads);
        heads
    }
    fn publish(&mut self) {
        self.pending = None;
        self.published = self.read();
    }
    fn lists(&self, outputs: &[Output]) -> bool {
        let listed = |name: &str| self.published.iter().any(|head| head.name == name);
        outputs
            .iter()
            // Hyprland's stand-in while there is no display.
            .all(|output| output.name == "FALLBACK" || listed(&output.name))
    }
}
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}
impl Shared {
    /// Waits until `met`, the compositor leaves or `timeout` is over.
    fn wait(&self, timeout: Duration, met: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        let end = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let now = Instant::now();
            if state.pending.is_some_and(|last| last + OVERDUE <= now) {
                state.publish();
            }
            if state.closed || now >= end || met(&state) {
                return state;
            }
            let next = state.pending.map_or(end, |last| end.min(last + OVERDUE));
            state = self
                .changed
                .wait_timeout(state, next.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}
struct Watcher(Arc<Shared>);
impl Watcher {
    fn with<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        change(&mut self.0.state.lock().unwrap_or_else(PoisonError::into_inner))
    }
    fn update(&self, change: impl FnOnce(&mut State)) {
        self.with(|state| {
            state.pending = Some(Instant::now());
            change(state);
        });
    }
    fn head(&self, proxy: &ZwlrOutputHeadV1, change: impl FnOnce(&mut KnownHead)) {
        self.update(|state| {
            if let Some(known) = state.heads.iter_mut().find(|k| k.proxy == *proxy) {
                change(known);
            }
        });
    }
}
impl Dispatch<WlRegistry, ()> for Watcher {
    fn event(
        this: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "zwlr_output_manager_v1"
        {
            let manager = registry.bind(name, version.min(4), queue, ());
            this.with(|state| state.manager = Some(manager));
        }
    }
}
impl Dispatch<ZwlrOutputManagerV1, ()> for Watcher {
    fn event(
        this: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => this.update(|state| {
                state.heads.push(KnownHead {
                    proxy: head,
                    head: Head {
                        scale: 1.,
                        ..Default::default()
                    },
                    modes: vec![],
                    current: None,
                });
            }),
            zwlr_output_manager_v1::Event::Done { serial } => {
                this.with(|state| {
                    state.serial = serial;
                    state.publish();
                });
                this.0.changed.notify_all();
            }
            zwlr_output_manager_v1::Event::Finished => {
                this.with(|state| state.closed = true);
                this.0.changed.notify_all();
            }
            _ => {}
        }
    }
    event_created_child!(Watcher, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}
impl Dispatch<ZwlrOutputHeadV1, ()> for Watcher {
    fn event(
        this: &mut Self,
        proxy: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event;
        if matches!(event, Event::Finished) {
            this.update(|state| state.heads.retain(|known| known.proxy != *proxy));
            if proxy.version() >= 3 {
                proxy.release();
            }
            return;
        }
        this.head(proxy, |known| match event {
            Event::Name { name } => known.head.name = name,
            Event::Description { description } => known.head.description = description,
            Event::Make { make } => known.head.make = make,
            Event::Model { model } => known.head.model = model,
            Event::SerialNumber { serial_number } => known.head.serial = serial_number,
            Event::Mode { mode } => known.modes.push(mode),
            Event::Enabled { enabled } => known.head.enabled = enabled != 0,
            Event::CurrentMode { mode } => known.current = Some(mode.id()),
            Event::Position { x, y } => known.head.position = (x, y),
            Event::Transform { transform } => {
                known.head.transform = match transform {
                    WEnum::Value(value) => value as u32,
                    WEnum::Unknown(value) => value,
                }
            }
            Event::Scale { scale } => known.head.scale = scale,
            _ => {}
        });
    }
    event_created_child!(Watcher, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}
impl Dispatch<ZwlrOutputModeV1, ()> for Watcher {
    fn event(
        this: &mut Self,
        proxy: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_mode_v1::Event;
        this.update(|state| {
            if matches!(event, Event::Finished) {
                state.modes.retain(|known| known.proxy != *proxy);
                for head in &mut state.heads {
                    head.modes.retain(|mode| mode != proxy);
                }
                if proxy.version() >= 3 {
                    proxy.release();
                }
                return;
            }
            let at = state.modes.iter().position(|known| known.proxy == *proxy);
            let at = at.unwrap_or_else(|| {
                state.modes.push(KnownMode {
                    proxy: proxy.clone(),
                    mode: Mode::default(),
                    preferred: false,
                });
                state.modes.len() - 1
            });
            let known = &mut state.modes[at];
            match event {
                Event::Size { width, height } => {
                    (known.mode.width, known.mode.height) = (width as u32, height as u32);
                }
                Event::Refresh { refresh } => known.mode.refresh_mhz = refresh as u32,
                Event::Preferred => known.preferred = true,
                _ => {}
            }
        });
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Taken,
    Refused,
    Outdated,
}
impl Dispatch<ZwlrOutputConfigurationV1, mpsc::Sender<Outcome>> for Watcher {
    fn event(
        this: &mut Self,
        proxy: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        done: &mpsc::Sender<Outcome>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let outcome = match event {
            zwlr_output_configuration_v1::Event::Succeeded => Outcome::Taken,
            zwlr_output_configuration_v1::Event::Cancelled => Outcome::Outdated,
            _ => Outcome::Refused,
        };
        proxy.destroy();
        this.with(|state| {
            // Hyprland answers for all it has taken at once.
            state.queued.clear();
            let _ = done.send(outcome);
        });
    }
}
delegate_noop!(Watcher: ignore ZwlrOutputConfigurationHeadV1);

struct Link {
    shared: Arc<Shared>,
    connection: Connection,
    queue: QueueHandle<Watcher>,
}
static LINK: crate::discovery::Discovery<Link> = crate::discovery::Discovery::new();

fn link() -> Result<Arc<Link>> {
    LINK.get(
        Instant::now() + Duration::from_millis(250),
        |link| {
            !link
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .closed
        },
        open_link,
    )
}
fn open_link() -> Result<Arc<Link>> {
    discover(crate::connect()?)
}
fn discover(connection: Connection) -> Result<Arc<Link>> {
    let mut events = connection.new_event_queue();
    let queue = events.handle();
    connection.display().get_registry(&queue, ());
    let shared = Arc::new(Shared {
        state: Mutex::default(),
        changed: Condvar::new(),
    });
    let mut watcher = Watcher(shared.clone());
    // Globals, then the heads with their modes.
    events.roundtrip(&mut watcher)?;
    if watcher.with(|state| state.manager.is_none()) {
        bail!("the compositor has no wlr-output-management");
    }
    events.roundtrip(&mut watcher)?;
    let link = Arc::new(Link {
        shared: shared.clone(),
        connection,
        queue,
    });
    std::thread::Builder::new()
        .name("displays".into())
        .spawn(move || {
            while events.blocking_dispatch(&mut watcher).is_ok() {}
            watcher.with(|state| state.closed = true);
            shared.changed.notify_all();
        })?;
    Ok(link)
}
pub(crate) fn available() -> bool {
    link().is_ok()
}
/// Hyprland tells `wlr-output-management` of a changed display late, with the values from before, or
/// not at all, and ends none of it with a `Done`. Only its list of displays is right; their state
/// is what the outputs have.
#[derive(Clone, Copy)]
struct Hyprland<'a> {
    outputs: &'a crate::Shared,
    /// Has it draw a frame.
    draw: &'a dyn Fn() -> Result<()>,
    /// The displays that mirror another one, and that one. They have no output.
    mirrors: &'a dyn Fn() -> Result<Vec<(String, String)>>,
    /// How long it may take to answer.
    patience: Duration,
}
impl Shared {
    /// The state and the outputs, once every output is listed. A new display has its output first;
    /// one that is gone may have it a moment longer.
    fn listed(&self, outputs: &crate::Shared) -> (MutexGuard<'_, State>, Vec<Output>) {
        let end = Instant::now() + SETTLE;
        loop {
            let now = outputs.lock().outputs.clone();
            let state = self.wait(AHEAD, |state| state.lists(&now));
            if state.closed || state.lists(&now) || Instant::now() >= end {
                return (state, now);
            }
        }
    }
}
fn hyprland() -> bool {
    crate::desktop_names().iter().any(|name| name == "hyprland")
}
pub(crate) fn heads() -> Result<Vec<Head>> {
    let link = link()?;
    if hyprland() {
        let (state, outputs) = link.shared.listed(&*crate::watch()?);
        return Ok(as_shown(&state.published, &outputs));
    }
    let state = link.shared.state.lock();
    Ok(state
        .unwrap_or_else(PoisonError::into_inner)
        .published
        .clone())
}
pub(crate) fn apply(plan: &crate::heads::Plan<'_>) -> Result<()> {
    let link = link()?;
    if !hyprland() {
        return apply_on(&link, None, plan);
    }
    let hyprland = Hyprland {
        outputs: &*crate::watch()?,
        draw: &crate::windows::hyprland_draw,
        mirrors: &crate::windows::hyprland_mirrors,
        patience: APPLY,
    };
    apply_on(&link, Some(hyprland), plan)
}
/// `heads` in the state that `outputs` have. A display without an output is off.
fn as_shown(heads: &[Head], outputs: &[Output]) -> Vec<Head> {
    let mut heads: Vec<Head> = heads
        .iter()
        .map(|head| {
            let Some(output) = outputs.iter().find(|output| output.name == head.name) else {
                return Head {
                    enabled: false,
                    mode: None,
                    primary: false,
                    ..head.clone()
                };
            };
            let now = from_output(output);
            // The listed mode, which can be a rounding apart.
            let listed = now.mode.and_then(|mode| listed(&head.modes, mode));
            Head {
                enabled: true,
                mode: listed.or(now.mode),
                position: now.position,
                scale: now.scale,
                transform: now.transform,
                primary: false,
                ..head.clone()
            }
        })
        .collect();
    name_primary(&mut heads);
    heads
}
fn listed(modes: &[Mode], wanted: Mode) -> Option<Mode> {
    nearest(modes, wanted).filter(|mode| mode.refresh_mhz.abs_diff(wanted.refresh_mhz) <= 5)
}
/// Whether `outputs` have all that `changes` ask for. If not `exact`, as far as Hyprland does it: it
/// rounds a scale that does not fit the display, and up to 0.55 it does not switch between refresh
/// rates less than 1 Hz apart.
fn in_force(changes: &[Change], outputs: &[Output], exact: bool) -> bool {
    changes.iter().all(|change| {
        let Some(output) = outputs.iter().find(|output| output.name == change.name) else {
            return change.enabled == Some(false);
        };
        let now = from_output(output);
        let near = |wanted: &Mode| {
            now.mode.is_some_and(|mode| {
                (mode.width, mode.height) == (wanted.width, wanted.height)
                    && mode.refresh_mhz.abs_diff(wanted.refresh_mhz) < 1000
            })
        };
        let asked = Change {
            scale: change.scale.filter(|_| exact),
            mode: change.mode.filter(|mode| exact || !near(mode)),
            // An output does not tell of these.
            primary: None,
            hdr: None,
            native_sdr: false,
            ..change.clone()
        };
        asked.met_by(&now)
    })
}
/// Waits until the outputs, which were `seen` before, have what was asked for, as far as
/// Hyprland does it. Anything else that is missing is an error.
fn arrive(outputs: &crate::Shared, changes: &[Change], mut seen: Vec<Output>) -> Result<()> {
    let end = Instant::now() + SETTLE;
    let mut rest = Instant::now() + SAME;
    loop {
        let now = outputs.wait_until(rest, |now| *now != seen || in_force(changes, now, true));
        if let Some(now) = now {
            if in_force(changes, &now, true) {
                return Ok(());
            }
            seen = now;
            rest = end.min(Instant::now() + QUIET);
        } else if in_force(changes, &seen, false) {
            tracing::info!(
                ?changes,
                "Hyprland gave a display another scale or refresh rate"
            );
            return Ok(());
        } else {
            ensure!(
                rest < end,
                "Hyprland took a display change but did not carry it out"
            );
            rest = end;
        }
    }
}
/// Hyprland makes a change with the next frame it draws, and draws none while nothing moves.
fn answer(outcome: &mpsc::Receiver<Outcome>, hyprland: Option<Hyprland<'_>>) -> Result<Outcome> {
    let end = Instant::now() + hyprland.map_or(APPLY, |hyprland| hyprland.patience);
    loop {
        let drawn = hyprland.map_or(Ok(()), |hyprland| (hyprland.draw)());
        let left = end.saturating_duration_since(Instant::now());
        let wait = hyprland.map_or(left, |_| left.min(FRAME));
        match outcome.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Timeout) if wait < left => {}
            answer => {
                return answer.with_context(|| match drawn {
                    Ok(()) => "the compositor did not answer a display change".to_owned(),
                    Err(error) => format!(
                        "the compositor did not answer a display change, nor draw: {error:#}"
                    ),
                });
            }
        }
    }
}
/// `heads` with what Hyprland will still do to them.
fn to_come(mut heads: Vec<Head>, queued: &[Change]) -> Vec<Head> {
    for change in queued {
        if let Some(head) = heads.iter_mut().find(|head| head.name == change.name) {
            head.enabled = change.enabled.unwrap_or(head.enabled);
            head.mode = change.mode.or(head.mode);
            head.position = change.position.unwrap_or(head.position);
            head.scale = change.scale.unwrap_or(head.scale);
            head.transform = change.transform.unwrap_or(head.transform);
        }
    }
    for head in &mut heads {
        head.primary = false;
    }
    name_primary(&mut heads);
    heads
}
/// Switches off what mirrors a display that `changes` switch off: left alone, a mirror becomes a
/// display of its own then. They are kept in mind for `mirrors_back`.
fn mirrors_off(state: &mut State, hyprland: Hyprland<'_>, changes: &mut Vec<Change>) {
    let off = |name: &str| {
        let mut all = changes.iter();
        all.any(|change| change.name == name && change.enabled == Some(false))
    };
    if changes.iter().all(|change| !off(&change.name)) {
        return;
    }
    let mut all = (hyprland.mirrors)().unwrap_or_else(|error| {
        tracing::warn!(error = %format!("{error:#}"), "Hyprland did not say which displays mirror others; they may stay on");
        vec![]
    });
    all.retain(|(_, shown)| off(shown));
    changes.extend(all.iter().map(|(mirror, _)| Change {
        enabled: Some(false),
        ..Change::of(mirror)
    }));
    state.mirrors.retain(|known| !all.contains(known));
    state.mirrors.append(&mut all);
}
/// Switches the mirrors on again whose display is on. In one change with that display, Hyprland may
/// do the mirror first, find nothing to mirror, and make it a display of its own.
fn mirrors_back(link: &Link, hyprland: Hyprland<'_>) -> Result<()> {
    let shared = &link.shared;
    if shared.wait(Duration::ZERO, |_| true).mirrors.is_empty() {
        return Ok(());
    }
    let (mut state, outputs) = shared.listed(hyprland.outputs);
    let shown = |(_, shown): &(String, String)| outputs.iter().any(|now| now.name == *shown);
    if !state.mirrors.iter().any(shown) {
        return Ok(());
    }
    // Hyprland may have done it itself, when it read its configuration again.
    let there = (hyprland.mirrors)().unwrap_or_default();
    state.mirrors.retain(|known| !there.contains(known));
    let due = |name: &str| {
        let mut all = state.mirrors.iter();
        all.any(|pair| pair.0 == name && shown(pair))
    };
    let back: Vec<_> = state
        .heads
        .iter()
        .filter(|known| due(&known.head.name))
        .collect();
    if back.is_empty() {
        return Ok(());
    }
    let manager = state.manager.as_ref().context("the compositor left")?;
    let (done, outcome) = mpsc::channel();
    let configuration = manager.create_configuration(state.serial, &link.queue, done);
    for known in back {
        configure(link, &state, &configuration, known, true, None)?;
    }
    configuration.apply();
    link.connection.flush()?;
    state.mirrors.retain(|pair| !shown(pair));
    drop(state);
    // A mirror has no output that could tell more.
    let answer = answer(&outcome, Some(hyprland)).context("mirrors were not switched on again")?;
    ensure!(
        answer == Outcome::Taken,
        "Hyprland refused to switch mirrors on again"
    );
    Ok(())
}
/// Hyprland makes a change it has not answered with its next frame, whenever that is. After a launch
/// that failed over it, the PC's own displays would go off: those it would switch off get their
/// state from `before` again. The rest may still come, as the layout from before a stream must.
/// Says so if the answer has come after all.
fn unanswered(
    link: &Link,
    hyprland: Hyprland<'_>,
    outcome: &mpsc::Receiver<Outcome>,
    changes: &[Change],
    before: &[Head],
) -> Result<Option<Outcome>> {
    let mut state = link
        .shared
        .state
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Ok(late) = outcome.try_recv() {
        return Ok(Some(late));
    }
    let off = |name: &str| {
        let mut all = changes.iter();
        all.any(|change| change.name == name && change.enabled == Some(false))
    };
    let stays = changes.iter().filter(|change| !off(&change.name)).cloned();
    state.queued.extend(stays);
    state.queued.retain(|change| !off(&change.name));
    state.mirrors.retain(|(mirror, _)| !off(mirror));
    if changes.iter().all(|change| !off(&change.name)) {
        return Ok(None);
    }
    let manager = state.manager.as_ref().context("the compositor left")?;
    let (done, _) = mpsc::channel();
    let configuration = manager.create_configuration(state.serial, &link.queue, done);
    for known in state.heads.iter().filter(|known| off(&known.head.name)) {
        let name = &known.head.name;
        let old = before
            .iter()
            .find(|head| head.name == *name && head.enabled);
        // A mirror has no state of its own.
        let old = old.map_or(Change::of(name), |head| Change {
            mode: head.mode,
            position: Some(head.position),
            scale: Some(head.scale),
            transform: Some(head.transform),
            ..Change::of(name)
        });
        configure(link, &state, &configuration, known, true, Some(&old))?;
    }
    configuration.apply();
    drop(state);
    link.connection.flush()?;
    (hyprland.draw)()?;
    Ok(None)
}
fn apply_on(
    link: &Link,
    hyprland: Option<Hyprland<'_>>,
    plan: &crate::heads::Plan<'_>,
) -> Result<()> {
    // A display that comes or goes meanwhile outdates the configuration.
    for _ in 0..4 {
        let (done, outcome) = mpsc::channel();
        let (serial, before, outputs, changes) = {
            // Events before Done belong to the next serial. Never submit
            // their head objects under the previous serial. Hyprland has no
            // use for the serial, and sends no Done.
            let (mut state, outputs) = match hyprland {
                Some(hyprland) => {
                    let (state, outputs) = link.shared.listed(hyprland.outputs);
                    (state, Some(outputs))
                }
                None => {
                    let settled = |state: &State| state.pending.is_none();
                    (link.shared.wait(SETTLE, settled), None)
                }
            };
            if state.closed || (outputs.is_none() && state.pending.is_some()) {
                bail!("the displays kept changing while the layout was applied");
            }
            let before = match &outputs {
                Some(outputs) => as_shown(&state.published, outputs),
                None => state.published.clone(),
            };
            let mut changes = plan(&before)?;
            if !state.queued.is_empty() {
                // In force now, but not for long.
                let mut later = plan(&to_come(before.clone(), &state.queued))?;
                later.retain(|later| changes.iter().all(|change| change.name != later.name));
                changes.append(&mut later);
            }
            if let (Some(hyprland), Some(outputs)) = (hyprland, &outputs) {
                // `mirrors_back` sees to these, even if one is a display of its own for a moment.
                let on = |name: &str| {
                    let change = changes.iter().find(|change| change.name == name);
                    let stays = outputs.iter().any(|output| output.name == name);
                    change.and_then(|change| change.enabled).unwrap_or(stays)
                };
                let back = state.mirrors.iter().filter(|(_, shown)| on(shown));
                let back: Vec<_> = back.map(|(mirror, _)| mirror.clone()).collect();
                changes.retain(|change| !back.contains(&change.name));
                if changes.is_empty() {
                    drop(state);
                    return mirrors_back(link, hyprland);
                }
                mirrors_off(&mut state, hyprland, &mut changes);
            }
            if changes.is_empty() {
                return Ok(());
            }
            let manager = state.manager.as_ref().context("the compositor left")?;
            let configuration = manager.create_configuration(state.serial, &link.queue, done);
            for known in &state.heads {
                let change = changes.iter().find(|change| change.name == known.head.name);
                let on = match change.and_then(|change| change.enabled) {
                    Some(on) => on,
                    None if outputs.is_none() => known.head.enabled,
                    // Hyprland leaves a display alone that is not mentioned. Whether it is on,
                    // `known` may have wrong.
                    None if change.is_none() => continue,
                    // A change is left only for a display that is on.
                    None => true,
                };
                configure(link, &state, &configuration, known, on, change)?;
            }
            configuration.apply();
            (state.serial, before, outputs, changes)
        };
        link.connection.flush()?;
        let answer = match (answer(&outcome, hyprland), hyprland) {
            (Err(error), Some(hyprland)) => {
                match unanswered(link, hyprland, &outcome, &changes, &before) {
                    Ok(late) => late.ok_or(error)?,
                    Err(left) => return Err(error.context(format!("{left:#}"))),
                }
            }
            (answer, _) => answer?,
        };
        match answer {
            Outcome::Taken => {
                if let (Some(hyprland), Some(outputs)) = (hyprland, outputs) {
                    arrive(hyprland.outputs, &changes, outputs)?;
                    return mirrors_back(link, hyprland);
                }
                // The change is reported as events of its own; what follows reads them.
                drop(link.shared.wait(SETTLE, |state| {
                    changes.iter().all(|change| {
                        state
                            .published
                            .iter()
                            .find(|head| head.name == change.name)
                            .is_none_or(|head| change.enabled.is_none_or(|on| on == head.enabled))
                    })
                }));
                return Ok(());
            }
            Outcome::Refused => bail!("the compositor refused the display layout"),
            Outcome::Outdated => {
                drop(link.shared.wait(SETTLE, |state| state.serial != serial));
            }
        }
    }
    bail!("the displays kept changing while the layout was applied")
}
fn configure(
    link: &Link,
    state: &State,
    configuration: &ZwlrOutputConfigurationV1,
    known: &KnownHead,
    on: bool,
    change: Option<&Change>,
) -> Result<()> {
    if !on {
        configuration.disable_head(&known.proxy);
        return Ok(());
    }
    let head = configuration.enable_head(&known.proxy, &link.queue, ());
    let Some(change) = change else {
        return Ok(());
    };
    if let Some(wanted) = change.mode {
        let own: Vec<_> = known
            .modes
            .iter()
            .filter_map(|mode| state.modes.iter().find(|known| known.proxy == *mode))
            .collect();
        let modes: Vec<Mode> = own.iter().map(|mode| mode.mode).collect();
        let near = listed(&modes, wanted);
        match near.and_then(|near| own.iter().find(|mode| mode.mode == near)) {
            Some(mode) => head.set_mode(&mode.proxy),
            None => head.set_custom_mode(
                wanted.width as i32,
                wanted.height as i32,
                wanted.refresh_mhz as i32,
            ),
        }
    }
    if let Some((x, y)) = change.position {
        head.set_position(x, y);
    }
    if let Some(scale) = change.scale {
        head.set_scale(scale);
    }
    if let Some(turn) = change
        .transform
        .and_then(|turn| wayland_client::protocol::wl_output::Transform::try_from(turn).ok())
    {
        head.set_transform(turn);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
