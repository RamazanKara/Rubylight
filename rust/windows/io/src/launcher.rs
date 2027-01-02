//! Opening the installed or portable Windows console and recovering its sign-in.

mod password;

use crate::text::to_wide;
use anyhow::{Context, Result, bail};
use butterpollo_config::config::Config;
use butterpollo_session::{migration, port_file};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ACCESS_DENIED},
        System::{Com::*, SystemInformation::GetSystemDirectoryW, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};
fn folder() -> Result<Option<PathBuf>> {
    // SAFETY: COM is initialised on this thread before any COM call and `_com` uninitialises it
    // once, after `dialog` and `item` drop; the display name is CoTaskMemAlloc'd and freed once.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                // SAFETY: this guard exists only after CoInitializeEx succeeded, so the
                // uninitialise is balanced.
                unsafe { CoUninitialize() }
            }
        }
        let _com = Com;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
        )?;
        dialog.SetTitle(w!("Select the Vibepollo or Apollo config folder"))?;
        if let Err(error) = dialog.Show(None) {
            if error.code() == windows::core::HRESULT(0x800704c7u32 as i32) {
                return Ok(None);
            }
            return Err(error.into());
        }
        let item = dialog.GetResult()?;
        let value = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        Ok(Some(PathBuf::from(path?)))
    }
}
pub fn show_error(error: &str) {
    show(error, MB_ICONERROR);
}
fn show(text: &str, icon: MESSAGEBOX_STYLE) {
    let text = to_wide(text);
    // SAFETY: `text` is NUL-terminated and outlives the modal call.
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Rubylight"), MB_OK | icon);
    }
}
fn status(port: u16, bind: Option<std::net::IpAddr>) -> Option<String> {
    let address = SocketAddr::new(bind.unwrap_or(std::net::IpAddr::from([127, 0, 0, 1])), port);
    let mut socket = TcpStream::connect_timeout(&address, Duration::from_millis(200)).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(400)))
        .ok()?;
    socket
        .set_write_timeout(Some(Duration::from_millis(400)))
        .ok()?;
    let request =
        format!("GET /serverinfo HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).ok()?;
    let mut text = String::new();
    socket.take(65536).read_to_string(&mut text).ok()?;
    Some(text)
}
/// What the launcher does about the installed service's state.
#[derive(Debug, PartialEq, Eq)]
enum ServiceNeed {
    /// It is running.
    Ready,
    /// It is starting; wait for it.
    Wait,
    /// It is stopped: offer to start it, with an elevation prompt.
    Offer,
    /// It is stopped and Windows would refuse to start it (disabled).
    Refuse,
    /// It is not running and setup is at work: starting it could disturb an update.
    SetupRuns,
}
fn service_need(
    state: windows_service::service::ServiceState,
    start_type: windows_service::service::ServiceStartType,
    setup_runs: bool,
) -> ServiceNeed {
    use windows_service::service::{ServiceStartType, ServiceState};
    match state {
        ServiceState::Running => ServiceNeed::Ready,
        _ if setup_runs => ServiceNeed::SetupRuns,
        ServiceState::StartPending | ServiceState::ContinuePending => ServiceNeed::Wait,
        _ if start_type == ServiceStartType::Disabled => ServiceNeed::Refuse,
        ServiceState::Stopped => ServiceNeed::Offer,
        _ => ServiceNeed::Refuse,
    }
}
/// The mutex every setup run holds until it ends (`rust/setup/src/system/setup_lock.rs`).
const SETUP_MUTEX: PCWSTR = w!("Global\\RubylightSetup");
/// Whether setup is updating, repairing or installing Rubylight, or its window is open.
fn setup_runs() -> bool {
    mutex_exists(SETUP_MUTEX)
}
/// Whether a process holds a mutex of this name open. Only administrators may open setup's, so
/// Windows refusing it says that it exists.
fn mutex_exists(name: PCWSTR) -> bool {
    // SAFETY: `name` is a static NUL-terminated literal; an opened handle is closed once.
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, name) } {
        Ok(mutex) => {
            // SAFETY: `mutex` was opened above and is not used again.
            let _ = unsafe { CloseHandle(mutex) };
            true
        }
        Err(error) => error.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}
/// Setup is at work, so Rubylight can't open now. No fault, and nothing to start.
#[derive(Debug)]
struct SetupRuns;
impl std::fmt::Display for SetupRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Rubylight is being updated or repaired, so it can't open yet.\n\nWait a few minutes, then open Rubylight again. If a Rubylight setup window is open, finish or close it first.",
        )
    }
}
impl std::error::Error for SetupRuns {}
/// Why the service is not running: setup at work, else `otherwise`.
fn not_running(otherwise: anyhow::Error) -> anyhow::Error {
    if setup_runs() {
        SetupRuns.into()
    } else {
        otherwise
    }
}
/// Ask whether to start the stopped service. False on "No".
fn ask_to_start() -> bool {
    // SAFETY: both strings are static NUL-terminated literals and the call is modal.
    let choice = unsafe {
        MessageBoxW(
            None,
            w!(
                "The Rubylight service is stopped.\n\nStart it now? Windows will ask for permission."
            ),
            w!("Rubylight"),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    choice == IDYES
}
/// Start the service through an elevated `sc.exe`. False if the user
/// cancelled the prompt or the start failed.
fn start_elevated() -> bool {
    /// `sc start` exits with this when the service is already running.
    const ALREADY_RUNNING: u32 = 1056;
    let mut folder = [0u16; 260];
    // SAFETY: the buffer is writable for its whole length.
    let length = unsafe { GetSystemDirectoryW(Some(&mut folder)) } as usize;
    if length == 0 || length >= folder.len() {
        return false;
    }
    let program = to_wide(&format!(
        "{}\\sc.exe",
        String::from_utf16_lossy(&folder[..length])
    ));
    let arguments = to_wide(&format!("start {}", crate::service::name()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points at outlive the calls; the process handle is
    // owned by this function and closed once.
    unsafe {
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(info.hProcess, 60_000);
        let mut code = 1;
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        read.is_ok() && (code == 0 || code == ALREADY_RUNNING)
    }
}
fn service_profile() -> Result<Option<PathBuf>> {
    use windows_service::{
        service::{ServiceAccess, ServiceStartType, ServiceState},
        service_manager::{ServiceManager, ServiceManagerAccess},
    };
    let program = std::env::current_exe()?;
    let package = program.parent().context("package directory unavailable")?;
    let manager = match ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    {
        Ok(manager) => manager,
        Err(_) => return Ok(None),
    };
    let service = match manager.open_service(
        crate::service::name(),
        ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS,
    ) {
        Ok(service) => service,
        // Setup has yet to register it again, or is removing it: only setup writes
        // `uninstall.exe`, so this is no portable copy to run here.
        Err(_) if package.join("uninstall.exe").is_file() && setup_runs() => {
            return Err(SetupRuns.into());
        }
        Err(_) => return Ok(None),
    };
    let config = service.query_config()?;
    let installed = config.executable_path;
    let expected = package.join("butterpollo-service.exe");
    if installed
        .to_string_lossy()
        .trim_matches('"')
        .eq_ignore_ascii_case(&expected.to_string_lossy())
    {
        let stopped = || {
            // Windows refuses to start a disabled service.
            anyhow::anyhow!(if config.start_type == ServiceStartType::Disabled {
                "The Rubylight service is disabled. In Windows Services, open Rubylight, set its startup type to Automatic, choose Apply, then Start. Then open Rubylight again."
            } else {
                "The Rubylight service is stopped. Start Rubylight in Windows Services, then open Rubylight again."
            })
        };
        match service_need(
            service.query_status()?.current_state,
            config.start_type,
            setup_runs(),
        ) {
            ServiceNeed::Ready => {}
            ServiceNeed::Refuse => return Err(not_running(stopped())),
            ServiceNeed::SetupRuns => return Err(SetupRuns.into()),
            need => {
                if need == ServiceNeed::Offer {
                    if !ask_to_start() {
                        return Err(stopped());
                    }
                    // An update may have started while the question was open.
                    if setup_runs() {
                        return Err(SetupRuns.into());
                    }
                    if !start_elevated() {
                        return Err(not_running(stopped()));
                    }
                }
                let deadline = Instant::now() + Duration::from_secs(30);
                loop {
                    match service.query_status()?.current_state {
                        ServiceState::Running => break,
                        ServiceState::Stopped => {
                            return Err(not_running(anyhow::anyhow!(
                                "The Rubylight service stopped again. Check logs\\service.log in {}.",
                                butterpollo_session::paths::installed_profile().display()
                            )));
                        }
                        _ if Instant::now() >= deadline => return Err(not_running(stopped())),
                        _ => std::thread::sleep(Duration::from_millis(250)),
                    }
                }
            }
        }
        return Ok(Some(butterpollo_session::paths::installed_profile()));
    }
    Ok(None)
}
/// What the launcher does once it knows what answers on the HTTP port.
#[derive(Debug, PartialEq, Eq)]
enum Launch {
    /// This profile's host answers: open its console.
    Open,
    /// Another host answers.
    Conflict,
    /// The installed service owns the profile and its host is not up yet.
    WaitForService,
    /// Nothing answers and nothing else will start it: run the host here.
    Spawn,
}
fn launch_plan(service_owned: bool, response: Option<&str>, marker: &str) -> Launch {
    match response {
        Some(response) if response.contains(marker) => Launch::Open,
        Some(_) => Launch::Conflict,
        None if service_owned => Launch::WaitForService,
        None => Launch::Spawn,
    }
}
/// The port of the installed host, waited for until `deadline`: a host that has not started since
/// its installation or update has not said it yet. One that couldn't say it is found on the default
/// port, if it `answers` there.
fn installed_config(
    profile: &Path,
    deadline: Instant,
    answers: impl Fn(u16) -> bool,
) -> Result<Config> {
    loop {
        let error = match port_file::read(profile) {
            Ok(config) => return Ok(config),
            Err(error) => error,
        };
        let usual = Config::parse("")?;
        if answers(usual.ports()?.http) {
            return Ok(usual);
        }
        if Instant::now() >= deadline {
            return Err(error.context(format!(
                "The Rubylight service is still starting. Open Rubylight again in a moment, or check logs\\service.log in {}",
                profile.display()
            )));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}
pub fn run(save_password: password::Save) -> Result<()> {
    if let Some(request) = password::request()? {
        return password::run(request, save_password);
    }
    match launch() {
        Err(error) if error.is::<SetupRuns>() => {
            show(&error.to_string(), MB_ICONINFORMATION);
            Ok(())
        }
        launched => launched,
    }
}
fn launch() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut directory = None;
    let mut import = None;
    let mut interactive = true;
    while let Some(arg) = args.next() {
        if arg == "--config-dir" {
            directory = Some(PathBuf::from(
                args.next().context("config directory required")?,
            ));
            interactive = false;
        } else if arg == "--import-config" {
            import = Some(PathBuf::from(
                args.next().context("existing profile folder required")?,
            ));
            interactive = false;
        } else {
            bail!("unknown start option: {}", arg.to_string_lossy());
        }
    }
    // The installed service runs the host (as SYSTEM) for its profile: the
    // launcher only waits for it and never starts a second host there.
    let mut service_owned = false;
    if interactive && let Some(service) = service_profile()? {
        directory = Some(service);
        interactive = false;
        service_owned = true;
    }
    let directory = match directory {
        Some(directory) => directory,
        None => butterpollo_session::paths::portable_profile()?,
    };
    let has_profile = directory.is_dir() && std::fs::read_dir(&directory)?.next().is_some();
    if !has_profile && import.is_none() && interactive {
        // SAFETY: both strings are static NUL-terminated literals and the call is modal.
        let choice = unsafe {
            MessageBoxW(
                None,
                w!(
                    "Bring your existing Vibepollo or Apollo settings, paired devices and library?\n\nYes: choose your old config folder and copy it into a new Rubylight profile.\nNo: start with a new profile.\n\nThe original profile is kept."
                ),
                w!("Welcome to Rubylight"),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        };
        if choice == IDCANCEL {
            return Ok(());
        }
        if choice == IDYES {
            let Some(mut source) = folder()? else {
                return Ok(());
            };
            if !source.join("sunshine.conf").is_file()
                && source.join("config/sunshine.conf").is_file()
            {
                source = source.join("config");
            }
            import = Some(source);
        }
    }
    if let Some(source) = import {
        migration::import(&source, &directory)?;
    }
    std::fs::create_dir_all(&directory)?;
    let marker = format!(
        "<RustHostProfile>{}</RustHostProfile>",
        migration::profile_id(&directory)
    );
    // An update or driver repair can come before the installed host's start.
    let deadline = Instant::now() + Duration::from_secs(90);
    let config = if service_owned {
        let answers = |port| status(port, None).is_some_and(|response| response.contains(&marker));
        installed_config(&directory, deadline, answers).map_err(not_running)?
    } else {
        Config::load(&directory.join("sunshine.conf"))?
    };
    let ports = config.ports()?;
    let bind = butterpollo_config::config::parse_console_bind(config.get("bind_address", ""));
    match launch_plan(service_owned, status(ports.http, bind).as_deref(), &marker) {
        Launch::Open => return crate::tray::open_web(ports.web, bind),
        Launch::Conflict => bail!(
            "Another streaming host is using port {}. Close Vibepollo or Apollo before starting Rubylight, or choose a different base port in sunshine.conf. Your settings have been preserved.",
            ports.http
        ),
        Launch::WaitForService => {
            // The service reports Running before its host answers.
            while Instant::now() < deadline {
                // The host says its port and bind address anew as it starts.
                let (ports, bind) = port_file::read(&directory)
                    .and_then(|config| {
                        let bind = butterpollo_config::config::parse_console_bind(
                            config.get("bind_address", ""),
                        );
                        Ok((config.ports()?, bind))
                    })
                    .unwrap_or((ports, bind));
                if status(ports.http, bind).is_some_and(|response| response.contains(&marker)) {
                    return crate::tray::open_web(ports.web, bind);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            return Err(not_running(anyhow::anyhow!(
                "The Rubylight service is still starting. Open https://{}:{} after startup, or check logs\\service.log in {}.",
                butterpollo_config::config::console_host(bind),
                ports.web,
                directory.display()
            )));
        }
        Launch::Spawn => {}
    }
    let executable = std::env::current_exe()?
        .parent()
        .context("package directory unavailable")?
        .join("butterpollo.exe");
    let assets = executable.parent().unwrap().join("assets/web");
    if !executable.is_file() || !assets.is_dir() {
        bail!("Extract the whole Rubylight package before opening Start Rubylight.exe.");
    }
    let mut child = Command::new(&executable)
        .arg("--config-dir")
        .arg(&directory)
        .arg("--assets")
        .arg(assets)
        .current_dir(executable.parent().unwrap())
        .creation_flags(0x08000000)
        .spawn()
        .context("starting Rubylight")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(response) = status(ports.http, bind)
            && response.contains(&marker)
        {
            return crate::tray::open_web(ports.web, bind);
        }
        if let Some(code) = child.try_wait()? {
            bail!(
                "Rubylight could not start ({code}). Check {} for the startup error.",
                config
                    .path("log_path", &directory, "logs/butterpollo.log")
                    .display()
            );
        }
        if Instant::now() >= deadline {
            bail!(
                "Rubylight is still starting. Open https://{}:{} after startup, or check {}.",
                butterpollo_config::config::console_host(bind),
                ports.web,
                directory.display()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_service::service::{ServiceStartType as Type, ServiceState as State};
    #[test]
    fn a_service_profile_never_gets_a_second_host() {
        let marker = "<RustHostProfile>abc</RustHostProfile>";
        let ours = format!("HTTP/1.1 200 OK\r\n\r\n{marker}");
        let other = "HTTP/1.1 200 OK\r\n\r\n<RustHostProfile>other</RustHostProfile>";
        for owned in [true, false] {
            assert_eq!(launch_plan(owned, Some(&ours), marker), Launch::Open);
            assert_eq!(launch_plan(owned, Some(other), marker), Launch::Conflict);
        }
        // The service reports Running before its host answers.
        assert_eq!(launch_plan(true, None, marker), Launch::WaitForService);
        assert_eq!(launch_plan(false, None, marker), Launch::Spawn);
    }
    #[test]
    fn the_installed_hosts_port_is_waited_for_until_it_is_said() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().to_owned();
        // Not a file, so it can't be read, like settings that are for administrators.
        std::fs::create_dir(path.join("sunshine.conf")).unwrap();
        let silent = |_| false;
        assert!(installed_config(&path, Instant::now(), silent).is_err());
        // Nor is one with a damaged port.
        std::fs::write(path.join("port.conf"), "port = 4\u{fffd}\n").unwrap();
        assert!(installed_config(&path, Instant::now(), silent).is_err());
        // It could not say its port, but answers on the usual one.
        let found = installed_config(&path, Instant::now(), |port| port == 47989).unwrap();
        assert_eq!(found.ports().unwrap().http, 47989);
        let host = std::thread::spawn({
            let path = path.clone();
            move || {
                std::thread::sleep(Duration::from_millis(300));
                let ports = butterpollo_config::config::Ports::from_base(48123);
                port_file::write(&path, &ports, None).unwrap();
            }
        });
        let config =
            installed_config(&path, Instant::now() + Duration::from_secs(30), silent).unwrap();
        assert_eq!(config.ports().unwrap().http, 48123);
        host.join().unwrap();
    }
    #[test]
    fn a_stopped_service_is_offered_a_start_unless_it_is_disabled() {
        for start_type in [Type::AutoStart, Type::OnDemand] {
            let need = |state| service_need(state, start_type, false);
            assert_eq!(need(State::Running), ServiceNeed::Ready);
            assert_eq!(need(State::Stopped), ServiceNeed::Offer);
            assert_eq!(need(State::StartPending), ServiceNeed::Wait);
            assert_eq!(need(State::StopPending), ServiceNeed::Refuse);
        }
        let disabled = |state| service_need(state, Type::Disabled, false);
        assert_eq!(disabled(State::Stopped), ServiceNeed::Refuse);
        assert_eq!(disabled(State::Running), ServiceNeed::Ready);
    }
    #[test]
    fn a_service_setup_stopped_is_never_offered_a_start() {
        for start_type in [Type::AutoStart, Type::OnDemand, Type::Disabled] {
            for state in [State::Stopped, State::StopPending, State::StartPending] {
                assert_eq!(
                    service_need(state, start_type, true),
                    ServiceNeed::SetupRuns,
                    "{state:?}"
                );
            }
            // A setup window that is only open keeps nobody from a host that runs.
            assert_eq!(
                service_need(State::Running, start_type, true),
                ServiceNeed::Ready
            );
        }
        let text = SetupRuns.to_string();
        assert!(text.contains("being updated"), "{text}");
        assert!(text.contains("open Rubylight again"), "{text}");
    }
    #[test]
    fn a_running_setup_is_known_by_the_mutex_it_holds() {
        const NAME: PCWSTR = w!("Local\\RubylightLauncherTestMutex");
        assert!(!mutex_exists(NAME));
        // SAFETY: the name is a static literal; the handle is closed once below.
        let held = unsafe { CreateMutexW(None, false, NAME) }.unwrap();
        assert!(mutex_exists(NAME));
        // SAFETY: `held` was created above and is not used again.
        unsafe { CloseHandle(held) }.unwrap();
        assert!(!mutex_exists(NAME), "a setup that ended or crashed");
        // The name setup gives it.
        let setup = include_str!("../../../setup/src/system/setup_lock.rs");
        // SAFETY: `SETUP_MUTEX` is a static NUL-terminated literal.
        let name = unsafe { SETUP_MUTEX.to_string() }.unwrap();
        assert!(setup.contains(&name.replace('\\', "\\\\")), "{name}");
    }
    #[test]
    fn status_sends_host_with_port_so_serverinfo_includes_profile() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let marker = "<RustHostProfile>profile-241</RustHostProfile>";
        let reply = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n<root>{marker}</root>");
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 256];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut chunk).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
            }
            socket.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        let response = status(port, None);
        let received = server.join().unwrap();
        assert!(
            received.contains(&format!("Host: 127.0.0.1:{port}\r\n")),
            "expected Host header with port, got {received:?}"
        );
        assert_eq!(launch_plan(true, response.as_deref(), marker), Launch::Open);
        assert_eq!(
            launch_plan(false, response.as_deref(), marker),
            Launch::Open
        );
    }
}
