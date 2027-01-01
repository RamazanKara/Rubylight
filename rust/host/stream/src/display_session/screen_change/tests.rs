//! The slot between a stream and its display, without Windows: who may change the display, who
//! waits for whom, and what the display counts as afterwards.
use super::super::policy::stream_mode;
use super::super::test_support::test_prepared;
use super::super::{Ready, StreamPreparation};
use super::*;
use crate::state::test_support::Fixture;
use butterpollo_config::config::Config;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_media_policy::screen_change::{Outcome, Panel, Request};
use butterpollo_session::session::Role;
use std::thread;

const COVER: Size = (1972, 1248);
const INNER: Size = (2448, 1848);

fn opened() -> Arc<ScreenChanges> {
    let changes = Arc::new(ScreenChanges::default());
    changes.open([COVER, INNER], Arc::new(|| {}));
    changes
}

fn select(changes: &ScreenChanges, sequence: u32) -> Option<Outcome> {
    let request = Request::Select {
        sequence,
        panel: Panel::B,
        width: 2448,
        height: 1848,
    };
    assert!(changes.on_payload(Instant::now(), &request.encode()));
    changes.take()
}

#[test]
fn a_display_follows_one_stream_at_a_time() {
    let slot = ScreenSlot::new(Some([COVER, INNER]));
    assert!(slot.run(|_, _| panic!("no stream asked")).is_none());
    let (first, second) = (opened(), opened());
    slot.attach(first.clone());
    assert!(select(&first, 1).is_none(), "it waits for the picture");

    slot.attach(second.clone());
    let refused = first.take().expect("the earlier stream hears it");
    assert_eq!(refused.reason, Reason::OwnershipChanged);
    assert_eq!(
        select(&first, 2).unwrap().reason,
        Reason::OwnershipChanged,
        "and stays refused"
    );
    // Its end takes nothing away from the later stream.
    slot.detach(&first);
    let mut ran = false;
    slot.run(|changes, _| {
        ran = Arc::ptr_eq(changes, &second);
        None
    });
    assert!(ran);
    slot.release();
    assert_eq!(select(&second, 1).unwrap().reason, Reason::OwnershipChanged);
    slot.detach(&second);
    assert!(slot.run(|_, _| panic!("it left")).is_none());
}

#[test]
fn an_ending_stream_waits_for_the_change_under_way() {
    let slot = Arc::new(ScreenSlot::new(Some([COVER, INNER])));
    let changes = opened();
    slot.attach(changes.clone());
    let settled = Arc::new(AtomicBool::new(false));
    let (started, running) = std::sync::mpsc::channel();
    let worker = thread::spawn({
        let (slot, settled) = (slot.clone(), settled.clone());
        move || {
            slot.run(|_, _| {
                started.send(()).unwrap();
                // The way back takes its time.
                thread::sleep(Duration::from_millis(50));
                settled.store(true, Ordering::Release);
                None
            })
        }
    });
    running.recv().unwrap();
    assert!(!slot.is_idle());
    slot.detach(&changes);
    assert!(settled.load(Ordering::Acquire), "the display was not ready");
    assert!(slot.is_idle());
    worker.join().unwrap();
}

#[test]
fn a_scale_the_small_screen_cannot_have_is_no_choice_of_the_users() {
    let fixture = Fixture::new();
    let mut prepared = test_prepared(&fixture.host);
    prepared.scale_baseline = Some(300);
    prepared.recovery_scale = 300;
    let mut kept = None;
    note_scale(&mut prepared, &mut kept, 300, 225);
    assert_eq!(
        (prepared.scale_baseline, prepared.recovery_scale),
        (Some(225), 225)
    );
    assert_eq!(kept.map(|kept| (kept.wanted, kept.left)), Some((300, 225)));
    note_scale(&mut prepared, &mut kept, 225, 300);
    assert_eq!(
        (prepared.scale_baseline, prepared.recovery_scale),
        (Some(300), 300)
    );
    assert_eq!(kept.map(|kept| kept.wanted), Some(300));

    // An automatic scale stays automatic, and one nobody keeps is not kept now.
    prepared.scale_baseline = None;
    prepared.recovery_scale = -1;
    let mut kept = None;
    note_scale(&mut prepared, &mut kept, 175, 125);
    assert_eq!(
        (prepared.scale_baseline, prepared.recovery_scale),
        (None, -1)
    );
    // Nothing moved, nothing to note.
    let mut kept = None;
    note_scale(&mut prepared, &mut kept, 150, 150);
    assert!(kept.is_none());
}

fn stream((width, height): Size) -> Negotiated {
    Negotiated {
        width,
        height,
        fps: 60,
        ..Default::default()
    }
}

fn foldable(fixture: &Fixture, screens: Option<[Size; 2]>) -> StreamPreparation {
    let mut prepared = test_prepared(&fixture.host);
    prepared.mode = stream_mode(&stream(COVER));
    prepared.screens = screens;
    prepared.virtual_mode = true;
    let config = Config::default();
    prepared.display_hdr =
        butterpollo_media_policy::display_policy::requested_display_hdr(&config, false, true);
    let limiter = butterpollo_win_io::limiter::Lease::acquire(
        &fixture.host.directory,
        &config,
        &prepared.framegen,
    )
    .unwrap();
    Ready::prepare((prepared, limiter)).unwrap()
}

#[test]
fn a_display_counts_with_the_size_its_last_change_left() {
    let fixture = Fixture::new();
    let config = Config::default();
    let preparation = foldable(&fixture, Some([COVER, INNER]));
    let display = &preparation.display;
    let launch = |other: &str| {
        let mut launch = fixture.launch(fixture.client(u32::MAX), Role::Stream);
        launch.options.display.screen_change = Some(true);
        launch.options.display.other_screen =
            butterpollo_media_policy::screen_change::parse_size(other);
        launch
    };
    let (from_cover, from_inner) = (launch("2448x1848"), launch("1972x1248"));
    assert!(display.matches(&stream(COVER), &config));
    assert!(!display.resumes(&stream(INNER), &config));
    assert_eq!(display.screens_for(&from_cover), Some([COVER, INNER]));
    // A screen the display does not list, and one it does not show now.
    assert_eq!(display.screens_for(&launch("2000x1800")), None);
    assert_eq!(display.screens_for(&from_inner), None);

    *lock(&display.screens().size) = Some(INNER);
    assert!(display.matches(&stream(INNER), &config));
    assert!(!display.resumes(&stream(COVER), &config));
    assert_eq!(display.screens_for(&from_inner), Some([INNER, COVER]));
    assert_eq!(display.screens_for(&from_cover), None);

    let other = foldable(&fixture, None);
    assert_eq!(other.display.screens_for(&from_cover), None);
}

/// Started upright, turned to landscape, then the connection was lost: the PC keeps the display.
#[test]
fn a_turned_display_serves_only_a_stream_of_its_new_shape() {
    let fixture = Fixture::new();
    let config = Config::default();
    let (upright, wide) = ((1600, 2560), (2560, 1600));
    let mut prepared = test_prepared(&fixture.host);
    prepared.mode = stream_mode(&stream(upright));
    prepared.virtual_mode = true;
    prepared.display_hdr =
        butterpollo_media_policy::display_policy::requested_display_hdr(&config, false, true);
    let limiter = butterpollo_win_io::limiter::Lease::acquire(
        &fixture.host.directory,
        &config,
        &prepared.framegen,
    )
    .unwrap();
    let display = Ready::prepare((prepared, limiter)).unwrap().display.clone();
    assert!(display.resumes(&stream(upright), &config));
    // The display itself can be larger than the stream asked for.
    display.screens().turned(upright, (3840, 2400));
    assert!(!display.resumes(&stream(upright), &config));
    assert!(display.resumes(&stream(wide), &config));
    assert!(display.matches(&stream(wide), &config));
    let (again, _) = display.paused_request();
    assert_eq!((again.width, again.height), wide);
    // Back upright, and a turn to the shape it has.
    display.screens().turned(upright, upright);
    display.screens().turned(upright, upright);
    assert!(display.resumes(&stream(upright), &config));
}

/// The real worker thread answers, and a display it does not own is refused before anything
/// about Windows is asked.
#[test]
fn a_display_that_is_not_the_streams_own_is_left_alone() {
    let fixture = Fixture::new();
    let mut preparation = foldable(&fixture, Some([COVER, INNER]));
    let changes = Arc::new(ScreenChanges::default());
    preparation.follow_screens(&changes, [COVER, INNER]);
    preparation
        .display
        .set_monitor_override(Some(r"\\.\DISPLAY99".into()));
    assert!(select(&changes, 1).is_none());
    changes.picture(INNER, true);
    let deadline = Instant::now() + Duration::from_secs(20);
    let answer = loop {
        if let Some(answer) = changes.take() {
            break answer;
        }
        assert!(Instant::now() < deadline, "the display's thread is silent");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(answer.reason, Reason::Ineligible);
    assert_eq!(preparation.display.screens().size(), None);
    drop(preparation);
    assert!(
        select(&changes, 2).is_none(),
        "nobody answers an ended stream"
    );
}

/// HDR switched in the middle of a change would look like the display's own drift, and the way
/// back could not be proven either.
#[test]
fn a_change_of_hdr_waits_for_the_change_of_size() {
    let fixture = Fixture::new();
    let preparation = foldable(&fixture, Some([COVER, INNER]));
    let display = preparation.display.clone();
    display.end_worker();
    let slot = display.screens().clone();
    let changes = opened();
    slot.attach(changes.clone());
    let settled = Arc::new(AtomicBool::new(false));
    let (started, running) = std::sync::mpsc::channel();
    let worker = thread::spawn({
        let (slot, settled) = (slot.clone(), settled.clone());
        move || {
            slot.run(|_, _| {
                started.send(()).unwrap();
                thread::sleep(Duration::from_millis(50));
                settled.store(true, Ordering::Release);
                None
            })
        }
    });
    running.recv().unwrap();
    let generation = display.next_live_hdr_gen();
    let switched = display.switch_hdr_live(generation, Some(true));
    assert!(settled.load(Ordering::Acquire), "in the middle of a change");
    assert!(matches!(switched, Ok(Some(false))));
    worker.join().unwrap();
    slot.detach(&changes);
}
