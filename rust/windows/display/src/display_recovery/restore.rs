//! Journal replay and per-display restoration after a host crash or interrupted session.

use super::{Entry, Journal, ManualDisplay, Mode, RecoveryHooks, dpi, dpi_settle, hooks};
use crate::display::{Monitor, RecoveryListing, Snapshot, Topology};
use anyhow::{Context, Result, bail};
use butterpollo_media_policy::topology::Node;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Keep the original value until restoration succeeds (or the operation
/// establishes that the user has since changed it).
pub(super) fn restored<T>(pending: &mut Option<T>, result: Result<()>) -> Result<()> {
    result?;
    *pending = None;
    Ok(())
}

/// How long a physical display may be absent from every available target
/// before its journal entry expires. A display still listed among the
/// available targets keeps its entry; only one gone from all of them
/// expires, after this grace. "Available" is driver-dependent: a
/// powered-off HDMI display can drop its EDID, taking the DXGI enumeration
/// path with it, and vanish from the available targets while staying
/// cabled — connected-but-off does not always stay available.
pub(super) const ABSENT_EXPIRY_GRACE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Whether an entry for a display absent from all available targets has
/// expired. A Rubylight virtual display expires on its second consecutive
/// absence (the first-seen stamp records the first; a single absence may
/// be a transient enumeration miss, and once the stamp exists the host
/// that owned the device is gone, so no time grace applies). A physical
/// one expires after [`ABSENT_EXPIRY_GRACE`] from its stamp.
pub(super) fn expired_absent(
    virtual_display: bool,
    absent_since_unix_ms: Option<u64>,
    now_unix_ms: u64,
) -> bool {
    let Some(since) = absent_since_unix_ms else {
        return false;
    };
    if virtual_display {
        return true;
    }
    let grace_ms = u64::try_from(ABSENT_EXPIRY_GRACE.as_millis()).unwrap_or(u64::MAX);
    now_unix_ms.saturating_sub(since) >= grace_ms
}

pub(super) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Whether an entry carries per-display settings (as opposed to the global
/// limiter/audio/arrangement/baseline entries recovery also keeps).
pub(super) fn is_display_entry(entry: &Entry) -> bool {
    entry.profile.is_some()
        || entry.hdr.is_some()
        || entry.mode.is_some()
        || entry.unverified.is_some()
        || entry.mode_rate.is_some()
        || entry.position.is_some()
        || entry.rotation.is_some()
        || entry.scale.is_some()
}

/// The same for a restore that covers every entry at once, such as the
/// frame limiter or the audio route.
pub(super) fn restored_all(
    kept: &mut Journal,
    stale_only: bool,
    flag: fn(&mut Entry) -> &mut bool,
    result: Result<()>,
) -> Result<()> {
    result?;
    for entry in kept.entries.values_mut() {
        if !stale_only || entry.stale {
            *flag(entry) = false;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecoverScope {
    /// Skip live entries owned by this running process (only replay `stale` leftovers).
    StaleOnlyIfOwned,
    /// The crash watcher has no background audio watcher of its own.
    Crashed,
    /// Replay every entry in the journal, even when this process owns the journal, and
    /// forget what concerns the displays whatever comes of it (`reset()`).
    All,
}

/// Undo what an interrupted host changed. Every step is attempted even when
/// an earlier one fails, and the failures are reported together. A display
/// that is not connected now, such as a TV that was switched off, keeps its
/// own HDR, colour profile, mode and position entries for a later recovery:
/// Windows remembers those settings per display, so they would otherwise
/// stay changed. Failed per-display changes and arrangement restoration are
/// kept for a later recovery as well.
pub(super) fn recover(path: &Path) -> Result<()> {
    recover_with_scope(path, RecoverScope::StaleOnlyIfOwned)
}

pub(super) fn recover_with_scope(path: &Path, scope: RecoverScope) -> Result<()> {
    // Switching to the active input desktop (Winlogon or Default) avoids
    // Access Denied when restoring display HDR or modes across lock transitions.
    crate::desktop::on_input_desktop(|| recover_inline(path, scope))
}

/// [`recover`] right after a host died, once its virtual displays are gone.
pub(super) fn recover_crashed(path: &Path) -> Result<()> {
    crate::desktop::on_input_desktop(|| {
        await_departure(
            path,
            |applied| crate::display_arrangement::unchanged(applied).unwrap_or(false),
            // None are waited for that this host made since.
            || dpi::wait_for_virtual_displays(dpi::LEAVE_AFTER_CRASH, dpi::in_use),
        )?;
        recover_inline(path, RecoverScope::Crashed)
    })
}

/// A dead host's virtual displays leave Windows a moment after it, and Windows then arranges
/// the others once more. Restored before that, a layout would be undone with its record gone;
/// after it, what Windows moved would look like a person's change. So a layout that is still
/// the stream's now goes back whatever Windows makes of it (nothing in `applied`). Waited for
/// once a crash: the journal is nobody's from here on.
pub(super) fn await_departure(
    path: &Path,
    as_applied: impl Fn(&[Node]) -> bool,
    departed: impl FnOnce(),
) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut journal = super::read_journal(path)?;
    if journal.pid == 0
        || journal.pid == std::process::id()
        || !journal.entries.values().any(Entry::concerns_displays)
    {
        return Ok(());
    }
    for entry in journal.entries.values_mut() {
        for (_, applied) in [&mut entry.arrangement, &mut entry.activation]
            .into_iter()
            .flatten()
        {
            if as_applied(applied) {
                applied.clear();
            }
        }
    }
    (journal.pid, journal.started) = (0, 0);
    if let Err(error) = butterpollo_session::state::write_json(path, &journal) {
        tracing::warn!(error = %format!("{error:#}"), "could not note what a dead host's displays leave behind");
    }
    departed();
    Ok(())
}

/// A startup pass reads the desktop on both sides of the layout change.
/// Keep the observations distinct: restoring an arrangement can wake displays.
pub(super) struct Replay<'a> {
    pub hooks: RecoveryHooks,
    pub capture: &'a dyn Fn() -> Result<Snapshot>,
    pub arrange: &'a dyn Fn(&Snapshot, &[Node]) -> Result<()>,
    pub active: &'a dyn Fn() -> Result<RecoveryListing>,
    pub available: &'a dyn Fn() -> Result<RecoveryListing>,
    pub rotation: &'a dyn Fn(&str) -> Result<u32>,
    pub set_rotation: &'a dyn Fn(&str, u32) -> Result<()>,
    pub timing: &'a RestoreTiming<'a>,
    pub hdr: &'a dyn Fn(&Monitor, bool) -> Result<()>,
    pub scale: &'a dyn Fn(&Monitor) -> Result<u32>,
    pub set_scale: &'a dyn Fn(&Monitor, u32) -> Result<()>,
    /// Checks that the scales stay, and puts those back that do not.
    pub settle: &'a dyn Fn(&BTreeMap<String, u32>) -> dpi_settle::Settled,
}

type RestoreTiming<'a> =
    dyn Fn(&str, Mode, Mode, bool, Option<Mode>, Option<u32>) -> Result<Option<Mode>> + 'a;

fn recover_inline(path: &Path, scope: RecoverScope) -> Result<()> {
    replay(
        path,
        scope,
        Replay {
            hooks: RecoveryHooks {
                limiter: hooks::limiter,
                audio: hooks::audio,
                microphone: hooks::microphone,
            },
            capture: &Snapshot::capture_for_recovery,
            arrange: &crate::display_arrangement::restore_arrangement,
            active: &|| Ok(Topology::query()?.recovery_monitors()),
            available: &|| Ok(Topology::query_all()?.available_for_recovery()),
            rotation: &crate::display::rotation,
            set_rotation: &crate::display::set_rotation,
            timing: &crate::display::restore_recorded_mode,
            hdr: &crate::display::set_hdr,
            scale: &crate::display::dpi_scale,
            set_scale: &crate::display::set_dpi_scale,
            settle: &|scales| dpi::settle(scales, |_, set| set()),
        },
    )
}

/// A query failure before the first CCD commit left nothing to adopt.
/// A refused setting after the rest of the layout landed can also be GDI.
pub(super) fn after_partial_layout(
    writes: u64,
    result: &Result<()>,
    capture: impl Fn() -> Result<Snapshot>,
) -> Option<Result<Snapshot>> {
    let error = result.as_ref().err()?;
    if Topology::layout_writes() == writes && !crate::display::restore_was_refused(error) {
        return None;
    }
    Some(capture().or_else(|_| capture()).inspect_err(|error| {
        tracing::warn!(%error, "could not verify the desktop after a partial layout");
    }))
}

pub(super) fn replay(path: &Path, scope: RecoverScope, desktop: Replay<'_>) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut journal: Journal = serde_json::from_slice(&std::fs::read(path)?)?;
    let current_pid = std::process::id();
    let stale_only = !matches!(scope, RecoverScope::All) && journal.pid == current_pid;
    let forget = matches!(scope, RecoverScope::All);
    let directory = path.parent().context("journal directory missing")?;
    let mut failures = Vec::new();
    let mut step = |what: &str, result: Result<()>| {
        if let Err(error) = result {
            failures.push(format!("{what}: {error:#}"));
        }
    };
    // A failed display read must not block or repeat unrelated restoration.
    let mut recovered_hook = false;
    let mut deferred_audio = None;
    let restores_layout = journal
        .entries
        .values()
        .any(|e| (!stale_only || e.stale) && e.arrangement.is_some());
    for (what, flag, restore, retry_after_layout) in [
        (
            "frame limiter",
            (|e: &mut Entry| &mut e.external) as fn(&mut Entry) -> &mut bool,
            desktop.hooks.limiter,
            false,
        ),
        (
            "audio routing",
            |e| &mut e.audio,
            desktop.hooks.audio,
            restores_layout,
        ),
        (
            "microphone routing",
            |e| &mut e.microphone,
            desktop.hooks.microphone,
            false,
        ),
    ] {
        if journal
            .entries
            .values_mut()
            .any(|e| (!stale_only || e.stale) && *flag(e))
        {
            let result = restored_all(&mut journal, stale_only, flag, restore(directory));
            recovered_hook |= result.is_ok();
            if retry_after_layout && result.is_err() {
                deferred_audio = Some((what, flag, restore, result));
            } else {
                step(what, result);
            }
        }
    }

    if !journal
        .entries
        .values()
        .any(|e| (!stale_only || e.has_stale_pending()) && e.concerns_displays())
    {
        return finish(path, journal, stale_only, forget, failures);
    }

    // Before any display write, as what a step moves must not look like a person's change.
    let shown = match before_layout_replay(path, &mut journal, stale_only, desktop.capture) {
        Ok(found) => found,
        Err(error) => {
            if let Some((what, _, _, result)) = deferred_audio {
                step(what, result);
            }
            step("display snapshot", Err(error));
            if !forget && !recovered_hook {
                bail!("display recovery incomplete: {}", failures.join("; "));
            }
            return finish(path, journal, stale_only, false, failures);
        }
    };
    let found = || shown.clone();
    let fallbacks = |entry: &Entry, target: &Snapshot, writes, result: &Result<()>| {
        if let Some(live) = &shown
            && let Some(after) = after_partial_layout(writes, result, desktop.capture)
        {
            entry.fallbacks(target, live, after.as_ref().ok())
        } else {
            Vec::new()
        }
    };
    let mut changes = Vec::new();
    let mut has_pending_arrangements = false;
    let mut layout_incomplete = false;
    let mut journal_updated = false;
    for entry in journal
        .entries
        .values_mut()
        .filter(|e| !stale_only || e.stale)
    {
        if let Some((before, applied)) = &entry.arrangement {
            let writes = Topology::layout_writes();
            let result = entry
                .passes
                .run(before, forget, found, || (desktop.arrange)(before, applied));
            let partial_write = match &result {
                Ok(()) => false,
                Err(error) => {
                    layout_incomplete |= crate::display::restore_was_incomplete(error);
                    Topology::layout_writes() != writes
                        || crate::display::restore_was_refused(error)
                }
            };
            has_pending_arrangements |= result.is_err();
            changes.extend(fallbacks(entry, before, writes, &result));
            if partial_write
                && let Some((_, applied)) = &mut entry.arrangement
                && !applied.is_empty()
            {
                // A partial restore moved displays off `applied`; later retries
                // (including once the missing display returns) must restore
                // `before` instead of treating the shifted layout as user-edited.
                applied.clear();
                journal_updated = true;
            }
            step(
                "display arrangement",
                restored(&mut entry.arrangement, result),
            );
        }
    }
    if !changes.is_empty() || journal_updated {
        if !changes.is_empty() {
            journal.record_fallbacks(changes, stale_only);
        }
        butterpollo_session::state::write_json(path, &journal)?;
    }
    let mut kept = journal.clone();
    // A failed or incomplete active list is not evidence that any display is
    // absent. A failed available-target query still lets known active displays recover.
    let (monitors, active_complete, active_failed) = match (desktop.active)() {
        Ok(listing) => (listing.monitors, listing.complete, false),
        Err(error) => {
            step("display list", Err(error));
            (Vec::new(), false, true)
        }
    };
    let active_unreadable = active_failed || (monitors.is_empty() && !active_complete);
    let available_ids = if active_complete {
        match (desktop.available)() {
            Ok(listing) if listing.complete => Some(
                listing
                    .monitors
                    .into_iter()
                    .map(|m| m.device_id)
                    .collect::<BTreeSet<_>>(),
            ),
            _ => None,
        }
    } else {
        None
    };
    // Entries expired this round, quarantined aside below instead of
    // silently vanishing from the rewritten journal.
    let mut expired: Vec<(String, Entry)> = Vec::new();
    // Scales put back below, checked once the layout is restored.
    let mut scales = BTreeMap::new();
    for (id, entry) in journal
        .entries
        .iter()
        .filter(|(_, e)| !stale_only || e.has_stale_pending())
    {
        let Some(m) = monitors.iter().find(|m| &m.device_id == id) else {
            // Absent from the active displays. Kept while it is still an
            // available target, and for a grace after it vanishes from all
            // of them; expired entries are quarantined aside below, never
            // silently dropped. "Available" is driver-dependent — a
            // powered-off HDMI display can drop its EDID/DXGI path and
            // vanish from the targets while staying cabled. A virtual
            // display's entry expires on its second consecutive absence:
            // the stamp set on the first absence proves the driver took
            // the device with it.
            // Never expire an entry that still has a live non-stale subsystem.
            if (!stale_only || !entry.has_live_subsystem())
                && is_display_entry(entry)
                && let Some(available) = &available_ids
            {
                // A connected but disabled display breaks the absence streak,
                // even though we cannot restore its settings until it is active.
                let pending = kept.entries.get_mut(id).expect("copied display entry");
                let absent_since = pending.absent_since_unix_ms;
                if available.contains(id) {
                    pending.absent_since_unix_ms = None;
                } else if expired_absent(entry.virtual_display, absent_since, now_unix_ms()) {
                    tracing::warn!(
                        display = %entry.output,
                        device_id = %id,
                        virtual_display = entry.virtual_display,
                        "display recovery entry expired: the display is absent from every available target"
                    );
                    expired.push((id.clone(), entry.clone()));
                    kept.entries.remove(id);
                } else if absent_since.is_none() {
                    pending.absent_since_unix_ms = Some(now_unix_ms());
                }
            }
            // Each other setting is restored later only if the display still
            // has the value the stream applied.
            continue;
        };
        let pending = kept.entries.get_mut(id).expect("copied display entry");
        pending.absent_since_unix_ms = None;
        let what = |setting: &str| format!("{} {setting}", m.display_name);
        if (!stale_only || entry.is_profile_stale())
            && let Some((previous, applied, system)) = &entry.profile
        {
            let result = restored(
                &mut pending.profile,
                crate::hdr_profile::restore(m, previous.as_deref(), applied, *system),
            );
            if result.is_ok() {
                pending.profile_stale = None;
            }
            step(&what("colour profile"), result);
        }
        if stale_only && !entry.stale {
            continue;
        }
        if let Some((previous, applied)) = entry.hdr {
            let result = if crate::display::hdr_matches_applied(
                m.hdr_enabled,
                m.hdr_requested,
                applied,
            ) {
                tracing::info!(
                    output = %m.display_name,
                    previous,
                    applied,
                    current = m.hdr_enabled,
                    requested = m.hdr_requested,
                    "restoring HDR after a stream"
                );
                (desktop.hdr)(m, previous)
            } else {
                tracing::info!(
                    output = %m.display_name,
                    previous,
                    applied,
                    current = m.hdr_enabled,
                    requested = m.hdr_requested,
                    "leaving HDR as it is; the display no longer has the value the stream applied"
                );
                Ok(())
            };
            step(&what("HDR"), restored(&mut pending.hdr, result));
        }
        let mut completed = ManualDisplay::default();
        restore_turned(
            entry,
            pending,
            |previous, applied| {
                completed.turn = Some(super::restore_turn(
                    previous,
                    applied,
                    (desktop.rotation)(id)?,
                    |turn| (desktop.set_rotation)(id, turn),
                )?);
                Ok(())
            },
            |previous, applied| {
                let name = crate::display::Topology::current_name(id)?;
                let current = crate::display::mode(&name)?;
                if (
                    current.dmPelsWidth,
                    current.dmPelsHeight,
                    current.dmDisplayFrequency,
                ) == applied
                {
                    crate::display::set_mode(&name, previous.0, previous.1, previous.2)?;
                }
                Ok(())
            },
            |previous, applied, reference| {
                let manual = (desktop.timing)(
                    id,
                    previous,
                    applied,
                    entry.mode_rate_requested,
                    entry.mode_from,
                    reference,
                )?;
                completed.timing = Some((manual.unwrap_or(previous), reference));
                Ok(())
            },
            |setting, result| step(&what(setting), result),
        );
        if let Some((previous, applied)) = entry.scale {
            let tries = pending.scale_tries.entry(id.clone()).or_default();
            let result = (desktop.scale)(m).and_then(|current| {
                if tries.chosen(current)
                    || !restore_scale_needed(entry.scale_requested, current, applied, previous)
                {
                    return Ok(());
                }
                match (desktop.set_scale)(m, previous) {
                    Ok(()) => {
                        scales.insert(id.clone(), previous);
                        Ok(())
                    }
                    Err(error) if tries.again(id, Some(current)) => Err(error),
                    Err(_) => Ok(()),
                }
            });
            step(&what("scale"), restored(&mut pending.scale, result));
        }
        // A failed arrangement can still wake a display that was absent
        // from the first snapshot. Carry its result into any remaining layout.
        if !entry.virtual_display && completed.changed() {
            completed.remember(&mut kept, id, stale_only);
        }
    }
    step(
        "display positions",
        (|| {
            if active_unreadable
                || !journal.entries.values().any(|entry| {
                    entry.position.is_some() && (!stale_only || entry.is_position_stale())
                })
            {
                return Ok(());
            }
            let mut topology = crate::display::Topology::query()?;
            let nodes = topology.nodes()?;
            let positions = journal
                .entries
                .iter()
                .filter(|(_, entry)| !stale_only || entry.is_position_stale())
                .filter_map(|(id, entry)| {
                    let (before, applied) = entry.position?;
                    nodes
                        .iter()
                        .find(|n| &n.device_id == id && n.desired_position == applied)
                        .map(|_| (id.clone(), before))
                })
                .collect::<BTreeMap<_, _>>();
            if !positions.is_empty() {
                topology.set_positions(&positions)?;
            }
            for (id, pending) in &mut kept.entries {
                if (!stale_only || pending.is_position_stale())
                    && nodes.iter().any(|node| &node.device_id == id)
                {
                    pending.position = None;
                    pending.position_stale = None;
                }
            }
            Ok(())
        })(),
    );
    let mut changes = Vec::new();
    for pending in kept.entries.values_mut().filter(|e| !stale_only || e.stale) {
        if let Some((before, applied)) = &pending.activation {
            let writes = Topology::layout_writes();
            let result = pending.passes.run(before, forget, found, || {
                crate::display_arrangement::restore_activation(before, applied)
            });
            let partial_write = match &result {
                Ok(()) => false,
                Err(error) => {
                    layout_incomplete |= crate::display::restore_was_incomplete(error);
                    Topology::layout_writes() != writes
                        || crate::display::restore_was_refused(error)
                }
            };
            changes.extend(fallbacks(pending, before, writes, &result));
            if partial_write
                && let Some((_, applied)) = &mut pending.activation
                && !applied.is_empty()
            {
                applied.clear();
            }
            step(
                "display activation",
                restored(&mut pending.activation, result),
            );
        }
        if let Some((snapshot, excluded)) = &pending.baseline {
            let writes = Topology::layout_writes();
            let result = pending.passes.run(snapshot, forget, found, || {
                snapshot.restore_excluding(excluded)
            });
            if let Err(error) = &result {
                layout_incomplete |= crate::display::restore_was_incomplete(error);
            }
            changes.extend(fallbacks(pending, snapshot, writes, &result));
            step(
                "saved display layout",
                restored(&mut pending.baseline, result),
            );
        }
    }
    kept.record_fallbacks(changes, stale_only);
    // Last, as every step above can make Windows move a scale: the physical
    // baseline from before a virtual display, and the scales put back above.
    for entry in journal.entries.values().filter(|e| !stale_only || e.stale) {
        if let Some(baseline) = &entry.dpi_baseline {
            for (id, percent) in baseline {
                let chosen = entry.scale_tries.get(id).is_some_and(|tries| {
                    let shown = monitors.iter().find(|m| &m.device_id == id);
                    shown
                        .and_then(|m| (desktop.scale)(m).ok())
                        .is_some_and(|now| tries.chosen(now))
                });
                if !chosen {
                    scales.entry(id.clone()).or_insert(*percent);
                }
            }
        }
    }
    if !active_unreadable {
        let outcome = (desktop.settle)(&scales);
        let mut owed = Vec::new();
        // Preserve per-display `entry.scale` for any display whose scale drifted
        // back during settle (previously cleared when `set_dpi_scale` succeeded).
        for id in &outcome.drifted {
            if let Some(orig) = journal.entries.get(id)
                && (!stale_only || orig.stale)
                && let Some(scale_pair) = orig.scale
            {
                let kept_entry = kept.entries.entry(id.clone()).or_default();
                let tries = kept_entry.scale_tries.entry(id.clone()).or_default();
                if !tries.again(id, outcome.left.get(id).copied()) {
                    continue;
                }
                owed.push(id.clone());
                if kept_entry.output.is_empty() {
                    kept_entry.output = orig.output.clone();
                }
                kept_entry.scale = Some(scale_pair);
                kept_entry.scale_requested = orig.scale_requested;
                kept_entry.virtual_display |= orig.virtual_display;
                if orig.stale {
                    kept_entry.stale = true;
                }
            }
        }
        for entry in kept.entries.values_mut().filter(|e| !stale_only || e.stale) {
            owed.extend(dpi::keep_owed(
                entry,
                &outcome,
                has_pending_arrangements,
                now_unix_ms(),
            ));
        }
        if !owed.is_empty() {
            step(
                "Windows scale",
                Err(anyhow::anyhow!("did not stay on {}", owed.join(", "))),
            );
        }
    }
    // HDMI audio may only become available once the arrangement and
    // display settings have settled. A standalone crash watcher exits here.
    if let Some((what, flag, restore, _)) = deferred_audio {
        let mut result = restore(directory);
        if scope == RecoverScope::Crashed {
            // The monitor can be active seconds before the HDMI handshake
            // finishes. Only the standalone watcher waits here.
            for ms in [250, 500, 1000, 2000] {
                if result.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(ms));
                result = restore(directory);
            }
        }
        step(what, restored_all(&mut kept, stale_only, flag, result));
    }
    // After the last step, as each of them can move a display.
    let mut pending_layouts = kept
        .entries
        .values_mut()
        .filter(|e| (!stale_only || e.stale) && e.layout_pending() && !e.passes.none())
        .peekable();
    if !forget && pending_layouts.peek().is_some() {
        let left = (desktop.capture)().ok();
        for entry in pending_layouts {
            entry.passes.note_left(left.clone());
        }
        if let Some(live) = left {
            kept.verify_fallbacks(&live, stale_only);
        }
    }
    // Quarantine expired entries beside the journal, as corrupt journals
    // are, instead of losing them with the rewrite. If the copy cannot be
    // written the entries stay in the journal for a later recovery.
    if !expired.is_empty() {
        let aside = directory.join("display-recovery.expired.json");
        let quarantined: BTreeMap<String, Entry> = expired.iter().cloned().collect();
        match butterpollo_session::state::write_json(&aside, &quarantined) {
            Ok(()) => tracing::warn!(
                quarantined = %aside.display(),
                displays = expired.len(),
                "expired display recovery entries quarantined"
            ),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "could not quarantine expired display recovery entries; keeping them in the journal");
                for (id, entry) in expired {
                    kept.entries.entry(id).or_insert(entry);
                }
            }
        }
    }
    let has_pending_display = kept
        .entries
        .values()
        .any(|e| (!stale_only || e.has_stale_pending()) && e.concerns_displays());
    let listing_incomplete = active_failed || !active_complete || layout_incomplete;
    // A reset that could not read the complete display listing while display
    // restoration is still pending must keep the recovery journal intact and
    // report an error instead of wiping it.
    let keep_unreadable =
        forget && listing_incomplete && (has_pending_display || layout_incomplete);
    if keep_unreadable && failures.is_empty() {
        failures.push(if active_unreadable {
            "display list: display listing is incomplete and no active display was identified"
                .to_string()
        } else {
            "display list: display listing is incomplete and a saved display could not be verified; keeping the restore record"
                .to_string()
        });
    }
    finish(path, kept, stale_only, forget && !keep_unreadable, failures)
}

fn finish(
    path: &Path,
    mut kept: Journal,
    stale_only: bool,
    forget: bool,
    failures: Vec<String>,
) -> Result<()> {
    if !stale_only {
        kept.pid = 0;
        kept.started = 0;
    }
    if forget {
        for entry in kept.entries.values_mut() {
            *entry = Entry {
                output: std::mem::take(&mut entry.output),
                external: entry.external,
                audio: entry.audio,
                microphone: entry.microphone,
                ..Default::default()
            };
        }
    }
    // Keep a valid document so interrupted reads never see partial JSON. Non-stale
    // entries keep this host's PID/start token; un-recovered crash entries have
    // no live lease when `stale_only` is false.
    kept.entries.retain(|_, entry| entry.pending());
    if !stale_only {
        for entry in kept.entries.values_mut() {
            entry.stale = false;
            entry.profile_stale = None;
            entry.position_stale = None;
        }
    } else {
        for entry in kept.entries.values_mut() {
            if !entry.guard_pending() {
                if entry.is_profile_stale() {
                    entry.profile_stale = Some(true);
                }
                if entry.is_position_stale() {
                    entry.position_stale = Some(true);
                }
                entry.stale = false;
            }
        }
    }
    butterpollo_session::state::write_json(path, &kept)?;
    if !failures.is_empty() {
        let failures = failures.join("; ");
        if forget && kept.entries.is_empty() {
            tracing::warn!(%failures, "the display memory was reset, but not every display took its old settings back");
            return Ok(());
        }
        bail!("display recovery incomplete: {failures}");
    }
    Ok(())
}

/// An exclusive layout can replace a manual turn or timing before the
/// individual entry sees it. Persist the decision before the first write
/// so an interrupted replay uses the same desktop on the next attempt.
pub(super) fn before_layout_replay(
    path: &Path,
    journal: &mut Journal,
    stale_only: bool,
    capture: impl FnOnce() -> Result<crate::display::Snapshot>,
) -> Result<Option<crate::display::Snapshot>> {
    if !journal
        .entries
        .values()
        .any(|e| (!stale_only || e.stale) && (e.layout_pending() || e.unverified.is_some()))
    {
        return Ok(None);
    }
    let live = capture()?;
    if protect_layout(journal, stale_only, &live, |_| false)? {
        butterpollo_session::state::write_json(path, journal)?;
    }
    Ok(Some(live))
}

/// Decide ownership from the last desktop visible before the layout write.
/// A retry can outlive the guard, so this also updates the durable target.
pub(super) fn protect_layout(
    journal: &mut Journal,
    stale_only: bool,
    live: &Snapshot,
    held: impl Fn(&str) -> bool,
) -> Result<bool> {
    if live
        .nodes
        .iter()
        .any(|n| n.active && !matches!(live.rotation.get(&n.device_id), Some(1..=4)))
    {
        bail!("active display rotation unavailable");
    }
    let mut changed = journal.verify_fallbacks(live, stale_only);
    for (id, &turn) in &live.rotation {
        changed |= protect_display(journal, stale_only, live, id, turn, held(id));
    }
    Ok(changed)
}

pub(super) fn protect_display(
    journal: &mut Journal,
    stale_only: bool,
    live: &Snapshot,
    id: &str,
    turn: u32,
    held: bool,
) -> bool {
    let entry = journal.entries.get(id);
    if entry.is_some_and(|e| e.virtual_display || (stale_only && !e.stale)) {
        return false;
    }
    let found = entry.map(Entry::pending_settings).unwrap_or_default();
    let mut left = found.clone();
    let mode = live.observe_pending(id, &mut left);
    let mut manual = ManualDisplay::observed(&found, &left, Some(turn), mode);
    // A previous attempt can already have relinquished the turn. The
    // mode still has a reference, but it does not own the current turn.
    let mut layouts = journal.entries.values().filter(|e| !stale_only || e.stale);
    if found.rotation.is_none()
        && (held
            || found.mode_rotation.is_some()
            || layouts.clone().any(|e| e.manual_turns.contains(id)))
    {
        manual.turn = Some((found.mode_rotation.unwrap_or(turn), turn));
    }
    if found.mode.is_none() && (held || layouts.any(|e| e.manual_timings.contains(id))) {
        manual.timing = mode.map(|timing| (timing, Some(turn)));
    }
    manual.remember(journal, id, stale_only)
}

/// Turn a display back, then set its mode back, which was recorded in the shape the display
/// had before it turned. While it cannot be turned back, the mode waits with it: in the turned
/// shape it looks like one somebody set since, and the original would be forgotten.
pub(super) fn restore_turned(
    entry: &Entry,
    pending: &mut Entry,
    turn_back: impl FnOnce(u32, u32) -> Result<()>,
    mode_back: impl FnOnce(Mode, Mode) -> Result<()>,
    mode_rate_back: impl FnOnce(Mode, Mode, Option<u32>) -> Result<()>,
    mut step: impl FnMut(&str, Result<()>),
) {
    if entry.unverified.is_some() {
        return;
    }
    // Older journals recorded the mode's orientation only in the turn.
    // A manual turn ends that lease even if the mode read needs a retry.
    if entry.mode_rate.is_some() {
        pending.mode_rotation = entry.mode_rotation.or(entry.rotation.map(|r| r.0));
    }
    if let Some((previous, applied)) = entry.rotation {
        let result = restored(&mut pending.rotation, turn_back(previous, applied));
        let turned = result.is_ok();
        step("rotation", result);
        if !turned {
            return;
        }
    }
    if let Some((previous, applied)) = entry.mode {
        let result = mode_back(previous, applied);
        step("mode", restored(&mut pending.mode, result));
    }
    if let Some((previous, applied)) = entry.mode_rate {
        let result = mode_rate_back(previous, applied, pending.mode_rotation);
        if result.is_ok() {
            pending.mode_from = None;
            pending.mode_rotation = None;
            pending.mode_rate_requested = false;
        }
        step("mode and refresh", restored(&mut pending.mode_rate, result));
    }
}

/// Whether the scale a stream left on a display is put back. A clean end
/// recorded the scale that landed, so it is put back only while the display
/// still has it. After a crash inside the apply (`requested`) the original
/// comes back whenever the display shows anything else: Windows may have
/// landed on a scale of its own.
pub(crate) fn restore_scale_needed(
    requested: bool,
    current: u32,
    applied: u32,
    previous: u32,
) -> bool {
    current != previous && (requested || current == applied)
}

/// Whether the mode a stream left on a display is put back. `requested`: the
/// journal recorded the mode requested before the apply, not the one that
/// landed. A clean end records the mode the display actually took, so it is
/// put back only while the display still has it. A crash inside the apply
/// leaves the requested mode, and the display may have taken only part of it
/// (a TV takes the resolution and keeps its old rate): every part of its mode
/// is then the requested or the pre-write one, so the original comes back only
/// when the resolution and the refresh each are. Any other mode, such as one
/// the user set by hand after the crash, stays.
pub(crate) fn restore_mode_needed(
    requested: bool,
    current: Mode,
    applied: Mode,
    previous: Mode,
) -> bool {
    let size = |mode: Mode| (mode.0, mode.1);
    let rate_matches = butterpollo_media_policy::display_policy::refresh_matches_exact;
    let mode_matches = |a: Mode, b: Mode| size(a) == size(b) && rate_matches(a.2, b.2);
    mode_matches(current, applied)
        || (requested
            && [applied, previous]
                .iter()
                .any(|m| size(*m) == size(current))
            && [applied, previous]
                .iter()
                .any(|m| rate_matches(m.2, current.2)))
}
