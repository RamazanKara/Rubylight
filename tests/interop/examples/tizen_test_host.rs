//! Loopback Rubylight host test server for Tizen WebAssembly pairing,
//! connection, live UDP video/Opus audio streaming, ENet control, input, and
//! rumble integration tests. Runs only when explicitly built via
//! `cargo run -p rubylight-interop --example tizen_test_host`.

use std::io::{self, BufRead, Write};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use butterpollo_gamestream::reconnect_harness::Harness;
use butterpollo_media_policy::packet::AudioPacketizer;
use butterpollo_stream::stream::Media;

/// Genuine RFC 6716 5 ms 48 kHz stereo Opus frame (440 Hz tone, 61 bytes).
const OPUS_STEREO_5MS: &[u8] = &[
    236, 179, 109, 121, 150, 37, 119, 249, 189, 175, 200, 158, 150, 144, 44, 111, 160, 216, 23,
    166, 184, 173, 143, 105, 51, 218, 196, 35, 7, 175, 182, 228, 16, 231, 233, 6, 11, 15, 7, 221,
    33, 113, 35, 130, 115, 116, 64, 149, 19, 250, 215, 99, 127, 217, 65, 128, 121, 158, 11, 65, 44,
];

#[tokio::main(flavor = "multi_thread", worker_threads = 3)]
async fn main() -> anyhow::Result<()> {
    let pin = std::env::var("NIGHTJAR_TEST_PIN").unwrap_or_else(|_| "4321".to_owned());
    let timeout_ms: u32 = std::env::var("NIGHTJAR_TEST_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15_000);
    let bind_ip: IpAddr = std::env::var("NIGHTJAR_TEST_BIND_IP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| IpAddr::from([127, 0, 0, 1]));
    let custom_http_port: Option<u16> = std::env::var("NIGHTJAR_TEST_HTTP_PORT")
        .ok()
        .and_then(|s| s.parse().ok());
    let extra_conf = if let Some(port) = custom_http_port {
        format!("port={port}\nbind_address={bind_ip}\n")
    } else if bind_ip != IpAddr::from([127, 0, 0, 1]) {
        format!("bind_address={bind_ip}\n")
    } else {
        String::new()
    };
    let harness = Harness::configured(timeout_ms, 0, &extra_conf).await?;

    // When testing discovery on another loopback IP (e.g., 127.0.0.42:47989), bind
    // HTTP, HTTPS, RTSP, and UDP media/control listeners directly on `bind_ip` + the
    // configured ports so the client reaches the real Rubylight host on that address.
    let (http_port, https_port, rtsp_port, video_port, audio_port, control_port, media_for_audio, _extra_listeners) =
        if bind_ip != IpAddr::from([127, 0, 0, 1]) || custom_http_port.is_some() {
            {
                let mut cfg = harness.h.config.write().unwrap();
                if let Some(p) = custom_http_port {
                    cfg.values.insert("port".into(), p.to_string());
                }
                cfg.values.insert("bind_address".into(), bind_ip.to_string());
            }
            let ports = harness.h.config.read().unwrap().ports()?;
            let extra_media = Media::new(harness.h.clone(), bind_ip)?;
            let acceptor = butterpollo_stream::tls::acceptor(&harness.h.identity, true)?;
            let gamestream = butterpollo_gamestream::nvhttp::GamestreamState::new(harness.h.clone());
            let extra_listeners = vec![
                tokio::spawn(butterpollo_stream::tls::serve(
                    SocketAddr::new(bind_ip, ports.http),
                    butterpollo_gamestream::nvhttp::http_router(gamestream.clone()),
                    None,
                )),
                tokio::spawn(butterpollo_stream::tls::serve(
                    SocketAddr::new(bind_ip, ports.https),
                    butterpollo_gamestream::nvhttp::router_with(gamestream, true, None),
                    Some(acceptor),
                )),
                tokio::spawn(butterpollo_gamestream::rtsp_server::serve(
                    SocketAddr::new(bind_ip, ports.rtsp),
                    harness.h.clone(),
                    extra_media.clone(),
                )),
            ];
            // Wait briefly until HTTP listener accepts connections.
            for _ in 0..40 {
                if tokio::net::TcpStream::connect(SocketAddr::new(bind_ip, ports.http))
                    .await
                    .is_ok()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            (
                ports.http,
                ports.https,
                ports.rtsp,
                ports.video,
                ports.audio,
                ports.control,
                extra_media,
                extra_listeners,
            )
        } else {
            (
                harness.ports.http,
                harness.ports.https,
                harness.ports.rtsp,
                harness.ports.video,
                harness.ports.audio,
                harness.ports.control,
                harness.media.clone().expect("harness media"),
                Vec::new(),
            )
        };

    // Auto-approve any incoming pairing request with the configured test PIN.
    let host_for_pin = harness.h.clone();
    let pin_copy = pin.clone();
    let pin_task = tokio::spawn(async move {
        loop {
            let pending = {
                let mut map = host_for_pin.pins.lock().unwrap();
                let key = map.keys().next().cloned();
                key.and_then(|k| map.remove(&k))
            };
            if let Some(entry) = pending {
                // Grant full standard client permissions so tests can launch, resume, and cancel.
                let _ = entry.sender.send((
                    pin_copy.clone(),
                    "Samsung TV".to_owned(),
                    Some(u32::MAX),
                    None,
                    None,
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    // Real 5 ms 48 kHz stereo Opus RTP sender targeting the audio UDP peer learned
    // by `media_for_audio` from the client's audio ping, matching the session's
    // negotiated encryption (plaintext, AES-128-CBC, or AEAD).
    let audio_udp = UdpSocket::bind(SocketAddr::new(bind_ip, 0))?;
    let audio_sender_port = audio_udp.local_addr()?.port();
    let audio_sent = Arc::new(AtomicU64::new(0));
    let audio_stop = Arc::new(AtomicBool::new(false));
    let audio_sent_bg = audio_sent.clone();
    let audio_stop_bg = audio_stop.clone();
    let host_for_audio = harness.h.clone();
    let audio_thread = std::thread::spawn(move || {
        let mut packetizers: std::collections::HashMap<String, AudioPacketizer> =
            std::collections::HashMap::new();
        while !audio_stop_bg.load(Ordering::Acquire) {
            let active: Vec<_> = {
                let sessions = host_for_audio.sessions.lock().unwrap();
                sessions
                    .active
                    .iter()
                    .map(|(id, s)| (id.clone(), s.clone()))
                    .collect()
            };
            packetizers.retain(|id, _| active.iter().any(|(a, _)| a == id));
            for (id, s) in active {
                let peer = media_for_audio.peers.lock().unwrap().get(&id, true);
                if let Some(peer) = peer {
                    let packetizer = packetizers.entry(id).or_insert_with(|| {
                        let encrypted = s.config.encryption & 4 != 0;
                        if encrypted && s.config.audio_aead {
                            let suite = if s.config.uses_chacha20() {
                                butterpollo_crypto::aead_media::MediaSuite::ChaCha20Poly1305
                            } else {
                                butterpollo_crypto::aead_media::MediaSuite::Aes128Gcm
                            };
                            AudioPacketizer::with_aead(s.launch.key, s.launch.key_id, suite, 5)
                        } else {
                            AudioPacketizer::new(s.launch.key, s.launch.key_id, encrypted, 5)
                        }
                    });
                    if let Ok(packets) = packetizer.encode(OPUS_STEREO_5MS) {
                        for pkt in packets {
                            if audio_udp.send_to(&pkt, peer).is_ok() {
                                audio_sent_bg.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let app_id = harness
        .h
        .apps
        .read()
        .unwrap()
        .first()
        .map(|a| a.id())
        .unwrap_or(0);

    let ready = serde_json::json!({
        "bindIp": bind_ip.to_string(),
        "httpPort": http_port,
        "httpsPort": https_port,
        "rtspPort": rtsp_port,
        "videoPort": video_port,
        "audioPort": audio_port,
        "audioSenderPort": audio_sender_port,
        "controlPort": control_port,
        "pin": pin,
        "appId": app_id,
    });
    println!("READY:{ready}");
    io::stdout().flush()?;

    // Command loop over stdin: `STATS`, `RUMBLE`, `QUIT` (or EOF to stop).
    let host_cmd = harness.h.clone();
    let fixture_cmd = harness.fixture.clone();
    let audio_sent_cmd = audio_sent.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let stdin = io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.lock().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let cmd = line.trim();
                    if cmd == "QUIT" {
                        break;
                    } else if cmd == "RUMBLE" {
                        let sessions: Vec<_> = host_cmd
                            .sessions
                            .lock()
                            .unwrap()
                            .active
                            .values()
                            .cloned()
                            .collect();
                        for s in &sessions {
                            s.couch_menu.request_tick();
                        }
                        println!("RUMBLE:{}", sessions.len());
                        let _ = io::stdout().flush();
                    } else if cmd == "STATS" {
                        let forwarded = fixture_cmd.forwarded_inputs.lock().unwrap().len();
                        let (active_sessions, video_frames, idr_requests) = {
                            let sessions = host_cmd.sessions.lock().unwrap();
                            let count = sessions.active.len();
                            let mut frames = 0u64;
                            let mut idrs = 0u64;
                            for s in sessions.active.values() {
                                frames += s.stats.frames.load(Ordering::Acquire);
                                idrs += s.stats.idr_requests.load(Ordering::Acquire);
                            }
                            (count, frames, idrs)
                        };
                        let stats = serde_json::json!({
                            "forwardedInputs": forwarded,
                            "activeSessions": active_sessions,
                            "videoFrames": video_frames,
                            "idrRequests": idr_requests,
                            "audioPacketsSent": audio_sent_cmd.load(Ordering::Relaxed),
                        });
                        println!("STATS:{stats}");
                        let _ = io::stdout().flush();
                    }
                }
            }
        }
    })
    .await;

    audio_stop.store(true, Ordering::Release);
    let _ = audio_thread.join();
    pin_task.abort();
    drop(harness);
    Ok(())
}
