//! `/actions/clipboard`: reading and writing the PC's clipboard, text and images, within their limits.

use super::*;
use axum::body::HttpBody;
use butterpollo_stream::{
    clipboard_service::{
        ClipboardType, CopyError, IMAGE_TURNS, UNPAIRED_REFUSALS, clipboard_access,
        clipboard_limit, clipboard_what, read_image, read_text, transfer::Access, write,
    },
    paired_https::clipboard::{Transfer, body_within, copy_status},
    stream::clipboard_blobs::CopyProgress,
};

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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use butterpollo_session::session::Role;
    use butterpollo_stream::state::{Session, test_support::Fixture};
    use tower::ServiceExt;

    async fn ask(f: &Fixture, request: axum::extract::Request) -> Response {
        router(f.host.clone(), true)
            .layer(Extension(f.connection(true)))
            .oneshot(request)
            .await
            .unwrap()
    }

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
        guest_launch.options.guest = Some(999);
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
        for (method, path) in [
            ("GET", "/actions/clipboard?type=text"),
            ("POST", "/actions/clipboard?type=text"),
            ("GET", "/actions/clipboard?type=png"),
            ("POST", "/actions/clipboard?type=png"),
            ("POST", "/api/v1/clipboard/blob"),
            ("GET", "/api/v1/clipboard/blob/id"),
            ("GET", "/api/v1/file-transfer/id/0"),
            ("POST", "/api/v1/file-transfer/chunk/ticket"),
        ] {
            let request = axum::extract::Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "image/png")
                .body(Body::from("copied on the device"))
                .unwrap();
            let answer = ask(&f, request).await;
            assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{method} {path}");
        }
    }

    /// The device sent a first piece and is silent since: only the check can end the upload.
    #[tokio::test]
    async fn every_clipboard_upload_ends_soon_after_the_device_may_not_send_any_more() {
        use butterpollo_stream::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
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
                let path = match route {
                    "image" => "/actions/clipboard?type=png".to_owned(),
                    "blob" => "/api/v1/clipboard/blob".to_owned(),
                    _ => format!("/api/v1/file-transfer/chunk/{ticket}"),
                };
                let request = axum::extract::Request::post(path)
                    .header(header::CONTENT_TYPE, "image/png")
                    .body(Body::from_stream(tokio_util::io::ReaderStream::new(source)))
                    .unwrap();
                let upload = ask(&f, request);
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

    /// Issue #614 point 5: Mac's `/actions/clipboard?type=png` route round-trips PNG images and
    /// enforces clipboard read/write permission bits and the `clipboard_image` setting.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_mac_clipboard_image_route_round_trips_png_and_enforces_permissions() {
        let image = butterpollo_session::clipboard_image::Image {
            width: 1,
            height: 1,
            rgba: vec![12, 34, 56, 255],
        };
        let png = butterpollo_session::clipboard_image::encode_png(&image).unwrap();

        let f = Fixture::new();
        let view = 1 << 25;
        let write_bit = 1 << 16;
        let read_bit = 1 << 17;
        let client = f.client(view | write_bit | read_bit);
        let _stream = f.session(client, Role::Stream);

        let post = axum::extract::Request::post("/actions/clipboard?type=png")
            .header(header::CONTENT_TYPE, "image/png")
            .header(header::CONTENT_LENGTH, png.len().to_string())
            .body(Body::from(png.clone()))
            .unwrap();
        assert_eq!(ask(&f, post).await.status(), StatusCode::OK);

        let get = axum::extract::Request::get("/actions/clipboard?type=png")
            .body(Body::empty())
            .unwrap();
        let reply = ask(&f, get).await;
        assert_eq!(reply.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(reply.into_body(), 64 * 1024)
            .await
            .unwrap();
        let decoded = butterpollo_session::clipboard_image::decode_png(&bytes).unwrap();
        assert_eq!(decoded.rgba, image.rgba);

        // Missing WRITE bit refuses POST; missing READ bit refuses GET.
        f.host.paired.write().unwrap().clients[0].perm = view | read_bit;
        let post_no_write = axum::extract::Request::post("/actions/clipboard?type=png")
            .header(header::CONTENT_TYPE, "image/png")
            .body(Body::from(png.clone()))
            .unwrap();
        assert_eq!(ask(&f, post_no_write).await.status(), StatusCode::FORBIDDEN);

        f.host.paired.write().unwrap().clients[0].perm = view | write_bit;
        let get_no_read = axum::extract::Request::get("/actions/clipboard?type=png")
            .body(Body::empty())
            .unwrap();
        assert_eq!(ask(&f, get_no_read).await.status(), StatusCode::FORBIDDEN);

        // Turning off `clipboard_image` refuses both even with full permissions.
        f.host.paired.write().unwrap().clients[0].perm = u32::MAX;
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("clipboard_image".into(), "false".into());
        let get_off = axum::extract::Request::get("/actions/clipboard?type=png")
            .body(Body::empty())
            .unwrap();
        assert_eq!(ask(&f, get_off).await.status(), StatusCode::FORBIDDEN);
    }
}
