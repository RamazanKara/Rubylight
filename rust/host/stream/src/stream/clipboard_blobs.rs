//! Out-of-band clipboard blob store (`/api/v1/clipboard/blob`), host-to-client
//! clipboard file-offer registry (`/api/v1/file-transfer/{id}/{index}`), and
//! client-to-host on-demand chunk staging (`/api/v1/file-transfer/chunk/{ticket}`).
//!
//! Security boundaries:
//! - Every blob, offer, and chunk ticket is strictly scoped to the paired device's UUID.
//! - Host directory walks skip symlinks and junctions ([`is_link`]), and enforce
//!   count, depth, and total-byte caps (`MAX_CLIPBOARD_FILES`, `MAX_CLIPBOARD_FILE_TOTAL_BYTES`).
//! - Incoming client file offers are validated against path traversal, reserved names,
//!   and size limits, written into a private per-session temp directory, and removed
//!   automatically when replaced or when the stream ends (`StagingGuard`).

use axum::body::Bytes;
use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
#[cfg(windows)]
const FILE_SHARE_READ: u32 = 0x0000_0001;
#[cfg(windows)]
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
#[cfg(windows)]
const FILE_SHARE_DELETE: u32 = 0x0000_0004;

thread_local! {
    /// Tracks whether the current thread is already inside a `clipboard_blobs` user
    /// impersonation scope so nested helpers do not call `RevertToSelf` prematurely.
    static CLIPBOARD_IMPERSONATING: Cell<bool> = const { Cell::new(false) };
}

/// Runs clipboard filesystem work while impersonating the signed-in Windows user when the
/// host runs as `NT AUTHORITY\SYSTEM` (or elevated in production), failing closed if no user
/// is signed in or if the user identity changes mid-operation. Reentrant on the same thread.
pub(crate) fn as_clipboard_user<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    if CLIPBOARD_IMPERSONATING.with(Cell::get) {
        return work();
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CLIPBOARD_IMPERSONATING.with(|flag| flag.set(false));
        }
    }
    #[cfg(windows)]
    {
        if cfg!(test) && !butterpollo_win_io::process::is_system() {
            CLIPBOARD_IMPERSONATING.with(|flag| flag.set(true));
            let _reset = Reset;
            return work();
        }
        butterpollo_win_io::user_folder::as_user(|| {
            CLIPBOARD_IMPERSONATING.with(|flag| flag.set(true));
            let _reset = Reset;
            work()
        })
        .map_err(|e| anyhow::anyhow!("clipboard user impersonation failed: {e}"))?
    }
    #[cfg(not(windows))]
    {
        CLIPBOARD_IMPERSONATING.with(|flag| flag.set(true));
        let _reset = Reset;
        work()
    }
}

/// Error returned when opening a host-offered clipboard file for download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostFileOpenError {
    NotFound,
    Forbidden,
}

/// Verifies every component of `path` exists without `..`, a symlink or a junction.
fn has_no_links(path: &Path) -> bool {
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
                let Ok(meta) = fs::symlink_metadata(&cur) else {
                    return false;
                };
                if is_link(&meta) {
                    return false;
                }
            }
        }
    }
    !cur.as_os_str().is_empty()
}

/// Opens `path` as a directory without following links and without delete sharing on
/// Windows so it cannot be renamed or swapped for a junction while the returned pin lives.
fn verify_real_dir_pinned(path: &Path) -> io::Result<Option<fs::File>> {
    #[cfg(windows)]
    {
        use butterpollo_win_io::os::fs::OpenOptionsExt;
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = handle.metadata()?;
        if is_link(&meta) || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlink, junction, or non-directory in clipboard path",
            ));
        }
        Ok(Some(handle))
    }
    #[cfg(not(windows))]
    {
        let meta = fs::symlink_metadata(path)?;
        if is_link(&meta) || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlink or non-directory in clipboard path",
            ));
        }
        Ok(None)
    }
}

/// Opens a regular file without following a link and verifies the opened handle is a plain file.
/// A cloud file's handle is good for its size and time only ([`open_host_offer_file`]).
fn open_plain_file(path: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use butterpollo_win_io::os::fs::OpenOptionsExt;
        opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if is_link(&meta) || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing symlink, junction, or non-regular file",
        ));
    }
    Ok(file)
}

/// Opens a host-offered clipboard file under signed-in user impersonation, validating every
/// path component and opening with `FILE_FLAG_OPEN_REPARSE_POINT` to close junction/symlink
/// TOCTOU windows.
pub(crate) fn open_host_offer_file(
    path: &Path,
) -> std::result::Result<fs::File, HostFileOpenError> {
    let res = as_clipboard_user(|| {
        if !has_no_links(path) {
            return match fs::symlink_metadata(path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    Ok(Err(HostFileOpenError::NotFound))
                }
                _ => Ok(Err(HostFileOpenError::Forbidden)),
            };
        }
        let file = match open_plain_file(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(Err(HostFileOpenError::NotFound));
            }
            Err(_) => return Ok(Err(HostFileOpenError::Forbidden)),
        };
        // Re-check ancestor chain after open as defense in depth against parent junction swaps.
        if !has_no_links(path) {
            return Ok(Err(HostFileOpenError::Forbidden));
        }
        #[cfg(windows)]
        let file = match butterpollo_win_io::user_folder::open_data(file) {
            Ok(file) => file,
            Err(error) => {
                tracing::warn!(%error, "clipboard sync: a copied cloud file could not be read");
                return Ok(Err(HostFileOpenError::Forbidden));
            }
        };
        Ok(Ok(file))
    });
    match res {
        Ok(inner) => inner,
        Err(_) => Err(HostFileOpenError::Forbidden),
    }
}

/// Recursively removes a real directory tree without ever following symlinks or junctions. Each
/// directory is pinned without delete sharing while its entries are enumerated, then removed
/// non-recursively once unpinned.
fn remove_dir_tree_safe(dir: &Path, depth: usize) -> io::Result<()> {
    if depth > 64 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "clipboard staging removal exceeded safe recursion depth",
        ));
    }
    let pin = verify_real_dir_pinned(dir)?;
    let mut saw_link = false;
    for entry in fs::read_dir(dir)?.flatten() {
        let child_path = dir.join(entry.file_name());
        let Ok(child_meta) = fs::symlink_metadata(&child_path) else {
            continue;
        };
        if is_link(&child_meta) {
            // Never traverse or follow a planted symlink/junction.
            saw_link = true;
            continue;
        }
        if child_meta.is_dir() {
            let _ = remove_dir_tree_safe(&child_path, depth + 1);
        } else {
            let _ = fs::remove_file(&child_path);
        }
    }
    drop(pin);
    if saw_link {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refused to follow symlink or junction during clipboard staging cleanup",
        ));
    }
    fs::remove_dir(dir)
}

use anyhow::{Result, bail};
use rubylight_protocol::clipboard_sync::{
    BlobRef, FileOffer, FileOfferEntry, MAX_BLOB_BYTES, MAX_CLIPBOARD_FILE_TOTAL_BYTES,
    MAX_CLIPBOARD_FILES, MAX_FILE_CHUNK_BYTES, is_hex_id, validate_relative_path,
};

/// Maximum cached out-of-band blobs per paired device.
const MAX_BLOBS_PER_DEVICE: usize = 8;
/// Maximum total bytes held in the in-memory blob store across all devices (128 MiB).
const MAX_TOTAL_BLOB_BYTES: usize = 128 * 1024 * 1024;
/// Lifetime of an out-of-band clipboard blob.
const BLOB_TTL: Duration = Duration::from_secs(300);
/// Maximum active host file offers per paired device.
const MAX_OFFERS_PER_DEVICE: usize = 8;
/// Lifetime of a clipboard file offer (1 hour).
const OFFER_TTL: Duration = Duration::from_secs(3600);
/// Lifetime of a chunk pull ticket nobody sends for. Every arriving slice starts it again,
/// and it outlasts the wait for the first one (`ChunkWait`).
const TICKET_TTL: Duration = Duration::from_secs(120);

pub static CLIPBOARD_BLOBS: LazyLock<ClipboardBlobs> = LazyLock::new(ClipboardBlobs::new);

fn random_hex_64() -> String {
    let bytes: [u8; 32] = rand::random();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

#[derive(Clone)]
struct StoredBlob {
    id: String,
    device: String,
    mime: String,
    data: Bytes,
    created_at: Instant,
}

/// One paste can span many range requests or pull tickets. They share the time of
/// the last arrival, so that only a real stall ends an upload.
#[derive(Clone)]
pub struct CopyProgress {
    pub started: Instant,
    pub done: u64,
    pub total: u64,
    timing: Arc<Mutex<CopyTiming>>,
}

#[derive(Default)]
struct CopyTiming {
    arrived: Option<Instant>,
    last_update: Option<Instant>,
}

impl CopyProgress {
    pub fn new(total: u64) -> Self {
        Self {
            started: Instant::now(),
            done: 0,
            total,
            timing: Arc::default(),
        }
    }

    /// Something came from the device. While the host itself holds the transfer back
    /// (`held`), the device cannot send, so its silence counts only from then on.
    pub fn arrived(&self, held: Duration) {
        self.timing.lock().unwrap().arrived = Some(Instant::now() + held);
    }

    /// When something last came from the device, if that was after `since`.
    pub fn arrived_after(&self, since: Instant) -> Option<Instant> {
        let arrived = self.timing.lock().unwrap().arrived;
        arrived.filter(|at| *at > since)
    }

    /// Throttle the overlay across the whole paste, even for many tiny files.
    pub fn update_due(&self, now: Instant, interval: Duration) -> bool {
        let mut timing = self.timing.lock().unwrap();
        if timing
            .last_update
            .is_some_and(|last| now.saturating_duration_since(last) < interval)
        {
            return false;
        }
        timing.last_update = Some(now);
        true
    }
}

/// How long the host waits for one requested chunk. A slow device or the host's own
/// pacing may take as long as they need; silence may not.
pub(crate) struct ChunkWait {
    /// Until the upload starts: the device may still finish another transfer first.
    pub start: Duration,
    /// Without anything arriving, once it runs.
    pub stall: Duration,
}

impl ChunkWait {
    pub fn for_chunk(len: usize) -> Self {
        Self {
            // 30 s and the chunk's time at 64 KiB/s, matching Foundation Sunshine #1385.
            start: Duration::from_secs(30 + (len as u64).div_ceil(65_536)),
            stall: Duration::from_secs(30),
        }
    }

    pub fn receive(
        &self,
        chunk: &mpsc::Receiver<Result<Vec<u8>, String>>,
        progress: &CopyProgress,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<u8>> {
        let asked = Instant::now();
        loop {
            match chunk.recv_timeout(Duration::from_millis(250).min(self.stall)) {
                Ok(Ok(bytes)) => return Ok(bytes),
                Ok(Err(error)) => bail!("client file chunk error: {error}"),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("the clipboard file chunk was given up")
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if cancelled() {
                bail!("clipboard sync session closed or offer superseded");
            }
            let (since, limit) = match progress.arrived_after(asked) {
                Some(arrived) => (arrived, self.stall),
                None => (asked, self.start),
            };
            if since.elapsed() >= limit {
                bail!("timed out waiting for clipboard file chunk");
            }
        }
    }
}

struct StoredHostOffer {
    progress: Option<CopyProgress>,
    device: String,
    offer: FileOffer,
    /// Absolute local path for each entry in `offer.files` (`None` for directories).
    paths: Vec<Option<PathBuf>>,
    created_at: Instant,
}

struct PendingTicket {
    progress: CopyProgress,
    device: String,
    expected_len: usize,
    created_at: Instant,
    tx: mpsc::SyncSender<Result<Vec<u8>, String>>,
}

#[derive(Default)]
struct StoreInner {
    blobs: VecDeque<StoredBlob>,
    total_blob_bytes: usize,
    offers: BTreeMap<String, StoredHostOffer>,
    tickets: BTreeMap<String, PendingTicket>,
}

/// Process-wide store backing out-of-band PNG/offer blobs and clipboard file transfers.
#[derive(Default)]
pub struct ClipboardBlobs {
    inner: Mutex<StoreInner>,
}

impl ClipboardBlobs {
    pub fn new() -> Self {
        Self::default()
    }

    fn prune_locked(inner: &mut StoreInner, now: Instant) {
        while let Some(front) = inner.blobs.front() {
            if now.saturating_duration_since(front.created_at) >= BLOB_TTL {
                if let Some(removed) = inner.blobs.pop_front() {
                    inner.total_blob_bytes =
                        inner.total_blob_bytes.saturating_sub(removed.data.len());
                }
            } else {
                break;
            }
        }
        if inner.blobs.is_empty() && inner.blobs.capacity() > 0 {
            inner.blobs.shrink_to_fit();
        }
        inner
            .offers
            .retain(|_, o| now.saturating_duration_since(o.created_at) < OFFER_TTL);
        inner.tickets.retain(|_, t| {
            let used = t.progress.arrived_after(t.created_at);
            now.saturating_duration_since(used.unwrap_or(t.created_at)) < TICKET_TTL
        });
    }

    /// Stores a blob owned by `device` and returns its wire [`BlobRef`].
    pub fn insert_blob(
        &self,
        device: &str,
        mime: &str,
        data: impl Into<Bytes>,
        max_bytes: usize,
    ) -> Result<BlobRef> {
        let data = data.into();
        let cap = max_bytes.min(MAX_BLOB_BYTES);
        if data.is_empty() || data.len() > cap {
            bail!("clipboard blob size {} outside 1..={cap}", data.len());
        }
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);

        // Enforce per-device count cap.
        let mut dev_count = inner.blobs.iter().filter(|b| b.device == device).count();
        while dev_count >= MAX_BLOBS_PER_DEVICE {
            if let Some(pos) = inner.blobs.iter().position(|b| b.device == device)
                && let Some(removed) = inner.blobs.remove(pos)
            {
                inner.total_blob_bytes = inner.total_blob_bytes.saturating_sub(removed.data.len());
                dev_count -= 1;
            } else {
                break;
            }
        }
        // Enforce global memory cap.
        while inner.total_blob_bytes + data.len() > MAX_TOTAL_BLOB_BYTES {
            if let Some(removed) = inner.blobs.pop_front() {
                inner.total_blob_bytes = inner.total_blob_bytes.saturating_sub(removed.data.len());
            } else {
                break;
            }
        }

        let id = random_hex_64();
        let size = data.len() as u64;
        inner.total_blob_bytes += data.len();
        inner.blobs.push_back(StoredBlob {
            id: id.clone(),
            device: device.to_owned(),
            mime: mime.to_owned(),
            data,
            created_at: now,
        });
        Ok(BlobRef {
            id,
            mime: mime.to_owned(),
            size,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn blob_count(&self, device: &str) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.blobs.iter().filter(|b| b.device == device).count()
    }

    /// Reads a blob by `id` if it belongs to `device` and has not expired.
    pub fn get_blob(&self, device: &str, id: &str) -> Option<(String, Bytes)> {
        if !is_hex_id(id, 1, 128) {
            return None;
        }
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);
        inner
            .blobs
            .iter()
            .find(|b| b.id == id && b.device == device)
            .map(|b| (b.mime.clone(), b.data.clone()))
    }

    /// Collects and validates a host file offer from `roots` without storing it yet so callers
    /// can check echo-suppression caches before mutating `CLIPBOARD_BLOBS`.
    pub fn collect_host_offer(
        &self,
        roots: &[PathBuf],
    ) -> Result<(FileOffer, Vec<Option<PathBuf>>)> {
        let (entries, paths, total_size) = collect_safe_entries(roots)?;
        let id = random_hex_64();
        let offer = FileOffer {
            version: FileOffer::VERSION,
            id,
            source: "clipboard".into(),
            total_size,
            expires_in: OFFER_TTL.as_secs() as u32,
            files: entries,
        };
        if !offer.validate() {
            bail!("generated clipboard file offer failed validation");
        }
        Ok((offer, paths))
    }

    /// Registers an already-collected host file offer for `device`.
    pub fn store_host_offer(&self, device: &str, offer: &FileOffer, paths: Vec<Option<PathBuf>>) {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);

        // Evict oldest offer for this device if over cap.
        while inner.offers.values().filter(|o| o.device == device).count() >= MAX_OFFERS_PER_DEVICE
        {
            let oldest = inner
                .offers
                .iter()
                .filter(|(_, o)| o.device == device)
                .min_by_key(|(_, o)| o.created_at)
                .map(|(k, _)| k.clone());
            if let Some(key) = oldest {
                inner.offers.remove(&key);
            } else {
                break;
            }
        }
        inner.offers.insert(
            offer.id.clone(),
            StoredHostOffer {
                progress: None,
                device: device.to_owned(),
                offer: offer.clone(),
                paths,
                created_at: now,
            },
        );
    }

    /// Walks local host `roots` (from `CF_HDROP`) safely, registers a bounded offer for
    /// `device`, and returns the wire [`FileOffer`].
    pub fn register_host_offer(&self, device: &str, roots: &[PathBuf]) -> Result<FileOffer> {
        let (offer, paths) = self.collect_host_offer(roots)?;
        self.store_host_offer(device, &offer, paths);
        Ok(offer)
    }

    /// Looks up a host-offered file for `device` by `offer_id` and `index`.
    pub(crate) fn host_offer_file(
        &self,
        device: &str,
        offer_id: &str,
        index: usize,
    ) -> Option<(PathBuf, u64, CopyProgress)> {
        if !is_hex_id(offer_id, 16, 128) {
            return None;
        }
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);
        let stored = inner.offers.get_mut(offer_id)?;
        if stored.device != device {
            return None;
        }
        let entry = stored.offer.files.get(index)?;
        if entry.dir {
            return None;
        }
        let path = stored.paths.get(index)?.as_ref()?.clone();
        // Long, rate-limited transfers can outlive the offer's idle timeout.
        stored.created_at = now;
        let mut progress = stored
            .progress
            .get_or_insert_with(|| CopyProgress::new(stored.offer.total_size))
            .clone();
        progress.done = stored.offer.files[..index].iter().map(|f| f.size).sum();
        Some((path, entry.size, progress))
    }

    /// Registers a one-shot chunk pull ticket for a client-to-host file transfer.
    pub fn register_chunk_ticket(
        &self,
        device: &str,
        expected_len: usize,
        progress: CopyProgress,
    ) -> (String, mpsc::Receiver<Result<Vec<u8>, String>>) {
        let ticket = random_hex_64();
        let (tx, rx) = mpsc::sync_channel(1);
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);
        inner.tickets.insert(
            ticket.clone(),
            PendingTicket {
                progress,
                device: device.to_owned(),
                expected_len: expected_len.min(MAX_FILE_CHUNK_BYTES),
                created_at: now,
                tx,
            },
        );
        (ticket, rx)
    }

    /// Validate the ticket before charging a request against the shared budget.
    pub(crate) fn chunk_progress(
        &self,
        device: &str,
        ticket: &str,
    ) -> Result<CopyProgress, &'static str> {
        if !is_hex_id(ticket, 16, 128) {
            return Err("invalid_ticket");
        }
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, Instant::now());
        match inner.tickets.get(ticket) {
            Some(entry) if entry.device != device => Err("forbidden"),
            Some(entry) => Ok(entry.progress.clone()),
            None => Err("not_found"),
        }
    }

    /// Completes a pending chunk pull ticket uploaded by `device`.
    pub fn complete_chunk_ticket(
        &self,
        device: &str,
        ticket: &str,
        result: Result<Vec<u8>, String>,
    ) -> Result<(), &'static str> {
        if !is_hex_id(ticket, 16, 128) {
            return Err("invalid_ticket");
        }
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);
        match inner.tickets.get(ticket) {
            Some(entry) if entry.device != device => return Err("forbidden"),
            None => return Err("not_found"),
            Some(_) => {}
        }
        let Some(entry) = inner.tickets.remove(ticket) else {
            return Err("not_found");
        };
        let checked = match result {
            Ok(bytes) if bytes.len() > entry.expected_len => {
                let _ = entry.tx.try_send(Err("chunk_too_large".into()));
                return Err("too_large");
            }
            other => other,
        };
        let _ = entry.tx.try_send(checked);
        Ok(())
    }

    /// Cancels any pending chunk pull tickets for `device` immediately so disconnecting
    /// or closing a stream wakes `materialize_client_offer` without waiting for timeout.
    pub fn cancel_device_tickets(&self, device: &str) {
        let mut inner = self.inner.lock().unwrap();
        let doomed: Vec<String> = inner
            .tickets
            .iter()
            .filter(|(_, t)| t.device == device)
            .map(|(k, _)| k.clone())
            .collect();
        for key in doomed {
            if let Some(entry) = inner.tickets.remove(&key) {
                let _ = entry.tx.try_send(Err("session closed".into()));
            }
        }
    }

    /// Releases in-memory PNG/clipboard blobs and cancels pending chunk tickets for `device`
    /// when its last active stream ends, while keeping non-expired host file-offer metadata
    /// intact across quick reconnects. Also prunes expired entries across all devices and
    /// shrinks the queue when empty so idle host RAM stays minimal.
    pub fn release_device_blobs(&self, device: &str) {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        Self::prune_locked(&mut inner, now);
        let mut retained = VecDeque::new();
        let mut total = 0usize;
        for blob in inner.blobs.drain(..) {
            if blob.device != device {
                total += blob.data.len();
                retained.push_back(blob);
            }
        }
        inner.blobs = retained;
        inner.total_blob_bytes = total;
        let doomed: Vec<String> = inner
            .tickets
            .iter()
            .filter(|(_, t)| t.device == device)
            .map(|(k, _)| k.clone())
            .collect();
        for key in doomed {
            if let Some(entry) = inner.tickets.remove(&key) {
                let _ = entry.tx.try_send(Err("session closed".into()));
            }
        }
    }

    /// Drops all blobs, offers, and pending chunk tickets belonging to `device`.
    pub fn release_device(&self, device: &str) {
        let mut inner = self.inner.lock().unwrap();
        let mut retained = VecDeque::new();
        let mut total = 0usize;
        for blob in inner.blobs.drain(..) {
            if blob.device != device {
                total += blob.data.len();
                retained.push_back(blob);
            }
        }
        inner.blobs = retained;
        inner.total_blob_bytes = total;
        inner.offers.retain(|_, o| o.device != device);
        let doomed: Vec<String> = inner
            .tickets
            .iter()
            .filter(|(_, t)| t.device == device)
            .map(|(k, _)| k.clone())
            .collect();
        for key in doomed {
            if let Some(entry) = inner.tickets.remove(&key) {
                let _ = entry.tx.try_send(Err("device released".into()));
            }
        }
    }

    /// Drops all blobs, offers, and tickets across all devices.
    pub fn release_all(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.blobs.clear();
        inner.blobs.shrink_to_fit();
        inner.total_blob_bytes = 0;
        inner.offers.clear();
        for (_, entry) in std::mem::take(&mut inner.tickets) {
            let _ = entry.tx.try_send(Err("host stopping".into()));
        }
    }
}

/// RAII temp-staging directory for client-copied files materialized on the host.
/// Dropping the guard removes every staged file and subdirectory cleanly.
pub struct StagingGuard {
    dir: PathBuf,
}

/// How long a staging leaf may sit before a later guard creation sweeps it, when
/// no live guard holds it (a leaf whose guard was dropped with the process).
const STALE_STAGING_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Staging leaves held by a live guard in this process: a sweep never touches one,
/// however old the clipboard files in it still are.
static LIVE_STAGING: LazyLock<Mutex<std::collections::HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

fn staging_is_live(dir: &Path) -> bool {
    LIVE_STAGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(dir)
}

fn staging_is_stale(meta: &fs::Metadata, now: SystemTime) -> bool {
    meta.modified()
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age > STALE_STAGING_AGE)
}

/// Sweeps stale leaves under other sessions' staging directories (never the
/// session about to stage, never a live guard's leaf, never a link), and any
/// stale session directory left empty. A fresh empty session directory is
/// left alone: a concurrent creation may have ensured it but not yet placed
/// its leaf, and removing it would fail that leaf's creation with NotFound.
/// A live session's directory is never removed from under it: `remove_dir`
/// fails while its leaves are there.
fn sweep_stale_staging_at(root: &Path, keep_session_dir: &Path, now: SystemTime) {
    let _ = as_clipboard_user(|| {
        let Ok(_root_pin) = verify_real_dir_pinned(root) else {
            return Ok(());
        };
        let Ok(sessions) = fs::read_dir(root) else {
            return Ok(());
        };
        for session in sessions.flatten() {
            let session_path = session.path();
            if session_path == keep_session_dir {
                continue;
            }
            let Ok(session_pin) = verify_real_dir_pinned(&session_path) else {
                continue;
            };
            let meta = match &session_pin {
                Some(handle) => match handle.metadata() {
                    Ok(meta) => meta,
                    Err(_) => continue,
                },
                None => match fs::symlink_metadata(&session_path) {
                    Ok(meta) => meta,
                    Err(_) => continue,
                },
            };
            let session_stale = staging_is_stale(&meta, now);
            if let Ok(leaves) = fs::read_dir(&session_path) {
                for leaf in leaves.flatten() {
                    let path = leaf.path();
                    if staging_is_live(&path) {
                        continue;
                    }
                    let Ok(meta) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if is_link(&meta) || !meta.is_dir() {
                        continue;
                    }
                    if staging_is_stale(&meta, now) {
                        let _ = remove_dir_tree_safe(&path, 0);
                    }
                }
            }
            drop(session_pin);
            if session_stale {
                let _ = fs::remove_dir(&session_path);
            }
        }
        Ok(())
    });
}

fn staging_base_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    if butterpollo_win_io::process::is_system() {
        let env = butterpollo_win_io::process::user_environment().map_err(|e| {
            anyhow::anyhow!("no signed-in user temp directory for clipboard staging: {e}")
        })?;
        if let Some(dir) = env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("TEMP") || k.eq_ignore_ascii_case("TMP"))
            .map(|(_, v)| PathBuf::from(v))
            .filter(|p| !p.as_os_str().is_empty())
        {
            return Ok(dir);
        }
        if let Some(local) = env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("LOCALAPPDATA"))
            .map(|(_, v)| PathBuf::from(v).join("Temp"))
            .filter(|p| !p.as_os_str().is_empty())
        {
            return Ok(local);
        }
        bail!("signed-in user environment has no TEMP or LOCALAPPDATA directory");
    }
    let base = std::env::temp_dir();
    // Resolve only Darwin's system aliases. A link further down TMPDIR
    // must still fail the staging directory's ancestor checks.
    #[cfg(target_os = "macos")]
    for alias in [Path::new("/var"), Path::new("/tmp")] {
        if let Ok(rest) = base.strip_prefix(alias) {
            return Ok(alias.canonicalize()?.join(rest));
        }
    }
    Ok(base)
}

fn ensure_real_dir(path: &Path) -> Result<Option<fs::File>> {
    match verify_real_dir_pinned(path) {
        Ok(pin) => Ok(pin),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(create_err) if create_err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(create_err) => return Err(create_err.into()),
            }
            verify_real_dir_pinned(path).map_err(|e| {
                anyhow::anyhow!("refusing symlink or reparse point in clipboard staging path: {e}")
            })
        }
        Err(err) => bail!("refusing symlink or reparse point in clipboard staging path: {err}"),
    }
}

impl StagingGuard {
    pub fn create(session_tag: &str, offer_id: &str) -> Result<Self> {
        let base = staging_base_dir()?;
        Self::create_in(&base, session_tag, offer_id)
    }

    pub(crate) fn create_in(base: &Path, session_tag: &str, offer_id: &str) -> Result<Self> {
        if !is_hex_id(offer_id, 16, 128) {
            bail!("invalid clipboard file offer id");
        }
        let safe_tag: String = session_tag
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(32)
            .collect();
        as_clipboard_user(|| {
            if let Some(parent) = base.parent()
                && !parent.as_os_str().is_empty()
                && !has_no_links(parent)
            {
                bail!("refusing symlink or reparse point in clipboard staging base ancestor");
            }
            let _base_pin = ensure_real_dir(base)?;
            let root = base.join("rubylight-clipboard-files");
            let _root_pin = ensure_real_dir(&root)?;
            let session_dir = root.join(if safe_tag.is_empty() {
                "session"
            } else {
                &safe_tag
            });
            // Arm-time sweep of the other sessions' staging: leaves a stopped host
            // left behind, and their stale empty session directories.
            sweep_stale_staging_at(&root, &session_dir, SystemTime::now());
            // Unique random suffix prevents re-receiving the same `offer_id` from staging into
            // the active directory and then having the old `StagingGuard::drop` delete the new files.
            let leaf = session_dir.join(format!("{offer_id}-{}", &random_hex_64()[..16]));
            // A concurrent sweep or drop may remove an empty `session_dir` (a stale
            // directory being reused here, or the last leaf of a replaced guard in
            // this same session) between the ensure above and this create; pin `session_dir`
            // and retry on NotFound instead of failing the receive.
            let mut _session_pin = None;
            for attempt in 0..3 {
                _session_pin = ensure_real_dir(&session_dir)?;
                match fs::create_dir(&leaf) {
                    Ok(()) => break,
                    Err(err) if err.kind() == io::ErrorKind::NotFound && attempt < 2 => {}
                    Err(err) => return Err(err.into()),
                }
            }
            let _leaf_pin = verify_real_dir_pinned(&leaf).map_err(|e| {
                anyhow::anyhow!("refusing symlink or reparse point in clipboard staging leaf: {e}")
            })?;
            LIVE_STAGING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(leaf.clone());
            Ok(Self { dir: leaf })
        })
    }

    /// Pins `self.dir` and creates/pins each normal component of `rel_dir` beneath it.
    fn pin_subdir_components(&self, rel_dir: &Path) -> Result<Vec<Option<fs::File>>> {
        let mut pins = Vec::new();
        pins.push(verify_real_dir_pinned(&self.dir).map_err(|e| {
            anyhow::anyhow!("refusing symlink or reparse point in clipboard staging root: {e}")
        })?);
        let mut cur = self.dir.clone();
        for comp in rel_dir.components() {
            let std::path::Component::Normal(seg) = comp else {
                bail!("unsafe component in clipboard staging path");
            };
            cur.push(seg);
            pins.push(ensure_real_dir(&cur)?);
        }
        Ok(pins)
    }

    /// Creates each subdirectory component under `self.dir` while impersonating the signed-in
    /// user and pinning every ancestor against symlink/junction swaps.
    pub fn ensure_subdir(&self, rel_dir: &Path) -> Result<()> {
        as_clipboard_user(|| {
            let _pins = self.pin_subdir_components(rel_dir)?;
            Ok(())
        })
    }

    /// Creates a new staged file for `rel_wire_path` under signed-in user impersonation,
    /// creating and pinning every ancestor directory in one pass and opening with
    /// `create_new(true)` plus `FILE_FLAG_OPEN_REPARSE_POINT` so junctions/symlinks cannot
    /// redirect creation.
    pub fn create_staged_file(&self, rel_wire_path: &str) -> Result<fs::File> {
        let dest = self.safe_join(rel_wire_path)?;
        let rel = dest
            .strip_prefix(&self.dir)
            .map_err(|_| anyhow::anyhow!("clipboard staging path escaped root"))?
            .to_path_buf();
        as_clipboard_user(|| {
            let parent = rel.parent().unwrap_or_else(|| Path::new(""));
            let _pins = self.pin_subdir_components(parent)?;
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(windows)]
            {
                use butterpollo_win_io::os::fs::OpenOptionsExt;
                opts.share_mode(FILE_SHARE_READ)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            let file = opts.open(&dest)?;
            let meta = file.metadata()?;
            if is_link(&meta) || !meta.is_file() {
                bail!("refusing symlink or reparse point in staged clipboard file");
            }
            Ok(file)
        })
    }

    pub fn root(&self) -> &Path {
        &self.dir
    }

    /// Resolves a validated relative wire path strictly inside `self.dir`.
    pub fn safe_join(&self, rel_wire_path: &str) -> Result<PathBuf> {
        if !validate_relative_path(rel_wire_path) {
            bail!("unsafe clipboard file path: {rel_wire_path:?}");
        }
        let mut dest = self.dir.clone();
        for seg in rel_wire_path.split('/') {
            dest.push(seg);
        }
        if !dest.starts_with(&self.dir) {
            bail!("clipboard staging path escaped root");
        }
        Ok(dest)
    }

    /// Returns the deduplicated top-level paths inside `self.dir` suitable for `CF_HDROP`.
    pub fn top_level_paths(&self, offer: &FileOffer) -> Result<Vec<PathBuf>> {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for entry in &offer.files {
            if !validate_relative_path(&entry.path) {
                bail!("unsafe clipboard file path");
            }
            let top = entry.path.split('/').next().unwrap();
            let lower = top.to_ascii_lowercase();
            if !seen.contains(&lower) {
                seen.push(lower);
                out.push(self.dir.join(top));
            }
        }
        Ok(out)
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        LIVE_STAGING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.dir);
        let dir = self.dir.clone();
        let _ = as_clipboard_user(|| {
            let _ = remove_dir_tree_safe(&dir, 0);
            // The session directory goes too, once its last leaf is gone;
            // `remove_dir` fails while another live leaf remains.
            if let Some(parent) = dir.parent()
                && let Ok(meta) = fs::symlink_metadata(parent)
                && !is_link(&meta)
                && meta.is_dir()
            {
                let _ = fs::remove_dir(parent);
            }
            Ok(())
        });
    }
}

/// Whether `meta` is a symlink or a junction, which lead elsewhere. Windows' other reparse points
/// don't: a OneDrive file or folder, a compressed or a deduplicated one holds its own data.
pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn file_mtime(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn collect_safe_entries(
    roots: &[PathBuf],
) -> Result<(Vec<FileOfferEntry>, Vec<Option<PathBuf>>, u64)> {
    if roots.is_empty() {
        bail!("no clipboard files to offer");
    }
    as_clipboard_user(|| {
        let mut entries = Vec::new();
        let mut paths = Vec::new();
        let mut total_size: u64 = 0;

        for root in roots {
            let meta = fs::symlink_metadata(root)?;
            if is_link(&meta) || !has_no_links(root) {
                bail!("links to other files or folders are not sent");
            }
            let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
                bail!("clipboard root path has no valid UTF-8 file name");
            };
            if !validate_relative_path(name) {
                bail!("clipboard file name is unsafe: {name:?}");
            }
            if meta.is_file() {
                let handle = open_plain_file(root)?;
                let handle_meta = handle.metadata()?;
                if entries.len() >= MAX_CLIPBOARD_FILES {
                    bail!("there are more than {MAX_CLIPBOARD_FILES}");
                }
                let size = handle_meta.len();
                total_size = total_size
                    .checked_add(size)
                    .filter(|&s| s <= MAX_CLIPBOARD_FILE_TOTAL_BYTES)
                    .ok_or_else(|| {
                        anyhow::anyhow!("they are over {MAX_CLIPBOARD_FILE_TOTAL_BYTES} bytes")
                    })?;
                entries.push(FileOfferEntry {
                    path: name.to_owned(),
                    size,
                    dir: false,
                    mtime: file_mtime(&handle_meta),
                });
                paths.push(Some(root.clone()));
            } else if meta.is_dir() {
                walk_dir_safe(root, name, 1, &mut entries, &mut paths, &mut total_size)?;
            }
        }
        if entries.is_empty() {
            bail!("no regular files or directories to offer");
        }
        Ok((entries, paths, total_size))
    })
}

fn walk_dir_safe(
    dir: &Path,
    rel_prefix: &str,
    depth: usize,
    entries: &mut Vec<FileOfferEntry>,
    paths: &mut Vec<Option<PathBuf>>,
    total_size: &mut u64,
) -> Result<()> {
    as_clipboard_user(|| {
        if depth > 32 {
            bail!("clipboard directory nesting exceeds depth limit");
        }
        if entries.len() >= MAX_CLIPBOARD_FILES {
            bail!("there are more than {MAX_CLIPBOARD_FILES}");
        }
        let _dir_pin = verify_real_dir_pinned(dir)?;
        let dir_meta = match &_dir_pin {
            Some(handle) => handle.metadata()?,
            None => fs::symlink_metadata(dir)?,
        };
        if is_link(&dir_meta) || !dir_meta.is_dir() {
            bail!("links to other files or folders are not sent");
        }
        entries.push(FileOfferEntry {
            path: rel_prefix.to_owned(),
            size: 0,
            dir: true,
            mtime: file_mtime(&dir_meta),
        });
        paths.push(None);

        let mut children: Vec<fs::DirEntry> = fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let child_path = dir.join(child.file_name());
            let Ok(meta) = fs::symlink_metadata(&child_path) else {
                continue;
            };
            // Skip nested symlinks and junctions silently as a security boundary.
            if is_link(&meta) {
                continue;
            }
            let Some(name) = child.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let wire_rel = format!("{rel_prefix}/{name}");
            if !validate_relative_path(&wire_rel) {
                continue;
            }
            if meta.is_dir() {
                walk_dir_safe(
                    &child_path,
                    &wire_rel,
                    depth + 1,
                    entries,
                    paths,
                    total_size,
                )?;
            } else if meta.is_file() {
                let Ok(handle) = open_plain_file(&child_path) else {
                    continue;
                };
                let Ok(handle_meta) = handle.metadata() else {
                    continue;
                };
                if entries.len() >= MAX_CLIPBOARD_FILES {
                    bail!("there are more than {MAX_CLIPBOARD_FILES}");
                }
                let size = handle_meta.len();
                *total_size = total_size
                    .checked_add(size)
                    .filter(|&s| s <= MAX_CLIPBOARD_FILE_TOTAL_BYTES)
                    .ok_or_else(|| {
                        anyhow::anyhow!("they are over {MAX_CLIPBOARD_FILE_TOTAL_BYTES} bytes")
                    })?;
                entries.push(FileOfferEntry {
                    path: wire_rel,
                    size,
                    dir: false,
                    mtime: file_mtime(&handle_meta),
                });
                paths.push(Some(child_path));
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blobs_are_device_isolated_and_bounded() {
        let store = ClipboardBlobs::new();
        let b1 = store
            .insert_blob("dev-a", "image/png", vec![1, 2, 3, 4], 1024)
            .unwrap();
        assert_eq!(store.get_blob("dev-a", &b1.id).unwrap().1, vec![1, 2, 3, 4]);
        let first = store.get_blob("dev-a", &b1.id).unwrap().1;
        let second = store.get_blob("dev-a", &b1.id).unwrap().1;
        assert_eq!(first.as_ptr(), second.as_ptr());
        assert!(store.get_blob("dev-b", &b1.id).is_none());
        assert!(
            store
                .insert_blob("dev-a", "image/png", vec![0; 2048], 1024)
                .is_err()
        );

        store.release_device("dev-a");
        assert!(store.get_blob("dev-a", &b1.id).is_none());

        // Cancelling device tickets immediately wakes blocked chunk waiters.
        let (_ticket, rx) = store.register_chunk_ticket("dev-a", 1024, CopyProgress::new(1024));
        store.cancel_device_tickets("dev-a");
        assert!(
            rx.recv_timeout(Duration::from_millis(50))
                .expect("waiter must wake immediately on cancel")
                .is_err()
        );
    }

    #[test]
    fn an_arriving_slice_keeps_the_ticket_of_a_slow_upload() {
        let store = ClipboardBlobs::new();
        let slow = CopyProgress::new(8);
        let (ticket, rx) = store.register_chunk_ticket("dev-a", 8, slow.clone());
        let (silent, _rx) = store.register_chunk_ticket("dev-a", 8, CopyProgress::new(8));
        // The host holds the last slice back until long after the ticket was made.
        slow.arrived(TICKET_TTL);
        ClipboardBlobs::prune_locked(
            &mut store.inner.lock().unwrap(),
            Instant::now() + TICKET_TTL + Duration::from_secs(1),
        );
        let done = |ticket: &str| store.complete_chunk_ticket("dev-a", ticket, Ok(vec![7; 8]));
        assert_eq!(done(&silent), Err("not_found"));
        assert_eq!(done(&ticket), Ok(()));
        assert_eq!(rx.try_recv().unwrap().unwrap(), [7; 8]);
    }

    #[test]
    fn a_silent_device_or_a_cancel_ends_the_wait_for_a_chunk() {
        let store = ClipboardBlobs::new();
        let progress = CopyProgress::new(8);
        let (_ticket, rx) = store.register_chunk_ticket("dev-a", 8, progress.clone());
        let wait = ChunkWait {
            start: Duration::from_millis(400),
            stall: Duration::from_millis(50),
        };
        let took = |cancelled: bool| {
            let started = Instant::now();
            assert!(wait.receive(&rx, &progress, || cancelled).is_err());
            started.elapsed()
        };
        assert!(took(false) >= wait.start, "nothing was sent yet");
        assert!(took(true) < wait.start);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(20));
                progress.arrived(Duration::ZERO);
            });
            assert!(took(false) < wait.start, "it stopped after its first slice");
        });
    }

    #[test]
    fn release_device_blobs_frees_only_target_device_blobs_and_keeps_offers() {
        let tmp = TempDir::new("release-blobs");
        let file = tmp.path().join("doc.txt");
        fs::write(&file, b"hello").unwrap();

        let store = ClipboardBlobs::new();
        let a_blob = store
            .insert_blob("dev-a", "image/png", vec![1u8; 256], 1024)
            .unwrap();
        let b_blob = store
            .insert_blob("dev-b", "image/png", vec![2u8; 128], 1024)
            .unwrap();
        let offer = store
            .register_host_offer("dev-a", std::slice::from_ref(&file))
            .unwrap();
        let (_ticket, rx) = store.register_chunk_ticket("dev-a", 1024, CopyProgress::new(1024));

        store.release_device_blobs("dev-a");

        assert!(store.get_blob("dev-a", &a_blob.id).is_none());
        assert_eq!(store.get_blob("dev-b", &b_blob.id).unwrap().1.len(), 128);
        assert_eq!(store.inner.lock().unwrap().total_blob_bytes, 128);
        // Non-expired file-offer metadata stays available across quick reconnects.
        assert!(store.host_offer_file("dev-a", &offer.id, 0).is_some());
        assert!(
            rx.recv_timeout(Duration::from_millis(50))
                .expect("waiter must wake on stream teardown")
                .is_err()
        );

        // Releasing the last remaining device shrinks the queue to zero capacity.
        store.release_device_blobs("dev-b");
        let inner = store.inner.lock().unwrap();
        assert_eq!(inner.total_blob_bytes, 0);
        assert!(inner.blobs.is_empty());
        assert_eq!(inner.blobs.capacity(), 0);
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = crate::state::test_support::test_temp_dir().join(format!(
                "rl-clip-blobs-{label}-{}-{}",
                std::process::id(),
                &random_hex_64()[..16]
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn host_offer_collects_directory_tree_and_enforces_device_isolation() {
        let tmp = TempDir::new("offer");
        let sub = tmp.path().join("folder");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("hello.txt"), b"hello").unwrap();

        let store = ClipboardBlobs::new();
        let offer = store
            .register_host_offer("dev-a", std::slice::from_ref(&sub))
            .unwrap();
        assert_eq!(offer.total_size, 5);
        assert_eq!(offer.files.len(), 2);
        assert!(offer.files[0].dir);
        assert_eq!(offer.files[1].path, "folder/hello.txt");

        assert!(store.host_offer_file("dev-a", &offer.id, 0).is_none()); // dir
        let (path, size, _) = store.host_offer_file("dev-a", &offer.id, 1).unwrap();
        assert_eq!(size, 5);
        assert_eq!(fs::read(path).unwrap(), b"hello");
        assert!(store.host_offer_file("dev-b", &offer.id, 1).is_none());
    }

    #[test]
    fn staging_guard_rejects_traversal_and_cleans_up_on_drop() {
        let offer_id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let root_path;
        {
            let guard = StagingGuard::create("test-sess", offer_id).unwrap();
            root_path = guard.root().to_path_buf();
            assert!(guard.safe_join("../escape.txt").is_err());
            assert!(guard.safe_join("CON").is_err());
            let ok = guard.safe_join("dir/a.txt").unwrap();
            fs::create_dir_all(ok.parent().unwrap()).unwrap();
            fs::write(&ok, b"staged").unwrap();
            assert!(ok.exists());
        }
        assert!(
            !root_path.exists(),
            "StagingGuard drop must remove temp staging directory"
        );
    }

    #[test]
    fn re_receiving_same_offer_id_uses_unique_dir_and_preserves_new_files() {
        let offer_id = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let first = StagingGuard::create("same-sess", offer_id).unwrap();
        let first_file = first.safe_join("a.txt").unwrap();
        fs::write(&first_file, b"v1").unwrap();

        let second = StagingGuard::create("same-sess", offer_id).unwrap();
        assert_ne!(first.root(), second.root());
        let second_file = second.safe_join("a.txt").unwrap();
        fs::write(&second_file, b"v2").unwrap();

        // Dropping the old guard (as `self.staging = Some(guard)` does) must not remove new files.
        drop(first);
        assert!(!first_file.exists());
        assert_eq!(fs::read(&second_file).unwrap(), b"v2");
    }

    #[test]
    fn staging_sweep_removes_stale_leaves_but_never_live_or_current_ones() {
        let tmp = TempDir::new("staging-sweep");
        let root = tmp.path().join("rubylight-clipboard-files");
        let keep_session = root.join("current");
        let other_session = root.join("other");
        let stale_leaf = other_session.join("stale-leaf");
        let live_leaf = other_session.join("live-leaf");
        let current_leaf = keep_session.join("current-leaf");
        let empty_session = root.join("empty");
        for dir in [&stale_leaf, &live_leaf, &current_leaf, &empty_session] {
            fs::create_dir_all(dir).unwrap();
        }
        LIVE_STAGING.lock().unwrap().insert(live_leaf.clone());
        let now = SystemTime::now();
        sweep_stale_staging_at(&root, &keep_session, now);
        assert!(
            stale_leaf.exists() && live_leaf.exists() && current_leaf.exists(),
            "fresh leaves stay"
        );
        assert!(
            empty_session.exists(),
            "a fresh empty session directory stays: a concurrent creation may \
             have ensured it but not yet placed its leaf"
        );
        sweep_stale_staging_at(
            &root,
            &keep_session,
            now + Duration::from_secs(25 * 60 * 60),
        );
        assert!(!stale_leaf.exists(), "an unheld stale leaf is swept");
        assert!(
            !empty_session.exists(),
            "a stale empty session directory is swept"
        );
        assert!(live_leaf.exists(), "a live guard's leaf is never swept");
        assert!(current_leaf.exists(), "the current session is never swept");
        LIVE_STAGING.lock().unwrap().remove(&live_leaf);
    }

    #[cfg(windows)]
    fn create_junction(link: &Path, target: &Path) {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("cmd mklink /J must run");
        assert!(
            status.success(),
            "mklink /J {} -> {} failed",
            link.display(),
            target.display()
        );
    }

    /// A folder registered as a cloud provider's, as OneDrive registers its own, until this drops.
    #[cfg(windows)]
    struct SyncRoot(windows::core::HSTRING);
    #[cfg(windows)]
    impl SyncRoot {
        fn register(folder: &Path) -> windows::core::Result<Self> {
            use windows::Win32::Storage::CloudFilters::*;
            let path = windows::core::HSTRING::from(folder);
            let registration = CF_SYNC_REGISTRATION {
                StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
                ProviderName: windows::core::w!("Rubylight test"),
                ProviderVersion: windows::core::w!("1"),
                ProviderId: windows::core::GUID::from_u128(
                    0x5c1d_7c52_08d1_4a5c_9d3a_6a1f_7ce0_2b11,
                ),
                ..Default::default()
            };
            let policies = CF_SYNC_POLICIES {
                StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
                // No provider runs that Windows could ask what the folder holds.
                Population: CF_POPULATION_POLICY {
                    Primary: CF_POPULATION_POLICY_ALWAYS_FULL,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: the path, the registration and the policies live through the call.
            unsafe { CfRegisterSyncRoot(&path, &registration, &policies, CF_REGISTER_FLAG_NONE)? };
            Ok(Self(path))
        }
        /// Makes `file` in it a cloud file whose data is on this PC.
        fn convert(&self, file: &Path) -> windows::core::Result<()> {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{Foundation::HANDLE, Storage::CloudFilters::*};
            let file = fs::OpenOptions::new().read(true).write(true).open(file)?;
            // SAFETY: the handle is open for the call, and nothing else is passed.
            unsafe {
                CfConvertToPlaceholder(
                    HANDLE(file.as_raw_handle()),
                    None,
                    0,
                    CF_CONVERT_FLAG_MARK_IN_SYNC,
                    None,
                    None,
                )
            }
        }
    }
    #[cfg(windows)]
    impl Drop for SyncRoot {
        fn drop(&mut self) {
            use windows::Win32::Storage::CloudFilters::CfUnregisterSyncRoot;
            // SAFETY: the path lives through the call.
            let _ = unsafe { CfUnregisterSyncRoot(&self.0) };
        }
    }

    #[cfg(windows)]
    #[test]
    fn cloud_files_are_offered_and_read_as_their_data() {
        use std::os::windows::fs::MetadataExt;
        #[link(name = "ntdll")]
        unsafe extern "system" {
            /// Whether this thread sees cloud files as what they are (2) or as plain ones (1).
            fn RtlSetThreadPlaceholderCompatibilityMode(mode: i8) -> i8;
        }
        let tmp = TempDir::new("cloud-files");
        let folder = tmp.path().join("OneDrive");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("picture.png");
        fs::write(&file, b"from the cloud").unwrap();
        let root = match SyncRoot::register(&folder) {
            Ok(root) => root,
            Err(error) => return eprintln!("skipped: no cloud files on this PC: {error}"),
        };
        root.convert(&file).unwrap();
        let reparse = |path: &Path| fs::symlink_metadata(path).unwrap().file_attributes() & 0x400;
        for mode in [1, 2] {
            // SAFETY: only changes how this thread sees cloud files.
            unsafe { RtlSetThreadPlaceholderCompatibilityMode(mode) };
            if mode == 2 {
                assert_ne!(reparse(&file), 0, "shown as the reparse point it is");
            }
            for copied in [&file, &folder] {
                let (offer, paths) = ClipboardBlobs::new()
                    .collect_host_offer(std::slice::from_ref(copied))
                    .unwrap();
                assert_eq!(offer.total_size, 14);
                let path = paths.iter().flatten().next().unwrap();
                let mut data = String::new();
                io::Read::read_to_string(&mut open_host_offer_file(path).unwrap(), &mut data)
                    .unwrap();
                assert_eq!(data, "from the cloud");
            }
            // The privacy curtain's picture may lie there too.
            let picture = file.to_str().unwrap();
            let picture = butterpollo_session::privacy_curtain::validate_image_file(picture);
            assert!(matches!(picture, Ok(Some(_))), "{picture:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn reparse_junctions_rejected_in_offer_open_and_staging() {
        let tmp = TempDir::new("reparse-reject");
        let victim = tmp.path().join("victim");
        fs::create_dir(&victim).unwrap();
        let secret = victim.join("secret.txt");
        fs::write(&secret, b"top-secret").unwrap();

        let shared = tmp.path().join("shared");
        fs::create_dir(&shared).unwrap();
        let plain = shared.join("plain.txt");
        fs::write(&plain, b"ok").unwrap();

        let root_junction = tmp.path().join("root-junction");
        create_junction(&root_junction, &victim);
        let nested_junction = shared.join("nested-junction");
        create_junction(&nested_junction, &victim);

        // 1) Root junction is rejected by collect_safe_entries / register_host_offer.
        let store = ClipboardBlobs::new();
        assert!(
            store
                .register_host_offer("dev-j", std::slice::from_ref(&root_junction))
                .is_err(),
            "junction root must be rejected"
        );

        // 2) Nested junction inside a regular directory is silently skipped.
        let offer = store
            .register_host_offer("dev-j", std::slice::from_ref(&shared))
            .unwrap();
        assert_eq!(offer.files.len(), 2);
        assert!(offer.files[0].dir);
        assert_eq!(offer.files[1].path, "shared/plain.txt");

        // 3) open_host_offer_file rejects files behind a junction and junctions themselves,
        //    while accepting regular files.
        assert_eq!(
            open_host_offer_file(&root_junction.join("secret.txt")).unwrap_err(),
            HostFileOpenError::Forbidden
        );
        assert_eq!(
            open_host_offer_file(&root_junction).unwrap_err(),
            HostFileOpenError::Forbidden
        );
        assert!(open_host_offer_file(&plain).is_ok());

        // 4) StagingGuard rejects creating subdirectories or files through a planted junction.
        let offer_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let guard = StagingGuard::create_in(tmp.path(), "sess-j", offer_id).unwrap();
        let staged_junction = guard.root().join("escape");
        create_junction(&staged_junction, &victim);
        assert!(guard.ensure_subdir(Path::new("escape/sub")).is_err());
        assert!(guard.create_staged_file("escape/pwn.txt").is_err());
        assert!(!victim.join("pwn.txt").exists());
        assert!(!victim.join("sub").exists());

        // Clean up junctions before guard/tmp drop.
        fs::remove_dir(&staged_junction).unwrap();
        fs::remove_dir(&nested_junction).unwrap();
        fs::remove_dir(&root_junction).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn safe_staging_cleanup_never_follows_reparse_points_on_drop_or_sweep() {
        let tmp = TempDir::new("safe-cleanup");
        let victim1 = tmp.path().join("victim1");
        let victim2 = tmp.path().join("victim2");
        fs::create_dir(&victim1).unwrap();
        fs::create_dir(&victim2).unwrap();
        let keep1 = victim1.join("keep1.txt");
        let keep2 = victim2.join("keep2.txt");
        fs::write(&keep1, b"do-not-delete-1").unwrap();
        fs::write(&keep2, b"do-not-delete-2").unwrap();

        // 1) Plant a junction inside a live StagingGuard leaf, plus a normal staged file;
        //    dropping StagingGuard must remove the normal file without touching victim1.
        let offer_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let guard = StagingGuard::create_in(tmp.path(), "sess-drop", offer_id).unwrap();
        let leaf_path = guard.root().to_path_buf();
        let mut normal = guard.create_staged_file("normal.txt").unwrap();
        std::io::Write::write_all(&mut normal, b"staged-bytes").unwrap();
        drop(normal);
        let planted_link = leaf_path.join("evil-link");
        create_junction(&planted_link, &victim1);

        drop(guard);
        assert!(
            !leaf_path.join("normal.txt").exists(),
            "regular staged file must be removed"
        );
        assert!(
            keep1.exists(),
            "StagingGuard::drop must never follow a planted junction into external directories"
        );
        assert_eq!(fs::read(&keep1).unwrap(), b"do-not-delete-1");
        let _ = fs::remove_dir(&planted_link);
        let _ = fs::remove_dir(&leaf_path);

        // 2) sweep_stale_staging_at must never follow a stale leaf that is a junction OR
        //    contains a nested junction.
        let root = tmp.path().join("sweep-root");
        let keep_session = root.join("current");
        let other_session = root.join("other");
        let nested_leaf = other_session.join("leaf-with-junction");
        fs::create_dir_all(&keep_session).unwrap();
        fs::create_dir_all(&nested_leaf).unwrap();
        let nested_normal = nested_leaf.join("old.txt");
        fs::write(&nested_normal, b"old").unwrap();
        let nested_link = nested_leaf.join("link-to-victim1");
        create_junction(&nested_link, &victim1);
        let junction_leaf = other_session.join("junction-leaf");
        create_junction(&junction_leaf, &victim2);

        sweep_stale_staging_at(
            &root,
            &keep_session,
            SystemTime::now() + Duration::from_secs(25 * 60 * 60),
        );
        assert!(!nested_normal.exists(), "normal stale file is swept");
        assert!(
            keep1.exists(),
            "sweep must never follow a nested junction inside a stale leaf"
        );
        assert!(
            keep2.exists(),
            "sweep must never follow a stale leaf that is itself a junction"
        );
        let _ = fs::remove_dir(&nested_link);
        let _ = fs::remove_dir(&junction_leaf);
    }

    #[test]
    fn create_staged_file_creates_nested_ancestors_without_pre_walk_and_ensure_subdir_keeps_empty_dirs()
     {
        let tmp = TempDir::new("nested-stage");
        let offer_id = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        let guard = StagingGuard::create_in(tmp.path(), "sess-nested", offer_id).unwrap();

        // Nested file creation works directly in one pass without a prior `ensure_subdir`.
        let mut file = guard.create_staged_file("alpha/beta/hello.txt").unwrap();
        std::io::Write::write_all(&mut file, b"nested-payload").unwrap();
        drop(file);
        assert_eq!(
            fs::read(guard.root().join("alpha/beta/hello.txt")).unwrap(),
            b"nested-payload"
        );

        // Directory-only entries continue to be materialized explicitly via `ensure_subdir`.
        guard.ensure_subdir(Path::new("empty/sub")).unwrap();
        assert!(guard.root().join("empty/sub").is_dir());
    }
}
