//! The folder file transfers land in. The host runs as the signed-in user, so the kernel checks
//! that user's rights; what is left to do here is never to follow a link out of the folder.
use crate::shared_folder::FolderEntry;
use butterpollo_session::file_transfer::{self, NameError};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

/// The subfolder of the user's Downloads folder transfers use by default.
pub const DEFAULT_SUBFOLDER: &str = "Rubylight";
const MAX_COLLISIONS: u32 = 9999;

#[derive(Debug)]
pub enum UserFolderError {
    NoConsoleUser,
    IdentityChanged,
    NoUserShell,
    InvalidName(NameError),
    NotPlainFile,
    OutsideFolder,
    Io(io::Error),
}
impl std::fmt::Display for UserFolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConsoleUser => f.write_str("nobody is signed in to this PC"),
            Self::IdentityChanged => {
                f.write_str("the signed-in user changed during the file operation")
            }
            Self::NoUserShell => f.write_str(
                "file transfer runs as the signed-in user. Start Rubylight as that user, not as root",
            ),
            Self::InvalidName(error) => error.fmt(f),
            Self::NotPlainFile => f.write_str("not a plain file"),
            Self::OutsideFolder => f.write_str(
                "the path leaves the shared folder through a link, or names a file by another name",
            ),
            Self::Io(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for UserFolderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidName(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
impl From<io::Error> for UserFolderError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<NameError> for UserFolderError {
    fn from(error: NameError) -> Self {
        Self::InvalidName(error)
    }
}

/// The session and account a file operation was approved for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpectedUser {
    pub session_id: Option<u32>,
    pub account_sid: Option<String>,
}
/// The user this host runs as, checked against [`ExpectedUser`].
#[derive(Clone, Debug)]
pub struct UserContext {
    expected: ExpectedUser,
}
impl UserContext {
    pub fn open(expected: &ExpectedUser) -> Result<Self, UserFolderError> {
        let context = Self {
            expected: expected.clone(),
        };
        context.verify()?;
        Ok(context)
    }
    pub fn current() -> Result<Self, UserFolderError> {
        Self::open(&ExpectedUser::default())
    }
    pub fn verify(&self) -> Result<(), UserFolderError> {
        let sid = crate::process::user_sid().ok_or(UserFolderError::NoConsoleUser)?;
        if self
            .expected
            .account_sid
            .as_ref()
            .is_some_and(|expected| *expected != sid)
            || self
                .expected
                .session_id
                .is_some_and(|expected| Some(expected) != crate::process::current_session().ok())
        {
            return Err(UserFolderError::IdentityChanged);
        }
        Ok(())
    }
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> Result<T, UserFolderError> {
        self.verify()?;
        let result = work();
        self.verify()?;
        Ok(result)
    }
}
/// Runs `work` as the signed-in user, which this process already is.
pub fn as_user<T>(work: impl FnOnce() -> T) -> Result<T, UserFolderError> {
    Ok(work())
}
pub fn as_session_user<T>(work: impl FnOnce() -> T) -> io::Result<T> {
    Ok(work())
}
/// The user's configuration folder, the counterpart of roaming AppData.
pub fn roaming_app_data() -> Result<PathBuf, UserFolderError> {
    xdg("XDG_CONFIG_HOME", ".config").ok_or(UserFolderError::NoConsoleUser)
}
pub fn console_local_app_data() -> anyhow::Result<Option<PathBuf>> {
    Ok(xdg("XDG_DATA_HOME", ".local/share"))
}
pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
pub(crate) fn xdg(variable: &str, default: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(home()?.join(default)))
}
/// The user's Downloads folder, as `user-dirs.dirs` names it.
fn downloads() -> Result<PathBuf, UserFolderError> {
    let home = home().ok_or(UserFolderError::NoConsoleUser)?;
    let named = roaming_app_data()
        .ok()
        .and_then(|config| fs::read_to_string(config.join("user-dirs.dirs")).ok())
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))
                .map(|value| value.trim_matches('"').to_owned())
        })
        .map(|value| match value.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(value),
        })
        .filter(|path| path.is_absolute());
    Ok(named.unwrap_or_else(|| home.join("Downloads")))
}

/// A file in the transfer folder.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub modified_unix_ms: u64,
}

/// Where the kernel says an open file is.
pub(crate) fn final_path(file: &File) -> io::Result<PathBuf> {
    fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}
pub(crate) fn modified(metadata: &fs::Metadata) -> io::Result<u64> {
    Ok(metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        }))
}
/// The folders and plain files in the open folder `dir` that a device may be shown.
pub(crate) fn listing(dir: &File) -> io::Result<Vec<FolderEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !(metadata.is_dir() || metadata.is_file())
            || file_transfer::check_folder_name(&name).is_err()
        {
            continue;
        }
        entries.push(FolderEntry {
            name,
            dir: metadata.is_dir(),
            size: if metadata.is_dir() { 0 } else { metadata.len() },
            modified_unix_ms: modified(&metadata)?,
        });
    }
    Ok(entries)
}
const UPLOAD_PREFIX: &str = ".rubylight-upload-";
const RANDOM_CHARS: usize = 20;
const STALE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

fn is_part(name: &str) -> bool {
    name.strip_prefix(UPLOAD_PREFIX)
        .and_then(|part| part.strip_suffix(file_transfer::PART_SUFFIX))
        .is_some_and(|id| id.len() == RANDOM_CHARS && id.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Keep the display path separate from the open directory used for all I/O.
/// Renaming the folder and putting a link in its place cannot retarget an upload.
#[derive(Clone, Debug)]
pub struct UserFolder {
    path: PathBuf,
    pin: Arc<File>,
}
impl UserFolder {
    /// The transfer folder, created if missing: `custom` when the settings name one, otherwise
    /// `Rubylight` in the user's Downloads folder.
    pub fn open(custom: Option<&Path>) -> Result<Self, UserFolderError> {
        let path = match custom {
            Some(path) if !path.is_absolute() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the file transfer folder must be absolute",
                )
                .into());
            }
            Some(path) => path.to_path_buf(),
            None => downloads()?.join(DEFAULT_SUBFOLDER),
        };
        Self::at(path)
    }
    pub fn open_in_context(
        custom: Option<&Path>,
        user: &UserContext,
    ) -> Result<Self, UserFolderError> {
        user.verify()?;
        let folder = Self::open(custom)?;
        user.verify()?;
        Ok(folder)
    }
    /// The folder at `path`, for tests of the callers.
    #[cfg(feature = "test-folder")]
    pub fn unimpersonated(path: &Path) -> Result<Self, UserFolderError> {
        Self::at(path.to_path_buf())
    }
    fn at(path: PathBuf) -> Result<Self, UserFolderError> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)?;
        let pin = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(&path)?;
        Ok(Self::pinned(path, pin))
    }
    pub(crate) fn pinned(path: PathBuf, pin: File) -> Self {
        let folder = Self {
            path,
            pin: Arc::new(pin),
        };
        if let Err(error) = folder.sweep() {
            tracing::warn!(kind=?error.kind(), "could not clean up stale Rubylight uploads");
        }
        folder
    }
    fn directory(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.pin.as_raw_fd()))
    }
    fn sweep(&self) -> io::Result<()> {
        for entry in fs::read_dir(self.directory())?.flatten() {
            if !entry.file_name().to_str().is_some_and(is_part) {
                continue;
            }
            let Ok(file) = open_plain(&entry.path()) else {
                continue;
            };
            let metadata = file.metadata()?;
            // SAFETY: geteuid has no preconditions. Keep the flock through deletion.
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.nlink() != 1
                || !metadata.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE)
                // SAFETY: file is a live descriptor. A failed lock never permits deletion.
                || unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
            {
                continue;
            }
            if entry
                .metadata()
                .is_ok_and(|now| (now.dev(), now.ino()) == (metadata.dev(), metadata.ino()))
            {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The user-supplied name is used only at publication. An interrupted
    /// transfer has an independent, private name recognized by our own sweep.
    pub fn create_part(&self, name: &str) -> Result<PartFile, UserFolderError> {
        file_transfer::check_name(name)?;
        let temporary = tempfile::Builder::new()
            .prefix(UPLOAD_PREFIX)
            .rand_bytes(RANDOM_CHARS)
            .suffix(file_transfer::PART_SUFFIX)
            .tempfile_in(self.directory())?;
        // SAFETY: the live descriptor owns the lock until the upload closes.
        if unsafe { libc::flock(temporary.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (file, part) = temporary.keep().map_err(|error| error.error)?;
        Ok(PartFile {
            file: Some(file),
            part: Some(part),
            name: name.to_owned(),
            folder: self.clone(),
            published: None,
        })
    }

    /// Opens a plain file in the folder for reading, with its length.
    pub fn open_file(&self, name: &str) -> Result<(File, u64), UserFolderError> {
        file_transfer::check_stored_name(name)?;
        let path = self.directory().join(name);
        let file = open_plain(&path)?;
        let length = file.metadata()?.len();
        Ok((file, length))
    }

    /// The plain files in the folder, by name.
    pub fn list(&self) -> Result<Vec<FileEntry>, UserFolderError> {
        let mut files = Vec::new();
        for entry in fs::read_dir(self.directory())? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !metadata.is_file()
                || is_part(&name)
                || file_transfer::check_stored_name(&name).is_err()
            {
                continue;
            }
            files.push(FileEntry {
                name,
                size: metadata.len(),
                modified_unix_ms: modified(&metadata)?,
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    }

    pub fn free_bytes(&self) -> Result<u64, UserFolderError> {
        Ok(self.volume_bytes()?.0)
    }
    pub fn volume_bytes(&self) -> Result<(u64, u64), UserFolderError> {
        Ok(crate::background_write::volume_bytes(&self.directory())?)
    }
}

pub(crate) fn open_plain(path: &Path) -> Result<File, UserFolderError> {
    // Non-blocking, so a named pipe under this name cannot hold the request.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => UserFolderError::NotPlainFile,
            _ => error.into(),
        })?;
    if !file.metadata()?.is_file() {
        return Err(UserFolderError::NotPlainFile);
    }
    Ok(file)
}

/// Renames without replacing: `AlreadyExists` when the target is taken.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from_c, to_c) = (
        std::ffi::CString::new(from.as_os_str().as_bytes())?,
        std::ffi::CString::new(to.as_os_str().as_bytes())?,
    );
    // SAFETY: both paths are C strings.
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
    ) {
        // A file system without that flag: a hard link fails on a taken name too.
        fs::hard_link(from, to)?;
        return fs::remove_file(from);
    }
    Err(error)
}

/// An upload in progress, written to its `.part` file, then renamed or deleted.
#[derive(Debug)]
pub struct PartFile {
    file: Option<File>,
    part: Option<PathBuf>,
    name: String,
    folder: UserFolder,
    published: Option<PathBuf>,
}
impl PartFile {
    pub fn part_path(&self) -> Option<&Path> {
        self.part.as_deref()
    }
    pub(crate) fn file(&self) -> Option<&File> {
        self.file.as_ref()
    }
    /// Closes the upload and gives it the first free numbered name, which is returned.
    pub fn finish(mut self) -> Result<String, UserFolderError> {
        let name = self.publish_pending()?;
        self.keep_published();
        Ok(name)
    }
    /// Publishes the file but keeps the right to take it back until
    /// [`keep_published`](Self::keep_published).
    pub fn publish_pending(&mut self) -> Result<String, UserFolderError> {
        let (Some(file), Some(part)) = (self.file.as_mut(), self.part.as_deref()) else {
            return Err(io::Error::other("the upload is already closed").into());
        };
        file.flush()?;
        if !self.owns(part) {
            return Err(UserFolderError::OutsideFolder);
        }
        for n in 0..=MAX_COLLISIONS {
            let candidate = file_transfer::collision_name(&self.name, n);
            let target = self.folder.directory().join(&candidate);
            match rename_new(part, &target) {
                Ok(()) => {
                    self.part = None;
                    self.published = Some(target);
                    return Ok(candidate);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "all numbered alternatives are taken",
        )
        .into())
    }
    pub fn keep_published(mut self) {
        if self.published.take().is_some() {
            self.file = None;
        }
    }
    pub fn discard(mut self) -> Result<(), UserFolderError> {
        self.remove()
    }
    /// Whether the name still leads to this upload's own file.
    fn owns(&self, path: &Path) -> bool {
        self.file
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .zip(fs::symlink_metadata(path).ok())
            .is_some_and(|(own, now)| (own.dev(), own.ino()) == (now.dev(), now.ino()))
    }
    fn remove(&mut self) -> Result<(), UserFolderError> {
        let path = self.part.take().or_else(|| self.published.take());
        if let Some(path) = path.filter(|path| self.owns(path)) {
            fs::remove_file(path)?;
        }
        self.file = None;
        Ok(())
    }
}
impl Write for PartFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.file {
            Some(file) => file.write(bytes),
            None => Err(io::Error::other("the upload is closed")),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Some(file) => file.flush(),
            None => Ok(()),
        }
    }
}
impl Drop for PartFile {
    fn drop(&mut self) {
        if self.remove().is_err() {
            tracing::warn!("Could not remove an incomplete upload");
        }
    }
}

/// Resolve an absolute directory in one kernel walk. Linux file handles remain
/// valid across renames, so later operations must use the handle too.
pub(crate) fn open_directory(path: &Path) -> io::Result<File> {
    let relative = path
        .strip_prefix("/")
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let names = relative.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    open_below(
        &File::open("/")?,
        &[names],
        libc::O_DIRECTORY | libc::O_RDONLY,
    )
}

/// Opens `names` below the open folder `root`, refusing any link on the way.
pub(crate) fn open_below(root: &File, names: &[&str], flags: i32) -> io::Result<File> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    const RESOLVE_NO_MAGICLINKS: u64 = 2;
    const RESOLVE_NO_SYMLINKS: u64 = 4;
    const RESOLVE_BENEATH: u64 = 8;
    let relative = if names.is_empty() {
        ".".to_owned()
    } else {
        names.join("/")
    };
    let path = std::ffi::CString::new(OsStr::new(&relative).as_bytes())?;
    let how = OpenHow {
        flags: (flags | libc::O_CLOEXEC | libc::O_NONBLOCK) as u64,
        mode: 0,
        resolve: RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
    };
    // SAFETY: the path is a C string and `how` a live structure of the size passed; the new
    // descriptor is owned once.
    unsafe {
        let fd = libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            path.as_ptr(),
            &raw const how,
            size_of::<OpenHow>(),
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(<File as std::os::fd::FromRawFd>::from_raw_fd(fd as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_takes_the_first_free_name_and_leaves_no_part() {
        let root = tempfile::tempdir().unwrap();
        let folder = UserFolder::at(root.path().join("in")).unwrap();
        for expected in ["a.txt", "a (1).txt"] {
            let mut part = folder.create_part("a.txt").unwrap();
            part.write_all(b"hello").unwrap();
            // Another request's sweep leaves an upload in flight alone.
            UserFolder::at(root.path().join("in")).unwrap();
            assert!(part.part_path().unwrap().exists());
            assert_eq!(
                folder
                    .list()
                    .unwrap()
                    .iter()
                    .filter(|f| f.name == expected)
                    .count(),
                0
            );
            assert_eq!(part.finish().unwrap(), expected);
        }
        assert_eq!(folder.list().unwrap().len(), 2);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
        let (_, length) = folder.open_file("a.txt").unwrap();
        assert_eq!(length, 5);
    }

    #[test]
    fn a_dropped_upload_is_deleted_even_after_it_was_published() {
        let root = tempfile::tempdir().unwrap();
        let folder = UserFolder::at(root.path().to_path_buf()).unwrap();
        drop(folder.create_part("a").unwrap());
        let mut part = folder.create_part("b").unwrap();
        part.publish_pending().unwrap();
        assert_eq!(folder.list().unwrap().len(), 1);
        drop(part);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        let stale = root
            .path()
            .join(format!("{UPLOAD_PREFIX}{}.part", "a".repeat(RANDOM_CHARS)));
        let unrelated = root.path().join(".notes.part");
        for name in [&stale, &unrelated] {
            File::create(name)
                .unwrap()
                .set_modified(UNIX_EPOCH)
                .unwrap();
        }
        UserFolder::at(root.path().to_path_buf()).unwrap();
        assert!(!stale.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn replacing_an_upload_directory_never_retargets_its_files() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let path = root.path().join("transfer");
        let folder = UserFolder::at(path.clone()).unwrap();
        let mut part = folder.create_part("file").unwrap();
        part.write_all(b"upload").unwrap();
        fs::rename(&path, &old).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("file"), b"unrelated").unwrap();
        assert_eq!(part.publish_pending().unwrap(), "file");
        assert_eq!(fs::read(old.join("file")).unwrap(), b"upload");
        assert_eq!(folder.open_file("file").unwrap().1, 6);
        drop(part);
        assert!(folder.list().unwrap().is_empty());
        assert_eq!(fs::read(path.join("file")).unwrap(), b"unrelated");
    }

    #[test]
    fn links_and_pipes_are_not_plain_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = UserFolder::at(root.path().join("in")).unwrap();
        fs::write(root.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(root.path().join("secret"), folder.path().join("link")).unwrap();
        assert!(matches!(
            folder.open_file("link"),
            Err(UserFolderError::NotPlainFile)
        ));
        assert!(folder.open_file("../secret").is_err());
        assert!(folder.list().unwrap().is_empty());
    }
}
