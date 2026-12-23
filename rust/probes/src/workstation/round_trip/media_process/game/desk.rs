//! The whole life of a background game on the real coordinator and worker
//! protocol. Only Windows, the pad and the pictures are stand-ins.

use super::super::super::Worker as DesktopWorker;
use super::*;
use butterpollo_media_policy::workstation::playback::PLAYBACK_FENCE_BOUND;
use host::{
    game::{
        desk::{Reel, Seen, SessionDesk, Speakers, Stand},
        play::{Lease, Pads, Plays, Stage, Step, Want},
        refusal::{End, Refusal},
    },
    provider::ProviderSession,
};

struct Place {
    calls: Arc<Calls>,
    exits: Arc<AtomicBool>,
}

impl Stand for Place {
    type Launcher = Platform;
    type Worker = DesktopWorker;
    fn provide(&mut self, _: u64, want: &Want) -> Result<(Platform, DesktopWorker), Refusal> {
        assert_eq!(want.app, 45);
        let worker = DesktopWorker {
            calls: self.calls.clone(),
            sample: 0,
            sequence: 0,
            proof: None,
        };
        Ok((Platform(self.calls.clone()), worker))
    }
    fn ready(&mut self, session: &ProviderSession) -> Result<(), ProviderError> {
        assert_eq!(session.identity.session_id, 2);
        assert_eq!(self.calls.media.starts.load(SeqCst), 0);
        Ok(())
    }
    fn look(&mut self, _: &ProviderSession, app: u32) -> Result<Seen, ProviderError> {
        let running = self.calls.media.offers.lock().unwrap();
        let gone = self.exits.load(SeqCst) || running.0.target(app.into()).is_none();
        Ok(if gone { Seen::Gone } else { Seen::Ready })
    }
    fn program(&self) -> String {
        "game.exe".into()
    }
    fn format(&mut self, _: &ProviderSession, _: u32, n: &Negotiated) -> Result<(), ProviderError> {
        assert_eq!((n.width, n.height), (1280, 720));
        Ok(())
    }
    fn gone(&mut self, _: u64) -> bool {
        self.calls.connected.load(SeqCst) == 0 || self.calls.signed_out.load(SeqCst)
    }
}

struct Pad {
    calls: Arc<Calls>,
    at: Option<Stage>,
    refuse: Option<Refusal>,
}

impl Pads for Pad {
    fn plug(&mut self, at: Stage) -> Result<(), Refusal> {
        // The worker has to find the pad when it first looks.
        assert!(!self.calls.media.provisioned.load(SeqCst));
        assert_eq!(self.calls.bound.load(SeqCst), 0);
        if let Some(refusal) = self.refuse {
            // No worker will follow, which the fixture's sign-out expects.
            self.calls.helper_stopped.store(true, SeqCst);
            return Err(refusal);
        }
        self.at = Some(at);
        Ok(())
    }
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        assert_eq!(self.at, Some(at));
        assert_eq!(at.session, 2);
        Ok(Lease::new(at, 1))
    }
    fn current(&mut self, _: Lease) -> bool {
        self.at.is_some()
    }
    fn release(&mut self) {}
    fn unplug(&mut self) {
        // The pad must not outlive its session.
        assert!(self.at.is_none() || !self.calls.signed_out.load(SeqCst));
        self.at = None;
    }
}

struct Test {
    calls: Arc<Calls>,
    exits: Arc<AtomicBool>,
    plays: Plays<SessionDesk<Place>, Speakers, Pad>,
}

impl Test {
    fn new(refuse: Option<Refusal>) -> Self {
        let calls = Arc::new(Calls::default());
        let exits = Arc::new(AtomicBool::new(false));
        let desk = SessionDesk::new(Place {
            calls: calls.clone(),
            exits: exits.clone(),
        });
        let speakers = desk.speakers();
        let pads = Pad {
            calls: calls.clone(),
            at: None,
            refuse,
        };
        Self {
            plays: Plays::new(desk, speakers, pads),
            calls,
            exits,
        }
    }

    fn launch(&mut self, id: &str) -> Result<(), Refusal> {
        let want = Want {
            device: "device".into(),
            app: 45,
        };
        self.plays.launch(want, id, &|| true)
    }

    /// One picture and one sound packet of a stream with its own key.
    fn stream(&mut self, id: &str, key: [u8; 16]) -> Box<dyn Reel> {
        let (at, pass) = self.plays.attach(id).unwrap();
        let mut launch = launch();
        (launch.id, launch.key) = (id.into(), key);
        let session = Session::new(
            launch,
            Negotiated {
                encryption: 6,
                audio_aead: true,
                ..config()
            },
        );
        let desk = self.plays.desk();
        let mut reel = desk.stream(at, &session, 1392, pass).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let mut packets = Vec::new();
        while packets.is_empty() {
            assert!(Instant::now() < until, "no picture");
            let due = reel.due().unwrap();
            reel.picture(due, &mut packets).unwrap();
        }
        let mut wire = Loopback::new();
        wire.receiver = video_receiver(key);
        let marker = self.calls.media.game_marker.lock().unwrap().unwrap_or(66);
        assert_eq!(receive(&mut wire, &packets, 1, true)[512], marker);
        packets.clear();
        while packets.is_empty() {
            assert!(Instant::now() < until, "no sound");
            reel.sound(&mut packets).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        reel
    }

    /// Past the time one look at the session and its routes is good for.
    fn tick(&mut self) {
        std::thread::sleep(PLAYBACK_FENCE_BOUND + Duration::from_millis(20));
        self.plays.tick();
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(line)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn late_sound_is_logged_once_per_stream_with_the_games_program() {
    use tracing_subscriber::util::SubscriberInitExt;
    let mut test = Test::new(None);
    // Two packets in a row come too late.
    *test.calls.media.game_marker.lock().unwrap() = Some(LATE_AUDIO);
    test.launch("one").unwrap();
    let log = Log::default();
    let writer = log.clone();
    let listening = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish()
        .set_default();
    let _reel = test.stream("one", [1; 16]);
    drop(listening);
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<_> = log.lines().filter(|l| l.contains("late sound")).collect();
    let [line] = lines[..] else { panic!("{log}") };
    assert!(line.contains(r#"program="game.exe""#), "{line}");
    let late = line.split("late_ms=").nth(1).unwrap();
    assert!(late.parse::<u64>().unwrap() >= 60, "{line}");
}

#[test]
fn background_game_opens_plays_pauses_returns_and_closes_its_session() {
    let mut test = Test::new(None);
    test.launch("one").unwrap();
    assert_eq!(test.calls.media.starts.load(SeqCst), 1);
    let mut first = test.stream("one", [1; 16]);
    test.tick();
    assert_eq!(test.plays.detach("one"), End::Left);
    let late = first.picture(Instant::now(), &mut Vec::new());
    assert!(late.is_err(), "a picture after the end");
    drop(first);
    test.tick();
    assert_eq!(test.plays.status().unwrap().step, Step::Paused);

    test.launch("two").unwrap();
    drop(test.stream("two", [2; 16]));
    assert_eq!(test.calls.media.starts.load(SeqCst), 1, "one copy");
    assert_eq!(test.calls.connected.load(SeqCst), 1, "one session");
    assert!(!test.calls.signed_out.load(SeqCst));
    assert!(test.plays.quit("device"));
    assert!(test.calls.signed_out.load(SeqCst) && !test.plays.busy());
}

#[test]
fn background_game_ends_when_its_routes_change_while_streaming_or_paused() {
    for paused in [false, true] {
        for sound in [false, true] {
            let mut test = Test::new(None);
            test.launch("one").unwrap();
            let reel = test.stream("one", [1; 16]);
            if paused {
                drop(reel);
                test.plays.detach("one");
            }
            let changed = if sound {
                &test.calls.audio.replaced
            } else {
                &test.calls.display_replaced
            };
            changed.store(true, SeqCst);
            test.tick();
            assert!(!test.plays.busy());
            assert!(test.calls.signed_out.load(SeqCst));
            let expected = if paused { End::Left } else { End::SessionLost };
            assert_eq!(test.plays.detach("one"), expected);
        }
    }
}

#[test]
fn background_game_without_a_private_pad_never_reaches_a_worker() {
    let mut test = Test::new(Some(Refusal::NoPrivatePad));
    assert_eq!(test.launch("one"), Err(Refusal::NoPrivatePad));
    assert!(!test.calls.media.provisioned.load(SeqCst));
    assert_eq!(test.calls.media.starts.load(SeqCst), 0);
    assert!(test.calls.signed_out.load(SeqCst) && !test.plays.busy());
}

#[test]
fn background_game_that_exits_closes_its_session() {
    let mut test = Test::new(None);
    test.exits.store(true, SeqCst);
    assert_eq!(test.launch("one"), Err(Refusal::Exited));
    assert!(test.calls.signed_out.load(SeqCst) && !test.plays.busy());

    let mut test = Test::new(None);
    test.launch("one").unwrap();
    drop(test.stream("one", [1; 16]));
    test.exits.store(true, SeqCst);
    test.tick();
    assert_eq!(test.plays.detach("one"), End::GameClosed);
    assert!(test.calls.signed_out.load(SeqCst) && !test.plays.busy());
}
