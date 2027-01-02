//! One paired TLS connection and two client sockets, from the shared host
//! workers to Nightjar's renderer callbacks. No audio or display device.
mod files;
use super::{desktop, launch};
use butterpollo_stream::{
    state::test_support::Fixture,
    stream::{
        native::Sink,
        reconnect_harness::{self, WAIT, until},
    },
};
use nightjar_engine::{
    http::{Client, ClientIdentity},
    session::{
        AudioRenderer, AudioSetup, DecodeStatus, Listener, SessionConfig, Shared, VideoDecoder,
        VideoSetup, audio::AudioShared,
    },
    video::Frame,
};
use nightjar_native::play::Play;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Default, Clone)]
struct Output {
    clock: Option<std::time::Instant>,
    times: Arc<std::sync::Mutex<[Vec<u64>; 2]>>,
    callbacks: Arc<std::sync::Mutex<[Vec<std::time::Instant>; 2]>>,
    roam_events: Arc<std::sync::Mutex<Vec<nightjar_engine::session::roam_types::RoamEvent>>>,
    terminated: Arc<std::sync::OnceLock<i32>>,
    failed_move: Arc<std::sync::OnceLock<std::time::Instant>>,
    video: Arc<AtomicUsize>,
    audio: Arc<AtomicUsize>,
}
impl Output {
    fn record(&self, data: &[u8], track: usize) {
        self.callbacks.lock().unwrap()[track].push(std::time::Instant::now());
        if let Some(clock) = self.clock {
            let at = clock.elapsed().as_micros() as u64;
            let stamp = if let Some(at) = data.windows(4).rposition(|b| b == b"~ts!") {
                &data[at + 4..at + 20]
            } else {
                &data[data.len() - 16..]
            };
            let stamp = std::str::from_utf8(stamp).unwrap();
            let start = u64::from_str_radix(stamp, 16).unwrap();
            self.times.lock().unwrap()[track].push(at - start);
        }
    }
}
impl Listener for Output {
    fn control_event(&self, event: nightjar_engine::control::ControlEvent) {
        use nightjar_engine::{control::ControlEvent, session::roam_types::RoamEvent};
        if let ControlEvent::Roam(event) = event {
            if matches!(event, RoamEvent::Failed { .. }) {
                let _ = self.failed_move.set(std::time::Instant::now());
            }
            self.roam_events.lock().unwrap().push(event);
        }
    }
    fn connection_terminated(&self, error: i32) {
        let _ = self.terminated.set(error);
    }
}
impl VideoDecoder for Output {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        assert_eq!((setup.width, setup.height), (1280, 720));
        Ok(())
    }
    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        if !frame.data.as_slice().is_empty() {
            self.record(frame.data.as_slice(), 0);
            self.video.fetch_add(1, Ordering::Relaxed);
        }
        DecodeStatus::Ok
    }
}
impl AudioRenderer for Output {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        assert_eq!(setup.samples_per_frame, 240);
        Ok(())
    }
    fn play(&mut self, sound: Option<&[u8]>) {
        if sound.is_some_and(|s| !s.is_empty()) {
            self.record(sound.unwrap(), 1);
            self.audio.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_both_sockets_reach_nightjar_and_audio_survives_pause() {
    render(false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stream_losing_view_stops_both_sockets() {
    render(true).await
}

async fn render(revoke: bool) {
    let fixture = Fixture::new();
    let client = fixture.client(u32::MAX);
    fixture
        .host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    let (app, listener) = desktop(&fixture);
    let id = &fixture.host.identity;
    let device = ClientIdentity::from_pem(client.uuid, &id.certificate, &id.private_pem).unwrap();
    let port = listener.endpoint.local_addr().unwrap().port();
    let pc = Client::<()>::new("127.0.0.1", port + 5, Arc::new(device))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(id.der.clone()));
    let play = tokio::task::spawn_blocking(move || Play::start(&pc, launch(app.id())))
        .await
        .unwrap()
        .unwrap();
    let out = Output::default();
    let shared = Arc::new(Shared::new(Arc::new(out.clone()), false, false));
    let started = play
        .start_media(
            SessionConfig::default(),
            Box::new(out.clone()),
            Box::new(out.clone()),
            shared.clone(),
            Arc::new(AudioShared::default()),
        )
        .unwrap();
    shared.started();
    let video = || out.video.load(Ordering::Relaxed);
    let audio = || out.audio.load(Ordering::Relaxed);
    until("decoded picture and sound", WAIT, || {
        video() >= 3 && audio() >= 3
    })
    .await;
    if revoke {
        use rubylight_wire::native_budget::Class;
        use std::time::Duration;
        let hub = listener.service.hub.as_ref().unwrap();
        let link = hub
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(|p| p.upgrade())
            .unwrap();
        assert!(link.output.batches().iter().all(|n| *n > 0));
        fixture.host.paired.write().unwrap().clients[0].perm &=
            !butterpollo_stream::device_access::VIEW;
        let before = link.peer();
        let _ = started.playback.play.roam_to(Some([127, 0, 0, 2].into()));
        // Taking the send lock allows the one batch already underway to finish.
        let last = link.output.batches();
        for class in [
            Class::Sound,
            Class::Feedback,
            Class::Picture,
            Class::Parity,
            Class::Resend,
        ] {
            let mut datagram = [0; rubylight_native::wire::datagram::FIRST_DATAGRAM];
            assert!(link.output.send(class, 1, 1, &mut datagram).is_err());
        }
        until("revoked stream stopped", Duration::from_secs(3), || {
            !link.live() && fixture.host.sessions.lock().unwrap().idle()
        })
        .await;
        assert_eq!(link.output.batches(), last);
        assert_eq!(link.peer(), before);
        tokio::task::spawn_blocking(move || drop(started))
            .await
            .unwrap();
        listener.shutdown().await;
        return;
    }
    let play = &started.playback.play;
    play.pause(true);
    until("host parks the picture", WAIT, || {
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
                .and_then(|link| link.current())
                .is_some_and(|stream| stream.paused())
        })
    })
    .await;
    let played = audio();
    until("audio while paused", WAIT, || audio() >= played + 10).await;
    let shown = video();
    play.pause(false);
    until("decode from picture one of the new epoch", WAIT, || {
        video() >= shown + 3
    })
    .await;
    tokio::task::spawn_blocking(move || drop(started))
        .await
        .unwrap();
    until("client ended the session", WAIT, || {
        fixture.host.sessions.lock().unwrap().idle()
    })
    .await;
    listener.shutdown().await;
}

mod input;

mod voice;
