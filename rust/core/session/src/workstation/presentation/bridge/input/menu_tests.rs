//! Input while a program has a classic menu open, which takes the keyboard and mouse.

use super::*;
use crate::workstation::presentation::feed::Output;
use crate::workstation::presentation::feed::input::PEN_BUTTON_TIP;
use std::time::Duration;

const KEY: u16 = 4;
const SHIFT: u16 = 0xe1;

/// A program with a menu, as the worker's window and as its input.
#[derive(Clone, Default)]
struct Program(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    menu: bool,
    /// The program takes no messages, so the menu stays.
    hangs: bool,
    /// The menu opens between two checks of the next event.
    opens_late: bool,
    /// The program opens it because of this event.
    opens_with: Option<Event>,
    /// Somebody else is in front.
    lost: bool,
    held: Vec<Event>,
    got: Vec<[u8; 16]>,
    released: Vec<[u8; 16]>,
    asked_to_close: usize,
    closed: usize,
}

impl Program {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn route(&self) -> Route {
        Route::new(9, Box::new(self.clone()))
    }

    fn matches(&self) -> bool {
        let state = self.state();
        !state.menu && !state.lost
    }
}

impl Endpoint for Program {
    fn recheck_input(&mut self) -> Result<bool> {
        Ok(self.matches())
    }

    fn deliver(&mut self, event: Event) -> Result<bool> {
        let mut state = self.state();
        assert!(!state.menu && !state.lost, "an event went astray");
        match event {
            Event::Key { down: true, .. } | Event::Button { down: true, .. } => {
                state.held.push(event);
            }
            Event::Key { .. } | Event::Button { .. } => {
                assert!(state.held.pop().is_some(), "a release without its press");
            }
            _ => {}
        }
        state.got.extend(sent([event]));
        state.menu = state.opens_with == Some(event);
        Ok(true)
    }

    fn menu_open(&mut self) -> Result<bool> {
        let mut state = self.state();
        if state.menu {
            let held = std::mem::take(&mut state.held);
            state
                .released
                .extend(held.into_iter().flat_map(|event| sent([event])));
        }
        Ok(state.menu)
    }

    fn close_menu(&mut self) -> Result<()> {
        let mut state = self.state();
        state.asked_to_close += 1;
        state.menu = state.hangs;
        Ok(())
    }

    fn close(self: Box<Self>) -> Result<()> {
        self.state().closed += 1;
        Ok(())
    }
}

impl WindowSource for Program {
    type Image = ();
    type Encoded = Vec<u8>;
    fn recheck(&mut self) -> Result<()> {
        Ok(())
    }
    fn observe_target(&mut self, _: InputTarget) -> Result<TargetObservation> {
        Ok(if self.matches() {
            TargetObservation::Matched
        } else {
            TargetObservation::Unconfirmed
        })
    }
    fn observe_and_pin_target(&mut self, _: InputTarget) -> Result<Option<TargetPin>> {
        if std::mem::take(&mut self.state().opens_late) {
            self.state().menu = true;
        }
        let program = self.clone();
        Ok(self
            .matches()
            .then(|| Box::new(move |_| program.matches()) as TargetPin))
    }
    fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
        unreachable!()
    }
    fn encode(&mut self, (): (), _: bool, _: u32) -> Result<Output<Vec<u8>>> {
        unreachable!()
    }
    fn poll(&mut self) -> Result<Output<Vec<u8>>> {
        unreachable!()
    }
}

/// Events can't be printed, as they are what somebody types.
fn sent<const N: usize>(events: [Event; N]) -> [[u8; 16]; N] {
    events.map(|event| event.encode().unwrap())
}

fn key(code: u16, down: bool) -> Event {
    Event::Key { code, down }
}

fn button(button: u16, down: bool) -> Event {
    Event::Button {
        x: 10,
        y: 20,
        button,
        down,
    }
}

fn pen(buttons: u8) -> Event {
    Event::Pen {
        x: 10,
        y: 20,
        pressure: 0,
        tilt_x: 0,
        tilt_y: 0,
        buttons,
        flags: PEN_FLAG_IN_RANGE,
    }
}

const MOVE: Event = Event::Move { x: 11, y: 21 };
const WHEEL: Event = Event::Wheel {
    x: 11,
    y: 21,
    dx: 0,
    dy: 120,
};

#[track_caller]
fn send(route: &mut Route, program: &mut Program, event: Event) {
    let [bytes] = sent([event]);
    assert_eq!(route.deliver(9, program, bytes), Ok(true));
}

#[test]
fn a_press_closes_the_menu_and_the_next_one_arrives_on_the_same_route() {
    for (press, release) in [
        (key(KEY, true), key(KEY, false)),
        (button(1, true), button(1, false)),
        (button(3, true), button(3, false)),
        (pen(PEN_BUTTON_TIP), pen(0)),
    ] {
        let mut program = Program::default();
        let mut route = program.route();
        program.state().menu = true;
        send(&mut route, &mut program, press);
        assert_eq!(program.state().asked_to_close, 1);
        assert!(
            program.state().got.is_empty(),
            "it was meant for something else"
        );
        // Its repeats and its release belong to it.
        if matches!(press, Event::Key { .. }) {
            send(&mut route, &mut program, press);
        }
        send(&mut route, &mut program, release);
        let hovers = matches!(release, Event::Pen { .. });
        assert_eq!(program.state().got.len(), usize::from(hovers));

        program.state().got.clear();
        send(&mut route, &mut program, press);
        send(&mut route, &mut program, release);
        assert_eq!(program.state().got, sent([press, release]));
        assert_eq!(program.state().asked_to_close, 1);
        assert_eq!(program.state().closed, 0);
    }
}

#[test]
fn a_move_the_wheel_and_a_look_leave_the_menu_open() {
    let mut program = Program::default();
    let mut route = program.route();
    program.state().menu = true;
    for event in [MOVE, WHEEL, pen(0), MOVE] {
        send(&mut route, &mut program, event);
        assert_eq!(route.status(9), Ok(true));
    }
    assert!(program.state().menu && program.state().got.is_empty());
    assert_eq!(program.state().asked_to_close, 0);
    // It is closed on the PC, or by the program.
    program.state().menu = false;
    send(&mut route, &mut program, MOVE);
    assert_eq!(program.state().got, sent([MOVE]));
}

#[test]
fn the_click_that_opens_a_menu_keeps_the_route() {
    // Most programs open it on the release, some on the press.
    for opens_with in [button(3, false), button(3, true)] {
        let mut program = Program::default();
        let mut route = program.route();
        program.state().opens_with = Some(opens_with);
        send(&mut route, &mut program, button(3, true));
        route
            .check_held(route.checked + Duration::from_millis(50))
            .unwrap();
        send(&mut route, &mut program, button(3, false));
        send(&mut route, &mut program, MOVE);
        assert!(program.state().menu);
        assert!(program.state().held.is_empty(), "nothing stays pressed");
        send(&mut route, &mut program, key(KEY, true));
        send(&mut route, &mut program, key(KEY, false));
        send(&mut route, &mut program, MOVE);
        assert_eq!(program.state().got.last(), sent([MOVE]).last());
        assert_eq!(program.state().asked_to_close, 1);
    }
}

#[test]
fn what_is_held_when_a_menu_opens_is_released_once() {
    let mut program = Program::default();
    let mut route = program.route();
    send(&mut route, &mut program, key(SHIFT, true));
    program.state().menu = true;
    // Nobody presses anything, only time passes.
    route
        .check_held(route.checked + Duration::from_millis(50))
        .unwrap();
    assert_eq!(program.state().released, sent([key(SHIFT, true)]));

    // The program thinks that Shift is up, so a letter would arrive as a small one.
    program.state().menu = false;
    for event in [key(KEY, true), key(SHIFT, false), key(KEY, false)] {
        send(&mut route, &mut program, event);
    }
    assert_eq!(program.state().got, sent([key(SHIFT, true)]));
    send(&mut route, &mut program, key(KEY, true));
    send(&mut route, &mut program, key(KEY, false));
    assert_eq!(
        program.state().got,
        sent([key(SHIFT, true), key(KEY, true), key(KEY, false)])
    );
    assert_eq!(program.state().closed, 0);
}

/// Text is selected, a right click opened the menu, and now somebody presses Ctrl+C. A "c" on its
/// own would replace the text.
#[test]
fn a_shortcut_that_closes_the_menu_does_not_arrive_in_part() {
    for modifier in 0xe0..=0xe7 {
        for (press, release) in [
            (key(KEY, true), key(KEY, false)),
            (button(1, true), button(1, false)),
            (pen(PEN_BUTTON_TIP), pen(0)),
        ] {
            let down = key(modifier, true);
            let up = key(modifier, false);
            // It ends with either of the two.
            for order in [[down, press, release, up], [down, press, up, release]] {
                let mut program = Program::default();
                let mut route = program.route();
                program.state().menu = true;
                for event in order {
                    send(&mut route, &mut program, event);
                }
                assert_eq!(program.state().asked_to_close, 1);
                // Without its buttons a pen only hovers.
                let hovers = matches!(release, Event::Pen { .. });
                let got = std::mem::take(&mut program.state().got);
                assert_eq!(got.len(), usize::from(hovers));
                assert!(!hovers || got == sent([release]));

                for event in order {
                    send(&mut route, &mut program, event);
                }
                assert_eq!(program.state().got, sent(order));
                assert_eq!(program.state().closed, 0);
            }
        }
    }
}

/// Shift+F10 opens it, and Shift is still down with the next key.
#[test]
fn a_press_closes_the_menu_while_a_modifier_is_held() {
    let mut program = Program::default();
    let mut route = program.route();
    send(&mut route, &mut program, key(SHIFT, true));
    program.state().menu = true;
    send(&mut route, &mut program, MOVE);
    send(&mut route, &mut program, key(KEY, true));
    assert_eq!(program.state().asked_to_close, 1);
    assert_eq!(program.state().got, sent([key(SHIFT, true)]));
}

#[test]
fn a_menu_that_opens_between_two_checks_counts_too() {
    let mut program = Program::default();
    let mut route = program.route();
    program.state().opens_late = true;
    send(&mut route, &mut program, MOVE);
    assert_eq!(program.state().asked_to_close, 0);
    program.state().menu = false;
    program.state().opens_late = true;
    send(&mut route, &mut program, key(KEY, true));
    assert_eq!(program.state().asked_to_close, 1);
    assert!(program.state().got.is_empty());
}

#[test]
fn a_program_that_hangs_gets_nothing_until_its_menu_is_gone() {
    let mut program = Program::default();
    let mut route = program.route();
    (program.state().menu, program.state().hangs) = (true, true);
    for asked in 1..=3 {
        send(&mut route, &mut program, key(KEY, true));
        send(&mut route, &mut program, key(KEY, false));
        assert_eq!(program.state().asked_to_close, asked);
    }
    assert!(program.state().got.is_empty());
    program.state().menu = false;
    send(&mut route, &mut program, key(KEY, true));
    assert_eq!(program.state().got, sent([key(KEY, true)]));
}

/// What no menu of the program explains still ends the route, as before.
#[test]
fn another_window_in_front_ends_the_route() {
    for held in [false, true] {
        let mut program = Program::default();
        let mut route = program.route();
        if held {
            send(&mut route, &mut program, key(SHIFT, true));
        }
        program.state().lost = true;
        let [press] = sent([key(KEY, true)]);
        assert_eq!(route.deliver(9, &mut program, press), Ok(false));
        assert_eq!(program.state().asked_to_close, 0);
        assert_eq!(route.status(9), Ok(false));
        assert_eq!(program.state().closed, 1);
    }
}
