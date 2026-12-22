//! Only a person starts the check, it makes way, and its report names nobody.
use super::*;
use crate::state::test_support::Fixture;
use butterpollo_media_policy::graphics_check::Measured;
use butterpollo_session::session::Role;
use std::time::{Duration, Instant};

fn good(_: &Config, _: Case, _: &dyn Fn() -> bool) -> Result<Outcome> {
    Ok(Outcome::Measured(Box::new(Measured {
        backend: "amf".into(),
        adapter: "Test card".into(),
        sent: 5,
        returned: 5,
        ..Default::default()
    })))
}

fn broken(_: &Config, _: Case, _: &dyn Fn() -> bool) -> Result<Outcome> {
    Ok(Outcome::Broke("exited (0xc0000005)".into()))
}

/// Runs until somebody wants it to stop.
fn endless(_: &Config, _: Case, stop: &dyn Fn() -> bool) -> Result<Outcome> {
    let limit = Instant::now() + Duration::from_secs(20);
    while !stop() {
        assert!(Instant::now() < limit, "nothing stopped it");
        std::thread::sleep(Duration::from_millis(2));
    }
    Err(Interrupted.into())
}

/// A driver whose every word holds something private.
const PLANTED: [&str; 14] = [
    "Pellworm TV",
    "Quillfeather Quest",
    "parity-device",
    "192.168.77.12",
    "fe80::1234:5678:9abc:def0",
    "aa:bb:cc:dd:ee:ff",
    "zeb@example.org",
    "GPU-deadbeef-dead-beef-dead-beefdeadbeef",
    "4&2dfd1a8c&0&0008",
    "SN0123456",
    "4711",
    "0123456789abcdef0123456789abcdef",
    "Zebulon",
    "Hidden Harbor",
];

fn talkative(_: &Config, _: Case, _: &dyn Fn() -> bool) -> Result<Outcome> {
    Ok(Outcome::Refused(
        [
            "Pellworm TV wanted Quillfeather Quest as parity-device from 192.168.77.12",
            "fe80::1234:5678:9abc:def0 aa:bb:cc:dd:ee:ff zeb@example.org",
            "GPU-deadbeef-dead-beef-dead-beefdeadbeef",
            r"PCI\VEN_10DE&DEV_1E84&SUBSYS_0&REV_A1\4&2dfd1a8c&0&0008 serial: SN0123456",
            "PIN 4711, 0123456789abcdef0123456789abcdef",
            r"C:\Users\Zebulon\Hidden Harbor\x.dll",
        ]
        .join("; "),
    ))
}

fn finished(f: &Fixture) -> String {
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        let progress = f.host.graphics_check.progress();
        if !progress.running {
            assert_eq!(progress.now, None);
            return progress.report.expect("a report");
        }
        assert!(Instant::now() < limit, "{progress:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn it_runs_only_when_started_and_its_report_waits_to_be_read() {
    let f = Fixture::new();
    assert_eq!(f.host.graphics_check.progress(), Progress::default());
    f.host.start_graphics_check(good).unwrap();
    let text = finished(&f);
    assert_eq!(
        text.matches("Encoder: amf on Test card").count(),
        6,
        "{text}"
    );
    assert!(text.contains("Not offered on this PC: AV1, AV1 10-bit HDR"));
    f.host.graphics_check.forget();
    assert_eq!(f.host.graphics_check.progress(), Progress::default());
}

#[test]
fn a_driver_that_failed_is_not_tried_again() {
    let f = Fixture::new();
    f.host.start_graphics_check(broken).unwrap();
    let text = finished(&f);
    assert_eq!(text.matches("FAILED").count(), 1, "{text}");
    assert!(text.contains("Ended early, 5 not tried"), "{text}");
}

#[test]
fn no_answer_in_time_blames_nobody() {
    let f = Fixture::new();
    f.host
        .start_graphics_check(|_, _, _| Ok(Outcome::Unfinished))
        .unwrap();
    let text = finished(&f);
    assert!(text.contains("Ended early, 5 not tried"), "{text}");
    assert!(
        text.contains("Try again when the PC has less to do."),
        "{text}"
    );
    assert!(!text.contains("driver failed"), "{text}");
}

#[test]
fn it_makes_way_for_a_stream_and_does_not_start_beside_one() {
    let f = Fixture::new();
    f.host.start_graphics_check(endless).unwrap();
    assert!(f.host.start_graphics_check(good).is_err(), "one at a time");
    let client = f.client(0);
    let _session = f.session(client, Role::Stream);
    assert!(finished(&f).contains("It made way for a stream"));
    assert!(f.host.start_graphics_check(good).is_err());
}

#[test]
fn the_person_can_stop_it() {
    let f = Fixture::new();
    f.host.start_graphics_check(endless).unwrap();
    f.host.graphics_check.stop();
    assert!(finished(&f).contains("You stopped it."));
}

#[test]
fn the_report_names_nobody() {
    let f = Fixture::new();
    f.client(0);
    f.host.paired.write().unwrap().clients[0].name = "Pellworm TV".into();
    f.host.apps.write().unwrap()[0].name = "Quillfeather Quest".into();
    f.host.start_graphics_check(talkative).unwrap();
    let text = finished(&f);
    assert_eq!(text.matches("Refused:").count(), 6, "{text}");
    for planted in PLANTED {
        assert!(!text.contains(planted), "{planted} is in:\n{text}");
    }
}
