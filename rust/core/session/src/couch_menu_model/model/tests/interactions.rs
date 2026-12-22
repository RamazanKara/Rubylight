//! Tests for couch menu setting changes, busy/error states, pointer taps, scrolling, and PC commands.
use super::super::*;
use super::{Run, choice, hints, layout, preset, snapshot, toggle};
use rubylight_native_api::radeon::{Choice, Range};

#[test]
fn couch_menu_model_changes_go_out_as_native_api_changes() {
    let mut run = Run::new(snapshot());
    let change = |target, id: &str, value| {
        Some(Action::Change {
            target,
            change: Change {
                id: id.into(),
                value,
            },
        })
    };
    run.focus("Stream preset");
    assert_eq!(run.focused(), "Stream preset | Balanced");
    let reference = Value::Choice("reference".into());
    assert_eq!(
        run.nav(Nav::Right),
        change(Target::Preset, "stream_preset", reference)
    );
    run.menu.finish(Ok(()));
    run.snap.preset.as_mut().unwrap().control = preset().control;
    let lowest = Value::Choice("lowest_latency".into());
    assert_eq!(
        run.nav(Nav::Left),
        change(Target::Preset, "stream_preset", lowest)
    );
    run.menu.finish(Ok(()));
    let Control::Choice { index, .. } = &mut run.snap.preset.as_mut().unwrap().control else {
        unreachable!()
    };
    *index = 0;
    assert_eq!(run.nav(Nav::Left), None, "the first choice stops Left");
    let balanced = Value::Choice("balanced".into());
    assert_eq!(
        run.nav(Nav::Accept),
        change(Target::Preset, "stream_preset", balanced)
    );
    run.menu.finish(Ok(()));

    run.focus("Night mode");
    let night = items::AUDIO_NIGHT_MODE;
    assert_eq!(run.nav(Nav::Left), None, "already off");
    assert_eq!(
        run.nav(Nav::Right),
        change(Target::Item, night, Value::Bool(true))
    );
    run.menu.finish(Ok(()));
    assert_eq!(
        run.nav(Nav::Accept),
        change(Target::Item, night, Value::Bool(true))
    );
    run.menu.finish(Ok(()));

    run.nav(Nav::Back);
    run.focus("Radeon settings");
    run.nav(Nav::Accept);
    run.focus("Image sharpening");
    assert_eq!(run.focused(), "Image sharpening | 80 %");
    let radeon = Target::Radeon { gpu: 0 };
    let sharp = "graphics.sharpness";
    assert_eq!(
        run.nav(Nav::Right),
        change(radeon, sharp, Value::Integer(90))
    );
    run.menu.finish(Ok(()));
    assert_eq!(
        run.nav(Nav::Left),
        change(radeon, sharp, Value::Integer(70))
    );
    run.menu.finish(Ok(()));
    let settings = &mut run.snap.radeon.as_mut().unwrap().settings;
    let Control::Integer { value, .. } = &mut settings[1].control else {
        unreachable!()
    };
    *value = 100;
    assert_eq!(run.nav(Nav::Right), None, "the top stops Right");
    assert_eq!(run.nav(Nav::Accept), None, "Accept saturates at the top");
    run.menu.finish(Ok(()));
    run.focus("Restore Radeon settings");
    assert_eq!(run.nav(Nav::Accept), None, "Restore needs a confirm");
    assert_eq!(run.message(), "Press again within 5 s to confirm");
    assert_eq!(run.nav(Nav::Accept), Some(Action::RestoreRadeon { gpu: 0 }));
}

#[test]
fn couch_menu_model_working_and_failures() {
    let mut run = Run::new(snapshot());
    run.focus("Disconnect");
    assert_eq!(run.nav(Nav::Accept), None, "Disconnect needs a confirm");
    assert_eq!(run.nav(Nav::Accept), Some(Action::Disconnect));
    assert!(run.menu.busy());
    assert_eq!(
        run.focused(),
        "Disconnect (game keeps running) | Working..."
    );
    assert_eq!(run.nav(Nav::Accept), None, "accepts wait for the action");
    assert_eq!(run.nav(Nav::Down), None, "focus moves wait too");
    assert!(run.focused().starts_with("Disconnect"), "nothing queued");
    assert_eq!(run.nav(Nav::Right), None);
    assert_eq!(run.nav(Nav::Back), None, "Back cannot cancel mid-action");
    run.menu
        .finish(Err("access denied by the session owner".into()));
    assert!(!run.menu.busy());
    assert_eq!(
        run.message(),
        "Failed: access denied by the session owner",
        "nothing cut"
    );
    run.nav(Nav::Down);
    assert_eq!(
        run.message(),
        "Failed: access denied by the session owner",
        "until the next action"
    );
    run.nav(Nav::Up);
    assert_eq!(run.nav(Nav::Accept), None, "Disconnect arms again");
    assert!(run.nav(Nav::Accept).is_some());
    assert_eq!(run.message(), "");
}

#[test]
fn couch_menu_model_a_tap_focuses_then_activates_its_row() {
    let mut run = Run::new(snapshot());
    // Rows never move, so one layout serves all taps.
    let panel = run.panel();
    let at = |[x, y]: [i32; 2]| Nav::Point {
        x: (panel.rect.origin[0] as i32 + x) as f32 / 1920.,
        y: (panel.rect.origin[1] as i32 + y) as f32 / 1080.,
    };
    let row = |label: &str| {
        let row = panel.rows.iter().find(|row| row.label.starts_with(label));
        row.unwrap().area
    };
    let middle = |label: &str| {
        let [x, y, w, h] = row(label);
        [x + w / 2, y + h / 2]
    };
    let disconnect = middle("Disconnect");
    assert_eq!(run.nav(at(disconnect)), None, "a first tap only focuses");
    assert!(run.focused().starts_with("Disconnect"));
    assert_eq!(
        run.nav(at(disconnect)),
        None,
        "a tap on the focused row arms its confirm"
    );
    assert_eq!(
        run.nav(at(disconnect)),
        Some(Action::Disconnect),
        "the third tap confirms"
    );
    run.menu.finish(Ok(()));
    // The note under the label is part of its row, down to the last pixel.
    let [x, y, _, h] = row("Stream preset");
    let note = [x + 40, y + h - 1];
    assert_eq!(run.nav(at(note)), None, "the note's row only focuses");
    assert!(run.focused().starts_with("Stream preset"));
    let balanced = Value::Choice("reference".into());
    assert_eq!(
        run.nav(at(note)),
        Some(Action::Change {
            target: Target::Preset,
            change: Change {
                id: "stream_preset".into(),
                value: balanced,
            },
        }),
        "a note belongs to its row"
    );
    run.menu.finish(Ok(()));
    let end = middle("End session");
    assert_eq!(run.nav(at(end)), None, "first tap focuses");
    assert_eq!(run.nav(at(end)), None, "second tap arms");
    assert_eq!(
        run.nav(at(end)),
        Some(Action::EndSession),
        "third tap confirms"
    );
    run.menu.finish(Ok(()));
    let focused = run.focused();
    assert_eq!(run.nav(at([60, 40])), None, "the title is no row");
    let gap = [x + 40, row("End session")[1] - 4];
    assert_eq!(run.nav(at(gap)), None, "nor is the space between groups");
    assert_eq!(run.focused(), focused);
}

#[test]
fn couch_menu_model_page_jumps_move_by_a_page() {
    let mut snap = snapshot();
    snap.items = (0..20)
        .map(|i| toggle(&format!("item{i}"), &format!("Item {i}"), false))
        .collect();
    let mut run = Run::new(snap);
    assert_eq!(run.nav(Nav::End), None);
    assert!(run.focused().starts_with("Quit game"));
    assert_eq!(run.nav(Nav::PageUp), None);
    assert!(!run.focused().starts_with("Quit game"));
    let page_up_focus = run.focused().to_owned();
    assert_eq!(run.nav(Nav::PageDown), None);
    assert!(run.focused().starts_with("Quit game"));
    assert_eq!(run.nav(Nav::Home), None);
    assert!(run.focused().starts_with("Back to game"));
    assert_eq!(run.nav(Nav::PageDown), None);
    assert!(run.focused().starts_with("Item"));
    let _ = page_up_focus;
    assert_eq!(run.nav(Nav::PageUp), None);
    assert!(run.focused().starts_with("Back to game"));
}

#[test]
fn couch_menu_model_long_pages_scroll_to_the_focus() {
    let mut snap = snapshot();
    snap.items = (0..20)
        .map(|i| toggle(&format!("item{i}"), &format!("Item {i}"), false))
        .collect();
    let mut run = Run::new(snap);
    for _ in 0..30 {
        let panel = run.panel();
        let focus = panel.view.focus;
        assert!(panel.rows.iter().any(|row| row.index == focus));
        assert!(panel.rows.len() < panel.view.rows.len());
        assert!(panel.scroll.is_some());
        run.nav(Nav::Down);
    }
}

#[test]
fn couch_menu_model_odd_host_values_do_not_panic_the_worker() {
    let mut snap = snapshot();
    snap.items = vec![
        choice("empty", "Empty choice", 3, &[]),
        Setting {
            control: Control::Integer {
                value: i64::MAX,
                range: Range {
                    min: 10,
                    max: 0,
                    step: 0,
                },
                unit: None,
            },
            ..choice("inverted", "Inverted range", 0, &[])
        },
    ];
    let mut run = Run::new(snap);
    run.focus("Empty choice");
    for nav in [Nav::Accept, Nav::Left, Nav::Right] {
        assert_eq!(run.nav(nav), None, "{nav:?}");
    }
    run.focus("Inverte");
    for nav in [Nav::Accept, Nav::Left, Nav::Right] {
        run.nav(nav);
        run.menu.finish(Ok(()));
    }
    run.panel();
}

#[test]
fn couch_menu_setting_from_a_native_api_setting() {
    let base = radeon::Setting {
        id: "encoder.focus".into(),
        group: "encoder".into(),
        kind: Kind::Choice,
        state: ControlState::Configurable,
        value: Some(Value::Choice("still".into())),
        range: None,
        options: vec![
            Choice {
                value: "off".into(),
                label: "Off".into(),
            },
            Choice {
                value: "still".into(),
                label: "Still areas".into(),
            },
        ],
        unit: None,
        restore: None,
        reason: None,
        message: None,
    };
    let row = Setting::from_radeon(&base, "Encoder focus".into());
    assert_eq!(row.id, "encoder.focus");
    assert_eq!(row.availability, Availability::Ready);
    assert!(matches!(row.control, Control::Choice { index: 1, .. }));
    let locked = Setting::from_radeon(
        &radeon::Setting {
            state: ControlState::ReadOnly,
            reason: Some("Set by the host".into()),
            ..base.clone()
        },
        "Encoder focus".into(),
    );
    assert_eq!(
        locked.availability,
        Availability::Locked("Set by the host".into())
    );
    let unknown = Setting::from_radeon(
        &radeon::Setting {
            state: ControlState::Unsupported,
            kind: Kind::Unknown,
            value: Some(Value::Integer(3)),
            ..base.clone()
        },
        "x".into(),
    );
    assert_eq!(unknown.control, Control::Text("3".into()));
    assert_eq!(
        unknown.availability,
        Availability::Locked("Unsupported".into())
    );
    let integer = Setting::from_radeon(
        &radeon::Setting {
            kind: Kind::Integer,
            value: Some(Value::Integer(40)),
            range: Some(Range {
                min: 0,
                max: 100,
                step: 5,
            }),
            unit: Some("%".into()),
            ..base
        },
        "x".into(),
    );
    assert!(matches!(
        integer.control,
        Control::Integer { value: 40, .. }
    ));
    assert_eq!(
        items::label_path(items::ENCODER_FOCUS),
        "couch_menu/items/encoder_focus"
    );
}

#[test]
fn couch_menu_model_pc_commands_run_by_index_after_a_confirm() {
    let mut run = Run::new(Snapshot {
        commands: vec!["Lock PC".into(), "Desktop pet".into()],
        ..snapshot()
    });
    let rows = run.rows();
    let at = |label: &str| rows.iter().position(|row| row.starts_with(label));
    assert!(at("Night mode") < at("Lock PC"));
    assert!(at("Desktop pet") < at("Disconnect"));
    run.focus("Desktop pet");
    assert_eq!(run.focused(), "Desktop pet | Run");
    assert_eq!(run.nav(Nav::Accept), None, "a command needs a confirm");
    assert_eq!(run.message(), "Press again within 5 s to confirm");
    assert_eq!(
        run.nav(Nav::Accept),
        Some(Action::RunCommand {
            index: 1,
            name: "Desktop pet".into()
        })
    );
    run.menu.finish(Err("The command changed.".into()));
    assert_eq!(run.message(), "Failed: The command changed.");
    // The confirm is per command row.
    run.focus("Lock PC");
    run.nav(Nav::Accept);
    run.focus("Desktop pet");
    assert_eq!(run.nav(Nav::Accept), None);
    // Without commands there are no rows.
    let run = Run::new(snapshot());
    assert!(!run.rows().iter().any(|row| row.ends_with("Run")));
}

#[test]
fn couch_menu_model_action_item_triggers_on_accept_without_chevrons() {
    let mut snap = snapshot();
    snap.items.push(Setting {
        id: items::SAVE_CLIP.into(),
        label: "Save clip".into(),
        control: Control::Action("30 s".into()),
        availability: Availability::Ready,
        applies: Applies::Live,
        needs_host_control: false,
    });
    let mut run = Run::new(snap);
    run.focus("Save clip");
    assert_eq!(
        run.focused(),
        "Save clip | 30 s",
        "action rows show their status"
    );
    assert_eq!(run.nav(Nav::Left), None);
    assert_eq!(run.nav(Nav::Right), None);
    assert_eq!(
        run.nav(Nav::Accept),
        Some(Action::Change {
            target: Target::Item,
            change: Change {
                id: items::SAVE_CLIP.into(),
                value: Value::Bool(true),
            },
        })
    );
    assert!(run.menu.busy());
    assert_eq!(run.focused(), "Save clip | Working...");
    run.menu.finish(Ok(()));
    assert!(!run.menu.busy());

    // A locked action item refuses Accept and shows its reason.
    run.snap.items.last_mut().unwrap().availability =
        Availability::Locked("Another clip is being saved.".into());
    assert_eq!(run.nav(Nav::Accept), None);
    assert_eq!(
        run.reason().as_deref(),
        Some("Another clip is being saved.")
    );
}

#[test]
fn couch_menu_model_shows_the_keys_that_close_it() {
    let mut run = Run::new(snapshot());
    // The first open says first how to leave, until the first press.
    assert_eq!(hints(&run), ["L3+R3 close", "A select", "B back"]);
    run.nav(Nav::Down);
    assert_eq!(hints(&run), ["A select", "B back", "L3+R3 close"]);
    // Whatever the host says closes it, and nothing when it says nothing.
    run.snap.close = vec!["Ctrl", "Alt", "Backspace"];
    assert_eq!(hints(&run)[2], "Ctrl+Alt+Backspace close");
    run.snap.close.clear();
    assert_eq!(hints(&run), ["A select", "B back"]);
}

#[test]
fn couch_menu_model_a_mouse_moving_inside_a_row_changes_nothing() {
    let mut run = Run::new(snapshot());
    let panel = run.panel();
    let at = |x: i32, y: i32| Nav::Hover {
        x: (panel.rect.origin[0] as i32 + x) as f32 / 1920.,
        y: (panel.rect.origin[1] as i32 + y) as f32 / 1080.,
    };
    let row = |label: &str| {
        let row = panel.rows.iter().find(|row| row.label.starts_with(label));
        row.unwrap().area
    };
    let digest = |run: &Run| run.menu.digest(&run.snap, &layout());
    let still = digest(&run);
    // Beside the rows, and over the one that has the focus: as before.
    let [x, y, w, h] = row("Back to game");
    for (px, py) in [(-50, 5), (30, 30), (x + 5, y + 5), (x + w - 5, y + h - 5)] {
        assert_eq!(run.nav(at(px, py)), None);
        assert_eq!(digest(&run), still, "at {px},{py}");
    }
    // Another row is marked once, wherever in it the mouse is.
    let [x, y, w, h] = row("Night mode");
    run.nav(at(x + 5, y + 5));
    let marked = digest(&run);
    assert_ne!(marked, still);
    assert_eq!(run.view().hover, Some(3));
    for (px, py) in [
        (x + 6, y + 5),
        (x + w / 2, y + h / 2),
        (x + w - 1, y + h - 1),
    ] {
        run.nav(at(px, py));
        assert_eq!(digest(&run), marked, "at {px},{py}");
    }
    assert!(run.focused().starts_with("Back to game"), "no focus");
    run.nav(at(30, 30));
    assert_eq!(digest(&run), still, "gone when the mouse leaves");
    // A press on another device takes the mark away.
    run.nav(at(x + 5, y + 5));
    run.nav(Nav::Down);
    assert_eq!(run.view().hover, None);
}
