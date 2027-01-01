//! Keep Windows updates, successful captures, encoder outputs and complete sends distinct.

use super::*;

#[test]
fn separate_counts_use_actual_elapsed_time_and_never_repeat_a_minute() {
    let now = Instant::now();
    let mut rates = Rates::new(now);
    rates.captured = 6_000;
    rates.encoded = 5_000;
    rates.sent = 4_000;
    assert!(!rates.due(now + Duration::from_secs(59)));
    let late = now + Duration::from_secs(80);
    assert!(rates.due(late));
    let report = rates.take(late, Some(7_200));
    assert_eq!(report.windows, Some(90.0));
    assert_eq!(report.captured, 75.0);
    assert_eq!(report.encoded, 62.5);
    assert_eq!(report.sent, 50.0);
    assert!(!rates.due(late));
    rates.sent = 3_600;
    let next = rates.take(late + Duration::from_secs(60), Some(14_400));
    assert_eq!(next.windows, Some(120.0));
    assert_eq!(next.captured, 0.0);
    assert_eq!(next.sent, 60.0);
}

#[test]
fn missing_or_replaced_windows_counter_is_unknown() {
    let mut now = Instant::now();
    let mut rates = Rates::new(now);
    for counter in [None, Some(10_000), Some(100)] {
        now += Duration::from_secs(60);
        assert!(rates.take(now, counter).windows.is_none());
    }
}
