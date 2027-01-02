//! A co-op launch beside the others: what it holds while it waits for its player's game.
use super::*;
use crate::quit::quit_nucleus_stream;
use crate::{
    nucleus::{CoopApp, fake},
    state::test_support::Fixture,
};
use butterpollo_session::{session::Role, state::Client};
use std::thread::JoinHandle;

/// A PC whose co-op games never open by themselves, and the entry of one for two players.
fn coop(f: &Fixture) -> (Arc<fake::Pc>, CoopApp) {
    f.host.set_reconnect_fixture(Default::default());
    let fixture = f.host.reconnect_fixture().unwrap();
    fixture
        .coop_waits_for_window
        .store(true, std::sync::atomic::Ordering::Release);
    let pc = Arc::new(fake::Pc::installed());
    f.host.nucleus.use_pc(pc.clone());
    let mut app = f.host.apps.read().unwrap()[0].clone();
    app.name = "Portal 2".into();
    app.cmd = format!("\"{}\"", fake::EXE);
    app.computed_id = None;
    let coop = CoopApp {
        joined_session: None,
        entry: app.clone(),
        app,
        handler: pc.catalog.lock().unwrap().handlers[0].clone(),
    };
    (pc, coop)
}

/// A second paired device. Every launch needs a live pairing, also without a permission of its own.
fn another_device(f: &Fixture, first: &Client) -> Client {
    let mut device = first.clone();
    device.uuid = "phone".into();
    let mut paired = f.host.paired.write().unwrap();
    paired.clients.push(device.clone());
    device
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Launches as [`super::start`] does: the device's earlier launch is told to stop, then the turn
/// is taken. The launch's id, and the thread it runs on.
fn start(f: &Fixture, client: &Client, coop: &CoopApp) -> (String, JoinHandle<Result<Launch>>) {
    let launch = f.launch(client.clone(), Role::Stream);
    let (h, coop, id) = (f.host.clone(), coop.clone(), launch.id.clone());
    let thread = std::thread::spawn(move || {
        h.stop_launch(|device| device == launch.client.uuid);
        let transition = h.launch_transition.lock().unwrap();
        let mut turn = Some(Turn {
            _started: h.launch_started(&launch.client.uuid),
            _transition: transition,
        });
        let args = LaunchRequest {
            mode: Some("1280x720x60".into()),
            ..Default::default()
        };
        launch_back_half(
            &h,
            &args,
            launch,
            None,
            Some(coop),
            false,
            remote::Owner::None,
            None,
            &mut turn,
            |_, _, _| {},
        )
    });
    (id, thread)
}

/// #516: a co-op launch waits up to [`START_WAIT`](crate::nucleus::START_WAIT) for its player's
/// game. Everybody else's launches, Quit and End go on meanwhile, and so does the player's own
/// next launch.
#[test]
fn a_co_op_launch_gives_its_turn_back_while_it_waits_for_its_game() {
    let f = Fixture::new();
    let h = &f.host;
    let (pc, coop) = coop(&f);
    let tv = f.client(u32::MAX);
    let phone = another_device(&f, &tv);
    {
        let app = h.apps.read().unwrap()[0].clone();
        let mut running =
            crate::process::RunningApp::with_environment(&app, Default::default()).unwrap();
        running.owner = "desktop-player".into();
        *h.current_app.lock().unwrap() = Some(running);
    }
    let app_running = || {
        let app = h.current_app.lock().unwrap();
        app.as_ref().map(|app| app.generation.clone())
    };
    let before = app_running();

    let start = |client: &Client| start(&f, client, &coop);
    let waiting = |id: &str| {
        until("the launch neither waits nor gives its turn back", || {
            let queued = h.sessions.lock().unwrap().pending.contains_key(id);
            queued && h.launch_transition.try_lock().is_ok()
        });
    };
    // The launch that streams each slot, or None once its device only keeps the slot.
    let seats = || -> Vec<(String, Option<String>)> {
        let players = h.nucleus.player_launches();
        let held = |p: crate::nucleus::PlayerLaunch| (p.client, p.held.then_some(p.id));
        players.into_iter().map(held).collect()
    };
    let error = |thread: JoinHandle<Result<Launch>>| {
        let outcome = thread.join().unwrap();
        outcome.err().expect("the launch went on").to_string()
    };

    // Two players at once, and neither game is open yet.
    let (first, first_launch) = start(&tv);
    waiting(&first);
    let (second, second_launch) = start(&phone);
    waiting(&second);
    let both = vec![
        (tv.uuid.clone(), Some(first.clone())),
        (phone.uuid.clone(), Some(second.clone())),
    ];
    assert_eq!(seats(), both);

    // A normal launch beside them has the turn, and what stops it stops only it.
    {
        let _turn = h.launch_transition.try_lock().unwrap();
        let _named = h.launch_started("laptop");
        let mut laptop = tv.clone();
        laptop.uuid = "laptop".into();
        let launch = f.launch(laptop, Role::Stream);
        let canceled = h.sessions.lock().unwrap().queue(launch).unwrap();
        assert!(canceled.is_empty());
        h.launch_cancellation().unwrap().cancel().unwrap();
        assert!(h.launch_stopped());
        std::thread::sleep(Duration::from_millis(300));
        let canceled = h.sessions.lock().unwrap().stop_host_streams();
        assert_eq!(canceled.len(), 1);
    }
    assert!(!first_launch.is_finished() && !second_launch.is_finished());
    assert_eq!(seats(), both);
    assert_eq!(app_running(), before);

    // The phone quits: only its launch ends, and its slot waits for it.
    assert!(quit_nucleus_stream(h, &phone.uuid, false).unwrap());
    assert_eq!(error(second_launch), "The launch was canceled");
    assert_eq!(seats()[1], (phone.uuid.clone(), None));
    assert!(!first_launch.is_finished());

    // The TV starts again: the new launch takes its own slot over from the one still waiting.
    let (again, again_launch) = start(&tv);
    waiting(&again);
    assert_eq!(error(first_launch), "The launch was canceled");
    assert_eq!(seats()[0], (tv.uuid.clone(), Some(again.clone())));
    let pending = || -> Vec<String> {
        let sessions = h.sessions.lock().unwrap();
        sessions.pending.keys().cloned().collect()
    };
    assert_eq!(pending(), std::slice::from_ref(&again));

    // Its game opens, and the launch goes through while the other one still starts.
    let session = pc.last();
    session.session.lock().unwrap().show(&[Some(100), None]);
    let launch = again_launch.join().unwrap().unwrap();
    assert_eq!(
        (launch.id.as_str(), pending()),
        (&*again, vec![again.clone()])
    );
    assert!(launch.preparation.lock().unwrap().is_some());
    assert_eq!(app_running(), before);
}

/// Told to stop while it still has its turn, a co-op launch ends once that is over, when the
/// host's own mark names the next launch.
#[test]
fn a_co_op_launch_stopped_before_its_wait_does_not_wait() {
    let f = Fixture::new();
    let h = &f.host;
    let (pc, coop) = coop(&f);
    // Admitted once the handlers are read, which the test holds up.
    *pc.hold.lock().unwrap() = true;
    let (id, launch) = start(&f, &f.client(u32::MAX), &coop);
    until("the handlers are not read", || {
        pc.reads.load(std::sync::atomic::Ordering::Relaxed) > 0
    });
    h.launch_cancellation().unwrap().cancel().unwrap();
    *pc.hold.lock().unwrap() = false;
    pc.release.notify_all();
    let error = launch.join().unwrap().err().expect("it was stopped");
    assert_eq!(error.to_string(), crate::process::LAUNCH_STOPPED);
    assert!(!h.sessions.lock().unwrap().pending.contains_key(&id));
    let player = &h.nucleus.player_launches()[0];
    assert!(!player.held && player.id == id);
}

/// Another player's stream waits already, so nothing but the new launch's own window is missing.
fn second_player(f: &Fixture, coop: &CoopApp) -> (Client, Client, JoinHandle<Result<Launch>>) {
    let tv = f.client(u32::MAX);
    let phone = another_device(f, &tv);
    let (id, waits) = start(f, &tv, coop);
    until("the first launch does not wait", || waiting(f, &id));
    (tv, phone, waits)
}

fn waiting(f: &Fixture, id: &str) -> bool {
    let queued = f.host.sessions.lock().unwrap().pending.contains_key(id);
    queued && f.host.launch_transition.try_lock().is_ok()
}

/// Sizing the window and looking up the display still belong to the turn: beside another launch the
/// display may be on its way out, and the device's next launch may ask for another size.
#[test]
fn a_co_op_launch_keeps_its_turn_until_it_only_waits() {
    let f = Fixture::new();
    let h = &f.host;
    let (pc, coop) = coop(&f);
    let (tv, phone, first_launch) = second_player(&f, &coop);
    let session = pc.last();
    let (id, launch) = {
        let _sizing = session.sizes.lock().unwrap();
        let (id, launch) = start(&f, &phone, &coop);
        until("the launch is not queued", || {
            h.sessions.lock().unwrap().pending.contains_key(&id)
        });
        for _ in 0..30 {
            assert!(h.launch_transition.try_lock().is_err());
            std::thread::sleep(Duration::from_millis(10));
        }
        (id, launch)
    };
    until("the launch keeps its turn", || waiting(&f, &id));
    assert!(quit_nucleus_stream(h, &phone.uuid, false).unwrap());
    assert!(quit_nucleus_stream(h, &tv.uuid, false).unwrap());
    assert!(launch.join().unwrap().is_err() && first_launch.join().unwrap().is_err());
}

/// A device whose protocol adds nothing to the launch.
struct AnyDevice;
impl DeviceProtocol for AnyDevice {
    type Ticket = ();
    type Started = ();
    type Reply = WebRtcLaunchError;
    fn stream_key(&self) -> Result<([u8; 16], u32)> {
        Ok(([0; 16], 1))
    }
    fn prepare(&self, _: &Shared, _: &Launch) -> Result<()> {
        Ok(())
    }
    fn started(&self, _: &Shared, _: &Launch, _: Option<Control>, (): ()) -> Result<()> {
        Ok(())
    }
    fn reply(&self, outcome: DeviceOutcome<()>) -> WebRtcLaunchError {
        match outcome {
            DeviceOutcome::Stream {
                result: Err(error), ..
            } => WebRtcLaunchError::Failed(error.to_string()),
            _ => panic!("the co-op launch did not fail"),
        }
    }
}

/// The device presses Continue here while its co-op launch still waits, and that launch then
/// fails: the press is not that launch's to end. One without a stream ends by itself.
#[test]
fn a_co_op_launch_that_fails_leaves_a_newer_continue_here_alone() {
    for webrtc in [false, true] {
        let f = Fixture::new();
        let h = &f.host;
        let (_pc, coop) = coop(&f);
        let tv = f.client(u32::MAX);
        {
            let app = h.apps.read().unwrap()[0].clone();
            let mut running =
                crate::process::RunningApp::with_environment(&app, Default::default()).unwrap();
            running.owner = "desktop-player".into();
            *h.current_app.lock().unwrap() = Some(running);
        }
        h.apps.write().unwrap().push(coop.app.clone());
        let apps = h.apps.read().unwrap().clone();
        let app_id = h.nucleus.entries(&apps, "")[0].id();
        let owner = || {
            h.current_app
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .owner
                .clone()
        };

        let (host, connection, client) = (h.clone(), f.connection(true), tv.clone());
        let launch = std::thread::spawn(move || {
            if webrtc {
                let request = WebRtcLaunch {
                    client,
                    continue_from: None,
                    pause_and_play: None,
                    peer: std::net::Ipv4Addr::LOCALHOST.into(),
                    this_pc: false,
                    app_id,
                    width: 1280,
                    height: 720,
                    fps: 60,
                    hdr: false,
                    audio_channels: 2,
                    guest_room: false,
                    output: None,
                };
                return launch_webrtc(&host, request).map(drop).unwrap_err();
            }
            let request = LaunchRequest {
                app_id,
                mode: Some("1280x720x60".into()),
                ..Default::default()
            };
            start_stream(host, connection, request, false, None, AnyDevice)
        });
        until("the launch does not wait", || {
            let id = h.sessions.lock().unwrap().pending.keys().next().cloned();
            id.is_some_and(|id| waiting(&f, &id))
        });

        h.continue_here(&tv).unwrap();
        assert!(quit_nucleus_stream(h, &tv.uuid, false).unwrap());
        launch.join().unwrap();
        assert!(h.sessions.lock().unwrap().pending.is_empty());
        assert!(h.claimed_by(&tv.uuid), "webrtc: {webrtc}");
        assert_eq!(owner(), tv.uuid);

        h.moves.expire_claim();
        h.settle_move();
        assert!(!h.claim_live());
        assert_eq!(owner(), "desktop-player");
    }
}

/// The host stops once the game has its window: the launch is not told by its turn any more.
#[test]
fn a_co_op_launch_ends_with_the_host_after_its_wait() {
    let f = Fixture::new();
    let h = &f.host;
    let (pc, coop) = coop(&f);
    let (id, launch) = start(&f, &f.client(u32::MAX), &coop);
    until("the launch does not wait", || waiting(&f, &id));
    let preparation = {
        let sessions = h.sessions.lock().unwrap();
        sessions.pending[&id].preparation.clone()
    };
    {
        // The launch stands still right after its wait.
        let _held = preparation.lock().unwrap();
        let session = pc.last();
        session.session.lock().unwrap().show(&[Some(100), None]);
        std::thread::sleep(Duration::from_millis(500));
        h.stop.store(true, std::sync::atomic::Ordering::Release);
    }
    assert!(launch.join().unwrap().is_err());
    assert!(h.sessions.lock().unwrap().pending.is_empty());
}

/// A co-op launch that was replaced at its very end leaves the Radeon profile of the device's
/// next launch alone.
#[test]
fn a_replaced_co_op_launch_leaves_the_next_ones_radeon_profile_alone() {
    let f = Fixture::new();
    let h = &f.host;
    let (pc, coop) = coop(&f);
    let tv = f.client(u32::MAX);
    let (id, launch) = start(&f, &tv, &coop);
    until("the launch does not wait", || waiting(&f, &id));
    let created = || h.sessions.lock().unwrap().pending[&id].created;
    let queued = created();
    let next = {
        // The launch stands still once it has passed its last check.
        let _held = h.config.write().unwrap();
        let session = pc.last();
        session.session.lock().unwrap().show(&[Some(100), None]);
        until("the launch does not pass its last check", || {
            created() != queued
        });
        let canceled = h.sessions.lock().unwrap().request_stop(Some(&id));
        assert_eq!(canceled.len(), 1);
        let status = rubylight_native_api::session::RadeonProfile {
            profile: "next".into(),
            state: rubylight_native_api::session::ProfileState::Applying,
            message: None,
            settings: Vec::new(),
        };
        h.notes.begin_profile(&tv.uuid, status, Vec::new())
    };
    let _ = launch.join().unwrap();
    assert!(h.notes.is_current(&tv.uuid, next));
}
