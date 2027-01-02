//! Real paired upstream datagrams into the shared single-speaker logic.
//! The existing recorder replaces the decoder and virtual microphone.
use super::*;
use butterpollo_session::state::{LAUNCH_APPS, VIEW_STREAMS};
use rubylight_native_api::stream::{Launch, Plan};

async fn send(only: bool) {
    let fixture = Fixture::new();
    let client = fixture.client(LAUNCH_APPS);
    let recorder = Arc::new(reconnect_harness::Fixture::default());
    fixture.host.set_reconnect_fixture(recorder.clone());
    let (app, listener) = desktop(&fixture);
    let id = &fixture.host.identity;
    let device = ClientIdentity::from_pem(client.uuid, &id.certificate, &id.private_pem).unwrap();
    let port = listener.endpoint.local_addr().unwrap().port();
    let pc = Client::<()>::new("127.0.0.1", port + 5, Arc::new(device))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(id.der.clone()));
    let mut launch = if only {
        fixture.host.current_app.lock().unwrap().take();
        Launch {
            plan: Plan::default(),
            ..Default::default()
        }
    } else {
        launch(app.id())
    };
    launch.plan.microphone = true;
    let play = tokio::task::spawn_blocking(move || Play::start(&pc, launch))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(play.microphone_only(), only);
    assert!(play.microphone_available());
    let shared = Arc::new(Shared::new(Arc::new(Output::default()), false, false));
    if only {
        let config = SessionConfig::default();
        assert!(play.start_microphone(config.stream, &shared).is_some());
        assert!(fixture.host.current_app.lock().unwrap().is_none());
        assert!(play.start_input(|_, _| None).unwrap().is_none());
        shared.started();
        let link = listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .player(&id.der)
            .unwrap();
        let old = play.answer().attachment;
        let before = link.peer();
        play.roaming(nightjar_engine::session::RoamingConfig {
            platform_hints: true,
            ..Default::default()
        });
        play.network_changed(nightjar_engine::session::NetworkHint { metered: true });
        assert!(play.roam_to(Some([127, 0, 0, 2].into())).is_err());
        assert_eq!(link.peer(), before);
        play.network_changed(Default::default());
        play.roam_to(Some([127, 0, 0, 2].into())).unwrap();
        until("microphone moved", WAIT, || {
            link.peer().ip() == std::net::IpAddr::from([127, 0, 0, 2])
        })
        .await;
        // A muted microphone still exchanges clocks. It must not move again
        // or fall back to a new attachment at the silence deadline.
        let moved = link.peer();
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        assert_eq!(link.peer(), moved);
        assert_eq!(play.answer().attachment, old);
    }
    let counters = listener
        .service
        .pipeline
        .as_ref()
        .unwrap()
        .mic
        .as_ref()
        .unwrap()
        .clone();
    let mut poll = counters.recorded_mic(&fixture.host);
    assert!(play.send_microphone(&[]).is_err());
    assert!(play.send_microphone(&[0xf8; 2000]).is_err());
    for (index, toc) in [0xf8, 0xf0, 0xf8].into_iter().enumerate() {
        play.send_microphone(&[toc, 0xff, 0xfe]).unwrap();
        until("microphone reached the host playout worker", WAIT, || {
            poll();
            counters.accepted.load(Ordering::Acquire) > index as u64
        })
        .await;
    }
    // Keep the session live so that each check alone rejects playout.
    let link = listener
        .service
        .hub
        .as_ref()
        .unwrap()
        .routes
        .read()
        .unwrap()
        .peers
        .values()
        .find_map(|l| l.upgrade())
        .unwrap();
    use butterpollo_stream::stream::native::Microphone;
    assert!(link.speaking(3, 1).is_some());
    recorder.screen_locked.store(true, Ordering::Release);
    assert!(link.speaking(3, 1).is_none());
    recorder.screen_locked.store(false, Ordering::Release);
    let active = link.current().unwrap();
    active.change_input_owner();
    assert!(link.speaking(3, 1).is_none());
    active.change_input_owner();
    assert!(link.speaking(3, 1).is_some());
    play.send_microphone(&[0xf0, 0xff, 0xfe]).unwrap();
    if only {
        fixture.host.paired.write().unwrap().clients[0].perm = VIEW_STREAMS;
    } else {
        fixture
            .host
            .config
            .write()
            .unwrap()
            .values
            .insert("stream_mic".into(), "false".into());
        fixture.host.config_version.fetch_add(1, Ordering::Release);
    }
    until("playout rechecks an authenticated packet", WAIT, || {
        poll();
        counters.refused.load(Ordering::Acquire) > 0
    })
    .await;
    assert_eq!(counters.accepted.load(Ordering::Acquire), 3);
    drop(play);
    until("microphone ended", WAIT, || {
        fixture.host.sessions.lock().unwrap().idle()
    })
    .await;
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_input_microphone_only_loses_launch_permission() {
    send(true).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_input_microphone_in_play_respects_live_config() {
    send(false).await
}
