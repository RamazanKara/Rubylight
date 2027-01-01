//! Which streams and launches a quit ends, and who may ask for it.

use crate::launch::test_support::{finish_on_stop, running_app};

#[test]
fn stopping_streams_does_not_wait_for_remote_sessions_it_leaves_running() {
    use super::{StopStreams, stop_streams};
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let monitor = f.session(client.clone(), Role::RemoteMonitor);
    let input = f.session(client, Role::InputOnly);
    for terminate in [None, Some("anyone")] {
        let started = Instant::now();
        assert_eq!(stop_streams(&f.host, terminate), StopStreams::Stopped);
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(!monitor.stopping() && !input.stopping());
    }
}

#[test]
fn stopping_streams_ends_a_stream_and_waits_for_it_to_leave() {
    use super::{StopStreams, stop_streams};
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    let stream = f.session(f.client(u32::MAX), Role::Stream);
    let worker = finish_on_stop(&f.host, &stream);
    assert_eq!(stop_streams(&f.host, None), StopStreams::Stopped);
    assert!(stream.stopping());
    worker.join().unwrap();
}

#[test]
fn only_the_games_owner_may_terminate_it_while_remote_sessions_are_active() {
    use crate::quit::{StopStreams, stop_streams, terminate_refused};
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    // No game, nothing to refuse.
    assert!(!terminate_refused(&f.host, "other"));
    running_app(&f, "owner");
    assert!(!terminate_refused(&f.host, "other"));
    let monitor = f.session(f.client(u32::MAX), Role::RemoteMonitor);
    assert!(terminate_refused(&f.host, "other"));
    assert!(!terminate_refused(&f.host, "owner"));
    // A refused stop changes nothing.
    assert_eq!(stop_streams(&f.host, Some("other")), StopStreams::Refused);
    assert!(f.host.current_app.lock().unwrap().is_some());
    assert!(!monitor.stopping());
    // Ending the remote session lifts the guard.
    monitor.stop();
    assert!(!terminate_refused(&f.host, "other"));
    assert_eq!(stop_streams(&f.host, Some("other")), StopStreams::Stopped);
    assert!(f.host.current_app.lock().unwrap().is_none());
}

#[test]
fn non_terminating_switch_enforces_owner_webrtc_exclusivity_and_preserves_nucleus_streams() {
    use crate::quit::{StopStreams, stop_streams_for};
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::{Role, Seat, Transport};
    let f = Fixture::new();
    running_app(&f, "owner");

    // Terminating switch (`stop_app = true`) is refused when `RemoteMonitor` is active and owned by another device.
    let mut owner_client = f.client(u32::MAX);
    owner_client.uuid = "owner".into();
    let owner_stream = f.session(owner_client.clone(), Role::Stream);
    let monitor = f.session(owner_client.clone(), Role::RemoteMonitor);
    assert_eq!(
        stop_streams_for(&f.host, "other", true),
        StopStreams::Refused
    );
    assert!(!owner_stream.stopping());
    assert!(!monitor.stopping());

    // Non-terminating resume/takeover (`stop_app = false`) is allowed despite `RemoteMonitor`
    // when no active WebRTC `Role::Stream` holds exclusivity, leaving the app and `RemoteMonitor` running.
    let owner_worker = finish_on_stop(&f.host, &owner_stream);
    assert_eq!(
        stop_streams_for(&f.host, "other", false),
        StopStreams::Stopped
    );
    owner_worker.join().unwrap();
    assert!(owner_stream.stopping());
    assert!(!monitor.stopping());
    assert!(f.host.current_app.lock().unwrap().is_some());
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .remove(&monitor.launch.id);

    // Active WebRTC stream owned by `owner` blocks another device's non-terminating switch.
    let mut webrtc_launch = f.launch(owner_client.clone(), Role::Stream);
    webrtc_launch.transport = Transport::WebRtc;
    let webrtc_stream = crate::state::Session::new(webrtc_launch, Default::default());
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .insert(webrtc_stream.launch.id.clone(), webrtc_stream.clone());
    assert_eq!(
        stop_streams_for(&f.host, "other", false),
        StopStreams::Refused
    );
    assert!(!webrtc_stream.stopping());

    // A concurrent Nucleus stream is preserved when `owner` switches or stops host streams.
    let mut coop_client = f.client(u32::MAX);
    coop_client.uuid = "coop-player".into();
    let mut coop_launch = f.launch(coop_client, Role::Stream);
    coop_launch.nucleus = Some(Seat {
        session: 1,
        slot: 0,
    });
    let coop_stream = crate::state::Session::new(coop_launch, Default::default());
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .insert(coop_stream.launch.id.clone(), coop_stream.clone());
    let worker = finish_on_stop(&f.host, &webrtc_stream);
    assert_eq!(
        stop_streams_for(&f.host, "owner", false),
        StopStreams::Stopped
    );
    worker.join().unwrap();
    assert!(webrtc_stream.stopping());
    assert!(!coop_stream.stopping());
    assert!(f.host.current_app.lock().unwrap().is_some());
}

#[test]
fn refused_switch_does_not_cancel_callers_launch_and_end_device_stops_launch() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::{Role, Seat, Transport};
    let f = Fixture::new();
    running_app(&f, "owner");

    // Another device holds an active WebRTC stream.
    let mut owner_client = f.client(u32::MAX);
    owner_client.uuid = "owner".into();
    let mut webrtc_launch = f.launch(owner_client.clone(), Role::Stream);
    webrtc_launch.transport = Transport::WebRtc;
    let webrtc_stream = crate::state::Session::new(webrtc_launch, Default::default());
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .insert(webrtc_stream.launch.id.clone(), webrtc_stream.clone());

    // Caller `other` currently has an in-progress launch; refusing its non-terminating
    // switch must not cancel its own launch cancellation handle.
    let transition = f.host.launch_transition.lock().unwrap();
    let _started = f.host.launch_started("other");
    assert_eq!(
        crate::quit::stop_streams_for(&f.host, "other", false),
        crate::quit::StopStreams::Refused
    );
    assert!(!f.host.launch_stopped());

    // end_device stops an in-progress launch of either screen of the device.
    drop(_started);
    let _second = f
        .host
        .launch_started(&butterpollo_session::state::second_screen_uuid("other"));
    let host = f.host.clone();
    let ended = std::thread::spawn(move || {
        crate::device_access::end_device(&host, "other");
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !f.host.launch_stopped() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(f.host.launch_stopped());
    drop(_second);
    drop(transition);
    ended.join().unwrap();

    // Concurrent Nucleus stream is untouched when host streams stop.
    let mut coop_client = f.client(u32::MAX);
    coop_client.uuid = "coop-1".into();
    let mut coop_launch = f.launch(coop_client, Role::Stream);
    coop_launch.nucleus = Some(Seat {
        session: 7,
        slot: 0,
    });
    let coop_stream = crate::state::Session::new(coop_launch, Default::default());
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .insert(coop_stream.launch.id.clone(), coop_stream.clone());
    let canceled = f.host.sessions.lock().unwrap().stop_host_streams();
    drop(canceled);
    assert!(webrtc_stream.stopping());
    assert!(!coop_stream.stopping());

    // end_all_devices stops any in-flight launch across all devices.
    let transition = f.host.launch_transition.lock().unwrap();
    let _any_launch = f.host.launch_started("someone-else");
    let host = f.host.clone();
    let ended_all = std::thread::spawn(move || {
        crate::device_access::end_all_devices(&host);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !f.host.launch_stopped() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(f.host.launch_stopped());
    drop(_any_launch);
    drop(transition);
    ended_all.join().unwrap();
}

#[test]
fn terminate_confirmation_and_vacated_background_share_device_identity_across_screens() {
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    running_app(&f, "owner");
    let _monitor = f.session(f.client(u32::MAX), Role::RemoteMonitor);
    let owner_second = butterpollo_session::state::second_screen_uuid("owner");
    assert!(crate::device_access::same_device("owner", &owner_second));
    assert!(!crate::quit::terminate_refused(&f.host, &owner_second));
    assert!(crate::quit::quit_vacated_background(&f.host, &owner_second, false).is_none());
}

#[test]
fn a_browser_quit_only_stops_the_stream_that_confirmed_it() {
    use super::{QuitTarget, StopStreams};
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    let owner = f.client(u32::MAX);
    running_app(&f, &owner.uuid);
    let first = f.session(owner.clone(), Role::Stream);
    let target = QuitTarget::capture(&f.host).unwrap().on_stream(&first);
    assert!(target.matches(&f.host));
    let turn = f.host.launch_transition.lock().unwrap();
    let queued = {
        let host = f.host.clone();
        let device = owner.uuid.clone();
        std::thread::spawn(move || target.stop_streams(&host, &device, true))
    };
    // A replacement tab streams the same foreground launch before Quit gets the lock.
    first.stop();
    f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .remove(&first.launch.id);
    let second = f.session(owner.clone(), Role::Stream);
    drop(turn);
    assert_eq!(queued.join().unwrap(), StopStreams::Refused);
    assert!(!second.stopping());
    assert!(f.host.current_app.lock().unwrap().is_some());

    let target = QuitTarget::capture(&f.host).unwrap().on_stream(&second);
    let worker = finish_on_stop(&f.host, &second);
    assert_eq!(
        target.stop_streams(&f.host, &owner.uuid, true),
        StopStreams::Stopped
    );
    worker.join().unwrap();
    assert!(f.host.current_app.lock().unwrap().is_none());
}

/// Each action names the only object Cancel may touch. Busy and Ignore
/// touch nothing. Ordinary delegates to the existing desktop and private
/// game rules, including a foreign game left without a stream.
#[test]
fn cancel_table_for_both_screens_and_every_coop_seat() {
    use super::{Cancel, QuitTarget};
    use crate::nucleus::PlayerLaunch;
    use butterpollo_session::state::second_screen_uuid;
    use std::sync::Weak;

    let client = "device";
    let second = second_screen_uuid(client);
    let playing = PlayerLaunch {
        client: client.into(),
        id: "original".into(),
        session: 2,
        app_id: 7,
        background: false,
        held: true,
    };
    let held = PlayerLaunch {
        held: false,
        ..playing.clone()
    };
    let other = PlayerLaunch {
        client: "other".into(),
        id: "other-seat".into(),
        ..playing.clone()
    };
    let mut cases = 0;
    for (opening, name, stop) in [
        ("none", None, false),
        ("main", Some(client), true),
        ("second", Some(second.as_str()), true),
        ("resume", Some(client), true),
        ("other", Some("other"), false),
    ] {
        for busy in [false, true] {
            use Cancel::{Busy, Desktop, Held, Ignore, Ordinary, Playing};
            let release = if busy { Busy } else { Held(&held) };
            let play = Playing(&playing);
            // Columns are no desktop, ours, another player's, and abandoned.
            for (seat, memory, expected) in [
                (None, false, [Ordinary, Desktop, Ordinary, Ordinary]),
                (None, true, [Ordinary, Desktop, Ignore, Ignore]),
                (Some(&playing), false, [play, Desktop, play, play]),
                (Some(&playing), true, [play, Desktop, play, play]),
                (Some(&held), false, [release, Desktop, release, release]),
                (Some(&held), true, [release, Desktop, release, release]),
            ] {
                for (owner, answer) in [None, Some(client), Some("other"), Some("")]
                    .into_iter()
                    .zip(expected)
                {
                    let target = QuitTarget {
                        generation: owner.map(|_| "desktop".to_owned()),
                        owner: owner.map(str::to_owned),
                        returns: 0,
                        stream: None,
                        isolated: None,
                        players: std::iter::once(&other).chain(seat).cloned().collect(),
                        last_coop: memory.then(|| client.to_owned()).into_iter().collect(),
                        preparing: name.map(|device| (device.to_owned(), Weak::new())),
                    };
                    assert_eq!(
                        target.cancel_for(client, busy),
                        if stop { Cancel::Opening } else { answer },
                        "{opening}, desktop {owner:?}, seat {seat:?}, memory {memory}, busy {busy}"
                    );
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 240);
}
