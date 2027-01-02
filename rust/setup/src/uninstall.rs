//! Removing Rubylight. Settings and drivers (Rubylight's own display and
//! gamepad drivers included) stay unless `--factory-reset` /
//! `--remove-drivers` asks otherwise.
mod files;

use files::{
    LAYERS, profile_note, remove_leftover_folders, remove_package_with, remove_profile,
    steam_account_note, untrusted_siblings,
};
pub(crate) use files::{
    remove_earlier_folder, remove_half_replaced, remove_layers, remove_stale_layers,
};

use crate::{
    detect::{self, UNINSTALL},
    host_service,
    install::{
        FIREWALL_RULE, LEGACY_FIREWALL_RULE, OWN_PROCESSES, legacy_start_menu_link,
        password_reset_link, profile, start_menu_link,
    },
    log::line,
    payload, system,
    ui::Progress,
};
use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use windows::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY};

pub struct Options {
    pub factory_reset: bool,
    pub remove_drivers: bool,
}
/// A removal that went through.
pub struct Removed {
    /// Problems the user must see.
    pub notes: Vec<String>,
    /// Windows must restart to finish removing the drivers (a driver
    /// script exited 3010 or reported `RESTART_REQUIRED`).
    pub restart: bool,
    /// This program, if it runs from the removed folder.
    pub itself: Option<Itself>,
}
/// The installation to remove: the one the service runs from first (as
/// [`detect::Found::current`] resolves it), else the registered one, else
/// the folder this program runs from when it holds a Rubylight package.
/// Never a guess: run from Downloads on a PC without Rubylight, this is None.
pub fn install_location() -> Option<PathBuf> {
    let found = detect::scan();
    found
        .service_install
        .or_else(|| found.butterpollo.as_ref().and_then(|p| p.location.clone()))
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
                .filter(|folder| is_package(folder) && payload::verify(folder).is_ok())
        })
        .map(|folder| crate::install::install_path(&folder).unwrap_or(folder))
}

/// Whether `folder` holds an installed Rubylight package.
fn is_package(folder: &Path) -> bool {
    payload::manifest(folder).is_ok_and(|entries| {
        entries
            .iter()
            .any(|entry| entry.path.eq_ignore_ascii_case("butterpollo.exe"))
    })
}
/// Why --remove-drivers leaves these drivers in a side-by-side installation.
const SHARED_DRIVERS_KEPT: &str = "The earlier virtual gamepad driver and libvirtualdisplay stay installed, as another host on this PC may use them. Rubylight's own display and virtual gamepad drivers were removed.";
/// Whether to stop and whether to delete the service named Rubylight's, whose
/// program this is: another host may hold the name, and then it is left alone.
/// Ours is deleted wherever it runs from: resolved through the Apps entry
/// alone, a service left registered to another folder would survive as a
/// zombie pointing at a deleted folder and block the next installation.
fn service_steps(program: Option<&Path>, _install: &Path) -> (bool, bool) {
    let ours = program.is_some_and(detect::our_service);
    (ours, ours)
}
/// Whether `path` is in `folder`, as Windows compares names: the service and
/// the Apps entry may spell the same folder in different case, and a service
/// that is ours but left registered keeps the next installation from starting.
fn inside(path: &Path, folder: &Path) -> bool {
    let name = |part: std::path::Component| part.as_os_str().to_string_lossy().to_lowercase();
    let mut path = path.components();
    folder
        .components()
        .all(|part| path.next().is_some_and(|own| name(own) == name(part)))
}
fn inside_canonical(path: &Path, folder: &Path) -> bool {
    if let (Ok(path), Ok(folder)) = (path.canonicalize(), folder.canonicalize()) {
        return inside(&path, &folder);
    }
    inside(path, folder)
}
/// How often Windows draws remote sessions, as the host sets it for the seconds in which it opens
/// a hidden one (`butterpollo_session::workstation::session_rate`): the note, the key, the value's
/// name and the host's numbers.
const SESSION_RATE: (&str, &str, &str, [u32; 2]) = (
    "session-rate-recovery.json",
    "SYSTEM\\CurrentControlSet\\Control\\Terminal Server\\WinStations",
    "DWMFRAMEINTERVAL",
    [17, 8],
);
/// A host that ended in those seconds puts the value back when it starts again, and now it won't.
/// Without the host's note, or with another number, the value is somebody else's.
fn put_back_session_rate(root: HKEY, key: &str, profile: &Path) {
    let (note, _, name, ours) = SESSION_RATE;
    let note = profile.join(note);
    if note.is_file() {
        // A pre-8.1.5 note can only stand for 17 ms. Only an interrupted
        // change from 17 to 8 can leave either number behind.
        let Ok(record) = std::fs::read(&note) else {
            return;
        };
        let expected = match record.as_slice() {
            b"{\"before\":null}\n" => &ours[..1],
            b"{\"before\":null,\"interval_ms\":8}\n" => &ours[1..],
            b"{\"before\":null,\"interval_ms\":8,\"previous_ms\":17}\n" => &ours[..],
            _ => &[],
        };
        if system::registry_dword(root, key, name, KEY_WOW64_64KEY)
            .is_some_and(|number| expected.contains(&number))
        {
            system::delete_value(root, key, name, KEY_WOW64_64KEY);
        }
        // Without the note nobody would know our value again after a power cut.
        system::save_key(root, key, KEY_WOW64_64KEY);
        let _ = std::fs::remove_file(note);
    }
}
/// What Work changed in Windows, as the host noted it
/// (`butterpollo_session::workstation::windows_changes`).
const WINDOWS_CHANGES: &str = "work-windows-changes.json";
const WORK_RECOVERY: &str = "workstation-recovery-v2.json";

/// Inspect from the root down. Never probe through a junction, even for absence.
fn recovery_note(profile: &Path, name: &str) -> Result<Option<PathBuf>> {
    for folder in profile.ancestors().collect::<Vec<_>>().into_iter().rev() {
        system::real_folder(folder)?;
    }
    let note = profile.join(name);
    let metadata = match std::fs::symlink_metadata(&note) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    system::real_folder(&note)?;
    anyhow::ensure!(metadata.is_file(), "invalid recovery file");
    Ok(Some(note))
}

/// A desktop can outlive its helper even when all Windows settings predate
/// Work. The journal is grounds for a warning only, never for a sign-out.
fn check_work_closed(profile: &Path) -> Result<()> {
    use std::{io::Read, os::windows::fs::OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    let Some(path) = recovery_note(profile, WORK_RECOVERY)? else {
        return Ok(());
    };
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    // An empty journal fits in a few dozen bytes. Never read or log a large record.
    let mut bytes = vec![];
    file.take(1025).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= 1024);
    let record: serde_json::Value = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(record == serde_json::json!({"version": 2, "pending": []}));
    Ok(())
}

/// Lets the host, which knows each of these settings, put them back while it is still there. `run`
/// starts it with the arguments. Without the host's note there is nothing to do.
fn put_windows_back(
    profile: &Path,
    run: impl FnOnce(&[&str]) -> Result<(i32, String)>,
) -> Option<String> {
    let restore = || -> Result<(i32, String)> {
        if recovery_note(profile, WINDOWS_CHANGES)?.is_none() {
            return Ok((0, String::new()));
        }
        run(&[
            "--put-windows-back",
            "--config-dir",
            &profile.display().to_string(),
        ])
    };
    let reason = match restore() {
        Ok((0, output)) => {
            return output
                .lines()
                .find_map(|line| line.strip_prefix("NOTICE: ").map(str::to_owned));
        }
        Ok((code, output)) => output
            .lines()
            .find_map(|line| Some(line.split_once("LEFT: ")?.1.trim().to_owned()))
            .unwrap_or_else(|| format!("the task exited with code {code}")),
        Err(error) => format!("{error:#}"),
    };
    line(format!(
        "warning: putting Windows back as it was before the second desktop: {reason}"
    ));
    Some(format!(
        "Not everything that Rubylight changed in Windows for the second desktop could be put back: {}. Check Clipboard and Remote Desktop in Windows Settings. If child sessions are listed, ask your Windows administrator to review them.",
        reason.trim_end_matches('.')
    ))
}

/// File beside `audio-recovery.json` recording a `ROOT\SteamStreamingSpeakers`
/// devnode created by Rubylight (`audio_route::steam_driver::CREATED_SPEAKERS_FILE`).
const CREATED_STEAM_SPEAKERS: &str = "steam-speakers-created.json";

/// No watcher will remain after removal. Even a failed last attempt
/// must not leave a stale choice for a future installation.
fn consume_audio_note(
    profile: &Path,
    name: &str,
    check: impl Fn(&Path, &Path) -> Result<()>,
    restore: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let Some(file) = recovery_note(profile, name)? else {
        return Ok(());
    };
    check(profile, &file)?;
    let result = restore(profile);
    // Recovery can rewrite the journal. Only delete a still trusted file,
    // even if the task failed or timed out.
    check(profile, &file)?;
    std::fs::remove_file(file).with_context(|| format!("removing {name}"))?;
    result
}

#[cfg(test)]
fn put_back_audio(
    profile: &Path,
    check: impl Fn(&Path, &Path) -> Result<()>,
    restore: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    consume_audio_note(profile, "audio-recovery.json", check, restore)
}

// Restore Windows defaults before returning an app to Default, then remove
// any Steam Streaming Speakers devnode Rubylight created, while the host
// binary and recovery notes are still available.
fn restore_audio(
    profile: &Path,
    check_speakers: impl Fn(&Path, &Path) -> Result<()>,
    speakers: impl FnOnce(&Path) -> Result<()>,
    apps: impl FnOnce(&Path) -> Result<bool>,
    steam_speakers: impl FnOnce(&Path) -> Result<()>,
) -> Vec<String> {
    let mut notes = Vec::new();
    let speaker_result =
        consume_audio_note(profile, "audio-recovery.json", &check_speakers, speakers);
    let app_result = apps(profile);
    let device_result = consume_audio_note(
        profile,
        CREATED_STEAM_SPEAKERS,
        &check_speakers,
        steam_speakers,
    );
    if let Some(error) = speaker_result
        .as_ref()
        .err()
        .or_else(|| app_result.as_ref().err())
        .or_else(|| device_result.as_ref().err())
    {
        line(format!("warning: audio recovery during removal: {error:#}"));
    }
    if speaker_result.is_err() || device_result.is_err() {
        notes.push("Rubylight could not finish restoring sound. Check your output in Windows Sound settings.".into());
    }
    notes.extend(audio_reset_note(|| app_result));
    notes
}

/// Remove Rubylight; the notes are problems the user must see, though the
/// removal itself went through.
pub fn uninstall(options: &Options, progress: &Progress) -> Result<Removed> {
    let Some(install) = install_location() else {
        bail!("Rubylight is not installed on this PC");
    };
    line(format!("uninstalling from {}", install.display()));
    progress.set("Stopping Rubylight…");
    let side_by_side = detect::side_by_side();
    let service = detect::service();
    let (stop, delete) = service_steps(system::service_program(service).as_deref(), &install);
    if stop {
        // A service that would not stop must not be deleted under or task-killed around:
        // SCM failure actions would restart it over the removal. Bail out with everything
        // still installed instead of leaving a marked-for-delete zombie service.
        system::stop_service(service)
            .with_context(|| format!("stopping the {service} service before uninstall"))?;
    }
    system::kill(&OWN_PROCESSES);
    // Only the installed host may load the audio backend. Run in setup's
    // session after shutdown and before removing any files or drivers.
    let check_audio = |dir: &Path, file: &Path| {
        system::trusted_dir_only(dir)?;
        system::trusted_tree(file, &[])
    };
    let mut notes = restore_audio(
        &profile(),
        check_audio,
        |dir| system::run_audio_recovery(&install, dir, "speakers"),
        |dir| {
            if let Some(file) = recovery_note(dir, "audio-app-recovery.json")? {
                check_audio(dir, &file)?;
                system::run_audio_recovery(&install, dir, "apps")?;
            }
            Ok(false)
        },
        |dir| system::run_audio_recovery(&install, dir, "steam-speakers"),
    );
    if delete {
        system::delete_service(service)?;
    }
    put_back_session_rate(HKEY_LOCAL_MACHINE, SESSION_RATE.1, &profile());
    system::firewall_remove(FIREWALL_RULE);
    system::firewall_remove(LEGACY_FIREWALL_RULE);
    crate::install::untrust_console();
    remove_layers(&install);
    // Other programs' Vulkan layers are listed there too: only empty keys go.
    system::delete_empty_keys(HKEY_LOCAL_MACHINE, LAYERS, "SOFTWARE\\Khronos");
    remove_earlier_folder(&install);
    let powershell = format!(
        "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())
    );
    let mut restart_needed = false;
    // Take the folder back from anyone else, and refuse links, before running
    // any driver uninstall script from `install` as NT AUTHORITY\SYSTEM.
    let own_folder = || match crate::install::unrepairable(&install) {
        Some(error) => Err(error),
        None => crate::install::lock_down(&install),
    };
    if check_work_closed(&profile()).is_err() {
        let note = "Rubylight could not confirm that the second desktop closed. Check Task Manager > Users for a disconnected session. Save your work before signing it out.";
        line(format!("warning: {note}"));
        notes.push(note.to_owned());
    }
    notes.extend(put_windows_back(&profile(), |args| {
        system::trusted_dir_only(&profile())?;
        system::trusted_tree(&profile().join(WINDOWS_CHANGES), &[])?;
        own_folder()?;
        let host = install.join("butterpollo.exe").display().to_string();
        system::run_as_system(&install, &host, args, Duration::from_secs(60))
    }));
    let drivers_trusted = if options.remove_drivers {
        match own_folder().and_then(|()| crate::install::verify_drivers_tree(&install)) {
            Ok(()) => true,
            Err(error) => {
                line(format!(
                    "warning: skipping the driver uninstall scripts in {}: {error:#}",
                    install.display()
                ));
                notes.push(format!(
                    "Driver uninstall scripts in {} were not run: {error:#}. Remove any virtual drivers manually if needed.",
                    install.display()
                ));
                false
            }
        }
    } else {
        false
    };
    // A normal uninstall keeps every driver, Rubylight's own included (as
    // the dialog and the docs promise); `--remove-drivers` removes them.
    // Their certificates are trusted by the driver scripts' own uninstall.
    if !options.remove_drivers {
        line(
            "note: the virtual display and gamepad drivers stay installed; run uninstall with --remove-drivers to remove them",
        );
    }
    if options.remove_drivers && drivers_trusted {
        for (script_rel, progress_label, name, device_id) in [
            (
                crate::install::RUBYLIGHT_DISPLAY_SCRIPT,
                "Removing the Rubylight display driver…",
                "Rubylight display",
                "Root\\RubylightVDisplay",
            ),
            (
                crate::install::RUBYLIGHT_GAMEPAD_SCRIPT,
                "Removing the Rubylight virtual gamepad driver…",
                "Rubylight virtual gamepad",
                "Root\\RubylightVirtualGamepad",
            ),
        ] {
            let script = install.join(script_rel);
            if script.is_file() {
                progress.set(progress_label);
                let path = script.display().to_string();
                let arguments = [
                    "-NoLogo",
                    "-NonInteractive",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    path.as_str(),
                    "-Uninstall",
                    "-InstallerBestEffort",
                ];
                let result = system::run_as_system(
                    &install,
                    &powershell,
                    &arguments,
                    Duration::from_secs(600),
                );
                let fallback =
                    format!("Its device ({device_id}) or driver package may still be installed");
                let (note, restart) = removal_outcome(name, &fallback, result);
                restart_needed |= restart;
                notes.extend(note);
            }
        }
    }
    if options.remove_drivers && side_by_side {
        line(format!("note: {SHARED_DRIVERS_KEPT}"));
    } else if options.remove_drivers {
        progress.set("Removing the virtual drivers…");
        if drivers_trusted {
            for (script, name, args) in [
                (
                    "drivers\\gamepad\\cleanup.ps1",
                    "virtual gamepad",
                    vec!["-InstallerBestEffort", "-RemoveDriverStorePackage:1"],
                ),
                // Left by an installation from before Rubylight's own driver.
                (
                    "drivers\\display\\install.ps1",
                    "earlier virtual display",
                    vec!["-Uninstall"],
                ),
            ] {
                let path = install.join(script);
                if path.is_file() {
                    let path = path.display().to_string();
                    let mut arguments = vec![
                        "-NoLogo",
                        "-NonInteractive",
                        "-NoProfile",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                        path.as_str(),
                    ];
                    arguments.extend(args);
                    let result = system::run_as_system(
                        &install,
                        &powershell,
                        &arguments,
                        Duration::from_secs(600),
                    );
                    let (note, restart) =
                        removal_outcome(name, "It may still be installed", result);
                    restart_needed |= restart;
                    notes.extend(note);
                }
            }
        }
        // The libvirtualdisplay and earlier virtual gamepad drivers; with
        // nothing left these change nothing.
        let removal = crate::libvirtualdisplay::remove(&mut crate::libvirtualdisplay::Native);
        restart_needed |= removal.restart;
        if let Some(error) = removal.error {
            notes.extend(removal_note(
                crate::install::LIBVIRTUALDISPLAY,
                "It may still be installed",
                Err(error),
            ));
        }
        let removal = crate::libvirtualgamepad::remove(&mut crate::libvirtualdisplay::Native);
        restart_needed |= removal.restart;
        if let Some(error) = removal.error {
            notes.extend(removal_note(
                crate::install::LIBVIRTUALGAMEPAD,
                "It may still be installed",
                Err(error),
            ));
        }
    }

    progress.set("Removing files…");
    let _ = std::fs::remove_file(start_menu_link());
    let _ = std::fs::remove_file(password_reset_link());
    let _ = std::fs::remove_file(legacy_start_menu_link());
    // Earlier installers' entry, with Apollo's icon (install sweeps it too).
    let _ = std::fs::remove_file(
        system::program_data()
            .join("Microsoft\\Windows\\Start Menu\\Programs\\Butterpollo Rust.lnk"),
    );
    // Earlier setups staged in the settings folder; install sweeps it, and
    // an uninstall that keeps the profile must not leave it behind either.
    if let Err(error) = crate::install::remove_legacy_staging(&system::program_data()) {
        notes.push(format!("{error:#}. Delete that folder."));
    }
    system::delete_key(HKEY_LOCAL_MACHINE, &format!("{UNINSTALL}\\Butterpollo"));
    detect::forget_service();
    crate::install::forget_turned_off_told();
    detect::forget_installed_by();
    system::delete_key(HKEY_LOCAL_MACHINE, host_service::RESTART_KEY);
    // Drivers that stay keep their records there, and the key with them.
    system::delete_empty_keys(HKEY_LOCAL_MACHINE, host_service::KEY, host_service::KEY);
    let install_safe = match own_folder() {
        Ok(()) => true,
        Err(error) => {
            line(format!(
                "warning: leaving the files in {} untouched: {error:#}",
                install.display()
            ));
            notes.push(format!(
                "Files in {} were left untouched: {error:#}. Delete the folder yourself after looking into it.",
                install.display()
            ));
            false
        }
    };
    let self_exe = install_safe
        .then(|| {
            std::env::current_exe()
                .ok()
                .filter(|exe| inside_canonical(exe, &install))
        })
        .flatten();
    if install_safe {
        let touched = remove_package_with(
            &install,
            self_exe.as_deref(),
            &mut system::remove_file_later,
        );
        remove_leftover_folders(&install, &touched);
    }
    notes.extend(steam_account_note(&profile()));
    if options.factory_reset {
        progress.set("Deleting settings and paired devices…");
        let root = profile().parent().unwrap_or(&profile()).to_path_buf();
        let mut left = remove_profile(&root, &[]);
        // Copies setup moved aside as untrusted are settings folders too:
        // beside the root, under its `.untrusted-*` name, and no less
        // deleted by a reset that promises the whole data folder goes.
        for sibling in untrusted_siblings(&root) {
            line(format!(
                "factory reset: deleting the moved-aside settings folder {}",
                sibling.display()
            ));
            left.extend(remove_profile(&sibling, &[]));
        }
        if let Some(note) = profile_note(&root, &left) {
            line(format!("warning: {note}"));
            notes.push(note);
        }
    }
    // This program may run from the folder being removed: it goes once it has ended ([`Itself`]).
    // Under a name of its own until then, so that an installation that follows at once keeps
    // its uninstall.exe.
    let itself = self_exe
        .and_then(|exe| system::rename_aside_for_delete(&exe))
        .map(|program| Itself {
            program,
            folder: install.clone(),
        });
    if itself.is_none() && install_safe {
        let _ = std::fs::remove_dir(&install);
    }
    if restart_needed {
        notes.push("Windows must restart to finish removing the drivers.".to_owned());
    }
    Ok(Removed {
        notes,
        restart: restart_needed,
        itself,
    })
}
/// The running uninstaller in the folder it removed.
pub struct Itself {
    program: PathBuf,
    folder: PathBuf,
}
impl Itself {
    /// Has Windows delete the program once it has ended, then the folder if nothing else is left in
    /// it (rd without /s refuses a folder that is not empty). To be called last: it is tried every
    /// two seconds for a minute, and a window somebody still reads can stay open for longer.
    pub fn remove(self) {
        let cmd_exe = system::system32("cmd.exe");
        let ping_exe = system::system32("ping.exe");
        let work_dir = Path::new(&cmd_exe)
            .parent()
            .unwrap_or_else(|| Path::new(r"C:\Windows\System32"));
        let command = "for /l %i in (1,1,30) do @(\"%RL_PING%\" 127.0.0.1 -n 3 > nul & del /f /q \"%RL_UNINSTALL_EXE%\" & if not exist \"%RL_UNINSTALL_EXE%\" (rd \"%RL_UNINSTALL_DIR%\" & exit))";
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new(&cmd_exe)
            .current_dir(work_dir)
            .env("RL_PING", &ping_exe)
            .env("RL_UNINSTALL_EXE", &self.program)
            .env("RL_UNINSTALL_DIR", &self.folder)
            .raw_arg(system::cmd_line(command))
            .creation_flags(0x0800_0000 | 0x0000_0008)
            .spawn();
    }
}

/// The note for a driver removal that failed: it exited with an error,
/// reported a `DRIVER_WARNING`, or did not run. `left` says what may remain.
fn removal_note(name: &str, left: &str, result: Result<(i32, String)>) -> Option<String> {
    removal_outcome(name, left, result).0
}
/// A driver removal's outcome: its failure note and whether Windows must
/// restart to finish it. The scripts signal that with exit code 3010 or a
/// `RESTART_REQUIRED` line while otherwise succeeding, which setup's exit
/// code must carry (3010), not a failure note.
fn removal_outcome(
    name: &str,
    left: &str,
    result: Result<(i32, String)>,
) -> (Option<String>, bool) {
    let (reason, restart) = match result {
        Ok((code, output)) => {
            let restart = code == 3010
                || output.contains("RESTART_REQUIRED")
                || output.contains("A reboot is required");
            if matches!(code, 0 | 3010) && !output.contains("DRIVER_WARNING") {
                return (None, restart);
            }
            line(format!("warning: removing the {name} driver: {output}"));
            let after = |marker: &str| {
                output
                    .lines()
                    .find_map(|line| line.split_once(marker))
                    .map(|(_, reason)| reason.trim().to_owned())
                    .filter(|reason| !reason.is_empty())
            };
            (
                after("driver action failed: ")
                    .or_else(|| after("DRIVER_WARNING: "))
                    .unwrap_or_else(|| format!("its script exited with code {code}")),
                restart,
            )
        }
        Err(error) => {
            line(format!("warning: removing the {name} driver: {error:#}"));
            (format!("{error:#}"), false)
        }
    };
    (
        Some(format!(
            "The {name} driver could not be removed: {}. {left}: remove it in Device Manager; the setup log has the details.",
            reason.trim_end_matches('.')
        )),
        restart,
    )
}

#[cfg(test)]
use files::*;

fn audio_reset_note(restore: impl FnOnce() -> Result<bool>) -> Option<String> {
    if matches!(restore(), Ok(false)) {
        return None;
    }
    Some("Windows could not restore the sound output for some games or chat apps. Reopen any closed apps. In Windows Settings > System > Sound > Volume mixer, set each affected app’s output to Default. The Reset button affects all apps.".into())
}

#[cfg(test)]
mod tests;
