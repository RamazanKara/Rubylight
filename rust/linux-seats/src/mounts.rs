//! Strictly read-only idmapped Steam `common`-only mounts + RO manifest staging (S4 / D1).

use crate::model::{PolicyError, has_path_traversal};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const REQUIRED_ATTRS: u64 = 0x0010_0007; // RDONLY|NOSUID|NODEV|IDMAP
pub const IDMAP_FS: &[&str] = &["ext4", "xfs", "btrfs", "f2fs", "zfs"];
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryMount {
    pub source_steamapps: PathBuf,
    pub source_common: PathBuf,
    pub stage_common: PathBuf,
    pub stage_manifests: PathBuf,
    pub seat_steamapps: PathBuf,
    pub private_dirs: Vec<(PathBuf, PathBuf)>,
}

pub fn parse_libraryfolders_vdf(content: &str) -> Result<Vec<PathBuf>, PolicyError> {
    if content.len() > 1024 * 1024 {
        return Err(PolicyError("libraryfolders.vdf exceeds 1 MiB".into()));
    }
    let mut toks = Vec::new();
    for line in content.lines() {
        let mut ch = line.chars().peekable();
        while let Some(c) = ch.next() {
            if c == '/' && ch.peek() == Some(&'/') {
                break;
            }
            if c == '"' {
                let mut s = String::new();
                while let Some(x) = ch.next() {
                    if x == '\\' {
                        if let Some(e) = ch.next() {
                            s.push(e);
                        }
                    } else if x == '"' {
                        toks.push(s);
                        break;
                    } else {
                        s.push(x);
                    }
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    Ok(toks
        .windows(2)
        .filter(|w| w[0].eq_ignore_ascii_case("path") && !w[1].is_empty())
        .map(|w| PathBuf::from(&w[1]))
        .filter(|p| seen.insert(p.clone()))
        .collect())
}

pub fn is_safe_manifest_name(name: &str) -> bool {
    name.starts_with("appmanifest_")
        && name.ends_with(".acf")
        && name.len() > 16
        && name[12..name.len() - 4].bytes().all(|b| b.is_ascii_digit())
}

fn path_safe(path: &Path) -> bool {
    path.is_absolute()
        && !has_path_traversal(path)
        && path.to_str().is_some_and(|s| {
            !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, ':' | '"' | '\'' | '\\' | '%' | '$'))
        })
}

pub fn plan_library(
    root: &Path,
    owner_uid: u32,
    fs_type: &str,
    seat_id: &str,
    state_root: &Path,
    stage_root: &Path,
) -> Option<LibraryMount> {
    if !path_safe(root) || !IDMAP_FS.contains(&fs_type) {
        return None;
    }
    let r = fs::symlink_metadata(root).ok()?;
    let sa = root.join("steamapps");
    let com = sa.join("common");
    let c = fs::symlink_metadata(&com).ok()?;
    if r.file_type().is_symlink()
        || !r.is_dir()
        || r.uid() != owner_uid
        || c.file_type().is_symlink()
        || !c.is_dir()
        || c.uid() != owner_uid
    {
        return None;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in com.to_string_lossy().as_bytes() {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    let key = format!("lib-{h:016x}");
    let stage = stage_root.join(seat_id).join(&key);
    let seat_sa = PathBuf::from("/run/media/rubylight")
        .join(&key)
        .join("steamapps");
    let priv_b = state_root
        .join("seats")
        .join(seat_id)
        .join("private")
        .join(&key);
    let private_dirs = ["compatdata", "shadercache", "downloading", "temp"]
        .into_iter()
        .map(|s| (priv_b.join(s), seat_sa.join(s)))
        .collect();
    Some(LibraryMount {
        source_steamapps: sa,
        source_common: com,
        stage_common: stage.join("common"),
        stage_manifests: stage.join("steamapps"),
        seat_steamapps: seat_sa,
        private_dirs,
    })
}

pub fn probe_owner_libraries(
    owner_home: &Path,
    owner_uid: u32,
    seat_id: &str,
    state_root: &Path,
    stage_root: &Path,
) -> Vec<LibraryMount> {
    let Ok(vdf) =
        fs::read_to_string(owner_home.join(".local/share/Steam/config/libraryfolders.vdf"))
    else {
        return vec![];
    };
    let Ok(paths) = parse_libraryfolders_vdf(&vdf) else {
        return vec![];
    };
    let mi = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    paths
        .into_iter()
        .filter_map(|p| {
            let t = p.to_string_lossy();
            let fs = mi
                .lines()
                .filter_map(|l| {
                    let (pre, post) = l.split_once(" - ")?;
                    let mnt = pre.split_whitespace().nth(4)?;
                    let fstype = post.split_whitespace().next()?;
                    (t == mnt || t.starts_with(&format!("{mnt}/")) || mnt == "/")
                        .then_some((mnt.len(), fstype))
                })
                .max_by_key(|(len, _)| *len)?
                .1;
            plan_library(&p, owner_uid, fs, seat_id, state_root, stage_root)
        })
        .collect()
}

pub fn mountinfo_line_is_ro_hardened(line: &str, expected_target: &str) -> bool {
    let f: Vec<&str> = line.split_whitespace().collect();
    f.len() >= 6 && f[4] == expected_target && {
        let o: Vec<&str> = f[5].split(',').collect();
        o.contains(&"ro") && o.contains(&"nosuid") && o.contains(&"nodev")
    }
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub mod linux_idmap {
    use super::REQUIRED_ATTRS;
    use std::ffi::CString;
    use std::fs::{self, File};
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

    #[repr(C)]
    struct MountAttr {
        attr_set: u64,
        attr_clr: u64,
        propagation: u64,
        userns_fd: u64,
    }

    fn make_userns(o_uid: u32, o_gid: u32, s_uid: u32, s_gid: u32) -> io::Result<OwnedFd> {
        let (mut r, mut d) = ([0i32; 2], [0i32; 2]);
        if unsafe {
            libc::pipe2(r.as_mut_ptr(), libc::O_CLOEXEC) != 0
                || libc::pipe2(d.as_mut_ptr(), libc::O_CLOEXEC) != 0
        } {
            return Err(io::Error::last_os_error());
        }
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            unsafe {
                libc::close(r[0]);
                libc::close(d[1]);
                let rc = libc::unshare(libc::CLONE_NEWUSER);
                let b = u8::from(rc == 0);
                let _ = libc::write(r[1], (&raw const b).cast(), 1);
                libc::close(r[1]);
                let mut t = 0u8;
                let _ = libc::read(d[0], (&raw mut t).cast(), 1);
                libc::_exit(i32::from(rc != 0));
            }
        }
        let (mut rr, dw) = unsafe { (File::from_raw_fd(r[0]), File::from_raw_fd(d[1])) };
        unsafe {
            libc::close(r[1]);
            libc::close(d[0]);
        }
        let mut flag = [0u8; 1];
        let res = (|| -> io::Result<OwnedFd> {
            rr.read_exact(&mut flag)?;
            if flag[0] != 1 {
                return Err(io::Error::other("child unshare(CLONE_NEWUSER) failed"));
            }
            fs::write(
                format!("/proc/{pid}/uid_map"),
                format!("{o_uid} {s_uid} 1\n"),
            )?;
            fs::write(
                format!("/proc/{pid}/gid_map"),
                format!("{o_gid} {s_gid} 1\n"),
            )?;
            Ok(File::open(format!("/proc/{pid}/ns/user"))?.into())
        })();
        drop(dw);
        let mut st = 0i32;
        unsafe {
            libc::waitpid(pid, &mut st, 0);
        }
        res
    }

    fn open_tree_and_idmap(
        src: &Path,
        o_uid: u32,
        o_gid: u32,
        s_uid: u32,
        s_gid: u32,
        check_owner: bool,
    ) -> io::Result<OwnedFd> {
        let c = CString::new(src.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul"))?;
        let tfd = unsafe {
            libc::syscall(
                libc::SYS_open_tree,
                libc::AT_FDCWD,
                c.as_ptr(),
                1u32 | (libc::O_CLOEXEC as u32) | (libc::AT_SYMLINK_NOFOLLOW as u32),
            )
        };
        if tfd < 0 {
            return Err(io::Error::last_os_error());
        }
        let tree = unsafe { OwnedFd::from_raw_fd(tfd as i32) };
        if check_owner {
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(tree.as_raw_fd(), &mut st) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR || st.st_uid != o_uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "open_tree target failed owner/dir check",
                ));
            }
        }
        let ns = make_userns(o_uid, o_gid, s_uid, s_gid)?;
        let attr = MountAttr {
            attr_set: REQUIRED_ATTRS,
            attr_clr: 0,
            propagation: 0,
            userns_fd: ns.as_raw_fd() as u64,
        };
        let empty = b"\0";
        if unsafe {
            libc::syscall(
                libc::SYS_mount_setattr,
                tree.as_raw_fd(),
                empty.as_ptr().cast::<libc::c_char>(),
                libc::AT_EMPTY_PATH,
                &raw const attr,
                std::mem::size_of::<MountAttr>(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(tree)
    }

    pub fn mount_ro_idmapped(
        src: &Path,
        dst: &Path,
        o_uid: u32,
        o_gid: u32,
        s_uid: u32,
        s_gid: u32,
    ) -> io::Result<()> {
        let tree = open_tree_and_idmap(src, o_uid, o_gid, s_uid, s_gid, true)?;
        let c_dst = CString::new(dst.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "nul"))?;
        let empty = b"\0";
        if unsafe {
            libc::syscall(
                libc::SYS_move_mount,
                tree.as_raw_fd(),
                empty.as_ptr().cast::<libc::c_char>(),
                libc::AT_FDCWD,
                c_dst.as_ptr(),
                4u32,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn probe_idmap_support(dir: &Path) -> Result<(), String> {
        open_tree_and_idmap(dir, 0, 0, 1, 1, false)
            .map(|_| ())
            .map_err(|e| format!("idmapped mount refused on {}: {e}", dir.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn mounts_only_common_rejects_symlinks_ntfs_and_bad_manifests_s4() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("steam");
        fs::create_dir_all(lib.join("steamapps/common")).unwrap();
        let uid = fs::metadata(&lib).unwrap().uid();
        let p = plan_library(&lib, uid, "btrfs", "001122334455", tmp.path(), tmp.path()).unwrap();
        assert_eq!(p.source_common, lib.join("steamapps/common"));
        assert!(plan_library(&lib, uid, "ntfs3", "001122334455", tmp.path(), tmp.path()).is_none());
        assert!(
            plan_library(
                &lib,
                uid + 1,
                "ext4",
                "001122334455",
                tmp.path(),
                tmp.path()
            )
            .is_none()
        );
        let sym = tmp.path().join("sym");
        symlink(&lib, &sym).unwrap();
        assert!(plan_library(&sym, uid, "ext4", "001122334455", tmp.path(), tmp.path()).is_none());
        assert!(
            is_safe_manifest_name("appmanifest_730.acf") && !is_safe_manifest_name("compatdata")
        );
        assert_eq!(
            parse_libraryfolders_vdf("\"libraryfolders\" { \"0\" { \"path\" \"/games/steam\" } }")
                .unwrap(),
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
