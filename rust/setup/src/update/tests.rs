use super::*;
use crate::profile_tests::{assert_usable, package, rc23_profile, snapshot};
#[test]
fn a_missing_service_executable_does_not_prevent_recovery() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("installed");
    std::fs::create_dir(&install)?;
    let install = install.canonicalize()?;
    let service = install.join("butterpollo-service.exe");
    std::fs::write(&service, b"previous service")?;
    let backup = root.path().join("backup");
    Backup::create(
        &install,
        &backup,
        &["butterpollo-service.exe".into()].into_iter().collect(),
    )?;
    let record = root.path().join("update-result.json");
    write_record(
        &record,
        &json!({"phase":"installing","backup":backup,"install":install}),
    )?;
    std::fs::remove_file(&service)?;
    check_service_folder(&service, &install)?;
    recover_locked(&record)?;
    assert_eq!(std::fs::read(service)?, b"previous service");
    assert!(check_service_folder(&install.join("another-service.exe"), &install).is_err());
    assert!(check_service_folder(&backup.join("butterpollo-service.exe"), &install).is_err());
    Ok(())
}
#[test]
fn rc23_upgrade_keeps_the_entire_profile_and_only_replaces_package_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("Çağrı Müller/installed");
    let profile = root.path().join("Çağrı Müller/config");
    rc23_profile(&profile)?;
    let mut expected_profile = snapshot(&profile)?;
    let previous = package(&install, "2.0.0-rc.23", "obsolete.dll")?;
    std::fs::write(install.join("uninstall.exe"), b"rc.23 setup")?;
    std::fs::write(install.join("user-owned.txt"), b"outside the manifest")?;
    let work = profile.join("updates/transaction-test");
    let staged = work.join("package");
    let entries = package(&staged, env!("CARGO_PKG_VERSION"), "new.dll")?;
    let mut expected_install = snapshot(&staged)?;
    expected_install.insert("user-owned.txt".into(), b"outside the manifest".to_vec());
    expected_install.insert(
        "uninstall.exe".into(),
        std::fs::read(std::env::current_exe()?)?,
    );
    let paths = previous
        .iter()
        .chain(&entries)
        .map(|entry| entry.path.clone())
        .chain(["manifest.json".into(), "uninstall.exe".into()])
        .collect();
    let saved = Backup::create(&install, &work.join("previous"), &paths)?;
    let result = profile.join("update-result.json");
    write_result(&result, "installing", None)?;
    attempt_install(
        &saved,
        &install,
        || replace_package(&staged, &install, &entries),
        || panic!("successful update must not roll back"),
        || panic!("successful update must not restart the previous host"),
    )
    .map_err(|failure| failure.error)?;
    assert!(
        work.canonicalize()?
            .starts_with(root.path().canonicalize()?)
    );
    finish_update(&install, &work, &result, &previous, &entries, None, &[])?;
    expected_profile.insert(
        "update-result.json".into(),
        serde_json::to_vec_pretty(
            &json!({"version":env!("CARGO_PKG_VERSION"),"phase":"installed","error":null}),
        )?,
    );
    assert_eq!(snapshot(&install)?, expected_install);
    assert_eq!(snapshot(&profile)?, expected_profile);
    assert!(!work.exists());
    assert_usable(&profile)?;
    // A completed update must never restore its old binaries later.
    recover(&profile)?;
    assert_eq!(snapshot(&install)?, expected_install);
    assert_eq!(snapshot(&profile)?, expected_profile);
    Ok(())
}
#[test]
fn rc23_profile_survives_rollback_after_each_interrupted_package_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("Çağrı Müller/installed");
    let profile = root.path().join("Çağrı Müller/config");
    rc23_profile(&profile)?;
    let previous = package(&install, "2.0.0-rc.23", "obsolete.dll")?;
    std::fs::write(install.join("uninstall.exe"), b"rc.23 setup")?;
    std::fs::write(install.join("user-owned.txt"), b"outside the manifest")?;
    let expected_install = snapshot(&install)?;
    let work = profile.join("updates/transaction-interrupted");
    let staged = work.join("package");
    let entries = package(&staged, env!("CARGO_PKG_VERSION"), "new.dll")?;
    std::fs::write(staged.join("uninstall.exe"), b"new setup stub")?;
    let paths = previous
        .iter()
        .chain(&entries)
        .map(|entry| entry.path.clone())
        .chain(["manifest.json".into(), "uninstall.exe".into()])
        .collect();
    let backup = work.join("previous");
    Backup::create(&install, &backup, &paths)?;
    let changed: Vec<_> = entries
        .iter()
        .map(|entry| entry.path.as_str())
        .chain(["manifest.json", "uninstall.exe"])
        .collect();
    let result = profile.join("update-result.json");
    let mut expected_profile = snapshot(&profile)?;
    expected_profile.remove(Path::new("update-result.json"));
    for copied in 0..=changed.len() {
        write_record(
            &result,
            &json!({"version":env!("CARGO_PKG_VERSION"),"phase":"installing",
            "error":null,"backup":backup,"install":install}),
        )?;
        for name in changed.iter().take(copied) {
            install::replace_file(&staged.join(name), &install.join(name))?;
        }
        recover(&profile)?;
        assert_eq!(
            snapshot(&install)?,
            expected_install,
            "interrupted after {copied} files"
        );
        let mut recovered = snapshot(&profile)?;
        let record: serde_json::Value =
            serde_json::from_slice(&recovered.remove(Path::new("update-result.json")).unwrap())?;
        assert_eq!(record["phase"], "rolled_back");
        assert_eq!(record["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(record["backup"], json!(backup));
        assert_eq!(record["install"], json!(install));
        assert_eq!(
            recovered, expected_profile,
            "interrupted after {copied} files"
        );
        let complete = snapshot(&profile)?;
        recover(&profile)?;
        assert_eq!(snapshot(&profile)?, complete);
        assert_eq!(snapshot(&install)?, expected_install);
    }
    assert_usable(&profile)?;
    Ok(())
}
#[test]
fn startup_failure_restores_files_before_restarting_the_previous_host() -> Result<()> {
    let root = tempfile::tempdir()?;
    let installed = root.path().join("installed");
    std::fs::create_dir(&installed)?;
    std::fs::write(installed.join("host.exe"), b"previous")?;
    let backup = Backup::create(
        &installed,
        &root.path().join("backup"),
        &["host.exe".into()].into_iter().collect(),
    )?;
    let stopped = std::cell::Cell::new(false);
    let failure = attempt_install(
        &backup,
        &installed,
        || {
            std::fs::write(installed.join("host.exe"), b"update")?;
            bail!("new host failed its startup health check")
        },
        || {
            stopped.set(true);
            Ok(())
        },
        || {
            assert!(stopped.get());
            assert_eq!(std::fs::read(installed.join("host.exe"))?, b"previous");
            Ok(())
        },
    )
    .unwrap_err();
    assert!(failure.recovery.is_ok());
    assert!(failure.error.to_string().contains("startup health check"));
    Ok(())
}
#[test]
fn an_update_and_its_rollback_leave_rubylights_files_locked_beside_others() -> Result<()> {
    // Somebody installed straight into D:\Games, which every user may change: a file made there
    // is open to all, and SYSTEM runs some of Rubylight's.
    if !system::elevated() {
        return Ok(());
    }
    let root = tempfile::tempdir_in(system::program_data())?;
    let games = root.path().join("Games");
    std::fs::create_dir(&games)?;
    system::set_permissions(&games, "O:BUD:P(A;OICI;FA;;;WD)")?;
    package(&games, "8.0.2", "old.dll")?;
    std::fs::write(games.join("game.exe"), b"game")?;
    let staged = root.path().join("package");
    let entries = package(&staged, env!("CARGO_PKG_VERSION"), "new.dll")?;
    let locked = |when: &str| -> Result<()> {
        for entry in payload::manifest(&games)? {
            system::trusted_folder(&payload::safe_join(&games, &entry.path)?)
                .context(when.to_owned())?;
        }
        assert!(system::trusted_folder(&games.join("game.exe")).is_err());
        assert!(system::trusted_folder(&games).is_err());
        Ok(())
    };
    assert!(locked("before").is_err());
    let paths = payload::manifest(&games)?
        .iter()
        .chain(&entries)
        .map(|entry| entry.path.clone())
        .chain(["manifest.json".into(), "uninstall.exe".into()])
        .collect();
    let backup = Backup::create(&games, &root.path().join("backup"), &paths)?;
    let failure = attempt_install(
        &backup,
        &games,
        || {
            replace_package(&staged, &games, &entries)?;
            locked("after the update")?;
            bail!("new host failed its startup health check")
        },
        || Ok(()),
        || locked("after the rollback"),
    )
    .unwrap_err();
    assert!(
        failure.error.to_string().contains("startup health check"),
        "{:#}",
        failure.error
    );
    failure.recovery
}
#[test]
fn recovery_does_not_replace_files_if_the_service_cannot_be_stopped() -> Result<()> {
    let root = tempfile::tempdir()?;
    let installed = root.path().join("installed");
    std::fs::create_dir(&installed)?;
    std::fs::write(installed.join("host.exe"), b"previous")?;
    let backup = Backup::create(
        &installed,
        &root.path().join("backup"),
        &["host.exe".into()].into_iter().collect(),
    )?;
    let failure = attempt_install(
        &backup,
        &installed,
        || {
            std::fs::write(installed.join("host.exe"), b"update")?;
            bail!("startup failed")
        },
        || bail!("stop failed"),
        || panic!("must not start after a failed stop"),
    )
    .unwrap_err();
    assert!(failure.recovery.is_err());
    assert_eq!(std::fs::read(installed.join("host.exe"))?, b"update");
    assert_eq!(
        std::fs::read(root.path().join("backup/host.exe"))?,
        b"previous"
    );
    Ok(())
}
#[test]
fn a_service_that_does_not_stop_is_started_again_and_the_update_fails() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    write_result(&result, "installing", None)?;
    let started = std::cell::Cell::new(false);
    let error = stop_for_update(
        &result,
        || bail!("the ApolloService service did not stop"),
        || {
            started.set(true);
            bail!("still stopping")
        },
    )
    .unwrap_err();
    assert!(started.get());
    assert!(error.to_string().contains("did not stop"));
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
    assert_eq!(written["phase"], "failed");
    assert!(written["error"].as_str().unwrap().contains("did not stop"));
    stop_for_update(
        &result,
        || Ok(()),
        || panic!("a stopped service is not started"),
    )?;
    Ok(())
}
#[test]
fn an_interrupted_update_is_rolled_back_when_setup_starts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let profile = root.path().join("config");
    let installed = root.path().join("installed");
    let backup = profile.join("updates/transaction-1-2/previous");
    std::fs::create_dir_all(&backup)?;
    std::fs::create_dir(&installed)?;
    std::fs::write(installed.join("host.exe"), b"previous")?;
    Backup::create(
        &installed,
        &backup,
        &["host.exe".into(), "new.dll".into()].into_iter().collect(),
    )?;
    std::fs::write(installed.join("host.exe"), b"half")?;
    std::fs::write(installed.join("new.dll"), b"new")?;
    let result = profile.join("update-result.json");
    write_record(
        &result,
        &json!({"version":"2.0.1","phase":"installing","error":null,
                "backup":backup,"install":installed}),
    )?;
    {
        // A setup that holds the lock is still at work.
        use std::os::windows::fs::OpenOptionsExt;
        let _held = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(profile.join("update.lock"))?;
        assert!(recover(&profile).is_err());
        assert_eq!(std::fs::read(installed.join("host.exe"))?, b"half");
    }
    recover(&profile)?;
    assert_eq!(std::fs::read(installed.join("host.exe"))?, b"previous");
    assert!(!installed.join("new.dll").exists());
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
    assert_eq!(written["phase"], "rolled_back");
    assert_eq!(written["version"], "2.0.1");
    // Before the backup was made, no file had changed.
    std::fs::write(installed.join("host.exe"), b"later")?;
    write_result(&result, "installing", None)?;
    recover(&profile)?;
    assert_eq!(std::fs::read(installed.join("host.exe"))?, b"later");
    Ok(())
}
/// Only the program's files are put back after a cut while the drivers are replaced, so what
/// is recorded must not read as if all were as before.
#[test]
fn an_update_cut_off_in_the_driver_step_tells_that_the_drivers_may_be_newer() -> Result<()> {
    for (in_driver_step, by_service) in [(false, false), (false, true), (true, false), (true, true)]
    {
        let root = tempfile::tempdir()?;
        let profile = root.path().join("config");
        let install = root.path().join("installed");
        let work = profile.join("updates/transaction-1-2");
        let (staged, backup) = (work.join("package"), work.join("previous"));
        let previous = package(&install, "8.0.2", "obsolete.dll")?;
        let entries = package(&staged, env!("CARGO_PKG_VERSION"), "new.dll")?;
        std::fs::write(install.join("uninstall.exe"), b"8.0.2 setup")?;
        let before = snapshot(&install)?;
        let paths = previous
            .iter()
            .chain(&entries)
            .map(|entry| entry.path.clone())
            .chain(["manifest.json".into(), "uninstall.exe".into()])
            .collect();
        Backup::create(&install, &backup, &paths)?;
        let result = profile.join("update-result.json");
        let read = || -> Result<serde_json::Value> {
            Ok(serde_json::from_slice(&std::fs::read(&result)?)?)
        };
        write_record(&result, &installing(&backup, &install))?;
        replace_package(&staged, &install, &entries)?;
        if in_driver_step {
            let mut during = Vec::new();
            set_up_drivers(&result, &backup, &install, &mut || {
                during.push(read());
                Vec::new()
            })?;
            // On disk before the first driver changes, and still enough to roll back from.
            let [Ok(record)] = &during[..] else {
                panic!("the drivers are set up once: {during:?}");
            };
            assert_eq!(record["phase"], "installing");
            assert_eq!(record["backup"], json!(backup));
            assert_eq!(record[DRIVERS_STARTED], true);
        }
        // The power goes here: nothing else of this update runs.
        if by_service {
            butterpollo_session::update_recovery::recover(&profile, &install)?;
        } else {
            recover(&profile)?;
        }
        assert_eq!(snapshot(&install)?, before);
        let record = read()?;
        assert_eq!(record["phase"], "rolled_back");
        let said = record["error"]
            .as_str()
            .unwrap()
            .contains(DRIVERS_MAY_BE_NEWER);
        let marked = record[DRIVERS_STARTED] == true;
        // The host adds the sentence where the service left the mark, so never both.
        assert_eq!(said, in_driver_step && !by_service, "{record}");
        assert_eq!(marked, in_driver_step && by_service, "{record}");
    }
    Ok(())
}
#[test]
fn a_failed_start_after_the_driver_step_tells_that_the_drivers_may_be_newer() {
    let (backup, install) = (Path::new("backup"), Path::new("installed"));
    let error = anyhow::anyhow!("The host did not start");
    let before = installing(backup, install);
    let mut started = before.clone();
    started[DRIVERS_STARTED] = json!(true);
    let (message, record) = failed_record(before, &error, &Ok(()), backup);
    assert_eq!(
        message,
        "Update failed; the previous version was restored. The host did not start"
    );
    assert_eq!(record["error"], json!(message));
    let (message, record) = failed_record(started.clone(), &error, &Ok(()), backup);
    assert_eq!(
        message,
        format!(
            "Update failed; the previous version was restored. {DRIVERS_MAY_BE_NEWER} The host did not start"
        )
    );
    assert_eq!(record["phase"], "rolled_back");
    assert!(record[DRIVERS_STARTED].is_null());
    // The rollback is tried again later, and that one still has to tell it.
    let rollback = Err(anyhow::anyhow!("a file is locked"));
    let (_, record) = failed_record(started, &error, &rollback, backup);
    assert_eq!(record["phase"], "recovery_failed");
    assert_eq!(record["backup"], json!(backup));
    assert_eq!(record[DRIVERS_STARTED], true);
}
/// The record setup writes before its backup is the one the service ends as
/// failed when setup stopped there; keep the two in step.
#[test]
fn the_service_records_an_update_that_stopped_before_its_backup_as_failed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("installed");
    let other = root.path().join("other");
    std::fs::create_dir(&install)?;
    std::fs::create_dir(&other)?;
    std::fs::write(install.join("host.exe"), b"installed")?;
    let result = root.path().join("update-result.json");
    let read =
        || -> Result<serde_json::Value> { Ok(serde_json::from_slice(&std::fs::read(&result)?)?) };
    write_record(&result, &started(&install))?;
    // Setup's own recovery leaves it: setup writes its own record next.
    recover(root.path())?;
    assert_eq!(read()?, started(&install));
    // The service of another installation leaves it too.
    assert_eq!(
        butterpollo_session::update_recovery::recover(root.path(), &other)?,
        None
    );
    assert_eq!(
        butterpollo_session::update_recovery::recover(root.path(), &install)?.as_deref(),
        Some(butterpollo_session::update_recovery::STOPPED_BEFORE_BACKUP)
    );
    let record = read()?;
    assert_eq!(record["phase"], "failed");
    assert_eq!(record["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(std::fs::read(install.join("host.exe"))?, b"installed");
    // The console shows the error; the host reports it as a failed install,
    // and a new update may start (no backup is named).
    assert!(
        record["error"]
            .as_str()
            .unwrap()
            .contains("Start the update again")
    );
    assert!(record["backup"].is_null());
    Ok(())
}
#[test]
fn failed_recovery_keeps_the_backup_and_retries() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("install");
    let backup = root.path().join("backup");
    std::fs::create_dir(&install)?;
    std::fs::create_dir(&backup)?;
    std::fs::write(install.join("host.exe"), b"half")?;
    std::fs::write(backup.join("backup.json"), r#"[["host.exe",true]]"#)?;
    let result = root.path().join("update-result.json");
    write_record(
        &result,
        &json!({"version":"2.0.0-rc.22","phase":"installing",
        "backup":backup,"install":install}),
    )?;
    assert!(recover_locked(&result).is_err());
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
    assert_eq!(record["phase"], "recovery_failed");
    assert_eq!(record["backup"], json!(backup));
    assert_eq!(record["install"], json!(install));
    std::fs::write(backup.join("host.exe"), b"previous")?;
    recover_locked(&result)?;
    assert_eq!(std::fs::read(install.join("host.exe"))?, b"previous");
    std::fs::write(&result, b"broken record")?;
    assert!(recover_locked(&result).is_err());
    assert_eq!(std::fs::read(&result)?, b"broken record");
    Ok(())
}
#[test]
fn a_backup_that_cannot_be_restored_does_not_block_a_complete_reinstall() -> Result<()> {
    let root = tempfile::tempdir()?;
    let profile = root.path().join("config");
    let install = root.path().join("install");
    let backup = profile.join("updates/transaction-1-2/previous");
    std::fs::create_dir_all(&backup)?;
    std::fs::create_dir(&install)?;
    std::fs::write(install.join("host.exe"), b"half")?;
    // The backup lost a file, so every restore fails before changing any.
    std::fs::write(backup.join("backup.json"), r#"[["host.exe",true]]"#)?;
    let result = profile.join("update-result.json");
    write_record(
        &result,
        &json!({"version":"2.0.0-rc.22","phase":"installing","backup":backup,"install":install}),
    )?;
    for _ in 0..2 {
        assert!(recover_locked(&result).is_err());
    }
    // Setup goes on to install a complete package.
    recover(&profile)?;
    assert_eq!(std::fs::read(install.join("host.exe"))?, b"half");
    assert!(backup.join("backup.json").is_file());
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
    assert_eq!(record["phase"], "superseded");
    assert_eq!(record["previous_backup"], json!(backup));
    assert!(record["backup"].is_null());
    // Neither setup nor the service puts that backup back later.
    std::fs::write(backup.join("host.exe"), b"older")?;
    recover(&profile)?;
    assert_eq!(std::fs::read(install.join("host.exe"))?, b"half");
    // An unreadable record is replaced too.
    std::fs::write(&result, b"broken record")?;
    recover(&profile)?;
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
    assert_eq!(record["phase"], "superseded");
    Ok(())
}
#[test]
fn an_update_that_stops_early_records_why_unless_a_backup_is_pending() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    let error = anyhow::anyhow!("D:\\Games must be owned by Administrators")
        .context("Rubylight cannot be updated in D:\\Games\\Rubylight");
    let read =
        || -> Result<serde_json::Value> { Ok(serde_json::from_slice(&std::fs::read(&result)?)?) };
    let failed = json!({"version":env!("CARGO_PKG_VERSION"),"phase":"failed",
        "error":"Rubylight cannot be updated in D:\\Games\\Rubylight: D:\\Games must be owned by Administrators"});
    // No record yet, and the one the host writes before it starts setup.
    refuse(&result, &error)?;
    assert_eq!(read()?, failed);
    write_record(
        &result,
        &json!({"version":"v2.2.22","phase":"installing","started_at":1}),
    )?;
    refuse(&result, &error)?;
    assert_eq!(read()?, failed);
    // A record that names a backup still to be put back stays for the
    // rollback, and so does one that cannot be read.
    for phase in ["installing", "recovery_failed"] {
        let pending = json!({"version":"2.2.21","phase":phase,"error":null,
            "backup":root.path().join("previous"),"install":root.path().join("installed")});
        write_record(&result, &pending)?;
        assert!(refuse(&result, &error).is_err());
        assert_eq!(read()?, pending);
    }
    std::fs::write(&result, b"broken record")?;
    assert!(refuse(&result, &error).is_err());
    assert_eq!(std::fs::read(&result)?, b"broken record");
    Ok(())
}
/// Setup's window installs the version that an in-app update waits to
/// install: the update has nothing left to do, and nothing failed.
#[test]
fn an_update_that_waited_leaves_a_finished_install_alone() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    let hour = Duration::from_secs(3600);
    let started = std::time::SystemTime::now() - hour;
    let error = anyhow::anyhow!("Another Rubylight setup is running on this PC.");
    assert!(!installed_meanwhile(root.path(), started), "no record");
    let version = env!("CARGO_PKG_VERSION");
    for (record, done) in [
        // As the host writes it when it starts this setup.
        (
            json!({"version":version,"phase":"installing","started_at":1}),
            false,
        ),
        (
            json!({"version":version,"phase":"failed","error":"disk full"}),
            false,
        ),
        (
            json!({"version":version,"phase":"rolled_back","error":"disk full"}),
            false,
        ),
        (
            json!({"version":"0.0.1","phase":"installed","error":null}),
            false,
        ),
        (
            json!({"version":version,"phase":"installed","error":null}),
            true,
        ),
        // The service was disabled and stayed so.
        (
            json!({"version":version,"phase":"installed","error":null,"warning":DISABLED_WARNING}),
            true,
        ),
    ] {
        write_record(&result, &record)?;
        assert_eq!(installed_meanwhile(root.path(), started), done, "{record}");
        // Giving up the wait keeps what that setup wrote, and says why otherwise.
        assert_eq!(refuse(&result, &error).is_err(), done, "{record}");
        let left: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
        if done {
            assert_eq!(left, record);
        } else {
            assert_eq!(left["phase"], "failed");
        }
    }
    // Installed before this setup started: installing it again is on purpose.
    let later = std::time::SystemTime::now() + hour;
    assert!(!installed_meanwhile(root.path(), later));
    std::fs::write(&result, b"broken record")?;
    assert!(!installed_meanwhile(root.path(), started));
    Ok(())
}
/// `Butterpollo/config` under `root`, owned by Administrators whatever
/// owner this process's token gives the folders it creates (a user, not
/// Administrators, in some elevated shells).
fn trusted_profile(root: &Path) -> Result<PathBuf> {
    system::restrict(root, true)?;
    let profile = root.join("Butterpollo/config");
    std::fs::create_dir_all(&profile)?;
    system::restrict(profile.parent().unwrap(), true)?;
    system::restrict(&profile, true)?;
    Ok(profile)
}
#[test]
fn early_failures_are_recorded_where_no_other_setup_holds_the_record() -> Result<()> {
    // The profile must be owned by Administrators, as setup leaves it.
    if !system::elevated() {
        return Ok(());
    }
    let temp = tempfile::tempdir_in(system::program_data())?;
    let profile = trusted_profile(temp.path())?;
    let result = profile.join("update-result.json");
    let host = json!({"version":"v2.2.22","phase":"installing","started_at":1});
    write_record(&result, &host)?;
    let error = anyhow::anyhow!("Disconnect all streams");
    let phase = || -> Result<serde_json::Value> {
        Ok(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&result)?)?["phase"].clone())
    };
    {
        let _other = open_lock(&profile)?;
        record_refusal(&profile, None, &error);
        assert_eq!(phase()?, "installing");
    }
    // With update.lock this setup's own, or free.
    record_refusal(&profile, Some(open_lock(&profile)?), &error);
    assert_eq!(phase()?, "failed");
    write_record(&result, &host)?;
    record_refusal(&profile, None, &error);
    assert_eq!(phase()?, "failed");
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
    assert_eq!(written["error"], "Disconnect all streams");
    // Also in a profile somebody else owns (#331), but not through their link.
    write_record(&result, &host)?;
    let root = profile.parent().unwrap();
    let (code, output) = system::run(
        &system::system32("icacls.exe"),
        &[
            &root.display().to_string(),
            "/setowner",
            "*S-1-5-32-545",
            "/Q",
        ],
        Duration::from_secs(10),
    )?;
    assert_eq!(code, 0, "{output}");
    record_refusal(&profile, None, &error);
    assert_eq!(phase()?, "failed");
    write_record(&result, &host)?;
    let link = temp.path().join("link");
    system::junction(&link, root, "S-1-5-32-545")?;
    record_refusal(&link.join("config"), None, &error);
    assert_eq!(phase()?, "installing");
    std::fs::remove_dir(&link)?;
    Ok(())
}
#[test]
fn a_pc_without_an_encoding_gpu_is_recorded_as_a_failed_update() -> Result<()> {
    // The profile must be owned by Administrators, as setup leaves it.
    if !system::elevated() {
        return Ok(());
    }
    let temp = tempfile::tempdir_in(system::program_data())?;
    let profile = trusted_profile(temp.path())?;
    let refusal = crate::encoder_gpu::Refusal::NoGpu;
    let text = refusal.to_string();
    // What main does for `--update` on a PC the check refuses.
    record_refusal(&profile, None, &anyhow::Error::new(refusal));
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(profile.join("update-result.json"))?)?;
    assert_eq!(written["phase"], "failed");
    assert_eq!(written["error"], text);
    assert!(!text.is_empty());
    Ok(())
}
#[test]
fn a_complete_installation_replaces_the_record_of_a_failed_update() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    let failed = json!({"version":"2.2.22","phase":"failed","error":"Rubylight cannot be updated"});
    write_record(&result, &failed)?;
    {
        let _other = open_lock(root.path())?;
        record_installed(root.path(), &[]);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&result)?)?,
            failed
        );
    }
    record_installed(root.path(), &[]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&result)?)?,
        json!({"version":env!("CARGO_PKG_VERSION"),"phase":"installed","error":null})
    );
    Ok(())
}
#[test]
fn rollback_restores_removed_and_overwritten_files_and_removes_new_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let installed = root.path().join("installed");
    std::fs::create_dir(&installed)?;
    std::fs::write(installed.join("host.exe"), b"old executable")?;
    std::fs::write(installed.join("old.dll"), b"old dll")?;
    std::fs::write(installed.join("settings.conf"), b"user settings")?;
    let paths = ["host.exe", "old.dll", "new.dll"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let backup = Backup::create(&installed, &root.path().join("backup"), &paths)?;
    std::fs::write(installed.join("host.exe"), b"broken new executable")?;
    std::fs::remove_file(installed.join("old.dll"))?;
    std::fs::write(installed.join("new.dll"), b"new dll")?;
    backup.restore(&installed)?;
    assert_eq!(
        std::fs::read(installed.join("host.exe"))?,
        b"old executable"
    );
    assert_eq!(std::fs::read(installed.join("old.dll"))?, b"old dll");
    assert!(!installed.join("new.dll").exists());
    assert_eq!(
        std::fs::read(installed.join("settings.conf"))?,
        b"user settings"
    );
    Ok(())
}

#[test]
fn a_failed_installed_record_does_not_leave_a_rollback_behind() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("install");
    std::fs::create_dir(&install)?;
    let result = root.path().join("update-result.json");
    let installing = json!({"phase":"installing","backup":root.path().join("backup"),
                            "install":install});
    write_record(&result, &installing)?;
    // One failure is retried.
    let tries = std::cell::Cell::new(0);
    keep_installed_record(&result, || {
        tries.set(tries.get() + 1);
        if tries.get() == 1 {
            bail!("disk full");
        }
        write_result(&result, "installed", None)
    })?;
    assert_eq!(tries.get(), 2);
    // Two fail: the record that names the backup goes, and setup still fails.
    write_record(&result, &installing)?;
    let error = keep_installed_record(&result, || bail!("disk full")).unwrap_err();
    assert!(format!("{error:#}").contains("disk full"));
    assert!(!result.exists());
    assert_eq!(
        butterpollo_session::update_recovery::recover(root.path(), &install)?,
        None
    );
    Ok(())
}
#[test]
fn a_service_left_disabled_is_a_warning_on_the_installed_record() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    for (warning, expected) in [
        (Some(DISABLED_WARNING), json!(DISABLED_WARNING)),
        (None, serde_json::Value::Null),
    ] {
        finish_update(
            root.path(),
            &root.path().join("work"),
            &result,
            &[],
            &[],
            warning,
            &[],
        )?;
        let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&result)?)?;
        assert_eq!(record["phase"], "installed");
        assert!(record["error"].is_null());
        assert_eq!(record["warning"], expected);
    }
    Ok(())
}
const OLDER_DISPLAY: FailedDriver = FailedDriver {
    driver: Driver::Display,
    older_works: true,
};
const NO_GAMEPAD: FailedDriver = FailedDriver {
    driver: Driver::Gamepad,
    older_works: false,
};
/// The files are this version's, a driver is not: the record says so, until a repair or another
/// installation brings the driver along.
#[test]
fn the_record_names_the_drivers_that_were_not_updated_until_they_are() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    let version = env!("CARGO_PKG_VERSION");
    let finish = |failed: &[FailedDriver]| {
        finish_update(
            root.path(),
            &root.path().join("work"),
            &result,
            &[],
            &[],
            None,
            failed,
        )
    };
    let both = json!({"version":version,"display":"older","gamepad":"missing"});
    // What the driver step returns is what the update records.
    let failed = set_up_drivers(&result, root.path(), root.path(), &mut || {
        vec![OLDER_DISPLAY, NO_GAMEPAD]
    })?;
    finish(&failed)?;
    let record = read_result(&result);
    assert_eq!(record["phase"], "installed");
    assert_eq!(record[DRIVERS_FAILED], both);
    // One of them works again; the other is still named.
    drivers_settled(root.path(), &[Driver::Gamepad]);
    let record = read_result(&result);
    assert_eq!(
        record[DRIVERS_FAILED],
        json!({"version":version,"display":"older"})
    );
    assert_eq!(record["version"], version);
    drivers_settled(root.path(), &[Driver::Display]);
    assert!(read_result(&result)[DRIVERS_FAILED].is_null());
    // A repair that has nothing to correct leaves the record alone, also where there is none.
    let untouched = std::fs::read(&result)?;
    drivers_settled(root.path(), &Driver::ALL);
    assert_eq!(std::fs::read(&result)?, untouched);
    std::fs::remove_file(&result)?;
    drivers_settled(root.path(), &Driver::ALL);
    assert!(!result.exists());
    // The next update succeeds, and so does a complete installation.
    for complete in [false, true] {
        record_installed(root.path(), &[OLDER_DISPLAY, NO_GAMEPAD]);
        assert_eq!(read_result(&result)[DRIVERS_FAILED], both);
        if complete {
            record_installed(root.path(), &[]);
        } else {
            finish(&[])?;
        }
        assert!(read_result(&result)[DRIVERS_FAILED].is_null());
    }
    Ok(())
}
/// An update that is refused, fails or is rolled back sets no driver up, unless it got so far.
#[test]
fn a_failed_update_keeps_naming_the_drivers_an_earlier_one_left() -> Result<()> {
    let root = tempfile::tempdir()?;
    let result = root.path().join("update-result.json");
    let left = json!({"version":"7.0.0","display":"older","gamepad":"missing"});
    let earlier = json!({"version":"7.0.0","phase":"installed","drivers_failed":left});
    write_record(&result, &earlier)?;
    refuse(&result, &anyhow::anyhow!("Disconnect all streams"))?;
    let record = read_result(&result);
    assert_eq!(record["phase"], "failed");
    assert_eq!(record[DRIVERS_FAILED], left);
    // The driver step: the display driver fails again, the gamepad's works now. Then the host
    // does not start.
    write_record(&result, &started(root.path()))?;
    write_record(&result, &installing(root.path(), root.path()))?;
    assert_eq!(read_result(&result)[DRIVERS_FAILED], left);
    for (failed, still) in [
        (
            vec![OLDER_DISPLAY],
            json!({"version":"7.0.0","display":"older"}),
        ),
        (vec![], json!(null)),
    ] {
        let returned = set_up_drivers(&result, root.path(), root.path(), &mut || failed.clone())?;
        assert_eq!(returned, failed);
        let error = anyhow::anyhow!("The host did not start");
        let (_, record) = failed_record(read_result(&result), &error, &Ok(()), root.path());
        write_record(&result, &record)?;
        assert_eq!(record["phase"], "rolled_back");
        assert_eq!(read_result(&result)[DRIVERS_FAILED], still);
    }
    // Repaired for good: what comes next does not bring them back.
    refuse(&result, &anyhow::anyhow!("Disconnect all streams"))?;
    assert!(read_result(&result)[DRIVERS_FAILED].is_null());
    // A damaged record is written anew.
    std::fs::write(&result, b"[]")?;
    drivers_settled(root.path(), &Driver::ALL);
    write_record(&result, &started(root.path()))?;
    assert_eq!(read_result(&result)["phase"], "installing");
    Ok(())
}
/// Power loss while a package file was replaced leaves the new one half
/// written beside it. The rollback does not know its name; the next update
/// that succeeds clears it away.
#[test]
fn a_finished_update_clears_what_a_cut_off_one_left_half_written() -> Result<()> {
    let root = tempfile::tempdir()?;
    let install = root.path().join("installed");
    let entries = package(&install, env!("CARGO_PKG_VERSION"), "assets/web/new.js")?;
    let left = [
        install.join(".butterpollo-new-77-1700000000000000000"),
        install.join("assets/web/.butterpollo-old-77-1700000000000000001-0"),
    ];
    let kept = [
        install.join(".butterpollo-new-notes.txt"),
        install.join("mine/.butterpollo-new-77-1700000000000000000"),
    ];
    std::fs::create_dir(install.join("mine"))?;
    for path in left.iter().chain(&kept) {
        std::fs::write(path, b"half")?;
    }
    let work = root.path().join("work");
    let result = root.path().join("update-result.json");
    finish_update(&install, &work, &result, &[], &entries, None, &[])?;
    assert!(left.iter().all(|path| !path.exists()));
    assert!(kept.iter().all(|path| path.exists()));
    Ok(())
}
/// Failed updates keep their backup in the installation folder's
/// staging folder now, where the host's updater no longer prunes them.
#[test]
fn only_the_two_newest_failed_update_transactions_are_kept() -> Result<()> {
    let staging = tempfile::tempdir()?;
    let names = [
        "transaction-9876-1700000000000000300",
        "transaction-12-1700000000000000100",
        "transaction-555-1700000000000000400",
        "transaction-7-1700000000000000200",
        "package",
        "transaction-x-1",
    ];
    for name in names {
        std::fs::create_dir_all(staging.path().join(name).join("previous"))?;
    }
    prune_transactions(staging.path());
    let mut left: Vec<String> = std::fs::read_dir(staging.path())?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_>>()?;
    left.sort();
    assert_eq!(
        left,
        [
            "package",
            "transaction-555-1700000000000000400",
            "transaction-9876-1700000000000000300",
            "transaction-x-1",
        ]
    );
    Ok(())
}
#[test]
fn a_finished_transaction_takes_the_empty_staging_folder_with_it() -> Result<()> {
    let install = tempfile::tempdir()?;
    let staging = install::staging_root(install.path());
    let (kept, work) = (
        staging.join("transaction-1-1"),
        staging.join("transaction-1-2"),
    );
    std::fs::create_dir_all(kept.join("previous"))?;
    std::fs::create_dir_all(work.join("package"))?;
    remove_work(&work);
    assert!(!work.exists());
    assert!(kept.exists());
    std::fs::remove_dir_all(&kept)?;
    std::fs::create_dir_all(work.join("package"))?;
    remove_work(&work);
    assert!(!staging.exists());
    assert!(install.path().exists());
    Ok(())
}

#[test]
fn rollback_continues_past_a_blocked_file_and_still_restarts_the_host() -> Result<()> {
    let root = tempfile::tempdir()?;
    let installed = root.path().join("installed");
    std::fs::create_dir(&installed)?;
    std::fs::write(installed.join("a.exe"), b"old a")?;
    std::fs::write(installed.join("b.dll"), b"old b")?;
    let paths = ["a.exe", "b.dll"].into_iter().map(str::to_owned).collect();
    let backup = Backup::create(&installed, &root.path().join("backup"), &paths)?;
    std::fs::write(installed.join("a.exe"), b"new a")?;
    std::fs::write(installed.join("b.dll"), b"new b")?;
    // Simulate a file that cannot be replaced by replacing it with a non-empty directory.
    std::fs::remove_file(installed.join("a.exe"))?;
    std::fs::create_dir(installed.join("a.exe"))?;
    std::fs::write(installed.join("a.exe/lock"), b"x")?;

    let restarted = std::cell::Cell::new(false);
    let failure = attempt_install(
        &backup,
        &installed,
        || bail!("update startup failed"),
        || Ok(()),
        || {
            restarted.set(true);
            Ok(())
        },
    )
    .unwrap_err();
    assert!(
        restarted.get(),
        "host must be restarted even after partial restore failure"
    );
    assert!(failure.recovery.is_err());
    assert_eq!(std::fs::read(installed.join("b.dll"))?, b"old b");
    Ok(())
}

#[test]
fn open_lock_retries_brief_sharing_violations() -> Result<()> {
    let root = tempfile::tempdir()?;
    let held = open_lock_for(root.path(), Duration::ZERO)?;
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        drop(held);
    });
    let acquired = open_lock_for(root.path(), Duration::from_secs(2))?;
    drop(acquired);
    releaser.join().unwrap();
    Ok(())
}

/// Windows' list for the next restart is the PC's own, so the order is read from the source: what
/// an update could not delete yet goes on the list last, and nothing after that clears it.
#[test]
fn an_update_clears_old_deletions_before_the_files_and_never_its_own() {
    let update = include_str!("../update.rs").replace("\r\n", "\n");
    let install = include_str!("../install.rs").replace("\r\n", "\n");
    let main = include_str!("../main.rs").replace("\r\n", "\n");
    let body = |source: &str, from: &str| {
        let rest = source
            .split(from)
            .nth(1)
            .unwrap_or_else(|| panic!("{from}"));
        rest.split("\n}\n").next().unwrap().to_owned()
    };
    const PRUNE: &str = "system::prune_pending_renames(";

    let run = body(&update, "pub fn run(");
    let at = |needle: &str| run.find(needle).unwrap_or_else(|| panic!("{needle}"));
    assert!(at(PRUNE) < at("replace_package("));
    assert!(at("replace_package(") < at("finish_update("));
    assert_eq!(update.matches(PRUNE).count(), 1);
    assert!(body(&update, "fn finish_update(").contains("system::remove_file_later("));

    // Both ways into an update call this after it.
    assert!(!body(&install, "pub fn refresh_entries(").contains(PRUNE));
    assert!(!main.contains(PRUNE));
    let updating = install
        .split("if updating {")
        .nth(1)
        .and_then(|rest| rest.split("if let Target::Move(old) = &target").next())
        .unwrap();
    assert!(updating.contains("crate::update::run(") && !updating.contains(PRUNE));
}
