//! Ending streams and games: who may close the running game, what a quit means for a co-op player,
//! and waiting for a stream that still closes.

use crate::{
    device_access::same_device,
    launch::remote_game,
    state::{AppStop, Sessions, Shared},
    workstation::games::IsolatedStart,
};
use anyhow::Result;
use butterpollo_session::session::Role;
use std::{
    sync::{Mutex, PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

/// Also said while a device that pressed Continue here is about to take the game.
pub const QUIT_REFUSED: &str =
    "This game belongs to another device. Quit it there or on the PC, or try again in a moment.";

/// A remote session, private compositor or Continue Here claim protects the
/// owner's game. The `cancel` request answers this with a 403.
pub fn terminate_refused(h: &Shared, client: &str) -> bool {
    let Some(game) = remote_game(h) else {
        return false;
    };
    if !same_device(&game.owner, client)
        && (h.device_guests.guest_id(h, client).is_some()
            || h.device_guests.quit_restricted_in(&game.generation, client))
    {
        return true;
    }
    let remote_active = !h.monitors.lock().unwrap().is_empty()
        || h.sessions
            .lock()
            .unwrap()
            .active
            .values()
            .any(|s| !s.stopping() && s.launch.role != Role::Stream);
    #[cfg(target_os = "linux")]
    let remote_active = remote_active || butterpollo_win_io::process::gamescope::reserved();
    (remote_active && !same_device(&game.owner, client)) || h.claimed_by_other(client)
}
/// Unplug the controllers that streams which ended still park, except those in `kept`, and wait
/// until XInput shows them gone: so a new Nucleus Co-op session's players take the first free
/// slots (#56), and a background game reads none but its own. `kept` always has a pending
/// launch's controllers, which Nightjar prepares before its stream takes them, and a running
/// stream's, which its control stream takes only at its first input (or never, when its injector
/// failed); a superseded or ended stream is stopping or gone. Nothing to do, and XInput isn't
/// read, when nothing is parked.
pub(crate) fn release_parked_pads(
    h: &Shared,
    kept: &std::collections::BTreeSet<String>,
) -> Result<()> {
    use butterpollo_win_io::nucleus::pads;
    if !h.controller_sessions.parked(kept) {
        return Ok(());
    }
    let release = || {
        h.controller_sessions
            .release_parked(pads::RETIRE_TIMEOUT, kept)
    };
    #[cfg(windows)]
    return pads::released(&mut pads::System::open()?, release);
    // evdev, UHID and macOS have no numbered XInput slots to wait for.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    release().map(|_| ())
}
/// Stop just this player's stream. The co-op slot stays available for a
/// reconnect. A private game ends only for an explicit Quit.
fn stop_player(h: &Shared, player: &crate::nucleus::PlayerLaunch, keep_game: bool) {
    let canceled = h
        .sessions
        .lock()
        .unwrap()
        .stop_separate(&player.client, &player.id);
    drop(canceled);
    if player.background && !keep_game {
        h.nucleus.end(player.session);
    }
}

/// A queued Quit keeps the original launch even if RTSP has already stopped.
/// Moonlight can also quit a vacated game when the device has no other stream
/// or foreground game. WebRTC can be switching back to it, so it never does.
/// The caller holds `launch_transition`.
fn quit_nucleus_player(
    h: &Shared,
    client: &str,
    keep_game: bool,
    vacated: bool,
    target: Option<&QuitTarget>,
) -> Option<Vec<String>> {
    let now = h.nucleus.player_launches();
    let players = if let Some(target) = target {
        if target.player_changed(&now, client) {
            return Some(Vec::new());
        }
        &target.players
    } else {
        &now
    };
    let stream = target.and_then(QuitTarget::stream_id);
    if let Some(player) = players
        .iter()
        .find(|p| p.client == client && p.held && stream.is_none_or(|id| p.id == id))
    {
        stop_player(h, player, keep_game);
        return Some(vec![player.id.clone()]);
    }
    // A seat removed before its last stream goes away cannot authorize a
    // foreground Quit. Nor does an unrelated stream mean a retained slot.
    let sessions = h.sessions.lock().unwrap();
    let mut other = false;
    for launch in sessions
        .pending
        .values()
        .chain(sessions.active.values().map(|s| &s.launch))
    {
        if launch.role == Role::Stream && launch.client.uuid == client {
            if launch.nucleus.is_some() && stream.is_none_or(|id| launch.id == id) {
                return Some(Vec::new());
            }
            other = true;
        }
    }
    drop(sessions);
    if other || !vacated {
        return None;
    }
    quit_vacated_background(h, client, keep_game)
}
/// The quit of a client that streams nothing: it ends the background stream it stepped away
/// from, unless it owns the host's app, which Moonlight shows it as running and so quits. No
/// stream is left to stop.
pub(crate) fn quit_vacated_background(
    h: &Shared,
    client: &str,
    keep_game: bool,
) -> Option<Vec<String>> {
    if remote_game(h).is_some_and(|game| same_device(&game.owner, client)) {
        return None;
    }
    let session = h.nucleus.background_of(client)?;
    if keep_game {
        return Some(Vec::new());
    }
    tracing::info!(
        client,
        session,
        "a quit ends the device's background stream, whose stream had already ended"
    );
    h.nucleus.end(session);
    Some(Vec::new())
}
/// The native End session, Close game (or Disconnect, `disconnect`) of a Nucleus Co-op player,
/// who owns no host session: [`quit_nucleus_player`], waiting up to five seconds for its streams.
/// Or of a background game in its own Windows session.
/// False when it did nothing; `Busy` while a launch holds the launch lock, as the session's own
/// actions answer.
pub fn quit_nucleus_stream(
    h: &Shared,
    client: &str,
    disconnect: bool,
) -> Result<bool, butterpollo_session::session_state::Refusal> {
    let target = QuitTarget::capture(h).ok_or(butterpollo_session::session_state::Refusal::Busy)?;
    if target.quit_isolated(h, client, disconnect) {
        return Ok(true);
    }
    quit_nucleus_stream_at(h, client, disconnect, Some(&target))
}

pub(crate) fn quit_nucleus_stream_at(
    h: &Shared,
    client: &str,
    disconnect: bool,
    target: Option<&QuitTarget>,
) -> Result<bool, butterpollo_session::session_state::Refusal> {
    let _transition = h.transition()?;
    if target.is_some_and(|target| !target.matches(h)) {
        return Ok(true);
    }
    let Some(ids) = quit_nucleus_player(h, client, disconnect, true, target) else {
        return Ok(false);
    };
    if !wait_for_teardown(&h.sessions, &ids, Duration::from_secs(5)) {
        tracing::warn!(client, "a co-op player's streams did not stop within 5 s");
    }
    Ok(true)
}
/// What `stop_streams` did.
#[derive(Debug, PartialEq, Eq)]
pub enum StopStreams {
    Stopped,
    /// The client may not terminate the app (see `terminate_refused`); nothing was stopped.
    Refused,
    /// A stream worker outlived the wait.
    TimedOut,
}
/// The device can have both a desktop game and a game in a separate
/// Windows session. Decide which it means before a worker can be delayed.
/// Once its stream is gone, an owner sees its desktop game as running.
fn isolated_target(h: &crate::state::Host, owner: Option<&str>) -> Option<IsolatedStart> {
    let start = h.background_games.get()?.latest_start()?;
    if start.opening {
        return Some(start);
    }
    let sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
    let mut other = false;
    for launch in sessions
        .pending
        .values()
        .chain(sessions.active.values().map(|s| &s.launch))
    {
        if launch.role == Role::Stream && launch.client.uuid == start.client {
            if launch.isolated && launch.id == start.id {
                return Some(start);
            }
            other = true;
        }
    }
    (!other && !owner.is_some_and(|owner| same_device(owner, &start.client))).then_some(start)
}

/// Stop every non-Nucleus host stream, and the running app with them when `terminate_app` names
/// the client asking. Remote Monitor, InputOnly, and Nucleus Co-op/background sessions stay.
pub fn stop_streams(h: &Shared, terminate_app: Option<&str>) -> StopStreams {
    if let Some(client) = terminate_app {
        return stop_streams_for(h, client, true);
    }
    let _transition = h.launch_transition.lock().unwrap();
    stop_host_streams_locked(h, None)
}

fn has_active_nucleus_stream(h: &Shared, client: &str) -> bool {
    let sessions = h.sessions.lock().unwrap();
    sessions
        .pending
        .values()
        .chain(sessions.active.values().map(|s| &s.launch))
        .any(|l| l.role == Role::Stream && l.client.uuid == client && l.nucleus.is_some())
}

fn switch_refused(h: &Shared, client: &str, stop_app: bool) -> bool {
    if stop_app {
        return terminate_refused(h, client);
    }
    // A browser switch stops GameStream before it attempts the new launch.
    // Don't evict the owner or their admitted guests for an incompatible switch.
    #[cfg(target_os = "linux")]
    if butterpollo_win_io::process::gamescope::reserved()
        && (terminate_refused(h, client)
            || h.sessions.lock().unwrap().held_by_other(
                Role::Stream,
                butterpollo_session::session::Transport::GameStream,
                client,
            ))
    {
        return true;
    }
    let sessions = h.sessions.lock().unwrap();
    sessions.held_by_other(
        Role::Stream,
        butterpollo_session::session::Transport::WebRtc,
        client,
    )
}

/// Binds a destructive request to the game at receipt, before it waits for an
/// actor, worker or launch transition. A failed switch can restore even the
/// *same* generation, so the count of returns is part of the identity.
#[derive(Debug)]
pub struct QuitTarget {
    generation: Option<String>,
    owner: Option<String>,
    returns: u64,
    /// A menu or WebRTC session can act only for its own live stream.
    stream: Option<String>,
    /// The one separate game, if its device's Quit means that game.
    isolated: Option<IsolatedStart>,
    /// Includes slots retained after their stream disappears.
    players: Vec<crate::nucleus::PlayerLaunch>,
    /// Which devices' untargeted Cancels still referred to this co-op game.
    last_coop: std::collections::BTreeSet<String>,
    /// Only this preparation, if any, can be cancelled by the queued request.
    preparing: Option<(
        String,
        std::sync::Weak<butterpollo_win_io::process::CommandCancellation>,
    )>,
}

/// The only object a stock Cancel may affect, decided from the receipt.
/// A playing seat waits for the launch turn. A held seat never waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cancel<'a> {
    Opening,
    Desktop,
    Playing(&'a crate::nucleus::PlayerLaunch),
    Held(&'a crate::nucleus::PlayerLaunch),
    Busy,
    Ignore,
    Isolated,
    Ordinary,
}

impl QuitTarget {
    pub fn capture(h: &crate::state::Host) -> Option<Self> {
        Self::capture_for(h, None)
    }

    /// Bind the queued command to the game shown when the player confirmed it.
    pub fn capture_for(h: &crate::state::Host, expected: Option<&str>) -> Option<Self> {
        // Never block a signalling worker on app preparation. An unknown
        // target is not permission to stop whichever app comes back.
        let current = h.try_current_app()?;
        if let Some(expected) = expected
            && h.foreground_target(current.as_ref()?).to_string() != expected
        {
            return None;
        }
        let generation = current.as_ref().map(|app| app.generation.clone());
        let owner = current.as_ref().map(|app| app.owner.clone());
        let returns = h.quick_suspend.returns();
        drop(current);
        let (players, last_coop) = h.nucleus.quit_snapshot();
        Some(Self {
            generation,
            returns,
            stream: None,
            isolated: isolated_target(h, owner.as_deref()),
            owner,
            players,
            last_coop,
            preparing: h
                .launch_cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|(device, cancel)| (device.clone(), std::sync::Arc::downgrade(cancel))),
        })
    }

    fn cancel_for(&self, client: &str, busy: bool) -> Cancel<'_> {
        let isolated = self
            .isolated
            .as_ref()
            .filter(|start| start.client == client);
        if isolated.is_some_and(|start| start.opening) {
            return Cancel::Isolated;
        }
        if self
            .preparing
            .as_ref()
            .is_some_and(|(device, _)| same_device(device, client))
        {
            return Cancel::Opening;
        }
        if self
            .owner
            .as_deref()
            .is_some_and(|owner| same_device(owner, client))
        {
            return Cancel::Desktop;
        }
        if let Some(player) = self
            .players
            .iter()
            .find(|p| p.client == client && !p.background)
        {
            return if player.held {
                Cancel::Playing(player)
            } else if busy {
                Cancel::Busy
            } else {
                Cancel::Held(player)
            };
        }
        if self.owner.is_some() && self.last_coop.contains(client) {
            return Cancel::Ignore;
        }
        if isolated.is_some() {
            return Cancel::Isolated;
        }
        Cancel::Ordinary
    }

    /// Do not claim to have stopped a game that was published after its
    /// preparation passed the last cancellation check. A restored game is
    /// distinct even when its launch id matches the one we saw.
    fn changed(&self, h: &Shared) -> QuitOutcome {
        if self.generation.is_none() && self.returns == h.quick_suspend.returns() {
            QuitOutcome::Changed
        } else {
            QuitOutcome::Done
        }
    }

    pub fn on_stream(mut self, session: &crate::state::Session) -> Self {
        self.stream = Some(session.launch.id.clone());
        self
    }

    /// A superseded or ended isolated launch consumes its own Quit. Never
    /// let the same command fall through to the game on the PC.
    pub(crate) fn quit_isolated(&self, h: &Shared, client: &str, disconnect: bool) -> bool {
        let Some(start) = self
            .isolated
            .as_ref()
            .filter(|start| start.client == client)
        else {
            return false;
        };
        let mut sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = &self.stream {
            if id != &start.id {
                return false;
            }
            if sessions
                .active
                .get(id)
                .is_none_or(|session| session.stopping())
            {
                return true;
            }
        }
        let canceled = sessions.stop_separate(client, &start.id);
        drop(sessions);
        drop(canceled);
        if !disconnect && let Some(games) = h.background_games.get() {
            games.quit_at(client, &start.id);
        }
        true
    }

    /// Leaving retains the launch id. Rejoining or replacing a slot changes it.
    fn player_changed(&self, now: &[crate::nucleus::PlayerLaunch], client: &str) -> bool {
        let mine = |p: &&crate::nucleus::PlayerLaunch| p.client == client;
        self.players
            .iter()
            .filter(mine)
            .map(|p| &p.id)
            .ne(now.iter().filter(mine).map(|p| &p.id))
    }

    pub(crate) fn stream_id(&self) -> Option<&str> {
        self.stream.as_deref()
    }

    /// Only a still-current game can be the target of an earlier confirmation.
    pub fn for_game(h: &Shared, generation: &str) -> Option<Self> {
        Self::capture(h).filter(|target| target.generation.as_deref() == Some(generation))
    }

    pub fn preparing(
        &self,
        cancel: &std::sync::Arc<butterpollo_win_io::process::CommandCancellation>,
    ) -> bool {
        self.preparing
            .as_ref()
            .is_some_and(|(_, pending)| pending.ptr_eq(&std::sync::Arc::downgrade(cancel)))
    }

    /// Check again under the launch transition immediately before stopping.
    pub fn matches(&self, h: &crate::state::Host) -> bool {
        {
            let current = h.current_app.lock().unwrap();
            if self.returns != h.quick_suspend.returns()
                || self.generation.as_deref() != current.as_ref().map(|app| app.generation.as_str())
            {
                return false;
            }
        }
        self.stream.as_ref().is_none_or(|id| {
            h.sessions
                .lock()
                .unwrap()
                .active
                .get(id)
                .is_some_and(|session| !session.stopping())
        })
    }

    pub fn stop_streams(self, h: &Shared, client: &str, stop_app: bool) -> StopStreams {
        stop_for_target(h, client, stop_app, Some(self))
    }
}

/// Stop streams on behalf of `client` (WebRTC `switch-session` with `stop_app = false` or `true`,
/// and `stop-host-session` with `stop_app = true`). Always enforces Nucleus player scoping,
/// `terminate_refused` (game owner / Remote Monitor / Continue Here claim), and WebRTC stream
/// exclusivity on non-terminating switches, while leaving concurrent Nucleus Co-op/background,
/// Remote Monitor, and InputOnly sessions untouched.
pub fn stop_streams_for(h: &Shared, client: &str, stop_app: bool) -> StopStreams {
    stop_for_target(h, client, stop_app, None)
}

fn stop_for_target(
    h: &Shared,
    client: &str,
    stop_app: bool,
    target: Option<QuitTarget>,
) -> StopStreams {
    let changed = || {
        target.as_ref().is_some_and(|target| {
            !target.matches(h) || target.player_changed(&h.nucleus.player_launches(), client)
        })
    };
    if changed() {
        return StopStreams::Refused;
    }
    if !has_active_nucleus_stream(h, client) && switch_refused(h, client, stop_app) {
        return StopStreams::Refused;
    }
    let returns = h.quick_suspend.returns();
    h.stop_launch_at(target.as_ref(), |device| same_device(device, client));
    let _transition = h.launch_transition.lock().unwrap();
    if changed() {
        return StopStreams::Refused;
    }
    if returns != h.quick_suspend.returns() {
        return StopStreams::Stopped;
    }
    if let Some(ids) = quit_nucleus_player(h, client, false, false, target.as_ref()) {
        return if wait_for_teardown(&h.sessions, &ids, Duration::from_secs(10)) {
            StopStreams::Stopped
        } else {
            StopStreams::TimedOut
        };
    }
    if switch_refused(h, client, stop_app) {
        return StopStreams::Refused;
    }
    if stop_app {
        // While the stream a move waited for still runs: see `Host::stop_app`.
        h.settle_move();
    }
    stop_host_streams_locked(h, stop_app.then_some(client))
}

fn stop_host_streams_locked(h: &Shared, stop_app_for: Option<&str>) -> StopStreams {
    let (canceled, ids) = {
        let mut sessions = h.sessions.lock().unwrap();
        // The host streams `stop_host_streams` ends, and the teardowns already under way.
        let ids: Vec<String> = sessions
            .active
            .values()
            .filter(|s| s.launch.role == Role::Stream && !s.launch.runs_apart())
            .map(|s| s.launch.id.clone())
            .chain(sessions.teardown.keys().cloned())
            .collect();
        (sessions.stop_host_streams(), ids)
    };
    drop(canceled);
    if let Some(client) = stop_app_for {
        h.stop_app(AppStop::WebRtc(client));
    }
    if wait_for_teardown(&h.sessions, &ids, Duration::from_secs(10)) {
        StopStreams::Stopped
    } else {
        StopStreams::TimedOut
    }
}

/// Only the game the device saw, including the particular time it came
/// to the foreground. An unscoped /cancel is for legacy clients only.
pub fn game_target(
    h: &Shared,
    game: &butterpollo_session::remote::Game,
) -> rubylight_native_api::session::GameTarget {
    rubylight_native_api::session::GameTarget {
        app_id: game.app.id,
        generation: game.generation.clone(),
        returns: h.quick_suspend.returns(),
        separate: false,
    }
}

/// A separate launch never falls back to the device's foreground game.
/// Match the device as well as the stream UUID, including when a client
/// has already torn down RTSP and the host retains only its slot.
pub fn quit_separate(
    h: &Shared,
    client: &str,
    target: &rubylight_native_api::session::GameTarget,
) -> Result<(), butterpollo_session::session_state::Refusal> {
    use butterpollo_session::session_state::Refusal;
    if !target.separate || !target.is_valid() {
        return Err(Refusal::NoSession);
    }
    let id = &target.generation;
    if let Some(games) = h.background_games.get()
        && let Some(start) = games.latest_start()
        && start.id == *id
        && start.app_id == target.app_id
        && start.client == client
    {
        let canceled = h.sessions.lock().unwrap().stop_separate(client, id);
        drop(canceled);
        return games
            .quit_at(client, id)
            .then_some(())
            .ok_or(Refusal::NoSession);
    }
    let _turn = h.transition()?;
    let player = h
        .nucleus
        .player_launches()
        .into_iter()
        .find(|p| p.client == client && p.id == *id && p.app_id == target.app_id)
        .ok_or(Refusal::NoSession)?;
    if !player.held && !player.background {
        return h
            .nucleus
            .release_held_coop(&player)
            .then_some(())
            .ok_or(Refusal::NoSession);
    }
    stop_player(h, &player, false);
    Ok(())
}

/// Waits up to `timeout` until none of these sessions runs or still closes.
pub fn wait_for_teardown(sessions: &Mutex<Sessions>, ids: &[String], timeout: Duration) -> bool {
    let started = Instant::now();
    let mut sessions = sessions.lock().unwrap();
    let freed = sessions.freed();
    loop {
        let active = ids.iter().any(|id| sessions.active.contains_key(id));
        if !active && !ids.iter().any(|id| sessions.teardown.contains_key(id)) {
            return true;
        }
        if started.elapsed() >= timeout {
            for id in ids {
                if let Some(since) = sessions.teardown.get(id) {
                    tracing::warn!(session = %id, teardown_seconds = since.elapsed().as_secs_f64(), "session teardown exceeded the launch wait");
                } else if sessions.active.contains_key(id) {
                    tracing::warn!(session = %id, waited_seconds = started.elapsed().as_secs_f64(), "session worker has not stopped within the launch wait");
                }
            }
            return false;
        }
        sessions = freed
            .wait_timeout(sessions, timeout.saturating_sub(started.elapsed()))
            .unwrap()
            .0;
    }
}

/// What a device's request to quit a game came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitOutcome {
    /// The game ends, or nothing of it was left.
    Done,
    /// The game is not this device's to end ([`QUIT_REFUSED`]) and goes on.
    Refused,
    /// The game that the request meant is not the one that runs.
    Changed,
    /// What runs could not be seen in time; nothing was stopped.
    Busy,
}

/// For a held co-op game the confirmation names the original stream.
/// Check it again under the transition, before any foreground side effect.
fn held_player(h: &Shared, client: &str) -> Option<crate::nucleus::PlayerLaunch> {
    let player = h
        .nucleus
        .player_launches()
        .into_iter()
        .find(|p| p.client == client && !p.background && !p.held)?;
    let paired = h
        .paired
        .read()
        .unwrap()
        .clients
        .iter()
        .find(|c| c.uuid == client)?
        .clone();
    let (session, target) = crate::launch::held_coop_for(h, &paired, remote_game(h).as_ref())?;
    (session == player.session && target.generation == player.id).then_some(player)
}

pub(crate) fn quit_held(
    h: &Shared,
    client: &str,
    target: &rubylight_native_api::session::GameTarget,
) -> Option<QuitOutcome> {
    if target.separate || target.returns != 0 {
        return None;
    }
    let player = held_player(h, client)?;
    if target.app_id != player.app_id || target.generation != player.id {
        return None;
    }
    let Ok(_turn) = h.transition() else {
        return Some(QuitOutcome::Busy);
    };
    Some(if h.nucleus.release_held_coop(&player) {
        QuitOutcome::Done
    } else {
        QuitOutcome::Changed
    })
}

/// Ends the one game that `target` names, for the device `client`.
pub fn quit_named(
    h: &Shared,
    client: &str,
    target: &rubylight_native_api::session::GameTarget,
) -> QuitOutcome {
    if target.separate {
        return match quit_separate(h, client, target) {
            Ok(()) => QuitOutcome::Done,
            Err(_) => QuitOutcome::Changed,
        };
    }
    if let Some(outcome) = quit_held(h, client, target) {
        return outcome;
    }
    // Don't cancel a launch that holds the transition. It can already be
    // starting a different game. Compare before any side effects.
    let _turn = h.launch_transition.lock().unwrap();
    let Some(identity) = h.quit_identity(target) else {
        return QuitOutcome::Changed;
    };
    if (!identity.1.is_empty() && !same_device(&identity.1, client))
        || has_active_nucleus_stream(h, client)
        || terminate_refused(h, client)
    {
        return QuitOutcome::Refused;
    }
    h.settle_move();
    let canceled = h.sessions.lock().unwrap().stop_host_streams();
    drop(canceled);
    if !h.stop_app_if(AppStop::Cancel(client), Some(identity)) {
        return QuitOutcome::Changed;
    }
    QuitOutcome::Done
}

/// Only retry ordinary app-lock contention. A launch already in progress may
/// publish its game before the retry, and a separate player can leave while
/// we wait, changing which game a legacy Quit means.
pub async fn cancel_snapshot(h: &Shared, epoch: u64, returns: u64) -> Option<QuitTarget> {
    // Even the first capture reads separate games and the preparation
    // handle after releasing current_app. Never pick up a later launch.
    let checked = |target: QuitTarget| {
        (target.returns == returns && h.launch_epoch.load(Ordering::Acquire) == epoch)
            .then_some(target)
    };
    let idle = h.transition().is_ok();
    if let Some(target) = QuitTarget::capture(h) {
        return checked(target);
    }
    if !idle
        || h.background_games
            .get()
            .and_then(|games| games.latest_start())
            .is_some()
        || !h.nucleus.player_launches().is_empty()
    {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(50);
    loop {
        tokio::time::sleep(Duration::from_millis(2)).await;
        if Instant::now() >= deadline {
            return None;
        }
        let _turn = h.transition().ok()?;
        if let Some(target) = QuitTarget::capture(h) {
            return checked(target);
        }
    }
}

/// Ends what the device `client` means by a quit that names no game: `target`, as it was when the
/// request came, or nothing if that could not be seen ([`cancel_snapshot`]).
pub fn quit_running(h: &Shared, client: &str, target: Option<QuitTarget>) -> QuitOutcome {
    let Some(target) = target else {
        return QuitOutcome::Busy;
    };
    let turn = h.transition().ok();
    let action = target.cancel_for(client, turn.is_none());
    match action {
        Cancel::Busy => return QuitOutcome::Busy,
        Cancel::Ignore => return QuitOutcome::Done,
        Cancel::Opening => {
            // The preparation holds the turn itself. Signal only the exact
            // handle captured at receipt, even on a co-op reconnect.
            drop(turn);
            h.stop_launch_at(Some(&target), |device| same_device(device, client));
            return if target.matches(h) {
                QuitOutcome::Done
            } else {
                target.changed(h)
            };
        }
        Cancel::Isolated => {
            drop(turn);
            return if target.quit_isolated(h, client, false) {
                QuitOutcome::Done
            } else {
                QuitOutcome::Changed
            };
        }
        Cancel::Playing(player) => {
            let _turn = turn.unwrap_or_else(|| h.launch_transition.lock().unwrap());
            stop_player(h, player, false);
            return QuitOutcome::Done;
        }
        Cancel::Held(player) => {
            // A rejoin or expiry can remove the original seat while queued.
            // Neither makes a newer stream a valid target.
            return if h.nucleus.release_held_coop(player)
                || target.player_changed(&h.nucleus.player_launches(), client)
            {
                QuitOutcome::Done
            } else {
                QuitOutcome::Changed
            };
        }
        Cancel::Desktop | Cancel::Ordinary => {}
    }
    if !has_active_nucleus_stream(h, client)
        && remote_game(h).is_some()
        && terminate_refused(h, client)
    {
        return QuitOutcome::Refused;
    }
    if !target.matches(h) {
        return target.changed(h);
    }
    let _turn = turn.unwrap_or_else(|| h.launch_transition.lock().unwrap());
    if !target.matches(h) {
        return target.changed(h);
    }
    if action == Cancel::Ordinary
        && quit_nucleus_player(h, client, false, true, Some(&target)).is_some()
    {
        return QuitOutcome::Done;
    }
    if remote_game(h).is_none() {
        return QuitOutcome::Done;
    }
    if terminate_refused(h, client) {
        return QuitOutcome::Refused;
    }
    // While the stream a move waited for still runs: see `Host::stop_app`.
    h.settle_move();
    let canceled = h.sessions.lock().unwrap().stop_host_streams();
    drop(canceled);
    h.stop_app(AppStop::Cancel(client));
    QuitOutcome::Done
}

#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod tests {
    #[test]
    fn a_slow_teardown_blocks_the_next_launch_after_the_wait() {
        use super::{Duration, Instant, Mutex, Sessions, wait_for_teardown};
        let sessions = Mutex::new(Sessions::default());
        sessions
            .lock()
            .unwrap()
            .teardown
            .insert("slow".into(), Instant::now() - Duration::from_secs(6));
        assert!(!wait_for_teardown(
            &sessions,
            &["slow".into()],
            Duration::ZERO
        ));
        assert!(sessions.lock().unwrap().owns_capture());
        sessions.lock().unwrap().teardown.remove("slow");
        assert!(wait_for_teardown(
            &sessions,
            &["slow".into()],
            Duration::from_secs(5)
        ));
    }
    #[test]
    fn a_waiting_launch_hears_when_the_old_stream_is_gone() {
        use super::{Duration, Instant, Mutex, Sessions};
        let sessions = Mutex::new(Sessions::default());
        let mut held = sessions.lock().unwrap();
        held.teardown.insert("old".into(), Instant::now());
        let freed = held.freed();
        std::thread::scope(|scope| {
            scope.spawn(|| sessions.lock().unwrap().end_teardown("old"));
            let (held, wait) = freed
                .wait_timeout_while(held, Duration::from_secs(5), |s| {
                    s.teardown.contains_key("old")
                })
                .unwrap();
            assert!(!wait.timed_out());
            assert!(!held.owns_capture());
        });
    }
}
