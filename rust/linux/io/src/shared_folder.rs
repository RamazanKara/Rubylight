//! Folders the user shares with a device. Every path is resolved by the kernel below the folder's
//! own descriptor, without following a link (`open_below`). Linux and macOS share this file.
use crate::user_folder::{
    PartFile, UserContext, UserFolder, UserFolderError, final_path, listing, open_below,
};
use butterpollo_session::file_transfer;
#[cfg(test)]
use std::fs;
use std::{
    fs::File,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

/// A file or folder in a shared folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub modified_unix_ms: u64,
}

/// A shared folder's root.
#[derive(Clone, Debug)]
pub struct SharedFolder {
    root: PathBuf,
    handle: Arc<File>,
}
impl SharedFolder {
    /// The shared folder at `root`, which must exist already.
    pub fn open(root: &Path) -> Result<Self, UserFolderError> {
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the shared folder must be absolute",
            )
            .into());
        }
        // The root itself may be a link the administrator chose.
        // Require a directory at open time. A FIFO in place of the root
        // must never hold a probe or transfer waiting for a writer.
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NONBLOCK)
            .open(root)?;
        Self::from_directory(handle)
    }
    pub fn open_in_context(root: &Path, user: &UserContext) -> Result<Self, UserFolderError> {
        user.verify()?;
        let handle = super::user_folder::open_directory(root)?;
        let folder = Self::from_directory(handle)?;
        user.verify()?;
        Ok(folder)
    }
    pub(crate) fn from_directory(handle: File) -> Result<Self, UserFolderError> {
        Ok(Self {
            root: final_path(&handle)?,
            handle: Arc::new(handle),
        })
    }
    /// For tests of the callers.
    #[cfg(feature = "test-folder")]
    pub fn unimpersonated(root: &Path) -> Result<Self, UserFolderError> {
        Self::open(root)
    }
    /// The root with every link resolved.
    pub fn root(&self) -> &Path {
        &self.root
    }
    fn below(&self, names: &[&str], flags: i32) -> Result<File, UserFolderError> {
        for name in names {
            file_transfer::check_folder_name(name)?;
        }
        open_below(&self.handle, names, flags).map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP | libc::EXDEV) => {
                tracing::warn!("Shared folders refused a path outside the selected folder");
                UserFolderError::OutsideFolder
            }
            _ => error.into(),
        })
    }
    fn dir(&self, names: &[&str]) -> Result<File, UserFolderError> {
        self.below(names, libc::O_RDONLY | libc::O_DIRECTORY)
    }
    /// The folders and plain files in the folder `names` below the root, folders first.
    pub fn entries(&self, names: &[&str]) -> Result<Vec<FolderEntry>, UserFolderError> {
        let mut entries = listing(&self.dir(names)?)?;
        entries.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(entries)
    }
    /// Opens the plain file `names` below the root for reading, with its length.
    pub fn open_file(&self, names: &[&str]) -> Result<(File, u64), UserFolderError> {
        if names.is_empty() {
            return Err(UserFolderError::NotPlainFile);
        }
        let file = self.below(names, libc::O_RDONLY)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(UserFolderError::NotPlainFile);
        }
        Ok((file, metadata.len()))
    }
    /// Work refuses hard links too.
    pub fn open_work_file(&self, names: &[&str]) -> Result<File, UserFolderError> {
        let (file, _) = self.open_file(names)?;
        if file.metadata()?.nlink() != 1 {
            return Err(UserFolderError::NotPlainFile);
        }
        Ok(file)
    }
    /// The folder `names` below the root as the folder an upload goes to.
    pub fn upload_folder(&self, names: &[&str]) -> Result<UserFolder, UserFolderError> {
        let dir = self.dir(names)?;
        let path = final_path(&dir)?;
        if !path.starts_with(&self.root) {
            return Err(UserFolderError::OutsideFolder);
        }
        Ok(UserFolder::pinned(path, dir))
    }
    /// Starts an upload of `name` into `folder`, from [`SharedFolder::upload_folder`].
    pub fn create_part(
        &self,
        folder: &UserFolder,
        name: &str,
    ) -> Result<PartFile, UserFolderError> {
        let part = folder.create_part(name)?;
        if let Some(file) = part.file()
            && !final_path(file)?.starts_with(&self.root)
        {
            return Err(UserFolderError::OutsideFolder);
        }
        Ok(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_replaced_by_a_pipe_never_waits_for_a_writer() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc, thread, time::Duration};

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("share");
        let link = temp.path().join("chosen");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&root, &link).unwrap();
        SharedFolder::open(&link).unwrap();
        fs::remove_dir(&root).unwrap();
        let pipe = CString::new(root.as_os_str().as_bytes()).unwrap();
        // SAFETY: `pipe` is a NUL-terminated path. rustix has no call for this on macOS.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        for path in [&root, &link] {
            let path = path.clone();
            let (send, receive) = mpsc::channel();
            let worker = thread::spawn(move || {
                let _ = send.send(SharedFolder::open(&path));
            });
            let result = receive.recv_timeout(Duration::from_secs(2));
            // Release a regressed blocking reader before failing the test.
            let writer = result
                .is_err()
                .then(|| File::options().read(true).write(true).open(&root).unwrap());
            worker.join().unwrap();
            drop(writer);
            assert!(matches!(
                result.expect("opening a shared root waited for a FIFO writer"),
                Err(UserFolderError::Io(error)) if error.kind() == io::ErrorKind::NotADirectory
            ));
        }
        fs::remove_file(&root).unwrap();
        fs::create_dir(&root).unwrap();
        SharedFolder::open(&link).unwrap();
    }

    #[test]
    fn a_link_inside_never_leads_out() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("share");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(temp.path().join("outside")).unwrap();
        fs::write(temp.path().join("outside/secret"), "x").unwrap();
        fs::write(root.join("sub/file"), "hello").unwrap();
        std::os::unix::fs::symlink(temp.path().join("outside"), root.join("out")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("outside/secret"), root.join("link")).unwrap();
        let share = SharedFolder::open(&root).unwrap();
        assert_eq!(share.open_file(&["sub", "file"]).unwrap().1, 5);
        for names in [
            &["out", "secret"][..],
            &["link"],
            &["..", "outside", "secret"],
        ] {
            assert!(share.open_file(names).is_err(), "{names:?}");
        }
        assert!(share.entries(&["out"]).is_err());
        assert!(share.upload_folder(&["out"]).is_err());
        let names: Vec<_> = share
            .entries(&[])
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["sub"]);
        fs::hard_link(root.join("sub/file"), root.join("sub/hard")).unwrap();
        assert!(share.open_work_file(&["sub", "file"]).is_err());
        let folder = share.upload_folder(&["sub"]).unwrap();
        assert_eq!(
            share.create_part(&folder, "new").unwrap().finish().unwrap(),
            "new"
        );
    }
}
