//! Tests for uninstall service handling, factory reset and driver notes.
mod files;

use super::*;
#[test]
fn only_rubylights_own_service_is_stopped_or_deleted() {
    let install = Path::new(r"C:\Program Files\Rubylight");
    let ours = install.join("butterpollo-service.exe");
    assert_eq!(service_steps(Some(&ours), install), (true, true));
    // The same folder as the service or the Apps entry spells it.
    let spelled = Path::new(r"c:\PROGRAM FILES\rubylight\butterpollo-service.exe");
    assert_eq!(service_steps(Some(spelled), install), (true, true));
    assert_eq!(
        service_steps(Some(&ours), Path::new(r"C:\Program Files\Rubylight\")),
        (true, true)
    );
    let beside = Path::new(r"C:\Program Files\Rubylight 2\butterpollo-service.exe");
    assert_eq!(service_steps(Some(beside), install), (true, true));
    // Rubylight's program in another folder than the Apps entry's is
    // stopped and deleted all the same: leaving it registered would keep
    // a zombie service pointing at the removed folder.
    let elsewhere = Path::new(r"D:\Other\butterpollo-service.exe");
    assert_eq!(service_steps(Some(elsewhere), install), (true, true));
    // Another host's ApolloService is neither, wherever it is.
    let theirs = Path::new(r"C:\Program Files\Vibepollo\tools\sunshinesvc.exe");
    assert_eq!(service_steps(Some(theirs), install), (false, false));
    let inside = install.join("tools").join("sunshinesvc.exe");
    assert_eq!(service_steps(Some(&inside), install), (false, false));
    assert_eq!(service_steps(None, install), (false, false));
}
#[test]
fn a_drawing_rate_that_a_crash_left_goes_and_somebody_elses_stays() {
    use butterpollo_session::workstation::session_rate as host;
    let (note, key, name, ours) = SESSION_RATE;
    assert_eq!(
        SESSION_RATE,
        (
            host::NOTE,
            host::KEY,
            host::NAME,
            [host::INTERVAL_MS, host::FAST_INTERVAL_MS]
        )
    );
    assert!(key.ends_with("WinStations"));
    let profile = tempfile::tempdir().unwrap();
    let scratch = format!("Software\\RubylightUninstallRate-{}", std::process::id());
    let root = windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let normal = "{\"before\":null}\n";
    let fast = "{\"before\":null,\"interval_ms\":8}\n";
    let both = "{\"before\":null,\"interval_ms\":8,\"previous_ms\":17}\n";
    for (stands, record, after) in [
        (ours[0], Some(normal), None),
        (ours[1], Some(fast), None),
        (ours[1], Some(normal), Some(ours[1])),
        (ours[0], Some(fast), Some(ours[0])),
        (ours[0], Some(both), None),
        (ours[1], Some(both), None),
        (ours[0], None, Some(ours[0])),
        (ours[0] + 1, Some(normal), Some(ours[0] + 1)),
    ] {
        system::write_key(root, &scratch, &[(name, system::Value::Number(stands))]).unwrap();
        if let Some(record) = record {
            std::fs::write(profile.path().join(note), record).unwrap();
        }
        put_back_session_rate(root, &scratch, profile.path());
        assert_eq!(
            system::registry_dword(root, &scratch, name, KEY_WOW64_64KEY),
            after
        );
        assert!(!profile.path().join(note).exists());
    }
    system::delete_key(root, &scratch);
}
#[test]
fn put_back_warns_without_running_the_host_for_a_note_that_is_a_directory() {
    let profile = tempfile::tempdir().unwrap();
    std::fs::create_dir(profile.path().join(WINDOWS_CHANGES)).unwrap();
    assert!(put_windows_back(profile.path(), |_| panic!("invalid note")).is_some());
}

#[test]
fn an_unfinished_desktop_warns_even_when_windows_settings_were_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path();
    check_work_closed(profile).unwrap();
    let record = profile.join(WORK_RECOVERY);
    std::fs::write(&record, r#"{"version":2,"pending":[]}"#).unwrap();
    check_work_closed(profile).unwrap();
    for pending in [
        r#"{"version":2,"pending":[{"step":"desktop"}]}"#,
        r#"{"version":3,"pending":[]}"#,
        "{",
    ] {
        std::fs::write(&record, pending).unwrap();
        assert!(check_work_closed(profile).is_err());
        assert_eq!(put_windows_back(profile, |_| panic!("no changes")), None);
    }
}

#[test]
fn what_work_changed_in_windows_goes_back_while_the_host_is_still_there() {
    use butterpollo_session::workstation::windows_changes::NOTE;
    assert_eq!(WINDOWS_CHANGES, NOTE);
    let profile = tempfile::tempdir().unwrap();
    assert_eq!(
        put_windows_back(profile.path(), |_| panic!("nothing was changed")),
        None
    );
    std::fs::write(profile.path().join(NOTE), "{}").unwrap();
    let asked = |answer: Result<(i32, String)>| {
        put_windows_back(profile.path(), |args| {
            let folder = profile.path().display().to_string();
            assert_eq!(args, ["--put-windows-back", "--config-dir", &folder]);
            answer
        })
    };
    assert_eq!(asked(Ok((0, String::new()))), None);
    let warning = "Rubylight left Remote Desktop on because it couldn’t check the firewall.";
    assert_eq!(
        asked(Ok((0, format!("INFO …\r\nNOTICE: {warning}\r\n")))).as_deref(),
        Some(warning)
    );
    let note = asked(Ok((1, "INFO …\r\nLEFT: clipboard sync\r\n".into()))).unwrap();
    assert!(
        note.contains("could be put back: clipboard sync."),
        "{note}"
    );
    let in_use = asked(Ok((1, "LEFT: child sessions, Remote Desktop\r\n".into()))).unwrap();
    assert!(in_use.contains("child sessions, Remote Desktop"));
    assert!(in_use.contains("Windows administrator"));
    assert!(asked(Ok((5, String::new()))).unwrap().contains("code 5"));
    assert!(
        asked(Err(anyhow::anyhow!("no task.")))
            .unwrap()
            .contains("put back: no task. Check Clipboard and Remote Desktop in Windows Settings.")
    );
    // The host is asked once it has stopped and before its files go.
    let code = include_str!("../uninstall.rs").replace("\r\n", "\n");
    let place = |text: &str| code.rfind(text).unwrap();
    assert!(place("system::stop_service(service)") < place("system::kill(&OWN_PROCESSES);"));
    assert!(place("system::kill(&OWN_PROCESSES);") < place("let mut notes = restore_audio("));
    assert!(place("let mut notes = restore_audio(") < place("check_work_closed(&profile()"));
    assert!(place("check_work_closed(&profile()") < place("notes.extend(put_windows_back("));
    assert!(place("notes.extend(put_windows_back(") < place("remove_package_with("));
}
#[test]
fn side_by_side_removing_drivers_keeps_what_another_host_may_use() {
    assert!(SHARED_DRIVERS_KEPT.contains("gamepad"));
    assert!(SHARED_DRIVERS_KEPT.contains("libvirtualdisplay"));
    // A Windows checkout may have CRLF line ends.
    let code = include_str!("../uninstall.rs").replace("\r\n", "\n");
    assert!(code.contains(
        "if options.remove_drivers && side_by_side {\n        line(format!(\"note: {SHARED_DRIVERS_KEPT}\"));"
    ));
    assert!(code.contains(
        "} else if options.remove_drivers {\n        progress.set(\"Removing the virtual drivers…\");"
    ));
    // Rubylight's own drivers go only when removal was asked for (and the
    // install folder passed trust verification), as the dialog and the docs
    // promise ("drivers stay" by default).
    assert!(code.contains(
        "if options.remove_drivers && drivers_trusted {\n        for (script_rel, progress_label, name, device_id) in ["
    ));
    assert!(code.contains("the virtual display and gamepad drivers stay installed; run uninstall with --remove-drivers"));
    // The record goes with the rest of the registration, or a later
    // normal installation would look side by side.
    assert!(code.contains("detect::forget_service();"));
    assert!(code.contains("detect::forget_installed_by();"));
    // So does what setup's window said once about a device that is turned off:
    // whoever installs Rubylight again has not read it.
    assert!(code.contains("crate::install::forget_turned_off_told();"));
}
#[test]
fn the_registry_keys_go_once_their_last_entry_is_gone() {
    let code = include_str!("../uninstall.rs").replace("\r\n", "\n");
    let place = |text: &str| {
        code.find(text)
            .unwrap_or_else(|| panic!("uninstall no longer has {text}"))
    };
    assert!(
        place("remove_layers(&install);")
            < place("delete_empty_keys(HKEY_LOCAL_MACHINE, LAYERS, \"SOFTWARE\\\\Khronos\")")
    );
    // After the drivers' scripts, the service's record and the notes told once.
    let own = place("delete_empty_keys(HKEY_LOCAL_MACHINE, host_service::KEY, host_service::KEY)");
    for earlier in [
        "crate::libvirtualgamepad::remove(",
        "detect::forget_service();",
        "detect::forget_installed_by();",
        "crate::install::forget_turned_off_told();",
    ] {
        assert!(place(earlier) < own, "{earlier}");
    }
}
fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
#[test]
fn a_factory_reset_removes_the_profile_or_reports_leftovers() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("config");
    let key = profile.join("credentials").join("cakey.pem");
    write(&key, "x");
    write(&profile.join("sunshine.conf"), "x");
    // An indexer or antivirus holds the key open.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&key)
        .unwrap();
    let left = remove_profile(root.path(), &[]);
    assert_eq!(left, std::slice::from_ref(&key));
    assert!(!profile.join("sunshine.conf").exists());
    let note = profile_note(root.path(), &left).unwrap();
    assert!(note.contains("credentials, paired devices"), "{note}");
    assert!(note.contains(&key.display().to_string()), "{note}");
    assert!(note.contains(&root.path().display().to_string()), "{note}");
    drop(held);
    assert!(remove_profile(root.path(), &[]).is_empty());
    assert!(!root.path().exists());
    assert_eq!(profile_note(root.path(), &[]), None);
    // Long lists are cut short.
    let many: Vec<PathBuf> = (0..7).map(|n| root.path().join(n.to_string())).collect();
    let note = profile_note(root.path(), &many).unwrap();
    assert!(note.contains("2 more"), "{note}");
    assert!(!note.contains(&many[5].display().to_string()), "{note}");
}
#[test]
fn failed_driver_removals_become_notes() {
    let warning = "WARNING: [RubylightVirtualDisplay] DRIVER_WARNING: Rubylight display driver setup did not complete.\nWARNING: [RubylightVirtualDisplay] Installer best-effort driver action failed: pnputil /delete-driver oem9.inf /uninstall /force failed with exit code 5\n";
    let left = "Its device (Root\\RubylightVDisplay) or driver package may still be installed";
    assert_eq!(
        removal_note("Rubylight display", left, Ok((0, warning.into()))).unwrap(),
        "The Rubylight display driver could not be removed: pnputil /delete-driver oem9.inf /uninstall /force failed with exit code 5. Its device (Root\\RubylightVDisplay) or driver package may still be installed: remove it in Device Manager; the setup log has the details."
    );
    let note = removal_note(
        "virtual gamepad",
        "It may still be installed",
        Ok((1, String::new())),
    )
    .unwrap();
    assert!(note.contains("exited with code 1"), "{note}");
    // The native libvirtualdisplay removal's error.
    let note = removal_note(
        crate::install::LIBVIRTUALDISPLAY,
        "It may still be installed",
        Err(anyhow::anyhow!(
            "pnputil /remove-device ROOT\\DISPLAY\\0001 failed with exit code 5"
        )),
    )
    .unwrap();
    assert_eq!(
        note,
        "The old libvirtualdisplay driver could not be removed: pnputil /remove-device ROOT\\DISPLAY\\0001 failed with exit code 5. It may still be installed: remove it in Device Manager; the setup log has the details."
    );
    assert_eq!(
        removal_note(
            "virtual gamepad",
            "It may still be installed",
            Ok((0, "done\n".into()))
        ),
        None
    );
    // Removed but Windows must restart: no failure note, and the restart
    // is reported so setup exits 3010 instead of 0.
    assert_eq!(
        removal_outcome(
            "Rubylight display",
            "It may still be installed",
            Ok((3010, "RESTART_REQUIRED\n".into())),
        ),
        (None, true)
    );
    assert_eq!(
        removal_outcome(
            "Rubylight display",
            "It may still be installed",
            Ok((0, "RESTART_REQUIRED\n".into())),
        ),
        (None, true)
    );
    assert_eq!(
        removal_outcome(
            "Rubylight display",
            "It may still be installed",
            Ok((0, "done\n".into())),
        ),
        (None, false)
    );
}
#[test]
fn a_steam_still_in_a_devices_account_is_told_and_only_then() {
    let profile = tempfile::tempdir().unwrap();
    assert_eq!(steam_account_note(profile.path()), None);
    // By the name the host gives it.
    let name = butterpollo_session::steam::accounts::switch::NOTE_FILE;
    write(&profile.path().join(name), "{}");
    let note = steam_account_note(profile.path()).unwrap();
    assert!(note.contains("Steam"), "{note}");
}
/// The last window can stay open for as long as somebody reads it.
#[test]
fn the_uninstaller_goes_once_it_ended_and_a_new_installation_keeps_its_own() {
    // Its end comes after the one try at two seconds that there was before.
    let stand_in = |folder: &Path| {
        let program = folder.join("uninstall.exe");
        std::fs::copy(system::system32("ping.exe"), &program).unwrap();
        std::process::Command::new(&program)
            .args(["127.0.0.1", "-n", "7"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let wait = |gone: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while !gone() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
        gone()
    };
    let root = tempfile::tempdir().unwrap();
    // As under Program Files (x86), for the command's quotes and brackets.
    let folders = ["Ruby & light (x86)", "Installed again"].map(|name| root.path().join(name));
    let mut running = Vec::new();
    for folder in &folders {
        std::fs::create_dir(folder).unwrap();
        running.push(stand_in(folder));
        let program = system::rename_aside_for_delete(&folder.join("uninstall.exe"))
            .expect("Windows renames a program that runs");
        Itself {
            program,
            folder: folder.clone(),
        }
        .remove();
    }
    write(&folders[1].join("uninstall.exe"), "the new one");
    assert!(wait(&|| !folders[0].exists()));
    let names = || {
        std::fs::read_dir(&folders[1])
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>()
    };
    assert!(wait(&|| names() == ["uninstall.exe"]), "{:?}", names());
    for mut program in running {
        program.wait().unwrap();
    }
    // Only when nobody reads any more: the tries end after a minute.
    let main = include_str!("../main.rs");
    let window = main.find("\"Rubylight was removed\",").unwrap();
    assert!(window < main.find("itself.remove();").unwrap());
}

#[test]
fn voice_chat_uninstall_attempts_recovery_and_explains_any_remaining_pin() {
    for pending in [false, true] {
        let mut attempted = false;
        let note = audio_reset_note(|| {
            attempted = true;
            Ok(pending)
        });
        assert!(attempted);
        assert_eq!(note.is_some(), pending);
        if let Some(text) = note {
            assert!(text.contains("Volume mixer") && text.contains("Reset"));
        }
    }
    assert!(audio_reset_note(|| anyhow::bail!("no audio service")).is_some());
}

#[test]
fn uninstall_attempts_audio_once_before_removing_the_file_even_on_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("audio-recovery.json");
    for fails in [false, true] {
        std::fs::write(&file, b"saved")?;
        let mut called = false;
        let result = put_back_audio(
            dir.path(),
            |_, _| Ok(()),
            |profile| {
                assert_eq!(profile, dir.path());
                assert_eq!(std::fs::read(&file)?, b"saved");
                called = true;
                anyhow::ensure!(!fails, "device unavailable");
                Ok(())
            },
        );
        assert!(called);
        assert_eq!(result.is_err(), fails);
        assert!(!file.exists());
        put_back_audio(dir.path(), |_, _| unreachable!(), |_| unreachable!())?;
    }
    Ok(())
}

#[test]
fn removal_leaves_the_speaker_journal_when_trust_fails_before_or_after_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("audio-recovery.json");
    std::fs::write(&file, b"saved")?;
    for initially_trusted in [false, true] {
        let called = std::cell::Cell::new(false);
        let result = put_back_audio(
            dir.path(),
            |folder, journal| {
                assert_eq!((folder, journal), (dir.path(), file.as_path()));
                anyhow::ensure!(initially_trusted && !called.get(), "untrusted profile");
                Ok(())
            },
            |_| {
                called.set(true);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(called.get(), initially_trusted);
        assert_eq!(std::fs::read(&file)?, b"saved");
    }
    Ok(())
}

#[test]
fn voice_chat_uninstall_restores_speakers_before_apps_even_if_recovery_fails() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("audio-recovery.json");
    for fails in [false, true] {
        std::fs::write(&file, b"saved")?;
        let speakers = std::cell::Cell::new(false);
        let mut apps = false;
        let notes = restore_audio(
            dir.path(),
            |_, _| Ok(()),
            |_| {
                speakers.set(true);
                anyhow::ensure!(!fails, "device unavailable");
                Ok(())
            },
            |profile| {
                assert_eq!(profile, dir.path());
                assert!(speakers.get() && !file.exists());
                apps = true;
                Ok(false)
            },
            |_| Ok(()),
        );
        assert!(apps);
        assert_eq!(notes.len(), usize::from(fails));
    }
    Ok(())
}

#[test]
fn uninstall_consumes_audio_journals_once_after_host_shutdown() -> Result<()> {
    // Setup owns neither the live host's route locks nor its watcher.
    // Even the first recovery attempt consumes the speaker journal.
    let code = include_str!("../uninstall.rs");
    let (_, removal) = code.split_once("pub fn uninstall(").unwrap();
    let (before, stopped) = removal.split_once("system::kill(&OWN_PROCESSES);").unwrap();
    assert!(!before.contains("restore_audio("));
    assert!(!before.contains("put_back_audio("));
    let index = |text: &str| stopped.find(text).unwrap();
    let speakers = index(r#"run_audio_recovery(&install, dir, "speakers")"#);
    let apps = index(r#"run_audio_recovery(&install, dir, "apps")"#);
    let steam_speakers = index(r#"run_audio_recovery(&install, dir, "steam-speakers")"#);
    assert!(speakers < apps);
    assert!(apps < steam_speakers);
    assert!(steam_speakers < index("remove_earlier_folder("));
    assert!(steam_speakers < index("let drivers_trusted"));
    assert_eq!(stopped.matches("restore_audio(").count(), 1);

    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("audio-recovery.json"), b"saved")?;
    let notes = restore_audio(
        dir.path(),
        |_, _| Ok(()),
        |_| anyhow::bail!("device unavailable"),
        |_| Ok(true),
        |_| Ok(()),
    );
    let message = notes.join("\n\n");
    assert_eq!(message.matches("Windows Sound settings").count(), 1);
    assert_eq!(message.matches("Volume mixer").count(), 1);
    Ok(())
}

#[test]
fn uninstall_removes_created_steam_speakers_after_defaults_and_without_work_policy() -> Result<()> {
    // Runs on a profile with NO second-desktop policy or work-windows-changes.json.
    let dir = tempfile::tempdir()?;
    let audio_file = dir.path().join("audio-recovery.json");
    let created_file = dir.path().join(CREATED_STEAM_SPEAKERS);
    std::fs::write(&audio_file, b"saved")?;
    std::fs::write(
        &created_file,
        br#"{"instance_id":"ROOT\\STEAMSTREAMINGSPEAKERS\\0000"}"#,
    )?;

    let order = std::cell::RefCell::new(Vec::new());
    let notes = restore_audio(
        dir.path(),
        |_, _| Ok(()),
        |_| {
            order.borrow_mut().push("speakers");
            Ok(())
        },
        |_| {
            order.borrow_mut().push("apps");
            Ok(false)
        },
        |_| {
            assert!(
                !audio_file.exists(),
                "sound defaults must be restored first"
            );
            order.borrow_mut().push("steam-speakers");
            Ok(())
        },
    );
    assert_eq!(*order.borrow(), ["speakers", "apps", "steam-speakers"]);
    assert!(notes.is_empty());
    assert!(!created_file.exists(), "record file deleted after removal");

    // Works when only steam-speakers-created.json exists (no audio-recovery.json, no Work policy).
    std::fs::write(
        &created_file,
        br#"{"instance_id":"ROOT\\STEAMSTREAMINGSPEAKERS\\0000"}"#,
    )?;
    let mut ran = false;
    let notes = restore_audio(
        dir.path(),
        |_, _| Ok(()),
        |_| panic!("no audio-recovery.json"),
        |_| Ok(false),
        |_| {
            ran = true;
            anyhow::bail!("PnP busy")
        },
    );
    assert!(ran);
    assert!(!created_file.exists(), "record deleted even on failed task");
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("Windows Sound settings"));
    Ok(())
}
