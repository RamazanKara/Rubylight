//! The control stream of a background game in its own Windows session: that
//! game's controller, its rumble and the stream's own reports. Whatever would
//! reach the PC's desktop, clipboard, devices or settings is dropped.

use super::super::*;
use super::haptics::{FEEDBACK_CHANNEL, RUMBLE_DATA, feedback_packets};
use super::input::reliable_direct_input_notice;
use super::peer::ControlPeer;
use super::socket::ControlSocket;
use butterpollo_input_policy::input::{
    CONTROLLER_PERMISSION, Input, denied_warning, required_permission,
};
use butterpollo_input_policy::input_policy::Policy;
use butterpollo_session::{direct_input::ReliableInput, workstation::game::pad::Port};

/// Without input for this long, the game's pad lets go of everything.
const SILENCE: Duration = Duration::from_secs(1);

const CONTROLLER_ONLY: &str = "This game runs apart from the PC's desktop and takes one controller. Keyboard, mouse, touch and pen do nothing here.";

/// Where one device's controller goes.
pub(super) struct Seat {
    port: Port,
    rumble: bool,
}

impl Seat {
    fn of(h: &Shared, s: &Session) -> Option<Self> {
        Some(Self {
            port: h.background_games.get()?.port()?,
            rumble: effective_config(h, &s.launch)
                .and_then(|config| Policy::resolve(&config))
                .is_ok_and(|policy| policy.forward_rumble),
        })
    }

    pub(super) fn pass(&self, launch: &str, event: &Input) {
        self.port.input(launch, event);
    }
}

/// Whether this stream may act on a control message. New ones stay out until
/// somebody decides that they can't reach the PC.
pub(super) fn admits(s: &Session, kind: u16) -> bool {
    use butterpollo_media_policy::{clock_sync, host_timing, statistical_fec};
    match kind {
        // The game's worker can repair a lost frame only with a new keyframe.
        0x0301 => {
            s.request_client_keyframe();
            false
        }
        0x0109 | 0x0200 | 0x0206 | 0x0302 | 0x5502 => true,
        rubylight_protocol::input_repeat::INPUT_REPEAT_MESSAGE_TYPE
        | clock_sync::CLOCK_SYNC_MESSAGE_TYPE
        | clock_sync::CAPTURE_CLOCK_REQUEST_MESSAGE_TYPE
        | host_timing::HOST_TIMING_MESSAGE_TYPE
        | statistical_fec::FEC_REPORT_MESSAGE_TYPE => true,
        _ => false,
    }
}

/// Straight to the game's pad. It never waits in the queue that the PC's
/// injector reads.
pub(super) fn input(
    h: &Shared,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    payload: &[u8],
    encrypted: bool,
    legacy_buf: &mut Vec<u8>,
) -> Option<ReliableInput> {
    let event = if encrypted {
        input::decode(payload)
    } else {
        p.legacy
            .open_into(&s.launch.key, payload, legacy_buf)
            .and_then(input::decode)
    }
    .inspect_err(|error| tracing::debug!(%error, "invalid input packet"))
    .ok()?;
    deliver(h, p, s, event)
}

fn deliver(
    h: &Shared,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    event: Input,
) -> Option<ReliableInput> {
    let permission = required_permission(&event);
    if s.access_ended()
        || permission != CONTROLLER_PERMISSION
        || !s.launch.client.allows(permission)
    {
        if p.denied & permission == 0 {
            p.denied |= permission;
            if permission == CONTROLLER_PERMISSION {
                let (code, message) = denied_warning(&event, &s.launch.client.name);
                s.launch.warnings.set(&code, message);
            } else {
                s.launch
                    .warnings
                    .set("background_game_input", CONTROLLER_ONLY);
            }
        }
        return None;
    }
    s.note_input(&event, p.seen);
    if p.isolated.is_none() {
        p.isolated = Seat::of(h, s);
    }
    let seat = p.isolated.as_ref()?;
    let notice = reliable_direct_input_notice(&event);
    match &mut p.pad_taps {
        // A press that came together with its release has to last until the game looks.
        Some(taps) => taps.push(event, p.seen, |event| seat.pass(&s.launch.id, &event)),
        None => seat.pass(&s.launch.id, &event),
    }
    notice
}

/// A device that went quiet holds nothing. What it still repeats when it comes back is news.
fn rest(p: &mut ControlPeer, s: &Session) {
    if let Some(seat) = &p.isolated
        && !p.input_released
        && p.seen.elapsed() >= SILENCE
    {
        seat.port.quiet(&s.launch.id);
        p.let_go();
        p.input_released = true;
    }
}

/// One pass of the control loop for this stream.
pub(super) fn poll(
    h: &Shared,
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Arc<Session>,
) {
    if p.isolated.is_none() {
        p.isolated = Seat::of(h, s);
    }
    rest(p, s);
    let Some(seat) = &p.isolated else { return };
    let Some((id, motors)) = seat.port.rumble(&s.launch.id) else {
        return;
    };
    let allowed = seat.rumble;
    let motors = [motors.low.to_le_bytes(), motors.high.to_le_bytes()].concat();
    for (kind, payload) in feedback_packets(id, RUMBLE_DATA, &motors) {
        if p.rumble.forward(allowed, kind, &payload)
            && let Ok(message) = p.encrypt(s, kind, &payload)
        {
            let _ = host.peer_mut(peer_id).send(
                FEEDBACK_CHANNEL,
                &Packet::new(message, PacketKind::Reliable),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workstation::games::{BackgroundGames, fake::Pad};
    use butterpollo_input_policy::pad_taps::{PadTaps, TAP_HOLD};
    use rubylight_protocol::input_repeat::Sender;
    use std::sync::atomic::AtomicUsize;

    /// A device that streams an isolated game, and the pad of that game.
    fn playing(fixture: &crate::state::test_support::Fixture) -> (Arc<Session>, ControlPeer, Pad) {
        let pad = Pad::plugged();
        let games: Arc<dyn BackgroundGames> = Arc::new(pad.clone());
        assert!(fixture.host.background_games.set(games).is_ok());
        let mut launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        launch.isolated = true;
        launch.options.extensions.input_repeat = true;
        let session = Session::new(launch.clone(), Default::default());
        let mut peer = ControlPeer::new(
            &fixture.host,
            &launch,
            PeerID(0),
            Some(session.clone()),
            &ControlSeqMemory::default(),
        );
        // As `register_direct_input` does for every stream.
        peer.repeat = super::super::input_repeat::PeerRepeat::offered(&session);
        peer.pad_taps = peer.repeat.is_some().then(PadTaps::default);
        pad.bind(&launch.id);
        (session, peer, pad)
    }

    #[test]
    fn a_controller_reaches_the_games_pad_and_never_the_pc() {
        let fixture = crate::state::test_support::Fixture::new();
        let (session, mut peer, pad) = playing(&fixture);
        let press = Input::Controller {
            id: 0,
            active: 1,
            buttons: 0x1000,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4],
        };
        assert!(deliver(&fixture.host, &mut peer, &session, press).is_some());
        assert_eq!(pad.buttons(), 0x1000);
        for other in [
            Input::Relative { x: 5, y: 5 },
            Input::Text("x".into()),
            Input::Keyboard {
                key: 0x41,
                modifiers: 0,
                flags: 0,
                down: true,
            },
        ] {
            assert!(deliver(&fixture.host, &mut peer, &session, other).is_none());
        }
        let warnings = session.launch.warnings.snapshot();
        assert!(warnings.iter().any(|w| w.code == "background_game_input"));
        // Not even a stray event in the PC's queue may make an injector.
        peer.inputs.push(Input::Relative { x: 5, y: 5 });
        let (wake, _keep) = wake_pair().unwrap();
        assert!(!super::super::input::ensure_input_ready(
            &fixture.host,
            &Arc::new(wake),
            &mut peer,
            &session,
        ));
        assert!(peer.injector.is_none() && peer.inputs.is_empty());
    }

    #[test]
    fn a_device_without_controller_permission_moves_nothing() {
        let fixture = crate::state::test_support::Fixture::new();
        let (session, mut peer, pad) = playing(&fixture);
        let mut launch = session.launch.clone();
        launch.client.perm = !CONTROLLER_PERMISSION;
        let session = Session::new(launch, Default::default());
        let press = Input::Controller {
            id: 0,
            active: 1,
            buttons: 0x1000,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4],
        };
        assert!(deliver(&fixture.host, &mut peer, &session, press).is_none());
        assert_eq!(pad.buttons(), 0);
    }

    #[test]
    fn nothing_that_reaches_the_pc_gets_through() {
        let fixture = crate::state::test_support::Fixture::new();
        let session = fixture.session(fixture.client(u32::MAX), Role::Stream);
        // Clipboard, cursor, text focus, keyboard layout, quick suspend,
        // party audio, phase lock, server commands, link notices.
        for kind in [
            0x3001u16, 0x3002, 0x5508, 0x5538, 0x553b, 0x553e, 0x5548, 0x554b, 0x554c, 0x5601,
            0x5602, 0x5505,
        ] {
            assert!(!admits(&session, kind), "{kind:#x}");
        }
        for kind in [0x0109, 0x0200, 0x0206, 0x0302, 0x5554] {
            assert!(admits(&session, kind), "{kind:#x}");
        }
    }

    #[test]
    fn a_game_apart_is_offered_no_message_that_it_drops() {
        let fixture = crate::state::test_support::Fixture::new();
        fixture
            .host
            .vdisplay_second_size
            .store(true, Ordering::Release);
        let mut launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        launch.options.extensions.clipboard_sync = true;
        launch.options.extensions.party_audio = true;
        launch.options.extensions.motion_cover = true;
        launch.options.extensions.launch_curtain = true;
        launch.options.extensions.input_repeat = true;
        launch.options.rate_change = butterpollo_media_policy::extensions::LaunchSwitch::On;
        let offered = |launch: &Launch| {
            let config = effective_config(&fixture.host, launch).unwrap();
            crate::extensions::stream_offered(&fixture.host, &config, 0, launch).control_ids()
        };
        let clipboard = rubylight_protocol::clipboard_sync::CLIPBOARD_SYNC_MESSAGE_TYPE;
        assert!(offered(&launch).contains(&clipboard));
        launch.isolated = true;
        let session = Session::new(launch.clone(), Default::default());
        let ids = offered(&launch);
        assert!(ids.contains(&rubylight_protocol::input_repeat::INPUT_REPEAT_MESSAGE_TYPE));
        for id in ids {
            assert!(admits(&session, id), "{id:#x}");
        }
    }

    /// The game's worker writes nothing else, and refuses the stream that asks for it.
    #[test]
    fn a_game_apart_is_offered_only_the_hdr_and_sound_its_worker_writes() {
        use rubylight_protocol::{audio_ext, hdr};
        let fixture = crate::state::test_support::Fixture::new();
        // HEVC and AV1 with ten bits, which this host can also send as HLG.
        fixture.host.codecs.store(0x3_0301, Ordering::Release);
        let mut launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        let offered = |launch: &Launch| {
            let config = effective_config(&fixture.host, launch).unwrap();
            let dolby = audio_ext::CODEC_AC3 | audio_ext::CODEC_EAC3;
            crate::extensions::stream_offered(&fixture.host, &config, dolby, launch)
        };
        let usual = offered(&launch);
        // A Mac host offers neither, and has no such games.
        if !cfg!(target_os = "macos") {
            assert_ne!(usual.hdr_formats & !hdr::PQ, 0);
            assert_ne!(usual.audio_codecs, 0);
        }
        launch.isolated = true;
        let game = offered(&launch);
        assert_eq!(game.hdr_formats, usual.hdr_formats & hdr::PQ);
        assert_eq!(game.audio_codecs, 0);
        // The same field offers repeated packets on a bad connection, which Opus can use.
        assert!(game.hires_pcm.is_some());
    }

    /// The first controller's packet, as a device sends it.
    fn controller(buttons: u16, stick: i16) -> [u8; 34] {
        let mut packet = [0; 34];
        packet[..5].copy_from_slice(&[0, 0, 0, 30, 12]);
        packet[12] = 1;
        packet[16..18].copy_from_slice(&buttons.to_le_bytes());
        packet[20..22].copy_from_slice(&stick.to_le_bytes());
        packet
    }

    #[test]
    fn a_press_that_came_with_its_release_lasts_until_the_game_looks() {
        let fixture = crate::state::test_support::Fixture::new();
        let (session, mut peer, pad) = playing(&fixture);
        let (mut device, mut body) = (Sender::default(), Vec::new());
        for buttons in [0x1000, 0] {
            assert!(device.transition(0x10, &controller(buttons, 0), &mut Vec::new()));
        }
        assert!(device.write(1, &mut body));
        super::super::input_repeat::take_datagram(&fixture.host, 1, &mut peer, &session, 1, &body);
        assert_eq!(pad.buttons(), 0x1000);
        peer.pass_due_taps(Instant::now() + TAP_HOLD);
        assert_eq!(pad.buttons(), 0);
        assert!(peer.inputs.is_empty());
    }

    #[test]
    fn a_held_stick_moves_again_after_a_silence() {
        let fixture = crate::state::test_support::Fixture::new();
        let (session, mut peer, pad) = playing(&fixture);
        let mut device = Sender::default();
        assert!(device.state(0x10, &controller(0, 16_000), true));
        let mut repeats = 0;
        let mut repeat = |peer: &mut ControlPeer| {
            repeats += 1;
            let mut body = Vec::new();
            assert!(device.write(repeats, &mut body));
            super::super::input_repeat::take_datagram(
                &fixture.host,
                1,
                peer,
                &session,
                repeats,
                &body,
            );
            peer.input_released = false;
        };
        repeat(&mut peer);
        assert_eq!(pad.sticks()[0], 16_000);
        peer.seen = Instant::now().checked_sub(SILENCE).unwrap();
        rest(&mut peer, &session);
        assert_eq!(pad.sticks()[0], 0);
        repeat(&mut peer);
        assert_eq!(pad.sticks()[0], 16_000);
    }

    #[test]
    fn the_session_thread_hands_over_before_it_touches_the_pc() {
        let fixture = crate::state::test_support::Fixture::new();
        let (session, _peer, pad) = playing(&fixture);
        let media = Media::loopback().unwrap();
        let run = |session: &Arc<Session>| {
            media
                .spawn_session(&fixture.host, session)
                .unwrap()
                .join()
                .unwrap();
        };
        run(&session);
        assert_eq!(pad.streamed(), std::slice::from_ref(&session.launch.id));
        assert!(session.stopping() && !session.failed());
        // Without a provider the stream fails. It never falls back to the PC.
        fixture.host.background_games.take();
        let session = Session::new(session.launch.clone(), Default::default());
        run(&session);
        assert!(session.failed());
        assert_eq!(pad.streamed().len(), 1);
        assert!(!session.monitor_switch_eligible.load(Ordering::Acquire));
        assert_eq!(session.stats.frames.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_pc_stays_awake_exactly_as_long_as_a_device_plays() {
        let fixture = crate::state::test_support::Fixture::new();
        let power = crate::wake::fake::Fake::new();
        fixture.host.wake.set_power(power.clone());
        let (session, _peer, pad) = playing(&fixture);
        let (held, seen) = (power.held.clone(), Arc::new(AtomicUsize::new(0)));
        let during = seen.clone();
        pad.while_playing(move || during.store(held.load(Ordering::SeqCst), Ordering::SeqCst));
        let media = Media::loopback().unwrap();
        for played in 1..3 {
            let session = Session::new(session.launch.clone(), Default::default());
            let thread = media.spawn_session(&fixture.host, &session).unwrap();
            thread.join().unwrap();
            assert_eq!(seen.swap(0, Ordering::SeqCst), 1);
            assert_eq!(power.held.load(Ordering::SeqCst), 0);
            assert_eq!(power.holds.load(Ordering::SeqCst), played);
        }
    }

    #[test]
    fn a_reported_loss_asks_the_game_for_a_keyframe() {
        let fixture = crate::state::test_support::Fixture::new();
        let session = fixture.session(fixture.client(u32::MAX), Role::Stream);
        session.idr.store(false, Ordering::Release);
        assert!(!admits(&session, 0x0301));
        assert!(session.idr.load(Ordering::Acquire));
        assert!(!session.invalidation_pending.load(Ordering::Acquire));
    }
}
