//! Parity tests between the classic Moonlight path and Rubylight's native Play path.
//! Each test drives the same host state and verifies Nightjar's listener observes identical events.

mod common;

use anyhow::Result;
use butterpollo_gamestream::reconnect_harness::{Harness, until};
use butterpollo_native::{Listener, listen_play};
use butterpollo_session::state::access;
use butterpollo_stream::{paired_https, state::Session};
use butterpollo_web::native_api;
use common::{KEY, KEY_ID, LOADED, Recorder, device, paired, stream_asking};
use nightjar_core::{
    connect::stream::{Offer, launch as launch_stream},
    control::ControlEvent,
    http::{HostClient, LaunchRequest},
    sdp::{StreamConfig, VIDEO_FORMAT_H264},
    session::{HostInfo, Interrupt, Location, Session as Stream, SessionConfig, error},
};
use nightjar_policy::connection::Mode;
use rubylight_protocol::access::Notice;
use std::{net::UdpSocket, sync::Arc};
use tokio::sync::Mutex;

/// Native interop tests touch process-global singletons (`connect::stream::native`'s
/// pending launch slot, `SESSION_SWITCHING`, and `host_page`). Serialize the tests
/// when `cargo test` runs them in one process (`nextest` already isolates processes).
static SERIAL: Mutex<()> = Mutex::const_new(());

/// Bind a loopback native Play listener for `h`, paired with its real media pipeline and router.
fn bind_native_play(h: &Harness) -> Result<(Listener, HostClient)> {
    let socket = loop {
        let candidate = UdpSocket::bind("127.0.0.1:0")?;
        if candidate.local_addr()?.port() <= u16::MAX - 5 {
            break candidate;
        }
    };
    let port = socket.local_addr()?.port();
    let router = paired_https::router(h.h.clone(), native_api::router());
    let listener = listen_play(
        h.h.clone(),
        socket,
        router,
        h.media.clone().expect("media pipeline"),
    )?;
    h.h.record_native_play_bind(port);
    let client = device(h, u32::MAX, &[])?;
    let identity = Arc::new(client.identity().unwrap().clone());
    // Native Play dials `base - 5` on `peer.host`.
    let native_pc = HostClient::new("127.0.0.1", port + 5, identity)?
        .with_https_port(h.ports.https)
        .with_server_certificate_pem(&h.h.identity.certificate)?;
    Ok((listener, native_pc))
}

async fn start_native(
    h: &Harness,
    https_pc: &HostClient,
    native_pc: HostClient,
    asked: LaunchRequest,
    offer: Offer,
) -> Result<(Arc<Session>, Stream, Recorder)> {
    let info = https_pc.server_info(true)?;
    assert!(info.paired);
    let mut listing = https_pc.native_capabilities_with_files()?;
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_CONNECTION.into());
    let apps = https_pc.app_list(&info.capabilities)?;
    let desktop = h.h.apps.read().unwrap()[0].clone();
    let app = apps
        .iter()
        .find(|app| app.id as u32 == desktop.id())
        .expect("the desktop is in Nightjar's app list");
    let request = LaunchRequest {
        app_id: app.id,
        app_uuid: app.uuid.clone(),
        width: 640,
        height: 480,
        fps: 60,
        ri_key: KEY,
        ri_key_id: KEY_ID,
        ..asked
    };
    let caps = info.capabilities.clone();
    let launched = tokio::task::spawn_blocking(move || {
        launch_stream(
            &native_pc,
            &request,
            &caps,
            Some(&listing),
            Offer {
                mode: Mode::Native,
                formats: VIDEO_FORMAT_H264,
                server_formats: info.server_codec_mode_support,
                bitrate_kbps: 10_000,
                ..offer
            },
            || panic!("native parity test must never fall back to Moonlight"),
        )
    })
    .await??
    .expect("native launch ticket");

    let recorder = Recorder::default();
    let mut iv = [0; 16];
    iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
    let config = SessionConfig {
        stream: StreamConfig {
            width: 640,
            height: 480,
            fps: 60,
            packet_size: 1024,
            remote_input_aes_key: KEY,
            remote_input_aes_iv: iv,
            supported_video_formats: VIDEO_FORMAT_H264,
            ..Default::default()
        },
        location: Location::Auto,
        ..Default::default()
    };
    let host_info = HostInfo {
        address: "127.0.0.1".into(),
        app_version: info.game_stream().app_version.clone().expect("appversion"),
        rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
        server_codec_mode_support: info.server_codec_mode_support,
    };
    let rec = recorder.clone();
    let stream = tokio::task::spawn_blocking(move || {
        Stream::start(
            &host_info,
            config,
            Box::new(rec.clone()),
            Box::new(rec.clone()),
            Arc::new(rec),
            &Interrupt::default(),
        )
    })
    .await?
    .map_err(|e| anyhow::anyhow!("Native Play did not start: {e:?}"))?;
    let session =
        h.h.sessions
            .lock()
            .unwrap()
            .active
            .values()
            .next()
            .expect("active native session")
            .clone();
    until("native video at Nightjar's decoder", LOADED, || {
        recorder.frames() > 2
    })
    .await;
    Ok((session, stream, recorder))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn temporary_access_countdown_and_ended_match_moonlight_and_native() -> Result<()> {
    let _serial = SERIAL.lock().await;
    for native in [false, true] {
        let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
        let (listener, https_pc, native_pc) = if native {
            let (listener, native_pc) = bind_native_play(&h)?;
            let https_pc = HostClient::new(
                "127.0.0.1",
                h.ports.http,
                Arc::new(native_pc.identity().unwrap().clone()),
            )?
            .with_https_port(h.ports.https)
            .with_server_certificate_pem(&h.h.identity.certificate)?;
            (Some(listener), https_pc, Some(native_pc))
        } else {
            let https_pc = device(&h, u32::MAX, &[])?;
            (None, https_pc, None)
        };
        paired(&h, |client| {
            client.set_access_duration(Some(access::FOUR_HOURS))
        });

        let (session, stream, recorder) = if let Some(native_pc) = native_pc {
            start_native(
                &h,
                &https_pc,
                native_pc,
                LaunchRequest::default(),
                Offer::default(),
            )
            .await?
        } else {
            let (_, session, stream, recorder) =
                stream_asking(&h, &https_pc, LaunchRequest::default()).await?;
            (session, stream, recorder)
        };

        // Move deadline into the 5-minute warning window.
        let soon = access::now() + 180;
        session.set_access_end(Some(soon));
        until(
            if native { "native ending notice" } else { "classic ending notice" },
            LOADED,
            || {
                recorder.saw(|e| {
                    matches!(e, ControlEvent::AccessNotice(Notice::Ending(s)) if (1..=180).contains(s))
                })
            },
        )
        .await;

        // Expire temporary access: both paths must emit Notice::Ended and terminate GRACEFUL.
        paired(&h, |client| {
            client.extra.get_mut(access::WINDOW).unwrap()["start"] = 1.into();
        });
        butterpollo_stream::access::changed(&h.h);
        until(
            if native {
                "native ended notice"
            } else {
                "classic ended notice"
            },
            LOADED,
            || recorder.saw(|e| *e == ControlEvent::AccessNotice(Notice::Ended)),
        )
        .await;
        until("clean termination after access ended", LOADED, || {
            recorder.seen(|s| s.terminated) == Some(error::GRACEFUL)
        })
        .await;

        stream.stop();
        if let Some(listener) = listener {
            listener.shutdown().await;
        }
        h.finish().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_curtain_with_steam_download_progress_matches_moonlight_and_native() -> Result<()> {
    let _serial = SERIAL.lock().await;
    use rubylight_protocol::launch_curtain::{
        Download, DownloadState, LAUNCH_CURTAIN_STATE_MESSAGE_TYPE, Phase,
    };
    use std::sync::atomic::Ordering;

    for native in [false, true] {
        let h = Harness::configured_with(
            10_000,
            1,
            "launch_curtain=true\n",
            Some(native_api::router()),
        )
        .await?;
        h.fixture.hold_launch_curtain.store(true, Ordering::Release);
        let (listener, https_pc, native_pc) = if native {
            let (listener, native_pc) = bind_native_play(&h)?;
            let https_pc = HostClient::new(
                "127.0.0.1",
                h.ports.http,
                Arc::new(native_pc.identity().unwrap().clone()),
            )?
            .with_https_port(h.ports.https)
            .with_server_certificate_pem(&h.h.identity.certificate)?;
            (Some(listener), https_pc, Some(native_pc))
        } else {
            let https_pc = device(&h, u32::MAX, &[])?;
            (None, https_pc, None)
        };

        let ask = LaunchRequest {
            launch_curtain: true,
            ..Default::default()
        };
        let (session, stream, recorder) = if let Some(native_pc) = native_pc {
            start_native(&h, &https_pc, native_pc, ask, Offer::default()).await?
        } else {
            let (_, session, stream, recorder) = stream_asking(&h, &https_pc, ask).await?;
            (session, stream, recorder)
        };

        let offered = recorder
            .seen(|s| s.control_messages.clone())
            .expect("host_control_messages");
        assert!(
            offered.contains(&LAUNCH_CURTAIN_STATE_MESSAGE_TYPE),
            "missing 0x5548 (native={native}): {offered:?}"
        );

        let progress = Download {
            state: DownloadState::Paused,
            done: 420,
            total: 1000,
        };
        h.h.curtain.apply_download_for_test(progress);
        until(
            if native {
                "native Steam download progress"
            } else {
                "classic Steam download progress"
            },
            LOADED,
            || {
                recorder.saw(|e| {
                    matches!(
                        e,
                        ControlEvent::LaunchCurtain(s)
                            if !s.phase.lifts() && s.download == Some(progress)
                    )
                })
            },
        )
        .await;

        h.h.curtain.dismiss(&session.launch.client.uuid).unwrap();
        until(
            if native {
                "native curtain dismissed"
            } else {
                "classic curtain dismissed"
            },
            LOADED,
            || {
                recorder.saw(|e| {
                    matches!(
                        e,
                        ControlEvent::LaunchCurtain(s) if s.phase == Phase::Dismissed
                    )
                })
            },
        )
        .await;

        stream.stop();
        if let Some(listener) = listener {
            listener.shutdown().await;
        }
        h.finish().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_game_guests_changed_and_session_switch_match_moonlight_and_native() -> Result<()> {
    let _serial = SERIAL.lock().await;
    use nightjar_policy::recovery::SESSION_SWITCH;
    use rubylight_protocol::{
        guests_changed::GUESTS_CHANGED_MESSAGE_TYPE, running_game::RUNNING_GAME_MESSAGE_TYPE,
    };
    use std::sync::atomic::Ordering;

    struct SwitchGuard;
    impl Drop for SwitchGuard {
        fn drop(&mut self) {
            butterpollo_session::session::set_session_switching_for_test(false);
        }
    }

    for native in [false, true] {
        let _guard = SwitchGuard;
        butterpollo_session::session::set_session_switching_for_test(false);
        let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
        {
            let mut apps = h.h.apps.write().unwrap();
            apps[0]
                .extra
                .insert("launcher-source".into(), serde_json::json!("steam"));
            apps[0]
                .extra
                .insert("launcher-id".into(), serde_json::json!("620"));
        }
        let (listener, https_pc, native_pc) = if native {
            let (listener, native_pc) = bind_native_play(&h)?;
            let https_pc = HostClient::new(
                "127.0.0.1",
                h.ports.http,
                Arc::new(native_pc.identity().unwrap().clone()),
            )?
            .with_https_port(h.ports.https)
            .with_server_certificate_pem(&h.h.identity.certificate)?;
            (Some(listener), https_pc, Some(native_pc))
        } else {
            let https_pc = device(&h, u32::MAX, &[])?;
            (None, https_pc, None)
        };

        let ask = LaunchRequest {
            running_game: true,
            session_switch: true,
            ..Default::default()
        };
        let (session, stream, recorder) = if let Some(native_pc) = native_pc {
            start_native(&h, &https_pc, native_pc, ask, Offer::default()).await?
        } else {
            let (_, session, stream, recorder) = stream_asking(&h, &https_pc, ask).await?;
            (session, stream, recorder)
        };

        let offered = recorder
            .seen(|s| s.control_messages.clone())
            .expect("host_control_messages");
        assert!(
            offered.contains(&RUNNING_GAME_MESSAGE_TYPE),
            "missing 0x555D (native={native}): {offered:?}"
        );
        assert!(
            offered.contains(&GUESTS_CHANGED_MESSAGE_TYPE),
            "missing 0x555F (native={native}): {offered:?}"
        );

        // 1. Running game (0x555D) matches classic and native.
        until(
            if native {
                "native 0x555D running game"
            } else {
                "classic 0x555D running game"
            },
            LOADED,
            || recorder.saw(|e| *e == ControlEvent::RunningGame(Some(620))),
        )
        .await;

        // 2. Guests changed (0x555F) matches classic and native.
        h.h.config_version.fetch_add(1, Ordering::AcqRel);
        until(
            if native {
                "native 0x555F guests changed"
            } else {
                "classic 0x555F guests changed"
            },
            LOADED,
            || recorder.saw(|e| *e == ControlEvent::GuestsChanged),
        )
        .await;

        // 3. Windows session switch terminates with termination::SESSION_SWITCH (-111).
        session.note_input(
            &butterpollo_input_policy::input::Input::Relative { x: 1, y: 0 },
            std::time::Instant::now(),
        );
        butterpollo_session::session::set_session_switching_for_test(true);
        if let Some(listener) = listener {
            listener.shutdown().await;
        } else {
            session.stop();
        }
        until(
            if native {
                "native session switch termination"
            } else {
                "classic session switch termination"
            },
            LOADED,
            || recorder.seen(|s| s.terminated) == Some(SESSION_SWITCH),
        )
        .await;

        stream.stop();
        h.finish().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_folders_and_clips_routes_match_https_over_native_route_and_file() -> Result<()> {
    let _serial = SERIAL.lock().await;
    use axum::{
        extract::Request as HttpRequest,
        middleware::{Next, from_fn},
    };
    use nightjar_core::host_page;
    use rubylight_native_api::dvr::RecordAction;
    use std::sync::Mutex;

    struct PageGuard;
    impl Drop for PageGuard {
        fn drop(&mut self) {
            host_page::hide();
        }
    }

    let https_hits = Arc::new(Mutex::new(Vec::<String>::new()));
    let native_hits = Arc::new(Mutex::new(Vec::<String>::new()));
    let observe = |hits: Arc<Mutex<Vec<String>>>| {
        native_api::router().layer(from_fn(move |req: HttpRequest, next: Next| {
            let hits = hits.clone();
            async move {
                hits.lock()
                    .unwrap()
                    .push(format!("{} {}", req.method(), req.uri().path()));
                next.run(req).await
            }
        }))
    };

    let h = Harness::configured_with(10_000, 1, "", Some(observe(https_hits.clone()))).await?;
    let transfer_dir = h.directory.join("transfer");
    let shared_dir = h.directory.join("shared");
    let clips_dir = h.directory.join("clips");
    std::fs::create_dir_all(&transfer_dir)?;
    std::fs::create_dir_all(shared_dir.join("sub"))?;
    std::fs::create_dir_all(&clips_dir)?;
    std::fs::write(transfer_dir.join("hello.txt"), b"hello native file")?;
    std::fs::write(shared_dir.join("sub/note.txt"), b"shared note")?;
    {
        let mut cfg = h.h.config.write().unwrap();
        cfg.values.insert("file_transfer".into(), "true".into());
        cfg.values.insert(
            "file_transfer_dir".into(),
            transfer_dir.to_string_lossy().into_owned(),
        );
        cfg.values.insert(
            "dvr_directory".into(),
            clips_dir.to_string_lossy().into_owned(),
        );
        cfg.values.insert(
            "shared_folders".into(),
            serde_json::json!([{
                "id": "docs",
                "name": "Docs",
                "path": shared_dir.to_string_lossy(),
            }])
            .to_string(),
        );
    }
    let socket = loop {
        let candidate = UdpSocket::bind("127.0.0.1:0")?;
        if candidate.local_addr()?.port() <= u16::MAX - 5 {
            break candidate;
        }
    };
    let port = socket.local_addr()?.port();
    let native_router = paired_https::router(h.h.clone(), observe(native_hits.clone()));
    let listener = listen_play(
        h.h.clone(),
        socket,
        native_router,
        h.media.clone().expect("media pipeline"),
    )?;
    let client = device(&h, u32::MAX, &[])?;
    paired(&h, |client| {
        client.extra.insert("file_download".into(), true.into());
        client.extra.insert("host_control".into(), true.into());
        client.extra.insert(
            "shared_folders".into(),
            serde_json::json!({ "docs": "read" }),
        );
    });
    let identity = Arc::new(client.identity().unwrap().clone());
    let https_pc = HostClient::new("127.0.0.1", h.ports.http, identity.clone())?
        .with_https_port(h.ports.https)
        .with_server_certificate_pem(&h.h.identity.certificate)?;
    let native_pc = HostClient::new("127.0.0.1", port + 5, identity)?
        .with_https_port(h.ports.https)
        .with_server_certificate_pem(&h.h.identity.certificate)?;

    let info = https_pc.server_info(true)?;
    let mut listing = https_pc.native_capabilities_with_files()?;
    listing
        .capabilities
        .features
        .push(rubylight_native_api::feature::NATIVE_CONNECTION.into());

    // Classic HTTPS baseline.
    let https_files = https_pc.list_files()?;
    let https_folders = https_pc.shared_folders()?;
    let https_entries = https_pc.folder_entries("docs", "sub")?;
    let https_dvr = https_pc.dvr_status()?;
    let https_clips = https_pc.dvr_clips(50, None)?;
    let https_clip_err = format!("{:?}", https_pc.save_dvr_clip(Some(10)).unwrap_err());
    let https_rec_err = format!(
        "{:?}",
        https_pc.dvr_record(RecordAction::Start).unwrap_err()
    );
    let https_del_err = format!(
        "{:?}",
        https_pc.delete_dvr_clip("missing-clip").unwrap_err()
    );

    // Open native host page so ROUTE and FILE transport handle all paired calls.
    let _page_guard = PageGuard;
    host_page::visible(&native_pc, &info.capabilities, Some(&listing), Mode::Native);
    until("native host page connected", LOADED, || {
        host_page::road() == Some("Native")
    })
    .await;
    https_hits.lock().unwrap().clear();
    native_hits.lock().unwrap().clear();

    let native_pc = Arc::new(native_pc);
    let pc = native_pc.clone();
    let (
        native_files,
        native_folders,
        native_entries,
        native_dvr,
        native_clips,
        native_clip_err,
        native_rec_err,
        native_del_err,
    ) = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok((
            pc.list_files()?,
            pc.shared_folders()?,
            pc.folder_entries("docs", "sub")?,
            pc.dvr_status()?,
            pc.dvr_clips(50, None)?,
            format!("{:?}", pc.save_dvr_clip(Some(10)).unwrap_err()),
            format!("{:?}", pc.dvr_record(RecordAction::Start).unwrap_err()),
            format!("{:?}", pc.delete_dvr_clip("missing-clip").unwrap_err()),
        ))
    })
    .await??;

    assert_eq!(native_files.folder, https_files.folder);
    assert_eq!(native_files.max_file_bytes, https_files.max_file_bytes);
    assert_eq!(native_files.files, https_files.files);
    assert!(native_files.free_bytes > 0 && https_files.free_bytes > 0);
    assert_eq!(native_folders, https_folders);
    assert_eq!(native_entries, https_entries);
    assert_eq!(native_dvr, https_dvr);
    assert_eq!(native_clips, https_clips);
    assert_eq!(native_clip_err, https_clip_err);
    assert_eq!(native_rec_err, https_rec_err);
    assert_eq!(native_del_err, https_del_err);

    assert!(
        https_hits.lock().unwrap().is_empty(),
        "expected zero HTTPS fallbacks, saw {:?}",
        *https_hits.lock().unwrap()
    );
    let seen = native_hits.lock().unwrap().clone();
    for expected in [
        "GET /api/native/v1/files",
        "GET /api/native/v1/folders",
        "GET /api/native/v1/folders/docs/entries",
        "GET /api/native/v1/dvr",
        "GET /api/native/v1/dvr/clips",
        "POST /api/native/v1/dvr/clip",
        "POST /api/native/v1/dvr/record",
        "DELETE /api/native/v1/dvr/clips/missing-clip",
    ] {
        assert!(
            seen.iter().any(|hit| hit == expected),
            "missing native hit {expected:?} in {seen:?}"
        );
    }

    host_page::hide();
    listener.shutdown().await;
    h.finish().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reference_frame_invalidation_negotiation_matches_moonlight_and_native() -> Result<()> {
    let _serial = SERIAL.lock().await;
    use nightjar_core::sdp::CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC;

    for (client_rfi, offers_rfi, backend) in [
        (true, true, "nvenc"),
        (false, true, "nvenc"),
        (true, false, "software"),
    ] {
        let video_capabilities = if client_rfi {
            CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC
        } else {
            0
        };
        for native in [false, true] {
            let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
            *h.h.probed_encoder.lock().unwrap() = backend;
            let codec_flags = 0x101 | if offers_rfi { 0x4000_0000 } else { 0 };
            h.h.codecs
                .store(codec_flags, std::sync::atomic::Ordering::Release);

            let (listener, https_pc, native_pc) = if native {
                let (listener, native_pc) = bind_native_play(&h)?;
                let https_pc = HostClient::new(
                    "127.0.0.1",
                    h.ports.http,
                    Arc::new(native_pc.identity().unwrap().clone()),
                )?
                .with_https_port(h.ports.https)
                .with_server_certificate_pem(&h.h.identity.certificate)?;
                (Some(listener), https_pc, Some(native_pc))
            } else {
                let https_pc = device(&h, u32::MAX, &[])?;
                (None, https_pc, None)
            };

            let (session, stream, _recorder) = if let Some(native_pc) = native_pc {
                let info = https_pc.server_info(true)?;
                let mut listing = https_pc.native_capabilities_with_files()?;
                listing
                    .capabilities
                    .features
                    .push(rubylight_native_api::feature::NATIVE_CONNECTION.into());
                let apps = https_pc.app_list(&info.capabilities)?;
                let desktop = h.h.apps.read().unwrap()[0].clone();
                let app = apps
                    .iter()
                    .find(|app| app.id as u32 == desktop.id())
                    .unwrap();
                let request = LaunchRequest {
                    app_id: app.id,
                    app_uuid: app.uuid.clone(),
                    width: 640,
                    height: 480,
                    fps: 60,
                    ri_key: KEY,
                    ri_key_id: KEY_ID,
                    ..Default::default()
                };
                let caps = info.capabilities.clone();
                let launched = tokio::task::spawn_blocking(move || {
                    launch_stream(
                        &native_pc,
                        &request,
                        &caps,
                        Some(&listing),
                        Offer {
                            mode: Mode::Native,
                            formats: VIDEO_FORMAT_H264,
                            server_formats: info.server_codec_mode_support,
                            video_capabilities,
                            bitrate_kbps: 10_000,
                            ..Default::default()
                        },
                        || panic!("native parity test must never fall back to Moonlight"),
                    )
                })
                .await??
                .expect("native launch ticket");

                let recorder = Recorder::default();
                let mut iv = [0; 16];
                iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
                let config = SessionConfig {
                    stream: StreamConfig {
                        width: 640,
                        height: 480,
                        fps: 60,
                        packet_size: 1024,
                        remote_input_aes_key: KEY,
                        remote_input_aes_iv: iv,
                        supported_video_formats: VIDEO_FORMAT_H264,
                        video_capabilities,
                        ..Default::default()
                    },
                    location: Location::Auto,
                    ..Default::default()
                };
                let host_info = HostInfo {
                    address: "127.0.0.1".into(),
                    app_version: info.game_stream().app_version.clone().expect("appversion"),
                    rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
                    server_codec_mode_support: info.server_codec_mode_support,
                };
                let rec = recorder.clone();
                let stream = tokio::task::spawn_blocking(move || {
                    Stream::start(
                        &host_info,
                        config,
                        Box::new(rec.clone()),
                        Box::new(rec.clone()),
                        Arc::new(rec),
                        &Interrupt::default(),
                    )
                })
                .await?
                .map_err(|e| anyhow::anyhow!("Native Play did not start: {e:?}"))?;
                let session =
                    h.h.sessions
                        .lock()
                        .unwrap()
                        .active
                        .values()
                        .next()
                        .expect("active native session")
                        .clone();
                until("native HEVC video", LOADED, || recorder.frames() > 2).await;
                (session, stream, recorder)
            } else {
                let info = https_pc.server_info(true)?;
                let apps = https_pc.app_list(&info.capabilities)?;
                let desktop = h.h.apps.read().unwrap()[0].clone();
                let app = apps
                    .iter()
                    .find(|app| app.id as u32 == desktop.id())
                    .unwrap();
                let launched = https_pc
                    .launch(
                        &LaunchRequest {
                            app_id: app.id,
                            app_uuid: app.uuid.clone(),
                            width: 640,
                            height: 480,
                            fps: 60,
                            ri_key: KEY,
                            ri_key_id: KEY_ID,
                            ..Default::default()
                        },
                        &info,
                    )?
                    .expect("classic launch");
                let recorder = Recorder::default();
                let mut iv = [0; 16];
                iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
                let config = SessionConfig {
                    stream: StreamConfig {
                        width: 640,
                        height: 480,
                        fps: 60,
                        packet_size: 1024,
                        remote_input_aes_key: KEY,
                        remote_input_aes_iv: iv,
                        supported_video_formats: VIDEO_FORMAT_H264,
                        video_capabilities,
                        ..Default::default()
                    },
                    location: Location::Auto,
                    ..Default::default()
                };
                let host_info = HostInfo {
                    address: "127.0.0.1".into(),
                    app_version: info.game_stream().app_version.clone().expect("appversion"),
                    rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
                    server_codec_mode_support: info.server_codec_mode_support,
                };
                let rec = recorder.clone();
                let stream = tokio::task::spawn_blocking(move || {
                    Stream::start(
                        &host_info,
                        config,
                        Box::new(rec.clone()),
                        Box::new(rec.clone()),
                        Arc::new(rec),
                        &Interrupt::default(),
                    )
                })
                .await?
                .map_err(|e| anyhow::anyhow!("Classic stream did not start: {e:?}"))?;
                let session =
                    h.h.sessions
                        .lock()
                        .unwrap()
                        .active
                        .values()
                        .next()
                        .expect("active classic session")
                        .clone();
                until("classic HEVC video", LOADED, || recorder.frames() > 2).await;
                (session, stream, recorder)
            };

            // Classic RTSP keeps ANNOUNCE's client-offered `references` and gates
            // RFI on DESCRIBE's `refPicInvalidation:1`; native negotiates the
            // effective `invalidation` bit in LAUNCH so `references` is 1 whenever
            // either side declines RFI.
            let expected_references = if native {
                if client_rfi && offers_rfi { 0 } else { 1 }
            } else if client_rfi {
                0
            } else {
                1
            };
            assert_eq!(
                session.config.references, expected_references,
                "native={native} client_rfi={client_rfi} offers_rfi={offers_rfi} backend={backend}"
            );

            stream.stop();
            if let Some(listener) = listener {
                listener.shutdown().await;
            }
            h.finish().await?;
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_without_game_target_matches_moonlight_and_native() -> Result<()> {
    for native in [false, true] {
        let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
        let game = butterpollo_session::state::App {
            name: "ResumeGapGame".into(),
            ..butterpollo_session::state::App::desktop()
        };
        h.h.apps.write().unwrap().push(game.clone());
        let (listener, https_pc, native_pc) = if native {
            let (listener, native_pc) = bind_native_play(&h)?;
            let https_pc = HostClient::new(
                "127.0.0.1",
                h.ports.http,
                Arc::new(native_pc.identity().unwrap().clone()),
            )?
            .with_https_port(h.ports.https)
            .with_server_certificate_pem(&h.h.identity.certificate)?;
            (
                Some(listener),
                Arc::new(https_pc),
                Some(Arc::new(native_pc)),
            )
        } else {
            (None, Arc::new(device(&h, u32::MAX, &[])?), None)
        };
        let info = https_pc.server_info(true)?;
        // Strip GameQuitTarget so the client sees a running non-desktop game without a GameTarget.
        let targetless_caps = nightjar_policy::http::HostCapabilities::from_server_info_xml(
            &format!(
                "<root><PairStatus>1</PairStatus><NativeApiVersion>1</NativeApiVersion><currentgame>{}</currentgame><GameIsDesktop>0</GameIsDesktop></root>",
                game.id()
            ),
        )?;
        assert!(!targetless_caps.runs_desktop());
        assert!(targetless_caps.quit_target().is_none());

        let req = LaunchRequest {
            app_id: game.id() as i32,
            width: 640,
            height: 480,
            fps: 60,
            ri_key: KEY,
            ri_key_id: KEY_ID,
            ..Default::default()
        };

        // 1) Nothing running: both classic /resume and native LAUNCH{resume:true} refuse with NOTHING_TO_RESUME.
        *h.h.current_app.lock().unwrap() = None;
        if native {
            let listing = https_pc.native_capabilities_with_files()?;
            assert!(listing.has_feature(rubylight_native_api::feature::NATIVE_RESUME));
            // Older host (without NATIVE_RESUME) must keep the classic Moonlight path.
            let mut older = listing.clone();
            older
                .capabilities
                .features
                .retain(|f| f != rubylight_native_api::feature::NATIVE_RESUME);
            let mut fell_back = false;
            let _ = launch_stream(
                native_pc.as_ref().unwrap(),
                &req,
                &targetless_caps,
                Some(&older),
                Offer {
                    mode: Mode::Automatic,
                    resume: true,
                    formats: VIDEO_FORMAT_H264,
                    server_formats: info.server_codec_mode_support,
                    bitrate_kbps: 10_000,
                    ..Default::default()
                },
                || {
                    fell_back = true;
                    Ok(None)
                },
            )?;
            assert!(
                fell_back,
                "older host without NATIVE_RESUME must keep Moonlight"
            );

            let err = {
                let pc = native_pc.as_ref().unwrap().clone();
                let req = req.clone();
                let caps = targetless_caps.clone();
                let listing = listing.clone();
                tokio::task::spawn_blocking(move || {
                    launch_stream(
                        &pc,
                        &req,
                        &caps,
                        Some(&listing),
                        Offer {
                            mode: Mode::Native,
                            resume: true,
                            formats: VIDEO_FORMAT_H264,
                            server_formats: info.server_codec_mode_support,
                            bitrate_kbps: 10_000,
                            ..Default::default()
                        },
                        || panic!("native resume must not fall back"),
                    )
                })
                .await?
                .unwrap_err()
            };
            assert!(
                err.to_string()
                    .contains(butterpollo_stream::launch::NOTHING_TO_RESUME),
                "unexpected native idle refusal: {err}"
            );
        } else {
            let err = {
                let pc = https_pc.clone();
                let req = req.clone();
                let info = info.clone();
                tokio::task::spawn_blocking(move || pc.resume(&req, &info))
                    .await?
                    .unwrap_err()
            };
            assert!(
                err.to_string()
                    .contains(butterpollo_stream::launch::NOTHING_TO_RESUME),
                "unexpected classic idle refusal: {err}"
            );
        }

        // 2) Running game present: both classic /resume and native LAUNCH{resume:true} rejoin the same generation and stream video.
        let owner =
            h.h.paired
                .read()
                .unwrap()
                .clients
                .last()
                .expect("paired device")
                .uuid
                .clone();
        let mut running =
            butterpollo_stream::process::RunningApp::with_environment(&game, Default::default())?;
        running.owner = owner;
        let generation = running.generation.clone();
        *h.h.current_app.lock().unwrap() = Some(running);

        let launched = if native {
            let listing = https_pc.native_capabilities_with_files()?;
            let pc = native_pc.unwrap();
            let req = req.clone();
            let caps = targetless_caps.clone();
            tokio::task::spawn_blocking(move || {
                launch_stream(
                    &pc,
                    &req,
                    &caps,
                    Some(&listing),
                    Offer {
                        mode: Mode::Native,
                        resume: true,
                        formats: VIDEO_FORMAT_H264,
                        server_formats: info.server_codec_mode_support,
                        bitrate_kbps: 10_000,
                        ..Default::default()
                    },
                    || panic!("native resume must not fall back"),
                )
            })
            .await??
            .expect("native resume ticket")
        } else {
            let pc = https_pc.clone();
            let req = req.clone();
            let info = info.clone();
            tokio::task::spawn_blocking(move || pc.resume(&req, &info))
                .await??
                .expect("classic resume ticket")
        };

        let recorder = Recorder::default();
        let mut iv = [0; 16];
        iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
        let config = SessionConfig {
            stream: StreamConfig {
                width: 640,
                height: 480,
                fps: 60,
                packet_size: 1024,
                remote_input_aes_key: KEY,
                remote_input_aes_iv: iv,
                supported_video_formats: VIDEO_FORMAT_H264,
                ..Default::default()
            },
            location: Location::Auto,
            ..Default::default()
        };
        let host_info = HostInfo {
            address: "127.0.0.1".into(),
            app_version: info.game_stream().app_version.clone().expect("appversion"),
            rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
            server_codec_mode_support: info.server_codec_mode_support,
        };
        let rec = recorder.clone();
        let stream = tokio::task::spawn_blocking(move || {
            Stream::start(
                &host_info,
                config,
                Box::new(rec.clone()),
                Box::new(rec.clone()),
                Arc::new(rec),
                &Interrupt::default(),
            )
        })
        .await?
        .map_err(|e| anyhow::anyhow!("stream did not start (native={native}): {e:?}"))?;
        until("resumed video at Nightjar's decoder", LOADED, || {
            recorder.frames() > 2
        })
        .await;
        assert_eq!(
            h.h.current_app.lock().unwrap().as_ref().unwrap().generation,
            generation,
            "native={native} must keep the running game generation"
        );
        assert_eq!(
            launched.game_target.as_ref().map(|g| g.app_id),
            Some(game.id()),
            "native={native} must report the resumed game target"
        );

        stream.stop();
        if let Some(listener) = listener {
            listener.shutdown().await;
        }
        h.finish().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extended_display_modes_match_moonlight_and_native() -> Result<()> {
    use butterpollo_media_policy::display_policy::{Arrangement, HostDisplay as HostMode};
    use nightjar_core::http::HostDisplay as ClientMode;

    for (client_mode, expected_arrangement) in [
        (ClientMode::ExtendedPrimary, Arrangement::Primary),
        (
            ClientMode::ExtendedPrimaryIsolated,
            Arrangement::PrimaryIsolated,
        ),
        (ClientMode::ExtendedIsolated, Arrangement::Isolated),
    ] {
        for native in [false, true] {
            let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
            let (listener, https_pc, native_pc) = if native {
                let (listener, native_pc) = bind_native_play(&h)?;
                let https_pc = HostClient::new(
                    "127.0.0.1",
                    h.ports.http,
                    Arc::new(native_pc.identity().unwrap().clone()),
                )?
                .with_https_port(h.ports.https)
                .with_server_certificate_pem(&h.h.identity.certificate)?;
                (Some(listener), https_pc, Some(native_pc))
            } else {
                (None, device(&h, u32::MAX, &[])?, None)
            };
            let mut info = https_pc.server_info(true)?;
            let mut evidence = info
                .capabilities
                .evidence()
                .cloned()
                .expect("server evidence");
            evidence.virtual_display_capable = Some(true);
            evidence.virtual_display_driver_ready = Some(true);
            info.capabilities = nightjar_policy::http::HostCapabilities::from_evidence(evidence);
            assert!(
                info.capabilities
                    .has(nightjar_core::http::Feature::HostDisplayModes)
            );
            let apps = https_pc.app_list(&info.capabilities)?;
            let desktop = h.h.apps.read().unwrap()[0].clone();
            let app = apps
                .iter()
                .find(|app| app.id as u32 == desktop.id())
                .expect("desktop app");
            let req = LaunchRequest {
                app_id: app.id,
                app_uuid: app.uuid.clone(),
                width: 640,
                height: 480,
                fps: 60,
                host_display: client_mode,
                ri_key: KEY,
                ri_key_id: KEY_ID,
                ..Default::default()
            };

            let (session, stream, _recorder) = if native {
                let listing = https_pc.native_capabilities_with_files()?;
                assert!(
                    listing.has_feature(rubylight_native_api::feature::NATIVE_EXTENDED_DISPLAYS)
                );
                // Older host without NATIVE_EXTENDED_DISPLAYS keeps the classic Moonlight road.
                let mut older = listing.clone();
                older
                    .capabilities
                    .features
                    .retain(|f| f != rubylight_native_api::feature::NATIVE_EXTENDED_DISPLAYS);
                let mut fell_back = false;
                let _ = launch_stream(
                    native_pc.as_ref().unwrap(),
                    &req,
                    &info.capabilities,
                    Some(&older),
                    Offer {
                        mode: Mode::Automatic,
                        formats: VIDEO_FORMAT_H264,
                        server_formats: info.server_codec_mode_support,
                        bitrate_kbps: 10_000,
                        ..Default::default()
                    },
                    || {
                        fell_back = true;
                        Ok(None)
                    },
                )?;
                assert!(
                    fell_back,
                    "older host without NATIVE_EXTENDED_DISPLAYS must keep Moonlight"
                );

                start_native(
                    &h,
                    &https_pc,
                    native_pc.unwrap(),
                    LaunchRequest {
                        host_display: client_mode,
                        ..Default::default()
                    },
                    Offer::default(),
                )
                .await?
            } else {
                let launch_info = info.clone();
                let launched =
                    tokio::task::spawn_blocking(move || https_pc.launch(&req, &launch_info))
                        .await??
                        .expect("classic launch");
                let recorder = Recorder::default();
                let mut iv = [0; 16];
                iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
                let config = SessionConfig {
                    stream: StreamConfig {
                        width: 640,
                        height: 480,
                        fps: 60,
                        packet_size: 1024,
                        remote_input_aes_key: KEY,
                        remote_input_aes_iv: iv,
                        supported_video_formats: VIDEO_FORMAT_H264,
                        ..Default::default()
                    },
                    location: Location::Auto,
                    ..Default::default()
                };
                let host_info = HostInfo {
                    address: "127.0.0.1".into(),
                    app_version: info.game_stream().app_version.clone().expect("appversion"),
                    rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
                    server_codec_mode_support: info.server_codec_mode_support,
                };
                let rec = recorder.clone();
                let stream = tokio::task::spawn_blocking(move || {
                    Stream::start(
                        &host_info,
                        config,
                        Box::new(rec.clone()),
                        Box::new(rec.clone()),
                        Arc::new(rec),
                        &Interrupt::default(),
                    )
                })
                .await?
                .map_err(|e| anyhow::anyhow!("classic stream failed: {e:?}"))?;
                let session =
                    h.h.sessions
                        .lock()
                        .unwrap()
                        .active
                        .values()
                        .next()
                        .expect("active classic session")
                        .clone();
                until("classic video", LOADED, || recorder.frames() > 2).await;
                (session, stream, recorder)
            };

            assert_eq!(
                session.launch.options.display.host,
                Some(Ok(HostMode::Virtual(expected_arrangement))),
                "native={native} mode={client_mode:?}"
            );

            stream.stop();
            if let Some(listener) = listener {
                listener.shutdown().await;
            }
            h.finish().await?;
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn virtual_display_render_scale_and_dpi_match_moonlight_and_native() -> Result<()> {
    use butterpollo_media_policy::display_policy::DisplayScale;
    use nightjar_core::http::HostDisplay as ClientMode;

    for native in [false, true] {
        let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
        let (listener, https_pc, native_pc) = if native {
            let (listener, native_pc) = bind_native_play(&h)?;
            let https_pc = HostClient::new(
                "127.0.0.1",
                h.ports.http,
                Arc::new(native_pc.identity().unwrap().clone()),
            )?
            .with_https_port(h.ports.https)
            .with_server_certificate_pem(&h.h.identity.certificate)?;
            (Some(listener), https_pc, Some(native_pc))
        } else {
            (None, device(&h, u32::MAX, &[])?, None)
        };
        let mut info = https_pc.server_info(true)?;
        let mut evidence = info
            .capabilities
            .evidence()
            .cloned()
            .expect("server evidence");
        evidence.virtual_display_capable = Some(true);
        evidence.virtual_display_driver_ready = Some(true);
        info.capabilities = nightjar_policy::http::HostCapabilities::from_evidence(evidence);
        let apps = https_pc.app_list(&info.capabilities)?;
        let desktop = h.h.apps.read().unwrap()[0].clone();
        let app = apps
            .iter()
            .find(|app| app.id as u32 == desktop.id())
            .expect("desktop app");
        let req = LaunchRequest {
            app_id: app.id,
            app_uuid: app.uuid.clone(),
            width: 640,
            height: 480,
            fps: 60,
            host_display: ClientMode::Extended,
            virtual_display: true,
            virtual_display_scale: 150,
            virtual_display_dpi: 175,
            ri_key: KEY,
            ri_key_id: KEY_ID,
            ..Default::default()
        };

        let (session, stream, _recorder) = if native {
            let listing = https_pc.native_capabilities_with_files()?;
            assert!(listing.has_feature(rubylight_native_api::feature::NATIVE_RENDER_SCALE));
            // Older host without NATIVE_RENDER_SCALE must keep the classic Moonlight road.
            let mut older = listing.clone();
            older
                .capabilities
                .features
                .retain(|f| f != rubylight_native_api::feature::NATIVE_RENDER_SCALE);
            let mut fell_back = false;
            let _ = launch_stream(
                native_pc.as_ref().unwrap(),
                &req,
                &info.capabilities,
                Some(&older),
                Offer {
                    mode: Mode::Automatic,
                    formats: VIDEO_FORMAT_H264,
                    server_formats: info.server_codec_mode_support,
                    bitrate_kbps: 10_000,
                    ..Default::default()
                },
                || {
                    fell_back = true;
                    Ok(None)
                },
            )?;
            assert!(
                fell_back,
                "older host without NATIVE_RENDER_SCALE must keep Moonlight"
            );

            let caps = info.capabilities.clone();
            let pc = native_pc.unwrap();
            let launch_req = req.clone();
            let launched = tokio::task::spawn_blocking(move || {
                launch_stream(
                    &pc,
                    &launch_req,
                    &caps,
                    Some(&listing),
                    Offer {
                        mode: Mode::Native,
                        formats: VIDEO_FORMAT_H264,
                        server_formats: info.server_codec_mode_support,
                        bitrate_kbps: 10_000,
                        ..Default::default()
                    },
                    || panic!("native render-scale launch must not fall back"),
                )
            })
            .await??
            .expect("native render-scale ticket");
            let recorder = Recorder::default();
            let mut iv = [0; 16];
            iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
            let config = SessionConfig {
                stream: StreamConfig {
                    width: 640,
                    height: 480,
                    fps: 60,
                    packet_size: 1024,
                    remote_input_aes_key: KEY,
                    remote_input_aes_iv: iv,
                    supported_video_formats: VIDEO_FORMAT_H264,
                    ..Default::default()
                },
                location: Location::Auto,
                ..Default::default()
            };
            let host_info = HostInfo {
                address: "127.0.0.1".into(),
                app_version: info.game_stream().app_version.clone().expect("appversion"),
                rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
                server_codec_mode_support: info.server_codec_mode_support,
            };
            let rec = recorder.clone();
            let stream = tokio::task::spawn_blocking(move || {
                Stream::start(
                    &host_info,
                    config,
                    Box::new(rec.clone()),
                    Box::new(rec.clone()),
                    Arc::new(rec),
                    &Interrupt::default(),
                )
            })
            .await?
            .map_err(|e| anyhow::anyhow!("native stream failed: {e:?}"))?;
            let session =
                h.h.sessions
                    .lock()
                    .unwrap()
                    .active
                    .values()
                    .next()
                    .expect("active native session")
                    .clone();
            until("native video", LOADED, || recorder.frames() > 2).await;
            (session, stream, recorder)
        } else {
            let launch_info = info.clone();
            let launched = tokio::task::spawn_blocking(move || https_pc.launch(&req, &launch_info))
                .await??
                .expect("classic launch");
            let recorder = Recorder::default();
            let mut iv = [0; 16];
            iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
            let config = SessionConfig {
                stream: StreamConfig {
                    width: 640,
                    height: 480,
                    fps: 60,
                    packet_size: 1024,
                    remote_input_aes_key: KEY,
                    remote_input_aes_iv: iv,
                    supported_video_formats: VIDEO_FORMAT_H264,
                    ..Default::default()
                },
                location: Location::Auto,
                ..Default::default()
            };
            let host_info = HostInfo {
                address: "127.0.0.1".into(),
                app_version: info.game_stream().app_version.clone().expect("appversion"),
                rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
                server_codec_mode_support: info.server_codec_mode_support,
            };
            let rec = recorder.clone();
            let stream = tokio::task::spawn_blocking(move || {
                Stream::start(
                    &host_info,
                    config,
                    Box::new(rec.clone()),
                    Box::new(rec.clone()),
                    Arc::new(rec),
                    &Interrupt::default(),
                )
            })
            .await?
            .map_err(|e| anyhow::anyhow!("classic stream failed: {e:?}"))?;
            let session =
                h.h.sessions
                    .lock()
                    .unwrap()
                    .active
                    .values()
                    .next()
                    .expect("active classic session")
                    .clone();
            until("classic video", LOADED, || recorder.frames() > 2).await;
            (session, stream, recorder)
        };

        assert_eq!(
            session.launch.options.display.render_scale,
            Some(150),
            "native={native} must preserve render_scale"
        );
        assert_eq!(
            session.launch.options.display.scale,
            Some(DisplayScale::parse("175".into())),
            "native={native} must preserve DPI scale beside render_scale"
        );

        stream.stop();
        if let Some(listener) = listener {
            listener.shutdown().await;
        }
        h.finish().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speakers_only_streams_audio_without_video_decoder_over_moonlight_and_native() -> Result<()>
{
    use nightjar_core::{
        http::AppRole,
        session::{AudioRenderer, AudioSetup, DecodeStatus, Listener, VideoDecoder, VideoSetup},
        video::Frame,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[derive(Clone, Default)]
    struct SpeakersProbe {
        video_touched: Arc<AtomicBool>,
        audio_inited: Arc<AtomicBool>,
        audio_packets: Arc<AtomicUsize>,
    }
    impl VideoDecoder for SpeakersProbe {
        fn setup(&mut self, _: &VideoSetup) -> std::result::Result<(), i32> {
            self.video_touched.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn start(&mut self) {
            self.video_touched.store(true, Ordering::SeqCst);
        }
        fn submit(&mut self, _: &Frame) -> DecodeStatus {
            self.video_touched.store(true, Ordering::SeqCst);
            DecodeStatus::Ok
        }
    }
    impl AudioRenderer for SpeakersProbe {
        fn init(&mut self, _: &AudioSetup) -> std::result::Result<(), i32> {
            self.audio_inited.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn play(&mut self, data: Option<&[u8]>) {
            if data.is_some() {
                self.audio_packets.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    impl Listener for SpeakersProbe {}

    for native in [false, true] {
        let h = Harness::configured_with(10_000, 1, "", Some(native_api::router())).await?;
        {
            let mut cfg = h.h.config.write().unwrap();
            cfg.values.insert("stream_audio".into(), "true".into());
            cfg.values
                .insert("audio_capture_mode".into(), "system".into());
        }
        let (listener, https_pc, native_pc) = if native {
            let (listener, native_pc) = bind_native_play(&h)?;
            let https_pc = HostClient::new(
                "127.0.0.1",
                h.ports.http,
                Arc::new(native_pc.identity().unwrap().clone()),
            )?
            .with_https_port(h.ports.https)
            .with_server_certificate_pem(&h.h.identity.certificate)?;
            (Some(listener), https_pc, Some(native_pc))
        } else {
            (None, device(&h, u32::MAX, &[])?, None)
        };
        let mut info = https_pc.server_info(true)?;
        let listing = https_pc.native_capabilities_with_files()?;
        info.capabilities = info.capabilities.with_native(&listing);
        assert!(
            info.capabilities
                .has(nightjar_core::http::Feature::SpeakersOnly)
        );

        let req = LaunchRequest {
            app_id: 0,
            role: AppRole::InputOnly,
            speakers_only: true,
            ri_key: KEY,
            ri_key_id: KEY_ID,
            ..Default::default()
        };

        let launched = if native {
            assert!(listing.has_feature(rubylight_native_api::feature::NATIVE_SPEAKERS_ONLY));
            // Older host without NATIVE_SPEAKERS_ONLY must stay on Moonlight.
            let mut older = listing.clone();
            older
                .capabilities
                .features
                .retain(|f| f != rubylight_native_api::feature::NATIVE_SPEAKERS_ONLY);
            let mut fell_back = false;
            let _ = launch_stream(
                native_pc.as_ref().unwrap(),
                &req,
                &info.capabilities,
                Some(&older),
                Offer {
                    mode: Mode::Automatic,
                    ..Default::default()
                },
                || {
                    fell_back = true;
                    Ok(None)
                },
            )?;
            assert!(
                fell_back,
                "older host without NATIVE_SPEAKERS_ONLY must keep Moonlight"
            );

            let pc = native_pc.unwrap();
            let caps = info.capabilities.clone();
            let req = req.clone();
            tokio::task::spawn_blocking(move || {
                launch_stream(
                    &pc,
                    &req,
                    &caps,
                    Some(&listing),
                    Offer {
                        mode: Mode::Native,
                        ..Default::default()
                    },
                    || panic!("native speakers-only launch must not fall back"),
                )
            })
            .await??
            .expect("native speakers-only ticket")
        } else {
            let launch_info = info.clone();
            tokio::task::spawn_blocking(move || https_pc.launch(&req, &launch_info))
                .await??
                .expect("classic speakers-only ticket")
        };

        let probe = SpeakersProbe::default();
        let mut iv = [0; 16];
        iv[..4].copy_from_slice(&KEY_ID.to_be_bytes());
        let config = SessionConfig {
            stream: StreamConfig {
                width: 640,
                height: 480,
                fps: 60,
                packet_size: 1024,
                remote_input_aes_key: KEY,
                remote_input_aes_iv: iv,
                supported_video_formats: VIDEO_FORMAT_H264,
                ..Default::default()
            },
            input_only: true,
            speakers_only: true,
            location: Location::Auto,
            ..Default::default()
        };
        let host_info = HostInfo {
            address: "127.0.0.1".into(),
            app_version: info.game_stream().app_version.clone().expect("appversion"),
            rtsp_session_url: launched.ticket.rtsp_session_url().map(str::to_owned),
            server_codec_mode_support: info.server_codec_mode_support,
        };
        let p = probe.clone();
        let stream = tokio::task::spawn_blocking(move || {
            Stream::start(
                &host_info,
                config,
                Box::new(p.clone()),
                Box::new(p.clone()),
                Arc::new(p),
                &Interrupt::default(),
            )
        })
        .await?
        .map_err(|e| anyhow::anyhow!("speakers-only stream failed (native={native}): {e:?}"))?;

        until("speakers-only audio packets arrive", LOADED, || {
            probe.audio_packets.load(Ordering::SeqCst) > 2
        })
        .await;
        assert!(probe.audio_inited.load(Ordering::SeqCst));
        assert!(
            !probe.video_touched.load(Ordering::SeqCst),
            "native={native} speakers-only must not touch the video decoder"
        );
        let session =
            h.h.sessions
                .lock()
                .unwrap()
                .active
                .values()
                .next()
                .expect("active speakers-only session")
                .clone();
        assert!(session.launch.speakers_only());

        stream.stop();
        if let Some(listener) = listener {
            listener.shutdown().await;
        }
        h.finish().await?;
    }
    Ok(())
}
