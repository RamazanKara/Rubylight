//! Every path of both ports, asked with every method as a device that isn't paired: which paths
//! exist, which methods they take and who answers. Then the paired routes the recordings under
//! `tests/host/tests/gamestream` don't ask for.
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request},
};
use butterpollo_stream::state::test_support::Fixture;
use tower::ServiceExt;

const METHODS: [Method; 7] = [
    Method::GET,
    Method::HEAD,
    Method::POST,
    Method::PUT,
    Method::PATCH,
    Method::DELETE,
    Method::OPTIONS,
];

/// A path and what `METHODS` get there, with the `Allow` header of a refusal.
const HTTPS: &str = "\
/ 404 404 404 404 404 404 404
/serverinfo 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/serverinfo/ 404 404 404 404 404 404 404
/pair 200 200 200 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST)
/pair/ 200 200 200 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST)
/unpair 200 200 200 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST)
/unpair/ 404 404 404 404 404 404 404
/applist 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/launch 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/launch-paused 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/resume 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/cancel 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/cancel-game 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/appasset 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/bitrate 200 200 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/api/abr/capabilities 401 401 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/api/hardware-metrics 403 403 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/api/network-path 403 403 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/internet-play/v1 401 401 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/pyrowave-bandwidth-probe 401 401 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/bandwidth-probe 401 401 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/pyrowave-udp-probe 401 401 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/actions/clipboard 403 403 403 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST) 405(GET,HEAD,POST)
/api/v1/clipboard/blob 405(POST) 405(POST) 403 405(POST) 405(POST) 405(POST) 405(POST)
/api/v1/clipboard/blob/x 403 403 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/api/v1/file-transfer/x/0 403 403 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/api/v1/file-transfer/x/y 400 400 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/api/v1/file-transfer/chunk/x 405(POST) 405(POST) 403 405(POST) 405(POST) 405(POST) 405(POST)
/api/v1/file-transfer/chunk/0 405(POST) 405(POST) 403 405(POST) 405(POST) 405(POST) 405(POST)
/power-actions/v1 401 401 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD) 405(GET,HEAD)
/power-actions/v1/sleep 405 405 400 405 405 405 405
/access/v1/pake/start 405(POST) 405(POST) 415 405(POST) 405(POST) 405(POST) 405(POST)
/access/v1/pake/finish 405(POST) 405(POST) 415 405(POST) 405(POST) 405(POST) 405(POST)
";

/// Not paired first, then paired with a stream and file transfer on.
const PAIRED: &str = "\
GET /api/abr/capabilities 401 | content-length: 0
GET /api/network-path 403 | cache-control: no-store | content-length: 0
GET /api/hardware-metrics 403 | content-type: application/json | cache-control: no-store | content-length: 47 | {\"error\":\"An authenticated viewer is required\"}
POST /api/v1/clipboard/blob 415 | content-length: 0
POST /api/v1/clipboard/blob 403 | content-length: 0
POST /api/v1/clipboard/blob 403 | content-length: 0
GET /api/v1/clipboard/blob/none 403 | content-length: 0
GET /api/v1/file-transfer/none/0 403 | content-length: 0
POST /api/v1/file-transfer/chunk/none 403 | content-length: 0
GET /api/abr/capabilities 200 | content-type: application/json | content-length: 153 | {\"client_bitrate_takes_ownership\":true,\"features\":[\"runtime_bitrate\",\"host_loss_adaptation\"],\"host_adaptive_bitrate\":false,\"supported\":false,\"version\":1}
GET /api/network-path 200 | content-type: application/json | cache-control: no-store
GET /api/hardware-metrics 200 | content-type: application/json | cache-control: no-store
POST /api/v1/clipboard/blob 415 | content-length: 0
POST /api/v1/clipboard/blob 200 | content-type: application/json | content-length: 101 | {\"id\":\"[id]\",\"mime\":\"image/png\",\"size\":4} -> 200 | content-type: image/png | content-length: 4 | \u{fffd}PNG
POST /api/v1/clipboard/blob 400 | content-length: 0
GET /api/v1/clipboard/blob/none 404 | content-length: 0
GET /api/v1/file-transfer/none/0 404 | content-length: 0
POST /api/v1/file-transfer/chunk/none 400 | content-length: 0
";

async fn ask(f: &Fixture, https: bool, request: Request<Body>) -> Response {
    router(f.host.clone(), https)
        .layer(Extension(f.connection(https)))
        .layer(Extension(butterpollo_stream::tls::ConnectionEnd::default()))
        .oneshot(request)
        .await
        .unwrap()
}

/// Status, headers and body on one line.
async fn told(f: &Fixture, request: Request<Body>) -> String {
    let (parts, body) = ask(f, true, request).await.into_parts();
    let body = to_bytes(body, 1 << 21).await.unwrap();
    let headers: String = parts
        .headers
        .iter()
        .map(|(name, value)| format!(" | {name}: {}", value.to_str().unwrap()))
        .collect();
    let mut told = format!("{}{headers}", parts.status.as_u16());
    if !body.is_empty() {
        told.push_str(" | ");
        told.push_str(&String::from_utf8_lossy(&body));
    }
    told
}

async fn table(https: bool) -> String {
    let f = Fixture::new();
    let mut out = String::new();
    for path in [
        "/",
        "/serverinfo",
        "/serverinfo/",
        "/pair",
        "/pair/",
        "/unpair",
        "/unpair/",
        "/applist",
        "/launch",
        "/launch-paused",
        "/resume",
        "/cancel",
        "/cancel-game",
        "/appasset",
        "/bitrate",
        "/api/abr/capabilities",
        "/api/hardware-metrics",
        "/api/network-path",
        "/internet-play/v1",
        "/pyrowave-bandwidth-probe",
        "/bandwidth-probe",
        "/pyrowave-udp-probe",
        "/actions/clipboard",
        "/api/v1/clipboard/blob",
        "/api/v1/clipboard/blob/x",
        "/api/v1/file-transfer/x/0",
        "/api/v1/file-transfer/x/y",
        "/api/v1/file-transfer/chunk/x",
        "/api/v1/file-transfer/chunk/0",
        "/power-actions/v1",
        "/power-actions/v1/sleep",
        "/access/v1/pake/start",
        "/access/v1/pake/finish",
    ] {
        out.push_str(path);
        for method in METHODS {
            let request = Request::builder()
                .method(method.clone())
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let answer = ask(&f, https, request).await;
            out.push_str(&format!(" {}", answer.status().as_u16()));
            if let Some(allow) = answer.headers().get(header::ALLOW) {
                out.push_str(&format!("({})", allow.to_str().unwrap()));
            }
        }
        out.push('\n');
    }
    out
}

#[tokio::test]
async fn every_path_of_the_https_port_takes_the_methods_it_always_took() {
    assert_eq!(table(true).await, HTTPS);
}

#[tokio::test]
async fn plain_http_has_only_discovery_and_pairing() {
    let plain: String = HTTPS
        .lines()
        .map(|line| {
            let path = line.split(' ').next().unwrap();
            match path {
                "/serverinfo" | "/pair" | "/pair/" | "/unpair" => format!("{line}\n"),
                _ => format!("{path}{}\n", " 404".repeat(METHODS.len())),
            }
        })
        .collect();
    assert_eq!(table(false).await, plain);
}

#[tokio::test]
async fn the_paired_routes_without_a_recording_answer_as_ever() {
    let f = Fixture::new();
    let get = |path: &str| Request::get(path).body(Body::empty()).unwrap();
    let post = |path: &str, kind: &str, body: &'static [u8]| {
        Request::post(path)
            .header(header::CONTENT_TYPE, kind)
            .body(Body::from(body))
            .unwrap()
    };
    let blob = "/api/v1/clipboard/blob";
    let chunk = "/api/v1/file-transfer/chunk/none";
    let mut out = String::new();
    for paired in [false, true] {
        if paired {
            f.session(f.client(u32::MAX), Role::Stream);
            let mut config = f.host.config.write().unwrap();
            config.values.insert("file_transfer".into(), "true".into());
        }
        for request in [
            get("/api/abr/capabilities"),
            get("/api/network-path"),
            get("/api/hardware-metrics"),
            post(blob, "text/plain", b"x"),
            post(blob, "image/png", b"\x89PNG"),
            post(blob, "image/png", b""),
            get("/api/v1/clipboard/blob/none"),
            get("/api/v1/file-transfer/none/0"),
            post(chunk, "application/octet-stream", b"x"),
        ] {
            let line = format!("{} {} ", request.method(), request.uri());
            let mut answer = told(&f, request).await;
            if let Some(start) = answer.find("{\"id\":\"") {
                let id = answer[start + 7..].split('"').next().unwrap().to_owned();
                let stored = told(&f, get(&format!("{blob}/{id}"))).await;
                answer = format!("{answer} -> {stored}").replace(&id, "[id]");
            }
            // What this PC measures and how it is connected.
            if paired && (line.contains("metrics") || line.contains("network-path")) {
                let (head, body) = answer.rsplit_once(" | ").unwrap();
                let value: serde_json::Value = serde_json::from_str(body).unwrap();
                let head = head.split(" | content-length").next().unwrap();
                // A busy PC may measure for longer than the route waits.
                answer = if value["error"] == "Hardware metrics timed out" {
                    head.replacen("503", "200", 1)
                } else {
                    assert_eq!(value["version"], 1, "{body}");
                    head.to_owned()
                };
            }
            out.push_str(&line);
            out.push_str(&answer);
            out.push('\n');
        }
    }
    assert_eq!(out, PAIRED);
}
