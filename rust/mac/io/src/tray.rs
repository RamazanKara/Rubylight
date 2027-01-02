//! Menu bar bridge. The app owns AppKit's main thread and passes a private socket as stdin.
use anyhow::{Result, ensure};
pub use butterpollo_session::tray::{Action, status};
use butterpollo_session::tray::{Icon, QuitGame};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayChangeSummaryFlags, CGDisplayRegisterReconfigurationCallback,
    CGError,
};
use serde_json::{Value, json};
pub use status::WorkStatus;
use std::{
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::UnixStream,
    },
    path::PathBuf,
    sync::{
        Mutex, Once,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Instant,
};
pub const PAGE_ENTER_PIN: &str = "/devices?pair=pin";
pub const PAGE_PAIR_QR: &str = "/devices?pair=qr";
pub const PAGE_BACKUP: &str = "/troubleshoot#backup";
pub const PAGE_HOME: &str = "/";
pub const PAGE_UPDATES: &str = "/settings/pc#updates";

static DISPLAY_CHANGES: AtomicU64 = AtomicU64::new(0);

extern "C-unwind" fn display_reconfigured(
    _: CGDirectDisplayID,
    flags: CGDisplayChangeSummaryFlags,
    _: *mut std::ffi::c_void,
) {
    // CoreGraphics calls back before and after the change. Only publish the final layout.
    if !flags.contains(CGDisplayChangeSummaryFlags::BeginConfigurationFlag) {
        DISPLAY_CHANGES.fetch_add(1, Ordering::Release);
    }
}

pub fn display_changes() -> u64 {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        // SAFETY: the callback and its counter live for the process. It never uses the context.
        let result = unsafe {
            CGDisplayRegisterReconfigurationCallback(
                Some(display_reconfigured),
                std::ptr::null_mut(),
            )
        };
        if result != CGError::Success {
            tracing::warn!(?result, "Could not register for display changes");
        }
    });
    DISPLAY_CHANGES.load(Ordering::Acquire)
}

static MENU: Mutex<Option<mpsc::Sender<Value>>> = Mutex::new(None);
pub fn bundled() -> bool {
    std::env::var_os("RUBYLIGHT_MENU").is_some()
}
fn send(value: Value) -> Result<()> {
    if let Some(menu) = MENU.lock().unwrap().as_ref() {
        menu.send(value)?;
    } else {
        anyhow::bail!("Start Rubylight.app to use the menu bar")
    }
    Ok(())
}
pub fn notify(title: &str, text: &str) {
    let _ = try_notify(title, text);
}
pub fn notify_pairing(request: &str, title: &str, text: &str) {
    let _ = send(json!({"title":title,"text":text,"request":request}));
}
pub fn pairing_request_ended(request: &str) {
    let _ = send(json!({"remove":request}));
}
pub fn notify_guest_join(request: &str, title: &str, text: &str) {
    notify_pairing(request, title, text);
}
pub fn guest_join_ended(request: &str) {
    pairing_request_ended(request);
}
pub fn release_overdue_notices() {}
pub fn notices_due() -> Option<Instant> {
    None
}
pub fn try_notify(title: &str, text: &str) -> Result<()> {
    send(json!({"title":title,"text":text}))
}
pub fn launch_error(app: &str, code: u32, _game: Option<QuitGame>) {
    notify("Rubylight", &format!("{app} stopped with code {code}"));
}
pub fn show_app(icon: Icon, app: Option<(&str, QuitGame)>, summary: Option<&str>) {
    let _ = send(
        json!({"state":summary.map(str::to_owned).unwrap_or_else(||format!("{icon:?}")),
        "app":app.map(|a|a.0), "game":app.map(|(_,g)|format!("{} {}",g.generation,g.returns))}),
    );
}
pub fn show_workstation(_work: Option<WorkStatus>) {}
pub fn show_update(version: Option<&str>) {
    let _ = send(json!({"update":version}));
}
pub fn show_problem(problem: Option<&str>) {
    let _ = send(json!({"problem":problem}));
}
pub fn set_live_bitrate(bitrate: Option<status::LiveBitrate>) {
    static LAST: Mutex<Option<status::LiveBitrate>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if *last == bitrate {
        return;
    }
    *last = bitrate;
    let _ = send(json!({"bitrate": bitrate.map(bitrate_menu)}));
}

fn bitrate_menu(live: status::LiveBitrate) -> Value {
    use status::Item;
    let Item::Submenu { label, items } = status::bitrate_submenu(live) else {
        return Value::Null;
    };
    let choices = items
        .into_iter()
        .filter_map(|item| {
            let Item::Entry {
                action,
                label,
                enabled,
                checked,
            } = item
            else {
                return None;
            };
            let command = match action {
                Action::SetBitrateKbps(rate) => format!("rate {rate}"),
                Action::AdjustBitrateKbps(delta) => format!("adjust {delta}"),
                _ => return None,
            };
            Some(json!({"label":label,"command":command,"enabled":enabled,"checked":checked}))
        })
        .collect::<Vec<_>>();
    json!({"title":label,"choices":choices})
}

fn action(line: &str, hidden: bool) -> Option<Action> {
    Some(match line {
        "open" => Action::Open,
        "pair" => Action::PairDevice,
        "pin" => Action::EnterPin,
        "check" => Action::CheckUpdates,
        "update" => Action::ShowUpdate,
        "problem" => Action::ShowProblem,
        _ if hidden => return None,
        "backup" => Action::BackupSettings,
        "restore" => Action::RestoreSettings,
        "disconnect" => Action::StopSessions,
        _ if line.starts_with("rate ") => Action::SetBitrateKbps(line[5..].parse().ok()?),
        _ if line.starts_with("adjust ") => Action::AdjustBitrateKbps(line[7..].parse().ok()?),
        "restart" => Action::Restart,
        "quit" => Action::Quit,
        _ => {
            let (id, returns) = line.strip_prefix("game ")?.split_once(' ')?;
            Action::QuitApp(Some(QuitGame {
                generation: id.parse().ok()?,
                returns: returns.parse().ok()?,
            }))
        }
    })
}
pub struct Tray;
impl Drop for Tray {
    fn drop(&mut self) {
        MENU.lock().unwrap().take();
    }
}
impl Tray {
    pub fn new(icon: PathBuf, port: u16) -> Result<(Self, mpsc::Receiver<Action>)> {
        Self::new_options(icon, port, false)
    }
    pub fn new_options(
        _: PathBuf,
        _port: u16,
        hidden: bool,
    ) -> Result<(Self, mpsc::Receiver<Action>)> {
        ensure!(bundled(), "Start Rubylight.app to use the menu bar");
        let socket = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        socket.peer_addr()?;
        // Never give a game or helper a copy of the menu channel as its standard input.
        let null = std::fs::File::open("/dev/null")?;
        // SAFETY: null is open throughout dup2. The socket above already owns a separate fd.
        if unsafe { libc::dup2(null.as_raw_fd(), libc::STDIN_FILENO) } < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut writer = socket.try_clone()?;
        let (events, rx) = mpsc::channel();
        let (tx, messages) = mpsc::channel();
        std::thread::Builder::new()
            .name("menu-state".into())
            .spawn(move || {
                for message in messages {
                    if writeln!(writer, "{message}").is_err() {
                        break;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("menu-actions".into())
            .spawn(move || {
                for line in BufReader::new(socket).lines().map_while(Result::ok) {
                    if let Some(displays) = line.strip_prefix("displays ") {
                        rubylight_mac_display::display::headroom::told(displays);
                    } else if let Some(keys) = line.strip_prefix("keys ") {
                        crate::input::layout_told(keys);
                    } else if let Some(a) = action(&line, hidden)
                        && events.send(a).is_err()
                    {
                        return;
                    }
                }
                // The supervisor disappeared. Do not orphan a background host.
                let _ = events.send(Action::Quit);
            })?;
        *MENU.lock().unwrap() = Some(tx);
        send(json!({"hidden":hidden}))?;
        Ok((Self, rx))
    }
}
pub fn setup(port: u16, config: &butterpollo_config::config::Config) {
    settings_saved(config);
    let _ = send(json!({"port":port}));
}
/// Whether the menu's Review permissions has to ask for control of the Mac too.
pub fn settings_saved(config: &butterpollo_config::config::Config) {
    let _ = send(json!({"input":crate::permission::needs_input(config)}));
}
pub fn open_web(port: u16, bind: Option<std::net::IpAddr>) -> Result<()> {
    open_web_page(port, PAGE_HOME, bind)
}
pub fn open_web_page(port: u16, page: &str, bind: Option<std::net::IpAddr>) -> Result<()> {
    let url = console_url(port, page, bind)?;
    ensure!(
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status()?
            .success(),
        "Could not open the console"
    );
    Ok(())
}
fn console_url(port: u16, page: &str, bind: Option<std::net::IpAddr>) -> Result<String> {
    ensure!(page.starts_with('/'), "Invalid console page");
    Ok(butterpollo_config::config::console_url(bind, port, page))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_changes_count_completed_reconfigurations_only() {
        let before = DISPLAY_CHANGES.load(Ordering::Acquire);
        display_reconfigured(
            1,
            CGDisplayChangeSummaryFlags::BeginConfigurationFlag,
            std::ptr::null_mut(),
        );
        assert_eq!(DISPLAY_CHANGES.load(Ordering::Acquire), before);
        display_reconfigured(
            1,
            CGDisplayChangeSummaryFlags::SetModeFlag,
            std::ptr::null_mut(),
        );
        assert_eq!(
            DISPLAY_CHANGES.load(Ordering::Acquire),
            before.wrapping_add(1)
        );
    }

    #[test]
    fn launcher_opens_the_configured_local_console() {
        assert_eq!(
            console_url(47990, PAGE_HOME, None).unwrap(),
            "https://localhost:47990/"
        );
        assert_eq!(
            console_url(47990, PAGE_HOME, Some("192.168.1.5".parse().unwrap())).unwrap(),
            "https://192.168.1.5:47990/"
        );
        assert_eq!(
            console_url(47990, PAGE_HOME, Some("fd00::5".parse().unwrap())).unwrap(),
            "https://[fd00::5]:47990/"
        );
        assert_eq!(
            console_url(47990, PAGE_HOME, Some("127.0.0.1".parse().unwrap())).unwrap(),
            "https://localhost:47990/"
        );
        assert!(console_url(47990, "https://example.com", None).is_err());
    }
    #[test]
    fn bitrate_commands_round_trip_and_respect_hidden_controls() {
        let menu = bitrate_menu(status::LiveBitrate {
            current_kbps: 20_000,
            ceiling_kbps: 50_000,
        });
        let rows = menu["choices"].as_array().unwrap();
        assert!(
            rows.iter()
                .any(|r| r["checked"] == true && r["command"] == "rate 20000")
        );
        for row in rows {
            let cmd = row["command"].as_str().unwrap();
            assert!(action(cmd, false).is_some());
            assert!(action(cmd, true).is_none());
        }
    }
    #[test]
    fn menu_preserves_the_displayed_game_and_hidden_controls() {
        let line = "game 00000000-0000-0000-0000-000000000001 2";
        assert!(matches!(
            action(line, false),
            Some(Action::QuitApp(Some(QuitGame { returns: 2, .. })))
        ));
        for command in [line, "quit", "disconnect", "restart", "game"] {
            assert_eq!(action(command, true), None);
        }
        assert_eq!(action("pair", true), Some(Action::PairDevice));
        assert_eq!(action("check", false), Some(Action::CheckUpdates));
    }
}
