//! The folder file transfers land in. The host runs as the signed-in user, so the kernel checks
//! that user's rights; what is left to do here is never to follow a link out of the folder.
use crate::shared_folder::FolderEntry;
use butterpollo_session::file_transfer::{self, NameError};
use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, Stat},
    io::Errno,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStringExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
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
/// The user's application data, the counterpart of both AppData folders.
pub fn roaming_app_data() -> Result<PathBuf, UserFolderError> {
    application_support().ok_or(UserFolderError::NoConsoleUser)
}
pub fn console_local_app_data() -> anyhow::Result<Option<PathBuf>> {
    Ok(application_support())
}
pub(crate) fn application_support() -> Option<PathBuf> {
    Some(home()?.join("Library/Application Support"))
}
pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
/// The user's Downloads folder, which macOS asks about when a program first looks inside. So
/// nothing but a transfer opens it.
fn downloads() -> Result<PathBuf, UserFolderError> {
    Ok(home()
        .ok_or(UserFolderError::NoConsoleUser)?
        .join("Downloads"))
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
    let mut path = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes a C string of at most PATH_MAX bytes into the live buffer.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    path.truncate(path.iter().position(|byte| *byte == 0).unwrap_or(0));
    Ok(std::ffi::OsString::from_vec(path).into())
}
/// What a name in a folder stands for, links not followed.
pub(crate) fn stat(folder: &File, name: &str) -> io::Result<Stat> {
    Ok(rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)?)
}
pub(crate) fn kind(stat: &Stat) -> FileType {
    FileType::from_raw_mode(stat.st_mode)
}
pub(crate) fn modified(stat: &Stat) -> u64 {
    u64::try_from(stat.st_mtime * 1000 + stat.st_mtime_nsec / 1_000_000).unwrap_or(0)
}
/// Every name in an open folder. One that goes meanwhile is left out.
pub(crate) fn entries(folder: &File) -> io::Result<Vec<(String, Stat)>> {
    let mut found = Vec::new();
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        if let Ok(name) = entry.file_name().to_str()
            && !matches!(name, "." | "..")
            && let Ok(stat) = stat(folder, name)
        {
            found.push((name.to_owned(), stat));
        }
    }
    Ok(found)
}
/// The folders and plain files in the open folder `dir` that a device may be shown.
pub(crate) fn listing(dir: &File) -> io::Result<Vec<FolderEntry>> {
    let shown = |(name, stat): (String, Stat)| {
        let dir = kind(&stat) == FileType::Directory;
        ((dir || kind(&stat) == FileType::RegularFile)
            && file_transfer::check_folder_name(&name).is_ok())
        .then(|| FolderEntry {
            name,
            dir,
            size: if dir { 0 } else { stat.st_size as u64 },
            modified_unix_ms: modified(&stat),
        })
    };
    Ok(entries(dir)?.into_iter().filter_map(shown).collect())
}
/// Whether `name` in `folder` leads to the open `file`.
fn leads_to(folder: &File, name: &str, file: &File) -> bool {
    file.metadata()
        .ok()
        .zip(stat(folder, name).ok())
        .is_some_and(|(own, now)| (own.dev(), own.ino()) == (now.st_dev as u64, now.st_ino))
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
            tracing::warn!(kind = ?error.kind(), "could not clean up stale Rubylight uploads");
        }
        folder
    }
    fn sweep(&self) -> io::Result<()> {
        for (name, _) in entries(&self.pin)? {
            if !is_part(&name) {
                continue;
            }
            let Ok(file) = open_plain(&self.pin, &name) else {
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
            if leads_to(&self.pin, &name, &file) {
                rustix::fs::unlinkat(&*self.pin, &name, AtFlags::empty())?;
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
        let random = uuid::Uuid::new_v4().simple().to_string();
        let part = format!(
            "{UPLOAD_PREFIX}{}{}",
            &random[..RANDOM_CHARS],
            file_transfer::PART_SUFFIX
        );
        let file = create_new(&self.pin, &part)?;
        // SAFETY: the live descriptor owns the lock until the upload closes.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = io::Error::last_os_error();
            let _ = rustix::fs::unlinkat(&*self.pin, &part, AtFlags::empty());
            return Err(error.into());
        }
        Ok(PartFile {
            file: Some(file),
            shown: self.path.join(&part),
            part: Some(part),
            name: name.to_owned(),
            folder: self.clone(),
            published: None,
        })
    }

    /// Opens a plain file in the folder for reading, with its length.
    pub fn open_file(&self, name: &str) -> Result<(File, u64), UserFolderError> {
        file_transfer::check_stored_name(name)?;
        let file = open_plain(&self.pin, name)?;
        let length = file.metadata()?.len();
        Ok((file, length))
    }

    /// The plain files in the folder, by name.
    pub fn list(&self) -> Result<Vec<FileEntry>, UserFolderError> {
        let mut files = Vec::new();
        for (name, stat) in entries(&self.pin)? {
            if kind(&stat) != FileType::RegularFile
                || is_part(&name)
                || file_transfer::check_stored_name(&name).is_err()
            {
                continue;
            }
            files.push(FileEntry {
                name,
                size: stat.st_size as u64,
                modified_unix_ms: modified(&stat),
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    }

    pub fn free_bytes(&self) -> Result<u64, UserFolderError> {
        Ok(self.volume_bytes()?.0)
    }
    pub fn volume_bytes(&self) -> Result<(u64, u64), UserFolderError> {
        Ok(crate::background_write::volume_bytes_of(&*self.pin)?)
    }
}

/// Opens a plain file in the open folder, never following a link.
fn open_plain(folder: &File, name: &str) -> Result<File, UserFolderError> {
    // Non-blocking, so a named pipe under this name cannot hold the request.
    let file: File = rustix::fs::openat(
        folder,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| match error {
        Errno::LOOP => UserFolderError::NotPlainFile,
        _ => UserFolderError::Io(error.into()),
    })?
    .into();
    if !file.metadata()?.is_file() {
        return Err(UserFolderError::NotPlainFile);
    }
    Ok(file)
}
/// Creates a private file in the open folder; fails when the name is taken.
fn create_new(folder: &File, name: &str) -> io::Result<File> {
    Ok(rustix::fs::openat(
        folder,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?
    .into())
}

/// Renames in the open folder without replacing: `AlreadyExists` when the target is taken.
fn rename_new(folder: &File, from: &str, to: &str) -> io::Result<()> {
    match rustix::fs::renameat_with(folder, from, folder, to, RenameFlags::NOREPLACE) {
        // A file system that can't: take the name with an empty file first, and replace that.
        Err(Errno::NOTSUP | Errno::INVAL) => {
            let taken = create_new(folder, to)?;
            rustix::fs::renameat(folder, from, folder, to).inspect_err(|_| {
                if leads_to(folder, to, &taken) {
                    let _ = rustix::fs::unlinkat(folder, to, AtFlags::empty());
                }
            })?;
            Ok(())
        }
        result => Ok(result?),
    }
}

/// An upload in progress, written to its `.part` file, then renamed or deleted.
#[derive(Debug)]
pub struct PartFile {
    file: Option<File>,
    /// The names the file has or had in the folder.
    part: Option<String>,
    published: Option<String>,
    shown: PathBuf,
    name: String,
    folder: UserFolder,
}
impl PartFile {
    pub fn part_path(&self) -> Option<&Path> {
        self.part.is_some().then_some(self.shown.as_path())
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
            match rename_new(&self.folder.pin, part, &candidate) {
                Ok(()) => {
                    self.part = None;
                    self.published = Some(candidate.clone());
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
    fn owns(&self, name: &str) -> bool {
        self.file
            .as_ref()
            .is_some_and(|file| leads_to(&self.folder.pin, name, file))
    }
    fn remove(&mut self) -> Result<(), UserFolderError> {
        let name = self.part.take().or_else(|| self.published.take());
        if let Some(name) = name.filter(|name| self.owns(name)) {
            rustix::fs::unlinkat(&*self.folder.pin, &name, AtFlags::empty())
                .map_err(io::Error::from)?;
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

/// Resolve an absolute directory in one kernel walk. File handles remain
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

/// Opens `names` below the open folder `root`, refusing any link on the way. The kernel walks the
/// path in one call and looks at each part; the way up is refused here.
pub(crate) fn open_below(root: &File, names: &[&str], flags: i32) -> io::Result<File> {
    let relative = if names.is_empty() {
        ".".to_owned()
    } else {
        names.join("/")
    };
    if relative.starts_with('/') || relative.split('/').any(|part| part == "..") {
        return Err(io::Error::from_raw_os_error(libc::EXDEV));
    }
    let path = std::ffi::CString::new(relative)?;
    // SAFETY: the path is a C string and the new descriptor is owned once.
    unsafe {
        let fd = libc::openat(
            root.as_raw_fd(),
            path.as_ptr(),
            flags | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC | libc::O_NONBLOCK,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_fd(fd))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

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
            assert!(folder.list().unwrap().iter().all(|f| f.name != expected));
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

    #[test]
    fn a_name_is_never_taken_from_another_file() {
        let root = tempfile::tempdir().unwrap();
        let folder = File::open(root.path()).unwrap();
        for name in ["from", "taken"] {
            fs::write(root.path().join(name), name).unwrap();
        }
        let error = rename_new(&folder, "from", "taken").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(root.path().join("taken")).unwrap(), b"taken");
        rename_new(&folder, "from", "free").unwrap();
        assert_eq!(fs::read(root.path().join("free")).unwrap(), b"from");
    }

    #[test]
    fn a_path_below_a_folder_never_leaves_it() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("in/sub")).unwrap();
        fs::write(root.path().join("in/sub/file"), "x").unwrap();
        fs::write(root.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink("sub", root.path().join("in/link")).unwrap();
        let folder = File::open(root.path().join("in")).unwrap();
        let open = |names: &[&str]| {
            open_below(&folder, names, libc::O_RDONLY).map_err(|error| error.raw_os_error())
        };
        let file = open(&["sub", "file"]).unwrap();
        assert!(final_path(&file).unwrap().ends_with("in/sub/file"));
        assert_eq!(open(&["link", "file"]).unwrap_err(), Some(libc::ELOOP));
        assert_eq!(open(&["..", "secret"]).unwrap_err(), Some(libc::EXDEV));
        assert_eq!(open(&["/etc/hosts"]).unwrap_err(), Some(libc::EXDEV));
    }

    #[test]
    fn errors_omit_folder_paths_and_file_names() {
        let err = UserFolder::open(Some(Path::new("private-dir/secret"))).unwrap_err();
        assert!(!err.to_string().contains("private-dir"));
        assert!(!err.to_string().contains("secret"));
    }
}
