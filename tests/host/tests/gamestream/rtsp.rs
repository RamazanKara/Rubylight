//! Public RTSP server over the GPU-free reconnect harness. Fixed advertised ports and
//! handshake values, ephemeral loopback listeners. No ENet client or real input.
use super::{Harness, Launch, WAIT, address, crypto, sealed_rtsp, snapshot::check};
use anyhow::Result;
use nightjar_core::{
    rtsp::{Handshake, HandshakeParams, MicrophoneState},
    sdp::{ENCFLG_ALL, SCM_H264, StreamConfig},
};
use std::fmt::Write;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn exchange(h: &Harness, wire: &[u8]) -> Result<Vec<u8>> {
    tokio::time::timeout(WAIT, async {
        let mut socket = tokio::net::TcpStream::connect(address(h.ports.rtsp)).await?;
        socket.write_all(wire).await?;
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).await?;
        Ok(reply)
    })
    .await?
}

// For a fixed key and nonce, authenticating the ciphertext and comparing every plaintext
// byte plus the framing header pins the whole datagram, without opaque ciphertext dumps.
fn append(trace: &mut String, launch: &Launch, origin: u8, wire: &[u8]) -> Result<()> {
    writeln!(
        trace,
        "--- {} ---",
        if origin == b'C' { "client" } else { "host" }
    )?;
    let plain = if launch.rtsp_encrypted {
        assert!(wire.len() >= 24);
        let size = u32::from_be_bytes(wire[..4].try_into()?);
        assert_eq!(size, 0x80000000 | (wire.len() - 24) as u32);
        let seq = u32::from_be_bytes(wire[4..8].try_into()?);
        let mut iv = [0; 12];
        iv[..4].copy_from_slice(&seq.to_le_bytes());
        iv[10..].copy_from_slice(&[origin, b'R']);
        writeln!(trace, "header {}", hex::encode(&wire[..8]))?;
        crypto::gcm_open(&launch.key, &iv, &wire[8..24], &wire[24..])?
    } else {
        wire.to_vec()
    };
    let text = String::from_utf8(plain)?;
    if origin == b'H' {
        assert!(text.starts_with("RTSP/1.0 200"), "{text}");
    }
    writeln!(trace, "{}", text.replace('\\', "\\\\").replace('\r', "\\r"))?;
    Ok(())
}

async fn start(encrypted: bool, extra: &str) -> Result<(Harness, Launch)> {
    let h = Harness::configured(
        10_000,
        1,
        "mouse=false\nlan_encryption_mode=1\nstream_mic=true\n",
    )
    .await?;
    let app = h.h.apps.read().unwrap()[0].id();
    let url = format!(
        "https://127.0.0.1:{}/launch?appid={app}&mode=640x480x60&rikey=07070707070707070707070707070707&rikeyid=1&corever={}{extra}",
        h.ports.https,
        u8::from(encrypted)
    );
    let body = h.clients[0]
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert!(body.contains("status_code=\"200\""), "{body}");
    let launch = {
        let mut sessions = h.h.sessions.lock().unwrap();
        let launch = sessions.pending.values_mut().next().unwrap();
        launch.ping = "0123456789abcdef".into();
        launch.connect_data = 0x12345678;
        launch.clone()
    };
    assert_eq!(launch.rtsp_encrypted, encrypted);
    // Media and RTSP are already bound. Fix only what the host advertises.
    h.h.config
        .write()
        .unwrap()
        .values
        .insert("port".into(), "47989".into());
    Ok((h, launch))
}

async fn finish(h: Harness, l: Launch, mut trace: String, name: &str) -> Result<()> {
    let session = h.h.sessions.lock().unwrap().active[&l.id].clone();
    // Explicit projection. New host-only fields, Serde names and declaration order
    // are not part of this contract. The labels stay stable if Rust fields move.
    writeln!(trace, "--- settings at PLAY ---")?;
    macro_rules! settings {
        ($($field:ident),* $(,)?) => {
            $(writeln!(trace, "{} = {}", stringify!($field), serde_json::to_string(&session.config.$field)?)?;)*
        };
    }
    settings!(
        width,
        height,
        display_width,
        display_height,
        fps,
        rate_millihz,
        bitrate_kbps,
        configured_bitrate_kbps,
        launch_fec,
        csc_mode,
        codec,
        hdr,
        sdr_10bit,
        yuv444,
        chroma_packing,
        slices,
        references,
        intra_refresh,
        whole_frames,
        vrr_low_latency,
        pyrowave_records,
        pyrowave_client_link_mbps,
        client_wireless,
        client_recv_buf_kib,
        screen_rate_millihz,
        pyrowave_client_pace_mbps,
        pyrowave_row_order,
        packet_size,
        min_fec,
        audio_channels,
        audio_packet_ms,
        audio_quality,
        encryption,
        reliable_control,
        moonlight_features,
        video_qos,
        audio_qos,
        mic,
        mic_single_pkcs7,
        hdr_format,
        dolby_vision_full_range,
        packed_hdr10_plus,
        audio_codec,
        ss_audio_codec_accept,
        audio_unchunked,
        capture_timing,
        sdr_tone_map,
        fec_gf16,
        audio_pcm_rate_hz,
        audio_pcm_bits,
        audio_redundancy,
        cipher_choice,
        audio_aead,
        wifi_keepawake_ms,
    );
    session.stop();
    drop(session);
    drop(l);
    h.empty().await?;
    check(&format!("rtsp/{name}"), &trace);
    Ok(())
}

// The older profiles send SETUP individually even when DESCRIBE includes a shortcut.
// Stock ANNOUNCE follows the Moonlight-qt attributes in stock_announce.rs. The older
// Nightjar profile adds encrypted mono microphone, without newer framing or GF16.
async fn legacy(encrypted: bool, mic: bool) -> Result<()> {
    let (h, l) = start(encrypted, "").await?;
    let mut trace = String::new();
    let mut seq = 0;
    let mut body = String::new();
    for line in include_str!("stock.sdp").lines() {
        body.push_str(line);
        body.push_str(if line.starts_with("a=") {
            " "
        } else if line.starts_with("m=") {
            "  "
        } else {
            ""
        });
        body.push_str("\r\n");
    }
    if mic {
        body = body.replace("encryptionEnabled:5 ", "encryptionEnabled:13 ");
    }
    for (method, target) in [
        ("OPTIONS", "rtsp://127.0.0.1:48010"),
        ("DESCRIBE", "rtsp://127.0.0.1:48010"),
        ("SETUP", "streamid=audio/0/0"),
        ("SETUP", "streamid=video/0/0"),
        ("SETUP", "streamid=control/13/0"),
        ("SETUP", "streamid=mic/0/0"),
        ("ANNOUNCE", "streamid=control/13/0"),
        ("PLAY", "/"),
    ] {
        if !mic && target.contains("=mic") {
            continue;
        }
        seq += 1;
        let sdp = if method == "ANNOUNCE" { &body[..] } else { "" };
        let request = if encrypted {
            sealed_rtsp(&l, seq, method, target, sdp)?
        } else {
            format!(
                "{method} {target} RTSP/1.0\r\nCSeq: {seq}\r\nContent-Length: {}\r\n\r\n{sdp}",
                sdp.len()
            )
            .into_bytes()
        };
        let reply = exchange(&h, &request).await?;
        writeln!(trace, "{method} {target}")?;
        append(&mut trace, &l, b'H', &reply)?;
    }
    let profile = if mic { "nightjar-legacy" } else { "moonlight" };
    let suffix = if encrypted { "encrypted" } else { "plain" };
    finish(h, l, trace, &format!("{profile}-{suffix}")).await
}

async fn current(encrypted: bool) -> Result<()> {
    let (h, l) = start(encrypted, "&rlRateChange=1&rlFecPercentage=15").await?;
    let scheme = if encrypted { "rtspenc" } else { "rtsp" };
    let mut client = Handshake::new(HandshakeParams {
        address: "127.0.0.1".parse()?,
        app_version: "7.1.431.-1".into(),
        server_codec_mode_support: SCM_H264,
        rtsp_session_url: Some(format!("{scheme}://127.0.0.1:48010")),
        config: StreamConfig {
            width: 640,
            height: 480,
            microphone: true,
            remote_input_aes_key: l.key,
            encryption_flags: ENCFLG_ALL,
            prefer_chacha20: Some(true),
            fec_gf16: true,
            client_wireless: true,
            wifi_keepawake: true,
            ..Default::default()
        },
    })?;
    let mut trace = String::new();
    loop {
        let requests = client.next_requests()?;
        if requests.is_empty() {
            break;
        }
        writeln!(trace, "batch {}", requests.len())?;
        let mut replies = Vec::new();
        for request in requests {
            append(&mut trace, &l, b'C', &request)?;
            let reply = exchange(&h, &request).await?;
            append(&mut trace, &l, b'H', &reply)?;
            replies.push(reply);
        }
        client.handle_responses(&replies)?;
    }
    let out = client.finish()?;
    writeln!(
        trace,
        "--- client ---\nsession {} video {} audio {} control {} mic {} {}\ncodec {} encryption {} cipher {} gf16 {}\ncontrol messages {:x?}",
        out.session_id,
        out.video_port,
        out.audio_port,
        out.control_port,
        out.mic_port,
        match out.microphone {
            MicrophoneState::Off => "off",
            MicrophoneState::On => "on",
            MicrophoneState::Unavailable => "unavailable",
            MicrophoneState::NotOffered => "not offered",
        },
        out.negotiated_video_format,
        out.encryption_enabled,
        out.cipher_choice,
        out.fec_gf16,
        out.host_control_messages
    )?;
    finish(h, l, trace, &format!("nightjar-current-{scheme}")).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gamestream_legacy_rtsp() -> Result<()> {
    for encrypted in [false, true] {
        legacy(encrypted, false).await?;
        legacy(encrypted, true).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gamestream_nightjar_rtsp() -> Result<()> {
    current(false).await?;
    current(true).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gamestream_custom_surround() -> Result<()> {
    let (h, launch) = start(true, "&surroundParams=660012345").await?;
    let request = sealed_rtsp(&launch, 1, "DESCRIBE", "rtspenc://127.0.0.1:48010", "")?;
    let mut trace = String::new();
    append(&mut trace, &launch, b'H', &exchange(&h, &request).await?)?;
    assert!(trace.contains("surround-params=660012345"));
    writeln!(trace, "--- end ---")?;
    check("rtsp/surround", &trace);
    Ok(())
}
