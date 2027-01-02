#![windows_subsystem = "windows"]
//! Rubylight setup. Installs or updates Rubylight, replacing an installed
//! Vibepollo, Rubylight C++, Apollo or Sunshine in place (settings, paired
//! devices, apps and drivers are kept) or keeping them and installing alongside
//! them with its own service, ports and settings, and removes Rubylight again.
//!
//! rubylight-setup.exe [--quiet] [--install-dir <folder>] [--no-gamepad-driver]
//!                       [--no-display-driver] [--usbip-driver | --no-usbip-driver]
//!                       [--wake-on-lan | --no-wake-on-lan] [--no-start] [--end-streams]
//!                       [--side-by-side | --replace-host] [--installed-by winget|chocolatey]
//! rubylight-setup.exe --uninstall [--quiet] [--factory-reset] [--remove-drivers]
//! rubylight-setup.exe --repair-drivers [--driver display|gamepad]... [--now [--quiet]]
//!                       (the service runs it without --now)
//! rubylight-setup.exe --repair [--quiet]
#![warn(clippy::undocumented_unsafe_blocks)]

// Shared with butterpollo-session, which uses more of this module.
#[allow(dead_code, reason = "shared module via #[path]; setup uses a subset")]
#[path = "../../core/session/src/acl.rs"]
mod acl;
mod detect;
// Shared with the host's butterpollo-win-pnp, as is usb_driver.
#[allow(dead_code, reason = "shared module via #[path]; setup uses a subset")]
#[path = "../../windows/pnp/src/device_access.rs"]
mod device_access;
mod exit;
// Shared with butterpollo-media-policy, which uses more of this module.
#[allow(dead_code, reason = "shared module via #[path]; setup uses a subset")]
#[path = "../../core/media-policy/src/encoder_gpu.rs"]
mod encoder_gpu;
mod finish_qr;
mod gpu;
#[path = "../../core/session/src/host_service.rs"]
mod host_service;
mod install;
#[allow(dead_code, reason = "shared module via #[path]; setup uses a subset")]
#[path = "../../core/session/src/installed_by.rs"]
mod installed_by;
mod libvirtualdisplay;
mod libvirtualgamepad;
mod log;
// Shared with the host's butterpollo-win-io, which uses more of them.
#[allow(dead_code, reason = "shared module via #[path]; setup uses a subset")]
#[path = "../../windows/io/src/net_adapter.rs"]
mod net_adapter;
mod payload;
// Shared with butterpollo-session.
#[path = "../../core/session/src/private_files.rs"]
mod private_files;
#[cfg(test)]
mod profile_tests;
mod questions;
mod repair;
mod system;
mod ui;
mod ui_theme;
mod uninstall;
mod update;
#[path = "../../core/src/update_files.rs"]
mod update_files;
#[path = "../../windows/pnp/src/usb_driver.rs"]
mod usb_driver;
mod usbip;
#[path = "../../core/session/src/version.rs"]
mod version;
mod wake;
// Shared with the host's butterpollo-win-io, which uses more of this module.
#[allow(dead_code, reason = "shared module via #[path]; setup uses a subset")]
#[path = "../../windows/io/src/wmi.rs"]
mod wmi;

use install::Activity;
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const TITLE: &str = "Rubylight setup";
/// How long an in-app update waits for a setup that is already running. The
/// service's driver repair takes a moment, and the host installs a version by
/// itself only once: giving up at once would leave the PC on the old one.
const UPDATE_LOCK_WAIT: Duration = Duration::from_secs(120);

#[derive(Default)]
struct Arguments {
    quiet: bool,
    update: bool,
    uninstall: bool,
    help: bool,
    install_dir: Option<PathBuf>,
    no_gamepad_driver: bool,
    no_display_driver: bool,
    usbip_driver: Option<bool>,
    wake_on_lan: Option<bool>,
    no_start: bool,
    /// Install even while the host streams, ending the stream. Without it a
    /// quiet setup refuses; the setup window asks instead.
    end_streams: bool,
    /// Keep other hosts and install alongside them.
    side_by_side: bool,
    /// Replace other hosts: the answer a package manager's quiet setup needs, since it never
    /// removes a program nobody mentioned.
    replace_host: bool,
    /// The package manager that runs this setup.
    installed_by: Option<installed_by::PackageManager>,
    factory_reset: bool,
    remove_drivers: bool,
    /// The service found a driver missing: set it up again.
    repair_drivers: bool,
    /// With --repair-drivers: the drivers to set up again; both by default.
    drivers: Vec<install::Driver>,
    /// With --repair-drivers: a person asks. The repair shows its progress and
    /// result and ignores the once-a-day limit and the --no-display-driver
    /// choice, which bind the service's plain `--repair-drivers`. With --quiet
    /// it has no window: the host's console asked and shows how it went.
    now: bool,
    /// Repair the installation once: the service, both drivers, the firewall
    /// rule and the Start menu shortcut (crate::repair).
    repair: bool,
    /// Diagnostics: write what setup found to this file and exit.
    detect: Option<PathBuf>,
    /// Diagnostics: unpack and verify the package into this folder and exit.
    extract: Option<PathBuf>,
}
fn arguments() -> Result<Arguments, String> {
    parse_arguments(std::env::args().skip(1))
}
fn parse_arguments(mut args: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut parsed = Arguments::default();
    while let Some(arg) = args.next() {
        match arg.to_ascii_lowercase().as_str() {
            "--quiet" | "/quiet" | "/s" | "/qn" => parsed.quiet = true,
            "--uninstall" | "/uninstall" => parsed.uninstall = true,
            "--update" => parsed.update = true,
            "--help" | "-h" | "/?" => parsed.help = true,
            "--install-dir" => {
                parsed.install_dir = Some(PathBuf::from(
                    args.next().ok_or("--install-dir needs a folder")?,
                ))
            }
            "--no-gamepad-driver" => parsed.no_gamepad_driver = true,
            "--no-display-driver" => parsed.no_display_driver = true,
            "--usbip-driver" | "--no-usbip-driver" => {
                if parsed.usbip_driver.is_some() {
                    return Err("choose only one USB/IP driver option".into());
                }
                parsed.usbip_driver = Some(arg.eq_ignore_ascii_case("--usbip-driver"));
            }
            "--wake-on-lan" | "--no-wake-on-lan" => {
                if parsed.wake_on_lan.is_some() {
                    return Err("choose only one Wake-on-LAN option".into());
                }
                parsed.wake_on_lan = Some(arg.eq_ignore_ascii_case("--wake-on-lan"));
            }
            "--no-start" => parsed.no_start = true,
            "--end-streams" => parsed.end_streams = true,
            "--side-by-side" => parsed.side_by_side = true,
            "--replace-host" => parsed.replace_host = true,
            "--installed-by" => {
                let name = args.next().ok_or("--installed-by needs a name")?;
                parsed.installed_by =
                    Some(installed_by::PackageManager::parse(&name).ok_or_else(|| {
                        format!("unknown package manager {name}: use winget or chocolatey")
                    })?);
            }
            "--factory-reset" => parsed.factory_reset = true,
            "--remove-drivers" => parsed.remove_drivers = true,
            "--repair-drivers" => parsed.repair_drivers = true,
            "--now" => parsed.now = true,
            "--driver" => {
                let name = args.next().ok_or("--driver needs display or gamepad")?;
                let driver = install::Driver::parse(&name)
                    .ok_or_else(|| format!("unknown driver {name}: use display or gamepad"))?;
                if !parsed.drivers.contains(&driver) {
                    parsed.drivers.push(driver);
                }
            }
            "--repair" => parsed.repair = true,
            "--detect" => {
                parsed.detect = Some(PathBuf::from(args.next().ok_or("--detect needs a file")?))
            }
            "--extract" => {
                parsed.extract = Some(PathBuf::from(
                    args.next().ok_or("--extract needs a folder")?,
                ))
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    if parsed.side_by_side
        && (parsed.uninstall || parsed.update || parsed.repair_drivers || parsed.repair)
    {
        return Err("--side-by-side only applies when installing; every other run follows how Rubylight was installed".into());
    }
    if parsed.side_by_side && parsed.replace_host {
        return Err("choose either --side-by-side or --replace-host".into());
    }
    if (parsed.replace_host || parsed.installed_by.is_some())
        && (parsed.uninstall || parsed.update || parsed.repair_drivers || parsed.repair)
    {
        return Err("--replace-host and --installed-by only apply when installing".into());
    }
    if parsed.repair && (parsed.uninstall || parsed.update || parsed.repair_drivers) {
        return Err("--repair runs on its own".into());
    }
    if !parsed.drivers.is_empty() && !parsed.repair_drivers {
        return Err("--driver only applies with --repair-drivers".into());
    }
    if parsed.repair_drivers && parsed.drivers.is_empty() {
        parsed.drivers = install::Driver::ALL.to_vec();
    }
    Ok(parsed)
}
const USAGE: &str = "rubylight-setup.exe [--quiet] [--install-dir <folder>] [--no-gamepad-driver] [--no-display-driver] [--usbip-driver | --no-usbip-driver] [--wake-on-lan | --no-wake-on-lan] [--no-start] [--end-streams] [--side-by-side | --replace-host] [--installed-by winget|chocolatey]\n\
rubylight-setup.exe --uninstall [--quiet] [--factory-reset] [--remove-drivers]\n\
rubylight-setup.exe --repair-drivers [--driver display|gamepad]... [--now [--quiet]]\n\
rubylight-setup.exe --repair [--quiet]\n\n\
--repair-drivers sets the virtual display and gamepad drivers up again from this installation, or only those --driver names. The Rubylight service runs it by itself for a driver that went missing, at most once a day per driver and version, never during a stream and never for a driver left out with --no-display-driver or --no-gamepad-driver. --now is for a person: it shows progress and the result (with --quiet only its log and exit code do) and ignores those limits, though it still refuses while a stream runs.\n\n\
--repair repairs the installed Rubylight once: it starts the service again when it is stopped or does not answer (or puts the service back when only the Apps entry and package remain), sets both drivers up again (without the daily limit, but never one left out at install) and puts back the Windows Firewall rule, the Start menu shortcut, the console certificate trust and the Apps entry.\n\n\
A quiet setup refuses to install while Rubylight is streaming or a game or the second desktop is still open; --end-streams ends that instead, and the client can reconnect once setup has finished.\n\n\
--usbip-driver installs USB audio and haptics support for Rubylight Microphone without Steam, Steam Deck controllers, DualSense audio, and wheels, joysticks and drives plugged into your devices. It is optional, off by default, and its choice is kept for updates. --no-usbip-driver skips it without removing a shared driver.\n\n\
--wake-on-lan turns on the wake settings of the wired network adapters, so a client can wake this PC from sleep. It is optional, off by default, and its choice is kept for updates. --no-wake-on-lan leaves the adapters as they are.\n\n\
By default setup uninstalls Vibepollo, Apollo and Sunshine and imports their settings. --side-by-side keeps them instead: Rubylight installs alongside with its own service (RubylightService), its own ports and new settings, and clients add this PC with the port setup reports. Updates, repairs and uninstalling keep to that. Without another host on this PC it installs the same way, so another host can follow. An installed Rubylight that runs as ApolloService is refused: uninstall it first. Setup does not turn a side-by-side installation into a replacing one; uninstall it and delete its settings first.\n\n\
--installed-by is for the packages of winget and Chocolatey. Setup remembers the name, so Rubylight can say which command updates it, and removing the package also removes Rubylight's drivers. Such a quiet setup never replaces another streaming host by itself: it stops with exit code 4 until --side-by-side or --replace-host says what to do.\n\n\
Rubylight needs an AMD Radeon GPU with its AMF video encoder, an NVIDIA GPU with its NVENC video encoder or an Intel GPU with its Quick Sync video encoder; setup explains and stops on any other PC.\n\n\
Exit codes: 0 done, 3010 done but Windows must restart, 1223 cancelled, 4 another streaming host is installed, 5 Rubylight is streaming or something is still open, 6 no graphics card with a video encoder, 1 failed.";

fn main() {
    let started = SystemTime::now();
    // Restrict implicit/transitive DLL loads to System32 before any COM/UI/WMI call
    // so a DLL planted beside setup.exe in Downloads is never loaded elevated.
    {
        use windows::Win32::System::LibraryLoader::{
            LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
        };
        // SAFETY: `LOAD_LIBRARY_SEARCH_SYSTEM32` is a valid flag constant.
        let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    }
    // Internal, read-only service task. Never enter setup or show a dialog.
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--check-display-idle")])
    {
        std::process::exit(i32::from(
            !(system::is_local_system() && install::idle_for_display_restart()),
        ));
    }
    // Before any window, so every dialog renders sharp on every monitor.
    ui_theme::per_monitor_dpi();
    ui_theme::allow_dark_mode();
    let args = match arguments() {
        Ok(args) => args,
        Err(error) => {
            ui::message_box(TITLE, &format!("{error}\n\n{USAGE}"));
            std::process::exit(87);
        }
    };
    if args.help {
        ui::message_box(TITLE, USAGE);
        return;
    }
    if let Some(file) = &args.detect {
        let found = detect::scan();
        let folder = detect::install_dir(&found, args.install_dir.clone());
        let report = format!(
            "install folder: {}\nprevious installation: {:?}\n\n{}\n\n{found:#?}\n",
            folder.display(),
            found.previous_root(),
            detect::summary(
                &found,
                &folder,
                found.installed_side_by_side() || args.side_by_side,
                install::updates_in_place(&found, &folder),
            )
        );
        std::process::exit(i32::from(std::fs::write(file, report).is_err()));
    }
    if let Some(folder) = &args.extract {
        let result = (|| -> anyhow::Result<usize> {
            let mut payload = payload::Payload::open()?
                .ok_or_else(|| anyhow::anyhow!("this setup.exe carries no package"))?;
            payload.extract(folder)?;
            Ok(payload::verify(folder)?.len())
        })();
        std::process::exit(finish_extract(args.quiet, result));
    }
    // The setup log lives in %TEMP%: open it before anything can refuse,
    // so even a refusal before elevation is logged and can name the log.
    // Skip when `--repair-drivers` runs as SYSTEM so we never drop an orphan
    // log in `C:\Windows\Temp` before redirecting to `profile\logs\driver-repair.log`.
    if !(args.repair_drivers && system::is_local_system()) {
        log::open();
    }
    std::panic::set_hook(Box::new(|crash| log::crashed(&crash.to_string())));
    // Read-only refusals first, before the UAC prompt: Rubylight streams
    // only through AMD AMF, NVIDIA NVENC or Intel Quick Sync, and an install or update needs
    // this setup.exe to carry its package. Neither needs administrator
    // rights to decide, so a PC that cannot run Rubylight (or a package-less
    // setup) is refused without ever asking to elevate.
    let installs = !args.uninstall && !args.repair_drivers && !args.repair;
    let refusal = installs.then(gpu::refusal).flatten();
    let payload_problem = installs
        .then(|| match payload::Payload::open() {
            Ok(Some(_)) => None,
            Ok(None) => Some(anyhow::anyhow!(
                "this setup.exe carries no package; build it with build.ps1 -Package"
            )),
            Err(error) => Some(error),
        })
        .flatten();
    let preflight = if let Some(refusal) = refusal {
        Some(("This PC cannot run Rubylight", anyhow::Error::new(refusal)))
    } else {
        payload_problem.map(|error| {
            (
                if args.update {
                    "Rubylight could not be updated"
                } else {
                    "Rubylight could not be installed"
                },
                error,
            )
        })
    };
    if let Some((heading, error)) = &preflight {
        if args.update {
            // Not for the refusals below: they would push out the log of the setup that runs.
            log::line(format!("not updating: {error:#}"));
            log::keep(&install::profile());
        }
        std::process::exit(refused(&args, heading, error));
    }
    if !system::elevated() {
        let code = match system::relaunch_elevated() {
            // Declining the UAC prompt is a cancellation, not a failure:
            // exit 1223 silently, with no error dialog behind it.
            Ok(1223) => {
                log::line("cancelled at the administrator prompt");
                1223
            }
            Ok(code) => code,
            Err(error) => {
                if !args.quiet {
                    ui::message_box(
                        TITLE,
                        &format!("Could not start Rubylight Setup as administrator: {error:#}"),
                    );
                }
                1
            }
        };
        std::process::exit(code);
    }
    if args.repair_drivers {
        // Run as SYSTEM, whose %TEMP% nobody looks in: log with the host once
        // the profile folder is verified as Rubylight's (never follow an
        // untrusted junction as SYSTEM).
        let profile = install::profile();
        if install::prepare_profile(&profile, true).is_ok() {
            log::open_at(profile.join("logs").join("driver-repair.log"), true);
        } else {
            log::open();
        }
    }
    // One setup at a time, in every mode: a second setup (a fresh install
    // while an update runs, either while a repair runs) would stage,
    // switch and remove under the first. The service's unattended driver
    // repair is the one exception: it skips quietly and the service asks
    // again later, as it does on the driver lock.
    let wait = if args.update {
        UPDATE_LOCK_WAIT
    } else {
        Duration::ZERO
    };
    let lock = wait_for_lock(wait, Duration::from_secs(1), system::try_setup_lock);
    if args.update && update::installed_meanwhile(&install::profile(), started) {
        // The setup it waited for did the work, and its window may still be
        // open. Not kept with the host's logs, as for the refusals.
        log::line("another setup installed this version meanwhile; nothing is left to update");
        std::process::exit(0);
    }
    let _setup_lock = match lock {
        Ok(file) => Some(file),
        Err(error) if system::setup_lock_contended(&error) => {
            log::line("another Rubylight setup is running; not starting a second one");
            if args.repair_drivers && !args.now {
                std::process::exit(0);
            }
            std::process::exit(refused(
                &args,
                "Another Rubylight setup is running",
                &anyhow::anyhow!(
                    "Another Rubylight setup is running on this PC. Close it, then run setup again. Nothing has been changed."
                ),
            ));
        }
        Err(error) => {
            // Not contention, but still no lock: fail closed like contention
            // instead of running unlocked. Two setups staging under each
            // other is exactly what this lock exists to prevent, and a lock
            // that cannot be taken (permissions, a wedged folder) must not
            // silently downgrade to none. The service's unattended repair is
            // the one quiet skip, as on contention.
            log::line(format!(
                "the setup-wide lock could not be taken ({error}); not running unlocked"
            ));
            if args.repair_drivers && !args.now {
                std::process::exit(0);
            }
            std::process::exit(refused(
                &args,
                "The setup-wide lock could not be taken",
                &anyhow::anyhow!(
                    "Rubylight setup could not take its lock ({error}), so nothing has been changed. Check the Rubylight folder permissions, then run setup again."
                ),
            ));
        }
    };
    // Tasks and ephemeral folders of setups that died mid-run, now that no
    // other setup is live to own one (see system::sweep_stale_setup_tasks).
    system::sweep_stale_setup_tasks();
    // Before the work, so the support bundle also has the log of a setup that crashes or loses
    // power. A driver repair logs with the host already; an uninstall may delete that folder; an
    // installer keeps it once its questions are answered (`run_install`).
    log::only_setup();
    if args.update || args.repair {
        log::keep(&install::profile());
    }
    let code = if args.repair_drivers {
        // The service runs it unattended and quiet; a person sees progress
        // and the result, here or in the host's console.
        let by_hand = args.now;
        let quiet = args.quiet || !by_hand;
        let run = if by_hand {
            install::RepairRun::ByHand
        } else {
            install::RepairRun::Service
        };
        let drivers = args.drivers.clone();
        match ui::progress(TITLE, "Repairing the drivers", quiet, move |progress| {
            install::repair_drivers(&progress, run, &drivers)
        }) {
            Ok(repair) => {
                if !quiet {
                    let text = repair.text();
                    let skipped = !repair.skipped.is_empty() || !repair.turned_off.is_empty();
                    let heading = if repair.repaired.is_empty() && skipped {
                        "No driver was set up again"
                    } else {
                        "The drivers are repaired"
                    };
                    ui::finished(TITLE, heading, &text, true, None);
                }
                if repair.restart { 3010 } else { 0 }
            }
            Err(error) => failed(quiet, "The drivers could not be repaired", &error),
        }
    } else if args.update {
        match args.install_dir.as_ref() {
            Some(folder) if args.quiet && !args.uninstall => {
                let folder = folder.clone();
                let end_streams = args.end_streams;
                let usbip_driver = usbip::selected(&install::profile(), args.usbip_driver);
                let usbip_answer = args.usbip_driver;
                let wake_on_lan = args.wake_on_lan;
                match ui::progress(TITLE, "Updating Rubylight", true, move |progress| {
                    let mut notes = Vec::new();
                    let mut restart_needed = false;
                    let folder = install::install_path(&folder)?;
                    // A lost or malformed record heals here too, for the
                    // launcher and the scripts, as a reinstall's does.
                    detect::record_service(detect::side_by_side())?;
                    // As a reinstall does. In-app updates never set the
                    // drivers up, so hosts updated from the console since
                    // rc.22 had none.
                    update::run(&folder, true, end_streams, &progress, &mut || {
                        let drivers = install::install_drivers(
                            &folder,
                            !install::display_driver_declined(),
                            !install::gamepad_driver_declined(),
                            usbip_driver,
                            &progress,
                            &mut notes,
                        );
                        restart_needed |= drivers.restart;
                        drivers.failed
                    })?;
                    if let Err(error) = usbip::remember_answer(&install::profile(), usbip_answer) {
                        notes.push(format!(
                            "The USB audio and haptics driver choice could not be saved: {error:#}"
                        ));
                    }
                    // Hosts updated from the console keep the names Windows
                    // shows from their first install; bring them up to date.
                    if let Err(error) = install::refresh_service_name() {
                        notes.push(format!("The service name could not be updated: {error:#}"));
                    }
                    if let Err(error) = install::lock_down(&folder) {
                        notes.push(format!("{error:#}"));
                    }
                    install::refresh_entries(&folder, &mut notes);
                    wake::after_update(&install::profile(), wake_on_lan, &mut notes, |notes| {
                        wake_on_lan_notes(&folder, notes)
                    });
                    for note in notes {
                        log::line(format!("note: {note}"));
                    }
                    anyhow::Ok(restart_needed)
                }) {
                    Ok(true) => 3010,
                    Ok(false) => 0,
                    Err(error) => failed(true, "Rubylight could not be updated", &error),
                }
            }
            _ => failed(
                true,
                "Invalid update arguments",
                &anyhow::anyhow!("--update requires --quiet and --install-dir"),
            ),
        }
    } else if args.repair {
        repair::run_repair(args.quiet)
    } else if args.uninstall {
        run_uninstall(&args)
    } else {
        run_install(&args)
    };
    log::line(format!("exit code {code}"));
    // A driver repair logs with the host already; an uninstall leaves no console to read it. An
    // installer opened and closed again would push out the log of the update that failed.
    if !args.repair_drivers && !args.uninstall && code != CANCELLED {
        log::keep(&install::profile());
    }
    std::process::exit(code);
}

/// Initial `(display_driver, gamepad_driver)` choices for [`run_install`].
/// Upgrading an existing installation preserves drivers previously left out
/// unless changed interactively; explicit `--no-*-driver` flags always opt out.
fn initial_driver_choices(
    existing_install: bool,
    no_display_driver: bool,
    no_gamepad_driver: bool,
    display_declined: bool,
    gamepad_declined: bool,
) -> (bool, bool) {
    let display = !no_display_driver && (!existing_install || !display_declined);
    let gamepad = !no_gamepad_driver && (!existing_install || !gamepad_declined);
    (display, gamepad)
}

/// The exit code of a setup its user closed before it changed anything.
const CANCELLED: i32 = 1223;

fn run_install(args: &Arguments) -> i32 {
    let found = detect::scan();
    let mut folder = detect::install_dir(&found, args.install_dir.clone());
    let existing = found.current().is_some();
    let (display_driver, mut gamepad_driver) = initial_driver_choices(
        existing,
        args.no_display_driver,
        args.no_gamepad_driver,
        existing && install::display_driver_declined(),
        existing && install::gamepad_driver_declined(),
    );
    let mut usbip_driver = usbip::selected(&install::profile(), args.usbip_driver);
    let mut wake_on_lan = wake::selected(&install::profile(), args.wake_on_lan);
    let mut end_streams = args.end_streams;
    let mut side_by_side = match found.side_by_side(args.side_by_side) {
        Ok(side_by_side) => side_by_side,
        Err(error) => return not_installed(args, &error),
    };
    if let Some(hosts) = unanswered_host(args, &found) {
        return not_installed(args, &exit::other_host(&hosts));
    }
    // Sampled for the dialogs below and re-probed before installing (see
    // the re-probe after them); a quiet run keeps this value.
    let mut activity = Activity::Idle;
    let mut pages = questions::Pages::default();
    if !args.quiet {
        if !args.side_by_side
            && !args.replace_host
            && found.current().is_none()
            && let Some(hosts) = detect::host_choice(&found)
        {
            let choice = ui::ask(
                TITLE,
                &hosts.heading,
                &hosts.text,
                &hosts.replace,
                &[&hosts.keep],
                None,
            );
            if choice.other.is_some() {
                side_by_side = true;
            } else if !choice.accepted {
                return CANCELLED;
            }
        }
        // Updating from inside a stream is fine: the stream ends while
        // Rubylight restarts and the client connects again afterwards, as
        // with Vibepollo's installer. A new side-by-side installation has no
        // host of its own to ask; the default port's answer is the other's.
        if found.current().is_some() || !side_by_side {
            activity = install::activity(&install::profile());
        }
        // A previous host that setup stops is warned about even when it
        // cannot positively report a stream: Vibepollo, Apollo and
        // Sunshine blank the counts, and install ends their processes
        // all the same.
        let previous_host = found.current().is_some()
            || (!side_by_side
                && (!found.other_hosts().is_empty() || !found.other_services.is_empty()));
        let choosable = args.install_dir.is_none() && detect::folder_choosable(&found);
        let every_page =
            questions::Pages::all(args.no_gamepad_driver, args.usbip_driver, args.wake_on_lan);
        let others = questions::others(choosable, every_page);
        let mut updating;
        loop {
            updating = install::updates_in_place(&found, &folder);
            let mut text = detect::summary(&found, &folder, side_by_side, updating);
            if let Some(streams) = questions::streams(activity, updating, previous_host) {
                text.push_str("\n\n");
                text.push_str(streams);
            }
            let choice = ui::ask(
                TITLE,
                &questions::heading(updating),
                &text,
                questions::start(updating),
                &others,
                None,
            );
            let other = choice.other.map(|index| others[index]);
            if other == Some(questions::OPTIONS) {
                pages = every_page;
            } else if other == Some(questions::CHANGE_FOLDER) {
                if let Some(picked) = ui::pick_folder("Choose where to install Rubylight", &folder)
                {
                    if system::local_drive(&picked) {
                        folder = detect::chosen_folder(&picked);
                    } else {
                        ui::message_box(
                            TITLE,
                            "Choose a folder on a drive of this PC. The Rubylight service cannot run from a network or removable drive.",
                        );
                    }
                }
                continue;
            } else if !choice.accepted {
                return CANCELLED;
            }
            end_streams |= activity != Activity::Idle || previous_host;
            break;
        }
        if pages.gamepad {
            let [heading, text, checkbox] = questions::GAMEPAD;
            let choice = ui::ask(
                TITLE,
                heading,
                text,
                if pages.usbip || pages.wake {
                    "Next"
                } else {
                    questions::start(updating)
                },
                &[],
                Some((checkbox, gamepad_driver)),
            );
            if !choice.accepted {
                return CANCELLED;
            }
            gamepad_driver = choice.checked;
        }
        if pages.usbip {
            let choice = ui::ask(
                TITLE,
                "USB support for controllers, wheels, joysticks and drives",
                "The bundled usbip-win2 driver lets you use your device’s microphone without Steam. It also enables native Steam Deck controllers, DualSense USB audio for waveform haptics, and wheels, joysticks and drives plugged into your device. Those stay off until you press Set up once in the web console or in Nightjar. A compatible client is required.\n\nInstalling it can reconnect USB devices and require a Windows restart. Setup never restarts Windows automatically. Existing USB/IP installations are kept, and this shared driver remains installed when Rubylight is removed.",
                if pages.wake {
                    "Next"
                } else {
                    questions::start(updating)
                },
                &[],
                Some(("Install USB audio and haptics support", usbip_driver)),
            );
            if !choice.accepted {
                return CANCELLED;
            }
            usbip_driver = choice.checked;
        }
        if pages.wake {
            let adapters = wake::adapters().unwrap_or_else(|error| {
                log::line(format!(
                    "note: the network adapters could not be listed: {error:#}"
                ));
                Vec::new()
            });
            let choice = ui::ask(
                TITLE,
                "Wake this PC from a client",
                &wake::question(&adapters),
                questions::start(updating),
                &[],
                Some(("Turn on Wake-on-LAN", wake_on_lan)),
            );
            if !choice.accepted {
                return CANCELLED;
            }
            wake_on_lan = choice.checked;
        }
    }
    // The dialogs above took time, and the streaming answer was sampled
    // before the first of them: probe again immediately before the
    // progress phase, and ask once more if a stream, a game or Work
    // started in between: nothing was changed yet, so Cancel, Esc and X
    // still end setup (a quiet setup keeps refusing in `install` instead).
    let activity_now = if found.current().is_some() || !side_by_side {
        install::activity(&install::profile())
    } else {
        Activity::Idle
    };
    if !args.quiet {
        if let Some(text) = questions::started_meanwhile(activity, activity_now) {
            let updating = install::updates_in_place(&found, &folder);
            let choice = ui::ask(
                TITLE,
                &questions::heading(updating),
                text,
                questions::start(updating),
                &[],
                None,
            );
            if !choice.accepted {
                return CANCELLED;
            }
        }
        end_streams |= activity_now != Activity::Idle;
    }
    // Whoever was not asked, by an option or a page, gave no answer to save.
    let usbip_answer = args.usbip_driver.or(pages.usbip.then_some(usbip_driver));
    let wake_answer = args.wake_on_lan.or(pages.wake.then_some(wake_on_lan));
    // A quiet run applies the saved Wake-on-LAN choice; a window that did not ask leaves the
    // adapters as they are, as an update from the console does.
    let apply_wake = args.quiet || wake_answer.is_some();
    log::keep(&install::profile());
    let options = install::Options {
        install_dir: Some(folder),
        gamepad_driver,
        display_driver,
        usbip_driver,
        usbip_answer,
        start: !args.no_start,
        end_streams,
        side_by_side,
        installed_by: args.installed_by,
    };
    let result = ui::progress(TITLE, "Installing Rubylight", args.quiet, move |progress| {
        install::install(&options, &progress)
    });
    if let Err(error) = &result {
        // Before its window, which may stay open: the host may run again, console and all.
        log::line(format!("error: {error:#}"));
        log::keep(&install::profile());
    }
    match result {
        Ok(mut outcome) => {
            if wake_on_lan && apply_wake {
                wake_on_lan_notes(&outcome.install, &mut outcome.notes);
            }
            if let Some(enabled) = wake_answer
                && let Err(error) = wake::remember(&install::profile(), enabled)
            {
                outcome.notes.push(format!("{error:#}"));
            }
            for note in outcome.not_ready.iter().chain(&outcome.notes) {
                log::line(format!("note: {note}"));
            }
            let side_by_side_text = outcome.side_by_side.then(|| {
                install::side_by_side_result(
                    outcome.web_port,
                    &install::pc_address(),
                    &found.other_hosts(),
                )
            });
            let console_host = install::console_host(&install::profile());
            if let Some(text) = &side_by_side_text {
                log::line(format!(
                    "console: https://{console_host}:{}; {text}",
                    outcome.web_port
                ));
            }
            if !args.quiet {
                let mut text = format!("Installed in {}.", outcome.install.display());
                if outcome.not_ready.is_none() {
                    text = format!(
                        "Pair a device and add apps at https://{console_host}:{}.\n{text}",
                        outcome.web_port
                    );
                }
                // It says how to reach a host that runs.
                if let Some(side_by_side_text) = &side_by_side_text
                    && outcome.not_ready.is_none()
                {
                    text.push_str("\n\n");
                    text.push_str(side_by_side_text);
                }
                if outcome.restart_needed {
                    text.push_str("\n\nRestart Windows to finish installing the drivers.");
                }
                for note in install::notes_to_show(&outcome.notes) {
                    text.push_str("\n\n");
                    text.push_str(note);
                }
                // After the install committed: read-only, bounded, never an error.
                finish_qr::show_if_interactive(
                    args.quiet,
                    !args.no_start,
                    outcome.not_ready.as_deref(),
                    &console_host,
                    outcome.web_port,
                    &text,
                );
            }
            if outcome.restart_needed { 3010 } else { 0 }
        }
        // install() has started again what it stopped.
        Err(error) => not_installed(args, &error),
    }
}
/// The other streaming hosts a package manager's quiet setup would remove without anyone having
/// said so. The setup window asks; a quiet run by hand is documented to replace them.
fn unanswered_host(args: &Arguments, found: &detect::Found) -> Option<String> {
    let answered = !args.quiet || args.side_by_side || args.replace_host;
    if answered || args.installed_by.is_none() || found.current().is_some() {
        return None;
    }
    let hosts = found.other_hosts();
    (!hosts.is_empty()).then(|| detect::in_words(&hosts))
}
fn not_installed(args: &Arguments, error: &anyhow::Error) -> i32 {
    failed(args.quiet, "Rubylight could not be installed", error);
    exit::code(error)
}
fn run_uninstall(args: &Arguments) -> i32 {
    let mut options = uninstall::Options {
        factory_reset: args.factory_reset,
        remove_drivers: args.remove_drivers,
    };
    if !args.quiet {
        let choice = ui::ask(
            TITLE,
            "Remove Rubylight?",
            if detect::side_by_side() {
                "Streaming stops and the Rubylight service is removed. Other hosts on this PC and the drivers they use are not changed."
            } else {
                "Streaming stops and the Rubylight service is removed. Drivers stay installed unless you run uninstall with --remove-drivers; shared USBip always stays installed and can be removed separately in Windows Settings."
            },
            "Remove Rubylight",
            &[],
            Some((
                "Factory reset: delete all settings, paired devices, logs, clips, backups and co-op copies",
                args.factory_reset,
            )),
        );
        if !choice.accepted {
            return CANCELLED;
        }
        options.factory_reset = choice.checked;
    }
    let result = ui::progress(TITLE, "Removing Rubylight", args.quiet, move |progress| {
        uninstall::uninstall(&options, &progress)
    });
    match result {
        Ok(removed) => {
            if !args.quiet {
                ui::finished(
                    TITLE,
                    "Rubylight was removed",
                    &removed.notes.join("\n\n"),
                    true,
                    None,
                );
            }
            if let Some(itself) = removed.itself {
                itself.remove();
            }
            if removed.restart { 3010 } else { 0 }
        }
        Err(error) => failed(args.quiet, "Rubylight could not be removed", &error),
    }
}
/// Apply the Wake-on-LAN settings after an install or update. A failure is a
/// note for the log and the finished dialog; the installation itself stands.
fn wake_on_lan_notes(install: &std::path::Path, notes: &mut Vec<String>) {
    match wake::apply(install) {
        Ok(changes) if changes.is_empty() => log::line("Wake-on-LAN: already set up"),
        Ok(changes) => log::line(format!("Wake-on-LAN is set up: {}.", changes.join("; "))),
        Err(error) => notes.push(format!(
            "Wake-on-LAN could not be set up: {error:#}. The Rubylight console can try again."
        )),
    }
}
/// Takes the setup-wide lock, asking again every `pause` for up to `wait` while
/// another setup holds it.
fn wait_for_lock<T>(
    wait: Duration,
    pause: Duration,
    mut take: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let deadline = Instant::now() + wait;
    loop {
        match take() {
            Err(error) if system::setup_lock_contended(&error) && Instant::now() < deadline => {
                std::thread::sleep(pause);
            }
            taken => return taken,
        }
    }
}
/// Setup ends before it starts any work. An in-app update has no window, and
/// the console shows the update record, so it says why there.
fn refused(args: &Arguments, heading: &str, error: &anyhow::Error) -> i32 {
    if args.update {
        update::record_refusal(&install::profile(), None, error);
    }
    failed(args.quiet, heading, error);
    exit::code(error)
}

fn finish_extract(quiet: bool, result: anyhow::Result<usize>) -> i32 {
    finish_extract_with(
        quiet,
        result,
        |text| {
            log::line(format!("error: {text}"));
            let _ = writeln!(std::io::stderr(), "{text}");
        },
        |text| ui::message_box(TITLE, text),
    )
}

fn finish_extract_with(
    quiet: bool,
    result: anyhow::Result<usize>,
    mut report_quiet: impl FnMut(&str),
    mut show_dialog: impl FnMut(&str),
) -> i32 {
    match result {
        Ok(_) => 0,
        Err(error) => {
            let text = format!("{error:#}");
            if quiet {
                report_quiet(&text);
            } else {
                show_dialog(&text);
            }
            1
        }
    }
}

fn failed(quiet: bool, heading: &str, error: &anyhow::Error) -> i32 {
    log::line(format!("error: {error:#}"));
    if quiet {
        // For whoever started setup and reads its answer, as the host does. Nobody may.
        let _ = writeln!(std::io::stdout(), "{error:#}");
    } else {
        show_problem(heading, &format!("{error:#}"));
    }
    1
}
/// What went wrong, with the setup log one press away.
fn show_problem(heading: &str, text: &str) {
    let Some(log) = log::path() else {
        ui::finished(TITLE, heading, text, false, None);
        return;
    };
    // Setup may run as an administrator on a standard user's desktop.
    let runs_as = system::other_account();
    let copy = runs_as
        .is_some()
        .then(|| log::readable_copy(&install::profile()))
        .flatten();
    let (place, readable) = log_place(&log, runs_as.as_deref(), copy.as_deref());
    let text = format!("{text}\n\n{place}");
    let action = readable.is_some().then_some(ui::OPEN_LOG);
    if ui::finished(TITLE, heading, &text, false, action)
        && let Some(readable) = readable
    {
        open(&readable.to_string_lossy());
    }
}
/// Where the setup log is, in words, and the file the user of this desktop can open. `runs_as`:
/// the account setup runs as when it is not that user, who can only read a `copy`.
fn log_place<'a>(
    log: &'a Path,
    runs_as: Option<&str>,
    copy: Option<&'a Path>,
) -> (String, Option<&'a Path>) {
    let readable = match runs_as {
        None => Some(log),
        Some(_) => copy,
    };
    let place = match (readable, runs_as) {
        (None, Some(account)) => format!(
            "Setup log: {}\nSetup ran as {account}, so only that account or another administrator can open it.",
            log.display()
        ),
        _ => format!("Setup log: {}", readable.unwrap_or(log).display()),
    };
    (place, readable)
}
/// Ask the desktop Explorer shell (`IShellDispatch2::ShellExecute`) to open `url` so the
/// user's browser launches de-elevated rather than inheriting setup's administrator token.
fn open_unelevated(url: &str) -> windows::core::Result<()> {
    use windows::{
        Win32::{
            System::{
                Com::{
                    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
                    CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider,
                },
                Variant::VARIANT,
            },
            UI::{
                Shell::{
                    CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual,
                    IShellView, IShellWindows, SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP,
                    SWFO_NEEDDISPATCH, ShellWindows,
                },
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{BSTR, Interface},
    };
    // SAFETY: COM is initialized on this thread before creating shell objects and uninitialized
    // after all COM references in the inner closure are dropped; out-pointers and VARIANTs live
    // for the full duration of each call.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| -> windows::core::Result<()> {
            let windows: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut hwnd = 0i32;
            let desktop = VARIANT::from(CSIDL_DESKTOP as i32);
            let empty = VARIANT::default();
            let dispatch = windows.FindWindowSW(
                &desktop,
                &empty,
                SWC_DESKTOP,
                &mut hwnd,
                SWFO_NEEDDISPATCH,
            )?;
            let provider: IServiceProvider = dispatch.cast()?;
            let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
            let view: IShellView = browser.QueryActiveShellView()?;
            let view_dispatch: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
            let folder_view: IShellFolderViewDual = view_dispatch.cast()?;
            let app: IShellDispatch2 = folder_view.Application()?.cast()?;
            let verb = VARIANT::from(BSTR::from("open"));
            let show = VARIANT::from(SW_SHOWNORMAL.0);
            app.ShellExecute(&BSTR::from(url), &empty, &empty, &verb, &show)
        })();
        if initialized {
            CoUninitialize();
        }
        result
    }
}

/// Open a file or address as the user of this desktop, and never as the administrator setup runs
/// as: whoever sits here could go on from that window.
fn open(target: &str) {
    if let Err(error) = open_unelevated(target) {
        log::line(format!(
            "note: opening {target} via the Explorer shell failed: {error}"
        ));
        ui::message_box(
            TITLE,
            &format!("Windows could not open this from setup. Open it yourself:\n\n{target}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Arguments, String> {
        parse_arguments(args.iter().map(|arg| (*arg).to_owned()))
    }
    #[test]
    fn an_update_rewrites_the_service_record_before_it_runs() {
        let update = include_str!("main.rs")
            .split("} else if args.update {")
            .nth(1)
            .unwrap();
        let record = update
            .find("detect::record_service(detect::side_by_side())?;")
            .unwrap();
        assert!(record < update.find("update::run(&folder").unwrap());
    }
    #[test]
    fn side_by_side_is_an_install_option_that_help_explains() {
        assert!(!parse(&[]).unwrap().side_by_side);
        assert!(parse(&["--quiet", "--side-by-side"]).unwrap().side_by_side);
        assert!(parse(&["--SIDE-BY-SIDE"]).unwrap().side_by_side);
        for other in ["--uninstall", "--update", "--repair-drivers"] {
            let error = parse(&[other, "--side-by-side"]).err().unwrap();
            assert!(error.contains("--side-by-side only applies"), "{error}");
        }
        assert!(USAGE.contains("[--side-by-side | --replace-host]"));
        assert!(USAGE.contains("RubylightService"));
        assert!(USAGE.contains("uninstalls Vibepollo"));
    }
    #[test]
    fn a_package_manager_names_itself_and_never_replaces_a_host_unasked() {
        use installed_by::PackageManager;
        let winget = parse(&["--quiet", "--installed-by", "winget"]).unwrap();
        assert_eq!(winget.installed_by, Some(PackageManager::Winget));
        for wrong in [
            &["--installed-by"][..],
            &["--installed-by", "apt"],
            &["--installed-by", "winget", "--uninstall"],
            &["--replace-host", "--update"],
            &["--replace-host", "--side-by-side"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
        let nobody = detect::Found::default();
        let sunshine = detect::Found {
            other_services: vec!["SunshineService"],
            ..Default::default()
        };
        let asked = |args: &[&str], found| unanswered_host(&parse(args).unwrap(), found).is_some();
        let quiet = ["--quiet", "--installed-by", "chocolatey"];
        assert!(asked(&quiet, &sunshine));
        assert!(!asked(&quiet, &nobody));
        for answer in ["--side-by-side", "--replace-host"] {
            assert!(!asked(&[&quiet[..], &[answer]].concat(), &sunshine));
        }
        assert!(!asked(&["--quiet"], &sunshine), "a quiet run by hand");
        assert!(!asked(&quiet[1..], &sunshine), "the window asks");
    }
    #[test]
    fn repair_drivers_names_both_drivers_unless_told_which() {
        use install::Driver::*;
        assert_eq!(
            parse(&["--repair-drivers"]).unwrap().drivers,
            [Display, Gamepad]
        );
        // As the service runs it: only the drivers it found missing.
        let service = parse(&["--repair-drivers", "--driver", "gamepad"]).unwrap();
        assert_eq!(service.drivers, [Gamepad]);
        assert!(!service.now);
        let both = parse(&[
            "--repair-drivers",
            "--driver",
            "display",
            "--driver",
            "GAMEPAD",
            "--now",
        ])
        .unwrap();
        assert_eq!(both.drivers, [Display, Gamepad]);
        assert!(both.now);
        let twice = parse(&[
            "--repair-drivers",
            "--driver",
            "display",
            "--driver",
            "display",
        ]);
        assert_eq!(twice.unwrap().drivers, [Display]);
        for wrong in [
            &["--repair-drivers", "--driver"][..],
            &["--repair-drivers", "--driver", "usbip"],
            &["--driver", "display"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
        assert!(parse(&[]).unwrap().drivers.is_empty());
        // As the host's console asks for it (rust/host/stream/src/gamepad_driver.rs).
        let asked = [
            "--repair-drivers",
            "--driver",
            "gamepad",
            "--now",
            "--quiet",
        ];
        let asked = parse(&asked).unwrap();
        assert!(asked.now && asked.quiet && asked.drivers == [Gamepad]);
        // No window then: what went wrong goes to the host, which reads it.
        let failed = include_str!("main.rs")
            .split("\nfn failed(")
            .nth(1)
            .unwrap();
        let answer = failed
            .find("writeln!(std::io::stdout(), \"{error:#}\")")
            .unwrap();
        assert!(failed.find("if quiet {").unwrap() < answer);
        assert!(answer < failed.find("show_problem(").unwrap());
        assert!(USAGE.contains("--repair-drivers [--driver display|gamepad]... [--now [--quiet]]"));
    }
    #[test]
    fn repair_runs_on_its_own() {
        let repair = parse(&["--repair"]).unwrap();
        assert!(repair.repair && !repair.quiet && !repair.repair_drivers);
        assert!(parse(&["--REPAIR", "--quiet"]).unwrap().quiet);
        for other in ["--uninstall", "--update", "--repair-drivers"] {
            let error = parse(&["--repair", other]).err().unwrap();
            assert_eq!(error, "--repair runs on its own");
        }
        let error = parse(&["--repair", "--side-by-side"]).err().unwrap();
        assert!(error.contains("--side-by-side only applies"), "{error}");
        assert!(USAGE.contains("rubylight-setup.exe --repair [--quiet]"));
        // Its own branch, before uninstalling or installing.
        let main = include_str!("main.rs");
        let branch = main.split("} else if args.repair {").nth(1).unwrap();
        assert!(
            branch
                .trim_start()
                .starts_with("repair::run_repair(args.quiet)")
        );
    }
    #[test]
    fn read_only_refusals_come_before_elevation_and_uac_decline_is_silent() {
        let main = include_str!("main.rs");
        let at = |needle: &str| main.find(needle).unwrap_or_else(|| panic!("{needle}"));
        // The GPU refusal and the payload-presence check are decided
        // before relaunching elevated, so neither costs a UAC prompt.
        assert!(at("installs.then(gpu::refusal)") < at("system::relaunch_elevated()"));
        assert!(at("payload::Payload::open()") < at("system::relaunch_elevated()"));
        // Declining UAC is 1223 with no error dialog behind it.
        assert!(main.contains("Ok(1223) =>"));
        assert!(main.contains("cancelled at the administrator prompt"));
        // One setup at a time; the service's unattended repair skips. A lock
        // that cannot be taken at all refuses too (fail closed), never a
        // continue-without-it warning.
        assert!(main.contains("system::try_setup_lock()"));
        assert!(main.contains("Another Rubylight setup is running"));
        assert!(main.contains("The setup-wide lock could not be taken"));
        // Built at runtime so this pin does not match its own source text.
        assert!(!main.contains(concat!("continuing without ", "it")));
        assert!(main.contains("args.repair_drivers && !args.now"));
        assert!(main.contains("system::sweep_stale_setup_tasks()"));
    }
    #[test]
    fn a_no_to_what_opened_meanwhile_ends_setup_before_it_changes_anything() {
        let main = include_str!("main.rs");
        let asked = main
            .split("= questions::started_meanwhile(")
            .nth(1)
            .unwrap();
        let asked = asked.split("end_streams |=").next().unwrap();
        let words = asked.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains("let choice = ui::ask("), "{words}");
        assert!(
            words.contains("if !choice.accepted { return CANCELLED; }"),
            "{words}"
        );
        // Nothing is kept or installed before the answer.
        let install = main.split("fn run_install(").nth(1).unwrap();
        let before = install
            .split("questions::started_meanwhile(")
            .next()
            .unwrap();
        assert!(!before.contains("log::keep("));
        assert!(!before.contains("install::Options {"));
    }
    #[test]
    fn an_update_waits_for_a_setup_that_is_running() {
        let error = std::io::Error::from_raw_os_error;
        let pause = Duration::from_millis(1);
        // A driver repair that ends meanwhile.
        let mut tries = 0;
        let taken = wait_for_lock(Duration::from_secs(60), pause, || {
            tries += 1;
            if tries < 3 { Err(error(32)) } else { Ok(tries) }
        });
        assert_eq!(taken.unwrap(), 3);
        // Setup's window left open: refused, but only after the wait.
        let (started, wait) = (Instant::now(), Duration::from_millis(30));
        let refused = wait_for_lock(wait, pause, || Err::<(), _>(error(32)));
        assert!(system::setup_lock_contended(&refused.unwrap_err()));
        assert!(started.elapsed() >= wait);
        // Without a wait, and for a lock that cannot be taken at all, once.
        for (wait, code) in [(Duration::ZERO, 32), (Duration::from_secs(60), 5)] {
            let mut tries = 0;
            let refused = wait_for_lock(wait, pause, || {
                tries += 1;
                Err::<(), _>(error(code))
            });
            assert_eq!(refused.unwrap_err().raw_os_error(), Some(code));
            assert_eq!(tries, 1);
        }
        // Only the in-app update waits: a person is told at once, and the
        // service's own repair skips.
        let main = include_str!("main.rs");
        let before = main.split("wait_for_lock(wait, ").next().unwrap();
        let wait = before.rsplit("let wait = ").next().unwrap();
        let words = wait.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            words.starts_with("if args.update { UPDATE_LOCK_WAIT } else { Duration::ZERO };"),
            "{words}"
        );
    }
    #[test]
    fn an_update_ends_when_the_setup_it_waited_for_installed_its_version() {
        let profile = tempfile::tempdir().unwrap();
        let started = SystemTime::now() - Duration::from_secs(60);
        let installed = format!(
            r#"{{"version":"{}","phase":"installed","error":null}}"#,
            env!("CARGO_PKG_VERSION")
        );
        // The first of two updates holds the lock, then finishes.
        let mut tries = 0;
        let lock = wait_for_lock(Duration::from_secs(60), Duration::from_millis(1), || {
            tries += 1;
            if tries < 3 {
                return Err(std::io::Error::from_raw_os_error(32));
            }
            std::fs::write(profile.path().join("update-result.json"), &installed)
        });
        assert!(lock.is_ok());
        assert!(update::installed_meanwhile(profile.path(), started));
        // Asked with the lock taken or given up, before either is acted on.
        let main = include_str!("main.rs");
        let at = |needle: &str| main.find(needle).unwrap_or_else(|| panic!("{needle}"));
        let asked =
            at("if args.update && update::installed_meanwhile(&install::profile(), started) {");
        assert!(at("let lock = wait_for_lock(wait, ") < asked);
        assert!(asked < at("let _setup_lock = match lock {"));
        assert!(asked < at("update::run(&folder"));
    }
    #[test]
    fn every_refusal_before_an_update_starts_reaches_the_console() {
        // An in-app update with setup's window open elsewhere: without the
        // record the console knows only an exit code, and shows the update
        // as still installing.
        let main = include_str!("main.rs");
        let before_work = main
            .split("fn main() {")
            .nth(1)
            .and_then(|rest| rest.split("let code = if args.repair_drivers {").next())
            .unwrap();
        assert_eq!(before_work.matches("exit(refused(").count(), 3);
        assert!(!before_work.contains("exit(failed("));
        let refused = main.split("fn refused(").nth(1).unwrap();
        let record = refused.find("update::record_refusal(").unwrap();
        assert!(record < refused.find("failed(args.quiet").unwrap());
    }
    #[test]
    fn a_log_is_offered_only_to_a_user_who_can_open_it() {
        let own = Path::new(r"C:\Users\Admin\AppData\Local\Temp\setup.log");
        let copy = Path::new(r"C:\ProgramData\Butterpollo\setup.log");
        // Setup runs as the user of this desktop.
        let (text, readable) = log_place(own, None, None);
        assert_eq!(text, format!("Setup log: {}", own.display()));
        assert_eq!(readable, Some(own));
        // A standard user's desktop: the copy everyone may read.
        let (text, readable) = log_place(own, Some(r"PC\Admin"), Some(copy));
        assert_eq!(text, format!("Setup log: {}", copy.display()));
        assert_eq!(readable, Some(copy));
        // Without one: who can open it, and no button that would fail.
        let (text, readable) = log_place(own, Some(r"PC\Admin"), None);
        assert!(text.contains(&own.display().to_string()), "{text}");
        assert!(text.contains(r"Setup ran as PC\Admin"), "{text}");
        assert_eq!(readable, None);
    }
    #[test]
    fn setup_opens_nothing_as_administrator() {
        let main = include_str!("main.rs");
        // Built at runtime so this pin does not match its own source text.
        assert!(!main.contains(concat!("Shell::Shell", "ExecuteW")));
        assert!(!main.contains(concat!("Shell", "ExecuteExW")));
    }
    #[test]
    fn the_copy_of_the_log_starts_under_the_lock_and_before_the_work() {
        let main = include_str!("main.rs");
        let at = |needle: &str| main.find(needle).unwrap_or_else(|| panic!("{needle}"));
        // Earlier it would push out the log of the setup that runs.
        let lock = at("let _setup_lock = match");
        let alone = at("    log::only_setup();");
        let work = at("let code = if args.repair_drivers {");
        assert!(lock < alone && alone < work);
        assert!(main[alone..work].contains("log::keep(&install::profile());"));
        // An installer that is opened and closed again leaves the logs before it alone.
        assert!(main[alone..work].contains("if args.update || args.repair {"));
        let installing = &main[at("fn run_install(")..];
        let kept = installing
            .find("log::keep(")
            .expect("run_install keeps its log");
        let last_question = installing
            .find("wake::question(")
            .expect("the last question");
        let work = installing.find("install::install(").expect("the work");
        assert!(last_question < kept && kept < work);
        assert!(main.contains(concat!("&& code != ", "CANCELLED {")));
    }
    #[test]
    fn upgrades_preserve_declined_driver_choices_and_respect_cli_flags() {
        for (existing, no_disp, no_pad, disp_dec, pad_dec, expected) in [
            (false, false, false, true, true, (true, true)),
            (false, true, false, false, false, (false, true)),
            (true, false, false, true, false, (false, true)),
            (true, false, false, false, true, (true, false)),
            (true, false, false, true, true, (false, false)),
            (true, true, false, false, false, (false, true)),
            (true, false, true, false, false, (true, false)),
        ] {
            assert_eq!(
                initial_driver_choices(existing, no_disp, no_pad, disp_dec, pad_dec),
                expected
            );
        }
    }
    #[test]
    fn quiet_extract_errors_report_without_opening_a_message_box() {
        let parsed = parse(&["--extract", "out", "--quiet"]).unwrap();
        assert!(parsed.quiet);
        assert_eq!(parsed.extract.as_deref(), Some(Path::new("out")));

        let mut quiet_out = Vec::new();
        let mut dialogs = Vec::new();
        assert_eq!(
            finish_extract_with(
                true,
                Err(anyhow::anyhow!("corrupt package")),
                |text| quiet_out.push(text.to_owned()),
                |text| dialogs.push(text.to_owned()),
            ),
            1
        );
        assert_eq!(quiet_out, ["corrupt package"]);
        assert!(dialogs.is_empty());

        assert_eq!(
            finish_extract_with(
                false,
                Err(anyhow::anyhow!("corrupt package")),
                |text| quiet_out.push(text.to_owned()),
                |text| dialogs.push(text.to_owned()),
            ),
            1
        );
        assert_eq!(dialogs, ["corrupt package"]);
        assert_eq!(
            finish_extract_with(
                true,
                Ok(42),
                |_| panic!("no error"),
                |_| panic!("no dialog"),
            ),
            0
        );

        // Pin main(): `--extract` dispatches through `finish_extract(args.quiet, result)`.
        let main = include_str!("main.rs");
        let branch = main
            .split("if let Some(folder) = &args.extract {")
            .nth(1)
            .and_then(|rest| rest.split("log::open();").next())
            .unwrap();
        assert!(branch.contains("finish_extract(args.quiet, result)"));
        assert!(!branch.contains("ui::message_box("));
    }
}
