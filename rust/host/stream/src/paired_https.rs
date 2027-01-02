//! The HTTPS port without the protocol its devices stream with: the routes every paired device needs,
//! and what each request goes through.

pub mod clipboard;
mod pake;
/// A local extension on Play pairing requests. It cannot be set by HTTP clients.
#[derive(Clone, Copy)]
pub struct NativePairing;

pub mod probe;
mod status;

use crate::{state::Shared, tls::Connection};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};
use rubylight_protocol::session_cipher::{PAKE_FINISH_PATH, PAKE_START_PATH};

/// The HTTPS port of `h`: the routes here and `more`, those of the native API and of each protocol
/// that streams.
pub fn router(h: Shared, more: Router<Shared>) -> Router {
    served(h, registered(|_| {}).merge(more))
}

/// Visit each concrete path as it is installed. The native parity test walks both
/// routers this way, including routes added after the test was written.
pub struct Routes<F> {
    router: Router<Shared>,
    visit: F,
}

impl<F: FnMut(&str)> Routes<F> {
    pub fn new(visit: F) -> Self {
        Self {
            router: Router::new(),
            visit,
        }
    }

    pub fn route(mut self, path: &str, methods: axum::routing::MethodRouter<Shared>) -> Self {
        (self.visit)(path);
        self.router = self.router.route(path, methods);
        self
    }

    pub fn finish(self) -> Router<Shared> {
        self.router
    }
}

#[cfg(feature = "test-support")]
pub fn registered_paths() -> Vec<String> {
    let mut paths = Vec::new();
    let _ = registered(|p| paths.push(p.to_owned()));
    paths
}

fn registered(visit: impl FnMut(&str)) -> Router<Shared> {
    Routes::new(visit)
        .route("/api/hardware-metrics", get(status::hardware_metrics))
        .route("/api/network-path", get(status::network_path))
        .route(crate::internet_play::ROUTE, get(status::internet_play))
        .route(
            butterpollo_media_policy::bandwidth_probe::ROUTE,
            get(probe::bandwidth_probe),
        )
        // Out-of-band clipboard blobs (>60 KiB PNGs / large file manifests) and
        // bidirectional OS clipboard file transfer routes (paired TLS only). Each
        // sets its own limit, above the 1 MiB below.
        .route(
            "/api/v1/clipboard/blob",
            post(clipboard::clipboard_blob_upload).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v1/clipboard/blob/{id}",
            get(clipboard::clipboard_blob_download),
        )
        .route(
            "/api/v1/file-transfer/{id}/{index}",
            get(clipboard::file_transfer_download),
        )
        .route(
            "/api/v1/file-transfer/chunk/{ticket}",
            post(clipboard::file_transfer_chunk_upload).layer(DefaultBodyLimit::disable()),
        )
        .route(PAKE_START_PATH, post(pake::pake_start))
        .route(PAKE_FINISH_PATH, post(pake::pake_finish))
        .finish()
}

/// `routes` as either port serves them: each request marked with the screen it comes from, and its
/// body limited to 1 MiB where the route says nothing else.
pub fn served(h: Shared, routes: Router<Shared>) -> Router {
    routes
        .layer(axum::middleware::map_request(mark_second_screen))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(h)
}

/// Body returned when a route is refused inside a managed Linux seat.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub const SEAT_DISABLED_BODY: &str = "disabled inside a managed seat";

/// Strict HTTP allowlist for a managed Linux seat (D6 / F1): ONLY `/serverinfo` so Nightjar can
/// discover the seat and read its ports. Pairing, unpairing, and every other path return `403`.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub const SEAT_HTTP_ALLOWED_PATHS: &[&str] = &["/serverinfo"];

/// Strict HTTPS allowlist for a managed Linux seat (D6 / F1): ONLY the routes a paired Nightjar
/// needs to stream from this seat. Everything else — including pairing, PAKE, power, updates,
/// files, folders, USB, displays, guests, workstation, hub, and any route added in the future —
/// fails closed with `403 Forbidden`.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub const SEAT_HTTPS_ALLOWED_PATHS: &[&str] = &[
    // Moonlight / GameStream streaming lifecycle & probes
    "/serverinfo",
    "/applist",
    "/launch",
    "/launch-paused",
    "/resume",
    "/cancel",
    "/cancel-game",
    "/appasset",
    "/bitrate",
    "/api/abr/capabilities",
    "/pyrowave-bandwidth-probe",
    "/pyrowave-udp-probe",
    "/actions/clipboard",
    // Paired HTTPS stream status, bandwidth probe, and clipboard blob upload
    "/api/hardware-metrics",
    "/api/network-path",
    butterpollo_media_policy::bandwidth_probe::ROUTE,
    "/api/v1/clipboard/blob",
    // Native API v1: read-only seat capabilities/library/session and stream lifecycle only
    "/api/native/v1/capabilities",
    "/api/native/v1/library",
    "/api/native/v1/session",
    "/api/native/v1/session/disconnect",
    "/api/native/v1/session/end",
    "/api/native/v1/session/auto-rate-check",
    "/api/native/v1/session/continue-here",
    "/api/native/v1/session/close-game",
    "/api/native/v1/session/quit-game",
    "/api/native/v1/session/couch-menu",
];

/// Returns true iff `path` is explicitly allowed on a managed seat's HTTP port.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub fn seat_http_allows_path(path: &str) -> bool {
    SEAT_HTTP_ALLOWED_PATHS.contains(&path)
}

/// Returns true iff `path` is explicitly allowed on a managed seat's HTTPS port.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub fn seat_https_allows_path(path: &str) -> bool {
    if SEAT_HTTPS_ALLOWED_PATHS.contains(&path) {
        return true;
    }
    // Parameterized single-segment clipboard blob download: `/api/v1/clipboard/blob/{id}`.
    if let Some(id) = path.strip_prefix("/api/v1/clipboard/blob/") {
        return !id.is_empty() && !id.contains('/') && id != "." && id != "..";
    }
    false
}

/// Default-deny wrapper for a seat's plain HTTP router: only `seat_http_allows_path` passes;
/// everything else returns `403 Forbidden`.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub fn harden_seat_http_router(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(
        |req: axum::extract::Request, next: axum::middleware::Next| async move {
            if !seat_http_allows_path(req.uri().path()) {
                return axum::response::IntoResponse::into_response((
                    axum::http::StatusCode::FORBIDDEN,
                    SEAT_DISABLED_BODY,
                ));
            }
            next.run(req).await
        },
    ))
}

/// Default-deny wrapper for a seat's HTTPS router: only `seat_https_allows_path` passes;
/// everything else (including future routes added anywhere in the host) returns `403 Forbidden`.
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub fn harden_seat_https_router(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(
        |req: axum::extract::Request, next: axum::middleware::Next| async move {
            if !seat_https_allows_path(req.uri().path()) {
                return axum::response::IntoResponse::into_response((
                    axum::http::StatusCode::FORBIDDEN,
                    SEAT_DISABLED_BODY,
                ));
            }
            next.run(req).await
        },
    ))
}

/// Test helper so host-level route audits can exercise real Axum routers without adding `axum`
/// or `tower` as direct dependencies of `butterpollo`.
#[cfg(any(test, feature = "test-support"))]
pub async fn test_seat_route_response(router: Router, method: &str, path: &str) -> (u16, String) {
    use tower::ServiceExt;
    let res = router
        .oneshot(
            axum::http::Request::builder()
                .method(method)
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status().as_u16();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// Request parameter of Nightjar's Dual screen mode: `1` on every HTTPS request of a device's
/// second screen, its `/launch` and `/resume` included.
const SECOND_SCREEN: &str = "rlSecondScreen";
pub fn second_screen_query(query: Option<&str>) -> bool {
    query.is_some_and(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .any(|(key, value)| key == SECOND_SCREEN && value == "1")
    })
}
/// Marks the request of a device's second screen on its [`Connection`], before any handler
/// resolves the sender.
pub async fn mark_second_screen(mut request: axum::extract::Request) -> axum::extract::Request {
    let second_screen = second_screen_query(request.uri().query());
    if let Some(connection) = request.extensions_mut().get_mut::<Connection>() {
        connection.second_screen = second_screen;
    }
    request
}

#[cfg(test)]
mod routes_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn seat_contract_router_is_strict_default_deny_allowlist_f1() {
        let base = Router::new()
            .route("/serverinfo", get(|| async { "ok" }))
            .route("/applist", get(|| async { "ok" }))
            .route("/pair", get(|| async { "pair" }))
            .route("/unpair", get(|| async { "unpair" }))
            .route("/access/v1/pake/start", post(|| async { "pake" }))
            .route("/power-actions/v1/sleep", post(|| async { "sleep" }))
            .route("/api/v1/clipboard/blob/{id}", get(|| async { "blob" }))
            .route("/api/native/v1/capabilities", get(|| async { "caps" }))
            .route("/api/native/v1/files", get(|| async { "files" }))
            .route("/api/native/v1/future-unlisted", get(|| async { "future" }));
        let http = harden_seat_http_router(base.clone());
        let https = harden_seat_https_router(base);

        // HTTP allows ONLY /serverinfo; everything else (even /applist or future routes) is 403.
        assert_eq!(
            test_seat_route_response(http.clone(), "GET", "/serverinfo").await,
            (200, "ok".into())
        );
        for blocked in [
            "/applist",
            "/pair",
            "/unpair",
            "/api/native/v1/capabilities",
            "/api/native/v1/future-unlisted",
        ] {
            assert_eq!(
                test_seat_route_response(http.clone(), "GET", blocked).await,
                (403, SEAT_DISABLED_BODY.into()),
                "HTTP {blocked} must return 403"
            );
        }

        // HTTPS allows explicit streaming routes & single-segment clipboard blob download; denies all else.
        for allowed in [
            "/serverinfo",
            "/applist",
            "/api/native/v1/capabilities",
            "/api/v1/clipboard/blob/abc123",
        ] {
            assert_eq!(
                test_seat_route_response(https.clone(), "GET", allowed)
                    .await
                    .0,
                200,
                "HTTPS {allowed} must remain 200"
            );
        }
        for (method, blocked) in [
            ("GET", "/pair"),
            ("GET", "/unpair"),
            ("POST", "/access/v1/pake/start"),
            ("POST", "/power-actions/v1/sleep"),
            ("GET", "/api/native/v1/files"),
            ("GET", "/api/native/v1/future-unlisted"),
            ("GET", "/api/v1/clipboard/blob/.."),
            ("GET", "/api/v1/clipboard/blob/a/b"),
        ] {
            assert_eq!(
                test_seat_route_response(https.clone(), method, blocked).await,
                (403, SEAT_DISABLED_BODY.into()),
                "HTTPS {method} {blocked} must return 403"
            );
        }
    }

    #[test]
    fn only_rl_second_screen_1_marks_a_request_of_the_second_screen() {
        for (query, second) in [
            (None, false),
            (Some(""), false),
            (Some("bitrate=1"), false),
            (Some("rlSecondScreen=0"), false),
            (Some("rlSecondScreen=true"), false),
            (Some("xrlSecondScreen=1"), false),
            (Some("rlSecondScreen=1"), true),
            (Some("appid=1&rlSecondScreen=1&rikeyid=2"), true),
            (Some("rlSecondScreen=%31"), true),
        ] {
            assert_eq!(second_screen_query(query), second, "{query:?}");
        }
    }
}
