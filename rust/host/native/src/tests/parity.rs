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
        "/change",
        axum::routing::post(
            move || async move { count.fetch_add(1, Ordering::Relaxed).to_string() },
        ),
    );
    let (h, client) = setup_with(&f, routes);
    let addr = h.endpoint.local_addr().unwrap();
    let (c, _urgent, hello) = connect(addr, &client).await;
    let change = request("POST", "/change", b"{}".to_vec(), 42);
    let answer = c.request(&change, 32).await.unwrap();
    assert_eq!(answer.status, 200);
    c.close(close::DONE);
    let (c, _urgent, again) = connect(addr, &client).await;
    assert_eq!(hello.run, again.run);
    assert_eq!(c.request(&change, 32).await.unwrap(), answer);
    for changed in [
        request("POST", "/other", b"{}".to_vec(), 42),
        request("POST", "/change", b"[]".to_vec(), 42),
    ] {
        assert_eq!(c.request(&changed, 32).await.unwrap().status, 409);
    }
    let status = Request {
        method: method::OPERATION,
        json: b"{}".to_vec(),
        operation: 42,
        ..Default::default()
    };
    assert_eq!(c.request(&status, 0).await.unwrap().status, 200);
    f.host.paired.write().unwrap().clients[0].perm = 1;
    assert_eq!(c.request(&change, 32).await.unwrap().status, 403);
    assert_eq!(c.request(&status, 0).await.unwrap().status, 403);
    assert_eq!(effects.load(Ordering::Relaxed), 1);
}
