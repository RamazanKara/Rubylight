//! `GET` and `POST /api/native/v1/session/switch-user`: intentional switch to Windows' own
//! sign-in screen (one person at a time). Requires Launch + Host control, never a guest.
use super::{Failure, Reply, caller, expect_empty_body, guest, json};
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_session::{native::LAUNCH, session::session_return::SWITCH_LIFE, state::Client};
use butterpollo_stream::{
    state::Shared,
    tls::Connection,
    user_switch::{self, Caller, Refusal},
};
use rubylight_native_api::{
    error::ErrorCode,
    session::{SwitchUserAccepted, SwitchUserStatus},
};

fn switch_caller<'a>(h: &Shared, client: &'a Client) -> Caller<'a> {
    Caller {
        device: Some(&client.uuid),
        has_launch: client.allows(LAUNCH),
        has_host_control: client.allows_host_control(),
        is_guest: guest(h, client),
        local_console: false,
    }
}

/// `GET /session/switch-user`.
pub async fn read(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    let status = tokio::task::spawn_blocking(move || {
        match user_switch::check(&h, switch_caller(&h, &client)) {
            Ok(()) => SwitchUserStatus {
                available: true,
                reason: None,
            },
            Err(refusal) => SwitchUserStatus {
                available: false,
                reason: Some(refusal.message().to_owned()),
            },
        }
    })
    .await
    .map_err(|error| Failure::internal("check Switch user availability", error))?;
    Ok(json(StatusCode::OK, &status))
}

/// `POST /session/switch-user`.
pub async fn trigger(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    expect_empty_body(request).await?;
    let accepted =
        tokio::task::spawn_blocking(move || user_switch::trigger(&h, switch_caller(&h, &client)))
            .await
            .map_err(|error| Failure::internal("switch Windows user", error))?
            .map_err(|refusal| match refusal {
                Refusal::Forbidden(msg) => Failure::new(ErrorCode::HostControlRequired, msg),
                Refusal::Unavailable(msg) => Failure::new(ErrorCode::TemporarilyUnavailable, msg),
                Refusal::Busy(msg) => Failure::new(ErrorCode::HostInUse, msg),
            })?;
    let expires_in_s = u32::try_from(
        accepted
            .until_uptime_s
            .saturating_sub(accepted.boot_uptime_s),
    )
    .unwrap_or(SWITCH_LIFE.as_secs() as u32);
    Ok(json(
        StatusCode::ACCEPTED,
        &SwitchUserAccepted {
            expires_in_s,
            message: user_switch::ACCEPTED_TEXT.into(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use butterpollo_session::{native::LAUNCH, session::Role};
    use butterpollo_stream::{state::test_support::Fixture, user_switch::Backend};
    use rubylight_native_api::feature;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct FakeBackend {
        unavailable: Option<String>,
        disconnects: AtomicUsize,
    }
    impl Backend for FakeBackend {
        fn unavailable(&self) -> Option<String> {
            self.unavailable.clone()
        }
        fn disconnect_to_signin(&self) -> anyhow::Result<()> {
            self.disconnects.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
        fn desk_idle_seconds(&self) -> Option<u32> {
            Some(120)
        }
        fn session_owner(&self) -> butterpollo_session::session::session_return::Owner {
            butterpollo_session::session::session_return::Owner::Account("S-1-5-21-1001".into())
        }
        fn boot_uptime_secs(&self) -> u64 {
            500
        }
    }

    fn empty_post() -> Request {
        Request::builder()
            .method("POST")
            .uri("/api/native/v1/session/switch-user")
            .body(Body::from("{}"))
            .unwrap()
    }

    #[tokio::test]
    async fn native_switch_user_requires_host_control_and_advertises_only_when_available() {
        let f = Fixture::new();
        let backend = Arc::new(FakeBackend {
            unavailable: None,
            disconnects: AtomicUsize::new(0),
        });
        f.host.user_switch.use_backend(backend.clone());

        // `f.client(LAUNCH)` pairs clients[0], which matches `f.connection(true)`.
        let plain = f.client(LAUNCH);
        let conn = f.connection(true);

        // Without host_control: not advertised in capabilities, and POST returns 403.
        let caps = super::super::build_capabilities(&f.host, &plain).await;
        assert!(
            !caps
                .features
                .iter()
                .any(|feat| feat == feature::SWITCH_USER)
        );
        let err = trigger(State(f.host.clone()), Extension(conn.clone()), empty_post())
            .await
            .unwrap_err();
        assert_eq!(err.0.code, ErrorCode::HostControlRequired);
        assert_eq!(backend.disconnects.load(Ordering::Acquire), 0);

        // Grant host_control + LAUNCH: capability stays unadvertised until VM verification
        // completes, while GET available=true and POST returns 202.
        {
            let mut paired = f.host.paired.write().unwrap();
            paired.clients[0].perm |= LAUNCH;
            paired.clients[0]
                .extra
                .insert("host_control".into(), json!(true));
        }
        let admin = f.host.paired.read().unwrap().clients[0].clone();
        let caps = super::super::build_capabilities(&f.host, &admin).await;
        assert!(
            !caps
                .features
                .iter()
                .any(|feat| feat == feature::SWITCH_USER)
        );

        let resp = read(State(f.host.clone()), Extension(conn.clone()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let info: SwitchUserStatus = serde_json::from_slice(&bytes).unwrap();
        assert!(info.available);

        let resp = trigger(State(f.host.clone()), Extension(conn.clone()), empty_post())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        assert_eq!(backend.disconnects.load(Ordering::Acquire), 1);

        // A second switch while one is already under way returns HostInUse (409).
        let err = trigger(State(f.host.clone()), Extension(conn.clone()), empty_post())
            .await
            .unwrap_err();
        assert_eq!(err.0.code, ErrorCode::HostInUse);

        // While another device streams (fresh fixture), POST returns HostInUse (409).
        let f2 = Fixture::new();
        f2.host.user_switch.use_backend(backend.clone());
        let _ = f2.client(LAUNCH);
        {
            let mut paired = f2.host.paired.write().unwrap();
            paired.clients[0]
                .extra
                .insert("host_control".into(), json!(true));
        }
        let conn2 = f2.connection(true);
        let mut other = f2.client(LAUNCH);
        other.uuid = "other-device".into();
        let _other_stream = f2.session(other, Role::Stream);
        let err = trigger(State(f2.host.clone()), Extension(conn2), empty_post())
            .await
            .unwrap_err();
        assert_eq!(err.0.code, ErrorCode::HostInUse);

        // When policy turns Fast User Switching off, not advertised in capabilities.
        f.host.user_switch.use_backend(Arc::new(FakeBackend {
            unavailable: Some(
                "Fast User Switching is turned off by a Windows policy on this PC.".into(),
            ),
            disconnects: AtomicUsize::new(0),
        }));
        let caps = super::super::build_capabilities(&f.host, &admin).await;
        assert!(
            !caps
                .features
                .iter()
                .any(|feat| feat == feature::SWITCH_USER)
        );
    }
}
