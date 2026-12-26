use super::*;
use crate::display::hdr_matches_applied as restore_hdr_needed;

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
    butterpollo_session::state::write_json(&path, &journal)?;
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
    let retained = entry.display_settings();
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
    let mut pending = original.display_settings();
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
    kept.entries
        .insert("tv".into(), original.display_settings());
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
    let kept = turned.display_settings();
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
    let mut pending = entry.display_settings();
    let mut failed = Vec::new();
    restore_turned(
        &entry,
        &mut pending,
        |_, _| bail!("busy"),
        |_, _| panic!("read in the turned shape"),
        |_, _| panic!("read in the turned shape"),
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
    let mut pending = entry.display_settings();
    let mut set = Vec::new();
    restore_turned(
        &entry,
        &mut pending,
        |previous, _| {
            assert_eq!(previous, 1);
            Ok(())
        },
        |_, _| Ok(()),
        |previous, applied| {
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

    // TV reconnects and only the stale entry is removed; live monitor stays.
    let cleared = recover_pending_at_with(&path, &pending, |p| {
        let mut journal = read_journal(p)?;
        journal.entries.remove("tv");
        butterpollo_session::state::write_json(p, &journal)
    })?;
    assert!(cleared);
    assert!(!pending.load(Ordering::Acquire));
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
    // The virtual/absent markers survive the display-settings copy recovery
    // keeps, and an older journal without them reads as physical/new.
    let entry = Entry {
        hdr: Some((false, true)),
        virtual_display: true,
        absent_since_unix_ms: Some(42),
        ..Default::default()
    };
    let kept = entry.display_settings();
    assert!(kept.virtual_display);
    assert_eq!(kept.absent_since_unix_ms, Some(42));
    let old: Entry = serde_json::from_str(r#"{"output":"","mode":null,"hdr":null}"#).unwrap();
    assert!(!old.virtual_display && old.absent_since_unix_ms.is_none());
}

#[test]
fn a_drifted_dpi_baseline_is_kept_for_retry_and_a_settled_one_clears() {
    let mut baseline = Some(
        [("tv".to_owned(), 100), ("side".to_owned(), 125)]
            .into_iter()
            .collect::<BTreeMap<_, _>>(),
    );
    // Only the drifted display stays owed; the settled one clears.
    retain_drifted_baseline(&mut baseline, &["tv".to_owned()]);
    assert_eq!(
        baseline,
        Some([("tv".to_owned(), 100)].into_iter().collect())
    );
    retain_drifted_baseline(&mut baseline, &[]);
    assert_eq!(baseline, None);
    retain_drifted_baseline(&mut baseline, &["tv".to_owned()]);
    assert_eq!(baseline, None);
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
