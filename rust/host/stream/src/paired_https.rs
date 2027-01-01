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
