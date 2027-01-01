//! Unit tests for RTSP negotiation, error sanitization, and session warnings.

use super::*;
use butterpollo_session::session::Warnings;
use butterpollo_stream::launch::{
    bitrate::{note_codec_refusal, note_pyrowave_minimum},
    negotiate::cap_pyrowave_packets,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn pyrowave_encoder_uses_the_senders_packet_limit_on_tunnels() {
    let tunnel = "127.77.1.2".parse().unwrap();
    let lan = "192.0.2.1".parse().unwrap();
    for (peer, codec, size, encrypted, expected) in [
        (tunnel, 3, 1360, true, 1280),
        (tunnel, 3, 1392, false, 1312),
        (tunnel, 3, 1024, true, 1024),
        (lan, 3, 8192, true, 8192),
        (tunnel, 1, 1360, true, 1360),
    ] {
        let mut config = Negotiated {
            codec,
            packet_size: size,
            encryption: if encrypted { 2 } else { 0 },
            ..Default::default()
        };
        cap_pyrowave_packets(&mut config, peer);
        assert_eq!(config.packet_size, expected);
    }
}

#[test]
fn a_codec_refusal_clears_when_a_retry_asks_for_an_available_codec() {
    let warnings = Warnings::default();
    note_codec_refusal(&warnings, Some("AV1 encoding is not available.".into()));
    let shown = warnings.snapshot();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].code, "codec_unavailable");
    assert_eq!(shown[0].message, "AV1 encoding is not available.");
    note_codec_refusal(&warnings, None);
    assert!(warnings.snapshot().is_empty());
    // Clearing with nothing shown is harmless.
    note_codec_refusal(&warnings, None);
    assert!(warnings.snapshot().is_empty());
}

fn pyrowave_stream(bitrate_kbps: u32, configured_kbps: u32) -> Negotiated {
    Negotiated {
        codec: 3,
        width: 3840,
        height: 2160,
        fps: 120,
        rate_millihz: 120_000,
        bitrate_kbps,
        configured_bitrate_kbps: configured_kbps,
        ..Negotiated::default()
    }
}

#[test]
fn a_pyrowave_stream_below_the_test_scene_level_is_warned_about_not_refused() {
    let warnings = Warnings::default();
    note_pyrowave_minimum(&warnings, &pyrowave_stream(799_000, 800_000));
    let shown = warnings.snapshot();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].code, "pyrowave_minimum");
    assert!(
        shown[0].message.contains("1493 Mbps"),
        "{}",
        shown[0].message
    );
    assert!(
        shown[0].message.contains("799 Mbps"),
        "{}",
        shown[0].message
    );
    // At the floor the client asked for, the picture's few Mbps to sound and control do not
    // count as below it: the game runs, with no warning.
    note_pyrowave_minimum(&warnings, &pyrowave_stream(1_489_420, 1_492_992));
    assert!(warnings.snapshot().is_empty());
    // Another codec clears a warning left by an earlier negotiation.
    note_pyrowave_minimum(&warnings, &pyrowave_stream(799_000, 800_000));
    let mut hevc = pyrowave_stream(799_000, 800_000);
    hevc.codec = 1;
    note_pyrowave_minimum(&warnings, &hevc);
    assert!(warnings.snapshot().is_empty());
}

#[test]
fn the_floor_uses_the_whole_frame_rate_not_the_fractional_one() {
    // 59.94 fps must be judged at 60 fps, as the client's minimum is; a stream between the two
    // floors is warned about.
    let mut stream = Negotiated {
        codec: 3,
        width: 1920,
        height: 1080,
        fps: 60,
        rate_millihz: 59_940,
        bitrate_kbps: 186_500,
        configured_bitrate_kbps: 186_500,
        ..Negotiated::default()
    };
    let warnings = Warnings::default();
    note_pyrowave_minimum(&warnings, &stream);
    assert_eq!(warnings.snapshot().len(), 1);
    // The 60 fps floor itself passes.
    stream.bitrate_kbps = 186_624;
    stream.configured_bitrate_kbps = 186_624;
    note_pyrowave_minimum(&warnings, &stream);
    assert!(warnings.snapshot().is_empty());
}

/// RTSP negotiation stops before PLAY. Advertise a working microphone to the
/// server without starting control, ping or microphone workers for each case.
struct Rtsp {
    host: Shared,
    media: Arc<butterpollo_stream::stream::Media>,
    configs: Arc<Mutex<HashMap<String, Negotiated>>>,
    mics: Arc<Mutex<HashSet<String>>>,
}

impl Rtsp {
    fn new(host: &Shared, mut launch: Launch, config: &str) -> Self {
        launch.rtsp_encrypted = false;
        host.sessions.lock().unwrap().queue(launch).unwrap();
        *host.config.write().unwrap() = butterpollo_config::config::Config::parse(config).unwrap();
        let mut media = butterpollo_stream::stream::Media::loopback().unwrap();
        Arc::get_mut(&mut media).unwrap().mic = Some(Arc::default());
        Self {
            host: host.clone(),
            media,
            configs: Arc::default(),
            mics: Arc::default(),
        }
    }

    async fn describe(&self) -> String {
        self.ask("DESCRIBE", "control/13/0", Some("")).await
    }

    async fn announce(&self, sdp: &str) -> String {
        self.ask("ANNOUNCE", "control/13/0", Some(sdp)).await
    }

    /// Like the client, open a fresh TCP connection and read each response to EOF.
    async fn ask(&self, method: &str, target: &str, sdp: Option<&str>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (socket, accepted) =
            tokio::join!(tokio::net::TcpStream::connect(addr), listener.accept());
        let (server, peer) = accepted.unwrap();
        let mut socket = socket.unwrap();
        let task = tokio::spawn(connection(
            server,
            peer,
            tokio::time::Instant::now(),
            self.host.clone(),
            self.media.clone(),
            self.configs.clone(),
            self.mics.clone(),
        ));
        let mut request =
            format!("{method} rtsp://{addr}/streamid={target} RTSP/1.0\r\nCSeq: 1\r\n");
        if let Some(sdp) = sdp {
            request.push_str(&format!(
                "Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}",
                sdp.len()
            ));
        } else {
            request.push_str("\r\n");
        }
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).await.unwrap();
        task.await.unwrap().unwrap();
        String::from_utf8_lossy(&reply).into_owned()
    }
}

#[tokio::test]
async fn rejected_rtsp_requests_sanitize_wire_errors_and_ignore_unoffered_mic_setup() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = f.host.clone();
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let launch_id = launch.id.clone();
    let client_uuid = launch.client.uuid.clone();
    let rtsp = Rtsp::new(&h, launch, "stream_mic = false\n");
    let text = rtsp.ask("SETUP", "mic", None).await;
    assert!(text.starts_with("RTSP/1.0 400 Bad Request\r\n"), "{text}");
    assert!(
        !text.contains("unknown stream setup target"),
        "internal error message leaked on wire: {text}"
    );
    assert!(
        h.last_failure(&client_uuid).is_none(),
        "unoffered mic SETUP must not record a launch failure"
    );

    let _ = h.sessions.lock().unwrap().pending.remove(&launch_id);
}

#[test]
fn link_notice_control_message_is_offered_only_when_host_bitrate_adaptation_is_enabled() {
    for (text, expected) in [
        ("", true),
        ("bitrate_adaptation = on\n", true),
        ("bitrate_adaptation = delay\n", true),
        ("bitrate_adaptation = off\n", false),
        ("link_rate_adaptation = false\n", false),
    ] {
        let config = butterpollo_config::config::Config::parse(text).unwrap();
        assert_eq!(offers_link_notice(&config), expected, "{text:?}");
        let sdp = rtsp::describe_with_link_notice(
            0,
            7,
            1,
            true,
            true,
            true,
            false,
            true,
            offers_link_notice(&config),
        );
        assert_eq!(sdp.contains("0x5538"), expected, "{text:?}: {sdp}");
        assert!(sdp.contains("0x5537"), "{text:?}: {sdp}");
    }
}

#[tokio::test]
async fn packed_444_announce_refusal_uses_packed_status_reason_for_client_fallback() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = f.host.clone();
    // Host advertises HEVC 10-bit (0x200) and NO packed modes (0), simulating an unavailable
    // packed mode or failed packed ANNOUNCE check (nightjar#331).
    h.codecs.store(0x200, std::sync::atomic::Ordering::Release);
    h.packed_modes
        .store(0, std::sync::atomic::Ordering::Release);
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let launch_id = launch.id.clone();
    let client_uuid = launch.client.uuid.clone();
    let rtsp = Rtsp::new(&h, launch, "");
    let sdp = format!(
        "a=x-nv-video[0].clientViewportWd:2560\r\n\
         a=x-nv-video[0].clientViewportHt:1440\r\n\
         a=x-nv-video[0].maxFPS:240\r\n\
         a=x-nv-vqos[0].bitStreamFormat:1\r\n\
         a=x-nv-video[0].dynamicRangeMode:1\r\n\
         a={}:1\r\n",
        rubylight_protocol::packed444::REQUEST_ATTRIBUTE
    );
    let text = rtsp.announce(&sdp).await;
    assert!(
        text.starts_with("RTSP/1.0 400 Packed 4:4:4 unavailable\r\n"),
        "ANNOUNCE refusal must carry 'packed' in the RTSP status reason so clients auto-fallback: {text}"
    );
    assert!(
        h.last_failure(&client_uuid)
            .as_deref()
            .is_some_and(|detail| detail.contains("packed")),
        "launch failure must preserve detailed packed refusal"
    );

    let _ = h.sessions.lock().unwrap().pending.remove(&launch_id);
}

#[test]
fn per_peer_rtsp_connection_cap_isolates_peers_and_releases_on_drop() {
    let counts = Arc::new(Mutex::new(HashMap::new()));
    let peer_a: std::net::IpAddr = "192.168.1.10".parse().unwrap();
    let peer_a_mapped =
        std::net::IpAddr::V6(std::net::Ipv4Addr::new(192, 168, 1, 10).to_ipv6_mapped());
    let peer_b: std::net::IpAddr = "192.168.1.11".parse().unwrap();

    let mut held = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_PEER {
        held.push(acquire_peer_permit(&counts, peer_a).expect("within per-peer cap"));
    }
    assert!(
        acquire_peer_permit(&counts, peer_a).is_none(),
        "same peer must be refused at cap"
    );
    assert!(
        acquire_peer_permit(&counts, peer_a_mapped).is_none(),
        "IPv4-mapped IPv6 form shares canonical peer cap"
    );
    let b_permit = acquire_peer_permit(&counts, peer_b).expect("other peer is unaffected");
    drop(held.pop());
    let reacquired = acquire_peer_permit(&counts, peer_a).expect("slot freed on drop");
    drop(reacquired);
    drop(held);
    drop(b_permit);
    assert!(
        counts.lock().unwrap().is_empty(),
        "peer table cleans up once all permits drop"
    );
}

#[test]
fn superseded_launch_detection_distinguishes_replaced_from_expired() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = f.host.clone();
    let client = f.client(0);
    let first = f.launch(client.clone(), butterpollo_session::session::Role::Stream);
    let second = f.launch(client, butterpollo_session::session::Role::Stream);

    // While first is pending, it is not superseded.
    h.sessions.lock().unwrap().queue(first.clone()).unwrap();
    assert!(!is_superseded(&h, &first));

    // When first expires with no replacement, it is not superseded (expiry still reports).
    let _ = h.sessions.lock().unwrap().pending.remove(&first.id);
    assert!(!is_superseded(&h, &first));

    // When replaced by a newer pending launch of the same client and role, it is superseded.
    h.sessions.lock().unwrap().queue(second.clone()).unwrap();
    assert!(is_superseded(&h, &first));
    assert!(!is_superseded(&h, &second));

    let _ = h.sessions.lock().unwrap().pending.remove(&second.id);
}

#[tokio::test]
async fn announce_refuses_plaintext_rtsp_when_encryption_is_required() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = f.host.clone();
    h.codecs.store(0x100, std::sync::atomic::Ordering::Release);
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let launch_id = launch.id.clone();
    let rtsp = Rtsp::new(&h, launch, "lan_encryption_mode = 2\n");
    let sdp = "a=x-nv-video[0].clientViewportWd:1920\r\n\
               a=x-nv-video[0].clientViewportHt:1080\r\n\
               a=x-nv-video[0].maxFPS:60\r\n\
               a=x-nv-vqos[0].bitStreamFormat:1\r\n\
               a=x-ss-general.encryptionEnabled:7\r\n";
    let text = rtsp.announce(sdp).await;
    assert!(
        text.starts_with("RTSP/1.0 403 "),
        "plaintext RTSP must be refused with 403 when encryption is required: {text}"
    );
    assert!(rtsp.configs.lock().unwrap().is_empty());

    let _ = h.sessions.lock().unwrap().pending.remove(&launch_id);
}

#[tokio::test]
async fn announce_retains_mic_setup_until_play_and_clears_stale_config_on_refusal() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = f.host.clone();
    h.codecs.store(0x100, std::sync::atomic::Ordering::Release);
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let launch_id = launch.id.clone();
    let rtsp = Rtsp::new(&h, launch, "");
    rtsp.mics.lock().unwrap().insert(launch_id.clone());

    let good_sdp = format!(
        "a=x-nv-video[0].clientViewportWd:1920\r\n\
         a=x-nv-video[0].clientViewportHt:1080\r\n\
         a=x-nv-video[0].maxFPS:60\r\n\
         a=x-nv-vqos[0].bitStreamFormat:1\r\n\
         a=x-ss-general.encryptionEnabled:{}\r\n",
        1 | butterpollo_session::mic::ENCRYPTION
    );
    let first = rtsp.announce(&good_sdp).await;
    assert!(first.starts_with("RTSP/1.0 200 OK\r\n"), "{first}");
    assert!(rtsp.configs.lock().unwrap()[&launch_id].mic);
    assert!(rtsp.mics.lock().unwrap().contains(&launch_id));

    // A second ANNOUNCE before PLAY still retains the SETUP microphone state.
    let second = rtsp.announce(&good_sdp).await;
    assert!(second.starts_with("RTSP/1.0 200 OK\r\n"), "{second}");
    assert!(rtsp.configs.lock().unwrap()[&launch_id].mic);

    // A refused follow-up ANNOUNCE (unavailable AV1 codec) clears the stale config.
    let bad_sdp = "a=x-nv-video[0].clientViewportWd:1920\r\n\
                   a=x-nv-video[0].clientViewportHt:1080\r\n\
                   a=x-nv-video[0].maxFPS:60\r\n\
                   a=x-nv-vqos[0].bitStreamFormat:2\r\n";
    let refused = rtsp.announce(bad_sdp).await;
    assert!(refused.starts_with("RTSP/1.0 406 "), "{refused}");
    assert!(!rtsp.configs.lock().unwrap().contains_key(&launch_id));

    let _ = h.sessions.lock().unwrap().pending.remove(&launch_id);
}

/// Its worker can't encode PyroWave, and the game would already run when that shows. Without
/// the offer a device that prefers it takes AV1 or HEVC.
#[tokio::test]
async fn a_background_game_is_not_offered_pyrowave() {
    for isolated in [false, true] {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let h = f.host.clone();
        h.codecs.store(
            1 | 0x100 | 0x10000 | 0x800000,
            std::sync::atomic::Ordering::Release,
        );
        let mut launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
        launch.ping = "0123456789abcdef".into();
        launch.isolated = isolated;
        let launch_id = launch.id.clone();
        let rtsp = Rtsp::new(&h, launch, "");
        let described = rtsp.describe().await;
        assert!(described.starts_with("RTSP/1.0 200 "), "{described}");
        assert!(!described.contains(rubylight_protocol::rtsp_parallel::SETUP_HEADER));
        assert_eq!(described.contains("PYROWAVE/90000"), !isolated);
        assert!(described.contains("AV1/90000") && described.contains("sprop-parameter-sets"));
        let _ = h.sessions.lock().unwrap().pending.remove(&launch_id);
    }
}

#[tokio::test]
async fn remote_input_accepts_stored_frames_without_a_live_encoder() {
    use butterpollo_session::session::Role;

    for (role, codec, extra, expected) in [
        (Role::InputOnly, 0, "", 200),
        (Role::InputOnly, 1, "", 200),
        (Role::InputOnly, 2, "", 200),
        (
            Role::InputOnly,
            1,
            "a=x-ss-video[0].chromaSamplingType:1\r\n",
            406,
        ),
        (
            Role::InputOnly,
            0,
            "a=x-nv-video[0].dynamicRangeMode:1\r\n",
            406,
        ),
        (Role::Stream, 0, "", 406),
        (Role::RemoteMonitor, 0, "", 406),
    ] {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let h = f.host.clone();
        h.codecs.store(0, std::sync::atomic::Ordering::Release);
        let launch = f.launch(f.client(0), role);
        let rtsp = Rtsp::new(&h, launch, "");
        let sdp = format!(
            "a=x-nv-video[0].clientViewportWd:1280\r\n\
             a=x-nv-video[0].clientViewportHt:720\r\n\
             a=x-nv-video[0].maxFPS:60\r\n\
             a=x-nv-vqos[0].bitStreamFormat:{codec}\r\n{extra}"
        );
        let reply = rtsp.announce(&sdp).await;
        assert!(
            reply.starts_with(&format!("RTSP/1.0 {expected} ")),
            "{role:?} {codec}: {reply}"
        );
        assert_eq!(
            rtsp.configs.lock().unwrap().len(),
            usize::from(expected == 200)
        );
    }
}

/// A device whose own settings turn HEVC off is offered the other codecs only, and asking for
/// HEVC anyway is refused with the setting named, not with a missing encoder.
#[tokio::test]
async fn a_codec_turned_off_for_the_device_is_neither_described_nor_accepted() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let h = f.host.clone();
    h.codecs
        .store(1 | 0x100 | 0x10000, std::sync::atomic::Ordering::Release);
    let mut client = f.client(0);
    client.extra.insert(
        "config_overrides".into(),
        serde_json::json!({"hevc_mode": 1}),
    );
    let uuid = client.uuid.clone();
    let launch = f.launch(client, butterpollo_session::session::Role::Stream);
    let launch_id = launch.id.clone();
    let warnings = launch.warnings.clone();
    let rtsp = Rtsp::new(&h, launch, "");
    let described = rtsp.describe().await;
    assert!(described.starts_with("RTSP/1.0 200 "), "{described}");
    assert!(!described.contains("sprop-parameter-sets"), "{described}");
    assert!(described.contains("AV1/90000"), "{described}");
    let refused = rtsp
        .announce(
            "a=x-nv-video[0].clientViewportWd:1920\r\n\
         a=x-nv-video[0].clientViewportHt:1080\r\n\
         a=x-nv-video[0].maxFPS:60\r\n\
         a=x-nv-vqos[0].bitStreamFormat:1\r\n",
        )
        .await;
    assert!(refused.starts_with("RTSP/1.0 406 "), "{refused}");
    assert!(rtsp.configs.lock().unwrap().is_empty());
    assert!(
        warnings
            .snapshot()
            .iter()
            .any(|warning| warning.code == "codec_unavailable"
                && warning
                    .message
                    .starts_with("HEVC is turned off for this device")),
        "{uuid}: {:?}",
        warnings.snapshot()
    );
    let _ = h.sessions.lock().unwrap().pending.remove(&launch_id);
}

#[test]
fn software_reference_repair_needs_the_linux_x264_probe() {
    let config = butterpollo_config::config::Config::default();
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    assert!(!offers_invalidation(0, "software", &config, &launch));
    assert_eq!(
        offers_invalidation(0x40000000, "software", &config, &launch),
        cfg!(target_os = "linux")
    );
}

#[tokio::test]
async fn main10_alone_does_not_advertise_legacy_hevc() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    f.host
        .codecs
        .store(0x201, std::sync::atomic::Ordering::Release);
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let described = Rtsp::new(&f.host, launch, "").describe().await;
    assert!(described.contains("a=x-rl-hevc-main10:1\r\n"));
    assert!(!described.contains("sprop-parameter-sets=AAAAAU"));
}

/// On a host that listens on one address, the devices of the built-in Tailscale all connect from
/// it. An unencrypted launch still belongs to one of them.
#[tokio::test]
async fn a_tailnet_launch_is_answered_only_for_its_own_device() {
    use rubylight_traverse::host::pairing_source;
    use std::net::Ipv4Addr;
    let f = butterpollo_stream::state::test_support::Fixture::new();
    let mut launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let device = Ipv4Addr::new(127, 78, 4, 5);
    launch.peer = device.into();
    let rtsp = Rtsp::new(&f.host, launch, "");
    let bind = Ipv4Addr::LOCALHOST;
    let listener = tokio::net::TcpListener::bind((bind, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(serve_listener(
        listener,
        rtsp.host.clone(),
        rtsp.media.clone(),
    ));
    let ask = async |from: Option<Ipv4Addr>| {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        let mut stream = if let Some(alias) = from {
            let port = pairing_source(bind.into(), alias.into(), 0);
            socket.bind((bind, port).into()).unwrap();
            let stream = socket.connect(address).await.unwrap();
            // Go sends the first byte once the host has taken the connection.
            let taken = tokio::task::spawn_blocking(move || {
                pairing_source(bind.into(), alias.into(), port)
            });
            assert_eq!(taken.await.unwrap(), 1);
            stream
        } else {
            socket.connect(address).await.unwrap()
        };
        let mut reply = Vec::new();
        // A refused connection may end before it takes the request.
        let _ = stream
            .write_all(b"OPTIONS rtsp://pc RTSP/1.0\r\nCSeq: 1\r\n\r\n")
            .await;
        let _ = stream.read_to_end(&mut reply).await;
        String::from_utf8_lossy(&reply).into_owned()
    };
    assert_eq!(ask(Some(Ipv4Addr::new(127, 78, 4, 6))).await, "");
    assert_eq!(ask(None).await, "");
    let answer = ask(Some(device)).await;
    assert!(answer.starts_with("RTSP/1.0 200 OK"), "{answer}");
    server.abort();
}

#[tokio::test]
async fn describe_preserves_custom_surround_and_requires_the_rate_opt_in_for_progress() {
    use butterpollo_media_policy::{audio::OpusLayout, extensions::LaunchSwitch};
    use rubylight_protocol::control::PROGRESS_OFFER;
    for (mode, choice, progress) in [
        ("on", LaunchSwitch::On, true),
        ("on", LaunchSwitch::Absent, false),
        ("off", LaunchSwitch::On, false),
        ("delay", LaunchSwitch::On, false),
    ] {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let mut launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
        let custom = "85301456723";
        launch.options.surround_params = Some(custom.into());
        launch.options.rate_change = choice;
        let server = Rtsp::new(&f.host, launch, &format!("bitrate_adaptation = {mode}\n"));
        let text = server.describe().await;
        assert!(text.starts_with("RTSP/1.0 200 "), "{text}");
        let wire = OpusLayout::gfe_wire_surround_params(custom);
        let prefix =
            format!("a=fmtp:97 surround-params={wire}\r\na=fmtp:97 surround-params={custom}\r\n");
        assert!(
            text[text.find("a=fmtp:97").unwrap()..].starts_with(&prefix),
            "{text}"
        );
        let shadow = butterpollo_stream::stream::congestion_mode(&f.host.config.read().unwrap()).1;
        assert_eq!(
            text.contains(PROGRESS_OFFER),
            progress && !shadow,
            "{mode} {choice:?}"
        );
    }
}

#[tokio::test]
async fn a_microphone_without_the_required_encryption_is_dropped_before_stream_start() {
    let f = butterpollo_stream::state::test_support::Fixture::new();
    f.host.codecs.store(1, std::sync::atomic::Ordering::Release);
    let launch = f.launch(f.client(0), butterpollo_session::session::Role::Stream);
    let id = launch.id.clone();
    let warnings = launch.warnings.clone();
    let server = Rtsp::new(
        &f.host,
        launch,
        "stream_mic = true\nlan_encryption_mode = 0\n",
    );
    let setup = server.ask("SETUP", "streamid=mic", None).await;
    assert!(setup.starts_with("RTSP/1.0 200 "), "{setup}");
    let announced = server.announce("a=x-nv-video[0].clientViewportWd:1920\r\na=x-nv-video[0].clientViewportHt:1080\r\na=x-nv-video[0].maxFPS:60\r\na=x-nv-vqos[0].bitStreamFormat:0\r\na=x-ss-general.encryptionEnabled:0\r\n").await;
    assert!(announced.starts_with("RTSP/1.0 200 "), "{announced}");
    let streams = server.configs.lock().unwrap();
    assert!(!streams[&id].mic && !streams[&id].mic_single_pkcs7);
    assert!(warnings.snapshot().iter().any(|w| w.code == "microphone"));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn videotoolbox_offers_repair_only_for_probed_low_latency_hevc() {
    use butterpollo_stream::launch::{LaunchRequest, steps::build_launch};
    for (flags, mode, hdr, offered) in [
        (0x40000101, "1280x720x0", false, true),
        (0x40000101, "1280x720x59.94", false, true),
        (0x40000101, "1280x720x59.940000", false, true),
        (0x40000101, "1280x720x60", false, true),
        (0x101, "1280x720x60", false, false),
        (0x40000201, "1280x720x60", false, false),
        (0x40000301, "1280x720x60", true, false),
        (0x40000101, "3840x2160x120", false, false),
        (0x40000101, "5120x2880x60", false, false),
    ] {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        *f.host.probed_encoder.lock().unwrap() = "videotoolbox";
        f.host
            .codecs
            .store(flags, std::sync::atomic::Ordering::Release);
        let launch = build_launch(
            std::net::Ipv4Addr::LOCALHOST.into(),
            &LaunchRequest {
                mode: Some(mode.into()),
                hdr: Some(hdr),
                ..Default::default()
            },
            f.client(0),
            f.host.apps.read().unwrap()[0].id(),
            butterpollo_session::session::Role::Stream,
            [0; 16],
            1,
        );
        let described = Rtsp::new(&f.host, launch, "").describe().await;
        assert!(described.starts_with("RTSP/1.0 200 "), "{described}");
        assert_eq!(
            described.contains("a=x-nv-video[0].refPicInvalidation:1\r\n"),
            offered,
            "{mode}, flags={flags:#x}, HDR={hdr}"
        );
    }
}
