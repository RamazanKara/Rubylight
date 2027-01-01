//! `/actions/clipboard`: reading and writing the PC's clipboard, text and images, within their limits.

mod transfer;

use super::*;
use crate::{
    clipboard_service::{
        Blob, ClipboardType, CopyError, FileRange, IMAGE_TURNS, UNPAIRED_REFUSALS, blob_limit,
        chunk_begins, chunk_ended, clipboard_access, clipboard_device, clipboard_limit,
        clipboard_what, open_file, read_blob, read_image, read_text, store_blob,
        transfer::{Access, SLICE},
        write,
    },
    stream::clipboard_blobs::CopyProgress,
};
use axum::body::{Body, HttpBody};
use transfer::Transfer;

fn clipboard_type(args: &Args) -> Option<ClipboardType> {
    match args.get("type").map(String::as_str) {
        Some("text") => Some(ClipboardType::Text),
        Some("png") => Some(ClipboardType::Png),
        _ => None,
    }
}
pub fn clipboard_client(
    h: &Shared,
    c: &Connection,
    permission: u32,
    args: &Args,
) -> Result<(ClipboardType, String)> {
    clipboard_access(h, c, permission, clipboard_type(args))
}
/// The status of a refused copy. An image that failed is answered by [`clipboard_image_failure`].
pub(super) fn copy_status(error: &CopyError) -> StatusCode {
    match error {
        CopyError::NotAllowed => StatusCode::FORBIDDEN,
        CopyError::NotFound => StatusCode::NOT_FOUND,
        CopyError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        CopyError::Busy => StatusCode::TOO_MANY_REQUESTS,
        CopyError::Malformed => StatusCode::BAD_REQUEST,
        CopyError::OutsideFile => StatusCode::RANGE_NOT_SATISFIABLE,
        CopyError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        CopyError::Image(_) | CopyError::Failed => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
pub(super) async fn clipboard_read(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    let Ok((kind, device)) = clipboard_client(&h, &c, 1 << 17, &args) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if kind == ClipboardType::Png {
        return match read_image(&h, &device).await {
            Ok(png) => (
                [(header::CONTENT_TYPE, "image/png")],
                Transfer::image(&h, &device, png.into()).while_allowed(Access {
                    connection: c,
                    file: false,
                    ticket: None,
                    permit: None,
                }),
            )
                .into_response(),
            // The device did nothing wrong: an image this host can't
            // convert is 415 whatever is wrong with it.
            Err(CopyError::Image(error)) => {
                clipboard_image_failure("reading", &error, StatusCode::UNSUPPORTED_MEDIA_TYPE)
            }
            Err(error) => copy_status(&error).into_response(),
        };
    }
    match read_text().await {
        Ok(text) => ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response(),
        Err(error) => copy_status(&error).into_response(),
    }
}
/// The body takes no more memory than the type's limit: a longer one is 413
/// before it is read, if it says so, and once it passes the limit if not.
/// An image's dimensions are then checked before its pixels are decoded
/// (`butterpollo_session::clipboard_image`).
pub async fn clipboard_write(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    Query(args): Query<Args>,
    request: axum::extract::Request,
) -> Response {
    // Refused before anything else, as the 1 MiB request limit was.
    let limit = clipboard_limit(&h, clipboard_type(&args));
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.trim().parse::<u64>().ok());
    if let Some(length) = declared.filter(|length| *length > limit as u64) {
        let what = clipboard_what(clipboard_type(&args));
        if paired_connection(&h, &c) {
            tracing::warn!(
                "Clipboard: refused {what} of {length} bytes by its Content-Length, over the limit of {limit} bytes"
            );
        } else if let Some(suppressed) = UNPAIRED_REFUSALS.admit(c.peer.ip(), Instant::now()) {
            tracing::warn!(
                "Clipboard: refused {what} of {length} bytes by its Content-Length from unpaired {}, over the limit of {limit} bytes ({suppressed} more from it unlogged)",
                c.peer.ip().to_canonical()
            );
        }
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let Ok((kind, device)) = clipboard_client(&h, &c, 1 << 16, &args) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if kind == ClipboardType::Png && !is_png_content_type(request.headers()) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    // Claim the device's slot before reading the upload body so one client
    // cannot queue parallel image uploads; hold the global conversion turn only
    // once the upload finishes so slow clients never stall other devices.
    let device_slot = if kind == ClipboardType::Png {
        match IMAGE_TURNS.reserve(&device) {
            Some(slot) => Some(slot),
            None => return StatusCode::TOO_MANY_REQUESTS.into_response(),
        }
    } else {
        None
    };
    let body = request.into_body();
    let body = if kind == ClipboardType::Png {
        let progress = CopyProgress::new(
            declared
                .or_else(|| body.size_hint().exact())
                .unwrap_or_default(),
        );
        Transfer::new(&h, &device, body, progress, true).while_allowed(Access {
            connection: c.clone(),
            file: false,
            ticket: None,
            permit: None,
        })
    } else {
        body
    };
    let body = match body_within(body, limit).await {
        Ok(body) => body,
        Err(status) => {
            if status == StatusCode::PAYLOAD_TOO_LARGE {
                tracing::warn!(
                    "Clipboard: refused {} whose body passed the limit of {limit} bytes",
                    clipboard_what(Some(kind))
                );
            }
            return status.into_response();
        }
    };
    match write(&h, &c, kind, &device, device_slot, body).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(CopyError::Image(error)) => {
            clipboard_image_failure("writing", &error, StatusCode::BAD_REQUEST)
        }
        Err(error) => copy_status(&error).into_response(),
    }
}
fn is_png_content_type(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("image/png"))
}
/// A request body of at most `limit` bytes: 413 once it passes that, 400
/// when it can't be read, or what ended its [`Transfer`].
async fn body_within(mut body: axum::body::Body, limit: usize) -> Result<Vec<u8>, StatusCode> {
    let expected = body.size_hint().exact().unwrap_or_default();
    if expected > limit as u64 {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mut bytes = Vec::new();
    while let Some(frame) =
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
    {
        let Ok(data) = frame.map_err(|e| transfer::answer(&e))?.into_data() else {
            continue;
        };
        if bytes.len() + data.len() > limit {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        bytes.extend_from_slice(&data);
    }
    Ok(bytes)
}
/// 413 for an image over the limit, `malformed` for one that can't be
/// converted, 500 when the clipboard itself failed. Each is logged.
fn clipboard_image_failure(doing: &str, error: &anyhow::Error, malformed: StatusCode) -> Response {
    use butterpollo_session::clipboard_image::ImageError;
    let status = match error.downcast_ref::<ImageError>() {
        Some(ImageError::TooLarge | ImageError::TooManyBytes { .. }) => {
            StatusCode::PAYLOAD_TOO_LARGE
        }
        Some(ImageError::Unsupported(_)) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        Some(ImageError::NotPng | ImageError::Malformed(_)) => malformed,
        None => StatusCode::INTERNAL_SERVER_ERROR,
    };
    tracing::warn!("Clipboard: {doing} an image failed ({status}): {error:#}");
    status.into_response()
}

/// `POST /api/v1/clipboard/blob`: uploads an out-of-band PNG or large file-offer JSON
/// for `KIND_REF = 3` clipboard sync frames.
pub(super) async fn clipboard_blob_upload(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: axum::extract::Request,
) -> Response {
    use rubylight_protocol::clipboard_sync::{MIME_FILE_OFFER, MIME_PNG};
    let mime = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        .unwrap_or(MIME_PNG)
        .to_ascii_lowercase();
    let is_offer = mime == MIME_FILE_OFFER;
    if !is_offer && mime != MIME_PNG {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let Ok(device) = clipboard_device(&h, &c, true, is_offer) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let limit = match blob_limit(&h, is_offer) {
        Ok(limit) => limit,
        Err(error) => return copy_status(&error).into_response(),
    };
    let body = request.into_body();
    let total = body.size_hint().exact().unwrap_or_default();
    if total > limit as u64 {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let body =
        Transfer::new(&h, &device, body, CopyProgress::new(total), true).while_allowed(Access {
            connection: c.clone(),
            file: is_offer,
            ticket: None,
            permit: None,
        });
    let body = match body_within(body, limit).await {
        Ok(b) => b,
        Err(status) => return status.into_response(),
    };
    let blob_ref = match store_blob(&h, &c, &device, &mime, body, limit) {
        Ok(blob_ref) => blob_ref,
        Err(error) => return copy_status(&error).into_response(),
    };
    let Some(json) = blob_ref.encode_json() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    ([(header::CONTENT_TYPE, "application/json")], json).into_response()
}

/// `GET /api/v1/clipboard/blob/{id}`: downloads a host-stored out-of-band clipboard blob.
pub(super) async fn clipboard_blob_download(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let Blob {
        device,
        mime,
        data,
        offer,
    } = match read_blob(&h, &c, &id) {
        Ok(blob) => blob,
        Err(error) => return copy_status(&error).into_response(),
    };
    let ct = axum::http::HeaderValue::from_str(&mime)
        .unwrap_or_else(|_| axum::http::HeaderValue::from_static("application/octet-stream"));
    (
        [(header::CONTENT_TYPE, ct)],
        Transfer::image(&h, &device, data).while_allowed(Access {
            connection: c,
            file: offer,
            ticket: None,
            permit: None,
        }),
    )
        .into_response()
}

/// The part of a file that a `Range` header asks for. Only bytes are counted: with another unit the
/// whole file is meant.
fn file_range(headers: &axum::http::HeaderMap) -> FileRange {
    let Some(spec) = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
    else {
        return FileRange::Whole;
    };
    let mut parts = spec.splitn(2, '-');
    let start = parts.next().and_then(|v| v.parse::<u64>().ok());
    match (start, parts.next()) {
        (Some(start), None | Some("")) => FileRange::From(start),
        (Some(start), Some(end)) => end
            .parse::<u64>()
            .map_or(FileRange::Unreadable, |end| FileRange::Between(start, end)),
        (None, _) => FileRange::Unreadable,
    }
}

/// `GET /api/v1/file-transfer/{id}/{index}`: downloads one file from a host clipboard file
/// offer (supports `Range: bytes=N-` / `Range: bytes=N-M`).
pub(super) async fn file_transfer_download(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    axum::extract::Path((id, index)): axum::extract::Path<(String, usize)>,
    headers: axum::http::HeaderMap,
) -> Response {
    use tokio::io::AsyncReadExt;
    use tokio_util::io::ReaderStream;
    let opened = match open_file(&h, &c, &id, index, file_range(&headers)).await {
        Ok(opened) => opened,
        Err(error) => return copy_status(&error).into_response(),
    };
    let file = tokio::fs::File::from_std(opened.file).take(opened.len);
    let source = Body::from_stream(ReaderStream::with_capacity(file, SLICE));
    let body =
        Transfer::new(&h, &opened.device, source, opened.progress, false).while_allowed(Access {
            connection: c,
            file: true,
            ticket: None,
            permit: Some(opened.permit),
        });
    let mut response = (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_LENGTH, opened.len.to_string()),
        ],
        body,
    )
        .into_response();
    if let Some((start, end, of)) = opened.part {
        let range = format!("bytes {start}-{end}/{of}");
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        response
            .headers_mut()
            .insert(header::CONTENT_RANGE, range.parse().expect("numeric range"));
    }
    response
}

/// `POST /api/v1/file-transfer/chunk/{ticket}`: client delivers one requested chunk for an
/// inbound client-to-host clipboard file offer.
pub(super) async fn file_transfer_chunk_upload(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    axum::extract::Path(ticket): axum::extract::Path<String>,
    request: axum::extract::Request,
) -> Response {
    use rubylight_protocol::clipboard_sync::MAX_FILE_CHUNK_BYTES;
    let Ok(device) = clipboard_device(&h, &c, true, true) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let err_hdr = request
        .headers()
        .get("x-file-transfer-error")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let result = if let Some(err_hdr) = err_hdr {
        Err(err_hdr)
    } else {
        let progress = match chunk_begins(&device, &ticket) {
            Ok(progress) => progress,
            Err(error) => return copy_status(&error).into_response(),
        };
        let body =
            Transfer::new(&h, &device, request.into_body(), progress, true).while_allowed(Access {
                connection: c.clone(),
                file: true,
                ticket: Some(ticket.clone()),
                permit: None,
            });
        match body_within(body, MAX_FILE_CHUNK_BYTES).await {
            Ok(b) => Ok(b),
            Err(status) => return status.into_response(),
        }
    };
    match chunk_ended(&h, &c, &device, &ticket, result) {
        Ok(()) => StatusCode::OK.into_response(),
        Err(error) => copy_status(&error).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_service::FILE_TRANSFER_READS;
    use crate::state::{Session, test_support::Fixture};
    use butterpollo_session::{multiclient::LAUNCH_OPTION, session::Role};

    #[tokio::test]
    async fn a_slow_clipboard_upload_rechecks_access_before_writing() {
        use tokio::io::AsyncWriteExt;
        for (kind, mime) in [("png", "image/png"), ("text", "text/plain")] {
            let f = Fixture::new();
            let stream = f.session(f.client(u32::MAX), Role::Stream);
            let (mut sender, source) = tokio::io::duplex(128);
            let request = axum::extract::Request::builder()
                .header(header::CONTENT_TYPE, mime)
                .body(Body::from_stream(tokio_util::io::ReaderStream::new(source)))
                .unwrap();
            let mut write = std::pin::pin!(clipboard_write(
                State(f.host.clone()),
                Extension(f.connection(true)),
                Query(Args::from([("type".into(), kind.into())])),
                request,
            ));
            tokio::select! {
                biased;
                _ = &mut write => panic!("the upload should still be reading"),
                _ = tokio::task::yield_now() => {}
            }
            stream.stop();
            sender.write_all(b"not an image").await.unwrap();
            drop(sender);
            assert_eq!(write.await.status(), StatusCode::FORBIDDEN, "{kind}");
        }
    }

    #[test]
    fn clipboard_client_refuses_guest_without_full_access() {
        let f = Fixture::new();
        let client = f.client((1 << 17) | (1 << 16) | (1 << 25));
        let conn = f.connection(true);
        let mut args = Args::new();
        args.insert("type".into(), "text".into());

        let _monitor = f.session(client.clone(), Role::RemoteMonitor);
        // Guest session without KBM permission (or no matching guest record): refused.
        let mut guest_launch = f.launch(client.clone(), Role::Stream);
        guest_launch
            .options
            .insert(LAUNCH_OPTION.into(), "999".into());
        let guest_session = Session::new(guest_launch, Default::default());
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(guest_session.launch.id.clone(), guest_session);
        assert!(clipboard_client(&f.host, &conn, 1 << 17, &args).is_err());

        // Owner (non-guest) active session: permitted.
        f.host.sessions.lock().unwrap().active.clear();
        let _owner = f.session(client, Role::Stream);
        assert!(clipboard_client(&f.host, &conn, 1 << 17, &args).is_ok());
    }

    /// Every clipboard route, asked by a device whose own stream would be allowed everything.
    #[tokio::test]
    async fn a_game_apart_from_the_pc_neither_reads_nor_replaces_its_clipboard() {
        use axum::body::Body;
        let f = Fixture::new();
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("file_transfer".into(), "true".into());
        let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
        launch.isolated = true;
        let session = Session::new(launch, Default::default());
        let id = session.launch.id.clone();
        let sessions = &f.host.sessions;
        sessions.lock().unwrap().active.insert(id, session);
        let h = || State(f.host.clone());
        let c = || Extension(f.connection(true));
        let request = || {
            axum::extract::Request::builder()
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from("copied on the device"))
                .unwrap()
        };
        let path = axum::extract::Path::<String>;
        for kind in ["text", "png"] {
            let args = || Query(Args::from([("type".into(), kind.into())]));
            let read = clipboard_read(h(), c(), args()).await;
            assert_eq!(read.status(), StatusCode::FORBIDDEN, "read {kind}");
            let write = clipboard_write(h(), c(), args(), request()).await;
            assert_eq!(write.status(), StatusCode::FORBIDDEN, "write {kind}");
        }
        let files = axum::extract::Path(("id".to_owned(), 0));
        for (what, answer) in [
            ("blob up", clipboard_blob_upload(h(), c(), request()).await),
            (
                "blob down",
                clipboard_blob_download(h(), c(), path("id".into())).await,
            ),
            (
                "file down",
                file_transfer_download(h(), c(), files, Default::default()).await,
            ),
            (
                "file up",
                file_transfer_chunk_upload(h(), c(), path("ticket".into()), request()).await,
            ),
        ] {
            assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{what}");
        }
    }

    #[tokio::test]
    async fn stored_clipboard_blobs_obey_the_current_switches_and_image_limit() {
        use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
        use axum::extract::Path;
        use rubylight_protocol::clipboard_sync::{MIME_FILE_OFFER, MIME_PNG};
        let f = Fixture::new();
        let host = &f.host;
        let mut device = f.client(u32::MAX);
        device.uuid = "settings".into(); // The store is shared with other tests.
        f.host.paired.write().unwrap().clients[0].uuid = device.uuid.clone();
        let id = device.uuid.clone();
        let _stream = f.session(device, Role::Stream);
        let get = |id: &String| {
            clipboard_blob_download(
                State(host.clone()),
                Extension(f.connection(true)),
                Path(id.clone()),
            )
        };
        let set = |key: &str, value: &str| {
            host.config
                .write()
                .unwrap()
                .values
                .insert(key.into(), value.into());
        };
        let png = store
            .insert_blob(&id, MIME_PNG, vec![1; 2 << 20], 2 << 20)
            .unwrap();
        let files = store
            .insert_blob(&id, MIME_FILE_OFFER, vec![1; 10], 100)
            .unwrap();
        set("clipboard_image", "false");
        assert_eq!(get(&png.id).await.status(), StatusCode::FORBIDDEN);
        set("clipboard_image", "true");
        set("clipboard_image_max_mb", "1");
        assert_eq!(get(&png.id).await.status(), StatusCode::PAYLOAD_TOO_LARGE);
        set("clipboard_image_max_mb", "2");
        let png_body = get(&png.id).await;
        assert_eq!(png_body.status(), StatusCode::OK);
        set("clipboard_image", "false");
        assert!(
            axum::body::to_bytes(png_body.into_body(), 2 << 20)
                .await
                .is_err()
        );
        set("file_transfer", "false");
        assert_eq!(get(&files.id).await.status(), StatusCode::FORBIDDEN);
        set("file_transfer", "true");
        let offer = get(&files.id).await;
        assert_eq!(offer.status(), StatusCode::OK);
        assert!(axum::body::to_bytes(offer.into_body(), 100).await.is_ok());
        store.release_device(&id);
    }

    /// The device sent a first piece and is silent since: only the check can end the upload.
    #[tokio::test]
    async fn every_clipboard_upload_ends_soon_after_the_device_may_not_send_any_more() {
        use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
        use axum::extract::Path;
        use tokio::io::AsyncWriteExt;
        for route in ["image", "blob", "file"] {
            for ends in ["stream", "setting", "copy"] {
                if (route, ends) == ("image", "copy") || (route, ends) == ("blob", "copy") {
                    continue; // The device cancels those itself.
                }
                let f = Fixture::new();
                let set = |key: &str, value: &str| {
                    let mut config = f.host.config.write().unwrap();
                    config.values.insert(key.into(), value.into());
                };
                set("file_transfer", "true");
                let mut device = f.client(u32::MAX);
                device.uuid = format!("{route} {ends}");
                f.host.paired.write().unwrap().clients[0].uuid = device.uuid.clone();
                let id = device.uuid.clone();
                let stream = f.session(device, Role::Stream);
                let (ticket, _rx) = store.register_chunk_ticket(&id, 64, CopyProgress::new(64));
                let (mut sender, source) = tokio::io::duplex(128);
                sender.write_all(b"a first piece").await.unwrap();
                let request = axum::extract::Request::builder()
                    .header(header::CONTENT_TYPE, "image/png")
                    .body(Body::from_stream(tokio_util::io::ReaderStream::new(source)))
                    .unwrap();
                let (h, c) = (State(f.host.clone()), Extension(f.connection(true)));
                let upload = async {
                    match route {
                        "image" => {
                            let args = Args::from([("type".into(), "png".into())]);
                            clipboard_write(h, c, Query(args), request).await
                        }
                        "blob" => clipboard_blob_upload(h, c, request).await,
                        _ => file_transfer_chunk_upload(h, c, Path(ticket.clone()), request).await,
                    }
                };
                let end = async {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    match ends {
                        "stream" => stream.stop(),
                        "copy" => store.cancel_device_tickets(&id),
                        _ if route == "file" => set("file_transfer", "false"),
                        _ => set("clipboard_image", "false"),
                    }
                    Instant::now()
                };
                let both = async { tokio::join!(upload, end) };
                let (answer, ended) = tokio::time::timeout(Duration::from_secs(5), both)
                    .await
                    .unwrap_or_else(|_| panic!("{id}: still receiving"));
                let wanted = if ends == "copy" {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::FORBIDDEN
                };
                assert_eq!(answer.status(), wanted, "{id}");
                assert!(ended.elapsed() < Duration::from_millis(500), "{id}");
                assert_eq!(store.blob_count(&id), 0, "{id}");
                store.release_device(&id);
            }
        }
    }

    #[tokio::test]
    async fn clipboard_pacing_never_counts_as_a_stalled_file_upload() {
        use crate::stream::clipboard_blobs::{CLIPBOARD_BLOBS as store, ChunkWait};
        use axum::extract::Path;
        let f = Fixture::new();
        let mut device = f.client(u32::MAX);
        device.uuid = "pacing".into(); // The store is shared with other tests.
        f.host.paired.write().unwrap().clients[0].uuid = device.uuid.clone();
        let id = device.uuid.clone();
        let _stream = f.session(device, Role::Stream);
        for (key, value) in [
            ("file_transfer", "true"),
            ("file_transfer_stream_mbps", "1"),
        ] {
            let mut config = f.host.config.write().unwrap();
            config.values.insert(key.into(), value.into());
        }
        let burst = crate::file_transfers::PACE_BURST;
        let _ = f.host.file_transfers.pace(&f.host, burst);
        const SIZE: usize = 4 * SLICE;
        let progress = CopyProgress::new(SIZE as u64);
        let (ticket, rx) = store.register_chunk_ticket(&id, SIZE, progress.clone());
        // Every slice waits half a second here, longer than a device may be silent.
        let wait = ChunkWait {
            start: Duration::from_millis(400),
            stall: Duration::from_millis(200),
        };
        let started = Instant::now();
        let received = tokio::task::spawn_blocking(move || wait.receive(&rx, &progress, || false));
        let request = axum::extract::Request::new(Body::from(vec![5; SIZE]));
        let c = Extension(f.connection(true));
        let answer =
            file_transfer_chunk_upload(State(f.host.clone()), c, Path(ticket), request).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(received.await.unwrap().unwrap(), vec![5; SIZE]);
        assert!(started.elapsed() > Duration::from_secs(1));
    }

    /// A file the PC offers, asked for in parts: which are sent, and how the others are refused.
    #[tokio::test]
    async fn a_file_part_outside_the_file_or_too_long_is_refused() {
        use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
        use axum::{body::to_bytes, extract::Path};
        let f = Fixture::new();
        let mut device = f.client(u32::MAX);
        device.uuid = "parts".into(); // The store is shared with other tests.
        f.host.paired.write().unwrap().clients[0].uuid = device.uuid.clone();
        let id = device.uuid.clone();
        let _stream = f.session(device, Role::Stream);
        let set = |key: &str, value: &str| {
            let mut config = f.host.config.write().unwrap();
            config.values.insert(key.into(), value.into());
        };
        set("file_transfer", "true");
        let at = |name: &str| f.host.directory.join(name);
        std::fs::write(at("ten.bin"), b"0123456789").unwrap();
        std::fs::write(at("empty.bin"), b"").unwrap();
        const LONG: u64 = (64 << 20) + 1;
        std::fs::File::create(at("long.bin"))
            .unwrap()
            .set_len(LONG)
            .unwrap();
        let files = [at("ten.bin"), at("empty.bin"), at("long.bin")];
        let offer = store.register_host_offer(&id, &files).unwrap();
        let get = |index: usize, range: Option<&str>| {
            let mut headers = axum::http::HeaderMap::new();
            if let Some(range) = range {
                headers.insert(header::RANGE, range.parse().unwrap());
            }
            let path = Path((offer.id.clone(), index));
            let c = Extension(f.connection(true));
            file_transfer_download(State(f.host.clone()), c, path, headers)
        };
        for (index, range, part, sent) in [
            (0, None, None, "0123456789"),
            (0, Some("items=1-2"), None, "0123456789"),
            (0, Some("bytes=0-3"), Some("bytes 0-3/10"), "0123"),
            (0, Some("bytes=3-"), Some("bytes 3-9/10"), "3456789"),
            (0, Some("bytes=3"), Some("bytes 3-9/10"), "3456789"),
            (0, Some("bytes=8-99"), Some("bytes 8-9/10"), "89"),
            (1, None, None, ""),
            (
                2,
                Some("bytes=67108864-"),
                Some("bytes 67108864-67108864/67108865"),
                "\0",
            ),
        ] {
            let answer = get(index, range).await;
            let status = if part.is_some() { 206 } else { 200 };
            assert_eq!(answer.status(), status, "{index} {range:?}");
            let headers = answer.headers();
            assert_eq!(headers[header::CONTENT_LENGTH], sent.len().to_string());
            assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
            let said = headers.get(header::CONTENT_RANGE);
            assert_eq!(said.map(|v| v.to_str().unwrap()), part, "{range:?}");
            let body = to_bytes(answer.into_body(), 100).await.unwrap();
            assert_eq!(body, sent.as_bytes(), "{index} {range:?}");
        }
        for (index, range, status) in [
            (0, Some("bytes=10-"), 416),
            (0, Some("bytes=5-4"), 416),
            (0, Some("bytes=-5"), 416),
            (0, Some("bytes=a-"), 416),
            (0, Some("bytes=0-b"), 416),
            (1, Some("bytes=0-"), 416),
            (1, Some("bytes=0-0"), 416),
            (2, None, 413),
            (2, Some("bytes=0-"), 413),
            (3, None, 404),
            (3, Some("bytes=a-"), 404),
        ] {
            let answer = get(index, range).await;
            assert_eq!(answer.status(), status, "{index} {range:?}");
        }
        // A file that went is not found, whatever part was asked for.
        std::fs::remove_file(at("ten.bin")).unwrap();
        assert_eq!(get(0, Some("bytes=a-")).await.status(), 404);

        // Four reads at a time: the fifth waits for one to end, and is not refused.
        let held = FILE_TRANSFER_READS.acquire_many(4).await.unwrap();
        let mut fifth = std::pin::pin!(get(1, None));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut fifth)
                .await
                .is_err()
        );
        drop(held);
        let answer = tokio::time::timeout(Duration::from_secs(5), fifth).await;
        assert_eq!(answer.expect("still waiting").status(), 200);
        store.release_device(&id);
    }

    /// The device can't read a file it offered, and says so instead of sending a part.
    #[tokio::test]
    async fn a_device_that_cannot_send_a_part_ends_the_paste_with_its_reason() {
        use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
        use axum::extract::Path;
        let f = Fixture::new();
        let mut device = f.client(u32::MAX);
        device.uuid = "reason".into(); // The store is shared with other tests.
        f.host.paired.write().unwrap().clients[0].uuid = device.uuid.clone();
        let id = device.uuid.clone();
        let _stream = f.session(device, Role::Stream);
        {
            let mut config = f.host.config.write().unwrap();
            config.values.insert("file_transfer".into(), "true".into());
        }
        let send = |ticket: &str| {
            let request = axum::extract::Request::builder()
                .header("x-file-transfer-error", "the file is gone")
                .body(Body::from("not a part"))
                .unwrap();
            let c = Extension(f.connection(true));
            file_transfer_chunk_upload(State(f.host.clone()), c, Path(ticket.into()), request)
        };
        let (ticket, rx) = store.register_chunk_ticket(&id, 64, CopyProgress::new(64));
        assert_eq!(send(&ticket).await.status(), StatusCode::OK);
        assert_eq!(rx.try_recv().unwrap(), Err("the file is gone".to_owned()));
        assert_eq!(send(&ticket).await.status(), StatusCode::NOT_FOUND);
        let (theirs, _rx) = store.register_chunk_ticket("somebody", 64, CopyProgress::new(64));
        assert_eq!(send(&theirs).await.status(), StatusCode::FORBIDDEN);
        store.release_device("somebody");
        store.release_device(&id);
    }

    #[tokio::test]
    async fn clipboard_pacing_shares_one_budget_across_all_four_routes() {
        use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
        use axum::{
            body::{Body, to_bytes},
            extract::Path,
        };
        use rubylight_protocol::clipboard_sync::BlobRef;
        let f = Fixture::new();
        let host = &f.host;
        let mut device = f.client(u32::MAX);
        device.uuid = "budget".into(); // The store is shared with other tests.
        f.host.paired.write().unwrap().clients[0].uuid = device.uuid.clone();
        let id = device.uuid.clone();
        let _stream = f.session(device, Role::Stream);
        let h = || State(host.clone());
        let c = || Extension(f.connection(true));
        let set = |key: &str, value: &str| {
            host.config
                .write()
                .unwrap()
                .values
                .insert(key.into(), value.into());
        };
        set("file_transfer_stream_mbps", "4");
        set("file_transfer", "false");
        const SIZE: usize = 256 * 1024;
        let data = vec![47; SIZE];
        let request = || {
            axum::extract::Request::builder()
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::CONTENT_LENGTH, SIZE)
                .body(Body::from(data.clone()))
                .unwrap()
        };
        let path = host.directory.join("offer.bin");
        std::fs::write(&path, [vec![13; 10], data.clone()].concat()).unwrap();
        let offer = store.register_host_offer(&id, &[path]).unwrap();
        // Another transfer already spent the burst allowance.
        let _ = host
            .file_transfers
            .pace(host, crate::file_transfers::PACE_BURST);
        let mut times = Vec::new();
        let start = Instant::now();
        let response = clipboard_blob_upload(h(), c(), request()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let blob =
            BlobRef::decode_json(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        times.push(start.elapsed());
        let start = Instant::now();
        let response = clipboard_blob_download(h(), c(), Path(blob.id)).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(to_bytes(response.into_body(), SIZE).await.unwrap(), data);
        times.push(start.elapsed());

        set("file_transfer", "true");
        let (ticket, rx) = store.register_chunk_ticket(&id, SIZE, CopyProgress::new(SIZE as u64));
        let start = Instant::now();
        let response = file_transfer_chunk_upload(h(), c(), Path(ticket), request()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(rx.try_recv().unwrap().unwrap(), data);
        times.push(start.elapsed());

        let start = Instant::now();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(header::RANGE, "bytes=10-".parse().unwrap());
        let response = file_transfer_download(h(), c(), Path((offer.id, 0)), headers).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CONTENT_RANGE],
            "bytes 10-262153/262154"
        );
        assert_eq!(to_bytes(response.into_body(), SIZE).await.unwrap(), data);
        times.push(start.elapsed());
        store.release_device(&id);
        eprintln!("256 KiB at 4 Mbps, image up / down, file up / down: {times:?}");
        assert!(
            times.iter().all(|d| *d >= Duration::from_millis(380)),
            "{times:?}"
        );
    }
}
