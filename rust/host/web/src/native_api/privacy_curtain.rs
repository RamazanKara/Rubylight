//! `GET` and `POST /session/privacy-curtain`: read and live-toggle the host's physical
//! monitor privacy curtain (`off` / `blank` / `poster`).
use super::{Failure, Reply, caller, json, read_body, require, require_view_or_launch};
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_config::config::PrivacyCurtainMode as HostMode;
use butterpollo_session::{
    native::{LAUNCH, host_control},
    state::Client,
};
use butterpollo_stream::{privacy_curtain::CurtainSnapshot, state::Shared, tls::Connection};
use rubylight_native_api::{
    error::ErrorCode,
    privacy_curtain::{
        PrivacyCurtainMode as WireMode, PrivacyCurtainStatus, PrivacyCurtainToggleRequest,
    },
};

fn to_wire_mode(mode: HostMode) -> WireMode {
    match mode {
        HostMode::Off => WireMode::Off,
        HostMode::Blank => WireMode::Blank,
        HostMode::Poster => WireMode::Poster,
    }
}

fn to_wire_status(snap: CurtainSnapshot) -> PrivacyCurtainStatus {
    PrivacyCurtainStatus {
        mode: to_wire_mode(snap.mode),
        active: snap.active,
        emergency_dismissed: snap.emergency_dismissed,
        can_toggle: snap.can_toggle,
        monitors_covered: snap.monitors_covered,
        monitors_total: Some(snap.monitors_total),
        coverage_complete: Some(snap.coverage_complete),
    }
}

/// Guests may never read or change the physical monitors' privacy curtain.
fn require_not_guest(h: &Shared, client: &Client) -> Result<(), Failure> {
    if super::guest(h, client) {
        return Err(Failure::new(
            ErrorCode::PermissionRequired,
            "Guests cannot view or change the privacy curtain.",
        ));
    }
    Ok(())
}

/// The second screen belongs to the same paired device as the first.
fn require_toggle(h: &Shared, client: &Client) -> Result<(), Failure> {
    require_not_guest(h, client)?;
    require(client, LAUNCH, "Launch apps")?;
    if host_control(client)
        || h.session_snapshot().owner.as_deref().is_some_and(|owner| {
            butterpollo_session::state::device_uuid(owner)
                == butterpollo_session::state::device_uuid(&client.uuid)
        })
    {
        return Ok(());
    }
    Err(Failure::new(
        ErrorCode::NotSessionOwner,
        "Only the device playing the game, or a device with Host control, can toggle the privacy curtain.",
    ))
}

/// `GET /session/privacy-curtain`.
pub async fn read(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    require_not_guest(&h, &client)?;
    require_view_or_launch(&client)?;
    let can_toggle = require_toggle(&h, &client).is_ok();
    let snap = h.privacy_curtain.snapshot(can_toggle);
    Ok(json(StatusCode::OK, &to_wire_status(snap)))
}

/// `POST /session/privacy-curtain` with `{"mode": "off" | "blank" | "poster"}`.
pub async fn toggle(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    require_not_guest(&h, &client)?;
    require(&client, LAUNCH, "Launch apps")?;
    let bytes = read_body(request).await?;
    let req: PrivacyCurtainToggleRequest = serde_json::from_slice(&bytes).map_err(|error| {
        Failure::new(
            ErrorCode::InvalidRequest,
            format!("The body is not a privacy curtain request: {error}."),
        )
    })?;
    let mode = match req.mode {
        WireMode::Off => HostMode::Off,
        WireMode::Blank => HostMode::Blank,
        WireMode::Poster if cfg!(target_os = "macos") => {
            return Err(Failure::new(
                ErrorCode::InvalidRequest,
                "This Mac only supports off and blank for the privacy curtain.",
            )
            .into());
        }
        WireMode::Poster => HostMode::Poster,
        WireMode::Unknown => {
            return Err(Failure::new(
                ErrorCode::InvalidRequest,
                "mode must be off, blank, or poster.",
            )
            .into());
        }
    };
    // Only the device playing the game, or a device with Host control, may move the
    // physical monitors' curtain; rechecked here together with pairing and Launch,
    // right before it runs, so a body that trickled in while permissions or ownership
    // changed cannot act on the arrival snapshot.
    let toggled = tokio::task::spawn_blocking(move || -> Result<CurtainSnapshot, Failure> {
        let client = caller(&h, &c)?;
        require_toggle(&h, &client)?;
        let own = butterpollo_stream::pc_access::own_streams(&h, &client.uuid);
        let requester = own.first().map(|s| s.launch.id.as_str());
        Ok(h.privacy_curtain
            .set_mode_for(requester, mode, &h.directory))
    })
    .await
    .map_err(|_| {
        Failure::new(
            ErrorCode::Internal,
            "Privacy curtain toggle task terminated unexpectedly.",
        )
    })??;
    Ok(json(StatusCode::OK, &to_wire_status(toggled)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::header};
    use butterpollo_stream::state::test_support::Fixture;
    use tokio::io::AsyncWriteExt;
    use tokio_util::io::ReaderStream;

    #[tokio::test]
    async fn view_and_host_control_without_launch_cannot_toggle() {
        let f = Fixture::new();
        f.client(butterpollo_session::native::VIEW);
        f.host.paired.write().unwrap().clients[0]
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        let _stream = f.host.privacy_curtain.begin_stream(
            "test".into(),
            &f.host.config.read().unwrap(),
            None,
            &f.host.directory,
        );
        assert!(f.host.privacy_curtain.snapshot(true).can_toggle);
        let response = read(State(f.host.clone()), Extension(f.connection(true)))
            .await
            .unwrap();
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let status: PrivacyCurtainStatus = serde_json::from_slice(&body).unwrap();
        assert!(!status.can_toggle);
    }

    #[tokio::test]
    async fn toggle_rechecks_live_permissions_after_body_arrives() {
        // Case 1: LAUNCH revoked while the body streams in.
        let f = Fixture::new();
        let _ = f.client(butterpollo_session::native::VIEW | LAUNCH);
        f.host.paired.write().unwrap().clients[0]
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        let conn = f.connection(true);
        let (reader, mut writer) = tokio::io::duplex(256);
        let req = Request::builder()
            .method("POST")
            .uri("/api/native/v1/session/privacy-curtain")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(ReaderStream::new(reader)))
            .unwrap();
        let h = f.host.clone();
        let task = tokio::spawn(async move { toggle(State(h), Extension(conn), req).await });
        writer.write_all(br#"{"mode":"#).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        f.host.paired.write().unwrap().clients[0].perm = butterpollo_session::native::VIEW;
        writer.write_all(br#""blank"}"#).await.unwrap();
        drop(writer);
        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.0.code, ErrorCode::PermissionRequired);
        assert_eq!(f.host.privacy_curtain.snapshot(true).mode, HostMode::Off);

        // Case 2: host_control revoked while the body streams in (no active session owned).
        let f = Fixture::new();
        let _ = f.client(LAUNCH);
        f.host.paired.write().unwrap().clients[0]
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        let conn = f.connection(true);
        let (reader, mut writer) = tokio::io::duplex(256);
        let req = Request::builder()
            .method("POST")
            .uri("/api/native/v1/session/privacy-curtain")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(ReaderStream::new(reader)))
            .unwrap();
        let h = f.host.clone();
        let task = tokio::spawn(async move { toggle(State(h), Extension(conn), req).await });
        writer.write_all(br#"{"mode":"#).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        f.host.paired.write().unwrap().clients[0]
            .extra
            .remove("host_control");
        writer.write_all(br#""blank"}"#).await.unwrap();
        drop(writer);
        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.0.code, ErrorCode::NotSessionOwner);
        assert_eq!(f.host.privacy_curtain.snapshot(true).mode, HostMode::Off);
    }

    #[tokio::test]
    async fn guests_never_read_or_toggle_privacy_curtain() {
        let f = Fixture::new();
        f.host.privacy_curtain.use_fake_monitors(1);
        let client = f.client(butterpollo_session::native::VIEW | LAUNCH);
        f.host.paired.write().unwrap().clients[0].extra.insert(
            butterpollo_session::invites::MARKER.into(),
            serde_json::json!({"until": u64::MAX, "permission": "view"}),
        );
        let read_err = read(State(f.host.clone()), Extension(f.connection(true)))
            .await
            .unwrap_err();
        assert_eq!(read_err.0.code, ErrorCode::PermissionRequired);

        let req = Request::builder()
            .method("POST")
            .uri("/api/native/v1/session/privacy-curtain")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"mode":"blank"}"#))
            .unwrap();
        let toggle_err = toggle(State(f.host.clone()), Extension(f.connection(true)), req)
            .await
            .unwrap_err();
        assert_eq!(toggle_err.0.code, ErrorCode::PermissionRequired);

        // Joined stream guest (even on an all-permissions pairing) is also refused.
        let f2 = Fixture::new();
        f2.host.privacy_curtain.use_fake_monitors(1);
        let c2 = f2.client(u32::MAX);
        f2.host.paired.write().unwrap().clients[0]
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        let _guest = f2.guest_stream(c2);
        let guest_read = read(State(f2.host.clone()), Extension(f2.connection(true)))
            .await
            .unwrap_err();
        assert_eq!(guest_read.0.code, ErrorCode::PermissionRequired);
        let _ = client;
    }

    /// Issue #614 point 7: real `/session/privacy-curtain` path on macOS toggles `Off -> Blank -> Off`
    /// with a fake backend (no display change), rejects `poster`, and enforces Windows permissions.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn mac_privacy_curtain_toggles_blank_and_rejects_poster_with_fake_backend() {
        use axum::body::to_bytes;
        use butterpollo_session::session::Role;
        use tower::ServiceExt;

        let f = Fixture::new();
        f.host.privacy_curtain.use_fake_monitors(1);
        let client = f.client(butterpollo_session::native::VIEW | LAUNCH);
        let _session = f.session(client, Role::Stream);
        let _guard = f.host.privacy_curtain.begin_stream(
            _session.launch.id.clone(),
            &f.host.config.read().unwrap(),
            Some("display-1".into()),
            &f.host.directory,
        );

        let ask = |method: &str, body: &str| {
            let req = Request::builder()
                .method(method)
                .uri("/api/native/v1/session/privacy-curtain")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap();
            crate::native_api::router()
                .with_state(f.host.clone())
                .layer(Extension(f.connection(true)))
                .oneshot(req)
        };

        let initial = ask("GET", "").await.unwrap();
        assert_eq!(initial.status(), StatusCode::OK);
        let status: PrivacyCurtainStatus =
            serde_json::from_slice(&to_bytes(initial.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(status.mode, WireMode::Off);
        assert!(status.can_toggle);

        // Blank turns on and reports full coverage from the fake backend.
        let blank_resp = ask("POST", r#"{"mode":"blank"}"#).await.unwrap();
        assert_eq!(blank_resp.status(), StatusCode::OK);
        let blank: PrivacyCurtainStatus =
            serde_json::from_slice(&to_bytes(blank_resp.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(blank.mode, WireMode::Blank);
        assert!(blank.active);
        assert_eq!(blank.monitors_covered, 1);
        assert_eq!(blank.monitors_total, Some(1));
        assert_eq!(blank.coverage_complete, Some(true));

        // Poster is refused cleanly on macOS without clobbering Blank.
        let poster_resp = ask("POST", r#"{"mode":"poster"}"#).await.unwrap();
        assert_eq!(poster_resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(f.host.privacy_curtain.snapshot(true).mode, HostMode::Blank);

        // Off clears the curtain back to the real picture.
        let off_resp = ask("POST", r#"{"mode":"off"}"#).await.unwrap();
        assert_eq!(off_resp.status(), StatusCode::OK);
        let off: PrivacyCurtainStatus =
            serde_json::from_slice(&to_bytes(off_resp.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(off.mode, WireMode::Off);
        assert!(!off.active);
        assert_eq!(off.monitors_covered, 0);
    }
}
