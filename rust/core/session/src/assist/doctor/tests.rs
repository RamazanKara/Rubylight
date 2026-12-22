//! Ten made-up streams, one for each common cause, and a healthy one: the
//! doctor names the right cause first, with a number, and nothing when all is
//! well. The figures are invented, shaped after the units the host measures.
use super::super::measured::LostTime;
use super::*;

/// A clean 4K60 HEVC stream to a TV on AMD, a minute long.
fn healthy() -> Measured {
    Measured {
        stream: "live-1".into(),
        device: "device-1".into(),
        game: "app-2".into(),
        running: true,
        duration_seconds: Some(600),
        codec: Some("hevc".into()),
        encoder: Some("amf".into()),
        width: 3840,
        height: 2160,
        fps: 60,
        bitrate_kbps: 80_000,
        requested_bitrate_kbps: Some(80_000),
        sent_kbps: Some(70_000),
        game_fps: Some(60.),
        captured_fps: Some(60.),
        sent_fps: Some(60.),
        encode_p95_ms: Some(6.),
        pictures: Some(1800),
        late_pictures: Some(4),
        lost_ms: Some(LostTime {
            capture: 5.,
            encode: 6.,
            ..Default::default()
        }),
        loss_percent: Some(0.),
        broken_pictures: Some(0),
        network_queue_p95_ms: Some(1.5),
        bitrate_held_down: Some(false),
        ..Measured::default()
    }
}

/// `healthy()` with 5% late pictures whose time went to one stage.
fn late(lost: LostTime) -> Measured {
    Measured {
        late_pictures: Some(90),
        lost_ms: Some(lost),
        ..healthy()
    }
}

fn values(set: &[(&'static str, &str)]) -> Values {
    let mut values: Values = tunables::all()
        .iter()
        .map(|tunable| (tunable.setting, tunable.default.clone()))
        .collect();
    values.extend(set.iter().map(|(key, value)| (*key, (*value).to_owned())));
    values
}

fn first(stream: &Measured, set: &[(&'static str, &str)]) -> Finding {
    let diagnosis = diagnose(stream, &values(set));
    diagnosis
        .findings
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("no finding: {}", diagnosis.summary))
}

fn suggested(finding: &Finding) -> Option<(&'static str, &str, Option<&str>)> {
    finding
        .suggestion
        .as_ref()
        .map(|s| (s.setting, s.value.as_str(), s.device.as_deref()))
}

#[test]
fn a_healthy_stream_has_no_finding_and_no_false_all_clear() {
    let diagnosis = diagnose(&healthy(), &values(&[]));
    assert_eq!(diagnosis.findings, []);
    assert!(diagnosis.summary.contains("on the device"), "{diagnosis:?}");
    assert!(
        diagnosis
            .not_measured
            .iter()
            .any(|what| what.contains("decoding"))
    );
}

#[test]
fn ten_common_problems_are_named_first() {
    let lost = LostTime::default;
    let cases: Vec<(&str, Measured, Cause)> = vec![
        (
            "weak Wi-Fi",
            Measured {
                loss_percent: Some(1.8),
                broken_pictures: Some(40),
                ..healthy()
            },
            Cause::NetworkLoss,
        ),
        (
            "full line",
            Measured {
                network_queue_p95_ms: Some(48.),
                bitrate_held_down: Some(true),
                ..healthy()
            },
            Cause::NetworkDelay,
        ),
        (
            "encoder over its budget",
            Measured {
                encode_p95_ms: Some(21.),
                ..late(LostTime {
                    encode: 700.,
                    capture: 60.,
                    ..lost()
                })
            },
            Cause::EncoderTooSlow,
        ),
        (
            "game uses the whole card",
            late(LostTime {
                convert: 500.,
                encode: 90.,
                ..lost()
            }),
            Cause::GraphicsCardBusy,
        ),
        (
            "late capture",
            late(LostTime {
                capture: 900.,
                ..lost()
            }),
            Cause::CaptureLate,
        ),
        (
            "missed captures",
            Measured {
                captured_fps: Some(41.),
                sent_fps: Some(41.),
                ..healthy()
            },
            Cause::CaptureLate,
        ),
        (
            "slow sending",
            late(LostTime {
                send: 600.,
                packetize: 100.,
                ..lost()
            }),
            Cause::SendingLate,
        ),
        (
            "slow game",
            Measured {
                game_fps: Some(37.),
                captured_fps: Some(37.),
                sent_fps: Some(37.),
                ..healthy()
            },
            Cause::GameSlower,
        ),
        (
            "blocky picture",
            Measured {
                bitrate_kbps: 10_000,
                requested_bitrate_kbps: Some(10_000),
                ..healthy()
            },
            Cause::ThinBitrate,
        ),
        (
            "driver reset",
            Measured {
                running: false,
                end: Some("failed".into()),
                failure: Some("the encoder stopped".into()),
                failure_area: Some("driver".into()),
                ..healthy()
            },
            Cause::StreamFailed,
        ),
    ];
    let wrong: Vec<_> = cases
        .iter()
        .filter_map(|(name, stream, cause)| {
            let found = diagnose(stream, &values(&[])).findings;
            let right = found
                .first()
                .is_some_and(|f| f.cause == *cause && !f.evidence.is_empty());
            (!right).then_some((*name, found))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_failure_comes_before_everything_else() {
    let stream = Measured {
        end: Some("failed".into()),
        loss_percent: Some(9.),
        network_queue_p95_ms: Some(300.),
        encode_p95_ms: Some(40.),
        ..healthy()
    };
    assert_eq!(first(&stream, &[]).cause, Cause::StreamFailed);
}

#[test]
fn a_suggestion_is_for_the_device_and_never_what_is_already_set() {
    let lossy = Measured {
        loss_percent: Some(2.),
        ..healthy()
    };
    assert_eq!(
        suggested(&first(&lossy, &[("bitrate_adaptation", "off")])),
        Some(("bitrate_adaptation", "on", Some("device-1")))
    );
    assert_eq!(
        suggested(&first(&lossy, &[])),
        Some(("max_bitrate", "60000", Some("device-1")))
    );
    assert_eq!(
        suggested(&first(&lossy, &[("max_bitrate", "50000")])),
        None,
        "a cap below what it would suggest"
    );

    let slow = Measured {
        encode_p95_ms: Some(20.),
        ..healthy()
    };
    assert_eq!(
        suggested(&first(&slow, &[("amd_quality", "quality")])),
        Some(("amd_quality", "speed", Some("device-1")))
    );
    // Already at the fastest: the size is what is left, and that is for all devices.
    assert_eq!(
        suggested(&first(&slow, &[("amd_quality", "speed")])),
        Some(("max_stream_resolution", "2560x1440", None))
    );
    let nvidia = Measured {
        encoder: Some("nvenc".into()),
        ..slow
    };
    assert_eq!(
        suggested(&first(&nvidia, &[("nvenc_preset", "5")])),
        Some(("nvenc_preset", "1", Some("device-1")))
    );
}

#[test]
fn every_suggestion_could_be_proposed() {
    let streams = [
        Measured {
            loss_percent: Some(2.),
            ..healthy()
        },
        Measured {
            network_queue_p95_ms: Some(30.),
            ..healthy()
        },
        Measured {
            encode_p95_ms: Some(20.),
            ..healthy()
        },
        late(LostTime {
            convert: 400.,
            ..Default::default()
        }),
        late(LostTime {
            capture: 400.,
            ..Default::default()
        }),
        late(LostTime {
            send: 400.,
            ..Default::default()
        }),
        Measured {
            bitrate_kbps: 8_000,
            ..healthy()
        },
    ];
    let set = [
        ("capture", "ddx"),
        ("frame_limiter_enable", "off"),
        ("packet_pacing", "off"),
        ("amd_quality", "quality"),
        ("max_bitrate", "8000"),
    ];
    let mut seen = 0;
    for stream in &streams {
        for finding in diagnose(stream, &values(&set)).findings {
            let Some(suggestion) = finding.suggestion else {
                continue;
            };
            let tunable = tunables::find(suggestion.setting).unwrap();
            assert_eq!(tunable.check(&suggestion.value), Ok(()), "{suggestion:?}");
            assert_ne!(suggestion.now, suggestion.value_means, "{suggestion:?}");
            seen += 1;
        }
    }
    assert!(seen >= 6, "only {seen} suggestions");
}

#[test]
fn an_idle_desktop_and_a_paused_game_are_not_a_slow_game() {
    let still = Measured {
        game_fps: Some(1.),
        captured_fps: Some(1.),
        ..healthy()
    };
    let desktop = Measured {
        game: "Desktop".into(),
        ..still.clone()
    };
    assert_eq!(diagnose(&desktop, &values(&[])).findings, []);
    assert_eq!(first(&still, &[]).certainty, Certainty::Possible);
    let summary = diagnose(&still, &values(&[])).summary;
    assert!(summary.starts_with("Nothing certain"), "{summary}");
}

#[test]
fn too_little_data_is_said_and_not_judged() {
    let empty = Measured {
        stream: "stream-3".into(),
        fps: 60,
        ..Measured::default()
    };
    let diagnosis = diagnose(&empty, &values(&[]));
    assert_eq!(diagnosis.findings, []);
    assert!(diagnosis.summary.starts_with("Too little"));
    assert!(diagnosis.not_measured.len() >= 3);

    let few = Measured {
        pictures: Some(20),
        late_pictures: Some(10),
        ..late(LostTime {
            encode: 300.,
            ..Default::default()
        })
    };
    assert_eq!(diagnose(&few, &values(&[])).findings, []);
}

#[test]
fn slow_seconds_without_a_reason_stay_a_question() {
    let stream = Measured {
        running: false,
        end: Some("ended".into()),
        slow_seconds_fps: Some(22.),
        ..healthy()
    };
    let finding = first(&stream, &[]);
    assert_eq!(finding.cause, Cause::UnexplainedDrops);
    assert_eq!(finding.certainty, Certainty::Possible);
}
