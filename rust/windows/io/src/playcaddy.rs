//! PlayCaddy on this PC: installation discovery, running process checks, and session launch.

use crate::steam::registry_string;
use anyhow::Result;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, HKEY_USERS};

pub const PROCESS: &str = "PlayCaddy.exe";
const WINDOW_TITLE: &str = "PlayCaddy";

pub use crate::playnite::{can_restore_desktop, shutting_down};
pub use crate::process::session_processes;

/// Running PlayCaddy process (pid and executable path) in the streaming user's session,
/// distinguishing process-enumeration failures (`Err`) from PlayCaddy not running (`Ok(None)`).
pub fn running_checked() -> Result<Option<(u32, PathBuf)>> {
    Ok(find_running(
        session_processes()?,
        crate::process::image_path,
    ))
}

/// Running PlayCaddy process (pid and executable path) in the streaming user's session.
pub fn running() -> Option<(u32, PathBuf)> {
    running_checked().ok().flatten()
}

fn find_running(
    processes: Vec<butterpollo_session::steam::Process>,
    mut image: impl FnMut(u32) -> Option<String>,
) -> Option<(u32, PathBuf)> {
    processes
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case(PROCESS))
        .find_map(|p| Some((p.pid, PathBuf::from(image(p.pid)?))))
}

/// Whether PlayCaddy currently has a visible top-level window.
pub fn menu_visible(pid: u32) -> bool {
    crate::playnite::menu_visible_titled(pid, WINDOW_TITLE)
}

/// Brings PlayCaddy's visible window to the foreground.
pub fn focus_menu(pid: u32) -> bool {
    crate::playnite::focus_menu_titled(pid, WINDOW_TITLE)
}

/// The `PlayCaddy.exe` binary inside `dir`, when present.
pub fn executable(dir: &Path) -> Option<PathBuf> {
    let exe = dir.join(PROCESS);
    exe.is_file().then_some(exe)
}

/// The running PlayCaddy folder, then the registered `playcaddy://` handler,
/// default per-user install folder, and remembered portable folder.
pub fn install_dir(state: &Path) -> Option<PathBuf> {
    locate(state, running().as_ref().map(|(_, exe)| exe.as_path()))
        .ok()
        .flatten()
}

/// `None` means the signed-in user or a volume is unavailable; do not remove the tile then.
pub fn installation_found(state: &Path, running: Option<&Path>) -> Option<bool> {
    locate(state, running).ok().map(|folder| folder.is_some())
}

fn locate(state: &Path, running: Option<&Path>) -> std::io::Result<Option<PathBuf>> {
    let record = crate::process::user_sid().map(|sid| state.join(format!("playcaddy-{sid}.txt")));
    if running.is_none() && record.is_none() {
        return Err(std::io::ErrorKind::NotConnected.into());
    }
    resolve_from(record, running, registered_dirs)
}

/// Prefer the running executable, then registered locations, then the last remembered folder.
fn resolve_from(
    record: Option<PathBuf>,
    running: Option<&Path>,
    registered: impl FnOnce() -> Vec<PathBuf>,
) -> std::io::Result<Option<PathBuf>> {
    if let Some(dir) = running.and_then(Path::parent) {
        if let (Some(file), Some(path)) = (&record, dir.to_str())
            && std::fs::read_to_string(file).ok().as_deref() != Some(path)
            && let Err(error) = butterpollo_session::state::atomic_write(file, path.as_bytes())
        {
            tracing::debug!(%error, "could not remember the PlayCaddy folder");
        }
        return Ok(Some(dir.to_owned()));
    }
    let mut candidates = registered();
    let mut unavailable = None;
    if let Some(file) = record {
        match std::fs::read_to_string(file) {
            Ok(dir) => candidates.push(PathBuf::from(dir.trim())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => unavailable = Some(e),
        }
    }
    for dir in candidates.into_iter().filter(|dir| dir.is_absolute()) {
        if executable(&dir).is_some() {
            return Ok(Some(dir));
        }
        let root = dir.ancestors().last().unwrap_or(&dir);
        if let Err(e) = std::fs::metadata(root).and_then(|_| {
            dir.join(PROCESS).try_exists()?;
            Ok(())
        }) {
            unavailable = Some(e);
        }
    }
    unavailable.map_or(Ok(None), Err)
}

fn registered_commands() -> Vec<String> {
    let mut commands = Vec::new();
    if let Some(sid) = crate::process::user_sid()
        && let Some(command) = registry_string(
            HKEY_USERS,
            &format!("{sid}\\Software\\Classes\\playcaddy\\shell\\open\\command"),
            "",
        )
    {
        commands.push(command);
    }
    if let Some(command) = registry_string(
        HKEY_LOCAL_MACHINE,
        "Software\\Classes\\playcaddy\\shell\\open\\command",
        "",
    ) {
        commands.push(command);
    }
    commands
}

fn registered_dirs() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for command in registered_commands() {
        candidates.extend(
            Path::new(crate::process::command_target(&command))
                .parent()
                .map(PathBuf::from),
        );
    }
    if let Ok(environment) = crate::process::user_environment()
        && let Some(local) = environment.get("LOCALAPPDATA")
    {
        candidates.push(PathBuf::from(local).join("Programs").join("PlayCaddy"));
    }
    candidates
}

/// Custom `--data-dir` registered for `program` in the `playcaddy://` protocol handler, if any.
pub fn data_dir(program: &Path) -> Option<String> {
    registered_commands()
        .iter()
        .find_map(|command| extract_data_dir(command, program))
}

fn split_windows_args(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = command.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        let mut arg = String::new();
        let mut in_quotes = false;
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let mut slashes = 1usize;
                    while chars.peek() == Some(&'\\') {
                        chars.next();
                        slashes += 1;
                    }
                    if chars.peek() == Some(&'"') {
                        for _ in 0..(slashes / 2) {
                            arg.push('\\');
                        }
                        if slashes % 2 == 1 {
                            chars.next();
                            arg.push('"');
                        }
                    } else {
                        for _ in 0..slashes {
                            arg.push('\\');
                        }
                    }
                }
                '"' => in_quotes = !in_quotes,
                c if c.is_whitespace() && !in_quotes => break,
                c => arg.push(c),
            }
        }
        args.push(arg);
    }
    args
}

fn parent_folder(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed
        .rsplit_once(['\\', '/'])
        .map(|(dir, _)| dir.trim_end_matches(['\\', '/']))
        .filter(|dir| !dir.is_empty())
}

fn extract_data_dir(command: &str, program: &Path) -> Option<String> {
    let args = split_windows_args(command);
    let exe = args.first()?;
    let registered_dir = parent_folder(exe)?;
    let expected_dir = program.to_str().and_then(parent_folder)?;
    if !registered_dir.eq_ignore_ascii_case(expected_dir) {
        return None;
    }
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg.eq_ignore_ascii_case("--data-dir") {
            let value = iter.next()?.trim();
            return (!value.is_empty()).then(|| value.to_owned());
        }
        if arg
            .get(..11)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("--data-dir="))
        {
            let rest = &arg[11..];
            let value = rest.trim();
            return (!value.is_empty()).then(|| value.to_owned());
        }
    }
    None
}

/// Start PlayCaddy in the streaming user's session with the given arguments and environment.
pub fn launch(program: &Path, args: &[&str], environment: &BTreeMap<String, String>) -> Result<()> {
    crate::playnite::launch_named(program, args, environment, "PlayCaddy")
}

/// Start PlayCaddy in Fullscreen mode in the streaming user's session.
pub fn launch_fullscreen(
    program: &Path,
    data_dir: Option<&str>,
    environment: &BTreeMap<String, String>,
) -> Result<()> {
    let mut args = Vec::with_capacity(3);
    if let Some(dir) = data_dir {
        args.push("--data-dir");
        args.push(dir);
    }
    args.push("--fullscreen");
    launch(program, &args, environment)
}

/// Return PlayCaddy to Desktop mode in the streaming user's session.
pub fn launch_desktop(
    program: &Path,
    data_dir: Option<&str>,
    environment: &BTreeMap<String, String>,
) -> Result<()> {
    let mut args = Vec::with_capacity(3);
    if let Some(dir) = data_dir {
        args.push("--data-dir");
        args.push(dir);
    }
    args.push("--desktop");
    launch(program, &args, environment)
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::steam::Process;

    #[test]
    fn find_running_matches_playcaddy_case_insensitively() {
        let processes = vec![
            Process {
                pid: 10,
                parent: 0,
                started: 1,
                name: "steam.exe".into(),
            },
            Process {
                pid: 42,
                parent: 0,
                started: 2,
                name: "playcaddy.exe".into(),
            },
        ];
        let hit = find_running(processes, |pid| {
            (pid == 42).then(|| r"C:\Apps\PlayCaddy\PlayCaddy.exe".into())
        });
        assert_eq!(
            hit,
            Some((42, PathBuf::from(r"C:\Apps\PlayCaddy\PlayCaddy.exe")))
        );
    }

    #[test]
    fn resolve_from_remembers_portable_folder_and_detects_removal() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("PlayCaddy");
        std::fs::create_dir_all(&install).unwrap();
        let exe = install.join(PROCESS);
        std::fs::write(&exe, b"").unwrap();
        let record = temp.path().join("playcaddy-sid.txt");

        let found = resolve_from(Some(record.clone()), Some(&exe), Vec::new).unwrap();
        assert_eq!(found.as_deref(), Some(install.as_path()));
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            install.to_str().unwrap()
        );

        let remembered = resolve_from(Some(record.clone()), None, Vec::new).unwrap();
        assert_eq!(remembered.as_deref(), Some(install.as_path()));

        std::fs::remove_file(&exe).unwrap();
        let gone = resolve_from(Some(record), None, Vec::new).unwrap();
        assert_eq!(gone, None);
    }

    #[test]
    fn extract_data_dir_reads_registered_profile_for_matching_install() {
        let program = Path::new(r"C:\Users\Alice\AppData\Local\Programs\PlayCaddy\PlayCaddy.exe");
        let cmd = r#""C:\Users\Alice\AppData\Local\Programs\PlayCaddy\PlayCaddy.exe" --data-dir "C:\Users\Alice\My Profile\library" --uri "%1""#;
        assert_eq!(
            extract_data_dir(cmd, program).as_deref(),
            Some(r"C:\Users\Alice\My Profile\library")
        );
        let eq_cmd = r#""c:\users\alice\appdata\local\programs\playcaddy\playcaddy.exe" --data-dir=D:\PlayCaddyData --uri "%1""#;
        assert_eq!(
            extract_data_dir(eq_cmd, program).as_deref(),
            Some(r"D:\PlayCaddyData")
        );
        let plain_cmd =
            r#""C:\Users\Alice\AppData\Local\Programs\PlayCaddy\PlayCaddy.exe" --uri "%1""#;
        assert_eq!(extract_data_dir(plain_cmd, program), None);
        let other_install = r#""D:\Other\PlayCaddy.exe" --data-dir "D:\OtherData" --uri "%1""#;
        assert_eq!(extract_data_dir(other_install, program), None);
    }
}
