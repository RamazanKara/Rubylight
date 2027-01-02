//! `butterpollo-start`: starts the host, or opens the console of the one that runs.
use anyhow::{Context, Result};
use std::{
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};

pub fn show_error(error: &str) {
    if crate::tray::try_notify("Rubylight could not start", error).is_err() {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "Rubylight could not start: {error}");
    }
}

fn answers(port: u16, bind: Option<std::net::IpAddr>) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::new(bind.unwrap_or(std::net::IpAddr::from([127, 0, 0, 1])), port),
        Duration::from_millis(300),
    )
    .is_ok()
}

pub fn run() -> Result<()> {
    let config = butterpollo_session::paths::portable_profile()?;
    let loaded = butterpollo_config::config::Config::load(&config.join("sunshine.conf")).ok();
    let port = loaded.as_ref().and_then(|c| c.port().ok()).unwrap_or(47989);
    let bind = loaded
        .as_ref()
        .and_then(|c| butterpollo_config::config::parse_console_bind(c.get("bind_address", "")));
    let console = port.checked_add(1).context("invalid console port")?;
    if !answers(console, bind) {
        let program = std::env::current_exe()?.with_file_name("butterpollo");
        crate::process::Process::spawn_detached(
            &program,
            &["--config-dir".into(), config.clone().into_os_string()],
            crate::process::Target::User { elevated: false },
        )
        .context("start butterpollo")?;
        let end = Instant::now() + Duration::from_secs(20);
        while !answers(console, bind) {
            anyhow::ensure!(
                Instant::now() < end,
                "the host did not answer on port {console}; see its log in {}",
                config.display()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    crate::tray::open_web(console, bind)
}
