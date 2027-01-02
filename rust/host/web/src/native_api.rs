//! The native API v1 (plan item A3): capabilities, library and session state
//! and actions, served on the streaming HTTPS port. The contract is
//! `docs/native-api.md`; the wire types live in `rubylight_native_api`
//! and the projections in `butterpollo_session::native`.
//!
//! Every request identifies its caller from the TLS certificate and reads the
//! device's permissions and Host control flag from `h.paired` then, never from
//! a copy taken at launch: a grant or revoke in the console applies to the
//! next request.
mod audio;
mod auto_rate_check;
pub mod coop;
mod core_routes;
mod curtain;
mod displays;
pub use displays::DisplayInventory;
mod doctor;
pub mod dvr;
pub mod files;
mod folders;
mod frame_generation;
mod game_updates;
mod guests;
mod hub;
mod launch_monitors;
pub mod pairing;
mod party_audio;
mod power;
mod privacy_curtain;
mod quick_suspend;
pub mod radeon;
mod timing_report;
mod usb_attach;
mod usb_setup;
mod user_switch;
pub mod wake;
mod wake_relay;
mod workstation;
mod workstation_agent;
mod workstation_workspaces;

use axum::{
    Extension, Router,
    body::{Bytes, HttpBody, to_bytes},
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
};
use butterpollo_session::{
    native::{self, FILE_DOWNLOAD, FILE_UPLOAD, LAUNCH, LIST, VIEW},
    state::Client,
};
pub use butterpollo_stream::session_actions::{
    Action, Failure, permission_required, permission_required_for, require, require_host_control,
    require_view_or_launch, session_action,
};
use butterpollo_stream::{
    device_access, extensions, network, state::Shared, stream, tls::Connection, updater,
};
use rubylight_native_api as native_api;
use rubylight_native_api::{
    capabilities::{Capabilities, HostInfo, Permissions},
    error::{ErrorBody, ErrorCode},
    feature,
};
use serde::Serialize;
use std::{pin::Pin, sync::PoisonError};

/// POST bodies are JSON of at most this many bytes.
const MAX_BODY: usize = 16 * 1024;

/// Wrapper for [`Failure`] implementing `axum::response::IntoResponse`.
#[derive(Debug)]
pub struct ApiFailure(pub Failure);

impl<E: Into<Failure>> From<E> for ApiFailure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for ApiFailure {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        json(
            status,
            &ErrorBody {
                error: self.0.into_api_error(),
            },
        )
    }
}
type Reply = Result<Response, ApiFailure>;

/// A JSON answer. Every answer says `no-store`: the state is live.
pub(super) fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_vec(body) {
        Ok(bytes) => (
            status,
            [
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => {
            tracing::error!(%error, "native API: a response could not be serialized");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                [
                    (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                r#"{"error":{"code":"internal","message":"The host failed to build the answer.","setting":null,"retry_after_ms":null}}"#,
            )
                .into_response()
        }
    }
}
/// [`json`] with an `ETag` of its bytes, or 304 with no body for a client whose `If-None-Match`
/// says it holds this very answer.
fn json_unless_known<T: Serialize>(headers: &HeaderMap, body: &T) -> Response {
    let Ok(bytes) = serde_json::to_vec(body) else {
        return json(StatusCode::OK, body);
    };
    let digest = butterpollo_crypto::crypto::hash(&bytes);
    let tag: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    let tag = format!("\"{tag}\"");
    let known = headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|held| held.trim() == tag);
    let fields = [
        (
            header::CONTENT_TYPE,
            "application/json; charset=utf-8".to_owned(),
        ),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (header::ETAG, tag),
    ];
    if known {
        (StatusCode::NOT_MODIFIED, fields).into_response()
    } else {
        (StatusCode::OK, fields, bytes).into_response()
    }
}

/// The router for the HTTPS service.
pub fn router() -> Router<Shared> {
    registered(|_| {})
}

#[cfg(feature = "test-support")]
pub fn registered_paths() -> Vec<String> {
    let mut paths = Vec::new();
    let _ = registered(|p| paths.push(p.to_owned()));
    paths
}

fn registered(visit: impl FnMut(&str)) -> Router<Shared> {
    let path = |rest: &str| format!("{}{rest}", native_api::PREFIX);
    butterpollo_stream::paired_https::Routes::new(visit)
        .route(&path("/capabilities"), get(capabilities))
        .route(&path("/library"), get(core_routes::library))
        .route(&path("/library/update"), post(game_updates::update))
        .route(&path("/stream/timing"), post(timing_report::handle))
        .route(
            &path("/stream/timing/transfer"),
            post(timing_report::handle),
        )
        .route(&path("/session"), get(core_routes::session))
        .route(&path("/session/disconnect"), post(core_routes::disconnect))
        .route(&path("/session/end"), post(core_routes::end))
        .route(
            &path("/session/auto-rate-check"),
            post(auto_rate_check::write),
        )
        .route(
            &path("/session/continue-here"),
            post(core_routes::continue_here),
        )
        .route(&path("/session/close-game"), post(core_routes::close_game))
        .route(&path("/session/restore-pc"), post(core_routes::restore_pc))
        .route(&path("/session/quit-game"), post(core_routes::quit_game))
        .route(&path("/session/couch-menu"), post(core_routes::couch_menu))
        .route(
            &path("/session/suspend"),
            get(quick_suspend::read).post(quick_suspend::suspend),
        )
        .route(&path("/session/resume"), post(quick_suspend::resume))
        .route(&path("/session/curtain"), get(curtain::read))
        .route(&path("/session/curtain/dismiss"), post(curtain::dismiss))
        .route(
            &path("/session/privacy-curtain"),
            get(privacy_curtain::read).post(privacy_curtain::toggle),
        )
        .route(
            &path("/session/frame-generation"),
            get(frame_generation::read).post(frame_generation::change),
        )
        .route(
            &path("/session/launch-monitors"),
            get(launch_monitors::list),
        )
        .route(&path("/session/displays"), get(displays::list))
        .route(&path("/session/displays/switch"), post(displays::switch))
        .route(&path("/radeon"), get(radeon::read))
        .route(&path("/radeon/settings"), post(radeon::write))
        .route(&path("/radeon/restore"), post(radeon::restore))
        // An upload streams to disk: the inner limit replaces the 1 MiB one
        // the paired router sets, and the route checks Content-Length itself.
        .route(
            &path("/files"),
            get(files::list).merge(post(files::upload).layer(DefaultBodyLimit::disable())),
        )
        .route(&path("/files/content"), get(files::content))
        .route(&path("/folders"), get(folders::list))
        .route(&path("/folders/{id}/entries"), get(folders::entries))
        .route(
            &path("/folders/{id}/content"),
            get(folders::content).merge(put(folders::upload).layer(DefaultBodyLimit::disable())),
        )
        .route(&path("/wake"), get(wake::read))
        .route(&path("/stream/doctor"), get(doctor::read))
        .route(&path("/stream/doctor/apply"), post(doctor::apply))
        .route(&path("/dvr"), get(dvr::status))
        .route(&path("/dvr/clip"), post(dvr::clip))
        .route(&path("/dvr/record"), post(dvr::record))
        .route(&path("/dvr/clips"), get(dvr::clips))
        .route(&path("/dvr/clips/{id}"), axum::routing::delete(dvr::delete))
        .route(&path("/dvr/clips/{id}/content"), get(dvr::content))
        .route(&path("/wake/relay"), get(wake_relay::read))
        .route(&path("/wake/relay/enroll"), post(wake_relay::enroll))
        .route(&path("/audio"), get(audio::read))
        .route(&path("/audio/settings"), post(audio::write))
        .route(
            &path("/audio/party"),
            get(party_audio::read).post(party_audio::write),
        )
        .route(&path("/power"), get(power::read))
        .route(&path("/power/restart"), post(power::restart))
        .route(&path("/power/shutdown"), post(power::shutdown))
        .route(&path("/power/hibernate"), post(power::hibernate))
        .route(&path("/update"), get(power::update))
        .route(&path("/update/install"), post(power::install))
        .route(&path("/pairing/requests"), get(pairing::requests))
        .route(&path("/pairing/approve"), post(pairing::approve))
        .route(&path("/pairing/deny"), post(pairing::deny))
        .route(&path("/session/guests"), get(guests::list))
        .route(&path("/session/guests/approve"), post(guests::approve))
        .route(&path("/session/guests/deny"), post(guests::deny))
        .route(&path("/session/guests/kick"), post(guests::kick))
        .route(&path("/session/guests/revoke"), post(guests::revoke))
        .route(
            &path("/session/guests/permission"),
            post(guests::set_permission),
        )
        .route(
            &path("/session/guests/keyboard-mouse"),
            post(guests::keyboard_mouse),
        )
        .route(
            &path("/session/guests/invites"),
            get(guests::invites).post(guests::invite),
        )
        .route(
            &path("/session/guests/invites/revoke"),
            post(guests::revoke_invite),
        )
        .route(
            &path("/session/switch-user"),
            get(user_switch::read).post(user_switch::trigger),
        )
        .route(&path("/coop"), get(coop::list))
        .route(&path("/coop/join"), post(coop::join))
        .route(
            &path(native_api::workstation_workspaces::PATH),
            post(workstation_workspaces::write),
        )
        .route(
            &path(native_api::workstation::STATUS_PATH),
            get(workstation::status),
        )
        .route(
            &path(native_api::workstation::SESSION_PATH),
            post(workstation::session),
        )
        .route(
            &path(native_api::workstation::VIEWERS_PATH),
            post(workstation::viewers),
        )
        .route(
            &path(native_api::workstation::DISPLAYS_PATH),
            post(workstation::displays),
        )
        .route(
            &path(native_api::workstation::APPS_PATH),
            post(workstation::apps),
        )
        .route(
            &path(native_api::workstation::FILES_PATH),
            post(workstation::files),
        )
        .route(
            &path(native_api::workstation::MANAGE_PATH),
            post(workstation::manage),
        )
        .route(
            &path(native_api::workstation::BROWSER_PATH),
            post(workstation::browser),
        )
        .route(
            &path(native_api::workstation_agent::PATH),
            get(workstation_agent::read).post(workstation_agent::act),
        )
        .route(&path("/hub/snapshot"), get(hub::snapshot))
        .route(
            &path("/hub/profiles/{id}"),
            put(hub::put_profile)
                .layer(DefaultBodyLimit::disable())
                .merge(axum::routing::delete(hub::delete_profile)),
        )
        .route(&path("/hub/covers/{app_id}"), get(hub::cover))
        .route(
            &path(native_api::usb::TUNNEL_PATH),
            get(core_routes::usb_tunnel),
        )
        .route(
            &path(native_api::usb::SETUP_PATH),
            get(usb_setup::read).post(usb_setup::start),
        )
        .route(
            &path(native_api::usb::ATTACH_PATH),
            post(usb_attach::attach),
        )
        .finish()
        // Wrong methods share the JSON 404 for unknown paths. Axum applies
        // this only to endpoints already registered above.
        .method_not_allowed_fallback(unknown)
        .route(native_api::PREFIX, any(unknown))
        .route(&path("/"), any(unknown))
        .route(&path("/{*rest}"), any(unknown))
}
async fn unknown() -> ApiFailure {
    Failure::new(
        ErrorCode::NotFound,
        "This host has no such native API endpoint.",
    )
    .into()
}

/// The paired device behind this connection, as the console has it now; its second screen for a
/// request of that screen ([`device_access::as_requested`]). A device the PC knows but refuses is told
/// what to turn on, under the same code: pairing again would not help it.
fn paired_caller(h: &Shared, connection: &Connection) -> Result<Client, Failure> {
    let not_paired = || {
        Failure::new(
            ErrorCode::NotPaired,
            "This device is not paired with this host. Pair it first.",
        )
    };
    let der = connection
        .certificate
        .as_deref()
        .filter(|_| connection.tls)
        .ok_or_else(not_paired)?;
    let state = h.paired.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(client) = state.client_by_certificate(der) {
        // An invited device's time ends here, not at the sweep that unpairs it later.
        if butterpollo_stream::invites::invited_expired(client) {
            return Err(not_paired());
        }
        return Ok(device_access::as_requested(client.clone(), connection));
    }
    Err(match state.refused_by_certificate(der) {
        Some(known) if known.access_ended() => {
            Failure::new(ErrorCode::NotPaired, device_access::CLIENT_ACCESS_ENDED)
                .explained("Access ended", None)
        }
        Some(known) if !known.enabled => {
            Failure::new(ErrorCode::NotPaired, device_access::CLIENT_DISABLED)
                .explained("This device is switched off on the PC", None)
        }
        Some(_) => Failure::new(ErrorCode::NotPaired, device_access::CLIENT_NOT_PERMITTED)
            .explained("This device needs a permission", None),
        None => not_paired(),
    })
}

/// Apply guest rights after releasing the pairing lock, on every live recheck.
pub fn caller(h: &Shared, connection: &Connection) -> Result<Client, Failure> {
    let mut client = paired_caller(h, connection)?;
    if let Some(id) = h.device_guests.guest_id(h, &client.uuid) {
        h.device_guests.restrict_guest(&mut client, id);
    }
    Ok(client)
}

/// A stream grant never includes recordings or the PC's agent activity.
fn guest(h: &Shared, client: &Client) -> bool {
    butterpollo_session::invites::invited_guest(client).is_some()
        || h.device_guests.guest_id(h, &client.uuid).is_some()
}

fn validate_json_content_type(request: &Request) -> Result<(), Failure> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|value| value.to_str().unwrap_or("?"))
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        });
    if !matches!(
        content_type.as_deref(),
        None | Some("" | "application/json" | "text/plain")
    ) {
        return Err(Failure::new(
            ErrorCode::InvalidRequest,
            "Send the body as application/json.",
        ));
    }
    Ok(())
}

/// The body of a POST: JSON as `application/json`, `text/plain` or without a content type, of at
/// most 16 KiB.
pub(super) async fn read_body(request: Request) -> Result<axum::body::Bytes, Failure> {
    validate_json_content_type(&request)?;
    to_bytes(request.into_body(), MAX_BODY).await.map_err(|_| {
        Failure::new(
            ErrorCode::InvalidRequest,
            "The body is larger than 16 KiB or could not be read.",
        )
    })
}

/// Reads a JSON body up to `max` bytes, returning [`ErrorCode::TooLarge`] (HTTP 413) when
/// `Content-Length` or streamed frame bytes exceed `max`.
pub(super) async fn read_body_limit(
    request: Request,
    max: usize,
) -> Result<axum::body::Bytes, Failure> {
    validate_json_content_type(&request)?;
    if let Some(len) = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        && len > max as u64
    {
        return Err(Failure::new(
            ErrorCode::TooLarge,
            format!("The body exceeds the {max}-byte limit."),
        ));
    }
    let mut body = request.into_body();
    let mut out = Vec::new();
    while let Some(frame) = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        let frame = frame.map_err(|_| {
            Failure::new(
                ErrorCode::InvalidRequest,
                "The request body could not be read.",
            )
        })?;
        if let Ok(chunk) = frame.into_data() {
            if out.len().saturating_add(chunk.len()) > max {
                return Err(Failure::new(
                    ErrorCode::TooLarge,
                    format!("The body exceeds the {max}-byte limit."),
                ));
            }
            out.extend_from_slice(&chunk);
        }
    }
    Ok(Bytes::from(out))
}

/// An action POST carries no data. Its body is empty or a JSON object.
pub(super) async fn expect_empty_body(request: Request) -> Result<(), Failure> {
    let invalid = |message: &str| Failure::new(ErrorCode::InvalidRequest, message);
    let bytes = read_body(request).await?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(());
    }
    serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes)
        .map(drop)
        .map_err(|error| invalid(&format!("The body is not a JSON object: {error}.")))
}

async fn capabilities(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    uri: axum::http::Uri,
) -> Reply {
    let client = caller(&h, &c)?;
    let mut caps = build_capabilities(&h, &client).await;
    if uri
        .query()
        .is_some_and(|q| q.split('&').any(|p| p == "timing_v1=1"))
        && !c.second_screen
        && !guest(&h, &client)
        && require_view_or_launch(&client).is_ok()
    {
        caps.features.push(feature::TIMING_REPORT.into());
    }
    if h.workspaces.get().is_some() && client.allows(VIEW) && !c.second_screen {
        let (catalog, control) = tokio::task::spawn_blocking(move || {
            (
                workstation_workspaces::offered(&h, &c),
                workstation::offered(&h, &c),
            )
        })
        .await
        .unwrap_or_default();
        if catalog {
            caps.features
                .push(feature::WORKSTATION_WORKSPACES.to_owned());
        }
        if control {
            caps.features.push(feature::WORKSTATION_CONTROL.to_owned());
            #[cfg(windows)]
            caps.features
                .push(feature::WORKSTATION_DESKTOP_INPUT.to_owned());
        }
    }
    Ok(json(StatusCode::OK, &caps))
}

pub(super) async fn build_capabilities(h: &Shared, client: &Client) -> Capabilities {
    let file_transfer = h
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .file_transfer();
    // The device's own settings can turn the couch menu off.
    let couch_menu = stream::device_config(h, client).map_or_else(
        |error| {
            tracing::warn!(client = %client.name, error = %format!("{error:#}"), "couch menu: the device's configuration did not load; not offering the menu");
            false
        },
        |config| config.couch_menu(),
    );
    let (name, extension_features, pairing, guests, auto_rate) = {
        let config = h.config.read().unwrap_or_else(PoisonError::into_inner);
        (
            network::host_name(&config),
            extensions::native_features(h, &config),
            config.boolean("enable_pairing", true),
            butterpollo_session::multiclient::JoinPolicy::from_config(&config)
                != butterpollo_session::multiclient::JoinPolicy::Off,
            config.link_rate_adaptation(),
        )
    };
    let coop = h.nucleus.unavailable().is_none();
    // `install_supported` (Win32 token + canonicalize) and `host_diag::cached` (OS + primary
    // GPU/driver) are cached after first check and run off the Tokio worker.
    let (update, sys, lossless) = {
        let h = h.clone();
        tokio::task::spawn_blocking(move || {
            (
                updater::install_supported(&h),
                butterpollo_win_graphics::host_diag::cached().clone(),
                butterpollo_stream::frame_generation::installed(&h),
            )
        })
        .await
        .unwrap_or((false, Default::default(), false))
    };
    let git_commit = option_env!("RUBYLIGHT_GIT_SHA")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let can_curtain = (client.allows(VIEW) || client.allows(LAUNCH)) && !guest(h, client);
    Capabilities {
        api_version: native_api::API_VERSION,
        host: HostInfo {
            name,
            version: env!("CARGO_PKG_VERSION").into(),
            unique_id: h
                .paired
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .unique_id
                .clone(),
            os: sys.os,
            gpu: sys.gpu,
            gpu_driver: sys.gpu_driver,
            git_commit,
            console_cert_sha256: h.console.leaf_sha256_hex(),
        },
        features: [
            feature::LIBRARY,
            feature::SESSION,
            feature::CLOSE_GAME,
            feature::SESSION_LAUNCHER,
            feature::SESSION_LAUNCH_STEP,
            feature::WAKE,
            // Night mode and headphone surround of the caller's own stream.
            feature::AUDIO_NIGHT_MODE,
            feature::AUDIO_HEADPHONE_SURROUND,
            // Microphone-only sessions; launching one needs Launch apps.
            feature::MIC_ONLY,
            feature::SPEAKERS_ONLY,
            // Taking over the game's stream; pressing it needs View and Launch apps.
            feature::CONTINUE_HERE,
            // Each device needs its own Restart and shut down PC grant.
            feature::POWER_RESTART,
            feature::POWER_SHUTDOWN,
            feature::HUB_SYNC,
            // Not `LIBRARY_UPDATES`: Steam takes the link for an installed game and does nothing
            // with it, and Nightjar shows Update now only where it is listed.
        ]
        .into_iter()
        // The Radeon endpoints answer only where the host started its Radeon worker.
        .chain(
            h.radeon
                .worker()
                .is_some()
                .then_some([
                    feature::RADEON_READ,
                    feature::RADEON_WRITE,
                    feature::RADEON_PROFILE,
                ])
                .into_iter()
                .flatten(),
        )
        // File transfer answers only while the host's setting is on.
        .chain(
            file_transfer
                .then_some([feature::FILES_UPLOAD, feature::FILES_DOWNLOAD])
                .into_iter()
                .flatten(),
        )
        .chain(client.allows(LAUNCH).then_some(feature::TARGETED_END))
        // The native Quit action needs both grants. The GameStream equivalent
        // retains the permissions of /cancel.
        .chain(
            (client.allows(LAUNCH) && native::host_control(client))
                .then_some(feature::TARGETED_QUIT),
        )
        // `feature::SWITCH_USER` stays unadvertised until the two-account Windows VM
        // verification passes and the UI sheet is approved.
        // The couch menu, for a device that may see its sessions.
        .chain(
            (couch_menu && (client.allows(VIEW) || client.allows(LAUNCH)))
                .then_some(feature::COUCH_MENU),
        )
        // Stream Doctor 2.0, for a device that may see its stream.
        .chain((client.allows(VIEW) || client.allows(LAUNCH)).then_some(feature::STREAM_DOCTOR_V2))
        // Physical monitor privacy curtain read/toggle, for a device that may view or launch
        // and is not a guest.
        .chain(can_curtain.then_some(feature::PRIVACY_CURTAIN))
        // Live mid-stream monitor switching, for a device that may view or launch.
        .chain((client.allows(VIEW) || client.allows(LAUNCH)).then_some(feature::MONITOR_SWITCH))
        // Only a device that can launch may ask for paced video before play.
        .chain((auto_rate && client.allows(LAUNCH)).then_some(feature::AUTO_RATE_CHECK))
        // The monitor a launch starts on, for a device that could also change it during the stream.
        .chain(launch_monitors::offered(client).then_some(feature::LAUNCH_MONITOR))
        // Generated frames for the game being streamed, while Lossless Scaling is on this PC;
        // switching them needs Launch and Host control.
        .chain(
            (lossless && (client.allows(VIEW) || client.allows(LAUNCH)))
                .then_some(feature::FRAME_GENERATION),
        )
        // Stream DVR clip download (`GET /dvr/clips/{id}/content`), for a device that may view or
        // launch and was not paired from an invite.
        .chain(
            ((client.allows(VIEW) || client.allows(LAUNCH)) && !guest(h, client))
                .then_some(feature::DVR_DOWNLOAD),
        )
        // Workstation AI agent safety HUD and remote takeover.
        .chain(workstation_agent::may_read(h, client).then_some(feature::WORKSTATION_AGENT))
        // While full hibernation (S4 + full hiberfile) is enabled on this PC.
        .chain(
            h.power
                .hibernate_supported()
                .then_some(feature::POWER_HIBERNATE),
        )
        // While this host can run Nucleus Co-op sessions.
        .chain(coop.then_some(feature::COOP))
        // Where the host installs its own updates; installing needs Host control.
        .chain(update.then_some(feature::UPDATE))
        // While new devices may pair; approving needs Host control.
        .chain(pairing.then_some(feature::PAIRING_APPROVE))
        // While another device may join the running game as a guest.
        .chain(guests.then_some(feature::SESSION_GUESTS))
        .chain(pairing.then_some(feature::GUEST_INVITES))
        .chain(
            h.native_play_port()
                .is_some()
                .then_some([
                    feature::NATIVE_CONNECTION,
                    feature::NATIVE_RESUME,
                    feature::NATIVE_EXTENDED_DISPLAYS,
                    feature::NATIVE_RENDER_SCALE,
                    feature::NATIVE_SPEAKERS_ONLY,
                ])
                .into_iter()
                .flatten(),
        )
        .chain(extension_features)
        // Excluded on macOS: stereo-only sound (no headphone surround), no client mic playback,
        // `session.privacy_curtain` is omitted on macOS so old Nightjar clients (which assume
        // Poster exists and error on the second tap) stay quiet while new clients read
        // `privacy_curtain_modes: ["blank"]`, no Work agent, and unproven Nightjar couch-menu /
        // guest / invite controls.
        .filter(|name| {
            !cfg!(target_os = "macos")
                || !matches!(
                    *name,
                    feature::AUDIO_HEADPHONE_SURROUND
                        | feature::MIC_ONLY
                        | feature::COUCH_MENU
                        | feature::PRIVACY_CURTAIN
                        | feature::WORKSTATION_AGENT
                        | feature::SESSION_GUESTS
                        | feature::GUEST_INVITES
                )
        })
        .map(String::from)
        .collect(),
        permissions: Permissions {
            list: client.allows(LIST),
            view: client.allows(VIEW),
            launch: client.allows(LAUNCH),
            host_control: native::host_control(client),
            file_upload: client.allows(FILE_UPLOAD),
            file_download: client.allows(FILE_DOWNLOAD),
            usb: client.allows_usb(),
            shared_folders: client.has_folders(),
            coop_join: client.allows_coop_join(),
            restart_shutdown: client.allows_restart_shutdown(),
            pairing_approve: client.allows_pairing_approve(),
            sleep: client.allows_sleep(),
        },
        usb: usb_setup::offered(h, client),
        privacy_curtain_modes: can_curtain.then(|| {
            use native_api::privacy_curtain::PrivacyCurtainMode;
            if cfg!(target_os = "macos") {
                vec![PrivacyCurtainMode::Blank]
            } else {
                vec![PrivacyCurtainMode::Blank, PrivacyCurtainMode::Poster]
            }
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use std::io::Cursor;
    use tokio_util::io::ReaderStream;

    const LIMIT: usize = 64 * 1024;

    #[test]
    fn guest_rights_limit_both_screens_without_changing_the_pairing() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let device = f.client(u32::MAX);
        {
            let mut paired = f.host.paired.write().unwrap();
            let extra = &mut paired.clients[0].extra;
            for key in [
                "host_control",
                "pairing_approve",
                "allow_sleep",
                "allow_restart_shutdown",
                "allow_usb",
            ] {
                extra.insert(key.into(), true.into());
            }
            extra.insert(
                "shared_folders".into(),
                serde_json::json!({"games":"write"}),
            );
        }
        let mut c = f.connection(true);
        let guest = f.guest_stream(device);
        for second in [false, true] {
            c.second_screen = second;
            let caller = caller(&f.host, &c).unwrap();
            assert!(caller.allows(VIEW));
            assert_eq!(
                caller.perm & (LAUNCH | FILE_UPLOAD | FILE_DOWNLOAD | (1 << 20)),
                0
            );
            assert!(!caller.allows_host_control());
            assert!(!caller.may_approve_pairing());
            assert!(!caller.allows_sleep());
            assert!(!caller.allows_restart_shutdown());
            assert!(!caller.allows_usb());
            assert!(!caller.has_folders());
            for error in [
                require(&caller, LAUNCH, "Launch apps").unwrap_err(),
                permission_required_for(&caller, "Approve new devices"),
                permission_required_for(&caller, "Can join co-op games"),
                permission_required_for(&caller, "Sleep PC"),
                require_host_control(&caller).unwrap_err(),
            ] {
                assert!(error.message.contains("as a guest"));
                assert!(!error.message.contains("Turn on"));
            }
        }
        guest.stop();
        let normal = caller(&f.host, &c).unwrap();
        assert!(
            normal.allows_host_control() && normal.allows(LAUNCH | FILE_UPLOAD | FILE_DOWNLOAD)
        );
        assert!(normal.has_folders() && normal.allows_usb());
    }

    #[test]
    fn a_switched_off_device_is_told_what_to_turn_on_and_not_to_pair() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let device = butterpollo_crypto::crypto::Identity::generate().unwrap();
        let connection = Connection {
            peer: "192.168.1.20:5000".parse().unwrap(),
            local: "192.168.1.69:47984".parse().unwrap(),
            certificate: Some(device.der.clone()),
            tls: true,
            second_screen: false,
        };
        let refused = |connection: &Connection| {
            let error = caller(&f.host, connection).unwrap_err().into_api_error();
            assert_eq!(error.code, ErrorCode::NotPaired);
            [Some(error.message), error.title, error.next_step]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" | ")
        };
        assert!(refused(&connection).contains("Pair it first"));

        let client = Client {
            name: "TV".into(),
            cert: device.certificate.clone(),
            uuid: "tv".into(),
            perm: u32::MAX,
            enabled: false,
            extra: Default::default(),
        };
        let add = |client| {
            f.host
                .paired
                .write()
                .unwrap()
                .add(&f.host.paired_path, client)
                .unwrap();
        };
        add(client);
        let said = refused(&connection);
        assert!(said.contains("Allow this device to connect"), "{said}");
        assert!(!said.to_lowercase().contains("pair"), "{said}");
        // Without TLS nothing proves the certificate, so nothing says it is known.
        let plain = Connection {
            tls: false,
            ..connection.clone()
        };
        assert!(refused(&plain).contains("Pair it first"));

        // Switched on but without any permission: pairing again would not help either.
        let set = |enabled, perm| {
            let mut state = f.host.paired.write().unwrap();
            state.clients[0].enabled = enabled;
            state.clients[0].perm = perm;
        };
        set(true, 0);
        let said = refused(&connection);
        assert!(!said.to_lowercase().contains("pair"), "{said}");
        set(true, u32::MAX);
        assert_eq!(caller(&f.host, &connection).unwrap().uuid, "tv");
    }

    #[tokio::test]
    async fn a_client_that_holds_the_library_is_sent_no_body() {
        let library = |running| native_api::library::Library {
            revision: "r".into(),
            games: (0..3000)
                .map(|at| native_api::library::Game {
                    install_id: format!("c6f1a9a4-4b51-5f43-9d0b-{at:012}"),
                    app_id: at,
                    title: format!("Game {at}"),
                    game_id: None,
                    store: None,
                    installed: Some(true),
                    running: running && at == 7,
                    artwork: native_api::library::Artwork {
                        cover: None,
                        hero: None,
                        version: String::new(),
                    },
                    last_played: None,
                    playtime_minutes: None,
                    collections: Vec::new(),
                    update: None,
                })
                .collect(),
        };
        let ask = async |held: Option<&str>, running| {
            let mut headers = HeaderMap::new();
            if let Some(held) = held {
                headers.insert(header::IF_NONE_MATCH, held.parse().unwrap());
            }
            let reply = json_unless_known(&headers, &library(running));
            let tag = reply.headers()[header::ETAG].to_str().unwrap().to_owned();
            let status = reply.status();
            let body = to_bytes(reply.into_body(), usize::MAX).await.unwrap();
            (status, tag, body.len())
        };
        let (status, tag, sent) = ask(None, false).await;
        assert_eq!(status, StatusCode::OK);
        assert!(sent > 300_000, "{sent}");
        let same = (StatusCode::NOT_MODIFIED, tag.clone(), 0);
        assert_eq!(ask(Some(&tag), false).await, same);
        assert_eq!(ask(Some(&format!("\"old\", {tag}")), false).await, same);
        // A game that started is not in `revision`, but it is in the answer.
        let (status, other, sent) = ask(Some(&tag), true).await;
        assert_eq!(status, StatusCode::OK);
        assert!(sent > 300_000 && other != tag);
    }

    #[tokio::test]
    async fn read_body_limit_accepts_payload_under_limit() {
        let payload = vec![b'a'; LIMIT - 1];
        let request = Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, payload.len().to_string())
            .body(Body::from(payload.clone()))
            .unwrap();

        let bytes = read_body_limit(request, LIMIT).await.unwrap();
        assert_eq!(bytes.as_ref(), payload.as_slice());
    }

    #[tokio::test]
    async fn read_body_limit_rejects_excessive_content_length() {
        let request = Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, (LIMIT + 1).to_string())
            .body(Body::from("{}"))
            .unwrap();

        let error = read_body_limit(request, LIMIT).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::TooLarge);
    }

    #[tokio::test]
    async fn read_body_limit_rejects_streamed_chunks_over_limit() {
        let payload = vec![b'a'; LIMIT + 1];
        let stream = ReaderStream::with_capacity(Cursor::new(payload), 16 * 1024);
        let request = Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(stream))
            .unwrap();

        let error = read_body_limit(request, LIMIT).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::TooLarge);
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn windows_and_linux_native_capabilities_features_are_unchanged_byte_for_byte() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let mut client = f.client(u32::MAX);
        client
            .extra
            .insert("host_control".into(), serde_json::json!(true));
        f.host.paired.write().unwrap().clients[0] = client.clone();

        let caps = build_capabilities(&f.host, &client).await;
        let actual = serde_json::to_vec(&caps.features).unwrap();
        // Exclude host-environment-dependent features (`radeon.*`, `coop`, `update`,
        // `session.frame_generation`, `power.hibernate`, `usb`) that depend on local PC state
        // by verifying the deterministic fixture defaults stay unchanged.
        let mut expected = vec![
            feature::LIBRARY,
            feature::SESSION,
            feature::CLOSE_GAME,
            feature::SESSION_LAUNCHER,
            feature::SESSION_LAUNCH_STEP,
            feature::WAKE,
            feature::AUDIO_NIGHT_MODE,
            feature::AUDIO_HEADPHONE_SURROUND,
            feature::MIC_ONLY,
            feature::SPEAKERS_ONLY,
            feature::CONTINUE_HERE,
            feature::POWER_RESTART,
            feature::POWER_SHUTDOWN,
            feature::HUB_SYNC,
        ];
        if f.host.radeon.worker().is_some() {
            expected.extend([
                feature::RADEON_READ,
                feature::RADEON_WRITE,
                feature::RADEON_PROFILE,
            ]);
        }
        expected.extend([
            feature::TARGETED_END,
            feature::TARGETED_QUIT,
            feature::COUCH_MENU,
            feature::STREAM_DOCTOR_V2,
            feature::PRIVACY_CURTAIN,
            feature::MONITOR_SWITCH,
            feature::AUTO_RATE_CHECK,
            feature::LAUNCH_MONITOR,
        ]);
        if butterpollo_stream::frame_generation::installed(&f.host) {
            expected.push(feature::FRAME_GENERATION);
        }
        expected.extend([feature::DVR_DOWNLOAD, feature::WORKSTATION_AGENT]);
        if f.host.power.hibernate_supported() {
            expected.push(feature::POWER_HIBERNATE);
        }
        if f.host.nucleus.unavailable().is_none() {
            expected.push(feature::COOP);
        }
        if updater::install_supported(&f.host) {
            expected.push(feature::UPDATE);
        }
        expected.extend([
            feature::PAIRING_APPROVE,
            feature::GUEST_INVITES,
            feature::CLIPBOARD_IMAGE,
            feature::STREAM_DVR,
            feature::AUDIO_PARTY,
        ]);
        let expected_bytes = serde_json::to_vec(&expected).unwrap();
        assert_eq!(actual, expected_bytes);
        assert_eq!(
            caps.privacy_curtain_modes,
            Some(vec![
                native_api::privacy_curtain::PrivacyCurtainMode::Blank,
                native_api::privacy_curtain::PrivacyCurtainMode::Poster,
            ])
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn mac_capabilities_announce_clipboard_image_power_and_dvr_download_with_permissions() {
        use tower::ServiceExt;

        let f = butterpollo_stream::state::test_support::Fixture::new();
        let _client = f.client(u32::MAX);
        let fetch = async |f: &butterpollo_stream::state::test_support::Fixture| -> Capabilities {
            let req = Request::builder()
                .method("GET")
                .uri("/api/native/v1/capabilities")
                .body(Body::empty())
                .unwrap();
            let resp = router()
                .with_state(f.host.clone())
                .layer(Extension(f.connection(true)))
                .oneshot(req)
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
            serde_json::from_slice(&bytes).unwrap()
        };

        let caps = fetch(&f).await;
        for present in [
            feature::CLIPBOARD_IMAGE,
            feature::POWER_RESTART,
            feature::POWER_SHUTDOWN,
            feature::DVR_DOWNLOAD,
            feature::STREAM_DVR,
        ] {
            assert!(
                caps.features.iter().any(|name| name == present),
                "missing {present} in {:?}",
                caps.features
            );
        }
        for absent in [
            feature::PRIVACY_CURTAIN,
            feature::AUDIO_HEADPHONE_SURROUND,
            feature::MIC_ONLY,
            feature::WORKSTATION_AGENT,
            feature::USB,
            feature::AUDIO_PARTY,
            feature::LAUNCH_CURTAIN,
            feature::WAKE_RELAY,
        ] {
            assert!(
                !caps.features.iter().any(|name| name == absent),
                "unexpected {absent} in {:?}",
                caps.features
            );
        }
        assert!(!caps.permissions.restart_shutdown);
        assert_eq!(
            caps.privacy_curtain_modes,
            Some(vec![native_api::privacy_curtain::PrivacyCurtainMode::Blank])
        );

        // Turning off `clipboard_image` withdraws `clipboard.image`.
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("clipboard_image".into(), "false".into());
        let no_img = fetch(&f).await;
        assert!(
            !no_img
                .features
                .iter()
                .any(|name| name == feature::CLIPBOARD_IMAGE)
        );

        // An invited guest never gets `stream.dvr.download`, `privacy_curtain_modes`, or `restart_shutdown`.
        f.host.paired.write().unwrap().clients[0].extra.insert(
            butterpollo_session::invites::MARKER.into(),
            serde_json::json!({"until": u64::MAX, "permission": "view"}),
        );
        let guest_caps = fetch(&f).await;
        assert!(
            !guest_caps
                .features
                .iter()
                .any(|name| name == feature::DVR_DOWNLOAD)
        );
        assert_eq!(guest_caps.privacy_curtain_modes, None);
        assert!(!guest_caps.permissions.restart_shutdown);
    }
}
