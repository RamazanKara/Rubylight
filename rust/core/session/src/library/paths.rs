//! Shared path validation and containment helpers for untrusted launcher and emulator records.
//!
//! Rejects control characters, parent traversal, non-absolute paths, Windows device/extended
//! prefixes and network/UNC paths, and verifies canonical containment for resolved files so
//! symlinks cannot escape the source's allowed directory.
use super::folder_key;
use std::path::{Component, Path, PathBuf};

/// Whether `raw` contains characters that must never appear in a file path or CLI argument.
pub fn has_forbidden_chars(raw: &str) -> bool {
    raw.is_empty() || raw.contains(['\0', '\r', '\n'])
}

/// Whether `raw` names a Windows device/extended prefix or network/UNC share path.
pub fn is_network_or_device_path(raw: &str) -> bool {
    raw.starts_with(r"\\")
        || raw.starts_with("//")
        || (cfg!(windows) && crate::nucleus::generic::on_this_pc(raw).is_none())
}

/// Validate an absolute local path from an external playlist, config or database record.
pub fn is_safe_abs_path(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    let trimmed = raw.trim();
    if has_forbidden_chars(trimmed) || is_network_or_device_path(trimmed) {
        return false;
    }
    if !path.is_absolute() {
        return false;
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return false;
    }
    if trimmed.starts_with('/') && trimmed.contains('\\') {
        return false;
    }
    true
}

/// Validate a relative path from an external manifest, refusing traversal, drive/stream colons,
/// leading separators and control characters.
pub fn is_safe_rel_path(value: &str) -> bool {
    if has_forbidden_chars(value)
        || value.contains(':')
        || value.starts_with(['/', '\\'])
        || value.split(['/', '\\']).any(|part| part == "..")
    {
        return false;
    }
    Path::new(value)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

/// Strip Windows' extended-length verbatim prefix (`\\?\C:\...` -> `C:\...`) after
/// `canonicalize()` so saved launch paths, covers and canonical IDs stay clean.
pub fn clean_canonical(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(raw) = path.to_str()
            && let Some(rest) = raw.strip_prefix(r"\\?\")
        {
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
            {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

/// Resolve `candidate` as a regular file whose canonical path stays strictly inside one of
/// `allowed_roots`. Never follows a symlink to a file outside those roots.
pub fn checked_file_within(candidate: &Path, allowed_roots: &[&Path]) -> Option<PathBuf> {
    if !is_safe_abs_path(candidate) {
        return None;
    }
    let meta = std::fs::symlink_metadata(candidate).ok()?;
    let target_is_file = if meta.file_type().is_symlink() {
        std::fs::metadata(candidate).ok()?.is_file()
    } else {
        meta.is_file()
    };
    if !target_is_file {
        return None;
    }
    let canonical = std::fs::canonicalize(candidate).ok()?;
    if !canonical.is_file() {
        return None;
    }
    for root in allowed_roots {
        if !is_safe_abs_path(root) {
            continue;
        }
        let Ok(canon_root) = std::fs::canonicalize(root) else {
            continue;
        };
        if canonical.starts_with(&canon_root) {
            return Some(clean_canonical(canonical));
        }
    }
    None
}

/// Resolve `candidate` as a regular file (checking symlink target stays inside its parent when
/// symlinked) without requiring an explicit separate root list.
pub fn checked_local_file(candidate: &Path) -> Option<PathBuf> {
    if !is_safe_abs_path(candidate) {
        return None;
    }
    let meta = std::fs::symlink_metadata(candidate).ok()?;
    if meta.file_type().is_symlink() {
        let canonical = std::fs::canonicalize(candidate).ok()?;
        let parent = std::fs::canonicalize(candidate.parent()?).ok()?;
        return (canonical.is_file() && canonical.starts_with(&parent))
            .then(|| clean_canonical(canonical));
    }
    meta.is_file().then(|| candidate.to_path_buf())
}

/// Canonical normalized key for a ROM file path, used to derive a single stable `rom:<path>` ID
/// regardless of which emulator or playlist discovered the file.
pub fn canonical_rom_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path)
        .map(clean_canonical)
        .unwrap_or_else(|_| path.to_path_buf());
    folder_key(&resolved.to_string_lossy())
}

/// Stable `Source::Emulator` identifier for a ROM file: `rom:<canonical normalized path>`.
pub fn canonical_rom_id(path: &Path) -> String {
    format!("rom:{}", canonical_rom_key(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unc_control_chars_traversal_and_escaping_symlinks() {
        assert!(!is_safe_abs_path(Path::new(r"\\attacker\share\game.iso")));
        assert!(!is_safe_abs_path(Path::new("//attacker/share/game.iso")));
        assert!(!is_safe_abs_path(Path::new("/roms/a\nb.iso")));
        assert!(!is_safe_abs_path(Path::new("/roms/a\rb.iso")));
        assert!(!is_safe_abs_path(Path::new("/roms/../escape.iso")));
        assert!(!is_safe_abs_path(Path::new("relative/game.iso")));

        assert!(!is_safe_rel_path("../escape"));
        assert!(!is_safe_rel_path("a\nb"));
        assert!(!is_safe_rel_path("a:b"));
        assert!(!is_safe_rel_path("/abs"));
        assert!(is_safe_rel_path("bin/game.x86_64"));

        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let allowed = dir.path().join("media");
            let outside = dir.path().join("secret.txt");
            std::fs::create_dir_all(&allowed).unwrap();
            std::fs::write(&outside, b"secret").unwrap();
            let link = allowed.join("escape.png");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(checked_file_within(&link, &[&allowed]).is_none());
            assert!(checked_file_within(&outside, &[&allowed]).is_none());
            let ok = allowed.join("ok.png");
            std::fs::write(&ok, b"png").unwrap();
            assert!(checked_file_within(&ok, &[&allowed]).is_some());
        }
    }
}
