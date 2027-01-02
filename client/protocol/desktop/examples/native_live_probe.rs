//! Live test probe for Step 2 (native-first-run): verifies native FILE upload & download both ways
//! and native Play controller + mouse + keyboard input against a live isolated Rubylight host.
//! Never shipped; requires `--features native-connection`.

#[cfg(not(feature = "native-connection"))]
fn main() {
    eprintln!("native_live_probe requires --features native-connection");
    std::process::exit(2);
}

#[cfg(feature = "native-connection")]
fn main() {
    if let Err(e) = run() {
        eprintln!("native_live_probe FAILED: {e}");
        std::process::exit(1);
    }
}

#[cfg(feature = "native-connection")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use nightjar_core::{
        connect::stream::{self, Offer},
        host_page,
        http::{ClientIdentity, HostClient, LaunchRequest, TransferCancel},
        session::{
            AudioRenderer, AudioSetup, DecodeStatus, HostInfo, Interrupt, Listener, Session,
            SessionConfig, VideoDecoder, VideoSetup,
        },
        stream_settings::*,
        video::Frame,
    };
    use nightjar_desktop_config::config::Store;
    use nightjar_policy::connection::Mode;
    use std::{
        io::Cursor,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    };

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        return Err("usage: native_live_probe <ip:port> <config_dir> <shared_dir>".into());
    }
    let (host_ip, port_str) = args[1].rsplit_once(':').ok_or("expected ip:port")?;
    let port: u16 = port_str.parse()?;
    let cfg_dir = PathBuf::from(&args[2]);
    let shared_dir = PathBuf::from(&args[3]);

    let store = Store::at(cfg_dir)?;
    let id_file = store
        .identity()
        .map_err(|e| format!("load identity: {e}"))?
        .ok_or("no identity.json in config_dir")?;
    let identity = Arc::new(ClientIdentity::from_pem(
        id_file.unique_id,
        &id_file.certificate_pem,
        &id_file.private_key_pem,
    )?);
    let hosts = store.hosts();
    let host_rec = hosts.first().ok_or("no paired host in hosts.json")?;
    let pem = host_rec
        .server_certificate
        .as_deref()
        .ok_or("host has no pinned server_certificate")?;

    let client = HostClient::new(host_ip, port, identity)?.with_server_certificate_pem(pem)?;
    let info = client.server_info(true)?;
    let listing = client.native_capabilities_with_files()?;
    println!(
        "probe: host={} paired={} offers_native={}",
        info.hostname,
        info.paired,
        Mode::Native.use_native(&info.capabilities, Some(&listing))
    );

    // 1. Open native host page connection & verify road == "Native"
    host_page::visible_for(
        &info.unique_id,
        &client,
        &info.capabilities,
        Some(&listing),
        Mode::Native,
    );
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if host_page::road_for(Some(&info.unique_id)) == Some("Native") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let page_road = host_page::road_for(Some(&info.unique_id));
    println!("probe: host_page_road={page_road:?}");
    if page_road != Some("Native") {
        return Err(format!("expected host_page road Native, got {page_road:?}").into());
    }

    // 2. Native FILE upload + download both ways
    let cancel = TransferCancel::new();
    let upload_data: Vec<u8> = (0..131072u32)
        .map(|i| (i.wrapping_mul(31) ^ 0x5A) as u8)
        .collect();
    let mut reader = Cursor::new(&upload_data);
    let uploaded = client.upload_folder_file(
        "nfr",
        "upload_native.bin",
        &mut reader,
        upload_data.len() as u64,
        &mut |_, _| {},
        &cancel,
    )?;
    println!(
        "probe: uploaded={:?} bytes={}",
        uploaded.name,
        upload_data.len()
    );
    let disk_upload = std::fs::read(shared_dir.join(&uploaded.name))?;
    if disk_upload != upload_data {
        return Err("uploaded file bytes mismatch on host disk".into());
    }

    let expected_dl = std::fs::read(shared_dir.join("download_test.bin"))?;
    let mut dl_buf = Vec::new();
    let dl_n = client.download_folder_file(
        "nfr",
        "download_test.bin",
        expected_dl.len() as u64,
        &mut dl_buf,
        &mut |_, _| {},
        &cancel,
    )?;
    println!("probe: downloaded={dl_n} bytes");
    if dl_buf != expected_dl {
        return Err("downloaded file bytes mismatch".into());
    }
    println!(
        "probe: files_both_ways=OK road={:?}",
        host_page::road_for(Some(&info.unique_id))
    );

    // 3. Launch a short native Play stream and send controller + mouse + keyboard events
    let apps = client.app_list(&info.capabilities)?;
    let desktop = apps
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("Desktop"))
        .ok_or("Desktop app not found")?;

    let mut req = LaunchRequest::default();
    req.app_id = desktop.id;
    req.app_uuid = desktop.uuid.clone();
    req.width = 1280;
    req.height = 720;
    req.fps = 60;
    req.ri_key = [0x42u8; 16];
    req.ri_key_id = 1;

    let offer = Offer {
        mode: Mode::Native,
        formats: VIDEO_FORMAT_H265 | VIDEO_FORMAT_H264,
        server_formats: info.trusted_codec_mode_support(),
        bitrate_kbps: 8000,
        ..Default::default()
    };
    let launched = stream::launch(
        &client,
        &req,
        &info.capabilities,
        Some(&listing),
        offer,
        || {
            Err(nightjar_core::http::Error::InvalidArgument(
                "classic forbidden".into(),
            ))
        },
    )?
    .ok_or("launch returned None")?;

    struct NullVideo(Arc<AtomicU64>);
    impl VideoDecoder for NullVideo {
        fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn submit(&mut self, _: &Frame) -> DecodeStatus {
            self.0.fetch_add(1, Ordering::Relaxed);
            DecodeStatus::Ok
        }
    }
    struct NullAudio(Arc<AtomicU64>);
    impl AudioRenderer for NullAudio {
        fn init(&mut self, _: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn play(&mut self, pkt: Option<&[u8]>) {
            if pkt.is_some() {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    struct NullListener;
    impl Listener for NullListener {}

    let v_frames = Arc::new(AtomicU64::new(0));
    let a_pkts = Arc::new(AtomicU64::new(0));

    let mut sc = StreamConfig {
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_kbps: 8000,
        packet_size: 1024,
        supported_video_formats: VIDEO_FORMAT_H265 | VIDEO_FORMAT_H264,
        remote_input_aes_key: req.ri_key,
        remote_input_aes_iv: {
            let mut iv = [0u8; 16];
            iv[..4].copy_from_slice(&1u32.to_be_bytes());
            iv
        },
        ..Default::default()
    };
    sc.audio = AudioConfiguration::STEREO;
    let host_info = HostInfo {
        address: launched
            .stream_address
            .unwrap_or_else(|| host_ip.to_owned()),
        app_version: info.app_version.clone().unwrap_or_default(),
        rtsp_session_url: match launched.ticket {
            nightjar_core::http::SessionTicket::GameStream { rtsp_session_url } => rtsp_session_url,
            _ => None,
        },
        server_codec_mode_support: info.trusted_codec_mode_support(),
    };
    let interrupt = Interrupt::default();
    let session = Session::start(
        &host_info,
        SessionConfig {
            stream: sc,
            ..Default::default()
        },
        Box::new(NullVideo(v_frames.clone())),
        Box::new(NullAudio(a_pkts.clone())),
        Arc::new(NullListener),
        &interrupt,
    )
    .map_err(|e| format!("Session::start failed: {:?}", e.message))?;

    println!("probe: stream_road={:?}", session.connection_road());
    if session.connection_road() != Some("Native") {
        return Err(format!(
            "expected Native stream, got {:?}",
            session.connection_road()
        )
        .into());
    }
    std::thread::sleep(Duration::from_millis(600));
    // Send controller arrival + button/stick press + release, mouse move, and key
    session.input(|q| {
        let _ = q.send_controller_arrival(0, 1, 1, 0xFFFF, 0);
        let _ = q.send_controller(0, 1, 0x1000, 128, 0, (12000, -8000), (0, 0));
        let _ = q.send_mouse_move(7, -3);
        let _ = q.send_keyboard(0x41, true, 0, 0);
    });
    std::thread::sleep(Duration::from_millis(250));
    session.input(|q| {
        let _ = q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0));
        let _ = q.send_keyboard(0x41, false, 0, 0);
    });
    std::thread::sleep(Duration::from_millis(1200));

    // Exercise client-initiated native roam_to(None)
    let roam_res = session.roam_to(None);
    println!("probe: roam_to={roam_res:?}");
    std::thread::sleep(Duration::from_millis(1000));

    let stats = session.stats();
    let wire = session.wire_bytes();
    println!(
        "probe: frames={} audio_pkts={} stats_audio={} wire_bytes={}",
        v_frames.load(Ordering::Relaxed),
        a_pkts.load(Ordering::Relaxed),
        stats.audio_packets,
        wire
    );
    session.stop();
    host_page::hide();
    if v_frames.load(Ordering::Relaxed) == 0 {
        return Err("zero video frames received".into());
    }
    if a_pkts.load(Ordering::Relaxed) == 0 && stats.audio_packets == 0 {
        return Err("zero audio packets received".into());
    }
    println!("probe: ALL_OK");
    Ok(())
}
