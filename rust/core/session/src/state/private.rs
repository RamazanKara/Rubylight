//! Writing the profile's private files ([`crate::private_files`]). A save puts a new file in the old
//! one's place, so each new file is made with its own access list, before anything is in it.
use super::ProfileFiles;
use crate::{paths, private_files::is_private};
use std::{
    ffi::OsStr,
    fs::File,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

/// The installed host's private files under names its settings give them.
static NAMED: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Keeps `files`, the installed host's own, private under whatever name its settings give them.
fn keep_private(files: Vec<PathBuf>) {
    let _ = NAMED.set(files);
}

impl ProfileFiles {
    /// Keeps the private files of `profile` private from the next save on, if it is the installed
    /// host's. For whoever saves to it, before the first save.
    pub fn keep_private(&self, profile: &Path) {
        let folder = |path: &Path| path.canonicalize().ok();
        if folder(profile).is_some_and(|it| Some(it) == folder(&paths::installed_profile())) {
            keep_private(self.private());
        }
    }

    /// The private files under the names the settings give them, but only in the installed
    /// host's folder.
    pub fn private(&self) -> Vec<PathBuf> {
        self.private_in(&paths::data_root())
    }

    fn private_in(&self, installed: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = [&self.paired, &self.credentials, &self.aliases, &self.key]
            .map(PathBuf::clone)
            .into();
        files.retain(|file| inside(file, installed));
        files
    }
}

/// Whether two names are the same to Windows, which ignores their case.
fn same(a: &OsStr, b: &OsStr) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Whether `path` is `folder` or in it, once each `..` in it is followed, as Windows does by name.
fn inside(path: &Path, folder: &Path) -> bool {
    // The target may be brand new. Compare its existing parent with the installed
    // folder as Windows resolves it, including an administrator's junction and
    // verbatim drive names. Never resolve a potentially linked target file.
    inside_by_name(path, folder)
        || path.parent().is_some_and(|parent| {
            matches!((parent.canonicalize(), folder.canonicalize()),
                (Ok(parent), Ok(folder)) if inside_by_name(&parent, &folder))
        })
}

fn inside_by_name(path: &Path, folder: &Path) -> bool {
    let mut parts = Vec::new();
    for part in path.components() {
        if part == Component::ParentDir {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    let folder: Vec<_> = folder.components().collect();
    parts.len() >= folder.len()
        && parts
            .iter()
            .zip(&folder)
            .all(|(own, part)| same(own.as_os_str(), part.as_os_str()))
}

/// Whether the file at `path` is one of the installed host's private files. Every other profile is
/// its user's, in a folder of their own.
fn applies(path: &Path, installed: &Path) -> bool {
    (is_private(path) && inside(path, installed))
        || NAMED.get().is_some_and(|named| {
            named
                .iter()
                .any(|file| same(file.as_os_str(), path.as_os_str()))
        })
}

/// Creates `new`, the file that takes the place of `target` once it is written.
pub(crate) fn create_for(new: &Path, target: &Path) -> std::io::Result<File> {
    create_for_in(new, target, &paths::data_root())
}

fn create_for_in(new: &Path, target: &Path, installed: &Path) -> std::io::Result<File> {
    if applies(target, installed) {
        // SYSTEM takes instructions from this file. Never fall back to inherited access.
        if target.file_name() == Some(OsStr::new(crate::workstation::windows_changes::NOTE)) {
            return create_restricted(new);
        }
        restricted_or_plain(new, create_restricted)
    } else {
        create_plain(new)
    }
}

fn create_plain(new: &Path) -> std::io::Result<File> {
    let mut options = File::options();
    // Keys and device records are the user's alone, also in a folder others may read.
    #[cfg(target_os = "macos")]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.create_new(true).write(true).open(new)
}

/// A save that Windows won't restrict isn't lost: the file takes the rights of its folder then.
fn restricted_or_plain(
    new: &Path,
    restricted: impl FnOnce(&Path) -> std::io::Result<File>,
) -> std::io::Result<File> {
    restricted(new).or_else(|error| {
        let file = create_plain(new)?;
        tracing::warn!(file = %new.display(), %error, "saved with the permissions of its folder");
        Ok(file)
    })
}

/// Only Windows has an installed host.
#[cfg(not(windows))]
fn create_restricted(path: &Path) -> std::io::Result<File> {
    create_plain(path)
}

/// Creates `path`, which only SYSTEM and administrators may open. The handle returned may write it
/// whoever created it.
#[cfg(windows)]
fn create_restricted(path: &Path) -> std::io::Result<File> {
    use std::{
        ffi::c_void,
        io::{Error, ErrorKind},
        os::windows::{ffi::OsStrExt, io::FromRawHandle},
        ptr::null_mut,
    };
    const ACCESS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";
    const SDDL_REVISION_1: u32 = 1;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_ALL: u32 = 0x7;
    const CREATE_NEW: u32 = 1;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit: i32,
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
    }
    unsafe extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const SecurityAttributes,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }
    let invalid = |text: &str| Error::new(ErrorKind::InvalidInput, text.to_owned());
    let name = path
        .file_name()
        .ok_or_else(|| invalid("a file path needs a name"))?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("a file path needs a folder"))?;
    // The folder's canonical form allows long paths, as in `update_files::publish`.
    let mut wide: Vec<u16> = std::fs::canonicalize(parent)?
        .join(name)
        .as_os_str()
        .encode_wide()
        .collect();
    if wide.contains(&0) {
        return Err(invalid("a file path contains a NUL"));
    }
    wide.push(0);
    let access: Vec<u16> = ACCESS.encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: both texts are NUL-terminated and outlive the calls. The descriptor is freed once,
    // after its last use, and the handle returned belongs to nobody else.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            access.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(Error::last_os_error());
        }
        let security = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            descriptor,
            inherit: 0,
        };
        let handle = CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_ALL,
            &security,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        );
        // INVALID_HANDLE_VALUE; read the error before anything else can replace it.
        let result = if handle as isize == -1 {
            Err(Error::last_os_error())
        } else {
            Ok(File::from_raw_handle(handle))
        };
        LocalFree(descriptor);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_hosts_files_are_private() {
        let installed = Path::new("ProgramData").join("Butterpollo");
        let state = |folder: &Path| folder.join("sunshine_state.json");
        assert!(applies(&state(&installed.join("config")), &installed));
        assert!(applies(&installed.join("config/sunshine.conf"), &installed));
        assert!(!applies(&installed.join("config/port.conf"), &installed));
        assert!(!applies(&state(Path::new("portable/config")), &installed));
        // Windows takes a name in any case, and so may the settings and PROGRAMDATA.
        let other_case = Path::new("PROGRAMDATA").join("butterpollo/config");
        assert!(applies(&state(&other_case), &installed));
        assert!(!applies(
            &state(Path::new("ProgramData/Butterpollo2/config")),
            &installed
        ));
    }

    /// The key, too, which is in the credentials folder unless the settings say otherwise.
    #[test]
    fn files_the_settings_name_are_private_in_the_installed_hosts_folder() {
        let installed = Path::new("ProgramData").join("Butterpollo");
        let profile = installed.join("config");
        let config = butterpollo_config::config::Config::parse(
            "file_state = devices.json\npkey = ../KEYS/host.pem\ncredentials_file = elsewhere.json\n",
        )
        .unwrap();
        let mut files = ProfileFiles::new(&config, &profile);
        // Not in the installed host's folder in the end.
        files.credentials = profile.join("../../Elsewhere/sign-in.json");
        assert_eq!(
            files.private_in(&Path::new("programdata").join("butterpollo")),
            [
                files.paired.clone(),
                files.aliases.clone(),
                files.key.clone()
            ]
        );
        assert!(files.key.ends_with("host.pem"));
    }

    #[test]
    fn a_save_is_not_lost_when_its_file_cannot_be_restricted() -> anyhow::Result<()> {
        use std::io::{Error, ErrorKind};
        let folder = tempfile::tempdir()?;
        let new = folder.path().join("new.tmp");
        let refused = |_: &Path| Err(Error::from(ErrorKind::Unsupported));
        drop(restricted_or_plain(&new, refused)?);
        assert!(new.is_file());
        // Never over a file that is there.
        assert!(restricted_or_plain(&new, refused).is_err());
        Ok(())
    }

    /// `icacls path`, with the arguments `also`.
    #[cfg(windows)]
    fn icacls(path: &Path, also: &[&OsStr]) -> anyhow::Result<()> {
        let output = std::process::Command::new(
            Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/icacls.exe"),
        )
        .arg(path)
        .args(also)
        .output()?;
        let text = String::from_utf8_lossy(&output.stdout);
        anyhow::ensure!(output.status.success(), "icacls: {text}");
        Ok(())
    }

    /// The access list of the file at `path`, in SDDL.
    #[cfg(windows)]
    fn list(path: &Path) -> anyhow::Result<String> {
        let folder = tempfile::tempdir()?;
        let saved = folder.path().join("access.txt");
        icacls(path, &[OsStr::new("/save"), saved.as_os_str()])?;
        // The name and its list, in UTF-16.
        let words: Vec<u16> = std::fs::read(&saved)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| u16::from_le_bytes(*bytes))
            .collect();
        let text = String::from_utf16_lossy(&words);
        let list = text.lines().find(|line| line.starts_with("D:"));
        Ok(list.unwrap_or_else(|| panic!("no list: {text}")).to_owned())
    }

    /// Fails unless only SYSTEM and administrators may open the file at `path`.
    #[cfg(windows)]
    fn assert_restricted(path: &Path) -> anyhow::Result<()> {
        let list = list(path)?;
        assert!(list.starts_with("D:P"), "{list}");
        assert_eq!(list.matches('(').count(), 2, "{list}");
        for account in ["(A;;FA;;;SY)", "(A;;FA;;;BA)"] {
            assert!(list.contains(account), "{list}");
        }
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn the_private_note_keeps_its_acl_through_a_junction_and_verbatim_name() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("real");
        let alias = temp.path().join("installed");
        let profile = root.join("config");
        std::fs::create_dir_all(&profile)?;
        let result = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&alias)
            .arg(&root)
            .output()?;
        assert!(result.status.success(), "{result:?}");
        let target = profile
            .canonicalize()?
            .join(crate::workstation::windows_changes::NOTE);
        for (i, installed) in [&root, &alias].into_iter().enumerate() {
            assert!(applies(&target, installed));
            let new = profile.join(format!("write-{i}.tmp"));
            drop(create_for_in(&new, &target, installed)?);
            assert_restricted(&new)?;
        }
        assert!(!applies(
            &temp.path().join(crate::workstation::windows_changes::NOTE),
            &alias
        ));
        std::fs::remove_dir(&alias)?;
        Ok(())
    }

    /// As the installed host saves a file its settings gave another name. Only an administrator
    /// may put such a file in place; anybody else sees how it is made.
    #[test]
    #[cfg(windows)]
    fn a_file_kept_private_is_for_administrators_after_every_save() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("devices.json");
        std::fs::write(&path, b"before")?;
        keep_private(vec![path.clone()]);
        let new = folder.path().join("new.tmp");
        drop(create_for(&new, &path)?);
        assert_restricted(&new)?;
        if File::open(&new).is_err() {
            eprintln!("not saved: only an administrator may");
            return Ok(());
        }
        for _ in 0..2 {
            crate::state::atomic_write(&path, b"after")?;
            assert_restricted(&path)?;
            assert_eq!(std::fs::read(&path)?, b"after");
        }
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn a_private_file_is_restricted_from_the_start_and_after_it_is_put_in_place()
    -> anyhow::Result<()> {
        use std::io::Write;
        let folder = tempfile::tempdir()?;
        let new = folder.path().join("new.tmp");
        let target = folder.path().join("sunshine_state.json");
        std::fs::write(&target, b"before")?;
        let mut file = create_restricted(&new)?;
        assert_restricted(&new)?;
        file.write_all(b"after")?;
        drop(file);
        assert!(create_restricted(&new).is_err(), "only a new file");
        // Its owner, too (S-1-3-4), so that a test without administrator rights may move it.
        icacls(&new, &[OsStr::new("/grant"), OsStr::new("*S-1-3-4:(F)")])?;
        let made = list(&new)?;
        assert!(made.starts_with("D:P"), "{made}");
        crate::update_files::publish(&new, &target)?;
        assert_eq!(list(&target)?, made);
        assert_eq!(std::fs::read(&target)?, b"after");
        Ok(())
    }
}
