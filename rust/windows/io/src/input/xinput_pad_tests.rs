//! The parts of an XInput pad that need no driver: what is sent, and which pads there may be.

use super::*;
use crate::input::{Event, GamepadThread, gamepad_backend, gamepads::Gamepads};

#[test]
fn moonlight_buttons_sticks_and_triggers_arrive_as_xinput_has_them() {
    let sticks = [-32768, 32767, 1, -2];
    // A, B, X, Y, the bumpers, D-pad, Start, Back, both stick clicks and Guide.
    let pad = state(0xF7FF, 1, 255, &sticks);
    assert_eq!(pad.buttons, 0xF7FF);
    assert_eq!((pad.left_trigger, pad.right_trigger), (1, 255));
    assert_eq!(
        [pad.left_x, pad.left_y, pad.right_x, pad.right_y],
        sticks,
        "left first, X before Y"
    );
    assert_eq!(state(0x1000, 0, 0, &[0; 4]).buttons, 0x1000, "A");
    assert_eq!(state(0x0400, 0, 0, &[0; 4]).buttons, GUIDE);
    assert_eq!(state(0x20_0000, 0, 0, &[0; 4]).buttons, GUIDE, "Share");
    // Paddles, the touchpad's click and the bit no Xbox pad has.
    assert_eq!(state(0x1F_0800, 0, 0, &[0; 4]).buttons, 0);
}

#[test]
fn every_state_sent_is_one_the_driver_takes() {
    for charge in 0..=6 {
        for percent in 0..=255 {
            let battery = battery(charge, percent);
            assert!(battery.is_valid(), "{charge} {percent}: {battery:?}");
            let sent = Submit {
                state: state(u32::MAX, 9, 8, &[7, 6, 5, 4]),
                battery,
            };
            assert_eq!(Submit::from_bytes(&sent.to_bytes()), Some(sent));
        }
    }
    for player in 0..MAX_PADS {
        for session in [None, Some(1), Some(7)] {
            let sent = PadIdentity { player, session };
            assert_eq!(PadIdentity::from_bytes(&sent.to_bytes()), Some(sent));
        }
    }
}

#[test]
fn only_a_controller_on_its_battery_shows_a_level() {
    let shown = |percent| {
        let battery = battery(2, percent);
        (battery.kind, battery.level)
    };
    assert_eq!(shown(0), (Battery::NIMH, 0));
    assert_eq!(shown(9), (Battery::NIMH, 0));
    assert_eq!(shown(10), (Battery::NIMH, 1));
    assert_eq!(shown(40), (Battery::NIMH, 2));
    assert_eq!(shown(70), (Battery::NIMH, 3));
    assert_eq!(shown(100), (Battery::NIMH, 3));
    // A client that doesn't know the charge must not look empty.
    assert_eq!(shown(255), (Battery::UNKNOWN, Battery::FULL));
    // Unknown, none, charging, on the cable, full.
    for charge in [0, 1, 3, 4, 5] {
        assert_eq!(battery(charge, 5), Battery::default());
    }
}

#[test]
fn a_list_of_devices_ends_with_its_empty_string() {
    let list = |text: &str| listed(&text.encode_utf16().collect::<Vec<_>>());
    let path = |text: &str| wide(text);
    assert_eq!(list("one\0two\0\0"), [path("one"), path("two")]);
    assert_eq!(list("one\0\0left over\0"), [path("one")]);
    assert!(list("\0").is_empty());
    assert!(list("\0\0").is_empty());
}

#[test]
fn rumble_is_reported_once_per_change() {
    let mut seen = 0;
    let feedback = |sequence, large_motor, small_motor| Feedback {
        sequence,
        large_motor,
        small_motor,
        led: 6,
    };
    assert_eq!(rumble(&mut seen, feedback(0, 0, 0)), None, "a new pad");
    let on = rumble(&mut seen, feedback(1, 255, 1));
    assert_eq!(on, Some((4, vec![255, 255, 1, 1, 0, 0, 0, 0])));
    assert_eq!(rumble(&mut seen, feedback(1, 255, 1)), None);
    // On and off again between two polls still says off.
    let off = rumble(&mut seen, feedback(3, 0, 0));
    assert_eq!(off, Some((4, vec![0; 8])));
}

/// The four player numbers are the whole process's, and plain `cargo test` runs these at once.
pub(in crate::input) fn players_alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A pad without a driver, which writes down what it is sent.
struct Recorded(Arc<Mutex<Vec<Submit>>>);
impl Device for Recorded {
    fn submit(&self, next: Submit) -> Result<()> {
        self.0.lock().unwrap().push(next);
        Ok(())
    }
    fn feedback(&self) -> Result<Feedback> {
        Ok(Feedback::default())
    }
}

/// A client for one session, whose pads start at once and write down what they are sent and
/// for which session they were asked.
pub(in crate::input) fn recorded(
    session: Option<u32>,
    sent: Arc<Mutex<Vec<Submit>>>,
    asked: Arc<Mutex<Vec<Option<u32>>>>,
) -> Client {
    Client {
        plug: Arc::new(move |_, session, _, _: &AtomicBool| {
            asked.lock().unwrap().push(session);
            Ok(Box::new(Recorded(sent.clone())))
        }),
        ..Client::open(session)
    }
}

/// A client whose pads start as `plug` says.
pub(in crate::input) fn client(
    plug: impl Fn(u8, &AtomicBool) -> Result<Box<dyn Device>> + Send + Sync + 'static,
) -> Client {
    Client {
        plug: Arc::new(move |player, _, _, cancelled: &AtomicBool| plug(player, cancelled)),
        ..Client::open(None)
    }
}

pub(in crate::input) const SOON: Duration = Duration::from_secs(5);

/// Polls as the gamepad thread does until the slot's pad runs.
fn ready(client: &mut Client, slot: u32) {
    let running = wait_until(Instant::now() + SOON, || {
        client.feedback(slot).unwrap();
        matches!(client.pads.get(&slot), Some(Place::Ready(_))).then_some(())
    });
    assert!(running.is_some(), "slot {slot} did not start");
}

#[test]
fn a_pad_that_starts_slowly_holds_no_other_up_and_begins_with_the_newest_state() {
    let _alone = players_alone();
    let sent: [Arc<Mutex<Vec<Submit>>>; 2] = Default::default();
    let go = Arc::new(AtomicBool::new(false));
    let mut client = client({
        let (sent, go) = (sent.clone(), go.clone());
        move |player, _| {
            wait_until(Instant::now() + 4 * SOON, || {
                (player != 0 || go.load(Ordering::Acquire)).then_some(())
            });
            Ok(Box::new(Recorded(sent[usize::from(player)].clone())))
        }
    });
    let asked = Instant::now();
    client.plug(0).unwrap();
    client.plug(1).unwrap();
    ready(&mut client, 1);
    client.submit(1, 0x1000, 0, 0, &[0; 4]).unwrap();
    assert_eq!(
        sent[1].lock().unwrap().last().unwrap().state.buttons,
        0x1000
    );
    // The slow one takes its input and has nothing to say yet.
    client.battery(0, 2, 50).unwrap();
    client.submit(0, 0x2000, 9, 0, &[0; 4]).unwrap();
    client.submit(0, 0x4000, 0, 7, &[1, 2, 3, 4]).unwrap();
    assert_eq!(client.feedback(0).unwrap(), None);
    assert!(sent[0].lock().unwrap().is_empty());
    assert!(asked.elapsed() < 3 * SOON, "a slow start held the thread");

    go.store(true, Ordering::Release);
    ready(&mut client, 0);
    let begins = Submit {
        state: state(0x4000, 0, 7, &[1, 2, 3, 4]),
        battery: battery(2, 50),
    };
    assert_eq!(*sent[0].lock().unwrap(), [begins]);
}

#[test]
fn a_controller_that_leaves_while_its_pad_starts_frees_its_player() {
    let _alone = players_alone();
    let mut client = client(|_, cancelled| {
        let left = wait_until(Instant::now() + 4 * SOON, || {
            cancelled.load(Ordering::Acquire).then_some(())
        });
        assert!(left.is_some(), "nobody told the start to stop");
        bail!("cancelled")
    });
    let asked = Instant::now();
    for _ in 0..3 {
        for slot in 0..u32::from(MAX_PADS) {
            client.plug(slot).unwrap();
        }
    }
    client.unplug(2);
    assert!(client.feedback(2).is_err());
    // All four numbers are taken but for the one just given back.
    client.plug(2).unwrap();
    assert!(asked.elapsed() < SOON);
    assert!(client.failed.is_none(), "leaving is no failure");
    // The next test finds four free numbers.
    for slot in 0..u32::from(MAX_PADS) {
        client.unplug(slot);
    }
    for thread in client.leaving.drain(..) {
        thread.join().unwrap();
    }
}

/// A pad nobody took in must not stay plugged in and keep a player's number, whether it had
/// started just before its controller left or just after.
#[test]
fn a_pad_whose_controller_left_is_unplugged_at_once() {
    let _alone = players_alone();
    let sent: Arc<Mutex<Vec<Submit>>> = Arc::default();
    let late = Arc::new(AtomicBool::new(false));
    let mut client = client({
        let (sent, late) = (sent.clone(), late.clone());
        move |_, cancelled| {
            if late.load(Ordering::Acquire) {
                // Its last look at `cancelled` came too early.
                wait_until(Instant::now() + SOON, || {
                    cancelled.load(Ordering::Acquire).then_some(())
                });
            }
            Ok(Box::new(Recorded(sent.clone())))
        }
    });
    // This test and `plug` hold the list, and each pad that is plugged in.
    let plugged = || Arc::strong_count(&sent) - 2;
    client.plug(0).unwrap();
    let finished = wait_until(Instant::now() + SOON, || match client.pads.get(&0) {
        Some(Place::Starting(starting)) if starting.thread.is_finished() => Some(()),
        _ => None,
    });
    assert!(finished.is_some());
    assert_eq!(plugged(), 1);
    client.unplug(0);
    assert_eq!(plugged(), 0, "started just before");

    late.store(true, Ordering::Release);
    client.plug(0).unwrap();
    client.unplug(0);
    // Nothing asks the client again.
    let gone = wait_until(Instant::now() + SOON, || {
        let ended = client.leaving.iter().all(JoinHandle::is_finished);
        (ended && plugged() == 0).then_some(())
    });
    assert!(gone.is_some(), "started just after");
}

/// The gamepad thread over pads that start as `plug` says.
fn thread(
    plug: impl Fn(u8, &AtomicBool) -> Result<Box<dyn Device>> + Clone + Send + Sync + 'static,
    warnings: Arc<butterpollo_session::session::Warnings>,
) -> GamepadThread {
    let open = move || Ok(Gamepads::on_xinput(client(plug.clone())));
    GamepadThread::spawn_reported(open, warnings).unwrap()
}

fn arrival(id: u8) -> Event {
    Event::Arrival {
        id,
        kind: 1,
        capabilities: 0,
        buttons: 0,
    }
}

/// A game may look for controllers only once, as it starts.
#[test]
fn a_launch_waits_until_games_can_see_the_pad_and_no_other_pad_does() {
    let _alone = players_alone();
    let go = Arc::new(AtomicBool::new(false));
    let pads = thread(
        {
            let go = go.clone();
            move |player, cancelled| {
                wait_until(Instant::now() + 4 * SOON, || {
                    let done = player != 0
                        || go.load(Ordering::Acquire)
                        || cancelled.load(Ordering::Acquire);
                    done.then_some(())
                });
                Ok(Box::new(Recorded(Arc::default())))
            }
        },
        Default::default(),
    );
    pads.send(arrival(0));
    pads.send(arrival(1));
    assert!(pads.wait_ready(0b10, SOON), "the slow pad held it up");
    assert!(!pads.wait_ready(0b01, Duration::from_millis(200)));
    go.store(true, Ordering::Release);
    assert!(pads.wait_ready(0b11, SOON));
}

#[test]
fn a_launch_hears_why_a_pad_did_not_start() {
    let _alone = players_alone();
    let told = |warnings: &butterpollo_session::session::Warnings| {
        wait_until(Instant::now() + SOON, || {
            let warnings = warnings.snapshot();
            let warning = warnings
                .iter()
                .find(|warning| warning.code == "input_gamepad_injection")?;
            warning.message.contains("(Code 52)").then_some(())
        })
        .is_some()
    };
    let warnings: Arc<butterpollo_session::session::Warnings> = Arc::default();
    let pads = thread(|_, _| bail!("no driver (Code 52)"), warnings.clone());
    pads.send(arrival(0));
    assert!(told(&warnings));
    assert!(!pads.wait_ready(1, Duration::from_millis(100)));
    // The next launch of the same client, while the pad isn't tried again.
    let warnings: Arc<butterpollo_session::session::Warnings> = Arc::default();
    pads.set_warnings(warnings.clone());
    pads.send(arrival(0));
    assert!(told(&warnings));
    assert!(!pads.wait_ready(1, Duration::from_millis(100)));
}

/// The pads ask again for a device that is gone, so a failed start has to look like one: after
/// a sleep the driver may need longer than the first try.
#[test]
fn a_pad_that_did_not_start_is_asked_for_again_later() {
    let _alone = players_alone();
    let sent: Arc<Mutex<Vec<Submit>>> = Arc::default();
    let works = Arc::new(AtomicBool::new(false));
    let mut client = client({
        let (sent, works) = (sent.clone(), works.clone());
        move |_, _| {
            if !works.load(Ordering::Acquire) {
                bail!("Code 52");
            }
            Ok(Box::new(Recorded(sent.clone())))
        }
    });
    client.plug(0).unwrap();
    let error = wait_until(Instant::now() + SOON, || {
        client.submit(0, 1, 0, 0, &[0; 4]).err()
    })
    .expect("the start fails");
    let device = |error: &anyhow::Error| {
        let windows = error.downcast_ref::<windows::core::Error>();
        windows.map(windows::core::Error::code)
    };
    assert_eq!(device(&error), Some(ERROR_DEVICE_REMOVED.to_hresult()));
    assert_eq!(error.to_string(), "Code 52");
    // For a while it is neither started again nor a failure at every poll.
    assert_eq!(client.plug(0).unwrap_err().to_string(), "Code 52");
    assert_eq!(client.feedback(0).unwrap(), None);
    let error = client.submit(0, 1, 0, 0, &[0; 4]).unwrap_err();
    assert_eq!(device(&error), Some(ERROR_DEVICE_REMOVED.to_hresult()));

    works.store(true, Ordering::Release);
    let long_ago = Instant::now().checked_sub(2 * RETRY_AFTER[0]);
    client.failed.as_mut().unwrap().0 = long_ago.expect("Windows runs for a minute");
    let error = client.feedback(0).unwrap_err();
    assert_eq!(device(&error), Some(ERROR_DEVICE_REMOVED.to_hresult()));
    client.plug(0).unwrap();
    ready(&mut client, 0);
    assert!(client.failed.is_none());
}

/// A controller somebody holds comes back within seconds when its driver was only a moment late,
/// and a driver that never starts isn't asked all the time.
#[test]
fn the_rest_after_a_failed_start_grows_with_every_miss_and_ends_with_a_start() {
    let _alone = players_alone();
    let works = Arc::new(AtomicBool::new(false));
    let mut client = client({
        let works = works.clone();
        move |_, _| {
            if !works.load(Ordering::Acquire) {
                bail!("Code 52");
            }
            Ok(Box::new(Recorded(Arc::default())))
        }
    });
    let moved_on = |client: &mut Client, by: Duration| {
        let at = &mut client.failed.as_mut().unwrap().0;
        *at = at.checked_sub(by).expect("Windows runs for a minute");
    };
    // The last rest repeats. Two pads that fail together, as after a sleep, are one miss.
    for rest in RETRY_AFTER.into_iter().chain([RETRY_AFTER[3]]) {
        client.plug(0).unwrap();
        client.plug(1).unwrap();
        for slot in 0..2 {
            wait_until(Instant::now() + SOON, || {
                client.submit(slot, 1, 0, 0, &[0; 4]).err()
            })
            .expect("the start fails");
        }
        moved_on(&mut client, rest - Duration::from_secs(2));
        assert!(client.plug(0).is_err(), "tried again too early");
        moved_on(&mut client, Duration::from_secs(2));
    }
    works.store(true, Ordering::Release);
    client.plug(0).unwrap();
    ready(&mut client, 0);
    assert_eq!((client.failed.is_none(), client.misses), (true, 0));
}

#[test]
fn a_fifth_pad_is_refused_with_the_reason_until_one_leaves() {
    let _alone = players_alone();
    let mut players: Vec<_> = (0..MAX_PADS)
        .map(|_| Player::reserve().expect("a free number"))
        .collect();
    let numbers: Vec<_> = players.iter().map(|player| player.0).collect();
    assert_eq!(numbers, [0, 1, 2, 3]);
    let refused = Player::reserve().err().expect("no fifth number");
    assert!(refused.to_string().contains("four"), "{refused}");
    // Another client's request for one fails the same way, and isn't held against it later.
    let mut client = Client::open(None);
    assert!(client.plug(0).is_err());
    assert!(client.failed.is_none());
    drop(players.remove(1));
    assert_eq!(Player::reserve().expect("the freed number").0, 1);
}

#[test]
fn a_pad_that_would_not_start_is_not_tried_again_at_once() {
    let _alone = players_alone();
    let mut client = Client::open(None);
    client.failed = Some((Instant::now(), "Code 52".into()));
    let asked = Instant::now();
    let refused = client.plug(3).unwrap_err();
    assert_eq!(refused.to_string(), "Code 52");
    assert!(asked.elapsed() < Duration::from_secs(1));
    // The number it asked for is free again.
    assert!(client.pads.is_empty());
}

#[test]
fn requests_for_a_pad_that_is_not_there_fail() {
    let mut client = Client::open(None);
    assert!(client.submit(0, 0, 0, 0, &[0; 4]).is_err());
    assert!(client.battery(0, 2, 50).is_err());
    assert!(client.feedback(0).is_err());
    // It is as gone as its controller wants it.
    client.unplug(0);
}

/// The pads create a controller again on Windows' "device removed", and open the whole driver
/// again only when it refuses their handle, which an XInput pad's can't mean.
#[test]
fn a_vanished_device_brings_the_pad_back_and_not_the_whole_driver() {
    for code in [
        ERROR_INVALID_HANDLE,
        ERROR_DEVICE_NOT_CONNECTED,
        ERROR_DRIVER_PROCESS_TERMINATED,
    ] {
        let error = gone(code.into());
        assert!(!gamepad_backend::driver_lost(&error), "{error:#}");
        let windows = error.downcast_ref::<windows::core::Error>();
        assert_eq!(windows.unwrap().code(), ERROR_DEVICE_REMOVED.to_hresult());
    }
}

#[test]
fn devices_of_different_pads_never_share_a_name() {
    let names: std::collections::BTreeSet<_> = (0..MAX_PADS)
        .flat_map(|player| (0..NAMES).map(move |name| device_name(player, name)))
        .collect();
    assert_eq!(names.len(), usize::from(MAX_PADS * NAMES));
    // A backslash would end the instance ID early.
    assert!(
        names
            .iter()
            .all(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    );
}

#[test]
fn a_streams_pads_stay_with_its_own_session_only_while_the_host_asks() {
    // A PC that runs no background game: every session reads the pad, as it always did.
    assert_eq!(stream_session(false, || panic!("nobody asks")), None);
    assert_eq!(stream_session(true, || Some(3)), Some(3));
    // The driver takes neither the services' session nor an unknown one. Such a host's pads
    // stay with everybody, and a background game stays closed beside them.
    for unfit in [None, Some(0), Some(u32::MAX)] {
        assert_eq!(stream_session(true, || unfit), None, "{unfit:?}");
    }
}

/// The session and the kind each pad of `client` is asked for, in the order of the slots.
fn asked_for(mut client: Client, slots: u32) -> Vec<(Option<u32>, bool)> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (noted, sent) = (asked.clone(), Arc::default());
    client.plug = Arc::new(move |_, session, private, _: &AtomicBool| {
        noted.lock().unwrap().push((session, private));
        Ok(Box::new(Recorded(Arc::clone(&sent))))
    });
    for slot in 0..slots {
        client.plug(slot).unwrap();
        ready(&mut client, slot);
    }
    asked.lock().unwrap().clone()
}

#[test]
fn each_pad_is_asked_for_whom_its_client_is_for_when_it_is_plugged_in() {
    let _alone = players_alone();
    // A background game's pad is its session's and nobody at the PC plugged it in.
    assert_eq!(asked_for(Client::of_game(7), 1), [(Some(7), true)]);
    assert_eq!(asked_for(Client::open(Some(7)), 1), [(Some(7), false)]);
    assert_eq!(asked_for(Client::open(None), 1), [(None, false)]);

    // A stream that was there before the host could run a background game: the controller
    // that connects afterwards is for this session alone, and the next one after the host
    // stopped is for everybody again.
    let own = crate::process::current_session().ok();
    let own = own.filter(|session| !matches!(*session, 0 | u32::MAX));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (noted, sent) = (asked.clone(), Arc::default());
    let mut client = Client::of_stream();
    client.plug = Arc::new(move |_, session, private, _: &AtomicBool| {
        noted.lock().unwrap().push((session, private));
        Ok(Box::new(Recorded(Arc::clone(&sent))))
    });
    for (slot, keep) in [(0, false), (1, true), (2, false)] {
        keep_stream_pads_to_this_session(keep);
        client.plug(slot).unwrap();
        ready(&mut client, slot);
    }
    keep_stream_pads_to_this_session(false);
    assert_eq!(
        *asked.lock().unwrap(),
        [(None, false), (own, false), (None, false)]
    );
}

#[test]
fn only_an_ordinary_pad_is_announced_as_something_to_pull_out() {
    let has = |private, flag: i32| capabilities(private) & flag as u32 != 0;
    assert!(has(false, SWDeviceCapabilitiesRemovable.0));
    assert!(
        !has(true, SWDeviceCapabilitiesRemovable.0),
        "nobody at the PC plugged in a background game's pad"
    );
    for private in [false, true] {
        // Windows installs our driver without asking, and starts no pad without it.
        assert!(has(private, SWDeviceCapabilitiesSilentInstall.0));
        assert!(has(private, SWDeviceCapabilitiesDriverRequired.0));
    }
}

#[test]
fn a_background_games_pad_asks_windows_for_no_sound() {
    for name in 0..NAMES {
        assert!(!silent(false, name), "somebody plugged an ordinary pad in");
        // The last try goes without the wish, should Windows refuse it.
        assert_eq!(silent(true, name), name + 1 < NAMES);
    }
    let wish = no_connect_sound();
    assert_eq!(wish.CompKey.Key, DEVPKEY_Device_NoConnectSound);
    assert_eq!((wish.Type, wish.BufferSize), (DEVPROP_TYPE_BOOLEAN, 1));
    // SAFETY: the value is a static of that size. Windows takes only 0xff for a yes.
    assert_eq!(unsafe { wish.Buffer.cast::<u8>().read() }, 0xff);
}

#[test]
fn waiting_ends_with_the_answer_or_with_the_time() {
    let mut asked = 0;
    let until = Instant::now() + Duration::from_secs(5);
    let found = wait_until(until, || {
        asked += 1;
        (asked == 3).then_some("here")
    });
    assert_eq!((found, asked), (Some("here"), 3));
    // A time that has passed still asks once.
    assert_eq!(wait_until(Instant::now(), || Some(1)), Some(1));
    assert_eq!(wait_until(Instant::now(), || None::<u8>), None);
}
