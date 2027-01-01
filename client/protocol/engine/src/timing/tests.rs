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
                ..Default::default()
            },
            at as i64,
        );
    }
    rows.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 122_999_958,
            host_receive_us: 122_079_979,
            host_send_us: 122_079_979,
            ..Default::default()
        },
        123_000_000,
    );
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
    assert_eq!(data.clocks[0].age_us, 21);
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
        let zip = rows.archive(40, 1, 6).unwrap();
        assert!(zip.starts_with(b"PK"));
    }
}

#[test]
fn timing_report_discards_old_callbacks_and_keeps_real_screen_times() {
    let tap = Arc::new(Tap::default());
    let collector = Collector::start(tap.clone(), 0).unwrap();
    let token = tap.generation();
    tap.picture_for(token + 1, || panic!("old decoder"));
    let now = crate::session::now_us().max(1);
    tap.picture_for(token, || Sample {
        wire: 80,
        first_packet: now,
        handoff: now + 5,
        ..Default::default()
    });
    tap.picture(|| Sample {
        wire: 80,
        render: now + 8,
        ..Default::default()
    });
    tap.picture(|| Sample {
        wire: 81,
        render: now + 10,
        ..Default::default()
    });
    tap.exchange(now + 22, now + 1, now + 2, now + 33, 0);
    let rows = collector.stop().unwrap().finish(
        &[Origin {
            segment: 3,
            wire: 80,
            epoch: 0,
            path: 0,
            at_us: 0,
            base_us: 0,
        }],
        None,
        now as i64 + 40,
    );
    assert!(!tap.enabled());
    assert_eq!(rows.pictures.len(), 1);
    let row = rows.pictures[0];
    assert_eq!(row.render_us.unwrap() - row.first_packet_us.unwrap(), 8);
    assert_eq!(row.outcome, 1);
    assert_eq!(rows.clocks[0].rtt_us, 10);
    assert_eq!(rows.clocks[0].uncertainty_us, 5);
}

#[test]
fn timing_report_gap_retains_health_without_manufacturing_heat_or_frames() {
    let mut w = Window::new(1_000);
    w.summary(
        Second {
            thermal: Some(1),
            ..Default::default()
        },
        10_000,
    );
    w.summary(
        Second {
            underruns: Some(4),
            input_p95_us: Some(43),
            ..Default::default()
        },
        122_000_000,
    );
    let rows = w.finish(
        &[Origin {
            segment: 7,
            wire: 30,
            epoch: 0,
            path: 0,
            base_us: 0,
            at_us: 0,
        }],
        None,
        122_000_001,
    );
    assert_eq!(rows.seconds.len(), 1);
    assert_eq!(rows.seconds[0].segment, 7);
    assert_eq!(rows.seconds[0].thermal, None);
    assert_eq!(rows.seconds[0].input_p95_us, Some(43));
    assert!(rows.pictures.is_empty());
}

#[test]
fn timing_report_device_zip_contains_only_relative_numbers() {
    use std::io::{Cursor, Read};
    let create = |base: i64, wire: u32| {
        let mut w = Window::new(base);
        w.add(
            Sample {
                wire,
                first_packet: base as u64 + 1,
                handoff: base as u64 + 10,
                ..Default::default()
            },
            base + 10,
        );
        w.summary(
            Second {
                received: Some(1),
                ..Default::default()
            },
            base + 13,
        );
        w.finish(&[], None, base + 20).archive(20, 1, 6).unwrap()
    };
    let bytes = create(8800471222, 334453);
    assert_eq!(bytes, create(6771147222, 400022));
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    assert!(zip.comment().is_empty());
    assert_eq!(zip.len(), 3);
    for name in ["manifest.json", "device.csv", "seconds.csv"] {
        let mut file = zip.by_name(name).unwrap();
        assert!(file.comment().is_empty());
        assert!(file.extra_data().is_none_or(|v| v.is_empty()));
        let mut contents = String::new();
        file.read_to_string(&mut contents).unwrap();
        if name == "manifest.json" {
            let m: serde_json::Value = serde_json::from_str(&contents).unwrap();
            assert!(m.as_object().unwrap().values().all(|v| v.is_u64()));
            assert_eq!(m["device_rows"], 1);
            assert_eq!(m["host_rows"], 0);
        } else {
            let (_, body) = contents.split_once('\n').unwrap();
            assert!(
                body.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b',' | b'\n' | b'-'))
            );
        }
    }
}

#[test]
fn timing_report_clock_uses_best_exchange_only_within_its_segment() {
    let mut w = Window::new(0);
    for (at, rtt, offset) in [
        (1_000_000, 20, 90),
        (1_250_000, 3000, 110),
        (1_500_000, 50, 145),
    ] {
        let host = at - rtt / 2 - offset;
        assert!(!w.exchange(
            rubylight_protocol::control::ClockSyncReply {
                client_us: at - rtt,
                host_receive_us: host,
                host_send_us: host,
                ..Default::default()
            },
            at
        ));
    }
    assert!(w.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 2_999_900,
            host_receive_us: 80,
            host_send_us: 80,
            ..Default::default()
        },
        3_000_000
    ));
    let origin = Origin {
        segment: 0,
        wire: 0,
        at_us: 0,
        base_us: 0,
        epoch: 0,
        path: 0,
    };
    let data = w.finish(
        &[
            origin,
            Origin {
                segment: 1,
                at_us: 1_500_000,
                ..origin
            },
        ],
        None,
        3_000_000,
    );
    assert_eq!(data.clocks[1].offset_us, 90);
    assert_eq!(data.clocks[1].age_us, 250_010);
    assert_eq!(data.clocks[1].rtt_us, 20);
    assert_eq!(data.clocks[2].offset_us, 145);
    assert_eq!(data.clocks[2].rtt_us, 50);
    assert_eq!(data.clocks[3].rtt_us, 100);
}
