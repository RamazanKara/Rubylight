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
    let collector = Collector::start(tap.clone(), 0, None).unwrap();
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
            Origin {
                segment: 2,
                at_us: 3_000_000,
                base_us: 2_999_870,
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
    assert_eq!(data.clocks[3].segment, 2);
    assert_eq!(data.clocks[3].rtt_us, 100);
}

#[test]
fn timing_report_segments_hold_across_roam_clock_reset_and_rotated_window() {
    // 1. Rotated 2-minute window: expired segment-0 frames/clocks must not enter segment 1.
    let mut rotated = Window::new(0);
    rotated.add(
        Sample {
            wire: 499,
            first_packet: 179_800_000,
            handoff: 179_805_000,
            ..Default::default()
        },
        179_805_000,
    );
    rotated.add(
        Sample {
            wire: 500,
            first_packet: 179_910_000,
            handoff: 179_915_000,
            ..Default::default()
        },
        179_915_000,
    );
    rotated.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 179_799_900,
            host_receive_us: 179_799_950,
            host_send_us: 179_799_950,
            ..Default::default()
        },
        179_800_000,
    );
    rotated.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 180_049_900,
            host_receive_us: 180_049_950,
            host_send_us: 180_049_950,
            ..Default::default()
        },
        180_050_000,
    );
    let data = rotated.finish(
        &[Origin {
            segment: 1,
            wire: 500,
            epoch: 0,
            path: 1,
            base_us: 9_000,
            at_us: 179_900_000,
        }],
        None,
        180_060_000,
    );
    assert_eq!(data.pictures.len(), 1);
    assert_eq!((data.pictures[0].segment, data.pictures[0].picture), (1, 0));
    assert_eq!(data.clocks.len(), 1);
    assert_eq!(data.clocks[0].segment, 1);

    // 2. Roam boundary skew: early segment-1 frame and late segment-0 hitch frame.
    let mut roam = Window::new(0);
    roam.add(
        Sample {
            wire: 500,
            first_packet: 4_920_000,
            handoff: 4_925_000,
            ..Default::default()
        },
        4_925_000,
    );
    roam.add(
        Sample {
            wire: 499,
            first_packet: 5_080_000,
            handoff: 5_085_000,
            ..Default::default()
        },
        5_085_000,
    );
    let data = roam.finish(
        &[
            Origin {
                segment: 0,
                wire: 100,
                epoch: 0,
                path: 0,
                base_us: 0,
                at_us: 0,
            },
            Origin {
                segment: 1,
                wire: 500,
                epoch: 0,
                path: 1,
                base_us: 0,
                at_us: 5_000_000,
            },
        ],
        Some(((0, 0), (1, 10))),
        5_100_000,
    );
    assert_eq!(data.pictures.len(), 2);
    assert_eq!(
        (data.pictures[0].segment, data.pictures[0].picture),
        (0, 399)
    );
    assert_eq!((data.pictures[1].segment, data.pictures[1].picture), (1, 0));

    // 3. Clock jump > 1 s inside old segment must not be emitted with old base_us.
    let mut jumped = Window::new(0);
    jumped.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 999_900,
            host_receive_us: 999_850,
            host_send_us: 999_850,
            ..Default::default()
        },
        1_000_000,
    );
    jumped.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 1_999_900,
            host_receive_us: 100,
            host_send_us: 100,
            ..Default::default()
        },
        2_000_000,
    );
    jumped.exchange(
        rubylight_protocol::control::ClockSyncReply {
            client_us: 2_599_900,
            host_receive_us: 600_100,
            host_send_us: 600_100,
            ..Default::default()
        },
        2_600_000,
    );
    let data = jumped.finish(
        &[
            Origin {
                segment: 0,
                wire: 1,
                epoch: 0,
                path: 0,
                base_us: 0,
                at_us: 0,
            },
            Origin {
                segment: 1,
                wire: 50,
                epoch: 0,
                path: 0,
                base_us: 2_000_000,
                at_us: 2_500_000,
            },
        ],
        None,
        2_700_000,
    );
    assert_eq!(data.clocks.len(), 2);
    assert_eq!(data.clocks[0].segment, 0);
    assert_eq!(data.clocks[1].segment, 1);

    // 4. Standalone out-of-order first frame must not wrap > i32::MAX and drop.
    let mut ooo = Window::new(0);
    ooo.add(
        Sample {
            wire: 11,
            first_packet: 10_000,
            handoff: 12_000,
            ..Default::default()
        },
        12_000,
    );
    ooo.add(
        Sample {
            wire: 10,
            first_packet: 9_000,
            handoff: 13_000,
            ..Default::default()
        },
        13_000,
    );
    let data = ooo.finish(&[], None, 20_000);
    assert_eq!(data.pictures.len(), 2);
    assert_eq!(data.pictures[0].picture, 0);
    assert_eq!(data.pictures[1].picture, 1);

    // 5. Collector invokes on_reset immediately on a >1 s jump to wake a long wait.
    let tap = Arc::new(Tap::default());
    let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = woke.clone();
    let collector = Collector::start(
        tap.clone(),
        0,
        Some(Arc::new(move || {
            flag.store(true, Ordering::Release);
        })),
    )
    .unwrap();
    let now = crate::session::now_us().max(5_000_000);
    tap.exchange(now - 100, now - 50, now - 50, now, 0);
    tap.exchange(now + 100_000, 100, 100, now + 100_100, 0);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !woke.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(woke.load(Ordering::Acquire));
    assert!(tap.take_reset());
    let _ = collector.stop();
}

#[test]
fn timing_report_interrupted_upload_retries_three_times_then_saves_device_only() {
    use std::io::{Cursor, Read};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    struct MockState {
        status: Mutex<Status>,
        offline: AtomicBool,
        appends: AtomicUsize,
        waits: AtomicUsize,
    }
    #[derive(Clone)]
    struct MockPeer {
        state: Arc<MockState>,
        cancelled: Arc<AtomicBool>,
    }
    impl Peer for MockPeer {
        fn detached(&self) -> Self {
            Self {
                state: self.state.clone(),
                cancelled: Arc::new(AtomicBool::new(false)),
            }
        }
        fn canceller(&self) -> Cancel {
            let flag = self.cancelled.clone();
            Cancel(Box::new(move || flag.store(true, Ordering::Release)))
        }
        fn timing_report(&self, req: &Request) -> Result<TimingReply, crate::http::Error> {
            let err = || {
                crate::http::Error::Io(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "offline",
                ))
            };
            match &req.action {
                Action::Append(_) => {
                    self.state.appends.fetch_add(1, Ordering::AcqRel);
                    Err(err())
                }
                Action::Wait { revision } => {
                    let deadline = Instant::now() + Duration::from_millis(80);
                    while Instant::now() < deadline {
                        if self.cancelled.load(Ordering::Acquire) {
                            return Err(err());
                        }
                        if !self.state.offline.load(Ordering::Acquire) {
                            let s = self.state.status.lock().unwrap().clone();
                            if s.revision != *revision {
                                self.state.waits.fetch_add(1, Ordering::AcqRel);
                                return Ok(TimingReply::State(s));
                            }
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    if self.state.offline.load(Ordering::Acquire) {
                        Err(err())
                    } else {
                        self.state.waits.fetch_add(1, Ordering::AcqRel);
                        Ok(TimingReply::State(self.state.status.lock().unwrap().clone()))
                    }
                }
                Action::Stop => {
                    let mut s = self.state.status.lock().unwrap();
                    s.phase = Phase::Waiting;
                    s.revision += 1;
                    s.first = Some((0, 0));
                    s.last = Some((0, 2));
                    Ok(TimingReply::State(s.clone()))
                }
                Action::Discard => {
                    let mut s = self.state.status.lock().unwrap();
                    s.phase = Phase::Idle;
                    s.handle = 0;
                    s.revision += 1;
                    Ok(TimingReply::State(s.clone()))
                }
                _ => {
                    if self.state.offline.load(Ordering::Acquire) {
                        Err(err())
                    } else {
                        Ok(TimingReply::State(self.state.status.lock().unwrap().clone()))
                    }
                }
            }
        }
    }

    let state = Arc::new(MockState {
        status: Mutex::new(Status {
            stream: "s1".into(),
            attachment: 1,
            revision: 1,
            handle: 9,
            phase: Phase::Recording,
            consent: Some(true),
            elapsed_ms: 0,
            remaining_ms: 1_800_000,
            stop: 1,
            partial: 0,
            host_only: true,
            origins: vec![Origin {
                segment: 0,
                wire: 20,
                epoch: 0,
                path: 0,
                base_us: 0,
                at_us: 0,
            }],
            first: None,
            last: None,
            next: 0,
            bytes: 0,
        }),
        offline: AtomicBool::new(false),
        appends: AtomicUsize::new(0),
        waits: AtomicUsize::new(0),
    });
    let peer = MockPeer {
        state: state.clone(),
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    let tap = Arc::new(Tap::default());
    let report = Report::with_tap(tap.clone());
    report.start(move |tap, shared, events, rx| run(peer, shared, events, rx, tap));

    let deadline = Instant::now() + Duration::from_secs(2);
    while !tap.enabled() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(tap.enabled());

    let now = crate::session::now_us().max(10_000);
    for i in 0..3u32 {
        tap.picture(|| Sample {
            wire: 20 + i,
            first_packet: now + u64::from(i) * 4_000,
            handoff: now + u64::from(i) * 4_000 + 500,
            ..Default::default()
        });
    }
    // PC goes offline right as upload starts after Stop.
    report.press(Press::Stop);
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.appends.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    state.offline.store(true, Ordering::Release);

    // Must actually make all 3 Append tries even while the PC is unreachable.
    let deadline = Instant::now() + Duration::from_secs(2);
    while (state.appends.load(Ordering::Acquire) < 3 || !report.view().failed)
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(state.appends.load(Ordering::Acquire), 3);
    assert!(report.view().failed);
    assert!(Ui::can_save(report.view()));

    // Save "Device only" while the PC is still offline: must not hang and must emit Event::Saved.
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("timing-stalled-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    report.save(dir.clone());
    let mut saved_path = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(Event::Saved(path)) = report.event() {
            saved_path = Some(path);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let path = saved_path.expect("Event::Saved must arrive while PC is offline");
    let bytes = std::fs::read(&path).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut manifest = String::new();
    zip.by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    let m: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(m["partial"], 7);
    assert_eq!(m["device_rows"], 3);

    // PC comes back and answers Wait with Phase::Waiting: view.failed / can_save must STAY true
    // so Android's share sheet URI is not revoked until Discard.
    state.offline.store(false, Ordering::Release);
    let before = state.waits.load(Ordering::Acquire);
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.waits.load(Ordering::Acquire) == before && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let after = report.view();
    assert_eq!(after.phase, Some(Phase::Waiting));
    assert!(after.failed, "Waiting refresh must keep failed=true while stalled");
    assert!(Ui::can_save(after));

    // Discard clears the state cleanly.
    report.press(Press::Discard);
    let deadline = Instant::now() + Duration::from_secs(2);
    while report.view().phase != Some(Phase::Idle) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(report.view().phase, Some(Phase::Idle));
    drop(report);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timing_report_tap_notifies_generation_immediately_on_arm_and_disarm() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let copy = seen.clone();
    let tap = Tap::default();
    tap.set_on_change(Arc::new(move |token| copy.lock().unwrap().push(token)));
    tap.arm(77);
    assert_eq!(*seen.lock().unwrap(), vec![77]);
    tap.disarm(77);
    assert_eq!(*seen.lock().unwrap(), vec![77, 0]);
}

#[test]
fn timing_report_pre_start_frame_stays_in_first_segment() {
    let base = 10_000_000;
    let mut paired = Window::new(base);
    paired.add(
        Sample {
            wire: 42,
            first_packet: (base - 5_000) as u64,
            handoff: (base + 2_000) as u64,
            render: (base + 5_000) as u64,
            ..Default::default()
        },
        base + 5_000,
    );
    let origin = Origin {
        segment: 0,
        wire: 42,
        epoch: 0,
        path: 0,
        base_us: 0,
        at_us: 0,
    };
    let data = paired.finish(&[origin], Some(((0, 0), (0, 5))), base + 10_000);
    assert_eq!(data.pictures.len(), 1);
    assert_eq!(data.pictures[0].picture, 0);
    assert_eq!(data.pictures[0].first_packet_us, Some(-5_000));

    let mut local = Window::new(base);
    local.add(
        Sample {
            wire: 42,
            first_packet: (base - 5_000) as u64,
            handoff: (base + 2_000) as u64,
            ..Default::default()
        },
        base + 5_000,
    );
    let data = local.finish(&[], None, base + 10_000);
    assert_eq!(data.pictures.len(), 1);
    assert_eq!(data.pictures[0].first_packet_us, Some(-5_000));
}

#[test]
fn timing_report_local_lifecycle_covers_end_background_second_start_and_empty_stop() {
    use std::io::{Cursor, Read};
    let wait_for = |r: &Report, target: Phase| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let v = r.view();
            if v.phase == Some(target) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {target:?}, got {:?}", r.view());
    };
    let wait_saved = |r: &Report| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(Event::Saved(path)) = r.event() {
                return path;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for Event::Saved");
    };
    let read_manifest = |path: &std::path::Path| -> serde_json::Value {
        let bytes = std::fs::read(path).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        zip.by_name("manifest.json")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        serde_json::from_str(&text).unwrap()
    };

    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("timing-local-life-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let tap = Arc::new(Tap::default());
    let report = Report::with_tap(tap.clone());
    report.local();

    let idle = wait_for(&report, Phase::Idle);
    assert!(idle.local && idle.can_start && !idle.gone);

    // 1. Stop without rows -> valid 0-row device-only archive.
    report.press(Press::Start);
    wait_for(&report, Phase::Recording);
    assert!(tap.enabled());
    assert!(matches!(report.event(), Some(Event::Recording)));
    report.press(Press::Stop);
    let ready = wait_for(&report, Phase::Ready);
    assert!(!tap.enabled());
    assert!(ready.bytes > 0);
    // Backgrounding while Ready must not discard or reset the ready report.
    report.stop_for_background();
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(report.view().phase, Some(Phase::Ready));
    report.save(dir.clone());
    let empty_zip = wait_saved(&report);
    let m0 = read_manifest(&empty_zip);
    assert_eq!(m0["device_rows"], 0);
    assert_eq!(m0["host_rows"], 0);
    assert_eq!(m0["partial"], 6);

    // 2. Second start after Discard + backgrounding freezes Recording cleanly.
    report.press(Press::Discard);
    let idle2 = wait_for(&report, Phase::Idle);
    assert!(!idle2.gone);
    report.press(Press::Start);
    wait_for(&report, Phase::Recording);
    assert!(tap.enabled());
    let now = crate::session::now_us().max(10_000);
    for i in 0..5u32 {
        tap.picture(|| Sample {
            wire: 100 + i,
            first_packet: now + u64::from(i) * 4_000,
            handoff: now + u64::from(i) * 4_000 + 500,
            render: now + u64::from(i) * 4_000 + 900,
            ..Default::default()
        });
    }
    report.stop_for_background();
    let ready2 = wait_for(&report, Phase::Ready);
    assert!(!tap.enabled());
    assert!(ready2.bytes > 0);
    report.save(dir.clone());
    let second_zip = wait_saved(&report);
    let m1 = read_manifest(&second_zip);
    assert_eq!(m1["device_rows"], 5);
    assert_eq!(m1["partial"], 6);

    // 3. Stream end (drop) while Recording disarms tap cleanly.
    report.press(Press::Discard);
    wait_for(&report, Phase::Idle);
    report.press(Press::Start);
    wait_for(&report, Phase::Recording);
    assert!(tap.enabled());
    drop(report);
    let deadline = Instant::now() + Duration::from_secs(3);
    while tap.enabled() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!tap.enabled());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timing_report_stalled_upload_exports_local_copy_and_allows_retry() {
    use std::io::{Cursor, Read};
    let tap = Arc::new(Tap::default());
    let mut transfer = transfer::Transfer::default();
    let mut status = Status {
        stream: "stream-a".into(),
        attachment: 1,
        revision: 1,
        handle: 7,
        phase: Phase::Recording,
        consent: Some(true),
        elapsed_ms: 0,
        remaining_ms: 1_800_000,
        stop: 1,
        partial: 0,
        host_only: true,
        origins: vec![Origin {
            segment: 0,
            wire: 10,
            epoch: 0,
            path: 0,
            base_us: 0,
            at_us: 0,
        }],
        first: None,
        last: None,
        next: 0,
        bytes: 0,
    };
    transfer.observe(&status, &tap, None);
    assert!(tap.enabled());
    let now = crate::session::now_us().max(10_000);
    for i in 0..3u32 {
        tap.picture(|| Sample {
            wire: 10 + i,
            first_packet: now + u64::from(i) * 4_000,
            handoff: now + u64::from(i) * 4_000 + 500,
            ..Default::default()
        });
    }
    status.phase = Phase::Waiting;
    status.first = Some((0, 0));
    status.last = Some((0, 2));
    transfer.observe(&status, &tap, None);
    assert!(!tap.enabled());
    assert!(transfer.pending(&status).is_some());
    for _ in 0..3 {
        transfer.acknowledged(false);
    }
    assert!(transfer.stalled());
    assert!(transfer.pending(&status).is_none());
    assert!(Ui::can_save(View {
        phase: Some(Phase::Waiting),
        failed: true,
        ..Default::default()
    }));
    let bytes = transfer.local_copy(&status).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut manifest = String::new();
    zip.by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    let m: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(m["partial"], 7);
    assert_eq!(m["device_rows"], 3);
    assert_eq!(m["host_rows"], 0);
    transfer.acknowledged(true);
    assert!(!transfer.stalled());
    assert!(transfer.pending(&status).is_some());
}

#[test]
#[ignore]
fn timing_report_measure_240fps_cost_and_memory() {
    use std::hint::black_box;
    use std::mem::size_of;

    // 1. Hot-path cost while off (10M calls).
    let off = Tap::default();
    let t0 = Instant::now();
    for i in 0..10_000_000u32 {
        off.picture(|| Sample {
            wire: black_box(i),
            ..Default::default()
        });
    }
    let off_ns = t0.elapsed().as_nanos() as f64 / 10_000_000.0;
    assert!(!off.allocated());

    // 2. Hot-path producer cost while active (28,800 rows = 2 minutes at 240 fps,
    // drained between bursts so the measurement isolates producer push cost).
    const FPS: u64 = 240;
    const TWO_MIN: usize = (FPS * 120) as usize;
    let push_tap = Tap::default();
    push_tap.arm(1);
    let base = crate::session::now_us().max(1_000_000);
    let mut total_push = Duration::ZERO;
    for chunk in 0..(TWO_MIN / 1024 + 1) {
        let count = (TWO_MIN - chunk * 1024).min(1024);
        if count == 0 {
            break;
        }
        let start = Instant::now();
        for j in 0..count {
            let idx = (chunk * 1024 + j) as u64;
            let at = base + idx * 4_167;
            push_tap.picture(|| Sample {
                wire: idx as u32,
                first_packet: at,
                assembled: at + 300,
                input: at + 400,
                output: at + 1_200,
                target: at + 2_000,
                release: at + 2_100,
                handoff: at + 2_300,
                render: at + 3_500,
                queue: Some(1),
                ..Default::default()
            });
        }
        total_push += start.elapsed();
        push_tap.arm(1);
    }
    let on_ns = total_push.as_nanos() as f64 / TWO_MIN as f64;
    assert_eq!(push_tap.lost(), 0);
    push_tap.disarm(1);

    // 2b. Live background Collector draining 2,400 frames (10 s at 240 fps, paced at 10x real-time).
    let tap = Arc::new(Tap::default());
    let collector = Collector::start(tap.clone(), 0, None).unwrap();
    for batch in 0..10usize {
        for j in 0..240usize {
            let idx = (batch * 240 + j) as u64;
            let at = base + idx * 4_167;
            tap.picture(|| Sample {
                wire: idx as u32,
                first_packet: at,
                handoff: at + 2_300,
                render: at + 3_500,
                ..Default::default()
            });
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    let window = collector.stop().unwrap();
    assert_eq!(window.lost, 0);
    assert_eq!(window.rows.len(), 2_400);

    // 3. Sustained 3 minutes at 240 fps in Window: proves 2-minute rotation & bounded memory.
    let mut w = Window::new(base as i64);
    let three_min = (FPS * 180) as usize;
    let t_win = Instant::now();
    for i in 0..three_min {
        let at = base + (i as u64) * 4_167;
        w.add(
            Sample {
                wire: i as u32,
                first_packet: at,
                assembled: at + 300,
                input: at + 400,
                output: at + 1_200,
                target: at + 2_000,
                release: at + 2_100,
                handoff: at + 2_300,
                render: at + 3_500,
                queue: Some(1),
                ..Default::default()
            },
            at as i64,
        );
        if i % 240 == 0 {
            w.summary(
                Second {
                    rate_mhz: Some(240_000),
                    received: Some(240),
                    decoded: Some(240),
                    shown: Some(240),
                    ..Default::default()
                },
                at as i64,
            );
        }
        if i % 60 == 0 {
            w.exchange(
                rubylight_protocol::control::ClockSyncReply {
                    client_us: at.saturating_sub(200),
                    host_receive_us: at.saturating_sub(100),
                    host_send_us: at.saturating_sub(100),
                    ..Default::default()
                },
                at,
            );
        }
    }
    let window_ns = t_win.elapsed().as_nanos() as f64 / three_min as f64;
    let rows_len = w.rows.len();
    let rows_cap = w.rows.capacity();
    let secs_len = w.seconds.len();
    let secs_cap = w.seconds.capacity();
    let clks_len = w.clocks.len();
    let clks_cap = w.clocks.capacity();
    let tap_queue_bytes = 2048 * size_of::<(u64, Sample)>()
        + 8 * size_of::<(u64, Second)>()
        + 32 * size_of::<(u64, rubylight_protocol::control::ClockSyncReply, u64)>();
    let window_bytes = rows_cap * size_of::<(i64, Sample)>()
        + secs_cap * size_of::<Second>()
        + clks_cap * size_of::<(i64, rubylight_protocol::control::ClockSyncReply)>();
    assert!(rows_len <= TWO_MIN + 1);
    assert!(secs_len <= MAX_SECONDS);
    assert!(clks_len <= MAX_CLOCKS);
    assert_eq!(w.lost, 0);

    let last_at = (base + (three_min as u64 - 1) * 4_167) as i64;
    let t_fin = Instant::now();
    let data = w.finish(&[], None, last_at);
    let zip = data.archive(180_000_000, 1, 6).unwrap();
    let finish_ms = t_fin.elapsed().as_secs_f64() * 1000.0;
    assert!(zip.len() <= ZIP_BYTES);
    println!(
        "MEASURE 240fps: off={off_ns:.2} ns/call, on_push={on_ns:.2} ns/row, worker_add={window_ns:.2} ns/row, \
         sample_bytes={}, window_rows={rows_len} (cap={rows_cap}), secs={secs_len}, clocks={clks_len}, \
         tap_queues={} KiB, window_mem={:.2} MiB, total_mem={:.2} MiB, zip={:.2} MiB, finish_zip={finish_ms:.2} ms",
        size_of::<Sample>(),
        tap_queue_bytes / 1024,
        window_bytes as f64 / 1_048_576.0,
        (tap_queue_bytes + window_bytes) as f64 / 1_048_576.0,
        zip.len() as f64 / 1_048_576.0,
    );
}
