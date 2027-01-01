use super::*;
use crate::display::hdr_matches_applied as restore_hdr_needed;
use crate::display::monitor;

/// Exercise the real adoption and recording rules in a private journal, without
/// installing a process-wide recovery path or spawning a watcher.
pub(crate) fn adopt_mode_in<'a>(
    path: &'a Path,
    id: &'a str,
    found: &Pending,
    left: &Pending,
    reference: Option<u32>,
    observed: (u32, Mode),
) -> Result<impl FnMut(Mode, Mode, Option<Mode>) -> Result<()> + 'a> {
    update_journal_at(path, 0, 0, |journal| {
        adopt_in(
            journal,
            id,
            "TV",
            found,
            left,
            Some(observed.0),
            Some(observed.1),
        );
    })?;
    Ok(move |before, applied, pending| {
        update_journal_at(path, 0, 0, |journal| {
            let entry = journal.entries.entry(id.into()).or_default();
            note_mode(entry, before, applied, pending, reference);
        })?;
        Ok(())
    })
}

#[test]
fn hdr_is_restored_only_while_the_display_has_the_applied_value() {
    assert!(restore_hdr_needed(true, true, true));
    assert!(restore_hdr_needed(false, false, false));
    assert!(!restore_hdr_needed(false, false, true));
    assert!(!restore_hdr_needed(true, true, false));
    // Windows 11 exclusive-fullscreen SDR app drops active mode while leaving
    // the HDR user switch armed: applied=true still needs restoring to off,
    // while applied=false must respect that the user re-enabled HDR.
    assert!(restore_hdr_needed(false, true, true));
    assert!(!restore_hdr_needed(false, true, false));
}

#[test]
fn a_crashed_streams_mode_is_restored_only_while_the_display_shows_what_the_stream_set() {
    let original = (3840, 2160, 60000);
    let requested = (1920, 1080, 120000);
    // A TV can take the resolution and keep its old rate, or the rate alone.
    let kept_rate = (1920, 1080, 60000);
    let kept_size = (3840, 2160, 120000);
    // A mode the user set by hand after the crash.
    let by_hand = (2560, 1440, 144000);
    // A clean end records the mode the display actually took: it is put back
    // only while the display still has it, and a change the user made since
    // stays.
    assert!(restore_mode_needed(false, kept_rate, kept_rate, original));
    assert!(!restore_mode_needed(false, requested, kept_rate, original));
    // A crash can leave the requested mode recorded while the display landed
    // on part of it: the original still comes back.
    assert!(restore_mode_needed(true, requested, requested, original));
    assert!(restore_mode_needed(true, kept_rate, requested, original));
    assert!(restore_mode_needed(true, kept_size, requested, original));
    // A mode that is none of it was set by the user since: it stays.
    assert!(!restore_mode_needed(true, by_hand, requested, original));
    assert!(!restore_mode_needed(
        true,
        (3840, 2160, 144000),
        requested,
        original
    ));
}

#[test]
fn a_virtual_displays_mode_is_marked_from_its_first_write_and_keeps_the_original() {
    let (cover, inner) = ((1972, 1248, 480_000), (2448, 1848, 480_000));
    let mut entry = Entry::default();
    note_virtual_mode(&mut entry, cover, inner, true);
    assert!(entry.pending() && entry.virtual_display && entry.mode_rate_requested);
    note_virtual_mode(&mut entry, cover, inner, false);
    assert_eq!(entry.mode_rate, Some((cover, inner)));
    assert!(!entry.mode_rate_requested);
    // Back again: what the display had before the first change stays the way back.
    note_virtual_mode(&mut entry, inner, cover, true);
    assert_eq!(entry.mode_rate, Some((cover, cover)));
}

#[test]
fn a_hand_set_mode_with_the_same_refresh_survives_a_crashed_apply() {
    // 3840x2160@60 desktop, the stream asks 1920x1080@60, the host crashes during the
    // apply, and the user then sets 2560x1440@60: only the refresh matches.
    let original = (3840, 2160, 60000);
    let requested = (1920, 1080, 60000);
    assert!(!restore_mode_needed(
        true,
        (2560, 1440, 60000),
        requested,
        original
    ));
    // The requested mode, or the original that never changed, still comes back.
    assert!(restore_mode_needed(true, requested, requested, original));
    assert!(restore_mode_needed(true, original, requested, original));
}

#[test]
fn restore_mode_needed_distinguishes_59_94_from_60_00() {
    let original = (3840, 2160, 60_000);
    let applied = (3840, 2160, 59_940);
    // Still at the stream's 59.940 Hz mode (or within 5 mHz): restore 60.000 Hz.
    assert!(restore_mode_needed(false, applied, applied, original));
    assert!(restore_mode_needed(
        false,
        (3840, 2160, 59_941),
        applied,
        original
    ));
    // User already put 60.000 Hz back by hand: do not treat 60.000 as 59.940.
    assert!(!restore_mode_needed(false, original, applied, original));
    // Conversely, if stream set 60.000 over 120.000 and user switched to 59.940 by hand,
    // crash recovery must keep the user's 59.940 choice.
    assert!(!restore_mode_needed(
        true,
        (3840, 2160, 59_940),
        (3840, 2160, 60_000),
        (3840, 2160, 120_000)
    ));
}

#[test]
fn a_requested_mode_entry_keeps_its_marker_until_released() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("display-recovery.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "pid": 0,
            "started": 0,
            "entries": {"tv": {
                "output": r"\\.\DISPLAY2",
                "mode": null,
                "hdr": null,
                "mode_rate": [[3840, 2160, 60000], [1920, 1080, 120000]],
                "mode_rate_requested": true,
            }},
        }))?,
    )?;
    // The marker survives the read so recovery restores unconditionally, and
    // a journal from before the marker existed reads as an actual mode.
    let journal: Journal = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert!(journal.entries["tv"].mode_rate_requested);
    let older: Entry = serde_json::from_str(
        r#"{"output":"","mode":null,"hdr":null,"mode_rate":[[3840,2160,60000],[1920,1080,120000]]}"#,
    )?;
    assert!(!older.mode_rate_requested);
    // A clean end clears the mode and its marker together.
    release_in(&path, "tv")?;
    let journal: Journal = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert!(journal.entries.is_empty());
    Ok(())
}

#[test]
fn the_next_arrangement_adopts_the_original_layout_after_a_failed_restore() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("display-recovery.json");
    assert!(read_pending_arrangement(&path)?.is_none());
    let before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["physical"]],
        "modes": {"physical": {"w": 2560, "h": 1440, "num": 120, "den": 1}},
        "primary": "physical"
    }))?;
    let mut pending = Some((before, Vec::new()));
    assert!(restored(&mut pending, Err(anyhow::anyhow!("Windows is busy"))).is_err());
    let mut journal = Journal::default();
    journal.entries.insert(
        "display-arrangement".into(),
        Entry {
            arrangement: pending.clone(),
            ..Default::default()
        },
    );
    // Guard teardown can succeed after the arrangement failed. Releasing
    // this display must not release the layout needed by the retry.
    journal.entries.insert(
        "physical".into(),
        Entry {
            mode_rate: Some(((2560, 1440, 120000), (3840, 2160, 60000))),
            ..Default::default()
        },
    );
    butterpollo_session::state::write_json(&path, &journal)?;
    release_in(&path, "physical")?;
    journal = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert!(!journal.entries.contains_key("physical"));
    let original = read_pending_arrangement(&path)?.expect("unfinished layout");
    assert_eq!(original.nodes[0].device_id, "physical");
    assert!(original.nodes[0].active);
    assert_eq!(original.nodes[0].mode.width, 2560);
    restored(&mut pending, Ok(()))?;
    journal
        .entries
        .get_mut("display-arrangement")
        .unwrap()
        .arrangement = pending;
    butterpollo_session::state::write_json(&path, &journal)?;
    assert!(read_pending_arrangement(&path)?.is_none());
    // Corrupt recovery data must not be overwritten by a new baseline.
    std::fs::write(&path, b"{")?;
    assert!(read_pending_arrangement(&path).is_err());
    Ok(())
}
#[test]
fn microphone_recovery_survives_journal_rewrites() -> Result<()> {
    let entry = Entry {
        microphone: true,
        ..Default::default()
    };
    let retained = entry.clone();
    let mut reloaded: Entry = serde_json::from_slice(&serde_json::to_vec(&retained)?)?;
    assert!(reloaded.microphone);
    assert!(reloaded.pending());
    reloaded.microphone = false;
    assert!(!reloaded.pending());
    let old: Entry = serde_json::from_str(r#"{"output":"","mode":null,"hdr":null}"#)?;
    assert!(!old.microphone);
    Ok(())
}
#[test]
fn failed_display_settings_survive_the_next_recovery_journal() -> Result<()> {
    let original = Entry {
        hdr: Some((false, true)),
        mode: Some(((3840, 2160, 60), (1920, 1080, 120))),
        profile: Some((None, "stream.icm".into(), false)),
        ..Default::default()
    };
    let mut pending = original.clone();
    assert!(restored(&mut pending.hdr, Err(anyhow::anyhow!("busy"))).is_err());
    restored(&mut pending.mode, Ok(()))?;
    assert!(restored(&mut pending.profile, Err(anyhow::anyhow!("busy"))).is_err());
    let mut reloaded: Entry = serde_json::from_slice(&serde_json::to_vec(&pending)?)?;
    assert_eq!(reloaded.hdr, original.hdr);
    assert_eq!(reloaded.profile, original.profile);
    assert!(reloaded.mode.is_none());
    restored(&mut reloaded.hdr, Ok(()))?;
    restored(&mut reloaded.profile, Ok(()))?;
    assert!(!reloaded.pending());
    Ok(())
}
#[test]
fn failed_limiter_audio_activation_and_layout_restores_stay_pending() -> Result<()> {
    let layout = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["tv"]],
        "modes": {"tv": {"w": 3840, "h": 2160, "num": 60, "den": 1}},
        "primary": "tv"
    }))?;
    let original = Entry {
        external: true,
        audio: true,
        activation: Some((layout.clone(), Vec::new())),
        baseline: Some((layout, vec!["virtual".into()])),
        ..Default::default()
    };
    let mut kept = Journal::default();
    kept.entries.insert("tv".into(), original.clone());
    kept.entries.insert(
        "monitor".into(),
        Entry {
            external: true,
            ..Default::default()
        },
    );
    // The endpoint is missing and the VDD is tearing down: nothing is lost.
    assert!(
        restored_all(
            &mut kept,
            false,
            |e| &mut e.audio,
            Err(anyhow::anyhow!("gone"))
        )
        .is_err()
    );
    let pending = kept.entries.get_mut("tv").unwrap();
    assert!(restored(&mut pending.activation, Err(anyhow::anyhow!("busy"))).is_err());
    assert!(restored(&mut pending.baseline, Err(anyhow::anyhow!("busy"))).is_err());
    // The limiter came back: every entry drops its flag.
    restored_all(&mut kept, false, |e| &mut e.external, Ok(()))?;
    assert!(!kept.entries["monitor"].pending());
    let reloaded: Journal = serde_json::from_slice(&serde_json::to_vec(&kept)?)?;
    let tv = &reloaded.entries["tv"];
    assert!(tv.audio && !tv.external);
    assert!(tv.activation.is_some() && tv.baseline.is_some());
    assert_eq!(tv.baseline.as_ref().unwrap().1, ["virtual"]);
    let mut tv = tv.clone();
    restored(&mut tv.activation, Ok(()))?;
    restored(&mut tv.baseline, Ok(()))?;
    tv.audio = false;
    assert!(!tv.pending());
    Ok(())
}
#[test]
fn a_turned_or_scaled_display_gets_its_original_back_unless_the_user_changed_it() -> Result<()> {
    let mut set = Vec::new();
    put_back(Ok(2), 1, 2, |previous| {
        set.push(previous);
        Ok(())
    })?;
    // Turned again at the PC since: the user's rotation stays.
    put_back(Ok(4), 1, 2, |previous| {
        set.push(previous);
        Ok(())
    })?;
    assert_eq!(set, [1]);
    // A display that cannot be read, or refuses, keeps its entry for later.
    let mut pending = Some((100, 150));
    let gone = put_back(Err(anyhow::anyhow!("gone")), 100, 150, |_| {
        panic!("not read")
    });
    assert!(restored(&mut pending, gone).is_err());
    let refused = put_back(Ok(150), 100, 150, |_| bail!("busy"));
    assert!(restored(&mut pending, refused).is_err());
    assert_eq!(pending, Some((100, 150)));
    // A journal from before rotation and scale were kept reads without them.
    let old: Entry = serde_json::from_str(r#"{"output":"","mode":null,"hdr":null}"#)?;
    assert!(old.rotation.is_none() && old.scale.is_none());
    // Either one alone keeps the entry, and recovery keeps both until restored.
    let turned = Entry {
        rotation: Some((1, 2)),
        scale: Some((100, 150)),
        ..Default::default()
    };
    assert!(turned.pending());
    let kept = turned.clone();
    assert_eq!(
        (kept.rotation, kept.scale),
        (Some((1, 2)), Some((100, 150)))
    );
    Ok(())
}
#[test]
fn stalled_watcher_exit_is_bounded() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let mut child = Command::new("cmd.exe")
        .args(["/C", "set /p waiting="])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let started = std::time::Instant::now();
    wait_for_watch(&mut child)?;
    // Bounded by the 100 ms grace and the wait after the kill, not by how
    // quickly a busy PC ends the process.
    assert!(
        started.elapsed()
            < std::time::Duration::from_millis(100 + u64::from(KILLED_WATCH_EXIT_MS) + 1000)
    );
    assert_eq!(
        // SAFETY: Child retains its process handle through this bounded exit check.
        unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 1000) },
        WAIT_OBJECT_0
    );
    assert!(!child.wait()?.success());
    Ok(())
}
/// A killed watcher that takes `exit_ms` to go, as on a busy PC.
fn stop_slow_watch(exit_ms: u32) -> (Result<()>, Vec<u32>, bool) {
    let mut waits = Vec::new();
    let killed = std::cell::Cell::new(false);
    let result = stop_watch(
        |ms| {
            waits.push(ms);
            if killed.get() && ms >= exit_ms {
                WAIT_OBJECT_0
            } else {
                WAIT_TIMEOUT
            }
        },
        || {
            killed.set(true);
            Ok(())
        },
    );
    (result, waits, killed.get())
}
#[test]
fn a_killed_watcher_slow_to_exit_on_a_busy_pc_stops() {
    let (result, waits, killed) = stop_slow_watch(1500);
    result.unwrap();
    assert!(killed);
    assert_eq!(waits, [100, KILLED_WATCH_EXIT_MS]);
    let (result, _, _) = stop_slow_watch(KILLED_WATCH_EXIT_MS + 1);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("did not stop within 2000 ms of being killed")
    );
}
#[test]
fn completed_journal_wakes_watcher_while_host_is_alive() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let pid = std::process::id();
    let journal = Journal {
        pid,
        started: identity(pid)?.unwrap(),
        ..Default::default()
    };
    butterpollo_session::state::write_json(
        &directory.path().join("display-recovery.json"),
        &journal,
    )?;
    let done = watch_done(pid)?;
    // SAFETY: `done` owns the event while the watcher opens and waits for it.
    unsafe { ResetEvent(HANDLE(done.as_raw_handle()))? };
    let path = directory.path().to_owned();
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(wait_and_recover(pid, &path));
    });
    // SAFETY: `done` still owns this handle. A signal before the wait must be retained.
    unsafe { SetEvent(HANDLE(done.as_raw_handle()))? };
    received.recv_timeout(std::time::Duration::from_secs(2))??;
    let after: Journal = serde_json::from_slice(&std::fs::read(
        directory.path().join("display-recovery.json"),
    )?)?;
    assert_eq!(after.pid, pid);
    Ok(())
}
#[test]
fn a_display_that_cannot_be_turned_back_yet_keeps_the_desktops_mode() {
    let (desk, stream) = ((2560, 1440, 60000), (1920, 1080, 120000));
    let entry = Entry {
        mode: Some(((2560, 1440, 60), (1920, 1080, 120))),
        mode_rate: Some((desk, stream)),
        rotation: Some((1, 2)),
        scale: Some((100, 150)),
        ..Default::default()
    };
    // The host crashed with the display in portrait, and Windows refuses the first turn back.
    let mut pending = entry.clone();
    let mut failed = Vec::new();
    restore_turned(
        &entry,
        &mut pending,
        |_, _| bail!("busy"),
        |_, _| panic!("read in the turned shape"),
        |_, _, _| panic!("read in the turned shape"),
        |setting, result| {
            if result.is_err() {
                failed.push(setting.to_owned());
            }
        },
    );
    assert_eq!(failed, ["rotation"]);
    assert_eq!(pending.rotation, entry.rotation);
    assert_eq!(
        (pending.mode, pending.mode_rate),
        (entry.mode, entry.mode_rate)
    );
    // The next pass turns it back, and then its resolution and refresh.
    let entry: Entry = serde_json::from_slice(&serde_json::to_vec(&pending).unwrap()).unwrap();
    let mut pending = entry.clone();
    let mut set = Vec::new();
    restore_turned(
        &entry,
        &mut pending,
        |previous, _| {
            assert_eq!(previous, 1);
            Ok(())
        },
        |_, _| Ok(()),
        |previous, applied, _| {
            // Upright again, the display shows what the stream set.
            if restore_mode_needed(false, stream, applied, previous) {
                set.push(previous);
            }
            Ok(())
        },
        |_, result| result.unwrap(),
    );
    assert_eq!(set, [desk]);
    assert!(pending.rotation.is_none() && pending.mode.is_none() && pending.mode_rate.is_none());
    assert_eq!(pending.scale, entry.scale, "not its to restore");
}

/// Replay the startup journal without touching the actual display. A manual
/// turn must stay in place even if reading the mode fails on the first pass.
pub(crate) fn replay_turned_mode(
    path: &Path,
    rotation: u32,
    restore: impl FnOnce(Mode, Mode, Option<u32>) -> Result<()>,
) -> Result<()> {
    let mut journal = read_journal(path)?;
    let entry = journal.entries.get_mut("tv").unwrap();
    let mut pending = entry.clone();
    let mut outcome = Ok(());
    restore_turned(
        entry,
        &mut pending,
        |before, applied| put_back(Ok(rotation), before, applied, |_| panic!("manual turn")),
        |_, _| unreachable!(),
        restore,
        |_, result| outcome = result,
    );
    *entry = pending;
    journal.entries.retain(|_, entry| entry.pending());
    butterpollo_session::state::write_json(path, &journal)?;
    outcome
}

#[test]
fn a_setting_somebody_changed_since_leaves_the_entry_when_a_stream_takes_it_over() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("display-recovery.json");
    let entry = Entry {
        output: r"\\.\DISPLAY2".into(),
        hdr: Some((false, true)),
        mode_rate: Some(((3840, 2160, 60000), (1920, 1080, 120000))),
        mode_rate_requested: true,
        rotation: Some((1, 2)),
        scale: Some((100, 125)),
        scale_requested: true,
        profile: Some((None, "hdr.icm".into(), false)),
        ..Default::default()
    };
    let journal = Journal {
        entries: BTreeMap::from([("tv".into(), entry.clone())]),
        ..Default::default()
    };
    butterpollo_session::state::write_json(&path, &journal)?;
    let found = pending_in(&path, "tv")?;
    // Taken over whole, it stays as it is; Windows' own landed scale is no change.
    let mut kept = entry.clone();
    let landed = Pending {
        scale: Some((100, 150)),
        ..found.clone()
    };
    forget_changed(&mut kept, &found, &landed);
    assert_eq!(serde_json::to_value(&kept)?, serde_json::to_value(&entry)?);
    // 150 % and 270° by hand: a crash of the next stream must not bring 100 % and 0° back.
    let left = Pending {
        rotation: None,
        scale: None,
        ..found.clone()
    };
    forget_changed(&mut kept, &found, &left);
    assert!(kept.rotation.is_none() && kept.scale.is_none() && !kept.scale_requested);
    assert_eq!((kept.hdr, kept.mode_rate), (entry.hdr, entry.mode_rate));
    assert!(kept.mode_rate_requested);
    forget_changed(&mut kept, &found, &Pending::default());
    assert!(!kept.guard_pending() && !kept.mode_rate_requested);
    assert!(
        kept.profile.is_some(),
        "the colour profile has its own lease"
    );
    Ok(())
}
#[test]
fn a_kept_entry_gives_its_originals_until_released() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("display-recovery.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "pid": 0,
            "started": 0,
            "entries": {"tv": {
                "output": r"\\.\DISPLAY2",
                "mode": null,
                "hdr": [false, true],
                "mode_rate": [[3840, 2160, 60000], [1920, 1080, 120000]],
                "profile": [null, "hdr.icm", false],
                "rotation": [1, 2],
                "scale": [100, 150],
            }},
        }))?,
    )?;
    assert_eq!(
        pending_in(&path, "tv")?,
        Pending {
            hdr: Some((false, true)),
            mode: Some(((3840, 2160, 60000), (1920, 1080, 120000))),
            mode_requested: false,
            mode_from: None,
            mode_rotation: None,
            profile: Some((None, "hdr.icm".into())),
            rotation: Some((1, 2)),
            scale: Some((100, 150)),
            scale_requested: false,
        }
    );
    assert_eq!(pending_in(&path, "monitor")?, Pending::default());
    // Releasing the display settings keeps the colour profile's entry.
    release_in(&path, "tv")?;
    assert_eq!(
        pending_in(&path, "tv")?,
        Pending {
            profile: Some((None, "hdr.icm".into())),
            ..Default::default()
        }
    );
    Ok(())
}
#[test]
fn exited_process_handles_do_not_keep_recovery_journals_owned() {
    use std::os::windows::process::CommandExt;
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/C", "exit", "0"])
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    // Child still retains its process handle here, just like SCM/watchers.
    assert_eq!(identity(pid).unwrap(), None);
    assert!(identity(std::process::id()).unwrap().is_some());
}

#[test]
fn recover_pending_retries_after_incomplete_and_stops_once_restored() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("display-recovery.json");
    let kept = Journal {
        pid: 0,
        started: 0,
        entries: BTreeMap::from([(
            "display1".into(),
            Entry {
                hdr: Some((false, true)),
                ..Default::default()
            },
        )]),
    };
    butterpollo_session::state::write_json(&path, &kept).unwrap();

    // First retry fails (e.g. Access denied on Winlogon): pending journal remains.
    let err =
        recover_pending_at(&path, |_| anyhow::bail!("Access is denied. (os error 5)")).unwrap_err();
    assert!(err.to_string().contains("Access is denied"));
    assert!(path.exists());

    // Second retry succeeds and removes the journal.
    let restored = recover_pending_at(&path, |p| {
        std::fs::remove_file(p)?;
        Ok(())
    })
    .unwrap();
    assert!(restored);
    assert!(!recover_pending_at(&path, |_| unreachable!()).unwrap());
}

#[test]
fn recover_pending_skips_when_current_process_owns_a_live_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("display-recovery.json");
    let pid = std::process::id();
    let live = Journal {
        pid,
        started: identity(pid).unwrap().unwrap(),
        entries: BTreeMap::from([(
            "display1".into(),
            Entry {
                hdr: Some((false, true)),
                ..Default::default()
            },
        )]),
    };
    butterpollo_session::state::write_json(&path, &live).unwrap();

    let ran = recover_pending_at(&path, |_| panic!("must not recover live host journal")).unwrap();
    assert!(!ran);
}

#[test]
fn unreadable_display_recovery_journal_is_quarantined_cleanly() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    std::fs::write(&path, b"{not valid json")?;

    let outcome = initialize_in(&path, |_| {
        unreachable!("corrupt journal must not run recover")
    })?;
    assert!(outcome.is_some());
    assert!(!path.exists());
    assert!(dir.path().join("display-recovery.corrupt.json").exists());
    assert!(!has_pending());
    Ok(())
}

#[test]
fn a_display_recovery_journal_another_program_holds_is_kept_and_read_later() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_DELETE: u32 = 4;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let crashed = Journal {
        entries: BTreeMap::from([(
            "tv".into(),
            Entry {
                hdr: Some((false, true)),
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    butterpollo_session::state::write_json(&path, &crashed)?;
    let bytes = std::fs::read(&path)?;
    // The file can be moved while it is held, but not read.
    let held = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_DELETE)
        .open(&path)?;

    let pending = AtomicBool::new(false);
    let unread = |_: &Path| -> Result<()> { unreachable!("nothing was read to recover") };
    assert!(initialize_in_with(&path, &pending, unread)?.is_some());
    assert!(pending.load(Ordering::Acquire));
    assert!(recover_pending_at_with(&path, &pending, unread).is_err());
    assert!(pending.load(Ordering::Acquire));
    assert!(update_journal_at(&path, 1, 1, |_| {}).is_err());
    drop(held);

    assert_eq!(std::fs::read(&path)?, bytes);
    Ok(())
}

#[test]
fn pending_leftover_entries_remain_recoverable_when_journal_marked_stale() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let pid = std::process::id();
    let mixed = Journal {
        pid,
        started: identity(pid)?.unwrap(),
        entries: BTreeMap::from([
            (
                "tv".into(),
                Entry {
                    hdr: Some((false, true)),
                    stale: true,
                    ..Default::default()
                },
            ),
            (
                "monitor".into(),
                Entry {
                    hdr: Some((false, true)),
                    stale: false,
                    ..Default::default()
                },
            ),
        ]),
    };
    butterpollo_session::state::write_json(&path, &mixed)?;

    let mut ran = false;
    let recovered = recover_pending_at(&path, |p| {
        ran = true;
        let mut journal = read_journal(p)?;
        journal.entries.remove("tv");
        butterpollo_session::state::write_json(p, &journal)
    })?;
    assert!(recovered);
    assert!(ran);
    // Live entry stays untouched and no longer counts as pending recovery.
    assert!(!path_has_pending_recovery(&path));
    assert!(read_journal(&path)?.entries.contains_key("monitor"));
    Ok(())
}

#[test]
fn startup_and_retry_keep_pending_set_until_offline_display_entries_clear() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let offline = Journal {
        pid: 0,
        started: 0,
        entries: BTreeMap::from([(
            "tv".into(),
            Entry {
                hdr: Some((false, true)),
                ..Default::default()
            },
        )]),
    };
    butterpollo_session::state::write_json(&path, &offline)?;

    // Startup recovery succeeds for online displays while keeping the offline TV entry.
    let pending = AtomicBool::new(false);
    let incomplete = initialize_in_with(&path, &pending, |_| Ok(()))?;
    assert!(incomplete.is_none());
    assert!(
        pending.load(Ordering::Acquire),
        "offline display retained in journal must keep pending startup recovery active"
    );

    // First retry while TV is still offline returns Err (so DisplayRecoveryRetry backs off)
    // and keeps pending set.
    let first = recover_pending_at_with(&path, &pending, |_| Ok(()));
    assert!(first.is_err());
    assert!(pending.load(Ordering::Acquire));

    // Once the TV reconnects and recovery clears the journal, retry returns Ok(true)
    // and clears pending.
    let second = recover_pending_at_with(&path, &pending, |p| {
        std::fs::remove_file(p)?;
        Ok(())
    })?;
    assert!(second);
    assert!(!pending.load(Ordering::Acquire));
    Ok(())
}

#[test]
fn stale_entry_remains_pending_while_live_stream_owns_journal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let pid = std::process::id();
    let mixed = Journal {
        pid,
        started: identity(pid)?.unwrap(),
        entries: BTreeMap::from([
            (
                "tv".into(),
                Entry {
                    hdr: Some((false, true)),
                    stale: true,
                    ..Default::default()
                },
            ),
            (
                "monitor".into(),
                Entry {
                    hdr: Some((false, true)),
                    stale: false,
                    ..Default::default()
                },
            ),
        ]),
    };
    butterpollo_session::state::write_json(&path, &mixed)?;

    let pending = AtomicBool::new(true);
    // TV still offline: recover returns Ok(()), leaving stale entry -> retry backs off.
    assert!(recover_pending_at_with(&path, &pending, |_| Ok(())).is_err());
    assert!(pending.load(Ordering::Acquire));

    // TV reconnects and only the stale entry is removed; live monitor stays, and is looked at
    // again: its stream can end without putting it back.
    let cleared = recover_pending_at_with(&path, &pending, |p| {
        let mut journal = read_journal(p)?;
        journal.entries.remove("tv");
        butterpollo_session::state::write_json(p, &journal)
    })?;
    assert!(cleared);
    assert!(pending.load(Ordering::Acquire));
    assert!(!recover_pending_at_with(
        &path,
        &pending,
        |_| unreachable!()
    )?);
    assert!(pending.load(Ordering::Acquire));
    assert!(read_journal(&path)?.entries.contains_key("monitor"));
    Ok(())
}

#[test]
fn a_scale_is_put_back_after_a_crash_unless_it_is_already_the_original() {
    // 150 % before the stream, 100 % requested.
    // A clean end recorded the scale that landed: only that one is put back,
    // and a scale the user picked since stays.
    assert!(restore_scale_needed(false, 100, 100, 150));
    assert!(!restore_scale_needed(false, 125, 100, 150));
    assert!(!restore_scale_needed(false, 150, 100, 150));
    // A crash inside the apply: Windows may have landed on a scale of its own,
    // and the original comes back from anything else.
    assert!(restore_scale_needed(true, 100, 100, 150));
    assert!(restore_scale_needed(true, 125, 100, 150));
    // Nothing to do when the original never changed.
    assert!(!restore_scale_needed(true, 150, 100, 150));
}

#[test]
fn releasing_a_display_clears_its_requested_scale() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("display-recovery.json");
    let mut journal = Journal::default();
    journal.entries.insert(
        "primary".into(),
        Entry {
            scale: Some((150, 100)),
            scale_requested: true,
            ..Default::default()
        },
    );
    butterpollo_session::state::write_json(&path, &journal).unwrap();
    assert_eq!(
        pending_in(&path, "primary").unwrap().scale,
        Some((150, 100))
    );
    release_in(&path, "primary").unwrap();
    let journal: Journal = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(journal.entries.is_empty());
}

#[test]
fn reset_scope_replays_live_entries_owned_by_the_current_process() -> Result<()> {
    use std::sync::atomic::AtomicUsize;

    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn count_limiter(_: &Path) -> Result<()> {
        CALLS.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    set_hooks(RecoveryHooks {
        limiter: count_limiter,
        audio: |_| Ok(()),
        microphone: |_| Ok(()),
    });

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let pid = std::process::id();
    let owned = Journal {
        pid,
        started: identity(pid)?.unwrap(),
        entries: BTreeMap::from([(
            "external-limiter".into(),
            Entry {
                external: true,
                stale: false,
                ..Default::default()
            },
        )]),
    };
    butterpollo_session::state::write_json(&path, &owned)?;

    // Startup/pending scope preserves live entries owned by the running process.
    let before_stale = CALLS.load(Ordering::Relaxed);
    recover_with_scope(&path, RecoverScope::StaleOnlyIfOwned)?;
    assert_eq!(CALLS.load(Ordering::Relaxed), before_stale);
    assert!(
        read_journal(&path)?
            .entries
            .contains_key("external-limiter"),
        "StaleOnlyIfOwned must keep live entries owned by the current host"
    );

    // Explicit reset scope replays and clears live entries owned by the running process.
    recover_with_scope(&path, RecoverScope::All)?;
    assert_eq!(CALLS.load(Ordering::Relaxed), before_stale + 1);
    assert!(
        !path.exists() || read_journal(&path)?.entries.is_empty(),
        "RecoverScope::All must replay and clear live entries owned by the current host"
    );
    Ok(())
}

/// Issue #363: a monitor refused its saved mode, and the reset failed for the same reason.
#[test]
fn a_reset_leaves_nothing_of_the_displays_to_restore() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let node = serde_json::json!({
        "id": "gone", "device_id": "gone", "label": "gone", "kind": "physical",
        "active": true, "primary": true, "desired_position": {"x": 0, "y": 0},
        "mode": {"width": 1404, "height": 2496, "refresh_hz": 180.0},
    });
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "pid": 0,
            "started": 0,
            "entries": {
                "display-arrangement": {
                    "output": "",
                    "arrangement": [{"version": 1, "nodes": [node], "hdr": {}}, []],
                    // The rest of it is back, so the reset leaves the displays alone.
                    "passes": {"failed": 1, "refused": true},
                },
                "a TV that is away": {"output": r"\\.\DISPLAY2", "hdr": [false, true]},
            },
        }))?,
    )?;
    recover_with_scope(&path, RecoverScope::All)?;
    assert!(read_journal(&path)?.entries.is_empty());
    Ok(())
}

#[test]
fn a_reset_that_tried_nothing_keeps_the_record() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    std::fs::write(&path, exclusive_tv()?)?;
    let capture = || -> Result<crate::display::Snapshot> { bail!("display snapshot unavailable") };
    let error = restore::replay(
        &path,
        RecoverScope::All,
        restore::Replay {
            hooks: RecoveryHooks {
                limiter: |_| unreachable!(),
                audio: |_| unreachable!(),
                microphone: |_| unreachable!(),
            },
            settle: &|_| Default::default(),
            capture: &capture,
            arrange: &|_, _| panic!("the layout must not be tried without a snapshot"),
            active: &|| panic!("the display list must not be read"),
            available: &|| panic!("the available list must not be read"),
            rotation: &|_| unreachable!(),
            set_rotation: &|_, _| unreachable!(),
            timing: &|_, _, _, _, _, _| unreachable!(),
            hdr: &|_, _| unreachable!(),
            scale: &|_| unreachable!(),
            set_scale: &|_, _| unreachable!(),
        },
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("display snapshot unavailable"));
    assert!(!crate::display::restore_was_refused(&error));
    let saved = read_journal(&path)?;
    assert!(saved.entries["tv"].rotation.is_some());
    assert!(saved.entries["tv"].mode_rate.is_some());
    assert!(saved.entries["display-arrangement"].arrangement.is_some());
    assert!(!dir.path().join("display-recovery.expired.json").exists());
    Ok(())
}

#[test]
fn a_reset_of_per_display_entries_keeps_the_record_when_active_displays_are_unreadable()
-> Result<()> {
    for active_err in [true, false] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let mut journal = Journal::default();
        journal.entries.insert(
            "tv".into(),
            Entry {
                output: r"\\.\DISPLAY2".into(),
                hdr: Some((false, true)),
                scale: Some((100, 150)),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        let active = || {
            if active_err {
                bail!("Windows display list unavailable")
            } else {
                Ok(crate::display::RecoveryListing {
                    monitors: Vec::new(),
                    complete: false,
                })
            }
        };
        let error = restore::replay(
            &path,
            RecoverScope::All,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &|| unreachable!(),
                arrange: &|_, _| unreachable!(),
                active: &active,
                available: &|| unreachable!(),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        )
        .unwrap_err();
        assert!(!crate::display::restore_was_refused(&error));
        let saved = read_journal(&path)?;
        assert_eq!(saved.entries["tv"].hdr, Some((false, true)));
        assert_eq!(saved.entries["tv"].scale, Some((100, 150)));
        assert!(!dir.path().join("display-recovery.expired.json").exists());
    }
    Ok(())
}

#[test]
fn a_reset_of_a_layout_keeps_the_record_when_incomplete_listing_hides_all_displays() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    std::fs::write(&path, exclusive_tv()?)?;
    let empty_snapshot = crate::display::Snapshot {
        version: 1,
        nodes: Vec::new(),
        hdr: Default::default(),
        clone_groups: Vec::new(),
        scale: Default::default(),
        rotation: Default::default(),
        sources: Default::default(),
    };
    let empty_incomplete = crate::display::RecoveryListing {
        monitors: Vec::new(),
        complete: false,
    };
    let capture = || Ok(empty_snapshot.clone());
    let error = restore::replay(
        &path,
        RecoverScope::All,
        restore::Replay {
            hooks: RecoveryHooks {
                limiter: |_| unreachable!(),
                audio: |_| unreachable!(),
                microphone: |_| unreachable!(),
            },
            settle: &|_| Default::default(),
            capture: &capture,
            arrange: &|before, _| {
                before.restore_excluding_with(
                    &[],
                    &empty_incomplete,
                    &empty_incomplete,
                    |_| panic!("no known display to compare"),
                    |_, _| panic!("must not write when no saved display was identified"),
                    |_| panic!("must not take the complete path"),
                )
            },
            active: &|| Ok(empty_incomplete.clone()),
            available: &|| Ok(empty_incomplete.clone()),
            rotation: &|_| unreachable!(),
            set_rotation: &|_, _| unreachable!(),
            timing: &|_, _, _, _, _, _| unreachable!(),
            hdr: &|_, _| unreachable!(),
            scale: &|_| unreachable!(),
            set_scale: &|_, _| unreachable!(),
        },
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("incomplete"));
    assert!(!crate::display::restore_was_refused(&error));
    let saved = read_journal(&path)?;
    assert!(saved.entries["display-arrangement"].arrangement.is_some());
    assert!(saved.entries["tv"].rotation.is_some());
    assert!(saved.entries["tv"].mode_rate.is_some());
    assert!(!dir.path().join("display-recovery.expired.json").exists());
    Ok(())
}

#[test]
fn a_reset_keeps_a_two_monitor_layout_when_one_saved_display_is_unreadable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["hisense"], ["odyssey"]],
        "primary": "odyssey",
        "origins": {"hisense": {"x": 0, "y": -1080}, "odyssey": {"x": 0, "y": 0}},
        "modes": {
            "hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1},
            "odyssey": {"w": 2560, "h": 1440, "num": 120, "den": 1}
        }
    }))?;
    let exclusive_applied: Vec<_> = before
        .nodes
        .iter()
        .filter(|n| n.device_id == "odyssey")
        .cloned()
        .collect();
    let mut journal = Journal::default();
    journal.entries.insert(
        "display-arrangement".into(),
        Entry {
            arrangement: Some((before.clone(), exclusive_applied)),
            ..Default::default()
        },
    );
    butterpollo_session::state::write_json(&path, &journal)?;

    let live_hisense_only = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["hisense"]],
        "primary": "hisense",
        "origins": {"hisense": {"x": 0, "y": -1080}},
        "layouts": {"hisense": {"rotation": 0}},
        "modes": {"hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1}}
    }))?;
    let partial_listing = crate::display::RecoveryListing {
        monitors: vec![monitor("hisense", 1, false)],
        complete: false,
    };

    // First reset: partial restore writes the identifiable monitor and still fails
    // because the second saved monitor is unreadable; the journal must stay intact.
    let known_right = std::cell::Cell::new(false);
    let partial_writes = std::cell::Cell::new(0);
    for expected_writes in [1, 1] {
        let capture = || Ok(live_hisense_only.clone());
        let error = restore::replay(
            &path,
            RecoverScope::All,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|before, _applied| {
                    let right = known_right.get();
                    before.restore_excluding_with(
                        &[],
                        &partial_listing,
                        &partial_listing,
                        |_| right,
                        |ids, _| {
                            assert_eq!(ids, ["hisense"]);
                            crate::display::Topology::note_layout_write_for_test();
                            partial_writes.set(partial_writes.get() + 1);
                            Ok(())
                        },
                        |_| {
                            panic!(
                                "must not take the complete path while a saved display is missing"
                            )
                        },
                    )
                },
                active: &|| Ok(partial_listing.clone()),
                available: &|| panic!("available must not be queried when active is incomplete"),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("incomplete"));
        assert!(!crate::display::restore_was_refused(&error));
        assert_eq!(partial_writes.get(), expected_writes);
        let saved = read_journal(&path)?;
        assert!(
            saved.entries["display-arrangement"].arrangement.is_some(),
            "partial incomplete listing must preserve the restore record on Reset"
        );
        known_right.set(true);
    }

    // Normal reset once the listing is complete forgets a genuinely absent/refused
    // display cleanly and returns Ok(()).
    let complete_listing = crate::display::RecoveryListing {
        monitors: vec![monitor("hisense", 1, false)],
        complete: true,
    };
    let capture = || Ok(live_hisense_only.clone());
    restore::replay(
        &path,
        RecoverScope::All,
        restore::Replay {
            hooks: RecoveryHooks {
                limiter: |_| unreachable!(),
                audio: |_| unreachable!(),
                microphone: |_| unreachable!(),
            },
            settle: &|_| Default::default(),
            capture: &capture,
            arrange: &|_, _| {
                bail!("display layout restored except hisense mode 1920x1080@120.000: refused")
            },
            active: &|| Ok(complete_listing.clone()),
            available: &|| Ok(complete_listing.clone()),
            rotation: &|_| unreachable!(),
            set_rotation: &|_, _| unreachable!(),
            timing: &|_, _, _, _, _, _| unreachable!(),
            hdr: &|_, _| unreachable!(),
            scale: &|_| unreachable!(),
            set_scale: &|_, _| unreachable!(),
        },
    )?;
    assert!(read_journal(&path)?.entries.is_empty());
    Ok(())
}

#[test]
fn a_reset_keeps_an_unreadable_monitors_per_display_entry_when_another_monitor_is_readable()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let mut journal = Journal::default();
    journal.entries.insert(
        "hisense".into(),
        Entry {
            output: r"\\.\DISPLAY1".into(),
            hdr: Some((true, false)),
            ..Default::default()
        },
    );
    journal.entries.insert(
        "odyssey".into(),
        Entry {
            output: r"\\.\DISPLAY2".into(),
            hdr: Some((false, true)),
            scale: Some((100, 150)),
            ..Default::default()
        },
    );
    butterpollo_session::state::write_json(&path, &journal)?;

    let mut hisense = monitor("hisense", 1, false);
    hisense.hdr_enabled = false;
    hisense.hdr_requested = false;
    let partial_listing = crate::display::RecoveryListing {
        monitors: vec![hisense],
        complete: false,
    };
    let restored_hdr = std::cell::RefCell::new(Vec::new());
    let error = restore::replay(
        &path,
        RecoverScope::All,
        restore::Replay {
            hooks: RecoveryHooks {
                limiter: |_| unreachable!(),
                audio: |_| unreachable!(),
                microphone: |_| unreachable!(),
            },
            settle: &|_| Default::default(),
            capture: &|| unreachable!(),
            arrange: &|_, _| unreachable!(),
            active: &|| Ok(partial_listing.clone()),
            available: &|| unreachable!(),
            rotation: &|_| unreachable!(),
            set_rotation: &|_, _| unreachable!(),
            timing: &|_, _, _, _, _, _| unreachable!(),
            hdr: &|m, enabled| {
                restored_hdr
                    .borrow_mut()
                    .push((m.device_id.clone(), enabled));
                Ok(())
            },
            scale: &|_| unreachable!(),
            set_scale: &|_, _| unreachable!(),
        },
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("incomplete"));
    assert_eq!(*restored_hdr.borrow(), [("hisense".to_string(), true)]);
    let saved = read_journal(&path)?;
    assert!(!saved.entries.contains_key("hisense"));
    assert_eq!(saved.entries["odyssey"].hdr, Some((false, true)));
    assert_eq!(saved.entries["odyssey"].scale, Some((100, 150)));
    Ok(())
}

#[test]
fn a_reset_clears_away_entries_and_refused_layout_when_only_available_is_incomplete() -> Result<()>
{
    let before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["hisense"]],
        "primary": "hisense",
        "origins": {"hisense": {"x": 0, "y": 0}},
        "modes": {"hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1}}
    }))?;
    let live = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["hisense"]],
        "primary": "hisense",
        "origins": {"hisense": {"x": 0, "y": 0}},
        "layouts": {"hisense": {"rotation": 0}},
        "modes": {"hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1}}
    }))?;
    let active_complete = crate::display::RecoveryListing {
        monitors: vec![monitor("hisense", 1, true)],
        complete: true,
    };
    let available_incomplete = crate::display::RecoveryListing {
        monitors: vec![monitor("hisense", 1, true)],
        complete: false,
    };

    for available_fails in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let mut journal = Journal::default();
        journal.entries.insert(
            "away-tv".into(),
            Entry {
                output: r"\\.\DISPLAY2".into(),
                hdr: Some((false, true)),
                scale: Some((100, 150)),
                ..Default::default()
            },
        );
        journal.entries.insert(
            "display-arrangement".into(),
            Entry {
                arrangement: Some((before.clone(), before.nodes.clone())),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;

        let capture = || Ok(live.clone());
        restore::replay(
            &path,
            RecoverScope::All,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|_, _| {
                    bail!("display layout restored except hisense mode 1920x1080@120.000: refused")
                },
                active: &|| Ok(active_complete.clone()),
                available: &|| {
                    if available_fails {
                        bail!("QDC_ALL_PATHS failed")
                    } else {
                        Ok(available_incomplete.clone())
                    }
                },
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        )?;
        assert!(
            read_journal(&path)?.entries.is_empty(),
            "incomplete available listing for an unrelated inactive path must not trap Reset"
        );
    }
    Ok(())
}

#[test]
fn a_reset_of_a_previously_refused_layout_under_incomplete_active_listing_returns_ok_and_clears()
-> Result<()> {
    let before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["hisense"]],
        "primary": "hisense",
        "origins": {"hisense": {"x": 0, "y": 0}},
        "modes": {"hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1}}
    }))?;
    let live = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["hisense"]],
        "primary": "hisense",
        "origins": {"hisense": {"x": 0, "y": 0}},
        "layouts": {"hisense": {"rotation": 0}},
        "modes": {"hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1}}
    }))?;
    let complete_listing = crate::display::RecoveryListing {
        monitors: vec![monitor("hisense", 1, true)],
        complete: true,
    };

    for active_monitors in [vec![monitor("hisense", 1, true)], Vec::new()] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let mut journal = Journal::default();
        journal.entries.insert(
            "display-arrangement".into(),
            Entry {
                arrangement: Some((before.clone(), before.nodes.clone())),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;

        // First pass records a normal refusal (`passes.refused == true`) and keeps the entry.
        let capture = || Ok(live.clone());
        let first = restore::replay(
            &path,
            RecoverScope::StaleOnlyIfOwned,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|_, _| {
                    bail!("display layout restored except hisense mode 1920x1080@120.000: refused")
                },
                active: &|| Ok(complete_listing.clone()),
                available: &|| Ok(complete_listing.clone()),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        );
        assert!(first.is_err());
        assert!(
            read_journal(&path)?.entries["display-arrangement"]
                .arrangement
                .is_some()
        );

        // Reset under an unrelated incomplete active listing: `passes.run` clears the
        // already-refused layout without retrying `arrange`, so Reset must succeed cleanly
        // rather than deleting the journal while returning an error claiming it kept it.
        let incomplete_active = crate::display::RecoveryListing {
            monitors: active_monitors,
            complete: false,
        };
        restore::replay(
            &path,
            RecoverScope::All,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|_, _| {
                    panic!("previously refused layout must not be re-applied on Reset")
                },
                active: &|| Ok(incomplete_active.clone()),
                available: &|| unreachable!(),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        )?;
        assert!(read_journal(&path)?.entries.is_empty());
    }
    Ok(())
}

#[test]
fn incomplete_lists_preserve_absence_and_an_inactive_return_resets_it() -> Result<()> {
    let listing = |monitors: Vec<crate::display::Monitor>, complete: bool| {
        crate::display::RecoveryListing { monitors, complete }
    };
    for (active, available, expected_since) in [
        (
            listing(Vec::new(), false),
            listing(Vec::new(), true),
            Some(1),
        ),
        (
            listing(vec![monitor("other", 1, false)], true),
            listing(Vec::new(), false),
            Some(1),
        ),
        (
            listing(vec![monitor("other", 1, false)], true),
            listing(vec![monitor("tv", 1, false)], true),
            None,
        ),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let mut journal = Journal::default();
        journal.entries.insert(
            "tv".into(),
            Entry {
                output: r"\\.\DISPLAY2".into(),
                hdr: Some((false, true)),
                virtual_display: true,
                absent_since_unix_ms: Some(1),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        restore::replay(
            &path,
            RecoverScope::StaleOnlyIfOwned,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &|| unreachable!(),
                arrange: &|_, _| unreachable!(),
                active: &|| Ok(active.clone()),
                available: &|| Ok(available.clone()),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        )?;
        let saved = read_journal(&path)?;
        assert_eq!(saved.entries["tv"].absent_since_unix_ms, expected_since);
        assert!(saved.entries["tv"].hdr.is_some());
        assert!(!dir.path().join("display-recovery.expired.json").exists());
    }
    Ok(())
}

#[test]
fn an_absent_virtual_entry_expires_on_its_second_absence_and_a_physical_one_after_the_grace() {
    let grace_ms = u64::try_from(ABSENT_EXPIRY_GRACE.as_millis()).unwrap();
    let now = 100 * grace_ms;
    // Rubylight virtual: the first absence only stamps the entry (a
    // transient enumeration miss is kept); the second consecutive one —
    // stamp present — expires it, however soon it follows the first.
    assert!(!expired_absent(true, None, now));
    assert!(expired_absent(true, Some(now), now));
    assert!(expired_absent(true, Some(now - 1), now));
    // Physical: kept until the grace since first seen absent has elapsed.
    assert!(!expired_absent(false, None, now));
    assert!(!expired_absent(false, Some(now), now));
    assert!(!expired_absent(false, Some(now - grace_ms + 1), now));
    assert!(expired_absent(false, Some(now - grace_ms), now));
    // The virtual/absent markers survive the journal copy recovery
    // keeps, and an older journal without them reads as physical/new.
    let entry = Entry {
        hdr: Some((false, true)),
        virtual_display: true,
        absent_since_unix_ms: Some(42),
        ..Default::default()
    };
    let kept = entry.clone();
    assert!(kept.virtual_display);
    assert_eq!(kept.absent_since_unix_ms, Some(42));
    let old: Entry = serde_json::from_str(r#"{"output":"","mode":null,"hdr":null}"#).unwrap();
    assert!(!old.virtual_display && old.absent_since_unix_ms.is_none());
}

#[test]
fn a_drifted_dpi_baseline_is_kept_for_retry_and_a_settled_one_clears() {
    let mut entry = Entry {
        dpi_baseline: Some([("tv".to_owned(), 100), ("side".to_owned(), 125)].into()),
        ..Default::default()
    };
    let drifted = |ids: &[&str]| dpi_settle::Settled {
        drifted: ids.iter().map(|id| (*id).to_owned()).collect(),
        ..Default::default()
    };
    // Only the drifted display stays owed; the settled one clears.
    assert_eq!(
        dpi::keep_owed(&mut entry, &drifted(&["tv"]), false, 0),
        ["tv"]
    );
    assert_eq!(entry.dpi_baseline, Some([("tv".to_owned(), 100)].into()));
    assert!(dpi::keep_owed(&mut entry, &drifted(&[]), false, 0).is_empty());
    assert_eq!(entry.dpi_baseline, None);
    assert!(dpi::keep_owed(&mut entry, &drifted(&["tv"]), false, 0).is_empty());
    assert_eq!(entry.dpi_baseline, None);
}

mod adoption_tests {
    use super::super::*;

    #[test]
    fn adopting_stale_entry_clears_stale_and_stamps_current_host_while_leaving_other_stale_entries()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let pid = std::process::id();
        let started = identity(pid)?.unwrap();
        let initial = Journal {
            pid: 0,
            started: 0,
            entries: BTreeMap::from([
                (
                    "adopted".into(),
                    Entry {
                        output: r"\\.\DISPLAY1".into(),
                        hdr: Some((false, true)),
                        stale: true,
                        ..Default::default()
                    },
                ),
                (
                    "leftover".into(),
                    Entry {
                        output: r"\\.\DISPLAY2".into(),
                        hdr: Some((false, true)),
                        stale: false,
                        ..Default::default()
                    },
                ),
            ]),
        };
        butterpollo_session::state::write_json(&path, &initial)?;

        let (_, updated) = update_journal_at(&path, pid, started, |journal| {
            let entry = journal.entries.entry("adopted".into()).or_default();
            entry.output = r"\\.\DISPLAY1".into();
            entry.stale = false;
            entry.absent_since_unix_ms = None;
        })?;
        assert_eq!(updated.pid, pid);
        assert_eq!(updated.started, started);
        assert!(!updated.entries["adopted"].stale);
        assert!(updated.entries["leftover"].stale);

        let mut recovered_ids = Vec::new();
        let ran = recover_pending_at(&path, |p| {
            let mut j = read_journal(p)?;
            for (id, entry) in j.entries.iter() {
                if entry.stale {
                    recovered_ids.push(id.clone());
                }
            }
            j.entries.retain(|_, entry| !entry.stale);
            butterpollo_session::state::write_json(p, &j)
        })?;
        assert!(ran);
        assert_eq!(recovered_ids, ["leftover"]);
        let after = read_journal(&path)?;
        assert!(after.entries.contains_key("adopted"));
        assert!(!after.entries["adopted"].stale);
        assert!(!path_has_pending_recovery(&path));
        Ok(())
    }
}

#[test]
fn replay_uses_the_ordinary_result_when_any_shortcut_read_fails_or_differs() -> Result<()> {
    use crate::display::Snapshot;
    use std::cell::RefCell;
    let saved = Snapshot::decode(&serde_json::json!({
        "topology": [["A"], ["B"]], "primary": "A",
        "modes": {"A":{"w":5120,"h":1440,"num":240,"den":1},
                  "B":{"w":1920,"h":1080,"num":120,"den":1}}
    }))?;
    for (fault, expected) in [
        (0, "keep read settings read"),
        (1, "keep activate settings"),
        (2, "keep read activate settings"),
        (3, "keep read settings read activate settings"),
    ] {
        for error in [false, true] {
            for refused in [false, true] {
                let mut journal = Journal::default();
                let pending = journal.entries.entry("desktop".into()).or_default();
                pending.baseline = Some((saved.clone(), vec![]));
                let calls = RefCell::new(Vec::new());
                let targets = ["A".to_owned(), "B".to_owned()];
                let mut step = 1;
                let result = pending.passes.run(
                    &saved,
                    false,
                    || None,
                    || {
                        saved.restore_checked(
                            &targets,
                            || {
                                calls.borrow_mut().push("keep");
                                anyhow::ensure!(fault != 1 || !error, "lookup");
                                Ok(fault != 1)
                            },
                            || {
                                calls.borrow_mut().push("read");
                                step += 1;
                                let mut active = saved.nodes.clone();
                                if fault == step {
                                    // Source B can become unreadable at the very last
                                    // check even though both target names still resolve.
                                    anyhow::ensure!(!error, "cannot read source name B");
                                    if step == 2 {
                                        active.pop();
                                    } else {
                                        // A retained virtual display switched back on.
                                        let mut extra = active[0].clone();
                                        extra.device_id = "virtual".into();
                                        active.push(extra);
                                    }
                                }
                                Ok(active)
                            },
                            |ids, activate| {
                                if activate {
                                    assert_eq!(ids, ["A", "B"]);
                                    calls.borrow_mut().push("activate");
                                }
                                calls.borrow_mut().push("settings");
                                anyhow::ensure!(!activate || !refused, "original failure");
                                Ok(())
                            },
                        )
                    },
                );
                let result = restored(&mut pending.baseline, result);
                assert_eq!(calls.borrow().join(" "), expected);
                let failed = refused && fault != 0;
                assert_eq!(pending.baseline.is_some(), failed);
                assert_eq!(
                    result.err().map(|e| e.to_string()),
                    failed.then(|| "original failure".to_owned())
                );
            }
        }
    }
    Ok(())
}

/// Windows ran the second screen at 60 Hz since the stream's start. With every display at its
/// place, only the rate is put back: switching the displays on anew flickers for seconds.
#[test]
fn a_screen_at_another_rate_gets_only_its_rate_back() -> Result<()> {
    let saved = crate::display::Snapshot::decode(&serde_json::json!({
        "topology": [["A"], ["B"]], "primary": "A",
        "modes": {"A":{"w":5120,"h":1440,"num":240,"den":1},
                  "B":{"w":1920,"h":1080,"num":120,"den":1}}
    }))?;
    for (works, expected) in [(true, vec![false]), (false, vec![false, true])] {
        let shown = std::cell::RefCell::new(saved.nodes.clone());
        for node in shown.borrow_mut().iter_mut().filter(|n| n.device_id == "B") {
            node.mode.refresh_hz = 60.;
        }
        let mut activated = Vec::new();
        saved.restore_checked(
            &["A".to_owned(), "B".to_owned()],
            || Ok(true),
            || Ok(shown.borrow().clone()),
            |_, activate| {
                activated.push(activate);
                if works {
                    shown.replace(saved.nodes.clone());
                }
                Ok(())
            },
        )?;
        assert_eq!(activated, expected);
    }
    Ok(())
}

const MODES: (Mode, Mode) = ((1920, 1080, 60000), (2560, 1440, 60000));

fn exclusive_tv() -> Result<Vec<u8>> {
    let before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology":[["tv"],["desk"]], "primary":"tv", "layouts":{"tv":{"rotation":90}},
        "modes":{"tv":{"w":1080,"h":1920,"num":60,"den":1},
                 "desk":{"w":1920,"h":1080,"num":60,"den":1}}
    }))?;
    let mut applied = before.nodes.clone();
    applied.retain(|node| node.device_id == "tv");
    assert!(crate::display_arrangement::disabled_original_displays(
        &before.nodes,
        &applied
    ));
    Ok(serde_json::to_vec(&serde_json::json!({
        "pid":0, "started":0, "entries":{
            "tv":{"output":"TV", "rotation":[1,2], "mode_rate":MODES},
            "display-arrangement":{"output":"", "arrangement":[before,applied]}
        }
    }))?)
}

fn shown(turn: u32, (w, h): (u32, u32)) -> Result<crate::display::Snapshot> {
    crate::display::Snapshot::decode(&serde_json::json!({
        "topology":[["tv"]],"primary":"tv","layouts":{"tv":{"rotation":(turn-1)*90}},
        "modes":{"tv":{"w":w,"h":h,"num":60,"den":1}}
    }))
}

#[test]
fn startup_saves_the_manual_turn_before_an_exclusive_layout_can_replace_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let bytes = exclusive_tv()?;
    for ((w, h), desktop, owned) in [
        ((1440, 2560), (1080, 1920), true),
        ((900, 1600), (900, 1600), false),
    ] {
        std::fs::write(&path, &bytes)?;
        let mut journal = read_journal(&path)?;
        assert!(
            restore::before_layout_replay(&path, &mut journal, false, || bail!("busy")).is_err()
        );
        assert_eq!(std::fs::read(&path)?, bytes);
        restore::before_layout_replay(&path, &mut journal, false, || shown(4, (w, h)))?;
        // Simulate a restart inside the layout restore. Only the stream's
        // timing remains owed, still in the original landscape orientation.
        for mut saved in [journal, read_journal(&path)?] {
            let tv = &saved.entries["tv"];
            assert_eq!(tv.rotation, None);
            assert_eq!(tv.mode_rotation, owned.then_some(1));
            assert_eq!(tv.mode_rate, owned.then_some(MODES));
            let layout = saved_arrangement(&mut saved).unwrap();
            let tv = layout
                .nodes
                .iter()
                .find(|node| node.device_id == "tv")
                .unwrap();
            assert_eq!(layout.rotation["tv"], 4);
            assert_eq!((tv.mode.width, tv.mode.height), desktop);
        }
    }
    Ok(())
}

#[test]
fn teardown_preserves_a_manual_turn_before_the_first_layout_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    let mut journal: Journal = serde_json::from_slice(&exclusive_tv()?)?;
    saved_arrangement(&mut journal)
        .unwrap()
        .remember_rotation("tv", 2, 1);
    butterpollo_session::state::write_json(&path, &journal)?;
    let before = prepare_arrangement_at(&path, &shown(4, (1440, 2560))?, |_| true)?.unwrap();
    // The guard will drop later. Both the first write and a restart before
    // that write must already agree on the person's reverse portrait turn.
    assert_eq!(before.rotation["tv"], 4);
    assert_eq!(before.timing_in("tv", Some(4)), Some((1080, 1920, 60000)));
    assert_eq!(read_pending_arrangement(&path)?.unwrap().rotation["tv"], 4);
    let pending = pending_in(&path, "tv")?;
    assert_eq!((pending.rotation, pending.mode_rotation), (None, Some(1)));
    assert_eq!(pending.mode, Some(MODES));
    Ok(())
}

#[test]
fn guard_release_updates_the_layout_a_waiting_watch_will_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("display-recovery.json");
    std::fs::write(&path, exclusive_tv()?)?;
    let waiting = read_pending_arrangement(&path)?.unwrap();
    assert_eq!(waiting.rotation["tv"], 2);
    let completed = ManualDisplay {
        turn: Some(restore_turn(1, 2, 2, |turn| {
            assert_eq!(turn, 1);
            Ok(())
        })?),
        timing: Some((MODES.0, Some(1))),
    };
    let journal = release_in_journal(&path, "tv", &completed)?;
    assert!(!journal.entries.contains_key("tv"));
    let saved = read_pending_arrangement(&path)?.unwrap();
    assert_eq!(saved.rotation["tv"], 1);
    assert_eq!(saved.timing_in("tv", Some(1)), Some(MODES.0));
    // Both settings can change again before the watch gets to write.
    let latest = prepare_arrangement_at(&path, &shown(3, (1600, 900))?, |_| false)?.unwrap();
    assert_eq!(latest.rotation["tv"], 3);
    assert_eq!(latest.timing_in("tv", Some(3)), Some((1600, 900, 60000)));
    Ok(())
}

#[test]
fn finishing_a_watch_only_releases_confirmed_display_settings() -> Result<()> {
    for completed in [false, true] {
        let mut journal: Journal = serde_json::from_slice(&exclusive_tv()?)?;
        let tv = journal.entries.get_mut("tv").unwrap();
        tv.scale = Some((100, 150));
        tv.audio = true;
        let live = shown(2, (1440, 2560))?;
        restore::protect_layout(&mut journal, false, &live, |_| false)?;
        let after = shown(1, (1920, 1080))?;
        let last = journal
            .finish_arrangement(completed.then_some(&after))
            .unwrap();
        assert_eq!(last.rotation["tv"], 1);
        let tv = &journal.entries["tv"];
        assert_eq!(tv.rotation, (!completed).then_some((1, 2)));
        assert_eq!(tv.mode_rate, (!completed).then_some(MODES));
        assert_eq!(tv.scale, Some((100, 150)));
        assert!(tv.audio);
        assert!(saved_arrangement(&mut journal).is_none());
    }
    Ok(())
}

fn write_streaming_tv(path: &Path, original: Mode, stream: Mode) -> Result<()> {
    let mut journal: Journal = serde_json::from_slice(&exclusive_tv()?)?;
    let tv = journal.entries.get_mut("tv").unwrap();
    tv.rotation = None;
    tv.mode_rotation = Some(1);
    tv.mode_rate = Some((original, stream));
    let before = saved_arrangement(&mut journal).unwrap();
    before.remember_rotation("tv", 2, 1);
    before.remember_timing("tv", original, Some(1));
    butterpollo_session::state::write_json(path, &journal)
}

#[test]
fn partial_layout_keeps_the_target_when_either_the_guard_or_the_layout_reads_first() -> Result<()> {
    #[derive(Clone, Copy, PartialEq)]
    enum Order {
        Released,
        GuardFirst,
        LayoutFirst,
    }
    for order in [Order::Released, Order::GuardFirst, Order::LayoutFirst] {
        let held = order != Order::Released;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let original = (1920, 1080, 120000);
        let stream = (1920, 1080, 144000);
        let fallback = (1920, 1080, 60000);
        write_streaming_tv(&path, original, stream)?;
        let release = |actual, expected| -> Result<()> {
            let pending = pending_in(&path, "tv")?;
            let (previous, applied) = pending.mode.unwrap();
            let restore =
                restore::restore_mode_needed(pending.mode_requested, actual, applied, previous);
            let completed = ManualDisplay {
                turn: (!held).then_some((1, 1)),
                timing: Some((
                    if restore { previous } else { actual },
                    pending.mode_rotation,
                )),
            };
            let mut released = release_in_journal(&path, "tv", &completed)?;
            let target = saved_arrangement(&mut released).unwrap();
            assert_eq!(target.timing_in("tv", Some(1)), Some(expected));
            Ok(())
        };
        if !held {
            release(stream, original)?;
        }
        let mut live = shown(1, (1920, 1080))?;
        live.remember_timing("tv", if held { stream } else { original }, Some(1));
        let before = prepare_arrangement_at(&path, &live, |_| held)?.unwrap();
        let mut journal = read_journal(&path)?;
        let reads = std::cell::Cell::new(0);
        let result = Err(anyhow::anyhow!("display layout restored except TV refresh"));
        if let Some(after) =
            restore::after_partial_layout(Topology::layout_writes(), &result, || {
                reads.set(reads.get() + 1);
                bail!("desktop temporarily unavailable")
            })
        {
            let changes = journal.entries["display-arrangement"].fallbacks(
                &before,
                &live,
                after.as_ref().ok(),
            );
            journal.record_fallbacks(changes, false);
        }
        assert_eq!(reads.get(), 2);
        butterpollo_session::state::write_json(&path, &journal)?;
        let mut restarted = read_journal(&path)?;
        assert!(
            restore::before_layout_replay(&path, &mut restarted, false, || bail!("still busy"))
                .is_err()
        );
        live.remember_timing("tv", fallback, Some(1));
        if order == Order::GuardFirst {
            // The guard sees the fallback before any layout read succeeds.
            assert_eq!(pending_in(&path, "tv")?.mode, Some((original, stream)));
            release(fallback, original)?;
            assert_eq!(pending_in(&path, "tv")?.mode, Some((original, fallback)));
        }
        let retry = prepare_arrangement_at(&path, &live, |_| order == Order::LayoutFirst)?.unwrap();
        assert_eq!(retry.timing_in("tv", Some(1)), Some(original));
        assert_eq!(pending_in(&path, "tv")?.mode, Some((original, fallback)));

        let edited = (1920, 1080, 75000);
        if order == Order::LayoutFirst {
            // The journal verified 60 Hz before the guard saw the user's 75 Hz.
            release(edited, edited)?;
        }
        live.remember_timing("tv", edited, Some(1));
        let retry = prepare_arrangement_at(&path, &live, |_| false)?.unwrap();
        assert_eq!(retry.timing_in("tv", Some(1)), Some(edited));
        assert_eq!(pending_in(&path, "tv")?.mode, None);
    }
    Ok(())
}

#[test]
fn partial_layout_tracks_the_rate_windows_chose_until_restore_or_manual_override() -> Result<()> {
    use crate::display::monitor;
    use std::cell::Cell;
    let original = (1920, 1080, 120000);
    let stream = (1920, 1080, 144000);
    let fallback = (1920, 1080, 60000);
    for (refused, missed_reads, next) in [
        (false, 0, original),
        (true, 0, fallback),
        (true, 0, (1600, 900, 59940)),
        // Only the final snapshot of the pass sees the fallback. A later
        // change must still win, even before another write is attempted.
        (true, 2, (1920, 1080, 75000)),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        write_streaming_tv(&path, original, stream)?;
        let current = Cell::new(stream);
        let unreadable = Cell::new(0);
        let capture = || {
            if unreadable.get() > 0 {
                unreadable.set(unreadable.get() - 1);
                bail!("desktop temporarily unavailable");
            }
            let mut shown = shown(1, (1920, 1080))?;
            shown.remember_timing("tv", current.get(), Some(1));
            Ok(shown)
        };
        let result = restore::replay(
            &path,
            RecoverScope::StaleOnlyIfOwned,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|before, _| {
                    assert_eq!(before.timing_in("tv", Some(1)), Some(original));
                    current.set(fallback);
                    unreadable.set(missed_reads);
                    bail!("display layout restored except TV refresh")
                },
                active: &|| {
                    Ok(crate::display::RecoveryListing {
                        monitors: vec![monitor("tv", 1, false)],
                        complete: true,
                    })
                },
                available: &|| {
                    Ok(crate::display::RecoveryListing {
                        monitors: vec![monitor("tv", 1, false)],
                        complete: true,
                    })
                },
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|id, previous, applied, requested, from, turn| {
                    assert_eq!(missed_reads, 0);
                    assert_eq!((id, previous, applied), ("tv", original, fallback));
                    assert_eq!((requested, from, turn), (false, None, Some(1)));
                    anyhow::ensure!(!refused, "exact rate refused");
                    current.set(previous);
                    Ok(None)
                },
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        );
        assert!(result.is_err());
        let mut kept = read_journal(&path)?;
        assert_eq!(current.get(), if refused { fallback } else { original });
        assert_eq!(
            kept.entries.get("tv").and_then(|e| e.mode_rate),
            refused.then_some((original, fallback))
        );
        assert_eq!(
            saved_arrangement(&mut kept)
                .unwrap()
                .timing_in("tv", Some(1)),
            Some(original)
        );
        current.set(next);
        restore::before_layout_replay(&path, &mut kept, false, capture)?;
        let expected = if next == fallback { original } else { next };
        assert_eq!(
            saved_arrangement(&mut kept)
                .unwrap()
                .timing_in("tv", Some(1)),
            Some(expected)
        );
    }
    Ok(())
}

mod startup_replay {
    use super::*;
    use crate::display::{Monitor, Topology, monitor};
    use std::cell::{Cell, RefCell};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fault {
        None,
        Source,
        Target,
        AfterLayout,
        Available,
        Absent,
        Refused,
        WakeOnRefusal,
        SetSource,
        SetTarget,
    }

    #[derive(Default)]
    struct Desktop {
        writes: RefCell<Vec<(u32, u32, u32)>>,
        checkpoint: RefCell<Vec<u8>>,
        readbacks: Cell<usize>,
        turns: RefCell<Vec<u32>>,
    }

    fn once(directory: &Path, name: &str) -> Result<()> {
        std::fs::File::create_new(directory.join(name))?;
        Ok(())
    }

    fn listing(monitors: Vec<Monitor>, complete: bool) -> crate::display::RecoveryListing {
        crate::display::RecoveryListing { monitors, complete }
    }

    fn empty_snapshot() -> crate::display::Snapshot {
        crate::display::Snapshot {
            version: 1,
            nodes: Vec::new(),
            hdr: Default::default(),
            clone_groups: Vec::new(),
            scale: Default::default(),
            rotation: Default::default(),
            sources: Default::default(),
        }
    }

    #[test]
    fn speakers_retry_when_the_layout_brings_hdmi_back() -> Result<()> {
        speakers_after_display(false)
    }

    #[test]
    fn speakers_retry_when_only_hdr_changes() -> Result<()> {
        speakers_after_display(true)
    }

    fn speakers_after_display(hdr_only: bool) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let mut journal: Journal = serde_json::from_slice(&exclusive_tv()?)?;
        journal
            .entries
            .retain(|_, entry| entry.arrangement.is_some());
        let mut tv = monitor("tv", 1, false);
        if hdr_only {
            tv.hdr_enabled = true;
            tv.hdr_requested = true;
            journal.entries.clear();
            journal.entries.insert(
                "tv".into(),
                Entry {
                    output: "TV".into(),
                    hdr: Some((false, true)),
                    ..Default::default()
                },
            );
        }
        let monitors = || {
            Ok(listing(
                if hdr_only { vec![tv.clone()] } else { vec![] },
                true,
            ))
        };
        journal.entries.insert(
            "audio-routing".into(),
            Entry {
                audio: true,
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        restore::replay(
            &path,
            RecoverScope::Crashed,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |dir| {
                        if !dir.join("awake").exists() {
                            once(dir, "waiting")?;
                            bail!("HDMI asleep");
                        }
                        if !dir.join("handshake").exists() {
                            once(dir, "handshake")?;
                            bail!("HDMI still negotiating");
                        }
                        once(dir, "restored")
                    },
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &|| shown(4, (1440, 2560)),
                arrange: &|_, _| once(dir.path(), "awake"),
                active: &monitors,
                available: &monitors,
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| once(dir.path(), "awake"),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        )?;
        assert!(dir.path().join("waiting").exists());
        assert!(dir.path().join("restored").exists());
        assert!(read_journal(&path)?.entries.is_empty());
        Ok(())
    }

    impl Desktop {
        fn replay(&self, path: &Path, turn: u32, size: (u32, u32), fault: Fault) -> Result<()> {
            let current = Cell::new(turn);
            let size = Cell::new(size);
            let capture = || {
                if matches!(fault, Fault::Source | Fault::Target) {
                    return Ok(empty_snapshot());
                }
                if fault == Fault::WakeOnRefusal && self.checkpoint.borrow().is_empty() {
                    return crate::display::Snapshot::decode(&serde_json::json!({
                        "topology":[["desk"]], "primary":"desk", "layouts":{"desk":{"rotation":0}},
                        "modes":{"desk":{"w":1920,"h":1080,"num":60,"den":1}}
                    }));
                }
                shown(current.get(), size.get())
            };
            restore::replay(
                path,
                RecoverScope::StaleOnlyIfOwned,
                restore::Replay {
                    hooks: RecoveryHooks {
                        limiter: |dir| once(dir, "limiter"),
                        audio: |dir| once(dir, "audio"),
                        microphone: |dir| once(dir, "microphone"),
                    },
                    settle: &|_| Default::default(),
                    capture: &capture,
                    arrange: &|before, applied| {
                        assert!(crate::display_arrangement::disabled_original_displays(
                            &before.nodes,
                            applied
                        ));
                        self.checkpoint.replace(std::fs::read(path)?);
                        if matches!(fault, Fault::Source | Fault::Target) {
                            let active = listing(Vec::new(), false);
                            let available = listing(Vec::new(), false);
                            before.restore_excluding_with(
                                &[],
                                &active,
                                &available,
                                |_| false,
                                |_, _| panic!("no display identified"),
                                |_| panic!("no display identified"),
                            )?;
                        }
                        if matches!(
                            fault,
                            Fault::Refused
                                | Fault::WakeOnRefusal
                                | Fault::SetSource
                                | Fault::SetTarget
                        ) {
                            bail!("layout refused");
                        }
                        let node = before.nodes.iter().find(|n| n.device_id == "tv").unwrap();
                        current.set(before.rotation["tv"]);
                        size.set((node.mode.width, node.mode.height));
                        self.writes.borrow_mut().push((
                            before.rotation["tv"],
                            node.mode.width,
                            node.mode.height,
                        ));
                        Ok(())
                    },
                    active: &|| match fault {
                        Fault::Source | Fault::Target | Fault::AfterLayout => {
                            Ok(listing(Vec::new(), false))
                        }
                        Fault::Available | Fault::Absent => Ok(listing(Vec::new(), true)),
                        _ => Ok(listing(vec![monitor("tv", 1, false)], true)),
                    },
                    available: &|| match fault {
                        Fault::Available => anyhow::bail!("display list unavailable"),
                        Fault::Source | Fault::Target => Ok(listing(Vec::new(), false)),
                        Fault::Absent => Ok(listing(Vec::new(), true)),
                        _ => Ok(listing(vec![monitor("tv", 1, false)], true)),
                    },
                    rotation: &|_| Ok(current.get()),
                    set_rotation: &|id, rotation| {
                        if matches!(fault, Fault::SetSource | Fault::SetTarget) {
                            return Topology::failed_rotation_write(
                                id,
                                rotation,
                                fault == Fault::SetSource,
                            );
                        }
                        self.turns.borrow_mut().push(rotation);
                        if current.get().abs_diff(rotation) % 2 == 1 {
                            let (w, h) = size.get();
                            size.set((h, w));
                        }
                        current.set(rotation);
                        Ok(())
                    },
                    timing: &|id, previous, applied, requested, from, reference| {
                        assert_eq!((id, previous, applied), ("tv", MODES.0, MODES.1));
                        assert_eq!((requested, from, reference), (false, None, Some(1)));
                        self.readbacks.set(self.readbacks.get() + 1);
                        size.set(if current.get() % 2 == 1 {
                            (previous.0, previous.1)
                        } else {
                            (previous.1, previous.0)
                        });
                        Ok(None)
                    },
                    hdr: &|_, _| unreachable!(),
                    scale: &|_| unreachable!(),
                    set_scale: &|_, _| unreachable!(),
                },
            )
        }
    }

    #[test]
    fn incomplete_active_route_defers_the_layout_but_recovers_independent_settings() -> Result<()> {
        for fault in [Fault::Source, Fault::Target] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("display-recovery.json");
            let mut journal: Journal = serde_json::from_slice(&exclusive_tv()?)?;
            let independent = journal.entries.entry("other".into()).or_default();
            independent.external = true;
            independent.audio = true;
            independent.microphone = true;
            butterpollo_session::state::write_json(&path, &journal)?;
            let desktop = Desktop::default();
            let pending = AtomicBool::new(false);
            let replay = |p: &Path, fault| desktop.replay(p, 4, (1440, 2560), fault);
            let error = initialize_in_with(&path, &pending, |p| replay(p, fault))?;
            assert!(error.is_some() && pending.load(Ordering::Acquire));
            let saved = read_journal(&path)?;
            assert_eq!(saved.entries["tv"].rotation, Some((1, 2)));
            assert_eq!(saved.entries["tv"].mode_rate, Some(MODES));
            assert!(saved.entries.contains_key("display-arrangement"));
            assert!(!saved.entries["display-arrangement"].passes.none());
            assert!(!saved.entries.contains_key("other"));
            for name in ["limiter", "audio", "microphone"] {
                assert!(dir.path().join(name).exists());
            }
            assert!(desktop.writes.borrow().is_empty());
            assert_eq!(desktop.readbacks.get(), 0);
            assert!(recover_pending_at_with(&path, &pending, |p| replay(p, fault)).is_err());
            let after = read_journal(&path)?;
            assert_eq!(after.entries["tv"].rotation, Some((1, 2)));
            assert_eq!(after.entries["tv"].mode_rate, Some(MODES));
            assert!(after.entries.contains_key("display-arrangement"));
            assert!(recover_pending_at_with(&path, &pending, |p| replay(
                p,
                Fault::None
            ))?);
            assert!(!pending.load(Ordering::Acquire));
            assert_eq!(*desktop.writes.borrow(), [(4, 1080, 1920)]);
            assert_eq!(desktop.readbacks.get(), 1);
            assert!(read_journal(&path)?.entries.is_empty());
        }
        Ok(())
    }

    #[test]
    fn an_unknown_display_at_startup_does_not_hold_back_layout_hdr_mode_and_scale() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let before = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["tv"]], "primary": "tv",
            "modes": {"tv": {"w": 1920, "h": 1080, "num": 60, "den": 1}}
        }))?;
        let mut journal = Journal::default();
        journal.entries.insert(
            "tv".into(),
            Entry {
                output: "TV".into(),
                mode_rate: Some(MODES),
                hdr: Some((false, true)),
                scale: Some((100, 150)),
                ..Default::default()
            },
        );
        journal.entries.insert(
            "display-arrangement".into(),
            Entry {
                arrangement: Some((before.clone(), before.nodes.clone())),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        let arranged = Cell::new(false);
        let readbacks = Cell::new(0);
        let hdr_set = RefCell::new(None);
        let scale_reads = Cell::new(0);
        let set_scales = Cell::new(0);
        let live = shown(1, (2560, 1440))?;
        let mut tv = monitor("tv", 1, false);
        tv.hdr_enabled = true;
        tv.hdr_requested = true;
        let active = listing(vec![tv.clone()], false);
        let available = listing(vec![tv], false);
        let capture = || Ok(live.clone());
        restore::replay(
            &path,
            RecoverScope::StaleOnlyIfOwned,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|_, _| {
                    arranged.set(true);
                    Ok(())
                },
                active: &|| Ok(active.clone()),
                available: &|| Ok(available.clone()),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|id, previous, applied, requested, from, reference| {
                    assert_eq!((id, previous, applied), ("tv", MODES.0, MODES.1));
                    assert_eq!((requested, from, reference), (false, None, None));
                    readbacks.set(readbacks.get() + 1);
                    Ok(None)
                },
                hdr: &|_, enabled| {
                    *hdr_set.borrow_mut() = Some(enabled);
                    Ok(())
                },
                scale: &|_| {
                    scale_reads.set(scale_reads.get() + 1);
                    Ok(100)
                },
                set_scale: &|_, _| {
                    set_scales.set(set_scales.get() + 1);
                    Ok(())
                },
            },
        )?;
        assert!(arranged.get());
        assert_eq!(readbacks.get(), 1);
        assert_eq!(*hdr_set.borrow(), Some(false));
        assert_eq!(scale_reads.get(), 1);
        assert_eq!(set_scales.get(), 0);
        assert!(read_journal(&path)?.entries.is_empty());
        Ok(())
    }

    #[test]
    fn a_layout_with_an_unidentified_saved_display_stays_pending() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let before = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["a"], ["b"]], "primary": "a",
            "modes": {
                "a": {"w": 1920, "h": 1080, "num": 60, "den": 1},
                "b": {"w": 1920, "h": 1080, "num": 60, "den": 1}
            }
        }))?;
        let mut journal = Journal::default();
        journal.entries.insert(
            "display-arrangement".into(),
            Entry {
                arrangement: Some((before.clone(), before.nodes.clone())),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        let live = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["a"]], "primary": "a",
            "layouts": {"a": {"rotation": 0}},
            "modes": {"a": {"w": 1920, "h": 1080, "num": 60, "den": 1}}
        }))?;
        let active = listing(vec![monitor("a", 1, false)], false);
        let available = listing(vec![monitor("a", 1, false)], false);
        let capture = || Ok(live.clone());
        let result = restore::replay(
            &path,
            RecoverScope::StaleOnlyIfOwned,
            restore::Replay {
                hooks: RecoveryHooks {
                    limiter: |_| unreachable!(),
                    audio: |_| unreachable!(),
                    microphone: |_| unreachable!(),
                },
                settle: &|_| Default::default(),
                capture: &capture,
                arrange: &|before, _applied| {
                    before.restore_excluding_with(
                        &[],
                        &active,
                        &available,
                        |_| false,
                        |_, _| Ok(()),
                        |_| Ok(()),
                    )
                },
                active: &|| Ok(active.clone()),
                available: &|| Ok(available.clone()),
                rotation: &|_| unreachable!(),
                set_rotation: &|_, _| unreachable!(),
                timing: &|_, _, _, _, _, _| unreachable!(),
                hdr: &|_, _| unreachable!(),
                scale: &|_| unreachable!(),
                set_scale: &|_, _| unreachable!(),
            },
        );
        let error = result.unwrap_err();
        assert!(!crate::display::restore_was_refused(&error));
        let saved = read_journal(&path)?;
        assert!(saved.entries["display-arrangement"].arrangement.is_some());
        assert!(!saved.entries["display-arrangement"].passes.none());
        assert!(!dir.path().join("display-recovery.expired.json").exists());
        Ok(())
    }

    #[test]
    fn a_retry_with_the_known_displays_already_right_writes_nothing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let before = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["a"], ["b"]], "primary": "a",
            "modes": {
                "a": {"w": 1920, "h": 1080, "num": 60, "den": 1},
                "b": {"w": 1920, "h": 1080, "num": 60, "den": 1}
            }
        }))?;
        let mut journal = Journal::default();
        journal.entries.insert(
            "display-arrangement".into(),
            Entry {
                arrangement: Some((before.clone(), before.nodes.clone())),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        let live = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["a"]], "primary": "a",
            "layouts": {"a": {"rotation": 0}},
            "modes": {"a": {"w": 1920, "h": 1080, "num": 60, "den": 1}}
        }))?;
        let active = listing(vec![monitor("a", 1, false)], false);
        let available = listing(vec![monitor("a", 1, false)], false);
        let known_right = Cell::new(false);
        let writes = Cell::new(0);
        let run = || {
            let capture = || Ok(live.clone());
            restore::replay(
                &path,
                RecoverScope::StaleOnlyIfOwned,
                restore::Replay {
                    hooks: RecoveryHooks {
                        limiter: |_| unreachable!(),
                        audio: |_| unreachable!(),
                        microphone: |_| unreachable!(),
                    },
                    settle: &|_| Default::default(),
                    capture: &capture,
                    arrange: &|before, _applied| {
                        let right = known_right.get();
                        before.restore_excluding_with(
                            &[],
                            &active,
                            &available,
                            |_| right,
                            |_, _| {
                                writes.set(writes.get() + 1);
                                Ok(())
                            },
                            |_| Ok(()),
                        )
                    },
                    active: &|| Ok(active.clone()),
                    available: &|| Ok(available.clone()),
                    rotation: &|_| unreachable!(),
                    set_rotation: &|_, _| unreachable!(),
                    timing: &|_, _, _, _, _, _| unreachable!(),
                    hdr: &|_, _| unreachable!(),
                    scale: &|_| unreachable!(),
                    set_scale: &|_, _| unreachable!(),
                },
            )
        };
        assert!(run().is_err());
        assert_eq!(writes.get(), 1);
        known_right.set(true);
        assert!(run().is_err());
        assert_eq!(writes.get(), 1);
        Ok(())
    }

    #[test]
    fn partial_restore_position_shift_keeps_journal_on_incomplete_retry_and_restores_when_complete()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let before = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["hisense"], ["odyssey"]],
            "primary": "odyssey",
            "origins": {"hisense": {"x": 0, "y": -1080}, "odyssey": {"x": 0, "y": 0}},
            "modes": {
                "hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1},
                "odyssey": {"w": 2560, "h": 1440, "num": 120, "den": 1}
            }
        }))?;
        // Non-exclusive `ensure_primary` takeover on HISENSE: both monitors stay active,
        // so `disabled_original_displays` is false.
        let applied_snap = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["hisense"], ["odyssey"]],
            "primary": "hisense",
            "origins": {"hisense": {"x": 0, "y": 0}, "odyssey": {"x": 0, "y": 1080}},
            "modes": {
                "hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1},
                "odyssey": {"w": 2560, "h": 1440, "num": 120, "den": 1}
            }
        }))?;
        let mut journal = Journal::default();
        journal.entries.insert(
            "display-arrangement".into(),
            Entry {
                arrangement: Some((before.clone(), applied_snap.nodes.clone())),
                ..Default::default()
            },
        );
        butterpollo_session::state::write_json(&path, &journal)?;

        // Pass 1: HISENSE is unidentifiable, Odyssey is still at applied (0, 1080).
        // Partial restore shifts Odyssey to (1920, 0) beside unidentified HISENSE at (0, 0).
        let live_pass1 = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["odyssey"]],
            "primary": "odyssey",
            "origins": {"odyssey": {"x": 0, "y": 1080}},
            "layouts": {"odyssey": {"rotation": 0}},
            "modes": {"odyssey": {"w": 2560, "h": 1440, "num": 120, "den": 1}}
        }))?;
        let live_shifted = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["odyssey"]],
            "primary": "odyssey",
            "origins": {"odyssey": {"x": 1920, "y": 0}},
            "layouts": {"odyssey": {"rotation": 0}},
            "modes": {"odyssey": {"w": 2560, "h": 1440, "num": 120, "den": 1}}
        }))?;
        let live_complete_shifted = crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["hisense"], ["odyssey"]],
            "primary": "hisense",
            "origins": {"hisense": {"x": 0, "y": 0}, "odyssey": {"x": 1920, "y": 0}},
            "layouts": {"hisense": {"rotation": 0}, "odyssey": {"rotation": 0}},
            "modes": {
                "hisense": {"w": 1920, "h": 1080, "num": 120, "den": 1},
                "odyssey": {"w": 2560, "h": 1440, "num": 120, "den": 1}
            }
        }))?;
        let incomplete = listing(vec![monitor("odyssey", 1, false)], false);
        let complete = listing(
            vec![monitor("hisense", 1, true), monitor("odyssey", 1, false)],
            true,
        );

        let partial_writes = Cell::new(0);
        let full_writes = Cell::new(0);
        let pass_live = RefCell::new(live_pass1.clone());
        let pass_listing = RefCell::new(incomplete.clone());
        let known_right = Cell::new(false);

        let run = || {
            let capture = || Ok(pass_live.borrow().clone());
            let active = || Ok(pass_listing.borrow().clone());
            let available = || Ok(pass_listing.borrow().clone());
            restore::replay(
                &path,
                RecoverScope::StaleOnlyIfOwned,
                restore::Replay {
                    hooks: RecoveryHooks {
                        limiter: |_| unreachable!(),
                        audio: |_| unreachable!(),
                        microphone: |_| unreachable!(),
                    },
                    settle: &|_| Default::default(),
                    capture: &capture,
                    arrange: &|before, applied| {
                        let current_nodes = pass_live.borrow().nodes.clone();
                        let cur_listing = pass_listing.borrow().clone();
                        crate::display_arrangement::restore_arrangement_with(
                            before,
                            applied,
                            &current_nodes,
                            &cur_listing,
                            &cur_listing,
                            || {
                                before.restore_excluding_with(
                                    &[],
                                    &cur_listing,
                                    &cur_listing,
                                    |_| known_right.get(),
                                    |ids, _| {
                                        assert_eq!(ids, ["odyssey"]);
                                        crate::display::Topology::note_layout_write_for_test();
                                        partial_writes.set(partial_writes.get() + 1);
                                        *pass_live.borrow_mut() = live_shifted.clone();
                                        known_right.set(true);
                                        Ok(())
                                    },
                                    |ids| {
                                        assert_eq!(ids, ["hisense", "odyssey"]);
                                        full_writes.set(full_writes.get() + 1);
                                        Ok(())
                                    },
                                )
                            },
                        )
                    },
                    active: &active,
                    available: &available,
                    rotation: &|_| unreachable!(),
                    set_rotation: &|_, _| unreachable!(),
                    timing: &|_, _, _, _, _, _| unreachable!(),
                    hdr: &|_, _| unreachable!(),
                    scale: &|_| unreachable!(),
                    set_scale: &|_, _| unreachable!(),
                },
            )
        };

        // Pass 1: partial restore shifts Odyssey to (1920, 0) and keeps the journal.
        assert!(run().is_err());
        assert_eq!(partial_writes.get(), 1);
        assert_eq!(full_writes.get(), 0);
        assert!(
            read_journal(&path)?.entries["display-arrangement"]
                .arrangement
                .is_some()
        );

        // Pass 2: immediate idle retry sees Odyssey at (1920, 0) while HISENSE is still
        // unreadable. Must NOT drop the journal and must write nothing more.
        assert!(run().is_err());
        assert_eq!(partial_writes.get(), 1);
        assert_eq!(full_writes.get(), 0);
        assert!(
            read_journal(&path)?.entries["display-arrangement"]
                .arrangement
                .is_some()
        );

        // Pass 3: HISENSE becomes identifiable again while Odyssey sits at (1920, 0).
        // Must restore the full two-monitor layout and clear the journal.
        *pass_live.borrow_mut() = live_complete_shifted;
        *pass_listing.borrow_mut() = complete;
        run()?;
        assert_eq!(partial_writes.get(), 1);
        assert_eq!(full_writes.get(), 1);
        assert!(read_journal(&path)?.entries.is_empty());
        Ok(())
    }

    #[test]
    fn another_turn_after_interrupted_startup_keeps_the_latest_desktop() -> Result<()> {
        for (first, next, expected, reads) in [
            ((1440, 2560), (2560, 1440), (3, 1920, 1080), 2),
            ((1440, 2560), (1600, 900), (3, 1600, 900), 1),
            ((900, 1600), (1280, 720), (3, 1280, 720), 0),
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("display-recovery.json");
            std::fs::write(&path, exclusive_tv()?)?;
            let desktop = Desktop::default();
            let pending = AtomicBool::new(false);
            assert!(
                initialize_in_with(&path, &pending, |p| desktop.replay(
                    p,
                    4,
                    first,
                    Fault::None
                ))?
                .is_none()
            );
            // Crash immediately before the first layout write. The older
            // checkpoint carried only mode_rotation after relinquishing the turn.
            let mut checkpoint: Journal = serde_json::from_slice(&desktop.checkpoint.borrow())?;
            assert_eq!(checkpoint.entries["tv"].rotation, None);
            if next == (2560, 1440) {
                assert_eq!(checkpoint.entries["tv"].mode_rotation, Some(1));
                let layout = checkpoint.entries.get_mut("display-arrangement").unwrap();
                layout.manual_turns.clear();
                layout.manual_timings.clear();
            }
            butterpollo_session::state::write_json(&path, &checkpoint)?;
            assert!(
                initialize_in_with(&path, &pending, |p| desktop.replay(p, 3, next, Fault::None))?
                    .is_none()
            );
            assert_eq!(desktop.writes.borrow()[1], expected);
            assert_eq!(desktop.readbacks.get(), reads);
            assert!(read_journal(&path)?.entries.is_empty());
        }
        Ok(())
    }

    #[test]
    fn layout_retry_respects_a_completed_turn_and_an_unchanged_legacy_turn() -> Result<()> {
        for (initial, next, fault) in [
            (2, 1, Fault::Refused),
            (4, 3, Fault::Refused),
            (2, 1, Fault::WakeOnRefusal),
            (4, 3, Fault::WakeOnRefusal),
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("display-recovery.json");
            let mut journal: Journal = serde_json::from_slice(&exclusive_tv()?)?;
            if initial == 4 {
                // Older checkpoints relinquished the manual turn without
                // recording it anywhere except the saved layout.
                let tv = journal.entries.get_mut("tv").unwrap();
                tv.rotation = None;
                tv.mode_rotation = Some(1);
                saved_arrangement(&mut journal)
                    .unwrap()
                    .rotation
                    .insert("tv".into(), 4);
            }
            butterpollo_session::state::write_json(&path, &journal)?;
            let desktop = Desktop::default();
            let pending = AtomicBool::new(false);
            let first = initialize_in_with(&path, &pending, |p| {
                desktop.replay(p, initial, (1440, 2560), fault)
            })?;
            assert!(first.is_some());
            let mut left = read_journal(&path)?;
            assert!(!left.entries.contains_key("tv"));
            assert_eq!(
                saved_arrangement(&mut left).unwrap().rotation["tv"],
                if initial == 2 { 1 } else { 4 }
            );
            assert!(recover_pending_at_with(&path, &pending, |p| {
                desktop.replay(p, next, (1920, 1080), Fault::None)
            })?);
            assert_eq!(*desktop.writes.borrow(), [(next, 1920, 1080)]);
            assert_eq!(desktop.turns.borrow().len(), usize::from(initial == 2));
            assert_eq!(desktop.readbacks.get(), 1);
            assert!(read_journal(&path)?.entries.is_empty());
        }
        Ok(())
    }

    #[test]
    fn rotation_write_lookup_failure_keeps_the_turn_and_timing_pending() -> Result<()> {
        for fault in [Fault::SetSource, Fault::SetTarget] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("display-recovery.json");
            std::fs::write(&path, exclusive_tv()?)?;
            let desktop = Desktop::default();
            let pending = AtomicBool::new(false);
            let first = initialize_in_with(&path, &pending, |p| {
                desktop.replay(p, 2, (1440, 2560), fault)
            })?
            .unwrap();
            assert!(
                first
                    .to_string()
                    .contains("display unavailable for rotation")
            );
            let journal = read_journal(&path)?;
            assert_eq!(journal.entries["tv"].rotation, Some((1, 2)));
            assert_eq!(journal.entries["tv"].mode_rate, Some(MODES));
            assert_eq!(desktop.readbacks.get(), 0);
            assert!(desktop.turns.borrow().is_empty());
            assert!(recover_pending_at_with(&path, &pending, |p| {
                desktop.replay(p, 2, (1440, 2560), Fault::None)
            })?);
            assert_eq!(*desktop.writes.borrow(), [(1, 1920, 1080)]);
            assert!(desktop.turns.borrow().is_empty());
            assert_eq!(desktop.readbacks.get(), 1);
            assert!(read_journal(&path)?.entries.is_empty());
        }
        Ok(())
    }

    #[test]
    fn enumeration_after_replay_neither_expires_an_unknown_tv_nor_repeats_a_write() -> Result<()> {
        for fault in [
            Fault::AfterLayout,
            Fault::Available,
            Fault::Absent,
            Fault::Refused,
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("display-recovery.json");
            std::fs::write(&path, exclusive_tv()?)?;
            let desktop = Desktop::default();
            let pending = AtomicBool::new(false);
            initialize_in_with(&path, &pending, |p| {
                desktop.replay(p, 4, (1440, 2560), fault)
            })?;
            let saved = read_journal(&path)?;
            if fault == Fault::Refused {
                assert!(!saved.entries.contains_key("tv"));
                assert!(saved.entries["display-arrangement"].arrangement.is_some());
            } else {
                assert!(!saved.entries.contains_key("display-arrangement"));
                assert_eq!(
                    saved.entries["tv"].absent_since_unix_ms.is_some(),
                    fault == Fault::Absent
                );
            }
            assert!(recover_pending_at_with(&path, &pending, |p| desktop
                .replay(p, 3, (1920, 1080), Fault::None))?);
            let expected = if fault == Fault::Refused {
                (3, 1920, 1080)
            } else {
                (4, 1080, 1920)
            };
            assert_eq!(*desktop.writes.borrow(), [expected]);
            assert_eq!(desktop.readbacks.get(), 1);
            assert!(read_journal(&path)?.entries.is_empty());
        }
        Ok(())
    }
}

#[test]
fn a_rotation_only_probe_reorients_a_saved_desktop_without_changing_its_rate() -> Result<()> {
    let before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology":[["tv"]], "primary":"tv", "modes":{"tv":{"w":1920,"h":1080,"num":5994,"den":100}}
    }))?;
    let mut journal = Journal::default();
    journal
        .entries
        .entry("display-arrangement".into())
        .or_default()
        .arrangement = Some((before, vec![]));
    let found = Pending {
        rotation: Some((1, 2)),
        ..Default::default()
    };
    journal.entries.entry("tv".into()).or_default().rotation = found.rotation;
    adopt_in(
        &mut journal,
        "tv",
        "TV",
        &found,
        &Pending::default(),
        Some(4),
        None,
    );
    assert_eq!(journal.entries["tv"].rotation, None);
    let saved = saved_arrangement(&mut journal).unwrap();
    let mode = &saved.nodes[0].mode;
    assert_eq!(saved.rotation["tv"], 4);
    assert_eq!(
        (mode.width, mode.height, mode.refresh_hz),
        (1080, 1920, 59.94)
    );
    Ok(())
}

#[test]
fn manual_timing_replaces_both_old_journal_baselines_before_the_next_layout() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("manual.json");
    let mut before = crate::display::Snapshot::decode(&serde_json::json!({
        "topology":[["tv"]], "primary":"tv", "modes":{"tv":{"w":1080,"h":1920,"num":60,"den":1}}
    }))?;
    before.rotation.insert("tv".into(), 2);
    let mut journal = Journal::default();
    journal
        .entries
        .entry("display-arrangement".into())
        .or_default()
        .arrangement = Some((before, vec![]));
    let stream = (3840, 2160, 60000);
    let manual = (2560, 1440, 120000);
    note_mode(
        journal.entries.entry("tv".into()).or_default(),
        (1920, 1080, 60000),
        stream,
        None,
        Some(1),
    );
    ManualDisplay {
        timing: Some((manual, Some(1))),
        ..Default::default()
    }
    .remember(&mut journal, "tv", false);
    assert!(journal.entries["tv"].mode_rate.is_none());
    for pending in [Some(stream), None] {
        note_mode(
            journal.entries.get_mut("tv").unwrap(),
            manual,
            manual,
            pending,
            Some(1),
        );
        butterpollo_session::state::write_json(&path, &journal)?;
        let saved = read_pending_arrangement(&path)?.unwrap();
        let mode = &saved.nodes[0].mode;
        assert_eq!(
            (mode.width, mode.height, mode.refresh_hz),
            (1440, 2560, 120.0)
        );
        let entry = pending_in(&path, "tv")?;
        assert_eq!(entry.mode, Some((manual, manual)));
        assert_eq!(entry.mode_rotation, Some(1));
        assert_eq!(entry.rotation, None);
        assert_eq!(entry.mode_from, pending);
    }
    Ok(())
}

mod owed_tests {
    use super::super::*;
    use crate::display::{RecoveryListing, monitor};
    use butterpollo_media_policy::topology::{Node, Position};
    use std::cell::RefCell;

    /// This host's journal, as streams that ended or still run left it.
    fn journal(entries: impl IntoIterator<Item = (&'static str, Entry)>) -> Result<Journal> {
        let pid = std::process::id();
        Ok(Journal {
            pid,
            started: identity(pid)?.unwrap(),
            entries: entries.into_iter().map(|(id, e)| (id.into(), e)).collect(),
        })
    }

    fn hdr_entry() -> Entry {
        Entry {
            output: r"\\.\DISPLAY2".into(),
            hdr: Some((false, true)),
            ..Default::default()
        }
    }

    /// One look of the resting host at its journal: `held` is what a stream still holds,
    /// `on` the displays that are on now. Returns the displays whose HDR was set.
    fn look(path: &Path, held: &str, on: &[&str]) -> (Result<bool>, Vec<(String, bool)>) {
        let set = RefCell::new(Vec::new());
        let list = || {
            Ok(RecoveryListing {
                monitors: on.iter().map(|id| monitor(id, 1, true)).collect(),
                complete: true,
            })
        };
        mark_owed_at(path, |id| id == held, |id| id == held).unwrap();
        let looked = recover_pending_at(path, |path| {
            restore::replay(
                path,
                RecoverScope::StaleOnlyIfOwned,
                restore::Replay {
                    hooks: RecoveryHooks {
                        limiter: |_| unreachable!(),
                        audio: |_| unreachable!(),
                        microphone: |_| unreachable!(),
                    },
                    settle: &|_| Default::default(),
                    capture: &|| unreachable!(),
                    arrange: &|_, _| unreachable!(),
                    active: &list,
                    available: &list,
                    rotation: &|_| unreachable!(),
                    set_rotation: &|_, _| unreachable!(),
                    timing: &|_, _, _, _, _, _| unreachable!(),
                    hdr: &|m, on| {
                        set.borrow_mut().push((m.device_id.clone(), on));
                        Ok(())
                    },
                    scale: &|_| unreachable!(),
                    set_scale: &|_, _| unreachable!(),
                },
            )
        });
        (looked, set.into_inner())
    }

    #[test]
    fn a_tv_that_was_off_at_the_streams_end_gets_its_hdr_back_once_it_is_on() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        let left = journal([("tv", hdr_entry()), ("agent", hdr_entry())])?;
        assert!(to_look_at(&left));
        butterpollo_session::state::write_json(&path, &left)?;

        // Still off: it stays owed, and the host asks again.
        let (looked, set) = look(&path, "agent", &["agent"]);
        assert!(looked.is_err() && set.is_empty());
        assert!(path_has_pending_recovery(&path));

        let (looked, set) = look(&path, "agent", &["agent", "tv"]);
        assert!(looked?);
        assert_eq!(set, [("tv".to_owned(), false)]);
        // What something still holds is its own to restore.
        let kept = read_journal(&path)?;
        assert_eq!(kept.entries.keys().collect::<Vec<_>>(), ["agent"]);
        assert!(!kept.entries["agent"].stale);
        assert!(!path_has_pending_recovery(&path));
        Ok(())
    }

    /// The displays the resting host finds: `on` with their scales, which it can set but for
    /// those Windows `refuses`.
    struct Shown<'a> {
        scales: RefCell<BTreeMap<String, u32>>,
        refuses: &'a [&'a str],
    }

    impl<'a> Shown<'a> {
        fn new(on: &[(&str, u32)], refuses: &'a [&'a str]) -> Self {
            Self {
                scales: RefCell::new(on.iter().map(|(id, p)| ((*id).into(), *p)).collect()),
                refuses,
            }
        }

        /// One pass, as the resting host makes it.
        fn pass(&self, path: &Path) -> Result<bool> {
            let list = || {
                let on = self.scales.borrow();
                Ok(RecoveryListing {
                    monitors: on.keys().map(|id| monitor(id, 1, false)).collect(),
                    complete: true,
                })
            };
            let set = |id: &str, percent| {
                anyhow::ensure!(!self.refuses.contains(&id), "refused");
                self.scales.borrow_mut().insert(id.to_owned(), percent);
                Ok(())
            };
            mark_owed_at(path, |_| false, |_| false)?;
            recover_pending_at(path, |path| {
                restore::replay(
                    path,
                    RecoverScope::StaleOnlyIfOwned,
                    restore::Replay {
                        hooks: RecoveryHooks {
                            limiter: |_| unreachable!(),
                            audio: |_| unreachable!(),
                            microphone: |_| unreachable!(),
                        },
                        capture: &|| unreachable!(),
                        arrange: &|_, _| unreachable!(),
                        active: &list,
                        available: &list,
                        rotation: &|_| unreachable!(),
                        set_rotation: &|_, _| unreachable!(),
                        timing: &|_, _, _, _, _, _| unreachable!(),
                        hdr: &|_, _| unreachable!(),
                        scale: &|m| Ok(self.scales.borrow()[&m.device_id]),
                        set_scale: &|m, percent| set(&m.device_id, percent),
                        settle: &|wanted| {
                            let read = || Ok(self.scales.borrow().clone());
                            dpi_settle::settle(wanted, read, set, |_| {})
                        },
                    },
                )
            })
        }
    }

    fn layout() -> Result<crate::display::Snapshot> {
        crate::display::Snapshot::decode(&serde_json::json!({
            "topology": [["a"]], "primary": "a", "layouts": {"a": {"rotation": 0}},
            "modes": {"a": {"w": 1920, "h": 1080, "num": 60, "den": 1}}
        }))
    }

    fn node(id: &str, x: i32, primary: bool) -> Node {
        serde_json::from_value(serde_json::json!({
            "id": id, "device_id": id, "label": id, "kind": "physical", "active": true,
            "primary": primary, "desired_position": {"x": x, "y": 0},
            "mode": {"width": 1920, "height": 1080, "refresh_hz": 60.0},
        }))
        .unwrap()
    }

    /// The streaming PC died with its virtual display as the main one. As that display leaves,
    /// Windows makes the second monitor the main one, which nobody chose.
    #[test]
    fn a_dead_hosts_layout_goes_back_however_windows_moves_the_rest_as_its_display_leaves()
    -> Result<()> {
        let before: crate::display::Snapshot = serde_json::from_value(serde_json::json!({
            "version": 1, "hdr": {},
            "nodes": [node("desk", 0, true), node("side", 1920, false)],
        }))?;
        let applied = vec![
            node("stream", 0, true),
            node("desk", 1920, false),
            node("side", 3840, false),
        ];
        let moved = [node("desk", -1920, false), node("side", 0, true)];
        let listing = RecoveryListing {
            monitors: ["desk", "side"].map(|id| monitor(id, 1, false)).to_vec(),
            complete: true,
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        // Whether the layout goes back when the displays were still as the stream left them
        // (`untouched`) before the virtual one left, and how often that was waited for.
        let goes_back = |untouched: bool| -> Result<(bool, u32)> {
            let entry = Entry {
                arrangement: Some((before.clone(), applied.clone())),
                ..Default::default()
            };
            let mut dead = journal([("display-arrangement", entry)])?;
            (dead.pid, dead.started) = (u32::MAX, 1);
            butterpollo_session::state::write_json(&path, &dead)?;
            let waits = std::cell::Cell::new(0);
            // The crash's own pass, and the next host's or a retry's.
            for _ in 0..2 {
                restore::await_departure(
                    &path,
                    |found| {
                        assert_eq!(found.len(), applied.len());
                        untouched
                    },
                    || waits.set(waits.get() + 1),
                )?;
            }
            let (before, applied) = read_journal(&path)?
                .entries
                .remove("display-arrangement")
                .and_then(|entry| entry.arrangement)
                .unwrap();
            let mut back = false;
            crate::display_arrangement::restore_arrangement_with(
                &before,
                &applied,
                &moved,
                &listing,
                &listing,
                || {
                    back = true;
                    Ok(())
                },
            )?;
            Ok((back, waits.get()))
        };
        assert_eq!(goes_back(true)?, (true, 1));
        // Somebody moved a display during the stream: theirs stays.
        assert_eq!(goes_back(false)?, (false, 1));

        // Nothing is waited for on this host's own journal, or for the sound alone.
        let own = Entry {
            arrangement: Some((before.clone(), applied.clone())),
            ..Default::default()
        };
        let mut left = journal([("display-arrangement", own)])?;
        for sound in [false, true] {
            if sound {
                let audio = Entry {
                    audio: true,
                    ..Default::default()
                };
                left = journal([("audio-routing", audio)])?;
                (left.pid, left.started) = (u32::MAX, 1);
            }
            butterpollo_session::state::write_json(&path, &left)?;
            let bytes = std::fs::read(&path)?;
            restore::await_departure(&path, |_| unreachable!(), || unreachable!())?;
            assert_eq!(std::fs::read(&path)?, bytes);
        }
        Ok(())
    }

    /// This host's journal with scales of monitors a virtual display's end left owed.
    fn owed_scales(path: &Path, scales: &[(&str, u32)]) -> Result<()> {
        let scales = scales.iter().map(|(id, p)| ((*id).into(), *p)).collect();
        let entry = Entry {
            dpi_baseline: Some(scales),
            ..Default::default()
        };
        butterpollo_session::state::write_json(path, &journal([(dpi::ID, entry)])?)
    }

    #[test]
    fn a_scale_windows_refuses_is_given_up_and_one_somebody_chose_stays() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        // The baseline from before a virtual display, and a stream's own change of the scale.
        let leased = Entry {
            scale: Some((150, 100)),
            scale_requested: true,
            ..Default::default()
        };
        let leased = journal([("tv", leased)])?;
        for baseline in [true, false] {
            let start = || {
                if baseline {
                    owed_scales(&path, &[("tv", 150)])
                } else {
                    butterpollo_session::state::write_json(&path, &leased)
                }
            };
            start()?;
            let shown = Shown::new(&[("tv", 100)], &["tv"]);
            for _ in 1..passes::REFUSED_PASSES {
                assert!(shown.pass(&path).is_err());
            }
            assert!(shown.pass(&path)?, "the last try gives it up");
            assert!(read_journal(&path)?.entries.is_empty());

            // Two refusals later somebody picks a scale, which Windows would now take back.
            start()?;
            for _ in 0..passes::SETTLED_PASSES {
                assert!(shown.pass(&path).is_err());
            }
            let chosen = Shown::new(&[("tv", 125)], &[]);
            assert!(chosen.pass(&path)?);
            assert_eq!(chosen.scales.borrow()["tv"], 125);
            assert!(read_journal(&path)?.entries.is_empty());

            // One that only failed once goes back.
            start()?;
            assert!(shown.pass(&path).is_err());
            let taken = Shown::new(&[("tv", 100)], &[]);
            assert!(taken.pass(&path)?);
            assert_eq!(taken.scales.borrow()["tv"], 150);
        }
        Ok(())
    }

    #[test]
    fn a_scale_waits_for_its_own_monitor_for_a_limited_time() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("display-recovery.json");
        owed_scales(&path, &[("desk", 100), ("long off", 125), ("tv", 150)])?;
        let on = Shown::new(&[("desk", 100)], &[]);
        assert!(on.pass(&path).is_err());
        // The first of the two went off a month before the other.
        let mut left = read_journal(&path)?;
        let entry = left.entries.get_mut(dpi::ID).unwrap();
        assert_eq!(entry.scale_tries.len(), 2);
        let grace = u64::try_from(ABSENT_EXPIRY_GRACE.as_millis())?;
        let long = serde_json::json!({
            "failed": 0, "left": null, "away_since_unix_ms": restore::now_unix_ms() - grace,
        });
        *entry.scale_tries.get_mut("long off").unwrap() = serde_json::from_value(long)?;
        butterpollo_session::state::write_json(&path, &left)?;
        assert!(on.pass(&path).is_err());
        let owed = read_journal(&path)?.entries[dpi::ID].dpi_baseline.clone();
        assert_eq!(owed, Some([("tv".to_owned(), 150)].into()));
        // It is on again.
        let on = Shown::new(&[("desk", 100), ("tv", 100)], &[]);
        assert!(on.pass(&path)?);
        assert_eq!(on.scales.borrow()["tv"], 150);
        Ok(())
    }

    #[test]
    fn a_layout_can_be_saved_while_something_waits_for_a_monitor_that_is_off() -> Result<()> {
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        let going_back = |entry: (&'static str, Entry), on: &[&str], connected: &[&str]| {
            journal([entry]).map(|journal| journal.going_back(&ids(on), &ids(connected)))
        };
        let scales = || Entry {
            dpi_baseline: Some([("tv".to_owned(), 150)].into()),
            ..Default::default()
        };
        assert!(!going_back(
            ("tv", hdr_entry()),
            &["desk"],
            &["desk", "tv"]
        )?);
        assert!(going_back(
            ("tv", hdr_entry()),
            &["desk", "tv"],
            &["desk", "tv"]
        )?);
        assert!(!going_back(
            (dpi::ID, scales()),
            &["desk"],
            &["desk", "tv"]
        )?);
        assert!(going_back(
            (dpi::ID, scales()),
            &["desk", "tv"],
            &["desk", "tv"]
        )?);
        // A layout switches its monitors on: it only needs them connected.
        let layouts = [
            Entry {
                arrangement: Some((layout()?, vec![])),
                ..Default::default()
            },
            Entry {
                activation: Some((layout()?, vec![])),
                ..Default::default()
            },
            Entry {
                baseline: Some((layout()?, vec![])),
                ..Default::default()
            },
        ];
        for entry in layouts {
            assert!(going_back(
                ("layout", entry.clone()),
                &["desk"],
                &["desk", "a"]
            )?);
            assert!(!going_back(("layout", entry), &["desk"], &["desk"])?);
        }
        Ok(())
    }

    #[test]
    fn every_display_setting_without_a_holder_is_owed_and_a_sound_route_is_not() -> Result<()> {
        let profile = Some((None, "stream.icm".to_owned(), false));
        let position = Some((Position { x: 0, y: 0 }, Position { x: 9, y: 0 }));
        let mut left = journal([
            (
                "display-arrangement",
                Entry {
                    arrangement: Some((layout()?, vec![])),
                    ..Default::default()
                },
            ),
            (
                "display-activation",
                Entry {
                    activation: Some((layout()?, vec![])),
                    ..Default::default()
                },
            ),
            (
                dpi::ID,
                Entry {
                    dpi_baseline: Some([("a".to_owned(), 150)].into()),
                    ..Default::default()
                },
            ),
            (
                "a",
                Entry {
                    profile: profile.clone(),
                    profile_stale: Some(false),
                    position,
                    position_stale: Some(false),
                    ..hdr_entry()
                },
            ),
            (
                "audio-routing",
                Entry {
                    audio: true,
                    ..Default::default()
                },
            ),
        ])?;
        assert!(left.mark_owed(|_| false, |_| false));
        for (id, entry) in &left.entries {
            assert_eq!(entry.has_stale_pending(), id != "audio-routing", "{id}");
        }
        let a = &left.entries["a"];
        assert!(a.stale && a.is_profile_stale() && a.is_position_stale());
        assert!(!left.mark_owed(|_| false, |_| false));

        // Each of the two parts of one display follows its own holder.
        let mut left = journal([(
            "a",
            Entry {
                profile,
                profile_stale: Some(false),
                ..hdr_entry()
            },
        )])?;
        assert!(left.mark_owed(|_| true, |_| false));
        assert!(!left.entries["a"].stale && left.entries["a"].is_profile_stale());

        // The sound alone is no reason to look at the displays.
        let sound = journal([(
            "audio-routing",
            Entry {
                audio: true,
                ..Default::default()
            },
        )])?;
        assert!(!to_look_at(&sound));
        Ok(())
    }
}
