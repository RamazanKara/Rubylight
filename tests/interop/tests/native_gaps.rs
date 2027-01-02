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
