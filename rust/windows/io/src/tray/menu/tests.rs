//! Ownership, display-only handoff and validation of a tray popup result.
use super::*;

#[test]
fn an_elevated_host_must_not_own_the_foreground_menu() {
    assert!(matches!(
        menu_target(true),
        Some(Target::User { elevated: false })
    ));
    assert!(menu_target(false).is_none());
}

#[test]
fn only_enabled_rows_in_this_popup_can_come_back() {
    let entry = |action, enabled, checked| Item::Entry {
        action,
        label: "A & B".to_owned(),
        enabled,
        checked,
    };
    let mut commands = Vec::new();
    let display = rows(
        vec![
            Item::Header("Status".into()),
            entry(Action::StopSessions, false, false),
            Item::Separator,
            Item::Submenu {
                label: "Rates".into(),
                items: vec![entry(Action::SetBitrateKbps(50_000), true, true)],
            },
            entry(Action::QuitApp(Some(TEST_GAME)), true, false),
        ],
        &mut commands,
    );
    let json = serde_json::to_string(&display).unwrap();
    assert!(!json.contains("50000") && !json.contains("generation"));
    let decoded: Vec<Row> = serde_json::from_str(&json).unwrap();
    assert!(matches!(decoded[1], Row::Text { id: 0, .. }));
    assert!(matches!(&decoded[3], Row::Submenu(_, sub)
        if matches!(&sub[..], [Row::Text { id: 1, checked: true, label }] if label == "A && B")));
    assert_eq!(
        from_exit(&commands, CHOICE + 1).unwrap().action,
        Action::SetBitrateKbps(50_000)
    );
    assert_eq!(
        from_exit(&commands, CHOICE + 2).unwrap().action,
        Action::QuitApp(Some(TEST_GAME))
    );
    for code in [0, 1, 2, CHOICE, CHOICE + 3, u32::MAX] {
        assert!(from_exit(&commands, code).is_none());
    }
}

#[test]
fn delegated_changes_need_host_consent_even_without_a_previous_prompt() {
    for action in [
        Action::CheckUpdates,
        Action::DisconnectWork,
        Action::BackupSettings,
        Action::AdjustBitrateKbps(-5_000),
        Action::SetBitrateKbps(50_000),
    ] {
        let command = Command {
            action,
            label: "Choice\tShortcut".into(),
        };
        assert!(extra_question(&command).is_some());
    }
    let mut commands = Vec::new();
    rows(
        status::menu(Status::Streaming, Some(("A", TEST_GAME)), true),
        &mut commands,
    );
    assert!(commands.iter().all(|command| matches!(
        command.action,
        Action::Open | Action::EnterPin | Action::PairDevice | Action::CheckUpdates
    )));
}
