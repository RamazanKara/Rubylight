use super::*;
use rubylight_native_api::advice::{Answer, Here, Kind};

/// 1 December 2026, in Unix seconds.
const START: u64 = 1_796_083_200;
const DAY: u64 = 24 * 60 * 60;

/// Half an hour of HEVC on day `day`.
fn entry(day: u64) -> Entry {
    let ended = (START + day * DAY) * 1000;
    Entry {
        id: format!("stream-{day}"),
        device: "tv".into(),
        device_name: "Living room TV".into(),
        role: "stream".into(),
        transport: "moonlight".into(),
        codec: "hevc".into(),
        width: 3840,
        height: 2160,
        fps: 60,
        bitrate_kbps: 63_000,
        requested_bitrate_kbps: 63_000,
        loss_percent: Some(0.4),
        end_reason: REASON_ENDED.into(),
        started_unix_ms: ended - 1_800_000,
        ended_unix_ms: ended,
        duration_ms: 1_800_000,
        ..Default::default()
    }
}

fn measured(lost_seconds: Option<u32>) -> Measured {
    Measured {
        set_kbps: 80_000,
        lost_seconds,
        settings: "s".into(),
        ..Default::default()
    }
}

fn here() -> Here {
    Here {
        settings: "s".into(),
        ..Default::default()
    }
}

/// Four streams at 80 Mbps, each losing pictures in 5 % of its seconds.
fn lossy_tips() -> (Tips, u64) {
    let mut tips = Tips::default();
    for day in 0..4 {
        let record = record(&entry(day), &measured(Some(90))).unwrap();
        tips.add(record, START + day * DAY);
    }
    (tips, START + 3 * DAY)
}

#[test]
fn a_stream_is_recorded_with_the_bitrate_the_owner_set_and_its_lost_seconds() {
    let record = record(&entry(0), &measured(Some(90))).unwrap();
    assert_eq!((record.ended, record.seconds), (START, 1800));
    assert_eq!(record.setup.codec, Codec::Hevc);
    assert_eq!((record.setup.width, record.setup.height), (3840, 2160));
    // 80 Mbps as the owner knows it, not the encoder's 63.
    assert_eq!(record.setup.bitrate_kbps, 80_000);
    assert_eq!(record.lossy, Some(50));
    assert_eq!(record.place.peer, peer("tv"));
    // What the PC cannot see stays unmeasured.
    assert_eq!((record.shown_ms, record.decode_ms), (None, None));
    assert_eq!((record.uneven, record.room_kbps), (None, None));
}

#[test]
fn a_stream_without_a_report_stays_unmeasured_and_supports_no_tip() {
    let quiet = Entry {
        loss_percent: None,
        ..entry(0)
    };
    assert_eq!(record(&quiet, &measured(None)).unwrap().lossy, None);
    assert_eq!(
        record(&entry(0), &measured(Some(0))).unwrap().lossy,
        Some(0)
    );
    let mut tips = Tips::default();
    for day in 0..8 {
        tips.add(
            record(&entry(day), &measured(None)).unwrap(),
            START + day * DAY,
        );
    }
    assert_eq!(tips.book.peek(&here(), START + 7 * DAY), None);
}

#[test]
fn short_failed_monitor_and_browser_streams_are_left_out() {
    let out = |change: fn(&mut Entry)| {
        let mut entry = entry(0);
        change(&mut entry);
        record(&entry, &measured(Some(90))).is_none()
    };
    assert!(!out(|_| ()));
    assert!(out(|e| e.duration_ms = 299_999));
    assert!(out(|e| e.end_reason = "failed".into()));
    assert!(out(|e| e.end_reason = "interrupted".into()));
    assert!(out(|e| e.role = "remote_monitor".into()));
    assert!(out(|e| e.role = "input_only".into()));
    assert!(out(|e| e.transport = "webrtc".into()));
    assert!(out(|e| e.device = crate::state::second_screen_uuid("tv")));
}

#[test]
fn a_stream_lowered_for_another_reason_than_loss_is_left_out() {
    let low = Entry {
        bitrate_kbps: 30_000,
        ..entry(0)
    };
    assert_eq!(record(&low, &measured(Some(0))), None);
    assert_eq!(record(&low, &measured(None)), None);
    // Adaptive bitrate answered the loss: that is the stream the tip is about.
    assert!(record(&low, &measured(Some(90))).is_some());
}

#[test]
fn only_a_nightjar_that_gives_tips_itself_silences_the_console() {
    for agent in ["Nightjar", "Nightjar/8.0.3", "nightjar/9.1 (Android)"] {
        assert!(app_gives_tips(Some(agent)), "{agent}");
    }
    for agent in ["Nightjar/8.0.2", "Nightjar/7.2.0", "Moonlight/6.1", ""] {
        assert!(!app_gives_tips(Some(agent)), "{agent}");
    }
    assert!(!app_gives_tips(None));
}

#[test]
fn pictures_lost_in_most_streams_lead_to_one_lower_bitrate() {
    let (tips, now) = lossy_tips();
    let finding = tips.book.peek(&here(), now).unwrap();
    assert_eq!(finding.kind, Kind::Loss);
    assert_eq!(target(&finding), Some((80_000, 55_000)));
    assert_eq!((finding.now.troubled, finding.now.streams), (4, 4));
}

#[test]
fn saved_tips_read_back_and_damaged_ones_are_none() {
    let (mut tips, now) = lossy_tips();
    let id = tips.book.show(&here(), now).unwrap().id;
    assert!(tips.book.answer(&id, Answer::Accept, now));
    tips.applied = Some(Applied {
        device: "tv".into(),
        at: now,
        set_kbps: 55_000,
        previous: Some("90000".into()),
        seen: false,
    });
    let saved = serde_json::to_vec_pretty(&tips).unwrap();
    assert_eq!(Tips::parse(&saved), tips);
    let text = String::from_utf8(saved).unwrap();
    assert!(!text.contains("Living room TV"), "{text}");
    assert_eq!(Tips::parse(b"{\"book\": {"), Tips::default());
    let newer = text.replacen("\"version\": 1", "\"version\": 2", 1);
    // Without its book there is no check, so there is nothing to take back either.
    assert_eq!(Tips::parse(newer.as_bytes()), Tips::default());
}

#[test]
fn a_change_that_mostly_worked_is_not_called_a_failure() {
    let (tips, now) = lossy_tips();
    let mut finding = tips.book.peek(&here(), now).unwrap();
    assert!(!helped_after_all(&finding));
    finding.missed = true;
    assert!(!helped_after_all(&finding));
    finding.now.streams = 9;
    assert!(helped_after_all(&finding));
}

#[test]
fn a_saved_limit_reads_as_a_number_or_as_text() {
    assert_eq!(kbps(&55_000.into()), Some(55_000));
    assert_eq!(kbps(&" 55000 ".into()), Some(55_000));
    assert_eq!(kbps(&"fast".into()), None);
    assert_eq!(kbps(&Value::Null), None);
}
