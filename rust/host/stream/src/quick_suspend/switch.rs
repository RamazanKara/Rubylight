//! Pause and play keeps one game and its existing crash-recovery journal alive
//! while a second game uses the normal foreground slot. The launch transition
//! serializes changes. Never look for a leftover journal while this slot is held.
use super::*;
use crate::{
    process::RunningApp,
    state::{AppIdentity, AppStop, Launch, RetainedDisplay, Shared, app_identity},
};
use butterpollo_session::state::App;
use std::collections::BTreeMap;

pub(super) struct Parked {
    app: RunningApp,
    suspended: Suspended,
    was_paused: bool,
    /// Its sound had a route to a device.
    sound: bool,
    displays: BTreeMap<String, RetainedDisplay>,
    rollback: Vec<PreviousDisplay>,
    /// Until the first picture the new game belongs solely to this launch.
    waiting: Option<PendingStream>,
}

impl Parked {
    /// A picture already written by the offer counts just as it does in
    /// [`rollback_unconnected`].
    fn unstarted(&self) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(|pending| !pending.timeline.first_picture_sent())
    }
}

struct PreviousDisplay {
    host: std::sync::Weak<Host>,
    device: String,
    idle: Option<std::time::Instant>,
    stream: butterpollo_media_policy::rtsp::Negotiated,
    display: butterpollo_session::session::DisplayRequest,
}

impl PreviousDisplay {
    fn restore(self, app_id: u32) -> anyhow::Result<()> {
        let Some(h) = self
            .host
            .upgrade()
            .filter(|h| !h.stop.load(Ordering::Acquire))
        else {
            return Ok(());
        };
        let Some(client) = h
            .paired
            .read()
            .unwrap()
            .clients
            .iter()
            .find(|c| c.uuid == self.device && c.active())
            .cloned()
        else {
            return Ok(());
        };
        let launch = crate::launch::steps::build_launch(
            std::net::Ipv4Addr::LOCALHOST.into(),
            &crate::launch::LaunchRequest {
                display: self.display,
                ..Default::default()
            },
            client,
            app_id,
            butterpollo_session::session::Role::Stream,
            [0; 16],
            0,
        );
        let config = crate::stream::effective_config(&h, &launch)?;
        let prepared =
            crate::display_session::prepare_stream(&h, &launch, &self.stream, &config, &|| {
                h.stop.load(Ordering::Acquire)
            })?;
        let display = prepared.display.clone();
        display.set_after_stream(crate::stream::after_stream_overrides(&h, &launch));
        crate::display_session::record_game_display(&h, &launch, &display);
        let replaced = h
            .app_display
            .lock()
            .unwrap()
            .insert(self.device, (display, self.idle));
        drop(replaced);
        Ok(())
    }
}

#[derive(Clone)]
struct PendingStream {
    id: String,
    game: AppIdentity,
    /// Both transports finish this launch's timeline at their first video write.
    /// Keep only the timeline, never the session or its display leases.
    timeline: std::sync::Arc<butterpollo_media_policy::launch_timeline::Timeline>,
}

pub(crate) fn occupied(h: &Host) -> bool {
    h.quick_suspend
        .parked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

/// The next game's demand is unknown. Require room for at least another game
/// the size of this one plus system headroom, even for a very small first game.
fn fits(available: Option<u64>, resident: u64) -> bool {
    const GIB: u64 = 1 << 30;
    resident != 0 && available.is_some_and(|free| free >= 8 * GIB && free - 2 * GIB >= resident)
}

fn allowed(h: &Host, who: Who<'_>) -> Option<String> {
    let Who::Device(device) = who else {
        return permitted(h, who).ok();
    };
    // Re-read both permissions and ownership. A superseded pairing or an
    // extra screen does not grant the right to park another device's game.
    let live = h
        .paired
        .read()
        .ok()?
        .clients
        .iter()
        .find(|c| {
            c.uuid == device.uuid
                && c.cert == device.cert
                && c.active()
                && c.allows(butterpollo_session::native::LAUNCH)
        })?
        .clone();
    permitted(h, Who::Device(&live)).ok()
}

/// A reconnect fixture has no native game process to inspect or freeze. Seed a
/// complete, empty suspension so the real launch can park the simulated app.
#[cfg(feature = "test-support")]
pub fn seed_reconnect_pause(h: &Host) {
    assert!(h.reconnect_fixture().is_some());
    let mut slot = h.quick_suspend.lock();
    assert!(slot.is_none());
    let current = h.current_app.lock().unwrap();
    let app = current.as_ref().unwrap();
    assert!(!app.has_game_process());
    *slot = Some(Suspended {
        complete: true,
        journal: Journal::new((1, 1), &app.name, 1),
        count: 0,
        by: "fixture".into(),
        generation: app.generation.clone(),
    });
    h.quick_suspend.changed(&slot);
}

/// Called under the launch transition, also when rechecking an earlier offer.
fn inspect(h: &Host, who: Who<'_>) -> Option<(String, String, String)> {
    if !enabled(h)
        || h.stop.load(Ordering::Acquire)
        || occupied(h)
        || h.quick_suspend.lock().as_ref().is_some_and(|s| !s.complete)
        || !h.sessions.lock().ok()?.idle()
        || shared(h).is_some()
        || !h.current_app.lock().ok()?.as_ref()?.can_keep_paused()
    {
        return None;
    }
    let by = allowed(h, who)?;
    let (plan, title, generation) = process_plan(h).ok()?;
    let resident = plan.targets.iter().try_fold(0_u64, |sum, target| {
        let usage = butterpollo_win_io::process::usage(target.pid)?;
        if usage.started != target.started || usage.working_set == 0 {
            return None;
        }
        sum.checked_add(usage.working_set)
    })?;
    fits(suspend::available_memory(), resident).then_some((generation, title, by))
}

/// Pair the title and generation under the same transition. A busy host
/// simply omits the option. A status read must never suspend a process.
pub fn read(h: &Host, who: Who<'_>) -> QuickSuspendStatus {
    let turn = h.transition().ok();
    let status = status(h);
    let mut reply = match who {
        Who::Console => status.for_console(),
        Who::Device(_) => status.for_device(),
    };
    if turn.is_some()
        && matches!(status.state, State::Ready | State::Suspended)
        && let Some((generation, title, _)) = inspect(h, who)
        && reply.app_title.as_deref() == Some(&title)
    {
        reply.pause_and_play = Some(generation);
    }
    reply
}

/// A desktop, a co-op slot or a removed game is never a second game.
pub fn can_start(target: &App) -> bool {
    !target
        .extra
        .get("not-installed")
        .is_some_and(|value| value == true)
        && (!target.cmd.trim().is_empty()
            || target
                .extra
                .get("playnite-id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| !id.trim().is_empty()))
}

pub const REFUSED: &str = "The PC can’t keep both games open right now.";

/// The caller holds the launch transition until this guard drops. All normal
/// launch errors roll back to the original game and its original pause state.
#[must_use]
pub struct Switch<'a> {
    host: &'a Host,
    committed: bool,
}

impl<'a> Switch<'a> {
    pub fn begin(h: &'a Host, who: Who<'_>, expected: &str, target: &App) -> Option<Self> {
        if !rubylight_native_api::quick_suspend::valid_generation(expected)
            || !can_start(target)
            || h.current_app.lock().ok()?.as_ref().is_none_or(|current| {
                current.id == target.id() || target.aliases.contains(&current.id)
            })
        {
            return None;
        }
        #[cfg(feature = "test-support")]
        if h.reconnect_fixture().is_some()
            && enabled(h)
            && h.quick_suspend
                .lock()
                .as_ref()
                .is_some_and(|s| s.count == 0)
        {
            return Self::park(h, expected, allowed(h, who)?);
        }
        let (generation, _, by) = inspect(h, who)?;
        if generation != expected {
            return None;
        }
        Self::park(h, &generation, by)
    }

    pub fn park(h: &'a Host, generation: &str, by: String) -> Option<Self> {
        let mut slot = h.quick_suspend.lock();
        if slot.as_ref().is_some_and(|s| !s.complete) {
            return None;
        }
        let was_paused = slot.is_some();
        let suspended = match slot.take() {
            Some(existing) => existing,
            None => match freeze(h, by, &mut suspend::Thaw) {
                Ok(frozen) => frozen,
                Err((_, left)) => {
                    if let Some(left) = left {
                        *slot = Some(*left);
                        h.quick_suspend.changed(&slot);
                    }
                    return None;
                }
            },
        };
        let mut parked = h
            .quick_suspend
            .parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut current = h.current_app.lock().unwrap_or_else(PoisonError::into_inner);
        if h.stop.load(Ordering::Acquire)
            || parked.is_some()
            || suspended.generation != generation
            || current
                .as_ref()
                .is_none_or(|app| app.generation != generation)
        {
            *slot = Some(suspended);
            h.quick_suspend.changed(&slot);
            drop(current);
            drop(parked);
            drop(slot);
            if !was_paused {
                resume_for(h, "the running game changed during Pause and play");
            }
            return None;
        }
        let app = current.take().expect("checked while locked");
        h.starts.remove(&app.owner, &app.generation);
        drop(current);
        // Retain the original leases until the console launch succeeds or
        // the next streamed game needs to set its own display mode.
        let displays =
            std::mem::take(&mut *h.app_display.lock().unwrap_or_else(PoisonError::into_inner));
        *parked = Some(Box::new(Parked {
            app,
            suspended,
            was_paused,
            sound: h
                .app_audio
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some(),
            displays,
            rollback: Vec::new(),
            waiting: None,
        }));
        h.quick_suspend.changed(&slot);
        drop(parked);
        drop(slot);
        h.notes.end_launch();
        h.curtain.end_app();
        Some(Self {
            host: h,
            committed: false,
        })
    }

    /// A retained layout owns the virtual display even while the game sleeps.
    /// Release it before the second launch selects a mode, outside host locks.
    pub(crate) fn prepare_stream(&self, h: &Shared) {
        #[cfg(windows)]
        let _ = remember_windows(h);
        let mut slot = h.quick_suspend.parked.lock().unwrap();
        let Some(parked) = slot.as_mut() else { return };
        let displays = std::mem::take(&mut parked.displays);
        parked.rollback = displays
            .iter()
            .filter(|(_, (display, _))| !display.is_joined())
            .map(|(device, (display, idle))| {
                let (stream, request) = display.paused_request();
                PreviousDisplay {
                    host: std::sync::Arc::downgrade(h),
                    device: device.clone(),
                    idle: *idle,
                    stream,
                    display: request,
                }
            })
            .collect();
        drop(slot);
        drop(displays);
    }

    /// A local launch is complete once the process is running.
    pub fn commit(mut self) {
        let h = self.host;
        #[cfg(windows)]
        let _ = remember_windows(h);
        crate::state::drop_displays_then_audio(
            || {
                h.quick_suspend
                    .parked
                    .lock()
                    .unwrap()
                    .as_mut()
                    .map(|p| std::mem::take(&mut p.displays))
            },
            || {
                h.app_audio
                    .lock()
                    .unwrap()
                    .take_if(|route| std::sync::Arc::strong_count(route) == 1)
            },
        );
        self.committed = true;
    }

    /// The client may still close its tab, reject the answer or never arrive.
    /// Keep the rollback obligation in the host, independent of the socket task.
    pub(crate) fn wait_for_stream(mut self, launch: &Launch) {
        let h = self.host;
        let mut slot = h
            .quick_suspend
            .parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(parked) = slot.as_mut()
            && let Some(game) = h.current_app.lock().unwrap().as_ref().map(app_identity)
        {
            parked.waiting = Some(PendingStream {
                id: launch.id.clone(),
                game,
                timeline: launch.timeline.clone(),
            });
            self.committed = true;
        }
    }
}

/// Save where the first game's windows are before its display goes. The display's
/// own teardown cannot: the game is not the running one any more. The desktop
/// work is done outside every host lock.
#[cfg(windows)]
fn remember_windows(h: &Host) -> Option<()> {
    let slot = || {
        h.quick_suspend
            .parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let output = {
        let slot = slot();
        let parked = slot.as_ref()?;
        let identity = parked.app.display.as_ref()?;
        let (display, _) = parked.displays.values().find(|(display, _)| {
            !display.is_joined() && display.display_identity() == Some(identity)
        })?;
        if parked.app.background || !parked.app.has_game_process() {
            return None;
        }
        display.output()
    };
    let processes = crate::process::session_processes().ok()?;
    let pids = slot().as_ref()?.app.window_processes_in(&processes).ok()?;
    let windows = crate::display_session::game_windows::of_parked(&pids, &output)?;
    slot().as_mut()?.app.displaced = Some(windows);
    Some(())
}

impl Drop for Switch<'_> {
    fn drop(&mut self) {
        if !self.committed {
            restore(self.host, true);
        }
    }
}

/// A later successful foreground launch owns its own game. An unanswered
/// offer from an earlier attempt no longer has the right to close it.
pub(crate) fn superseded(h: &Host, launch: &Launch) {
    if launch.plain_stream()
        && !launch.is_guest_room()
        && launch.guest().is_none()
        && let Some(parked) = h
            .quick_suspend
            .parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
    {
        parked.waiting = None;
    }
}

/// Run on the normal blocking housekeeping pass under the launch transition.
/// Offer expiry, a closed peer, a rejected answer and connection failure all
/// remove the attempt from the registry, even when its task is dropped.
pub(crate) fn rollback_unconnected(h: &Host) -> bool {
    let pending = h
        .quick_suspend
        .parked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|parked| parked.waiting.clone());
    let Some(pending) = pending else { return false };
    {
        let sessions = h.sessions.lock().unwrap();
        if sessions.pending.get(&pending.id).is_some_and(Launch::live)
            || sessions.active.contains_key(&pending.id)
            || sessions.teardown.contains_key(&pending.id)
            || sessions.has_stream_session()
        {
            return false;
        }
    }
    // A new launch may have superseded the old offer while we looked.
    let mut slot = h
        .quick_suspend
        .parked
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(parked) = slot.as_mut() else {
        return false;
    };
    if parked.waiting.as_ref().is_none_or(|p| p.id != pending.id) || h.stop.load(Ordering::Acquire)
    {
        return false;
    }
    parked.waiting = None;
    drop(slot);
    // Check after the session and its teardown have left the registry.
    // The send worker can complete while we wait for the registry lock.
    if pending.timeline.first_picture_sent() {
        return false;
    }
    h.stop_app_if(AppStop::LaunchFailed, Some(pending.game))
}

/// Whether the sound route outlives the second game's stop: that game's stream
/// never came and the first one, which had a route, goes on. Without it that
/// game would play on the PC's speakers.
pub(crate) fn keeps_sound(h: &Host, failed: bool) -> bool {
    h.quick_suspend
        .parked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|parked| parked.sound && (failed || parked.unstarted()))
}

/// A normal exit returns to a paused game. A failed launch restores the
/// previous pause state, including a pause the player requested earlier.
pub(crate) fn restore(h: &Host, failed: bool) {
    let mut slot = h.quick_suspend.lock();
    let mut parked = h
        .quick_suspend
        .parked
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if parked.is_none() {
        return;
    }
    let mut current = h.current_app.lock().unwrap_or_else(PoisonError::into_inner);
    if current.is_some() || slot.is_some() {
        return;
    }
    let saved = *parked.take().expect("checked while locked");
    // Quit can beat the next housekeeping tick, even during teardown.
    let unstarted = saved.unstarted();
    let Parked {
        app,
        suspended,
        was_paused,
        displays,
        rollback,
        ..
    } = saved;
    // A previous Replace or Terminate prompt can still name this same
    // process. A return must require a fresh confirmation on every device.
    *h.confirmations.lock().unwrap() = Default::default();
    h.quick_suspend.returns.fetch_add(1, Ordering::Release);
    h.starts.foreground("", &app.owner, &app.generation);
    let app_id = app.id;
    *current = Some(app);
    *slot = Some(suspended);
    h.quick_suspend.changed(&slot);
    drop(current);
    drop(parked);
    drop(slot);
    let replaced = std::mem::replace(&mut *h.app_display.lock().unwrap(), displays);
    drop(replaced);
    if failed || unstarted {
        for display in rollback {
            if let Err(error) = display.restore(app_id) {
                tracing::warn!(%error, "could not restore the paused game's display; will prepare it on reconnect");
            }
        }
        if !was_paused {
            resume_for(h, "the second game did not start");
        }
    }
    h.wake_maintenance();
}

/// Shutdown and an account change end both games. Thaw the saved game before
/// asking it to close, without holding any tracker lock during its cleanup.
pub(crate) fn close(h: &Host, why: AppStop<'_>) {
    let slot = h.quick_suspend.lock();
    let parked = h
        .quick_suspend
        .parked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(parked) = parked else { return };
    let recovery = recover(&parked.suspended.journal, &mut suspend::Thaw);
    settle(h, &parked.suspended.journal, &recovery, why.reason());
    h.quick_suspend.changed(&slot);
    drop(slot);
    h.end_app(Some(parked.app), why);
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
