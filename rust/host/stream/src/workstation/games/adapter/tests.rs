//! Launch, stream, return and quit of a background game whose Windows side
//! is a fake. The host, its sessions and the media sockets are real.
use super::*;
use crate::{
    state::test_support::Fixture,
    workstation::games::fake::{PICTURE, Pc, SOUND, World},
};
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_session::{nucleus::mode::Mode, session::Role, workstation::game::play::Step};
use std::{net::UdpSocket, thread::JoinHandle};

type Games = Adapter<World, World, butterpollo_session::workstation::game::pad::Seat<World, World>>;

struct Test {
    fixture: Fixture,
    client: Client,
    world: World,
    games: Arc<Games>,
}

impl Test {
    fn new() -> Self {
        let fixture = Fixture::new();
        *fixture.host.apps.write().unwrap() = vec![App {
            name: "Duck".into(),
            cmd: r"C:\Games\Duck\Duck.exe".into(),
            working_dir: String::new(),
            prep: Vec::new(),
            computed_id: None,
            aliases: Vec::new(),
            extra: Default::default(),
        }];
        let client = fixture.client(u32::MAX);
        let world = World::default();
        let (plays, port) = world.plays();
        let files = world.clone();
        let vet: Vet = Box::new(move |app, target| {
            let exe = r"C:\Games\Duck\Duck.exe";
            if app.cmd == butterpollo_session::steam::launch_command(42) {
                assert_eq!(target, &Target::Steam(42));
            } else {
                assert_eq!(target, &Target::Direct(exe.into()));
            }
            let mut pc = files.pc();
            pc.vetted += 1;
            pc.vet.map_or(Ok(exe.to_owned()), Err)
        });
        Self {
            games: Adapter::new(plays, port, vet),
            fixture,
            client,
            world,
        }
    }

    fn launch(&self) -> Launch {
        let mut launch = self.fixture.launch(self.client.clone(), Role::Stream);
        launch.background = Some(true);
        launch.options.insert("rlTest".into(), "1".into());
        launch
    }

    fn open(&self, launch: Launch) -> Result<Launch, Refusal> {
        self.open_after(launch, || {})
    }

    /// `begun` runs once the start is known, before it does anything slow.
    fn open_after(&self, launch: Launch, begun: impl FnOnce()) -> Result<Launch, Refusal> {
        start(&self.games, &self.fixture.host, launch, begun)
    }

    /// Wait for the thread that looks after the game.
    fn idle(&self) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while self.games.busy() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        !self.games.busy()
    }

    fn pending(&self) -> usize {
        self.fixture.host.sessions.lock().unwrap().pending.len()
    }

    /// The device connects, and its stream runs on a thread of its own.
    fn connect(&self, launch: &Launch) -> Stream {
        let session = Session::new(launch.clone(), Negotiated::default());
        {
            let mut sessions = self.fixture.host.sessions.lock().unwrap();
            sessions.pending.remove(&launch.id);
            sessions.active.insert(launch.id.clone(), session.clone());
        }
        let media = Media::loopback().unwrap();
        let socket = || {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
        };
        let (video, audio) = (socket(), socket());
        media.pinged(
            &launch.id,
            video.local_addr().unwrap(),
            audio.local_addr().unwrap(),
        );
        let (games, s) = (self.games.clone(), session.clone());
        Stream {
            thread: std::thread::spawn(move || games.stream(&media, &s)),
            session,
            video,
            audio,
        }
    }
}

fn start(
    games: &Games,
    host: &Shared,
    launch: Launch,
    begun: impl FnOnce(),
) -> Result<Launch, Refusal> {
    let game = Game::select(Mode::Workstation, &launch.client.uuid, launch.app_id).unwrap();
    let mut begun = Some(begun);
    games
        .open(host, launch, game, (1280, 720), games.since(), &mut || {
            if let Some(begun) = begun.take() {
                begun();
            }
        })
        .map_err(|error| *error.downcast_ref::<Refusal>().expect("a refusal"))
}

struct Stream {
    thread: JoinHandle<Result<()>>,
    session: Arc<Session>,
    video: UdpSocket,
    audio: UdpSocket,
}

impl Stream {
    fn plays(&self) {
        let mut buffer = [0; 64];
        for (socket, expected) in [(&self.video, PICTURE), (&self.audio, SOUND)] {
            let length = socket.recv(&mut buffer).unwrap();
            assert_eq!(&buffer[..length], expected);
        }
    }

    /// What the control loop tells the device: the code of its goodbye, and the words that
    /// `/serverinfo` has for it by then. Also how often a game had been closed: from now on that
    /// waits until the device has heard the goodbye.
    fn goodbye(&self, world: &World) -> JoinHandle<(u32, Option<String>, u32)> {
        let (s, world) = (self.session.clone(), world.clone());
        let (heard, closing) = std::sync::mpsc::channel();
        world.pc().closing = Some(closing);
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(10);
            while !s.stopping() || s.awaits_reason() {
                assert!(Instant::now() < until, "no goodbye");
                std::thread::sleep(Duration::from_millis(1));
            }
            let told = (s.termination_reason(), s.failure(), world.pc().closed);
            let _ = heard.send(());
            told
        })
    }

    fn over(self, host: &Shared) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        while !self.thread.is_finished() {
            assert!(Instant::now() < until, "the stream goes on");
            std::thread::sleep(Duration::from_millis(2));
        }
        let result = self.thread.join().unwrap();
        host.sessions
            .lock()
            .unwrap()
            .active
            .remove(&self.session.launch.id);
        result
    }
}

#[test]
fn a_device_plays_leaves_and_returns_to_the_same_game() {
    let test = Test::new();
    let host = &test.fixture.host;
    let first = test.open(test.launch()).unwrap();
    assert!(first.isolated && test.pending() == 1);
    {
        let pc = test.world.pc();
        assert_eq!((pc.vetted, pc.opened, pc.started), (1, 1, 1));
        let order = pc.order.as_ref().unwrap();
        assert_eq!(order.size, (1280, 720));
        assert_eq!(order.config.get("lan_encryption_mode", ""), "2");
        assert!(!order.config.boolean("stream_mic", true));
    }
    let stream = test.connect(&first);
    stream.plays();
    assert_eq!(test.games.status().map(|now| now.step), Some(Step::Playing));
    assert!(stream.session.stats.frames.load(Ordering::Relaxed) > 0);
    stream.session.stop();
    stream.over(host).unwrap();
    assert_eq!(test.games.status().map(|now| now.step), Some(Step::Paused));

    // A changed library entry cannot change the image of the open game.
    test.fixture.host.apps.write().unwrap()[0].cmd = r"C:\Games\Other.exe".into();
    let second = test.open(test.launch()).unwrap();
    let stream = test.connect(&second);
    stream.plays();
    let pc = test.world.pc();
    assert_eq!((pc.vetted, pc.opened, pc.started, pc.closed), (1, 1, 1, 0));
    assert_eq!(pc.order.as_ref().unwrap().exe, r"C:\Games\Duck\Duck.exe");
    drop(pc);
    assert!(!test.games.quit("someone else"));
    assert!(test.games.quit(&test.client.uuid));
    stream.over(host).unwrap();
    assert!(!test.games.busy() && !test.world.pc().running);
}

#[test]
fn the_same_device_never_streams_the_game_twice() {
    let test = Test::new();
    let first = test.open(test.launch()).unwrap();
    let stream = test.connect(&first);
    stream.plays();
    let host = test.fixture.host.clone();
    let session = stream.session.clone();
    let ended = std::thread::spawn(move || {
        while !session.stopping() {
            std::thread::sleep(Duration::from_millis(1));
        }
        stream.over(&host)
    });
    let second = test.open(test.launch()).unwrap();
    ended.join().unwrap().unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(test.world.pc().started, 1);
    test.connect(&second).plays();
    test.games.stop(End::HostStopping);
}

#[test]
fn a_game_that_closes_ends_its_stream_and_says_so() {
    let test = Test::new();
    let launch = test.open(test.launch()).unwrap();
    let stream = test.connect(&launch);
    stream.plays();
    test.world.pc().running = false;
    let session = stream.session.clone();
    stream.over(&test.fixture.host).unwrap();
    assert!(!test.games.busy());
    let warnings = session.launch.warnings.snapshot();
    assert!(warnings.iter().any(|w| w.code == "background_game"));
}

#[test]
fn a_stream_that_fails_says_why_and_its_game_waits_for_the_next_try() {
    for (refusal, told) in [
        (Refusal::Encoder, true),
        (Refusal::Picture, true),
        // The device itself had left.
        (Refusal::Cancelled, false),
    ] {
        let test = Test::new();
        let launch = test.open(test.launch()).unwrap();
        let stream = test.connect(&launch);
        stream.plays();
        test.world.pc().lose = Some(refusal);
        let over = stream.over(&test.fixture.host);
        assert_eq!(over.is_err(), told, "{refusal:?}");
        if let Err(error) = over {
            assert_eq!(error.to_string(), refusal.text());
        }
        assert_eq!(test.games.status().map(|now| now.step), Some(Step::Paused));
        let again = test.open(test.launch()).unwrap();
        test.connect(&again).plays();
        assert_eq!(test.world.pc().started, 1, "one copy");
    }
}

/// The worker's last word, not only that its session is gone.
#[test]
fn a_controller_at_the_pc_that_ended_the_game_is_named_to_its_device() {
    for refusal in [
        Refusal::ControllerCame,
        Refusal::ControllersChanged,
        Refusal::Picture,
    ] {
        let test = Test::new();
        let launch = test.open(test.launch()).unwrap();
        let stream = test.connect(&launch);
        stream.plays();
        {
            let mut pc = test.world.pc();
            (pc.lose, pc.gone) = (Some(refusal), true);
        }
        let told = stream.over(&test.fixture.host).unwrap_err().to_string();
        let expected = if refusal == Refusal::Picture {
            End::SessionLost.text().unwrap()
        } else {
            refusal.text()
        };
        assert_eq!(told, expected);
        assert!(test.games.status().is_none(), "{refusal:?}");
    }
}

/// Nightjar shows the PC's words only after a goodbye that says the stream failed, and asks for
/// them right then. Closing a game takes seconds, so the device hears it before that.
#[test]
fn whatever_ends_a_game_its_device_hears_why_and_before_the_game_closes() {
    type Case = (&'static str, fn(&Test), Option<&'static str>, bool);
    fn lose(test: &Test, refusal: Refusal, change: impl FnOnce(&mut Pc)) {
        let mut pc = test.world.pc();
        change(&mut pc);
        pc.lose = Some(refusal);
    }
    let session_lost = End::SessionLost.text();
    let cases: [Case; 15] = [
        (
            "a controller came, and the worker says so",
            |t| lose(t, Refusal::ControllerCame, |pc| pc.gone = true),
            Some(Refusal::ControllerCame.text()),
            false,
        ),
        (
            "a controller came, and the host's own look says so",
            |t| {
                let mut pc = t.world.pc();
                (pc.gone, pc.lost) = (true, Some(End::ControllerCame));
            },
            Some(Refusal::ControllerCame.text()),
            false,
        ),
        (
            "a controller left",
            |t| lose(t, Refusal::ControllersChanged, |pc| pc.gone = true),
            End::ControllersChanged.text(),
            false,
        ),
        // An ordinary stream with sound does the same: it switches the PC's speakers.
        (
            "the sound changed, and the worker or the pin says so",
            |t| lose(t, Refusal::SoundChanged, |pc| pc.gone = true),
            End::SoundLost.text(),
            false,
        ),
        (
            "the sound changed, and the host's own look says so",
            |t| {
                let mut pc = t.world.pc();
                (pc.gone, pc.lost) = (true, Some(End::SoundLost));
            },
            End::SoundLost.text(),
            false,
        ),
        (
            "the sound route alone is lost",
            |t| t.world.pc().sounds_differ = true,
            End::SoundLost.text(),
            false,
        ),
        (
            "a killed worker",
            |t| lose(t, Refusal::Sound, |pc| pc.silent = true),
            session_lost,
            false,
        ),
        (
            "a worker that hangs with its graphics card, whose session is given up",
            |t| {
                lose(t, Refusal::Picture, |pc| {
                    (pc.silent, pc.gone) = (true, true)
                })
            },
            session_lost,
            false,
        ),
        (
            "Windows ended the session, as it may after a sleep",
            |t| t.world.pc().gone = true,
            session_lost,
            false,
        ),
        (
            "End in the console",
            |t| t.games.stop(End::Interrupted),
            End::Interrupted.text(),
            false,
        ),
        (
            "the emergency keys at the PC",
            |t| t.games.interrupt(),
            End::Interrupted.text(),
            true,
        ),
        (
            "no encoder",
            |t| lose(t, Refusal::Encoder, |_| {}),
            Some(Refusal::Encoder.text()),
            true,
        ),
        // Nothing failed for these three.
        (
            "the game closed by itself",
            |t| lose(t, Refusal::Sound, |pc| pc.running = false),
            None,
            false,
        ),
        (
            "the player quits",
            |t| assert!(t.games.quit(&t.client.uuid)),
            None,
            false,
        ),
        (
            "the device leaves",
            |t| lose(t, Refusal::Cancelled, |_| {}),
            None,
            true,
        ),
    ];
    std::thread::scope(|scope| {
        for (what, happens, words, stays) in cases {
            scope.spawn(move || {
                let test = Test::new();
                let launch = test.open(test.launch()).unwrap();
                let stream = test.connect(&launch);
                stream.plays();
                let goodbye = stream.goodbye(&test.world);
                happens(&test);
                let (code, told, closed) = goodbye.join().unwrap();
                let expected = words.map_or(0x8003_0023, |_| 0x8000_4005);
                assert_eq!(code, expected, "{what}: {told:?}");
                assert_eq!(told.as_deref(), words, "{what}");
                assert_eq!(closed, 0, "{what}: the device waited for the end");
                let over = stream.over(&test.fixture.host);
                let over = over.err().map(|error| error.to_string());
                assert_eq!(over.as_deref(), words, "{what}");
                // The thread that looks after the game gives it up at its next look.
                let paused = test.games.status().map(|now| now.step) == Some(Step::Paused);
                assert!(paused && stays || test.idle(), "{what}");
                assert_eq!(test.world.pc().closed, u32::from(!stays), "{what}");
                test.games.stop(End::HostStopping);
            });
        }
    });
}

/// Our own controller leaves the session first, and the worker may still say so.
#[test]
fn a_player_who_quits_reads_nothing_about_controllers() {
    let test = Test::new();
    let session = Session::new(test.launch(), Negotiated::default());
    for refusal in [Refusal::ControllersChanged, Refusal::Sound] {
        words(End::Quit, Err(refusal), &session).unwrap();
        words(End::GameClosed, Err(refusal), &session).unwrap();
        let ended = words(End::Interrupted, Err(refusal), &session).unwrap_err();
        assert_eq!(Some(ended.to_string().as_str()), End::Interrupted.text());
    }
}

#[test]
fn the_pcs_owner_ends_the_game_and_its_device_hears_who_did() {
    let test = Test::new();
    let launch = test.open(test.launch()).unwrap();
    let stream = test.connect(&launch);
    stream.plays();
    let play = test.games.play().unwrap();
    assert!(!test.games.stop_play("previous", End::Interrupted));
    assert!(test.games.busy());
    assert!(test.games.stop_play(&play, End::Interrupted));
    assert!(!test.games.busy());
    assert!(test.games.status().is_none());
    let told = stream.over(&test.fixture.host).unwrap_err();
    assert_eq!(told.to_string(), End::Interrupted.text().unwrap());
}

#[test]
fn a_refusal_opens_nothing_and_touches_no_other_stream() {
    type Change = fn(&Test, &mut Launch);
    let refused: [(Change, Refusal); 6] = [
        (|_, launch| launch.rtsp_encrypted = false, Refusal::Client),
        (|_, launch| launch.options.clear(), Refusal::Client),
        (
            |_, launch| {
                let surround = (0x3f_u32 << 16 | 6).to_string();
                launch.options.surround_audio_info =
                    crate::stream::audio_encoder::surround_audio_info(&surround);
            },
            Refusal::Surround,
        ),
        (
            |test, _| test.world.pc().vet = Some(Refusal::AntiCheat),
            Refusal::AntiCheat,
        ),
        (
            |test, launch| {
                let mut apps = test.fixture.host.apps.write().unwrap();
                apps[0].cmd += " -server";
                launch.app_id = apps[0].id();
            },
            Refusal::Options,
        ),
        (
            |test, _| test.world.pc().open = Some(Refusal::Session),
            Refusal::Session,
        ),
    ];
    for (spoil, refusal) in refused {
        let test = Test::new();
        let mut other = test.client.clone();
        other.uuid = "at-the-pc".into();
        let other = test.fixture.session(other, Role::Stream);
        let mut launch = test.launch();
        spoil(&test, &mut launch);
        assert_eq!(test.open(launch).err(), Some(refusal));
        let pc = test.world.pc();
        assert_eq!((pc.opened, pc.started, pc.running), (0, 0, false));
        assert!(pc.pad.is_none() && test.pending() == 0);
        assert!(!other.stopping());
        drop(pc);
        assert!(!test.games.busy());
    }
}

/// The game reads every controller of the PC's own session, also one that waits for a device.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_stream_that_is_over_gives_up_its_controller_and_an_interrupted_one_keeps_it() {
    use crate::process::RunningApp;
    let none = Default::default();
    for (player, runs, waits) in [
        // Its app was closed, so nothing calls that device back.
        ("tv", false, false),
        // The connection was lost and the app goes on: the device can come back to it.
        ("tv", true, true),
        // The same device, which starts the background game instead.
        ("phone", true, false),
    ] {
        let test = Test::new();
        let host = &test.fixture.host;
        let mut client = test.client.clone();
        if player == "tv" {
            client.uuid = "tv".into();
        }
        let other = test.fixture.launch(client, Role::Stream);
        drop(controller_sessions::acquire_for(host, &other, &Config::default()).unwrap());
        assert!(host.controller_sessions.parked(&none));
        if runs {
            let mut app =
                RunningApp::with_environment(&App::desktop(), Default::default()).unwrap();
            app.owner = other.client.uuid.clone();
            *host.current_app.lock().unwrap() = Some(app);
        }
        test.open(test.launch()).unwrap();
        let what = format!("{player}, its app runs: {runs}");
        assert_eq!(host.controller_sessions.parked(&none), waits, "{what}");
        test.games.stop(End::HostStopping);
    }
}

#[test]
fn only_the_device_that_started_the_game_gets_in() {
    let test = Test::new();
    test.open(test.launch()).unwrap();
    let mut stranger = test.launch();
    stranger.client.uuid = "phone".into();
    assert_eq!(test.open(stranger).err(), Some(Refusal::OtherPlayer));
    assert_eq!((test.pending(), test.world.pc().started), (1, 1));
}

#[test]
fn whatever_is_withdrawn_during_the_start_ends_it() {
    // The host stops or somebody disconnects everything at the PC.
    let test = Test::new();
    let games = Arc::downgrade(&test.games);
    test.world.pc().during = Some(Box::new(move || {
        let games = games.upgrade().unwrap();
        assert!(games.busy(), "Work must see the start");
        games.interrupt();
    }));
    assert_eq!(test.open(test.launch()).err(), Some(Refusal::Cancelled));
    assert_eq!((test.world.pc().started, test.pending()), (0, 0));

    // The device loses its pairing.
    let host = Arc::downgrade(&test.fixture.host);
    test.world.pc().during = Some(Box::new(move || {
        let host = host.upgrade().unwrap();
        host.paired.write().unwrap().clients.clear();
    }));
    assert_eq!(test.open(test.launch()).err(), Some(Refusal::NotAllowed));
    assert_eq!((test.world.pc().started, test.pending()), (0, 0));
    assert!(!test.games.busy());
}

#[test]
fn a_disconnect_between_the_checks_and_the_start_is_not_lost() {
    // A first start, and one of a device that returns to its paused game.
    for returning in [false, true] {
        let test = Test::new();
        if returning {
            let first = test.open(test.launch()).unwrap();
            let stream = test.connect(&first);
            stream.plays();
            stream.session.stop();
            stream.over(&test.fixture.host).unwrap();
        }
        let started = test.world.pc().started;
        // The keys at the PC, pressed and dealt with before the slow part.
        let refused = test.open_after(test.launch(), || test.games.interrupt());
        assert_eq!(refused.err(), Some(Refusal::Cancelled));
        assert_eq!((test.world.pc().started, test.pending()), (started, 0));
        assert_eq!(test.games.busy(), returning, "a paused game stays");
        test.open(test.launch()).unwrap();
        test.games.stop(End::HostStopping);
    }
}

#[test]
fn an_unconfirmed_sign_out_is_asked_again_without_anybodys_help() {
    let test = Test::new();
    {
        let mut pc = test.world.pc();
        pc.open = Some(Refusal::Session);
        pc.stuck = 2;
    }
    assert_eq!(test.open(test.launch()).err(), Some(Refusal::Session));
    assert_eq!(test.games.status().map(|now| now.step), Some(Step::Closing));
    assert_eq!(test.world.pc().closed, 0);
    assert!(test.idle(), "nobody asked Windows again");
    test.world.pc().open = None;
    test.open(test.launch()).unwrap();
    test.games.stop(End::HostStopping);
}

#[test]
fn a_game_that_exits_while_its_device_returns_is_checked_like_a_new_one() {
    let test = Test::new();
    let first = test.open(test.launch()).unwrap();
    let stream = test.connect(&first);
    stream.plays();
    // The old stream takes its time, and the game exits meanwhile. By then
    // the library entry can't start any more.
    let (host, world, session) = (
        test.fixture.host.clone(),
        test.world.clone(),
        stream.session.clone(),
    );
    let leaving = std::thread::spawn(move || {
        while !session.stopping() {
            std::thread::sleep(Duration::from_millis(1));
        }
        {
            let mut pc = world.pc();
            pc.running = false;
            pc.vet = Some(Refusal::AlreadyOpen);
        }
        stream.over(&host)
    });
    assert_eq!(test.open(test.launch()).err(), Some(Refusal::AlreadyOpen));
    leaving.join().unwrap().unwrap();
    let pc = test.world.pc();
    assert_eq!((pc.vetted, pc.opened, pc.started), (2, 1, 1));
}

#[test]
fn a_start_is_ended_by_its_own_device_and_never_waited_for() {
    type Ask = fn(&Games, &str) -> bool;
    let quit: Ask = |games, client| games.quit(client);
    let newer: Ask = |games, client| games.stop_start(&|starting| starting == client);
    for ask in [quit, newer] {
        let test = Test::new();
        let games = Arc::downgrade(&test.games);
        let client = test.client.uuid.clone();
        test.world.pc().during = Some(Box::new(move || {
            // Runs on the thread of the start, so any wait would hang here.
            let games = games.upgrade().unwrap();
            assert!(!ask(&games, "phone"));
            assert!(ask(&games, &client));
        }));
        assert_eq!(test.open(test.launch()).err(), Some(Refusal::Cancelled));
        assert_eq!((test.world.pc().started, test.pending()), (0, 0));
        assert!(!test.games.busy() && !test.games.quit("phone"));
    }
    // A quit while its device comes back ends the paused game too.
    let test = Test::new();
    let first = test.open(test.launch()).unwrap();
    let stream = test.connect(&first);
    stream.plays();
    stream.session.stop();
    stream.over(&test.fixture.host).unwrap();
    let refused = test.open_after(test.launch(), || {
        assert!(test.games.quit(&test.client.uuid));
    });
    assert_eq!(refused.err(), Some(Refusal::Cancelled));
    assert!(!test.games.busy() && !test.world.pc().running);
}

#[test]
fn a_host_that_stops_during_a_start_leaves_nothing_open() {
    let test = Test::new();
    let (opening, opened) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    test.world.pc().during = Some(Box::new(move || {
        opening.send(()).unwrap();
        wait.recv().unwrap();
    }));
    let (games, host, launch) = (test.games.clone(), test.fixture.host.clone(), test.launch());
    let starting = std::thread::spawn(move || start(&games, &host, launch, || {}));
    opened.recv().unwrap();
    test.fixture.host.stop.store(true, Ordering::Release);
    let games = test.games.clone();
    let stopping = std::thread::spawn(move || games.stop(End::HostStopping));
    go.send(()).unwrap();
    assert_eq!(starting.join().unwrap().err(), Some(Refusal::Cancelled));
    stopping.join().unwrap();
    let pc = test.world.pc();
    assert_eq!((pc.started, pc.running, pc.pad), (0, false, None));
    drop(pc);
    assert!(!test.games.busy() && test.pending() == 0);
    // Nor does one that comes later.
    assert_eq!(test.open(test.launch()).err(), Some(Refusal::Cancelled));
    assert!(!test.games.busy());
}

#[test]
fn an_isolated_stream_keeps_its_settings_whatever_the_device_chose() {
    let test = Test::new();
    for (key, value) in [
        ("stream_mic", "true"),
        ("client_roaming", "true"),
        ("lan_encryption_mode", "0"),
        ("wan_encryption_mode", "0"),
        ("capture_window", "window"),
    ] {
        let mut config = test.fixture.host.config.write().unwrap();
        config.values.insert(key.into(), value.into());
    }
    let mut launch = test.launch();
    launch.isolated = true;
    let config = crate::stream::effective_config(&test.fixture.host, &launch).unwrap();
    assert!(!config.boolean("stream_mic", true) && !config.boolean("client_roaming", true));
    for key in ["lan_encryption_mode", "wan_encryption_mode"] {
        assert_eq!(config.get(key, ""), "2");
    }
    assert_eq!(config.get("capture_window", ""), "");
}

#[test]
fn a_picture_takes_the_time_of_its_size_and_at_most_half_a_frame() {
    let picture = |packets| vec![vec![0; 1000]; packets];
    let us = |packets, kbps| spread(&picture(packets), 60_000, kbps).as_micros();
    // Three times the stream's 15 Mbps, as on a Wi-Fi link that nobody measured.
    assert_eq!([us(1, 15_000), us(9, 15_000)], [177, 1_600]);
    assert_eq!([us(100, 15_000), us(100, 150_000)], [8_333, 1_777]);
    assert_eq!(us(0, 0), 0);
}

#[test]
fn a_picture_leaves_spread_out_and_catches_up_when_late() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let mut outbox = Outbox::default();
    outbox.fill((0..4u8).map(|n| vec![n]), start, ms(8));
    let mut sent = Vec::new();
    for (at, expected) in [(0, 1), (1, 1), (2, 2), (10, 4), (20, 4)] {
        outbox.send(start + ms(at), |packet| sent.push(packet[0]));
        assert_eq!(sent.len(), expected, "after {at} ms");
    }
    assert_eq!(sent, [0, 1, 2, 3]);
    assert!(outbox.next.is_none());
    outbox.fill(std::iter::empty(), start, ms(8));
    assert!(outbox.next.is_none());
}

#[test]
fn a_late_picture_waits_for_the_last_packet_without_polling_the_game() {
    let now = Instant::now();
    let mut outbox = Outbox::default();
    outbox.fill(
        [vec![1], vec![2]].into_iter(),
        now,
        Duration::from_millis(4),
    );
    outbox.send(now, |_| {});
    let last = now + Duration::from_millis(2);
    assert_eq!(outbox.next_due(|| panic!("still sending")), Some(last));
    outbox.send(last, |_| {});
    assert_eq!(outbox.next_due(|| Some(now)), Some(now));
}

#[test]
fn an_imported_game_is_resolved_before_the_worker_opens() {
    let test = Test::new();
    let mut launch = test.launch();
    {
        let mut apps = test.fixture.host.apps.write().unwrap();
        apps[0].cmd = butterpollo_session::steam::launch_command(42);
        launch.app_id = apps[0].id();
    }
    test.open(launch).unwrap();
    {
        let pc = test.world.pc();
        assert_eq!((pc.vetted, pc.opened), (1, 1));
        assert_eq!(pc.order.as_ref().unwrap().exe, r"C:\Games\Duck\Duck.exe");
    }
    test.games.stop(End::Interrupted);
}

#[test]
fn an_old_quit_cannot_follow_a_device_into_another_isolated_start() {
    let test = Test::new();
    assert!(test.games.latest_start().is_none());
    let first = test
        .open_after(test.launch(), || {
            assert!(!test.games.quit_at(&test.client.uuid, "unknown"));
        })
        .unwrap();
    let old = test.games.latest_start().unwrap().id;
    let stream = test.connect(&first);
    stream.plays();
    stream.session.stop();
    stream.over(&test.fixture.host).unwrap();
    let second = test
        .open_after(test.launch(), || {
            assert!(!test.games.quit_at(&test.client.uuid, &old));
        })
        .unwrap();
    let current = test.games.latest_start().unwrap().id;
    assert_ne!(old, current);
    let stream = test.connect(&second);
    stream.plays();
    assert!(!test.games.quit_at(&test.client.uuid, &old));
    assert!(!stream.session.stopping());
    assert!(test.games.quit_at(&test.client.uuid, &current));
    stream.over(&test.fixture.host).unwrap();
    assert!(!test.games.busy());
}

#[test]
fn replacing_the_work_provider_never_reuses_a_quit_target() {
    let original = Test::new();
    let old = original.open(original.launch()).unwrap();
    assert!(original.games.quit_at(&original.client.uuid, &old.id));
    let replacement = Test::new();
    let new = replacement
        .open_after(replacement.launch(), || {
            assert!(!replacement.games.quit_at(&replacement.client.uuid, &old.id));
        })
        .unwrap();
    assert!(!replacement.games.quit_at(&replacement.client.uuid, &old.id));
    assert!(replacement.games.quit_at(&replacement.client.uuid, &new.id));
}
