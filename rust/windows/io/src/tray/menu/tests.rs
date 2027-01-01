//! Ownership, display-only handoff, lifecycle, and validation of the tray popup.
use super::*;
use std::{collections::BTreeMap, path::PathBuf};

fn pending(id: usize, action: Action) -> Pending<usize> {
    Pending {
        process: id,
        point: POINT { x: 77, y: 88 },
        commands: vec![Command {
            action,
            label: "Choice\tKey".into(),
        }],
    }
}

fn system32(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32")
        .join(name)
}

fn test_target() -> Target {
    let elevated = crate::process::is_system() || crate::process::elevated().unwrap_or(false);
    Target::User { elevated }
}

#[test]
fn only_enabled_rows_in_this_popup_can_come_back() {
    let make = |action, enabled, checked| Item::Entry {
        action,
        label: "A & B".to_owned(),
        enabled,
        checked,
    };
    let mut commands = Vec::new();
    let display = rows(
        vec![
            Item::Header("Status".into()),
            make(Action::StopSessions, false, false),
            Item::Separator,
            Item::Submenu {
                label: "Rates".into(),
                items: vec![make(Action::SetBitrateKbps(50_000), true, true)],
            },
            make(Action::QuitApp(Some(TEST_GAME)), true, false),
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

// Point 1: one question at a time in both paths; right-click focuses open MessageBoxW.
#[test]
fn only_one_host_question_opens_at_a_time_across_many_clicks_and_answers() {
    let mut popup = Popup::default();
    for round in 1..=25 {
        assert!(matches!(popup.on_click(), Click::Open(None)));
        assert!(
            popup
                .on_launched(pending(round, Action::CheckUpdates))
                .is_none()
        );
        assert!(matches!(
            popup.on_poll(|_| Ok(Some(CHOICE + 1))),
            Poll::Action(Action::CheckUpdates, Some(_))
        ));
        assert!(popup.begin_modal(true));
        for _ in 0..3 {
            assert!(matches!(popup.on_click(), Click::Focus));
            assert!(matches!(popup.on_poll(|_| Ok(None)), Poll::Stop));
        }
        assert!(popup.finish_modal());
    }
    assert!(popup.begin_modal(false));
    assert!(matches!(popup.on_click(), Click::Ignore));
    assert!(popup.finish_modal());
    assert!(popup.begin_modal(true));
    assert!(matches!(popup.on_click(), Click::Focus));
    assert!(popup.finish_modal());

    let (accepted, found) = std::thread::spawn(|| {
        let (hwnd, reg) = prepare_menu_window(POINT::default(), || {}).unwrap();
        let owner = hwnd.0 as usize;
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_t = std::sync::Arc::clone(&done);
        let closer = std::thread::spawn(move || {
            let hwnd = HWND(owner as *mut _);
            let mut saw = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while !done_t.load(std::sync::atomic::Ordering::Acquire) && Instant::now() < deadline {
                // SAFETY: `hwnd` stays alive until after `closer.join()`.
                if unsafe { prompt_window(hwnd, false) } {
                    saw = true;
                    // SAFETY: Same live window; closes the owned MessageBoxW with IDNO.
                    unsafe {
                        prompt_window(hwnd, true);
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            saw
        });
        let accepted = confirm_owned(Some(hwnd), "Test question?");
        done.store(true, std::sync::atomic::Ordering::Release);
        let found = closer.join().unwrap();
        // SAFETY: This thread owns `hwnd` and cleans up its WTS registration before destroying it.
        unsafe {
            if reg {
                let _ = WTSUnRegisterSessionNotification(hwnd);
            }
            let _ = DestroyWindow(hwnd);
        }
        (accepted, found)
    })
    .join()
    .unwrap();
    assert!(!accepted && found);
}

// Point 2: stopped/hung helper replaced on click, killed helper cleared at once, rapid clicks work.
#[test]
fn hung_helper_is_replaced_on_new_right_click_without_leaking_timer() {
    let mut popup = Popup::default();
    assert!(popup.on_launched(pending(1, Action::Open)).is_none());
    assert!(matches!(popup.on_poll(|_| Ok(None)), Poll::Wait));
    assert!(matches!(popup.on_click(), Click::Open(Some(old)) if old.process == 1));
    assert!(popup.on_launched(pending(2, Action::Open)).is_none());
    assert!(matches!(popup.on_click(), Click::Open(Some(old)) if old.process == 2));
    assert!(popup.on_launched(pending(3, Action::Open)).is_none());
    assert!(matches!(popup.on_poll(|_| Ok(Some(CHOICE))), Poll::Stop));
    assert!(matches!(popup.on_poll(|_| Ok(None)), Poll::Stop));
    assert!(popup.on_launched(pending(4, Action::Open)).is_none());
    assert!(matches!(popup.on_poll(|_| Ok(Some(1))), Poll::Fallback(..)));
    assert!(matches!(popup.on_poll(|_| Ok(None)), Poll::Stop));

    let ping = system32("ping.exe");
    let args = ["-n", "30", "127.0.0.1"].map(std::ffi::OsString::from);
    let proc = Process::spawn(
        &ping,
        &args,
        ping.parent(),
        test_target(),
        &BTreeMap::new(),
        true,
    )
    .unwrap();
    assert!(proc.exit_code().unwrap().is_none());
    proc.terminate().unwrap();
    assert!(proc.wait(Duration::from_secs(5)).is_ok());
}

// Point 3 & 8 (working dir): before_resume runs while child is suspended, in the requested folder.
#[test]
fn foreground_right_is_granted_before_helper_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let marker = tmp.path().join("cwd.txt");
    let ps = system32("WindowsPowerShell\\v1.0\\powershell.exe");
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[IO.File]::WriteAllText('cwd.txt', [Environment]::CurrentDirectory)",
    ]
    .map(std::ffi::OsString::from);
    let mut saw_before = None;
    let proc = Process::spawn_before_resume(
        &ps,
        &args,
        Some(tmp.path()),
        test_target(),
        &BTreeMap::new(),
        true,
        |pid| {
            assert_ne!(pid, 0);
            std::thread::sleep(Duration::from_millis(80));
            saw_before = Some(marker.exists());
        },
    )
    .unwrap();
    assert_eq!(saw_before, Some(false));
    assert_eq!(proc.wait(Duration::from_secs(10)).unwrap(), 0);
    assert_eq!(
        std::fs::canonicalize(std::fs::read_to_string(&marker).unwrap().trim()).unwrap(),
        std::fs::canonicalize(tmp.path()).unwrap()
    );
}

// Point 4 & 8 (dark mode order & mixed-DPI placement): lock, switch, stop dismiss and drop answers.
#[test]
fn session_lock_user_switch_and_host_stop_dismiss_menu_and_drop_late_answers() {
    for event in [
        WTS_SESSION_LOCK,
        WTS_CONSOLE_DISCONNECT,
        WTS_REMOTE_DISCONNECT,
        WTS_SESSION_LOGOFF,
    ] {
        assert!(ends_popup(event));
    }
    assert!(!ends_popup(WTS_SESSION_UNLOCK));

    let mut popup = Popup::default();
    assert!(popup.on_launched(pending(1, Action::Open)).is_none());
    assert!(matches!(popup.dismiss(false), Dismiss::Kill(old) if old.process == 1));
    assert!(matches!(
        popup.on_poll(|_| Ok(Some(CHOICE + 1))),
        Poll::Stop
    ));
    assert!(popup.begin_modal(false));
    assert!(matches!(popup.dismiss(false), Dismiss::EndMenu));
    assert!(!popup.finish_modal());
    assert!(popup.begin_modal(true));
    assert!(matches!(popup.dismiss(true), Dismiss::CloseQuestion));
    assert!(!popup.finish_modal());
    assert!(matches!(popup.on_click(), Click::Ignore));

    let (id, cancelled) = std::thread::spawn(|| {
        let mut dark_first = false;
        let (hwnd, reg) = prepare_menu_window(POINT { x: 120, y: 140 }, || {
            dark_first = true;
            enable_dark_menus(true);
        })
        .unwrap();
        assert!(dark_first);
        // SAFETY: This thread owns `hwnd`, pins `cancelled` across `track`, and joins `locker`
        // before destroying `hwnd`.
        unsafe {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).unwrap();
            assert_eq!((rect.left, rect.top), (120, 140));
            let cancelled = Cell::new(false);
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&cancelled as *const Cell<bool>) as isize,
            );
            let raw = hwnd.0 as usize;
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let done_t = std::sync::Arc::clone(&done);
            let locker = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !done_t.load(std::sync::atomic::Ordering::Acquire)
                    && Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(25));
                    // SAFETY: `raw` is a live window handle until `locker.join()` returns.
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_WTSSESSION_CHANGE,
                        WPARAM(WTS_SESSION_LOCK as usize),
                        LPARAM(0),
                    );
                }
            });
            let id = track(
                hwnd,
                POINT { x: 120, y: 140 },
                &[Row::Text {
                    label: "Open".into(),
                    id: 1,
                    checked: false,
                }],
            )
            .unwrap();
            done.store(true, std::sync::atomic::Ordering::Release);
            locker.join().unwrap();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if reg {
                let _ = WTSUnRegisterSessionNotification(hwnd);
            }
            let _ = DestroyWindow(hwnd);
            (id, cancelled.get())
        }
    })
    .join()
    .unwrap();
    assert_eq!((id, cancelled), (0, true));
}

// Point 6: failed starts log once per cause; crashed helper logs and falls back for that click.
#[test]
fn launch_failures_log_once_per_cause_and_helper_crashes_log_and_fall_back() {
    let mut popup = Popup::<usize>::default();
    assert!(popup.note_launch_error(&anyhow::anyhow!("no shell")));
    assert!(!popup.note_launch_error(&anyhow::anyhow!("no shell")));
    assert!(popup.note_launch_error(&anyhow::anyhow!("denied")));
    assert!(popup.on_launched(pending(10, Action::Open)).is_none());
    assert!(matches!(
        popup.on_poll(|_| Ok(Some(0xC000_0135))),
        Poll::Fallback(POINT { x: 77, y: 88 }, Some(_))
    ));
    assert!(popup.on_launched(pending(11, Action::Open)).is_none());
    assert!(matches!(
        popup.on_poll(|_| Ok(Some(0xC000_0135))),
        Poll::Fallback(_, None)
    ));
    assert!(popup.note_launch_error(&anyhow::anyhow!("no shell")));
}

// Point 7: bitrate has no extra question; CheckUpdates, DisconnectWork, BackupSettings keep theirs.
#[test]
fn delegated_changes_need_host_consent_except_live_bitrate() {
    for action in [
        Action::AdjustBitrateKbps(-5_000),
        Action::SetBitrateKbps(50_000),
    ] {
        assert!(
            extra_question(&Command {
                action,
                label: "50 Mbps".into()
            })
            .is_none()
        );
    }
    for action in [
        Action::CheckUpdates,
        Action::DisconnectWork,
        Action::BackupSettings,
    ] {
        assert!(
            extra_question(&Command {
                action,
                label: "Choice\tShortcut".into()
            })
            .is_some()
        );
    }
    let mut commands = Vec::new();
    rows(
        status::menu(Status::Streaming, Some(("A", TEST_GAME)), true),
        &mut commands,
    );
    assert!(commands.iter().all(|c| matches!(
        c.action,
        Action::Open | Action::EnterPin | Action::PairDevice | Action::CheckUpdates
    )));
}
