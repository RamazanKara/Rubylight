//! The bandwidth tests a device runs before a stream: `/bandwidth-probe` and PyroWave's paired UDP probe.

use super::*;
use crate::bandwidth_probe::{PROBE_CHUNK_BYTES, ProbeRefused, admit, data};

static PYROWAVE_PROBE_PAYLOAD: std::sync::OnceLock<Bytes> = std::sync::OnceLock::new();

/// The fixed 32 MiB PyroWave probe body, built once and shared: each request
/// clones the [`Bytes`] handle (a refcount), and its first-time allocation runs
/// on a blocking worker rather than the async pool.
fn pyrowave_probe_payload() -> Bytes {
    PYROWAVE_PROBE_PAYLOAD
        .get_or_init(|| {
            Bytes::from(vec![
                0xa5;
                butterpollo_media_policy::bandwidth_probe::PYROWAVE_BYTES
                    as usize
            ])
        })
        .clone()
}

async fn pyrowave_probe_payload_async() -> Result<Bytes> {
    if let Some(payload) = PYROWAVE_PROBE_PAYLOAD.get() {
        return Ok(payload.clone());
    }
    Ok(tokio::task::spawn_blocking(pyrowave_probe_payload).await?)
}

/// `GET /pyrowave-bandwidth-probe`: a fixed 32 MiB body a paired client times. Held to what
/// `/bandwidth-probe` is: refused while a stream runs or starts (409), and past each client's
/// cooldown and budget (429 with `Retry-After`, [`probe::PYROWAVE`]).
pub(super) async fn pyrowave_bandwidth(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    use butterpollo_media_policy::bandwidth_probe as probe;
    let client = match authenticated(&h, &connection, 0) {
        Ok(client) => client,
        Err(_) => return StatusCode::UNAUTHORIZED.into_response(),
    };
    if let Some(refused) = probe_refused_async(
        &h,
        |h| &h.pyrowave_probes,
        client.clone(),
        probe::PYROWAVE_BYTES,
    )
    .await
    {
        return refused;
    }
    tracing::info!(client = %client.name, bytes = probe::PYROWAVE_BYTES, "PyroWave bandwidth probe");
    let payload = match pyrowave_probe_payload_async().await {
        Ok(payload) => payload,
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        payload,
    )
        .into_response()
}
/// `GET /bandwidth-probe?bytes=N` (`butterpollo_media_policy::bandwidth_probe`): an
/// incompressible body a paired client times before it picks its first
/// bitrate, for every codec. Refused while a stream runs or starts, cut short
/// when one starts meanwhile, and past each client's cooldown and budget.
pub(super) async fn bandwidth_probe(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    Query(args): Query<Args>,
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
async fn probe_refused_async(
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
pub(super) fn probe_refused(
    h: &Shared,
    limiter: &std::sync::Mutex<butterpollo_media_policy::bandwidth_probe::Limiter>,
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
/// Vibeshine's paired UDP probe: two seconds of numbered packets from this
/// host to the client's own address, so the client can count what a rate, or
/// whole frames at a pace, lose on its path. Refused while anything streams.
pub(super) async fn pyrowave_udp_probe(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if authenticated(&h, &connection, 0).is_err() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(request) =
        butterpollo_media_policy::pyrowave_probe::parse(|key| args.get(key).map(String::as_str))
    else {
        return (StatusCode::BAD_REQUEST, "Invalid UDP probe parameters").into_response();
    };
    let streaming = {
        let h = h.clone();
        match tokio::task::spawn_blocking(move || {
            let mut sessions = h.sessions.lock().unwrap();
            let expired = sessions.expire();
            let busy = !sessions.active.is_empty() || !sessions.pending.is_empty();
            drop(sessions);
            drop(expired);
            busy
        })
        .await
        {
            Ok(busy) => busy,
            Err(error) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
            }
        }
    };
    if streaming || RUNNING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return (
            StatusCode::BAD_REQUEST,
            "Stop streaming before testing bandwidth",
        )
            .into_response();
    }
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            RUNNING.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    let release = Release;
    let peer = std::net::SocketAddr::new(connection.peer.ip().to_canonical(), request.port);
    let socket = match crate::pyrowave_probe::bind(connection.local.ip().to_canonical()) {
        Ok(socket) => socket,
        Err(error) => {
            drop(release);
            tracing::warn!(error = %format!("{error:#}"), "PyroWave UDP probe could not bind");
            return (StatusCode::INTERNAL_SERVER_ERROR, "UDP probe failed").into_response();
        }
    };
    let port = socket.local_addr().map_or(0, |a| a.port());
    let handshake = request.handshake;
    let probe = tokio::task::spawn_blocking(move || {
        let _release = release;
        let outcome = crate::pyrowave_probe::send(&socket, peer, &request);
        match &outcome {
            Ok(o) => tracing::info!(
                kbps = request.kbps,
                burst_fps = request.burst.map_or(0, |b| b.fps),
                pace_kbps = request.burst.map_or(0, |b| b.pace_kbps),
                sent = o.sent,
                expected = o.expected,
                elapsed_ms = o.elapsed.as_secs_f64() * 1000.,
                send_retries = o.send_retries,
                last_send_error = o.last_send_error,
                "PyroWave UDP probe"
            ),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "PyroWave UDP probe failed")
            }
        }
        outcome
    });
    let body = |outcome: Result<crate::pyrowave_probe::Outcome>| match outcome {
        Ok(o) => (
            200,
            vec![
                ("expected", o.expected.to_string()),
                ("sent", o.sent.to_string()),
                (
                    "elapsedMs",
                    format!("{:.3}", o.elapsed.as_secs_f64() * 1000.),
                ),
                ("sendRetries", o.send_retries.to_string()),
                ("lastSendError", o.last_send_error.to_string()),
            ],
            None,
        ),
        Err(error) => (500, vec![], Some(format!("{error:#}"))),
    };
    if !handshake {
        let (code, fields, error) = body(probe.await.unwrap_or_else(|e| Err(e.into())));
        if code != 200 {
            return (StatusCode::INTERNAL_SERVER_ERROR, "UDP probe failed").into_response();
        }
        return xml(code, &fields, error);
    }
    // The client learns the host's UDP port from the headers, sends its token
    // there, and reads the result once the probe has run.
    let (mut writer, reader) = tokio::io::duplex(4096);
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let (code, fields, error) = body(probe.await.unwrap_or_else(|e| Err(e.into())));
        let response = xml(code, &fields, error);
        if let Ok(bytes) = axum::body::to_bytes(response.into_body(), 64 * 1024).await {
            let _ = writer.write_all(&bytes).await;
        }
    });
    (
        [
            (
                header::CONTENT_TYPE,
                "application/xml; charset=utf-8".to_owned(),
            ),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (
                header::HeaderName::from_static("x-pyrowave-udp-port"),
                port.to_string(),
            ),
        ],
        axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(reader)),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyrowave_probe_payload_is_shared_not_rebuilt_per_request() {
        let first = pyrowave_probe_payload();
        let second = pyrowave_probe_payload();
        assert_eq!(
            first.len(),
            butterpollo_media_policy::bandwidth_probe::PYROWAVE_BYTES as usize
        );
        assert!(first.iter().all(|&b| b == 0xa5));
        assert_eq!(
            first.as_ptr(),
            second.as_ptr(),
            "both handles share the one allocation"
        );
    }
}
