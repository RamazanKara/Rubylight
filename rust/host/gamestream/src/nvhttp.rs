//! GameStream/Moonlight HTTP and HTTPS API routing, pairing, serverinfo, and app launch handlers.

use anyhow::{Context, Result, bail};
use butterpollo_stream::{
    state::{Launch, PendingPin, Shared},
    tls::Connection,
};
#[cfg(not(any(test, feature = "test-support")))]
use butterpollo_win_display::display::virtual_display_available;
#[cfg(any(test, feature = "test-support"))]
fn virtual_display_available() -> bool {
    false
}
use axum::{
    Extension, Router,
    body::Bytes,
    extract::{Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use butterpollo_crypto::{crypto, pairing::Pairing};
use butterpollo_session::{
    remote::{self, Control},
    session::Role,
    state::{Client, device_uuid},
};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{clipboard, router, router_with};

mod clipboard_route;
pub(crate) mod launch;
pub(crate) mod launch_steps;
#[cfg(any(test, feature = "test-support"))]
pub mod pairing;
#[cfg(not(any(test, feature = "test-support")))]
mod pairing;
mod probe;
mod quit;
mod serverinfo;
mod state;

use butterpollo_stream::{
    app_list::{self, CoverFormat, CoverRefusal, ListSteps, Listed},
    device_access::{
        CLIENT_ACCESS_ENDED, VIEW, authenticated, authenticated_viewer, comes_back, end_device,
        note_client_agent, paired_connection, pairing_refusal, release_device, remote_owner,
        same_device,
    },
    launch::{LaunchRefusal, STARTUP_CODEC_WAIT, names_game, remote_game},
    quit::{QUIT_REFUSED, QuitTarget, game_target},
};
use clipboard_route::*;
#[cfg(any(test, feature = "test-support"))]
pub use clipboard_route::{clipboard_client, clipboard_write};
#[cfg(any(test, feature = "test-support"))]
pub use launch::start;
use launch::*;
pub use launch_steps::build_launch;
#[cfg(any(test, feature = "test-support"))]
pub use launch_steps::resolve_launch_app;
use launch_steps::*;
#[cfg(any(test, feature = "test-support"))]
pub use launch_steps::{build_launch_session, launch_response, started, validate_launch_request};
#[cfg(any(test, feature = "test-support"))]
pub use pairing::pairing_id;
use pairing::*;
use probe::*;
use quit::*;
pub use serverinfo::ServerInfoCache;
#[cfg(any(test, feature = "test-support"))]
pub use serverinfo::serverinfo_response;
#[cfg(test)]
pub(crate) use serverinfo::tests::serverinfo_xml;
use serverinfo::*;
pub use state::GamestreamState;

pub type Args = HashMap<String, String>;
/// `1` in `/serverinfo` when `currentgame`, and in a launch reply when the stream, is the PC's
/// desktop: there is no game to quit. `/applist` marks such an app with `IsDesktop`. A client that
/// finds neither takes the app for a game, as with an older host.
const GAME_IS_DESKTOP: &str = "GameIsDesktop";
#[cfg(test)]
mod bandwidth_probe_tests;
#[cfg(test)]
mod cancel_game_tests;
#[cfg(test)]
mod remote_monitor_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod whole_router_tests;
/// [`butterpollo_stream::device_access::CLIENT_DISABLED`] for a peer that only named the certificate, as plain `/pair` does: a
/// certificate is no secret, so this doesn't say that the PC knows it.
const CLIENT_MAY_BE_DISABLED: &str = "This PC did not accept this device. In the Rubylight console, open Devices. If this device is listed there, turn on Allow this device to connect.";
fn is_xml10_char(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if is_xml10_char(c) => out.push(c),
            _ => {}
        }
    }
    out
}
pub fn xml(code: u16, fields: &[(&str, String)], error: Option<String>) -> Response {
    let mut s = format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"{code}\"");
    if let Some(error) = error {
        s.push_str(&format!(" status_message=\"{}\"", escape(&error)));
    }
    s.push('>');
    for (k, v) in fields {
        s.push_str(&format!("<{k}>{}</{k}>", escape(v)));
    }
    s.push_str("</root>");
    (
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        s,
    )
        .into_response()
}
/// The plain HTTP port, where a device that isn't paired yet finds and pairs with the PC.
pub fn http_router(state: GamestreamState) -> Router {
    let host = state.host.clone();
    butterpollo_stream::paired_https::served(host, routes().with_state(state))
}

/// Page utilities share the same authorization on both paired transports. A
/// status subscription uses the passive reader to avoid extending wake grace.
pub fn native_page_routes(state: GamestreamState) -> Router<Shared> {
    Router::new()
        .route("/serverinfo", get(passive_serverinfo))
        .route("/appasset", get(appasset))
        .with_state(state)
        .merge(page_actions())
}

/// What both ports answer.
fn routes() -> Router<GamestreamState> {
    Router::new()
        .route("/serverinfo", get(serverinfo))
        .route("/pair", get(pair).post(pair))
        .route("/pair/", get(pair).post(pair))
        // Plain HTTP answers too, but only HTTPS can identify a client.
        .route("/unpair", get(unpair).post(unpair))
}

/// Moonlight's part of the HTTPS port, to merge into [`butterpollo_stream::paired_https::router`].
pub fn https_routes(state: GamestreamState) -> Router<Shared> {
    routes()
        .route("/applist", get(applist))
        .route("/launch", get(launch))
        .route("/launch-paused", get(launch))
        .route("/resume", get(resume))
        .route("/cancel", get(cancel))
        .route("/cancel-game", get(cancel_game))
        .route("/appasset", get(appasset))
        .route("/bitrate", get(bitrate))
        .route("/pyrowave-bandwidth-probe", get(pyrowave_bandwidth))
        .route("/pyrowave-udp-probe", get(pyrowave_udp_probe))
        .with_state(state)
        .merge(page_actions())
}

fn page_actions() -> Router<Shared> {
    Router::new()
        .route("/api/abr/capabilities", get(abr))
        // An image may be larger than the port's 1 MiB: `clipboard_write`
        // sets the limit for each type.
        .route(
            "/actions/clipboard",
            get(clipboard_read).merge(
                axum::routing::post(clipboard_write)
                    .layer(axum::extract::DefaultBodyLimit::disable()),
            ),
        )
        // Sleep PC, as Vibepollo serves it.
        .merge(butterpollo_stream::power_action::routes())
}

async fn applist(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    let list = ListSteps::default();
    let client = match authenticated(&h, &connection, 0) {
        Ok(c) => c,
        Err(e) => return xml(401, &[], Some(e.to_string())),
    };
    let listed = app_list::listed(&h, &client, &list).await;
    // The device's time can end during the codec probe or library reload.
    if let Err(reason) = authenticated(&h, &connection, 0) {
        return xml(401, &[], Some(reason.to_string()));
    }
    let (entries, hdr) = match listed {
        Listed::Apps { entries, hdr } => (entries, u8::from(hdr)),
        Listed::NotAllowed => {
            // As in Vibepollo: one entry that tells the user what to change.
            return ([(header::CONTENT_TYPE, "application/xml")], "<?xml version=\"1.0\"?><root status_code=\"200\"><App><IsHdrSupported>0</IsHdrSupported><AppTitle>Turn on &quot;List apps&quot; for this device in the Rubylight console</AppTitle><UUID></UUID><IDX>0</IDX><ID>114514</ID></App></root>").into_response();
        }
    };
    let mut s = "<?xml version=\"1.0\"?><root status_code=\"200\">".to_owned();
    for entry in &entries {
        // Additive: a client that does not know the tag offers to quit the desktop as a game.
        let desktop = if entry.desktop {
            "<IsDesktop>1</IsDesktop>"
        } else {
            ""
        };
        s.push_str(&format!("<App><AppTitle>{}</AppTitle><UUID>{}</UUID><IDX>{}</IDX><ID>{}</ID><ArtVersion>{}</ArtVersion><IsHdrSupported>{hdr}</IsHdrSupported>{desktop}</App>", escape(&entry.title), escape(&entry.uuid), entry.index, entry.id, escape(&entry.art_version)));
    }
    s.push_str("</root>");
    list.answered();
    ([(header::CONTENT_TYPE, "application/xml")], s).into_response()
}
async fn appasset(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    let Ok(client) = authenticated(&h, &c, 1 << 24) else {
        return xml(401, &[], None);
    };
    let requested_id = args.get("appid").and_then(|id| id.parse::<u32>().ok());
    let asset_type = args
        .get("AssetType")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(2);
    let wide = matches!(asset_type, 1 | 3);
    let cover = match app_list::cover(&h, &client, requested_id, wide).await {
        Ok(cover) => cover,
        Err(CoverRefusal::Missing) => return StatusCode::NOT_FOUND.into_response(),
        Err(CoverRefusal::UnknownFormat) => {
            return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
        }
    };
    if authenticated(&h, &c, 1 << 24).is_err() {
        return xml(401, &[], None);
    }
    let mime = match cover.format {
        CoverFormat::Png => "image/png",
        CoverFormat::Jpeg => "image/jpeg",
    };
    ([(header::CONTENT_TYPE, mime)], cover.bytes).into_response()
}
async fn bitrate(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    // Vibepollo's reply: the applied bitrate, 0 on failure.
    let failed = |code, message: &str| xml(code, &[("bitrate", "0".into())], Some(message.into()));
    let client = match authenticated_viewer(&h, &c) {
        Ok(client) => client,
        Err(e) => return failed(403, &e.to_string()),
    };
    let Some(requested) = args
        .get("bitrate")
        .or_else(|| args.get("bitrate_kbps"))
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v > 0)
    else {
        return failed(400, "Missing or invalid bitrate parameter");
    };
    let Some((applied, count)) =
        butterpollo_stream::launch::bitrate::set_device_bitrate(&h, &client.uuid, requested)
    else {
        return failed(404, "No active session for this client");
    };
    tracing::info!(client = %client.name, requested, applied, "client set the stream bitrate");
    xml(
        200,
        &[
            ("bitrate", applied.to_string()),
            ("updated", count.to_string()),
        ],
        None,
    )
}
async fn abr(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Response {
    if authenticated_viewer(&h, &c).is_err() {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    // Keep the legacy flag false: it means a client may delegate its complete
    // controller to the host. The host's own controllers yield to every client
    // /bitrate request; `host_adaptive_bitrate` stays in the answer, always
    // false, for clients that read it.
    axum::Json(json!({"supported":false,"version":1,"features":["runtime_bitrate","host_loss_adaptation"],"host_adaptive_bitrate":false,"client_bitrate_takes_ownership":true}))
        .into_response()
}

#[cfg(test)]
mod tests;
