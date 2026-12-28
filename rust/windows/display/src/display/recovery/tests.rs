use super::super::monitor;
use super::*;
#[test]
fn golden_restore_requires_all_active_saved_displays_but_not_inactive_ones() {
    let document = serde_json::json!({"topology":[["a"],["b"]],"primary":"a",
        "modes":{"a":{"w":1920,"h":1080,"num":60,"den":1},"b":{"w":1920,"h":1080,"num":60,"den":1}}});
    let mut snapshot = Snapshot::decode(&document).unwrap();
    assert!(snapshot.displays_present(&[monitor("a", 1, false), monitor("b", 2, false)]));
    assert!(!snapshot.displays_present(&[monitor("a", 1, false)]));
    assert!(!snapshot.displays_present(&[]));
    snapshot.nodes[1].active = false;
    assert!(snapshot.displays_present(&[monitor("a", 1, false)]));
    snapshot.nodes[0].active = false;
    assert!(!snapshot.displays_present(&[monitor("a", 1, false)]));
}
#[test]
fn a_layout_with_no_connected_display_left_has_nothing_to_turn_on() {
    // A headless host: its only display was the virtual one, gone after a crash.
    let document = serde_json::json!({"topology":[["virtual"]],"primary":"virtual",
        "modes":{"virtual":{"w":1920,"h":1080,"num":60,"den":1}}});
    let snapshot = Snapshot::decode(&document).unwrap();
    assert!(snapshot.active_ids(&[], &[], &[]).is_empty());
    assert!(
        snapshot
            .active_ids(&[], &[monitor("physical", 1, false)], &[])
            .is_empty()
    );
    // While it lives, the saved display or an excluded active one is turned on.
    let virtual_display = monitor("virtual", 1, false);
    assert_eq!(
        snapshot.active_ids(&[], std::slice::from_ref(&virtual_display), &[]),
        ["virtual"]
    );
    assert_eq!(
        snapshot.active_ids(
            std::slice::from_ref(&virtual_display),
            std::slice::from_ref(&virtual_display),
            &["VIRTUAL".into()]
        ),
        ["virtual"]
    );
}
#[test]
fn only_a_displays_sole_stream_changes_its_mode_or_hdr() {
    let (current, requested) = ((3840, 2160, 60000), (1920, 1080, 120000));
    assert_eq!(plan(1, None, &current, &requested), Plan::Change);
    assert_eq!(plan(1, None, &current, &current), Plan::Keep);
    // The first stream needed no change: the second keeps its mode.
    assert_eq!(plan(2, None, &current, &requested), Plan::Keep);
    assert_eq!(plan(2, Some(&current), &current, &requested), Plan::Keep);
    assert_eq!(plan(2, None, &false, &true), Plan::Keep);
    assert_eq!(plan(1, None, &false, &true), Plan::Change);
}
#[test]
fn a_mode_the_layout_recalled_gives_way_to_the_first_streams() {
    // Switching the other monitors off gave a 4K stream's display the size an
    // earlier stream had left it in.
    let (tv, tablet) = ((3840, 2160, 60000), (2420, 1668, 60000));
    assert_eq!(recalled(Some(tv), None, tablet), Some(tv));
    assert_eq!(recalled(Some(tv), None, (3840, 2160, 30000)), Some(tv));
    assert_eq!(recalled(Some(tv), None, tv), None);
    // The display's own timing for that rate is the stream's mode.
    assert_eq!(recalled(Some(tv), None, (3840, 2160, 59997)), None);
    // Without a requested mode the display keeps what it shows.
    assert_eq!(recalled(None, None, tablet), None);
    // Recorded before the display was turned a quarter.
    let turned = Some((1, 2));
    assert_eq!(recalled(Some(tv), turned, (2160, 3840, 60000)), None);
    assert_eq!(
        recalled(Some(tv), turned, (1668, 2420, 60000)),
        Some((2160, 3840, 60000))
    );
}
#[test]
fn a_pending_original_comes_back_rather_than_being_cleared() -> Result<()> {
    // A stream turned the TV's HDR on and ended while it was in standby:
    // the journal kept the entry and the TV came back with HDR on.
    let directory = tempfile::tempdir()?;
    let journal = directory.path().join("display-recovery.json");
    std::fs::write(
        &journal,
        serde_json::to_vec(&serde_json::json!({
            "pid": 0,
            "started": 0,
            "entries": {"tv": {"output": r"\\.\DISPLAY1", "hdr": [false, true]}},
        }))?,
    )?;
    let pending = crate::display_recovery::pending_in(&journal, "tv")?;
    // The next stream wants HDR too, so it changes nothing.
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    let unchanged = |_: &Monitor, _| -> Result<()> { panic!("HDR is already on") };
    lease_hdr(
        &mut settings,
        &monitor("tv", 1, true),
        Some(true),
        leftovers(&pending, true).hdr,
        |_, _| panic!("nothing to journal"),
        unchanged,
    )?;
    let no_mode = |_, _| -> Result<()> { panic!("no mode recorded") };
    let no_turn = |_, _| -> Result<()> { panic!("no rotation recorded") };
    let no_scale = |_, _| -> Result<()> { panic!("no scale recorded") };
    // Away again at its end: the entry stays for recovery.
    assert!(!restore_settings(
        &settings,
        "tv",
        "TV",
        false,
        Some(&[]),
        unchanged,
        no_mode,
        no_turn,
        no_scale
    ));
    assert_eq!(
        crate::display_recovery::pending_in(&journal, "tv")?,
        pending
    );
    // Present: the original comes back, then the entry is released.
    let mut restored = None;
    assert!(restore_settings(
        &settings,
        "tv",
        "TV",
        false,
        Some(&[monitor("tv", 2, true)]),
        |_, enabled| {
            restored = Some(enabled);
            Ok(())
        },
        no_mode,
        no_turn,
        no_scale
    ));
    assert_eq!(restored, Some(false));
    crate::display_recovery::release_in(&journal, "tv")?;
    assert_eq!(
        crate::display_recovery::pending_in(&journal, "tv")?,
        Default::default()
    );
    // Without a pending entry a stream that changes nothing records nothing.
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    lease_hdr(
        &mut settings,
        &monitor("tv", 1, true),
        Some(true),
        None,
        |_, _| panic!("nothing to journal"),
        unchanged,
    )?;
    assert!(settings.color.is_none());
    Ok(())
}
#[test]
fn a_stream_that_changes_a_setting_restores_the_pending_original() -> Result<()> {
    // The TV was left in HDR; this stream wants SDR.
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    let mut journaled = None;
    let mut set = None;
    lease_hdr(
        &mut settings,
        &monitor("tv", 1, true),
        Some(false),
        Some((false, true)),
        |before, applied| {
            journaled = Some((before, applied));
            Ok(())
        },
        |_, enabled| {
            set = Some(enabled);
            Ok(())
        },
    )?;
    assert_eq!((journaled, set), (Some((true, false)), Some(false)));
    let (_, previous, applied) = settings.color.unwrap();
    assert_eq!((previous, applied), (false, false));
    Ok(())
}
/// [`still_left`] of a display with only an HDR entry.
fn leftovers(found: &Pending, hdr: bool) -> Pending {
    still_left(
        found,
        hdr,
        || panic!("no mode recorded"),
        || panic!("no rotation recorded"),
        || panic!("no scale recorded"),
    )
}
#[test]
fn what_somebody_changed_since_an_earlier_stream_is_theirs() {
    let (desk, stream) = ((2560, 1440, 60000), (1920, 1080, 120000));
    let found = Pending {
        hdr: Some((false, true)),
        mode: Some((desk, stream)),
        rotation: Some((1, 2)),
        scale: Some((100, 125)),
        ..Default::default()
    };
    let on_return = |hdr, mode, rotation, scale| {
        still_left(&found, hdr, || Ok(mode), || Ok(rotation), || Ok(scale))
    };
    // As the stream left them, the mode in the shape the display has since it turned.
    assert_eq!(on_return(true, (1080, 1920, 120000), 2, 125), found);
    // 150 % and 270° were set by hand, HDR turned off and another resolution chosen.
    assert_eq!(
        on_return(false, (3840, 2160, 60000), 4, 150),
        Pending::default()
    );
    // Each on its own.
    let left = on_return(true, (1080, 1920, 120000), 2, 150);
    assert_eq!(
        left,
        Pending {
            scale: None,
            ..found.clone()
        }
    );
    // Not readable for the moment: the end of the stream compares it again.
    let busy = || bail!("busy");
    let unread = still_left(&found, true, || bail!("busy"), busy, busy);
    assert_eq!(unread, found);
    // An entry that names no change has nothing to put back.
    let none = Pending {
        hdr: Some((false, false)),
        ..Default::default()
    };
    assert_eq!(leftovers(&none, true), Pending::default());
    assert_eq!(leftovers(&none, false), Pending::default());
    // Cut off inside the apply, Windows may have landed on a scale of its own.
    let cut_off = Pending {
        scale: Some((100, 225)),
        scale_requested: true,
        ..Default::default()
    };
    let left = still_left(
        &cut_off,
        false,
        || panic!("no mode recorded"),
        || panic!("no rotation recorded"),
        || Ok(200),
    );
    assert_eq!(left.scale, Some((100, 200)));
}
#[test]
fn a_mode_is_recorded_in_the_shape_from_before_the_turn() {
    let portrait = (1080, 1920, 60000);
    for (turn, recorded) in [
        (None, portrait),
        (Some((1, 2)), (1920, 1080, 60000)),
        (Some((4, 1)), (1920, 1080, 60000)),
        (Some((1, 3)), portrait),
    ] {
        assert_eq!(before_turn(portrait, turn), recorded, "{turn:?}");
    }
}
/// HDR is switched on in Windows, and a fullscreen SDR game holds it back.
fn held_back(id: &str) -> Monitor {
    let mut display = monitor(id, 1, false);
    display.hdr_requested = true;
    display
}
#[test]
fn hdr_a_fullscreen_game_holds_back_stays_the_persons() {
    for taken in [true, false] {
        let set = |_: &Monitor, enabled: bool| -> Result<()> {
            assert!(enabled);
            if taken { Ok(()) } else { bail!("timed out") }
        };
        // Nothing journaled, so there is nothing to replay after a crash either.
        let no_journal = |_, _| -> Result<()> { panic!("not the stream's change") };
        let mut at_start = Settings {
            users: 1,
            ..Default::default()
        };
        let started = lease_hdr(
            &mut at_start,
            &held_back("tv"),
            Some(true),
            None,
            no_journal,
            set,
        );
        assert_eq!(started.unwrap(), taken);
        let mut live = Settings {
            users: 1,
            ..Default::default()
        };
        let switched = switch_hdr(&mut live, &held_back("tv"), Some(true), no_journal, set);
        assert_eq!(switched.is_ok(), taken);
        for settings in [at_start, live] {
            for now in [held_back("tv"), monitor("tv", 1, true)] {
                assert!(restore_settings(
                    &settings,
                    "tv",
                    "TV",
                    false,
                    Some(&[now]),
                    |_, _| panic!("the person's HDR was changed"),
                    |_, _| panic!("no mode recorded"),
                    |_, _| panic!("no rotation recorded"),
                    |_, _| panic!("no scale recorded"),
                ));
            }
        }
    }
    // A stream that wants SDR turns it off, and its end back on.
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    let shown = monitor("tv", 1, true);
    lease_hdr(
        &mut settings,
        &shown,
        Some(false),
        None,
        |_, _| Ok(()),
        |_, _| Ok(()),
    )
    .unwrap();
    let (_, previous, applied) = settings.color.unwrap();
    assert_eq!((previous, applied), (true, false));
}
#[test]
fn an_earlier_streams_hdr_is_taken_back_although_a_fullscreen_game_holds_it_back() {
    let found = Pending {
        hdr: Some((false, true)),
        ..Default::default()
    };
    for requested in [None, Some(false), Some(true)] {
        let mut settings = Settings {
            users: 1,
            ..Default::default()
        };
        let display = held_back("tv");
        let left = leftovers(&found, hdr_switch(&display));
        lease_hdr(
            &mut settings,
            &display,
            requested,
            left.hdr,
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
        .unwrap();
        let (_, previous, applied) = settings.color.expect("the earlier stream's change");
        assert_eq!((previous, applied), (false, true), "{requested:?}");
    }
}
#[test]
fn a_saved_layout_keeps_hdr_a_fullscreen_game_holds_back() {
    let displays = [
        held_back("tv"),
        monitor("desk", 1, false),
        monitor("side", 1, true),
    ];
    let saved = snapshot::hdr_switches(&displays);
    assert_eq!(
        (saved["tv"], saved["desk"], saved["side"]),
        (true, false, true)
    );
}
/// The launch failed with "HDR transition timed out" instead of streaming in SDR.
#[test]
fn a_stream_starts_without_the_hdr_windows_refused_and_teardown_takes_the_request_back() {
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    let mut journaled = None;
    let taken = lease_hdr(
        &mut settings,
        &monitor("ours", 1, false),
        Some(true),
        None,
        |before, applied| {
            journaled = Some((before, applied));
            Ok(())
        },
        |_, _| anyhow::bail!("HDR transition timed out"),
    );
    assert!(
        !taken.unwrap(),
        "refused, and no reason to refuse the stream"
    );
    assert_eq!(journaled, Some((false, true)));
    // Windows still has the request: it goes with the stream.
    let mut armed = monitor("ours", 1, false);
    armed.hdr_requested = true;
    let nothing = |_, _| -> Result<()> { panic!("only HDR was asked for") };
    let mut restored = None;
    assert!(restore_settings(
        &settings,
        "ours",
        "OURS",
        true,
        Some(&[armed]),
        |_, enabled| {
            restored = Some(enabled);
            Ok(())
        },
        |_, _| panic!("only HDR was asked for"),
        nothing,
        nothing
    ));
    assert_eq!(restored, Some(false));
}
/// Issue #208: RTX HDR switched on and off again while the stream runs.
#[test]
fn a_running_stream_switches_hdr_and_teardown_still_restores_the_state_before_it() {
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    // The PC's display was in SDR and the stream turned its HDR on.
    settings.color = Some((monitor("tv", 1, false), false, true));
    let color = |settings: &Settings| {
        let (_, previous, applied) = settings.color.as_ref().unwrap();
        (*previous, *applied)
    };
    let journal = std::cell::RefCell::new(vec![]);
    let record = |before, applied| {
        journal.borrow_mut().push((before, applied));
        Ok(())
    };
    let set = std::cell::Cell::new(None);
    let apply = |_: &Monitor, enabled| {
        set.set(Some(enabled));
        Ok(())
    };
    let hdr = monitor("tv", 1, true);
    assert!(switch_hdr(&mut settings, &hdr, Some(false), record, apply).unwrap());
    assert_eq!(
        (set.take(), color(&settings)),
        (Some(false), (false, false))
    );
    let sdr = monitor("tv", 1, false);
    assert!(switch_hdr(&mut settings, &sdr, Some(true), record, apply).unwrap());
    assert_eq!((set.take(), color(&settings)), (Some(true), (false, true)));
    assert_eq!(*journal.borrow(), [(true, false), (false, true)]);
    // No state asked for: the one from before the stream comes back.
    assert!(switch_hdr(&mut settings, &hdr, None, record, apply).unwrap());
    assert_eq!(
        (set.take(), color(&settings)),
        (Some(false), (false, false))
    );

    // A display another stream uses, or one without HDR, keeps its state.
    let untouched = |_: &Monitor, _| -> Result<()> { panic!("the display is left alone") };
    settings.users = 2;
    assert!(!switch_hdr(&mut settings, &sdr, Some(true), record, untouched).unwrap());
    settings.users = 1;
    let mut plain = monitor("tv", 1, false);
    plain.hdr_supported = false;
    assert!(!switch_hdr(&mut settings, &plain, Some(true), record, untouched).unwrap());
    assert_eq!(color(&settings), (false, false));

    // Windows refused: the display has the state it had, and teardown looks for that one.
    journal.borrow_mut().clear();
    let refused = |_: &Monitor, _| -> Result<()> { bail!("refused") };
    assert!(switch_hdr(&mut settings, &sdr, Some(true), record, refused).is_err());
    assert_eq!(color(&settings), (false, false));
    assert_eq!(*journal.borrow(), [(false, true), (false, false)]);
}
#[test]
fn a_displays_sole_stream_turns_and_scales_it_and_teardown_turns_it_back_first() -> Result<()> {
    let mut settings = Settings {
        users: 1,
        ..Default::default()
    };
    let mut journaled = Vec::new();
    let mut set = Vec::new();
    // Upright (1) to 90° (2), recorded before it turns.
    assert!(lease_setting(
        settings.users,
        &mut settings.rotation,
        1,
        2,
        |before, applied| {
            journaled.push((before, applied));
            Ok(())
        },
        |rotation| {
            set.push(rotation);
            Ok(())
        },
    )?);
    assert!(lease_setting(
        settings.users,
        &mut settings.scale,
        100,
        150,
        |before, applied| {
            journaled.push((before, applied));
            Ok(())
        },
        |_| Ok(()),
    )?);
    assert_eq!((journaled, set), (vec![(1, 2), (100, 150)], vec![2]));
    assert_eq!(
        (settings.rotation, settings.scale),
        (Some((1, 2)), Some((100, 150)))
    );
    // Already at the angle, or a second stream: nothing changes.
    let mut kept = None;
    let nothing = |_, _| -> Result<()> { panic!("nothing to journal") };
    assert!(!lease_setting(1, &mut kept, 2, 2, nothing, |_| panic!(
        "not set"
    ))?);
    assert!(!lease_setting(2, &mut kept, 1, 2, nothing, |_| panic!(
        "not set"
    ))?);
    assert_eq!(kept, None);
    // An original an earlier stream left pending wins over the current value.
    let mut adopted = Some((1, 4));
    assert!(lease_setting(
        1,
        &mut adopted,
        4,
        2,
        |_, _| Ok(()),
        |_| Ok(())
    )?);
    assert_eq!(adopted, Some((1, 2)));
    // A refused turn keeps the record: teardown finds the display unturned
    // and leaves it, and recovery has the original until then.
    let mut refused = None;
    assert!(lease_setting(1, &mut refused, 1, 2, |_, _| Ok(()), |_| bail!("busy")).is_err());
    assert_eq!(refused, Some((1, 2)));
    settings.mode = Some(((2560, 1440, 60000), (2400, 1080, 120000)));
    let order = std::cell::RefCell::new(Vec::new());
    let present = [monitor("tv", 1, false)];
    assert!(restore_settings(
        &settings,
        "tv",
        "TV",
        false,
        Some(&present),
        |_, _| panic!("HDR untouched"),
        |previous, _| {
            order
                .borrow_mut()
                .push(format!("mode {}x{}", previous.0, previous.1));
            Ok(())
        },
        |previous, _| {
            order.borrow_mut().push(format!("rotation {previous}"));
            Ok(())
        },
        |previous, _| {
            order.borrow_mut().push(format!("scale {previous}"));
            Ok(())
        },
    ));
    // The mode was recorded in the shape the display had before it turned.
    assert_eq!(order.take(), ["rotation 1", "mode 2560x1440", "scale 100"]);
    // Gone at the end: nothing is turned, scaled, or re-moded and the journal entry stays.
    assert!(!restore_settings(
        &settings,
        "tv",
        "TV",
        false,
        Some(&[]),
        |_, _| panic!("HDR untouched"),
        |_, _| panic!("a display that is gone must not restore mode"),
        |_, _| panic!("a display that is gone is not turned"),
        |_, _| panic!("a display that is gone is not scaled"),
    ));
    // A failed mode read/restore keeps the journal entry for recovery too.
    assert!(!restore_settings(
        &settings,
        "tv",
        "TV",
        false,
        Some(&present),
        |_, _| panic!("HDR untouched"),
        |_, _| bail!("mode query failed"),
        |_, _| Ok(()),
        |_, _| Ok(()),
    ));
    // A failed turn back keeps the entry for recovery too.
    assert!(!restore_settings(
        &settings,
        "tv",
        "TV",
        false,
        Some(&present),
        |_, _| panic!("HDR untouched"),
        |_, _| Ok(()),
        |_, _| bail!("busy"),
        |_, _| Ok(()),
    ));
    Ok(())
}
#[test]
fn a_physical_stream_takes_the_named_display_or_the_primary_one() {
    let mut first = monitor("a", 1, false);
    first.monitor_device_path = r"\\?\DISPLAY#A".into();
    let mut primary = monitor("b", 2, false);
    primary.primary = true;
    primary.display_name = r"\\.\DISPLAY2".into();
    primary.monitor_device_path = r"\\?\DISPLAY#B".into();
    let choices = [first, primary];
    assert_eq!(
        choose(&choices, "a").map(|m| m.device_id.as_str()),
        Some("a")
    );
    assert_eq!(
        choose(&choices, "").map(|m| m.device_id.as_str()),
        Some("b")
    );
    assert!(choose(&choices, "missing").is_none());
    assert_eq!(
        choose(&choices[..1], "").map(|m| m.device_id.as_str()),
        Some("a")
    );
}
#[test]
fn previous_golden_snapshot_import_preserves_fractional_rates_clones_hdr_and_origins() {
    let document = serde_json::json!({
        "topology":[["a","b"]],"primary":"a",
        "modes":{"a":{"w":1920,"h":1080,"num":60000,"den":1001},"b":{"w":1920,"h":1080,"num":60000,"den":1001}},
        "hdr":{"a":"on","b":"off"}, "origins":{"a":{"x":-1920,"y":0},"b":{"x":-1920,"y":0}},
        "layouts":{"a":{"rotation":90},"b":{"rotation":0}}
    });
    let snapshot = Snapshot::decode(&document).unwrap();
    assert!((snapshot.nodes[0].mode.refresh_hz - 59.94005994).abs() < 1e-8);
    assert_eq!(snapshot.nodes[0].desired_position.x, -1920);
    assert!(snapshot.nodes[0].primary);
    assert_eq!(
        snapshot.clone_groups,
        [vec!["a".to_owned(), "b".to_owned()]]
    );
    assert!(snapshot.hdr["a"]);
    assert!(!snapshot.hdr["b"]);
    assert_eq!(snapshot.rotation["a"], 2);
    let mut malformed = document.clone();
    malformed["modes"]["a"]["den"] = 0.into();
    assert!(Snapshot::decode(&malformed).is_err());
    assert!(Snapshot::decode(&serde_json::json!({"version":2,"nodes":[],"hdr":{}})).is_err());
}
#[test]
fn a_display_back_at_its_saved_scale_logs_nothing() {
    assert!(!scale_moved(125, Some(125), Some(125)));
    assert!(!scale_moved(125, None, None));
    assert!(!scale_moved(125, None, Some(125)));
}
#[test]
fn a_display_back_at_another_scale_is_logged_even_if_its_mode_fixes_it() {
    assert!(scale_moved(125, Some(100), Some(125)));
    assert!(scale_moved(125, Some(125), Some(150)));
    assert!(scale_moved(100, None, Some(125)));
}
