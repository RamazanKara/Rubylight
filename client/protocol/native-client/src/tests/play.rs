//! Exercise the real two-socket path, request and urgent stream. All sockets are loopback.
mod stop;
use super::*;
use crate::play::{Failure, Play};
use nightjar_engine::session::error::NativeFailure;
use rubylight_native::{
    Packets,
    wire::{
        datagram::{self as dg, Part, PartHead, Side, Step, kind},
        picture::{chroma, codec},
        sort::Packet,
    },
};
use rubylight_native_api::stream::{
    self as api, Attachment, Launch, Picture, PictureTrack, Plan, Sound, SoundTrack, Track, Tracks,
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    native_media::{self, Handshake, Zeroizing},
};
use tokio::sync::mpsc;

#[derive(Debug)]
struct Hook(mpsc::Sender<(SocketAddr, Vec<u8>)>);
impl Packets for Hook {
    fn receive(&self, from: SocketAddr, packet: Packet, bytes: &mut [u8]) {
        if packet == Packet::Ours {
            let _ = self.0.try_send((from, bytes.to_vec()));
        }
    }
}

fn launch() -> Launch {
    Launch {
        app_id: 1,
        plan: Plan {
            pictures: vec![Picture {
                id: 1,
                width: 1280,
                height: 720,
                bits: 8,
                codec: codec::H264,
                chroma: chroma::YUV420,
                rate_millihz: 60_000,
                bitrate_kbps: 10_000,
                ..Default::default()
            }],
            sounds: vec![Sound {
                id: 2,
                channels: 2,
                codec: 1,
                packet_ms: 5,
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    }
}

fn answer(id: u32) -> api::Answer {
    let mut plan = launch().plan;
    plan.revision = 1;
    api::Answer {
        plan,
        attachment: Attachment {
            run: [1; 16],
            session: 3,
            id,
            owner_revision: 5,
        },
        tracks: Tracks {
            pictures: vec![PictureTrack {
                entry: 1,
                track: Track { id: 4, epoch: 1 },
                ..Default::default()
            }],
            sounds: vec![SoundTrack {
                entry: 2,
                track: Track { id: 5, epoch: 1 },
                format: 1,
            }],
            microphone: None,
        },
        ..Default::default()
    }
}

async fn admit(
    server: &Endpoint,
    socket: &UdpSocket,
    incoming: &mut mpsc::Receiver<(SocketAddr, Vec<u8>)>,
) -> (Connection, Stream) {
    let (conn, urgent, ..) = paths(server, socket, incoming).await;
    (conn, urgent)
}

async fn paths(
    server: &Endpoint,
    socket: &UdpSocket,
    incoming: &mut mpsc::Receiver<(SocketAddr, Vec<u8>)>,
) -> (
    Connection,
    Stream,
    native_media::Sealer,
    native_media::Opener,
    SocketAddr,
) {
    let mut address = None;
    let (conn, urgent) = hello(server).await;
    let suite = if rubylight_wire::aead_media::current_target_prefers_chacha20() {
        MediaSuite::ChaCha20Poly1305
    } else {
        MediaSuite::Aes128Gcm
    };
    let context = Handshake {
        alpn: wire::ALPN,
        client_leaf: &conn.peer_certificate().unwrap(),
        host_leaf: fixture_host().certificate_der(),
        resumed: false,
        admitted: true,
        suite,
        nonce: &[0; 16],
    }
    .exporter_context()
    .unwrap();
    let mut secret = Zeroizing::new([0; 32]);
    conn.export_media(&context, &mut secret).unwrap();
    let (seal, mut receive) =
        native_media::connection(secret, suite, StreamRole::Host, conn.remote_address());
    for (step, reply) in [(Step::Probe, Step::Challenge), (Step::Confirm, Step::Moved)] {
        let (addr, mut bytes) = incoming.recv().await.unwrap();
        assert_ne!(addr, conn.remote_address());
        address = Some(addr);
        let opened = receive.open(&mut bytes).unwrap();
        let (_, Part::Path(path)) = Part::decode(opened.part, Side::Client).unwrap() else {
            panic!()
        };
        assert_eq!(path.step, step);
        if step == Step::Confirm {
            assert_eq!(path.token, [42; 16]);
        }
        let mut bytes = vec![0; dg::HEADER_BYTES];
        bytes.extend_from_slice(
            &PartHead {
                kind: kind::PATH,
                ..Default::default()
            }
            .encode(),
        );
        bytes.extend_from_slice(
            &dg::Path {
                step: reply,
                token: [42; 16],
                ..path
            }
            .encode(),
        );
        bytes.resize(bytes.len() + dg::TAG_BYTES, 0);
        let id = seal.candidate(addr).unwrap();
        seal.claim_for(&id, 1).unwrap().seal(&mut bytes).unwrap();
        socket.send_to(&bytes, addr).unwrap();
    }
    (conn, urgent, seal, receive, address.unwrap())
}

#[tokio::test]
async fn play_returns_only_to_its_attachment_and_stops_on_takeover() {
    timeout(Duration::from_secs(8), async {
        let (tx, mut incoming) = mpsc::channel(8);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
        let (conn, mut urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        assert_eq!(q.method, method::LAUNCH);
        assert_ne!(q.operation, 0);
        let wanted = serde_json::from_slice::<Launch>(&q.json).unwrap();
        assert!(wanted.options.receive_kib.iter().all(|n| *n > 0));
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = player.await.unwrap().unwrap();
        play.pause(true);
        assert_eq!(
            Urgent::decode(urgent.read_record(&mut vec![]).await.unwrap()),
            Some(Urgent::TrackPause {
                track: 4,
                paused: true
            })
        );
        conn.close(close::AGAIN);
        let (conn, _urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, returning) = request(&conn).await;
        assert_eq!(returning.method, method::RESUME);
        assert_ne!(returning.operation, q.operation);
        assert_eq!(
            serde_json::from_slice::<Attachment>(&returning.json).unwrap(),
            answer(1).attachment
        );
        s.answer(
            returning.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(2)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        until(|| play.answer().attachment.id == 2).await;
        conn.close(close::AGAIN);
        let (conn, _urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, returning) = request(&conn).await;
        assert_eq!(returning.method, method::RESUME);
        assert_eq!(
            serde_json::from_slice::<Attachment>(&returning.json).unwrap(),
            answer(2).attachment
        );
        let (started, mut terminated) = start_for_termination(play);
        let refusal = api::Refusal {
            reason: api::Reason::Moved,
            message: "moved".into(),
            holding: None,
        };
        s.answer(
            returning.method,
            &Answer {
                status: 409,
                json: serde_json::to_vec(&refusal).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        assert_eq!(
            terminated.recv().await,
            Some(nightjar_engine::session::error::GRACEFUL)
        );
        assert!(started.playback.play.ended());
        assert!(
            timeout(Duration::from_millis(100), server.accept())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn play_unpaired_hello_cannot_dispatch_or_fallback() {
    let (server, pc) = pair();
    let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
    let (_conn, _urgent) = hello_for(&server, [0; 16]).await;
    assert!(matches!(
        player.await.unwrap(),
        Err(Failure::Connection(NativeFailure::Denied))
    ));
}

fn start_for_termination(play: Play) -> (crate::play::Started, mpsc::Receiver<i32>) {
    struct Termination(mpsc::Sender<i32>);
    impl Listener for Termination {
        fn connection_terminated(&self, code: i32) {
            self.0.try_send(code).unwrap();
        }
    }
    let (tx, terminated) = mpsc::channel(1);
    let session = Arc::new(Shared::new(Arc::new(Termination(tx)), false, false));
    let (output, _rx) = mpsc::channel(1);
    let started = play
        .start_media(
            SessionConfig::default(),
            Box::new(Output(output.clone())),
            Box::new(Output(output)),
            session.clone(),
            Arc::new(AudioShared::default()),
        )
        .unwrap();
    session.started();
    (started, terminated)
}

struct Output(mpsc::Sender<Vec<u8>>);
use nightjar_engine::{
    session::{
        AudioRenderer, AudioSetup, DecodeStatus, Listener, SessionConfig, Shared, VideoDecoder,
        VideoSetup, audio::AudioShared,
    },
    stream_settings::CAPABILITY_DIRECT_SUBMIT,
    video::Frame,
};
impl Listener for Output {
    fn control_event(&self, event: nightjar_engine::control::ControlEvent) {
        if let nightjar_engine::control::ControlEvent::CaptureClock { reply, .. } = event {
            self.0
                .try_send(reply.client_us.to_le_bytes().to_vec())
                .unwrap();
        }
    }
}
impl VideoDecoder for Output {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        assert_eq!((setup.width, setup.height), (1280, 720));
        Ok(())
    }
    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        assert_eq!(frame.capture_start_host_us, 15);
        self.0.try_send(frame.data.as_slice().to_vec()).unwrap();
        DecodeStatus::Ok
    }
}
impl AudioRenderer for Output {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        assert_eq!(setup.samples_per_frame, 240);
        Ok(())
    }
    fn play(&mut self, sound: Option<&[u8]>) {
        self.0.try_send(sound.unwrap().to_vec()).unwrap();
    }
}

fn send_samples(
    socket: &UdpSocket,
    seal: &native_media::Sealer,
    pictures: SocketAddr,
    sound: SocketAddr,
) {
    use wire::picture::{Description, KEYFRAME, PictureHead, PictureKind, Shard};
    let mut data = vec![0; dg::HEADER_BYTES];
    data.extend_from_slice(
        &PartHead {
            track: 4,
            epoch: 1,
            kind: kind::PICTURE,
            flags: KEYFRAME,
        }
        .encode(),
    );
    data.extend_from_slice(
        &Shard {
            picture: 1,
            data: 1,
            blocks: 1,
            ..Default::default()
        }
        .encode(),
    );
    let (head, len) = PictureHead {
        captured_us: 15,
        kind: PictureKind::Keyframe,
        description: Some(Description {
            codec: codec::H264,
            bits: 8,
            chroma: chroma::YUV420,
            width: 1280,
            height: 720,
            ..Default::default()
        }),
        ..Default::default()
    }
    .encode()
    .unwrap();
    data.extend_from_slice(&head[..len]);
    data.extend_from_slice(&[42; 256]);
    data.resize(data.len() + dg::TAG_BYTES, 0);
    let dest = seal.candidate(pictures).unwrap();
    seal.claim_for(&dest, 1).unwrap().seal(&mut data).unwrap();
    socket.send_to(&data, pictures).unwrap();
    send_sound(socket, seal, sound, 0);
}

fn send_sound(socket: &UdpSocket, seal: &native_media::Sealer, sound: SocketAddr, position: u32) {
    let mut data = vec![0; dg::HEADER_BYTES];
    data.extend_from_slice(
        &PartHead {
            track: 5,
            epoch: 1,
            kind: kind::SOUND,
            flags: 0,
        }
        .encode(),
    );
    assert!(
        dg::Sound {
            position,
            captured_us: Some(17),
            format: 1,
            piece: 0,
            pieces: 1,
            packet: &[23; 80],
            copies: [None; dg::MAX_SOUND_COPIES]
        }
        .encode_into(kind::SOUND, &mut data)
    );
    data.resize(data.len() + dg::TAG_BYTES, 0);
    seal.seal(&mut data).unwrap();
    socket.send_to(&data, sound).unwrap();
}

#[tokio::test]
async fn silent_receivers_release_the_next_connection() {
    use nightjar_engine::session::error;
    struct Lost(mpsc::Sender<Instant>);
    impl Listener for Lost {
        fn connection_terminated(&self, code: i32) {
            assert_eq!(code, error::DISCONNECTED);
            self.0.try_send(Instant::now()).unwrap();
        }
    }

    timeout(Duration::from_secs(12), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
        let (conn, _urgent, seal, _, pictures) = paths(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = player.await.unwrap().unwrap();
        let (tx, mut lost) = mpsc::channel(1);
        let session = Arc::new(Shared::new(Arc::new(Lost(tx)), false, false));
        let (tx, mut rx) = mpsc::channel(2);
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(tx.clone())),
                Box::new(Output(tx)),
                session.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        session.started();
        let (next_server, next_pc) = pair();
        let next_launch = launch();
        send_samples(&socket, &seal, pictures, conn.remote_address());
        rx.recv().await.unwrap();
        rx.recv().await.unwrap();
        // Stop at the start of silence, with both readers in their polls.
        session.terminate(error::DISCONNECTED);
        let at = lost.recv().await.unwrap();
        drop(started);
        // Time to the next start, excluding its own handshake. Stop the
        // second attempt at hello, before dispatching another launch.
        let next =
            tokio::task::spawn_blocking(move || (at.elapsed(), Play::start(&next_pc, next_launch)));
        let (_conn, _urgent) = hello_for(&next_server, [0; 16]).await;
        let (elapsed, attempt) = next.await.unwrap();
        assert!(matches!(
            attempt,
            Err(Failure::Connection(NativeFailure::Denied))
        ));
        eprintln!("at the start of silence, loss to next Play start {elapsed:?}");
        // About 101 ms with serialized polls. Leave margin on a busy runner.
        assert!(elapsed <= Duration::from_millis(75), "{elapsed:?}");
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn both_sockets_reach_direct_and_queued_renderers_and_end() {
    timeout(Duration::from_secs(8), async {
        for caps in [0, CAPABILITY_DIRECT_SUBMIT] {
            let (tx, mut incoming) = mpsc::channel(16);
            let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
            let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
            let (conn, _urgent, seal, mut opener, pictures) =
                paths(&server, &socket, &mut incoming).await;
            let (s, q) = request(&conn).await;
            s.answer(
                q.method,
                &Answer {
                    status: 200,
                    json: serde_json::to_vec(&answer(1)).unwrap(),
                    body: vec![],
                },
            )
            .await
            .unwrap();
            let play = player.await.unwrap().unwrap();
            let (tx, mut rx) = mpsc::channel(3);
            let session = Arc::new(Shared::new(Arc::new(Output(tx.clone())), false, false));
            let mut config = SessionConfig::default();
            config.stream.video_capabilities = caps;
            config.stream.audio_capabilities = caps;
            let started = play
                .start_media(
                    config,
                    Box::new(Output(tx.clone())),
                    Box::new(Output(tx)),
                    session.clone(),
                    Arc::new(AudioShared::default()),
                )
                .unwrap();
            session.started();
            send_samples(&socket, &seal, pictures, conn.remote_address());
            let mut outputs = [rx.recv().await.unwrap(), rx.recv().await.unwrap()];
            outputs.sort_by_key(Vec::len);
            assert_eq!(outputs, [vec![23; 80], vec![42; 256]]);
            assert_eq!(started.playback.video.stats().frames_completed, 1);
            let mut have = false;
            let mut clock = false;
            while !have || !clock {
                let (_, mut bytes) = incoming.recv().await.unwrap();
                let opened = opener.open(&mut bytes).unwrap();
                match Part::decode(opened.part, Side::Client).unwrap().1 {
                    Part::Clock(_) => clock = true,
                    Part::Feedback(f) => {
                        have |= f.tracks.iter().any(|t| t.track == 4 && t.have == 1)
                    }
                    _ => panic!(),
                }
            }
            let stamp = 9_000_000_000u64;
            started.playback.play.capture_clock_probe(stamp).unwrap();
            loop {
                let (_, mut bytes) = incoming.recv().await.unwrap();
                let opened = opener.open(&mut bytes).unwrap();
                if let Part::Clock(mut echo) = Part::decode(opened.part, Side::Client).unwrap().1
                    && echo.asked_us == stamp
                {
                    echo.received_us = 40;
                    echo.answered_us = 40;
                    let mut data = vec![0; dg::HEADER_BYTES];
                    data.extend_from_slice(
                        &PartHead {
                            kind: kind::CLOCK,
                            flags: dg::CLOCK_ANSWER,
                            ..Default::default()
                        }
                        .encode(),
                    );
                    data.extend_from_slice(&echo.encode());
                    data.resize(data.len() + dg::TAG_BYTES, 0);
                    seal.seal(&mut data).unwrap();
                    socket.send_to(&data, conn.remote_address()).unwrap();
                    break;
                }
            }
            assert_eq!(rx.recv().await.unwrap(), stamp.to_le_bytes());
            let dropped = tokio::task::spawn_blocking(move || drop(started));
            expect_end(&conn, 1).await;
            dropped.await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn native_reports_host_processing_latency_and_clock_sync() {
    use nightjar_engine::control::ControlEvent;
    use rubylight_protocol::control::CLOCK_SYNC_MESSAGE_TYPE;
    use wire::picture::{Description, KEYFRAME, PictureHead, PictureKind, Shard};

    struct ProbeOut {
        latencies: mpsc::Sender<u16>,
        clocks: mpsc::Sender<rubylight_protocol::control::ClockSyncReply>,
    }
    impl Listener for ProbeOut {
        fn control_event(&self, event: ControlEvent) {
            if let ControlEvent::ClockSync { reply, .. } = event {
                let _ = self.clocks.try_send(reply);
            }
        }
    }
    impl VideoDecoder for ProbeOut {
        fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn submit(&mut self, frame: &Frame) -> DecodeStatus {
            let _ = self.latencies.try_send(frame.host_processing_latency);
            DecodeStatus::Ok
        }
    }
    impl AudioRenderer for ProbeOut {
        fn init(&mut self, _: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn play(&mut self, _: Option<&[u8]>) {}
    }

    timeout(Duration::from_secs(8), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
        let (conn, _urgent, seal, mut opener, pictures) =
            paths(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = player.await.unwrap().unwrap();
        let (lat_tx, mut lat_rx) = mpsc::channel(4);
        let (clk_tx, mut clk_rx) = mpsc::channel(4);
        let out = || ProbeOut {
            latencies: lat_tx.clone(),
            clocks: clk_tx.clone(),
        };
        let session = Arc::new(Shared::new(Arc::new(out()), false, false));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(out()),
                Box::new(out()),
                session.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        session.started();
        assert!(
            started
                .outcome
                .host_control_messages
                .contains(&CLOCK_SYNC_MESSAGE_TYPE),
            "native start outcome must announce CLOCK_SYNC_MESSAGE_TYPE"
        );

        let mut data = vec![0; dg::HEADER_BYTES];
        data.extend_from_slice(
            &PartHead {
                track: 4,
                epoch: 1,
                kind: kind::PICTURE,
                flags: KEYFRAME,
            }
            .encode(),
        );
        data.extend_from_slice(
            &Shard {
                picture: 1,
                data: 1,
                blocks: 1,
                ..Default::default()
            }
            .encode(),
        );
        let (head, len) = PictureHead {
            captured_us: 15,
            encode_us: 2_340,
            kind: PictureKind::Keyframe,
            description: Some(Description {
                codec: codec::H264,
                bits: 8,
                chroma: chroma::YUV420,
                width: 1280,
                height: 720,
                ..Default::default()
            }),
            ..Default::default()
        }
        .encode()
        .unwrap();
        data.extend_from_slice(&head[..len]);
        data.extend_from_slice(&[42; 128]);
        data.resize(data.len() + dg::TAG_BYTES, 0);
        let dest = seal.candidate(pictures).unwrap();
        seal.claim_for(&dest, 1).unwrap().seal(&mut data).unwrap();
        socket.send_to(&data, pictures).unwrap();

        assert_eq!(lat_rx.recv().await.unwrap(), 23);

        let stamp = 7_654_321_000u64;
        let seq = started.playback.play.clock_sync_probe(stamp).unwrap();
        assert_eq!(seq, 1);
        loop {
            let (_, mut bytes) = incoming.recv().await.unwrap();
            let opened = opener.open(&mut bytes).unwrap();
            if let Part::Clock(mut echo) = Part::decode(opened.part, Side::Client).unwrap().1
                && echo.asked_us == stamp
            {
                echo.received_us = 1_234_500;
                echo.answered_us = 1_234_520;
                let mut reply_pkt = vec![0; dg::HEADER_BYTES];
                reply_pkt.extend_from_slice(
                    &PartHead {
                        kind: kind::CLOCK,
                        flags: dg::CLOCK_ANSWER,
                        ..Default::default()
                    }
                    .encode(),
                );
                reply_pkt.extend_from_slice(&echo.encode());
                reply_pkt.resize(reply_pkt.len() + dg::TAG_BYTES, 0);
                seal.seal(&mut reply_pkt).unwrap();
                socket.send_to(&reply_pkt, conn.remote_address()).unwrap();
                break;
            }
        }
        let reply = clk_rx.recv().await.unwrap();
        assert_eq!(reply.sequence, seq);
        assert_eq!(reply.client_us, stamp);
        assert_eq!(reply.host_receive_us, 1_234_500);
        assert_eq!(reply.host_send_us, 1_234_520);

        let dropped = tokio::task::spawn_blocking(move || drop(started));
        expect_end(&conn, 1).await;
        dropped.await.unwrap();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn rate_change_revises_the_holding_plan_without_restarting_play() {
    use nightjar_engine::control::ControlEvent;
    use rubylight_protocol::rate_change::{Outcome, RateChangeRequest, RateChangeResult, Reason};
    struct Rates(mpsc::Sender<RateChangeResult>);
    impl Listener for Rates {
        fn control_event(&self, event: ControlEvent) {
            if let ControlEvent::RateChange(result) = event {
                self.0.try_send(result).unwrap();
            }
        }
    }
    timeout(Duration::from_secs(8), async {
        let (tx, mut incoming) = mpsc::channel(8);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let player = tokio::task::spawn_blocking(move || {
            let mut request = launch();
            request.options.rate_change = Some(true);
            Play::start(&pc, request)
        });
        let (conn, _urgent, seal, _, _) = paths(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        let mut current = answer(1);
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&current).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = player.await.unwrap().unwrap();
        let (tx, mut rx) = mpsc::channel(2);
        let session = Arc::new(Shared::new(Arc::new(Rates(tx)), false, false));
        let (output, mut played) = mpsc::channel(2);
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(output.clone())),
                Box::new(Output(output)),
                session.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        session.started();
        let play = &started.playback.play;
        // Two legal forward jumps cross the half-range of the 48 kHz sample
        // counter. Starting again at zero now treats every packet as old.
        let hour = 48_000 * 3600;
        for position in [10 * hour, 13 * hour] {
            send_sound(&socket, &seal, conn.remote_address(), position);
            assert_eq!(played.recv().await.unwrap(), vec![23; 80]);
        }
        play.rate_change(RateChangeRequest::query(4), session.clone())
            .unwrap();
        assert_eq!(rx.recv().await.unwrap().own_kbps, 10_000);
        play.rate_change(
            RateChangeRequest {
                serial: 5,
                bitrate_kbps: 12_000,
                fps_millihz: 30_000,
            },
            session,
        )
        .unwrap();
        let (s, q) = request(&conn).await;
        assert_eq!(q.method, method::PLAN);
        let next: api::PlanRequest = serde_json::from_slice(&q.json).unwrap();
        assert_eq!(next.attachment, current.attachment);
        current.plan.pictures[0].bitrate_kbps = 12_000;
        assert_eq!(next.plan, current.plan);
        current.plan.revision += 1;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&current).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let reply = rx.recv().await.unwrap();
        assert_eq!(reply.serial, 5);
        assert_eq!(reply.fps, Outcome::refused(Reason::Disabled));
        assert_eq!(reply.bitrate, Outcome::APPLIED);
        assert_eq!(play.answer(), current);
        // The first datagram could already be waiting in a receive call.
        for position in [13 * hour + 240, 13 * hour + 480] {
            send_sound(&socket, &seal, conn.remote_address(), position);
            assert_eq!(played.recv().await.unwrap(), vec![23; 80]);
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_close_or_stream_reset_during_hello_is_not_an_unanswered_dial() {
    timeout(Duration::from_secs(12), async {
        for code in [
            close::REVOKED,
            close::NOT_ALLOWED,
            close::FORMAT,
            close::LIMIT,
            0x7fff,
        ] {
            for reset in [false, true] {
                let (server, pc) = pair();
                let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
                let conn = Connection::new(server.accept().await.unwrap().await.unwrap()).unwrap();
                let mut stream = conn.accept().await.unwrap();
                let _ = stream.read_record(&mut Vec::new()).await.unwrap();
                if reset {
                    stream.reset(code);
                } else {
                    conn.close(code);
                }
                let failure = player.await.unwrap().err().unwrap();
                let expected = match code {
                    close::REVOKED => NativeFailure::Revoked,
                    close::NOT_ALLOWED => NativeFailure::Denied,
                    close::FORMAT => NativeFailure::Format,
                    close::LIMIT => NativeFailure::Limit,
                    _ => NativeFailure::Refused,
                };
                assert!(
                    matches!(failure,Failure::Connection(why) if why == expected),
                    "{code} reset={reset}: {failure:?}"
                );
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_wrong_pc_certificate_is_not_an_unanswered_dial() {
    timeout(Duration::from_secs(5), async {
        let (server, pc) = pair();
        pc.pin_server_certificate_der(Some(fixture().certificate_der().to_vec()));
        let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
        let handshake = server.accept().await.unwrap();
        tokio::select! {
            result=handshake=>assert!(result.is_err()),
            _=tokio::time::sleep(Duration::from_millis(500))=>{}
        }
        let failure = player.await.unwrap().err().unwrap();
        assert!(
            matches!(failure, Failure::Connection(NativeFailure::Identity)),
            "{failure:?}"
        );
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn revoked_while_reconnecting_ends_play_without_an_app_retry() {
    timeout(Duration::from_secs(5), async {
        let (tx, mut incoming) = mpsc::channel(8);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (started, mut terminated) = start_for_termination(play);
        conn.close(close::AGAIN);
        let next = Connection::new(server.accept().await.unwrap().await.unwrap()).unwrap();
        let mut urgent = next.accept().await.unwrap();
        urgent.read_record(&mut vec![]).await.unwrap();
        next.close(close::REVOKED);
        assert_eq!(terminated.recv().await, Some(NativeFailure::Revoked as i32));
        assert!(started.playback.play.ended());
    })
    .await
    .unwrap()
}

async fn start_for_stop(
    server: &Endpoint,
    pc: HostClient,
    socket: &UdpSocket,
    incoming: &mut mpsc::Receiver<(SocketAddr, Vec<u8>)>,
) -> (Play, Connection, Stream) {
    let player = tokio::task::spawn_blocking(move || Play::start(&pc, launch()));
    let (conn, urgent) = admit(server, socket, incoming).await;
    let (s, q) = request(&conn).await;
    s.answer(
        q.method,
        &Answer {
            status: 200,
            json: serde_json::to_vec(&answer(1)).unwrap(),
            body: vec![],
        },
    )
    .await
    .unwrap();
    (player.await.unwrap().unwrap(), conn, urgent)
}

async fn expect_end(conn: &Connection, id: u32) {
    let (s, q) = request(conn).await;
    assert_eq!(q.method, method::END);
    assert_eq!(
        serde_json::from_slice::<Attachment>(&q.json).unwrap(),
        answer(id).attachment
    );
    s.answer(
        q.method,
        &Answer {
            status: 200,
            json: vec![],
            body: vec![],
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn dropping_during_resume_ends_the_returned_attachment() {
    timeout(Duration::from_secs(5), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        conn.close(close::AGAIN);
        let (next, _control) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&next).await;
        assert_eq!(q.method, method::RESUME);
        let (stopping, stop) = tokio::sync::oneshot::channel();
        let dropped = tokio::task::spawn_blocking(move || {
            stopping.send(()).unwrap();
            drop(play);
        });
        stop.await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(2)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        expect_end(&next, 2).await;
        dropped.await.unwrap();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_slow_decoder_release_cannot_hold_up_end() {
    struct Slow(std::sync::mpsc::Receiver<()>);
    impl VideoDecoder for Slow {
        fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn submit(&mut self, _: &Frame) -> DecodeStatus {
            DecodeStatus::Ok
        }
        fn stop(&mut self) {
            self.0
                .recv_timeout(Duration::from_secs(2))
                .expect("decoder release waited for END");
        }
    }
    timeout(Duration::from_secs(5), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (release, wait) = std::sync::mpsc::channel();
        let (output, _) = mpsc::channel(1);
        let shared = Arc::new(Shared::new(Arc::new(Output(output.clone())), false, false));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Slow(wait)),
                Box::new(Output(output)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        let dropped = tokio::task::spawn_blocking(move || drop(started));
        expect_end(&conn, 1).await;
        release.send(()).unwrap();
        dropped.await.unwrap();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn review_m3_roaming_off_still_recovers_on_same_network() {
    use nightjar_engine::session::RoamingConfig;
    timeout(Duration::from_secs(12), async {
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, _conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        play.roaming(RoamingConfig {
            enabled: false,
            metered: false,
            platform_hints: false,
        });
        let (started, mut terminated) = start_for_termination(play);
        // Server stays silent for 4 s without closing QUIC, simulating a same-network drop.
        // Play must enter recover() and dial a fresh connection for RESUME instead of
        // terminating at 4 s with DISCONNECTED.
        let got = tokio::select! {
            reason = terminated.recv() => panic!(
                "roaming-off terminated at 4 s ({reason:?}) instead of entering 60 s recovery"
            ),
            accepted = server.accept() => accepted,
        };
        assert!(got.is_some());
        drop(started);
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn access_notice_warns_ends_without_reconnect_and_ignores_unnegotiated() {
    use nightjar_engine::control::ControlEvent;
    use rubylight_native::wire::record::{Message, reason};
    use rubylight_protocol::access::{ACCESS_UPDATE_MESSAGE_TYPE, Notice};

    struct Events {
        events: mpsc::Sender<ControlEvent>,
        ended: mpsc::Sender<i32>,
    }
    impl Listener for Events {
        fn control_event(&self, event: ControlEvent) {
            let _ = self.events.try_send(event);
        }
        fn connection_terminated(&self, error: i32) {
            let _ = self.ended.try_send(error);
        }
    }

    timeout(Duration::from_secs(8), async {
        // 1. Negotiated: Ending warns, Ended emits and terminates GRACEFUL without reconnecting,
        //    and an unknown Urgent::Message action is refused.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let mut req = launch();
        req.options.access_notice = true;
        let player = tokio::task::spawn_blocking(move || Play::start(&pc, req));
        let (conn, mut urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        assert_eq!(q.method, method::LAUNCH);
        let received = serde_json::from_slice::<Launch>(&q.json).unwrap();
        assert!(received.options.access_notice);
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = player.await.unwrap().unwrap();
        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        let (end_tx, mut end_rx) = mpsc::channel(2);
        let (out_tx, _) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(
            Arc::new(Events {
                events: ev_tx,
                ended: end_tx,
            }),
            false,
            false,
        ));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(out_tx.clone())),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert!(
            started
                .outcome
                .host_control_messages
                .contains(&ACCESS_UPDATE_MESSAGE_TYPE)
        );

        let mut buf = vec![];
        // Unknown Urgent::Message with action=true must be refused.
        assert!(
            Urgent::Message(Message {
                action: true,
                scope: 0,
                epoch: 0,
                id: ACCESS_UPDATE_MESSAGE_TYPE,
                payload: &Notice::Ended.encode(),
            })
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        let mut reply = vec![];
        assert_eq!(
            Urgent::decode(urgent.read_record(&mut reply).await.unwrap()),
            Some(Urgent::Refused {
                kind: wire::record::kind::MESSAGE_ACTION,
                reason: reason::UNKNOWN,
            })
        );

        buf.clear();
        assert!(
            Urgent::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: ACCESS_UPDATE_MESSAGE_TYPE,
                payload: &Notice::Ending(240).encode(),
            })
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        assert_eq!(
            ev_rx.recv().await,
            Some(ControlEvent::AccessNotice(Notice::Ending(240)))
        );

        buf.clear();
        assert!(
            Urgent::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: ACCESS_UPDATE_MESSAGE_TYPE,
                payload: &Notice::Ended.encode(),
            })
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        assert_eq!(
            ev_rx.recv().await,
            Some(ControlEvent::AccessNotice(Notice::Ended))
        );
        assert_eq!(
            end_rx.recv().await,
            Some(nightjar_engine::session::error::GRACEFUL)
        );
        assert!(started.playback.play.ended());
        // Must NOT attempt to reconnect after Notice::Ended.
        assert!(
            timeout(Duration::from_millis(150), server.accept())
                .await
                .is_err()
        );
        drop(started);

        // 2. Unnegotiated: Notice::Ended is ignored.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, _conn, mut urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        let (end_tx, mut end_rx) = mpsc::channel(2);
        let (out_tx, _) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(
            Arc::new(Events {
                events: ev_tx,
                ended: end_tx,
            }),
            false,
            false,
        ));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(out_tx.clone())),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert!(
            !started
                .outcome
                .host_control_messages
                .contains(&ACCESS_UPDATE_MESSAGE_TYPE)
        );
        buf.clear();
        assert!(
            Urgent::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: ACCESS_UPDATE_MESSAGE_TYPE,
                payload: &Notice::Ended.encode(),
            })
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), ev_rx.recv())
                .await
                .is_err()
        );
        assert!(
            timeout(Duration::from_millis(50), end_rx.recv())
                .await
                .is_err()
        );
        assert!(!started.playback.play.ended());
        drop(started);
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn launch_curtain_delivers_progress_and_lift_and_ignores_unnegotiated() {
    use nightjar_engine::control::ControlEvent;
    use rubylight_native::wire::record::{Message, State, reason};
    use rubylight_protocol::launch_curtain::{
        CurtainState, Download, DownloadState, LAUNCH_CURTAIN_STATE_MESSAGE_TYPE, Phase,
    };

    struct Events {
        events: mpsc::Sender<ControlEvent>,
    }
    impl Listener for Events {
        fn control_event(&self, event: ControlEvent) {
            let _ = self.events.try_send(event);
        }
    }

    timeout(Duration::from_secs(5), async {
        // 1. Negotiated: receives Steam download progress, lift, and refuses unknown ACTION on STATE.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let mut launch_req = launch();
        launch_req.options.launch_curtain = true;
        launch_req.options.launch_curtain_progress = true;
        let start = tokio::task::spawn_blocking(move || Play::start(&pc, launch_req));
        let (conn, mut urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = start.await.unwrap().unwrap();
        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        let (out_tx, _) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(
            Arc::new(Events { events: ev_tx }),
            false,
            false,
        ));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(out_tx.clone())),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert!(
            started
                .outcome
                .host_control_messages
                .contains(&LAUNCH_CURTAIN_STATE_MESSAGE_TYPE)
        );

        let mut state_stream = conn
            .open(rubylight_native::wire::stream::STATE)
            .await
            .unwrap();
        let expected = CurtainState {
            phase: Phase::AttentionNeeded,
            sequence: 2,
            elapsed_ms: 400,
            download: Some(Download {
                state: DownloadState::Paused,
                done: 120,
                total: 500,
            }),
            ..Default::default()
        };
        let payload = expected.encode_for(true).unwrap();
        let mut buf = Vec::new();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: LAUNCH_CURTAIN_STATE_MESSAGE_TYPE,
                payload: &payload,
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert_eq!(
            ev_rx.recv().await,
            Some(ControlEvent::LaunchCurtain(expected))
        );

        // Unknown ACTION record on STATE must be refused with Urgent::Refused.
        buf.clear();
        assert!(
            State::Message(Message {
                action: true,
                scope: 0,
                epoch: 0,
                id: LAUNCH_CURTAIN_STATE_MESSAGE_TYPE,
                payload: &payload,
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        let refused = urgent.read_record(&mut buf).await.unwrap();
        assert_eq!(
            Urgent::decode(refused),
            Some(Urgent::Refused {
                kind: rubylight_native::wire::record::kind::MESSAGE_ACTION,
                reason: reason::UNKNOWN,
            })
        );

        // Lifted state reaches listener.
        let lifted = CurtainState {
            phase: Phase::Ready,
            sequence: 3,
            elapsed_ms: 900,
            ..Default::default()
        };
        let lift_payload = lifted.encode_for(true).unwrap();
        buf.clear();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: LAUNCH_CURTAIN_STATE_MESSAGE_TYPE,
                payload: &lift_payload,
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert_eq!(
            ev_rx.recv().await,
            Some(ControlEvent::LaunchCurtain(lifted))
        );
        drop(started);

        // 2. Unnegotiated: launch curtain on STATE is ignored.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, _urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        let (out_tx, _) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(
            Arc::new(Events { events: ev_tx }),
            false,
            false,
        ));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(out_tx.clone())),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert!(
            !started
                .outcome
                .host_control_messages
                .contains(&LAUNCH_CURTAIN_STATE_MESSAGE_TYPE)
        );
        let mut state_stream = conn
            .open(rubylight_native::wire::stream::STATE)
            .await
            .unwrap();
        buf.clear();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: LAUNCH_CURTAIN_STATE_MESSAGE_TYPE,
                payload: &lift_payload,
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), ev_rx.recv())
                .await
                .is_err()
        );
        drop(started);
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn running_game_guests_changed_and_session_switch_deliver_and_gate() {
    use nightjar_engine::control::{ControlEvent, model::termination};
    use rubylight_native::wire::record::{Message, State, reason};
    use rubylight_protocol::{
        guests_changed::{GUESTS_CHANGED_MESSAGE_TYPE, NOTICE},
        running_game::{self, RUNNING_GAME_MESSAGE_TYPE},
    };

    struct Events {
        events: mpsc::Sender<ControlEvent>,
        ended: mpsc::Sender<i32>,
    }
    impl Listener for Events {
        fn control_event(&self, event: ControlEvent) {
            let _ = self.events.try_send(event);
        }
        fn connection_terminated(&self, error: i32) {
            let _ = self.ended.try_send(error);
        }
    }

    timeout(Duration::from_secs(5), async {
        // 1. Negotiated: 0x555D, 0x555F, and reason::SESSION_SWITCH all deliver cleanly.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let mut launch_req = launch();
        launch_req.options.running_game = true;
        launch_req.options.guests_changed = true;
        launch_req.options.session_switch = true;
        let start = tokio::task::spawn_blocking(move || Play::start(&pc, launch_req));
        let (conn, mut urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&answer(1)).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = start.await.unwrap().unwrap();
        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        let (end_tx, mut end_rx) = mpsc::channel(2);
        let (out_tx, _) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(
            Arc::new(Events {
                events: ev_tx,
                ended: end_tx,
            }),
            false,
            false,
        ));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(out_tx.clone())),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert!(
            started
                .outcome
                .host_control_messages
                .contains(&RUNNING_GAME_MESSAGE_TYPE)
        );
        assert!(
            started
                .outcome
                .host_control_messages
                .contains(&GUESTS_CHANGED_MESSAGE_TYPE)
        );

        let mut state_stream = conn
            .open(rubylight_native::wire::stream::STATE)
            .await
            .unwrap();
        let mut buf = Vec::new();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: RUNNING_GAME_MESSAGE_TYPE,
                payload: &running_game::encode(Some(620)),
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert_eq!(
            ev_rx.recv().await,
            Some(ControlEvent::RunningGame(Some(620)))
        );

        buf.clear();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: RUNNING_GAME_MESSAGE_TYPE,
                payload: &running_game::encode(None),
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert_eq!(ev_rx.recv().await, Some(ControlEvent::RunningGame(None)));

        buf.clear();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: GUESTS_CHANGED_MESSAGE_TYPE,
                payload: &NOTICE,
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert_eq!(ev_rx.recv().await, Some(ControlEvent::GuestsChanged));

        buf.clear();
        assert!(
            Urgent::TrackEnded {
                track: 4,
                reason: reason::SESSION_SWITCH,
            }
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        assert_eq!(end_rx.recv().await, Some(termination::SESSION_SWITCH));
        drop(started);

        // 2. Unnegotiated: 0x555D/0x555F ignored, and SESSION_SWITCH maps to GRACEFUL.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let (play, conn, mut urgent) = start_for_stop(&server, pc, &socket, &mut incoming).await;
        let (ev_tx, mut ev_rx) = mpsc::channel(8);
        let (end_tx, mut end_rx) = mpsc::channel(2);
        let (out_tx, _) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(
            Arc::new(Events {
                events: ev_tx,
                ended: end_tx,
            }),
            false,
            false,
        ));
        let started = play
            .start_media(
                SessionConfig::default(),
                Box::new(Output(out_tx.clone())),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert!(
            !started
                .outcome
                .host_control_messages
                .contains(&RUNNING_GAME_MESSAGE_TYPE)
        );
        assert!(
            !started
                .outcome
                .host_control_messages
                .contains(&GUESTS_CHANGED_MESSAGE_TYPE)
        );
        let mut state_stream = conn
            .open(rubylight_native::wire::stream::STATE)
            .await
            .unwrap();
        buf.clear();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: RUNNING_GAME_MESSAGE_TYPE,
                payload: &running_game::encode(Some(620)),
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        buf.clear();
        assert!(
            State::Message(Message {
                action: false,
                scope: 0,
                epoch: 0,
                id: GUESTS_CHANGED_MESSAGE_TYPE,
                payload: &NOTICE,
            })
            .encode_into(&mut buf)
        );
        state_stream.write_record(&buf).await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), ev_rx.recv())
                .await
                .is_err()
        );
        buf.clear();
        assert!(
            Urgent::TrackEnded {
                track: 4,
                reason: reason::SESSION_SWITCH,
            }
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        assert_eq!(
            end_rx.recv().await,
            Some(nightjar_engine::session::error::GRACEFUL)
        );
        drop(started);
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn invalidation_negotiation_allows_downgrade_rejects_upgrade() {
    timeout(Duration::from_secs(5), async {
        // 1. Host downgrading invalidation true -> false is accepted.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let mut req = launch();
        req.plan.pictures[0].invalidation = true;
        let start = tokio::task::spawn_blocking(move || Play::start(&pc, req));
        let (conn, _urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        let mut reply = answer(1);
        reply.plan.pictures[0].invalidation = false;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&reply).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = start.await.unwrap().unwrap();
        assert!(!play.answer().plan.pictures[0].invalidation);
        drop(play);

        // 2. Host upgrading invalidation false -> true is rejected as Invalid.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let req = launch();
        assert!(!req.plan.pictures[0].invalidation);
        let start = tokio::task::spawn_blocking(move || Play::start(&pc, req));
        let (conn, _urgent) = admit(&server, &socket, &mut incoming).await;
        let (s, q) = request(&conn).await;
        let mut reply = answer(1);
        reply.plan.pictures[0].invalidation = true;
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&reply).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        assert!(matches!(start.await.unwrap(), Err(Failure::Invalid)));
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn speakers_only_plays_audio_without_picture_and_rejects_picture_track() {
    timeout(Duration::from_secs(5), async {
        let speakers_req = || Launch {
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

        // 1. Valid speakers-only answer starts AudioStream without a picture track and sends feedback.
        let (tx, mut incoming) = mpsc::channel(16);
        let (server, pc, socket) = pair_with(Arc::new(Hook(tx)));
        let req = speakers_req();
        let start = tokio::task::spawn_blocking(move || Play::start(&pc, req));
        let (conn, mut urgent) = hello(&server).await;
        let suite = if rubylight_wire::aead_media::current_target_prefers_chacha20() {
            MediaSuite::ChaCha20Poly1305
        } else {
            MediaSuite::Aes128Gcm
        };
        let context = Handshake {
            alpn: wire::ALPN,
            client_leaf: &conn.peer_certificate().unwrap(),
            host_leaf: fixture_host().certificate_der(),
            resumed: false,
            admitted: true,
            suite,
            nonce: &[0; 16],
        }
        .exporter_context()
        .unwrap();
        let mut secret = Zeroizing::new([0; 32]);
        conn.export_media(&context, &mut secret).unwrap();
        let (seal, mut open) =
            native_media::connection(secret, suite, StreamRole::Host, conn.remote_address());

        let (s, q) = request(&conn).await;
        let reply = rubylight_native_api::stream::Answer {
            attachment: Attachment {
                run: answer(1).attachment.run,
                session: 1,
                id: 1,
                owner_revision: 1,
            },
            plan: Plan {
                revision: 1,
                ..speakers_req().plan
            },
            tracks: Tracks {
                pictures: vec![],
                sounds: vec![SoundTrack {
                    entry: 2,
                    track: Track { id: 5, epoch: 1 },
                    format: 1,
                }],
                microphone: None,
            },
            ..Default::default()
        };
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&reply).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        let play = start.await.unwrap().unwrap();
        assert!(play.speakers_only());
        assert!(play.answer().tracks.pictures.is_empty());

        let (out_tx, mut out_rx) = mpsc::channel(8);
        let shared = Arc::new(Shared::new(Arc::new(Output(out_tx.clone())), false, false));
        let (mut play, audio, outcome) = play
            .start_speakers(
                SessionConfig::default(),
                Box::new(Output(out_tx)),
                shared.clone(),
                Arc::new(AudioShared::default()),
            )
            .unwrap();
        shared.started();
        assert_eq!(outcome.negotiated_video_format, 0);
        assert_eq!(
            outcome.audio_codec,
            rubylight_protocol::audio_ext::CODEC_OPUS
        );

        // Send a sound datagram on the control socket; Nightjar plays it and sends FEEDBACK.
        let mut packet = vec![0; dg::HEADER_BYTES];
        packet.extend_from_slice(
            &PartHead {
                kind: kind::SOUND,
                track: 5,
                epoch: 1,
                ..Default::default()
            }
            .encode(),
        );
        assert!(
            dg::Sound {
                position: 0,
                captured_us: Some(1_000),
                format: 1,
                piece: 0,
                pieces: 1,
                packet: b"sound",
                copies: Default::default(),
            }
            .encode_into(kind::SOUND, &mut packet)
        );
        packet.resize(packet.len() + dg::TAG_BYTES, 0);
        let (_, dst) = seal.seal(&mut packet).unwrap();
        socket.send_to(&packet, dst).unwrap();

        assert_eq!(out_rx.recv().await.as_deref(), Some(&b"sound"[..]));

        // Client's audio loop must emit periodic FEEDBACK even without a video receiver.
        let mut saw_feedback = false;
        for _ in 0..8 {
            if let Ok(Some((_, mut raw))) =
                timeout(Duration::from_millis(500), incoming.recv()).await
                && let Ok(opened) = open.open(&mut raw)
                && matches!(
                    Part::decode(opened.part, Side::Client),
                    Some((_, Part::Feedback(_)))
                )
            {
                saw_feedback = true;
                break;
            }
        }
        assert!(saw_feedback, "speakers-only client must send FEEDBACK");

        // Ending the sound track terminates the session cleanly.
        let mut buf = vec![];
        assert!(
            Urgent::TrackEnded {
                track: 5,
                reason: rubylight_native::wire::record::reason::ASKED,
            }
            .encode_into(&mut buf)
        );
        urgent.write_record(&buf).await.unwrap();
        play.begin_stop();
        play.wake_readers();
        audio.signal_stop();
        let _ = audio.stop_until(std::time::Instant::now() + Duration::from_secs(2));
        play.join_control(std::time::Instant::now() + Duration::from_secs(2));

        // 2. Host sneaking a picture track into a speakers-only answer is rejected as Invalid.
        let (tx, _incoming) = mpsc::channel(16);
        let (server, pc, _socket) = pair_with(Arc::new(Hook(tx)));
        let req = speakers_req();
        let start = tokio::task::spawn_blocking(move || Play::start(&pc, req));
        let (conn, _urgent) = hello(&server).await;
        let (s, q) = request(&conn).await;
        let bad_reply = answer(1);
        s.answer(
            q.method,
            &Answer {
                status: 200,
                json: serde_json::to_vec(&bad_reply).unwrap(),
                body: vec![],
            },
        )
        .await
        .unwrap();
        assert!(matches!(start.await.unwrap(), Err(Failure::Invalid)));
    })
    .await
    .unwrap()
}
