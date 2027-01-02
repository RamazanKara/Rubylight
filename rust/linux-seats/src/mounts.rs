//! Strictly read-only idmapped Steam library planning and atomic mounting (finding S4 / D1).
//!
//! Never mounts the whole `steamapps/` directory (so late-created Owner `compatdata/` or
//! `shadercache/` can NEVER leak into a running seat). Mounts ONLY `steamapps/common`
//! atomically via `open_tree` + `mount_setattr` + `move_mount`, plus read-only copies of
//! `appmanifest_*.acf` manifests. Fails closed if idmapped mounts are unsupported.

use crate::model::{PolicyError, SeatSlot, has_path_traversal, validate_seat_id};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const MOUNT_ATTR_RDONLY: u64 = 0x0000_0001;
pub const MOUNT_ATTR_NOSUID: u64 = 0x0000_0002;
pub const MOUNT_ATTR_NODEV: u64 = 0x0000_0004;
pub const MOUNT_ATTR_IDMAP: u64 = 0x0010_0000;
pub const REQUIRED_LIBRARY_MOUNT_ATTRS: u64 =
    MOUNT_ATTR_RDONLY | MOUNT_ATTR_IDMAP | MOUNT_ATTR_NOSUID | MOUNT_ATTR_NODEV;

pub const IDMAP_FILESYSTEMS: &[&str] = &["ext4", "xfs", "btrfs", "f2fs", "zfs"];
pub const MAX_VDF_BYTES: usize = 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirProbe {
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub owner_uid: u32,
    pub fs_type: String,
    pub has_common: bool,
    pub common_is_symlink: bool,
    pub common_owner_uid: u32,
}

/// One validated library: ONLY `steamapps/common` (idmapped RO) + manifests staging dir (RO).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyLibraryMount {
    pub key: String,
    pub source_steamapps: PathBuf,
    pub source_common: PathBuf,
    /// Root-only `0700`-parented stage for `common` (idmapped RO) and `manifests` (RO).
    pub stage_common: PathBuf,
    pub stage_manifests: PathBuf,
    /// Inside seat: `/run/media/rubylight/<key>/steamapps/{common,...}`.
    pub seat_steamapps: PathBuf,
    /// Per-seat private writable dirs (`compatdata`, `shadercache`, `downloading`, `temp`).
    pub private_dirs: Vec<(&'static str, PathBuf, PathBuf)>,
    pub mount_attrs: u64,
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

pub fn parse_libraryfolders_vdf(content: &str) -> Result<Vec<PathBuf>, PolicyError> {
    if content.len() > MAX_VDF_BYTES {
        return Err(PolicyError("libraryfolders.vdf exceeds 1 MiB".into()));
    }
    let mut tokens = Vec::new();
    for line in content.lines() {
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
                if closed {
                    tokens.push(buf);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut paths = Vec::new();
    for pair in tokens.windows(2) {
        if pair[0].eq_ignore_ascii_case("path") && !pair[1].is_empty() {
            let p = PathBuf::from(&pair[1]);
            if seen.insert(p.clone()) {
                paths.push(p);
            }
        }
    }
    Ok(paths)
}

pub fn is_systemd_mount_path_safe(path: &Path) -> bool {
    path.is_absolute()
        && !has_path_traversal(path)
        && path.to_str().is_some_and(|s| {
            !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, ':' | '"' | '\'' | '\\' | '%' | '$'))
        })
}

pub fn is_safe_manifest_name(name: &str) -> bool {
    name.starts_with("appmanifest_")
        && name.ends_with(".acf")
        && name.len() > 16
        && name[12..name.len() - 4].bytes().all(|b| b.is_ascii_digit())
}

pub fn library_key(path: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("lib-{h:016x}")
}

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
    if probe.is_symlink || !probe.is_dir || probe.owner_uid != owner_uid {
        return Err("library root failed O_NOFOLLOW/dir/owner check".into());
    }
    if !probe.has_common || probe.common_is_symlink || probe.common_owner_uid != owner_uid {
        return Err("steamapps/common missing or failed O_NOFOLLOW/owner check".into());
    }
    if !IDMAP_FILESYSTEMS.contains(&probe.fs_type.as_str()) {
        return Err(format!(
            "filesystem '{}' does not support idmapped mounts",
            probe.fs_type
        ));
    }
    let source_steamapps = probe.path.join("steamapps");
    let source_common = source_steamapps.join("common");
    let key = library_key(&source_common);
    let stage_base = run_stage_root.join(seat_id).join(&key);
    let seat_steamapps = PathBuf::from("/run/media/rubylight")
        .join(&key)
        .join("steamapps");
    let priv_base = state_root
        .join("seats")
        .join(seat_id)
        .join("private")
        .join(&key);
    let private_dirs = ["compatdata", "shadercache", "downloading", "temp"]
        .into_iter()
        .map(|sub| (sub, priv_base.join(sub), seat_steamapps.join(sub)))
        .collect();

    Ok(ReadOnlyLibraryMount {
        key,
        source_steamapps,
        source_common,
        stage_common: stage_base.join("common"),
        stage_manifests: stage_base.join("steamapps"),
        seat_steamapps,
        private_dirs,
        mount_attrs: REQUIRED_LIBRARY_MOUNT_ATTRS,
    })
}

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

pub fn mountinfo_line_is_ro_hardened(mountinfo_line: &str, expected_target: &str) -> bool {
    let fields: Vec<&str> = mountinfo_line.split_whitespace().collect();
    fields.len() >= 6 && fields[4] == expected_target && {
        let opts: Vec<&str> = fields[5].split(',').collect();
        opts.contains(&"ro") && opts.contains(&"nosuid") && opts.contains(&"nodev")
    }
}

/// Atomic read-only idmapped mount via `open_tree` + `mount_setattr` + `move_mount` (S4).
/// Zero RW window, zero symlink TOCTOU, and **fails closed** if idmapped mounts are unsupported.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub mod linux_idmap {
    use super::REQUIRED_LIBRARY_MOUNT_ATTRS;
    use std::ffi::CString;
    use std::fs::{self, File};
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

    const OPEN_TREE_CLONE: u32 = 1;
    const OPEN_TREE_CLOEXEC: u32 = libc::O_CLOEXEC as u32;
    const MOVE_MOUNT_F_EMPTY_PATH: u32 = 0x0000_0004;

    #[repr(C)]
    struct MountAttr {
        attr_set: u64,
        attr_clr: u64,
        propagation: u64,
        userns_fd: u64,
    }

    /// Creates a short-lived user namespace mapping `owner_uid -> seat_uid` (1 ID) and
    /// `owner_gid -> seat_gid` (1 ID), returning its open `/proc/<pid>/ns/user` fd.
    fn make_idmap_userns(
        owner_uid: u32,
        owner_gid: u32,
        seat_uid: u32,
        seat_gid: u32,
    ) -> io::Result<OwnedFd> {
        let mut p_ready = [0i32; 2];
        let mut p_done = [0i32; 2];
        // SAFETY: creating two cloexec pipes with valid stack arrays.
        if unsafe { libc::pipe2(p_ready.as_mut_ptr(), libc::O_CLOEXEC) } != 0
            || unsafe { libc::pipe2(p_done.as_mut_ptr(), libc::O_CLOEXEC) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `mount-share` runs as a single-threaded short-lived helper process.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            // Child: enter fresh userns, signal parent, wait for parent to open ns/user, exit.
            // SAFETY: closing unused ends and calling unshare(CLONE_NEWUSER) in child.
            unsafe {
                libc::close(p_ready[0]);
                libc::close(p_done[1]);
                let rc = libc::unshare(libc::CLONE_NEWUSER);
                let byte = if rc == 0 { 1u8 } else { 0u8 };
                let _ = libc::write(p_ready[1], (&byte as *const u8).cast(), 1);
                libc::close(p_ready[1]);
                let mut tmp = 0u8;
                let _ = libc::read(p_done[0], (&mut tmp as *mut u8).cast(), 1);
                libc::_exit(if rc == 0 { 0 } else { 1 });
            }
        }
        // Parent: wait for child unshare, write uid_map/gid_map, open /proc/<pid>/ns/user.
        let mut ready_r = unsafe { File::from_raw_fd(p_ready[0]) };
        let done_w = unsafe { File::from_raw_fd(p_done[1]) };
        unsafe {
            libc::close(p_ready[1]);
            libc::close(p_done[0]);
        }
        let mut flag = [0u8; 1];
        let res = (|| -> io::Result<OwnedFd> {
            ready_r.read_exact(&mut flag)?;
            if flag[0] != 1 {
                return Err(io::Error::other("child unshare(CLONE_NEWUSER) failed"));
            }
            // Linux mount_setattr translates fs_id (col 1) -> visible_id (col 2).
            fs::write(
                format!("/proc/{pid}/uid_map"),
                format!("{owner_uid} {seat_uid} 1\n"),
            )?;
            fs::write(
                format!("/proc/{pid}/gid_map"),
                format!("{owner_gid} {seat_gid} 1\n"),
            )?;
            let ns = File::open(format!("/proc/{pid}/ns/user"))?;
            Ok(ns.into())
        })();
        drop(done_w);
        let mut status = 0i32;
        // SAFETY: reap our child pid.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        res
    }

    /// Atomically clones `src` (`AT_SYMLINK_NOFOLLOW`), verifies `fstat` owner == `owner_uid`,
    /// applies `MOUNT_ATTR_RDONLY | MOUNT_ATTR_IDMAP | MOUNT_ATTR_NOSUID | MOUNT_ATTR_NODEV`,
    /// and attaches it onto `dst`. Fails closed if idmapping is unsupported.
    pub fn mount_ro_idmapped(
        src: &Path,
        dst: &Path,
        owner_uid: u32,
        owner_gid: u32,
        seat_uid: u32,
        seat_gid: u32,
    ) -> io::Result<()> {
        let c_src = CString::new(src.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul in src"))?;
        let c_dst = CString::new(dst.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul in dst"))?;

        // SAFETY: `open_tree` with valid NUL-terminated path and AT_SYMLINK_NOFOLLOW.
        let tfd = unsafe {
            libc::syscall(
                libc::SYS_open_tree,
                libc::AT_FDCWD,
                c_src.as_ptr(),
                OPEN_TREE_CLONE | OPEN_TREE_CLOEXEC | (libc::AT_SYMLINK_NOFOLLOW as u32),
            )
        };
        if tfd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `tfd` is a valid detached mount fd owned by us.
        let tree = unsafe { OwnedFd::from_raw_fd(tfd as i32) };

        // Verify directory + owner directly on `tree` fd (zero TOCTOU).
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(tree.as_raw_fd(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR || st.st_uid != owner_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "open_tree target is not an owner-owned directory",
            ));
        }

        let userns = make_idmap_userns(owner_uid, owner_gid, seat_uid, seat_gid)?;
        let attr = MountAttr {
            attr_set: REQUIRED_LIBRARY_MOUNT_ATTRS,
            attr_clr: 0,
            propagation: 0,
            userns_fd: userns.as_raw_fd() as u64,
        };
        let empty = b"\0";
        // SAFETY: `mount_setattr` applies RDONLY|IDMAP|NOSUID|NODEV atomically to detached `tree`.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_mount_setattr,
                tree.as_raw_fd(),
                empty.as_ptr().cast::<libc::c_char>(),
                libc::AT_EMPTY_PATH,
                &attr as *const MountAttr,
                std::mem::size_of::<MountAttr>(),
            )
        };
        if rc != 0 {
            return Err(io::Error::new(
                io::Error::last_os_error().kind(),
                format!(
                    "mount_setattr(IDMAP|RDONLY) refused on {}: {}",
                    src.display(),
                    io::Error::last_os_error()
                ),
            ));
        }
        // SAFETY: attach the already-hardened detached mount onto `dst`.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_move_mount,
                tree.as_raw_fd(),
                empty.as_ptr().cast::<libc::c_char>(),
                libc::AT_FDCWD,
                c_dst.as_ptr(),
                MOVE_MOUNT_F_EMPTY_PATH,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Probes whether `open_tree` + `mount_setattr(MOUNT_ATTR_IDMAP)` works on `probe_dir` (`doctor`).
    pub fn probe_idmap_support(probe_dir: &Path) -> Result<(), String> {
        let c_src =
            CString::new(probe_dir.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
        let tfd = unsafe {
            libc::syscall(
                libc::SYS_open_tree,
                libc::AT_FDCWD,
                c_src.as_ptr(),
                OPEN_TREE_CLONE | OPEN_TREE_CLOEXEC | (libc::AT_SYMLINK_NOFOLLOW as u32),
            )
        };
        if tfd < 0 {
            return Err(format!(
                "open_tree unavailable: {}",
                io::Error::last_os_error()
            ));
        }
        let tree = unsafe { OwnedFd::from_raw_fd(tfd as i32) };
        let userns =
            make_idmap_userns(0, 0, 1, 1).map_err(|e| format!("userns for idmap failed: {e}"))?;
        let attr = MountAttr {
            attr_set: REQUIRED_LIBRARY_MOUNT_ATTRS,
            attr_clr: 0,
            propagation: 0,
            userns_fd: userns.as_raw_fd() as u64,
        };
        let empty = b"\0";
        let rc = unsafe {
            libc::syscall(
                libc::SYS_mount_setattr,
                tree.as_raw_fd(),
                empty.as_ptr().cast::<libc::c_char>(),
                libc::AT_EMPTY_PATH,
                &attr as *const MountAttr,
                std::mem::size_of::<MountAttr>(),
            )
        };
        if rc != 0 {
            return Err(format!(
                "kernel/filesystem refused idmapped mount on {}: {}",
                probe_dir.display(),
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }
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
            has_common: true,
            common_is_symlink: false,
            common_owner_uid: 1000,
        }
    }

    #[test]
    fn mounts_only_common_and_manifests_never_whole_steamapps_s4() {
        let plan = build_seat_mount_plan(
            "001122334455",
            SeatSlot::new(1).unwrap(),
            1000,
            Path::new("/var/lib/rubylight-seats"),
            Path::new("/run/rubylight-seats/stage"),
            &[good_probe("/games/steam", "btrfs")],
        )
        .unwrap();
        assert_eq!(plan.libraries.len(), 1);
        let lib = &plan.libraries[0];
        assert_eq!(
            lib.source_common,
            PathBuf::from("/games/steam/steamapps/common")
        );
        assert_eq!(lib.mount_attrs, REQUIRED_LIBRARY_MOUNT_ATTRS);
        assert!(is_safe_manifest_name("appmanifest_730.acf"));
        assert!(!is_safe_manifest_name("compatdata"));
        assert!(!is_safe_manifest_name("appmanifest_../evil.acf"));
    }

    #[test]
    fn mount_validator_rejects_symlinks_wrong_owner_and_unsupported_fs_s4() {
        let mut sym = good_probe("/games/a", "ext4");
        sym.common_is_symlink = true;
        let mut wrong_uid = good_probe("/games/b", "ext4");
        wrong_uid.common_owner_uid = 980;
        let ntfs = good_probe("/games/c", "ntfs3");
        let trav = good_probe("/games/../etc", "ext4");
        let plan = build_seat_mount_plan(
            "001122334455",
            SeatSlot::new(1).unwrap(),
            1000,
            Path::new("/var/lib/rubylight-seats"),
            Path::new("/run/rubylight-seats/stage"),
            &[sym, wrong_uid, ntfs, trav],
        )
        .unwrap();
        assert!(plan.libraries.is_empty());
        assert_eq!(plan.skipped.len(), 4);
    }

    #[test]
    fn vdf_and_mountinfo_validation() {
        let vdf = "\"libraryfolders\"\n{\n\"0\" { \"path\" \"/games/steam\" }\n}\n";
        assert_eq!(
            parse_libraryfolders_vdf(vdf).unwrap(),
            vec![PathBuf::from("/games/steam")]
        );
        assert!(mountinfo_line_is_ro_hardened(
            "1 2 3:4 /s /t ro,nosuid,nodev - btrfs /dev/x rw",
            "/t"
        ));
        assert!(!mountinfo_line_is_ro_hardened(
            "1 2 3:4 /s /t rw,nosuid,nodev - btrfs /dev/x rw",
            "/t"
        ));
    }
}
