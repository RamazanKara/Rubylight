//! Unit tests for updater scheduling, queue transitions, and polling.

mod downloads;

use super::*;
struct Fixture {
    host: Shared,
    directory: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("butterpollo-update-test-{}", uuid::Uuid::new_v4()));
        let host =
            crate::state::Host::load(directory.clone(), directory.join("assets"), None).unwrap();
        Self { host, directory }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
fn launch(role: butterpollo_session::session::Role) -> crate::state::Launch {
    crate::state::Launch {
        id: "fixture".into(),
        client: butterpollo_session::state::Client {
            name: "fixture".into(),
            cert: String::new(),
            uuid: "fixture".into(),
            perm: u32::MAX,
            enabled: true,
            extra: Default::default(),
        },
        peer: "127.0.0.1".parse().unwrap(),
        app_id: 1,
        background: None,
        key: [0; 16],
        key_id: 1,
        ping: "fixture".into(),
        connect_data: 1,
        role,
        created: std::time::Instant::now(),
        rtsp_encrypted: true,
        rtsp_counter: Default::default(),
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
#[test]
fn connections_reset_the_idle_wait_including_during_downloads() {
    use butterpollo_media_policy::rtsp::Negotiated;
    use butterpollo_session::session::Role;
    let f = Fixture::new();
    let h = &f.host;
    for role in [Role::Stream, Role::RemoteMonitor, Role::InputOnly] {
        for phase in ["waiting", "downloading", "ready"] {
            *h.updates.lock().unwrap() = json!({"phase":phase,"idle_since":now()-120});
            h.sessions.lock().unwrap().queue(launch(role)).unwrap();
            poll(h);
            assert_eq!(h.updates.lock().unwrap()["phase"], phase);
            assert_eq!(h.updates.lock().unwrap()["idle_since"], 0);
            h.sessions
                .lock()
                .unwrap()
                .start(launch(role), Negotiated::default())
                .unwrap();
            poll(h);
            assert_eq!(h.updates.lock().unwrap()["idle_since"], 0);
            h.sessions.lock().unwrap().active.clear();
            poll(h);
            assert!(h.updates.lock().unwrap()["idle_since"].as_u64().unwrap() > 0);
            assert_eq!(h.updates.lock().unwrap()["phase"], phase);
        }
    }
}
#[test]
fn a_devices_install_now_waits_for_another_devices_stream_but_not_its_own() {
    let f = Fixture::new();
    let h = &f.host;
    // "fixture" streams; the phone asked, so its install waits, even once
    // the download is done and a stream starts later.
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    for phase in ["waiting", "ready"] {
        *h.updates.lock().unwrap() =
            json!({"phase":phase,"idle_since":0,"now":true,"now_by":"phone"});
        poll(h);
        assert_eq!(h.updates.lock().unwrap()["phase"], phase);
        assert_eq!(
            status(h)["waiting_for"],
            "fixture is starting a stream.",
            "{phase}"
        );
    }
    // The asking device's own stream ends: on to the installer, which
    // this test host, no installed service, refuses.
    *h.updates.lock().unwrap() =
        json!({"phase":"ready","idle_since":0,"now":true,"now_by":"fixture"});
    assert_eq!(status(h)["waiting_for"], Value::Null);
    poll(h);
    assert_eq!(h.updates.lock().unwrap()["phase"], "failed");
    // So does the console's, whoever streams.
    *h.updates.lock().unwrap() = json!({"phase":"ready","idle_since":0,"now":true});
    poll(h);
    assert_eq!(h.updates.lock().unwrap()["phase"], "failed");
}
#[test]
fn install_now_again_says_whether_it_changed_anything() {
    let mut state = json!({"phase":"waiting","now":false});
    assert!(install_now_again(&mut state, Some("phone"), false));
    assert_eq!(
        (&state["now"], &state["now_by"]),
        (&json!(true), &json!("phone"))
    );
    // The same device again: nothing new, so no second update.started.
    assert!(!install_now_again(&mut state, Some("phone"), false));
    // The console's ends any stream.
    assert!(install_now_again(&mut state, None, false));
    assert_eq!(state["now_by"], Value::Null);
    assert!(!install_now_again(&mut state, Some("phone"), false));
    assert_eq!(state["now_by"], Value::Null);
    let mut installing = json!({"phase":"installing","now":false});
    assert!(!install_now_again(&mut installing, Some("phone"), false));
    assert_eq!(installing["now"], false);
}
#[test]
fn install_now_does_not_wait_for_an_idle_host() {
    let f = Fixture::new();
    let h = &f.host;
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    *h.updates.lock().unwrap() = json!({"phase":"ready","idle_since":0,"now":true});
    poll(h);
    // Past the idle gate, straight to the installer; this test host is
    // no installed service, so that step fails.
    let state = h.updates.lock().unwrap();
    assert_eq!(state["phase"], "failed");
    assert_eq!(state["error"], platform::UNSUPPORTED);
    drop(state);
    // Without it the busy host keeps the update waiting.
    *h.updates.lock().unwrap() = json!({"phase":"ready","idle_since":0});
    poll(h);
    assert_eq!(h.updates.lock().unwrap()["phase"], "ready");
    assert_eq!(h.updates.lock().unwrap()["idle_since"], 0);
}
#[test]
fn update_status_reports_busy_and_queue_if_idle_refuses_while_playing() {
    let f = Fixture::new();
    let h = &f.host;
    assert_eq!(status(h)["busy"], false);
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    assert_eq!(status(h)["busy"], true);
    let err = queue_if_idle(h).unwrap_err().to_string();
    assert!(
        err.contains("Someone started playing")
            && err.contains("Update when nobody plays")
            && err.contains("Update now and end the game"),
        "{err}"
    );
    assert!(
        h.updates.lock().unwrap()["phase"].is_null(),
        "refused idle install must not queue anything"
    );
    // Once nobody is playing, queue_if_idle passes the idle check (and on this test host,
    // which is not an installed service, reaches the normal install_supported check).
    h.sessions.lock().unwrap().pending.clear();
    assert_eq!(status(h)["busy"], false);
    let err = queue_if_idle(h).unwrap_err().to_string();
    assert!(
        !err.contains("Someone started playing"),
        "idle host must not fail the busy guard: {err}"
    );
    // If a stream starts after idle "Update now" already queued and finished downloading,
    // poll() must never cut off that stream: it drops back to waiting for idle.
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    *h.updates.lock().unwrap() = json!({"phase":"ready","idle_since":0,"now":true,"if_idle":true});
    poll(h);
    let after = h.updates.lock().unwrap().clone();
    assert_eq!(after["phase"], "ready");
    assert_eq!(after["now"], false);
    assert_eq!(after["if_idle"], false);
    // Explicit "Update now and end the game" upgrades an idle-guarded update.
    let mut queued = json!({"phase":"downloading","now":true,"if_idle":true});
    assert!(install_now_again(&mut queued, None, false));
    assert_eq!(queued["if_idle"], false);
}
#[test]
fn an_update_waits_until_the_usb_driver_is_installed() {
    let f = Fixture::new();
    let h = &f.host;
    *h.updates.lock().unwrap() = json!({"phase":"ready","idle_since":0,"now":true});
    let installing = h.usb_setup.installing();
    poll(h);
    assert_eq!(h.updates.lock().unwrap()["phase"], "ready");
    drop(installing);
    // On to the installer, which this test host, no installed service, refuses.
    poll(h);
    assert_eq!(h.updates.lock().unwrap()["phase"], "failed");
}
#[test]
fn the_installer_is_hashed_with_no_lock_held_and_checked_again_after() {
    let f = Fixture::new();
    let h = &f.host;
    let ready = json!({"phase":"ready","idle_since":0,"now":true,
                       "download_id":"a","installer_path":"C:\\setup.exe"});
    let hashes = std::cell::Cell::new(0);
    // Unchanged meanwhile: on to the installer, which this test host,
    // no installed service, refuses.
    *h.updates.lock().unwrap() = ready.clone();
    poll_with(h, None, &|path| {
        hashes.set(hashes.get() + 1);
        assert_eq!(path, std::path::Path::new("C:\\setup.exe"));
        assert!(h.launch_transition.try_lock().is_ok());
        assert!(h.updates.try_lock().is_ok());
        Ok((1, "00".into()))
    });
    assert_eq!(hashes.get(), 1);
    let state = h.updates.lock().unwrap().clone();
    assert_eq!(state["phase"], "failed");
    assert_eq!(state["error"], platform::UNSUPPORTED);
    // Cancelled and downloaded again while it was hashed: nothing starts,
    // and the next poll hashes the new download.
    *h.updates.lock().unwrap() = ready.clone();
    poll_with(h, None, &|_| {
        hashes.set(hashes.get() + 1);
        h.updates.lock().unwrap()["download_id"] = json!("b");
        Ok((1, "00".into()))
    });
    assert_eq!(hashes.get(), 2);
    let state = h.updates.lock().unwrap().clone();
    assert_eq!(state["phase"], "ready");
    assert_eq!(state["download_id"], "b");
    // A busy host by then keeps the update waiting.
    *h.updates.lock().unwrap() = json!({"phase":"ready","idle_since":now()-3600,
                                        "download_id":"a","installer_path":"C:\\setup.exe"});
    poll_with(h, None, &|_| {
        h.sessions
            .lock()
            .unwrap()
            .queue(launch(butterpollo_session::session::Role::Stream))
            .unwrap();
        Ok((1, "00".into()))
    });
    let state = h.updates.lock().unwrap().clone();
    assert_eq!(state["phase"], "ready");
    assert_eq!(state["idle_since"], 0);
}
#[test]
fn cancellation_invalidates_a_download_and_stops_automatic_requeue() {
    let f = Fixture::new();
    let h = &f.host;
    *h.updates.lock().unwrap() =
        json!({"phase":"downloading","download_id":"old","latest_version":"2.1.0"});
    cancel(h).unwrap();
    let state = h.updates.lock().unwrap();
    assert_eq!(state["phase"], "idle");
    assert!(state["download_id"].is_null());
    assert_eq!(state["attempted_version"], "2.1.0");
    drop(state);
    h.updates.lock().unwrap()["phase"] = json!("installing");
    assert!(cancel(h).is_err());
}
// The tidy stops looking once no download folder is left, which on an installed host is the first
// pass after the start. A download given up after that must start it again, or its folder stays
// until the host restarts. One test for both ways, as they share the process-wide timer.
#[test]
fn giving_up_a_download_starts_the_tidy_again() {
    let f = Fixture::new();
    let h = &f.host;
    NEXT_TIDY.store(u64::MAX, Ordering::Relaxed);
    *h.updates.lock().unwrap() = json!({"phase":"downloading","download_id":"old","latest_version":"2.1.0","partial":"setup.exe"});
    cancel(h).unwrap();
    assert!(
        NEXT_TIDY.load(Ordering::Relaxed) < u64::MAX,
        "a cancelled download's folder is looked for"
    );

    NEXT_TIDY.store(u64::MAX, Ordering::Relaxed);
    *h.updates.lock().unwrap() =
        json!({"phase":"waiting","automatic":true,"idle_since":0,"partial":"setup.exe"});
    poll(h);
    assert!(h.updates.lock().unwrap()["partial"].is_null());
    assert!(
        NEXT_TIDY.load(Ordering::Relaxed) < u64::MAX,
        "so is the one automatic updates left when turned off"
    );
}
#[test]
fn disabling_automatic_updates_cancels_an_automatic_queue_only() {
    let f = Fixture::new();
    let h = &f.host;
    for automatic in [true, false] {
        *h.updates.lock().unwrap() =
            json!({"phase":"waiting","automatic":automatic,"idle_since":0,"partial":"setup.exe"});
        poll(h);
        let state = h.updates.lock().unwrap();
        assert_eq!(state["phase"], if automatic { "idle" } else { "waiting" });
        // Turning automatic updates off is not a pause: its half-finished
        // download goes at the next tidy, not at the next restart.
        assert_eq!(
            state["partial"].is_null(),
            automatic,
            "automatic={automatic}"
        );
    }
    assert!(!status(h)["install_supported"].as_bool().unwrap());
    assert!(status(h)["installed_by"].is_null(), "nobody's package");
    assert_eq!(status(h)["update_check_interval"], 86400);
    h.config
        .write()
        .unwrap()
        .values
        .insert("update_check_interval".into(), "0".into());
    assert_eq!(status(h)["update_check_interval"], 0);
    assert!(queue(h, false, false, None).is_err());
}
#[cfg(target_os = "linux")]
#[test]
fn an_installation_blocks_nobody_and_says_how_it_ended() {
    fn refusal(code: Option<i32>, said: &str) -> anyhow::Error {
        anyhow::anyhow!("{code:?} {}", said.trim())
    }
    for (script, limit, phase, error) in [
        ("exec sleep 0.4", 0, "failed", Some("None ")),
        ("sleep 0.3", 20, "installed", None),
        (
            "sleep 0.3; echo no >&2; exit 3",
            20,
            "failed",
            Some("Some(3) no"),
        ),
    ] {
        let f = Fixture::new();
        let h = &f.host;
        let package = h.directory.join(".staging/download-x/package");
        std::fs::create_dir_all(package.parent().unwrap()).unwrap();
        std::fs::write(&package, "x").unwrap();
        let child = std::process::Command::new("sh")
            .args(["-c", script])
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let limit = Duration::from_secs(limit);
        h.updates.lock().unwrap()["phase"] = json!("installing");
        follow(h, child, &package, "v900.0.0", limit, refusal, || {});
        // The console, a device and a launch need these meanwhile.
        assert!(h.updates.try_lock().is_ok() && h.launch_transition.try_lock().is_ok());
        let began = Instant::now();
        // The state follows the record.
        while (last_install(&h.directory).is_null()
            || error.is_some() && h.updates.lock().unwrap()["phase"] == "installing")
            && began.elapsed() < Duration::from_secs(60)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let record = last_install(&h.directory);
        assert_eq!(record["phase"], phase, "{script}");
        assert_eq!(record["version"], "v900.0.0");
        assert_eq!(record["error"].as_str(), error);
        let state = h.updates.lock().unwrap();
        assert_eq!(state["phase"] == "failed", error.is_some());
        assert!(!h.directory.join(".staging").exists());
    }
}
fn release(tag: &str) -> Value {
    let version = tag.trim_start_matches('v');
    json!({"tag_name":tag,"prerelease":tag.contains('-'),"body":"New things","assets":[
        {"name":format!("rubylight-setup-{version}.exe")},
        {"name":format!("rubylight-{version}-linux-x86_64.deb")}]})
}
/// What a release check leaves while a full release and a newer beta are out.
fn found_a_beta(h: &Shared, phase: &str) {
    *h.updates.lock().unwrap() = json!({"checking":false,"checked_at":now(),"phase":phase,
        "queued_version":"v900.0.1-beta.2","download_id":"d","partial":"setup.exe",
        "update_available":true,"latest_version":"v900.0.1-beta.2",
        "releases":[release("v900.0.1-beta.2"), release("v900.0.0")]});
}
/// Saves Beta releases as the console does.
fn switch_betas(h: &Shared, on: bool) {
    let before = h.config.read().unwrap().clone();
    h.config
        .write()
        .unwrap()
        .values
        .insert("notify_pre_releases".into(), on.to_string());
    crate::maintenance::settings_saved(h, &before);
}
#[test]
fn turning_beta_releases_off_takes_a_beta_back_everywhere() {
    let f = Fixture::new();
    let h = &f.host;
    // A stream holds back the check that would follow, so nothing is asked here.
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    switch_betas(h, true);
    for (phase, after) in [
        ("waiting", "idle"),
        ("downloading", "idle"),
        ("ready", "idle"),
        ("installing", "installing"),
    ] {
        found_a_beta(h, phase);
        switch_betas(h, false);
        let state = status(h);
        assert_eq!(state["latest_version"], "v900.0.0", "{phase}");
        assert_eq!(state["releases"].as_array().unwrap().len(), 1);
        assert_eq!(state["update_available"], true);
        assert_eq!(state["phase"], after);
        assert_eq!(state["download_id"].is_null(), after == "idle");
        switch_betas(h, true);
    }
    // Nothing else is out: nothing is offered.
    found_a_beta(h, "idle");
    h.updates.lock().unwrap()["releases"]
        .as_array_mut()
        .unwrap()
        .pop();
    switch_betas(h, false);
    assert_eq!(status(h)["update_available"], false);
    assert!(status(h)["latest_version"].is_null());
}
#[test]
fn switching_beta_releases_checks_at_once_or_after_the_stream() {
    let f = Fixture::new();
    let h = &f.host;
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    for time in ["", "04:00"] {
        set_time(h, time);
        for on in [true, false] {
            found_a_beta(h, "idle");
            assert_ne!(next_check(h), Some(0));
            switch_betas(h, on);
            assert_eq!(status(h)["deferred"], true, "{time:?} {on}");
            assert_eq!(next_check(h), Some(0));
            // Another setting is no reason.
            found_a_beta(h, "idle");
            let before = h.config.read().unwrap().clone();
            crate::maintenance::settings_saved(h, &before);
            assert_ne!(next_check(h), Some(0));
        }
    }
    // Automatic checks are off: the player looks with Check now.
    set_interval(h, "0");
    switch_betas(h, true);
    assert_eq!(next_check(h), None);
}
fn set_interval(h: &Shared, seconds: &str) {
    h.config
        .write()
        .unwrap()
        .values
        .insert("update_check_interval".into(), seconds.into());
}
#[test]
fn the_schedule_follows_the_wall_clock_and_the_current_interval() {
    let day = 86400;
    let t = 1_000_000_000;
    // Off, or never checked.
    assert_eq!(next_check_at(0, t, 0, t), None);
    assert_eq!(next_check_at(-1, t, 0, t), None);
    assert_eq!(next_check_at(day, 0, 0, t), Some(0));
    // Not due until a whole interval after the last check; the console's
    // floor of an hour applies to a smaller value.
    assert_eq!(
        next_check_at(day, t - 100, 0, t),
        Some(t - 100 + day as u64)
    );
    assert_eq!(next_check_at(60, t - 100, 0, t), Some(t - 100 + 3600));
    // A PC that slept for days is overdue the moment it wakes.
    assert!(next_check_at(day, t - 3 * 86400, 0, t).unwrap() <= t);
    // A clock set back must not postpone the check by the difference.
    assert_eq!(next_check_at(day, t + 5000, 0, t), Some(0));
    // A step of a second or two (time sync) is not a clock set back.
    assert_eq!(next_check_at(day, t + 1, 0, t), Some(t + 1 + day as u64));
    assert_eq!(
        next_check_at(day, t + 300, 0, t),
        Some(t + 300 + day as u64)
    );
    assert_eq!(next_check_at(day, t + 301, 0, t), Some(0));
    // A failed check (network not back after sleep) is retried within
    // minutes, not after a whole interval.
    let retry = next_check_at(day, t - 10, 1, t).unwrap();
    assert!(retry > t && retry <= t + 300, "{retry}");
}
#[test]
fn the_loop_sleeps_to_the_checks_own_deadline_not_a_seconds_poll() {
    let t = 1_000_000_000;
    // A check already due (a stream or one still running defers it) is
    // asked again after a second, as its poll was.
    assert_eq!(next_wait(t, t), Duration::from_secs(1));
    assert_eq!(next_wait(t - 1, t), Duration::from_secs(1));
    // An interval that has not passed is slept to, however far.
    assert_eq!(next_wait(t + 7, t), Duration::from_secs(7));
    // One longer than a day is looked at again after a day, so a slept
    // clock is caught without polling.
    assert_eq!(next_wait(t + 10 * 86_400, t), Duration::from_secs(86_400));
}
#[test]
fn repeated_failures_back_off_up_to_the_interval() {
    let t = 1_000_000_000;
    let day = 86400;
    let wait = |failures, interval| next_check_at(interval, t, failures, t + 1).unwrap() - t;
    assert_eq!(wait(1, day), 120);
    assert_eq!(wait(2, day), 240);
    assert_eq!(wait(3, day), 480);
    // Capped by the interval, and by the hour floor for a smaller one.
    assert_eq!(wait(20, day), day as u64);
    assert_eq!(wait(20, 7200), 7200);
    assert_eq!(wait(20, 60), 3600);
    // A huge count must not overflow the shift.
    assert_eq!(wait(u64::MAX, day), day as u64);
    // A success resets the count.
    assert_eq!(wait(0, day), day as u64);
}
#[test]
fn a_changed_interval_applies_without_a_restart_and_a_failed_check_is_retried() {
    let f = Fixture::new();
    let h = &f.host;
    // Checked two hours ago: not due yet with the default, once a day.
    let t = now();
    *h.updates.lock().unwrap() =
        json!({"checking":false,"check_failed":false,"checked_at":t - 7200});
    assert!(!check_due(h));
    assert_eq!(status(h)["next_check_at"], t - 7200 + 86400);
    // The user picks the minimum: due now, same running host.
    set_interval(h, "3600");
    assert!(check_due(h));
    assert_eq!(status(h)["next_check_at"], t - 7200 + 3600);
    // Turned off.
    set_interval(h, "0");
    assert!(!check_due(h));
    assert!(status(h)["next_check_at"].is_null());
    // A check in flight is not started again.
    set_interval(h, "3600");
    h.updates.lock().unwrap()["checking"] = json!(true);
    assert!(!check_due(h));
    // A check that failed a moment ago waits briefly; one that failed
    // minutes ago is retried even with a daily interval.
    set_interval(h, "86400");
    *h.updates.lock().unwrap() =
        json!({"checking":false,"check_failed":true,"check_failures":1,"checked_at":t - 10});
    assert!(!check_due(h));
    h.updates.lock().unwrap()["checked_at"] = json!(t - 600);
    assert!(check_due(h));
}
#[test]
fn a_stream_defers_the_check() {
    let f = Fixture::new();
    let h = &f.host;
    *h.updates.lock().unwrap() = json!({"checking":false,"checked_at":0});
    assert!(check_due(h));
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    assert!(!check_due(h));
    // Due but held back: the console says so.
    assert_eq!(status(h)["deferred"], true);
}
#[test]
fn a_lingering_game_or_monitor_does_not_defer_the_check() {
    let f = Fixture::new();
    let h = &f.host;
    *h.updates.lock().unwrap() = json!({"checking":false,"checked_at":0});
    // (A held virtual display is `busy` the same way, but a `Retained`
    // cannot be built without a display driver.)
    *h.current_app.lock().unwrap() = Some(
        crate::process::RunningApp::with_environment(
            &butterpollo_session::state::App::desktop(),
            Default::default(),
        )
        .unwrap(),
    );
    assert!(busy(h), "the install path still waits for an idle host");
    assert!(check_due(h));
    assert_eq!(status(h)["deferred"], false);
}
fn set_time(h: &Shared, time: &str) {
    h.config
        .write()
        .unwrap()
        .values
        .insert("update_check_time".into(), time.into());
}
/// The time this PC's clock showed `hours` ago, as the setting takes it.
fn hours_ago(hours: i64) -> String {
    let local = local_clock(now()) - hours * 3600;
    format!(
        "{:02}:{:02}",
        local.rem_euclid(86400) / 3600,
        local.rem_euclid(3600) / 60
    )
}
#[test]
fn a_time_of_day_decides_the_check_in_place_of_the_interval() {
    let f = Fixture::new();
    let h = &f.host;
    let t = now();
    let checked = |seconds_ago: u64| {
        *h.updates.lock().unwrap() =
            json!({"checking":false,"check_failed":false,"checked_at":t - seconds_ago});
    };
    assert!(status(h)["update_check_time"].is_null());
    // The time was four hours ago and the last check eight hours ago: due,
    // although a daily interval has not passed.
    set_interval(h, "86400");
    let time = hours_ago(4);
    set_time(h, &time);
    checked(8 * 3600);
    assert!(check_due(h));
    assert_eq!(status(h)["update_check_time"], time);
    assert!(status(h)["next_check_at"].as_u64().unwrap() <= t);
    // Checked since: not again today, however short the interval.
    set_interval(h, "3600");
    checked(2 * 3600);
    assert!(!check_due(h));
    let next = status(h)["next_check_at"].as_u64().unwrap();
    assert!(next > t + 18 * 3600 && next < t + 22 * 3600, "{next}");
    // Without the time the interval decides again, same running host.
    set_time(h, "");
    assert!(check_due(h));
    assert!(status(h)["update_check_time"].is_null());
    // So does it with a time the host cannot read.
    for unreadable in ["3am", "25:00", "0300"] {
        set_time(h, unreadable);
        assert!(check_due(h), "{unreadable}");
        assert!(status(h)["update_check_time"].is_null(), "{unreadable}");
        assert_eq!(status(h)["next_check_at"], t - 2 * 3600 + 3600);
    }
    // An interval of 0 turns automatic checks off with a time as well.
    set_time(h, &time);
    set_interval(h, "0");
    checked(8 * 3600);
    assert!(!check_due(h));
    assert!(status(h)["next_check_at"].is_null());
    // A stream defers the daily check like any other.
    set_interval(h, "86400");
    assert!(check_due(h));
    h.sessions
        .lock()
        .unwrap()
        .queue(launch(butterpollo_session::session::Role::Stream))
        .unwrap();
    assert!(!check_due(h));
    assert_eq!(status(h)["deferred"], true);
}
/// The host started again: its last check was `hours` ago and found a newer release. `change` is
/// what differs since.
fn restarted(f: &Fixture, hours: u64, change: impl FnOnce(&Shared)) -> Shared {
    *f.host.updates.lock().unwrap() = json!({"checking":false,"checked_at":now() - hours * 3600,
        "update_available":true,"latest_version":"v900.0.0",
        "releases":[release("v900.0.0"), release("v899.0.0")]});
    remember_check(&f.host, false);
    let again =
        crate::state::Host::load(f.directory.clone(), f.directory.join("assets"), None).unwrap();
    assert_eq!(again.updates.lock().unwrap()["checked_at"], 0);
    change(&again);
    crate::maintenance::resume_check(&again);
    again
}
#[test]
fn a_restart_neither_checks_again_nor_forgets_the_newer_release() {
    let f = Fixture::new();
    // Never checked: at once.
    crate::maintenance::resume_check(&f.host);
    assert!(check_due(&f.host));
    let t = now();
    let h = restarted(&f, 5, |_| {});
    assert!(!check_due(&h));
    let state = status(&h);
    assert_eq!(state["update_available"], true);
    assert_eq!(state["latest_version"], "v900.0.0");
    assert_eq!(state["releases"][0]["body"], "New things");
    let next = state["next_check_at"].as_u64().unwrap();
    assert!((t + 19 * 3600..t + 19 * 3600 + 60).contains(&next));
}
#[test]
fn a_start_checks_at_once_when_the_last_check_no_longer_counts() {
    let f = Fixture::new();
    let checks = |hours, change: &dyn Fn(&Shared)| {
        let h = restarted(&f, hours, change);
        assert!(status(&h)["latest_version"].is_null());
        check_due(&h)
    };
    assert!(checks(25, &|_| {}), "a day is over");
    assert!(checks(2, &|h| set_interval(h, "3600")), "an hour is over");
    let betas = |h: &Shared| {
        let mut config = h.config.write().unwrap();
        config
            .values
            .insert("notify_pre_releases".into(), "true".into());
    };
    assert!(checks(2, &betas), "it didn't look at betas");
    let older = |h: &Shared| {
        let mut aliases = h.aliases.lock().unwrap();
        aliases["root"].as_object_mut().unwrap().remove(LAST_FOUND);
    };
    assert!(checks(2, &older), "an older version kept only the time");
    // Automatic checks are off.
    assert!(!checks(2, &|h| set_interval(h, "0")));
}
#[test]
fn the_daily_check_counts_the_last_check_before_a_restart() {
    let f = Fixture::new();
    let time = hours_ago(4);
    // Today's check is done: the restarted host waits for tomorrow's time.
    let h = restarted(&f, 2, |h| set_time(h, &time));
    assert!(!check_due(&h));
    assert!(status(&h)["next_check_at"].as_u64().unwrap() > now());
    // A check that failed in this run is retried by its own time, not
    // held back by the one remembered.
    *h.updates.lock().unwrap() =
        json!({"checking":false,"check_failed":true,"check_failures":1,"checked_at":now() - 600});
    assert!(check_due(&h));
    // A restart after the time passed catches the check up.
    assert!(check_due(&restarted(&f, 8, |h| set_time(h, &time))));
}
#[tokio::test]
#[ignore = "downloads the official public installer; never executes it"]
async fn official_release_download_verifies_with_github_digest() -> Result<()> {
    let f = Fixture::new();
    let releases = release_list(&client(Duration::from_secs(35))?, false).await?;
    let candidate = releases
        .iter()
        .find_map(|r| installer(r).ok())
        .context("no release installer")?;
    f.host.updates.lock().unwrap()["download_id"] = json!("download-test");
    let path = f.directory.join("setup.exe");
    transfer(&f.host, "download-test", &candidate, &path).await?;
    assert_eq!(std::fs::metadata(&path)?.len(), candidate.size);
    eprintln!(
        "Verified {}: {} bytes, SHA256 {}",
        candidate.version, candidate.size, candidate.digest
    );
    Ok(())
}

mod hsc16_tests {
    use super::super::*;
    use crate::state::test_support::Fixture;
    use std::sync::Arc;

    #[test]
    fn updater_busy_includes_teardown_settling_and_guests_but_ignores_installing_phase() {
        let f = Fixture::new();
        assert!(!busy(&f.host));

        f.host.webrtc_links.put(
            "guest".into(),
            Box::new(crate::webrtc_bridge::DummyMediaLink),
        );
        assert!(busy(&f.host), "active webrtc link must make updater busy");
        f.host.webrtc_links.discard("guest");
        assert!(!busy(&f.host));

        *f.host.updates.lock().unwrap() = json!({ "phase": "installing" });
        assert!(
            !busy(&f.host),
            "updater::busy excludes installing phase so install handoff does not block itself"
        );
    }

    #[test]
    fn automatic_updates_and_maintenance_block_on_all_work_states() {
        use crate::workstation::{
            WorkstationRuntime,
            recovery::{Mutation, Outcome, Recovery},
            runtime::{Management, Request},
            services,
            worker::{self, Action, Inventory},
        };
        use butterpollo_session::power_action::Busy;
        use butterpollo_session::workstation::{
            self as ws, AccessPath,
            access::{Grant, Update},
            child::{ChildDesktop, ChildSessions},
            provider::{ProviderError, ProviderFrame, ProviderSession},
        };
        use rubylight_native_api::workstation as wire;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

        fn evidence(sample: u64) -> ws::IsolationEvidence {
            ws::IsolationEvidence {
                sample,
                session: ws::SessionEvidence {
                    target: ws::SessionIdentity {
                        provider: "test".into(),
                        session_id: 2,
                        account: "account".into(),
                        logon_id: 7,
                        desktop: "default".into(),
                        worker_pid: 11,
                        worker_created: 12,
                    },
                    console_session_id: 1,
                    console_account: "account".into(),
                    target_active: true,
                    console_active: true,
                },
                media: ws::MediaBoundary {
                    display_lease: 1,
                    audio_lease: 2,
                    display_bound: true,
                    audio_bound: true,
                },
                input: ws::InputBoundary {
                    desktop_lease: 3,
                    targets_worker: true,
                    console_isolated: true,
                    supported: true,
                },
                clipboard: ws::ClipboardBoundary {
                    clipboard_lease: 4,
                    isolated: true,
                },
                device: ws::DeviceBoundary {
                    device_lease: 5,
                    isolated: true,
                },
            }
        }

        struct TestDesktop;
        impl ChildDesktop for TestDesktop {
            fn connect(&mut self, _: u64) -> worker::Result<ChildSessions> {
                Ok(ChildSessions {
                    parent: 1,
                    child: 2,
                })
            }
            fn recheck(&mut self, g: u64) -> worker::Result<ChildSessions> {
                self.connect(g)
            }
            fn pinned_worker(&self, _: u64) -> worker::Result<Option<ws::SessionEvidence>> {
                Ok(Some(evidence(1).session))
            }
            fn end(&mut self, _: u64) -> worker::Result<()> {
                Ok(())
            }
        }

        struct TestServices {
            next: AtomicU64,
            fail_effects: AtomicBool,
        }
        impl Recovery for TestServices {
            fn restore_if_owned(&self, _: &Mutation) -> anyhow::Result<Outcome> {
                Ok(Outcome::AlreadyReleased)
            }
        }
        impl worker::Services for TestServices {
            fn interrupt(&self) {}
            fn approved(&self) -> Option<ws::catalog::Approved> {
                Some(Default::default())
            }
            fn observe(&self, _: &ProviderSession) -> worker::Result<ws::IsolationEvidence> {
                Ok(evidence(self.next.fetch_add(1, Ordering::Relaxed)))
            }
            fn first_frame(
                &self,
                s: &ProviderSession,
                presentation: ws::PresentationId,
            ) -> worker::Result<ProviderFrame> {
                Ok(ProviderFrame {
                    identity: s.identity.clone(),
                    presentation,
                    sequence: self.next.fetch_add(1, Ordering::Relaxed),
                })
            }
            fn effects(&self, _: u64, _effects: ws::Effects) -> worker::Result<()> {
                if self.fail_effects.load(Ordering::Acquire) {
                    return Err(ProviderError::Unavailable);
                }
                Ok(())
            }
            fn hung(&self) -> bool {
                false
            }
            fn shutdown(&self, _: u64) -> worker::Result<()> {
                Ok(())
            }
            fn inventory(&self, _: &ProviderSession) -> worker::Result<Inventory> {
                Ok(Inventory::default())
            }
            fn plan(&self, _: u64, _: &Action) -> worker::Result<Vec<Mutation>> {
                Ok(vec![])
            }
            fn execute(
                &self,
                _: &ProviderSession,
                _: &Action,
                _: &dyn Fn() -> bool,
            ) -> worker::Result<()> {
                Ok(())
            }
            fn why_not_started(&self, app: u64) -> Option<&'static str> {
                (app == 7).then_some("updated")
            }
        }

        // The runtime's own listener takes its locks for a moment at every tick, and a taken lock
        // counts as busy. Only a host that stays busy is wrong here.
        let assert_idle = |h: &Shared, label: &str| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while h.workstation_busy() {
                assert!(std::time::Instant::now() < until, "{label}: stays busy");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let assert_blocked = |h: &Shared, label: &str| {
            assert!(h.workstation_busy(), "{label}: workstation_busy");
            assert_eq!(
                crate::power_action::busy_excluding_install(h),
                Some(Busy::Work),
                "{label}: power_action busy"
            );
            assert!(
                crate::power_action::idle(h).is_none(),
                "{label}: power_action::idle"
            );
            assert!(busy(h), "{label}: updater::busy");
            for phase in ["waiting", "ready"] {
                *h.updates.lock().unwrap() = json!({
                    "phase": phase,
                    "automatic": true,
                    "idle_since": now() - 3600,
                });
                poll(h);
                let st = h.updates.lock().unwrap();
                assert_eq!(st["phase"], phase, "{label} ({phase}): must not advance");
                assert_eq!(
                    st["idle_since"], 0,
                    "{label} ({phase}): must reset idle_since"
                );
            }
        };

        let f = Fixture::new();
        let h = &f.host;
        h.config
            .write()
            .unwrap()
            .values
            .insert("updates".into(), "install".into());
        assert!(!h.workstation_busy());

        // 1. Starting (startup measurement / configuration running).
        h.work_setup.set_busy_for_test(true);
        assert_blocked(h, "work_setup busy");
        h.work_setup.set_busy_for_test(false);
        assert!(!h.workstation_busy());

        // 2. Pending cleanup reported by startup recovery.
        services::set_cleanup_pending_for_test(&h.directory, true);
        assert_blocked(h, "startup cleanup_pending");
        services::set_cleanup_pending_for_test(&h.directory, false);
        assert!(!h.workstation_busy());

        // Register a live WorkstationRuntime and grant one paired client Work control.
        let services_stub = Arc::new(TestServices {
            next: AtomicU64::new(2),
            fail_effects: AtomicBool::new(false),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        WorkstationRuntime::register_test(
            h,
            &evidence(1),
            services_stub.clone(),
            listener,
            TestDesktop,
        )
        .unwrap();
        let runtime = h.work_runtime.get().expect("registered runtime");
        assert_idle(h, "idle registered runtime");
        // What the services say about an app reaches the one who asks the runtime.
        assert_eq!(runtime.why_not_started(7), Some("updated"));
        assert_eq!(runtime.why_not_started(8), None);

        // 3. Starting (admission gate held during Work start reservation).
        {
            let _admission = runtime.admission.lock().unwrap();
            assert_blocked(h, "runtime admission starting");
        }
        assert_idle(h, "admission released");

        // Pair client and grant non-prompted LAN control so Start transitions directly to Active.
        let client = f.client(u32::MAX);
        let clients = h.paired.read().unwrap().clients.clone();
        let snapshot = h.work_access.snapshot(&clients).unwrap();
        let snap = h
            .work_access
            .update(
                &clients,
                Update::Grant {
                    expected_revision: snapshot.revision,
                    id: snapshot.devices[0].id.clone(),
                    grant: Grant {
                        view: true,
                        control: true,
                        require_approval: false,
                        ..Default::default()
                    },
                },
            )
            .unwrap();
        let rev = snap.revision;

        // 4. Active Work session.
        let cancel = AtomicBool::new(false);
        let initial_status = runtime
            .request(h, &client, AccessPath::Lan, Request::Status, &cancel)
            .unwrap();
        assert_eq!(initial_status["phase"], "ended", "{initial_status}");
        assert_eq!(
            initial_status["ready"], true,
            "verified idle host must report ready=true so clients can Start: {initial_status}"
        );
        let expected_generation = initial_status["generation"].as_u64().unwrap_or(0);
        let expected_revision = initial_status["revision"].as_u64().unwrap_or(0);
        let started = runtime
            .request(
                h,
                &client,
                AccessPath::Lan,
                Request::Session(wire::SessionRequest {
                    attachment: String::new(),
                    generation: expected_generation.max(1),
                    request_id: 1,
                    expected_generation,
                    expected_revision,
                    action: wire::SessionAction::Start {},
                }),
                &cancel,
            )
            .unwrap();
        assert_eq!(started["result"], "ticket", "{started}");
        let generation = started["ticket"]["generation"].as_u64().unwrap();
        assert!(generation > 0);
        let active_status = runtime
            .request(h, &client, AccessPath::Lan, Request::Status, &cancel)
            .unwrap();
        assert_eq!(active_status["phase"], "active", "{active_status}");
        assert_eq!(active_status["ready"], true, "{active_status}");
        assert_blocked(h, "active Work session");
        assert!(crate::auto_lock::busy_for_check(h, None));

        // 5. Detached Work session (controller disconnected; child apps still running).
        let _ = runtime
            .management(
                h,
                Management::DisconnectController {
                    expected_revision: rev,
                    generation,
                },
            )
            .unwrap();
        assert_blocked(h, "detached Work session");

        // 6. Pending cleanup inside the live coordinator (cleanup failure on EndSession).
        let detached_status = runtime
            .request(h, &client, AccessPath::Lan, Request::Status, &cancel)
            .unwrap();
        assert_eq!(detached_status["phase"], "detached", "{detached_status}");
        assert_eq!(
            detached_status["ready"], true,
            "verified detached session must report ready=true so clients can Resume: {detached_status}"
        );
        let detached_generation = detached_status["generation"].as_u64().unwrap();
        assert!(detached_generation > generation);
        let rev = h
            .work_access
            .snapshot(&h.paired.read().unwrap().clients)
            .unwrap()
            .revision;
        services_stub.fail_effects.store(true, Ordering::Release);
        // End answers at once; what fails while signing out shows in the status.
        runtime
            .management(
                h,
                Management::EndSession {
                    expected_revision: rev,
                    generation: detached_generation,
                },
            )
            .expect("EndSession answers before the sign-out");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let blocked_status = loop {
            let status = runtime
                .request(h, &client, AccessPath::Lan, Request::Status, &cancel)
                .unwrap();
            if status["ending"] != true {
                break status;
            }
            assert!(std::time::Instant::now() < until, "the sign-out never ends");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(
            blocked_status["phase"], "blocked",
            "pending cleanup must report phase=blocked: {blocked_status}"
        );
        assert_eq!(
            blocked_status["ready"], false,
            "pending cleanup must report ready=false: {blocked_status}"
        );
        assert_blocked(h, "runtime pending cleanup");

        // Once Windows lets go, the runtime ends the session by itself and the host returns to
        // idle: an update never waits for somebody to press "Retry cleanup".
        services_stub.fail_effects.store(false, Ordering::Release);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while h.workstation_busy() {
            assert!(
                std::time::Instant::now() < until,
                "nobody asked Windows again"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let ended_status = runtime
            .request(h, &client, AccessPath::Lan, Request::Status, &cancel)
            .unwrap();
        assert_eq!(ended_status["phase"], "ended", "{ended_status}");
        assert_eq!(
            ended_status["ready"], true,
            "cleanly ended session on a verified host must report ready=true: {ended_status}"
        );
        assert_idle(h, "ended clean Work session");
        // Both ask the same runtime, so its tick can meet them too.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::power_action::idle(h).is_none() || busy(h) {
            assert!(
                std::time::Instant::now() < until,
                "power and updates stay busy"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
