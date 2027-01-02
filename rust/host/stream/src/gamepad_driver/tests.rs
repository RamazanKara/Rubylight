use super::*;
use crate::state::test_support::Fixture;
use butterpollo_session::session::Role;
use std::{sync::mpsc, time::Instant};

fn told(warnings: &Warnings) -> Vec<(String, String)> {
    (warnings.snapshot().into_iter())
        .map(|warning| (warning.code, warning.message))
        .collect()
}
/// Follows `states` one look after the other; what Home said after each of them.
fn followed(states: &[GamepadDriver]) -> Vec<Option<String>> {
    let f = Fixture::new();
    let warnings = &f.host.warnings;
    let mut said = Vec::new();
    let mut left = states.iter().copied();
    let mut looks = 0;
    let code = |warnings: &Warnings| told(warnings).pop().map(|(code, _)| code);
    follow(
        &f.host.directory,
        warnings,
        || {
            looks += 1;
            left.next().unwrap()
        },
        || None,
        || {
            said.push(code(warnings));
            said.len() < states.len()
        },
    );
    if looks > said.len() {
        said.push(code(warnings));
    }
    said
}
/// Waits for the repair's thread.
fn ended_repair(h: &Shared) -> Value {
    let end = Instant::now() + Duration::from_secs(20);
    while h.gamepad_driver.repair_lock.load(Ordering::Acquire) != REPAIR_NONE {
        assert!(Instant::now() < end, "the repair never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    json!(*h.gamepad_driver.last.lock().unwrap())
}
fn done(restart: bool) -> Repair {
    Repair {
        at: 1,
        restart,
        error: None,
    }
}

#[test]
fn a_driver_that_is_gone_is_told_at_the_second_look_and_until_it_works() {
    use GamepadDriver::{Broken, Missing, NeedsRestart, Off, Unknown, Works};
    let broken = Some(BROKEN.to_owned());
    let waits = Some(WAITS.to_owned());
    // Windows replaces a driver by removing it first: one look says nothing.
    assert_eq!(followed(&[Missing, Works]), [None, None]);
    assert_eq!(
        followed(&[Missing, Missing, Broken(43), Works]),
        [None, broken.clone(), broken.clone(), None]
    );
    // One notice about it, whichever it is.
    assert_eq!(
        followed(&[Off, Off, Missing, NeedsRestart]),
        [None, waits.clone(), broken.clone(), waits]
    );
    // Windows' silence is no news, neither at first nor later.
    assert_eq!(followed(&[Unknown]), [None]);
    assert_eq!(
        followed(&[Missing, Missing, Unknown, Works]),
        [None, broken.clone(), broken, None]
    );
}

#[test]
fn a_dismissed_notice_comes_back_when_the_driver_breaks_another_time() {
    use GamepadDriver::{Missing, Works};
    let f = Fixture::new();
    let h = &f.host;
    let shown_after = |states: &[GamepadDriver]| {
        let mut left = states.iter().copied();
        let mut looks = 1;
        follow(
            &h.directory,
            &h.warnings,
            || left.next().unwrap(),
            || None,
            || {
                looks += 1;
                looks <= states.len()
            },
        );
        crate::host_warnings::visible(&h.directory, &h.warnings).len()
    };
    assert_eq!(shown_after(&[Missing, Missing]), 1);
    crate::host_warnings::dismiss(&h.directory, &h.warnings, BROKEN).unwrap();
    // Still the same trouble, also after a restart of the host.
    h.warnings.clear(BROKEN);
    assert_eq!(shown_after(&[Missing, Missing]), 0);
    assert_eq!(shown_after(&[Works]), 0);
    assert_eq!(shown_after(&[Missing, Missing]), 1);
}

#[test]
fn what_is_wrong_is_said_with_setups_own_words() {
    let (code, message) = warning(GamepadDriver::Broken(31), Some("Signature refused.")).unwrap();
    assert_eq!(code, BROKEN);
    assert_eq!(
        message,
        "Windows can't start the virtual gamepad driver (code 31), so controllers don't work in games. Setup said: Signature refused."
    );
    // Setup can't switch it on, nor restart Windows: no button, and none of its words.
    for state in [GamepadDriver::Off, GamepadDriver::NeedsRestart] {
        let (code, message) = warning(state, Some("Signature refused.")).unwrap();
        assert_eq!(code, WAITS);
        assert!(!message.contains("Signature"), "{message}");
    }
    assert!(warning(GamepadDriver::Works, None).is_none());
    assert!(warning(GamepadDriver::Unknown, None).is_none());
}

#[test]
fn only_a_host_whose_controllers_need_the_driver_looks() {
    for pad in ["auto", "vhf", "vhf_ds5", "vhf_xbox", "xinput_x360"] {
        assert!(needed(true, pad), "{pad}");
        assert!(!needed(false, pad), "{pad}");
    }
    for pad in ["vigem_x360", "vigem_ds4", "usbip_ds5", "usbip_switch2"] {
        assert!(!needed(true, pad), "{pad}");
    }
    let directory =
        std::env::temp_dir().join(format!("rubylight-gamepad-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let record = directory.join("driver-repair.json");
    assert!(!left_out(&directory));
    std::fs::write(&record, r#"{"gamepad":{"attempts":1}}"#).unwrap();
    assert!(!left_out(&directory));
    std::fs::write(&record, r#"{"gamepad":{"declined":true}}"#).unwrap();
    assert!(left_out(&directory));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn setups_answer_is_read_from_its_exit_code_and_its_words() {
    let read = |code, said: &str| {
        let repair = ended(code, said.as_bytes());
        (repair.restart, repair.error)
    };
    assert_eq!(read(Some(0), ""), (false, None));
    assert_eq!(read(Some(3010), ""), (true, None));
    assert_eq!(
        read(Some(5), "Rubylight is streaming.\r\n"),
        (false, Some("Rubylight is streaming.".into()))
    );
    // As setup puts it for its own window: the console needs only the reason.
    assert_eq!(
        read(
            Some(1),
            "The virtual gamepad driver could not be set up: pnputil failed The Rubylight service tries again within a day, or run this."
        ),
        (false, Some("pnputil failed".into()))
    );
    let setup = include_str!("../../../../setup/src/install/drivers.rs");
    assert!(setup.contains("The {name} driver could not be set up: {reason} {retry}"));
    assert!(setup.contains(&format!("\"{SETUP_ADVICE}")));
    assert_eq!(
        read(Some(1), " "),
        (false, Some("Setup ended with exit code 1.".into()))
    );
    assert_eq!(
        read(None, ""),
        (false, Some("Setup ended with exit code -1.".into()))
    );
}

#[test]
fn a_repair_runs_once_at_a_time_and_clears_the_warning() {
    let f = Fixture::new();
    let h = &f.host;
    h.warnings.set(BROKEN, "gone");
    let (go, wait) = mpsc::channel::<()>();
    repair_with(
        h,
        move || {
            wait.recv().unwrap();
            done(false)
        },
        || GamepadDriver::Works,
    )
    .unwrap();
    assert_eq!(status(h)["repairing"], true);
    assert_eq!(
        repair_display_with(h, || panic!("display while gamepad repairs"), || true),
        Err("The gamepad driver is already being set up.".into())
    );
    let second = repair_with(h, || panic!("two at once"), || GamepadDriver::Works);
    assert_eq!(
        second,
        Err("The gamepad driver is already being set up.".into())
    );
    go.send(()).unwrap();
    assert_eq!(ended_repair(h), json!(done(false)));
    assert!(told(&h.warnings).is_empty());
}

#[test]
fn a_repair_that_did_not_help_says_why() {
    let f = Fixture::new();
    let h = &f.host;
    // Setup's own reason stays, for the button and for the warning.
    repair_with(
        h,
        || failed("Signature refused.".into()),
        || GamepadDriver::Missing,
    )
    .unwrap();
    assert_eq!(ended_repair(h)["error"], "Signature refused.");
    assert_eq!(why(h).as_deref(), Some("Signature refused."));
    // Setup is content and the driver still doesn't run: that is no success.
    repair_with(h, || done(false), || GamepadDriver::Broken(10)).unwrap();
    assert_eq!(
        ended_repair(h)["error"],
        "Windows still doesn't start the driver."
    );
    // After a restart it may.
    repair_with(h, || done(true), || GamepadDriver::Broken(14)).unwrap();
    assert_eq!(ended_repair(h), json!(done(true)));
}

#[test]
fn a_stream_keeps_the_driver_as_it_is() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let _session = f.session(client, Role::Stream);
    let refused = repair_with(
        &f.host,
        || panic!("the driver was touched while something streams"),
        || GamepadDriver::Missing,
    )
    .unwrap_err();
    assert!(
        refused.ends_with(" The driver can be set up once nothing runs."),
        "{refused}"
    );
    assert_eq!(status(&f.host)["repairing"], false);
}

#[test]
fn only_the_installed_host_sets_up_a_driver_or_speaks_of_it() {
    let f = Fixture::new();
    assert_eq!(
        repair(&f.host),
        Err("Only the installed Rubylight can set up its drivers.".into())
    );
    f.host.warnings.set(BROKEN, "gone");
    look(&f.host);
    assert!(told(&f.host.warnings).is_empty());
}

#[test]
fn a_chosen_xbox_type_is_told_only_where_windows_cannot_show_it() {
    let f = Fixture::new();
    let h = &f.host;
    let offered = std::cell::Cell::new(true);
    let said = |pad: &str, missing: bool| {
        *h.config.write().unwrap() =
            butterpollo_config::config::Config::parse(&format!("gamepad = {pad}\n")).unwrap();
        tell_xbox(h, || missing, || offered.get());
        told(&h.warnings).pop().map(|(code, _)| code)
    };
    assert_eq!(said("vhf_xbox", false), None);
    assert_eq!(said("vhf_xbox", true).as_deref(), Some(XBOX_UNSEEN));
    assert_eq!(said("vhf_xbox_one", true).as_deref(), Some(XBOX_UNSEEN));
    // Automatic takes the pad games see by itself.
    for pad in ["auto", "xinput_x360", "vhf_ds5"] {
        assert_eq!(said(pad, true), None, "{pad}");
    }
    // With an older gamepad driver, the console's one click would leave every stream without
    // controllers.
    offered.set(false);
    let setup = said("vhf_xbox", true);
    assert_eq!(setup.as_deref(), Some(XBOX_UNSEEN_SETUP));
    assert_eq!(told(&h.warnings).len(), 1, "one or the other");
    assert_eq!(said("auto", true), None);
}

#[test]
fn controller_path_shows_active_way_without_silent_switch() {
    // Existing usbip-win2 hosts stay on usbip-win2 even if rubylight_vhid is present and opted in.
    assert_eq!(controller_path("auto", true, true, true), "usbip-win2");
    assert_eq!(controller_path("auto", true, true, false), "usbip-win2");
    assert_eq!(controller_path("auto", true, false, false), "usbip-win2");
    // Existing VHF hosts without opt-in stay on VHF even if rubylight_vhid is staged.
    assert_eq!(controller_path("auto", false, true, false), "vhf");
    assert_eq!(controller_path("auto", false, false, true), "vhf");
    // Without usbip-win2, rubylight_vhid is reported only when present AND explicitly opted in.
    assert_eq!(controller_path("auto", false, true, true), "rubylight_vhid");
    assert_eq!(controller_path("auto", false, false, false), "vhf");
    // Explicit choices always show what the player selected.
    assert_eq!(
        controller_path("usbip_ds5", false, true, true),
        "usbip-win2"
    );
    assert_eq!(
        controller_path("usbip_switch2", false, true, true),
        "usbip-win2"
    );
    assert_eq!(controller_path("vhf_ds5", false, true, true), "vhf");
    assert_eq!(controller_path("vigem_x360", true, true, true), "vigem");
    assert_eq!(controller_path("xinput_x360", true, true, true), "xinput");
}

fn ended_display_repair(h: &Shared) -> Value {
    let end = Instant::now() + Duration::from_secs(20);
    while h.gamepad_driver.repair_lock.load(Ordering::Acquire) != REPAIR_NONE {
        assert!(Instant::now() < end, "the display repair never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    json!(*h.gamepad_driver.display_last.lock().unwrap())
}

#[test]
fn display_repair_runs_once_clears_warning_and_refuses_during_stream() {
    let f = Fixture::new();
    let h = &f.host;
    assert_eq!(
        repair_display(h),
        Err("Only the installed Rubylight can set up its drivers.".into())
    );
    h.warnings
        .set(crate::updater::DISPLAY_DRIVER, "Run setup again.");
    let (go, wait) = mpsc::channel::<()>();
    repair_display_with(
        h,
        move || {
            wait.recv().unwrap();
            done(false)
        },
        || true,
    )
    .unwrap();
    assert_eq!(display_status(h)["repairing"], true);
    assert_eq!(
        repair_display_with(h, || panic!("two display repairs at once"), || true),
        Err("The virtual display driver is already being set up.".into())
    );
    assert_eq!(
        repair_with(
            h,
            || panic!("gamepad repair while display repairs"),
            || GamepadDriver::Works
        ),
        Err("The virtual display driver is already being set up.".into())
    );
    go.send(()).unwrap();
    assert_eq!(ended_display_repair(h), json!(done(false)));
    assert!(told(&h.warnings).is_empty());

    // Setup exit 0 while driver stays not ready keeps warning and reports failure.
    h.warnings
        .set(crate::updater::DISPLAY_DRIVER, "Run setup again.");
    repair_display_with(h, || done(false), || false).unwrap();
    assert_eq!(
        ended_display_repair(h)["error"],
        "Windows still doesn't start the driver."
    );
    assert_eq!(told(&h.warnings).len(), 1);

    // Failure keeps the warning and reports setup's reason.
    repair_display_with(h, || failed("pnputil failed".into()), || true).unwrap();
    assert_eq!(ended_display_repair(h)["error"], "pnputil failed");
    assert_eq!(told(&h.warnings).len(), 1);

    // Strip display setup prefixes cleanly.
    let stripped = ended_with(
        Some(1),
        b"The Rubylight display driver could not be set up: pnputil failed The Rubylight service tries again within a day.",
        &[DISPLAY_SETUP_FAILED, VIRTUAL_DISPLAY_SETUP_FAILED],
    );
    assert_eq!(stripped.error.as_deref(), Some("pnputil failed"));

    // Declined display driver is detected from driver-repair.json.
    assert!(!display_left_out(&h.directory));
    std::fs::write(
        h.directory.join("driver-repair.json"),
        r#"{"declined":true}"#,
    )
    .unwrap();
    assert!(display_left_out(&h.directory));

    // Active stream refuses repair.
    let client = f.client(u32::MAX);
    let _session = f.session(client, Role::Stream);
    let refused =
        repair_display_with(h, || panic!("touched while streaming"), || true).unwrap_err();
    assert!(
        refused.ends_with(" The driver can be set up once nothing runs."),
        "{refused}"
    );
}
