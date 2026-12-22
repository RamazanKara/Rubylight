//! Which account Steam is signed in with on this PC, and choosing the one of its next start.
//!
//! Only `config/loginusers.vdf` and Steam's key in the signed-in user's registry are touched. The
//! host may run as SYSTEM and both belong to the user, who could put a link in their place: every
//! read and write runs as that user, so it reaches nothing they could not change themselves.
use super::{
    as_session_user_strict, is_local_plain_dir, is_local_plain_file, open_local_plain_file,
    registry_string,
};
use anyhow::{Context, Result, bail};
use butterpollo_session::steam::{Process, accounts::switch::Client};
use std::path::{Path, PathBuf};
use windows::{
    Win32::System::Registry::{
        HKEY, HKEY_USERS, KEY_SET_VALUE, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_DWORD,
        RegCloseKey, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    },
    core::PCWSTR,
};

/// Steam lists a handful of accounts; the file has a few kilobytes.
const MAX_LIST: u64 = 1024 * 1024;

/// The Steam installation whose accounts are meant: the one the signed-in user runs, then the first
/// that has its program.
pub fn installation() -> Option<PathBuf> {
    first_of(super::users_own(), super::roots)
}
fn first_of(own: Option<PathBuf>, others: impl FnOnce() -> Vec<PathBuf>) -> Option<PathBuf> {
    let has_program = |root: &PathBuf| is_local_plain_file(&root.join("steam.exe"));
    own.and_then(|own| super::validated_installation(&own))
        .filter(has_program)
        .or_else(|| others().into_iter().find(has_program))
}

fn list_path(root: &Path) -> PathBuf {
    root.join("config").join("loginusers.vdf")
}

/// The text of Steam's account list.
pub fn list(root: &Path) -> Option<String> {
    use std::io::Read;
    as_session_user_strict(|| {
        let (file, meta) = open_local_plain_file(&list_path(root))?;
        if meta.len() > MAX_LIST {
            return None;
        }
        let mut text = String::new();
        file.take(MAX_LIST + 1).read_to_string(&mut text).ok()?;
        (text.len() as u64 <= MAX_LIST).then_some(text)
    })?
}

/// The Windows user whose Steam this is.
pub fn user() -> Option<String> {
    crate::process::user_sid()
}

/// Steam's key in the signed-in user's hive.
fn key() -> Result<String> {
    let sid = user().context("nobody is signed in to Windows")?;
    Ok(format!(r"{sid}\Software\Valve\Steam"))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn number(key: &str, value: &str) -> Option<u32> {
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `key` and `value` are NUL-terminated and outlive the call; RRF_RT_REG_DWORD writes
    // at most the 4 bytes `size` names into `data`.
    let read = unsafe {
        RegGetValueW(
            HKEY_USERS,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    read.is_ok().then_some(data)
}

/// The login name Steam signs in with by itself; empty when none is set.
pub fn automatic() -> String {
    key().map_or_else(|_| String::new(), |key| automatic_in(&key))
}
fn automatic_in(key: &str) -> String {
    as_session_user_strict(|| registry_string(HKEY_USERS, key, "AutoLoginUser"))
        .flatten()
        .unwrap_or_default()
}

/// What Steam does, from this session's `processes` and its own registry values.
pub fn client(processes: &[Process]) -> Client {
    client_in(key().ok().as_deref(), processes)
}
/// [`client`] by the values under `key`, none when nobody is signed in to Windows.
fn client_in(key: Option<&str>, processes: &[Process]) -> Client {
    let running = |name: &str| {
        processes
            .iter()
            .any(|process| process.name.eq_ignore_ascii_case(name))
    };
    if !running("steam.exe") {
        return Client::Closed;
    }
    let values = key.and_then(|key| {
        let key = format!(r"{key}\ActiveProcess");
        as_session_user_strict(|| Some((number(&key, "pid")?, number(&key, "ActiveUser")?)))?
    });
    // Steam writes 0 for nobody. A value that is missing says nothing, so somebody may be signed in.
    let Some((pid, user)) = values else {
        return Client::Starting;
    };
    // The values outlive a Steam that crashed: they count only for the one that runs.
    let current = processes
        .iter()
        .any(|process| process.pid == pid && process.name.eq_ignore_ascii_case("steam.exe"));
    match user {
        user if current && user != 0 => Client::SignedIn(user),
        // Its windows run in a program of their own, which an update comes before.
        _ if running("steamwebhelper.exe") => Client::SignedOut,
        _ => Client::Starting,
    }
}

/// Whether the running Steam says a game runs; none when it does not say.
pub fn game_runs() -> Option<bool> {
    game_runs_in(&key().ok()?)
}
fn game_runs_in(key: &str) -> Option<bool> {
    as_session_user_strict(|| {
        if number(key, "RunningAppID")? != 0 {
            return Some(true);
        }
        // It also marks each game that runs. A mark alone may be one that a crash left behind.
        marks_in(key)?.is_empty().then_some(false)
    })?
}
/// The keys of the games Steam marks as running. Runs as the signed-in user.
fn marks_in(key: &str) -> Option<Vec<String>> {
    let apps = format!(r"{key}\Apps");
    let apps = crate::library::registry::subkeys(HKEY_USERS, &apps)
        .ok()?
        .into_iter()
        .map(|app| format!(r"{apps}\{app}"));
    Some(
        apps.filter(|app| number(app, "Running").unwrap_or(0) != 0)
            .collect(),
    )
}

/// How many games are only marked as running, while Steam names none that runs.
pub fn marks() -> usize {
    key().map_or(0, |key| {
        as_session_user_strict(|| only_marked(&key))
            .unwrap_or_default()
            .len()
    })
}
fn only_marked(key: &str) -> Vec<String> {
    if number(key, "RunningAppID") == Some(0) {
        marks_in(key).unwrap_or_default()
    } else {
        vec![]
    }
}
/// Clear the marks that [`marks`] counts. For the owner, who knows that no game runs.
pub fn clear_marks() -> Result<()> {
    clear_marks_in(&key()?)
}
fn clear_marks_in(key: &str) -> Result<()> {
    as_session_user_strict(|| {
        for app in only_marked(key) {
            Key::open(&app)?.set("Running", REG_DWORD, &0u32.to_le_bytes())?;
        }
        Ok(())
    })
    .context("nobody is signed in to Windows")?
}

/// An open registry key, closed on drop.
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}
impl Key {
    /// Steam's key or one in it, for setting values.
    fn open(path: &str) -> Result<Self> {
        let path = wide(path);
        let mut opened = HKEY::default();
        // SAFETY: the path is NUL-terminated and outlives the call; `opened` is closed by `Key`.
        unsafe {
            RegOpenKeyExW(
                HKEY_USERS,
                PCWSTR(path.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut opened,
            )
        }
        .ok()
        .context("opening Steam's registry key")?;
        Ok(Self(opened))
    }
    fn set(&self, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<()> {
        let wide = wide(name);
        // SAFETY: the key is open for setting values, the name NUL-terminated, `data` a live slice.
        unsafe { RegSetValueExW(self.0, PCWSTR(wide.as_ptr()), None, kind, Some(data)) }
            .ok()
            .with_context(|| format!("setting Steam's {name}"))
    }
}

/// Choose the account Steam signs in with at its next start: `login` in the registry (empty for
/// none) and `text` as its account list. Steam must be closed: it writes both itself when it exits.
pub fn choose(root: &Path, login: &str, text: &str) -> Result<()> {
    choose_in(&key()?, root, login, text)
}
fn choose_in(key: &str, root: &Path, login: &str, text: &str) -> Result<()> {
    if login.chars().any(char::is_control) {
        bail!("the account's login name is not one");
    }
    as_session_user_strict(|| {
        replace(&list_path(root), text).context("writing Steam's account list")?;
        let key = Key::open(key)?;
        let name: Vec<u8> = wide(login).into_iter().flat_map(u16::to_le_bytes).collect();
        key.set("AutoLoginUser", REG_SZ, &name)?;
        if !login.is_empty() {
            // What Steam sets for an account signed in with Remember me.
            key.set("RememberPassword", REG_DWORD, &1u32.to_le_bytes())?;
        }
        Ok(())
    })
    .context("nobody is signed in to Windows")?
}

/// Replace a file of Steam's in one step, so a crash leaves the old or the new one.
fn replace(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let folder = path.parent().context("no folder")?;
    if !is_local_plain_dir(folder) || !is_local_plain_file(path) {
        bail!("it is not a plain file on this PC");
    }
    let new = folder.join("loginusers.rubylight.tmp");
    // One a crash left behind.
    let _ = std::fs::remove_file(&new);
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&new, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    Ok(written?)
}

#[cfg(test)]
mod made_up_steam_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, name: &str) -> Process {
        Process {
            pid,
            parent: 0,
            started: 1,
            name: name.into(),
        }
    }

    #[test]
    fn without_steams_program_steam_is_closed() {
        assert_eq!(client(&[]), Client::Closed);
        // Its helper may outlive it for a moment.
        assert_eq!(
            client(&[process(7, "steamwebhelper.exe"), process(8, "game.exe")]),
            Client::Closed
        );
    }

    #[test]
    fn of_two_installations_the_one_the_user_runs_is_meant() {
        let temp = tempfile::tempdir().unwrap();
        // The test folder may be named by a short name.
        let real = std::fs::canonicalize(temp.path()).unwrap();
        let text = real.to_string_lossy();
        let folder = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
        let [machines, own, empty] = ["Machine", "Own", "Empty"].map(|name| folder.join(name));
        for root in [&machines, &own, &empty] {
            std::fs::create_dir_all(root.join("steamapps")).unwrap();
        }
        for root in [&machines, &own] {
            std::fs::write(root.join("steam.exe"), b"").unwrap();
        }
        let others = || vec![empty.clone(), machines.clone(), own.clone()];
        assert_eq!(first_of(Some(own.clone()), others), Some(own.clone()));
        // Steam writes it with slashes.
        let slashes = PathBuf::from(own.to_string_lossy().replace('\\', "/"));
        assert_eq!(first_of(Some(slashes), others), Some(own.clone()));
        // One that is gone, has no program or is on a share does not count.
        for gone in [folder.join("Gone"), empty.clone(), r"\\nas\Steam".into()] {
            assert_eq!(first_of(Some(gone), others), Some(machines.clone()));
        }
        assert_eq!(first_of(None, others), Some(machines.clone()));
        assert_eq!(first_of(None, Vec::new), None);
    }

    #[test]
    fn the_list_is_read_and_replaced_as_a_whole_and_a_link_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        // The test folder may be named by a short name.
        let real = std::fs::canonicalize(temp.path()).unwrap();
        let text = real.to_string_lossy();
        let root = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text)).join("Steam");
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        assert_eq!(list(&root), None);
        std::fs::write(list_path(&root), "old").unwrap();
        assert_eq!(list(&root).as_deref(), Some("old"));
        replace(&list_path(&root), "new").unwrap();
        assert_eq!(list(&root).as_deref(), Some("new"));
        assert_eq!(std::fs::read_dir(&config).unwrap().count(), 1);

        let link = root.with_file_name("Linked");
        std::fs::create_dir_all(&link).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link.join("config"))
            .arg(&config)
            .status()
            .unwrap();
        assert!(made.success(), "mklink /J failed");
        assert_eq!(list(&link), None);
        assert!(replace(&list_path(&link), "x").is_err());
        assert_eq!(list(&root).as_deref(), Some("new"));
    }
}
