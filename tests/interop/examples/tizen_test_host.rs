//! Loopback Rubylight host test server for Tizen WebAssembly pairing,
//! connection, live UDP video/Opus audio streaming, ENet control, input, and
//! rumble integration tests. Runs only when explicitly built via
//! `cargo run -p rubylight-interop --example tizen_test_host`.

use std::io::{self, BufRead, Write};
use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use butterpollo_gamestream::reconnect_harness::Harness;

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
    let harness = Harness::new(timeout_ms, 0).await?;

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
                // Grant full standard client permissions (`None` uses default paired perms).
                let _ = entry
                    .sender
                    .send((pin_copy.clone(), "Samsung TV".to_owned(), None, None, None));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    // Real 5 ms 48 kHz stereo Opus RTP sender targeting the audio UDP peer learned
    // by `harness.media` from the client's audio ping.
    let audio_udp = UdpSocket::bind("127.0.0.1:0")?;
    let audio_sender_port = audio_udp.local_addr()?.port();
    let audio_sent = Arc::new(AtomicU64::new(0));
    let audio_stop = Arc::new(AtomicBool::new(false));
    let audio_sent_bg = audio_sent.clone();
    let audio_stop_bg = audio_stop.clone();
    let host_for_audio = harness.h.clone();
    let media_for_audio = harness.media.clone().expect("harness media");
    let audio_thread = std::thread::spawn(move || {
        let mut seq: u16 = 0;
        let mut ts: u32 = 0;
        let mut pkt = Vec::with_capacity(12 + OPUS_STEREO_5MS.len());
        while !audio_stop_bg.load(Ordering::Acquire) {
            let active_ids: Vec<String> = {
                let sessions = host_for_audio.sessions.lock().unwrap();
                sessions.active.keys().cloned().collect()
            };
            for id in active_ids {
                let peer = media_for_audio.peers.lock().unwrap().get(&id, true);
                if let Some(peer) = peer {
                    pkt.clear();
                    pkt.push(0x80);
                    pkt.push(97); // RTP_PAYLOAD_TYPE_AUDIO
                    pkt.extend_from_slice(&seq.to_be_bytes());
                    pkt.extend_from_slice(&ts.to_be_bytes());
                    pkt.extend_from_slice(&0x52554259u32.to_be_bytes());
                    pkt.extend_from_slice(OPUS_STEREO_5MS);
                    if audio_udp.send_to(&pkt, peer).is_ok() {
                        seq = seq.wrapping_add(1);
                        ts = ts.wrapping_add(240);
                        audio_sent_bg.fetch_add(1, Ordering::Relaxed);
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
        "httpPort": harness.ports.http,
        "httpsPort": harness.ports.https,
        "rtspPort": harness.ports.rtsp,
        "videoPort": harness.ports.video,
        "audioPort": harness.ports.audio,
        "audioSenderPort": audio_sender_port,
        "controlPort": harness.ports.control,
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
