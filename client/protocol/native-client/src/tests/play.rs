//! Exercise the real two-socket path, request and urgent stream. All sockets are loopback.
use super::*;
use crate::play::{Failure, Play};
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
    fn receive(&self, from: SocketAddr, packet: Packet, bytes: &[u8]) {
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
    (conn, urgent)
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
        until(|| play.ended()).await;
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
    assert!(matches!(player.await.unwrap(), Err(Failure::Invalid)));
}
