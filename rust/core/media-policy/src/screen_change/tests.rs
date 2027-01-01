//! The mailbox alone: what is taken, what is answered, and once.
use super::*;

const COVER: Size = (1972, 1248);
const INNER: Size = (2448, 1848);

fn opened() -> ScreenChanges {
    let changes = ScreenChanges::default();
    changes.open([COVER, INNER], Arc::new(|| {}));
    changes
}

fn select(sequence: u32, panel: Panel, (width, height): Size) -> [u8; 12] {
    Request::Select {
        sequence,
        panel,
        width: width as u16,
        height: height as u16,
    }
    .encode()
}

fn cancel(sequence: u32) -> [u8; 12] {
    Request::Cancel { sequence }.encode()
}

fn answers(changes: &ScreenChanges) -> Vec<(u32, Reason)> {
    std::iter::from_fn(|| changes.take())
        .map(|answer| (answer.sequence, answer.reason))
        .collect()
}

#[test]
fn a_stream_that_did_not_ask_takes_nothing_and_says_nothing() {
    let changes = ScreenChanges::default();
    let now = Instant::now();
    assert!(!changes.on_payload(now, &select(1, Panel::B, INNER)));
    changes.picture(INNER, true);
    changes.submitted(INNER);
    changes.keyframe();
    changes.close(Reason::Busy);
    changes.end();
    assert_eq!(changes.due(now), Due::Nothing);
    assert!(!changes.queued() && changes.take().is_none());
    assert!(!changes.asks_picture() && !changes.holds_picture() && !changes.awaits_keyframe());
}

#[test]
fn a_launch_names_two_screens_or_none() {
    let options = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let launch_screens = |options: &std::collections::BTreeMap<String, String>, size| {
        super::launch_screens(
            options.get(LAUNCH_PARAMETER).map(|s| s == "1"),
            options.get(OTHER_PARAMETER).and_then(|s| parse_size(s)),
            size,
        )
    };
    let both = [("rlScreenChange", "1"), ("rlOtherScreen", "2448x1848")];
    assert_eq!(launch_screens(&options(&both), COVER), Some([COVER, INNER]));
    assert_eq!(launch_screens(&options(&[]), COVER), None);
    assert_eq!(launch_screens(&options(&both[..1]), COVER), None);
    assert_eq!(launch_screens(&options(&both[1..]), COVER), None);
    for (switch, other) in [
        ("0", "2448x1848"),
        ("true", "2448x1848"),
        ("1", "2448X1848"),
        ("1", "1972x1248"),
        ("1", "1848x2448"),
        ("1", "9000x5000"),
    ] {
        let bad = options(&[("rlScreenChange", switch), ("rlOtherScreen", other)]);
        assert_eq!(launch_screens(&bad, COVER), None, "{switch} {other}");
    }
    // A launch size no message could carry.
    assert_eq!(launch_screens(&options(&both), (100_000, 1248)), None);
}

#[test]
fn a_picture_shows_a_screen_of_its_own_shape() {
    assert!(shows(INNER, INNER));
    // A quality step or the host's cap: smaller, rounded to even sides.
    assert!(shows((1920, 1450), INNER));
    assert!(shows((1224, 924), INNER));
    assert!(!shows(COVER, INNER));
    assert!(shows((924, 1224), (1848, 2448)));
    assert!(!shows((1224, 924), (1848, 2448)), "turned");
    assert!(!shows((0, 0), INNER));
}

#[test]
fn a_change_waits_for_the_picture_the_client_reported() {
    let changes = opened();
    let now = Instant::now();
    assert!(changes.on_payload(now, &select(1, Panel::B, INNER)));
    assert!(changes.asks_picture() && !changes.holds_picture());
    assert_eq!(changes.due(now), Due::At(now + PICTURE_WAIT));
    changes.picture(COVER, false);
    assert!(changes.asks_picture(), "its switch is not done yet");
    changes.picture(INNER, true);
    assert!(!changes.asks_picture() && changes.holds_picture());
    assert_eq!(changes.due(now), Due::Change(INNER));
    assert_eq!(changes.due(now), Due::Nothing, "one at a time");
    assert!(changes.holds_picture());
    assert_eq!(answers(&changes), []);
}

#[test]
fn a_picture_that_does_not_fit_is_said_so() {
    let now = Instant::now();
    // Another size than reported, and a reported size of the wrong shape.
    for (reported, coded) in [(INNER, COVER), (COVER, COVER)] {
        let changes = opened();
        changes.on_payload(now, &select(1, Panel::B, reported));
        changes.picture(coded, true);
        assert_eq!(answers(&changes), [(1, Reason::VideoMismatch)]);
        assert_eq!(changes.due(now), Due::Nothing);
        assert!(!changes.holds_picture());
    }
    // Nobody could say in time.
    let changes = opened();
    changes.on_payload(now, &select(1, Panel::B, INNER));
    assert_eq!(changes.due(now + PICTURE_WAIT), Due::Nothing);
    assert_eq!(answers(&changes), [(1, Reason::VideoMismatch)]);
}

#[test]
fn a_capped_picture_is_enough() {
    let changes = opened();
    let now = Instant::now();
    changes.on_payload(now, &select(1, Panel::B, (1920, 1450)));
    changes.picture((1920, 1450), true);
    assert_eq!(changes.due(now), Due::Change(INNER));
}

#[test]
fn only_newer_requests_count() {
    let changes = opened();
    let now = Instant::now();
    changes.on_payload(now, &select(5, Panel::B, INNER));
    changes.on_payload(now, &select(4, Panel::A, COVER));
    changes.on_payload(now, &select(5, Panel::A, COVER));
    changes.on_payload(now, &cancel(5));
    assert_eq!(answers(&changes), [], "old, conflicting and conflicting");
    changes.picture(INNER, true);
    assert_eq!(changes.due(now), Due::Change(INNER));
}

#[test]
fn the_latest_request_replaces_the_one_that_waits() {
    let changes = opened();
    let now = Instant::now();
    changes.on_payload(now, &select(1, Panel::B, INNER));
    changes.on_payload(now, &select(2, Panel::A, COVER));
    changes.on_payload(now, &cancel(3));
    changes.on_payload(now, &cancel(4));
    assert_eq!(
        answers(&changes),
        [
            (1, Reason::Superseded),
            (2, Reason::Cancelled),
            (3, Reason::Cancelled),
            (4, Reason::Cancelled)
        ]
    );
    assert_eq!(changes.due(now + PICTURE_WAIT), Due::Nothing);
}

#[test]
fn a_cancel_during_a_change_is_answered_when_the_display_is_back() {
    let now = Instant::now();
    let running = || {
        let changes = opened();
        changes.on_payload(now, &select(1, Panel::B, INNER));
        changes.picture(INNER, true);
        assert_eq!(changes.due(now), Due::Change(INNER));
        changes.on_payload(now, &cancel(2));
        assert_eq!(answers(&changes), []);
        assert_eq!(changes.dropped(), Some(Reason::Cancelled));
        changes
    };
    let back = |changes: &ScreenChanges| {
        changes.finish(now, Err(Reason::Cancelled), After::Shows(COVER), true);
        answers(changes)
    };
    let cancelled = [(1, Reason::Cancelled), (2, Reason::Cancelled)];
    assert_eq!(back(&running()), cancelled);
    // The next request overtakes the cancel, which still gets its answer.
    let changes = running();
    changes.on_payload(now, &select(3, Panel::B, INNER));
    assert_eq!(answers(&changes), [(2, Reason::Superseded)]);
    assert_eq!(back(&changes), [(1, Reason::Cancelled)]);
    assert!(changes.asks_picture(), "the new one has its turn");
}

#[test]
fn a_repeated_request_gets_its_answer_again() {
    let changes = opened();
    let now = Instant::now();
    let request = select(1, Panel::B, INNER);
    changes.on_payload(now, &request);
    changes.on_payload(now, &request);
    assert_eq!(answers(&changes), [], "it is being worked on");
    changes.picture(COVER, true);
    changes.on_payload(now, &request);
    assert_eq!(answers(&changes).len(), 1, "one is on its way already");
    changes.on_payload(now, &request);
    assert_eq!(answers(&changes), [(1, Reason::VideoMismatch)]);
    // Any number of repeats leaves at most one waiting.
    for _ in 0..1000 {
        changes.on_payload(now, &request);
    }
    assert_eq!(answers(&changes).len(), 1);
}

#[test]
fn the_display_changes_at_most_once_a_second() {
    let changes = opened();
    let now = Instant::now();
    changes.on_payload(now, &select(1, Panel::B, INNER));
    changes.picture(INNER, true);
    assert_eq!(changes.due(now), Due::Change(INNER));
    changes.commit(now, INNER).unwrap();
    changes.on_payload(now, &select(2, Panel::A, COVER));
    changes.picture(COVER, true);
    assert_eq!(changes.due(now), Due::At(now + MIN_INTERVAL));
    assert_eq!(changes.due(now + MIN_INTERVAL), Due::Change(COVER));
    changes.finish(now, Err(Reason::WindowsRefused), After::Shows(INNER), true);
    // Nothing to change for the screen the display is at: that is answered at once.
    changes.on_payload(now, &select(3, Panel::B, INNER));
    changes.picture(INNER, true);
    assert_eq!(changes.due(now), Due::Change(INNER));
}

#[test]
fn an_answer_names_what_the_display_shows() {
    let changes = opened();
    let now = Instant::now();
    let run = |sequence, after| {
        changes.on_payload(now, &select(sequence, Panel::B, INNER));
        changes.picture(INNER, true);
        assert_eq!(
            changes.due(now + MIN_INTERVAL * sequence),
            Due::Change(INNER)
        );
        changes.finish(now, Err(Reason::CaptureTimeout), after, true);
        changes.take().unwrap()
    };
    let back = run(1, After::Shows(COVER));
    assert_eq!(back.display, Some((Panel::A, 1972, 1248)));
    assert_eq!(run(2, After::Unread).display, None);
    let lost = run(3, After::Lost);
    assert_eq!(
        (lost.reason, lost.display),
        (Reason::RollbackUnverified, None)
    );
    // No further change after that.
    changes.on_payload(now, &select(4, Panel::B, INNER));
    let refused = changes.take().unwrap();
    assert_eq!(
        (refused.reason, refused.display),
        (Reason::RollbackUnverified, None)
    );
    assert_eq!(changes.due(now + MIN_INTERVAL * 9), Due::Nothing);
}

#[test]
fn a_closed_stream_turns_every_request_away() {
    let changes = opened();
    let now = Instant::now();
    changes.on_payload(now, &select(1, Panel::B, INNER));
    changes.close(Reason::OwnershipChanged);
    changes.close(Reason::Busy);
    changes.on_payload(now, &select(2, Panel::B, INNER));
    assert_eq!(
        answers(&changes),
        [(1, Reason::OwnershipChanged), (2, Reason::OwnershipChanged)]
    );
    changes.end();
    changes.on_payload(now, &select(3, Panel::B, INNER));
    assert_eq!(answers(&changes), []);
}

#[test]
fn only_a_keyframe_of_the_new_size_counts() {
    let changes = opened();
    let now = Instant::now();
    changes.on_payload(now, &select(1, Panel::B, INNER));
    changes.picture(INNER, true);
    changes.due(now);
    let wait = || changes.wait_picture(Instant::now(), false, || false);
    changes.submitted(INNER);
    changes.keyframe();
    assert_eq!(wait(), Err(Unproven::NoPicture), "from before the change");
    changes.await_picture(INNER);
    assert!(changes.awaits_keyframe());
    changes.keyframe();
    changes.submitted(COVER);
    changes.keyframe();
    assert_eq!(wait(), Err(Unproven::NoPicture), "of the old desktop");
    changes.submitted(INNER);
    assert_eq!(wait(), Err(Unproven::NoKeyframe));
    changes.keyframe();
    assert_eq!(wait(), Ok(()));
    assert!(!changes.awaits_keyframe());
}
