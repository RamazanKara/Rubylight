//! Host recorder contracts.
use super::{archive::*, capture::*};
use butterpollo_session::session::timing_report::Sample;
use rubylight_native_api::timing_report::*;
use std::time::{Duration, Instant};

fn sample(start: Instant, at: i64, wire: u32) -> Sample {
    Sample {
        wire,
        epoch: 1,
        path: 0,
        clock: start,
        at: start + Duration::from_micros(at as u64),
        first: None,
        stamps: None,
        rtp: None,
        bytes: 1024,
        kind: 2,
        abandoned: false,
        shards: None,
    }
}

#[test]
fn timing_report_rolling_boundary_wrap_epoch_and_stop() {
    let start = Instant::now();
    let mut w = Window::new(start);
    for (i, t) in [0, 1, WINDOW_US, WINDOW_US + 1].into_iter().enumerate() {
        w.add(sample(start, t, u32::MAX.wrapping_add(i as u32)), false);
    }
    assert_eq!(w.rows.len(), 3);
    assert_eq!(w.rows.front().unwrap().1.picture, 1);
    let mut next = sample(start, WINDOW_US + 2, 1);
    next.epoch += 1;
    w.add(next, false);
    assert_eq!(w.rows.back().unwrap().1.segment, 1);
    assert_eq!(w.rows.back().unwrap().1.picture, 0);
    w.reset = Some(start + Duration::from_micros(WINDOW_US as u64 + 4));
    for n in 3..=4 {
        let mut row = sample(start, WINDOW_US + n, n as u32);
        row.epoch = next.epoch;
        w.add(row, false);
        assert_eq!(w.rows.back().unwrap().1.segment, if n == 3 { 1 } else { 2 });
    }
    w.expire(DEADLINE_US);
    assert!(w.rows.is_empty());
}

#[test]
fn timing_report_bytes_per_minute_and_privacy() {
    for fps in [60, 240] {
        let mut w = Window::new(Instant::now());
        let mut upload = Upload::default();
        for picture in 0..60 * fps {
            let at = picture * 1_000_000 / fps;
            let h = Host {
                picture,
                outcome: 1,
                game_us: Some(at),
                source: Some(2),
                present_us: Some(at + 100),
                acquired_us: Some(at + 150),
                published_us: Some(at + 200),
                claimed_us: Some(at + 300),
                submitted_us: Some(at + 400),
                first_unit_us: Some(at + 500),
                encoded_us: Some(at + 800),
                packetized_us: Some(at + 550),
                prepared_us: Some(at + 600),
                first_sent_us: Some(at + 600),
                last_sent_us: Some(at + 1000),
                bytes: Some(32000),
                kind: Some(2),
                early_blocks: Some(1),
                data: Some(24),
                parity: Some(5),
                ..Default::default()
            };
            w.rows.push_back((at, h));
            upload.pictures.push(Device {
                picture,
                outcome: 1,
                first_packet_us: Some(at + 1500),
                assembled_us: Some(at + 2000),
                decoder_in_us: Some(at + 2020),
                decoder_out_us: Some(at + 3000),
                target_us: Some(at + 4000),
                release_us: Some(at + 3900),
                handoff_us: Some(at + 4000),
                render_us: Some(at + 4050),
                queue: Some(1),
                repaired: Some(0),
                missing: Some(0),
                evidence: Some(1),
                ..Default::default()
            });
        }
        for i in 0..60 {
            let row = Second {
                at_us: i * 1_000_000,
                width: Some(1920),
                height: Some(1080),
                rate_mhz: Some(fps * 1000),
                sent: Some(fps),
                ..Default::default()
            };
            w.seconds.push_back(row);
            upload.seconds.push(Second { side: 1, ..row });
            for j in 0..4 {
                upload.clocks.push(Clock {
                    at_us: row.at_us + j * 250000,
                    rtt_us: 1000,
                    uncertainty_us: 500,
                    ..Default::default()
                });
            }
        }
        let bytes = build(&w, Some(&upload), Meta::default()).unwrap();
        println!("fps={fps} bytes/minute={}", bytes.len());
        assert!(bytes.len() < ZIP_BYTES);
        assert_eq!(bytes, build(&w, Some(&upload), Meta::default()).unwrap());
        if let Some(dir) = std::env::var_os("TIMING_FIXTURE_DIR") {
            std::fs::write(std::path::Path::new(&dir).join(format!("{fps}.zip")), bytes).unwrap();
        }
    }
}

use super::{Reply, call};
use crate::state::test_support::Fixture;
use butterpollo_session::session::Role;

fn ask(stream: &str, handle: u64, action: Action) -> Request {
    Request {
        version: MAJOR,
        stream: stream.to_owned(),
        attachment: 0,
        handle,
        action,
    }
}

#[test]
fn timing_report_owner_guest_stale_revocation() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let s = f.session(client.clone(), Role::Stream);
    let guest = f.guest_stream(client.clone());
    let run = |id: &str, handle, action| call(&f.host, Some(&client), ask(id, handle, action));
    assert!(run(&guest.launch.id, 0, Action::Start).is_err());
    guest.stop();
    let id = &s.launch.id;
    let Reply::State(start) = run(id, 0, Action::Start).unwrap() else {
        panic!()
    };
    assert_eq!(start.consent, Some(true));
    for action in [
        Action::Stop,
        Action::Append(Chunk::default()),
        Action::Fetch { offset: 0 },
        Action::Discard,
    ] {
        assert!(run("another", start.handle, action.clone()).is_err());
        assert!(run(id, start.handle + 1, action).is_err());
    }
    f.host.paired.write().unwrap().clients[0].perm = 0;
    assert!(run(id, start.handle, Action::Stop).is_err());
    f.host.paired.write().unwrap().clients.clear();
    assert!(run(id, start.handle, Action::Discard).is_err());
}

#[test]
fn timing_report_pc_consent_stop_and_discard() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let s = f.session(client.clone(), Role::Stream);
    let id = &s.launch.id;
    let Reply::State(start) = call(&f.host, None, ask(id, 0, Action::Start)).unwrap() else {
        panic!()
    };
    assert_eq!(start.consent, None);
    let run = |action| call(&f.host, Some(&client), ask(id, start.handle, action));
    run(Action::Consent { include: false }).unwrap();
    run(Action::Stop).unwrap();
    run(Action::Stop).unwrap();
    assert!(!s.stopping());
    run(Action::Discard).unwrap();
    assert!(run(Action::Fetch { offset: 0 }).is_err());
}

fn state(reply: Reply) -> Status {
    let Reply::State(s) = reply else { panic!() };
    s
}
fn wait_for(phase: Phase, mut read: impl FnMut() -> Status) -> Status {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let s = read();
        if s.phase == phase {
            return s;
        }
        assert!(Instant::now() < end, "{:?}", s.phase);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn timing_report_disconnect_resumes_bounded_transfer_then_expires() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let s = f.session(client.clone(), Role::Stream);
    let id = &s.launch.id;
    let start = state(call(&f.host, Some(&client), ask(id, 0, Action::Start)).unwrap());
    let run = |action| call(&f.host, Some(&client), ask(id, start.handle, action));
    let status = || state(run(Action::Status).unwrap());
    let at = Instant::now();
    for wire in 100..103 {
        s.timing_report.record(|| sample(at, 0, wire));
    }
    s.stop();
    let waiting = wait_for(Phase::Waiting, status);
    assert_eq!(waiting.stop, 3);
    assert_eq!(waiting.first, Some((0, 0)));
    assert_eq!(waiting.last, Some((0, 2)));
    assert!(run(Action::HostOnly).is_err());
    let picture = Device {
        outcome: 1,
        ..Default::default()
    };
    let send = |index, pictures, finished| {
        run(Action::Append(Chunk {
            index,
            pictures,
            finished,
            ..Default::default()
        }))
    };
    assert!(send(1, vec![picture], None).is_err());
    assert!(send(0, vec![picture; 65], None).is_err());
    assert!(
        send(
            0,
            vec![
                picture,
                Device {
                    reason: Some(999),
                    ..picture
                }
            ],
            None
        )
        .is_err()
    );
    assert_eq!(state(send(0, vec![picture], None).unwrap()).next, 1);
    assert_eq!(state(send(0, vec![picture], None).unwrap()).next, 1);
    assert!(send(1, vec![picture], Some(0)).is_err());
    send(
        1,
        vec![Device {
            picture: 1,
            ..picture
        }],
        Some(0),
    )
    .unwrap();
    let ready = wait_for(Phase::Ready, status);
    let fetch = || {
        let Reply::Bytes(bytes) = run(Action::Fetch { offset: 0 }).unwrap() else {
            panic!()
        };
        bytes
    };
    let bytes = fetch();
    assert_eq!(bytes.len(), ready.bytes as usize);
    send(2, vec![picture], Some(0)).unwrap();
    assert_eq!(bytes, fetch());
    f.host.timing_reports.jobs.lock().unwrap()[0].stopped = Some(Instant::now() - super::PICKUP);
    assert!(run(Action::Fetch { offset: 0 }).is_err());
}

#[test]
fn timing_report_marked_private_inputs_cannot_reach_headers_or_rows() {
    use std::io::{Cursor, Read};
    let create = |marker: &str, ip: &str| {
        let f = Fixture::new();
        let mut client = f.client(u32::MAX);
        client.name = marker.into();
        for key in [
            "game",
            "host",
            "device",
            "serial",
            "path",
            "driver",
            "network",
            "clipboard",
            "token",
            "exception",
            "app",
            "url",
            "wall_time",
            "model",
            "comment",
            "extra",
            "address",
        ] {
            client.extra.insert(key.into(), marker.into());
            for collection in ["pictures", "clocks", "seconds"] {
                let mut request = serde_json::json!({"index":0, "pictures":[{"segment":0,"picture":0,"outcome":1}],
                    "clocks":[{"segment":0,"at_us":0,"offset_us":0,"rtt_us":0,"age_us":0,"uncertainty_us":0}],
                    "seconds":[{"side":1,"segment":0,"at_us":0}]});
                assert!(serde_json::from_value::<Chunk>(request.clone()).is_ok());
                request[collection][0][key] = format!("{marker}-{key}-{ip}").into();
                assert!(serde_json::from_value::<Chunk>(request).is_err());
            }
        }
        let mut launch = f.launch(client, Role::Stream);
        launch.id = marker.into();
        launch.peer = ip.parse().unwrap();
        launch.ping = marker.into();
        let s = f.stream(launch);
        *s.encoder.write().unwrap() = marker.into();
        *s.output.write().unwrap() = marker.into();
        let base = Instant::now();
        let mut w = Window::new(base);
        w.start_counts(&s);
        s.timing_report.begin(99);
        s.timing_report.record(|| sample(base, 0, 55));
        w.collect(&s, 99, base + Duration::from_secs(1), true);
        let upload = Upload {
            pictures: vec![Device {
                outcome: 1,
                assembled_us: Some(1),
                ..Default::default()
            }],
            ..Default::default()
        };
        let bytes = build(&w, Some(&upload), Meta::default()).unwrap();
        for private in [marker, ip] {
            assert!(
                !bytes
                    .windows(private.len())
                    .any(|b| b == private.as_bytes())
            );
        }
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        assert_eq!(archive.len(), 5);
        assert!(archive.comment().is_empty());
        for name in [
            "manifest.json",
            "host.csv",
            "device.csv",
            "seconds.csv",
            "clock.csv",
        ] {
            let mut entry = archive.by_name(name).unwrap();
            assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
            assert!(entry.comment().is_empty() && entry.extra_data().is_none_or(|v| v.is_empty()));
            assert_eq!(entry.last_modified().unwrap().year(), 1980);
            let mut data = String::new();
            entry.read_to_string(&mut data).unwrap();
            let approved = include_str!("headers.txt")
                .lines()
                .filter_map(|line| line.split_once(' '))
                .find(|(file, _)| *file == name)
                .unwrap()
                .1;
            assert!(!data.contains(marker) && !data.contains(ip));
            if name == "manifest.json" {
                let obj: serde_json::Value = serde_json::from_str(&data).unwrap();
                let obj = obj.as_object().unwrap();
                assert!(obj.values().all(|v| v.is_u64()));
                let mut keys = obj.keys().map(String::as_str).collect::<Vec<_>>();
                keys.sort_unstable();
                assert_eq!(keys.join(","), approved);
            } else {
                let mut lines = data.lines();
                let header = lines.next().unwrap();
                assert_eq!(header, approved);
                assert!(
                    header.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b",_".contains(&b))
                );
                for row in lines {
                    assert_eq!(row.matches(',').count(), header.matches(',').count());
                    assert!(
                        row.split(',')
                            .all(|cell| cell.is_empty() || cell.parse::<i64>().is_ok())
                    );
                }
            }
        }
        drop(archive);
        bytes
    };
    assert_eq!(
        create("PRIVATE-ALPHA", "192.0.2.111"),
        create("PRIVATE-BETA", "198.51.100.222")
    );
}

#[test]
fn timing_report_deadline_stops_without_a_request_and_release_keeps_stream_live() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let s = f.session(client.clone(), Role::Stream);
    let id = &s.launch.id;
    let start = state(call(&f.host, None, ask(id, 0, Action::Start)).unwrap());
    {
        let mut jobs = f.host.timing_reports.jobs.lock().unwrap();
        jobs[0].start = Instant::now() - super::PICKUP;
        jobs[0].worker.unpark();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while s.timing_report.enabled() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = || state(call(&f.host, None, ask(id, start.handle, Action::Status)).unwrap());
    assert_eq!(wait_for(Phase::Ready, status).stop, 2);
    assert!(!s.stopping());
}

#[tokio::test]
async fn timing_report_only_one_wait_per_peer_and_cancellation_releases_it() {
    let reports = super::Reports::default();
    {
        let wait = reports.wait("first".into(), 0);
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = &mut wait => panic!("unsignalled"),
            _ = tokio::task::yield_now() => {}
        }
        assert!(reports.wait("first".into(), 0).await.is_err());
    }
    reports.notify();
    reports.wait("first".into(), 0).await.unwrap();
}

#[test]
fn timing_report_attachment_and_owner_do_not_transfer_to_another_stream() {
    use std::sync::atomic::Ordering::Release;
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.transport = super::Transport::Native;
    let s = f.stream(launch);
    s.timing_report.attachment.store(42, Release);
    let id = &s.launch.id;
    let request = |handle, action, attachment| Request {
        attachment,
        ..ask(id, handle, action)
    };
    let run = |r| call(&f.host, Some(&client), r);
    assert!(run(request(0, Action::Start, 41)).is_err());
    let start = state(run(request(0, Action::Start, 42)).unwrap());
    let mut other = client.clone();
    other.uuid = "other".into();
    other.cert = "other-certificate".into();
    f.host.paired.write().unwrap().clients.push(other.clone());
    for action in [
        Action::Status,
        Action::Stop,
        Action::Append(Chunk::default()),
        Action::Fetch { offset: 0 },
        Action::Discard,
    ] {
        assert!(
            call(
                &f.host,
                Some(&other),
                request(start.handle, action.clone(), 42)
            )
            .is_err()
        );
        assert!(run(request(start.handle, action, 43)).is_err());
    }
    s.timing_report.attachment.store(43, Release);
    let read = || state(run(request(start.handle, Action::Status, 42)).unwrap());
    assert_eq!(wait_for(Phase::Waiting, read).stop, 3);
    f.host.timing_reports.revoke(Some(&client.uuid));
    assert!(run(request(start.handle, Action::Status, 42)).is_err());
    assert!(!s.timing_report.enabled());
}

#[test]
fn timing_report_midstream_origin_ignores_the_previous_in_flight_picture() {
    let f = Fixture::new();
    let s = f.session(f.client(u32::MAX), Role::Stream);
    let at = Instant::now();
    *s.media_epoch.write().unwrap() = Some(at);
    s.stats
        .video_frame
        .store(58, std::sync::atomic::Ordering::Release);
    let mut window = Window::new(at);
    window.start_counts(&s);
    assert_eq!(window.origins[0].wire, 58);
    for wire in [57, 58] {
        let mut row = sample(at, 1, wire);
        row.epoch = 0;
        window.add(row, false);
    }
    assert_eq!(window.rows.len(), 1);
    assert_eq!(window.rows[0].1.picture, 0);
    assert_eq!(window.lost, 0);
}

#[test]
fn timing_report_origin_exhaustion_preserves_the_last_stored_segment_and_recovers() {
    let start = Instant::now();
    let mut w = Window::new(start);
    for n in 0..MAX_ORIGINS + 3 {
        let mut r = sample(start, n as i64, n as u32);
        r.path = (n.min(MAX_ORIGINS)) as u32;
        w.add(r, false);
        assert_eq!(w.origins.back().unwrap().segment, w.segment);
    }
    assert_eq!(w.lost, 3);
    let mut r = sample(start, WINDOW_US + 100, 500);
    r.path = MAX_ORIGINS as u32;
    w.add(r, false);
    assert_eq!(w.rows.back().unwrap().1.segment, MAX_ORIGINS as i64);
    assert_eq!(w.rows.back().unwrap().1.picture, 0);
}

#[test]
fn timing_report_quota_is_not_recorder_loss() {
    use std::io::{Cursor, Read};
    let mut w = Window::new(Instant::now());
    for picture in 0..30_000 {
        let stamp = Some(DEADLINE_US);
        w.rows.push_back((
            DEADLINE_US,
            Host {
                picture,
                outcome: 1,
                game_us: stamp,
                present_us: stamp,
                acquired_us: stamp,
                published_us: stamp,
                claimed_us: stamp,
                submitted_us: stamp,
                first_unit_us: stamp,
                encoded_us: stamp,
                packetized_us: stamp,
                prepared_us: stamp,
                first_sent_us: stamp,
                last_sent_us: stamp,
                ..Default::default()
            },
        ));
    }
    let bytes = build(&w, None, Meta::default()).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut raw = String::new();
    zip.by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut raw)
        .unwrap();
    let m: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(m["quota"], 1);
    assert_eq!(m["host_lost"], 0);
    assert_eq!(m["device_lost"], 0);
}

#[test]
fn timing_report_console_retains_the_original_attachment_after_reconnect_and_end() {
    use std::sync::atomic::Ordering::Release;
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.transport = super::Transport::Native;
    let s = f.stream(launch);
    let old = u64::MAX - 1;
    s.timing_report.attachment.store(old, Release);
    let mut request = Request {
        attachment: old,
        ..ask(&s.launch.id, 0, Action::Start)
    };
    let start = state(call(&f.host, Some(&client), request.clone()).unwrap());
    request.handle = start.handle;
    s.timing_report.attachment.store(43, Release);
    request.action = Action::Status;
    wait_for(Phase::Waiting, || {
        state(call(&f.host, None, request.clone()).unwrap())
    });
    request.action = Action::Append(Chunk {
        finished: Some(0),
        ..Default::default()
    });
    call(&f.host, Some(&client), request.clone()).unwrap();
    request.action = Action::Status;
    wait_for(Phase::Ready, || {
        state(call(&f.host, None, request.clone()).unwrap())
    });
    for ended in [false, true] {
        if ended {
            s.stop();
            f.host.sessions.lock().unwrap().active.clear();
        }
        let entries = super::console::list(&f.host);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["attachment"], old.to_string());
        assert_eq!(entries[0]["handle"], start.handle.to_string());
        assert!(
            super::console::download(&f.host, request.clone())
                .unwrap()
                .starts_with(b"PK")
        );
    }
    f.host.paired.write().unwrap().clients.clear();
    assert!(super::console::list(&f.host).is_empty());
    assert!(super::console::download(&f.host, request).is_err());
}

#[test]
fn timing_report_retry_after_failed_reservation_keeps_measurements_private() {
    let f = Fixture::new();
    let client = f.client(u32::MAX);
    let s = f.session(client.clone(), Role::Stream);
    let id = &s.launch.id;
    let start = state(call(&f.host, None, ask(id, 0, Action::Start)).unwrap());
    f.host.timing_reports.jobs.lock().unwrap()[0].fail_allocation = true;
    let run = |action| call(&f.host, None, ask(id, start.handle, action));
    s.timing_report.record(|| sample(Instant::now(), 0, 1));
    run(Action::Stop).unwrap();
    let read = || state(run(Action::Status).unwrap());
    assert_eq!(wait_for(Phase::Failed, read).bytes, 0);
    assert!(run(Action::Fetch { offset: 0 }).is_err());
    run(Action::Retry).unwrap();
    assert!(wait_for(Phase::Ready, read).bytes > 0);
    let bytes = super::console::download(&f.host, ask(id, start.handle, Action::Status)).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut host = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("host.csv").unwrap(), &mut host).unwrap();
    assert_eq!(host.lines().count(), 2);
}
