//! All adapters end at this numeric boundary.
use super::capture::*;
use super::*;
use rubylight_native_api::timing_report::*;
#[test]
fn timing_report_off_never_builds_and_overflow_is_not_a_drop() {
    let t = Tap::default();
    t.picture(|| panic!("off"));
    assert!(!t.allocated());
    t.arm(10);
    for _ in 0..5000 {
        t.picture(Default::default);
    }
    assert!(t.lost() > 0);
    t.disarm(10);
    t.picture(|| panic!("off after stream"));
}
#[test]
fn timing_report_rotates_reorders_and_rebases_a_wrapped_pair() {
    let mut rows = Window::new(1_000_000);
    for (wire, at) in [
        (0, 1),
        (u32::MAX, 123_000_000),
        (1, 123_000_040),
        (0, 123_000_020),
    ] {
        rows.add(
            Sample {
                wire,
                first_packet: at,
                handoff: at + 10,
                clock: Some((920_000, 41)),
                ..Default::default()
            },
            at as i64,
        );
    }
    let origin = Origin {
        segment: 0,
        wire: u32::MAX,
        epoch: 0,
        path: 0,
        base_us: 80_000,
        at_us: 0,
    };
    let data = rows.finish(&[origin], Some(((0, 0), (0, 2))), 123_000_050);
    assert_eq!(data.pictures.len(), 3);
    assert_eq!(data.pictures[2].picture, 2);
    assert_eq!(data.pictures[0].handoff_us, Some(122000010));
    assert_eq!(data.pictures[0].render_us, None);
    assert_eq!(data.clocks[0].uncertainty_us, 21);
    assert_eq!(data.clocks[0].offset_us, 0);
    let parts = Request {
        version: 1,
        stream: "stream".into(),
        attachment: 1,
        handle: 2,
        action: Action::Status,
    }
    .chunks(&data.pictures, &data.seconds, &data.clocks, data.lost)
    .unwrap();
    assert_eq!(parts.last().unwrap().finished, Some(0));
    assert!(
        parts
            .iter()
            .all(|c| serde_json::to_vec(c).unwrap().len() <= CHUNK_BYTES)
    );
}
#[test]
fn timing_report_uses_callback_only_on_confirmed_frames() {
    for (shown, dropped, status) in [(true, false, 1), (false, true, 2), (false, false, 4)] {
        let mut w = Window::new(0);
        w.add(
            Sample {
                wire: 9,
                first_packet: 1,
                render: if shown { 33 } else { 0 },
                drop_reason: if dropped { 1 } else { 0 },
                ..Default::default()
            },
            33,
        );
        let rows = w.finish(&[], None, 40);
        assert_eq!(rows.pictures[0].outcome, status);
        assert_eq!(rows.pictures[0].render_us.is_some(), shown);
        let zip = rows.archive(40, 1).unwrap();
        assert!(zip.starts_with(b"PK"));
    }
}
