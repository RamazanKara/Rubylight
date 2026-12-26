//! In-place service updates. The verified package is staged before shutdown;
//! changed files are backed up and restored if copying or startup fails.
use crate::{
    detect,
    install::{self, Driver, FailedDriver},
    log::line,
    payload, system,
    ui::Progress,
};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

/// `before_start` runs once the new files are in place, while the service
/// is still stopped: the driver scripts stop a running service and start it
/// again, which would drop a client that just reconnected. It returns the
/// drivers it could not set up.
pub fn run(
    folder: &Path,
    start: bool,
    end_streams: bool,
    progress: &Progress,
    before_start: &mut dyn FnMut() -> Vec<FailedDriver>,
) -> Result<()> {
    let profile = install::profile();
    let result = profile.join("update-result.json");
    let service = detect::service();
    let mut lock = None;
    let Prepared {
        install,
        work,
        staged,
        backup,
        entries,
        previous,
        paths,
    } = match prepare(folder, &profile, end_streams, progress, &mut lock) {
        Ok(prepared) => prepared,
        Err(error) => {
            record_refusal(&profile, lock, &error);
            return Err(error);
        }
    };
    let _lock = lock;
    write_record(&result, &started(&install)).inspect_err(|_| remove_work(&work))?;
    progress.set("Stopping Rubylight…");
    stop_for_update(
        &result,
        || system::stop_service(service),
        || {
            if !system::wait_stopped(service, Duration::from_secs(120)) {
                line("the service is still stopping");
            }
            system::start_service(service)
        },
    )
    .inspect_err(|_| remove_work(&work))?;
    // Nothing has been overwritten if the backup fails.
    let saved = Backup::create(&install, &backup, &paths).and_then(|saved| {
        // From here files change. If this setup cannot finish, setup or
        // the service rolls back from this backup the next time it starts.
        write_record(&result, &installing(&backup, &install))?;
        Ok(saved)
    });
    let saved = match saved {
        Ok(saved) => saved,
        Err(error) => {
            let _ = system::start_service(service);
            // No record names this backup: nothing was replaced.
            remove_work(&work);
            write_result(&result, "failed", Some(&format!("{error:#}")))?;
            return Err(error);
        }
    };
    // Set when the service is disabled, so it was left stopped.
    let left_disabled = std::cell::Cell::new(false);
    let mut drivers_failed = Vec::new();
    let update = attempt_install(
        &saved,
        &install,
        || -> Result<()> {
            progress.set("Installing the update…");
            // Only before the new files: afterwards the list also names what this update could
            // not delete yet, and that has to stay on it.
            system::prune_pending_renames(&install);
            replace_package(&staged, &install, &entries)?;
            drivers_failed = set_up_drivers(&result, &backup, &install, before_start)?;
            progress.set("Checking that Rubylight starts…");
            if start {
                if system::start_service_unless_disabled(service)? {
                    install::wait_ready(install::probe(&profile), Some(env!("CARGO_PKG_VERSION")))?;
                    // The host made the console's certificate as it started.
                    install::trust_console_or_warn(&profile);
                } else {
                    left_disabled.set(true);
                }
            }
            // The new files are in place and the host started: listing the
            // installation in Apps failing afterwards must not roll the
            // finished update back, so it is only a note (the console
            // record has no notes channel, so the setup log carries it).
            if let Err(error) = install::register(&install, &entries) {
                line(format!(
                    "note: Rubylight could not be listed in Apps: {error:#}"
                ));
            }
            Ok(())
        },
        || {
            progress.set("Restoring the previous version…");
            system::stop_service(service)
        },
        || {
            install::share_settings(&profile);
            // A disabled service was never running; the files are restored.
            if system::start_service_unless_disabled(service)? {
                install::wait_ready(install::probe(&profile), None)?;
            }
            Ok(())
        },
    );
    match update {
        Ok(()) => finish_update(
            &install,
            &work,
            &result,
            &previous,
            &entries,
            left_disabled.get().then_some(DISABLED_WARNING),
            &drivers_failed,
        ),
        Err(InstallFailure {
            error,
            recovery: rollback,
        }) => {
            // Still the one from before the failure.
            let unfinished = std::fs::read(&result)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_else(|| installing(&backup, &install));
            let (message, record) = failed_record(unfinished, &error, &rollback, &backup);
            if let Err(record_error) = write_record(&result, &record) {
                line(format!(
                    "the update outcome could not be written: {record_error:#}"
                ));
                bail!("{message}. Recording the outcome also failed: {record_error:#}");
            }
            bail!("{message}")
        }
    }
}

/// The record once files change: from it setup or the service rolls back.
fn installing(backup: &Path, install: &Path) -> serde_json::Value {
    json!({"version":env!("CARGO_PKG_VERSION"),"phase":"installing","error":null,
            "backup":backup,"install":install})
}
/// In the record from when setup begins to replace the drivers. A rollback puts back
/// only the program's files. The service's own leaves this mark, and the host adds what
/// it means (`last_install` in rust/host/stream/src/updater/download.rs); setup's says
/// [`DRIVERS_MAY_BE_NEWER`] itself.
const DRIVERS_STARTED: &str = "drivers_started";
const DRIVERS_MAY_BE_NEWER: &str = "The virtual display and gamepad drivers may already be the newer ones; the next update sets them up again.";
/// Runs `drivers`, which replaces them, once the record says so; returns those that failed.
fn set_up_drivers(
    result: &Path,
    backup: &Path,
    install: &Path,
    drivers: &mut dyn FnMut() -> Vec<FailedDriver>,
) -> Result<Vec<FailedDriver>> {
    let mut record = installing(backup, install);
    record[DRIVERS_STARTED] = json!(true);
    write_record(result, &record)?;
    let failed = drivers();
    // Should this update still be rolled back, its drivers stay: what an earlier one could not
    // set up and this one could is not to be told any more.
    let settled: Vec<_> = Driver::ALL
        .into_iter()
        .filter(|driver| failed.iter().all(|failed| failed.driver != *driver))
        .collect();
    if let Err(error) = settle(result, &settled) {
        line(format!("the update record was not written: {error:#}"));
    }
    Ok(failed)
}
/// What a finished rollback of `record` says about the drivers, in place of its mark.
fn take_drivers_note(record: &mut serde_json::Value) -> String {
    let started = record
        .as_object_mut()
        .and_then(|record| record.remove(DRIVERS_STARTED));
    if started == Some(json!(true)) {
        format!(" {DRIVERS_MAY_BE_NEWER}")
    } else {
        String::new()
    }
}
/// What a failed update tells, and `record` with it.
fn failed_record(
    mut record: serde_json::Value,
    error: &anyhow::Error,
    rollback: &Result<()>,
    backup: &Path,
) -> (String, serde_json::Value) {
    let (phase, message) = match rollback {
        Ok(()) => {
            let drivers = take_drivers_note(&mut record);
            (
                "rolled_back",
                format!("Update failed; the previous version was restored.{drivers} {error:#}"),
            )
        }
        Err(rollback) => (
            "recovery_failed",
            format!(
                "Update failed: {error:#}. Recovery failed: {rollback:#}. Backup: {}",
                backup.display()
            ),
        ),
    };
    record["phase"] = json!(phase);
    record["error"] = json!(message);
    (message, record)
}

struct Prepared {
    install: PathBuf,
    work: PathBuf,
    staged: PathBuf,
    backup: PathBuf,
    entries: Vec<payload::Entry>,
    previous: Vec<payload::Entry>,
    paths: BTreeSet<String>,
}
/// Everything before the update changes a file or the service. update.lock
/// is held in `lock` from when it is taken.
fn prepare(
    folder: &Path,
    profile: &Path,
    end_streams: bool,
    progress: &Progress,
    lock: &mut Option<std::fs::File>,
) -> Result<Prepared> {
    let found = detect::scan();
    found.check_version()?;
    if let Some(current) = &found.service_install {
        install::reopen(current);
    }
    let install = std::fs::canonicalize(folder)?;
    let service =
        system::service_program(detect::service()).context("Rubylight service is not installed")?;
    check_service_folder(&service, &install)?;
    // Both are the installed service's: take back what others may change, and
    // refuse links, which would lead the update elsewhere.
    install::prepare_profile(profile, true)?;
    install::prepare_install(folder)?;
    install::refuse_closed(folder)?;
    // A reinstall may find the profile folder deleted; the lock lives in it.
    std::fs::create_dir_all(profile)?;
    // A non-shared handle rejects another updater until this transaction ends.
    *lock = Some(open_lock(profile).context("Another update is already running")?);
    // The new backup must hold one whole version, not what an interrupted
    // update left. Stop the service first if recovery is actually needed so
    // loaded binaries do not block `Backup::restore` from removing added files.
    install::ensure_idle(install::probe(profile), end_streams)?;
    let result_path = profile.join("update-result.json");
    if has_pending_recovery(&result_path) {
        progress.set("Stopping Rubylight…");
        system::stop_service(detect::service())?;
    }
    recover_or_supersede_for(&result_path, Some(&install))?;
    if let Err(error) = install::remove_legacy_staging(&system::program_data()) {
        line(format!("warning: {error:#}"));
    }
    // In the installation folder, which only administrators may change,
    // never in ProgramData (see install::staging_root).
    let staging = install::prepare_staging_root(folder)?;
    // No record names a backup still to be restored any more.
    prune_transactions(&staging);
    let work = staging.join(format!(
        "transaction-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&work)?;
    let staged = work.join("package");
    let backup = work.join("previous");
    let unpacked = (|| -> Result<_> {
        system::unless_linked(&work, system::restrict(&work, false))?;
        std::fs::create_dir(&staged)?;
        progress.set("Verifying the update…");
        payload::Payload::open()?
            .context("The update installer has no package")?
            .extract(&staged)?;
        let entries = payload::verify(&staged)?;
        install::unlinked_names(&install, &entries)?;
        let previous = payload::manifest(&install).context(
            "The installed package has no readable manifest; run the Rubylight installer to repair it",
        )?;
        Ok((entries, previous))
    })();
    let (entries, previous) = match unpacked {
        Ok(unpacked) => unpacked,
        Err(error) => {
            // Nothing is backed up yet: the staged files have no use.
            remove_work(&work);
            return Err(error);
        }
    };
    let paths = previous
        .iter()
        .chain(&entries)
        .map(|e| e.path.clone())
        .chain(["manifest.json".into(), "uninstall.exe".into()])
        .collect();
    if let Err(error) = install::ensure_idle(install::probe(profile), end_streams) {
        remove_work(&work);
        return Err(error);
    }
    Ok(Prepared {
        install,
        work,
        staged,
        backup,
        entries,
        previous,
        paths,
    })
}
const LOCK_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(150)
} else {
    Duration::from_secs(5)
};
const LOCK_POLL: Duration = Duration::from_millis(25);

fn open_lock(profile: &Path) -> std::io::Result<std::fs::File> {
    open_lock_for(profile, LOCK_WAIT)
}
fn open_lock_for(profile: &Path, wait: Duration) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let path = profile.join("update.lock");
    let deadline = std::time::Instant::now() + wait;
    loop {
        match std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(&path)
        {
            Ok(file) => return Ok(file),
            // ERROR_SHARING_VIOLATION: the host writing update-result.json or
            // the service checking recovery may hold update.lock momentarily.
            Err(error)
                if error.raw_os_error() == Some(32) && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(LOCK_POLL);
            }
            Err(error) => return Err(error),
        }
    }
}
/// The update stopped before it changed anything. The console shows the
/// update record, so it says why there; the host itself only learns that
/// setup exited. Never through a link of anyone but an administrator, never
/// while another setup holds update.lock (`lock` is this one's, if taken), and
/// never over a record that names a backup still to be put back or says that
/// this version is installed.
pub(crate) fn record_refusal(profile: &Path, lock: Option<std::fs::File>, error: &anyhow::Error) {
    use std::os::windows::fs::MetadataExt;
    let recorded = (|| -> Result<()> {
        let profile = &system::followed(profile)?;
        for name in ["update.lock", "update-result.json", "update-result.tmp"] {
            let entry = profile.join(name);
            match std::fs::symlink_metadata(&entry) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
                Ok(meta) => {
                    if meta.file_attributes() & 0x400 != 0 || !meta.is_file() {
                        bail!("{} is not a regular file", entry.display());
                    }
                }
            }
        }
        let _lock = match lock {
            Some(lock) => lock,
            None => open_lock(profile)?,
        };
        refuse(&profile.join("update-result.json"), error)
    })();
    if let Err(problem) = recorded {
        line(format!("the update record was left as it was: {problem:#}"));
    }
}
fn refuse(result: &Path, error: &anyhow::Error) -> Result<()> {
    let record: serde_json::Value = match std::fs::read(result) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("the update record is unreadable")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::Value::Null,
        Err(error) => return Err(error.into()),
    };
    if matches!(
        record["phase"].as_str(),
        Some("installing" | "recovery_failed")
    ) && record["backup"].is_string()
    {
        bail!("it names a backup that is still to be restored");
    }
    // The host writes "installing" when it starts setup, so another setup
    // finished this very version since: that did not fail.
    if says_installed(&record) {
        bail!("it says that {} is installed", env!("CARGO_PKG_VERSION"));
    }
    write_result(result, "failed", Some(&format!("{error:#}")))
}
/// Whether another setup installed this version since `started`, when this
/// setup started: an in-app update that waited for it has nothing left to do.
/// An older record is no reason to stop: the same version may be installed
/// again on purpose.
pub(crate) fn installed_meanwhile(profile: &Path, started: std::time::SystemTime) -> bool {
    let result = profile.join("update-result.json");
    let written = std::fs::metadata(&result).and_then(|file| file.modified());
    written.is_ok_and(|written| written >= started)
        && std::fs::read(&result)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .is_some_and(|record| says_installed(&record))
}
/// Whether an update record says that this setup's version is installed.
fn says_installed(record: &serde_json::Value) -> bool {
    record["phase"] == "installed" && record["version"] == env!("CARGO_PKG_VERSION")
}
/// After setup installed a complete package. The console shows the update
/// record, which may still say why an earlier update failed.
pub fn record_installed(profile: &Path, drivers_failed: &[FailedDriver]) {
    let result = profile.join("update-result.json");
    let recorded = open_lock(profile)
        .map_err(anyhow::Error::from)
        .and_then(|_lock| write_record(&result, &installed_record(drivers_failed)));
    if let Err(error) = recorded {
        line(format!("the update record was not written: {error:#}"));
    }
}

/// The record; null when there is none or it is damaged.
fn read_result(result: &Path) -> serde_json::Value {
    std::fs::read(result)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_default()
}
/// In the record: the drivers the installed `version` could not set up, each `"older"` when the
/// one before still works, else `"missing"`. The host's console tells it (`driver_warnings` in
/// rust/host/stream/src/updater/warnings.rs) until a repair or the next update succeeds; an
/// update that fails carries it along ([`write_record`]).
const DRIVERS_FAILED: &str = "drivers_failed";
fn installed_record(drivers_failed: &[FailedDriver]) -> serde_json::Value {
    let version = env!("CARGO_PKG_VERSION");
    let mut record = json!({"version":version,"phase":"installed","error":null});
    for failed in drivers_failed {
        record[DRIVERS_FAILED]["version"] = json!(version);
        record[DRIVERS_FAILED][failed.driver.key()] = json!(if failed.older_works {
            "older"
        } else {
            "missing"
        });
    }
    record
}
/// Takes `drivers` out of the record's [`DRIVERS_FAILED`]. The caller holds update.lock.
fn settle(result: &Path, drivers: &[Driver]) -> Result<()> {
    let mut record = read_result(result);
    let Some(failed) = record[DRIVERS_FAILED].as_object_mut() else {
        return Ok(());
    };
    let before = failed.len();
    failed.retain(|key, _| drivers.iter().all(|driver| driver.key() != key));
    if failed.len() == before {
        return Ok(());
    }
    if !Driver::ALL
        .iter()
        .any(|driver| failed.contains_key(driver.key()))
    {
        // Null, not gone: an unfinished record without the key would take it over again.
        record[DRIVERS_FAILED].take();
    }
    write_record(result, &record)
}
/// A repair set `drivers` up after all, or found them turned off by the user: the record stops
/// naming them.
pub(crate) fn drivers_settled(profile: &Path, drivers: &[Driver]) {
    let result = profile.join("update-result.json");
    if drivers.is_empty() || !read_result(&result)[DRIVERS_FAILED].is_object() {
        return;
    }
    let recorded = open_lock(profile)
        .map_err(anyhow::Error::from)
        .and_then(|_lock| settle(&result, drivers));
    if let Err(error) = recorded {
        line(format!("the update record was not written: {error:#}"));
    }
}

/// Puts the new version's files into `install`. In a folder that also holds other files they get
/// that folder's permissions, so they are locked down before anything starts from there.
fn replace_package(staged: &Path, install: &Path, entries: &[payload::Entry]) -> Result<()> {
    for entry in entries {
        install::replace_file(
            &payload::safe_join(staged, &entry.path)?,
            &payload::safe_join(install, &entry.path)?,
        )?;
    }
    install::replace_file(
        &staged.join("manifest.json"),
        &install.join("manifest.json"),
    )?;
    payload::write_stub(
        &install.join("uninstall.exe"),
        payload::packaged_stub(staged, entries)?.as_deref(),
    )?;
    install::lock_down(install)
}

/// Shown in the update record when the service was left disabled.
pub const DISABLED_WARNING: &str = "The Rubylight service is disabled, as it was before, so it was not started. Set its startup type to Manual or Automatic in Services, then start it.";
fn finish_update(
    install: &Path,
    work: &Path,
    result: &Path,
    previous: &[payload::Entry],
    entries: &[payload::Entry],
    warning: Option<&str>,
    drivers_failed: &[FailedDriver],
) -> Result<()> {
    let mut record = installed_record(drivers_failed);
    if let Some(warning) = warning {
        line(warning);
        record["warning"] = json!(warning);
    }
    keep_installed_record(result, || write_record(result, &record))?;
    for old in previous {
        if !entries
            .iter()
            .any(|e| e.path.eq_ignore_ascii_case(&old.path))
        {
            // A file still loaded (an old Vulkan layer in a running game)
            // goes at the next restart, as a full installation does.
            system::remove_file_later(&payload::safe_join(install, &old.path)?);
        }
    }
    // What an earlier update that was cut off left beside the files. One still
    // in use is already on Windows' list for the next restart.
    let folders = previous
        .iter()
        .chain(entries)
        .filter_map(|entry| {
            payload::safe_join(install, &entry.path)
                .ok()?
                .parent()
                .map(Path::to_path_buf)
        })
        .filter(|folder| folder != install)
        .collect();
    crate::uninstall::remove_half_replaced(install, &folders, &mut |path| {
        let _ = std::fs::remove_file(path);
    });
    remove_work(work);
    Ok(())
}
/// Delete an update's transaction folder, and the staging folder holding it
/// once nothing else is in it.
fn remove_work(work: &Path) {
    match std::fs::remove_dir_all(work) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => line(format!(
            "the update folder {} could not be removed: {error}",
            work.display()
        )),
    }
    if let Some(staging) = work.parent() {
        let _ = std::fs::remove_dir(staging);
    }
}
/// A failed update keeps its transaction folder, with the backup, in the
/// staging folder; all but the newest `KEPT_TRANSACTIONS` go, as the host's
/// updater did when they were in the profile. Only once no record names a
/// backup still to be restored. Other names are left alone.
fn prune_transactions(staging: &Path) {
    let Ok(entries) = std::fs::read_dir(staging) else {
        return;
    };
    let names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    for name in stale_transactions(&names) {
        let folder = staging.join(name);
        if let Err(error) = std::fs::remove_dir_all(&folder) {
            line(format!(
                "the earlier update folder {} could not be removed: {error}",
                folder.display()
            ));
        }
    }
}
const KEPT_TRANSACTIONS: usize = 2;
/// Transaction folders (transaction-<process id>-<nanoseconds>) older than
/// the newest `KEPT_TRANSACTIONS`.
fn stale_transactions(names: &[String]) -> Vec<&str> {
    let mut dated: Vec<(u128, &str)> = names
        .iter()
        .filter_map(|name| {
            let (process, time) = name.strip_prefix("transaction-")?.split_once('-')?;
            process.parse::<u32>().ok()?;
            Some((time.parse().ok()?, name.as_str()))
        })
        .collect();
    dated.sort_unstable_by(|a, b| b.cmp(a));
    dated
        .into_iter()
        .skip(KEPT_TRANSACTIONS)
        .map(|(_, name)| name)
        .collect()
}
/// The update works, so the record must stop saying "installing" with a
/// backup: the service would restore the previous version over it at its
/// next start. When the write fails twice (a full disk, a scanner holding
/// the file) the record goes, and setup still reports the error.
fn keep_installed_record(result: &Path, write: impl Fn() -> Result<()>) -> Result<()> {
    let Err(error) = write().or_else(|_| write()) else {
        return Ok(());
    };
    match std::fs::remove_file(result) {
        Ok(()) => Err(error.context(
            "The update is installed, but its record could not be written, so it was removed",
        )),
        Err(removal) if removal.kind() == std::io::ErrorKind::NotFound => Err(error),
        Err(removal) => Err(error.context(format!(
            "The update is installed, but its record could not be written or removed ({removal}); \
             the service may restore the previous version at its next start"
        ))),
    }
}

fn check_service_folder(service: &Path, install: &Path) -> Result<()> {
    // The executable itself can be missing after an interrupted replacement.
    if !service
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("butterpollo-service.exe"))
        || std::fs::canonicalize(service.parent().context("service program has no folder")?)?
            != install
    {
        bail!("The update folder does not belong to the installed Rubylight service");
    }
    Ok(())
}

/// Whether `result` records an interrupted update that still needs rollback.
fn has_pending_recovery(result: &Path) -> bool {
    let Ok(bytes) = std::fs::read(result) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    matches!(
        record["phase"].as_str(),
        Some("installing" | "recovery_failed")
    ) && record["backup"].as_str().is_some()
        && record["install"].as_str().is_some()
}

/// Supersede any interrupted-update recovery record without touching the old
/// installation or backup folder — used when `move_install` relocates
/// Rubylight out of a folder with a link in it.
pub fn supersede_pending(profile: &Path) -> Result<()> {
    let result = profile.join("update-result.json");
    if !has_pending_recovery(&result) {
        return Ok(());
    }
    let _lock = open_lock(profile)
        .context("Cannot update the recovery record; another setup may still be running")?;
    if !has_pending_recovery(&result) {
        return Ok(());
    }
    let record: serde_json::Value = std::fs::read(&result)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let kept = record["backup"]
        .as_str()
        .map_or_else(String::new, |backup| {
            format!(" Its backup is kept in {backup}.")
        });
    write_record(
        &result,
        &json!({"version":record["version"],"phase":"superseded","previous_backup":record["backup"],
                "error":format!("An earlier update was not rolled back into the previous folder. Setup {} installs its complete package in the new location.{kept}", env!("CARGO_PKG_VERSION"))}),
    )
}

/// Roll back an update that power loss or a crash interrupted, unless a
/// setup is running (it holds update.lock). See recover_locked.
#[cfg(test)]
pub fn recover(profile: &Path) -> Result<()> {
    let result = profile.join("update-result.json");
    if !result.is_file() {
        return Ok(());
    }
    let _lock = open_lock(profile)
        .context("Cannot recover the previous update; another setup may still be running")?;
    recover_or_supersede_for(&result, None)
}
/// Roll back an interrupted update only when its recovery record points to
/// `expected_install` and no link leads out of the install or backup folder;
/// otherwise supersede the record, so that the complete installation that
/// follows doesn't write somewhere else.
pub fn recover_for(profile: &Path, expected_install: &Path) -> Result<()> {
    let result = profile.join("update-result.json");
    if !result.is_file() {
        return Ok(());
    }
    let _lock = open_lock(profile)
        .context("Cannot recover the previous update; another setup may still be running")?;
    recover_or_supersede_for(&result, Some(expected_install))
}
/// Setup installs a complete package next, so an update that cannot be
/// rolled back must not block it: that would leave a mix of two versions
/// that neither setup nor the in-app updater could ever replace. The record
/// stops naming a backup to restore, so the service never puts the old
/// backup over the new files; the backup folder itself is kept.
fn recover_or_supersede_for(result: &Path, expected_install: Option<&Path>) -> Result<()> {
    let Err(error) = recover_locked_for(result, expected_install) else {
        return Ok(());
    };
    line(format!(
        "warning: the earlier update could not be rolled back; installing the complete package over it: {error:#}"
    ));
    let record: serde_json::Value = std::fs::read(result)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let kept = record["backup"]
        .as_str()
        .map_or_else(String::new, |backup| {
            format!(" Its backup is kept in {backup}.")
        });
    write_record(
        result,
        &json!({"version":record["version"],"phase":"superseded","previous_backup":record["backup"],
                "error":format!("An earlier update could not be rolled back ({error:#}). Setup {} replaces the installed files with its complete package.{kept}", env!("CARGO_PKG_VERSION"))}),
    )
}
#[cfg(test)]
fn recover_locked(result: &Path) -> Result<()> {
    recover_locked_for(result, None)
}
/// With update.lock held: if the last update still says "installing" after
/// its backup was made, its setup never finished, so the files the backup
/// holds are put back. The service does the same when it starts
/// (butterpollo_session::update_recovery); keep the two in step. The service
/// also records an update that stopped before its backup ([`started`]) as
/// failed; setup leaves that record, since it writes its own next.
fn recover_locked_for(result: &Path, expected_install: Option<&Path>) -> Result<()> {
    let bytes = match std::fs::read(result) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut record: serde_json::Value = serde_json::from_slice(&bytes).context(
        "The update recovery record cannot be read; keep the update's backup for recovery",
    )?;
    let (Some("installing" | "recovery_failed"), Some(backup), Some(install)) = (
        record["phase"].as_str(),
        record["backup"].as_str(),
        record["install"].as_str(),
    ) else {
        return Ok(());
    };
    let backup_path = Path::new(backup);
    let install_path = Path::new(install);
    // Never read a backup from or write into a path containing reparse points
    // (either at an ancestor or inside the target tree).
    let validated = (|| -> Result<()> {
        system::no_reparse_ancestors(backup_path).context("update backup ancestor is untrusted")?;
        system::no_reparse_ancestors(install_path)
            .context("update install ancestor is untrusted")?;
        system::no_reparse_points(backup_path).context("update backup path is untrusted")?;
        system::no_reparse_points(install_path).context("update install path is untrusted")?;
        if let Some(expected) = expected_install {
            let expected_canon = std::fs::canonicalize(expected)?;
            let install_canon = std::fs::canonicalize(install_path)?;
            if !install_canon
                .as_os_str()
                .eq_ignore_ascii_case(expected_canon.as_os_str())
            {
                bail!(
                    "recovery record names {}, which does not match {}",
                    install_path.display(),
                    expected.display()
                );
            }
            let staging_canon = std::fs::canonicalize(install::staging_root(expected))?;
            let backup_canon = std::fs::canonicalize(backup_path)?;
            let mut backup_parts = backup_canon.components();
            let inside_staging = staging_canon.components().all(|part| {
                backup_parts
                    .next()
                    .is_some_and(|b| b.as_os_str().eq_ignore_ascii_case(part.as_os_str()))
            });
            if !inside_staging {
                bail!(
                    "recovery backup {} is outside {}",
                    backup_path.display(),
                    staging_canon.display()
                );
            }
            // The backup is in it.
            install::lock_down(install_path)?;
        }
        Ok(())
    })();
    line(format!(
        "the update to {} did not finish; restoring {install} from {backup}",
        record["version"]
    ));
    let restored = validated
        .and_then(|()| Backup::load(backup_path))
        .and_then(|saved| saved.restore(install_path));
    let (phase, message) = match &restored {
        Ok(()) => (
            "rolled_back",
            format!(
                "The update did not finish; the previous version was restored.{}",
                take_drivers_note(&mut record)
            ),
        ),
        Err(error) => (
            "recovery_failed",
            format!(
                "The update did not finish, and restoring the previous version failed: {error:#}. Backup: {backup}"
            ),
        ),
    };
    record["phase"] = json!(phase);
    record["error"] = json!(message);
    write_record(result, &record)?;
    restored
}
/// Stop the service before any file changes. If it does not stop in time,
/// the update fails before changing anything, and the service is started
/// again once it has stopped, so the host is not left stopped.
fn stop_for_update(
    result: &Path,
    stop: impl FnOnce() -> Result<()>,
    start_again: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let Err(error) = stop() else {
        return Ok(());
    };
    if let Err(start) = start_again() {
        line(format!("the service could not be started again: {start:#}"));
    }
    write_result(result, "failed", Some(&format!("{error:#}")))?;
    Err(error)
}

#[derive(Debug)]
struct InstallFailure {
    error: anyhow::Error,
    recovery: Result<()>,
}

/// The same recovery path is exercised with isolated files and a stand-in
/// service lifecycle in tests; it never overwrites files if stopping fails.
fn attempt_install(
    saved: &Backup,
    install: &Path,
    apply: impl FnOnce() -> Result<()>,
    stop: impl FnOnce() -> Result<()>,
    restart: impl FnOnce() -> Result<()>,
) -> std::result::Result<(), InstallFailure> {
    if let Err(error) = apply() {
        let recovery = (|| {
            stop()?;
            let restore = saved.restore(install);
            // The files put back got the folder's permissions, as the new ones did.
            if let Err(error) = install::lock_down(install) {
                line(format!("note: {error:#}"));
            }
            let started = restart();
            match (restore, started) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(restore), Ok(())) => Err(restore),
                (Ok(()), Err(started)) => Err(started),
                (Err(restore), Err(started)) => {
                    bail!("{restore:#}; restarting the host also failed: {started:#}")
                }
            }
        })();
        Err(InstallFailure { error, recovery })
    } else {
        Ok(())
    }
}

/// The record from when update.lock is held until the backup is made: no file
/// has changed yet. It names the installation, so that the service, finding
/// it after setup stopped there (power loss, a crash), records this update of
/// that installation as failed (butterpollo_session::update_recovery).
fn started(install: &Path) -> serde_json::Value {
    json!({"version":env!("CARGO_PKG_VERSION"),"phase":"installing","error":null,"install":install})
}
fn write_result(path: &Path, phase: &str, error: Option<&str>) -> Result<()> {
    write_record(
        path,
        &json!({"version":env!("CARGO_PKG_VERSION"),"phase":phase,"error":error}),
    )
}
/// Writes `value` whole or not at all. Until an update is installed, the drivers the version
/// before it could not set up are still not set up, so its record keeps naming them.
fn write_record(path: &Path, value: &serde_json::Value) -> Result<()> {
    let mut value = value.clone();
    if value["phase"] != "installed" && value.get(DRIVERS_FAILED).is_none() {
        let failed = read_result(path)[DRIVERS_FAILED].take();
        if failed.is_object() {
            value[DRIVERS_FAILED] = failed;
        }
    }
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temporary)?;
    std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&value)?)?;
    // A record that names a backup must survive a power loss.
    file.sync_all()?;
    drop(file);
    // The console may read this file during startup. Replace it atomically.
    crate::update_files::publish(&temporary, path)?;
    Ok(())
}

struct Backup {
    directory: PathBuf,
    files: Vec<(String, bool)>,
}
impl Backup {
    fn create(install: &Path, directory: &Path, paths: &BTreeSet<String>) -> Result<Self> {
        // On disk before any file is replaced, so that a power loss cannot
        // leave a rollback with a backup that was never written.
        let flush = |path: &Path| -> Result<()> {
            Ok(std::fs::OpenOptions::new()
                .write(true)
                .open(path)?
                .sync_all()?)
        };
        let mut files = Vec::new();
        for name in paths {
            let source = payload::safe_join(install, name)?;
            let target = payload::safe_join(directory, name)?;
            if source.exists() {
                std::fs::create_dir_all(target.parent().context("backup path has no parent")?)?;
                std::fs::copy(source, &target)?;
                flush(&target)?;
                files.push((name.clone(), true));
            } else {
                files.push((name.clone(), false));
            }
        }
        std::fs::write(directory.join("backup.json"), serde_json::to_vec(&files)?)?;
        flush(&directory.join("backup.json"))?;
        Ok(Self {
            directory: directory.to_path_buf(),
            files,
        })
    }
    fn load(directory: &Path) -> Result<Self> {
        let files: Vec<(String, bool)> =
            serde_json::from_slice(&std::fs::read(directory.join("backup.json"))?)
                .context("reading the update backup")?;
        // Every saved file is checked before any is put back.
        for (name, existed) in &files {
            let path = payload::safe_join(directory, name)?;
            if *existed && !path.is_file() {
                bail!("the update backup lacks {name}");
            }
        }
        Ok(Self {
            directory: directory.to_path_buf(),
            files,
        })
    }
    fn restore(&self, install: &Path) -> Result<()> {
        let mut errors = Vec::new();
        for (name, existed) in &self.files {
            let outcome = (|| -> Result<()> {
                let target = payload::safe_join(install, name)?;
                if *existed {
                    install::replace_file(&payload::safe_join(&self.directory, name)?, &target)?;
                } else if target.exists() {
                    std::fs::remove_file(target)?;
                }
                Ok(())
            })();
            if let Err(error) = outcome {
                errors.push(format!("{name}: {error:#}"));
            }
        }
        if !errors.is_empty() {
            bail!("some files could not be restored: {}", errors.join("; "));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
