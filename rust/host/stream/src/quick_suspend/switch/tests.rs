//! Only a previously offered, idle and owned game can occupy the single journal.
use super::{
    test_support::{first, initially_paused, seed_pause},
    *,
};
use crate::state::test_support::Fixture;
use butterpollo_session::native::LAUNCH;

const GIB: u64 = 1 << 30;

#[test]
fn memory_must_be_measured_and_cover_another_game_plus_headroom() {
    assert!(!fits(None, GIB));
    assert!(!fits(Some(16 * GIB), 0));
    assert!(!fits(Some(8 * GIB - 1), GIB));
    assert!(fits(Some(8 * GIB), 6 * GIB));
    assert!(!fits(Some(8 * GIB), 6 * GIB + 1));
    assert!(!fits(Some(u64::MAX), u64::MAX));
}

#[test]
fn changing_pairing_or_owner_invalidates_permission_before_the_pause() {
    let f = Fixture::new();
    let client = f.client(LAUNCH);
    first(&f, &client.uuid);
    let device = Who::Device(&client);
    assert_eq!(allowed(&f.host, device), Some(client.name.clone()));
    f.host.current_app.lock().unwrap().as_mut().unwrap().owner = "other".into();
    assert!(allowed(&f.host, device).is_none());
    f.host.current_app.lock().unwrap().as_mut().unwrap().owner = client.uuid.clone();
    f.host.paired.write().unwrap().clients[0].enabled = false;
    assert!(allowed(&f.host, device).is_none());
    f.host.paired.write().unwrap().clients[0].enabled = true;
    f.host.paired.write().unwrap().clients[0].perm = 0;
    assert!(allowed(&f.host, device).is_none());
    f.host.paired.write().unwrap().clients.clear();
    assert!(allowed(&f.host, device).is_none());
}

#[test]
fn a_stale_guard_never_takes_or_resumes_the_original() {
    let f = Fixture::new();
    let generation = initially_paused(&f);
    let h = &f.host;
    let _turn = h.transition().unwrap();
    assert!(Switch::park(h, "stale", "the console".into()).is_none());
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        generation
    );
    assert_eq!(status(h).state, State::Suspended);
    assert!(journal::path(&h.directory).exists());
    assert!(!occupied(h));
}

#[test]
fn launch_error_puts_an_existing_pause_back_with_the_same_owner_and_journal() {
    let f = Fixture::new();
    let generation = initially_paused(&f);
    let h = &f.host;
    let _turn = h.transition().unwrap();
    {
        let _attempt = Switch::park(h, &generation, "the console".into()).unwrap();
        assert!(occupied(h));
        assert!(h.current_app.lock().unwrap().is_none());
        assert!(!h.quick_suspend.suspended_now());
        assert_eq!(status(h).reason, Reason::SessionBusy);
        resume_for(h, "prepare the other game");
        assert_eq!(resume(h, Who::Console).reason, Reason::SessionBusy);
        assert!(journal::path(&h.directory).exists());
    }
    assert!(!occupied(h));
    assert!(h.quick_suspend.suspended_now());
    assert_eq!(status(h).suspended_by.as_deref(), Some("Phone"));
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        generation
    );
    assert_eq!(
        journal::load(&h.directory).unwrap().unwrap().since_unix_ms,
        123
    );
}

#[test]
fn quitting_the_second_game_returns_the_first_paused_and_shutdown_thaws_both() {
    for shutdown in [false, true] {
        let f = Fixture::new();
        let generation = initially_paused(&f);
        let h = &f.host;
        let _turn = h.transition().unwrap();
        let attempt = Switch::park(h, &generation, "the console".into()).unwrap();
        *h.current_app.lock().unwrap() =
            Some(RunningApp::with_environment(&App::desktop(), Default::default()).unwrap());
        attempt.commit();
        if shutdown {
            h.stop_app(AppStop::Shutdown {
                deadline: std::time::Instant::now(),
            });
            assert!(h.current_app.lock().unwrap().is_none());
        } else {
            h.stop_app(AppStop::WebUi);
            assert_eq!(
                h.current_app.lock().unwrap().as_ref().unwrap().generation,
                generation
            );
            assert_eq!(status(h).state, State::Suspended);
            resume_for(h, "start the first game");
        }
        assert!(!occupied(h));
        assert!(!h.quick_suspend.suspended());
        assert!(!journal::path(&h.directory).exists());
    }
}

#[test]
fn a_stalled_second_teardown_never_follows_the_return_to_the_first_game() {
    use crate::state::Session;
    use butterpollo_session::session::Role;
    use std::time::{Duration, Instant};

    for (already_draining, first_timeout) in [(true, false), (false, false), (false, true)] {
        let f = Fixture::new();
        let h = &f.host;
        let original = initially_paused(&f);
        let _turn = h.transition().unwrap();
        let attempt = Switch::park(h, &original, "Phone".into()).unwrap();
        *h.current_app.lock().unwrap() =
            Some(RunningApp::with_environment(&App::desktop(), Default::default()).unwrap());
        attempt.commit();
        let second = Session::new(f.launch(f.client(LAUNCH), Role::Stream), Default::default());
        let id = second.launch.id.clone();
        {
            let mut sessions = h.sessions.lock().unwrap();
            sessions.active.insert(id.clone(), second.clone());
            if already_draining {
                sessions.begin_teardown(&second);
            }
        }
        h.stop_app(AppStop::WebUi);
        let mut sessions = h.sessions.lock().unwrap();
        if first_timeout {
            // The thread stopped before it could enter teardown. A driver
            // can hold it again once it finally reaches that point.
            second.stop();
            let now = Instant::now();
            let bound = Duration::from_secs(60);
            assert!(sessions.reap_stuck_teardown(bound, now).is_empty());
            assert!(
                sessions
                    .reap_stuck_teardown(bound, now + bound + Duration::from_secs(1))
                    .is_empty()
            );
            assert!(!sessions.owns_capture());
        }
        if !already_draining {
            sessions.begin_teardown(&second);
        }
        assert!(sessions.owns_capture());
        let later = Instant::now() + Duration::from_secs(61);
        let stop = sessions.reap_stuck_teardown(Duration::from_secs(60), later);
        assert!(stop.is_empty(), "the reaper must not schedule a stop for A");
        assert!(!sessions.teardown.contains_key(&id));
        assert!(!sessions.owns_capture());
        drop(sessions);
        assert_eq!(
            h.current_app.lock().unwrap().as_ref().unwrap().generation,
            original
        );
        assert!(h.quick_suspend.suspended_now());
        resume_for(h, "test cleanup");
    }
}

/// Exercise the actual process snapshot, suspension and rollback on a private
/// child. Use the same portable test command as the process-lifecycle tests.
#[cfg(target_os = "linux")]
#[test]
fn failed_second_start_resumes_the_first_process() {
    let f = Fixture::new();
    let h = &f.host;
    let _turn = h.transition().unwrap();
    let mut app = App::desktop();
    app.name = "First game".into();
    app.cmd = "exec sleep 30".into();
    let game = RunningApp::with_environment(&app, Default::default()).unwrap();
    let generation = game.generation.clone();
    *h.current_app.lock().unwrap() = Some(game);
    let timeout = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let pid = loop {
        if let Ok((plan, _, _)) = process_plan(h)
            && let Some(target) = plan.targets.iter().find(|t| t.name.contains("sleep"))
        {
            break target.pid;
        }
        assert!(
            std::time::Instant::now() < timeout,
            "the child never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let stopped = || {
        std::fs::read_to_string(format!("/proc/{pid}/status"))
            .unwrap()
            .lines()
            .any(|line| line.starts_with("State:\tT"))
    };
    let wait = |expected| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while stopped() != expected {
            assert!(
                std::time::Instant::now() < deadline,
                "child stopped = {expected}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    {
        let _attempt = Switch::park(h, &generation, "the console".into()).unwrap();
        assert!(journal::path(&h.directory).exists());
        wait(true);
    }
    wait(false);
    assert!(!journal::path(&h.directory).exists());
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        generation
    );
}

#[test]
fn a_recovery_journal_cannot_be_parked_as_a_whole_game() {
    struct Partial;
    impl Thaw for Partial {
        fn resume(
            &mut self,
            pid: u32,
            _: u64,
        ) -> Result<butterpollo_session::quick_suspend::Resumed, String> {
            if pid == 4242 {
                return Err("unavailable".into());
            }
            Ok(butterpollo_session::quick_suspend::Resumed::Gone)
        }
    }

    let f = Fixture::new();
    let h = &f.host;
    let generation = initially_paused(&f);
    {
        let mut slot = h.quick_suspend.lock();
        let held = slot.as_mut().unwrap();
        for pid in [4241, 4242] {
            held.journal.processes.push(Record {
                pid,
                started: 12,
                name: "game.exe".into(),
            });
        }
        held.count = 2;
    }
    assert_eq!(
        resume_with(h, Who::Console, &mut Partial).reason,
        Reason::IoOrOsError
    );
    let _turn = h.transition().unwrap();
    assert!(Switch::park(h, &generation, "the console".into()).is_none());
    assert_eq!(
        h.quick_suspend
            .lock()
            .as_ref()
            .unwrap()
            .journal
            .processes
            .len(),
        1
    );
    assert!(!occupied(h));
    assert!(journal::path(&h.directory).exists());
    resume_for(h, "test cleanup");
}

#[test]
fn a_saved_phone_display_never_owns_a_second_game_on_the_pc() {
    let f = Fixture::new();
    let h = &f.host;
    let generation = initially_paused(&f);
    let config = h.config.read().unwrap().clone();
    let display = crate::display_session::tests::retained_display(h, &config);
    h.app_display
        .lock()
        .unwrap()
        .insert("phone".into(), (display, None));
    assert_eq!(
        h.session_facts().retained,
        std::collections::BTreeSet::from(["phone".into()])
    );
    let _turn = h.transition().unwrap();
    let switch = Switch::park(h, &generation, "the console".into()).unwrap();
    *h.current_app.lock().unwrap() =
        Some(RunningApp::with_environment(&App::desktop(), Default::default()).unwrap());
    switch.commit();
    assert!(h.session_facts().retained.is_empty());
    assert!(h.with_session(|machine, _, _| machine.owner().is_none()));
    h.stop_app(AppStop::WebUi);
    // A normal return remains paused. Reconnecting prepares a fresh display.
    assert!(h.session_facts().retained.is_empty());
    assert!(h.quick_suspend.suspended());
    resume_for(h, "test cleanup");
}

#[test]
fn a_reap_queued_before_a_failed_switch_leaves_the_returning_game_alone() {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let f = Fixture::new();
    let h = &f.host;
    let original = first(&f, "phone");
    let held = Arc::strong_count(h);
    {
        let _turn = h.transition().unwrap();
        h.sessions.lock().unwrap().teardown.insert(
            "old-stream".into(),
            Instant::now() - Duration::from_secs(120),
        );
        h.session_tick();
        assert!(h.sessions.lock().unwrap().teardown.is_empty());
        assert!(Arc::strong_count(h) > held);
        seed_pause(&f, &original);
        let _failed = Switch::park(h, &original, "Phone".into()).unwrap();
    }
    // The reaper owns a host reference until after its final check.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(h) > held {
        assert!(Instant::now() < deadline, "reaper did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        original
    );
    assert!(h.quick_suspend.suspended_now());
    resume_for(h, "test cleanup");
}

#[test]
fn a_delayed_cancel_can_only_interrupt_the_preparation_at_receipt() {
    use crate::quit::QuitTarget;
    let f = Fixture::new();
    let h = &f.host;
    let _turn = h.transition().unwrap();
    let old = {
        let _started = h.launch_started("phone");
        QuitTarget::capture(h).unwrap()
    };
    let _new = h.launch_started("phone");
    assert!(!h.stop_launch_at(Some(&old), |device| device == "phone"));
    assert!(!h.launch_stopped());
}

fn tentative_game(f: &Fixture, original: &str) -> Launch {
    offered_game(f, original, butterpollo_session::session::Transport::WebRtc)
}

fn offered_game(
    f: &Fixture,
    original: &str,
    transport: butterpollo_session::session::Transport,
) -> Launch {
    use butterpollo_session::session::Role;
    let h = &f.host;
    let switch = Switch::park(h, original, "Phone".into()).unwrap();
    let mut launch = f.launch(f.client(LAUNCH), Role::Stream);
    launch.transport = transport;
    let mut second = RunningApp::with_environment(&App::desktop(), Default::default()).unwrap();
    second.owner = launch.client.uuid.clone();
    *h.current_app.lock().unwrap() = Some(second);
    h.sessions
        .lock()
        .unwrap()
        .pending
        .insert(launch.id.clone(), launch.clone());
    switch.wait_for_stream(&launch);
    launch
}

#[test]
fn a_browser_quit_captured_before_a_failed_switch_cannot_end_the_restored_game() {
    use crate::quit::{QuitTarget, StopStreams};
    let f = Fixture::new();
    let h = &f.host;
    let original = initially_paused(&f);
    let queued = QuitTarget::capture(h).unwrap();
    {
        let _turn = h.transition().unwrap();
        let _failed = Switch::park(h, &original, "Phone".into()).unwrap();
    }
    assert_eq!(queued.stop_streams(h, "phone", true), StopStreams::Refused);
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        original
    );
    assert!(h.quick_suspend.suspended_now());
    assert!(journal::path(&h.directory).exists());
    resume_for(h, "test cleanup");
}

#[test]
fn quitting_after_the_first_picture_before_teardown_keeps_the_original_paused() {
    use butterpollo_session::session::Transport;

    for transport in [Transport::GameStream, Transport::WebRtc] {
        for delivered in [true, false] {
            let f = Fixture::new();
            let h = &f.host;
            let _turn = h.transition().unwrap();
            let original = initially_paused(&f);
            let launch = offered_game(&f, &original, transport);
            // Model a game paused only for this switch. On failed delivery
            // the host must resume it, on ordinary Quit it must stay paused.
            h.quick_suspend
                .parked
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .was_paused = false;
            let stream = h
                .sessions
                .lock()
                .unwrap()
                .start(launch, Default::default())
                .unwrap();
            if delivered {
                crate::stream::first_picture::sent(&stream);
            }
            stream.stop();
            h.sessions.lock().unwrap().begin_teardown(&stream);
            h.stop_app(AppStop::WebUi);
            assert_eq!(
                h.current_app.lock().unwrap().as_ref().unwrap().generation,
                original
            );
            assert_eq!(h.quick_suspend.suspended_now(), delivered);
            assert_eq!(journal::path(&h.directory).exists(), delivered);
            h.sessions.lock().unwrap().end_teardown(&stream.launch.id);
            resume_for(h, "test cleanup");
        }
    }
}

#[test]
fn rtsp_play_alone_does_not_commit_a_switch() {
    use butterpollo_session::session::Transport;

    for how in ["worker failed", "encoder failed", "picture sent"] {
        let f = Fixture::new();
        let h = &f.host;
        let _turn = h.transition().unwrap();
        let original = initially_paused(&f);
        let launch = offered_game(&f, &original, Transport::GameStream);
        let stream = h
            .sessions
            .lock()
            .unwrap()
            .start(launch, Default::default())
            .unwrap();
        assert!(!rollback_unconnected(h));
        if how == "worker failed" {
            h.sessions
                .lock()
                .unwrap()
                .fail_start(&stream, "worker did not start");
        } else {
            if how == "picture sent" {
                crate::stream::first_picture::sent(&stream);
            }
            stream.stop();
            let mut sessions = h.sessions.lock().unwrap();
            sessions.begin_teardown(&stream);
            sessions.end_teardown(&stream.launch.id);
        }
        let delivered = how == "picture sent";
        assert_eq!(rollback_unconnected(h), !delivered, "{how}");
        assert_eq!(occupied(h), delivered);
        assert_eq!(
            h.current_app.lock().unwrap().as_ref().unwrap().generation == original,
            !delivered
        );
        if delivered {
            h.stop_app(AppStop::WebUi);
        }
        assert!(h.quick_suspend.suspended_now());
        resume_for(h, "test cleanup");
    }
}

#[test]
fn an_unanswered_or_failed_offer_restores_the_original_pause() {
    use butterpollo_media_policy::rtsp::Negotiated;
    for how in ["setup failed", "expired", "transport failed"] {
        let f = Fixture::new();
        let h = &f.host;
        let _turn = h.transition().unwrap();
        let original = initially_paused(&f);
        let launch = tentative_game(&f, &original);
        let _ = f
            .launch(f.client(LAUNCH), butterpollo_session::session::Role::Stream)
            .timeline
            .finish();
        assert!(!rollback_unconnected(h));
        match how {
            "setup failed" => {
                let cancelled = h.sessions.lock().unwrap().request_stop(Some(&launch.id));
                assert_eq!(cancelled.len(), 1);
            }
            "expired" => {
                let mut sessions = h.sessions.lock().unwrap();
                sessions.pending.get_mut(&launch.id).unwrap().created -=
                    std::time::Duration::from_secs(90);
                assert_eq!(sessions.expire().len(), 1);
            }
            _ => {
                let session = h
                    .sessions
                    .lock()
                    .unwrap()
                    .start(launch, Negotiated::default())
                    .unwrap();
                assert!(!rollback_unconnected(h));
                session.stop();
                h.sessions.lock().unwrap().begin_teardown(&session);
                assert!(!rollback_unconnected(h));
                h.sessions.lock().unwrap().end_teardown(&session.launch.id);
            }
        }
        assert!(rollback_unconnected(h), "{how}");
        assert!(!rollback_unconnected(h));
        assert_eq!(
            h.current_app.lock().unwrap().as_ref().unwrap().generation,
            original
        );
        assert!(h.quick_suspend.suspended_now());
        resume_for(h, "test cleanup");
    }
}

/// The second game ran but its stream never came. The first one goes on with the
/// sound route it had, and gets none if it played on the PC.
#[test]
fn a_late_failure_leaves_the_first_games_sound_where_it_was() {
    use butterpollo_win_io::audio_route::Route;
    use std::sync::Arc;
    for (routed, quit) in [(true, false), (true, true), (false, false)] {
        let f = Fixture::new();
        let h = &f.host;
        let _turn = h.transition().unwrap();
        let original = initially_paused(&f);
        let route = || Some(Arc::new(Route::detached(&h.directory)));
        if routed {
            *h.app_audio.lock().unwrap() = route();
        }
        let launch = tentative_game(&f, &original);
        if !routed {
            // The second launch made one.
            *h.app_audio.lock().unwrap() = route();
        }
        let cancelled = h.sessions.lock().unwrap().request_stop(Some(&launch.id));
        assert_eq!(cancelled.len(), 1);
        if quit {
            h.stop_app(AppStop::WebUi);
        } else {
            assert!(rollback_unconnected(h));
        }
        assert_eq!(
            h.current_app.lock().unwrap().as_ref().unwrap().generation,
            original
        );
        assert_eq!(h.app_audio.lock().unwrap().is_some(), routed);
        // An ordinary end of the first game still gives the sound back.
        resume_for(h, "test cleanup");
        h.stop_app(AppStop::WebUi);
        assert!(h.app_audio.lock().unwrap().is_none());
    }
}

#[test]
fn a_delivered_or_superseded_offer_can_never_roll_back_a_new_game() {
    for how in ["picture sent", "superseded", "replaced"] {
        let f = Fixture::new();
        let h = &f.host;
        let _turn = h.transition().unwrap();
        let original = initially_paused(&f);
        let launch = tentative_game(&f, &original);
        match how {
            "picture sent" => {
                assert!(launch.timeline.finish().is_some());
            }
            "superseded" => {
                let mut newer = launch.clone();
                newer.id = "newer".into();
                superseded(h, &newer);
            }
            _ => {
                let replacement =
                    RunningApp::with_environment(&App::desktop(), Default::default()).unwrap();
                *h.current_app.lock().unwrap() = Some(replacement);
            }
        }
        let expected = h
            .current_app
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .generation
            .clone();
        let cancelled = h.sessions.lock().unwrap().request_stop(Some(&launch.id));
        drop(cancelled);
        assert!(!rollback_unconnected(h), "{how}");
        assert_eq!(
            h.current_app.lock().unwrap().as_ref().unwrap().generation,
            expected
        );
        h.stop_app(AppStop::WebUi);
        assert_eq!(
            h.current_app.lock().unwrap().as_ref().unwrap().generation,
            original
        );
        resume_for(h, "test cleanup");
    }
}

#[test]
fn local_commit_releases_the_paused_games_speakers_and_layout() {
    use butterpollo_win_io::audio_route::Route;
    use std::sync::Arc;
    let f = Fixture::new();
    let h = &f.host;
    let generation = initially_paused(&f);
    let _turn = h.transition().unwrap();
    let display = crate::display_session::tests::retained_display(h, &h.config.read().unwrap());
    let old = Arc::downgrade(&display);
    h.app_display
        .lock()
        .unwrap()
        .insert("phone".into(), (display, None));
    *h.app_audio.lock().unwrap() = Some(Arc::new(Route::detached(&h.directory)));
    // A failed console launch returns the exact same leases.
    drop(Switch::park(h, &generation, "the console".into()).unwrap());
    assert!(h.app_audio.lock().unwrap().is_some());
    assert!(Arc::ptr_eq(
        &old.upgrade().unwrap(),
        &h.app_display.lock().unwrap()["phone"].0
    ));
    let switch = Switch::park(h, &generation, "the console".into()).unwrap();
    *h.current_app.lock().unwrap() =
        Some(RunningApp::with_environment(&App::desktop(), Default::default()).unwrap());
    switch.commit();
    assert!(h.app_audio.lock().unwrap().is_none());
    assert!(old.upgrade().is_none());
    h.stop_app(AppStop::WebUi);
    resume_for(h, "test cleanup");
}

#[test]
fn same_device_can_own_a_new_display_before_the_next_stream_starts() {
    use std::sync::Arc;
    let f = Fixture::new();
    let h = &f.host;
    let generation = initially_paused(&f);
    let _turn = h.transition().unwrap();
    let display = crate::display_session::tests::retained_display(h, &h.config.read().unwrap());
    let old = Arc::downgrade(&display);
    h.app_display
        .lock()
        .unwrap()
        .insert("phone".into(), (display, None));
    let attempt = Switch::park(h, &generation, "Phone".into()).unwrap();
    attempt.prepare_stream(h);
    assert!(
        old.upgrade().is_none(),
        "the second game would join the old screen"
    );
    drop(attempt);
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        generation
    );
    assert!(h.quick_suspend.suspended());
    resume_for(h, "test cleanup");
}

/// Windows moves a window off a monitor that goes, and the display's own
/// teardown no longer finds the paused game. The place is saved before that,
/// for a streamed and a local second game.
#[cfg(windows)]
#[test]
fn the_first_games_window_place_is_saved_before_its_display_goes() {
    use butterpollo_win_io::window_placement::Displaced;
    use std::sync::Arc;
    for streamed in [true, false] {
        let f = Fixture::new();
        let h = &f.host;
        let generation = initially_paused(&f);
        let _turn = h.transition().unwrap();
        let me = std::process::id();
        let started = butterpollo_win_io::process::usage(me).unwrap().started;
        {
            let mut current = h.current_app.lock().unwrap();
            let game = current.as_mut().unwrap();
            game.set_game_for_test([(me, started)].into());
            game.display = Some("phone's display".into());
        }
        let display = crate::display_session::test_support::retained_virtual(
            h,
            &h.config.read().unwrap(),
            "phone's display",
        );
        let alive = Arc::downgrade(&display);
        h.app_display
            .lock()
            .unwrap()
            .insert("phone".into(), (display, None));
        let attempt = Switch::park(h, &generation, "Phone".into()).unwrap();
        let host = h.clone();
        let seen = alive.clone();
        crate::display_session::game_windows::CAPTURE.set(Some(Box::new(move |pids, output| {
            assert!(pids.contains(&me));
            assert_eq!(output, "output of phone's display");
            assert!(seen.upgrade().is_some(), "Windows already moved the window");
            assert!(host.quick_suspend.parked.try_lock().is_ok());
            Some(Displaced::default())
        })));
        if streamed {
            attempt.prepare_stream(h);
            drop(attempt);
        } else {
            *h.current_app.lock().unwrap() =
                Some(RunningApp::with_environment(&App::desktop(), Default::default()).unwrap());
            attempt.commit();
            h.stop_app(AppStop::WebUi);
        }
        assert!(alive.upgrade().is_none());
        let mut current = h.current_app.lock().unwrap();
        let game = current.as_mut().unwrap();
        assert_eq!(game.generation, generation);
        assert!(game.displaced.take().is_some(), "the place was not saved");
        // The test's own process must not be closed with the game.
        game.set_game_for_test(Default::default());
        drop(current);
        resume_for(h, "test cleanup");
    }
}

#[test]
fn queued_cancel_cannot_follow_a_tracked_game_through_a_rollback() {
    let f = Fixture::new();
    let generation = initially_paused(&f);
    let h = &f.host;
    let owner = f.client(u32::MAX).uuid;
    h.current_app.lock().unwrap().as_mut().unwrap().owner = owner.clone();
    h.starts.foreground("", &owner, &generation);
    let ticket = h.starts.latest(&owner).unwrap();
    {
        let _turn = h.transition().unwrap();
        let _attempt = Switch::park(h, &generation, "the console".into()).unwrap();
        assert!(h.starts.latest(&owner).is_none());
    }
    assert_eq!(
        crate::quit::cancel_start(h, &owner, ticket),
        crate::quit::QuitOutcome::Changed
    );
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        generation
    );
}
