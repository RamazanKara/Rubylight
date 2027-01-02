//! Installing, upgrading and replacing a previous Vibepollo-family host.
mod driver_repair;
mod drivers;
mod gamepad_access;
mod named_files;
mod profile;
mod side_by_side;

/// The service must hear directly from the installed host before restarting
/// a live device. Even an absent host is not a positive answer here.
pub(crate) fn idle_for_display_restart() -> bool {
    side_by_side::ensure_idle_positive(&side_by_side::serverinfo(probe(&profile())), || true, false)
        .is_ok()
}
mod staging;

pub use driver_repair::{Driver, RepairRun, repair_drivers};
pub(crate) use driver_repair::{
    display_driver_declined, gamepad_driver_declined, repair_drivers_in, verify_drivers_tree,
};
pub(crate) use drivers::{
    FailedDriver, LIBVIRTUALDISPLAY, LIBVIRTUALGAMEPAD, RUBYLIGHT_DISPLAY_SCRIPT,
    RUBYLIGHT_GAMEPAD_SCRIPT, forget_turned_off_told, install_drivers, notes_to_show,
};
pub(crate) use profile::{
    lock_down, prepare_install, prepare_profile, refuse_closed, reopen, share_settings,
    trust_console, trust_console_or_warn, unrepairable, untrust_console, updates_in_place,
};
pub(crate) use side_by_side::{
    Activity, SIDE_BY_SIDE_MARK, activity, ensure_idle, probe, rust_host_version, wait_ready,
};
pub use side_by_side::{console_host, pc_address, side_by_side_result, web_port};
pub(crate) use staging::{
    prepare_staging_root, register, remove_legacy_staging, replace_file, staging_root,
    unlinked_names,
};

use driver_repair::remember_driver_choice;
use profile::{
    Target, begin_import, clear_import_marker, import_error, import_privately, migration_source,
    nvprefs_undo_pending, outside_other_hosts, recover_interrupted_import, refuse_foreign_service,
    secure_profile, stop_running, target, undo_profile_on_error, way_out,
};
use side_by_side::{earlier_settings_moved, pc_name, port_free, prepare_side_by_side_profile};
use staging::{SwitchFailure, copy_package, create_install, remove_legacy, switch_service, unpack};

use crate::{
    detect::{self, OLD_SERVICES, UNINSTALL},
    host_service,
    installed_by::PackageManager,
    log::line,
    payload::{self, Payload},
    system,
    ui::Progress,
};
use anyhow::{Context, Result, anyhow, bail};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub struct Options {
    pub install_dir: Option<PathBuf>,
    pub gamepad_driver: bool,
    pub display_driver: bool,
    pub usbip_driver: bool,
    /// The answer about it to save, if there is one ([`crate::usbip::remember_answer`]).
    pub usbip_answer: Option<bool>,
    pub start: bool,
    /// End active streams instead of refusing to install. The user chose
    /// this; tests and automatic updates never set it.
    pub end_streams: bool,
    /// Keep other hosts and install alongside them ([`detect::Found::side_by_side`]).
    pub side_by_side: bool,
    /// The package manager that runs setup.
    pub installed_by: Option<PackageManager>,
}
pub struct Outcome {
    pub install: PathBuf,
    pub web_port: u16,
    pub side_by_side: bool,
    pub restart_needed: bool,
    /// Why Rubylight does not answer although setup was to start it.
    pub not_ready: Option<String>,
    pub notes: Vec<String>,
}
/// Restrict the profile, retrying once: a folder the just-started host is
/// still creating can refuse the first attempt. A second failure stops and
/// alarms nobody (#331), the log has it.
fn secure_profile_retried(profile: &Path) {
    secure_profile_retry_with(profile, secure_profile);
}
fn secure_profile_retry_with(profile: &Path, mut secure: impl FnMut(&Path) -> Result<()>) {
    if let Err(first) = secure(profile) {
        secure_profile_again(profile, first, secure);
    }
}
/// The one retry of an earlier [`secure_profile`] failure, run after the
/// service started (the host may have created the folders since).
fn secure_profile_again(
    profile: &Path,
    first: anyhow::Error,
    mut secure: impl FnMut(&Path) -> Result<()>,
) {
    let folder = profile.display();
    line(match secure(profile) {
        Ok(()) => format!(
            "note: the permissions of {folder} were restricted on retry (first attempt: {first:#})"
        ),
        Err(error) => format!(
            "note: the permissions of {folder} could not be restricted: {error:#} (first attempt: {first:#})"
        ),
    });
}
/// Rubylight's own processes.
pub const OWN_PROCESSES: [&str; 5] = [
    "butterpollo.exe",
    "butterpollo-service.exe",
    "Start Rubylight.exe",
    "Start Butterpollo.exe",
    "rubylight-mcp.exe",
];
/// Processes of Rubylight and of the hosts it replaces.
pub const HOST_PROCESSES: [&str; 11] = [
    "butterpollo.exe",
    "butterpollo-service.exe",
    "Start Rubylight.exe",
    "Start Butterpollo.exe",
    "rubylight-mcp.exe",
    "sunshine.exe",
    "sunshinesvc.exe",
    "sunshine_wgc_capture.exe",
    "sunshine_display_helper.exe",
    "playnite-launcher.exe",
    "playnite_launcher.exe",
];
const SERVICE_DISPLAY_NAME: &str = "Rubylight";
const SERVICE_DESCRIPTION: &str = "Streams games and the desktop to Moonlight and Artemis clients.";
pub fn profile() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let root = system::program_data().join("Butterpollo");
        // `prepare_profile` says it when somebody else's link is on the way.
        system::followed(&root).unwrap_or(root)
    })
    .join("config")
}
/// The installation folder `folder` really is, an administrator's links on the way followed.
pub(crate) fn install_path(folder: &Path) -> Result<PathBuf> {
    system::followed(&system::win32_path(folder)?)
}
/// The product was called Butterpollo before rc.30. Its firewall rule and
/// Start menu entry carry the name, so setup replaces the old ones; the
/// service, folders and file names keep theirs so upgrades stay in place.
pub const FIREWALL_RULE: &str = "Rubylight";
pub const LEGACY_FIREWALL_RULE: &str = "Butterpollo";
pub fn start_menu_link() -> PathBuf {
    system::program_data().join("Microsoft\\Windows\\Start Menu\\Programs\\Rubylight.lnk")
}
pub fn password_reset_link() -> PathBuf {
    start_menu_link().with_file_name("Reset Rubylight password.lnk")
}
pub fn legacy_start_menu_link() -> PathBuf {
    system::program_data().join("Microsoft\\Windows\\Start Menu\\Programs\\Butterpollo.lnk")
}
/// After an in-place update: the firewall rule and Start menu entry under
/// the current name, replacing Butterpollo's once the new one exists.
pub fn refresh_entries(install: &Path, notes: &mut Vec<String>) {
    match system::firewall_allow(FIREWALL_RULE, &install.join("butterpollo.exe")) {
        Ok(()) => system::firewall_remove(LEGACY_FIREWALL_RULE),
        Err(error) => notes.push(format!(
            "The Windows Firewall rule could not be updated: {error:#}"
        )),
    }
    shortcuts(install, notes);
}
/// Initial setup, repair and upgrades all install the same two local actions.
fn shortcuts(install: &Path, notes: &mut Vec<String>) {
    let launcher = install.join("Start Rubylight.exe");
    match system::shortcut(
        &start_menu_link(),
        &launcher,
        "Open the Rubylight console",
        "",
    ) {
        Ok(()) => {
            let _ = std::fs::remove_file(legacy_start_menu_link());
        }
        Err(error) => notes.push(format!(
            "The Start menu shortcut could not be created: {error:#}"
        )),
    }
    if let Err(error) = password_shortcut(&password_reset_link(), &launcher) {
        notes.push(format!(
            "The password reset shortcut could not be created: {error:#}"
        ));
    }
}
fn password_shortcut(link: &Path, launcher: &Path) -> Result<()> {
    system::shortcut(
        link,
        launcher,
        "Reset the Rubylight console password on this PC",
        "--reset-password",
    )
}
/// The service's name in Windows Services; its key stays as it was installed.
pub fn refresh_service_name() -> Result<()> {
    system::set_service_display_name(detect::service(), SERVICE_DISPLAY_NAME)
}
/// What a full installation does to other hosts. Replacing, it takes them all
/// over; side by side, it leaves them alone and acts only on what is Rubylight's.
#[derive(Debug, PartialEq)]
struct Takeover {
    /// Services stopped first, restarted if setup fails before removing a host.
    stop: &'static [&'static str],
    /// Processes ended after that.
    end: &'static [&'static str],
    /// Their packages, Apps entries and own uninstallers run; their other
    /// services, Start menu folder and stale HDR layers go. Their profile is
    /// imported first.
    remove_hosts: bool,
    /// Firewall rules removed.
    firewall_rules: &'static [&'static str],
}
fn takeover(side_by_side: bool) -> Takeover {
    if side_by_side {
        Takeover {
            stop: &[host_service::SIDE_BY_SIDE],
            end: &OWN_PROCESSES,
            remove_hosts: false,
            firewall_rules: &[LEGACY_FIREWALL_RULE],
        }
    } else {
        Takeover {
            stop: &OLD_SERVICES,
            end: &HOST_PROCESSES,
            remove_hosts: true,
            firewall_rules: &[
                LEGACY_FIREWALL_RULE,
                "Vibepollo",
                "Vibepollo Service",
                "Apollo",
            ],
        }
    }
}

pub fn install(options: &Options, progress: &Progress) -> Result<Outcome> {
    let mut set_aside = None;
    let mut earlier = None;
    install_with(options, progress, &mut set_aside, &mut earlier).map_err(|error| {
        let error = match &earlier {
            Some(aside) => anyhow!("{error:#}\n\n{}", earlier_settings_moved(aside)),
            None => error,
        };
        match &set_aside {
            Some(aside) => moved_aside(error, aside),
            None => error,
        }
    })
}
/// An error that also says where `prepare_profile` moved a folder: the next
/// run no longer finds it to say so.
fn moved_aside(error: anyhow::Error, aside: &Path) -> anyhow::Error {
    anyhow!(
        "{error:#}\n\nSetup moved an earlier Rubylight settings folder to {}.",
        aside.display()
    )
}
/// Exclusive handle on `update.lock`, retrying brief `ERROR_SHARING_VIOLATION`
/// windows matching `update::open_lock`.
fn open_update_lock(profile: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};
    let path = profile.join("update.lock");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(&path)
        {
            Ok(file) => return Ok(file),
            Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
}
fn install_with(
    options: &Options,
    progress: &Progress,
    set_aside: &mut Option<PathBuf>,
    earlier: &mut Option<PathBuf>,
) -> Result<Outcome> {
    let mut payload = Payload::open()?
        .context("this setup.exe carries no package; build it with build.ps1 -Package")?;
    let found = detect::scan();
    found.check_version()?;
    line(format!("found: {found:#?}"));
    let side_by_side = found.side_by_side(options.side_by_side)?;
    let service = if side_by_side {
        refuse_foreign_service(system::service_program(host_service::SIDE_BY_SIDE).as_deref())?;
        host_service::SIDE_BY_SIDE
    } else {
        host_service::DEFAULT
    };
    let plan = takeover(side_by_side);
    let mut install = install_path(&detect::install_dir(&found, options.install_dir.clone()))?;
    let profile = profile();
    if let Some(current) = &found.service_install {
        reopen(current);
    }
    let mut target = target(&found, &install)?;
    if target == Target::InPlace {
        prepare_install(&install)?;
    }
    if found.service_install.is_some()
        && !matches!(target, Target::Move(_))
        && let Some(new) = way_out(&install)?
    {
        target = Target::Move(std::mem::replace(&mut install, new));
    }
    let updating = target == Target::InPlace;
    if !updating {
        if let Some(error) = unrepairable(&install) {
            bail!("{error:#} You can also choose another installation folder.");
        }
        // A new folder or a move alike would write over the other host's files.
        if side_by_side {
            outside_other_hosts(&found, &install)?;
        }
    }
    // An installed Rubylight identifies its profile, even when its folder or
    // service is gone and setup installs in full.
    *set_aside = prepare_profile(&profile, found.installed())?;
    let mut notes = Vec::new();
    if let Some(aside) = set_aside {
        notes.push(format!(
            "Setup moved an earlier Rubylight settings folder to {}, and Rubylight starts with new settings. You can delete that folder.",
            aside.display()
        ));
    }
    if let Err(error) = remove_legacy_staging(&system::program_data()) {
        notes.push(format!("{error:#}. Delete that folder."));
    }
    let mut restart_needed = false;

    if updating {
        std::fs::create_dir_all(&profile)?;
        // Hold `update.lock` before mutating SCM so a concurrent setup cannot race
        // with this in-place update. Drop it right before `update::run`, which
        // re-acquires `update.lock` exclusively.
        let update_lock =
            open_update_lock(&profile).context("Another update is already running")?;
        // Before changing the service; update::run checks again before stopping.
        ensure_idle(probe(&profile), options.end_streams)?;
        // The launcher and the scripts read the record, should it be lost.
        detect::record_service(side_by_side)?;
        remember_package_manager(options, &mut notes);
        // As a reinstall did before, the service starts automatically again;
        // a disabled service would otherwise fail the update's start check.
        system::install_service(
            service,
            SERVICE_DISPLAY_NAME,
            SERVICE_DESCRIPTION,
            &install.join("butterpollo-service.exe"),
        )?;
        drop(update_lock);
        crate::update::run(
            &install,
            options.start,
            options.end_streams,
            progress,
            &mut || {
                let drivers = install_drivers(
                    &install,
                    options.display_driver,
                    options.gamepad_driver,
                    options.usbip_driver,
                    progress,
                    &mut notes,
                );
                restart_needed |= drivers.restart;
                drivers.failed
            },
        )?;
        remember_driver_choice(&profile, options.display_driver, options.gamepad_driver);
        if let Err(error) = crate::usbip::remember_answer(&profile, options.usbip_answer) {
            notes.push(format!(
                "The USB audio and haptics driver choice could not be saved: {error:#}"
            ));
        }
        // A reinstall also repairs the profile's permissions and the firewall
        // rule, as it did before. The driver scripts may have added files.
        if let Err(error) = lock_down(&install) {
            notes.push(format!("{error:#}"));
        }
        secure_profile_retried(&profile);
        refresh_entries(&install, &mut notes);
        return Ok(Outcome {
            web_port: web_port(&profile),
            side_by_side,
            install,
            restart_needed,
            not_ready: left_disabled(options.start, service),
            notes,
        });
    }
    if let Target::Move(old) = &target {
        return move_install(
            options,
            old,
            &install,
            &profile,
            service,
            &mut payload,
            progress,
            notes,
        );
    }

    // Previous hosts are only removed by a full installation.
    let previous = if side_by_side {
        None
    } else {
        // A setup that died mid-import left a partial profile that
        // `migration_source` would refuse forever; journal recovery wipes
        // it only when nothing of Rubylight's exists yet (see profile.rs).
        recover_interrupted_import(&found, &profile)?;
        migration_source(&found, &profile, &install)?
    };
    let created = create_install(&install)?;
    let (staging, entries) = unpack(&mut payload, &install, created, progress)?;

    let active_profile = previous
        .as_ref()
        .map(|root| {
            if root.join("config/sunshine.conf").is_file() {
                root.join("config")
            } else {
                root.clone()
            }
        })
        .unwrap_or_else(|| profile.clone());
    ensure_idle(probe(&active_profile), options.end_streams)?;
    progress.set("Stopping the streaming host…");
    // Until the previous host is removed, a failure starts again exactly the
    // services that were running.
    let mut restart = stop_running(
        plan.stop,
        system::service_running,
        system::stop_service,
        system::start_service,
    )?;
    system::kill(plan.end);
    // An update that did not finish is rolled back first; its record would
    // otherwise make the service put that backup over this installation.
    crate::update::recover_for(&profile, &install)?;

    if let Some(root) = &previous {
        line(format!("previous installation: {}", root.display()));
        // Vibepollo journals NVIDIA profile changes; only its own program can
        // put them back, so do it before that program is removed.
        if nvprefs_undo_pending(&system::program_data(), root) {
            progress.set("Restoring NVIDIA settings changed by Vibepollo…");
            let _ = system::run(
                &root.join("sunshine.exe").display().to_string(),
                &["--restore-nvprefs-undo"],
                Duration::from_secs(60),
            );
        }
    }

    undo_profile_on_error(
        &profile,
        previous.is_some(),
        earlier,
        |created_profile, earlier| {
            if side_by_side {
                *created_profile |= prepare_side_by_side_profile(
                    &profile,
                    found.current().is_some(),
                    pc_name().as_deref(),
                    port_free,
                    earlier,
                )?;
            }
            if let Some(root) = &previous {
                progress.set("Importing settings, paired devices and apps…");
                let source = if root.join("config\\sunshine.conf").is_file() {
                    root.join("config")
                } else {
                    root.clone()
                };
                begin_import(&profile, &source)?;
                import_privately(&profile, || {
                    let (code, output) = system::run(
                        &staging.path().join("butterpollo.exe").display().to_string(),
                        &[
                            "--config-dir",
                            &profile.display().to_string(),
                            "--import-config",
                            &source.display().to_string(),
                        ],
                        Duration::from_secs(300),
                    )?;
                    if code != 0 {
                        // Nothing has been removed yet: the services that were running
                        // start again when this error returns.
                        bail!(
                            "importing the settings from {} failed:\n\n{}",
                            source.display(),
                            import_error(&output).unwrap_or_else(|| format!(
                                "butterpollo.exe exited with code {code}"
                            ))
                        );
                    }
                    Ok(())
                })?;
                notes.push(format!(
                "Settings, paired devices and apps were imported from {}. The console keeps that host's sign-in: use its username and password.",
                source.display()
            ));
            }

            progress.set("Installing files…");
            system::prune_pending_renames(&install);
            copy_package(staging.path(), &install, &entries)?;
            payload::write_stub(
                &install.join("uninstall.exe"),
                payload::packaged_stub(staging.path(), &entries)?.as_deref(),
            )
        },
    )
    .inspect_err(|_| clear_import_marker(&profile))?;
    // In a folder that also holds other files, the new ones got its permissions.
    lock_down(&install)?;
    if let Some(aside) = earlier {
        notes.push(earlier_settings_moved(aside));
    }

    // The previous host is removed from here on, so a failure now starts
    // the service Rubylight runs as instead.
    restart.services = vec![service];
    if plan.remove_hosts {
        restart_needed |= remove_hosts(&found, progress, &mut notes)?;
    }

    progress.set("Registering the Rubylight service…");
    if plan.remove_hosts {
        // Remaining old services would hold the streaming ports.
        for old in OLD_SERVICES.iter().filter(|s| **s != service) {
            let _ = system::delete_service(old);
        }
    }
    detect::record_service(side_by_side)?;
    remember_package_manager(options, &mut notes);
    system::install_service(
        service,
        SERVICE_DISPLAY_NAME,
        SERVICE_DESCRIPTION,
        &install.join("butterpollo-service.exe"),
    )?;
    // The import committed once Rubylight's service runs from the new
    // installation: a later run must never wipe this profile as a partial
    // import again.
    clear_import_marker(&profile);
    // From here the installation stands (files copied, previous host
    // removed, service registered), so a cosmetic step that fails is a
    // note, not an error rolling the finished dialog back.
    if let Err(error) = system::firewall_allow(FIREWALL_RULE, &install.join("butterpollo.exe")) {
        notes.push(format!(
            "The Windows Firewall rule could not be created: {error:#}"
        ));
    }
    for rule in plan.firewall_rules {
        system::firewall_remove(rule);
    }
    // What fails is tried once more after the service starts (below); setup's
    // log has what still fails then.
    let mut profile_permissions = secure_profile(&profile).err();

    remember_driver_choice(&profile, options.display_driver, options.gamepad_driver);
    // A first installation has a profile only now: keep its log before the drivers, which can
    // stop Windows.
    crate::log::keep(&profile);
    let drivers = install_drivers(
        &install,
        options.display_driver,
        options.gamepad_driver,
        options.usbip_driver,
        progress,
        &mut notes,
    );
    restart_needed |= drivers.restart;
    if let Err(error) = crate::usbip::remember_answer(&profile, options.usbip_answer) {
        notes.push(format!(
            "The USB audio and haptics driver choice could not be saved: {error:#}"
        ));
    }

    progress.set("Adding Rubylight to Start and Apps…");
    shortcuts(&install, &mut notes);
    if plan.remove_hosts {
        let _ = std::fs::remove_dir_all(
            system::program_data().join("Microsoft\\Windows\\Start Menu\\Programs\\Vibepollo"),
        );
    }
    // Earlier installers' entry, with Apollo's icon.
    let _ = std::fs::remove_file(
        system::program_data()
            .join("Microsoft\\Windows\\Start Menu\\Programs\\Butterpollo Rust.lnk"),
    );
    if plan.remove_hosts {
        crate::uninstall::remove_stale_layers();
    }
    crate::uninstall::remove_earlier_folder(&install);
    if let Err(error) = register(&install, &entries) {
        notes.push(format!("Rubylight could not be listed in Apps: {error:#}"));
    }

    let web_port = web_port(&profile);
    let mut not_ready = None;
    if options.start {
        progress.set("Starting Rubylight…");
        match system::start_service_unless_disabled(service) {
            Ok(true) => match wait_ready(probe(&profile), Some(env!("CARGO_PKG_VERSION"))) {
                Ok(()) => {
                    // The host made the console's certificate as it started.
                    if let Err(error) = trust_console(&profile) {
                        notes.push(format!(
                            "Browsers will warn about the console's certificate: its root could not be trusted: {error:#}"
                        ));
                    }
                }
                Err(error) => {
                    not_ready = Some(format!(
                        "{error:#}.\n\nIt may still be starting. In a minute, open Rubylight from the Start menu. If that does not work, restart Windows and try again."
                    ));
                }
            },
            Ok(false) => not_ready = Some(crate::update::DISABLED_WARNING.into()),
            Err(error) => {
                line(format!("starting the {service} service failed: {error:#}"));
                not_ready = Some(format!(
                    "Windows could not start Rubylight: {}.\n\nRestart Windows, then open Rubylight from the Start menu.",
                    error.root_cause().to_string().trim_end_matches('.')
                ));
            }
        }
    }
    if let Some(first) = profile_permissions.take() {
        secure_profile_again(&profile, first, secure_profile);
    }
    restart.services.clear();
    crate::update::record_installed(&profile, &drivers.failed);
    drop(staging);
    Ok(Outcome {
        install,
        web_port,
        side_by_side,
        restart_needed,
        not_ready,
        notes,
    })
}
/// Before `register`, whose uninstall command depends on it. Losing the record only costs a hint.
fn remember_package_manager(options: &Options, notes: &mut Vec<String>) {
    if let Some(manager) = options.installed_by
        && let Err(error) = detect::record_installed_by(manager)
    {
        notes.push(format!(
            "That {} installed Rubylight could not be saved: {error:#}",
            manager.name()
        ));
    }
}
/// Why Rubylight is not ready after an update or a move that succeeded: only a disabled service is
/// left stopped then, any other failure is rolled back.
fn left_disabled(start: bool, service: &str) -> Option<String> {
    (start && system::service_disabled(service) && !system::service_running(service))
        .then(|| crate::update::DISABLED_WARNING.into())
}
/// Uninstall the hosts `found` lists. A failure to remove one is a note; only
/// a removal that cannot run at all fails. Returns whether Windows must restart.
fn remove_hosts(
    found: &detect::Found,
    progress: &Progress,
    notes: &mut Vec<String>,
) -> Result<bool> {
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER};
    let mut restart_needed = false;
    let msiexec = system::system32("msiexec.exe");
    let mut removed_msis: Vec<(&str, HKEY)> = Vec::new();
    for package in &found.packages {
        if package.root == HKEY_CURRENT_USER {
            notes.push(format!(
                "{} is installed for the current user and could not be removed automatically; remove it from Settings > Apps.",
                package.name
            ));
            continue;
        }
        let Some(code) = package.product_code() else {
            continue;
        };
        progress.set(&format!("Removing {} {}…", package.name, package.version));
        let log = std::env::temp_dir().join("butterpollo-setup-previous-uninstall.log");
        let args = [
            "/x",
            code,
            "/qn",
            "/norestart",
            "/l*v",
            &log.display().to_string(),
            "REBOOT=ReallySuppress",
            "SUPPRESSMSGBOXES=1",
            "FACTORYRESET=0",
            "REMOVEVIRTUALDISPLAYDRIVER=0",
            "REMOVEVIRTUALGAMEPADDRIVER=0",
        ];
        let mut result = system::run(&msiexec, &args, Duration::from_secs(900))?.0;
        for _ in 0..6 {
            if result != 1618 {
                break;
            }
            std::thread::sleep(Duration::from_secs(5));
            result = system::run(&msiexec, &args, Duration::from_secs(900))?.0;
        }
        match result {
            0 | 1605 => removed_msis.push((&package.name, package.root)),
            3010 => {
                restart_needed = true;
                removed_msis.push((&package.name, package.root));
            }
            code => notes.push(format!(
                "{} could not be removed completely (msiexec {code}); remove it from Settings > Apps.",
                package.name
            )),
        }
    }
    for entry in &found.vibepollo_entries {
        if entry.root == HKEY_CURRENT_USER {
            notes.push(format!(
                "{} is installed for the current user and could not be removed automatically; remove it from Settings > Apps.",
                entry.name
            ));
            continue;
        }
        let has_matching_msi = found.packages.iter().any(|p| {
            p.root == entry.root
                && p.name.eq_ignore_ascii_case(&entry.name)
                && p.product_code().is_some()
        });
        if has_matching_msi {
            let matches_removed = removed_msis
                .iter()
                .any(|(name, root)| *root == entry.root && name.eq_ignore_ascii_case(&entry.name));
            // The Vibepollo uninstaller's own entry, if the removed MSI package left it.
            if matches_removed
                && system::registry_string(
                    entry.root,
                    &format!("{UNINSTALL}\\{}", entry.key),
                    "DisplayName",
                )
                .is_some()
            {
                system::delete_key(entry.root, &format!("{UNINSTALL}\\{}", entry.key));
            }
        } else {
            progress.set(&format!("Removing {} {}…", entry.name, entry.version));
            if let Err(error) = remove_legacy(entry) {
                notes.push(format!("{} could not be removed: {error:#}", entry.name));
            }
        }
    }
    for legacy in &found.legacy {
        if legacy.root == HKEY_CURRENT_USER {
            notes.push(format!(
                "{} is installed for the current user and could not be removed automatically; remove it from Settings > Apps.",
                legacy.name
            ));
            continue;
        }
        progress.set(&format!("Removing {} {}…", legacy.name, legacy.version));
        if let Err(error) = remove_legacy(legacy) {
            notes.push(format!("{} could not be removed: {error:#}", legacy.name));
        }
    }
    Ok(restart_needed)
}

/// Moves an installed Rubylight out of a folder it cannot stay in (see
/// `unrepairable`) into `install`. The service, the profile and the drivers
/// stay; only the folder the service runs from changes. Nothing in the old
/// folder is changed or copied: if Rubylight does not start from `install`,
/// the service is pointed back at the old folder and runs from it as before.
/// Afterwards nothing uses the old folder. Its files are left for the user
/// to delete: deleting in a folder another user controls can be redirected
/// to other files.
#[allow(clippy::too_many_arguments)]
fn move_install(
    options: &Options,
    old: &Path,
    install: &Path,
    profile: &Path,
    service: &'static str,
    payload: &mut Payload,
    progress: &Progress,
    mut notes: Vec<String>,
) -> Result<Outcome> {
    line(format!(
        "moving Rubylight from {} to {}",
        old.display(),
        install.display()
    ));
    // Staged in the new folder: the old one is the folder that fails the
    // owner check.
    let created = create_install(install)?;
    let (staging, entries) = unpack(payload, install, created, progress)?;
    ensure_idle(probe(profile), options.end_streams)?;
    progress.set("Stopping Rubylight…");
    // Until the service has started from `install`, a failure starts it
    // again from the old folder.
    let mut restart = stop_running(
        &[service],
        system::service_running,
        system::stop_service,
        system::start_service,
    )?;
    // Never restore files into the `old` folder; supersede any
    // pending recovery record instead before installing into `install`.
    crate::update::supersede_pending(profile)?;
    progress.set("Installing files…");
    system::prune_pending_renames(install);
    copy_package(staging.path(), install, &entries)?;
    payload::write_stub(
        &install.join("uninstall.exe"),
        payload::packaged_stub(staging.path(), &entries)?.as_deref(),
    )?;
    lock_down(install)?;
    let mut restart_needed = false;
    let mut drivers_failed = Vec::new();
    let point_at = |folder: &Path| {
        system::install_service(
            service,
            SERVICE_DISPLAY_NAME,
            SERVICE_DESCRIPTION,
            &folder.join("butterpollo-service.exe"),
        )
    };
    progress.set("Moving the Rubylight service…");
    let switched = switch_service(
        || point_at(install),
        || {
            // While the service is stopped, as an update does.
            let drivers = install_drivers(
                install,
                options.display_driver,
                options.gamepad_driver,
                options.usbip_driver,
                progress,
                &mut notes,
            );
            restart_needed |= drivers.restart;
            drivers_failed = drivers.failed;
            if options.start {
                progress.set("Starting Rubylight…");
                if system::start_service_unless_disabled(service)? {
                    wait_ready(probe(profile), Some(env!("CARGO_PKG_VERSION")))?;
                    trust_console_or_warn(profile);
                }
            }
            Ok(())
        },
        || {
            progress.set("Returning to the previous installation…");
            system::stop_service(service)?;
            share_settings(profile);
            point_at(old)
        },
    );
    if let Err(SwitchFailure { error, back }) = switched {
        bail!(match back {
            Ok(()) => format!(
                "Rubylight could not be moved to {}: {error:#}. The service runs from {} again, as before.",
                install.display(),
                old.display()
            ),
            Err(back) => format!(
                "Rubylight could not be moved to {}: {error:#}. Its service could not be pointed back at {}: {back:#}. Run setup again.",
                install.display(),
                old.display()
            ),
        });
    }
    restart.services.clear();
    // The host registers its HDR layer from the folder it runs from; every
    // Vulkan program would still load the old folder's copy.
    crate::uninstall::remove_layers(old);
    crate::uninstall::remove_earlier_folder(install);
    remember_package_manager(options, &mut notes);
    if let Err(error) = register(install, &entries) {
        notes.push(format!("Rubylight could not be listed in Apps: {error:#}"));
    }
    secure_profile_retried(profile);
    refresh_entries(install, &mut notes);
    remember_driver_choice(profile, options.display_driver, options.gamepad_driver);
    if let Err(error) = crate::usbip::remember_answer(profile, options.usbip_answer) {
        notes.push(format!(
            "The USB audio and haptics driver choice could not be saved: {error:#}"
        ));
    }
    crate::update::record_installed(profile, &drivers_failed);
    notes.push(format!(
        "Rubylight was moved from {} and nothing uses that folder any more. Delete it once you no longer need anything in it.",
        old.display()
    ));
    drop(staging);
    Ok(Outcome {
        install: install.to_path_buf(),
        web_port: web_port(profile),
        side_by_side: service == host_service::SIDE_BY_SIDE,
        restart_needed,
        not_ready: left_disabled(options.start, service),
        notes,
    })
}

#[cfg(test)]
use driver_repair::*;
#[cfg(test)]
use drivers::*;
#[cfg(test)]
use profile::*;
#[cfg(test)]
use side_by_side::*;
#[cfg(test)]
use staging::*;
#[cfg(test)]
use std::net::{IpAddr, SocketAddr};
#[cfg(test)]
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod secure_profile_retry_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_profile_restriction_failure_retries_once_and_then_goes_on() {
        for succeeds_at in [1, 2, 3] {
            let attempts = Cell::new(0);
            secure_profile_retry_with(Path::new("profile"), |_| {
                attempts.set(attempts.get() + 1);
                if attempts.get() == succeeds_at {
                    Ok(())
                } else {
                    Err(anyhow!("denied"))
                }
            });
            assert_eq!(attempts.get(), succeeds_at.min(2));
        }
    }
}
