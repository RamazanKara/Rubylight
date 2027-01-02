//! Exercise the real, registered paired routes through the HTTPS service and a QUIC loopback.
use super::*;
use axum::body::to_bytes;
use butterpollo_session::{
    invites::{self, InvitedGuest},
    multiclient::Permission,
};
use rubylight_native::wire::route::{HEADERS, MAX_BYTES, RouteAnswer, RouteRequest};
use rubylight_protocol::session_cipher::PAKE_FINISH_PATH;

pub(super) fn role_fixture(role: &str) -> Fixture {
    let f = Fixture::new();
    f.client(match role {
        "owner" => u32::MAX,
        "guest" => invites::device_permission(Permission::View),
        // A disabled or completely unpaired device gets no ROUTE at all. Give this
        // device no API privilege, only a controller bit so its pairing is live.
        "restricted" => 1,
        _ => unreachable!(),
    });
    {
        let extra = &mut f.host.paired.write().unwrap().clients[0].extra;
        match role {
            "owner" => {
                extra.insert("host_control".into(), json!(true));
            }
            "guest" => {
                extra.insert(
                    invites::MARKER.into(),
                    InvitedGuest {
                        until: u64::MAX,
                        permission: Permission::View,
                    }
                    .marker(),
                );
            }
            _ => {}
        }
    }
    f
}

fn example(path: &str) -> String {
    let mut target = String::new();
    for piece in path.split('/').skip(1) {
        target.push('/');
        target.push_str(if piece.starts_with('{') {
            "invalid"
        } else {
            piece
        });
    }
    target.push_str("?bytes=0");
    target
}

pub(super) fn request(verb: &str, target: &str, body: Vec<u8>, op: u64) -> Request {
    let meta = RouteRequest {
        verb: verb.into(),
        target: target.into(),
        kind: Some("application/json".into()),
        bytes: body.len() as u64,
        headers: vec![],
    };
    Request {
        method: method::ROUTE,
        operation: op,
        json: meta.encode().unwrap().into_bytes(),
        body,
    }
}

#[tokio::test]
async fn registered_routes_match_https_for_owner_guest_and_restricted_device() {
    let mut paths = native_api::registered_paths();
    paths.extend(paired_https::registered_paths());
    assert!(paths.iter().any(|p| p == "/api/native/v1/capabilities"));
    assert!(paths.iter().any(|p| p == PAKE_START_PATH));
    for role in ["owner", "guest", "restricted"] {
        let f = role_fixture(role);
        // The hub includes a new wall-clock timestamp in every reply. Capture its
        // actual HTTPS response before encoding, so no field or byte needs masking.
        let (tx, mut captured) = tokio::sync::mpsc::channel(1);
        let routes = native_api::router().layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let tx = tx.clone();
                async move {
                    let clock =
                        req.uri().path() == "/api/native/v1/hub/snapshot" && req.method() == "GET";
                    let response = next.run(req).await;
                    if !clock {
                        return response;
                    }
                    let (parts, body) = response.into_parts();
                    let bytes = to_bytes(body, MAX_BYTES as usize).await.unwrap();
                    tx.send(bytes.clone()).await.unwrap();
                    axum::response::Response::from_parts(parts, Body::from(bytes))
                }
            },
        ));
        let (h, client) = setup_with(&f, routes);
        let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
        let https = paired_https::router(f.host.clone(), native_api::router());
        let mut operation = 0;
        for path in &paths {
            let target = example(path);
            for verb in ["GET", "POST", "PUT", "DELETE"] {
                // PAKE uses its own methods before pairing and never the paired ROUTE.
                if verb == "POST" && matches!(path.as_str(), PAKE_START_PATH | PAKE_FINISH_PATH) {
                    continue;
                }
                if rubylight_native::routes::lookup(verb, &target).is_none() {
                    if path == "/api/native/v1/dvr/clips/{id}/content" {
                        let head = json!({"verb":verb,"target":target,"bytes":0});
                        assert_eq!(
                            route::request_limit(&serde_json::to_vec(&head).unwrap()),
                            Err(close::USE_FILE)
                        );
                        continue;
                    }
                    let refused = request(verb, &target, vec![], 1);
                    assert!(
                        c.request(&refused, 32).await.is_err(),
                        "{role} {verb} {path}"
                    );
                    continue;
                }
                // Malformed input for changes, including every power action. No valid token,
                // file name, game target or other effect can escape this isolated fixture.
                let body = if verb == "GET" { vec![] } else { vec![b'!'] };
                let incoming = Http::builder()
                    .method(verb)
                    .uri(&target)
                    .extension(f.connection(true))
                    .extension(tls::ConnectionEnd::default())
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::CONTENT_LENGTH, body.len())
                    .body(Body::from(body.clone()))
                    .unwrap();
                let (parts, expected) = https.clone().oneshot(incoming).await.unwrap().into_parts();
                let expected = to_bytes(expected, MAX_BYTES as usize).await.unwrap();
                operation += 1;
                let call = request(verb, &target, body, operation);
                let actual = c
                    .request(&call, MAX_BYTES as usize)
                    .await
                    .unwrap_or_else(|e| panic!("{role} {verb} {path}: {e}"));
                let meta = RouteAnswer::decode(&actual.json).unwrap();
                let expected = if path == "/api/native/v1/hub/snapshot" && verb == "GET" {
                    captured.try_recv().unwrap()
                } else {
                    expected
                };
                assert_eq!(actual.status, parts.status.as_u16(), "{role} {verb} {path}");
                assert!(
                    expected.as_ref() == actual.body,
                    "{role} {verb} {path}: different bodies ({} and {} bytes)",
                    expected.len(),
                    actual.body.len()
                );
                let field = |name: &str| parts.headers.get(name).map(|h| h.to_str().unwrap());
                assert_eq!(
                    meta.kind.as_deref(),
                    field("content-type"),
                    "{role} {verb} {path}"
                );
                for name in HEADERS {
                    assert_eq!(
                        meta.headers
                            .iter()
                            .find(|(k, _)| *k == name)
                            .map(|(_, v)| v.as_str()),
                        field(name),
                        "{role} {verb} {path} {name}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn repeated_changes_bind_the_device_body_target_and_rights_across_reconnect() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let f = role_fixture("owner");
    let effects = Arc::new(AtomicUsize::new(0));
    let count = effects.clone();
    let routes = Router::new().route(
        "/api/native/v1/session/close-game",
        axum::routing::post(
            move || async move { count.fetch_add(1, Ordering::Relaxed).to_string() },
        ),
    );
    let (h, client) = setup_with(&f, routes);
    let addr = h.endpoint.local_addr().unwrap();
    let (c, _urgent, hello) = connect(addr, &client).await;
    let change = request(
        "POST",
        "/api/native/v1/session/close-game",
        b"{}".to_vec(),
        42,
    );
    let answer = c.request(&change, 32).await.unwrap();
    assert_eq!(answer.status, 200);
    c.close(close::DONE);
    let (c, _urgent, again) = connect(addr, &client).await;
    assert_eq!(hello.run, again.run);
    assert_eq!(c.request(&change, 32).await.unwrap(), answer);
    for changed in [
        request(
            "POST",
            "/api/native/v1/session/restore-pc",
            b"{}".to_vec(),
            42,
        ),
        request(
            "POST",
            "/api/native/v1/session/close-game",
            b"[]".to_vec(),
            42,
        ),
    ] {
        assert_eq!(c.request(&changed, 32).await.unwrap().status, 409);
    }
    let status = Request {
        method: method::OPERATION,
        json: b"{}".to_vec(),
        operation: 42,
        ..Default::default()
    };
    let recovered = c.request(&status, 32).await.unwrap();
    assert_eq!(recovered.status, 200);
    assert_eq!(recovered.body, answer.body);
    let mut screen = status.clone();
    screen.json = br#"{"second_screen":true}"#.to_vec();
    assert_eq!(c.request(&screen, 32).await.unwrap().status, 403);
    let second = super::second_device(&f);
    let (other, _other_urgent, _) = connect(addr, &second).await;
    assert_eq!(other.request(&status, 32).await.unwrap().status, 404);
    assert_eq!(other.request(&change, 32).await.unwrap().body, b"1");
    assert_eq!(other.request(&status, 32).await.unwrap().body, b"1");
    assert_eq!(c.request(&status, 32).await.unwrap().body, b"0");
    f.host.paired.write().unwrap().clients[0].perm = 1;
    assert_eq!(c.request(&change, 32).await.unwrap().status, 403);
    assert_eq!(c.request(&status, 0).await.unwrap().status, 403);
    assert_eq!(effects.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn hub_conditions_and_the_conflicting_revision_round_trip() {
    fn conditional(mut call: Request, name: &'static str, value: &str) -> Request {
        let mut meta = RouteRequest::decode(&call.json).unwrap();
        meta.headers.push((name, value.into()));
        call.json = meta.encode().unwrap().into_bytes();
        call
    }
    fn header(answer: &Answer, name: &str) -> String {
        RouteAnswer::decode(&answer.json)
            .unwrap()
            .headers
            .into_iter()
            .find(|(key, _)| *key == name)
            .unwrap()
            .1
    }
    let f = role_fixture("owner");
    let artwork = f.host.directory.join("conditional.png");
    std::fs::write(
        &artwork,
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x02X\x00\x00\x03\x84\x08\x06\0\0\0",
    )
    .unwrap();
    let app = {
        let mut apps = f.host.apps.write().unwrap();
        apps[0].extra.insert("image-path".into(), json!(artwork));
        apps[0].id()
    };
    let ready = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (begin, finish) = (ready.clone(), release.clone());
    let routes = native_api::router().layer(axum::middleware::from_fn(
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let (begin, finish) = (begin.clone(), finish.clone());
            async move {
                let response = next.run(req).await;
                if response.status() == 201 {
                    begin.notify_one();
                    finish.notified().await;
                }
                response
            }
        },
    ));
    let (h, client) = setup_with(&f, routes);
    let addr = h.endpoint.local_addr().unwrap();
    let (c, _urgent, hello) = connect(addr, &client).await;
    let snapshot = request("GET", "/api/native/v1/hub/snapshot", vec![], 0);
    let first = c.request(&snapshot, 1 << 20).await.unwrap();
    assert_eq!(first.status, 200);
    assert!(!first.body.is_empty());
    let cached = conditional(snapshot, "if-none-match", &header(&first, "etag"));
    let same = c.request(&cached, 1 << 20).await.unwrap();
    assert_eq!(same.status, 304);
    assert!(same.body.is_empty());

    // Covers now travel on the bulk FILE stream rather than ordinary ROUTE.
    let cover_target = format!("/api/native/v1/hub/covers/{app}");
    assert!(
        c.request(&request("GET", &cover_target, vec![], 0), 1 << 20)
            .await
            .is_err()
    );
    let bulk_conn =
        Connection::new(client.connect(addr, "localhost").unwrap().await.unwrap()).unwrap();
    let _bulk_urgent = bulk_conn.bind_bulk(&c, hello.run).await.unwrap();
    let mut cover = bulk_conn
        .file(&RouteRequest {
            verb: "GET".into(),
            target: cover_target.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let rubylight_native::file::Response::Answer(status, answer) = cover.response().await.unwrap()
    else {
        panic!("expected cover answer");
    };
    assert_eq!(status, 200);
    let etag = answer
        .headers
        .into_iter()
        .find(|(key, _)| *key == "etag")
        .unwrap()
        .1;
    let mut buf = [0u8; 4096];
    let mut total = 0usize;
    while let Some(n) = cover.read(&mut buf).await.unwrap() {
        total += n;
    }
    assert!(total > 0);
    let mut cached_cover = bulk_conn
        .file(&RouteRequest {
            verb: "GET".into(),
            target: cover_target,
            headers: vec![("if-none-match", etag)],
            ..Default::default()
        })
        .await
        .unwrap();
    let rubylight_native::file::Response::Answer(status, _) =
        cached_cover.response().await.unwrap()
    else {
        panic!("expected 304 cover answer");
    };
    assert_eq!(status, 304);
    assert!(cached_cover.read(&mut buf).await.unwrap().is_none());
    drop(_bulk_urgent);
    drop(bulk_conn);
    let save = |name: &str, revision: u64, operation: u64| {
        conditional(
            request(
                "PUT",
                "/api/native/v1/hub/profiles/p1",
                serde_json::to_vec(&json!({"scope":"device","name":name})).unwrap(),
                operation,
            ),
            "if-match",
            &format!("\"{revision}\""),
        )
    };
    let lost = c.clone();
    let first = tokio::spawn(async move { lost.request(&save("Mine", 0, 10), 1 << 20).await });
    timeout(Duration::from_secs(5), ready.notified())
        .await
        .unwrap();
    c.close(close::DONE);
    assert!(first.await.unwrap().is_err());
    release.notify_one();
    let (c, _urgent, _) = connect(addr, &client).await;
    // The first save was accepted, but no bytes of its answer got to the client.
    let created = c.request(&save("Mine", 0, 10), 1 << 20).await.unwrap();
    assert_eq!(created.status, 201);
    assert_eq!(header(&created, "etag"), "\"1\"");
    assert_eq!(
        c.request(&save("Mine", 1, 10), 1 << 20)
            .await
            .unwrap()
            .status,
        409
    );
    for revision in [0, 7] {
        let stale = c
            .request(&save("Changed", revision, 11 + revision), 1 << 20)
            .await
            .unwrap();
        assert_eq!(stale.status, 409);
        assert_eq!(header(&stale, "x-hub-current-revision"), "1");
    }
    let updated = c.request(&save("Changed", 1, 20), 1 << 20).await.unwrap();
    assert_eq!(updated.status, 200);
    assert_eq!(header(&updated, "etag"), "\"2\"");
    // A forged, non-allowlisted field cannot be dropped and the write run anyway.
    let mut invalid = save("Unexpected", 2, 21);
    let mut meta: Value = serde_json::from_slice(&invalid.json).unwrap();
    meta["headers"]["if-modified-since"] = json!("unsupported");
    invalid.json = serde_json::to_vec(&meta).unwrap();
    assert!(c.request(&invalid, 1 << 20).await.is_err());
    assert_eq!(
        c.request(&save("Allowed", 2, 21), 1 << 20)
            .await
            .unwrap()
            .status,
        200
    );
}

#[tokio::test]
async fn all_changes_require_a_number_and_bulk_is_refused_before_buffering() {
    let f = role_fixture("owner");
    let (h, client) = setup(&f);
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    for (verb, path) in [
        ("PUT", "/api/native/v1/hub/profiles/one"),
        ("POST", "/api/native/v1/audio/settings"),
        ("POST", "/api/native/v1/radeon/settings"),
        ("POST", "/api/native/v1/session/auto-rate-check"),
    ] {
        assert_eq!(
            c.request(&request(verb, path, vec![], 0), 32)
                .await
                .unwrap()
                .status,
            400
        );
    }
    for path in [
        "/api/native/v1/files",
        "/api/native/v1/folders/one/entries",
        "/api/native/v1/folders/one/content",
        "/api/v1/clipboard/blob",
        "/api/v1/file-transfer/chunk/one",
    ] {
        for verb in ["GET", "POST", "PUT"] {
            assert_eq!(
                route::request_limit(&request(verb, path, vec![], 1).json),
                Err(close::NOT_ALLOWED)
            );
        }
    }
    let too_large = request(
        "POST",
        "/api/native/v1/session/end",
        vec![0; (256 << 10) + 1],
        5,
    );
    assert!(c.request(&too_large, 32).await.is_err());
}
