//! Where Steam is installed on this PC.

use butterpollo_session::nucleus::generic;
use std::path::{Path, PathBuf};
use windows::{
    Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS, RRF_RT_REG_SZ, RegGetValueW,
    },
    core::PCWSTR,
};

pub mod account;

/// A string registry value; an empty `value` reads the key's default value.
pub(crate) fn registry_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let value: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: `key` and `value` are NUL-terminated and outlive the call, and `size` is the byte
    // size of `buffer`.
    unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let length = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length])).filter(|s| !s.is_empty())
}
/// Whether `steam.exe` is currently running on this PC. Used before sending
/// `steam://close/bigpicture` so teardown never cold-starts Steam, and by controller
/// auto-detection.
pub fn is_running() -> bool {
    crate::process::processes().is_ok_and(|list| {
        list.iter()
            .any(|process| process.name.eq_ignore_ascii_case("steam.exe"))
    })
}

/// The folder the signed-in user's Steam last ran from. SYSTEM's own HKCU has no Steam: their
/// hive has it.
fn users_own() -> Option<PathBuf> {
    let key = format!(r"{}\Software\Valve\Steam", crate::process::user_sid()?);
    registry_string(HKEY_USERS, &key, "SteamPath").map(PathBuf::from)
}

/// Steam installations: the installer's and the signed-in user's registry
/// entries, then the usual folders. The host runs as SYSTEM, so the signed-in user's folders come
/// from that user's environment, and a folder on a network share is skipped.
pub fn roots() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = [
        (
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node\\Valve\\Steam",
            "InstallPath",
        ),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Valve\\Steam", "InstallPath"),
        (HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath"),
    ]
    .into_iter()
    .filter_map(|(root, key, value)| registry_string(root, key, value))
    .map(PathBuf::from)
    .collect();
    candidates.extend(users_own());
    let user = crate::process::user_environment().unwrap_or_default();
    for variable in ["PROGRAMFILES(X86)", "PROGRAMFILES"] {
        if let Some(folder) = std::env::var_os(variable) {
            candidates.push(PathBuf::from(folder).join("Steam"));
        }
    }
    if let Some(local) = user.get("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("Steam"));
    }
    installations(candidates)
}

const FILE_ATTRIBUTE_REPARSE_POINT_BIT: u32 = 0x400;
const FILE_FLAG_OPEN_REPARSE_POINT_BIT: u32 = 0x0020_0000;

/// Whether `path` is on one of this PC's drives. The host runs as SYSTEM:
/// opening a network share would hand it the PC's account.
fn on_this_pc(path: &Path) -> bool {
    generic::on_this_pc(&path.to_string_lossy()).is_some()
}

fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_type().is_symlink()
        || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT_BIT) != 0
}

/// Checks every path component from root to leaf via `symlink_metadata` BEFORE calling
/// `is_file`/`is_dir`/`canonicalize`, rejecting `..` and any reparse point (junction/symlink).
fn has_no_reparse_points(path: &Path) -> bool {
    let mut cur = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => return false,
            std::path::Component::Prefix(_) | std::path::Component::RootDir => {
                cur.push(comp);
            }
            std::path::Component::CurDir => {}
            std::path::Component::Normal(part) => {
                cur.push(part);
                let Ok(meta) = std::fs::symlink_metadata(&cur) else {
                    return false;
                };
                if is_reparse_point(&meta) {
                    return false;
                }
            }
        }
    }
    !cur.as_os_str().is_empty()
}

fn is_local_plain_dir(path: &Path) -> bool {
    if !on_this_pc(path) || !has_no_reparse_points(path) {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if is_reparse_point(&meta) || !meta.is_dir() {
        return false;
    }
    let Ok(canon) = std::fs::canonicalize(path) else {
        return false;
    };
    on_this_pc(&canon)
}

fn is_local_plain_file(path: &Path) -> bool {
    if !on_this_pc(path) || !has_no_reparse_points(path) {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if is_reparse_point(&meta) || !meta.is_file() {
        return false;
    }
    let Ok(canon) = std::fs::canonicalize(path) else {
        return false;
    };
    on_this_pc(&canon)
}

/// Validates one candidate Steam installation folder on a local drive: rejects reparse points
/// on every component before calling `canonicalize`, fails closed if `canonicalize` fails, and
/// checks `steamapps` or `steam.exe` without following reparse points.
pub(crate) fn validated_installation(candidate: &Path) -> Option<PathBuf> {
    if !on_this_pc(candidate) || !has_no_reparse_points(candidate) {
        return None;
    }
    let meta = std::fs::symlink_metadata(candidate).ok()?;
    if is_reparse_point(&meta) || !meta.is_dir() {
        return None;
    }
    // Fail closed if canonicalize fails; a link to a share resolves to one.
    let canonical = std::fs::canonicalize(candidate).ok()?;
    if !on_this_pc(&canonical) {
        return None;
    }
    // canonicalize gives \\?\ paths; keep the form Steam and users write.
    let text = canonical.to_string_lossy();
    let clean = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
    // %LOCALAPPDATA%\Steam holds only Steam's web cache.
    let installation = is_local_plain_dir(&clean.join("steamapps"))
        || is_local_plain_file(&clean.join("steam.exe"));
    installation.then_some(clean)
}

/// The `candidates` that are Steam installations on this PC's drives; one on
/// a share or behind a reparse point is dropped before anything opens it.
fn installations(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut normalized = Vec::new();
    for candidate in candidates {
        let Some(clean) = validated_installation(&candidate) else {
            continue;
        };
        if !normalized.iter().any(|existing: &PathBuf| {
            crate::user_folder::same_name(existing.as_os_str(), clean.as_os_str())
        }) {
            normalized.push(clean);
        }
    }
    normalized
}

/// Runs `work` while impersonating the active user of this host's session when running as
/// `SYSTEM` (failing closed with `None` if no user is signed in), or directly outside `SYSTEM`.
/// Used when reading user-controlled Steam shortcut icons and grid artwork so `SYSTEM` cannot
/// disclose admin/SYSTEM-only images to unprivileged users.
pub fn as_session_user_strict<T>(work: impl FnOnce() -> T) -> Option<T> {
    if !crate::process::is_system() {
        return Some(work());
    }
    let token = crate::user_folder::user_token().ok()??;
    let _guard = crate::user_folder::Impersonation::begin(Some(&token)).ok()?;
    Some(work())
}

fn open_local_plain_file(path: &Path) -> Option<(std::fs::File, std::fs::Metadata)> {
    use std::os::windows::fs::OpenOptionsExt;
    if !is_local_plain_file(path) {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT_BIT)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if is_reparse_point(&meta) || !meta.is_file() {
        return None;
    }
    Some((file, meta))
}

/// Returns `(size, modified_unix_secs)` for a user-controlled local artwork file while
/// impersonating the active session user when running as `SYSTEM`, rejecting reparse points
/// and files over `max_bytes`.
pub fn stat_user_artwork(path: &Path, max_bytes: u64) -> Option<(u64, u64)> {
    as_session_user_strict(|| {
        let (_, meta) = open_local_plain_file(path)?;
        if meta.len() > max_bytes {
            return None;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        Some((meta.len(), modified))
    })?
}

/// Reads up to `max_bytes` of a user-controlled local artwork file while impersonating the
/// active session user when running as `SYSTEM`, rejecting reparse points and oversized files.
pub fn read_user_artwork(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    as_session_user_strict(|| {
        let (file, meta) = open_local_plain_file(path)?;
        if meta.len() > max_bytes {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > max_bytes {
            return None;
        }
        Some(bytes)
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steam_folder_on_a_network_share_is_never_opened() {
        let local = tempfile::tempdir().unwrap();
        std::fs::write(local.path().join("steam.exe"), b"").unwrap();
        let reached = tempfile::tempdir().unwrap();
        std::fs::write(reached.path().join("steam.exe"), b"").unwrap();
        // A share path that reaches a real installation: dropping it is what
        // keeps it out.
        let globalroot = PathBuf::from(format!(
            r"\\?\GLOBALROOT\GLOBAL??\{}",
            reached.path().display()
        ));
        assert!(globalroot.join("steam.exe").is_file());
        let found = installations(vec![
            PathBuf::from(r"\\nas\Steam"),
            PathBuf::from(r"\\?\UNC\nas\Steam"),
            PathBuf::from(r"\\.\UNC\nas\Steam"),
            globalroot,
            local.path().to_path_buf(),
        ]);
        let canonical = std::fs::canonicalize(local.path()).unwrap();
        let text = canonical.to_string_lossy();
        assert_eq!(
            found,
            [PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))]
        );
    }

    #[test]
    fn steam_installations_and_user_artwork_reject_reparse_point_junctions() {
        let temp = tempfile::tempdir().unwrap();
        let real_steam = temp.path().join("RealSteam");
        std::fs::create_dir_all(&real_steam).unwrap();
        std::fs::write(real_steam.join("steam.exe"), b"").unwrap();
        let art = real_steam.join("cover.png");
        std::fs::write(&art, b"\x89PNG\r\n\x1a\n").unwrap();

        let junction = temp.path().join("JunctionSteam");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &real_steam.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");

        assert!(validated_installation(&junction).is_none());
        assert!(validated_installation(&real_steam).is_some());
        assert!(read_user_artwork(&junction.join("cover.png"), 1024).is_none());
        assert_eq!(
            read_user_artwork(&art, 1024).as_deref(),
            Some(&b"\x89PNG\r\n\x1a\n"[..])
        );
    }
}
