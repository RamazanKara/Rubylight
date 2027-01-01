//! Strictly read-only idmapped Steam library planning and validation (finding D1).
//!
//! Shared owner Steam libraries are ALWAYS mounted read-only (`MOUNT_ATTR_RDONLY |
//! MOUNT_ATTR_IDMAP | MOUNT_ATTR_NOSUID | MOUNT_ATTR_NODEV`). Writable shared libraries
//! and shared writable `rubylight-games` game binaries are forbidden so a compromised
//! seat can never overwrite executables run by the Owner or another seat.

use crate::model::{PolicyError, SeatSlot, has_path_traversal, validate_seat_id};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Linux `mount_setattr(2)` attribute bitmasks (`include/uapi/linux/mount.h`).
pub const MOUNT_ATTR_RDONLY: u64 = 0x0000_0001;
pub const MOUNT_ATTR_NOSUID: u64 = 0x0000_0002;
pub const MOUNT_ATTR_NODEV: u64 = 0x0000_0004;
pub const MOUNT_ATTR_IDMAP: u64 = 0x0010_0000;

/// Mandatory flags for every shared Steam library mount (D1: strictly read-only).
pub const REQUIRED_LIBRARY_MOUNT_ATTRS: u64 =
    MOUNT_ATTR_RDONLY | MOUNT_ATTR_IDMAP | MOUNT_ATTR_NOSUID | MOUNT_ATTR_NODEV;

/// Filesystems that support kernel idmapped mounts (`mount_setattr`).
pub const IDMAP_FILESYSTEMS: &[&str] = &["ext4", "xfs", "btrfs", "f2fs", "zfs"];

/// Maximum `libraryfolders.vdf` size accepted from the owner's Steam config (1 MiB).
pub const MAX_VDF_BYTES: usize = 1024 * 1024;

/// Verified metadata of a candidate library directory (injected in tests, queried via `O_NOFOLLOW` in OS adapter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirProbe {
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub owner_uid: u32,
    pub fs_type: String,
    pub has_steamapps: bool,
    pub steamapps_is_symlink: bool,
    pub steamapps_owner_uid: u32,
    /// Subdirectories (`compatdata`, `shadercache`, `downloading`, `temp`) already present
    /// inside `steamapps` so systemd never tries `mkdir` on a read-only mount.
    pub existing_subdirs: BTreeSet<String>,
}

/// One validated, strictly read-only library mount entry for a seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyLibraryMount {
    /// Deterministic safe directory key under `/run/media/rubylight/<key>`.
    pub key: String,
    /// Host path to `<library>/steamapps` (owned by owner UID, no symlinks).
    pub source_steamapps: PathBuf,
    /// Root-only staging mountpoint under `/run/rubylight-seats/stage/<seat_id>/<key>`.
    pub stage_path: PathBuf,
    /// Target path inside the seat's private `/run/media` namespace.
    pub seat_target: PathBuf,
    /// Per-seat private writable overlays (compatdata, shadercache, downloading, temp).
    pub private_overlays: Vec<PrivateOverlayMount>,
    /// Mandatory `mount_setattr` flags (always includes `RDONLY | IDMAP | NOSUID | NODEV`).
    pub mount_attrs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateOverlayMount {
    pub subdir: &'static str,
    pub host_private_dir: PathBuf,
    pub seat_target: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedLibrary {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatMountPlan {
    pub seat_id: String,
    pub slot: SeatSlot,
    pub seat_home: PathBuf,
    pub stage_root: PathBuf,
    pub libraries: Vec<ReadOnlyLibraryMount>,
    pub skipped: Vec<SkippedLibrary>,
}

/// Parses Steam's `config/libraryfolders.vdf` (plain text Valve KeyValues) and extracts
/// `"path"` values. Bounded to `MAX_VDF_BYTES`; ignores malformed lines cleanly.
pub fn parse_libraryfolders_vdf(content: &str) -> Result<Vec<PathBuf>, PolicyError> {
    if content.len() > MAX_VDF_BYTES {
        return Err(PolicyError(format!(
            "libraryfolders.vdf exceeds {MAX_VDF_BYTES} bytes"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut paths = Vec::new();
    for line in content.lines() {
        let mut tokens = parse_quoted_pair(line);
        if let Some((key, val)) = tokens.take()
            && key.eq_ignore_ascii_case("path")
            && !val.is_empty()
        {
            let p = PathBuf::from(val);
            if seen.insert(p.clone()) {
                paths.push(p);
            }
        }
    }
    Ok(paths)
}

fn parse_quoted_pair(line: &str) -> Option<(String, String)> {
    let mut parts = Vec::with_capacity(2);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            break;
        }
        if c == '"' {
            let mut buf = String::new();
            let mut closed = false;
            while let Some(inner) = chars.next() {
                if inner == '\\' {
                    if let Some(esc) = chars.next() {
                        buf.push(esc);
                    }
                } else if inner == '"' {
                    closed = true;
                    break;
                } else {
                    buf.push(inner);
                }
            }
            if !closed {
                return None;
            }
            parts.push(buf);
            if parts.len() == 2 {
                return Some((parts.remove(0), parts.remove(0)));
            }
        }
    }
    None
}

/// Checks if a path contains characters forbidden in systemd `BindPaths=` / `BindReadOnlyPaths=`.
pub fn is_systemd_mount_path_safe(path: &Path) -> bool {
    if !path.is_absolute() || has_path_traversal(path) {
        return false;
    }
    let Some(s) = path.to_str() else {
        return false;
    };
    !s.is_empty()
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, ':' | '"' | '\'' | '\\' | '%' | '$' | '\n' | '\r')
        })
}

/// Stable 16-hex-char FNV-1a key for a library path (never leaks raw paths into mount names).
pub fn library_key(path: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("lib-{h:016x}")
}

/// Validates a single probed library directory and builds its strictly read-only mount spec.
pub fn validate_library_probe(
    probe: &DirProbe,
    owner_uid: u32,
    seat_id: &str,
    state_root: &Path,
    run_stage_root: &Path,
) -> Result<ReadOnlyLibraryMount, String> {
    if !is_systemd_mount_path_safe(&probe.path) {
        return Err("path contains forbidden characters or traversal".into());
    }
    if probe.is_symlink {
        return Err("library root is a symlink (O_NOFOLLOW refused)".into());
    }
    if !probe.is_dir {
        return Err("library root is not a directory".into());
    }
    if probe.owner_uid != owner_uid {
        return Err(format!(
            "library root owned by uid {}, expected owner {owner_uid}",
            probe.owner_uid
        ));
    }
    if !probe.has_steamapps {
        return Err("missing steamapps directory".into());
    }
    if probe.steamapps_is_symlink {
        return Err("steamapps is a symlink (O_NOFOLLOW refused)".into());
    }
    if probe.steamapps_owner_uid != owner_uid {
        return Err(format!(
            "steamapps owned by uid {}, expected owner {owner_uid}",
            probe.steamapps_owner_uid
        ));
    }
    if !IDMAP_FILESYSTEMS.contains(&probe.fs_type.as_str()) {
        return Err(format!(
            "filesystem '{}' does not support idmapped mounts",
            probe.fs_type
        ));
    }

    let source_steamapps = probe.path.join("steamapps");
    let key = library_key(&source_steamapps);
    let stage_path = run_stage_root.join(seat_id).join(&key);
    let seat_target = PathBuf::from("/run/media/rubylight")
        .join(&key)
        .join("steamapps");
    let priv_base = state_root.join("seats").join(seat_id).join("private").join(&key);

    let private_overlays = ["compatdata", "shadercache", "downloading", "temp"]
        .into_iter()
        .filter(|subdir| probe.existing_subdirs.contains(*subdir))
        .map(|subdir| PrivateOverlayMount {
            subdir,
            host_private_dir: priv_base.join(subdir),
            seat_target: seat_target.join(subdir),
        })
        .collect();

    Ok(ReadOnlyLibraryMount {
        key,
        source_steamapps,
        stage_path,
        seat_target,
        private_overlays,
        mount_attrs: REQUIRED_LIBRARY_MOUNT_ATTRS,
    })
}

/// Builds the full mount plan for a seat from probed owner libraries.
pub fn build_seat_mount_plan(
    seat_id: &str,
    slot: SeatSlot,
    owner_uid: u32,
    state_root: &Path,
    run_stage_root: &Path,
    probes: &[DirProbe],
) -> Result<SeatMountPlan, PolicyError> {
    validate_seat_id(seat_id)?;
    let mut libraries = Vec::new();
    let mut skipped = Vec::new();
    for probe in probes {
        match validate_library_probe(probe, owner_uid, seat_id, state_root, run_stage_root) {
            Ok(lib) => libraries.push(lib),
            Err(reason) => skipped.push(SkippedLibrary {
                path: probe.path.clone(),
                reason,
            }),
        }
    }
    Ok(SeatMountPlan {
        seat_id: seat_id.to_owned(),
        slot,
        seat_home: state_root.join("seats").join(seat_id).join("home"),
        stage_root: run_stage_root.join(seat_id),
        libraries,
        skipped,
    })
}

/// Verifies a parsed `/proc/self/mountinfo` line enforces `ro`, `nosuid`, and `nodev`.
pub fn mountinfo_line_is_ro_hardened(mountinfo_line: &str, expected_target: &str) -> bool {
    let fields: Vec<&str> = mountinfo_line.split_whitespace().collect();
    if fields.len() < 6 {
        return false;
    }
    if fields[4] != expected_target {
        return false;
    }
    let opts: Vec<&str> = fields[5].split(',').collect();
    opts.contains(&"ro") && opts.contains(&"nosuid") && opts.contains(&"nodev")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good_probe(path: &str, fs: &str) -> DirProbe {
        DirProbe {
            path: PathBuf::from(path),
            is_dir: true,
            is_symlink: false,
            owner_uid: 1000,
            fs_type: fs.into(),
            has_steamapps: true,
            steamapps_is_symlink: false,
            steamapps_owner_uid: 1000,
            existing_subdirs: ["compatdata", "shadercache", "downloading", "temp"]
                .into_iter()
                .map(String::from)
                .collect(),
        }
    }

    #[test]
    fn shared_steam_libraries_are_always_strictly_read_only_d1() {
        let probes = vec![good_probe("/games/steam", "btrfs")];
        let plan = build_seat_mount_plan(
            "001122334455",
            SeatSlot::new(1).unwrap(),
            1000,
            Path::new("/var/lib/rubylight-seats"),
            Path::new("/run/rubylight-seats/stage"),
            &probes,
        )
        .unwrap();
        assert_eq!(plan.libraries.len(), 1);
        let lib = &plan.libraries[0];
        assert_eq!(lib.mount_attrs & MOUNT_ATTR_RDONLY, MOUNT_ATTR_RDONLY);
        assert_eq!(lib.mount_attrs & MOUNT_ATTR_IDMAP, MOUNT_ATTR_IDMAP);
        assert_eq!(lib.mount_attrs & MOUNT_ATTR_NOSUID, MOUNT_ATTR_NOSUID);
        assert_eq!(lib.mount_attrs & MOUNT_ATTR_NODEV, MOUNT_ATTR_NODEV);
        // Only seat-private overlays exist as writable paths.
        let subdirs: Vec<&str> = lib.private_overlays.iter().map(|o| o.subdir).collect();
        assert_eq!(subdirs, vec!["compatdata", "shadercache", "downloading", "temp"]);
    }

    #[test]
    fn mount_validator_rejects_symlinks_wrong_owner_traversal_and_unsafe_fs_d1() {
        let mut sym_root = good_probe("/games/a", "ext4");
        sym_root.is_symlink = true;
        let mut sym_apps = good_probe("/games/b", "ext4");
        sym_apps.steamapps_is_symlink = true;
        let mut wrong_owner = good_probe("/games/c", "ext4");
        wrong_owner.steamapps_owner_uid = 980;
        let bad_fs = good_probe("/games/d", "ntfs3");
        let traversal = good_probe("/games/../etc", "ext4");
        let colon = good_probe("/games/bad:dir", "ext4");

        let plan = build_seat_mount_plan(
            "001122334455",
            SeatSlot::new(1).unwrap(),
            1000,
            Path::new("/var/lib/rubylight-seats"),
            Path::new("/run/rubylight-seats/stage"),
            &[sym_root, sym_apps, wrong_owner, bad_fs, traversal, colon],
        )
        .unwrap();
        assert!(plan.libraries.is_empty());
        assert_eq!(plan.skipped.len(), 6);
    }

    #[test]
    fn vdf_parser_extracts_unique_library_paths() {
        let vdf = r#"
        "libraryfolders"
        {
            "0"
            {
                "path"      "/home/alice/.local/share/Steam"
                "label"     ""
            }
            "1"
            {
                "path"      "/mnt/nvme/SteamLibrary"
            }
            "2"
            {
                "path"      "/mnt/nvme/SteamLibrary"
            }
        }
        "#;
        let paths = parse_libraryfolders_vdf(vdf).unwrap();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/alice/.local/share/Steam"),
                PathBuf::from("/mnt/nvme/SteamLibrary")
            ]
        );
    }

    #[test]
    fn mountinfo_checker_requires_ro_nosuid_nodev_d1() {
        let good = "142 30 259:2 /games/steamapps /run/media/rubylight/lib-1/steamapps ro,nosuid,nodev,relatime - btrfs /dev/nvme0n1p2 rw";
        let rw = "142 30 259:2 /games/steamapps /run/media/rubylight/lib-1/steamapps rw,nosuid,nodev - btrfs /dev/nvme0n1p2 rw";
        let suid = "142 30 259:2 /games/steamapps /run/media/rubylight/lib-1/steamapps ro,nodev - btrfs /dev/nvme0n1p2 rw";
        assert!(mountinfo_line_is_ro_hardened(
            good,
            "/run/media/rubylight/lib-1/steamapps"
        ));
        assert!(!mountinfo_line_is_ro_hardened(
            rw,
            "/run/media/rubylight/lib-1/steamapps"
        ));
        assert!(!mountinfo_line_is_ro_hardened(
            suid,
            "/run/media/rubylight/lib-1/steamapps"
        ));
    }
}
