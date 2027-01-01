//! Regression tests for WEB-01..WEB-04, WEB-10, WEB-12, and WEB-13.

use super::*;
use crate::test_support::value;
use butterpollo_stream::state::test_support::Fixture;
use std::time::{Duration, Instant};

#[tokio::test]
async fn local_password_help_never_authorizes_a_reset() {
    let f = Fixture::new();
    signed_up(&f);
    for (headers, local) in [
        (&[("Host", "localhost:47984")][..], true),
        (&[("Forwarded", "for=192.0.2.1")], false),
        (&[("X-Forwarded-Host", "localhost:47984")], false),
        (&[("Origin", "https://example.org")], false),
    ] {
        let response = console_request(&f, "GET", "/api/auth/status", headers, None).await;
        let status = value(response, StatusCode::OK).await;
        assert_eq!(status["authenticated"], false);
        assert_eq!(status["creds_program"].is_string(), local);
    }

    // Even a direct local browser with the matching anonymous CSRF pair
    // cannot use the first-run form once a password has been set.
    let response = console_request(
        &f,
        "POST",
        "/api/password",
        &[
            ("Host", "localhost:47984"),
            ("Cookie", "__Host-apollo_anon_csrf=anon-token"),
            ("X-CSRF-Token", "anon-token"),
        ],
        Some(json!({"newUsername": "admin", "newPassword": "different", "confirmNewPassword": "different"})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        f.host
            .credentials
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .username,
        "user"
    );
}

pub(super) async fn log_in(f: &Fixture) -> Value {
    let response = console_request(
        f,
        "POST",
        "/api/auth/login",
        &[
            ("Cookie", "__Host-apollo_anon_csrf=anon-token"),
            ("X-CSRF-Token", "anon-token"),
        ],
        Some(json!({"username": "user", "password": "password1"})),
    )
    .await;
    value(response, StatusCode::OK).await
}

#[tokio::test]
async fn concurrent_tab_refresh_uses_grace_window_until_revoked() {
    let f = Fixture::new();
    signed_up(&f);
    let initial = log_in(&f).await;
    let old_refresh = initial["refresh_token"].as_str().unwrap().to_owned();
    let old_csrf = initial["csrf_token"].as_str().unwrap().to_owned();
    let old_refresh_cookie = format!("__Host-apollo_refresh={old_refresh}");

    // Tab 1 rotates the refresh token.
    let first = value(
        console_request(
            &f,
            "POST",
            "/api/auth/refresh",
            &[("Cookie", &old_refresh_cookie), ("X-CSRF-Token", &old_csrf)],
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let rotated_access = first["access_token"].as_str().unwrap().to_owned();
    let rotated_refresh = first["refresh_token"].as_str().unwrap().to_owned();

    // Another unrelated session save must NOT wipe live rotated entries inside the grace window.
    let _other = log_in(&f).await;

    // Tab 2 arrives late with the pre-rotation refresh cookie + old CSRF token -> gets rotated session.
    let second = value(
        console_request(
            &f,
            "POST",
            "/api/auth/refresh",
            &[("Cookie", &old_refresh_cookie), ("X-CSRF-Token", &old_csrf)],
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        second["access_token"].as_str(),
        Some(rotated_access.as_str())
    );
    assert_eq!(
        second["refresh_token"].as_str(),
        Some(rotated_refresh.as_str())
    );

    // Tab 3 hits /api/auth/status with only the stale refresh cookie -> also succeeds via grace window.
    let status = value(
        console_request(
            &f,
            "GET",
            "/api/auth/status",
            &[("Cookie", &old_refresh_cookie)],
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(status["authenticated"], true);

    // Password change revokes sign-ins and clears the rotation grace cache immediately.
    f.host.revoke_sign_ins().unwrap();
    f.host.web_sessions.lock().unwrap().clear();
    let revoked_auth = format!("Refresh {old_refresh}");
    let revoked = console_request(
        &f,
        "POST",
        "/api/auth/refresh",
        &[("Authorization", &revoked_auth)],
        None,
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn csrf_token_refreshes_lapsed_access_cookie_from_refresh_cookie() {
    let f = Fixture::new();
    signed_up(&f);
    let session = log_in(&f).await;
    let access_token = session["access_token"].as_str().unwrap().to_owned();
    let refresh_token = session["refresh_token"].as_str().unwrap().to_owned();

    // Expire the access session while keeping the refresh window alive.
    {
        let mut sessions = f.host.web_sessions.lock().unwrap();
        for entry in sessions.values_mut() {
            entry.expires = Instant::now() - Duration::from_secs(1);
        }
    }
    let cookies =
        format!("__Host-apollo_session={access_token}; __Host-apollo_refresh={refresh_token}");
    let response =
        console_request(&f, "GET", "/api/csrf-token", &[("Cookie", &cookies)], None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let set_cookies: Vec<String> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    assert!(
        set_cookies
            .iter()
            .any(|c| c.starts_with("__Host-apollo_session=")),
        "expected refreshed session cookie, got {set_cookies:?}"
    );
    assert!(
        !set_cookies
            .iter()
            .any(|c| c.starts_with("__Host-apollo_anon_csrf=")),
        "must not issue anonymous CSRF when refresh cookie is valid"
    );
    let body = value(response, StatusCode::OK).await;
    let csrf = body["csrf_token"].as_str().unwrap();
    assert!(!csrf.is_empty());
    // Returned CSRF matches the live refreshed session in memory.
    assert!(
        f.host
            .web_sessions
            .lock()
            .unwrap()
            .values()
            .any(|s| s.csrf == csrf && s.expires > Instant::now())
    );
}

/// Only "keep me signed in" lets the sign-in cookies outlive the browser window.
#[tokio::test]
async fn a_sign_in_outlives_the_browser_only_when_asked() {
    let f = Fixture::new();
    signed_up(&f);
    for remember in [true, false] {
        let response = console_request(
            &f,
            "POST",
            "/api/auth/login",
            &[
                ("Cookie", "__Host-apollo_anon_csrf=anon-token"),
                ("X-CSRF-Token", "anon-token"),
            ],
            Some(json!({"username": "user", "password": "password1", "remember_me": remember})),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        for name in ["__Host-apollo_session=", "__Host-apollo_refresh="] {
            let cookie = response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .find(|cookie| cookie.starts_with(name))
                .unwrap_or_else(|| panic!("no {name} cookie"));
            assert_eq!(cookie.contains("; Max-Age="), remember, "{cookie}");
        }
    }
}

#[tokio::test]
async fn logout_requires_post_method() {
    let f = Fixture::new();
    signed_up(&f);
    let session = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        session["access_token"].as_str().unwrap()
    );
    let csrf = session["csrf_token"].as_str().unwrap().to_owned();

    let get_res =
        console_request(&f, "GET", "/api/auth/logout", &[("Cookie", &cookie)], None).await;
    assert_eq!(get_res.status(), StatusCode::METHOD_NOT_ALLOWED);
    // Session is still valid after rejected GET logout.
    let check = console_request(&f, "GET", "/api/apps", &[("Cookie", &cookie)], None).await;
    assert_eq!(check.status(), StatusCode::OK);

    let post_res = console_request(
        &f,
        "POST",
        "/api/auth/logout",
        &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
        None,
    )
    .await;
    assert_eq!(post_res.status(), StatusCode::OK);
    let after = console_request(&f, "GET", "/api/apps", &[("Cookie", &cookie)], None).await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn credentials_reload_is_throttled_but_login_reloads_updated_credentials_immediately() {
    let f = Fixture::new();
    signed_up(&f);
    // First check runs; immediate second check is throttled.
    assert!(f.host.credentials_reload_due());
    assert!(!f.host.credentials_reload_due());

    // Simulate `--creds` changing the sign-in on disk while inside the throttle window.
    // Use a distinct username length so `file_stamp` (`(modified, len)`) changes even within one tick.
    let updated = Credentials::new("updated-user".into(), "new-password-2").unwrap();
    let doc = serde_json::to_value(&updated).unwrap();
    butterpollo_session::state::write_json(&f.host.credentials_path, &doc).unwrap();

    let response = console_request(
        &f,
        "POST",
        "/api/auth/login",
        &[
            ("Cookie", "__Host-apollo_anon_csrf=anon-token"),
            ("X-CSRF-Token", "anon-token"),
        ],
        Some(json!({"username": "updated-user", "password": "new-password-2"})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn clients_and_apps_reject_invalid_config_overrides() {
    let f = Fixture::new();
    signed_up(&f);
    let client = f.client(u32::MAX);
    let session = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        session["access_token"].as_str().unwrap()
    );
    let csrf = session["csrf_token"].as_str().unwrap().to_owned();
    let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];

    for bad in [
        json!({"fec_percentage": 15.5}),
        json!({"dd_manual_resolution": "1920*1080"}),
        json!({"dd_manual_refresh_rate": 59.9401}),
        json!({"dd_manual_rotation": 45}),
    ] {
        let client_res = console_request(
            &f,
            "POST",
            "/api/clients/update",
            &headers,
            Some(json!({"uuid": client.uuid, "config_overrides": bad})),
        )
        .await;
        assert_eq!(client_res.status(), StatusCode::BAD_REQUEST, "client {bad}");

        let app_res = console_request(
            &f,
            "POST",
            "/api/apps",
            &headers,
            Some(json!({"name": "Game", "cmd": "game.exe", "config-overrides": bad})),
        )
        .await;
        assert_eq!(app_res.status(), StatusCode::BAD_REQUEST, "app {bad}");
    }
}

#[tokio::test]
async fn backup_inspect_streams_to_disk_and_cleans_up_temp_files() {
    let f = Fixture::new();
    signed_up(&f);
    std::fs::write(
        f.host.directory.join("sunshine.conf"),
        "sunshine_name = Den\n",
    )
    .unwrap();
    let archive = butterpollo_stream::settings_backup::export(&f.host.directory, false).unwrap();
    let session = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        session["access_token"].as_str().unwrap()
    );
    let csrf = session["csrf_token"].as_str().unwrap().to_owned();

    let send_raw = |bytes: Vec<u8>| {
        let router = router(f.host.clone()).layer(axum::Extension(f.connection(true)));
        let cookie = cookie.clone();
        let csrf = csrf.clone();
        async move {
            let req = axum::http::Request::builder()
                .method("POST")
                .uri("/api/backup/inspect")
                .header("Cookie", cookie)
                .header("X-CSRF-Token", csrf)
                .body(axum::body::Body::from(bytes))
                .unwrap();
            tower::ServiceExt::oneshot(router, req).await.unwrap()
        }
    };

    // Valid archive returns 200 + token and leaves no `.inspect-*.tmp` behind.
    let ok = value(send_raw(archive).await, StatusCode::OK).await;
    assert!(ok["token"].as_str().is_some_and(|t| t.len() == 32));

    // Invalid archive and empty body return 400 and leave no `.inspect-*.tmp` behind.
    assert_eq!(
        send_raw(b"not a zip".to_vec()).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(send_raw(Vec::new()).await.status(), StatusCode::BAD_REQUEST);

    let backups_dir = f
        .host
        .directory
        .join(butterpollo_session::settings_backup::BACKUPS);
    let temps: Vec<_> = std::fs::read_dir(&backups_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".inspect-"))
        .collect();
    assert!(temps.is_empty(), "leftover temp files: {temps:?}");
}

#[tokio::test]
async fn pin_endpoint_and_fallback_devices_ignore_expired_pairing_requests() {
    let f = Fixture::new();
    signed_up(&f);
    let session = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        session["access_token"].as_str().unwrap()
    );
    let csrf = session["csrf_token"].as_str().unwrap().to_owned();
    let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];

    let (tx_old, _rx_old) = tokio::sync::oneshot::channel();
    let (tx_new, rx_new) = tokio::sync::oneshot::channel();
    {
        let mut pins = f.host.pins.lock().unwrap();
        pins.insert(
            "expired-id".into(),
            butterpollo_stream::state::PendingPin {
                request_id: uuid::Uuid::new_v4(),
                name: "Stale TV".into(),
                certificate: String::new(),
                address: "127.0.0.1".parse().unwrap(),
                created: Instant::now() - Duration::from_secs(305),
                sender: tx_old,
            },
        );
        pins.insert(
            "fresh-id".into(),
            butterpollo_stream::state::PendingPin {
                request_id: uuid::Uuid::new_v4(),
                name: "Fresh TV".into(),
                certificate: String::new(),
                address: "127.0.0.1".parse().unwrap(),
                created: Instant::now(),
                sender: tx_new,
            },
        );
    }

    // Missing web assets returns a plain diagnostic 503 rather than an unreachable fallback UI.
    let page = console_request(&f, "GET", "/devices", &[("Cookie", cookie.as_str())], None).await;
    assert_eq!(page.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        page.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // Submitting PIN without uniqueid succeeds for the lone fresh request despite stale entry.
    let res = console_request(
        &f,
        "POST",
        "/api/pin",
        &headers,
        Some(json!({"pin": "1234"})),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let (pin, name, _, _, offer) = rx_new.await.unwrap();
    assert!(
        offer.is_none(),
        "ordinary PIN approval keeps permanent access"
    );
    assert_eq!(pin, "1234");
    assert_eq!(name, "Fresh TV");
    assert!(!f.host.pins.lock().unwrap().contains_key("expired-id"));
}

#[tokio::test]
async fn console_pairing_decisions_apply_only_to_the_displayed_wait() {
    use butterpollo_stream::state::PendingPin;
    const DENY: &str = "/api/clients/pending/deny";
    let f = Fixture::new();
    signed_up(&f);
    let offer = |device: &str, cert: &str, age| {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut p = PendingPin::new("TV".into(), cert.into(), [127, 0, 0, 1].into(), sender);
        p.created = Instant::now() - Duration::from_secs(age);
        let target = json!({"uniqueid":device, "request_id":p.request_id.to_string()});
        f.host.pins.lock().unwrap().insert(device.to_owned(), p);
        (target, receiver)
    };
    let (old, old_wait) = offer("same", "opaque cert", 0);
    let (browser, mut browser_wait) = offer("browser", "", 0);
    let (expired, _expired_wait) = offer("expired", "", 300);
    let (closed, closed_wait) = offer("closed", "", 0);
    drop(closed_wait);

    assert!(!token_catalog().iter().any(|scope| scope.path == DENY));
    let response = console_request(&f, "POST", DENY, &[], Some(old.clone())).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let headers = [
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", login["csrf_token"].as_str().unwrap()),
    ];
    let response = console_request(&f, "POST", DENY, &headers[..1], Some(old.clone())).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    for _ in 0..2 {
        let pending = value(
            console_request(&f, "GET", "/api/clients/pending", &headers, None).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(pending["requests"].as_array().unwrap().len(), 2);
        assert_eq!(pending["requests"][0]["request_id"], browser["request_id"]);
        assert_eq!(pending["requests"][1]["request_id"], old["request_id"]);
        assert!(!pending.to_string().contains("opaque cert"));
    }

    let (current, mut live) = offer("same", "opaque cert", 0);
    assert_ne!(old, current);
    assert!(old_wait.await.is_err());
    for target in [
        old,
        closed,
        expired,
        json!({"uniqueid":"same","request_id":browser["request_id"]}),
        json!({"uniqueid":"same","request_id":null}),
        json!({"uniqueid":"same","request_id":""}),
        json!({"request_id":current["request_id"]}),
    ] {
        let response = console_request(&f, "POST", DENY, &headers, Some(target.clone())).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let mut submission = target;
        submission["pin"] = json!("2184");
        let response = console_request(&f, "POST", "/api/pin", &headers, Some(submission)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let missing = json!({"uniqueid":"same"});
    let response = console_request(&f, "POST", DENY, &headers, Some(missing)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    use tokio::sync::oneshot::error::TryRecvError;
    assert_eq!(live.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(browser_wait.try_recv(), Err(TryRecvError::Empty));
    let response = console_request(&f, "POST", DENY, &headers, Some(browser.clone())).await;
    assert_eq!(
        value(response, StatusCode::OK).await,
        json!({"status":true})
    );
    assert_eq!(browser_wait.try_recv(), Err(TryRecvError::Closed));
    let response = console_request(&f, "POST", DENY, &headers, Some(browser)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut approve = current.clone();
    approve["pin"] = json!("2184");
    let response = console_request(&f, "POST", "/api/pin", &headers, Some(approve)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(live.await.unwrap().0, "2184");
    let response = console_request(&f, "POST", DENY, &headers, Some(current)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn work_is_private_and_refuses_changes_on_macos() {
    const ROUTE: &str = "/api/workstations";
    let f = Fixture::new();
    signed_up(&f);
    let response = console_request(&f, "GET", ROUTE, &[], None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(!token_catalog().iter().any(|scope| scope.path == ROUTE));
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let headers = [
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", login["csrf_token"].as_str().unwrap()),
    ];
    let response = console_request(&f, "GET", ROUTE, &headers, None).await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = value(response, StatusCode::OK).await;
    assert_eq!(status["enabled"], false);
    assert_eq!(status["setup_state"], "blocked");
    assert_eq!(
        status["setup_message"],
        butterpollo_stream::workstation::MACOS_UNAVAILABLE
    );
    assert_eq!(status["background_start"]["open"], false);
    let change = json!({"op":"profile","expected_revision":0,"profile":"protect_local_gaming"});
    let response = console_request(&f, "POST", ROUTE, &headers, Some(change)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn workstation_setup_is_private_and_writes_need_csrf_and_current_revision() {
    const ROUTE: &str = "/api/workstations";
    let f = Fixture::new();
    signed_up(&f);
    let response = console_request(&f, "GET", ROUTE, &[], None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(!token_catalog().iter().any(|scope| scope.path == ROUTE));
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let headers = [
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", login["csrf_token"].as_str().unwrap()),
    ];
    let response = console_request(&f, "GET", ROUTE, &headers, None).await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = value(response, StatusCode::OK).await;
    assert_eq!(status["enabled"], false);
    assert_eq!(status["background_mode"], "workstation");
    let checks = status["checks"].as_array().unwrap();
    assert_eq!(
        checks
            .iter()
            .map(|check| check["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            #[cfg(windows)]
            "windows",
            "console",
            "provider",
            "encoder",
            "playback",
            "audio",
            #[cfg(windows)]
            "controllers",
            "isolation",
            "clipboard",
        ]
    );
    #[cfg(target_os = "linux")]
    {
        assert_eq!(status["capabilities"]["desktop_presentation"], false);
        assert!(status["provisionable"]["desktop_presentation"].is_boolean());
        assert!(status.get("browser_port").is_none());
    }
    assert_eq!(status["access"]["activity"], json!([]));
    let revision = status["access"]["revision"].as_u64().unwrap();
    let update =
        json!({"op":"profile","expected_revision":revision,"profile":"protect_local_gaming"});
    for (auth, input) in [
        (&headers[..1], update.clone()),
        (
            &headers[..],
            json!({"op":"revoke_all","expected_revision":revision,"bogus":true}),
        ),
    ] {
        let response = console_request(&f, "POST", ROUTE, auth, Some(input)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let saved = value(
        console_request(&f, "POST", ROUTE, &headers, Some(update.clone())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(saved["profile"], "protect_local_gaming");
    assert_eq!(saved["revision"], revision + 1);
    let stale = console_request(&f, "POST", ROUTE, &headers, Some(update)).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
}

/// The list names what is installed on the PC: it is no easier to reach than the rest of Work.
#[tokio::test]
async fn the_list_of_store_apps_is_for_a_signed_in_console_only() {
    const ROUTE: &str = "/api/workstations/store-apps";
    let f = Fixture::new();
    signed_up(&f);
    let catalog = token_catalog();
    assert!(!catalog.iter().any(|scope| scope.path == ROUTE));
    let config = catalog.iter().find(|s| s.path == "/api/config").unwrap();
    let scopes = vec![crypto_auth::Scope {
        path: config.path.clone(),
        methods: config.methods.clone(),
    }];
    let (secret, token) = crypto_auth::issue("user".into(), scopes, &catalog).unwrap();
    f.host.aliases.lock().unwrap()["root"]["api_tokens"] = json!([token]);
    let bearer = format!("Bearer {secret}");
    let anonymous: &[(&str, &str)] = &[];
    for headers in [anonymous, &[("Authorization", bearer.as_str())]] {
        let response = console_request(&f, "GET", ROUTE, headers, None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let headers = [
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", login["csrf_token"].as_str().unwrap()),
    ];
    // It only reads, so there is nothing to send.
    let response = console_request(&f, "POST", ROUTE, &headers, Some(json!({}))).await;
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn private_networks_require_a_live_local_console_session() {
    const ROUTE: &str = "/api/private-networks";
    let f = Fixture::new();
    signed_up(&f);
    let catalog = token_catalog();
    assert!(!catalog.iter().any(|scope| scope.path == ROUTE));
    let config = catalog.iter().find(|s| s.path == "/api/config").unwrap();
    let (secret, token) =
        crypto_auth::issue("user".into(), vec![config.clone()], &catalog).unwrap();
    f.host.aliases.lock().unwrap()["root"]["api_tokens"] = json!([token]);
    let bearer = format!("Bearer {secret}");
    let basic = "Basic dXNlcjpwYXNzd29yZDE="; // user:password1
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let session = ("Cookie", cookie.as_str());
    for method in ["GET", "POST"] {
        let body = (method == "POST").then(|| json!({}));
        for auth in [basic, &bearer] {
            let headers = [("Authorization", auth)];
            let res = console_request(&f, method, ROUTE, &headers, body.clone()).await;
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        }
        let headers = [session, ("Forwarded", "for=192.0.2.1")];
        let res = console_request(&f, method, ROUTE, &headers, body).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    let res = console_request(&f, "GET", ROUTE, &[session], None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = console_request(&f, "POST", ROUTE, &[session], Some(json!({}))).await;
    let refused = value(res, StatusCode::BAD_REQUEST).await;
    assert!(refused["error"].as_str().unwrap().contains("CSRF"));

    f.host.web_sessions.lock().unwrap().clear();
    let res = console_request(&f, "GET", ROUTE, &[session], None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn ai_troubleshooting_is_for_a_signed_in_console_only() {
    const ROUTE: &str = "/api/assistant";
    let f = Fixture::new();
    signed_up(&f);
    let allow = json!({"action": "allow", "id": "ask-1"});
    for (method, body) in [("GET", None), ("POST", Some(allow.clone()))] {
        let response = console_request(&f, method, ROUTE, &[], body).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    assert!(
        !token_catalog().iter().any(|scope| scope.path == ROUTE),
        "an assistant's API token must not reach it"
    );
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let headers = [
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", login["csrf_token"].as_str().unwrap()),
    ];
    let status = value(
        console_request(&f, "GET", ROUTE, &headers, None).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(status["enabled"], false);
    let response = console_request(&f, "POST", ROUTE, &headers[..1], Some(allow.clone())).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "no CSRF token");
    let response = console_request(&f, "POST", ROUTE, &headers, Some(allow)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT, "nobody asked");
}

/// The console tells an outdated editor's save from any other refusal by the status and `reason`.
#[tokio::test]
async fn an_outdated_save_of_a_game_is_a_conflict() {
    let f = Fixture::new();
    signed_up(&f);
    let session = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        session["access_token"].as_str().unwrap()
    );
    let csrf = session["csrf_token"].as_str().unwrap().to_owned();
    let response = console_request(
        &f,
        "POST",
        "/api/apps",
        &[("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())],
        Some(json!({"name": "Gone", "uuid": "gone", "expected-revision": "old"})),
    )
    .await;
    let body = value(response, StatusCode::CONFLICT).await;
    assert_eq!(body["reason"], "deleted");
}

/// The console, an API caller, a device's settings and an app's: all save the word that 8.1.6
/// reads as On, and only the two words for it turn direct conversion on.
#[test]
fn direct_conversion_is_saved_as_one_word_at_every_level() {
    use butterpollo_config::config::{SwapChainChoice as Choice, VIRTUAL_DISPLAY_D3D12 as KEY};
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let send = |keys: &Value| {
        super::super::config::handle(&f.host, "PATCH", "/api/config", keys).unwrap();
        super::super::clients::handle(
            &f.host,
            "POST",
            "/api/clients/update",
            &json!({"uuid": client.uuid, "config_overrides": keys}),
        )
        .unwrap();
        let app = json!({
            "name": "Game",
            "cmd": "game.exe",
            "config-overrides": keys,
            "device-overrides": {(client.uuid.clone()): {"config-overrides": keys}},
        });
        super::super::apps::handle(&f.host, "POST", "/api/apps", &app).unwrap();
        let apps = f.host.apps.read().unwrap();
        let app = serde_json::to_value(apps.iter().rfind(|app| app.name == "Game")).unwrap();
        let device = f.host.paired.read().unwrap().clients[0].extra["config_overrides"].clone();
        [
            json!(f.host.config.read().unwrap().get(KEY, "")),
            device[KEY].clone(),
            app["config-overrides"][KEY].clone(),
            app["device-overrides"][&client.uuid]["config-overrides"][KEY].clone(),
        ]
    };
    for (sent, saved, choice) in [
        ("direct", "enable", Choice::Direct),
        ("enable", "enable", Choice::Direct),
        ("enabled", "enabled", Choice::On),
        ("true", "true", Choice::On),
        ("disabled", "disabled", Choice::Off),
        ("auto", "auto", Choice::Automatic),
    ] {
        assert_eq!(
            send(&json!({KEY: sent})),
            [saved; 4].map(Value::from),
            "{sent}"
        );
        let file = std::fs::read_to_string(&f.host.config_path).unwrap();
        assert!(
            file.contains(&format!("{KEY} = {saved}\n")),
            "{sent}: {file}"
        );
        let mut device = client.clone();
        device
            .extra
            .insert("config_overrides".into(), json!({KEY: sent}));
        for host in ["auto", "enable", "enabled", "disabled"] {
            let mut config = f.host.config.write().unwrap();
            config.values.insert(KEY.into(), host.into());
            drop(config);
            let launch = f.launch(device.clone(), Role::Stream);
            let config = butterpollo_stream::stream::effective_config(&f.host, &launch).unwrap();
            assert_eq!(Choice::of(&config), choice, "{sent} over {host}");
        }
    }
}

#[tokio::test]
async fn microphone_check_requires_local_session_and_csrf_before_opening_audio() {
    const ROUTE: &str = "/api/config/test-microphone";
    let f = Fixture::new();
    signed_up(&f);
    assert!(!token_catalog().iter().any(|scope| scope.path == ROUTE));
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let session = ("Cookie", cookie.as_str());
    for (headers, status) in [
        (vec![], StatusCode::UNAUTHORIZED),
        (
            vec![session, ("Forwarded", "for=192.0.2.1")],
            StatusCode::FORBIDDEN,
        ),
        (vec![session], StatusCode::BAD_REQUEST),
    ] {
        let response = console_request(&f, "POST", ROUTE, &headers, Some(json!({}))).await;
        assert_eq!(response.status(), status);
    }
}

#[tokio::test]
async fn startup_is_hidden_for_an_isolated_host_and_writes_need_csrf() {
    let f = Fixture::new();
    signed_up(&f);
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let headers = [("Cookie", cookie.as_str())];
    for route in ["/api/autostart", "/api/before-sign-in"] {
        let res = console_request(&f, "GET", route, &headers, None).await;
        assert_eq!(value(res, StatusCode::OK).await["enabled"], Value::Null);
        let body = json!({"enabled": false});
        let res = console_request(&f, "POST", route, &headers, Some(body)).await;
        let refused = value(res, StatusCode::BAD_REQUEST).await;
        assert!(refused["error"].as_str().unwrap().contains("CSRF"));
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn ask_for_password_rejects_remote_lan_and_basic_auth() {
    use axum::{Extension, body::Body, http::Request};
    use tower::ServiceExt;
    let f = Fixture::new();
    signed_up(&f);
    let session = log_in(&f).await;
    for (remote, basic, forwarded) in [
        (true, true, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut connection = f.connection(true);
        if remote {
            connection.peer = "192.168.1.50:54321".parse().unwrap();
        }
        let mut request =
            Request::post("/api/workstations").header(header::CONTENT_TYPE, "application/json");
        if forwarded {
            request = request.header("Forwarded", "for=192.0.2.1");
        }
        request = if basic {
            request.header(header::AUTHORIZATION, "Basic dXNlcjpwYXNzd29yZDE=")
        } else {
            request
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", session["access_token"].as_str().unwrap()),
                )
                .header("X-CSRF-Token", session["csrf_token"].as_str().unwrap())
        };
        let body = json!({"action":"repair", "repair_id":"ask_for_password"});
        let response = router(f.host.clone())
            .layer(Extension(connection))
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{remote} {basic} {forwarded}"
        );
    }
}
