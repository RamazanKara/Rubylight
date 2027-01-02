//! The HTTPS port without the protocol its devices stream with: the routes every paired device needs,
//! and what each request goes through.

pub mod clipboard;
mod pake;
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
    let routes = Router::new()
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
        .merge(more);
    served(h, routes)
}

/// `routes` as either port serves them: each request marked with the screen it comes from, and its
/// body limited to 1 MiB where the route says nothing else.
pub fn served(h: Shared, routes: Router<Shared>) -> Router {
    routes
        .layer(axum::middleware::map_request(mark_second_screen))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(h)
}

/// Returns true for HTTP/HTTPS paths that are hard-disabled inside a managed Linux seat (D6 / F1):
/// pairing happens only through the owner host, and privileged host-wide Native API / power actions
/// are forbidden inside a seat.
#[cfg(any(target_os = "linux", test))]
pub fn seat_contract_blocks_path(path: &str) -> bool {
    const BLOCKED: &[&str] = &[
        "/pair",
        "/unpair",
        "/pin",
        "/power-actions/v1",
        "/api/native/v1/power",
        "/api/native/v1/update",
        "/api/native/v1/wake",
        "/api/native/v1/workstation",
        "/api/native/v1/pairing",
        "/api/native/v1/seats",
    ];
    BLOCKED
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

/// Wraps a seat's HTTP/HTTPS router so pairing and privileged host routes return `403 Forbidden`.
#[cfg(any(target_os = "linux", test))]
pub fn harden_seat_router(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(
        |req: axum::extract::Request, next: axum::middleware::Next| async move {
            if seat_contract_blocks_path(req.uri().path()) {
                return axum::response::IntoResponse::into_response((
                    axum::http::StatusCode::FORBIDDEN,
                    "disabled inside a managed seat",
                ));
            }
            next.run(req).await
        },
    ))
}

/// Request parameter of Nightjar's Dual screen mode: `1` on every HTTPS request of a device's
/// second screen, its `/launch` and `/resume` included.
const SECOND_SCREEN: &str = "rlSecondScreen";
fn second_screen_query(query: Option<&str>) -> bool {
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
    async fn seat_contract_router_returns_403_for_pairing_and_privileged_routes_f1() {
        use tower::ServiceExt;
        let base = Router::new()
            .route("/serverinfo", get(|| async { "ok" }))
            .route("/pair", get(|| async { "pair" }))
            .route("/unpair", get(|| async { "unpair" }))
            .route("/power-actions/v1/sleep", get(|| async { "sleep" }))
            .route("/api/native/v1/power", get(|| async { "power" }))
            .route("/api/native/v1/update", get(|| async { "update" }))
            .route("/api/native/v1/wake", get(|| async { "wake" }))
            .route("/api/native/v1/workstation", get(|| async { "ws" }))
            .route("/api/native/v1/pairing", get(|| async { "pairing" }))
            .route("/api/native/v1/seats", get(|| async { "seats" }))
            .route("/api/native/v1/apps", get(|| async { "apps" }));
        let app = harden_seat_router(base);
        for blocked in [
            "/pair",
            "/unpair",
            "/power-actions/v1/sleep",
            "/api/native/v1/power",
            "/api/native/v1/update",
            "/api/native/v1/wake",
            "/api/native/v1/workstation",
            "/api/native/v1/pairing",
            "/api/native/v1/seats",
        ] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(blocked)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                res.status(),
                axum::http::StatusCode::FORBIDDEN,
                "{blocked} must return 403"
            );
        }
        for allowed in ["/serverinfo", "/api/native/v1/apps"] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(allowed)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                res.status(),
                axum::http::StatusCode::OK,
                "{allowed} must remain 200"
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
