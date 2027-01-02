//! The Windows service and the host. The service itself is its own crate
//! (rust/service), which stays the same from release to release; it runs the
//! host as SYSTEM in the console session and hands it the duties whose code
//! changes with the host, as `butterpollo.exe` tasks (rust/host/src/service_tasks.rs).
//! Here: the names both sides share, and putting back what Nucleus Co-op left.

use anyhow::Result;
use butterpollo_session::installed_by::{self, PackageManager};
use std::path::{Path, PathBuf};

/// Only for the uninstaller's short-lived audio process. Its linked
/// libraries are already loaded. Later loads by name must use System32.
pub fn restrict_recovery_dll_search() -> Result<()> {
    use windows::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };
    // SAFETY: the flag is supported and there are no pointer arguments.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)? };
    Ok(())
}

/// The service's name in a normal installation, as in
/// rust/service/src/supervisor.rs.
pub const NAME: &str = butterpollo_session::host_service::DEFAULT;
/// The service this PC's Rubylight runs as, which setup recorded; a lost record
/// does not hand the launcher the other host's service.
pub fn name() -> &'static str {
    use butterpollo_session::host_service;
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    host_service::service_named(
        crate::steam::registry_string(HKEY_LOCAL_MACHINE, host_service::KEY, host_service::VALUE)
            .as_deref(),
        program,
    )
}
/// What a service runs, as Windows has it registered.
fn program(service: &str) -> Option<PathBuf> {
    use butterpollo_session::host_service;
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    crate::steam::registry_string(
        HKEY_LOCAL_MACHINE,
        &host_service::service_key(service),
        host_service::IMAGE_PATH,
    )
    .map(|image| host_service::image_program(&image))
}
/// Whether the Rubylight in `package` is the installed one, which keeps its
/// settings in the service's profile, and not a portable copy: Windows starts
/// the service from there, or setup put its uninstaller there.
pub fn installed_in(package: &Path) -> bool {
    installed_with(package, program(name()).as_deref())
}
/// Password recovery requires the service registration itself. Setup's
/// uninstaller alone is enough only for identifying a package during repair.
pub(crate) fn registered_in(package: &Path) -> bool {
    holds_service(package, program(name()).as_deref())
}
fn installed_with(package: &Path, service: Option<&Path>) -> bool {
    holds_service(package, service) || package.join("uninstall.exe").is_file()
}
/// Whether the program of the installed `service` lies in `folder`.
fn holds_service(folder: &Path, service: Option<&Path>) -> bool {
    service
        .filter(|service| butterpollo_session::host_service::our_service(service))
        .and_then(Path::parent)
        .is_some_and(|service| same_folder(service, folder))
}
fn same_folder(a: &Path, b: &Path) -> bool {
    std::fs::canonicalize(a)
        .ok()
        .zip(std::fs::canonicalize(b).ok())
        .is_some_and(|(a, b)| a == b)
}
/// The package manager that installed this copy. `installed`: it runs from the installation setup
/// recorded; a portable copy may only be Scoop's, whatever else is on the PC.
pub fn package_manager(installed: bool) -> Option<PackageManager> {
    use butterpollo_session::host_service;
    if installed {
        return crate::steam::registry_string(
            windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
            host_service::KEY,
            installed_by::VALUE,
        )
        .and_then(|name| PackageManager::parse(&name));
    }
    let program = std::env::current_exe().ok()?;
    installed_by::scoop(program.parent()?).then_some(PackageManager::Scoop)
}
/// The version whose drivers need a restart of Windows, which setup noted; gone once it restarted.
pub fn restart_pending() -> Option<String> {
    use butterpollo_session::host_service;
    crate::steam::registry_string(
        windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        host_service::RESTART_KEY,
        host_service::RESTART_VALUE,
    )
}
/// Whether the USB driver is among them.
pub(crate) fn usb_restart_pending() -> bool {
    noted(butterpollo_session::host_service::RESTART_USB)
}
/// Beside [`RESTART_KEY`](butterpollo_session::host_service::RESTART_KEY)'s other values after a first
/// installation of the USB driver that works without the restart its installer asks for: until Windows
/// restarted, that is still the first thing to try when a USB device does not appear.
pub(crate) const RESTART_USB_MAY_HELP: &str = "UsbMayHelp";
/// Whether the USB driver works, but a restart is the first thing to try if a device does not appear.
pub(crate) fn usb_restart_may_help() -> bool {
    noted(RESTART_USB_MAY_HELP)
}
fn noted(value: &str) -> bool {
    crate::steam::registry_string(
        windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        butterpollo_session::host_service::RESTART_KEY,
        value,
    )
    .is_some()
}
/// Notes until Windows restarted, as the host may restart before, that it has to for the USB driver
/// (`RESTART_USB`) or that this may help ([`RESTART_USB_MAY_HELP`]).
pub(crate) fn note_usb_restart(what: &str) -> anyhow::Result<()> {
    use butterpollo_session::host_service;
    use windows::{
        Win32::System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_OPTION_VOLATILE,
            REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
        },
        core::PCWSTR,
    };
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    // Rubylight's own key first: Windows takes no lasting record under one that goes.
    for (path, kept, value) in [
        (host_service::KEY, REG_OPTION_NON_VOLATILE, None),
        (host_service::RESTART_KEY, REG_OPTION_VOLATILE, Some(what)),
    ] {
        let path = wide(path);
        let mut key = HKEY::default();
        // SAFETY: the strings are NUL-terminated and outlive the calls, and the key is closed once.
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(path.as_ptr()),
                None,
                None,
                kept,
                KEY_WRITE,
                None,
                &mut key,
                None,
            )
            .ok()?;
            let written = value.map(|name| {
                let name = wide(name);
                RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(b"1\0\0\0"))
            });
            let _ = RegCloseKey(key);
            written.map_or(Ok(()), |status| status.ok())?;
        }
    }
    Ok(())
}
/// Whether this process, working on `profile`, is the installed service's own host. Beside setup
/// only that host may change what belongs to the whole PC, such as a driver's settings: a test host
/// may run as SYSTEM too, but from another folder or with another profile. In doubt it is not.
pub fn is_installed_host(profile: &Path) -> bool {
    crate::process::is_system()
        && std::env::current_exe().is_ok_and(|host| {
            runs_for_service(
                &host,
                program(name()).as_deref(),
                profile,
                &butterpollo_session::paths::installed_profile(),
            )
        })
}
/// `host` lies beside the program of the installed `service` and works on the `installed` profile.
fn runs_for_service(host: &Path, service: Option<&Path>, profile: &Path, installed: &Path) -> bool {
    host.parent()
        .is_some_and(|folder| holds_service(folder, service))
        && same_folder(profile, installed)
}
/// The exit code with which the host asks the service to start it again at
/// once, as in rust/service/src/supervisor.rs.
pub const RESTART_EXIT_CODE: u32 = 75;
/// The exit code with which a supervised host leaves after it shut down for the end of its
/// Windows session: the code Windows gives a process it ends with the session
/// (DBG_TERMINATE_PROCESS), so the service starts the next session's host exactly as when
/// Windows had ended this one (rust/service/src/supervisor.rs). An exit code of 0 would stop
/// the service.
pub const SESSION_ENDED_EXIT_CODE: u32 = windows::Win32::Foundation::DBG_TERMINATE_PROCESS.0 as u32;

/// Put back the compatibility settings a Nucleus Co-op session left for the
/// user at the console when its host stopped mid-session
/// (`nucleus::layers`): a host the service runs does it as it starts, and the
/// service has the host do it as the user signs in. A session of theirs that
/// runs keeps its own.
/// Whether nothing failed; each failure is logged.
pub fn restore_nucleus_layers(config: &std::path::Path) -> bool {
    // The host's settings file, for nucleus_path.
    let configured = match butterpollo_config::config::Config::load(&config.join("sunshine.conf")) {
        Ok(config) => config
            .nucleus_path()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "Co-op helper: the settings did not load, so the compatibility settings an earlier session changed were not put back");
            return false;
        }
    };
    // From every folder a session may have used, whether or not Nucleus
    // still runs from it: a user is never left with changed settings.
    let mut restored = true;
    for folder in
        crate::nucleus::install::left_in(&butterpollo_session::paths::data_root(), &configured)
    {
        let folder = match folder {
            Ok(folder) => folder,
            Err(error) => {
                tracing::error!(error = %format!("{error:#}"), "Co-op helper: the settings an earlier session changed were not put back");
                restored = false;
                continue;
            }
        };
        restored &= restore_nucleus_settings(&folder);
        restored &= restore_layers_at_console(&folder);
    }
    restored
}

/// [`crate::nucleus::layers::restore_at_console`] in `folder`, logged.
/// Whether nothing failed.
fn restore_layers_at_console(folder: &crate::nucleus::install::Left) -> bool {
    use crate::nucleus::layers::AtConsole;
    match crate::nucleus::layers::restore_at_console(folder.folder()) {
        Ok(AtConsole::Done) => {}
        Ok(AtConsole::Busy) => tracing::info!(
            "Co-op helper: a session runs for the user at the console and puts its compatibility settings back itself"
        ),
        Ok(AtConsole::NoUser { why, waiting }) => {
            if !waiting.is_empty() {
                let files = waiting
                    .iter()
                    .map(|file| file.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                tracing::warn!(
                    why,
                    files,
                    "Co-op helper: compatibility settings an earlier session changed wait for their user to sign in at the console"
                );
            }
        }
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "Co-op helper: the compatibility settings an earlier session changed were not put back");
            return false;
        }
    }
    true
}

/// Put back the user's Nucleus Co-op settings a session changed in `folder`
/// when its host stopped mid-session ([`nucleus_settings_left`]). Whether
/// nothing failed.
fn restore_nucleus_settings(folder: &crate::nucleus::install::Left) -> bool {
    match nucleus_settings_left(folder.folder(), crate::nucleus::session::running) {
        Ok(Some(0)) => {}
        Ok(None) => tracing::info!(
            "The co-op helper runs or a session holds its settings; they are put back when it ends or before the next"
        ),
        Ok(Some(changed)) => tracing::info!(
            changed,
            "Co-op helper: the settings an earlier session changed are back"
        ),
        Err(error) => {
            tracing::error!(
                error = %format!("{error:#}"),
                "Co-op helper: the settings an earlier session changed were not put back"
            );
            return false;
        }
    }
    true
}

/// [`crate::nucleus::files::restore_settings_left`] in the Nucleus Co-op at
/// `folder`, unless it runs (`running`): a session's own puts them back as
/// it ends. None when skipped, as also while a session holds the lock.
fn nucleus_settings_left(
    folder: &std::path::Path,
    running: impl FnOnce() -> Result<Option<u32>>,
) -> Result<Option<usize>> {
    if let Some(pid) = running()? {
        tracing::info!(pid, "The co-op helper runs");
        return Ok(None);
    }
    crate::nucleus::files::restore_settings_left(folder)
}

/// Only change the start type. Manual start still lets the launcher start
/// the service, and setup preserves it when updating the executable path.
pub fn autostart(change: Option<bool>) -> Result<Option<bool>> {
    use windows::Win32::System::Services::{
        ChangeServiceConfigW, ENUM_SERVICE_TYPE, SC_HANDLE, SERVICE_AUTO_START,
        SERVICE_DEMAND_START, SERVICE_ERROR, SERVICE_NO_CHANGE,
    };
    use windows::core::PCWSTR;
    use windows_service::{
        service::{ServiceAccess, ServiceStartType},
        service_manager::{ServiceManager, ServiceManagerAccess},
    };
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(
        name(),
        ServiceAccess::QUERY_CONFIG | ServiceAccess::CHANGE_CONFIG,
    )?;
    let read = || -> Result<_> {
        Ok(match service.query_config()?.start_type {
            ServiceStartType::AutoStart => Some(true),
            ServiceStartType::OnDemand => Some(false),
            _ => None,
        })
    };
    let current = read()?;
    if let (Some(old), Some(new)) = (current, change)
        && old != new
    {
        // SAFETY: service owns the live handle throughout the call. Null pointer
        // parameters leave the account, command, dependencies and name untouched.
        unsafe {
            ChangeServiceConfigW(
                SC_HANDLE(service.raw_handle()),
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                if new {
                    SERVICE_AUTO_START
                } else {
                    SERVICE_DEMAND_START
                },
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                PCWSTR::null(),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )?;
        }
        return read();
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_portable_copy_is_not_the_installed_one() {
        let root = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            folder
        };
        let (installed, portable) = (folder("Rubylight"), folder("Portable"));
        let service = installed.join("butterpollo-service.exe");
        assert!(super::installed_with(&installed, Some(&service)));
        assert!(!super::installed_with(&portable, Some(&service)));
        assert!(!super::installed_with(&portable, None));
        // Another host's service in the same folder says nothing.
        let other = installed.join("sunshinesvc.exe");
        assert!(!super::installed_with(&installed, Some(&other)));
        // Setup is registering the service again.
        std::fs::write(installed.join("uninstall.exe"), "").unwrap();
        assert!(super::installed_with(&installed, None));
    }
    /// A side-by-side installation's launcher must not query or start
    /// `ApolloService`, which is the other host's there.
    #[test]
    fn the_launcher_asks_for_the_recorded_service() {
        let launcher = include_str!("launcher.rs");
        assert!(!launcher.contains("service::NAME"));
        assert_eq!(launcher.matches("crate::service::name()").count(), 2);
    }
    /// With the record lost, `name()` falls back as setup does: it reads what
    /// the service runs, so nothing here can name the other host's service.
    #[test]
    fn the_launchers_name_survives_a_lost_record() {
        let code = include_str!("service.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert!(code.contains("host_service::service_named("));
        assert!(!code.contains("host_service::from_record("));
    }
    /// Only folders of its own: no service, no registry.
    #[test]
    fn only_the_installed_services_host_counts_as_installed() {
        let root = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let folder = root.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        };
        let (program_files, package) = (folder("Rubylight"), folder("package"));
        let (installed, test) = (folder("data/config"), folder("test/config"));
        let service = program_files.join("butterpollo-service.exe");
        let decide = |folder: &Path, service: Option<&Path>, profile: &Path| {
            runs_for_service(
                &folder.join("butterpollo.exe"),
                service,
                profile,
                &installed,
            )
        };
        assert!(decide(&program_files, Some(&service), &installed));
        // A test host: an unpacked package, a profile of its own, or both.
        assert!(!decide(&package, Some(&service), &installed));
        assert!(!decide(&program_files, Some(&service), &test));
        assert!(!decide(&package, Some(&service), &test));
        // No service, another program's service, and a profile that isn't there.
        assert!(!decide(&program_files, None, &installed));
        let other = program_files.join("sunshinesvc.exe");
        assert!(!decide(&program_files, Some(&other), &installed));
        assert!(!decide(
            &program_files,
            Some(&service),
            &root.path().join("none")
        ));
    }
    #[test]
    fn nucleus_settings_are_put_back_only_with_neither_nucleus_nor_a_session() {
        use butterpollo_session::nucleus::profile::Forced;
        let nucleus = tempfile::tempdir().unwrap();
        let folder = nucleus.path();
        let settings = folder.join("Settings.ini");
        // What a host that stopped mid-session left.
        let left = || {
            std::fs::write(&settings, "[Dev]\r\nShowFavoriteOnly=False\r\n").unwrap();
            let forced = [Forced {
                section: "Dev".into(),
                key: "ShowFavoriteOnly".into(),
                before: b"True".to_vec(),
                forced: b"False".to_vec(),
            }];
            std::fs::write(
                folder.join("Rubylight-settings.json"),
                serde_json::to_vec(&forced).unwrap(),
            )
            .unwrap();
        };
        let favourites = || std::fs::read_to_string(&settings).unwrap();
        left();
        // Nucleus Co-op runs: nothing is read or put back.
        let running = || Ok(Some(42));
        assert_eq!(nucleus_settings_left(folder, running).unwrap(), None);
        assert!(favourites().contains("ShowFavoriteOnly=False"));
        // A session starting holds the lock until it ends.
        let session = crate::nucleus::files::write_settings(folder).unwrap();
        left();
        assert_eq!(nucleus_settings_left(folder, || Ok(None)).unwrap(), None);
        assert!(favourites().contains("ShowFavoriteOnly=False"));
        drop(session);
        left();
        assert_eq!(nucleus_settings_left(folder, || Ok(None)).unwrap(), Some(1));
        assert!(favourites().contains("ShowFavoriteOnly=True"));
        assert!(!folder.join("Rubylight-settings.json").exists());
        // A failed look at the processes is an error, not a restore.
        left();
        let error = nucleus_settings_left(folder, || anyhow::bail!("denied")).unwrap_err();
        assert_eq!(error.to_string(), "denied");
        assert!(favourites().contains("ShowFavoriteOnly=False"));
    }
    #[test]
    fn an_unreadable_settings_file_is_a_failed_restore() {
        let profile = tempfile::tempdir().unwrap();
        // A folder where the settings file belongs cannot be read as one.
        std::fs::create_dir(profile.path().join("sunshine.conf")).unwrap();
        assert!(!restore_nucleus_layers(profile.path()));
    }
    #[test]
    fn the_service_looks_for_the_drivers_own_devices() {
        // The service reads Plug and Play itself, without this crate: its table of each
        // driver's interface (first) and hardware ID must name the drivers' own.
        let driver = include_str!("../../../service/src/driver.rs");
        let guid = |variant: &str| {
            let at = format!("Self::{variant} => GUID::from_u128(0x");
            let digits = driver
                .split_once(at.as_str())
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0;
            u128::from_str_radix(&digits.replace('_', ""), 16).unwrap()
        };
        assert_eq!(
            guid("Display"),
            rubylight_vdisplay_proto::INTERFACE_GUID_U128
        );
        assert_eq!(
            guid("Gamepad"),
            rubylight_vgamepad_proto::protocol::DEVICE_INTERFACE_GUID
        );
        for (variant, id) in [
            ("Display", rubylight_vdisplay_proto::HARDWARE_ID),
            (
                "Gamepad",
                rubylight_vgamepad_proto::protocol::ROOT_HARDWARE_ID,
            ),
        ] {
            assert!(
                driver.contains(&format!("Self::{variant} => r\"{id}\",")),
                "{id}"
            );
        }
    }
}
