//! Delivery order and teardown through a recording Windows injector.
use super::*;
use std::cell::RefCell;
use std::sync::mpsc;

thread_local! {
    static REPORTS: RefCell<Option<mpsc::Sender<(u32,i32)>>> = const {RefCell::new(None)};
}

fn record(inputs: &[INPUT]) -> usize {
    for input in inputs {
        // SAFETY: the INPUT tag identifies the initialized member.
        let record = unsafe {
            if input.r#type == INPUT_KEYBOARD {
                (input.Anonymous.ki.dwFlags.0 & KEYEVENTF_KEYUP.0, -1)
            } else {
                let mouse = input.Anonymous.mi;
                (mouse.dwFlags.0, mouse.dx)
            }
        };
        REPORTS.with_borrow(|sender| sender.as_ref().unwrap().send(record).unwrap());
    }
    inputs.len()
}

fn recording(tx: mpsc::Sender<(u32, i32)>) -> Result<Injector> {
    REPORTS.set(Some(tx));
    let mut device = Injector::new("", "vhf")?;
    device.inject = record;
    Ok(device)
}

const CTRL: Event = Event::Keyboard {
    key: 0xa2,
    down: true,
    flags: 0,
    modifiers: 0,
};
const CLICK: Event = Event::MouseButton {
    button: 1,
    down: true,
};

#[test]
fn queue_delay_and_actual_injection_have_separate_maxima() {
    let peaks = Peaks::default();
    let start = Instant::now();
    let ms = Duration::from_millis;
    peaks.record(start, start + ms(9), start + ms(10));
    peaks.record(start, start + ms(1), start + ms(6));
    assert_eq!(peaks.take(), (ms(9), ms(5)));
    assert_eq!(peaks.take(), Default::default());
}

#[test]
fn refused_moves_log_once_then_count_repetitions() {
    let mut errors = DeliveryErrors::default();
    let now = Instant::now();
    assert!(errors.report(now));
    for n in 1..1000 {
        assert!(!errors.report(now + Duration::from_millis(n)));
    }
    assert_eq!(errors.suppressed, 999);
    assert!(errors.report(now + butterpollo_session::session::EVENT_PERIOD));
    assert_eq!(errors.suppressed, 0);
}

#[test]
fn stalled_desktop_keeps_chords_in_order_and_releases_on_disconnect() -> Result<()> {
    let (entered, busy) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let (done, timing) = mpsc::channel();
    let mut peer = Injector::new("", "vhf")?;
    let worker = Desktop::start(
        move || recording(tx).unwrap(),
        move |_, received, injected| {
            if let Some(at) = received {
                done.send((at, injected)).unwrap();
            }
        },
    )?;
    worker.update(move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    peer.desktop = Some(worker);
    busy.recv_timeout(Duration::from_secs(3))?;
    let before = Instant::now();
    peer.begin_input_pass(Some(before));
    peer.apply(&CTRL)?;
    peer.apply(&Event::Relative { x: 1, y: 0 })?;
    peer.apply(&CLICK)?;
    peer.apply(&Event::Relative { x: 2, y: 0 })?;
    peer.apply(&Event::Scroll {
        amount: 120,
        horizontal: false,
    })?;
    // A controller update bypasses the held queue and the desktop mutex.
    peer.apply(&Event::Haptics(false))?;
    assert!(rx.try_recv().is_err());
    let release = Instant::now();
    go.send(())?;
    let (at, injected) = timing.recv_timeout(Duration::from_secs(3))?;
    assert_eq!(before, at);
    assert!(injected >= release);
    drop(peer);
    let reports: Vec<_> = rx.into_iter().collect();
    assert_eq!(
        reports,
        vec![
            (0, -1),
            (MOUSEEVENTF_MOVE.0, 1),
            (MOUSEEVENTF_LEFTDOWN.0, 0),
            (MOUSEEVENTF_MOVE.0, 2),
            (MOUSEEVENTF_WHEEL.0, 0),
            (KEYEVENTF_KEYUP.0, -1),
            (MOUSEEVENTF_LEFTUP.0, 0)
        ]
    );
    Ok(())
}

#[test]
fn desktop_permission_wakes_before_a_260ms_close_can_drop_a_queued_click() -> Result<()> {
    use crate::workstation::approval;
    use windows::core::w;

    // A message-only stand-in for the local dialog. Without the wake, a
    // modal move lasts past MAX_AGE and Progress discards the queued click.
    let dialog = approval::try_local_approval().unwrap();
    // SAFETY: Predefined class, no user data, created and destroyed here.
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )?
    };
    approval::set_live_window(Some(hwnd));
    let mut wake = Vec::new();
    click_while_closing(|deadline| {
        while Instant::now() < deadline {
            let mut msg = MSG::default();
            // SAFETY: Read only messages for our own live test window.
            if unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
                wake.push(msg.message);
                if msg.message == WM_APP {
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        approval::set_live_window(None);
        // SAFETY: We own this message-only window on this thread.
        unsafe {
            DestroyWindow(hwnd)?;
        }
        drop(dialog);
        Ok(())
    })?;
    assert_eq!(wake, [WM_CANCELMODE, WM_APP]);
    Ok(())
}

#[test]
fn password_window_closes_before_a_260ms_wait_can_drop_a_queued_click() -> Result<()> {
    use crate::workstation::approval::{PasswordPrompt, try_console_input};
    let closed = std::cell::Cell::new(false);
    let password = PasswordPrompt::try_open(|| {
        assert!(try_console_input().is_none());
        closed.set(true);
    })
    .unwrap();
    click_while_closing(|deadline| {
        // The supervisor checks between reads even when the owner helper
        // is stuck in a modal loop and sends no progress.
        while Instant::now() < deadline && !password.cancelled() {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(password);
        assert!(closed.get());
        Ok(())
    })
}

fn click_while_closing(close: impl FnOnce(Instant) -> Result<()>) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    let mut peer = Injector::new("", "vhf")?;
    peer.desktop = Some(Desktop::start(
        move || {
            let mut device = recording(tx).unwrap();
            device.input.policy.left_release_delay = Default::default();
            device
        },
        |_, _, _| {},
    )?);

    peer.apply(&CTRL)?;
    std::thread::sleep(Duration::from_millis(20));
    assert!(rx.try_recv().is_err());
    assert!(
        peer.apply_all(&[
            CLICK,
            Event::MouseButton {
                button: 1,
                down: false
            }
        ])
        .is_empty()
    );
    let (done, drained) = mpsc::channel();
    peer.desktop
        .as_ref()
        .unwrap()
        .update(move |_| done.send(()).unwrap());
    let deadline = Instant::now() + Duration::from_millis(260);
    close(deadline)?;
    drained.recv_timeout(Duration::from_secs(3))?;
    drop(peer);
    assert_eq!(
        rx.into_iter().collect::<Vec<_>>(),
        [
            (0, -1),
            (MOUSEEVENTF_LEFTDOWN.0, 0),
            (MOUSEEVENTF_LEFTUP.0, 0),
            (KEYEVENTF_KEYUP.0, -1)
        ]
    );
    Ok(())
}

#[test]
fn connecting_while_devices_open_queues_each_edge_once() -> Result<()> {
    let (go, wait) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let mut peer = Injector::new("", "vhf")?;
    peer.desktop = Some(Desktop::start(
        move || {
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            recording(tx).unwrap()
        },
        |_, _, _| {},
    )?);
    peer.apply(&CTRL)?;
    peer.apply(&CLICK)?;
    std::thread::sleep(Duration::from_millis(300));
    assert!(rx.try_recv().is_err());
    go.send(())?;
    assert_eq!(rx.recv_timeout(Duration::from_secs(3))?, (0, -1));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3))?,
        (MOUSEEVENTF_LEFTDOWN.0, 0)
    );
    peer.apply(&Event::Keyboard {
        key: 0xa2,
        down: false,
        flags: 0,
        modifiers: 0,
    })?;
    peer.apply(&Event::MouseButton {
        button: 1,
        down: false,
    })?;
    drop(peer);
    assert_eq!(
        rx.into_iter().collect::<Vec<_>>(),
        vec![(KEYEVENTF_KEYUP.0, -1), (MOUSEEVENTF_LEFTUP.0, 0)]
    );
    Ok(())
}

#[test]
fn blocked_worker_never_queues_refreshes_or_replays_stale_clicks() -> Result<()> {
    let (go, wait) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let mut peer = Injector::new("", "vhf")?;
    let worker = Desktop::start(move || recording(tx).unwrap(), |_, _, _| {})?;
    let (entered, busy) = mpsc::channel();
    worker.update(move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    busy.recv_timeout(Duration::from_secs(3))?;
    peer.desktop = Some(worker);
    let mut other = Injector::new("", "vhf")?;
    peer.apply(&CLICK)?;
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..3000 {
        peer.apply(&Event::Relative { x: 1, y: 0 })?;
        peer.refresh()?;
        other.apply(&Event::Haptics(false))?;
    }
    go.send(())?;
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3))?,
        (MOUSEEVENTF_MOVE.0, 3000)
    );
    drop(peer);
    assert!(rx.into_iter().next().is_none());
    Ok(())
}

#[test]
fn pointer_handoff_releases_the_old_drag_before_either_schedule_of_the_new_click() -> Result<()> {
    for old_first in [false, true] {
        let (tx, rx) = mpsc::channel();
        let make = |sender| -> Result<Injector> {
            let mut peer = Injector::new("", "vhf")?;
            peer.desktop = Some(Desktop::start(
                move || recording(sender).unwrap(),
                |_, _, _| {},
            )?);
            Ok(peer)
        };
        let mut old = make(tx.clone())?;
        let mut new = make(tx)?;
        let second = Duration::from_secs(1);
        old.apply(&CLICK)?;
        assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTDOWN.0, 0));
        let (go, wait) = mpsc::channel();
        let (entered, busy) = mpsc::channel();
        old.desktop.as_ref().unwrap().update(move |_| {
            entered.send(()).unwrap();
            wait.recv_timeout(second).unwrap();
        });
        busy.recv_timeout(second)?;
        // An old move already in the mailbox loses permission at handoff.
        old.apply(&Event::Relative { x: 13, y: 0 })?;
        old.release_for_handoff(false);
        let mut go = Some(go);
        if old_first {
            go.take().unwrap().send(())?;
            assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTUP.0, 0));
        }
        new.apply(&CLICK)?;
        new.apply(&Event::MouseButton {
            button: 1,
            down: false,
        })?;
        if let Some(go) = go {
            let (done, ran) = mpsc::channel();
            new.desktop
                .as_ref()
                .unwrap()
                .update(move |_| done.send(()).unwrap());
            assert!(ran.recv_timeout(Duration::from_millis(10)).is_err());
            go.send(())?;
            assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTUP.0, 0));
            ran.recv_timeout(second)?;
        }
        assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTDOWN.0, 0));
        drop(old);
        drop(new);
        assert_eq!(
            rx.into_iter().collect::<Vec<_>>(),
            [(MOUSEEVENTF_LEFTUP.0, 0)]
        );
    }
    Ok(())
}

#[test]
fn held_w_survives_a_300_ms_stall_but_stale_clicks_do_not() -> Result<()> {
    let (tx, rx) = mpsc::channel();
    let mut peer = Injector::new("", "vhf")?;
    peer.desktop = Some(Desktop::start(
        move || {
            let mut injector = recording(tx).unwrap();
            injector.input.policy.repeat_delay = None;
            injector
        },
        |_, _, _| {},
    )?);
    let key = |down| Event::Keyboard {
        key: 87,
        down,
        flags: 0,
        modifiers: 0,
    };
    let second = Duration::from_secs(1);
    peer.apply(&key(true))?;
    assert_eq!(rx.recv_timeout(second)?, (0, -1));
    peer.apply(&CLICK)?;
    assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTDOWN.0, 0));
    let (entered, busy) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    peer.desktop.as_ref().unwrap().update(move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(second).unwrap();
    });
    busy.recv_timeout(second)?;
    peer.apply(&Event::MouseButton {
        button: 1,
        down: false,
    })?;
    peer.apply(&Event::Text("abc".into()))?;
    peer.apply(&CLICK)?;
    peer.apply(&Event::Relative { x: 17, y: 0 })?;
    std::thread::sleep(Duration::from_millis(300));
    go.send(())?;
    assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTUP.0, 0));
    assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_MOVE.0, 17));
    peer.refresh()?;
    let warnings = peer.input.warnings.snapshot();
    let notice = warnings
        .iter()
        .find(|notice| notice.code == "input_injection")
        .unwrap();
    assert!(
        notice
            .message
            .contains("4 input events including 3 text characters")
    );
    assert!(!notice.message.contains("abc"));
    peer.apply(&key(false))?;
    assert_eq!(rx.recv_timeout(second)?, (KEYEVENTF_KEYUP.0, -1));
    drop(peer);
    assert!(rx.into_iter().next().is_none());
    Ok(())
}

#[test]
fn stalled_absolute_drag_releases_at_b_before_moving_to_c() -> Result<()> {
    let second = Duration::from_secs(2);
    let at = |x| Event::Absolute {
        x,
        y: 200,
        width: 1000,
        height: 1000,
    };
    let flags = (MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE).0;
    for (left, b, c) in [(0, 16384, 49151), (-1000, 40959, 57343)] {
        let (tx, rx) = mpsc::channel();
        let mut peer = Injector::new("", "vhf")?;
        peer.desktop = Some(Desktop::start(
            move || {
                let mut device = recording(tx).unwrap();
                device.lookup = None;
                let display = RECT {
                    left: 0,
                    top: 0,
                    right: 1001,
                    bottom: 1001,
                };
                device.rect = Some(display);
                device.virtual_screen = Some(RECT { left, ..display });
                device.input.policy.left_release_delay = second;
                device
            },
            |_, _, _| {},
        )?);
        peer.apply(&at(0))?;
        peer.apply(&CLICK)?;
        assert_eq!(rx.recv_timeout(second)?.0, flags);
        assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTDOWN.0, 0));
        let (entered, busy) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        peer.desktop.as_ref().unwrap().update(move |_| {
            entered.send(()).unwrap();
            wait.recv_timeout(second).unwrap();
        });
        busy.recv_timeout(second)?;
        peer.apply(&at(250))?;
        peer.apply(&Event::MouseButton {
            button: 1,
            down: false,
        })?;
        peer.apply(&at(750))?;
        std::thread::sleep(Duration::from_millis(300));
        go.send(())?;
        assert_eq!(rx.recv_timeout(second)?, (flags, b));
        assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTUP.0, 0));
        assert_eq!(rx.recv_timeout(second)?, (flags, c));
        drop(peer);
        assert!(rx.into_iter().next().is_none());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Disconnect,
    Pointer,
    Release,
    Revoke,
}

fn end_with_paste(end: End) -> Result<()> {
    let second = Duration::from_secs(2);
    let (tx, rx) = mpsc::channel();
    let mut peer = Injector::new("", "vhf")?;
    peer.desktop = Some(Desktop::start(
        move || recording(tx).unwrap(),
        |_, _, _| {},
    )?);
    peer.apply(&CTRL)?;
    peer.apply(&CLICK)?;
    assert_eq!(rx.recv_timeout(second)?, (0, -1));
    assert_eq!(rx.recv_timeout(second)?, (MOUSEEVENTF_LEFTDOWN.0, 0));
    let (entered, busy) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    peer.desktop.as_ref().unwrap().update(move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(second).unwrap();
    });
    busy.recv_timeout(second)?;
    peer.apply(&Event::Text("x".repeat(200)))?;
    peer.apply(&Event::MouseButton {
        button: 2,
        down: true,
    })?;
    if end == End::Disconnect {
        drop(peer);
        go.send(())?;
    } else {
        match end {
            End::Pointer => peer.release_for_handoff(false),
            End::Release => peer.release_all(),
            _ => peer.revoke_all(),
        }
        let (done, drained) = mpsc::channel();
        peer.desktop
            .as_ref()
            .unwrap()
            .update(move |_| done.send(()).unwrap());
        go.send(())?;
        drained.recv_timeout(second)?;
        drop(peer);
    }
    let reports = rx.into_iter().collect::<Vec<_>>();
    let up = (KEYEVENTF_KEYUP.0, -1);
    let end_drag = (MOUSEEVENTF_LEFTUP.0, 0);
    match end {
        End::Pointer => {
            assert_eq!(reports[0], end_drag);
            assert_eq!(reports.len(), 402);
            assert_eq!(reports[401], up);
        }
        End::Release => {
            // Every character down and up, the click, then all three let go.
            assert_eq!(reports.len(), 404);
            assert!(reports[..400].iter().all(|(_, x)| *x == -1));
            assert_eq!(reports[400], (MOUSEEVENTF_MIDDLEDOWN.0, 0));
            for release in [up, end_drag, (MOUSEEVENTF_MIDDLEUP.0, 0)] {
                assert!(reports[401..].contains(&release), "{reports:?}");
            }
        }
        _ => assert_eq!(reports, [up, end_drag]),
    }
    Ok(())
}

#[test]
fn disconnect_discards_paste_and_click_and_releases_held_controls() -> Result<()> {
    end_with_paste(End::Disconnect)
}

#[test]
fn revoke_all_discards_paste_and_click_before_role_change() -> Result<()> {
    end_with_paste(End::Revoke)
}

/// A second of network silence and the opening Couch Menu only let go: the PC
/// already has the whole text.
#[test]
fn release_all_types_the_whole_paste_before_it_lets_go() -> Result<()> {
    end_with_paste(End::Release)
}

#[test]
fn pointer_release_precedes_paste_but_preserves_all_text() -> Result<()> {
    end_with_paste(End::Pointer)
}
