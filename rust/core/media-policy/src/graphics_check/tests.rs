//! What the check tries, when it stops, and what its report may say.
use super::*;

fn measured() -> Measured {
    let big = |at: usize| if at < HALF_RATE_AT { 40_000 } else { 20_000 };
    Measured {
        backend: "nvenc".into(),
        adapter: "NVIDIA GeForce RTX 0000".into(),
        opened_us: 80_000,
        first_us: 9_000,
        sent: PICTURES,
        returned: PICTURES,
        times_us: (1..PICTURES as u32).map(|at| 2000 + at).collect(),
        sizes: (0..PICTURES).map(big).collect(),
        keyframe: Some(true),
        repaired: Some(true),
        compute: true,
        slices: 4,
        ..Default::default()
    }
}

#[test]
fn only_codecs_the_probe_found_are_tried() {
    assert!(cases(0).is_empty());
    let labels: Vec<_> = cases(0x1 | 0x200 | 0x80000)
        .iter()
        .map(Case::label)
        .collect();
    assert_eq!(
        labels,
        [
            "H.264 1920x1080 at 60 fps",
            "H.264 3840x2160 at 60 fps",
            "HEVC 10-bit HDR 1920x1080 at 60 fps",
            "HEVC 10-bit HDR 3840x2160 at 60 fps",
            "HEVC 4:4:4 1920x1080 at 60 fps",
        ]
    );
}

#[test]
fn a_driver_that_failed_is_left_alone() {
    assert!(Outcome::Measured(Box::new(measured())).goes_on());
    assert!(Outcome::Refused("no such mode".into()).goes_on());
    assert!(!Outcome::Broke("0xc0000005".into()).goes_on());
    let hung = Measured {
        returned: 3,
        ..measured()
    };
    assert!(!Outcome::Measured(Box::new(hung)).goes_on());
}

#[test]
fn a_busy_pc_is_no_failed_driver() {
    let late = Outcome::Unfinished;
    assert!(!late.goes_on(), "the next one would wait as long");
    let report = Report {
        ended_early: Some(late.why_it_ends().into()),
        tries: vec![(cases(1)[0], late)],
        left_out: 1,
        ..Default::default()
    };
    let text = report.text(&str::to_owned);
    assert!(
        text.contains("No answer in time. The PC may have been busy."),
        "{text}"
    );
    assert!(
        text.contains("Try again when the PC has less to do."),
        "{text}"
    );
    assert!(
        !text.contains("FAILED") && !text.contains("driver failed"),
        "{text}"
    );
}

#[test]
fn the_report_says_what_was_measured() {
    let report = Report {
        version: "8.0.3".into(),
        windows: Some("Windows 11 Pro 24H2 (26100.1)".into()),
        cards: vec!["NVIDIA GeForce RTX 0000".into()],
        driver: Some("32.0.16.2124".into()),
        scheduling: Some(true),
        settings: vec![
            ("nvenc_preset".into(), "4".into()),
            ("encoder".into(), r"C:\Users\someone\x".into()),
        ],
        missing: vec!["AV1"],
        tries: vec![
            (cases(1)[0], Outcome::Measured(Box::new(measured()))),
            (cases(1)[1], Outcome::Broke("driver\n reset".into())),
        ],
        left_out: 2,
        ended_early: Some("The driver failed.".into()),
    };
    let text = report.text(&str::to_owned);
    for expected in [
        "Driver: 621.24 (32.0.16.2124)",
        "Hardware-accelerated GPU scheduling: on",
        "Changed setting: nvenc_preset = 4",
        "Changed setting: encoder = (own text)",
        "Not offered on this PC: AV1",
        "Pictures: 120 of 120 came back",
        "2.1 ms usually, 2.1 ms for 95 of 100, 2.1 ms at worst",
        "Bitrate: 19200 kbit/s of 20000, then 9600 of 10000",
        "Keyframe when asked: yes; loss repaired without one: yes",
        "sent in parts: 4",
        "FAILED: driver reset",
        "Ended early, 2 not tried: The driver failed.",
    ] {
        assert!(text.contains(expected), "{expected} is missing in:\n{text}");
    }
}

#[test]
fn every_value_is_filtered_before_it_is_cut() {
    let name = || "Pellworm".to_owned();
    let case = cases(1)[0];
    let talkative = Measured {
        backend: name(),
        adapter: name(),
        warnings: vec![name()],
        ..measured()
    };
    let report = Report {
        version: name(),
        windows: Some(name()),
        cards: vec![name()],
        driver: Some(name()),
        settings: vec![(name(), name())],
        tries: vec![
            (case, Outcome::Measured(Box::new(talkative))),
            (case, Outcome::Refused(name())),
            (case, Outcome::Broke("x ".repeat(148) + &name())),
        ],
        ended_early: Some(name()),
        ..Default::default()
    };
    let text = report.text(&|text| text.replace("Pellworm", "[name]"));
    assert!(!text.contains("Pell"), "{text}");
    assert_eq!(text.matches("[name]").count(), 11, "{text}");
}

#[test]
fn a_text_is_cut_and_a_short_run_has_no_rate() {
    let long = one_line(&"äöü ".repeat(400), &str::to_owned);
    assert_eq!(long.chars().count(), MAX_TEXT - 1 + 3);
    assert_eq!(shortened("from 192.168.7.31 on", 12), "from...");
    assert_eq!(shortened("unbroken", 3), "...");
    assert_eq!(shortened("fits", 4), "fits");
    let short = Measured {
        sizes: vec![1; 20],
        times_us: Vec::new(),
        ..measured()
    };
    assert_eq!(short.rates(60), None);
    assert_eq!(short.percentile(50), None);
}

#[test]
fn only_nvidias_numbers_are_translated() {
    assert_eq!(nvidia_number("32.0.15.6094").as_deref(), Some("560.94"));
    assert_eq!(nvidia_number("32.0.12033.1030").as_deref(), Some("310.30"));
    assert_eq!(nvidia_number("junk"), None);
    let amd = Report {
        cards: vec!["AMD Radeon RX 0000".into()],
        driver: Some("32.0.12033.1030".into()),
        ..Default::default()
    };
    assert!(
        amd.text(&str::to_owned)
            .contains("Driver: 32.0.12033.1030\n")
    );
}
