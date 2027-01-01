//! Regressions for pickup, sharing and a closed command queue.
use super::*;

#[test]
fn timing_report_ready_expires_on_the_device_monotonic_clock() {
    let ui = Ui {
        shown: Some(Instant::now() - Duration::from_secs(2)),
        view: View {
            phase: Some(Phase::Ready),
            remaining: 1_000,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_ne!(ui.current().phase, Some(Phase::Ready));
}

#[test]
fn timing_report_discard_and_reshare_never_reuse_a_phone_uri() {
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("timing-review-{}", std::process::id()));
    let first = publish(dir.clone(), b"one").unwrap();
    std::fs::remove_file(&first).unwrap();
    let next = publish(dir.clone(), b"two").unwrap();
    std::fs::remove_file(&next).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    assert_ne!(first, next);
}

#[test]
fn timing_report_no_live_start_button_with_a_closed_worker() {
    let (tx, rx) = mpsc::sync_channel(1);
    drop(rx);
    let channel = Channel {
        tx,
        ui: Default::default(),
        events: Default::default(),
    };
    channel.ui.lock().unwrap().view.phase = Some(Phase::Idle);
    channel.send(Command::Press(Press::Start));
    assert_ne!(
        channel.ui.lock().unwrap().current().phase,
        Some(Phase::Idle)
    );
}

#[test]
fn timing_report_backoff_grows_to_fifteen_seconds() {
    let mut seconds = 1;
    assert_eq!(
        [1, 2, 4, 8, 15, 15, 15],
        std::array::from_fn(|_| backoff(&mut seconds).as_secs())
    );
}

#[test]
fn timing_report_cancel_suppresses_a_saved_event() {
    let (tx, _rx) = mpsc::sync_channel(2);
    let channel = Channel {
        tx,
        ui: Default::default(),
        events: Default::default(),
    };
    channel.ui.lock().unwrap().saved = Some("stream-timing.zip".into());
    channel.events.store(3, Ordering::Release);
    channel.send(Command::Press(Press::Discard));
    assert!(channel.ui.lock().unwrap().saved.is_none());
    assert_eq!(channel.events.load(Ordering::Acquire), 0);
}
