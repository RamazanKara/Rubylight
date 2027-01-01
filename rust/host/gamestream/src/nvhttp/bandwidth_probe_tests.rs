//! `GET /bandwidth-probe`: paired clients only, bounded in size and rate, and never
//! while a stream runs or starts.
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Request},
};
use butterpollo_media_policy::bandwidth_probe as probe;
use butterpollo_session::session::Role;
use butterpollo_stream::{paired_https::probe::probe_refused, state::test_support::Fixture};
use tower::ServiceExt;

async fn get(f: &Fixture, paired: bool, query: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = router(f.host.clone(), true)
        .layer(Extension(f.connection(paired)))
        .oneshot(
            Request::builder()
                .uri(format!("{}{query}", probe::ROUTE))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, 2 * probe::MAX_BYTES as usize).await.unwrap();
    (parts.status, parts.headers, body.to_vec())
}

#[tokio::test]
async fn a_paired_client_gets_the_bytes_it_asked_for_and_waits_between_probes() {
    let f = Fixture::new();
    let (status, ..) = get(&f, false, "?bytes=65536").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "an unpaired client");
    let client = f.client(u32::MAX);

    for query in ["", "?bytes=65535", "?bytes=4194305", "?bytes=lots"] {
        let (status, ..) = get(&f, true, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }

    let (status, headers, body) = get(&f, true, "?bytes=1048576").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), 1 << 20);
    assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert!(headers.get(header::CONTENT_LENGTH).is_none(), "streamed");
    // Random bytes: no compression on the way shrinks them.
    let zeros = body.iter().filter(|&&b| b == 0).count();
    assert!(zeros < body.len() / 128, "{zeros} zero bytes");

    let (status, headers, _) = get(&f, true, "?bytes=65536").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "within the cooldown");
    let wait: u64 = headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=probe::COOLDOWN.as_secs()).contains(&wait), "{wait}");

    // A stream that runs or starts takes precedence, before the cooldown is checked.
    let session = f.session(client, Role::Stream);
    let (status, ..) = get(&f, true, "?bytes=65536").await;
    assert_eq!(status, StatusCode::CONFLICT);
    drop(session);
}

async fn pyrowave(f: &Fixture, paired: bool) -> (StatusCode, HeaderMap, usize) {
    let response = router(f.host.clone(), true)
        .layer(Extension(f.connection(paired)))
        .oneshot(
            Request::builder()
                .uri("/pyrowave-bandwidth-probe")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, 2 * probe::PYROWAVE_BYTES as usize)
        .await
        .unwrap();
    (parts.status, parts.headers, body.len())
}

#[tokio::test]
async fn the_pyrowave_probe_waits_for_streams_and_its_cooldown() {
    let f = Fixture::new();
    let (status, ..) = pyrowave(&f, false).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "an unpaired client");
    let client = f.client(u32::MAX);

    let (status, _, length) = pyrowave(&f, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(length, probe::PYROWAVE_BYTES as usize);

    let (status, headers, _) = pyrowave(&f, true).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "within the cooldown");
    let wait: u64 = headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (1..=probe::PYROWAVE.cooldown.as_secs()).contains(&wait),
        "{wait}"
    );
    // The other probe keeps its own cooldown and budget.
    let (status, ..) = get(&f, true, "?bytes=65536").await;
    assert_eq!(status, StatusCode::OK);

    // A stream that runs or starts takes precedence, before the cooldown is checked.
    let session = f.session(client, Role::Stream);
    let (status, _, length) = pyrowave(&f, true).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(length, "Stop streaming before testing bandwidth".len());
    drop(session);
}

#[tokio::test]
async fn second_screen_shares_the_devices_probe_cooldown() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let (status, ..) = get(&f, true, "?bytes=65536").await;
    assert_eq!(status, StatusCode::OK);
    // Asking with rlSecondScreen=1 (#screen2) must hit the same device's cooldown.
    let (status, ..) = get(&f, true, "?bytes=65536&rlSecondScreen=1").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    let (status, ..) = pyrowave(&f, true).await;
    assert_eq!(status, StatusCode::OK);
    let second = client.second_screen();
    assert!(
        probe_refused(
            &f.host,
            &f.host.pyrowave_probes,
            &second,
            probe::PYROWAVE_BYTES,
        )
        .is_some_and(|r| r.status() == StatusCode::TOO_MANY_REQUESTS)
    );
}
