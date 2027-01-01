//! `/bandwidth-probe`, the test a device runs before a stream, and how a refused test is answered.

use crate::{
    bandwidth_probe::{PROBE_CHUNK_BYTES, ProbeRefused, admit, data},
    device_access::authenticated,
    state::Shared,
    tls::Connection,
};
use axum::{
    Extension,
    extract::{Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use butterpollo_session::state::Client;
use std::{collections::HashMap, sync::Mutex};

/// `GET /bandwidth-probe?bytes=N` (`butterpollo_media_policy::bandwidth_probe`): an
/// incompressible body a paired client times before it picks its first
/// bitrate, for every codec. Refused while a stream runs or starts, cut short
/// when one starts meanwhile, and past each client's cooldown and budget.
pub(super) async fn bandwidth_probe(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    Query(args): Query<HashMap<String, String>>,
) -> Response {
    use butterpollo_media_policy::bandwidth_probe as probe;
    let offered = {
        let config = h.config.read().unwrap();
        crate::extensions::bandwidth_probe(&h, &config)
    };
    if !offered {
        return StatusCode::NOT_FOUND.into_response();
    }
    let client = match authenticated(&h, &connection, 0) {
        Ok(client) => client,
        Err(_) => return StatusCode::UNAUTHORIZED.into_response(),
    };
    let bytes = match probe::parse(args.get("bytes").map(String::as_str)) {
        Ok(bytes) => bytes,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    if let Some(refused) =
        probe_refused_async(&h, |h| &h.bandwidth_probes, client.clone(), bytes).await
    {
        return refused;
    }
    tracing::info!(client = %client.name, bytes, "bandwidth probe");
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        axum::body::Body::from_stream(tokio_util::io::ReaderStream::with_capacity(
            data(&h, bytes),
            PROBE_CHUNK_BYTES,
        )),
    )
        .into_response()
}
pub async fn probe_refused_async(
    h: &Shared,
    limiter: fn(&crate::state::Host) -> &Mutex<butterpollo_media_policy::bandwidth_probe::Limiter>,
    client: Client,
    bytes: u32,
) -> Option<Response> {
    let h = h.clone();
    match tokio::task::spawn_blocking(move || probe_refused(&h, limiter(&h), &client, bytes)).await
    {
        Ok(response) => response,
        Err(error) => Some((StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()),
    }
}
/// The answer to a probe of `bytes` that is refused now: a stream runs or starts (409), or the client
/// is within its cooldown or past its budget in `limiter` (429).
pub fn probe_refused(
    h: &Shared,
    limiter: &Mutex<butterpollo_media_policy::bandwidth_probe::Limiter>,
    client: &Client,
    bytes: u32,
) -> Option<Response> {
    let refused = match admit(h, limiter, &client.uuid, bytes).err()? {
        ProbeRefused::Streaming => (
            StatusCode::CONFLICT,
            "Stop streaming before testing bandwidth",
        )
            .into_response(),
        ProbeRefused::Wait(wait) => {
            let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, seconds.max(1).to_string())],
                "Bandwidth probe limit reached",
            )
                .into_response()
        }
    };
    Some(refused)
}
