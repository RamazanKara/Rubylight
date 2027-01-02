//! Unit tests for host per-device game settings file swapping.

use super::*;
use crate::state::test_support::Fixture;

/// The app, in the host's library, and its settings file in a folder of its own.
fn game(f: &Fixture) -> (App, PathBuf, BTreeMap<String, String>) {
    let folder = f.host.directory.join("game");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("Settings.ini");
    std::fs::write(&file, "pc").unwrap();
    let app: App = serde_json::from_value(json!({
        "name": "Game",
        "uuid": "game-1",
        "game-settings-files": ["%GameDir%\\Settings.ini"],
    }))
    .unwrap();
    f.host.apps.write().unwrap().push(app.clone());
    // Windows names are compared without regard to case.
    let environment =
        BTreeMap::from([("GAMEDIR".to_owned(), folder.to_string_lossy().into_owned())]);
    (app, file, environment)
}

fn args(device: &str) -> HashMap<String, String> {
    HashMap::from([
        ("clientUuid".to_owned(), device.to_owned()),
        ("clientName".to_owned(), format!("{device} name")),
    ])
}

fn read(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap()
}

#[test]
fn a_launch_swaps_the_devices_copy_in_and_the_app_stopping_puts_the_pcs_back() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .expect("the app lists a file");
    std::fs::write(&file, "tv").unwrap();
    let shown = status(&f.host, "game-1").unwrap();
    assert_eq!(shown["pending"][0]["running"], true);
    assert_eq!(shown["pending"][0]["deviceName"], "tv name");
    drop(swap);
    assert_eq!(read(&file), "pc");
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    assert_eq!(read(&file), "tv", "the TV's copy is in place");
    drop(swap);
    assert_eq!(read(&file), "pc");
    assert!(
        status(&f.host, "game-1").unwrap()["pending"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_launch_without_a_device_or_files_swaps_nothing_and_a_missing_file_fails_it() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let plain: App = serde_json::from_value(json!({"name": "Plain"})).unwrap();
    assert!(
        launching(&f.host, &plain, &args("tv"), &environment)
            .unwrap()
            .is_none()
    );
    assert!(
        launching(&f.host, &app, &HashMap::new(), &environment)
            .unwrap()
            .is_none(),
        "a console launch has no device"
    );
    std::fs::remove_file(&file).unwrap();
    let error = launching(&f.host, &app, &args("tv"), &environment)
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("does not exist"), "{error:#}");
    assert!(
        format!("{error:#}").contains("Game did not start"),
        "{error:#}"
    );
    let unset = launching(&f.host, &app, &args("tv"), &BTreeMap::new())
        .err()
        .unwrap();
    assert!(format!("{unset:#}").contains("not set"), "{unset:#}");
}

#[test]
fn a_game_that_outlives_its_app_keeps_the_files_until_it_closes() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let mut swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let program = f.host.directory.join("game").join("Outlives.exe");
    let program = Watched {
        pid: 4242,
        started: 99,
        program: program.to_string_lossy().into_owned(),
    };
    swap.watch([program.clone()]);
    locked(&RUNNING).insert((4242, 99));
    std::fs::write(&file, "tv").unwrap();
    // The app stopped, but the game it started still runs.
    drop(swap);
    assert_eq!(
        read(&file),
        "tv",
        "the PC's file waits for the game to close"
    );
    assert!(
        !retry(&f.host),
        "the running game is adopted, not a failure to retry"
    );
    assert_eq!(read(&file), "tv");
    let running = f
        .host
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .is_some_and(|app| app.exited(None).unwrap());
    assert!(!running, "the adopted game still runs");
    // The game writes its settings as it exits, then closes.
    std::fs::write(&file, "tv-exit").unwrap();
    locked(&RUNNING).remove(&(4242, 99));
    let finished = f
        .host
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .is_some_and(|app| app.exited(None).unwrap());
    assert!(finished, "the adopted game is noticed when it closes");
    f.host.stop_app(crate::state::AppStop::Test);
    assert_eq!(read(&file), "pc");
    let key = game_settings::app_key(&app);
    let copy = store(&f.host.directory).device_copy(
        &key,
        "tv",
        &game_settings::file_key("%GameDir%\\Settings.ini"),
    );
    assert_eq!(read(&copy), "tv-exit");
}

#[test]
fn a_swap_stuck_on_a_process_is_put_back_from_the_console() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let mut swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    swap.watch([Watched {
        pid: 5151,
        started: 3,
        program: "C:\\Windows\\SystemApps\\msedgewebview2.exe".into(),
    }]);
    locked(&RUNNING).insert((5151, 3));
    std::fs::write(&file, "tv").unwrap();
    assert!(
        release(&f.host, &id).is_err(),
        "not while the app still streams"
    );
    drop(swap);
    assert_eq!(read(&file), "tv");
    let shown = status(&f.host, "game-1").unwrap();
    assert_eq!(shown["pending"][0]["id"], id.as_str());
    assert!(
        shown["pending"][0]["error"]
            .as_str()
            .unwrap()
            .contains("still running")
    );
    release(&f.host, &id).unwrap();
    locked(&RUNNING).remove(&(5151, 3));
    assert_eq!(read(&file), "pc");
    assert!(
        status(&f.host, "game-1").unwrap()["pending"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_game_guarded_against_process_queries_counts_as_running_while_listed() {
    let game = Watched {
        pid: 7,
        started: 100,
        program: "Game.exe".into(),
    };
    assert!(alive(&game, 100, || unreachable!()));
    assert!(!alive(&game, 101, || unreachable!()), "a later process");
    assert!(alive(&game, 0, || true), "access denied, still listed");
    assert!(!alive(&game, 0, || false), "gone");
}

#[test]
fn a_swap_that_never_saw_its_game_warns_in_the_console() {
    let f = Fixture::new();
    let (app, _, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    drop(swap);
    let warned = |h: &Host| {
        h.warnings
            .snapshot()
            .iter()
            .any(|warning| warning.code == UNWATCHED_WARNING)
    };
    assert!(warned(&f.host));
    let mut swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    swap.watch([Watched {
        pid: 6161,
        started: 5,
        program: "Game.exe".into(),
    }]);
    drop(swap);
    assert!(!warned(&f.host), "cleared once the game was seen");
}

#[test]
fn a_game_moved_to_another_device_saves_its_settings_for_the_device_now_playing() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    std::fs::write(&file, "tv changes").unwrap();
    // Continue here on the phone: its stream runs.
    hand_over(&swap.handle(), "phone", "phone name");
    assert_eq!(read(&file), "tv changes", "the running game's file stays");
    let key = game_settings::app_key(&app);
    let copy = |device: &str| {
        read(&store(&f.host.directory).device_copy(
            &key,
            device,
            &game_settings::file_key("%GameDir%\\Settings.ini"),
        ))
    };
    assert_eq!(copy("tv"), "tv changes", "the TV keeps what it changed");
    assert_eq!(
        status(&f.host, "game-1").unwrap()["pending"][0]["deviceName"],
        "phone name"
    );
    std::fs::write(&file, "phone changes").unwrap();
    drop(swap);
    assert_eq!(read(&file), "pc");
    assert_eq!(copy("phone"), "phone changes");
    assert_eq!(
        copy("tv"),
        "tv changes",
        "never overwritten with the phone's"
    );
}

#[test]
fn a_cancelled_launch_saves_no_copy_for_the_device() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    assert_eq!(swap.files(), std::slice::from_ref(&file));
    std::fs::write(&file, "half").unwrap();
    swap.cancel();
    assert_eq!(read(&file), "pc");
    let key = game_settings::app_key(&app);
    assert!(!store(&f.host.directory).saved(&key, "tv", "%GameDir%\\Settings.ini"));
}

#[test]
fn what_a_crash_left_is_put_back_by_the_retry() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    std::fs::write(&file, "tv").unwrap();
    // A crash: the swap never finishes, and the next run has none live.
    locked(&LIVE).remove(&swap.id);
    std::mem::forget(swap);
    assert!(!retry(&f.host));
    assert_eq!(read(&file), "pc");
    let key = game_settings::app_key(&app);
    assert!(store(&f.host.directory).saved(&key, "tv", "%GameDir%\\Settings.ini"));
}

/// The journal as a host crash leaves it: the swap is not live, and the game's processes are
/// recorded. The tests' process table says which of them run.
fn crashed(mut swap: Swap, processes: &[Watched]) {
    swap.watch(processes.iter().cloned());
    flush(Some(&swap.id));
    locked(&LIVE).remove(&swap.id);
    std::mem::forget(swap);
}

fn watched(pid: u32, started: u64) -> Watched {
    Watched {
        pid,
        started,
        program: "C:\\Games\\Game\\Game.exe".into(),
    }
}

#[test]
fn a_game_settings_swap_left_by_a_crash_is_adopted_while_its_game_runs() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    locked(&RUNNING).insert((7181, 71));
    crashed(swap, &[watched(7181, 71)]);
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host), "an adopted game is no failure to retry");
    assert_eq!(read(&file), "tv", "the running game's file stays");
    // The orphan is the running app without a stream: a client lists it and can quit it.
    let owner = f
        .host
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .map(|app| app.owner.clone());
    assert_eq!(owner.as_deref(), Some("tv"), "the device that had it");
    assert!(
        f.host
            .current_app
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|app| app.name == "Game"),
        "the orphaned game is the running app"
    );
    assert!(
        f.host.sessions.lock().unwrap().active.is_empty(),
        "no stream is needed to quit it"
    );
    let shown = status(&f.host, "game-1").unwrap();
    assert_eq!(shown["pending"][0]["id"], id.as_str());
    assert_eq!(
        shown["pending"][0]["running"], true,
        "the console shows the adopted game as running"
    );
    // A client quits it: the game is closed, and the files go back.
    locked(&RUNNING).remove(&(7181, 71));
    f.host.stop_app(crate::state::AppStop::Test);
    assert!(f.host.current_app.lock().unwrap().is_none());
    assert_eq!(read(&file), "pc");
    assert!(
        store(&f.host.directory).journal().unwrap().swaps.is_empty(),
        "the journal is cleared"
    );
    let key = game_settings::app_key(&app);
    assert!(
        store(&f.host.directory).saved(&key, "tv", "%GameDir%\\Settings.ini"),
        "what the game held is saved for the device"
    );
}

#[test]
fn a_game_settings_orphan_can_be_put_back_from_the_console_while_it_runs() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    locked(&RUNNING).insert((7184, 84));
    crashed(swap, &[watched(7184, 84)]);
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host));
    let report = release(&f.host, &id).unwrap();
    assert_eq!(
        report.restored,
        std::slice::from_ref(&"%GameDir%\\Settings.ini".to_string())
    );
    assert_eq!(read(&file), "pc");
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
    // The game still runs and can be quit; the released swap is not finished again.
    assert!(f.host.current_app.lock().unwrap().is_some());
    locked(&RUNNING).remove(&(7184, 84));
    f.host.stop_app(crate::state::AppStop::Test);
    assert!(f.host.current_app.lock().unwrap().is_none());
    assert_eq!(read(&file), "pc");
}

#[test]
fn a_game_settings_swap_whose_game_died_is_put_back_not_adopted() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    crashed(swap, &[watched(7182, 72)]);
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host));
    assert_eq!(read(&file), "pc", "the dead game's file goes back");
    assert!(
        f.host.current_app.lock().unwrap().is_none(),
        "a dead game is not adopted"
    );
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
    let key = game_settings::app_key(&app);
    assert!(store(&f.host.directory).saved(&key, "tv", "%GameDir%\\Settings.ini"));
}

#[test]
fn a_game_settings_swap_is_not_adopted_for_a_reused_process_id() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    // The recorded game is gone; its id now belongs to another process.
    locked(&RUNNING).insert((7183, 74));
    crashed(swap, &[watched(7183, 73)]);
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host));
    assert!(
        f.host.current_app.lock().unwrap().is_none(),
        "another process with the same id is not taken for the game"
    );
    assert_eq!(read(&file), "pc");
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
    assert!(
        locked(&RUNNING).contains(&(7183, 74)),
        "the new process is left alone"
    );
    locked(&RUNNING).remove(&(7183, 74));
}

/// Pause the next adoption of swap `id` at `at`, until the returned sender says to go on.
fn pause_adoption_at(
    id: &str,
    at: AdoptPause,
) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel();
    *ADOPT_PAUSE.lock().unwrap() = Some((
        id.to_owned(),
        at,
        Box::new(move || {
            started_tx.send(()).unwrap();
            go_rx.recv().unwrap();
        }),
    ));
    (started_rx, go_tx)
}

/// The console's Put back now must not run between an adoption's journal read and its
/// publication: it would finish the swap, and the adopted app's stop would finish it again.
#[test]
fn a_console_put_back_waits_for_an_adoption_in_flight() {
    let _paused = locked(&ADOPT_PAUSE_LOCK);
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    locked(&RUNNING).insert((7191, 91));
    crashed(swap, &[watched(7191, 91)]);
    std::fs::write(&file, "tv").unwrap();
    let (started, go) = pause_adoption_at(&id, AdoptPause::BeforePublishing);
    let host = f.host.clone();
    let adoption = std::thread::spawn(move || adopt(&host));
    started
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let host = f.host.clone();
    let released = id.clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let putting_back = std::thread::spawn(move || {
        done_tx.send(release(&host, &released).is_ok()).unwrap();
    });
    // Checked after the adoption is let go, so a failure leaves no paused thread behind.
    let released_early = done_rx
        .recv_timeout(std::time::Duration::from_millis(200))
        .is_ok();
    go.send(()).unwrap();
    adoption.join().unwrap();
    let released = released_early
        || done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    putting_back.join().unwrap();
    assert!(
        !released_early,
        "Put back now waits for the adoption in flight"
    );
    assert!(released, "the put-back succeeded");
    assert!(
        f.host.current_app.lock().unwrap().is_some(),
        "the game still runs"
    );
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
    assert_eq!(read(&file), "pc");
    assert!(!locked(&ADOPTED).contains(&id));
    // The adopted app was told its files are back: stopping it does not finish them again.
    locked(&RUNNING).remove(&(7191, 91));
    f.host.stop_app(crate::state::AppStop::Test);
    assert!(f.host.current_app.lock().unwrap().is_none());
    assert!(
        !f.host
            .warnings
            .snapshot()
            .iter()
            .any(|warning| warning.code == WARNING),
        "no second put-back: {:?}",
        f.host.warnings.snapshot()
    );
}

/// An adoption is one state transition: a stopper cannot take the app before its id is
/// recorded, and cannot leave the id behind after the app is gone.
#[test]
fn an_adoption_is_published_whole_so_a_stop_cannot_half_record_it() {
    let _paused = locked(&ADOPT_PAUSE_LOCK);
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    locked(&RUNNING).insert((7192, 92));
    crashed(swap, &[watched(7192, 92)]);
    std::fs::write(&file, "tv").unwrap();
    let (started, go) = pause_adoption_at(&id, AdoptPause::Publishing);
    let host = f.host.clone();
    let adoption = std::thread::spawn(move || adopt(&host));
    started
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let recorded = locked(&ADOPTED).contains(&id);
    // The stop's own close ends the game, which the put-back then finds gone.
    locked(&RUNNING).remove(&(7192, 92));
    let host = f.host.clone();
    let (took_tx, took_rx) = std::sync::mpsc::channel();
    let stopper = std::thread::spawn(move || {
        let app = host.current_app.lock().unwrap().take();
        took_tx.send(()).unwrap();
        drop(app);
    });
    // Checked after the adoption is let go, so a failure leaves no paused thread behind.
    let took_early = took_rx
        .recv_timeout(std::time::Duration::from_millis(200))
        .is_ok();
    go.send(()).unwrap();
    adoption.join().unwrap();
    if !took_early {
        took_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }
    stopper.join().unwrap();
    assert!(recorded, "the id is recorded before the app is visible");
    assert!(
        !took_early,
        "the app is not visible until the whole adoption is published"
    );
    assert!(f.host.current_app.lock().unwrap().is_none());
    assert!(
        !locked(&ADOPTED).contains(&id),
        "the stop took the adoption with the app"
    );
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
    assert_eq!(read(&file), "pc");
    assert!(
        !f.host
            .warnings
            .snapshot()
            .iter()
            .any(|warning| warning.code == WARNING),
        "no put-back failed: {:?}",
        f.host.warnings.snapshot()
    );
}

/// If a stop already took the adopted app out of `current_app` before console Put back now
/// releases its swap, dropping the taken app's `Swap` must not finish it a second time or
/// raise a spurious console warning.
#[test]
fn console_release_after_stop_took_adopted_app_does_not_warn_on_swap_drop() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    locked(&RUNNING).insert((7193, 93));
    crashed(swap, &[watched(7193, 93)]);
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host));
    // Stop takes the adopted app out of `current_app`, then console Put back now runs
    // before the taken app finishes stopping and drops its `Swap`.
    let mut taken = f.host.current_app.lock().unwrap().take().unwrap();
    release(&f.host, &id).unwrap();
    assert_eq!(read(&file), "pc");
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
    locked(&RUNNING).remove(&(7193, 93));
    taken.stop();
    drop(taken);
    assert!(
        !locked(&RELEASED).contains(&id),
        "released id is cleaned up when the stopping swap drops"
    );
    assert!(
        !f.host
            .warnings
            .snapshot()
            .iter()
            .any(|warning| warning.code == WARNING),
        "spurious warning on stopping swap drop after console release: {:?}",
        f.host.warnings.snapshot()
    );
}

/// `adopt_locked` only copies verified-running PIDs into the adopted app's `foreign` set,
/// so a dead or reused PID recorded alongside the live process cannot keep `exited()` false.
#[test]
fn adopt_filters_out_dead_and_reused_pids_from_adopted_app() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    // 7194 is live with its recorded creation time; 7195 is dead; 7196 has a reused PID
    // (different creation time).
    locked(&RUNNING).insert((7194, 94));
    locked(&RUNNING).insert((7196, 999));
    crashed(
        swap,
        &[watched(7194, 94), watched(7195, 95), watched(7196, 96)],
    );
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host));
    {
        let mut current = f.host.current_app.lock().unwrap();
        let adopted = current.as_mut().expect("adopted app");
        assert!(!adopted.exited(None).unwrap());
    }
    // Once the one verified-running PID exits, the adopted app reports exited even though
    // the reused PID (7196, 999) is still running.
    locked(&RUNNING).remove(&(7194, 94));
    {
        let mut current = f.host.current_app.lock().unwrap();
        let adopted = current.as_mut().expect("adopted app");
        assert!(adopted.exited(None).unwrap());
    }
    f.host.stop_app(crate::state::AppStop::Test);
    locked(&RUNNING).remove(&(7196, 999));
    assert_eq!(read(&file), "pc");
}

/// `launching` passes `LIVE ∪ ADOPTED` to `store.begin()` so an adopted swap is treated as
/// active rather than an abandoned crash swap to recover.
#[test]
fn launching_treats_adopted_swaps_as_active() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    let id = swap.id.clone();
    locked(&RUNNING).insert((7197, 97));
    crashed(swap, &[watched(7197, 97)]);
    std::fs::write(&file, "tv").unwrap();
    assert!(!retry(&f.host));
    assert!(locked(&ADOPTED).contains(&id));
    // Even if the adopted game's process has just exited (so `still_running` would not block
    // recovery on its own), `launching` still treats the adopted swap as active because it is
    // in `ADOPTED`, refusing to recover it out from under the running app.
    locked(&RUNNING).remove(&(7197, 97));
    let other_file = file.parent().unwrap().join("Other.ini");
    std::fs::write(&other_file, "pc-other").unwrap();
    let mut other = app.clone();
    other.name = "Other".into();
    other.extra.insert("uuid".into(), json!("game-2"));
    other
        .extra
        .insert("game-settings".into(), json!(["%GameDir%\\Other.ini"]));
    let error = launching(&f.host, &other, &args("phone"), &environment)
        .err()
        .expect("launching must refuse while an adopted swap is active");
    assert!(
        format!("{error:#}").contains("still running"),
        "expected adopted swap to be treated as active, got: {error:#}"
    );
    assert_eq!(
        read(&file),
        "tv",
        "adopted game's settings file was not recovered out from under the adopted app"
    );
    assert_eq!(store(&f.host.directory).journal().unwrap().swaps.len(), 1);
    f.host.stop_app(crate::state::AppStop::Test);
    assert_eq!(read(&file), "pc");
}

#[test]
fn console_coop_adopts_a_running_game_before_starting_any_copies() {
    use crate::nucleus::{fake, start_on_pc};
    let f = Fixture::new();
    f.host.set_reconnect_fixture(Default::default());
    let pc = std::sync::Arc::new(fake::Pc::installed());
    f.host.nucleus.use_pc(pc.clone());
    let (mut app, file, environment) = game(&f);
    app.cmd = format!("\"{}\"", fake::EXE);
    *f.host.apps.write().unwrap().last_mut().unwrap() = app.clone();
    let swap = launching(&f.host, &app, &args("tv"), &environment)
        .unwrap()
        .unwrap();
    locked(&RUNNING).insert((7289, 132));
    crashed(swap, &[watched(7289, 132)]);
    std::fs::write(&file, "tv").unwrap();
    let result = start_on_pc(&f.host, "game-1");
    locked(&RUNNING).remove(&(7289, 132));
    assert_eq!(result.unwrap_err().status, 409);
    assert!(pc.started.lock().unwrap().is_empty());
    assert_eq!(read(&file), "tv");
    f.host.stop_app(crate::state::AppStop::Test);
    assert_eq!(read(&file), "pc");
}

#[test]
fn retry_and_adoption_leave_another_windows_users_swap_untouched() {
    const USER_A: &str = "S-1-5-21-1001";
    const USER_B: &str = "S-1-5-21-1002";

    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching_for(
        &f.host,
        &app,
        &args("tv"),
        &environment,
        Some(USER_A),
        false,
    )
    .unwrap()
    .unwrap();
    let id = swap.id().to_owned();
    // Simulate User A's host crashing while User A's game process is still listed.
    locked(&RUNNING).insert((7310, 140));
    crashed(swap, &[watched(7310, 140)]);
    std::fs::write(&file, "user-a-tv").unwrap();

    // User B signs in: User B must NOT adopt User A's game, must NOT recover User A's files,
    // must NOT force-release User A's swap, and receives no warning naming User A's app/device.
    assert!(!retry_for(&f.host, Some(USER_B)));
    assert!(f.host.current_app.lock().unwrap().is_none());
    assert!(f.host.warnings.snapshot().is_empty());
    assert!(release_for(&f.host, &id, Some(USER_B), true).is_err());
    assert!(release_for(&f.host, &id, None, true).is_err());
    assert_eq!(read(&file), "user-a-tv");
    assert_eq!(store(&f.host.directory).journal().unwrap().swaps.len(), 1);

    // Even after User A's process exits, User B still leaves User A's swap alone.
    locked(&RUNNING).remove(&(7310, 140));
    assert!(!retry_for(&f.host, Some(USER_B)));
    assert_eq!(read(&file), "user-a-tv");
    assert_eq!(store(&f.host.directory).journal().unwrap().swaps.len(), 1);

    // When User A returns, User A's host recovers User A's swap cleanly.
    assert!(!retry_for(&f.host, Some(USER_A)));
    assert_eq!(read(&file), "pc");
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
}

#[test]
fn launching_fails_closed_when_windows_sid_is_required_and_unreadable() {
    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let err = launching_for(&f.host, &app, &args("tv"), &environment, None, true)
        .err()
        .expect("must fail closed when SID is unreadable");
    assert!(
        format!("{err:#}").contains("no signed-in Windows user"),
        "{err:#}"
    );
    assert_eq!(read(&file), "pc");
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
}

#[test]
fn single_user_crash_restart_at_winlogon_then_sign_in_recovers_settings_and_skips_defaultuser0() {
    use butterpollo_session::session::session_return::Owner;
    const USER_A: &str = "S-1-5-21-1001";

    let f = Fixture::new();
    let (app, file, environment) = game(&f);
    let swap = launching_for(&f.host, &app, &args("tv"), &environment, Some(USER_A), true)
        .unwrap()
        .unwrap();
    crashed(swap, &[]);
    std::fs::write(&file, "tv-during-game").unwrap();

    // After reboot, SYSTEM host starts at Winlogon (Owner::Nobody): retrier MUST NOT park
    // (returns true) and must not touch the files yet.
    assert!(
        retrier_step_for(&f.host, &Owner::Nobody, true),
        "retrier must keep polling at Winlogon instead of parking forever"
    );
    assert_eq!(read(&file), "tv-during-game");

    // During "I forgot my PIN" (Owner::Windows / defaultuser0) or Owner::Unknown, retrier
    // still refuses to recover and keeps polling.
    for transient in [Owner::Windows, Owner::Unknown] {
        assert!(
            retrier_step_for(&f.host, &transient, true),
            "{transient:?} must keep polling without recovering"
        );
        assert_eq!(read(&file), "tv-during-game");
    }

    // Legacy untagged swap (windows_sid: None) also MUST NOT run under defaultuser0.
    let legacy_f = Fixture::new();
    let (legacy_app, legacy_file, legacy_env) = game(&legacy_f);
    let legacy_swap = launching_for(
        &legacy_f.host,
        &legacy_app,
        &args("tv"),
        &legacy_env,
        None,
        false,
    )
    .unwrap()
    .unwrap();
    crashed(legacy_swap, &[]);
    std::fs::write(&legacy_file, "legacy-tv").unwrap();
    assert!(retrier_step_for(&legacy_f.host, &Owner::Windows, true));
    assert_eq!(read(&legacy_file), "legacy-tv");
    assert!(!retrier_step_for(
        &legacy_f.host,
        &Owner::Account(USER_A.into()),
        true
    ));
    assert_eq!(read(&legacy_file), "pc");

    // User A signs in to the console session: settings come back and retrier parks cleanly.
    assert!(
        !retrier_step_for(&f.host, &Owner::Account(USER_A.into()), true),
        "retrier parks once User A's swap is recovered"
    );
    assert_eq!(read(&file), "pc");
    assert!(store(&f.host.directory).journal().unwrap().swaps.is_empty());
}
