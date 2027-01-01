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
