//! A synthetic approved game uses the regular encrypted game video packets
//! over loopback UDP. No Work subscription or monitor stream participates.

#[path = "game/audio.rs"]
mod audio;
#[path = "game/desk.rs"]
mod desk;
pub(super) use audio::{steady_sound, troubled_sound};

pub(super) const LOSS_DURING_AUDIO: u8 = 67;
pub(super) const LOSS_DURING_VIDEO: u8 = 68;
pub(super) const LOSS_AFTER_AUDIO: u8 = 69;
pub(super) const LATE_AUDIO: u8 = 70;
pub(super) const SKIPPED_AUDIO: u8 = 71;
/// Slow to open, fails once, dies after a few packets, and then plays on.
pub(super) const TROUBLED_SOUND: u8 = 72;
/// A game that plays all the time, on a worker that takes 20 ms for each answer.
pub(super) const SLOW_ANSWERS: u8 = 74;
/// The graphics card starts no encoder.
pub(super) const NO_ENCODER: u8 = 73;

/// A game whose worker says when there is a new picture.
pub(super) const ANNOUNCES: u8 = 75;
/// It draws the next one when the host has asked for sound this many times. That is every 39 ms,
/// or later if a busy PC lets the host wait, but always after the stream's turn for a picture.
pub(super) const QUESTIONS_A_PICTURE: u32 = 3;

/// A controller was connected at the PC after the first pictures.
pub(super) const NEW_CONTROLLER: u8 = 76;

/// Whether the fake worker shows a game. Every marker above is one with its own trouble.
pub(super) fn is_game(marker: u8) -> bool {
    marker == 66 || (LOSS_DURING_AUDIO..=NEW_CONTROLLER).contains(&marker)
}

// First stereo packet from libopus in restricted low-delay mode, 48 kHz,
// 96 kbit/s CBR. Left channel 880 Hz, right channel 440 Hz.
pub(super) fn tone(packet_ms: u8) -> Vec<u8> {
    hex::decode(match packet_ms {
        5 => concat!(
            "ec734f9f0f911c834abd534ab0fc23ab05f51a1f687714cbb7b1f8ad766064067e1af11b9e620173",
            "6af649e59b58ba15e6ac3e8182dd4c07a546945e",
        ),
        10 => concat!(
            "f47e0c70db0b8b89ced0754dbc23a6812678b3eccda2d546348bd7fc1015bcdbda8b28c3bf6c29fb",
            "d3166b88d6abe3601c22b297b8f88fcc66a23fd99906781d22d4faaa2bd7167ce4272e42e006c1da",
            "67799b17751c2618268b80ba87c964c244725b69760873e47005c6e59d0a2dd678489392b8cecd5e",
        ),
        20 => concat!(
            "fcb41aa7e5b8e6ae5a706b1758b161190919c6d5895bfc13fde8fbd55f7bf2b4538443b50a3127b5",
            "e11b50a0731c784520fbb83830184d49def07fd11ffd43814cec027e46fc95cbb5ad236be9f7a9dc",
            "89f800907c6d4c06ba6eef2e861d541b552705d6e4527da7709ec956cc58cc6675482be780650bfe",
            "60b48da41f8e4524307b1edd6fe16b3807acdeb2381074778346b715a555116f65ebecf0f468c68a",
            "af9e23f0d9c896fe9e00b96127ce16841c3a95f31aa2f0c0c97da2397a9e111db663350eb996deb8",
            "4a53c931cba40d3acd1b3e3e9b39bbd22d1d0d4add24bfb17b576bb131664697c190d43c5416fd6c",
        ),
        _ => panic!("unexpected game audio duration"),
    })
    .unwrap()
}

use super::super::super::{FrameType, Loopback};
use super::*;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_session::{
    nucleus::mode::{Mode, parse},
    session::{Launch, Role as GameRole, Session, Transport},
    state::Client,
};
use host::game::Game;
use nightjar_core::sdp::{self, SdpParams, StreamConfig};

fn launch() -> Launch {
    Launch {
        id: "game".into(),
        client: Client {
            name: "fixture".into(),
            cert: String::new(),
            uuid: "device".into(),
            perm: u32::MAX,
            enabled: true,
            extra: Default::default(),
        },
        peer: "127.0.0.1".parse().unwrap(),
        app_id: 45,
        background: Some(true),
        key: [1; 16],
        key_id: 1,
        ping: "ping".into(),
        connect_data: 1,
        role: GameRole::Stream,
        created: Instant::now(),
        rtsp_encrypted: true,
        rtsp_counter: Arc::new(AtomicU32::new(1)),
        rtsp_received: Default::default(),
        timeline: Default::default(),
        preparation: Default::default(),
        limiter_policy: Default::default(),
        vrr_requested: false,
        host_audio: false,
        requested_size: None,
        requested_rate: 0,
        options: Default::default(),
        curtain: Default::default(),
        audio_preparation: Default::default(),
        preparing: Default::default(),
        transport: Default::default(),
        roaming_offered: Default::default(),
        claimed_until: None,
        nucleus: None,
        isolated: false,
        held: None,
        warnings: Default::default(),
    }
}

/// What the host reads from Nightjar's own ANNOUNCE. A format written by hand hid that a
/// native connection never asks for whole pictures, and no background game had a picture.
fn announced() -> Negotiated {
    announced_as(sdp::VIDEO_FORMAT_H264, 0, 0)
}

/// The same with another codec, for a device that wants `hdr_format` of the `offered` ones.
fn announced_as(video_format: u32, hdr_format: u8, offered: u8) -> Negotiated {
    let config = StreamConfig {
        width: 1280,
        height: 720,
        fps: 60,
        // A fifth of it is for FEC.
        bitrate_kbps: 7500,
        encryption_flags: sdp::ENCFLG_ALL,
        prefer_chacha20: Some(false),
        ..Default::default()
    };
    let encryption = sdp::SS_ENC_CONTROL_V2 | sdp::SS_ENC_VIDEO | sdp::SS_ENC_AUDIO;
    let announce = sdp::generate(&SdpParams {
        config: &config,
        app_version: [7, 1, 431, -1],
        address: "127.0.0.1".parse().unwrap(),
        video_port: 47998,
        negotiated_video_format: video_format,
        video_capabilities: 0,
        encryption_supported: encryption,
        encryption_requested: encryption,
        mic_port: 0,
        mic_single_pkcs7: false,
        high_quality_surround_supported: false,
        pyrowave_records_enabled: false,
        hdr_format,
        hdr_formats_offered: offered,
        packed_hdr10_plus_offered: false,
        audio_codec: 0,
        audio_codecs_offered: 0,
        audio_codec_accept: None,
        video_fec_percentage: None,
        max_video_packet: 0,
        capture_timing: true,
        host_control_messages: &[],
        host_feature_flags: 0,
        fec_gf16_offered: false,
        wifi_keepawake_offered: false,
        hires_pcm_offered: None,
        cipher_mask_offered: rubylight_protocol::session_cipher::MASK_AEAD_AUDIO_MIC,
    });
    let n = Negotiated::from_sdp(announce.text.as_bytes()).unwrap();
    assert_eq!((n.width, n.height, n.bitrate_kbps), (1280, 720, 6000));
    assert!(n.audio_aead && !n.whole_frames);
    n
}

fn config() -> Negotiated {
    Negotiated {
        packet_size: 1392,
        encryption: 2,
        audio_aead: false,
        ..announced()
    }
}

pub(super) fn session() -> Arc<Session> {
    Session::new(launch(), config())
}

fn receive(wire: &mut Loopback, packets: &[Vec<u8>], number: u32, idr: bool) -> Vec<u8> {
    assert!(!packets.is_empty());
    let mut events = Vec::new();
    for packet in packets {
        wire.receive(packet, &mut events);
    }
    let mut frames = events.into_iter().filter_map(|event| match event {
        VideoEvent::Frame(frame) => Some(frame),
        _ => None,
    });
    let frame = frames.next().expect("game frame");
    assert!(frames.next().is_none());
    assert_eq!(frame.number, number);
    assert_eq!(frame.frame_type == FrameType::Idr, idr);
    wire.sender.frame += 1;
    frame.data().to_owned()
}

/// The worker takes every codec and depth a background game is offered. A device that would
/// rather have Dolby Vision, HLG or PyroWave gets standard HDR in HEVC, and none is refused.
#[test]
fn background_game_worker_takes_whatever_a_device_makes_of_the_offer() {
    use host::presentation::feed::video::WindowFormat;
    use nightjar_core::rtsp::DescribeInfo;
    use rubylight_protocol::hdr;
    let fits = |mut n: Negotiated| {
        n.whole_frames = true;
        WindowFormat::from_negotiated(&n, (0, 0), (1280, 720), 96).is_ok()
    };
    let ten_bit = [sdp::VIDEO_FORMAT_H265_MAIN10, sdp::VIDEO_FORMAT_AV1_MAIN10];
    for format in [
        sdp::VIDEO_FORMAT_H264,
        sdp::VIDEO_FORMAT_H265,
        sdp::VIDEO_FORMAT_AV1_MAIN8,
        ten_bit[0],
        ten_bit[1],
    ] {
        for wanted in [0, hdr::PQ, hdr::HLG, hdr::DV_81, hdr::DV_101] {
            let n = announced_as(format, wanted, hdr::PQ);
            assert!(fits(n), "{format:#x} {wanted}");
        }
    }
    // What the ordinary offer would lead to, so the narrow one is needed.
    assert!(!fits(announced_as(ten_bit[0], hdr::DV_81, hdr::ALL)));
    assert!(!fits(announced_as(ten_bit[0], hdr::HLG, hdr::ALL)));

    let describe = |pyrowave| {
        let (hevc, av1, mic) = (true, true, false);
        DescribeInfo::parse(&butterpollo_media_policy::rtsp::describe_with_options(
            0, 7, 7, hevc, av1, pyrowave, mic, true, true, true,
        ))
    };
    let device = sdp::VIDEO_FORMAT_H264
        | sdp::VIDEO_FORMAT_H265
        | sdp::VIDEO_FORMAT_H265_MAIN10
        | sdp::VIDEO_FORMAT_PYROWAVE
        | sdp::VIDEO_FORMAT_PYROWAVE_MAIN10;
    let picks = |pyrowave| describe(pyrowave).select_video_format(device, u32::MAX);
    assert_eq!(picks(true), sdp::VIDEO_FORMAT_PYROWAVE_MAIN10);
    assert_eq!(picks(false), sdp::VIDEO_FORMAT_H265_MAIN10);
}

/// One look at the time the window names itself.
#[track_caller]
fn poll_due(
    window: &mut host::game::GameWindow<
        impl WindowSource<Encoded = host::presentation::bridge::AccessUnit>,
    >,
    host: &mut super::super::TestHost,
    send: impl FnOnce(&[Vec<u8>]) -> bool,
) -> Result<bool, host::provider::CoordinatorError> {
    let due = window.next_due().unwrap();
    window.poll(host, due, send)
}

// A pre-join capture, or a worker still encoding, must emit no packets.
fn expect_wait(
    window: &mut host::game::GameWindow<
        impl WindowSource<Encoded = host::presentation::bridge::AccessUnit>,
    >,
    host: &mut super::super::TestHost,
) {
    assert!(!poll_due(window, host, |_| panic!("unexpected batch")).unwrap());
}

#[test]
fn background_game_uses_only_the_approved_window_and_stops_on_withdrawal() {
    let (calls, mut host, device, session) = connected();
    let owner = &session.attachment;
    let default = parse("").unwrap();
    assert!(Game::select(Mode::Nucleus, &device.device, 45).is_none());
    assert!(Game::select(default, &device.device, 0).is_none());
    let game = Game::select(default, &device.device, 45).unwrap();
    assert!(
        Game::select(default, "another", 45)
            .unwrap()
            .launch(&mut host, owner, || true)
            .is_err()
    );
    assert!(
        Game::select(default, &device.device, 46)
            .unwrap()
            .launch(&mut host, owner, || true)
            .is_err()
    );
    assert!(
        game.launch(&mut host, owner, || calls.media.preparations.load(SeqCst)
            == 0)
            .is_err()
    );
    assert_eq!(calls.media.starts.load(SeqCst), 0);
    assert_eq!(calls.media.cancellations.load(SeqCst), 1);
    game.launch(&mut host, owner, || true).unwrap();
    let active = Arc::new(AtomicBool::new(true));
    let check = active.clone();
    let stream = self::session();
    let mut window = game
        .open(&mut host, owner, &stream, 1392, move || check.load(SeqCst))
        .unwrap();
    // A second sender cannot reset the initial packet sequence under this key.
    assert!(game.open(&mut host, owner, &stream, 1392, || true).is_err());
    // The worker still has a pre-join image. Never send it.
    expect_wait(&mut window, &mut host);
    let mut wire = Loopback::new();
    for number in 1..=2 {
        expect_wait(&mut window, &mut host);
        assert!(
            poll_due(&mut window, &mut host, |packets| {
                assert_eq!(receive(&mut wire, packets, number, true)[512], 66);
                true
            })
            .unwrap()
        );
        stream.idr.store(true, SeqCst);
    }
    expect_wait(&mut window, &mut host);
    // Withdraw after submission but before receiving the encoded picture.
    active.store(false, SeqCst);
    assert!(poll_due(&mut window, &mut host, |_| panic!()).is_err());
    active.store(true, SeqCst);
    assert!(window.next_due().is_err());
    assert_eq!(calls.media.starts.load(SeqCst), 1);
    assert!(!calls.signed_out.load(SeqCst));
}

/// Windows draws less often than the stream may send, so nearly every picture comes after its
/// turn. The loop has to hear of it: resting until the next look would leave a few a second. It
/// asks for sound in between, whose answers cross the worker's word. Every picture carries its
/// number, so the ones that nobody took show, however slow the PC is.
#[test]
fn a_game_that_draws_less_often_than_its_stream_loses_no_picture() {
    let (calls, mut host, device, live) = connected();
    *calls.media.game_marker.lock().unwrap() = Some(ANNOUNCES);
    let owner = &live.attachment;
    let game = Game::select(Mode::Workstation, &device.device, 45).unwrap();
    game.launch(&mut host, owner, || true).unwrap();
    let session = Session::new(launch(), audio::negotiated());
    let mut window = game
        .open(&mut host, owner, &session, 1392, || true)
        .unwrap();
    let mut wire = Loopback::new();
    // As the host's loop: it sends sound, then a picture if one is due, or rests a moment.
    let start = Instant::now();
    let (mut asked, mut heard, mut taken) = (0, 0, Vec::<u32>::new());
    while asked < 30 * QUESTIONS_A_PICTURE {
        let now = Instant::now();
        assert!(now - start < Duration::from_secs(40), "{asked}: {taken:?}");
        if !taken.is_empty() && window.sound_due() <= now {
            asked += 1;
            heard += u32::from(window.poll_audio(&mut host, |_| true).unwrap());
        }
        if window.next_due().unwrap() <= now {
            let send = |packets: &[Vec<u8>]| {
                let first = taken.is_empty();
                let picture = receive(&mut wire, packets, taken.len() as u32 + 1, first);
                let number = picture[FRAME_LEN - 4..FRAME_LEN].try_into().unwrap();
                taken.push(u32::from_le_bytes(number));
                true
            };
            window.poll(&mut host, now, send).unwrap();
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let drawn = taken[taken.len() - 1] - taken[0] + 1;
    assert!(drawn >= 25, "{drawn} drawn: {taken:?}");
    // One may go when the worker is held up over two questions.
    let lost = drawn - taken.len() as u32;
    assert!(lost <= drawn / 10, "{lost} of {drawn} lost: {taken:?}");
    assert!(heard > 10, "{heard} times sound of {asked}");
}

#[test]
fn background_game_rejects_mismatched_launch_and_media_before_delivery() {
    let (calls, mut host, device, live) = connected();
    let owner = &live.attachment;
    let game = Game::select(Mode::Workstation, &device.device, 45).unwrap();
    game.launch(&mut host, owner, || true).unwrap();
    let invalid: &[fn(&mut Launch)] = &[
        |l| l.client.uuid = "other".into(),
        |l| l.client.enabled = false,
        |l| l.client.perm = 0,
        |l| l.app_id = 46,
        |l| l.background = None,
        |l| l.background = Some(false),
        |l| l.host_audio = true,
        |l| l.transport = Transport::WebRtc,
    ];
    for change in invalid {
        let mut launch = launch();
        change(&mut launch);
        let stream = Session::new(launch, config());
        assert!(game.open(&mut host, owner, &stream, 1392, || true).is_err());
    }
    let plaintext = Negotiated {
        encryption: 0,
        ..config()
    };
    assert!(
        game.open(
            &mut host,
            owner,
            &Session::new(launch(), plaintext),
            1392,
            || true
        )
        .is_err()
    );
    for mtu in [0, 255, 1393] {
        assert!(
            game.open(&mut host, owner, &session(), mtu, || true)
                .is_err()
        );
    }
    assert_eq!(calls.media.selections.load(SeqCst), 0);
    for changed in [
        Negotiated {
            width: 1920,
            ..config()
        },
        Negotiated {
            bitrate_kbps: 7000,
            ..config()
        },
        Negotiated {
            fps: 90,
            rate_millihz: 90_000,
            ..config()
        },
        Negotiated {
            codec: 1,
            ..config()
        },
    ] {
        let stream = Session::new(launch(), changed);
        assert!(game.open(&mut host, owner, &stream, 1392, || true).is_err());
    }
    assert_eq!(calls.media.pictures.load(SeqCst), 0);
    assert_eq!(calls.media.starts.load(SeqCst), 1);
}

#[test]
fn background_game_disconnect_and_resume_preserve_only_the_running_game() {
    let (calls, mut host, device, live) = connected();
    let owner = &live.attachment;
    let game = Game::select(Mode::Workstation, &device.device, 45).unwrap();
    game.launch(&mut host, owner, || true).unwrap();
    let stream = session();
    let mut old = game.open(&mut host, owner, &stream, 1392, || true).unwrap();
    expect_wait(&mut old, &mut host);
    // The worker still has a pre-join image. Never send it.
    expect_wait(&mut old, &mut host);
    host.detach().unwrap();
    let next = host
        .resume(AttachRequest {
            device,
            role: host::Role::Control,
            path: host::AccessPath::Lan,
            presentation: owner.presentation,
        })
        .unwrap()
        .attachment;
    assert!(poll_due(&mut old, &mut host, |_| panic!()).is_err());
    assert!(old.next_due().is_err());
    assert!(game.open(&mut host, &next, &stream, 1392, || true).is_err());
    let mut request = launch();
    request.key = [2; 16];
    let resumed = Session::new(request, config());
    let mut fresh = game
        .open(&mut host, &next, &resumed, 1392, || true)
        .unwrap();
    let mut wire = Loopback::new();
    // The worker still has a pre-join image. Never send it.
    expect_wait(&mut fresh, &mut host);
    wire.receiver = video_receiver(resumed.launch.key);
    expect_wait(&mut fresh, &mut host);
    assert!(
        poll_due(&mut fresh, &mut host, |packets| {
            assert_eq!(receive(&mut wire, packets, 1, true)[512], 66);
            true
        })
        .unwrap()
    );
    resumed.idr.store(true, SeqCst);
    expect_wait(&mut fresh, &mut host);
    resumed.stop();
    assert!(poll_due(&mut fresh, &mut host, |_| panic!()).is_err());
    assert_eq!(calls.media.starts.load(SeqCst), 1);
    assert!(!calls.signed_out.load(SeqCst));
}

#[test]
fn background_game_lost_batch_requests_idr_and_interrupted_delivery_stays_closed() {
    for roam in [false, true] {
        let (calls, mut host, device, live) = connected();
        let game = Game::select(Mode::Workstation, &device.device, 45).unwrap();
        game.launch(&mut host, &live.attachment, || true).unwrap();
        let stream = session();
        let check_stream = stream.clone();
        let observed = calls.clone();
        let triggered = std::sync::atomic::AtomicBool::new(false);
        let mut window = game
            .open(&mut host, &live.attachment, &stream, 1392, move || {
                // The approved worker emits three fragments per picture. Change
                // the route only on the first recheck after picture three.
                if observed.media.pictures.load(SeqCst) == 9 && !triggered.swap(true, SeqCst) {
                    if roam {
                        check_stream.roamed(check_stream.launch.peer, Instant::now());
                    } else {
                        check_stream.stop();
                    }
                }
                true
            })
            .unwrap();
        expect_wait(&mut window, &mut host);
        expect_wait(&mut window, &mut host);
        let mut lost = false;
        assert!(
            !poll_due(&mut window, &mut host, |packets| {
                assert!(!packets.is_empty());
                lost = true;
                false
            })
            .unwrap()
        );
        assert!(lost && !stream.idr.load(SeqCst));
        // No IDR request from the client. A dropped batch alone triggers one.
        expect_wait(&mut window, &mut host);
        let mut wire = Loopback::new();
        assert!(
            poll_due(&mut window, &mut host, |packets| {
                assert_eq!(receive(&mut wire, packets, 2, true)[512], 66);
                true
            })
            .unwrap()
        );
        stream.idr.store(true, SeqCst);
        expect_wait(&mut window, &mut host);
        assert!(
            poll_due(&mut window, &mut host, |_| panic!(
                "sent to a retired session"
            ))
            .is_err()
        );
        assert_eq!(calls.media.pictures.load(SeqCst), 9);
        assert_eq!(stream.roams(), u32::from(roam));
        assert_eq!(stream.stopping(), !roam);
        assert!(window.next_due().is_err());
    }
}

#[test]
#[ignore = "requires local ffmpeg with libx264"]
fn software_decoded_pixels_background_game_reaches_the_normal_game_receiver() {
    let (calls, mut host, device, live) = connected();
    *calls.media.game_marker.lock().unwrap() = Some(120);
    let game = Game::select(Mode::Workstation, &device.device, 45).unwrap();
    game.launch(&mut host, &live.attachment, || true).unwrap();
    let stream = session();
    let mut window = game
        .open(&mut host, &live.attachment, &stream, 1392, || true)
        .unwrap();
    // The worker still has a pre-join image. Never send it.
    expect_wait(&mut window, &mut host);
    let mut wire = Loopback::new();
    let mut data = vec![];
    for frame in 1..=2 {
        assert!(
            poll_due(&mut window, &mut host, |packets| {
                data.extend(receive(&mut wire, packets, frame, frame == 1));
                video::check_pixels(&data, frame, [255, 0, 0]);
                true
            })
            .unwrap()
        );
    }
}
