//! The encrypted RTSP exchange in which a client says what to stream, one request per
//! connection.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/rtsp_server.rs` of Rubylight, by
//! RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{Host, Shared, audio::Speakers, lock, stream::Session, tls::peer_group};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::rtsp::{MAX_MESSAGE, Negotiated, Request, response};
use rubylight_wire::crypto;
use std::{net::IpAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};

/// Marks an encrypted message in its length.
const ENCRYPTED: u32 = 0x8000_0000;
/// Connections served at once; a client uses one at a time.
const CONNECTIONS: usize = 8;

pub(crate) async fn serve(listener: TcpListener, host: Shared) {
    let connections = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let (socket, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!("could not accept an RTSP connection: {error}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let sessions = waiting(&host, peer.ip());
        if sessions.is_empty() {
            continue;
        }
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        tokio::spawn(async move {
            let _permit = permit;
            let served = tokio::time::timeout(Duration::from_secs(10), exchange(socket, &sessions));
            match served.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!("RTSP: {error:#}"),
                Err(_) => tracing::warn!("RTSP: the client was too slow"),
            }
        });
    }
}

/// The sessions that a connection from `peer` can belong to. Devices can share an address.
fn waiting(host: &Host, peer: IpAddr) -> Vec<Arc<Session>> {
    let sessions = lock(&host.stream).sessions.clone();
    sessions
        .into_iter()
        .flatten()
        .filter(|session| session.peer == peer_group(peer) && session.alive())
        .collect()
}

async fn exchange(mut socket: TcpStream, sessions: &[Arc<Session>]) -> Result<()> {
    socket.set_nodelay(true)?;
    let length = socket.read_u32().await?;
    let length = frame_length(length)?;
    let mut header = [0; 20];
    socket.read_exact(&mut header).await?;
    let mut sealed = vec![0; length];
    socket.read_exact(&mut sealed).await?;
    // Only the key of its own session opens a request.
    let (session, request) = sessions
        .iter()
        .find_map(|session| Some((session, open(session, &header, &sealed).ok()?)))
        .context("a request that belongs to no session")?;
    let request = Request::parse(&request)?;
    tracing::info!(method = request.method, target = request.target, "RTSP");
    let answer = if request.method == "PLAY" {
        let session = session.clone();
        let cseq = request.cseq;
        tokio::task::spawn_blocking(move || match session.play() {
            Ok(()) => response(cseq, 200, "OK", &[], b""),
            Err(error) => {
                tracing::error!("could not start the stream: {error:#}");
                response(cseq, 500, "Internal Server Error", &[], b"")
            }
        })
        .await?
    } else {
        answer(session, &request)
    };
    socket.write_all(&seal(session, &answer)?).await?;
    socket.shutdown().await?;
    Ok(())
}

/// The sealed size an RTSP frame announces; encrypted, and no larger than a request may be.
fn frame_length(announced: u32) -> Result<usize> {
    ensure!(announced & ENCRYPTED != 0, "an unencrypted request");
    let length = usize::try_from(announced & !ENCRYPTED)?;
    ensure!(length <= MAX_MESSAGE, "a request of {length} bytes");
    Ok(length)
}

fn iv(sequence: u32, from: u8) -> [u8; 12] {
    let mut iv = [0; 12];
    iv[..4].copy_from_slice(&sequence.to_le_bytes());
    iv[10] = from;
    iv[11] = b'R';
    iv
}

fn open(session: &Session, header: &[u8; 20], sealed: &[u8]) -> Result<Vec<u8>> {
    let (sequence, tag) = header.split_first_chunk::<4>().context("short header")?;
    let sequence = u32::from_be_bytes(*sequence);
    let request = crypto::gcm_open(&session.key, &iv(sequence, b'C'), tag, sealed)?;
    ensure!(
        lock(&session.rtsp).received.accept(sequence),
        "a repeated request"
    );
    Ok(request)
}

fn seal(session: &Session, answer: &[u8]) -> Result<Vec<u8>> {
    let sequence = {
        let mut counters = lock(&session.rtsp);
        counters.sent = counters.sent.checked_add(1).context("too many answers")?;
        counters.sent
    };
    let (tag, sealed) = crypto::gcm_seal(&session.key, &iv(sequence, b'H'), answer)?;
    let length = u32::try_from(sealed.len())? | ENCRYPTED;
    Ok([
        &length.to_be_bytes()[..],
        &sequence.to_be_bytes(),
        &tag,
        &sealed,
    ]
    .concat())
}

/// What this server offers. The parameter sets say that HEVC is there; the last lines are the
/// Opus layouts for stereo, 5.1 and 7.1, each as channels, streams, coupled streams and order.
const DESCRIPTION: &str = "a=x-ss-general.featureFlags:0\r\n\
    a=x-ss-general.encryptionSupported:7\r\n\
    a=x-ss-general.encryptionRequested:1\r\n\
    sprop-parameter-sets=AAAAAU\r\n\
    a=fmtp:97 surround-params=21101\r\n\
    a=fmtp:97 surround-params=642014235\r\n\
    a=fmtp:97 surround-params=85301623457\r\n\
    a=fmtp:97 surround-params=21101\r\n\
    a=fmtp:97 surround-params=660014523\r\n\
    a=fmtp:97 surround-params=88001672345\r\n";

fn answer(session: &Session, request: &Request) -> Vec<u8> {
    let ports = session.ports;
    let ok = |headers: &[(&str, String)], body: &str| {
        response(request.cseq, 200, "OK", headers, body.as_bytes())
    };
    match request.method.as_str() {
        "OPTIONS" => ok(
            &[(
                "Public",
                "OPTIONS, DESCRIBE, SETUP, ANNOUNCE, PLAY, TEARDOWN".to_owned(),
            )],
            "",
        ),
        "DESCRIBE" => ok(
            &[("Content-Type", "application/sdp".to_owned())],
            DESCRIPTION,
        ),
        "SETUP" => {
            let ping = || {
                (
                    "X-SS-Ping-Payload",
                    String::from_utf8_lossy(&session.ping).into_owned(),
                )
            };
            let (port, extra) = if request.target.contains("=audio") {
                (ports.audio, ping())
            } else if request.target.contains("=video") {
                (ports.video, ping())
            } else if request.target.contains("=control") {
                let data = session.connect_data.to_string();
                (ports.control, ("X-SS-Connect-Data", data))
            } else {
                return response(request.cseq, 404, "Not Found", &[], b"");
            };
            ok(
                &[
                    ("Session", "DEADBEEFCAFE;timeout = 90".to_owned()),
                    ("Transport", format!("server_port={port}")),
                    extra,
                ],
                "",
            )
        }
        "ANNOUNCE" => match Negotiated::from_sdp(&request.body).and_then(supported) {
            Ok(stream) => {
                *lock(&session.negotiated) = Some(stream);
                ok(&[], "")
            }
            Err(error) => {
                tracing::error!("can't stream what the client asks for: {error:#}");
                response(request.cseq, 406, "Not Acceptable", &[], b"")
            }
        },
        "TEARDOWN" => ok(&[], ""),
        _ => response(request.cseq, 404, "Not Found", &[], b""),
    }
}

/// Refuses what this server can't do, rather than sending something else.
pub(crate) fn supported(stream: Negotiated) -> Result<Negotiated> {
    ensure!(stream.codec <= 1, "only H.264 and HEVC are available");
    ensure!(
        !stream.ten_bit() && !stream.hdr && !stream.yuv444,
        "only 8-bit 4:2:0 video is available"
    );
    ensure!(
        stream.width.is_multiple_of(2) && stream.height.is_multiple_of(2),
        "the picture's sides must be even"
    );
    ensure!(
        Speakers::from_count(stream.audio_channels.into()).is_some(),
        "only stereo, 5.1 and 7.1 sound are available"
    );
    ensure!(
        stream.encryption & 1 != 0,
        "the client doesn't encrypt its input"
    );
    Ok(stream)
}

#[cfg(test)]
mod properties {
    use super::{ENCRYPTED, MAX_MESSAGE, Negotiated, Request, frame_length, iv, supported};
    use proptest::prelude::*;

    proptest! {
        /// A frame length is accepted only when encrypted and within the message limit.
        #[test]
        fn frame_length_is_bounded(announced in any::<u32>()) {
            match frame_length(announced) {
                Ok(length) => {
                    prop_assert!(announced & ENCRYPTED != 0);
                    prop_assert!(length <= MAX_MESSAGE);
                }
                Err(_) => prop_assert!(
                    announced & ENCRYPTED == 0
                        || usize::try_from(announced & !ENCRYPTED).is_ok_and(|n| n > MAX_MESSAGE)
                ),
            }
        }

        /// The nonce carries the sequence and direction and nothing else.
        #[test]
        fn iv_layout(sequence in any::<u32>(), from in any::<u8>()) {
            let iv = iv(sequence, from);
            prop_assert_eq!(&iv[..4], &sequence.to_le_bytes());
            prop_assert!(iv[4..10].iter().all(|b| *b == 0));
            prop_assert_eq!((iv[10], iv[11]), (from, b'R'));
        }

        /// Hostile request and SDP bytes end in an error or a validated stream, never a panic;
        /// a stream the host accepts has even, bounded sides.
        #[test]
        fn parsers_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let _ = Request::parse(&bytes);
            if let Ok(stream) = Negotiated::from_sdp(&bytes).and_then(supported) {
                prop_assert!(stream.width.is_multiple_of(2) && stream.height.is_multiple_of(2));
                prop_assert!((64..=16384).contains(&stream.width));
                prop_assert!((64..=16384).contains(&stream.height));
            }
        }

        /// Structured SDP lines with arbitrary values never panic either.
        #[test]
        fn sdp_attributes_never_panic(
            lines in proptest::collection::vec(
                (
                    prop::sample::select(vec![
                        "x-nv-video[0].clientViewportWd", "x-nv-video[0].clientViewportHt",
                        "x-nv-video[0].maxFPS", "x-nv-video[0].clientRefreshRateX100",
                        "x-nv-vqos[0].bw.maximumBitrateKbps", "x-nv-video[0].packetSize",
                        "x-nv-audio.surround.numChannels", "x-ss-general.encryptionEnabled",
                        "x-nv-vqos[0].bitStreamFormat", "x-nv-video[0].videoEncoderSlicesPerFrame",
                    ]),
                    "\\PC{0,14}",
                ),
                0..12,
            )
        ) {
            let sdp: String = lines.iter().map(|(k, v)| format!("a={k}:{v}\r\n")).collect();
            let _ = Negotiated::from_sdp(sdp.as_bytes());
        }
    }
}
