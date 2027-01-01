//! Encrypted and plaintext RTSP session handshake server for incoming stream launches.

use anyhow::{Result, bail};
use butterpollo_crypto::crypto;
use butterpollo_media_policy::rtsp::{self, Negotiated};
use butterpollo_stream::launch::negotiate::{
    self, Refusal, is_superseded, offers_invalidation, takes_mic,
};
use butterpollo_stream::state::{Launch, Shared};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// Each RTSP connection carries one request: the client has this long from
/// connecting to send it, and as long again to take the response.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct UnauthorizedPeer;
impl std::fmt::Display for UnauthorizedPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no authorized RTSP launch")
    }
}
impl std::error::Error for UnauthorizedPeer {}

const MAX_CONNECTIONS: usize = 64;
const MAX_CONNECTIONS_PER_PEER: usize = 16;

struct PeerPermit {
    counts: Arc<Mutex<HashMap<std::net::IpAddr, usize>>>,
    peer: std::net::IpAddr,
}
impl Drop for PeerPermit {
    fn drop(&mut self) {
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.peer) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.peer);
            }
        }
    }
}
fn acquire_peer_permit(
    counts: &Arc<Mutex<HashMap<std::net::IpAddr, usize>>>,
    peer: std::net::IpAddr,
) -> Option<PeerPermit> {
    let peer = peer.to_canonical();
    let mut guard = counts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let count = guard.entry(peer).or_insert(0);
    if *count >= MAX_CONNECTIONS_PER_PEER {
        return None;
    }
    *count += 1;
    Some(PeerPermit {
        counts: counts.clone(),
        peer,
    })
}

pub async fn serve(
    address: SocketAddr,
    h: Shared,
    media: Arc<butterpollo_stream::stream::Media>,
) -> Result<()> {
    let listener = butterpollo_stream::network::tcp(address)?;
    tracing::debug!(%address,"RTSP listener ready");
    serve_listener(listener, h, media).await
}
async fn serve_listener(
    listener: tokio::net::TcpListener,
    h: Shared,
    media: Arc<butterpollo_stream::stream::Media>,
) -> Result<()> {
    let configurations = Arc::new(Mutex::new(HashMap::new()));
    let microphones = Arc::new(Mutex::new(HashSet::new()));
    let connections = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    let peer_connections = Arc::new(Mutex::new(HashMap::new()));
    let refused_warn = Arc::new(Mutex::new(butterpollo_stream::network::Throttle::new()));
    let unauthorized_warn = Arc::new(Mutex::new(butterpollo_stream::network::Throttle::new()));
    loop {
        let (socket, peer) = butterpollo_stream::network::accept(&listener).await;
        // By the address its launch has, as in `tls`.
        let peer = rubylight_traverse::host::pairing_peer(peer);
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            if let Some(skipped) = refused_warn.lock().unwrap().allow() {
                tracing::warn!(%peer, skipped, "RTSP connection rejected: connection cap reached");
            }
            continue;
        };
        let Some(peer_permit) = acquire_peer_permit(&peer_connections, peer.ip()) else {
            if let Some(skipped) = refused_warn.lock().unwrap().allow() {
                tracing::warn!(%peer, skipped, "RTSP connection rejected: per-peer connection cap reached");
            }
            continue;
        };
        let accepted = tokio::time::Instant::now();
        let h = h.clone();
        let media = media.clone();
        let configs = configurations.clone();
        let mics = microphones.clone();
        let unauthorized_warn = unauthorized_warn.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _peer_permit = peer_permit;
            if let Err(e) = connection(socket, peer, accepted, h, media, configs, mics).await {
                if e.downcast_ref::<UnauthorizedPeer>().is_some() {
                    if let Some(skipped) = unauthorized_warn.lock().unwrap().allow() {
                        tracing::warn!(%peer, skipped, error = %format!("{e:#}"), "RTSP request rejected");
                    }
                    return;
                }
                // A client closing a connection early is routine; anything else
                // prevents a stream from starting and must be visible.
                let closed = e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    )
                });
                if closed {
                    tracing::debug!(%peer, error = %e, "RTSP connection closed");
                } else {
                    tracing::warn!(%peer, error = %format!("{e:#}"), "RTSP request failed");
                }
            }
        });
    }
}
/// A request's name in the launch's timing line; `None` for one that is no part of a start.
fn timeline_step(method: &str) -> Option<&'static str> {
    ["options", "describe", "setup", "announce", "play"]
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(method))
}
async fn read_message(socket: &mut TcpStream, launches: &[Launch]) -> Result<(Launch, Vec<u8>)> {
    let mut first = [0; 4];
    socket.read_exact(&mut first).await?;
    let word = u32::from_be_bytes(first);
    if word & 0x80000000 != 0 {
        let size = (word & 0x7fffffff) as usize;
        if size > rtsp::MAX_MESSAGE {
            bail!("encrypted RTSP message too large");
        }
        let mut header = [0; 20];
        socket.read_exact(&mut header).await?;
        let mut encrypted = vec![0; size];
        socket.read_exact(&mut encrypted).await?;
        let mut iv = [0; 12];
        iv[..4].copy_from_slice(&u32::from_be_bytes(header[..4].try_into().unwrap()).to_le_bytes());
        iv[10] = b'C';
        iv[11] = b'R';
        let sequence = u32::from_be_bytes(header[..4].try_into().unwrap());
        for launch in launches.iter().filter(|l| l.rtsp_encrypted) {
            if let Ok(raw) = crypto::gcm_open(&launch.key, &iv, &header[4..], &encrypted) {
                if !launch.rtsp_received.lock().unwrap().accept(sequence) {
                    bail!("replayed RTSP message");
                }
                return Ok((launch.clone(), raw));
            }
        }
        bail!("RTSP authentication failed");
    }
    let legacy: Vec<_> = launches.iter().filter(|l| !l.rtsp_encrypted).collect();
    if legacy.len() > 1 {
        bail!("ambiguous legacy RTSP peer; use encrypted RTSP");
    }
    let Some(launch) = legacy.into_iter().next() else {
        if !launches.is_empty() {
            bail!("unencrypted RTSP message for encrypted launch");
        }
        bail!("ambiguous legacy RTSP peer; use encrypted RTSP");
    };
    let mut message = rtsp::MessageBuffer::default();
    let mut complete = message.append(&first)?;
    let mut chunk = [0; 4096];
    while !complete {
        let read = socket.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        complete = message.append(&chunk[..read])?;
    }
    Ok((launch.clone(), message.into_bytes()))
}
async fn connection(
    mut socket: TcpStream,
    peer: SocketAddr,
    accepted: tokio::time::Instant,
    h: Shared,
    media: Arc<butterpollo_stream::stream::Media>,
    configs: Arc<Mutex<HashMap<String, Negotiated>>>,
    // Launches that set up the microphone stream, until their ANNOUNCE.
    mics: Arc<Mutex<HashSet<String>>>,
) -> Result<()> {
    socket.set_nodelay(true)?;
    let (launches, expired) = {
        let mut sessions = h.sessions.lock().unwrap();
        let expired = sessions.expire();
        let launches = sessions.rtsp_for_peer(peer.ip());
        (launches, expired)
    };
    // Release expired launches off the async worker so display, audio, or co-op
    // teardown never stalls the runtime or eats into this handshake's deadline.
    if !expired.is_empty() {
        tokio::task::spawn_blocking(move || drop(expired));
    }
    if launches.is_empty() {
        return Err(UnauthorizedPeer.into());
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fixture) = h.reconnect_fixture() {
        fixture.before_rtsp_cleanup().await;
    }
    {
        // A launch may arrive after the authorization snapshot above. Keep
        // the session map locked through pruning so an older connection
        // cannot erase its ANNOUNCE or microphone SETUP state.
        let sessions = h.sessions.lock().unwrap();
        let live =
            |id: &String| sessions.pending.contains_key(id) || sessions.active.contains_key(id);
        configs.lock().unwrap().retain(|id, _| live(id));
        mics.lock().unwrap().retain(live);
    }

    {
        let deadline = handshake_deadline(&h);
        let (launch, raw) =
            tokio::time::timeout_at(accepted + deadline, read_message(&mut socket, &launches))
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "the RTSP client sent no complete request within {} ms of connecting",
                        deadline.as_millis()
                    )
                })??;
        let req = rtsp::Request::parse(&raw)?;
        let began = std::time::Instant::now();
        if let Some(step) = timeline_step(&req.method) {
            launch.timeline.mark(step);
        }
        h.request_codec_probe();
        let mut headers = vec![];
        let mut body = Vec::new();
        let mut code = 200;
        let mut reason = "OK";
        // DESCRIBE offers, and ANNOUNCE accepts, AC3 and E-AC3 only where FFmpeg's encoder
        // opens for the launch's channel count, and an ANNOUNCE's pick is opened for its own:
        // each probe loads FFmpeg (once per codec and channel count), off the async task. An
        // SDP that doesn't parse is refused below. Without passthrough nothing but Opus is
        // offered, which needs no FFmpeg. A probe that can't run (FFmpeg's folder unknown, or
        // the probe panicked) refuses the request with a 500, never by dropping the connection.
        let mut dolby = 0;
        let mut launch_audio_channels = 2u8;
        let mut audio_check = None;
        let mut probe_failed = None;
        if matches!(req.method.as_str(), "DESCRIBE" | "ANNOUNCE") {
            match negotiate::probe_audio(
                &h,
                &launch,
                || {
                    (req.method == "ANNOUNCE")
                        .then(|| Negotiated::from_sdp(&req.body).ok())
                        .flatten()
                },
                req.headers.get("host").map(String::as_str),
            )
            .await
            {
                Ok(probed) => (dolby, launch_audio_channels, audio_check) = probed,
                Err(error) => {
                    tracing::error!(
                        client = %launch.client.name,
                        method = %req.method,
                        error = %format!("{error:#}"),
                        "passthrough audio could not be probed: the request is refused"
                    );
                    probe_failed = Some(error);
                }
            }
        }
        let host_fault = probe_failed.is_some();
        let result: Result<()> = async {
            if let Some(error) = probe_failed.take() {
                return Err(error);
            }
            // The launch may have been replaced, started or expired since
            // the snapshot above; a live one is claimed by this request.
            h.sessions.lock().unwrap().claim(&launch.id)?;
            let ports = h.config.read().unwrap().ports()?;
            match req.method.as_str() {
                "OPTIONS" => headers.push((
                    "Public",
                    "OPTIONS, DESCRIBE, SETUP, ANNOUNCE, PLAY, TEARDOWN".to_owned(),
                )),
                "DESCRIBE" => {
                    let negotiate::Offer {
                        config,
                        flags,
                        encryption_mode,
                        input_capabilities,
                        mic,
                    } = negotiate::offer(&h, &launch, peer, &media)?;
                    // Probes are answered only for sessions offered roaming here.
                    launch
                        .roaming_offered
                        .store(true, std::sync::atomic::Ordering::Release);
                    body = rtsp::describe_with_options(
                        input_capabilities,
                        if encryption_mode == 0 { 5 } else { 7 },
                        if encryption_mode == 2 { 7 } else { 1 },
                        flags & 0x100 != 0,
                        flags & 0x10000 != 0,
                        // A background game's worker has no PyroWave encoder. Without the offer
                        // the device takes the next codec it knows, as above.
                        flags & 0x800000 != 0 && !launch.isolated,
                        mic,
                        true,
                        offers_link_notice(&config),
                        config.phase_lock(),
                    )
                    .into_bytes();
                    // A legacy HEVC offer permits 8-bit playback unconditionally.
                    // Give Main10-only devices a separate, profile-specific offer.
                    if flags & 0x300 == 0x200 {
                        body.extend_from_slice(b"a=x-rl-hevc-main10:1\r\n");
                    }
                    // AMF and Quick Sync's HEVC recover lost references unless
                    // long-term references are turned off; NVENC invalidates them
                    // natively. Flag 0x40000000: the driver took the settings for it when the
                    // probe opened the encoder. No loss was tried.
                    let backend = *h.probed_encoder.lock().unwrap();
                    if offers_invalidation(flags, backend, &config, &launch) {
                        body.extend_from_slice(b"a=x-nv-video[0].refPicInvalidation:1\r\n");
                    }
                    if let Some(custom) = launch.options.surround_params.as_ref()
                        && butterpollo_media_policy::audio::OpusLayout::valid_custom(custom)
                    {
                        let normal_wire =
                            butterpollo_media_policy::audio::OpusLayout::gfe_wire_surround_params(
                                custom,
                            );
                        let at = body
                            .windows(9)
                            .position(|b| b == b"a=fmtp:97")
                            .unwrap_or(body.len());
                        body.splice(
                            at..at,
                            format!(
                                "a=fmtp:97 surround-params={normal_wire}\r\na=fmtp:97 surround-params={custom}\r\n"
                            )
                            .bytes(),
                        );
                    }
                    // Last: the lines after an m= line describe its stream.
                    let modes = h.packed_modes.load(std::sync::atomic::Ordering::Acquire)
                        & butterpollo_stream::state::packed_modes_allowed(&config);
                    if modes != 0 {
                        use rubylight_protocol::packed444;
                        body.extend_from_slice(
                            format!(
                                "a={}:{}\r\na={}:{}\r\na={}:{}\r\n",
                                packed444::VERSION_ATTRIBUTE,
                                packed444::VERSION,
                                packed444::MODES_ATTRIBUTE,
                                modes,
                                packed444::LAYERED_MODES_ATTRIBUTE,
                                modes & packed444::LAYERED_MODES
                            )
                            .as_bytes(),
                        );
                    }
                    body.extend_from_slice(
                        format!(
                            "a={}:1\r\n",
                            rubylight_protocol::capture_latency::DESCRIBE_ATTRIBUTE
                        )
                        .as_bytes(),
                    );
                    // Only opt-in Nightjar launches using the ordinary link controller.
                    if config.link_rate_adaptation()
                        && !butterpollo_stream::stream::congestion_mode(&config).0
                        && matches!(butterpollo_media_policy::rate_change::launch_choice(launch.options.rate_change), Ok(true))
                    {
                        body.extend_from_slice(rubylight_protocol::control::PROGRESS_OFFER.as_bytes());
                        body.extend_from_slice(b"\r\n");
                    }
                    // Each SETUP answers for itself, and the replay window takes them in any order.
                    body.extend_from_slice(
                        format!(
                            "a={}:{}\r\n",
                            rubylight_protocol::rtsp_parallel::DESCRIBE_ATTRIBUTE,
                            rubylight_protocol::rtsp_parallel::VERSION
                        )
                        .as_bytes(),
                    );
                    // These three SETUPs change no launch state. Keep the usual
                    // answers available for clients that do not take this offer.
                    if launch.rtsp_encrypted && let Ok(ping) = launch.ping.as_bytes().try_into() {
                        let setup = rubylight_protocol::rtsp_parallel::Setup {
                            audio: ports.audio,
                            video: ports.video,
                            control: ports.control,
                            connect_data: launch.connect_data,
                            ping,
                        };
                        if let Some(value) = setup.header_value() {
                            headers.push((rubylight_protocol::rtsp_parallel::SETUP_HEADER, value));
                        }
                    }
                    if let Some(offer) = butterpollo_media_policy::audio_passthrough::ss_audio_codec_offer(
                        dolby,
                        launch_audio_channels,
                    ) {
                        body.extend_from_slice(
                            format!(
                                "a={}:{offer}\r\n",
                                butterpollo_media_policy::audio_passthrough::SS_OFFER_ATTRIBUTE
                            )
                            .as_bytes(),
                        );
                    }
                    body.extend_from_slice(
                        butterpollo_stream::extensions::stream_offered(&h, &config, dolby, &launch)
                            .describe_lines()
                            .as_bytes(),
                    );
                    if mic {
                        body.extend_from_slice(butterpollo_session::mic::sdp(ports.mic).as_bytes());
                    }
                    headers.push(("Content-Type", "application/sdp".into()));
                }
                "SETUP" => {
                    let mut mic_setup = false;
                    let port = if req.target.contains("=audio") {
                        ports.audio
                    } else if req.target.contains("=video") {
                        ports.video
                    } else if req.target.contains("=control") {
                        ports.control
                    } else if req.target.contains("=mic")
                        && !launch.speakers_only()
                        && takes_mic(&butterpollo_stream::stream::effective_config(&h, &launch)?, &media)
                    {
                        mics.lock().unwrap().insert(launch.id.clone());
                        mic_setup = true;
                        ports.mic
                    } else {
                        bail!("unknown stream setup target")
                    };
                    headers.push(("Session", format!("{};timeout = 90", rubylight_protocol::rtsp_parallel::SESSION)));
                    headers.push(("Transport", format!("server_port={port}")));
                    if mic_setup {
                        headers.push((
                            rubylight_protocol::mic::FRAMING_HEADER,
                            rubylight_protocol::mic::FRAMING_SINGLE_PKCS7.to_string(),
                        ));
                    }
                    if port == ports.control {
                        headers.push(("X-SS-Connect-Data", launch.connect_data.to_string()));
                    } else {
                        headers.push(("X-SS-Ping-Payload", launch.ping.clone()));
                    }
                }
                "ANNOUNCE" => {
                    configs.lock().unwrap().remove(&launch.id);
                    let mut negotiated = Negotiated::from_sdp(&req.body)?;
                    butterpollo_media_policy::audio_passthrough::apply_announce_audio(
                        &mut negotiated,
                        dolby,
                        launch_audio_channels,
                        req.headers.get("host").map(String::as_str),
                    );
                    match negotiate::check(
                        &h,
                        &launch,
                        peer,
                        &mut negotiated,
                        dolby,
                        audio_check.take(),
                        || mics.lock().unwrap().contains(&launch.id),
                    )
                    .await?
                    {
                        Some(Refusal::Encryption) => {
                            code = 403;
                            reason = "Required control, audio and video encryption was not negotiated";
                        }
                        Some(Refusal::Codec) => {
                            code = 406;
                            reason = "Requested codec is unavailable";
                        }
                        #[cfg(windows)]
                        Some(Refusal::Display) => {
                            code = 406;
                            reason = "Requested codec is unavailable on this display";
                        }
                        Some(Refusal::Packed) => {
                            // Keep "packed" in the RTSP status reason for Nightjar's fallback.
                            code = 400;
                            reason = "Packed 4:4:4 unavailable";
                            body = reason.as_bytes().to_vec();
                        }
                        None => {
                            headers.extend(
                                butterpollo_media_policy::audio_passthrough::announce_response_headers(
                                    &negotiated,
                                ),
                            );
                            configs
                                .lock()
                                .unwrap()
                                .insert(launch.id.clone(), negotiated);
                        }
                    }
                }
                // A client that plays each stream on its own plays the
                // microphone after the session has started.
                "PLAY" if req.target.contains("streamid=mic") => {}
                "PLAY" => {
                    let config = configs.lock().unwrap().remove(&launch.id);
                    let Some(config) = config else {
                        // Pre-GFE-3.22 stock Moonlight clients send separate PLAY requests for
                        // `streamid=video` then `streamid=audio`; answer the follow-up audio
                        // PLAY idempotently once active, while still rejecting duplicate `PLAY /`.
                        if req.target.contains("streamid=audio")
                            && h.sessions
                                .lock()
                                .unwrap()
                                .active
                                .get(&launch.id)
                                .is_some_and(|s| !s.stopping())
                        {
                            return Ok(());
                        }
                        anyhow::bail!("ANNOUNCE required before PLAY");
                    };
                    negotiate::start(&h, &launch, &media, config, "rtsp_play", || {
                        mics.lock().unwrap().remove(&launch.id);
                    })
                    .await?;
                }
                "TEARDOWN" => {
                    configs.lock().unwrap().remove(&launch.id);
                    mics.lock().unwrap().remove(&launch.id);
                    let canceled = h.sessions.lock().unwrap().request_stop(Some(&launch.id));
                    if !canceled.is_empty() {
                        tokio::task::spawn_blocking(move || drop(canceled));
                    }
                }
                _ => {
                    code = 405;
                    reason = "Method Not Allowed";
                }
            }
            Ok(())
        }
        .await;
        tracing::info!(method = %req.method, ok = result.is_ok(), ms = began.elapsed().as_millis() as u64, "RTSP request timing");
        if let Err(error) = result {
            tracing::warn!(client = %launch.client.name, method = %req.method, error = %format!("{error:#}"), "RTSP request rejected");
            let unoffered_mic = req.method == "SETUP" && req.target.contains("=mic");
            let duplicate_play =
                req.method == "PLAY" && h.sessions.lock().unwrap().active.contains_key(&launch.id);
            if !unoffered_mic && !duplicate_play && !is_superseded(&h, &launch) {
                h.record_launch_failure(&launch.client.uuid, &format!("{error:#}"));
            }
            (code, reason) = if host_fault {
                (500, "Internal Server Error")
            } else {
                (400, "Bad Request")
            };
            headers.clear();
            body = reason.as_bytes().to_vec();
        }
        if code != 200 {
            tracing::warn!(
                client = %launch.client.name,
                method = %req.method,
                code,
                reason,
                "RTSP request refused"
            );
        }
        let mut response = rtsp::response(req.cseq, code, reason, &headers, &body);
        if launch.rtsp_encrypted {
            let mut iv = [0; 12];
            let counter = launch
                .rtsp_counter
                .fetch_update(
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                    |n| n.checked_add(1),
                )
                .map_err(|_| anyhow::anyhow!("RTSP nonce exhausted"))?;
            iv[..4].copy_from_slice(&counter.to_le_bytes());
            iv[10] = b'H';
            iv[11] = b'R';
            let (tag, b) = crypto::gcm_seal(&launch.key, &iv, &response)?;
            response = ((b.len() as u32) | 0x80000000).to_be_bytes().to_vec();
            response.extend_from_slice(&counter.to_be_bytes());
            response.extend_from_slice(&tag);
            response.extend_from_slice(&b);
        }
        tokio::time::timeout(deadline, async {
            socket.write_all(&response).await?;
            socket.flush().await
        })
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "the RTSP client took no {} response within {} ms",
                req.method,
                deadline.as_millis()
            )
        })??;
        // Moonlight reads each response to EOF and opens a fresh TCP connection
        // for the next request. Close after the complete authenticated response.
        Ok(())
    }
}
/// [`HANDSHAKE_DEADLINE`], or the reconnect matrix's shorter one.
fn handshake_deadline(h: &Shared) -> Duration {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(deadline) = h.reconnect_fixture().and_then(|f| f.rtsp_deadline()) {
        return deadline;
    }
    let _ = h;
    HANDSHAKE_DEADLINE
}
/// Whether the host's `DESCRIBE` advertises `0x5538` link notices: only when at least one
/// host bitrate controller (`link_rate_adaptation` or `congestion_control`) is enabled.
pub(crate) fn offers_link_notice(config: &butterpollo_config::config::Config) -> bool {
    config.link_rate_adaptation() || config.congestion_control()
}

#[cfg(test)]
mod tests;
