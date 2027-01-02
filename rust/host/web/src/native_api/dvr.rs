//! Stream DVR (`stream.dvr`, `stream.dvr.download`, `docs/native-api.md`, "Stream DVR"): the
//! replay buffer's state, saving a clip, recording, listing saved clips, streaming a clip's
//! MP4 content with RFC-9110 byte ranges, and deleting clips. Saving and recording need Launch
//! and the device whose stream has the buffer; listing and downloading need View or Launch, and
//! are refused to a device paired from an invite; deleting a clip needs Host control. A refusal
//! is 409 `dvr_refused` with the reason in plain English.
use super::{
    Failure, Reply, caller, json, read_body, require, require_host_control, require_view_or_launch,
};
use axum::{
    Extension,
    extract::{Path, RawQuery, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
};
use butterpollo_session::{native::LAUNCH, state::Client};
use butterpollo_stream::{dvr_store, state::Shared, stream::dvr, tls::Connection};
use rubylight_native_api::{
    dvr::{ClipRequest, ClipSaved, RecordAction, RecordRequest, RecordResult},
    error::ErrorCode,
};
use rubylight_protocol::stream_dvr::Reason;
use std::sync::PoisonError;

/// The 409 for `reason`, pointing at the setting or a retry where one helps.
pub fn refused(reason: Reason) -> Failure {
    let failure = Failure::new(ErrorCode::DvrRefused, dvr::reason_text(reason));
    match reason {
        Reason::Disabled => failure.for_setting("dvr_enabled"),
        Reason::Busy | Reason::NoKeyframeYet => failure.retry_after(1000),
        _ => failure,
    }
}

async fn blocking<T: Send + 'static>(
    what: &'static str,
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(run)
        .await
        .map_err(|error| Failure::internal(what, error))
}

/// Launch, and the exact stream session of the device that has (or would get) the replay buffer.
fn may_save(h: &Shared, client: &Client) -> Result<dvr::OwnerSession, Failure> {
    require(client, LAUNCH, "Launch apps")?;
    dvr::owner_session(h, &client.uuid).ok_or_else(|| refused(Reason::PermissionDenied))
}

/// Who may see the saved clips: View or Launch. A friend paired from an invite has View to join
/// the game being played, which gives nothing of what was recorded before.
fn may_see_clips(h: &Shared, client: &Client) -> Result<(), Failure> {
    require_view_or_launch(client)?;
    if super::guest(h, client) {
        return Err(Failure::new(
            ErrorCode::Forbidden,
            "Guests can't see the clips saved on this PC.",
        ));
    }
    Ok(())
}

fn json_body<T: serde::de::DeserializeOwned + Default>(bytes: &[u8]) -> Result<T, Failure> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(bytes).map_err(|error| {
        Failure::new(
            ErrorCode::InvalidRequest,
            format!("The body is not a valid request: {error}."),
        )
    })
}

/// `GET /dvr`.
pub async fn status(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    require_view_or_launch(&client)?;
    let status = blocking("read the replay buffer's state", move || dvr::status(&h)).await?;
    Ok(json(StatusCode::OK, &status))
}

/// `POST /dvr/clip`: blocks until the clip is written.
pub async fn clip(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    let owner = may_save(&h, &client)?;
    let body: ClipRequest = json_body(&read_body(request).await?)?;
    let saved = blocking("save the clip", move || -> Result<_, Failure> {
        // Re-verify live pairing, Launch permission, and the exact authorized
        // stream session after the body arrives so mid-body revocation or a
        // stream ownership handoff cannot save a clip on another stream.
        let client = caller(&h, &c)?;
        let current = may_save(&h, &client)?;
        if current != owner {
            return Err(refused(Reason::PermissionDenied));
        }
        dvr::save_clip_for(&h, &owner, body.duration_secs).map_err(refused)
    })
    .await??;
    Ok(json(StatusCode::OK, &ClipSaved { clip: saved }))
}

/// `POST /dvr/record`: a stop blocks until the recording is finished.
pub async fn record(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    let owner = may_save(&h, &client)?;
    let bytes = read_body(request).await?;
    let body: RecordRequest = serde_json::from_slice(&bytes).map_err(|error| {
        Failure::new(
            ErrorCode::InvalidRequest,
            format!("Send {{\"action\": \"start\"}} or {{\"action\": \"stop\"}}: {error}."),
        )
    })?;
    let result = blocking("change the recording", move || -> Result<_, Failure> {
        // Re-verify live pairing, Launch permission, and the exact authorized
        // stream session after the body arrives so mid-body revocation or a
        // stream ownership handoff cannot start or stop recording on another stream.
        let client = caller(&h, &c)?;
        let current = may_save(&h, &client)?;
        if current != owner {
            return Err(refused(Reason::PermissionDenied));
        }
        dvr::record_for(&h, &owner, body.action == RecordAction::Start)
            .map(|clip| RecordResult {
                status: dvr::status(&h),
                clip,
            })
            .map_err(refused)
    })
    .await??;
    Ok(json(StatusCode::OK, &result))
}

/// `GET /dvr/clips?limit=&cursor=`.
pub async fn clips(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    RawQuery(query): RawQuery,
) -> Reply {
    may_see_clips(&h, &caller(&h, &c)?)?;
    let (mut limit, mut cursor) = (None, None);
    for (key, value) in url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes())
    {
        match key.as_ref() {
            "limit" => {
                limit = Some(value.parse::<usize>().map_err(|_| {
                    Failure::new(ErrorCode::InvalidRequest, "limit is not a number.")
                })?);
            }
            "cursor" if !value.is_empty() => cursor = Some(value.into_owned()),
            _ => {}
        }
    }
    let list = blocking("list the clips", move || {
        let dir = dvr::effective_clips_dir(&h);
        let config = h
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        dvr_store::page(
            dvr_store::list(&dir),
            limit,
            cursor.as_deref(),
            dvr_store::quota_bytes(&config),
        )
    })
    .await?;
    Ok(json(StatusCode::OK, &list))
}

/// `DELETE /dvr/clips/{id}`.
pub async fn delete(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    Path(id): Path<String>,
) -> Reply {
    let client = caller(&h, &c)?;
    require_host_control(&client)?;
    let deleted = blocking("delete the clip", move || {
        let dir = dvr::effective_clips_dir(&h);
        h.dvr.delete(&dir, &id)
    })
    .await?
    .map_err(|error| Failure::internal("delete the clip", error))?;
    if deleted {
        Ok((
            StatusCode::NO_CONTENT,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response())
    } else {
        Err(Failure::new(ErrorCode::NotFound, "There is no such clip on this host.").into())
    }
}

/// Keep the console's range and response headers, but check a paired caller
/// before handing each complete chunk to the network.
struct ClipBody {
    body: axum::body::Body,
    permit: super::files::Recheck,
    _slot: super::files::DownloadSlot,
}

impl hyper::body::Body for ClipBody {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        let frame = std::task::ready!(std::pin::Pin::new(&mut self.body).poll_frame(cx));
        if matches!(frame, Some(Ok(_))) && self.permit.check().is_err() {
            return std::task::Poll::Ready(Some(Err(axum::Error::new(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            )))));
        }
        std::task::Poll::Ready(frame)
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
}

/// `GET /dvr/clips/{id}/content`: streams a saved MP4 clip with RFC-9110 byte-range support.
pub async fn content(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Reply {
    let client = caller(&h, &c)?;
    may_see_clips(&h, &client)?;
    let slot =
        super::files::begin_download(&h, butterpollo_session::state::device_uuid(&client.uuid))?;
    if !butterpollo_media_policy::dvr::quota::valid_clip_id(&id) {
        return Err(Failure::new(ErrorCode::InvalidName, "The clip id is not valid.").into());
    }
    let dir = dvr::effective_clips_dir(&h);
    if dvr_store::refused(&dir) {
        return Err(
            Failure::new(ErrorCode::NotFound, "There is no such clip on this host.").into(),
        );
    }
    let path = dvr_store::video_path(&dir, &id);
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                Failure::new(ErrorCode::NotFound, "There is no such clip on this host.").into(),
            );
        }
        Err(error) => return Err(Failure::internal("open the clip", error).into()),
    };
    let meta = file
        .metadata()
        .await
        .map_err(|error| Failure::internal("read the clip's size", error))?;
    if !meta.is_file() {
        return Err(
            Failure::new(ErrorCode::NotFound, "There is no such clip on this host.").into(),
        );
    }
    let response =
        crate::web::dvr::stream_clip_file(file, meta.len(), &id, &headers, true, "attachment")
            .await
            .map_err(|error| Failure::internal("stream the clip", error))?;
    let mut permit = super::files::Recheck::with(move || {
        let client = caller(&h, &c)?;
        may_see_clips(&h, &client)?;
        Ok(client.access_end())
    });
    permit.force_check()?;
    // Keep the reservation until completion, error or cancellation.
    Ok(response.map(|body| {
        axum::body::Body::new(ClipBody {
            body,
            permit,
            _slot: slot,
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use butterpollo_session::session::Role;
    use butterpollo_stream::state::test_support::Fixture;
    use rubylight_native_api::dvr::{ClipKind, ClipList, ClipSummary};
    use tokio::io::AsyncWriteExt;
    use tokio_util::io::ReaderStream;

    fn write_test_clip(dir: &std::path::Path, id: &str, payload: &[u8]) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dvr_store::video_path(dir, id), payload).unwrap();
        let summary = ClipSummary {
            id: id.to_owned(),
            app_title: "TestGame".into(),
            created_unix_ms: 1_700_000_000_000,
            duration_ms: 10_000,
            width: 1920,
            height: 1080,
            fps: 60.0,
            codec: "h264".into(),
            hdr: false,
            container: "mp4".into(),
            size_bytes: payload.len() as u64,
            kind: ClipKind::Replay,
            recovered: false,
        };
        dvr_store::write_sidecar(dir, &summary).unwrap();
    }

    #[tokio::test]
    async fn access_ends_interrupts_open_clip_downloads_including_byte_ranges() {
        use butterpollo_session::state::access;
        use hyper::body::Body as _;
        for range in [false, true] {
            let f = Fixture::new();
            f.client(u32::MAX);
            let dir = f.host.directory.join("clips");
            f.host
                .config
                .write()
                .unwrap()
                .values
                .insert("dvr_directory".into(), dir.display().to_string());
            let id = "20261220-110000-replay-aaaa";
            write_test_clip(&dir, id, &vec![7; 128 * 1024]);
            let mut headers = HeaderMap::new();
            if range {
                headers.insert(header::RANGE, "bytes=1-".parse().unwrap());
            }
            let response = content(
                State(f.host.clone()),
                Extension(f.connection(true)),
                Path(id.into()),
                headers,
            )
            .await
            .unwrap();
            assert_eq!(
                response.status(),
                if range {
                    StatusCode::PARTIAL_CONTENT
                } else {
                    StatusCode::OK
                }
            );
            let mut body = response.into_body();
            let first =
                std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await;
            assert!(first.unwrap().is_ok());
            f.host.paired.write().unwrap().clients[0]
                .extra
                .insert(access::WINDOW.into(), serde_json::Value::Null);
            tokio::time::sleep(super::super::files::PACE_CHECK).await;
            assert!(to_bytes(body, 256 * 1024).await.is_err());
        }
    }

    #[tokio::test]
    async fn listing_download_and_delete_follow_effective_dir_after_mid_stream_folder_change() {
        let f = Fixture::new();
        let h = &f.host;
        let client = f.client(u32::MAX);
        h.paired.write().unwrap().clients[0]
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        let conn = f.connection(true);
        let session = f.session(client, Role::Stream);

        let root =
            std::env::temp_dir().join(format!("rubylight-native-dvr-{}", uuid::Uuid::new_v4()));
        let armed_dir = root.join("armed");
        let configured_dir = root.join("reconfigured");
        std::fs::create_dir_all(&armed_dir).unwrap();
        std::fs::create_dir_all(&configured_dir).unwrap();

        let armed_id = "20261220-110000-replay-aaaa";
        let configured_id = "20261220-110001-replay-bbbb";
        write_test_clip(&armed_dir, armed_id, b"armed-mp4-bytes");
        write_test_clip(&configured_dir, configured_id, b"configured-mp4-bytes");

        {
            let mut config = h.config.write().unwrap();
            config.values.insert("dvr_enabled".into(), "true".into());
            config
                .values
                .insert("dvr_directory".into(), armed_dir.display().to_string());
        }
        dvr::arm_owner(h);
        assert!(
            h.dvr.active().is_some(),
            "DVR must arm on the eligible owner stream"
        );

        // Change the configured clips folder mid-stream while DVR remains armed on `armed_dir`.
        {
            let mut config = h.config.write().unwrap();
            config
                .values
                .insert("dvr_directory".into(), configured_dir.display().to_string());
        }
        assert_eq!(dvr::effective_clips_dir(h), armed_dir);

        // 1) Listing returns the armed folder's clip, not the newly configured folder's clip.
        let list_resp = clips(State(h.clone()), Extension(conn.clone()), RawQuery(None))
            .await
            .expect("list clips succeeds");
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_bytes = to_bytes(list_resp.into_body(), 1024 * 1024).await.unwrap();
        let list: ClipList = serde_json::from_slice(&list_bytes).unwrap();
        assert_eq!(list.clips.len(), 1);
        assert_eq!(list.clips[0].id, armed_id);

        // 2) Downloading the listed clip reads from the same effective armed folder.
        let download_resp = content(
            State(h.clone()),
            Extension(conn.clone()),
            Path(armed_id.to_owned()),
            HeaderMap::new(),
        )
        .await
        .expect("download listed clip succeeds");
        assert_eq!(download_resp.status(), StatusCode::OK);
        let payload = to_bytes(download_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(payload.as_ref(), b"armed-mp4-bytes");

        // 3) Deleting the listed clip removes it from `armed_dir` without touching `configured_dir`.
        let del_resp = delete(
            State(h.clone()),
            Extension(conn.clone()),
            Path(armed_id.to_owned()),
        )
        .await
        .expect("delete listed clip succeeds");
        assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);

        let after_resp = clips(State(h.clone()), Extension(conn), RawQuery(None))
            .await
            .expect("re-list after delete succeeds");
        let after_bytes = to_bytes(after_resp.into_body(), 1024 * 1024).await.unwrap();
        let after: ClipList = serde_json::from_slice(&after_bytes).unwrap();
        assert!(after.clips.is_empty());
        assert!(
            dvr_store::video_path(&configured_dir, configured_id).exists(),
            "unrelated clip in newly configured directory must stay untouched"
        );

        session.dvr.disarm();
        session.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn a_friend_from_an_invite_sees_no_saved_clips() {
        let f = Fixture::new();
        let h = &f.host;
        f.client(butterpollo_session::native::LIST | butterpollo_session::native::VIEW);
        let conn = f.connection(true);
        let root = std::env::temp_dir().join(format!(
            "rubylight-native-dvr-guest-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        h.config
            .write()
            .unwrap()
            .values
            .insert("dvr_directory".into(), root.display().to_string());
        let id = "20261220-120000-replay-cccc";
        write_test_clip(&root, id, b"last-weeks-game");
        let list = || clips(State(h.clone()), Extension(conn.clone()), RawQuery(None));
        let download = || {
            content(
                State(h.clone()),
                Extension(conn.clone()),
                Path(id.to_owned()),
                HeaderMap::new(),
            )
        };

        // A device the owner paired with the same permissions sees them.
        assert_eq!(list().await.unwrap().status(), StatusCode::OK);
        assert_eq!(download().await.unwrap().status(), StatusCode::OK);

        let guest = f.guest_stream(h.paired.read().unwrap().clients[0].clone());
        for refused in [list().await, download().await] {
            assert_eq!(refused.unwrap_err().0.code, ErrorCode::Forbidden);
        }
        guest.stop();
        h.paired.write().unwrap().clients[0].extra.insert(
            butterpollo_session::invites::MARKER.into(),
            serde_json::json!({"until": u64::MAX, "permission": "view"}),
        );
        for refused in [list().await, download().await] {
            assert_eq!(refused.unwrap_err().0.code, ErrorCode::Forbidden);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn clip_and_record_recheck_live_permissions_after_body_arrives() {
        for (is_record, uri, first_chunk, second_chunk) in [
            (
                false,
                "/api/native/v1/dvr/clip",
                &b"{\"duration_secs\":"[..],
                &b"10}"[..],
            ),
            (
                true,
                "/api/native/v1/dvr/record",
                &b"{\"action\":"[..],
                &b"\"start\"}"[..],
            ),
        ] {
            let f = Fixture::new();
            let h = &f.host;
            let client = f.client(butterpollo_session::native::VIEW | LAUNCH);
            let conn = f.connection(true);
            let session = f.session(client, Role::Stream);
            let root = std::env::temp_dir().join(format!(
                "rubylight-native-dvr-perm-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&root).unwrap();
            {
                let mut config = h.config.write().unwrap();
                config.values.insert("dvr_enabled".into(), "true".into());
                config
                    .values
                    .insert("dvr_directory".into(), root.display().to_string());
            }
            dvr::arm_owner(h);

            let (reader, mut writer) = tokio::io::duplex(256);
            let req = Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from_stream(ReaderStream::new(reader)))
                .unwrap();
            let h_task = h.clone();
            let conn_task = conn.clone();
            let task = tokio::spawn(async move {
                if is_record {
                    record(State(h_task), Extension(conn_task), req).await
                } else {
                    clip(State(h_task), Extension(conn_task), req).await
                }
            });
            writer.write_all(first_chunk).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            h.paired.write().unwrap().clients[0].perm = butterpollo_session::native::VIEW;
            writer.write_all(second_chunk).await.unwrap();
            drop(writer);

            let err = task.await.unwrap().unwrap_err();
            assert_eq!(err.0.code, ErrorCode::PermissionRequired);

            session.dvr.disarm();
            session.stop();
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[tokio::test]
    async fn clip_and_record_reject_mid_body_stream_ownership_change() {
        for (is_record, uri, first_chunk, second_chunk) in [
            (
                false,
                "/api/native/v1/dvr/clip",
                &b"{\"duration_secs\":"[..],
                &b"10}"[..],
            ),
            (
                true,
                "/api/native/v1/dvr/record",
                &b"{\"action\":"[..],
                &b"\"start\"}"[..],
            ),
        ] {
            for same_device_replacement in [false, true] {
                let f = Fixture::new();
                let h = &f.host;
                let client_a = f.client(butterpollo_session::native::VIEW | LAUNCH);
                let conn = f.connection(true);
                let session_a = f.session(client_a.clone(), Role::Stream);
                let root = std::env::temp_dir().join(format!(
                    "rubylight-native-dvr-owner-{}",
                    uuid::Uuid::new_v4()
                ));
                std::fs::create_dir_all(&root).unwrap();
                {
                    let mut config = h.config.write().unwrap();
                    config.values.insert("dvr_enabled".into(), "true".into());
                    config
                        .values
                        .insert("dvr_directory".into(), root.display().to_string());
                }
                dvr::arm_owner(h);
                let shared_a = h
                    .dvr
                    .active_for(&session_a.launch.id)
                    .expect("Stream A armed");

                let (reader, mut writer) = tokio::io::duplex(256);
                let req = Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from_stream(ReaderStream::new(reader)))
                    .unwrap();
                let h_task = h.clone();
                let conn_task = conn.clone();
                let task = tokio::spawn(async move {
                    if is_record {
                        record(State(h_task), Extension(conn_task), req).await
                    } else {
                        clip(State(h_task), Extension(conn_task), req).await
                    }
                });
                writer.write_all(first_chunk).await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;

                // Stream A ends and ownership moves to Stream B before the body finishes.
                let mut client_b = client_a.clone();
                if !same_device_replacement {
                    client_b.name = "Other device".into();
                    client_b.uuid = "other-device".into();
                }
                session_a.dvr.disarm();
                session_a.stop();
                h.dvr.unregister(&session_a.launch.id, &shared_a);
                let session_b = f.session(client_b, Role::Stream);
                dvr::arm_owner(h);
                assert!(
                    h.dvr.active_for(&session_b.launch.id).is_some(),
                    "Stream B must now hold the active replay buffer"
                );

                writer.write_all(second_chunk).await.unwrap();
                drop(writer);

                let err = task.await.unwrap().unwrap_err();
                assert_eq!(err.0.code, ErrorCode::DvrRefused);
                assert_eq!(err.0.message, dvr::reason_text(Reason::PermissionDenied));
                assert!(
                    !dvr::status(h).recording,
                    "Stream B's replay buffer must stay untouched"
                );

                session_b.dvr.disarm();
                session_b.stop();
                let _ = std::fs::remove_dir_all(&root);
            }
        }
    }

    /// Issue #614 point 8: real `GET /api/native/v1/dvr/clips/{id}/content` path on macOS serves
    /// full and byte-range clip downloads to permitted devices and refuses guests.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn mac_clip_download_serves_full_and_ranged_mp4_and_refuses_guests() {
        use tower::ServiceExt;

        let f = Fixture::new();
        f.client(butterpollo_session::native::VIEW);
        let dir = f.host.directory.join("clips");
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("dvr_directory".into(), dir.display().to_string());
        let id = "20261220-123000-replay-beef";
        let payload = b"mac-clip-mp4-content";
        write_test_clip(&dir, id, payload);

        let fetch = |range: Option<&str>| {
            let mut builder = Request::builder()
                .method("GET")
                .uri(format!("/api/native/v1/dvr/clips/{id}/content"));
            if let Some(range) = range {
                builder = builder.header(header::RANGE, range);
            }
            let req = builder.body(Body::empty()).unwrap();
            crate::native_api::router()
                .with_state(f.host.clone())
                .layer(Extension(f.connection(true)))
                .oneshot(req)
        };

        let full = fetch(None).await.unwrap();
        assert_eq!(full.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(full.into_body(), 1024).await.unwrap().as_ref(),
            payload
        );

        let partial = fetch(Some("bytes=0-7")).await.unwrap();
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            to_bytes(partial.into_body(), 1024).await.unwrap().as_ref(),
            &payload[..8]
        );

        // Guests cannot download clips on macOS either.
        f.host.paired.write().unwrap().clients[0].extra.insert(
            butterpollo_session::invites::MARKER.into(),
            serde_json::json!({"until": u64::MAX, "permission": "view"}),
        );
        let refused = fetch(None).await.unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    }
}
