//! A paired launch through the shared admission, with only the capture,
//! encoder and audio devices replaced by the reconnect harness.
use super::socket;
use crate::{identity, listen_on};
use butterpollo_session::state::App;
use butterpollo_stream::{
    process::RunningApp,
    state::test_support::Fixture,
    stream::{
        Media,
        reconnect_harness::{self, WAIT, until},
    },
};
use rubylight_native::{
    Connection, Request, Stream, client_config, endpoint,
    quinn::Endpoint,
    wire::{
        VERSION,
        datagram::kind,
        hello::{ClientHello, CodecOffer, HostHello, role},
        picture::{chroma, codec},
        record::{Urgent, reason},
        stream::{self, method},
    },
};
use rubylight_native_api::stream::{
    Answer, Attachment, Launch, Picture, Plan, PlanRequest, Reason, Refusal, Sound,
};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

struct Peer {
    conn: Connection,
    urgent: Stream,
    _endpoint: Endpoint,
    #[cfg(target_os = "linux")]
    greeting: HostHello,
}
fn hello() -> ClientHello {
    let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
    ClientHello {
        version: VERSION,
        role: role::PLAY,
        ciphers,
        fastest,
        picture_tracks: 1,
        sound_tracks: 1,
        kinds: vec![
            kind::PICTURE,
            kind::PARITY,
            kind::SOUND,
            kind::CLOCK,
            kind::FEEDBACK,
        ],
        codecs: vec![CodecOffer {
            codec: codec::H264,
            width: 1920,
            height: 1080,
            rate: 124416,
            ..Default::default()
        }],
        ..Default::default()
    }
}

impl Peer {
    async fn new(f: &Fixture, address: SocketAddr) -> Self {
        Self::connect(f, address, hello()).await
    }
    async fn connect(f: &Fixture, address: SocketAddr, offers: ClientHello) -> Self {
        let mut endpoint = endpoint(socket(), None, Arc::new(())).unwrap();
        endpoint.set_default_client_config(
            client_config(
                identity(&f.host).unwrap(),
                Some(&f.host.identity.der),
                false,
            )
            .unwrap(),
        );
        Self::on(endpoint, address, offers).await
    }
    async fn on(endpoint: Endpoint, address: SocketAddr, offers: ClientHello) -> Self {
        let conn = Connection::new(
            endpoint
                .connect(address, "localhost")
                .unwrap()
                .await
                .unwrap(),
        )
        .unwrap();
        let mut urgent = conn.open(stream::URGENT).await.unwrap();
        let mut bytes = vec![];
        assert!(offers.encode_into(&mut bytes));
        urgent.write_record(&bytes).await.unwrap();
        let host = HostHello::decode(urgent.read_record(&mut bytes).await.unwrap()).unwrap();
        assert_ne!(host.cipher, 0);
        Self {
            conn,
            urgent,
            _endpoint: endpoint,
            #[cfg(target_os = "linux")]
            greeting: host,
        }
    }
    async fn call(
        &self,
        method: u16,
        operation: u64,
        body: impl serde::Serialize,
    ) -> rubylight_native::Answer {
        let request = Request {
            method,
            operation,
            json: serde_json::to_vec(&body).unwrap(),
            body: vec![],
        };
        tokio::time::timeout(WAIT, self.conn.request(&request, 0))
            .await
            .unwrap()
            .unwrap()
    }
    async fn change(&self, method: u16, operation: u64, body: impl serde::Serialize) -> Answer {
        let reply = self.call(method, operation, body).await;
        assert_eq!(
            reply.status,
            200,
            "{}",
            String::from_utf8_lossy(&reply.json)
        );
        serde_json::from_slice(&reply.json).unwrap()
    }
    async fn pause(&mut self, paused: bool) {
        let mut bytes = vec![];
        assert!(Urgent::TrackPause { track: 1, paused }.encode_into(&mut bytes));
        self.urgent.write_record(&bytes).await.unwrap();
    }
    async fn ready(&mut self, epoch: u16, sound: bool, changed: bool) {
        let mut bytes = vec![];
        let (mut picture, mut audio, mut resumed) = (false, !sound, !changed);
        while !(picture && audio && resumed) {
            let item = tokio::time::timeout(WAIT, self.urgent.read_record(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            match Urgent::decode(item).unwrap() {
                Urgent::TrackReady {
                    track: 1,
                    epoch: e,
                    picture: 1,
                    format: 0,
                } => {
                    assert_eq!(e, epoch);
                    picture = true;
                }
                Urgent::TrackReady {
                    track: 2,
                    picture: 0,
                    format: 1,
                    ..
                } => audio = true,
                Urgent::TrackChanged {
                    track: 1,
                    epoch: e,
                    reason: reason::RESUMED,
                    ..
                } => {
                    assert_eq!(e, epoch);
                    resumed = true;
                }
                event => panic!("unexpected event: {event:?}"),
            }
        }
    }
}

fn launch(app_id: u32) -> Launch {
    Launch {
        app_id,
        plan: Plan {
            pictures: vec![Picture {
                id: 5,
                width: 1280,
                height: 720,
                rate_millihz: 60000,
                bitrate_kbps: 8000,
                codec: codec::H264,
                bits: 8,
                chroma: chroma::YUV420,
                ..Default::default()
            }],
            sounds: vec![Sound {
                id: 9,
                codec: 1,
                channels: 2,
                packet_ms: 5,
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    }
}

#[cfg(target_os = "linux")]
mod driver;
mod render;
fn desktop(f: &Fixture) -> (App, crate::Listener) {
    desktop_with(f, axum::Router::new())
}

fn desktop_with(f: &Fixture, router: axum::Router) -> (App, crate::Listener) {
    let app = App::desktop();
    *f.host.apps.write().unwrap() = vec![app.clone()];
    *f.host.current_app.lock().unwrap() =
        Some(RunningApp::with_environment(&app, Default::default()).unwrap());
    // Nightjar addresses Play as the host's HTTP base port minus five.
    let service = loop {
        let socket = socket();
        if socket.local_addr().unwrap().port() <= u16::MAX - 5 {
            break socket;
        }
    };
    let listener = listen_on(
        f.host.clone(),
        service,
        Arc::new(()),
        router,
        false,
        Some(Media::loopback().unwrap()),
    )
    .unwrap();
    (app, listener)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_launch_plan_pause_return_and_takeover() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let harness = Arc::new(reconnect_harness::Fixture {
        record_inputs: AtomicBool::new(true),
        ..Default::default()
    });
    f.host.set_reconnect_fixture(harness.clone());
    let (app, listener) = desktop(&f);
    let address = listener.endpoint.local_addr().unwrap();
    let mut first = Peer::new(&f, address).await;
    let mut request = launch(app.id());
    request.plan.pictures[0].rate_millihz = 240000;
    let reply = first.call(method::LAUNCH, 1, &request).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&reply.json)
            .unwrap()
            .reason,
        Reason::DecoderLimit
    );
    assert!(f.host.sessions.lock().unwrap().idle());
    let mut request = launch(app.id());
    request.plan.microphone = true;
    let answer = first.change(method::LAUNCH, 2, &request).await;
    assert_eq!(answer.tracks.microphone.unwrap().epoch, 1);
    first.ready(1, true, false).await;
    assert_eq!(first.change(method::LAUNCH, 2, &request).await, answer);
    let refused = first.call(method::LAUNCH, 9, &request).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&refused.json)
            .unwrap()
            .reason,
        Reason::Conflict
    );
    let session = f
        .host
        .sessions
        .lock()
        .unwrap()
        .active
        .values()
        .next()
        .unwrap()
        .clone();
    assert_eq!(
        session.launch.transport,
        butterpollo_session::session::Transport::Native
    );
    let mut update = PlanRequest {
        attachment: answer.attachment,
        plan: answer.plan.clone(),
    };
    update.plan.pictures[0].bitrate_kbps = 4000;
    let new = first.change(method::PLAN, 3, &update).await;
    assert_eq!(new.plan.revision, 2);
    let rejected = first.call(method::PLAN, 4, &update).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&rejected.json)
            .unwrap()
            .holding
            .as_deref(),
        Some(&new)
    );
    let mut extra = PlanRequest {
        attachment: answer.attachment,
        plan: new.plan.clone(),
    };
    extra.plan.pictures.push(Picture {
        id: 6,
        ..extra.plan.pictures[0].clone()
    });
    let rejected = first.call(method::PLAN, 10, extra).await;
    let refused = serde_json::from_slice::<Refusal>(&rejected.json).unwrap();
    assert_eq!(refused.reason, Reason::DecoderLimit);
    assert_eq!(refused.holding.as_deref(), Some(&new));
    first.pause(true).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    first.pause(false).await;
    first.ready(2, false, true).await;
    // Lose this attachment while its picture track is still parked.
    first.pause(true).await;
    until("parked before disconnect", WAIT, || {
        use butterpollo_stream::stream::native::Sink;
        let routes = listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap();
        routes.peers.values().any(|weak| {
            weak.upgrade()
                .and_then(|l| l.current())
                .is_some_and(|s| s.paused())
        })
    })
    .await;
    let prepared = harness.apps_prepared.load(Ordering::Acquire);
    first.conn.close(stream::close::DONE);
    until("old connection closed", WAIT, || {
        listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .ids
            .is_empty()
    })
    .await;
    assert!(!session.stopping());
    let other = Peer::on(crate::tests::second_device(&f), address, hello()).await;
    let refused = other.call(method::RESUME, 12, answer.attachment).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&refused.json)
            .unwrap()
            .reason,
        Reason::Stale
    );
    other.conn.close(stream::close::DONE);
    let mut next = Peer::new(&f, address).await;
    let invalid = Attachment {
        id: 0,
        ..answer.attachment
    };
    let refused = next.call(method::RESUME, 5, invalid).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&refused.json)
            .unwrap()
            .reason,
        Reason::Stale
    );
    harness.session_disconnected.store(true, Ordering::Release);
    let disconnected = next.call(method::RESUME, 11, answer.attachment).await;
    assert_ne!(disconnected.status, 200);
    assert!(!session.stopping());
    harness.session_disconnected.store(false, Ordering::Release);
    let returned = next.change(method::RESUME, 6, answer.attachment).await;
    assert_eq!(returned.plan, new.plan);
    assert_eq!(returned.tracks.microphone.unwrap().epoch, 2);
    assert_ne!(returned.attachment.id, answer.attachment.id);
    next.ready(3, true, false).await;
    assert_eq!(harness.apps_prepared.load(Ordering::Acquire), prepared);
    assert_eq!(
        next.call(method::END, 7, answer.attachment).await.status,
        409
    );
    assert!(!session.stopping());
    let mut other = client;
    other.uuid = "next-device".into();
    f.host.continue_here(&other).unwrap();
    assert!(session.stopping());
    let refused = next.call(method::RESUME, 8, returned.attachment).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&refused.json)
            .unwrap()
            .reason,
        Reason::Moved
    );
    until("shared host teardown", WAIT, || {
        f.host.sessions.lock().unwrap().idle()
    })
    .await;
    next.conn.close(stream::close::DONE);
    listener.shutdown().await;
}

#[test]
fn native_stream_check_pcm_layout_and_opus_duration_before_launch() {
    use crate::launch::plan;
    use rubylight_protocol::audio_ext;
    let mut request = launch(1);
    let caps = hello();
    for channels in [2, 6, 8, 12] {
        let expected = audio_ext::pcm_packet_ms(channels).unwrap();
        request.plan.sounds[0] = Sound {
            channels,
            codec: audio_ext::CODEC_PCM,
            packet_ms: 5,
            ..Default::default()
        };
        let settings = plan::check(&caps, &request.plan).ok().unwrap();
        plan::apply(&mut request.plan, &settings);
        assert_eq!(request.plan.sounds[0].packet_ms, expected);
        assert!(plan::check(&caps, &request.plan).is_ok());
    }
    let sound = &mut request.plan.sounds[0];
    sound.pcm_bits = 24;
    sound.pcm_rate_hz = 96000;
    assert!(plan::check(&caps, &request.plan).is_ok());
    request.plan.sounds[0].pcm_rate_hz = 176400;
    assert!(plan::check(&caps, &request.plan).is_err());
    request.plan.sounds[0] = Sound {
        codec: audio_ext::CODEC_OPUS,
        channels: 2,
        packet_ms: 1,
        ..Default::default()
    };
    assert!(plan::check(&caps, &request.plan).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_speakers_return_rechecks_live_permissions_and_system_audio() {
    use butterpollo_session::state::{LAUNCH_APPS, VIEW_STREAMS};
    let f = Fixture::new();
    f.client(VIEW_STREAMS | LAUNCH_APPS);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    let (_, listener) = desktop(&f);
    let address = listener.endpoint.local_addr().unwrap();
    let first = Peer::new(&f, address).await;
    let mut request = launch(0);
    request.plan.pictures.clear();
    let configure = |key: &str, value: &str| {
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert(key.into(), value.into());
    };
    configure("stream_audio", "true");
    configure("audio_capture_mode", "system");
    let id = first.change(method::LAUNCH, 1, request).await.attachment;
    let next = Peer::new(&f, address).await;
    for (op, perm) in [(2, VIEW_STREAMS), (3, LAUNCH_APPS)] {
        f.host.paired.write().unwrap().clients[0].perm = perm;
        let refusal = next.call(method::RESUME, op, id).await;
        assert_eq!(
            serde_json::from_slice::<Refusal>(&refusal.json)
                .unwrap()
                .reason,
            Reason::Forbidden
        );
    }
    f.host.paired.write().unwrap().clients[0].perm = VIEW_STREAMS | LAUNCH_APPS;
    configure("stream_audio", "false");
    assert_ne!(next.call(method::RESUME, 4, id).await.status, 200);
    configure("stream_audio", "true");
    configure("audio_capture_mode", "game");
    assert_ne!(next.call(method::RESUME, 5, id).await.status, 200);
    configure("audio_capture_mode", "system");
    let returned = next.change(method::RESUME, 6, id).await;
    assert_eq!(returned.attachment.session, id.session);
    assert_eq!(
        next.call(method::END, 7, returned.attachment).await.status,
        200
    );
    until("speakers off", WAIT, || {
        f.host.sessions.lock().unwrap().idle()
    })
    .await;
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_only_microphone_starts_no_display_app_or_speakers() {
    let f = Fixture::new();
    f.client(butterpollo_session::state::LAUNCH_APPS);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("ping_timeout".into(), "1000".into());
    let listener = listen_on(
        f.host.clone(),
        socket(),
        Arc::new(()),
        axum::Router::new(),
        false,
        Some(Media::loopback().unwrap()),
    )
    .unwrap();
    let mut caps = hello();
    caps.role = role::MICROPHONE;
    caps.kinds.clear();
    caps.codecs.clear();
    caps.picture_tracks = 0;
    caps.sound_tracks = 0;
    let peer = Peer::connect(&f, listener.endpoint.local_addr().unwrap(), caps).await;
    let request = Launch {
        plan: Plan {
            microphone: true,
            ..Default::default()
        },
        ..Default::default()
    };
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("stream_mic".into(), "false".into());
    let refused = peer.call(method::LAUNCH, 3, &request).await;
    assert_eq!(
        serde_json::from_slice::<Refusal>(&refused.json)
            .unwrap()
            .reason,
        Reason::Forbidden
    );
    assert!(f.host.sessions.lock().unwrap().idle());
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("stream_mic".into(), "true".into());
    let answer = peer.change(method::LAUNCH, 1, &request).await;
    assert!(answer.tracks.microphone.is_some());
    assert!(answer.tracks.pictures.is_empty() && answer.tracks.sounds.is_empty());
    assert!(f.host.current_app.lock().unwrap().is_none());
    {
        let registry = f.host.sessions.lock().unwrap();
        let live = registry.active.values().next().unwrap();
        assert!(live.launch.mic_only() && !live.config.mic);
    }
    // The muted microphone has no media traffic. ACKs must keep it alive.
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert_eq!(
        peer.call(method::END, 2, answer.attachment).await.status,
        200
    );
    until("microphone off", WAIT, || {
        f.host.sessions.lock().unwrap().idle()
    })
    .await;
    peer.conn.close(stream::close::DONE);
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_silence_uses_one_ping_timeout_without_waiting_for_quic_close() {
    let f = Arc::new(Fixture::new());
    f.client(u32::MAX);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("ping_timeout".into(), "1000".into());
    let (app, listener) = desktop(&f);
    let address = listener.endpoint.local_addr().unwrap();
    // Stop driving the client runtime after startup. No END, close, ACK or
    // feedback can get through, and the listener's runtime keeps running.
    let device = f.clone();
    let (runtime, peer, attachment) = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let peer = runtime.block_on(async {
            let mut peer = Peer::new(&device, address).await;
            let answer = peer.change(method::LAUNCH, 1, launch(app.id())).await;
            peer.ready(1, true, false).await;
            (peer, answer.attachment)
        });
        (runtime, peer.0, peer.1)
    })
    .await
    .unwrap();
    assert!(!f.host.sessions.lock().unwrap().idle());
    until("one ping timeout", Duration::from_secs(3), || {
        f.host.sessions.lock().unwrap().idle()
    })
    .await;
    tokio::task::spawn_blocking(move || {
        let mut peer = peer;
        runtime.block_on(async {
            let mut bytes = vec![];
            let record = tokio::time::timeout(WAIT, peer.urgent.read_record(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(
                Urgent::decode(record),
                Some(Urgent::TrackEnded {
                    reason: reason::GONE,
                    ..
                })
            ));
        });
    })
    .await
    .unwrap();
    let mut next = Peer::new(&f, address).await;
    let resumed = next.change(method::RESUME, 2, attachment).await;
    next.ready(2, true, false).await;
    assert_eq!(
        next.call(method::END, 3, resumed.attachment).await.status,
        200
    );
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_returns_during_the_shared_lost_display_hold() {
    let f = Fixture::new();
    f.client(u32::MAX);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    let (app, listener) = desktop(&f);
    let address = listener.endpoint.local_addr().unwrap();
    let mut peer = Peer::new(&f, address).await;
    let mut answer = peer.change(method::LAUNCH, 1, launch(app.id())).await;
    peer.ready(1, true, false).await;
    let game = f
        .host
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .generation
        .clone();
    for seconds in [15, 30, 65, 71] {
        let old = answer.attachment;
        let session = f
            .host
            .sessions
            .lock()
            .unwrap()
            .active
            .values()
            .next()
            .unwrap()
            .clone();
        peer.conn.close(stream::close::DONE);
        until("line lost", WAIT, || {
            listener
                .service
                .sessions
                .age_disconnect(old.session, Duration::from_secs(seconds))
        })
        .await;
        listener.service.sessions.expire(false);
        until("workers released after ping timeout", WAIT, || {
            f.host.sessions.lock().unwrap().idle()
        })
        .await;
        assert_eq!(
            session.failure().as_deref(),
            Some(rubylight_protocol::control::DEVICE_LOST)
        );
        drop(session);
        peer = Peer::new(&f, address).await;
        if seconds == 71 {
            assert_eq!(peer.call(method::RESUME, seconds, old).await.status, 409);
            break;
        }
        answer = peer.change(method::RESUME, seconds, old).await;
        assert_eq!(answer.attachment.session, old.session);
        assert_ne!(answer.attachment.id, old.id);
        peer.ready(answer.tracks.pictures[0].track.epoch, true, false)
            .await;
        assert_eq!(
            f.host
                .current_app
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .generation,
            game
        );
    }
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_listener_shutdown_stops_even_a_parked_session() {
    let f = Fixture::new();
    f.client(u32::MAX);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    let (app, listener) = desktop(&f);
    let peer = Peer::new(&f, listener.endpoint.local_addr().unwrap()).await;
    peer.change(method::LAUNCH, 1, launch(app.id())).await;
    peer.conn.close(stream::close::DONE);
    until("parked", WAIT, || {
        listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .ids
            .is_empty()
    })
    .await;
    let s = f
        .host
        .sessions
        .lock()
        .unwrap()
        .active
        .values()
        .next()
        .unwrap()
        .clone();
    assert!(!s.stopping());
    let drain = listener.shutdown();
    assert!(s.stopping());
    until("parked session stopped", Duration::from_secs(3), || {
        f.host.sessions.lock().unwrap().idle()
    })
    .await;
    drain.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_failed_start_gives_back_the_claim_without_ending_unstarted_tracks() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture {
            ffmpeg_directory_unknown: AtomicBool::new(true),
            ..Default::default()
        }));
    let (app, listener) = desktop(&f);
    f.host.current_app.lock().unwrap().as_mut().unwrap().owner = "previous".into();
    let mut peer = Peer::new(&f, listener.endpoint.local_addr().unwrap()).await;
    f.host.continue_here(&client).unwrap();
    assert!(f.host.claimed_by(&client.uuid));
    let refused = peer.call(method::LAUNCH, 1, launch(app.id())).await;
    assert_ne!(refused.status, 200);
    assert!(!f.host.claim_live());
    assert_eq!(
        f.host.current_app.lock().unwrap().as_ref().unwrap().owner,
        "previous"
    );
    assert!(f.host.sessions.lock().unwrap().idle());

    // A refusal even later, between registration and session creation.
    let service = &listener.service;
    let hub = service.hub.as_ref().unwrap();
    let link = hub
        .routes
        .read()
        .unwrap()
        .peers
        .values()
        .find_map(|p| p.upgrade())
        .unwrap();
    let answer = Answer {
        plan: launch(app.id()).plan,
        ..Default::default()
    };
    let (active, _) = service
        .sessions
        .begin(service, [1; 32], &link, answer, &Default::default(), None)
        .unwrap();
    let media = service.pipeline.as_ref().unwrap();
    media.register_native("refused", active);
    media.remove_native("refused", true);
    let mut bytes = vec![];
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            peer.urgent.read_record(&mut bytes)
        )
        .await
        .is_err()
    );
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_resume_without_game_target_rejoins_running_game_and_refuses_when_idle() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    let game = App {
        name: "TargetlessResumeGame".into(),
        ..App::desktop()
    };
    *f.host.apps.write().unwrap() = vec![game.clone()];
    let listener = listen_on(
        f.host.clone(),
        socket(),
        Arc::new(()),
        axum::Router::new(),
        false,
        Some(Media::loopback().unwrap()),
    )
    .unwrap();
    let address = listener.endpoint.local_addr().unwrap();

    // Nothing running yet: resume without GameTarget refuses with NOTHING_TO_RESUME.
    let mut peer = Peer::new(&f, address).await;
    let mut resume_req = launch(game.id());
    resume_req.resume = true;
    resume_req.running = None;
    let refused = peer.call(method::LAUNCH, 1, resume_req.clone()).await;
    assert_ne!(refused.status, 200);
    let body: Refusal = serde_json::from_slice(&refused.json).unwrap();
    assert!(
        body.message
            .contains(butterpollo_stream::launch::NOTHING_TO_RESUME),
        "unexpected refusal: {body:?}"
    );

    // Start the game so it is running on the host, then resume without GameTarget.
    let mut running = RunningApp::with_environment(&game, Default::default()).unwrap();
    running.owner = client.uuid.clone();
    let generation = running.generation.clone();
    *f.host.current_app.lock().unwrap() = Some(running);

    let answer = peer.change(method::LAUNCH, 2, resume_req).await;
    peer.ready(answer.tracks.pictures[0].track.epoch, true, false)
        .await;
    assert_eq!(
        f.host
            .current_app
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .generation,
        generation,
        "target-less resume must keep the running game generation"
    );
    assert_eq!(answer.game.as_ref().map(|g| g.app_id), Some(game.id()));
    assert_eq!(
        peer.call(method::END, 3, answer.attachment).await.status,
        200
    );
    listener.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speakers_only_native_launch_streams_audio_without_picture() {
    let f = Fixture::new();
    f.client(u32::MAX);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    let (_, listener) = desktop(&f);
    let address = listener.endpoint.local_addr().unwrap();

    let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
    let speakers_hello = ClientHello {
        version: VERSION,
        role: role::SPEAKERS,
        ciphers,
        fastest,
        sound_tracks: 1,
        kinds: vec![kind::SOUND, kind::CLOCK, kind::FEEDBACK, kind::PATH],
        ..Default::default()
    };
    let mut peer = Peer::connect(&f, address, speakers_hello).await;
    let request = Launch {
        app_id: 0,
        plan: Plan {
            sounds: vec![Sound {
                id: 2,
                source: rubylight_native_api::stream::SoundSource::Mix,
                codec: rubylight_protocol::audio_ext::CODEC_OPUS,
                channels: 2,
                packet_ms: 5,
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let answer = peer.change(method::LAUNCH, 1, request).await;
    assert!(answer.plan.pictures.is_empty());
    assert!(answer.tracks.pictures.is_empty());
    assert!(!answer.plan.microphone);
    assert_eq!(answer.tracks.sounds.len(), 1);
    let sound_track = answer.tracks.sounds[0].track.id;

    let mut bytes = vec![];
    let item = tokio::time::timeout(WAIT, peer.urgent.read_record(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        Urgent::decode(item),
        Some(Urgent::TrackReady {
            track,
            epoch: 1,
            picture: 0,
            format: 1,
        }) if track == sound_track
    ));

    assert_eq!(
        peer.call(method::END, 2, answer.attachment).await.status,
        200
    );
    listener.shutdown().await;
}
