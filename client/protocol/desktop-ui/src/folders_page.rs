//! The folders a PC shares with this device, on its details page (Experimental): the folders,
//! their directories, a file downloaded into a folder chosen here, and a file chosen here
//! uploaded into a directory with a write grant. One request and one transfer at a time, each
//! on a worker thread; leaving the page cancels both.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nightjar_policy::http::{
    Error, FileError, FileRefusal, FolderEntries, SharedFolder, TransferCancel, Uploaded,
    child_path, parent_path,
};

use crate::host_page::{Browser, BrowserState, Requests, request_error};
use crate::hosts::Waker;
use crate::strings::{en, tr, trf};

/// The shared folder calls against one PC; `HostClient` in the app, a fake in tests.
pub trait FolderSource: Send + Sync {
    fn folders(&self) -> Result<Vec<SharedFolder>, FileError>;
    fn entries(&self, id: &str, path: &str) -> Result<FolderEntries, FileError>;
    fn save(
        &self,
        id: &str,
        path: &str,
        listed: u64,
        dir: &Path,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<PathBuf, FileError>;
    fn upload(
        &self,
        id: &str,
        path: &str,
        file: &mut dyn std::io::Read,
        length: u64,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<Uploaded, FileError>;
    /// Ends every request in flight, and every later one, with `Error::Cancelled`.
    fn cancel(&self);
}

/// Where the browser is: the list of folders, or a directory of one (`path` empty for the
/// folder itself).
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Folders,
    Dir { folder: SharedFolder, path: String },
}

pub use crate::host_page::Progress;

pub struct Transfer {
    pub upload: bool,
    pub name: String,
    pub progress: Arc<Progress>,
    stop: Arc<TransferCancel>,
}

enum Answer {
    Folders(u64, Result<Vec<SharedFolder>, FileError>),
    Entries(u64, Result<FolderEntries, FileError>),
    Done(Result<String, FileError>),
}

/// The browser of the page whose PC it was opened for.
pub type SharedFolders = Browser<Open>;

pub struct Open {
    pub host: u64,
    requests: Requests<dyn FolderSource, Answer>,
    pub place: Place,
    pub folders: Vec<SharedFolder>,
    /// The listed directory of `place`, once it came.
    pub entries: Option<FolderEntries>,
    /// A listing is on its way.
    pub loading: bool,
    /// The number of the listing being waited for; a later one replaces it.
    ask: u64,
    pub transfer: Option<Transfer>,
    /// Why the listing failed.
    pub error: Option<String>,
    /// Why the last transfer failed or did not start; a listing neither shows nor clears it.
    pub transfer_error: Option<String>,
    /// What the last transfer did.
    pub done: Option<String>,
}

impl BrowserState for Open {
    fn host(&self) -> u64 {
        self.host
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(transfer) = &self.transfer {
            transfer.stop.cancel();
        }
        self.requests.source.cancel();
    }
}

impl SharedFolders {
    /// Opens the browser for `host` on its list of folders.
    pub fn open(&mut self, host: u64, source: Arc<dyn FolderSource>, waker: Waker) {
        *self = Self::Open(Open {
            host,
            requests: Requests::new(source, waker),
            place: Place::Folders,
            folders: Vec::new(),
            entries: None,
            loading: false,
            ask: 0,
            transfer: None,
            error: None,
            transfer_error: None,
            done: None,
        });
        self.list();
    }

    /// Lists the place the browser is at again.
    pub fn list(&mut self) {
        let Self::Open(open) = self else { return };
        open.ask += 1;
        open.loading = true;
        open.error = None;
        let ask = open.ask;
        let place = open.place.clone();
        if let Err(e) = open
            .requests
            .start("shared folders", move |source, _| match place {
                Place::Folders => Answer::Folders(ask, source.folders()),
                Place::Dir { folder, path } => {
                    Answer::Entries(ask, source.entries(&folder.id, &path))
                }
            })
        {
            open.loading = false;
            open.error = Some(request_error(e));
        }
    }

    fn go(&mut self, place: Place) {
        if let Self::Open(open) = self {
            open.place = place;
            open.entries = None;
            open.done = None;
            open.transfer_error = None;
            self.list();
        }
    }

    /// Says on the page of `host` why a transfer did not start.
    pub fn transfer_refused(&mut self, host: u64, why: String) {
        if let Some(open) = self.for_host(host) {
            open.done = None;
            open.transfer_error = Some(why);
        }
    }

    /// Opens `folder` at its top.
    pub fn enter_folder(&mut self, host: u64, folder: SharedFolder) {
        if self.for_host(host).is_some() {
            self.go(Place::Dir {
                folder,
                path: String::new(),
            });
        }
    }

    /// Opens the directory `name` of the listed one.
    pub fn enter_dir(&mut self, host: u64, name: &str) {
        let Some(Place::Dir { folder, path }) = self.for_host(host).map(|open| open.place.clone())
        else {
            return;
        };
        self.go(Place::Dir {
            folder,
            path: child_path(&path, name),
        });
    }

    /// One directory up; from a folder's top, back to the folders.
    pub fn up(&mut self, host: u64) {
        let Some(place) = self.for_host(host).map(|open| open.place.clone()) else {
            return;
        };
        match place {
            Place::Folders => {}
            Place::Dir { path, .. } if path.is_empty() => self.go(Place::Folders),
            Place::Dir { folder, path } => self.go(Place::Dir {
                path: parent_path(&path).to_owned(),
                folder,
            }),
        }
    }

    /// Downloads the file `name` of the directory `at` into `dir`. `at` is where the browser was
    /// when the file was picked; it may have moved on while the folder here was chosen. False
    /// when the browser of `host` is closed, so the page that chose it is gone.
    pub fn download(&mut self, host: u64, at: &Place, name: &str, size: u64, dir: PathBuf) -> bool {
        let Some(open) = self.for_host(host) else {
            return false;
        };
        // Only a directory lists files to pick.
        let Place::Dir { folder, path } = at else {
            return true;
        };
        if refuse_second_transfer(open) {
            return true;
        }
        let id = folder.id.clone();
        let remote = child_path(path, name);
        start_transfer(
            open,
            false,
            name.to_owned(),
            move |source, progress, stop| {
                let saved = source.save(&id, &remote, size, &dir, progress, stop)?;
                Ok(trf(
                    "Saved to {}",
                    &[&nightjar_desktop_config::shown_path(&saved)],
                ))
            },
        );
        true
    }

    /// Uploads the file at `local` into the directory `at`, under its own name; `at` and the
    /// answer as for [`Self::download`].
    pub fn upload(&mut self, host: u64, at: &Place, local: PathBuf) -> bool {
        let Some(open) = self.for_host(host) else {
            return false;
        };
        // Only a directory with a write grant offers an upload.
        let Place::Dir { folder, path } = at else {
            return true;
        };
        if refuse_second_transfer(open) {
            return true;
        }
        let Some(name) = local
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
        else {
            open.done = None;
            open.transfer_error = Some(trf(
                "The PC takes only file names in Unicode: {}",
                &[&local.display()],
            ));
            return true;
        };
        let id = folder.id.clone();
        let remote = child_path(path, &name);
        start_transfer(open, true, name, move |source, progress, stop| {
            let sent = std::fs::File::open(&local)
                .and_then(|file| Ok((file.metadata()?.len(), file)))
                .map_err(FileError::Local)
                .and_then(|(length, mut file)| {
                    source.upload(&id, &remote, &mut file, length, progress, stop)
                });
            // Sending it again asks for the file again.
            nightjar_desktop_config::discard_picked_copy(&local);
            sent.map(|up| trf("Uploaded as {}", &[&up.name]))
        });
        true
    }

    pub fn cancel_transfer(&mut self, host: u64) {
        if let Some(transfer) = self.for_host(host).and_then(|open| open.transfer.as_ref()) {
            transfer.stop.cancel();
        }
    }

    /// Whether a file goes to or from a shared folder, which leaving the PC's page cancels.
    pub fn transferring(&self) -> bool {
        matches!(self, Self::Open(open) if open.transfer.is_some())
    }

    /// Takes in what the workers found. `page` is the PC whose details page is open or on the
    /// way back: leaving it closes the browser, which cancels what is running.
    pub fn poll(&mut self, page: Option<u64>) {
        let Some(open) = self.for_page(page) else {
            return;
        };
        let mut relist = false;
        while let Ok(answer) = open.requests.answers.try_recv() {
            match answer {
                Answer::Folders(ask, _) | Answer::Entries(ask, _) if ask != open.ask => {}
                Answer::Folders(_, result) => {
                    open.loading = false;
                    match result {
                        Ok(folders) => open.folders = folders,
                        Err(e) => open.error = Some(folder_error(&e)),
                    }
                }
                Answer::Entries(_, result) => {
                    open.loading = false;
                    match result {
                        Ok(entries) => open.entries = Some(entries),
                        Err(e) => open.error = Some(folder_error(&e)),
                    }
                }
                Answer::Done(result) => {
                    let upload = open.transfer.take().is_some_and(|t| t.upload);
                    match result {
                        Ok(said) => {
                            open.done = Some(said);
                            open.transfer_error = None;
                            relist |= upload;
                        }
                        Err(e) => open.transfer_error = Some(folder_error(&e)),
                    }
                }
            }
        }
        if relist {
            self.list();
        }
    }
}

fn start_transfer(
    open: &mut Open,
    upload: bool,
    name: String,
    job: impl FnOnce(
        &dyn FolderSource,
        &mut dyn FnMut(u64, u64),
        &TransferCancel,
    ) -> Result<String, FileError>
    + Send
    + 'static,
) {
    let stop = Arc::new(TransferCancel::new());
    let transfer = Transfer {
        upload,
        name,
        progress: Arc::new(Progress::with_cancel(stop.clone())),
        stop,
    };
    let progress = transfer.progress.clone();
    progress.set(0, 0);
    let stop = transfer.stop.clone();
    open.transfer_error = None;
    open.done = None;
    open.transfer = Some(transfer);
    let started = open
        .requests
        .start("shared folder transfer", move |source, waker| {
            let mut report = |done, total| {
                progress.set(done, total);
                waker();
            };
            Answer::Done(job(source, &mut report, &stop))
        });
    if let Err(e) = started {
        open.transfer = None;
        open.transfer_error = Some(request_error(e));
    }
}

/// One transfer at a time: a second one says so on the page instead of starting.
fn refuse_second_transfer(open: &mut Open) -> bool {
    if open.transfer.is_none() {
        return false;
    }
    open.done = None;
    open.transfer_error = Some(tr("Another transfer is still running.").to_owned());
    true
}

/// What failed, in the page's words, then the error as it came.
pub fn folder_error(error: &FileError) -> String {
    let why = match error {
        FileError::Refused { refusal, .. } => match refusal {
            FileRefusal::Forbidden => Some(en(
                "This device has no grant for this folder, or may only read it.",
            )),
            FileRefusal::FoldersDisabled => Some(en("The PC shares no folders.")),
            FileRefusal::FolderUnreadable => Some(en(
                "The PC can’t read this folder: Windows denies its signed-in user access. Check the folder’s permissions on the PC.",
            )),
            FileRefusal::NoConsoleUser => Some(en(
                "Nobody is signed in on the PC. Shared folders open as the signed-in Windows user.",
            )),
            FileRefusal::NotFound => Some(en("The file or folder is no longer there.")),
            FileRefusal::TooLarge => Some(en("The file is larger than the PC takes.")),
            FileRefusal::InsufficientStorage => Some(en("The PC’s drive is full.")),
            FileRefusal::TransferBusy => {
                Some(en("Another upload from this device is still running."))
            }
            FileRefusal::InvalidName => Some(en("The PC does not take this name.")),
            _ => None,
        },
        FileError::Local(_) => Some(en("The file on this device could not be read or written.")),
        FileError::Host(Error::Cancelled) => return tr("Transfer cancelled.").to_owned(),
        FileError::Host(_) => None,
    };
    match why {
        Some(why) => format!("{}\n{error}", tr(why)),
        None => error.to_string(),
    }
}

/// A size as the page shows it.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code))]
pub mod tests;
