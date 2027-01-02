//! The host's curtain: lock order, a replaced app, who may lift it and a resume that follows it.
use super::*;
use crate::process::RunningApp;
use crate::state::test_support::Fixture;
use butterpollo_session::state::App;
use rubylight_native_api::curtain::CurtainPhase;
use std::collections::BTreeMap;

fn launching_steam_app() -> RunningApp {
    let mut app = RunningApp::with_environment(&App::desktop(), BTreeMap::new()).unwrap();
    app.mark_launching();
    app.track_steam(r"C:\not-a-game");
    app
}

/// A curtain for a launching app, `generation` its app's.
fn curtained(f: &Fixture) -> String {
    let app = launching_steam_app();
    assert!(app.curtain_waits());
    let generation = app.generation.clone();
    *f.host.current_app.lock().unwrap() = Some(app);
    f.host
        .curtain
        .begin("launch-1", "device-a", generation.clone(), false);
    generation
}

fn fg(pid: u32, small: bool) -> ForegroundWindow {
    let monitor = [0, 0, 1920, 1080];
    let splash = [560, 315, 1360, 765];
    ForegroundWindow {
        pid,
        window_rect: if small { splash } else { monitor },
        window_monitor_rect: Some(monitor),
        exclusive_fullscreen: false,
    }
}

/// One look that finds the game's window in front, asserting `current_app` is free throughout.
fn look_in_front(f: &Fixture) {
    look_in_front_size(f, ForegroundSize::Fullscreen);
}

fn look_in_front_size(f: &Fixture, size: ForegroundSize) {
    let small = size == ForegroundSize::Small;
    look(
        &f.host,
        |_| {
            assert!(
                f.host.try_current_app().is_some(),
                "pid scan held current_app"
            );
            BTreeSet::from([30])
        },
        |pids| {
            assert!(
                f.host.try_current_app().is_some(),
                "window read held current_app"
            );
            assert_eq!(pids, &BTreeSet::from([30]));
            (vec![(30, false)], Some(fg(30, small)))
        },
        |_| {
            assert!(
                f.host.try_current_app().is_some(),
                "store lookup held current_app"
            );
            false
        },
        |_display, snapshot, pid| {
            assert!(
                f.host.try_current_app().is_some(),
                "foreground_size check held current_app"
            );
            assert_eq!(pid, 30);
            assert_eq!(snapshot.map(|s| s.pid), Some(30));
            size
        },
        || {
            assert!(
                f.host.try_current_app().is_some(),
                "desktop read held current_app"
            );
            false
        },
    );
}

fn look_missing(f: &Fixture) {
    look(
        &f.host,
        |_| BTreeSet::from([30]),
        |_| (vec![], None),
        |_| false,
        |_, _, _| panic!("missing window must not check foreground size"),
        || false,
    );
}

#[test]
fn launch_curtain_never_holds_current_app_during_os_calls() {
    let f = Fixture::new();
    curtained(&f);
    assert!(f.host.curtain.up());
    look_in_front(&f);
    assert!(f.host.curtain.up(), "one look in front is not enough");
    look_in_front(&f);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);
}

#[test]
fn launch_curtain_of_a_replaced_app_fails_instead_of_waiting() {
    let f = Fixture::new();
    curtained(&f);
    *f.host.current_app.lock().unwrap() = Some(launching_steam_app());
    let before = f.host.curtain.revision();
    look(
        &f.host,
        |_| panic!("a replaced app's processes are not read"),
        |_| panic!("a replaced app's windows are not read"),
        |_| false,
        |_, _, _| panic!("a replaced app's foreground geometry is not read"),
        || false,
    );
    let state = f.host.curtain.state_for("launch-1");
    assert_eq!(state.phase, Phase::Failed);
    assert!(!state.reason.is_empty());
    assert!(f.host.curtain.revision() > before);
    assert!(!f.host.curtain.up());
}

#[test]
fn launch_curtain_fails_when_the_app_ends() {
    let f = Fixture::new();
    curtained(&f);
    *f.host.current_app.lock().unwrap() = None;
    look(
        &f.host,
        |_| BTreeSet::new(),
        |_| (vec![], None),
        |_| false,
        |_, _, _| ForegroundSize::Fullscreen,
        || false,
    );
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Failed);
}

#[test]
fn launch_curtain_secure_desktop_asks_for_the_player() {
    let f = Fixture::new();
    curtained(&f);
    look(
        &f.host,
        |_| BTreeSet::new(),
        |_| (vec![], None),
        |_| false,
        |_, _, _| ForegroundSize::Fullscreen,
        || true,
    );
    let snapshot = f.host.curtain.snapshot("device-a");
    assert_eq!(snapshot.phase, CurtainPhase::AttentionNeeded);
    assert!(snapshot.dismissible);
    assert_eq!(snapshot.prompt.unwrap().launcher, "windows");
}

#[test]
fn launch_curtain_is_lifted_only_by_the_device_that_launched() {
    let f = Fixture::new();
    curtained(&f);
    assert!(!f.host.curtain.snapshot("device-b").dismissible);
    assert_eq!(
        f.host.curtain.dismiss("device-b"),
        Err(DismissRefused::NotOwner)
    );
    assert!(f.host.curtain.up());
    let lifted = f.host.curtain.dismiss("device-a").unwrap();
    assert_eq!(lifted.phase, CurtainPhase::Dismissed);
    assert!(!lifted.active && !lifted.dismissible);
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Dismissed);
    // A look after the lift changes nothing.
    look_in_front(&f);
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Dismissed);
    let none = Tracker::default();
    assert_eq!(none.dismiss("device-a"), Err(DismissRefused::NoCurtain));
    assert!(!none.snapshot("device-a").active);
}

#[test]
fn launch_curtain_a_stream_without_one_reads_lifted() {
    let f = Fixture::new();
    curtained(&f);
    let other = f.host.curtain.state_for("launch-0");
    assert_eq!(other.phase, Phase::Ready);
    assert!(other.has(flags::DESKTOP_OR_LAUNCHER));
    f.host
        .curtain
        .begin("launch-2", "device-a", "g".into(), true);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-2").phase, Phase::Ready);
}

#[test]
fn launch_curtain_follows_a_resume_of_the_same_game_by_its_owner() {
    let f = Fixture::new();
    let generation = curtained(&f);
    assert!(!f.host.curtain.rebind("launch-2", "device-b", &generation));
    assert!(
        !f.host
            .curtain
            .rebind("launch-2", "device-a", "another-game")
    );
    assert!(f.host.curtain.rebind("launch-2", "device-a", &generation));
    assert!(f.host.curtain.up());
    assert_eq!(
        f.host.curtain.state_for("launch-2").phase,
        Phase::StartingApp
    );
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);
}

#[test]
fn launch_curtain_is_its_main_screens_alone() {
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    let on = butterpollo_config::config::Config::parse("launch_curtain = true\n").unwrap();
    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    launch.options.extensions.launch_curtain = true;
    assert!(crate::extensions::launch_curtain_stream(&on, &launch));
    // Dual screen's second screen asks too, but the curtain stays its main screen's.
    launch.client.uuid = butterpollo_session::state::second_screen_uuid(&launch.client.uuid);
    assert!(!crate::extensions::launch_curtain_stream(&on, &launch));
    let off = butterpollo_config::config::Config::parse("").unwrap();
    launch.client.uuid = "parity-device".into();
    assert!(!crate::extensions::launch_curtain_stream(&off, &launch));
}

#[test]
fn launch_curtain_holds_small_splash_until_fullscreen_or_settle_grace_expiry() {
    use butterpollo_session::launch_curtain::SETTLE_GRACE;
    // Small splash holds across multiple looks, then lifts once fullscreen takes over.
    let f = Fixture::new();
    curtained(&f);
    for _ in 0..4 {
        look_in_front_size(&f, ForegroundSize::Small);
        assert!(f.host.curtain.up(), "small splash must hold the curtain");
        assert_eq!(
            f.host.curtain.state_for("launch-1").phase,
            Phase::WaitingWindow
        );
    }
    look_in_front_size(&f, ForegroundSize::Fullscreen);
    assert!(f.host.curtain.up(), "first fullscreen look confirms paint");
    look_in_front_size(&f, ForegroundSize::Fullscreen);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);

    // A windowed game that never expands lifts cleanly once SETTLE_GRACE elapses.
    let f = Fixture::new();
    curtained(&f);
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(f.host.curtain.up());
    f.host
        .curtain
        .set_started(Instant::now() - SETTLE_GRACE - Duration::from_secs(1));
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(f.host.curtain.up());
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);
}

#[test]
fn launch_curtain_does_not_count_transient_foreground_mismatch_as_fullscreen() {
    use butterpollo_session::launch_curtain::SETTLE_GRACE;

    // A transient foreground PID mismatch resets front_looks instead of lifting early.
    let f = Fixture::new();
    curtained(&f);
    look_in_front(&f);
    assert!(f.host.curtain.up());
    look_in_front_size(&f, ForegroundSize::Mismatch);
    assert!(
        f.host.curtain.up(),
        "foreground mismatch must not complete READY_LOOKS"
    );
    assert_eq!(
        f.host.curtain.state_for("launch-1").phase,
        Phase::WaitingWindow
    );
    // Repeated mismatches never lift the curtain.
    for _ in 0..4 {
        look_in_front_size(&f, ForegroundSize::Mismatch);
        assert!(f.host.curtain.up());
    }
    // After a mismatch, a full pair of consecutive fullscreen looks is required to lift.
    look_in_front(&f);
    assert!(
        f.host.curtain.up(),
        "mismatch must have reset front_looks to 0"
    );
    look_in_front(&f);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);

    // A transient mismatch during a small windowed game does not extend SETTLE_GRACE forever.
    let f = Fixture::new();
    curtained(&f);
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(f.host.curtain.up());
    let half_grace = SETTLE_GRACE / 2;
    f.host.curtain.set_started(Instant::now() - half_grace);
    look_in_front_size(&f, ForegroundSize::Mismatch);
    assert!(f.host.curtain.up());
    f.host
        .curtain
        .set_started(Instant::now() - SETTLE_GRACE - Duration::from_secs(1));
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(f.host.curtain.up());
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);
}

#[test]
fn launch_curtain_resets_settle_grace_when_splash_closes_before_second_small_window() {
    use butterpollo_session::launch_curtain::SETTLE_GRACE;

    let f = Fixture::new();
    curtained(&f);
    look_in_front_size(&f, ForegroundSize::Small);
    assert!(f.host.curtain.up());
    // Splash closes completely before the real game opens its own small init window.
    look_missing(&f);
    assert!(f.host.curtain.up());
    f.host
        .curtain
        .set_started(Instant::now() - SETTLE_GRACE - Duration::from_secs(1));
    // Second small window opens > SETTLE_GRACE after the first splash: must hold, not lift.
    for _ in 0..3 {
        look_in_front_size(&f, ForegroundSize::Small);
        assert!(
            f.host.curtain.up(),
            "second small window lifted curtain immediately on stale settle timer"
        );
    }
    look_in_front(&f);
    assert!(f.host.curtain.up());
    look_in_front(&f);
    assert!(!f.host.curtain.up());
    assert_eq!(f.host.curtain.state_for("launch-1").phase, Phase::Ready);
}

#[test]
fn launch_curtain_holds_only_weak_display_and_clears_it_on_finish_or_dismiss() {
    use butterpollo_config::config::Config;
    use butterpollo_session::session::Role;

    let f = Fixture::new();
    *f.host.config.write().unwrap() = Config::parse("launch_curtain = true\n").unwrap();
    let app = launching_steam_app();
    *f.host.current_app.lock().unwrap() = Some(app);

    let mut prepared = crate::display_session::test_support::test_prepared(&f.host);
    prepared.output = r"\\.\DISPLAY9".to_owned();
    let limiter = butterpollo_win_io::limiter::Lease::acquire(
        &f.host.directory,
        &Config::default(),
        &prepared.framegen,
    )
    .unwrap();
    let stream_prep = crate::display_session::Ready::prepare((prepared, limiter)).unwrap();
    let ready = Arc::clone(&stream_prep.display);

    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    launch.options.extensions.launch_curtain = true;
    *launch.preparation.lock().unwrap() = Some(Box::new(stream_prep));

    begin_for(&f.host, &launch, false, None);
    drop(launch);
    assert_eq!(
        Arc::strong_count(&ready),
        1,
        "launch curtain must not hold a strong Arc to display_session::Ready"
    );
    assert!(f.host.curtain.up());

    // While Ready is alive, look() resolves the streamed display name via Weak::upgrade.
    let mut seen_display = String::new();
    look(
        &f.host,
        |_| BTreeSet::from([30]),
        |_| (vec![(30, false)], Some(fg(30, true))),
        |_| false,
        |display, _, _| {
            seen_display = display.to_owned();
            ForegroundSize::Small
        },
        || false,
    );
    assert_eq!(seen_display, r"\\.\DISPLAY9");

    // Dropping Ready must free it immediately; h.curtain must not extend its lifetime.
    let weak = Arc::downgrade(&ready);
    drop(ready);
    assert!(
        weak.upgrade().is_none(),
        "h.curtain must never pin display_session::Ready alive after teardown"
    );

    // After Ready is dropped, look() gracefully falls back to empty display name.
    seen_display = "stale".to_owned();
    look(
        &f.host,
        |_| BTreeSet::from([30]),
        |_| (vec![(30, false)], Some(fg(30, false))),
        |_| false,
        |display, _, _| {
            seen_display = display.to_owned();
            ForegroundSize::Fullscreen
        },
        || false,
    );
    assert!(seen_display.is_empty());

    // Finishing the curtain clears Active.display even while Ready is still alive.
    let live = crate::display_session::test_support::retained_output(
        &f.host,
        &Config::default(),
        r"\\.\DISPLAY4",
    );
    let gen_id = f
        .host
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .generation
        .clone();
    f.host.curtain.begin_with_display(
        "launch-finish",
        "device-a",
        gen_id.clone(),
        false,
        Some(Arc::downgrade(&live)),
    );
    assert_eq!(Arc::strong_count(&live), 1);
    look_in_front(&f);
    assert!(f.host.curtain.up());
    look_in_front(&f);
    assert!(!f.host.curtain.up());
    assert!(
        f.host.curtain.locked().as_ref().unwrap().display.is_none(),
        "finishing the curtain must clear Active.display"
    );

    // Dismissing the curtain also clears Active.display immediately.
    f.host.curtain.begin_with_display(
        "launch-dismiss",
        "device-a",
        gen_id,
        false,
        Some(Arc::downgrade(&live)),
    );
    assert!(f.host.curtain.locked().as_ref().unwrap().display.is_some());
    f.host.curtain.dismiss("device-a").unwrap();
    assert!(
        f.host.curtain.locked().as_ref().unwrap().display.is_none(),
        "dismissing the curtain must clear Active.display"
    );
}

#[test]
fn launch_curtain_only_follows_the_requested_steam_game() {
    use butterpollo_config::config::Config;
    use butterpollo_session::session::Role;
    use rubylight_native_api::library::{GameUpdate, UpdateState};
    use rubylight_protocol::launch_curtain::DownloadState;

    let f = Fixture::new();
    *f.host.config.write().unwrap() = Config::parse("launch_curtain = true\n").unwrap();
    *f.host.current_app.lock().unwrap() = Some(launching_steam_app());
    let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
    launch.options.extensions.launch_curtain = true;
    launch.options.extensions.launch_curtain_progress = true;
    let mut app = App::desktop();
    app.extra.insert("steam-id".into(), "42".into());
    let update = GameUpdate {
        state: UpdateState::Paused,
        bytes_done: Some(12),
        bytes_total: Some(70),
    };
    crate::game_updates::fake::seed(
        &f.host,
        [
            (42, update),
            (
                43,
                GameUpdate {
                    bytes_done: Some(50),
                    ..update
                },
            ),
        ]
        .into(),
    );
    begin_for(&f.host, &launch, false, Some(&app));
    let deadline = Instant::now() + Duration::from_secs(3);
    while f.host.curtain.state_for(&launch.id).download.is_none() && Instant::now() < deadline {
        look_missing(&f);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        f.host.curtain.state_for(&launch.id).download,
        Some(Download {
            state: DownloadState::Paused,
            done: 12,
            total: 70,
        })
    );
    look_in_front(&f);
    look_in_front(&f);
    let ready = f.host.curtain.state_for(&launch.id);
    assert_eq!(ready.phase, Phase::Ready);
    assert_eq!(ready.download, None);
}

#[test]
fn launch_curtain_forgets_stale_samples_and_clears_a_completed_update_at_once() {
    use rubylight_protocol::launch_curtain::DownloadState;
    let f = Fixture::new();
    curtained(&f);
    let sample = Download {
        state: DownloadState::Paused,
        done: 1,
        total: 2,
    };
    let now = Instant::now();
    let mut slot = f.host.curtain.locked();
    let active = slot.as_mut().unwrap();
    active.record_download(Ok(Some(sample)), now);
    active.record_download(
        Err(butterpollo_session::steam::ManifestUnavailable),
        now + Duration::from_secs(1),
    );
    assert_eq!(
        active.recent_download(now + Duration::from_secs(2)),
        Some(sample)
    );
    assert_eq!(active.recent_download(now + Duration::from_secs(3)), None);
    active.record_download(Ok(None), now + Duration::from_secs(2));
    assert_eq!(active.recent_download(now + Duration::from_secs(2)), None);
}

#[test]
fn launch_curtain_locked_session_lifts_instead_of_showing_uac_and_skips_lock_check_when_unlocked() {
    // Unlocked desktop: session_locked must not be queried when secure_desktop is false.
    let f = Fixture::new();
    curtained(&f);
    let mut ctx = ();
    look_with(
        &f.host,
        &mut ctx,
        |(), _| BTreeSet::new(),
        |(), _| (vec![], None),
        |(), _| false,
        |_, _, _| ForegroundSize::Fullscreen,
        (
            |()| false,
            |()| panic!("session_locked must not be queried when secure_desktop is false"),
        ),
    );
    assert!(f.host.curtain.up());

    // Locked session on secure desktop: lifts immediately as Ready + DESKTOP_OR_LAUNCHER.
    look_with(
        &f.host,
        &mut ctx,
        |(), _| BTreeSet::new(),
        |(), _| (vec![], None),
        |(), _| false,
        |_, _, _| ForegroundSize::Fullscreen,
        (|()| true, |()| true),
    );
    assert!(!f.host.curtain.up());
    let state = f.host.curtain.state_for("launch-1");
    assert_eq!(state.phase, Phase::Ready);
    assert!(state.has(flags::DESKTOP_OR_LAUNCHER));
    assert!(!state.has(flags::UAC_SECURE_DESKTOP));
}
