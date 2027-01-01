//! The watcher against made-up answers, without the Accessibility API.
use super::*;
use butterpollo_input_policy::text_input::{Field, InputType};
use std::sync::{
    atomic::{AtomicUsize, Ordering::Relaxed},
    mpsc::{Receiver, channel},
};

const SOON: Duration = Duration::from_secs(5);
const NOT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq)]
enum Now {
    Nowhere,
    Field(u32),
    Busy,
    Denied,
    /// With a field behind the lock screen.
    Locked,
    /// Nobody can say whether it is locked.
    Unsure,
    /// A field at this place, in a window that is this far down. Left of 0 it is off the screen.
    At(u32, [i32; 4], i32),
}

struct Fake(Arc<Mutex<Now>>);

impl Read for Fake {
    fn permitted(&self) -> bool {
        *self.0.lock().unwrap() != Now::Denied
    }
    fn locked(&self) -> Result<bool> {
        match *self.0.lock().unwrap() {
            Now::Unsure => bail!("no graphical login"),
            now => Ok(now == Now::Locked),
        }
    }
    fn focused(&mut self, _max_text: usize, _touch: bool) -> Found {
        let (element, bounds, window) = match *self.0.lock().unwrap() {
            Now::Field(element) => (element, None, None),
            Now::At(element, bounds, down) => (element, Some(bounds), Some((1, [0, down, 9, 9]))),
            Now::Locked | Now::Unsure => (9, None, None),
            Now::Busy => return Found::Unchanged,
            Now::Nowhere | Now::Denied => return Found::Focus(None, None),
        };
        Found::Focus(
            Some(Focused {
                field: Field {
                    input_type: InputType::Text,
                    sensitive: false,
                    no_autocorrect: false,
                    no_autocapitalize: false,
                    enter_action: true,
                },
                element,
                surrounding: None,
                bounds,
                rect: None,
            }),
            window,
        )
    }
}

struct Setup {
    now: Arc<Mutex<Now>>,
    watch: FocusWatch,
    told: Receiver<Option<u32>>,
    /// The place of each field told.
    places: Receiver<Option<[i32; 4]>>,
    failed: Receiver<String>,
    /// How many readers were made.
    made: Arc<AtomicUsize>,
}

fn start(first: Now, place: Place) -> Setup {
    let now = Arc::new(Mutex::new(first));
    let (tell, told) = channel();
    let (tell_place, places) = channel();
    let (fail, failed) = channel();
    let source = now.clone();
    let made = Arc::new(AtomicUsize::new(0));
    let count = made.clone();
    let watch = FocusWatch::start_reading(
        move || {
            count.fetch_add(1, Relaxed);
            Fake(source.clone())
        },
        0,
        true,
        move |field| match field {
            Some(field) if field.bounds.is_some_and(|[left, ..]| left < 0) => Place::Unknown,
            Some(_) => place,
            None => Place::Unwanted,
        },
        move |field| {
            tell.send(field.as_ref().map(|field| field.element))
                .unwrap();
            if let Some(field) = field {
                tell_place.send(field.bounds).unwrap();
            }
        },
        move |error| fail.send(error.to_string()).unwrap(),
    )
    .unwrap();
    Setup {
        now,
        watch,
        told,
        places,
        failed,
        made,
    }
}

#[test]
fn each_move_is_told_once() {
    let it = start(Now::Nowhere, Place::Known);
    assert_eq!(it.told.recv_timeout(SOON), Ok(None));
    *it.now.lock().unwrap() = Now::Field(1);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    assert!(it.told.recv_timeout(NOT).is_err());
    *it.now.lock().unwrap() = Now::Field(2);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(2)));
    *it.now.lock().unwrap() = Now::Nowhere;
    assert_eq!(it.told.recv_timeout(SOON), Ok(None));
}

#[test]
fn a_busy_program_keeps_the_focus() {
    let it = start(Now::Field(1), Place::Known);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    *it.now.lock().unwrap() = Now::Busy;
    assert!(it.told.recv_timeout(NOT).is_err());
}

#[test]
fn a_field_without_a_place_is_told_all_the_same() {
    let it = start(Now::Field(1), Place::Unknown);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
}

#[test]
fn paused_it_tells_nothing_and_resumed_it_tells_the_focus_again() {
    let it = start(Now::Field(1), Place::Known);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    it.watch.set(Watch::Off);
    *it.now.lock().unwrap() = Now::Field(2);
    assert!(it.told.recv_timeout(NOT).is_err());
    let on = Watch::On {
        max_text: 0,
        touch: true,
    };
    it.watch.set(on);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(2)));
    it.watch.set(on);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(2)));
}

#[test]
fn asking_again_keeps_the_reader_and_only_a_pause_drops_it() {
    let it = start(Now::Field(1), Place::Known);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    let on = Watch::On {
        max_text: 512,
        touch: true,
    };
    it.watch.set(on);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    assert_eq!(it.made.load(Relaxed), 1);
    it.watch.set(Watch::Off);
    std::thread::sleep(NOT);
    it.watch.set(on);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    assert_eq!(it.made.load(Relaxed), 2);
}

#[test]
fn without_the_permission_it_fails_and_starts_again_when_asked() {
    let it = start(Now::Denied, Place::Known);
    let error = it.failed.recv_timeout(SOON).unwrap();
    assert_eq!(error, crate::permission::ACCESSIBILITY);
    assert!(it.failed.recv_timeout(NOT).is_err());
    assert_eq!(it.told.recv_timeout(SOON), Ok(None));
    *it.now.lock().unwrap() = Now::Field(1);
    it.watch.set(Watch::On {
        max_text: 0,
        touch: true,
    });
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
}

#[test]
fn taking_the_permission_away_lowers_the_keyboard() {
    let it = start(Now::Field(1), Place::Known);
    assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    *it.now.lock().unwrap() = Now::Denied;
    assert_eq!(it.told.recv_timeout(SOON), Ok(None));
    assert!(it.failed.recv_timeout(SOON).is_ok());
}

#[test]
fn a_locked_mac_has_no_field() {
    for locked in [Now::Locked, Now::Unsure] {
        let it = start(Now::Field(1), Place::Known);
        assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
        *it.now.lock().unwrap() = locked;
        assert_eq!(it.told.recv_timeout(SOON), Ok(None));
        assert!(it.told.recv_timeout(NOT).is_err(), "told once");
        *it.now.lock().unwrap() = Now::Field(1);
        assert_eq!(it.told.recv_timeout(SOON), Ok(Some(1)));
    }
}

const HERE: [i32; 4] = [0, 0, 10, 10];
const THERE: [i32; 4] = [0, 50, 10, 60];

#[test]
fn a_field_that_grows_or_scrolls_keeps_its_place_until_it_is_tapped() {
    let it = start(Now::At(1, HERE, 0), Place::Known);
    assert_eq!(it.places.recv_timeout(SOON), Ok(Some(HERE)));
    *it.now.lock().unwrap() = Now::At(1, THERE, 0);
    assert!(it.places.recv_timeout(STILL + NOT).is_err());
    tapped([5, 5]);
    assert!(it.places.recv_timeout(NOT).is_err(), "beside it");
    tapped([5, 55]);
    assert_eq!(it.places.recv_timeout(SOON), Ok(Some(THERE)));
    *it.now.lock().unwrap() = Now::At(2, HERE, 0);
    assert_eq!(it.places.recv_timeout(SOON), Ok(Some(HERE)), "another one");
}

#[test]
fn a_dragged_window_tells_the_new_place_once_it_is_still() {
    let it = start(Now::At(1, HERE, 0), Place::Known);
    assert_eq!(it.places.recv_timeout(SOON), Ok(Some(HERE)));
    *it.now.lock().unwrap() = Now::At(1, THERE, 50);
    assert!(it.places.recv_timeout(NOT).is_err(), "still dragged");
    assert_eq!(it.places.recv_timeout(SOON), Ok(Some(THERE)));
}

#[test]
fn a_field_off_the_screen_keeps_its_last_place() {
    let it = start(Now::At(1, HERE, 0), Place::Known);
    assert_eq!(it.places.recv_timeout(SOON), Ok(Some(HERE)));
    *it.now.lock().unwrap() = Now::At(1, [-20, 0, -10, 10], 50);
    assert!(it.places.recv_timeout(STILL + NOT).is_err());
}

#[test]
fn a_field_soon_after_another_is_found_before_the_keyboard_is_lowered() {
    assert_eq!(pause(None), EVERY);
    assert!(pause(Some(Duration::ZERO)) * 2 < LOWER_DELAY);
    assert_eq!(pause(Some(LOWER_DELAY)), EVERY);
}
