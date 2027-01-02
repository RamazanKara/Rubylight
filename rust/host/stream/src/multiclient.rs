//! Guests from paired devices (docs/multiclient.md): another device joins the game a device plays,
//! with its own stream of the same display, its own controller slot and what its guest permission
//! allows. The policy lives in `butterpollo_session::multiclient`; this module holds its state for
//! the host, makes joins wait for the owner's answer, filters guests' input, ends guests' streams
//! and watches the PC's own keyboard and mouse while a guest holds them.
//!
//! The media need nothing of their own: a guest's launch joins the game's display as Stream here
//! too always did (`display_session::joined_display`), so its capture is the owner's
//! (`stream::CaptureKey`) and its encoder its own, at the codec, size and bitrate it negotiated.
use crate::{
    session_control::locked,
    state::{Host, Launch, Session, Shared},
};
use butterpollo_session::{
    multiclient::{
        self as policy, APPROVAL_WAIT, Admission, Ended, Guests, JoinPolicy, Kbm, Permission,
        Refusal, Source, Verdict,
    },
    state::{Client, device_uuid},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Condvar, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// How often guests' places, streams and time are looked at.
const SWEEP_EVERY: Duration = Duration::from_secs(1);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What held input a session must release on its next control pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseKind {
    /// Pointer ownership changed hands: release mouse buttons/touches, keep held keys.
    Mouse,
    /// Guest lost keyboard-and-mouse permission: release both held keys and mouse buttons.
    KeyboardMouse,
}

impl ReleaseKind {
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::KeyboardMouse, _) | (_, Self::KeyboardMouse) => Self::KeyboardMouse,
            (Self::Mouse, Self::Mouse) => Self::Mouse,
        }
    }
}

/// Owner-side release state: generation incremented whenever [`Source::Owner`] loses pointer
/// ownership, whether an owner release is still pending delivery, and each owner session's
/// acknowledged generation so every active owner session releases its held mouse buttons without
/// keeping the atomic fast path permanently defeated.
#[derive(Default)]
struct OwnerRelease {
    generation: u64,
    pending: bool,
    kind: Option<ReleaseKind>,
    seen: std::collections::HashMap<String, u64>,
}

/// What a guest must let go of, and which of its streams still have to: each holds its own keys
/// and buttons, and a device in Dual screen mode has two.
struct GuestRelease {
    kind: ReleaseKind,
    streams: BTreeSet<String>,
}

/// Epoch-based condvar waker for the background `guests` sweeper thread so it parks with zero
/// wakeups when idle and cannot lose a wakeup racing between state inspection and parking.
#[derive(Default)]
struct SweepWake {
    epoch: Mutex<u64>,
    condvar: Condvar,
}

impl SweepWake {
    fn notify(&self) {
        let mut epoch = locked(&self.epoch);
        *epoch = epoch.wrapping_add(1);
        self.condvar.notify_all();
    }

    fn epoch(&self) -> u64 {
        *locked(&self.epoch)
    }

    fn wait_while_unchanged(&self, seen: u64, timeout: Option<Duration>) {
        let mut epoch = locked(&self.epoch);
        match timeout {
            None => {
                while *epoch == seen {
                    epoch = self
                        .condvar
                        .wait(epoch)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
            Some(dur) => {
                if *epoch == seen {
                    let _ = self
                        .condvar
                        .wait_timeout(epoch, dur)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

/// The host's guests, on [`Host::device_guests`].
#[derive(Default)]
pub struct DeviceGuests {
    state: Mutex<Guests>,
    /// Published by the existing guest sweep. The control loop never locks guest state.
    version: AtomicU64,
    changes: AtomicU64,
    /// Told when a join request is answered.
    answered: Condvar,
    kbm: Mutex<Kbm>,
    /// Whether any guest streams: the input path looks at guests only then.
    streaming: AtomicBool,
    /// Holders that lost pointer ownership or keyboard-and-mouse permission and still hold
    /// buttons or keys on the PC.
    release: Mutex<BTreeMap<u32, GuestRelease>>,
    owner_release: Mutex<OwnerRelease>,
    releasing: AtomicBool,
    /// The PC's own keyboard and mouse, watched while a guest may hold them.
    local: Mutex<Option<butterpollo_win_io::local_input::Watch>>,
    /// Whether the watcher failed to start, so the log says it once.
    local_failed: AtomicBool,
    /// Each guest's controllers in the pool (`controller_sessions::key` of its launches, one for
    /// each screen), to unplug when it may no longer play.
    pads: Mutex<BTreeMap<u32, BTreeSet<String>>>,
    /// How often each guest's pads were unplugged by a permission change, so its control peers
    /// replay the controller announcements the new pads lost.
    controller_unplugged: Mutex<BTreeMap<u32, u64>>,
    /// Latest waiter ticket per pending join request id so retried HTTP requests supersede
    /// abandoned blocking threads instead of racing on `Guests::outcome`.
    waiters: Mutex<std::collections::HashMap<u32, u64>>,
    next_waiter: AtomicU64,
    /// Wakes the parked `guests` sweeper thread when sessions, guests, or shutdown change.
    sweep_wake: Arc<SweepWake>,
    /// Optional callback invoked when a holder must release input immediately (such as physical
    /// mouse input preempting a guest), waking the control loop instead of waiting for a poll tick.
    control_wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Active sessions' delivery-time input gates keyed by launch id so revocation,
    /// permission drops, and pointer handoffs take effect on input workers at once.
    input_gates: Mutex<BTreeMap<String, (Source, butterpollo_session::input_dispatch::InputGate)>>,
}

impl Drop for DeviceGuests {
    fn drop(&mut self) {
        self.sweep_wake.notify();
    }
}

/// A join, as the launch request asks it.
pub struct Join<'a> {
    pub client: &'a Client,
    /// The launch asks for the running game: a `/resume`, a Resume or Running Game tile, or a
    /// `/launch` of the game that runs.
    pub joins_game: bool,
    /// A plain stream: no input-only, Remote Monitor, microphone-only or co-op session.
    pub plain: bool,
}

/// What the gate decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Not a guest: no game, the device's own game, or guests are off.
    NotGuest,
    Guest {
        id: u32,
        permission: Permission,
    },
}

/// Starts the sweep that ends guests' streams when the game ends or their time runs out.
pub fn start(h: &Shared) {
    let host = std::sync::Arc::downgrade(h);
    if let Err(error) = std::thread::Builder::new()
        .name("guests".into())
        .spawn(move || sweeper(&host))
    {
        tracing::error!(%error, "no thread for guests; guests' time and the end of their game are checked at their next join");
    }
}

/// Whether the sweeper has active sessions, guests, deadlines, or cleanup state that need
/// periodic 1 s ticks; otherwise it parks indefinitely until woken by a state change or stop.
fn has_active_work(h: &Host) -> bool {
    let has_sessions = {
        let sessions = locked(&h.sessions);
        !sessions.active.is_empty() || !sessions.pending.is_empty()
    };
    if has_sessions {
        return true;
    }
    let guests = &h.device_guests;
    if guests.releasing.load(Ordering::Acquire)
        || guests.streaming.load(Ordering::Acquire)
        || !locked(&guests.pads).is_empty()
        || locked(&guests.local).is_some()
        || !h.party_audio.is_empty()
    {
        return true;
    }
    let state = locked(&guests.state);
    !state.guests().is_empty() || state.waiting().next().is_some()
}

fn sweeper(host: &Weak<Host>) {
    loop {
        let Some(h) = host.upgrade() else { return };
        if h.stop.load(Ordering::Acquire) {
            return;
        }
        let seen = h.device_guests.sweep_wake.epoch();
        sweep(&h);
        if h.stop.load(Ordering::Acquire) {
            return;
        }
        let timeout = has_active_work(&h).then_some(SWEEP_EVERY);
        let wake = h.device_guests.sweep_wake.clone();
        // Release the strong Host reference before parking so dropping Host wakes and stops us.
        drop(h);
        wake.wait_while_unchanged(seen, timeout);
    }
}

/// The running game's generation and owner device, when a game of the host's own runs (a
/// background game is Nucleus Co-op's and takes no guests).
fn running_game(h: &Host) -> Option<(String, String)> {
    locked(&h.current_app)
        .as_ref()
        .filter(|app| !app.background)
        .map(|app| (app.generation.clone(), device_uuid(&app.owner).to_owned()))
}

/// Follows the running game, ends the streams of guests whose game or time ended, and forgets
/// the streams that ended by themselves.
pub fn sweep(h: &Shared) {
    let guests = &h.device_guests;
    let owner_gen_before = locked(&guests.owner_release).generation;
    let game = running_game(h);
    let (live, live_owners, live_streams): (BTreeSet<String>, BTreeSet<String>, Vec<Arc<Session>>) = {
        let sessions = locked(&h.sessions);
        let live = sessions
            .pending
            .keys()
            .cloned()
            .chain(
                sessions
                    .active
                    .values()
                    .filter(|s| !s.stopping())
                    .map(|s| s.launch.id.clone()),
            )
            .collect();
        let live_owners = sessions
            .active
            .values()
            .filter(|s| !s.stopping() && s.launch.guest().is_none())
            .map(|s| s.launch.id.clone())
            .collect();
        let live_streams = sessions
            .active
            .values()
            .filter(|s| {
                !s.stopping() && s.launch.role == butterpollo_session::session::Role::Stream
            })
            .cloned()
            .collect();
        (live, live_owners, live_streams)
    };
    let (game_ended, expired, keyboard_mouse, guest_streams, streaming, unplug_pads, live_guests) = {
        let mut state = locked(&guests.state);
        let game_ended = state.follow_game(
            game.as_ref()
                .map(|(generation, owner)| (generation.as_str(), owner.as_str())),
        );
        let expired = Expired::take(&mut state, unix_now());
        let gone: Vec<(u32, String)> = state
            .guests()
            .iter()
            .flat_map(|g| g.launches.iter().map(|launch| (g.id, launch.clone())))
            .filter(|(_, launch)| !live.contains(launch))
            .collect();
        for (_, launch) in &gone {
            state.left(launch);
            tracing::info!(launch = %launch, "a guest's stream ended");
        }
        // A view-only guest's controllers once no screen of it streams, or those of a guest that
        // is gone (kicked, revoked, its time or game over), are evicted with its stream. A guest
        // promoted to game owner via Continue Here keeps its controller keys untouched so the new
        // owner's pads are never unplugged. A guest that may play and lost its connection keeps
        // its place, its pads parked like any device's.
        // Collect pad keys under lock and evict outside `guests.state` (blocking up to 2 s).
        let pad_owner = game
            .as_ref()
            .map(|(_, owner)| owner.as_str())
            .filter(|owner| !owner.is_empty());
        let unplug_pads: Vec<(u32, String)> = {
            let mut pads = locked(&guests.pads);
            let unplug: Vec<u32> = gone
                .iter()
                .map(|(id, _)| *id)
                .chain(pads.keys().copied().filter(|id| state.get(*id).is_none()))
                .filter(|id| {
                    state
                        .get(*id)
                        .is_none_or(|g| g.launches.is_empty() && !g.permission.gamepads())
                })
                .collect();
            unplug
                .into_iter()
                .flat_map(|id| {
                    let keys = pads.remove(&id).unwrap_or_default();
                    keys.into_iter().map(move |key| (id, key))
                })
                // A guest promoted to the running game's owner keeps its controller session.
                .filter(|(_, key)| !pad_owner.is_some_and(|owner| pads_of(key, owner)))
                .collect()
        };
        guests.version.store(state.version(), Ordering::Release);
        let streaming = state.streaming();
        if streaming {
            guests.streaming.store(true, Ordering::Release);
        }
        let guest_streams: BTreeSet<String> = state
            .guests()
            .iter()
            .flat_map(|g| g.launches.iter().cloned())
            .collect();
        let keyboard_mouse: BTreeSet<u32> = state
            .guests()
            .iter()
            .filter(|g| !g.launches.is_empty() && g.permission.keyboard_mouse())
            .map(|g| g.id)
            .collect();
        let live_guests: BTreeSet<u32> = state.guests().iter().map(|g| g.id).collect();
        (
            game_ended,
            expired,
            keyboard_mouse,
            guest_streams,
            streaming,
            unplug_pads,
            live_guests,
        )
    };
    {
        let mut unplugged = locked(&guests.controller_unplugged);
        unplugged.retain(|id, _| live_guests.contains(id));
    }
    guests.reconcile_releases(&guest_streams, &live_owners, streaming, owner_gen_before);
    if !game_ended.is_empty() {
        guests.answered.notify_all();
    }
    for launch in &game_ended {
        end_stream(h, launch, Ended::GameEnded);
    }
    expired.end(h);
    if !streaming {
        let still_streaming = locked(&guests.state).streaming();
        guests.streaming.store(still_streaming, Ordering::Release);
    }
    // A holder that left or may no longer use them gives them back.
    {
        let mut kbm = locked(&guests.kbm);
        if let Source::Guest(id) = kbm.holder()
            && !keyboard_mouse.contains(&id)
        {
            kbm.forget(id);
        }
    }
    follow_local_input(h, !keyboard_mouse.is_empty());
    for (id, key) in unplug_pads {
        h.controller_sessions.evict(&key);
        tracing::info!(
            guest = id,
            "a guest's controllers were unplugged with its stream"
        );
    }
    crate::stream::party_audio::sync_slots_with_live(h, &live_streams);
}

/// Whether the pool's controllers under `key` are `device`'s, on either of its screens.
fn pads_of(key: &str, device: &str) -> bool {
    key.rsplit_once(':')
        .is_some_and(|(client, _)| device_uuid(client) == device)
}

/// Watches the PC's own keyboard and mouse while a guest may hold them, and only then.
fn follow_local_input(h: &Shared, wanted: bool) {
    let guests = &h.device_guests;
    let mut local = locked(&guests.local);
    if !wanted {
        guests.local_failed.store(false, Ordering::Release);
        // Dropped outside the lock: the watcher's thread is joined.
        let watch = local.take();
        drop(local);
        drop(watch);
        return;
    }
    if local.is_some() || guests.local_failed.load(Ordering::Acquire) {
        return;
    }
    let host = std::sync::Arc::downgrade(h);
    match butterpollo_win_io::local_input::watch(move || {
        if let Some(h) = host.upgrade() {
            h.device_guests.local_input();
        }
    }) {
        Ok(watch) => *local = Some(watch),
        Err(error) => {
            guests.local_failed.store(true, Ordering::Release);
            tracing::warn!(error = %format!("{error:#}"), "the PC's own keyboard and mouse cannot take the keyboard and mouse back from a guest; the owner's device still can");
        }
    }
}

/// Ends launch `launch`'s stream, or its launch still waiting for its client, telling the client
/// why.
fn end_stream(h: &Host, launch: &str, ended: Ended) {
    let canceled = {
        let mut sessions = locked(&h.sessions);
        let canceled = sessions.pending.remove(launch);
        if let Some(session) = sessions.active.get(launch) {
            session.fail(ended.message());
        }
        canceled
    };
    if let Some((_, gate)) = locked(&h.device_guests.input_gates).remove(launch) {
        gate.stop();
    }
    drop(canceled);
    #[cfg(target_os = "macos")]
    h.device_guests.notify_wake();
    tracing::info!(launch = %launch, reason = ended.message(), "guest's stream ended by the host");
}

/// Keeps why `device`'s guest place ended for its `/serverinfo`. A guest whose connection was lost
/// has no stream that could say it, and its Nightjar asks before it reconnects by itself. A stream
/// the device runs as no guest, such as Remote Input, goes on: the reason would not be its own.
/// One that is ending, or a launch its client never took, is no such stream.
fn keep_reason(h: &Host, device: &str, ended: Ended) {
    let others =
        |launch: &Launch| launch.guest().is_none() && device_uuid(&launch.client.uuid) == device;
    let runs_another = {
        let sessions = locked(&h.sessions);
        sessions.pending.values().any(|p| p.live() && others(p))
            || sessions
                .active
                .values()
                .any(|s| !s.stopping() && others(&s.launch))
    };
    if !runs_another {
        h.record_launch_failure(device, ended.message());
    }
}

/// The guests whose time ended.
struct Expired {
    devices: Vec<String>,
    launches: Vec<String>,
}

impl Expired {
    /// Takes them out of `state`.
    fn take(state: &mut Guests, now: u64) -> Self {
        let over = state.guests().iter().filter(|guest| guest.expired(now));
        Self {
            devices: over.map(|guest| guest.device.clone()).collect(),
            launches: state.expire(now),
        }
    }

    /// Ends their streams, once the guests' lock is free.
    fn end(&self, h: &Host) {
        for device in &self.devices {
            keep_reason(h, device, Ended::Expired);
        }
        for launch in &self.launches {
            end_stream(h, launch, Ended::Expired);
        }
    }
}

impl DeviceGuests {
    /// Session guest changes, plus invitations and changes of pointer owner which
    /// are kept outside the guest list.
    pub(crate) fn revision(&self) -> (u64, u64) {
        (
            self.version.load(Ordering::Acquire),
            self.changes.load(Ordering::Acquire),
        )
    }

    pub(crate) fn changed(&self) {
        self.changes.fetch_add(1, Ordering::Release);
    }

    /// Wakes the background `guests` sweeper thread when parked idle.
    pub fn wake_sweeper(&self) {
        self.sweep_wake.notify();
    }

    /// Callback suitable for [`butterpollo_session::session::Sessions::with_waker`].
    pub(crate) fn sweeper_waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let wake = self.sweep_wake.clone();
        Arc::new(move || wake.notify())
    }

    /// Registers an optional callback invoked whenever a holder loses pointer or keyboard/mouse
    /// ownership so the control loop wakes immediately instead of waiting for its next poll tick.
    pub fn set_control_wake(&self, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        *locked(&self.control_wake) = wake;
    }

    /// Invokes the registered control-loop wake callback outside any mutex lock.
    pub fn notify_wake(&self) {
        let wake = locked(&self.control_wake).clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    /// Registers a session's atomic delivery-time input gate so permission revocation
    /// and pointer handoffs take effect immediately on its desktop input worker.
    pub fn register_input_gate(
        &self,
        launch: &str,
        source: Source,
        gate: butterpollo_session::input_dispatch::InputGate,
    ) {
        let mut gates = locked(&self.input_gates);
        gates.retain(|_, (_, existing)| !existing.is_stopped());
        gates.insert(launch.to_owned(), (source, gate));
    }

    /// Decides a join before the launch takes the launch lock: it may wait up to
    /// [`APPROVAL_WAIT`] for the owner's answer, and other launches, the owner's among them, go on
    /// meanwhile.
    pub fn gate(&self, h: &Shared, join: &Join) -> Result<Gate, Refusal> {
        // Without this its old join would stay on the owner's screen, and the device would read
        // that this start waits to be let in.
        if join.plain && !join.joins_game {
            self.withdraw(device_uuid(&join.client.uuid));
        }
        let config = h.config_snapshot();
        // A device paired from an invite only ever joins the game being played, as a guest with
        // its invite's permission. It asks even when `guest_join` is off, and joins immediately
        // when the owner explicitly chose `allow` ("Let in without asking").
        let invited = crate::invites::invited(join.client);
        let join_policy = if invited.is_some() {
            match JoinPolicy::from_config(&config) {
                JoinPolicy::Allow => JoinPolicy::Allow,
                JoinPolicy::Off | JoinPolicy::Ask => JoinPolicy::Ask,
            }
        } else {
            JoinPolicy::from_config(&config)
        };
        if !join.plain || !join.joins_game {
            if invited.is_some() {
                return Err(Refusal::InvitedJoinsOnly);
            }
            if self.guest_id(h, &join.client.uuid).is_some() {
                return Err(Refusal::LeaveFirst);
            }
        }
        // Its time ended: the sweep unpairs it soon, and until then it joins nothing.
        if invited.is_some_and(|guest| guest.ended(unix_now())) {
            return Err(Refusal::Revoked);
        }
        if !join.plain || !join.joins_game {
            return Ok(Gate::NotGuest);
        }
        let device = device_uuid(&join.client.uuid);
        let Some((generation, owner)) = running_game(h) else {
            return match invited {
                Some(_) => Err(Refusal::InvitedJoinsOnly),
                None => Ok(Gate::NotGuest),
            };
        };
        // The device's own game, and a press of Continue here by this device, are no guest's.
        if owner == device || h.claimed_by(device) {
            return match invited {
                Some(_) => Err(Refusal::InvitedJoinsOnly),
                None => Ok(Gate::NotGuest),
            };
        }
        let name = butterpollo_session::webrtc::guests::guest_name(&join.client.name);
        let now = unix_now();
        let ticket = self.next_waiter.fetch_add(1, Ordering::AcqRel) + 1;
        let (admission, ended, expired) = {
            let mut state = locked(&self.state);
            let ended = state.follow_game(Some((&generation, &owner)));
            let expired = Expired::take(&mut state, now);
            // The setting decides for a device this game does not know yet.
            let admission = (join_policy != JoinPolicy::Off || state.knows(device)).then(|| {
                state.admit(
                    device,
                    &name,
                    join_policy,
                    invited.map_or_else(|| policy::default_permission(&config), |g| g.permission),
                    now,
                    Instant::now(),
                )
            });
            // Under the same lock: whoever sees the request can also end the wait for it.
            if let Some(Admission::Waiting { id }) = admission {
                locked(&self.waiters).insert(id, ticket);
                // Prompt the owner even when the sweep is stuck releasing a controller
                // or its worker failed to start. The request is already in the list.
                self.changed();
            }
            (admission, ended, expired)
        };
        for launch in &ended {
            end_stream(h, launch, Ended::GameEnded);
        }
        expired.end(h);
        self.wake_sweeper();
        let Some(admission) = admission else {
            return Ok(Gate::NotGuest);
        };
        let id = match admission {
            Admission::Granted { id, permission } => {
                tracing::info!(client = %join.client.name, guest = id, permission = permission.as_str(), "device joins as a guest");
                return Ok(Gate::Guest { id, permission });
            }
            Admission::Refused(refusal) => {
                tracing::info!(client = %join.client.name, reason = refusal.message(), "guest join refused");
                return Err(refusal);
            }
            Admission::Waiting { id } => id,
        };
        tracing::info!(client = %join.client.name, request = id, "device asks to join the running game; waiting for the player or the console");
        // Alert the user via the Windows tray when a guest is waiting to join
        // (essential when the game was started from the PC/console with no owner stream, issue #246).
        let notice_id = format!("guest-join-{id}");
        butterpollo_win_io::tray::notify_guest_join(
            &notice_id,
            "Guest wants to join",
            &format!(
                "{name} wants to join the running game. Click to open Rubylight and let them in."
            ),
        );
        struct GuestNoticeGuard(String);
        impl Drop for GuestNoticeGuard {
            fn drop(&mut self) {
                butterpollo_win_io::tray::guest_join_ended(&self.0);
            }
        }
        let _notice = GuestNoticeGuard(notice_id);
        self.answered.notify_all();
        struct WaiterGuard<'a> {
            waiters: &'a Mutex<std::collections::HashMap<u32, u64>>,
            id: u32,
            ticket: u64,
        }
        impl Drop for WaiterGuard<'_> {
            fn drop(&mut self) {
                let mut waiters = locked(self.waiters);
                if waiters.get(&self.id).copied() == Some(self.ticket) {
                    waiters.remove(&self.id);
                }
            }
        }
        let _waiter = WaiterGuard {
            waiters: &self.waiters,
            id,
            ticket,
        };
        let deadline = Instant::now() + APPROVAL_WAIT + Duration::from_secs(1);
        let mut state = locked(&self.state);
        loop {
            if locked(&self.waiters).get(&id).copied() != Some(ticket) {
                return Err(Refusal::Unanswered);
            }
            match state.outcome(id, Instant::now()) {
                Admission::Waiting { .. } => {}
                Admission::Granted { id, permission } => {
                    tracing::info!(client = %join.client.name, guest = id, permission = permission.as_str(), "guest let in");
                    return Ok(Gate::Guest { id, permission });
                }
                Admission::Refused(Refusal::GameEnded) => {
                    // Another waiter for the same request id may have already consumed the
                    // answered entry on approval: honour the live guest instead of 409.
                    if let Some(guest) = state.get(id).filter(|g| !g.expired(unix_now())) {
                        tracing::info!(client = %join.client.name, guest = guest.id, permission = guest.permission.as_str(), "guest let in");
                        return Ok(Gate::Guest {
                            id: guest.id,
                            permission: guest.permission,
                        });
                    }
                    tracing::info!(client = %join.client.name, reason = Refusal::GameEnded.message(), "guest join refused");
                    return Err(Refusal::GameEnded);
                }
                Admission::Refused(refusal) => {
                    tracing::info!(client = %join.client.name, reason = refusal.message(), "guest join refused");
                    return Err(refusal);
                }
            }
            if Instant::now() >= deadline || h.stop.load(Ordering::Acquire) {
                return Err(Refusal::Unanswered);
            }
            state = self
                .answered
                .wait_timeout(state, Duration::from_millis(500))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Ends the join `device` waits for, and the wait with it: the PC does not notice that the
    /// device's launch was cancelled.
    fn withdraw(&self, device: &str) {
        let mut state = locked(&self.state);
        let Some(id) = state.withdraw(device) else {
            return;
        };
        // Under the same lock: a join that looked in between would take the missing request for a
        // game that ended.
        locked(&self.waiters).remove(&id);
        drop(state);
        self.answered.notify_all();
        self.wake_sweeper();
        tracing::info!(request = id, "join given up for another start");
    }

    /// Why guest `id` has no place any more, for its launch ([`Self::guest_live`] was false).
    pub(crate) fn place_lost(&self, id: u32, client: &Client) -> Refusal {
        locked(&self.state).place_lost(id, device_uuid(&client.uuid))
    }

    /// Syncs guest state against the running game and returns whether guest `id` still has a live
    /// place.
    pub(crate) fn guest_live(&self, h: &Shared, id: u32) -> bool {
        let game = running_game(h);
        let now = unix_now();
        let (ended, expired, live) = {
            let mut state = locked(&self.state);
            let ended = state.follow_game(
                game.as_ref()
                    .map(|(generation, owner)| (generation.as_str(), owner.as_str())),
            );
            let expired = Expired::take(&mut state, now);
            // If a guest was promoted to the running game's owner (Continue Here), drop its
            // stale guest pad mapping without unplugging the new owner's controller session.
            if let Some((_, owner)) = &game
                && !owner.is_empty()
            {
                locked(&self.pads).retain(|gid, keys| {
                    if state.get(*gid).is_none() {
                        keys.retain(|key| !pads_of(key, owner));
                    }
                    !keys.is_empty()
                });
            }
            let live = state.get(id).is_some_and(|g| !g.expired(now));
            (ended, expired, live)
        };
        for launch in &ended {
            end_stream(h, launch, Ended::GameEnded);
        }
        expired.end(h);
        live
    }

    /// Whether the player blocked `client` in the running game. A block ends with its game, and
    /// the device that plays the game has none.
    pub(crate) fn blocked(&self, h: &Shared, client: &Client) -> bool {
        let device = device_uuid(&client.uuid);
        let _ = self.guest_live(h, 0);
        running_game(h).is_some_and(|(_, owner)| owner != device)
            && locked(&self.state).revoked().iter().any(|d| d == device)
    }

    /// Removes and evicts every controller slot recorded for guest `id`.
    pub(crate) fn unplug_guest_pad(&self, h: &Host, id: u32) {
        let keys = locked(&self.pads).remove(&id).unwrap_or_default();
        for key in keys {
            h.controller_sessions.evict(&key);
        }
    }

    /// Guest `id`'s launch was queued as `launch`; returns whether the guest is still valid and
    /// attached to the active game.
    pub fn joined(&self, id: u32, launch: &Launch) -> bool {
        let now = unix_now();
        let mut state = locked(&self.state);
        let valid = launch.guest() == Some(id)
            && state.get(id).is_some_and(|g| !g.expired(now))
            && state.joined(id, &launch.id);
        drop(state);
        if valid {
            locked(&self.pads)
                .entry(id)
                .or_default()
                .insert(crate::controller_sessions::key(launch));
            self.streaming.store(true, Ordering::Release);
            self.wake_sweeper();
            true
        } else {
            false
        }
    }

    /// Whether `client` joining the running game right now must go through [`Self::gate`] rather
    /// than proceeding as an un-gated non-guest (used to close the TOCTOU window between `gate`
    /// and acquiring `launch_transition`, e.g. if another device pressed Continue here meanwhile).
    pub fn requires_guest_gate(&self, h: &Shared, client: &Client) -> bool {
        let invited = crate::invites::invited(client);
        let join_policy = if invited.is_some() {
            JoinPolicy::Ask
        } else {
            JoinPolicy::from_config(&h.config_snapshot())
        };
        let Some((generation, owner)) = running_game(h) else {
            return invited.is_some();
        };
        let device = device_uuid(&client.uuid);
        if join_policy == JoinPolicy::Off && !locked(&self.state).knows_in(&generation, device) {
            return false;
        }
        owner != device && !h.claimed_by(device)
    }

    /// A client may send Quit after it has already disconnected. Its guest
    /// place belongs only to that particular run of the game.
    pub(crate) fn quit_restricted_in(&self, generation: &str, device: &str) -> bool {
        locked(&self.state).quit_restricted_in(generation, device_uuid(device))
    }

    /// Whether `device` still has its guest place in that run of the game, while it streams and
    /// after it left. None if it never was a guest there.
    pub(crate) fn place_in(&self, generation: &str, device: &str) -> Option<bool> {
        let (state, device) = (locked(&self.state), device_uuid(device));
        state
            .quit_restricted_in(generation, device)
            .then(|| state.has_place_in(generation, device, unix_now()))
    }

    /// A Remote Monitor or Remote Input opened before joining has no guest
    /// mark. While this pairing plays as a guest, only its guest streams can
    /// send input or use the clipboard. No lookup on an ordinary game stream.
    pub(crate) fn other_role_of_guest(&self, s: &Session) -> bool {
        s.launch.role != butterpollo_session::session::Role::Stream
            && self.streaming.load(Ordering::Acquire)
            && locked(&self.state)
                .guests()
                .iter()
                .any(|g| g.device == device_uuid(&s.launch.client.uuid) && !g.launches.is_empty())
    }

    /// HTTPS requests identify a pairing, not a stream. Either screen of a
    /// device playing as a guest is bound by the same guest grant.
    pub fn guest_id(&self, h: &Host, device: &str) -> Option<u32> {
        let sessions = locked(&h.sessions);
        sessions
            .active
            .values()
            .filter(|s| !s.stopping())
            .map(|s| &s.launch)
            .chain(sessions.pending.values())
            .filter(|l| device_uuid(&l.client.uuid) == device_uuid(device))
            .find_map(Launch::guest)
    }

    /// A menu or control request can come from an older monitor or input
    /// session. Also keep a guest stream restricted through teardown.
    pub(crate) fn session_guest(&self, h: &Host, s: &Session) -> Option<u32> {
        s.launch
            .guest()
            .or_else(|| self.guest_id(h, &s.launch.client.uuid))
    }

    /// The caller of a menu or API action. Only narrow this request's copy.
    /// Clipboard transfers and live input check the grant on their own stream.
    pub fn restrict_guest(&self, client: &mut Client, id: u32) {
        let permission = locked(&self.state)
            .get(id)
            .filter(|g| g.device == device_uuid(&client.uuid) && !g.expired(unix_now()))
            .map_or(Permission::View, |g| g.permission);
        if client.allows(butterpollo_session::native::LAUNCH) {
            // Launch also grants viewing and leaving a stream.
            client.perm |= butterpollo_session::native::VIEW;
        }
        let mut allowed = butterpollo_session::invites::device_permission(permission);
        if permission.keyboard_mouse() {
            allowed |= (1 << 16) | (1 << 17); // Clipboard write and read.
        }
        client.perm &= allowed;
        // A request-local marker for the refusal text. Never stored in the pairing.
        client
            .extra
            .insert(crate::session_actions::GUEST_SESSION.into(), true.into());
        for key in [
            "host_control",
            butterpollo_session::state::PAIRING_APPROVE_KEY,
            "allow_sleep",
            "allow_restart_shutdown",
            "shared_folders",
        ] {
            client.extra.remove(key);
        }
        // Written out: a guest never follows Keyboard and Mouse as the owner's devices do.
        let usb = permission.keyboard_mouse() && client.usb_answer() == Some(true);
        client.extra.insert(
            butterpollo_session::state::USB_ANSWER_KEY.into(),
            usb.into(),
        );
    }

    /// Whether `launch` may have controllers on the PC: any stream but a view-only guest's,
    /// which gets none plugged in at launch.
    pub fn gamepads_allowed(&self, launch: &Launch) -> bool {
        launch.guest().is_none_or(|id| {
            let now = unix_now();
            locked(&self.state)
                .get(id)
                .filter(|g| !g.expired(now))
                .is_some_and(|g| g.permission.gamepads())
        })
    }

    /// Generation of controller unplugs for `launch`'s guest; 0 for an owner or none yet.
    pub fn controller_epoch(&self, launch: &Launch) -> u64 {
        launch
            .guest()
            .and_then(|id| locked(&self.controller_unplugged).get(&id).copied())
            .unwrap_or(0)
    }

    /// Whether `event` from session `s` reaches the PC: a guest's only with its permission, and
    /// keyboard and mouse input only from their holder. Without guests streaming, non-guest
    /// sessions cost one atomic load; guest sessions always check `self.state`.
    pub fn admits(&self, s: &Session, required: u32) -> bool {
        if s.access_ended() {
            return false;
        }
        let source = match s.launch.guest() {
            Some(id) => {
                let now = unix_now();
                let permission = locked(&self.state)
                    .get(id)
                    .filter(|g| !g.expired(now))
                    .map(|g| g.permission);
                match permission {
                    Some(permission) if policy::guest_allows(permission, required) => {}
                    // Kicked, revoked, expired, or not allowed this kind of input.
                    _ => return false,
                }
                Source::Guest(id)
            }
            None => {
                if !self.streaming.load(Ordering::Acquire) {
                    return true;
                }
                if self.other_role_of_guest(s) {
                    return false;
                }
                Source::Owner
            }
        };
        if !policy::is_keyboard_mouse(required) {
            return true;
        }
        let verdict = locked(&self.kbm).input(source, Instant::now());
        match verdict {
            Verdict::Accept => true,
            Verdict::Took { from } => {
                tracing::info!(from = ?from, to = ?source, "mouse pointer changes hands");
                self.release_later(from, ReleaseKind::Mouse);
                true
            }
            Verdict::Drop => false,
        }
    }

    /// Whether the client of `s` may attach USB devices: a guest needs the owner's yes for its
    /// device and keyboard and mouse for the guest; every other stream may as its device may.
    pub fn usb_allowed(&self, s: &Session) -> bool {
        let client = &s.launch.client;
        self.full_access(s)
            && match s.launch.guest() {
                Some(_) => client.active() && client.usb_answer() == Some(true),
                None => client.allows_usb(),
            }
    }

    /// Whether session `s` may use what reaches past the game, such as the clipboard. A guest
    /// needs its keyboard-and-mouse permission for it; every other stream may as its device may.
    pub fn full_access(&self, s: &Session) -> bool {
        if s.access_ended() {
            return false;
        }
        s.launch.guest().map_or_else(
            || !self.other_role_of_guest(s),
            |id| {
                let now = unix_now();
                locked(&self.state)
                    .get(id)
                    .filter(|g| !g.expired(now))
                    .is_some_and(|g| g.permission.keyboard_mouse())
            },
        )
    }

    fn release_later(&self, source: Source, kind: ReleaseKind) {
        {
            let keyboard = kind == ReleaseKind::KeyboardMouse;
            let mut gates = locked(&self.input_gates);
            gates.retain(|_, (owner, gate)| {
                if gate.is_stopped() {
                    return false;
                }
                if *owner == source {
                    gate.revoke(keyboard);
                }
                true
            });
        }
        match source {
            Source::Guest(id) => {
                let streams: BTreeSet<String> = locked(&self.state)
                    .get(id)
                    .map(|guest| guest.launches.iter().cloned().collect())
                    .unwrap_or_default();
                locked(&self.release)
                    .entry(id)
                    .and_modify(|existing| {
                        existing.kind = existing.kind.merge(kind);
                        existing.streams.extend(streams.iter().cloned());
                    })
                    .or_insert(GuestRelease { kind, streams });
                self.releasing.store(true, Ordering::Release);
            }
            Source::Owner => {
                let mut owner = locked(&self.owner_release);
                owner.generation = owner.generation.wrapping_add(1).max(1);
                if owner.generation == 1 {
                    owner.seen.clear();
                }
                owner.kind = Some(match owner.kind.filter(|_| owner.pending) {
                    Some(existing) => existing.merge(kind),
                    None => kind,
                });
                owner.pending = true;
                self.releasing.store(true, Ordering::Release);
            }
        }
        self.changed();
        self.notify_wake();
    }

    /// Prunes ended sessions from release tracking and restores the lock-free fast path once
    /// every active owner session has received the release or no guests are streaming.
    fn reconcile_releases(
        &self,
        guest_streams: &BTreeSet<String>,
        live_owners: &BTreeSet<String>,
        streaming: bool,
        owner_gen_before: u64,
    ) {
        let mut release = locked(&self.release);
        release.retain(|_, wanted| {
            wanted.streams.retain(|id| guest_streams.contains(id));
            !wanted.streams.is_empty()
        });
        let mut owner = locked(&self.owner_release);
        owner.seen.retain(|id, _| live_owners.contains(id));
        if owner.pending
            && (!streaming
                || (owner.generation == owner_gen_before
                    && live_owners
                        .iter()
                        .all(|id| owner.seen.get(id).copied() == Some(owner.generation))))
        {
            owner.pending = false;
            owner.kind = None;
            owner.seen.clear();
        }
        if release.is_empty() && !owner.pending {
            self.releasing.store(false, Ordering::Release);
        }
    }

    /// Whether session `s` must let go of held mouse buttons (pointer handoff) or both keys and
    /// mouse buttons (permission revoked). Asked once per control pass and peer; without a
    /// pending release it costs one atomic load.
    pub fn take_release(&self, s: &Session) -> Option<ReleaseKind> {
        if !self.releasing.load(Ordering::Acquire) {
            return None;
        }
        match s.launch.guest() {
            Some(id) => {
                let mut release = locked(&self.release);
                let taken = release
                    .get_mut(&id)
                    .and_then(|wanted| wanted.streams.remove(&s.launch.id).then_some(wanted.kind));
                release.retain(|_, wanted| !wanted.streams.is_empty());
                let owner = locked(&self.owner_release);
                if release.is_empty() && !owner.pending {
                    self.releasing.store(false, Ordering::Release);
                }
                taken
            }
            None => {
                let mut owner = locked(&self.owner_release);
                if !owner.pending {
                    drop(owner);
                    let release = locked(&self.release);
                    let owner = locked(&self.owner_release);
                    if release.is_empty() && !owner.pending {
                        self.releasing.store(false, Ordering::Release);
                    }
                    return None;
                }
                let current = owner.generation;
                if owner.seen.get(&s.launch.id).copied() == Some(current) {
                    return None;
                }
                owner.seen.insert(s.launch.id.clone(), current);
                if owner.seen.len() > 32 {
                    owner.seen.retain(|_, seen| *seen == current);
                }
                Some(owner.kind.unwrap_or(ReleaseKind::Mouse))
            }
        }
    }

    /// Someone used the PC's own mouse.
    fn local_input(&self) {
        let verdict = locked(&self.kbm).input(Source::Owner, Instant::now());
        if let Verdict::Took {
            from: Source::Guest(id),
        } = verdict
        {
            tracing::info!(
                guest = id,
                "the PC's own mouse took pointer control back from a guest"
            );
            self.release_later(Source::Guest(id), ReleaseKind::Mouse);
        }
    }

    /// The guests and the joins waiting, for the console and devices.
    pub fn view(&self, h: &Shared) -> View {
        let config = h.config_snapshot();
        let game = running_game(h);
        let holder = locked(&self.kbm).holder();
        let state = locked(&self.state);
        let owner = game.as_ref().map(|(_, owner)| owner.clone());
        View {
            policy: JoinPolicy::from_config(&config),
            default_permission: policy::default_permission(&config),
            owner_name: owner.as_deref().and_then(|owner| h.device_name(owner)),
            owner,
            max_guests: policy::MAX_GUESTS,
            version: state.version(),
            keyboard_mouse: match holder {
                Source::Guest(id) => Some(id),
                Source::Owner => None,
            },
            guests: state
                .guests()
                .iter()
                .map(|g| GuestView {
                    id: g.id,
                    device: g.device.clone(),
                    name: g.name.clone(),
                    permission: g.permission,
                    streaming: !g.launches.is_empty(),
                    since: g.since,
                    expires: g.expires,
                })
                .collect(),
            waiting: state
                .waiting()
                .map(|r| WaitingView {
                    id: r.id,
                    device: r.device.clone(),
                    name: r.name.clone(),
                    permission: r.permission,
                    seconds_left: APPROVAL_WAIT.saturating_sub(r.asked.elapsed()).as_secs(),
                })
                .collect(),
        }
    }

    /// Lets join request `id` in with `permission`, or with what it asked for without one: its
    /// invite's permission, or the default.
    pub fn approve(
        &self,
        id: u32,
        permission: impl Into<Option<Permission>>,
        lifetime: Option<Duration>,
    ) -> Result<(), ActionError> {
        if lifetime.is_some_and(|l| !(policy::MIN_LIFETIME..=policy::MAX_LIFETIME).contains(&l)) {
            return Err(ActionError::Invalid);
        }
        let approved = locked(&self.state).approve(id, permission, lifetime, unix_now());
        if !approved {
            return Err(ActionError::NotFound);
        }
        self.answered.notify_all();
        self.wake_sweeper();
        tracing::info!(request = id, "join approved");
        Ok(())
    }

    pub fn deny(&self, id: u32) -> Result<(), ActionError> {
        if !locked(&self.state).deny(id) {
            return Err(ActionError::NotFound);
        }
        self.answered.notify_all();
        self.wake_sweeper();
        tracing::info!(request = id, "join denied");
        Ok(())
    }

    pub fn kick(&self, h: &Host, id: u32) -> Result<(), ActionError> {
        let (device, launches) = {
            let mut state = locked(&self.state);
            let device = state.get(id).map(|guest| guest.device.clone());
            (device, state.kick(id).map_err(|_| ActionError::NotFound)?)
        };
        locked(&self.kbm).forget(id);
        tracing::info!(guest = id, "guest kicked");
        if let Some(device) = device {
            keep_reason(h, &device, Ended::Kicked);
        }
        for launch in &launches {
            end_stream(h, launch, Ended::Kicked);
        }
        let still_streaming = locked(&self.state).streaming();
        self.streaming.store(still_streaming, Ordering::Release);
        self.wake_sweeper();
        Ok(())
    }

    pub fn revoke(&self, h: &Host, id: u32) -> Result<(), ActionError> {
        let (device, launches) = {
            let mut state = locked(&self.state);
            let device = state.get(id).map(|guest| guest.device.clone());
            (device, state.revoke(id).map_err(|_| ActionError::NotFound)?)
        };
        self.answered.notify_all();
        locked(&self.kbm).forget(id);
        tracing::info!(guest = id, "guest revoked for this game");
        if let Some(device) = device {
            keep_reason(h, &device, Ended::Revoked);
        }
        for launch in &launches {
            end_stream(h, launch, Ended::Revoked);
        }
        let still_streaming = locked(&self.state).streaming();
        self.streaming.store(still_streaming, Ordering::Release);
        self.wake_sweeper();
        Ok(())
    }

    pub fn set_permission(
        &self,
        h: &Host,
        id: u32,
        permission: Permission,
    ) -> Result<(), ActionError> {
        if !locked(&self.state).set_permission(id, permission) {
            return Err(ActionError::NotFound);
        }
        if !permission.keyboard_mouse() {
            locked(&self.kbm).forget(id);
            self.release_later(Source::Guest(id), ReleaseKind::KeyboardMouse);
        }
        // View only: its controllers leave the PC now; another permission plugs them in again
        // with the guest's next controller input.
        if !permission.gamepads() {
            let keys = locked(&self.pads).get(&id).cloned().unwrap_or_default();
            let mut unplugged = false;
            for key in &keys {
                unplugged |= h.controller_sessions.unplug(key);
            }
            if unplugged {
                let mut epoch = locked(&self.controller_unplugged);
                let slot = epoch.entry(id).or_default();
                *slot = slot.wrapping_add(1).max(1);
            }
        }
        self.wake_sweeper();
        tracing::info!(
            guest = id,
            permission = permission.as_str(),
            "guest permission changed"
        );
        Ok(())
    }

    /// Hands the keyboard and mouse to guest `id`, or back to the owner with none.
    pub fn give_keyboard_mouse(&self, id: Option<u32>) -> Result<(), ActionError> {
        let to = match id {
            Some(id) => {
                let state = locked(&self.state);
                let guest = state.get(id).ok_or(ActionError::NotFound)?;
                if !guest.permission.keyboard_mouse() || guest.launches.is_empty() {
                    return Err(ActionError::Invalid);
                }
                Source::Guest(id)
            }
            None => Source::Owner,
        };
        if let Some(from) = locked(&self.kbm).give(to, Instant::now()) {
            self.release_later(from, ReleaseKind::Mouse);
        }
        tracing::info!(to = ?to, "keyboard and mouse handed over");
        Ok(())
    }

    /// Whether `client` may answer joins and manage guests: the device whose game it is, or one
    /// with Host control.
    pub fn may_manage(&self, h: &Shared, client: &Client) -> bool {
        client.allows_host_control()
            || running_game(h).is_some_and(|(_, owner)| owner == device_uuid(&client.uuid))
    }

    /// Ends every guest place and waiting join request of `device` (when the device is unpaired
    /// or disabled).
    pub fn remove_device(&self, h: &Host, device: &str) {
        let device = device_uuid(device);
        let removed = locked(&self.state).remove_device(device);
        self.finish_removed(h, removed);
    }

    /// Ends every guest place and waiting join request (on unpair-all).
    pub fn remove_all(&self, h: &Host) {
        let removed = locked(&self.state).remove_all();
        self.finish_removed(h, removed);
    }

    fn finish_removed(&self, h: &Host, removed: Vec<(u32, Vec<String>)>) {
        self.answered.notify_all();
        if !removed.is_empty() {
            let mut kbm = locked(&self.kbm);
            for &(id, _) in &removed {
                kbm.forget(id);
            }
            drop(kbm);
            for (id, launches) in removed {
                for launch in &launches {
                    end_stream(h, launch, Ended::Revoked);
                }
                self.unplug_guest_pad(h, id);
            }
            let still_streaming = locked(&self.state).streaming();
            self.streaming.store(still_streaming, Ordering::Release);
        }
        self.wake_sweeper();
    }
}

mod view;
pub use view::{ActionError, GuestView, View, WaitingView};

#[cfg(test)]
mod regression_tests;
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod wake_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn local_mouse_preemption_invokes_control_wake_immediately() {
        let guests = DeviceGuests::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = wakes.clone();
        guests.set_control_wake(Some(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        })));

        // Hand pointer ownership to Guest(7), then trigger physical local mouse input.
        let _ = locked(&guests.kbm).give(Source::Guest(7), Instant::now());
        guests.local_input();
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            locked(&guests.release).get(&7).map(|wanted| wanted.kind),
            Some(ReleaseKind::Mouse)
        );

        // Clearing the waker stops further notifications.
        guests.set_control_wake(None);
        guests.release_later(Source::Guest(7), ReleaseKind::KeyboardMouse);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }
}
