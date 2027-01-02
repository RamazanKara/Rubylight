//! `butterpollo-start`: starts the host, or opens the console of the one that runs.
use anyhow::{Context, Result};
use std::{
    net::{SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::Path,
    time::{Duration, Instant},
};

/// The base ports beside another streaming host, in turn: the ones Windows' setup takes
/// (rust/setup/src/install/side_by_side.rs). Nightjar asks the first two for an address typed
/// without a port.
const BESIDE: [u16; 6] = [48589, 48689, 48789, 48889, 48989, 49089];
/// `webrtc_port`'s offset from the base port; the media ports follow it.
const WEBRTC_OFFSET: u16 = 30;
/// Shown beside the browser's own page about it: no company vouches for this PC's certificate.
const BROWSER_WARNS: &str = "Your browser warns once, because this page comes from your own PC. Choose Advanced, then continue to localhost.";

pub fn show_error(error: &str) {
    if crate::tray::try_notify("Rubylight setup", error).is_err() {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "Rubylight setup failed. {error}");
    }
}

fn answers(port: u16, bind: Option<std::net::IpAddr>) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::new(bind.unwrap_or(std::net::IpAddr::from([127, 0, 0, 1])), port),
        Duration::from_millis(300),
    )
    .is_ok()
}

fn check_available(ports: &butterpollo_config::config::Ports) -> Result<()> {
    for busy in [ports.web, ports.https, ports.http, ports.rtsp] {
        anyhow::ensure!(
            !answers(busy, None),
            "TCP port {busy} is already in use. Run ss -ltnp 'sport = :{busy}', stop the other host, then run rubylight-start."
        );
    }
    Ok(())
}

/// Whether no program holds `port`, on TCP or UDP.
fn free(port: u16) -> bool {
    let any = SocketAddr::from(([0, 0, 0, 0], port));
    TcpListener::bind(any).is_ok() && UdpSocket::bind(any).is_ok()
}

/// The settings of a first start beside another streaming host, with the base port they choose: the
/// first range nobody uses, and a name that tells the two hosts apart on a device.
fn settings_beside(free: impl Fn(u16) -> bool, pc: Option<String>) -> Option<(u16, String)> {
    let base = BESIDE
        .into_iter()
        .find(|base| (base - 5..=base + WEBRTC_OFFSET + 5).all(&free))?;
    let name = pc.map_or("Rubylight".to_owned(), |pc| format!("{pc} (Rubylight)"));
    let webrtc = base + WEBRTC_OFFSET;
    let settings = format!(
        "port = {base}\nwebrtc_port = {webrtc}\nwebrtc_media_port = {}\nsunshine_name = {name}\n",
        webrtc + 1
    );
    Some((base, settings))
}

/// Makes the new profile, for this user alone, with its first settings.
fn write_first_settings(profile: &Path, settings: &str) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(profile)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(profile.join("sunshine.conf"))?;
    std::io::Write::write_all(&mut file, settings.as_bytes())?;
    Ok(())
}

/// Starts the installed service. The `first` time it also turns on its start with the desktop,
/// as the Windows setup does; whoever turns that off keeps it off.
fn start_service(first: bool) -> bool {
    let systemctl = |arguments: &[&str]| {
        std::process::Command::new("systemctl")
            .arg("--user")
            .args(arguments)
            .status()
            .is_ok_and(|status| status.success())
    };
    // The package may be newer than this desktop session, which then doesn't know the unit yet.
    systemctl(&["daemon-reload"]);
    if first {
        systemctl(&["enable", "rubylight.service"]);
    }
    systemctl(&["start", "rubylight.service"])
}

pub fn run() -> Result<()> {
    let config = butterpollo_session::paths::portable_profile()?;
    let loaded = butterpollo_config::config::Config::load(&config.join("sunshine.conf")).ok();
    let mut port = loaded.as_ref().and_then(|c| c.port().ok()).unwrap_or(47989);
    let bind = loaded
        .as_ref()
        .and_then(|c| butterpollo_config::config::parse_console_bind(c.get("bind_address", "")));
    let first = !config.exists();
    let mut notice = BROWSER_WARNS.to_owned();
    // On first use a listener cannot be ours. Opening another host's setup
    // page would ask the user to set a password on the wrong service. So both
    // run side by side, each with its own ports.
    if first && let Err(busy) = check_available(&butterpollo_config::config::Ports::from_base(port))
    {
        let (beside, settings) = settings_beside(free, crate::net::host_name()).ok_or(busy)?;
        write_first_settings(&config, &settings)
            .with_context(|| format!("could not write to {}", config.display()))?;
        port = beside;
        notice = format!(
            "Another streaming host runs on this PC, so Rubylight uses its own ports. Its console is https://{}:{}/. {BROWSER_WARNS}",
            butterpollo_config::config::console_host(bind),
            port + 1
        );
    }
    let console = port.checked_add(1).context("invalid console port")?;
    if first || !answers(console, bind) {
        let program = std::env::current_exe()?.with_file_name("butterpollo");
        // A portable copy with its own profile must never start the installed service.
        let unit = crate::service::is_installed_host(&config) && start_service(first);
        if !unit {
            crate::process::Process::spawn_detached(
                &program,
                &["--config-dir".into(), config.clone().into_os_string()],
                crate::process::Target::User { elevated: false },
            )
            .context(
                "Rubylight could not start. Run rubylight in a terminal on this desktop to see why",
            )?;
        }
        let end = Instant::now() + Duration::from_secs(20);
        while !answers(console, bind) {
            if Instant::now() >= end {
                if unit {
                    anyhow::bail!(
                        "The host did not answer on port {console}. Run journalctl --user -u rubylight.service -b -n 30 to see why."
                    );
                }
                anyhow::bail!(
                    "The host did not answer on port {console}. Check {}/logs/butterpollo.log.",
                    config.display()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if first && crate::tray::try_notify("Rubylight", &notice).is_err() {
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "{notice}");
    }
    crate::tray::open_web(console, bind).with_context(|| {
        format!(
            "Rubylight is running. Open {} in a browser on this PC",
            butterpollo_config::config::console_url(bind, console, crate::tray::PAGE_HOME)
        )
    })
}

#[test]
fn first_start_reports_the_occupied_console_before_opening_a_browser() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut ports = butterpollo_config::config::Ports::from_base(47989);
    ports.web = port;
    let message = check_available(&ports).unwrap_err().to_string();
    assert!(message.contains(&format!("ss -ltnp 'sport = :{port}'")));
}

#[test]
fn beside_another_host_the_first_start_takes_free_ports_and_a_name_of_its_own() -> Result<()> {
    // Something else already has a port of the first range.
    let (base, settings) = settings_beside(|port| port != 48598, Some("couch".into())).unwrap();
    assert_eq!(base, 48689);
    let profile = tempfile::tempdir()?;
    let profile = profile.path().join("rubylight");
    write_first_settings(&profile, &settings)?;
    let config = butterpollo_config::config::Config::load(&profile.join("sunshine.conf"))?;
    assert_eq!(config.port()?, 48689);
    assert_eq!(config.get("sunshine_name", ""), "couch (Rubylight)");
    assert_eq!(config.get("webrtc_port", ""), "48719");
    // Only this user reads it, and a profile that is there is never written over.
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&profile), 0o700);
    assert_eq!(mode(&profile.join("sunshine.conf")), 0o600);
    assert!(write_first_settings(&profile, "port = 1\n").is_err());
    // No range is free: the message names the port that is taken, as before.
    assert!(settings_beside(|_| false, None).is_none());
    // A port held on any address is not free.
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    assert!(!free(listener.local_addr()?.port()));
    Ok(())
}
