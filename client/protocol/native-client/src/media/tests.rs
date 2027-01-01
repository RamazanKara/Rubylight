//! A tiny sender, the independently written wire vectors and a decoder stand-in.
use super::*;
use nightjar_engine::fec::ReedSolomon;
use rubylight_native::wire::{
    datagram::{Beside, Clock, Sound, SoundCopy, item},
    feedback::Need,
    picture::{Description, KEYFRAME, PictureHead, PictureKind, Shard},
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    native_media::{Sealer, Zeroizing, connection},
};

#[path = "../../../core/tests/native/vectors.rs"]
mod vectors;

fn pair() -> (Sealer, Receiver) {
    let end = |role| {
        connection(
            Zeroizing::new(std::array::from_fn(|i| i as u8)),
            MediaSuite::Aes128Gcm,
            role,
            "127.0.0.1:1234".parse().unwrap(),
        )
    };
    (
        end(StreamRole::Host).0,
        Receiver::new(end(StreamRole::Client).1),
    )
}

fn sealed(sender: &Sealer, head: PartHead, body: &[u8]) -> Vec<u8> {
    let mut packet = vec![0; HEADER_BYTES];
    packet.extend_from_slice(&head.encode());
    packet.extend_from_slice(body);
    packet.resize(packet.len() + TAG_BYTES, 0);
    sender.seal(&mut packet).unwrap();
    packet
}

fn video_head() -> PartHead {
    PartHead {
        track: 1,
        epoch: 2,
        kind: kind::PICTURE,
        flags: KEYFRAME,
    }
}

fn one(picture: u32) -> Shard {
    Shard {
        picture,
        data: 1,
        blocks: 1,
        ..Default::default()
    }
}

fn picture(key: bool) -> Vec<u8> {
    let head = if key {
        PictureHead {
            kind: PictureKind::Keyframe,
            description: Some(Description {
                width: 1280,
                height: 720,
                ..Default::default()
            }),
            ..Default::default()
        }
    } else {
        PictureHead::default()
    };
    let (b, n) = head.encode().unwrap();
    [&b[..n], &[42; 256]].concat()
}

#[test]
fn sealed_vector_forgery_replay_far_ahead_and_end() {
    let (_, mut client) = pair();
    let first = vectors::vectors(include_str!("../../../core/tests/native/sealed.txt"))
        .into_iter()
        .find(|v| v.name == "first")
        .unwrap();
    let mut forged = first.bytes.clone();
    forged[HEADER_BYTES] ^= 1;
    assert!(client.open(&mut forged, 1).is_none());
    let mut ahead = first.bytes.clone();
    ahead[15] ^= 0x40;
    assert!(client.open(&mut ahead, 2).is_none());
    let mut raw = first.bytes.clone();
    let (head, Part::Shard(shard, bytes)) = client.open(&mut raw, 3).unwrap() else {
        panic!()
    };
    assert_eq!(head.track, 1);
    assert_eq!(shard.picture, 70000);
    assert_eq!(bytes.len(), 16);
    assert!(client.open(&mut first.bytes.clone(), 4).is_none());
    let (host, mut client) = pair();
    client.stop();
    assert!(
        client
            .open(&mut sealed(&host, video_head(), &[0; 32]), 5)
            .is_none()
    );
}

#[test]
fn repair_a_split_head_across_interleaved_blocks_with_trailing_parity() {
    let (host, mut client) = pair();
    let mut video = Video::new(1, 2);
    let mut vectors = vectors::vectors(include_str!("../../../core/tests/native/pictures.txt"));
    let v = vectors.iter_mut().find(|v| v.name == "keyframe").unwrap();
    v.bytes.extend_from_slice(&[42; 29]);
    let mut stream = Vec::new();
    for (block, data) in v.bytes.chunks(60).enumerate() {
        let mut shards = [[0u8; 20]; 5];
        for (i, p) in data.chunks(20).enumerate() {
            shards[i][..p.len()].copy_from_slice(p);
        }
        let mut slices = shards.each_mut().map(|s| &mut s[..]);
        ReedSolomon::new(3, 2)
            .unwrap()
            .encode(&mut slices, 20)
            .unwrap();
        for (index, bytes) in shards.iter().enumerate() {
            let shard = Shard {
                picture: 1,
                blocks: 2,
                block: block as u8,
                data: 3,
                parity: 2,
                index: index as u8,
                offset: (block * 60) as u32,
                padding: (60 - data.len()) as u16,
            };
            let head = PartHead {
                kind: shard.kind(),
                ..video_head()
            };
            stream.push(sealed(&host, head, &[&shard.encode()[..], bytes].concat()));
        }
    }
    let mut completed = 0;
    for i in [6, 2, 1, 8, 3, 7, 7, 4, 9] {
        let mut datagram = stream[i].clone();
        if let Some((head, Part::Shard(shard, data))) = client.open(&mut datagram, 1_000)
            && let Some(p) = video.push(head, shard, data, 1_000)
        {
            assert_eq!(p.head.captured_us, 123456789012);
            assert_eq!(p.head.description.unwrap().width, 3840);
            assert_eq!(p.data.as_slice(), [42; 29]);
            video.recycle(p);
            completed += 1;
        }
    }
    assert_eq!(completed, 1);
    assert_eq!(video.state.lost, 2);
    assert_eq!(video.state.unrepaired, 0);
    let mut out = vec![];
    assert!(client.feedback(&mut video, None, 1_001, &mut out));
    let (_, Part::Feedback(f)) =
        Part::decode(&out[HEADER_BYTES..out.len() - TAG_BYTES], Side::Client).unwrap()
    else {
        panic!()
    };
    assert_eq!(f.tracks, [video.state]);
    assert_eq!(f.packets().filter(|(_, us)| us.is_none()).count(), 2);
}

#[test]
fn rejects_overlaps_gaps_and_shape_changes_before_output() {
    let mut video = Video::new(1, 2);
    let data = picture(true);
    for offset in [0, 29, 31] {
        let a = Shard {
            blocks: 2,
            ..one(1)
        };
        let b = Shard {
            block: 1,
            offset,
            ..a
        };
        assert!(video.push(video_head(), a, &data[..30], 0).is_none());
        assert!(video.push(video_head(), b, &data[30..], 1).is_none());
    }
    let a = Shard { data: 2, ..one(2) };
    assert!(video.push(video_head(), a, &data[..164], 2).is_none());
    assert!(
        video
            .push(
                video_head(),
                Shard {
                    index: 1,
                    parity: 1,
                    ..a
                },
                &data[164..],
                3
            )
            .is_none()
    );
    assert!(video.push(video_head(), one(3), &data, 4).is_some());
}

#[test]
fn pause_epoch_and_gap_request_repeat_until_recovered() {
    let (_, mut receiver) = pair();
    let mut video = Video::new(1, 2);
    assert!(
        video
            .push(video_head(), one(1), &picture(true), 0)
            .is_some()
    );
    let mut out = vec![];
    assert!(receiver.feedback(&mut video, None, 10, &mut out));
    let b = Shard {
        data: 2,
        index: 1,
        ..one(2)
    };
    assert!(video.push(video_head(), b, &[0; 100], 11).is_none());
    assert!(receiver.feedback(&mut video, None, 12, &mut out));
    let (_, Part::Feedback(f)) =
        Part::decode(&out[HEADER_BYTES..out.len() - TAG_BYTES], Side::Client).unwrap()
    else {
        panic!()
    };
    assert_eq!(f.missing[0].first, 0);
    assert!(!receiver.feedback(&mut video, None, 13, &mut out));
    for n in [55_000, 110_000] {
        assert!(receiver.feedback(&mut video, None, n, &mut out));
        assert_eq!(video.state.need, Need::Keyframe);
    }
    let new = PartHead {
        epoch: 3,
        ..video_head()
    };
    assert!(
        video
            .push(new, one(3), &picture(false), 1_000_000)
            .is_none()
    );
    assert!(video.push(new, one(4), &picture(true), 1_000_001).is_some());
    video.change(3);
    assert!(
        video
            .push(video_head(), one(5), &picture(true), 1_000_002)
            .is_none()
    );
    assert_eq!(video.state.need, Need::Nothing);
}

#[test]
fn reorders_sound_pieces_recovers_copies_and_conceals_only_a_gap() {
    let mut audio = Audio::new(2, 1, 1, 240);
    let h = PartHead {
        track: 2,
        epoch: 1,
        kind: kind::SOUND,
        flags: 0,
    };
    let packet = Sound {
        position: 0,
        format: 1,
        captured_us: Some(123),
        piece: 0,
        pieces: 1,
        packet: &[1],
        copies: [None; 2],
    };
    let mut result = vec![];
    let mut play = |bytes: Option<&[u8]>| result.push(bytes.map(<[u8]>::to_vec));
    for i in [2, 0, 0, 1] {
        audio.push(
            h,
            Sound {
                piece: i,
                pieces: 3,
                packet: &[i],
                ..packet
            },
            0,
            &mut play,
        );
    }
    audio.push(
        h,
        Sound {
            position: 480,
            copies: [
                Some(SoundCopy {
                    back: 240,
                    packet: &[5],
                }),
                None,
            ],
            ..packet
        },
        1,
        &mut play,
    );
    audio.push(
        h,
        Sound {
            position: 960,
            ..packet
        },
        2,
        &mut play,
    );
    audio.flush(10_002, &mut play);
    assert_eq!(
        result,
        [
            Some(vec![0, 1, 2]),
            Some(vec![5]),
            Some(vec![1]),
            None,
            Some(vec![1])
        ]
    );
}

#[test]
fn metadata_never_delays_picture_and_is_taken_only_once() {
    let mut video = Video::new(1, 2);
    for i in [1, 0] {
        video.beside(
            PartHead {
                kind: kind::BESIDE,
                ..video_head()
            },
            Beside {
                picture: 1,
                revision: 7,
                piece: i,
                pieces: 2,
                item: item::MOTION,
                bytes: &[i],
            },
        );
    }
    let frame = video.push(video_head(), one(1), &picture(true), 0).unwrap();
    let mut seen = 0;
    for _ in 0..2 {
        video.metadata(&frame, |kind, revision, data| {
            assert_eq!((kind, revision), (item::MOTION, 7));
            assert_eq!(data, [0, 1]);
            seen += 1;
        });
    }
    assert_eq!(seen, 1);
}

#[test]
fn clock_matches_one_question_removes_service_and_extends_sound_wrap() {
    let mut clock = ClockSync::default();
    let base = 1u64 << 32;
    let question = clock.ask(100).unwrap();
    let reply = Clock {
        received_us: base - 5,
        answered_us: base + 5,
        ..question
    };
    clock.answer(reply, 130);
    assert_eq!(clock.rtt_us(), Some(20));
    assert_eq!(clock.sound_us(130, u32::MAX), Some(base - 1));
    clock.answer(reply, 131);
    assert_eq!(clock.rtt_us(), Some(20));
    assert!(clock.ask(250_099).is_none());
    assert!(clock.ask(250_100).is_some());
}

#[test]
fn app_clock_echo_is_distinct_from_the_receiver_time_origin() {
    let mut sync = ClockSync::default();
    let question = sync.probe(100, 9_000_000_000).unwrap();
    let response = Clock {
        asked_us: question.asked_us,
        received_us: 1010,
        answered_us: 1020,
    };
    assert_eq!(question.asked_us, 9_000_000_000);
    assert!(!sync.answer(
        Clock {
            asked_us: 100,
            ..response
        },
        130
    ));
    assert!(sync.answer(response, 130));
    assert_eq!(sync.rtt_us(), Some(20));
    assert_eq!(sync.host_us(150), Some(1050));
    assert!(!sync.answer(response, 131));
}

#[test]
fn epoch_can_restart_picture_numbers_before_or_after_track_changed() {
    for urgent_first in [false, true] {
        let mut video = Video::new(1, 2);
        let old = video_head();
        let new = PartHead { epoch: 3, ..old };
        let key = picture(true);
        assert!(video.push(old, one(64), &key, 0).is_some());
        video.decoded(64);
        assert!(
            video
                .push(old, Shard { data: 2, ..one(65) }, &key[..100], 1)
                .is_none()
        );
        if urgent_first {
            video.change(3);
        }
        let frame = video.push(new, one(1), &key, 2).unwrap();
        assert_eq!((frame.epoch, frame.number), (3, 1));
        assert_eq!(video.state.have, 0);
        video.change(3);
        assert!(video.push(old, one(66), &key, 3).is_none());
        assert!(video.push(new, one(1), &key, 4).is_none());
        assert!(video.push(new, one(2), &picture(false), 5).is_some());
    }
}

#[test]
fn app_and_idle_worker_share_one_clock_limit() {
    let mut sync = ClockSync::default();
    assert!(sync.ask(0).is_some());
    for at in [200_000, 400_000, 600_000] {
        assert!(sync.probe(at, at + 10).is_some());
    }
    assert!(sync.ask(750_000).is_none());
    assert!(sync.probe(800_000, 800_010).is_none());
    assert!(sync.probe(1_000_000, 1_000_010).is_some());
    assert!(sync.ask(1_250_000).is_none());
    assert!(sync.ask(4_000_000).is_some());
}
