//! Failures at stream boundaries and recovery of private per-app choices.
use super::*;

#[test]
fn voice_chat_restore_does_not_log_a_private_executable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 10);
    let id = chat(&fake, &mut state, &dir, 10)?;
    let log = tempfile::NamedTempFile::new()?;
    let subscriber = tracing_subscriber::fmt()
        .with_writer(std::sync::Arc::new(log.reopen()?))
        .finish();
    tracing::subscriber::with_default(subscriber, || stop(&fake, &mut state, &dir, id))?;
    let logs = std::fs::read_to_string(log.path())?;
    assert!(!logs.contains("legobatman"), "{logs}");
    Ok(())
}

#[test]
fn voice_chat_damaged_journal_never_routes_a_default_or_foreign_device() -> Result<()> {
    for (field, invalid) in [
        ("applied", ""),
        ("applied", "foreign"),
        ("previous_applied", ""),
        ("previous_applied", "foreign"),
        ("before", "foreign"),
        ("communications", "foreign"),
        ("owner", ""),
    ] {
        let dir = tempfile::tempdir()?;
        let fake = Fake::default();
        started(&fake, 10);
        let mut entry = serde_json::json!({
            "exe": GAME, "before": [HEADSET, ""], "applied": SINK,
            "voice": {"owner":"owner", "communications":"", "change":[true,true,true]}
        });
        match field {
            "before" => entry["before"][1] = invalid.into(),
            "communications" | "owner" => entry["voice"][field] = invalid.into(),
            _ => entry[field] = invalid.into(),
        }
        let bytes = serde_json::to_vec(&serde_json::json!({"apps":[entry]}))?;
        std::fs::write(dir.path().join("audio-app-recovery.json"), &bytes)?;
        assert!(!restore_with(&fake, &State::default(), dir.path())?);
        assert!(fake.devices.borrow().is_empty(), "{field}");
        assert_eq!(
            std::fs::read(dir.path().join("audio-app-recovery.unreadable.json"))?,
            bytes
        );
    }
    assert!(!App::default().matches_applied(""));
    Ok(())
}

#[test]
fn voice_chat_store_update_while_closed_keeps_the_restore_for_the_new_version() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    let old = r"c:\program files\windowsapps\example.chat_1.0.0.0_x64__abc123\chat.exe";
    let new = r"c:\program files\windowsapps\example.chat_2.0.0.0_x64__abc123\chat.exe";
    fake.running.borrow_mut().push((10, old.into()));
    chat(&fake, &mut State::default(), &dir, 10)?;
    exited(&fake);
    fake.missing.set(true); // The old version's executable is gone.
    let state = Mutex::new(State::default());
    // An unavailable package registry and a still-registered family both wait.
    assert!(voice::restore_pending(&fake, &state, dir.path()));
    fake.registered.set(Some(true));
    assert!(voice::restore_pending(&fake, &state, dir.path()));

    // Windows carries the pin over to the new version of the same family.
    fake.running.borrow_mut().push((11, new.into()));
    fake.set(11, eCommunications, HEADSET)?;
    assert!(!voice::restore_pending(&fake, &state, dir.path()));
    assert_eq!(fake.device(new, eCommunications), "");
    assert!(load(dir.path())?.apps.is_empty());
    Ok(())
}

#[test]
fn voice_chat_stops_waiting_for_a_removed_store_family() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    let exe = r"c:\program files\windowsapps\example.chat_1.0.0.0_x64__abc123\chat.exe";
    fake.running.borrow_mut().push((10, exe.into()));
    chat(&fake, &mut State::default(), &dir, 10)?;
    exited(&fake);
    fake.missing.set(true);
    fake.registered.set(Some(false));
    assert!(!voice::restore_pending(
        &fake,
        &Mutex::new(State::default()),
        dir.path()
    ));
    assert!(load(dir.path())?.apps.is_empty());
    Ok(())
}

#[test]
fn voice_chat_does_not_watch_an_uninstalled_app() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    started(&fake, 10);
    chat(&fake, &mut State::default(), &dir, 10)?;
    exited(&fake);
    fake.missing.set(true);
    let state = Mutex::new(State::default());
    assert!(!voice::restore_pending(&fake, &state, dir.path()));
    assert!(!restore_with(&fake, &State::default(), dir.path())?);
    assert!(load(dir.path())?.apps.is_empty());
    Ok(())
}

#[test]
fn voice_chat_other_account_neither_keeps_a_watcher_nor_blocks_the_same_program() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    started(&fake, 10);
    chat(&fake, &mut State::default(), &dir, 10)?;
    let mut journal = load(dir.path())?;
    journal.apps[0].voice.as_mut().unwrap().owner = "another".into();
    save(dir.path(), &journal)?;
    fake.devices.borrow_mut().clear();
    let mut state = State::default();
    assert!(!restore_with(&fake, &state, dir.path())?);
    assert!(!voice::restore_pending(
        &fake,
        &Mutex::new(State::default()),
        dir.path()
    ));
    let id = chat(&fake, &mut state, &dir, 10)?;
    assert_eq!(fake.device(GAME, eCommunications), HEADSET);
    assert!(!stop(&fake, &mut state, &dir, id)?);
    assert_eq!(load(dir.path())?, journal);
    Ok(())
}

#[test]
fn voice_chat_explicit_capture_pin_is_the_players_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::default();
    started(&fake, 10);
    fake.set(10, eCommunications, SINK)?;
    let _ = chat(&fake, &mut State::default(), &dir, 10);
    assert_eq!(fake.device(GAME, eCommunications), SINK);
    Ok(())
}

fn second_stream(closed: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (fake, mut state) = (Fake::default(), State::default());
    started(&fake, 10);
    let first = chat(&fake, &mut state, &dir, 10)?;
    if closed {
        exited(&fake);
        assert!(stop(&fake, &mut state, &dir, first)?);
    }
    // No active playback session when the new stream starts.
    let tokens = voice::claim(
        &mut state,
        dir.path(),
        "owner",
        HEADSET,
        &[voice::key(GAME, "owner")],
        &BTreeMap::new(),
    )?;
    if closed {
        started(&fake, 11);
        let locked = Mutex::new(state);
        assert!(!voice::restore_pending(&fake, &locked, dir.path()));
        state = locked.into_inner().unwrap();
    } else {
        stop(&fake, &mut state, &dir, first)?;
    }
    assert_eq!(fake.device(GAME, eCommunications), HEADSET);
    let [(exe, second)] = tokens.as_slice() else {
        panic!("no shared route")
    };
    assert_eq!(exe, GAME);
    assert!(!stop(&fake, &mut state, &dir, *second)?);
    assert_eq!(fake.device(GAME, eCommunications), "");
    Ok(())
}

#[test]
fn voice_chat_new_stream_claims_a_closed_app_before_recovery() -> Result<()> {
    second_stream(true)
}

#[test]
fn voice_chat_second_stream_holds_a_silent_app() -> Result<()> {
    second_stream(false)
}

#[test]
fn voice_chat_removal_restores_open_apps_and_reports_closed_ones() -> Result<()> {
    for closed in [true, false] {
        let dir = tempfile::tempdir()?;
        let fake = Fake::default();
        started(&fake, 10);
        chat(&fake, &mut State::default(), &dir, 10)?;
        if closed {
            exited(&fake);
        }
        let pending = restore_for_removal_with(dir.path(), || {
            restore_with(&fake, &State::default(), dir.path())
        })?;
        assert_eq!(pending, closed);
        assert_eq!(
            fake.device(GAME, eCommunications),
            if closed { HEADSET } else { "" }
        );
        assert_eq!(!load(dir.path())?.apps.is_empty(), closed);
    }
    Ok(())
}
