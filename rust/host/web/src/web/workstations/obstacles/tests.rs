//! What somebody sees in one look. Each story is a report of a real PC (RL#332, #335, #341, #425).
use super::super::tests::prepared;
use super::*;
use butterpollo_session::workstation::supervisor::RefusalReason;
use butterpollo_win_io::workstation::Edition;

fn on() -> WorkstationProvisioning {
    serde_json::from_value(json!({
        "enabled": true, "port": 55421, "playback": true, "microphone": true,
        "applications": [{"id": 1, "name": "Editor", "path": "C:\\Tools\\Editor.exe"}],
    }))
    .unwrap()
}

fn work(policy: &WorkstationProvisioning) -> Work<'_> {
    Work {
        policy,
        unreadable: false,
        ready: false,
        open: false,
        game: false,
        refusal: None,
        without: Missing::default(),
        programs: vec![],
        folders: vec![],
    }
}

/// The ids in their order, with `!` at what blocks.
fn ids(list: &[Obstacle]) -> Vec<String> {
    let mark = |one: &Obstacle| format!("{}{}", if one.blocks { "!" } else { "" }, one.id);
    list.iter().map(mark).collect()
}

fn steams_speakers_play(d: &mut Discovery) {
    d.routes.playback = Err(PinRefusal::DefaultOutput);
}

#[test]
fn a_pc_with_nothing_in_the_way_has_an_empty_list() {
    let policy = on();
    assert_eq!(list(on_windows(&prepared()), &work(&policy)), []);
}

/// Each of them used to cost a round of its own.
#[test]
fn one_look_names_everything() {
    let policy = on();
    let mut d = prepared();
    d.children = Some(false);
    d.listener = Some(false);
    d.listener_step = Some(RefusalStep::RemoteDesktopOff);
    d.clipboard = ClipboardPreflight::BothEnabled;
    d.encoder = Some("");
    steams_speakers_play(&mut d);
    let all = list(
        on_windows(&d),
        &Work {
            folders: vec!["Plans".into()],
            programs: vec!["Editor".into()],
            refusal: Some(("game_left", "Still open.".into())),
            ..work(&policy)
        },
    );
    assert_eq!(
        ids(&all),
        [
            "!child_sessions_off",
            "!remote_desktop_off",
            "!clipboard",
            "!encoder",
            "!game_left",
            "sound",
            "programs",
            "folders"
        ]
    );
    for one in &all {
        assert!(!one.detail.is_empty() && !one.action.label.is_empty());
        let pressed = one.action.repair.is_some();
        assert_eq!(pressed, one.solver != Solver::Person, "{}", one.id);
    }
}

/// The page says before the press what it changes, and the press sends exactly that back.
#[test]
fn one_yes_changes_exactly_what_the_list_names() {
    use Switch::*;
    let policy = on();
    let mut d = prepared();
    assert_eq!(one_press(&list(on_windows(&d), &work(&policy))), None);
    d.listener = Some(false);
    d.listener_step = Some(RefusalStep::RemoteDesktopOff);
    for (clipboard, switches, says) in [
        (
            ClipboardPreflight::HistoryEnabled,
            vec![ClipboardHistory],
            "the clipboard history off",
        ),
        (
            ClipboardPreflight::RoamingEnabled,
            vec![ClipboardSync],
            "the clipboard sync off",
        ),
        (
            ClipboardPreflight::BothEnabled,
            vec![ClipboardHistory, ClipboardSync],
            "the clipboard history and the clipboard sync off",
        ),
    ] {
        d.clipboard = clipboard;
        let all = list(on_windows(&d), &work(&policy));
        assert_eq!(ids(&all), ["!remote_desktop_off", "!clipboard"]);
        assert!(all[1].action.label.contains(says));
        assert!(all.iter().all(|one| one.solver == Solver::Rubylight));
        assert_eq!(
            all[1].action.repair.as_ref().unwrap()["changes"],
            json!(switches)
        );
        let press = one_press(&all).unwrap();
        assert_eq!(press["id"], "change_windows");
        assert!(press.get("requires_sign_out").is_none());
        let named: Vec<_> = [RemoteDesktop].into_iter().chain(switches).collect();
        assert_eq!(press["changes"], json!(named));
    }
    d.children = Some(false);
    let all = list(on_windows(&d), &work(&policy));
    assert!(all[0].action.label.contains("may ask for your password"));
    assert!(
        one_press(&all).unwrap()["changes"]
            .as_array()
            .unwrap()
            .contains(&json!(ChildSessions))
    );
    // A PC that can't open Work is not changed for it.
    d.edition = Some(Edition::Home);
    let all = list(on_windows(&d), &work(&policy));
    assert_eq!(ids(&all), ["!windows_edition"]);
    assert_eq!(one_press(&all), None);
}

/// Who can connect from outside is said before the press, and a policy is only named.
#[test]
fn remote_desktop_is_switched_on_with_the_firewall_named_and_never_against_a_policy() {
    let policy = on();
    let mut d = prepared();
    d.listener = Some(false);
    d.listener_step = Some(RefusalStep::RemoteDesktopOff);
    for (reachable, says) in [
        (Some(false), "other PCs still can’t connect"),
        (Some(true), "already lets other PCs connect"),
        (None, "can’t tell whether other PCs can connect"),
    ] {
        d.remote_desktop.reachable = reachable;
        let all = list(on_windows(&d), &work(&policy));
        assert!(all[0].action.label.contains(says), "{reachable:?}");
    }
    d.remote_desktop.policy = true;
    let all = list(on_windows(&d), &work(&policy));
    assert_eq!(ids(&all), ["!remote_desktop_policy"]);
    assert_eq!(all[0].solver, Solver::Person);
    assert_eq!(one_press(&all), None);
}

/// RL#332: Steam's speakers were the default, and Work did not open at all.
#[test]
fn speakers_of_steam_as_the_default_cost_only_the_sound_and_one_press_names_the_others() {
    let policy = on();
    let mut d = prepared();
    steams_speakers_play(&mut d);
    let without = Missing {
        playback: Some(RefusalReason::OwnerPlayback.at(RefusalStep::PlaybackDefault)),
        microphone: None,
    };
    let now = Work {
        ready: true,
        without,
        ..work(&policy)
    };
    let all = list(on_windows(&d), &now);
    assert_eq!(ids(&all), ["sound"]);
    let sound = serde_json::to_value(&all[0]).unwrap();
    assert_eq!(sound["solver"], "button");
    let repair = &sound["action"]["repair"];
    assert_eq!(repair["id"], "restore_pc_speakers");
    assert_eq!(repair["speakers"], "Desk speakers");
    assert!(
        repair["summary"]
            .as_str()
            .unwrap()
            .contains("through Desk speakers again")
    );

    // A stream has those speakers for a while, and nothing has to be repaired.
    d.sound.streaming = true;
    let all = list(on_windows(&d), &now);
    assert_eq!(ids(&all), ["sound"]);
    assert_eq!(all[0].action.repair, None);
    d.sound.streaming = false;

    // Without other speakers there is nothing to say yes to.
    d.sound.speakers = None;
    assert_eq!(list(on_windows(&d), &now)[0].solver, Solver::Person);
}

#[test]
fn missing_speakers_are_added_with_a_press_only_where_steam_has_them() {
    let policy = on();
    let mut d = prepared();
    d.routes.playback = Err(PinRefusal::RenderCandidate);
    for (there, adds) in [
        (VirtualSpeakers::Off, true),
        (VirtualSpeakers::Installable, true),
        (VirtualSpeakers::NoSteam, false),
    ] {
        d.sound.virtual_speakers = there;
        let all = list(on_windows(&d), &work(&policy));
        assert_eq!(ids(&all), ["sound"], "{there:?}");
        let repair = all[0].action.repair.as_ref();
        assert_eq!(
            repair.map(|repair| repair["id"].clone()),
            adds.then(|| json!("add_virtual_speakers")),
            "{there:?}"
        );
    }
}

/// RL#425 was told that its sound card shares a device with Steam's, and it does not.
#[test]
fn sound_that_is_fine_or_just_changing_is_no_obstacle() {
    let policy = on();
    let mut d = prepared();
    for playback in [
        Ok(()),
        Err(PinRefusal::Notification),
        Err(PinRefusal::UnstableInventory),
        Err(PinRefusal::Unknown),
    ] {
        d.routes.playback = playback;
        assert_eq!(list(on_windows(&d), &work(&policy)), []);
    }
    // Nobody is told about a sound they did not ask for.
    steams_speakers_play(&mut d);
    let mut silent = on();
    silent.playback = false;
    assert_eq!(list(on_windows(&d), &work(&silent)), []);
}

/// RL#332: how somebody signed in is nobody's fault. Windows asks for the password once, after a
/// press, and the sentence says how the last question ended.
#[test]
fn a_missing_password_is_one_press_and_keeps_its_sentence() {
    let policy = on();
    for message in ["Windows needs it.", "The window was closed."] {
        let refused = Work {
            refusal: Some(("password", message.into())),
            ..work(&policy)
        };
        let all = list(on_windows(&prepared()), &refused);
        assert_eq!(ids(&all), ["!password"]);
        assert_eq!(all[0].detail, message);
        assert_eq!(all[0].solver, Solver::Button);
        let repair = all[0].action.repair.as_ref().unwrap();
        assert_eq!(repair["id"], "ask_for_password");
        assert_eq!(repair["automated"], true);
    }
}

/// Only an actual refusal can speak for this sign-in.
#[test]
fn the_live_sign_in_is_never_guessed_from_a_pin() {
    let policy = on();
    let d = prepared();
    for reason in ["check", "programs"] {
        let refused = Work {
            refusal: Some((reason, "What the check said.".into())),
            ..work(&policy)
        };
        assert_eq!(ids(&list(on_windows(&d), &refused)), [format!("!{reason}")]);
    }
    assert!(list(on_windows(&d), &work(&policy)).is_empty());
}

/// RL#332 and #335: a program for several people at once had taken over Remote Desktop.
#[test]
fn another_program_behind_remote_desktop_is_named_once() {
    let policy = on();
    let mut d = prepared();
    d.replaced = true;
    d.listener = Some(false);
    let refused = Work {
        refusal: Some(("remote_desktop_replaced", "Another program.".into())),
        ..work(&policy)
    };
    assert_eq!(
        ids(&list(on_windows(&d), &refused)),
        ["!remote_desktop_replaced"]
    );
    for (step, id) in [
        (RefusalStep::RemoteDesktopOff, "!remote_desktop_off"),
        (RefusalStep::RemoteDesktopPort, "!remote_desktop_port"),
        (RefusalStep::RemoteDesktopNla, "!remote_desktop_nla"),
        (RefusalStep::RemoteDesktopService, "!remote_desktop_service"),
        (
            RefusalStep::RemoteDesktopListener,
            "!remote_desktop_listener",
        ),
    ] {
        d.replaced = false;
        d.listener_step = Some(step);
        let late = Work {
            refusal: Some(("remote_desktop_listener", "No answer.".into())),
            ..work(&policy)
        };
        assert_eq!(ids(&list(on_windows(&d), &late)), [id]);
    }
}

/// A refusal is left out only for what says the same in better words.
#[test]
fn what_the_check_said_is_not_lost_behind_something_else() {
    let policy = on();
    for (id, same) in [
        ("remote_desktop_listener", "remote_desktop_off"),
        ("remote_desktop_replaced", "remote_desktop_off"),
        ("second_session", "child_sessions_off"),
    ] {
        let refused = Work {
            refusal: Some((id, "No answer.".into())),
            ..work(&policy)
        };
        let mut d = prepared();
        d.clipboard = ClipboardPreflight::HistoryEnabled;
        d.encoder = Some("");
        let seen = ids(&list(on_windows(&d), &refused));
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen.contains(&format!("!{id}")));
        match same {
            "child_sessions_off" => d.children = Some(false),
            _ => {
                d.listener = Some(false);
                d.listener_step = Some(RefusalStep::RemoteDesktopOff);
            }
        }
        let seen = ids(&list(on_windows(&d), &refused));
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen.contains(&format!("!{same}")));
    }
}

/// Windows changed after the check passed: the next start would fail, so the page says why now.
#[test]
fn what_stops_the_next_start_shows_although_the_check_passed() {
    let policy = on();
    let ready = || Work {
        ready: true,
        ..work(&policy)
    };
    let seen = |change: fn(&mut Discovery), work: Work| {
        let mut d = prepared();
        // It says nothing about a PC on which Work opened.
        d.encoder = Some("");
        change(&mut d);
        ids(&list(on_windows(&d), &work))
    };
    assert!(seen(|_| (), ready()).is_empty());
    assert_eq!(
        seen(|d| d.children = Some(false), ready()),
        ["!child_sessions_off"]
    );
    assert_eq!(
        seen(|d| d.console = Some(false), ready()),
        ["!console_sign_in"]
    );
    let busy: fn(&mut Discovery) = |d| d.child_busy = Some(true);
    assert_eq!(seen(busy, ready()), ["!second_session"]);
    // It is Rubylight's own session, and no other program's.
    let game = Work {
        game: true,
        ..ready()
    };
    assert!(seen(busy, game).is_empty());
    let left = Work {
        refusal: Some(("game_left", "Still open.".into())),
        ..work(&policy)
    };
    assert_eq!(seen(busy, left), ["!encoder", "!game_left"]);
}

/// No button works there, so none is offered.
#[test]
fn a_pc_or_a_copy_that_cant_open_work_shows_only_that() {
    let policy = on();
    let mut d = prepared();
    d.children = Some(false);
    d.clipboard = ClipboardPreflight::BothEnabled;
    d.listener = Some(false);
    steams_speakers_play(&mut d);
    let only = |d: &Discovery| {
        let all = list(on_windows(d), &work(&policy));
        assert!(all.iter().all(|one| one.solver == Solver::Person));
        ids(&all)
    };
    d.service = Service::Portable;
    assert_eq!(only(&d), ["!host_service"]);
    d.service = Service::Missing;
    assert_eq!(only(&d), ["!host_service"]);
    d.edition = Some(Edition::Home);
    assert_eq!(only(&d), ["!windows_edition"]);
    d.build = Some(9600);
    assert_eq!(only(&d), ["!windows_version"]);
}

/// RL#341: one program from the Microsoft Store stopped all the others.
#[test]
fn a_broken_program_or_folder_costs_only_itself() {
    let policy = on();
    let ready = Work {
        ready: true,
        programs: vec!["Paint".into(), "Mail".into()],
        folders: vec!["Plans".into()],
        ..work(&policy)
    };
    let all = list(on_windows(&prepared()), &ready);
    assert_eq!(ids(&all), ["programs", "folders"]);
    assert_eq!(all[0].detail, "The second desktop can’t open Paint, Mail.");
    assert_eq!(all[0].action.open, Some("setup"));
    // With none of them left there is nothing to open, and that is said once.
    let refused = Work {
        ready: false,
        refusal: Some(("programs", "None opens.".into())),
        ..ready
    };
    assert_eq!(
        ids(&list(on_windows(&prepared()), &refused)),
        ["!programs", "folders"]
    );
}

/// RL#335: Work was ready, and only its games stayed closed.
#[test]
fn games_in_the_background_never_keep_work_closed() {
    let mut policy = on();
    let mut d = prepared();
    d.controllers = Exposure::UnmappedXinput;
    steams_speakers_play(&mut d);
    assert_eq!(ids(&list(on_windows(&d), &work(&policy))), ["sound"]);
    policy.background_games = true;
    let mut seen = ids(&list(on_windows(&d), &work(&policy)));
    seen.sort();
    assert_eq!(seen, ["background_games", "controllers", "sound"]);
}

/// The PC can be fine again, and Work still goes without until somebody checks.
#[test]
fn an_extra_the_check_gave_up_stays_listed_with_a_new_check() {
    let policy = on();
    let now = Work {
        ready: true,
        without: Missing {
            playback: Some(RefusalReason::ChildAudio.into()),
            microphone: Some(RefusalReason::ChildMicrophone.into()),
        },
        ..work(&policy)
    };
    let all = list(on_windows(&prepared()), &now);
    assert_eq!(ids(&all), ["sound", "microphone"]);
    for one in all {
        assert_eq!(one.action.repair.unwrap()["id"], "revalidate_policy");
    }
}

/// While its desktop is open, Windows shows Work's own session, and nothing of it is in the way.
#[test]
fn an_open_desktop_blocks_nothing() {
    let policy = on();
    let mut d = prepared();
    d.child_busy = Some(true);
    d.clipboard = ClipboardPreflight::HistoryEnabled;
    let ready = Work {
        ready: true,
        ..work(&policy)
    };
    let open = Work {
        open: true,
        ..work(&policy)
    };
    assert_eq!(list(on_windows(&d), &open), []);
    // The next one would not open with the history on.
    d.child_busy = Some(false);
    assert_eq!(ids(&list(on_windows(&d), &ready)), ["!clipboard"]);
}

/// What only the check knows, in its own words where the list has none.
#[test]
fn a_refusal_without_words_of_its_own_keeps_the_checks_sentence() {
    let policy = on();
    for id in [
        "windows_edition",
        "host_service",
        "game_left",
        "cleanup",
        "port",
        "setup",
        "settings_folder",
        "second_session",
        "check",
    ] {
        let refused = Work {
            refusal: Some((id, "What the check said.".into())),
            ..work(&policy)
        };
        let all = list(on_windows(&prepared()), &refused);
        assert_eq!(ids(&all), [format!("!{id}")]);
        let own = !matches!(id, "second_session" | "check");
        assert_eq!(all[0].detail != "What the check said.", own, "{id}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_linux_pc_without_its_sound_programs_still_opens_work() {
    let policy = on();
    let missing = "Work needs its programs.";
    let all = list(
        on_linux(Err(missing), Err("Sign in."), Err("No sound.")),
        &Work {
            refusal: Some(("check", missing.into())),
            ..work(&policy)
        },
    );
    assert_eq!(
        ids(&all),
        ["!desktop_programs", "!console_sign_in", "sound"]
    );
    assert_eq!(
        ids(&list(
            on_linux(Ok(()), Ok(()), Err("No sound.")),
            &work(&policy)
        )),
        ["sound"]
    );
}
