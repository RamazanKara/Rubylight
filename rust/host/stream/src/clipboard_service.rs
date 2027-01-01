//! The PC's clipboard and file transfers for a paired device, without the HTTP around them.

pub mod transfer;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

use crate::{
    device_access::authenticated,
    state::Shared,
    stream::clipboard_blobs::{
        CLIPBOARD_BLOBS, CopyProgress, HostFileOpenError, open_host_offer_file,
    },
    tls::Connection,
};
use anyhow::{Result, bail};
// Tests never touch the clipboard of the PC running them.
#[cfg(not(any(test, feature = "test-support")))]
use butterpollo_win_io::clipboard;
use rubylight_protocol::clipboard_sync::{BlobRef, MAX_BLOB_BYTES, MIME_FILE_OFFER};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};
#[cfg(any(test, feature = "test-support"))]
use test_support::clipboard;
use tokio_util::bytes::Bytes;

/// What `/actions/clipboard` carries: `type=text`, or `type=png` while the
/// host's `clipboard_image` setting is on (`docs/native-api.md`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipboardType {
    Text,
    Png,
}
/// Why a copy was refused or failed.
#[derive(Debug)]
pub enum CopyError {
    /// The device may not do this, or not any more.
    NotAllowed,
    NotFound,
    TooLarge,
    /// An earlier image request of the same device still runs.
    Busy,
    /// What arrived is no text, or not what was asked for.
    Malformed,
    /// The part asked for lies outside the file.
    OutsideFile,
    /// The image could not be read from or put onto the clipboard.
    Image(anyhow::Error),
    /// No further file can be read.
    Unavailable,
    Failed,
}

/// The longest body a device may send for `kind`: the 1 MiB of the other
/// routes for text, `clipboard_image_max_mb` for an image.
pub fn clipboard_limit(h: &Shared, kind: Option<ClipboardType>) -> usize {
    match kind {
        Some(ClipboardType::Png) => {
            let max = h.config.read().unwrap().clipboard_image_max_bytes();
            usize::try_from(max).unwrap_or(usize::MAX)
        }
        _ => 1024 * 1024,
    }
}
/// What a refused body of `kind` is called in the log.
pub fn clipboard_what(kind: Option<ClipboardType>) -> &'static str {
    match kind {
        Some(ClipboardType::Png) => "an image",
        _ => "a copy",
    }
}
/// How often a device that isn't paired gets a refusal logged.
pub const UNPAIRED_REFUSAL_LOG_INTERVAL: Duration = Duration::from_secs(60);
/// How many addresses get a refusal logged in one interval.
pub const UNPAIRED_REFUSAL_LOG_PEERS: usize = 64;
/// Size refusals of devices that aren't paired, refused before they are
/// authenticated: logged once per address in [`UNPAIRED_REFUSAL_LOG_INTERVAL`]
/// (IPv6 per /64, as a device's privacy addresses rotate within it), for at
/// most [`UNPAIRED_REFUSAL_LOG_PEERS`] addresses, so one on the network can't
/// fill the log.
pub struct RefusalLog(pub Mutex<BTreeMap<std::net::IpAddr, (Instant, u32)>>);
pub static UNPAIRED_REFUSALS: RefusalLog = RefusalLog::new();
impl Default for RefusalLog {
    fn default() -> Self {
        Self::new()
    }
}
impl RefusalLog {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }
    /// Whether `peer`'s refusal at `now` is logged: with the count left
    /// unlogged since its last line, or `None` while it is suppressed too.
    pub fn admit(&self, peer: std::net::IpAddr, now: Instant) -> Option<u32> {
        let peer = match peer.to_canonical() {
            std::net::IpAddr::V6(v6) => {
                std::net::IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into())
            }
            v4 => v4,
        };
        let mut logged = self.0.lock().unwrap();
        if let Some((at, suppressed)) = logged.get_mut(&peer)
            && now.saturating_duration_since(*at) < UNPAIRED_REFUSAL_LOG_INTERVAL
        {
            *suppressed = suppressed.saturating_add(1);
            return None;
        }
        let suppressed = logged.remove(&peer).map_or(0, |(_, suppressed)| suppressed);
        // Only addresses refused within the interval are held.
        logged.retain(|_, (at, _)| {
            now.saturating_duration_since(*at) < UNPAIRED_REFUSAL_LOG_INTERVAL
        });
        if logged.len() >= UNPAIRED_REFUSAL_LOG_PEERS {
            return None;
        }
        logged.insert(peer, (now, 0));
        Some(suppressed)
    }
}
/// Image clipboard requests take turns: each holds up to the image limit as
/// its body or copy, and far more while it converts, so they would add up.
/// A device asking again before its last image request has ended is
/// refused, so one device can't queue ahead of the others.
pub struct ImageTurns {
    pub devices: Mutex<BTreeSet<String>>,
    turn: tokio::sync::Semaphore,
}
pub static IMAGE_TURNS: ImageTurns = ImageTurns::new();
/// A device's image request, holding the turn until it is dropped.
pub struct ImageTurn<'a> {
    _turn: tokio::sync::SemaphorePermit<'a>,
    _device: ImageDevice<'a>,
}
pub struct ImageDevice<'a>(&'a ImageTurns, String);
impl Drop for ImageDevice<'_> {
    fn drop(&mut self) {
        self.0.devices.lock().unwrap().remove(&self.1);
    }
}
impl Default for ImageTurns {
    fn default() -> Self {
        Self::new()
    }
}
impl ImageTurns {
    pub const fn new() -> Self {
        Self {
            devices: Mutex::new(BTreeSet::new()),
            turn: tokio::sync::Semaphore::const_new(1),
        }
    }
    /// Claims `device`'s per-device slot before any slow upload starts.
    pub fn reserve(&self, device: &str) -> Option<ImageDevice<'_>> {
        self.devices
            .lock()
            .unwrap()
            .insert(device.to_owned())
            .then(|| ImageDevice(self, device.to_owned()))
    }
    /// Acquires the global conversion turn once upload bytes are ready.
    pub async fn convert<'a>(&'a self, device: ImageDevice<'a>) -> ImageTurn<'a> {
        let turn = self
            .turn
            .acquire()
            .await
            .expect("the image turn is never closed");
        ImageTurn {
            _turn: turn,
            _device: device,
        }
    }
    /// The turn of `device`, after any other image request has ended, or
    /// `None` while one of its own is waiting or running.
    pub async fn take(&self, device: &str) -> Option<ImageTurn<'_>> {
        let device = self.reserve(device)?;
        Some(self.convert(device).await)
    }
}
/// The clipboard belongs to the person using the PC, not to a device playing beside them.
fn require_clipboard(h: &Shared, device: &str) -> Result<()> {
    use crate::pc_access::Refused;
    let sessions = crate::pc_access::at_the_pc(h, device).map_err(|refused| {
        anyhow::anyhow!(match refused {
            Refused::NoStream => "clipboard access requires an active session",
            Refused::Apart => "clipboard access is off for background streams",
        })
    })?;
    let guest = h.device_guests.guest_id(h, device);
    if !sessions
        .iter()
        .any(|s| s.launch.guest() == guest && h.device_guests.full_access(s))
    {
        bail!("clipboard access requires keyboard and mouse permission");
    }
    Ok(())
}
/// The device of this connection, if it may read (`1 << 17`) or replace (`1 << 16`) the clipboard as
/// `kind` now; `None` is a type this host does not know.
pub fn clipboard_access(
    h: &Shared,
    c: &Connection,
    permission: u32,
    kind: Option<ClipboardType>,
) -> Result<(ClipboardType, String)> {
    let client = authenticated(h, c, permission)?;
    if client.perm & ((1 << 25) | (1 << 26)) == 0 {
        bail!("view permission required");
    }
    let kind = match kind {
        Some(ClipboardType::Png) if !h.config.read().unwrap().clipboard_image() => {
            bail!("the image clipboard is off on this host")
        }
        Some(kind) => kind,
        None => bail!("only text and PNG clipboard data are supported"),
    };
    require_clipboard(h, &client.uuid)?;
    Ok((kind, client.uuid))
}
/// The PC's text.
pub async fn read_text() -> Result<String, CopyError> {
    match tokio::task::spawn_blocking(clipboard::read).await {
        Ok(Ok(text)) => Ok(text),
        _ => Err(CopyError::Failed),
    }
}

/// The PC's image as PNG, once it is `device`'s turn.
pub async fn read_image(h: &Shared, device: &str) -> Result<Vec<u8>, CopyError> {
    let Some(turn) = IMAGE_TURNS.take(device).await else {
        return Err(CopyError::Busy);
    };
    let max = clipboard_limit(h, Some(ClipboardType::Png));
    // The turn goes with the copy, which outlives a dropped request.
    let read = move || {
        let _turn = turn;
        clipboard::read_png(max)
    };
    match tokio::task::spawn_blocking(read).await {
        Ok(Ok(Some(png))) => Ok(png),
        Ok(Ok(None)) => Err(CopyError::NotFound),
        Ok(Err(error)) => Err(CopyError::Image(error)),
        Err(_) => Err(CopyError::Failed),
    }
}

/// Puts what `device` sent onto the PC's clipboard. An image comes with the `slot` that the device
/// reserved in [`IMAGE_TURNS`] before its upload.
pub async fn write(
    h: &Shared,
    c: &Connection,
    kind: ClipboardType,
    device: &str,
    slot: Option<ImageDevice<'static>>,
    body: Vec<u8>,
) -> Result<(), CopyError> {
    let turn = match slot {
        Some(slot) => Some(IMAGE_TURNS.convert(slot).await),
        None => None,
    };
    // The upload and conversion queue can both outlive a permission change.
    if !matches!(clipboard_access(h, c, 1 << 16, Some(kind)), Ok((_, id)) if id == device) {
        return Err(CopyError::NotAllowed);
    }
    if kind == ClipboardType::Png {
        if body.len() > clipboard_limit(h, Some(kind)) {
            return Err(CopyError::TooLarge);
        }
        let write = move || {
            let _turn = turn;
            clipboard::write_png(&body)
        };
        return match tokio::task::spawn_blocking(write).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(CopyError::Image(error)),
            Err(_) => Err(CopyError::Failed),
        };
    }
    let Ok(text) = String::from_utf8(body) else {
        return Err(CopyError::Malformed);
    };
    match tokio::task::spawn_blocking(move || clipboard::write(&text)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(CopyError::Failed),
    }
}

/// Checks paired TLS session + clipboard & optional file-transfer permissions for
/// `/api/v1/clipboard/blob` and `/api/v1/file-transfer/*`.
pub(crate) fn active_clipboard_device(
    h: &Shared,
    c: &Connection,
    permission: u32,
    require_file_transfer: bool,
) -> Result<String> {
    let client = authenticated(h, c, permission)?;
    if client.perm & ((1 << 25) | (1 << 26)) == 0 {
        bail!("view permission required");
    }
    if require_file_transfer && h.device_guests.guest_id(h, &client.uuid).is_some() {
        bail!("file transfer is unavailable while playing as a guest");
    }
    if require_file_transfer && !h.config.read().unwrap().file_transfer() {
        bail!("file transfer is off on this host");
    }
    require_clipboard(h, &client.uuid)?;
    Ok(client.uuid)
}

/// Whether a device may move the clipboard's images, or its files, that way.
pub fn clipboard_device(h: &Shared, c: &Connection, upload: bool, file: bool) -> Result<String> {
    use butterpollo_session::native::{FILE_DOWNLOAD, FILE_UPLOAD};
    let (clipboard, files) = if upload {
        (1 << 16, FILE_UPLOAD)
    } else {
        (1 << 17, FILE_DOWNLOAD)
    };
    let permission = if file { clipboard | files } else { clipboard };
    active_clipboard_device(h, c, permission, file)
}

/// Whether an image of `bytes` may cross now.
pub fn image_access(h: &Shared, bytes: u64) -> Result<(), CopyError> {
    let config = h.config.read().unwrap();
    if !config.clipboard_image() {
        Err(CopyError::NotAllowed)
    } else if bytes > config.clipboard_image_max_bytes() {
        Err(CopyError::TooLarge)
    } else {
        Ok(())
    }
}

/// The longest blob a device may store: an image, or with `offer` a list of files.
pub fn blob_limit(h: &Shared, offer: bool) -> Result<usize, CopyError> {
    if offer {
        return Ok(1024 * 1024);
    }
    let cfg = h.config.read().unwrap();
    if !cfg.clipboard_image() {
        return Err(CopyError::NotAllowed);
    }
    Ok(usize::try_from(cfg.clipboard_image_max_bytes())
        .unwrap_or(MAX_BLOB_BYTES)
        .min(MAX_BLOB_BYTES))
}

/// Keeps what `device` sent as a blob, if it still may.
pub fn store_blob(
    h: &Shared,
    c: &Connection,
    device: &str,
    mime: &str,
    body: Vec<u8>,
    limit: usize,
) -> Result<BlobRef, CopyError> {
    let offer = mime == MIME_FILE_OFFER;
    if !matches!(clipboard_device(h, c, true, offer), Ok(id) if id == device) {
        return Err(CopyError::NotAllowed);
    }
    if !offer {
        image_access(h, body.len() as u64)?;
    }
    CLIPBOARD_BLOBS
        .insert_blob(device, mime, body, limit)
        .map_err(|_| CopyError::Malformed)
}

/// A blob the PC keeps for a device.
pub struct Blob {
    pub device: String,
    pub mime: String,
    pub data: Bytes,
    /// A list of files, rather than an image.
    pub offer: bool,
}

pub fn read_blob(h: &Shared, c: &Connection, id: &str) -> Result<Blob, CopyError> {
    let Ok(device) = clipboard_device(h, c, false, false) else {
        return Err(CopyError::NotAllowed);
    };
    let Some((mime, data)) = CLIPBOARD_BLOBS.get_blob(&device, id) else {
        return Err(CopyError::NotFound);
    };
    let offer = mime == MIME_FILE_OFFER;
    if offer {
        if !matches!(clipboard_device(h, c, false, true), Ok(id) if id == device) {
            return Err(CopyError::NotAllowed);
        }
    } else {
        image_access(h, data.len() as u64)?;
    }
    Ok(Blob {
        device,
        mime,
        data,
        offer,
    })
}

/// Bounds concurrent `GET /api/v1/file-transfer/{id}/{index}` reads (up to 64 MiB each)
/// so parallel requests cannot exhaust host memory or saturate Tokio's blocking pool.
pub(crate) static FILE_TRANSFER_READS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(4);

/// Which bytes of a file a device asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRange {
    Whole,
    /// From this byte to the end.
    From(u64),
    /// From the first byte to the second, which is included.
    Between(u64, u64),
    /// It asked for a part, but not in a way this host understands.
    Unreadable,
}

/// A part of a file that the PC offers, ready to be read.
pub struct FilePart {
    pub device: String,
    /// At the first byte to send.
    pub file: std::fs::File,
    pub len: u64,
    /// The first and last byte and the file's length, unless the whole file was asked for.
    pub part: Option<(u64, u64, u64)>,
    pub(crate) progress: CopyProgress,
    pub permit: tokio::sync::SemaphorePermit<'static>,
}

/// Opens file `index` of the PC's offer `id` for the device of this connection.
pub async fn open_file(
    h: &Shared,
    c: &Connection,
    id: &str,
    index: usize,
    range: FileRange,
) -> Result<FilePart, CopyError> {
    use std::io::{Seek, SeekFrom};
    let Ok(device) = clipboard_device(h, c, false, true) else {
        return Err(CopyError::NotAllowed);
    };
    let Some((path, expected_size, mut progress)) =
        CLIPBOARD_BLOBS.host_offer_file(&device, id, index)
    else {
        return Err(CopyError::NotFound);
    };
    let Ok(permit) = FILE_TRANSFER_READS.acquire().await else {
        return Err(CopyError::Unavailable);
    };
    tokio::task::spawn_blocking(move || {
        // The permit follows the handle from the blocking open into the response.
        // Open under signed-in user impersonation with FILE_FLAG_OPEN_REPARSE_POINT and
        // handle verification to prevent SYSTEM privilege disclosure and symlink TOCTOU.
        let mut file = open_host_offer_file(&path).map_err(|err| match err {
            HostFileOpenError::NotFound => CopyError::NotFound,
            HostFileOpenError::Forbidden => CopyError::NotAllowed,
        })?;
        let actual_len = file
            .metadata()
            .map_err(|_| CopyError::Failed)?
            .len()
            .min(expected_size);
        let last = actual_len.saturating_sub(1);
        let (start, end, partial) = match range {
            FileRange::Whole => (0, last, false),
            FileRange::From(start) => (start, last, true),
            FileRange::Between(start, end) => (start, end.min(last), true),
            FileRange::Unreadable => return Err(CopyError::OutsideFile),
        };
        if partial && (start > end || start >= actual_len) {
            return Err(CopyError::OutsideFile);
        }
        let len = (end - start + 1).min(actual_len);
        if len > 64 * 1024 * 1024 {
            return Err(CopyError::TooLarge);
        }
        file.seek(SeekFrom::Start(start))
            .map_err(|_| CopyError::Failed)?;
        progress.done += start;
        Ok(FilePart {
            device,
            file,
            len,
            part: partial.then_some((start, end, actual_len)),
            progress,
            permit,
        })
    })
    .await
    .unwrap_or(Err(CopyError::Failed))
}

fn ticket_error(error: &str) -> CopyError {
    match error {
        "not_found" => CopyError::NotFound,
        "forbidden" => CopyError::NotAllowed,
        "too_large" => CopyError::TooLarge,
        _ => CopyError::Malformed,
    }
}

/// `device` begins to send the part of a paste that `ticket` asked for.
pub(crate) fn chunk_begins(device: &str, ticket: &str) -> Result<CopyProgress, CopyError> {
    let progress = CLIPBOARD_BLOBS
        .chunk_progress(device, ticket)
        .map_err(ticket_error)?;
    progress.arrived(Duration::ZERO);
    Ok(progress)
}

/// Hands the part that `ticket` asked for to the paste, or why the device could not send it.
pub fn chunk_ended(
    h: &Shared,
    c: &Connection,
    device: &str,
    ticket: &str,
    result: Result<Vec<u8>, String>,
) -> Result<(), CopyError> {
    if !matches!(clipboard_device(h, c, true, true), Ok(id) if id == device) {
        return Err(CopyError::NotAllowed);
    }
    CLIPBOARD_BLOBS
        .complete_chunk_ticket(device, ticket, result)
        .map_err(ticket_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;

    #[test]
    fn guest_rights_allow_the_keyboard_clipboard_but_never_files() {
        use butterpollo_session::multiclient::Permission;
        let f = Fixture::new();
        let (_, guest) = crate::multiclient::tests::guest_session(
            &f,
            "friend",
            Permission::ControllerKeyboardMouse,
        );
        f.host.paired.write().unwrap().clients[0].uuid = "friend".into();
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(guest.launch.id.clone(), guest);
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("file_transfer".into(), "true".into());
        let c = f.connection(true);
        assert!(active_clipboard_device(&f.host, &c, 1 << 17, false).is_ok());
        for bit in [
            butterpollo_session::native::FILE_UPLOAD,
            butterpollo_session::native::FILE_DOWNLOAD,
        ] {
            assert!(active_clipboard_device(&f.host, &c, bit, true).is_err());
        }
    }
}
