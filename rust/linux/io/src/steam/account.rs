//! Steam account selection in this login. The shared policy handles busy clients, the
//! original account's journal and restoration. Only the choice flags in loginusers.vdf change.
use crate::process::{self, Target};
use anyhow::{Context, Result, ensure};
use butterpollo_session::steam::{
    Process, Vdf,
    accounts::{self, switch::Client},
};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// Maximum tail of `logs/connection_log.txt` inspected when `ActiveProcess` is absent.
const MAX_LOG_TAIL: u64 = 256 * 1024;

pub fn installation() -> Option<PathBuf> {
    super::roots()
        .into_iter()
        .find(|root| root.join("config/loginusers.vdf").is_file())
}

pub fn user() -> Option<String> {
    process::user_sid()
}

pub fn list(root: &Path) -> Option<String> {
    let bytes = super::read_user_artwork(&root.join("config/loginusers.vdf"), 1024 * 1024)?;
    String::from_utf8(bytes).ok()
}

pub fn automatic() -> String {
    installation()
        .and_then(|root| {
            accounts::accounts(&list(&root)?)
                .ok()?
                .into_iter()
                .find(|account| account.chosen)
                .map(|account| account.login)
        })
        .unwrap_or_default()
}

/// Never infer the running account from a saved sign-in preference. A client with no
/// live status, or a stale pid after a crash, cannot be asked to close.
fn registry_path(home: &Path, root: &Path) -> PathBuf {
    if root.starts_with(home.join(".var/app/com.valvesoftware.Steam")) {
        home.join(".var/app/com.valvesoftware.Steam/.steam/registry.vdf")
    } else {
        home.join(".steam/registry.vdf")
    }
}

fn registry_for(root: &Path) -> Option<Vdf> {
    let home = super::home()?;
    registry_at(&registry_path(&home, root))
}

fn registry_at(path: &Path) -> Option<Vdf> {
    let bytes = super::read_user_artwork(path, 4 * 1024 * 1024)?;
    let registry = Vdf::parse(std::str::from_utf8(&bytes).ok()?);
    registry
        .at(&["Registry", "HKCU", "Software", "Valve", "Steam"])
        .or_else(|| registry.at(&["Registry", "Software", "Valve", "Steam"]))
        .cloned()
}

fn number(value: &Vdf) -> Option<u32> {
    let text = value.text()?.trim();
    if let Some(hex) = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("dword:"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        text.parse().ok()
    }
}

/// Parses `[YYYY-MM-DD HH:MM:SS] <rest>` in local time into `(unix_secs, rest)`.
fn parse_log_line(line: &str) -> Option<(i64, &str)> {
    let b = line.as_bytes();
    let ok = b.len() >= 22
        && b[..22].is_ascii()
        && [b[0], b[5], b[8], b[11], b[14], b[17], b[20], b[21]] == *b"[-- ::] ";
    if !ok {
        return None;
    }
    let (year, month, day): (i32, i32, i32) = (
        line[1..5].parse().ok()?,
        line[6..8].parse().ok()?,
        line[9..11].parse().ok()?,
    );
    let (hour, min, sec): (i32, i32, i32) = (
        line[12..14].parse().ok()?,
        line[15..17].parse().ok()?,
        line[18..20].parse().ok()?,
    );
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // SAFETY: `libc::tm` is a plain C struct; all fields are valid when zero-initialized.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    (tm.tm_year, tm.tm_mon, tm.tm_mday) = (year - 1900, month - 1, day);
    (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (hour, min, sec, -1);
    // SAFETY: `tm` is a live local struct with in-range calendar fields.
    let unix = unsafe { libc::mktime(&mut tm) };
    let same = unix >= 0
        && (tm.tm_year, tm.tm_mon, tm.tm_mday) == (year - 1900, month - 1, day)
        && (tm.tm_hour, tm.tm_min, tm.tm_sec) == (hour, min, sec);
    same.then_some((unix as i64, &line[22..]))
}

/// Extracts the Steam3 account number from `[U:1:<id>]`.
fn parse_steam3_account(text: &str) -> Option<u32> {
    let tail = text.split_once("[U:1:")?.1;
    let digits = tail.split_once(']')?.0;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

/// Reads the last sign-in state from `connection_log.txt` text written at or after `started_unix`.
/// Returns `Some(account_id)` only when the latest state is `[Logged On` and a non-zero Steam3
/// account id was recorded for that login.
fn signed_in_from_log(text: &str, started_unix: i64) -> Option<u32> {
    let mut logged_on = None;
    let mut account = None;
    for line in text.lines() {
        let Some((ts, rest)) = parse_log_line(line) else {
            continue;
        };
        if ts < started_unix {
            continue;
        }
        if rest.starts_with("[Logged Off,") || rest.starts_with("[Logged Off]") {
            logged_on = Some(false);
            account = None;
        } else {
            if let Some(id) = parse_steam3_account(rest) {
                account = (id != 0).then_some(id);
            }
            if rest.starts_with("[Logged On,") || rest.starts_with("[Logged On]") {
                logged_on = Some(true);
            }
        }
    }
    (logged_on == Some(true)).then_some(account).flatten()
}

/// Fallback sign-in detection from `logs/connection_log.txt` when `registry.vdf` omits
/// `ActiveProcess`. Refuses symlinks and caps reads to the last [`MAX_LOG_TAIL`] bytes.
fn connection_log_account(root: &Path, started_unix: i64) -> Option<u32> {
    let path = root.join("logs/connection_log.txt");
    let (mut file, meta) = super::open_plain(&path)?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    if i64::try_from(modified).ok()? < started_unix {
        return None;
    }
    let len = meta.len();
    let seeked = len > MAX_LOG_TAIL;
    if seeked {
        file.seek(SeekFrom::End(-(MAX_LOG_TAIL as i64))).ok()?;
    }
    let mut bytes = Vec::with_capacity(len.min(MAX_LOG_TAIL) as usize);
    file.take(MAX_LOG_TAIL).read_to_end(&mut bytes).ok()?;
    let lossy = String::from_utf8_lossy(&bytes);
    let text = if seeked {
        lossy.split_once('\n')?.1
    } else {
        lossy.as_ref()
    };
    signed_in_from_log(text, started_unix)
}

pub fn client(processes: &[Process]) -> Client {
    let root = installation();
    let values = root.as_deref().and_then(registry_for);
    client_with(processes, values.as_ref(), root.as_deref())
}

fn client_with(processes: &[Process], values: Option<&Vdf>, root: Option<&Path>) -> Client {
    let Some(steam) = processes
        .iter()
        .find(|p| p.name == "steam" && p.started != 0)
    else {
        return if processes
            .iter()
            .any(|p| p.started != 0 && p.name == "steamwebhelper")
        {
            Client::Starting
        } else {
            Client::Closed
        };
    };
    let Some(values) = values else {
        return Client::Starting;
    };
    if let Some(active) = values.get("ActiveProcess") {
        if active.get("pid").and_then(number) != Some(steam.pid) {
            return Client::Starting;
        }
        return match active.get("ActiveUser").and_then(number) {
            Some(0) if processes.iter().any(|p| p.name == "steamwebhelper") => Client::SignedOut,
            Some(id) if id != 0 => Client::SignedIn(id),
            _ => Client::Starting,
        };
    }
    let Some(started_unix) = process::started_unix_secs(steam.started) else {
        return Client::Starting;
    };
    match root.and_then(|root| connection_log_account(root, started_unix)) {
        Some(id) => Client::SignedIn(id),
        None => Client::Starting,
    }
}

/// The game that runs, 0 for none. Steam starts each one below a process of its own that names it
/// (`reaper SteamLaunch AppId=620 -- …`) and ends with it, so a crash leaves nothing behind.
pub fn running_app() -> Option<u32> {
    let started = std::fs::read_dir("/proc")
        .ok()?
        .flatten()
        .find_map(|entry| {
            let dir = entry.path();
            // Most processes are out after these few bytes.
            let name = std::fs::read(dir.join("comm")).ok()?;
            (name == b"reaper\n").then_some(())?;
            launched_app(&std::fs::read(dir.join("cmdline")).ok()?)
        });
    Some(started.unwrap_or(0))
}
fn launched_app(command: &[u8]) -> Option<u32> {
    let mut arguments = command
        .split(|byte| *byte == 0)
        .skip_while(|argument| *argument != b"SteamLaunch")
        .skip(1);
    let app = arguments.next()?.strip_prefix(b"AppId=")?;
    std::str::from_utf8(app).ok()?.parse().ok()
}
#[test]
fn a_running_game_is_the_one_steams_own_process_names() {
    let of = |command: &str| launched_app(command.replace(' ', "\0").as_bytes());
    let reaper = "/home/a/.local/share/Steam/ubuntu12_32/reaper";
    assert_eq!(
        of(&format!(
            "{reaper} SteamLaunch AppId=620 -- /games/portal2.sh"
        )),
        Some(620)
    );
    assert_eq!(of(&format!("{reaper} -- /games/other.sh AppId=620")), None);
    assert_eq!(of(&format!("{reaper} SteamLaunch AppId=")), None);
}

pub fn game_runs() -> Option<bool> {
    let values = installation().as_deref().and_then(registry_for)?;
    game_runs_with(&values, running_app)
}

fn game_runs_with(values: &Vdf, reaper: impl FnOnce() -> Option<u32>) -> Option<bool> {
    let Some(running) = values.get("RunningAppID") else {
        return reaper().map(|app| app != 0);
    };
    if number(running)? != 0 {
        return Some(true);
    }
    let marked = values
        .get("Apps")?
        .entries()
        .iter()
        .any(|(_, game)| game.get("Running").and_then(number).is_some_and(|n| n != 0));
    (!marked).then_some(false)
}

// Linux has no Windows registry keys to clear. A stale status always stays unknown.
pub fn marks() -> usize {
    0
}
pub fn clear_marks() -> Result<()> {
    Ok(())
}

pub fn ask(root: &Path, argument: &str) -> Result<()> {
    let mut args = vec![];
    let program = if super::home()
        .is_some_and(|home| root.starts_with(home.join(".var/app/com.valvesoftware.Steam")))
    {
        args.extend(["run".into(), "com.valvesoftware.Steam".into()]);
        "flatpak"
    } else {
        "steam"
    };
    args.push(argument.into());
    let path = process::find_program(program).context("Steam's launcher is unavailable")?;
    process::Process::spawn_detached(&path, &args, Target::User { elevated: false })
}

pub fn choose(root: &Path, login: &str, text: &str) -> Result<()> {
    let dir = root.join("config");
    let _hold = process::open_unfollowed(&dir, true)?;
    let old = list(root).context("Steam's account list could not be read")?;
    let user = if login.is_empty() {
        None
    } else {
        let rows = accounts::accounts(&old)
            .ok()
            .context("Steam's account list is damaged")?;
        Some(
            rows.iter()
                .find(|row| row.login == login)
                .context("Steam's accounts changed")?
                .id,
        )
    };
    ensure!(
        accounts::choose(&old, user).as_deref() == Ok(text),
        "Steam's accounts changed"
    );
    let tmp = dir.join(format!("loginusers.rubylight-{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let replace = || -> Result<()> {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        ensure!(
            list(root).as_deref() == Some(&old)
                && matches!(client(&process::session_processes()?), Client::Closed),
            "Steam's accounts changed"
        );
        std::fs::rename(&tmp, dir.join("loginusers.vdf"))?;
        Ok(())
    };
    replace().inspect_err(|_| {
        let _ = std::fs::remove_file(tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const EPOCH_1601: u64 = 116_444_736_000_000_000;

    fn started_from_unix(unix_secs: i64) -> u64 {
        EPOCH_1601 + (unix_secs as u64) * 10_000_000
    }

    fn format_local_time(unix_secs: i64) -> String {
        let t = unix_secs as libc::time_t;
        // SAFETY: `tm` is a plain C struct; all fields are valid when zero-initialized.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: `t` and `tm` are live local values for `localtime_r`.
        let res = unsafe { libc::localtime_r(&t, &mut tm) };
        assert!(!res.is_null());
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }

    fn steam_process(pid: u32, started_unix: i64) -> Vec<Process> {
        vec![
            Process {
                pid,
                parent: 1,
                started: started_from_unix(started_unix),
                name: "steam".into(),
            },
            Process {
                pid: pid + 1,
                parent: pid,
                started: started_from_unix(started_unix),
                name: "steamwebhelper".into(),
            },
        ]
    }

    fn make_steam_tree(registry_vdf: &str) -> (tempfile::TempDir, PathBuf, Vdf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home_steam = root.join(".steam");
        let install = root.join(".local/share/Steam");
        std::fs::create_dir_all(&home_steam).unwrap();
        std::fs::create_dir_all(install.join("logs")).unwrap();
        let reg_path = home_steam.join("registry.vdf");
        std::fs::write(&reg_path, registry_vdf).unwrap();
        let values = registry_at(&reg_path).unwrap();
        (temp, install, values)
    }

    fn write_log(install: &Path, content: &[u8]) {
        std::fs::write(install.join("logs/connection_log.txt"), content).unwrap();
    }

    fn now_unix() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    const NO_ACTIVE_REGISTRY: &str = r#""Registry"
{
    "HKLM"
    {
        "Software"
        {
            "Valve"
            {
                "Steam"
                {
                    "SteamPID" "7713"
                }
            }
        }
    }
    "HKCU"
    {
        "Software"
        {
            "Valve"
            {
                "Steam"
                {
                    "AutoLoginUser" "player"
                    "language" "german"
                }
            }
        }
    }
}
"#;

    #[test]
    fn missing_active_process_uses_connection_log_after_steam_started() {
        let now = now_unix();
        let started = now - 600;
        let (_temp, install, values) = make_steam_tree(NO_ACTIVE_REGISTRY);
        let procs = steam_process(7711, started);

        // Signed in via RecvMsgClientLogOnResponse with Steam3 account id + processing complete.
        let t_login = format_local_time(started + 30);
        let log = format!(
            "[{t_login}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:123456789] 'OK'\n\
             [{t_login}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : processing complete\n"
        );
        write_log(&install, log.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::SignedIn(123_456_789)
        );

        // SetSteamID on an earlier line followed by Logged On processing complete.
        let t_set = format_local_time(started + 20);
        let log_split = format!(
            "[{t_set}] [1,3] SetSteamID( [U:1:424242] )\n\
             [{t_login}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : processing complete\n"
        );
        write_log(&install, log_split.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::SignedIn(424_242)
        );

        // Logged On without any Steam3 account id never fabricates SignedIn.
        let log_no_id = format!(
            "[{t_login}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : processing complete\n"
        );
        write_log(&install, log_no_id.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );
    }

    #[test]
    fn connection_log_older_than_steam_process_is_ignored() {
        let now = now_unix();
        let started = now - 60;
        let (_temp, install, values) = make_steam_tree(NO_ACTIVE_REGISTRY);
        let procs = steam_process(7711, started);

        // File mtime is recent, but all log entries are older than `started`.
        let t_old = format_local_time(started - 300);
        let log = format!(
            "[{t_old}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:123456789] 'OK'\n"
        );
        write_log(&install, log.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );

        // File mtime itself older than `started` is rejected immediately.
        let log_path = install.join("logs/connection_log.txt");
        let file = std::fs::File::options()
            .write(true)
            .open(&log_path)
            .unwrap();
        let old_time = UNIX_EPOCH + Duration::from_secs((started - 10) as u64);
        file.set_modified(old_time).unwrap();
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );

        // Once a post-start sign-in is appended, the same installation resolves to SignedIn.
        let t_new = format_local_time(started + 5);
        write_log(
            &install,
            format!(
                "{log}[{t_new}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:123456789] 'OK'\n"
            )
            .as_bytes(),
        );
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::SignedIn(123_456_789)
        );
    }

    #[test]
    fn signed_off_after_signing_on_stays_starting() {
        let now = now_unix();
        let started = now - 600;
        let (_temp, install, values) = make_steam_tree(NO_ACTIVE_REGISTRY);
        let procs = steam_process(7711, started);

        let t_on = format_local_time(started + 30);
        let t_off = format_local_time(started + 120);
        let on_line = format!(
            "[{t_on}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:123456789] 'OK'\n"
        );
        write_log(&install, on_line.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::SignedIn(123_456_789)
        );

        let log = format!(
            "{on_line}[{t_off}] [Logged Off, 4, 99] RecvMsgClientLoggedOff('LoggedInElsewhere')\n"
        );
        write_log(&install, log.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );

        // Resetting SteamID to [U:1:0] also clears the account.
        let log_zero = format!("{on_line}[{t_off}] [1,3] SetSteamID( [U:1:0] )\n");
        write_log(&install, log_zero.as_bytes());
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );
    }

    #[test]
    fn damaged_huge_and_symlinked_connection_logs_are_handled_safely() {
        let now = now_unix();
        let started = now - 600;
        let (_temp, install, values) = make_steam_tree(NO_ACTIVE_REGISTRY);
        let procs = steam_process(7711, started);
        let t_on = format_local_time(started + 30);

        // Damaged / non-UTF-8 log.
        write_log(&install, b"\xff\xfe[broken\nnot a timestamp\n");
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );

        // Huge log (> MAX_LOG_TAIL) with valid login at the end still succeeds via tail seek.
        let mut huge = vec![b'x'; (MAX_LOG_TAIL as usize) + 64 * 1024];
        huge.push(b'\n');
        huge.extend_from_slice(
            format!(
                "[{t_on}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:777888] 'OK'\n"
            )
            .as_bytes(),
        );
        write_log(&install, &huge);
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::SignedIn(777_888)
        );

        // Huge log with no newlines in the tail is rejected safely.
        let no_newlines = vec![b'a'; (MAX_LOG_TAIL as usize) + 1024];
        write_log(&install, &no_newlines);
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );

        // Symlinked connection_log.txt is refused.
        let target = install.join("logs/real_log.txt");
        std::fs::write(
            &target,
            format!(
                "[{t_on}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:777888] 'OK'\n"
            ),
        )
        .unwrap();
        let log_path = install.join("logs/connection_log.txt");
        std::fs::remove_file(&log_path).unwrap();
        std::os::unix::fs::symlink(&target, &log_path).unwrap();
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );
    }

    #[test]
    fn present_active_process_keeps_existing_behavior_even_when_log_says_signed_in() {
        let now = now_unix();
        let started = now - 600;
        let t_on = format_local_time(started + 30);

        // ActiveProcess with a mismatched pid stays Starting even if connection_log says Logged On.
        let mismatched = r#""Registry" { "HKCU" { "Software" { "Valve" { "Steam" {
            "ActiveProcess" { "pid" "9999" "ActiveUser" "12345" }
        } } } } }"#;
        let (_temp, install, values) = make_steam_tree(mismatched);
        write_log(
            &install,
            format!(
                "[{t_on}] [Logged On, 4, 99] RecvMsgClientLogOnResponse() : [U:1:12345] 'OK'\n"
            )
            .as_bytes(),
        );
        let procs = steam_process(7711, started);
        assert_eq!(
            client_with(&procs, Some(&values), Some(&install)),
            Client::Starting
        );

        // ActiveProcess with matching pid + ActiveUser returns SignedIn.
        let matched = r#""Registry" { "HKCU" { "Software" { "Valve" { "Steam" {
            "ActiveProcess" { "pid" "7711" "ActiveUser" "54321" }
        } } } } }"#;
        let (_temp2, install2, values2) = make_steam_tree(matched);
        assert_eq!(
            client_with(&procs, Some(&values2), Some(&install2)),
            Client::SignedIn(54_321)
        );

        // ActiveProcess with matching pid + ActiveUser 0 + steamwebhelper returns SignedOut.
        let signed_out = r#""Registry" { "HKCU" { "Software" { "Valve" { "Steam" {
            "ActiveProcess" { "pid" "7711" "ActiveUser" "0" }
        } } } } }"#;
        let (_temp3, install3, values3) = make_steam_tree(signed_out);
        assert_eq!(
            client_with(&procs, Some(&values3), Some(&install3)),
            Client::SignedOut
        );
    }

    #[test]
    fn flatpak_registry_path_is_selected_for_flatpak_installations() {
        let home = Path::new("/home/player");
        let native = Path::new("/home/player/.local/share/Steam");
        let flatpak = Path::new("/home/player/.var/app/com.valvesoftware.Steam/.local/share/Steam");
        assert_eq!(
            registry_path(home, native),
            PathBuf::from("/home/player/.steam/registry.vdf")
        );
        assert_eq!(
            registry_path(home, flatpak),
            PathBuf::from("/home/player/.var/app/com.valvesoftware.Steam/.steam/registry.vdf")
        );
    }

    #[test]
    fn missing_running_app_id_falls_back_to_reaper_process_and_never_guesses_idle() {
        let (_temp, _install, no_running_id) = make_steam_tree(NO_ACTIVE_REGISTRY);
        assert_eq!(game_runs_with(&no_running_id, || Some(620)), Some(true));
        assert_eq!(game_runs_with(&no_running_id, || Some(0)), Some(false));
        assert_eq!(game_runs_with(&no_running_id, || None), None);

        // When RunningAppID is present, registry remains authoritative.
        let with_running = r#""Registry" { "HKCU" { "Software" { "Valve" { "Steam" {
            "RunningAppID" "620"
        } } } } }"#;
        let (_temp2, _install2, running_vals) = make_steam_tree(with_running);
        assert_eq!(game_runs_with(&running_vals, || Some(0)), Some(true));

        let with_idle = r#""Registry" { "HKCU" { "Software" { "Valve" { "Steam" {
            "RunningAppID" "0"
            "Apps" { "620" { "Running" "0" } }
        } } } } }"#;
        let (_temp3, _install3, idle_vals) = make_steam_tree(with_idle);
        assert_eq!(game_runs_with(&idle_vals, || Some(620)), Some(false));
    }
}
