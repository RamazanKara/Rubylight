//! Lossless Scaling's generated frames for the running game, turned on and off from the stream's
//! menu (`GET`/`POST /session/frame-generation`).
//!
//! The choice is kept in the game's own fields, the ones the console edits
//! ([`butterpollo_media_policy::lossless::Choice`]), and changes the game that runs: Lossless
//! Scaling is started or closed ([`crate::lossless`]), and the game's frame cap follows. Only a
//! game whose process the host does not know has to start again first. While a saved choice does
//! not run in the current game, that game's cap does not count on it either ([`as_running`]).
//! When Lossless Scaling does not come up, the switch goes back to Off and says why. A game that
//! the console lets generate its own frames does so again once the switch is off.
//!
//! A stream that gets slower leaves Lossless Scaling as it runs where it can ([`Slower`]), and the
//! game's cap stays half of what it generates up to; a faster one starts it again, in the middle
//! of a stream only once the rate lasted ([`crate::lossless::Session::follow_later`]).
//!
//! A device says on or off and a base frame rate, nothing else: which program runs and what its
//! profile holds are the PC's own settings.
use crate::{
    lossless::{Cause, Slower, State as Worker, Told},
    pc_access,
    process::{RunningApp, Waits},
    state::{Session, Shared},
};
use anyhow::{Context, Result};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    framegen::{LimiterMode, limiter_mode},
    lossless::{Choice, Options, game_generates, options_with_hdr},
    rtsp::Negotiated,
};
use butterpollo_session::{session::Role, state::App};
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

/// How long the answer to "is Lossless Scaling installed" is believed: looking through the Steam
/// libraries takes a moment, and clients ask often.
const INSTALLED_FOR: Duration = Duration::from_secs(30);

/// What the host remembers for the menu's switch.
#[derive(Default)]
pub struct Switch {
    /// One change at a time: each closes or starts Lossless Scaling.
    turn: Mutex<()>,
    /// The app whose saved choice does not run in its current game; 0 for none.
    waits: Arc<AtomicU32>,
    /// The configured path last looked for, when, and whether the program was there.
    installed: Mutex<Option<(String, Instant, bool)>>,
}

/// Where generated frames are in the running game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    Starting,
    On,
    /// Chosen, and running once the game starts again.
    NextStart,
    /// Lossless Scaling does not run for the game; why.
    Failed(Cause),
}
/// Generated frames for the game a device streams.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// The choice saved for the game.
    pub choice: Choice,
    /// The frame rate Lossless Scaling generates up to, in fps.
    pub target_fps: u32,
    /// Whether this PC can hold the game at a base frame rate, and change that one now.
    pub holds_base: bool,
    /// The game is set to generate its own frames, which switching on replaces until it is
    /// switched off again.
    pub replaces_game_frames: bool,
    pub app: String,
}
/// Why there is nothing to switch.
#[derive(Debug)]
pub enum Refused {
    /// The device streams no game of the PC's own ([`pc_access`]).
    Access(pc_access::Refused),
    /// Nothing plays that could take generated frames.
    NoGame,
    NotInstalled,
    Failed(anyhow::Error),
}

/// Whether Lossless Scaling is on this PC. Looks at the disk: not for an async worker.
pub fn installed(h: &Shared) -> bool {
    let path = {
        let config = h.config.read().unwrap_or_else(PoisonError::into_inner);
        config.get("lossless_scaling_path", "").to_owned()
    };
    // A test's PC may have it or not; a test that needs it names its own.
    if cfg!(any(test, feature = "test-support")) && path.is_empty() {
        return false;
    }
    let mut held = locked(&h.frame_generation.installed);
    if let Some((looked_for, at, found)) = held.as_ref()
        && *looked_for == path
        && at.elapsed() < INSTALLED_FOR
    {
        return *found;
    }
    let found = butterpollo_win_io::lossless::program(&path).is_some();
    *held = Some((path, Instant::now(), found));
    found
}

/// `app` for what counts on generated frames now: without them while its saved choice waits for
/// the next start or did not come up.
pub(crate) fn as_running(h: &Shared, mut app: App) -> App {
    let waits = h.frame_generation.waits.load(Ordering::Acquire);
    if waits != 0 && is(&app, waits) {
        let choice = Choice::of(&values(&app));
        Choice {
            enabled: false,
            ..choice
        }
        .write(&mut app.extra);
    }
    app
}

/// The stream `device` plays a game in, its settings and the game's library entry.
struct Played {
    stream: Arc<Session>,
    config: Config,
    app: App,
}
fn played(h: &Shared, device: &str) -> Result<Played, Refused> {
    let stream = pc_access::at_the_pc(h, device)
        .map_err(Refused::Access)?
        .into_iter()
        .find(|stream| stream.launch.role == Role::Stream)
        .ok_or(Refused::Access(pc_access::Refused::NoStream))?;
    let app = crate::stream::library_app(h, &stream.launch).ok_or(Refused::NoGame)?;
    let config = crate::stream::effective_config(h, &stream.launch).map_err(Refused::Failed)?;
    if !installed(h) {
        return Err(Refused::NotInstalled);
    }
    Ok(Played {
        stream,
        config,
        app,
    })
}

pub fn status(h: &Shared, device: &str) -> Result<Status, Refused> {
    describe(h, &played(h, device)?)
}
fn describe(h: &Shared, played: &Played) -> Result<Status, Refused> {
    let choice = Choice::of(&values(&played.app));
    let (state, runs_up_to) = with_running(h, &played.app, |running| {
        if !running.takes_generated_frames() {
            return None;
        }
        if let Some(cause) = running.frame_generation_failed() {
            return Some((State::Failed(cause), None));
        }
        if !choice.enabled {
            return Some((State::Off, None));
        }
        let Some(worker) = generating(running) else {
            return Some((State::NextStart, None));
        };
        Some(match worker.state() {
            Worker::Starting => (State::Starting, worker.target_fps()),
            Worker::On => (State::On, worker.target_fps()),
            Worker::Failed(cause) => (State::Failed(cause), None),
        })
    })
    .flatten()
    .ok_or(Refused::NoGame)?;
    let on = with_choice(
        &played.app,
        Choice {
            enabled: true,
            ..choice
        },
    );
    let target_fps = runs_up_to
        .or_else(|| {
            options(&on, &played.config, &now(&played.stream))
                .and_then(|options| options.profile.target_fps)
        })
        .map_or(0, |fps| fps.round() as u32);
    // The next start of the game sets its cap anew, whoever holds the one of this game.
    let cap_moves = state == State::NextStart || butterpollo_win_io::limiter::can_retarget();
    Ok(Status {
        state,
        choice,
        target_fps,
        holds_base: cap_moves
            && limiter_mode(&played.config) != LimiterMode::Off
            && butterpollo_win_io::limiter::provider_usable(&played.config),
        replaces_game_frames: game_generates(&values(&played.app)),
        app: played.app.name.clone(),
    })
}

/// Saves `choice` for the game `device` plays and applies it to the running game. Closing
/// Lossless Scaling can take seconds: not for an async worker.
pub fn set(h: &Shared, device: &str, choice: Choice) -> Result<Status, Refused> {
    let _turn = locked(&h.frame_generation.turn);
    let mut played = played(h, device)?;
    // A choice for a game that cannot take it is not saved either.
    let before = describe(h, &played)?.state;
    save(h, &played.app, choice).map_err(Refused::Failed)?;
    choice.write(&mut played.app.extra);
    tracing::info!(app = %played.app.name, enabled = choice.enabled, base_fps = ?choice.base_fps, "generated frames were switched from the stream's menu");
    if choice.enabled {
        turn_on(h, &played, matches!(before, State::Off | State::Failed(_)));
    } else {
        turn_off(h, &played);
    }
    describe(h, &played)
}
fn turn_off(h: &Shared, played: &Played) {
    let worker = with_running(h, &played.app, |running| {
        running.set_frame_generation_failed(None);
        running.set_frame_generation_asked(false);
        running.set_frame_generation_waits(None);
        running.take_lossless()
    });
    if let Some(worker) = worker.flatten() {
        worker.stop();
    }
    // Scaling without generated frames stays, when the console asks for it.
    start(h, played);
    follow_cap(h, &played.app);
}
/// `switched`: it was off until now, so a failure turns it off again.
fn turn_on(h: &Shared, played: &Played, switched: bool) {
    let options = options(&played.app, &played.config, &now(&played.stream));
    let state = with_running(h, &played.app, |running| {
        running.set_frame_generation_failed(None);
        if switched {
            running.set_frame_generation_asked(true);
        }
        // One that only scales until somebody presses its hotkey cannot take them up: it is
        // started again, and says that the hotkey is missing.
        let worker = running
            .lossless()
            .filter(|worker| !(switched && worker.only_scales()))?;
        let state = worker.state();
        // Only the base rate changed, or it scaled without generated frames until now.
        let options = options.filter(|_| !matches!(state, Worker::Failed(_)));
        if options.is_some_and(|options| worker.follow(options, Slower::Stays)) {
            hold_back(h, &played.app, running);
        }
        Some(state)
    });
    match state.flatten() {
        // The cap follows as it runs.
        Some(Worker::Starting) => {}
        Some(Worker::On) => follow_cap(h, &played.app),
        Some(Worker::Failed(_)) | None => {
            let old = with_running(h, &played.app, |running| running.take_lossless());
            if let Some(worker) = old.flatten() {
                worker.stop();
            }
            start(h, played);
        }
    }
}
/// Starts Lossless Scaling for the running game as its fields ask, or leaves that to the game's
/// next start where the host does not know its process.
fn start(h: &Shared, played: &Played) {
    let app = &played.app;
    let Some(options) = options(app, &played.config, &now(&played.stream)) else {
        return;
    };
    let generates = options.frame_generation;
    let program = played.config.get("lossless_scaling_path", "").to_owned();
    // Listed before `current_app` is locked, as every owner of that lock does.
    let processes = crate::process::session_processes().unwrap_or_default();
    let started = with_running(h, app, |running| {
        // The game was closed and started again meanwhile, and Lossless Scaling with it.
        if running.lossless().is_some() {
            return true;
        }
        running.set_frame_generation_waits(None);
        if generates {
            hold_back(h, app, running);
        }
        running.start_lossless(app, options, program, processes, told(h, app))
    });
    if started == Some(false) {
        tracing::info!(app = %app.name, "the game's process is not known; Lossless Scaling starts with the game's next start");
    }
}

/// The game's cap waits until Lossless Scaling runs: held at half its rate with nothing in
/// between, the game would be worse than before.
fn hold_back(h: &Shared, app: &App, running: &mut RunningApp) {
    running.set_frame_generation_waits(Some(Waits::new(&h.frame_generation.waits, app.id())));
}

/// What a worker's news change: the cap follows Lossless Scaling as it comes and goes, and one
/// that did not come up since the menu's switch turns that off again.
pub(crate) fn told(h: &Shared, app: &App) -> Told {
    let host = Arc::downgrade(h);
    let app = app.clone();
    Box::new(move |state| {
        let Some(h) = host.upgrade() else { return };
        match state {
            // Again, for a stream that changed.
            Worker::Starting => {
                with_running(&h, &app, |running| {
                    if running.lossless().is_some() {
                        hold_back(&h, &app, running);
                    }
                });
                follow_cap(&h, &app);
            }
            Worker::On => {
                with_running(&h, &app, |running| {
                    running.set_frame_generation_asked(false);
                    running.set_frame_generation_waits(None);
                });
                follow_cap(&h, &app);
            }
            Worker::Failed(cause) => fail(h, &app, *cause),
        }
    })
}
/// [`give_up`] on a thread of its own: ending a worker waits for it, and closing Lossless Scaling
/// takes seconds.
fn fail(h: Shared, app: &App, cause: Cause) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("frame-generation".into())
        .spawn(move || give_up(&h, &app, cause));
    if let Err(error) = spawned {
        tracing::warn!(%error, "generated frames could not be turned off");
    }
}
/// Lossless Scaling does not run for the game any more: its profile goes, the cap opens, and the
/// menu says why. A switch that never took goes back to Off; a choice that worked before is tried
/// again at the game's next start.
fn give_up(h: &Shared, app: &App, cause: Cause) {
    let _turn = locked(&h.frame_generation.turn);
    let ended = with_running(h, app, |running| {
        // Switched again meanwhile: that one's news count.
        let failed =
            |worker: &crate::lossless::Session| matches!(worker.state(), Worker::Failed(_));
        let worker = running.lossless().is_some_and(failed);
        let worker = worker.then(|| running.take_lossless()).flatten()?;
        let switch_off = running.frame_generation_asked();
        running.set_frame_generation_asked(false);
        running.set_frame_generation_failed(Some(cause));
        running.set_frame_generation_waits(None);
        if !switch_off {
            hold_back(h, app, running);
        }
        Some((worker, switch_off))
    });
    let Some((worker, switch_off)) = ended.flatten() else {
        return;
    };
    worker.stop();
    if switch_off {
        let choice = Choice {
            enabled: false,
            ..Choice::of(&values(app))
        };
        if let Err(error) = save(h, app, choice) {
            tracing::warn!(error = %format!("{error:#}"), app = %app.name, "generated frames could not be switched off again");
        }
    }
    follow_cap(h, app);
}

/// A stream begins to show its game: Lossless Scaling generates up to what that stream and its
/// device's screen show, or more when it runs with more already.
pub(crate) fn follow_stream(h: &Shared, stream: &Arc<Session>, shown: &Negotiated) {
    follow(h, stream, shown, None);
}
/// The stream shows its game at another rate now, `picked` in its menu or by Automatic quality or
/// a change of screens. It counts for Lossless Scaling once it lasts.
pub(crate) fn follow_rate(h: &Shared, stream: &Arc<Session>, shown: &Negotiated, picked: bool) {
    follow(h, stream, shown, Some(picked));
}
fn follow(h: &Shared, stream: &Arc<Session>, shown: &Negotiated, midway: Option<bool>) {
    if stream.launch.role != Role::Stream || stream.launch.runs_apart() {
        return;
    }
    let Some(app) = crate::stream::library_app(h, &stream.launch) else {
        return;
    };
    settle(h, &app);
    let Ok(config) = crate::stream::effective_config(h, &stream.launch) else {
        return;
    };
    let Some(options) = options(&app, &config, shown) else {
        return;
    };
    // Several devices watch the game at rates of their own: none changes it for the others.
    if streams_of(h, &app).len() > 1 {
        return;
    }
    let up_to = options.profile.target_fps;
    let cap_moves = with_running(h, &app, |running| {
        let worker = running.lossless()?;
        let slower = match midway {
            Some(false) => Slower::Stays,
            Some(true) | None => Slower::StaysWhenEven,
        };
        if midway.is_some() {
            worker.follow_later(options, slower);
            return None;
        }
        let again = worker.follow(options, slower);
        // The stream began with half of its own rate as the cap.
        let differs = worker.target_fps() != up_to;
        if again {
            hold_back(h, &app, running);
        }
        Some(again || differs)
    });
    if cap_moves.flatten() == Some(true) {
        follow_cap(h, &app);
    }
}
/// The game's Lossless Scaling, unless it only scales and cannot take up generated frames.
fn generating(running: &RunningApp) -> Option<&crate::lossless::Session> {
    running.lossless().filter(|worker| !worker.only_scales())
}
/// Nobody else looks after a game that an earlier run of the host started or that got its choice
/// in the console while it ran, nor after one whose Lossless Scaling failed before the game
/// counted as the running one. The first two wait for the next start, the last is over.
fn settle(h: &Shared, app: &App) {
    let choice = Choice::of(&values(app));
    let found = with_running(h, app, |running| match generating(running) {
        Some(worker) => match worker.state() {
            Worker::Failed(cause) => Some(Some(cause)),
            _ => None,
        },
        None if choice.enabled
            && running.takes_generated_frames()
            && !running.frame_generation_waits() =>
        {
            hold_back(h, app, running);
            Some(None)
        }
        None => None,
    });
    match found.flatten() {
        Some(Some(cause)) => fail(h.clone(), app, cause),
        Some(None) => follow_cap(h, app),
        None => {}
    }
}
/// The rate Lossless Scaling generates up to now for the game `stream` shows, in millihertz; 0
/// when it generates nothing.
pub(crate) fn running_rate_millihz(h: &Shared, stream: &Session) -> u32 {
    crate::stream::library_app(h, &stream.launch)
        .and_then(|app| with_running(h, &app, |running| running.lossless()?.target_fps()))
        .flatten()
        .map_or(0, |fps| (fps * 1000.).round() as u32)
}
/// The game's streams look at its frame cap again, each on its own encode loop.
fn follow_cap(h: &Shared, app: &App) {
    for stream in streams_of(h, app) {
        stream.frame_cap_due.store(true, Ordering::Release);
    }
}
fn streams_of(h: &Shared, app: &App) -> Vec<Arc<Session>> {
    let sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
    sessions
        .active
        .values()
        .filter(|stream| {
            stream.launch.role == Role::Stream
                && !stream.launch.runs_apart()
                && !stream.stopping()
                && is(app, stream.launch.app_id)
        })
        .cloned()
        .collect()
}

/// Whether `id` is the app's. A game keeps the id it was started under while the library gives
/// its app a new one.
fn is(app: &App, id: u32) -> bool {
    app.id() == id || app.aliases.contains(&id)
}
/// What `look` finds in the running game, when that is `app`.
fn with_running<T>(h: &Shared, app: &App, look: impl FnOnce(&mut RunningApp) -> T) -> Option<T> {
    let mut current = h.current_app.lock().unwrap_or_else(PoisonError::into_inner);
    let running = current.as_mut().filter(|running| is(app, running.id))?;
    Some(look(running))
}
/// The stream as it is now, after the changes its device asked for.
fn now(stream: &Session) -> Negotiated {
    let mut shown = stream.effective_config();
    let mode = stream.requested_mode();
    shown.screen_rate_millihz = mode.screen_rate_millihz(&shown);
    mode.apply_to(&mut shown, None);
    shown
}
fn options(app: &App, config: &Config, shown: &Negotiated) -> Option<Options> {
    let up_to = f64::from(shown.generated_fps_millihz()) / 1000.;
    options_with_hdr(&values(app), config, up_to, shown.hdr)
}
fn values(app: &App) -> serde_json::Value {
    serde_json::to_value(app).unwrap_or_default()
}
fn with_choice(app: &App, choice: Choice) -> App {
    let mut app = app.clone();
    choice.write(&mut app.extra);
    app
}
fn save(h: &Shared, app: &App, choice: Choice) -> Result<()> {
    let uuid = app
        .extra
        .get("uuid")
        .and_then(serde_json::Value::as_str)
        .context("the game has no id in the library")?;
    // The save builds on what another program wrote to the library since.
    h.reload_apps();
    h.change_app(uuid, |app| {
        choice.write(&mut app.extra);
        Ok(())
    })
}
fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
