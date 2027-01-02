//! The real host sender to Nightjar's receiver over ephemeral loopback UDP.
//! Drop 1 or 3 in each hundred picture datagrams after reading from the socket.
use super::{
    packet::{Frame, Pictures, Small, Sounds},
    send::{Output, Socket},
};
use nightjar_native::media::{Audio, Receiver, Video};
use rubylight_native::wire::{
    datagram::{self as dg, Part, Side, item},
    picture::{Description, PictureHead, PictureKind, chroma, codec},
};
use rubylight_native_api::stream::Track;
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    native_media::{Zeroizing, connection},
};
use std::{net::UdpSocket, time::Duration};

fn socket() -> UdpSocket {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket
}

#[test]
fn native_stream_loopback_loss_reorder_duplicate_pause_epoch_and_end() {
    for percent in [1, 3] {
        exercise(percent)
    }
}

fn exercise(percent: u32) {
    let (host, client) = (socket(), socket());
    let keys = |role, peer| connection(Zeroizing::new([47; 32]), MediaSuite::Aes128Gcm, role, peer);
    let (sealer, mut opener) = keys(StreamRole::Host, client.local_addr().unwrap());
    let (back, opener_client) = keys(StreamRole::Client, host.local_addr().unwrap());
    let out = Output::new(
        Socket::new(host).unwrap(),
        client.local_addr().unwrap(),
        sealer,
    );
    let period = Duration::from_millis(5);
    out.configure(80_000, 256, period);
    let mut receiver = Receiver::new(opener_client);
    let mut video = Video::new(1, 1);
    let mut audio = Audio::new(2, 1, 1, 240);
    let mut pictures = Pictures::default();
    let mut small = Small::default();
    let mut sounds = Sounds::default();
    let mut received = 0;
    let mut played = 0;
    let mut dropped = 0;
    let mut report = vec![];
    let mut reports = 0;
    let mut data = [0u8; 22_000]; // twenty data, four parity
    let mut packets = vec![[0u8; dg::FIRST_DATAGRAM]; 24];
    let mut scratch = [0u8; dg::FIRST_DATAGRAM];
    let mut now = 0;
    let mut sample = 0;
    for index in 1u32..=1000 {
        let epoch = if index <= 500 { 1 } else { 2 };
        let track = Track { id: 1, epoch };
        // As in the host sink, the resumed keyframe races TrackChanged
        // and restarts the picture sequence within the new epoch.
        let number = (index - 1) % 500 + 1;
        let key = number == 1;
        let head = PictureHead {
            kind: if key {
                PictureKind::Keyframe
            } else {
                PictureKind::Follows
            },
            captured_us: now + 1,
            reference: if key { 0 } else { number - 1 },
            description: key.then_some(Description {
                codec: codec::H264,
                bits: 8,
                chroma: chroma::YUV420,
                width: 1280,
                height: 720,
                rate_millihz: 200000,
                ..Default::default()
            }),
            ..Default::default()
        };
        data[..4].copy_from_slice(&index.to_le_bytes());
        let frame = Frame {
            track,
            number,
            head,
            data: butterpollo_media_policy::pyrowave::Payload::Bytes(&data),
            fec: 20,
            rate_bps: 800_000_000,
            period,
        };
        let sound_count = if index == 501 { 201 } else { 1 };
        for _ in 0..sound_count {
            now += 5000;
            let sound = [sample as u8; 127];
            sounds
                .sound(
                    &out,
                    Track { id: 2, epoch: 1 },
                    1,
                    sample,
                    now as u32,
                    &sound,
                )
                .unwrap();
            let n = client.recv(&mut scratch).unwrap();
            let (h, Part::Sound(part)) = receiver.open(&mut scratch[..n], now).unwrap() else {
                panic!()
            };
            assert_eq!(part.position, sample);
            audio.push(h, part, now, |packet| {
                assert_eq!(packet.unwrap(), sound);
                played += 1;
            });
            sample += 240;
        }
        if key {
            small
                .beside(&out, track, number, 2, item::MOTION, &[91; 1555])
                .unwrap();
            for _ in 0..2 {
                let n = client.recv(&mut scratch).unwrap();
                let (h, Part::Beside(part)) = receiver.open(&mut scratch[..n], now).unwrap() else {
                    panic!()
                };
                video.beside(h, part);
            }
        }
        assert!(pictures.send(&out, frame, || true).unwrap());
        for packet in &mut packets {
            assert_eq!(client.recv(packet).unwrap(), dg::FIRST_DATAGRAM);
        }
        // A four-packet reorder, a burst loss, a duplicate and a forgery.
        packets.swap(1, 4);
        for (i, packet) in packets.iter_mut().enumerate() {
            if ((index - 1) * 24 + i as u32) % 100 < percent {
                dropped += 1;
                continue;
            }
            let mut copy = *packet;
            copy[111] ^= 1;
            assert!(receiver.open(&mut copy, now).is_none());
            copy = *packet;
            let (h, Part::Shard(shard, bytes)) = receiver.open(packet, now).unwrap() else {
                panic!()
            };
            assert!(receiver.open(&mut copy, now).is_none());
            if let Some(pic) = video.push(h, shard, bytes, now) {
                received += 1;
                assert_eq!((pic.number, pic.epoch, pic.head), (number, epoch, head));
                assert_eq!(pic.data.as_slice(), data);
                if key {
                    let mut motion = false;
                    video.metadata(&pic, |kind, revision, bytes| {
                        motion = kind == item::MOTION && revision == 2 && bytes == [91; 1555]
                    });
                    assert!(motion);
                }
                video.recycle(pic);
            }
        }
        if receiver.feedback(&mut video, Some(audio.state), now, &mut report) {
            back.seal(&mut report).unwrap();
            let opened = opener.open(&mut report).unwrap();
            let (_, Part::Feedback(f)) = Part::decode(opened.part, Side::Client).unwrap() else {
                panic!()
            };
            if out.feedback(&f, Duration::from_millis(1)) {
                reports += 1;
                assert!(!out.feedback(&f, Duration::from_millis(1)));
            }
        }
    }
    assert_eq!((received, played, dropped), (1000, 1200, 240 * percent));
    assert!(reports > 50);
    out.stop();
    receiver.stop();
    assert!(
        sounds
            .sound(&out, Track { id: 2, epoch: 1 }, 1, 0, 0, b"end")
            .is_err()
    );
}

#[test]
fn native_stream_picture_batches_stay_on_the_proven_port_until_confirmation() {
    use rubylight_wire::native_budget::Class;
    let (host, control, pictures) = (socket(), socket(), socket());
    let peer = |socket: &UdpSocket| socket.local_addr().unwrap();
    let keys = |role, peer| connection(Zeroizing::new([45; 32]), MediaSuite::Aes128Gcm, role, peer);
    let (sealer, _) = keys(StreamRole::Host, peer(&control));
    let (_, mut receiver) = keys(StreamRole::Client, peer(&host));
    let out = Output::new(Socket::new(host).unwrap(), peer(&control), sealer);
    out.configure(80_000, 256, Duration::from_millis(16));
    let probe = dg::Path {
        step: dg::Step::Probe,
        class: dg::Class::Pictures,
        token: [0; 16],
    };
    out.path(peer(&pictures), probe).unwrap();
    let mut packet = [0; dg::FIRST_DATAGRAM];
    let n = pictures.recv(&mut packet).unwrap();
    let opened = receiver.open(&mut packet[..n]).unwrap();
    let (_, Part::Path(challenge)) = Part::decode(opened.part, Side::Host).unwrap() else {
        panic!("missing challenge")
    };
    let mut confirm = dg::Path {
        step: dg::Step::Confirm,
        ..challenge
    };
    confirm.token[0] ^= 1;
    assert!(out.path(peer(&pictures), confirm).is_err());
    let batches = |expected: &UdpSocket| {
        for class in [Class::Picture, Class::Parity, Class::Resend] {
            let mut data = [0; dg::FIRST_DATAGRAM];
            out.send(class, 1, 1, &mut data).unwrap();
            let mut received = [0; dg::FIRST_DATAGRAM];
            assert_eq!(expected.recv(&mut received).unwrap(), data.len());
            assert_eq!(received, data);
        }
    };
    batches(&control);
    confirm.token = challenge.token;
    out.path(peer(&pictures), confirm).unwrap();
    let n = pictures.recv(&mut packet).unwrap();
    let opened = receiver.open(&mut packet[..n]).unwrap();
    assert!(
        matches!(Part::decode(opened.part, Side::Host), Some((_, Part::Path(p))) if p.step == dg::Step::Moved)
    );
    assert!(out.path(peer(&socket()), probe).is_err());
    batches(&pictures);
    let (fresh, _) = keys(StreamRole::Host, peer(&control));
    let out = Output::new(Socket::new(socket()).unwrap(), peer(&control), fresh);
    let replies = (0..100)
        .filter(|_| out.path(peer(&pictures), probe).is_ok())
        .count();
    assert!(replies > 0 && replies <= 32);
    assert_eq!(out.peer(), peer(&control));
}

#[tokio::test]
async fn native_stream_picture_socket_requires_sealed_challenge_on_paired_connection() {
    use crate::{identity, listen};
    use butterpollo_stream::state::test_support::Fixture;
    use rubylight_native::{
        Connection, client_config, endpoint,
        wire::{
            self,
            hello::{ClientHello, HostHello, role},
            stream,
        },
    };
    use rubylight_wire::native_media::{self, Handshake};
    use std::sync::Arc;
    let f = Fixture::new();
    f.client(u32::MAX);
    let listener = listen(f.host.clone(), socket(), Arc::new(()), axum::Router::new()).unwrap();
    let address = listener.endpoint.local_addr().unwrap();
    let mut client = endpoint(socket(), None, Arc::new(())).unwrap();
    client.set_default_client_config(
        client_config(
            identity(&f.host).unwrap(),
            Some(&f.host.identity.der),
            false,
        )
        .unwrap(),
    );
    let conn =
        Connection::new(client.connect(address, "localhost").unwrap().await.unwrap()).unwrap();
    let mut urgent = conn.open(stream::URGENT).await.unwrap();
    let (ciphers, fastest) = native_media::ciphers();
    let hello = ClientHello {
        version: wire::VERSION,
        role: role::PLAY,
        ciphers,
        fastest,
        kinds: vec![dg::kind::PATH],
        ..Default::default()
    };
    let mut bytes = vec![];
    assert!(hello.encode_into(&mut bytes));
    urgent.write_record(&bytes).await.unwrap();
    let answer = HostHello::decode(urgent.read_record(&mut bytes).await.unwrap()).unwrap();
    let suite = native_media::choose(ciphers, fastest).unwrap();
    assert_eq!(answer.cipher, suite.cipher_mask_bit());
    let context = Handshake {
        alpn: wire::ALPN,
        client_leaf: &f.host.identity.der,
        host_leaf: &f.host.identity.der,
        admitted: true,
        resumed: false,
        suite,
        nonce: &answer.nonce,
    }
    .exporter_context()
    .unwrap();
    let mut key = Zeroizing::new([0; 32]);
    conn.export_media(&context, &mut key).unwrap();
    let (sender, mut receiver) = connection(key, suite, StreamRole::Client, address);
    let pictures = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let seal = |step, token| {
        let path = dg::Path {
            step,
            class: dg::Class::Pictures,
            token,
        };
        let mut bytes = vec![0; dg::HEADER_BYTES];
        bytes.extend_from_slice(
            &dg::PartHead {
                kind: dg::kind::PATH,
                ..Default::default()
            }
            .encode(),
        );
        bytes.extend_from_slice(&path.encode());
        bytes.resize(bytes.len() + dg::TAG_BYTES, 0);
        sender.seal(&mut bytes).unwrap();
        bytes
    };
    let receive = |mut packet: Vec<u8>| async {
        let n = tokio::time::timeout(Duration::from_secs(2), pictures.recv(&mut packet))
            .await
            .unwrap()
            .unwrap();
        packet.truncate(n);
        packet
    };
    let mut get = |mut packet: Vec<u8>| {
        let opened = receiver.open(&mut packet).unwrap();
        let (_, Part::Path(p)) = Part::decode(opened.part, Side::Host).unwrap() else {
            panic!()
        };
        p
    };
    let probe = seal(dg::Step::Probe, [3; 16]);
    pictures.send_to(&probe, address).await.unwrap();
    let bytes = receive(vec![0; 1200]).await;
    assert_eq!(bytes.len(), probe.len());
    let challenge = get(bytes);
    assert_eq!(challenge.step, dg::Step::Challenge);
    let silent = || async {
        let mut packet = [0; dg::FIRST_DATAGRAM];
        assert!(
            tokio::time::timeout(Duration::from_millis(80), pictures.recv(&mut packet))
                .await
                .is_err()
        );
    };
    pictures.send_to(&probe, address).await.unwrap();
    silent().await;
    let third = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    for step in [dg::Step::Probe, dg::Step::Confirm] {
        third
            .send_to(&seal(step, challenge.token), address)
            .await
            .unwrap();
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(80), third.recv(&mut [0; 1200]))
            .await
            .is_err()
    );
    let mut wrong = challenge.token;
    wrong[0] ^= 1;
    pictures
        .send_to(&seal(dg::Step::Confirm, wrong), address)
        .await
        .unwrap();
    silent().await;
    pictures
        .send_to(&seal(dg::Step::Confirm, challenge.token), address)
        .await
        .unwrap();
    assert_eq!(
        get(receive(vec![0; 1200]).await),
        dg::Path {
            step: dg::Step::Moved,
            ..challenge
        }
    );
    // A withdrawn peer can still seal a new id before the connection
    // shuts down. Its probe must neither get an answer nor rotate routes.
    let hub = listener.service.hub.as_ref().unwrap().clone();
    let ids = || {
        hub.routes
            .read()
            .unwrap()
            .ids
            .keys()
            .copied()
            .collect::<Vec<_>>()
    };
    let before = ids();
    assert!(!before.is_empty());
    f.host.paired.write().unwrap().clients[0].perm &= !butterpollo_stream::device_access::VIEW;
    sender.commit(sender.candidate(address).unwrap()).unwrap();
    pictures
        .send_to(&seal(dg::Step::Probe, [4; 16]), address)
        .await
        .unwrap();
    silent().await;
    assert!(ids().iter().all(|id| before.contains(id)));
    conn.close(stream::close::DONE);
    listener.shutdown().await;
    assert!(hub.routes.read().unwrap().ids.is_empty());
}

mod launch;

#[cfg(target_os = "linux")]
mod timing;

#[test]
fn native_stream_retry_only_current_missing_data_on_clear_path() {
    use rubylight_native::wire::feedback::Missing;
    let (host, client) = (socket(), socket());
    let keys = |role, peer| connection(Zeroizing::new([45; 32]), MediaSuite::Aes128Gcm, role, peer);
    let (sealer, _) = keys(StreamRole::Host, client.local_addr().unwrap());
    let (_, mut receiver) = keys(StreamRole::Client, host.local_addr().unwrap());
    let output = Output::new(
        Socket::new(host).unwrap(),
        client.local_addr().unwrap(),
        sealer,
    );
    let period = Duration::from_secs(2);
    output.configure(80_000, 256, period);
    let mut frames = Pictures::default();
    let track = Track { id: 5, epoch: 3 };
    let frame = Frame {
        track,
        number: 8,
        head: PictureHead::default(),
        data: (&[5; 22_000]).into(),
        fec: 20,
        rate_bps: 1_000_000_000,
        period,
    };
    let payload = frame.data;
    assert!(frames.send(&output, frame, || true).unwrap());
    let mut packet = [0; dg::FIRST_DATAGRAM];
    for _ in 0..24 {
        client.recv(&mut packet).unwrap();
        receiver.open(&mut packet).unwrap();
    }
    let range = Missing {
        track: track.id,
        picture: 8,
        block: 0,
        first: 12,
        shards: 4,
    };
    output.model_path(true);
    frames.resend(&output, track, payload, &[range], || true);
    output.model_path(false);
    frames.resend(
        &output,
        track,
        payload,
        &[
            Missing {
                first: u8::MAX,
                ..range
            },
            Missing {
                block: u8::MAX,
                ..range
            },
            Missing {
                picture: 7,
                ..range
            },
        ],
        || true,
    );
    frames.resend(
        &output,
        Track { epoch: 4, ..track },
        payload,
        &[range],
        || true,
    );
    frames.resend(&output, track, payload, &[range], || false);
    client.set_nonblocking(true).unwrap();
    assert_eq!(
        client.recv(&mut packet).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    client.set_nonblocking(false).unwrap();
    output.model_path(false);
    frames.resend(&output, track, payload, &[range], || true);
    for expected in [12, 13] {
        assert_eq!(client.recv(&mut packet).unwrap(), packet.len());
        let opened = receiver.open(&mut packet).unwrap();
        let (head, Part::Shard(shard, bytes)) = Part::decode(opened.part, Side::Host).unwrap()
        else {
            panic!()
        };
        assert!(bytes.iter().all(|&b| b == 5));
        assert_eq!(
            (head.track, head.epoch, shard.picture, shard.index),
            (5, 3, 8, expected)
        );
    }
    // Twenty data shards permit at most two retries across all reports.
    frames.resend(&output, track, payload, &[range], || true);
    client.set_nonblocking(true).unwrap();
    assert_eq!(
        client.recv(&mut packet).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn native_stream_repeat_sound_only_after_loss_and_within_the_epoch_and_mtu() {
    use rubylight_native::wire::feedback::{Feedback, NOT_RECEIVED};
    let (host, client) = (socket(), socket());
    let keys = |role, peer| connection(Zeroizing::new([41; 32]), MediaSuite::Aes128Gcm, role, peer);
    let (sealer, _) = keys(StreamRole::Host, client.local_addr().unwrap());
    let (_, mut receiver) = keys(StreamRole::Client, host.local_addr().unwrap());
    let output = Output::new(
        Socket::new(host).unwrap(),
        client.local_addr().unwrap(),
        sealer,
    );
    output.configure(1_000, 256, Duration::from_millis(5));
    let mut sounds = Sounds::default();
    let mut packet = [0; dg::FIRST_DATAGRAM];
    for (i, (epoch, bytes, expected)) in [
        (1, 100, None),
        (1, 100, None),
        (1, 100, Some(1)),
        (1, 1080, None),
        (2, 100, None),
    ]
    .into_iter()
    .enumerate()
    {
        let track = Track { id: 2, epoch };
        let position = u32::MAX.wrapping_add(i as u32 * 240);
        sounds
            .sound(&output, track, 1, position, 1, &[i as u8; 1080][..bytes])
            .unwrap();
        let n = client.recv(&mut packet).unwrap();
        let opened = receiver.open(&mut packet[..n]).unwrap();
        let (_, Part::Sound(sound)) = Part::decode(opened.part, Side::Host).unwrap() else {
            panic!()
        };
        assert_eq!(sound.position, if epoch == 1 { i as u32 * 240 } else { 0 });
        assert_eq!(
            sound.copies[0].map(|c| (c.back, c.packet[0])),
            expected.map(|byte| (240, byte))
        );
        assert!(output.feedback(
            &Feedback {
                report: i as u32,
                base: opened.sequence,
                stride: 1,
                entries: vec![if i == 0 { 0 } else { NOT_RECEIVED }],
                ..Default::default()
            },
            Duration::from_millis(1)
        ));
    }
}

#[test]
fn native_stream_overloaded_receiver_keeps_the_latest_reports_in_order() {
    let (queue, mut packets) = super::PacketQueue::channel();
    let from = socket().local_addr().unwrap();
    let count = super::QUEUE_SIZE as u64;
    for at in 0..count + 4 {
        assert!(queue.push(super::Direction::Receive(from), at, &[at as u8]));
    }
    for at in 4..count + 4 {
        let packet = super::PacketQueue::take(&mut packets).unwrap();
        assert_eq!((packet.at, packet.bytes[0]), (at, at as u8));
    }
    queue.close();
    assert!(super::PacketQueue::take(&mut packets).is_none());
}

#[test]
fn native_stream_simultaneous_motor_reports_survive_worker_wakeup() {
    let (queue, mut packets) = super::PacketQueue::channel();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        while let Some(packet) = super::PacketQueue::take(&mut packets) {
            tx.send(packet.at).unwrap();
        }
    });
    for pair in 0..256 {
        for at in [2 * pair, 2 * pair + 1] {
            assert!(queue.push(
                super::Direction::Send(rubylight_wire::native_budget::Class::Haptics),
                at,
                &[1]
            ));
        }
        // Never fill the ring. Wakeup and dequeue can race either send.
        for at in [2 * pair, 2 * pair + 1] {
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), at);
        }
    }
    queue.close();
    worker.join().unwrap();
}
