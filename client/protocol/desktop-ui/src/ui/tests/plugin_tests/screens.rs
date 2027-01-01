//! Showcase's Home on an upright phone: one swipe goes from the stage and its row to all games, and one back.
use super::walking::{at, focus, go, keys, rest};
use super::*;

const PHONES: [[f32; 2]; 4] = [[375., 812.], [402., 874.], [412., 915.], [440., 956.]];

fn phone(size: [f32; 2]) -> Frames {
    let mut f = keys("phone", size, "showcase", "en", false);
    let mut context = crate::ui::safe_area::mobile_context(&f.ctx);
    (context.touch_device, context.finger) = (true, true);
    crate::ui::safe_area::set_mobile_context(&f.ctx, context);
    f.l.favourites.clear();
    // egui scrolls under a finger once it has seen one.
    let touch = |phase| egui::Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(0),
        phase,
        pos: Pos2::ZERO,
        force: None,
    };
    f.frame(vec![
        touch(egui::TouchPhase::Start),
        touch(egui::TouchPhase::End),
    ]);
    f.settle();
    rest(&mut f);
    assert_eq!(f.l.page_scrolled, 0.0);
    f
}

fn finger(pos: Pos2, pressed: bool) -> Vec<egui::Event> {
    let button = egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut events = vec![egui::Event::PointerMoved(pos), button];
    if !pressed {
        events.push(egui::Event::PointerGone);
    }
    events
}

/// A finger that moves `by` in `steps`, each as long as a phone's frame, and lifts. Where the page was after each.
fn swipe(f: &mut Frames, by: f32, steps: usize) -> Vec<f32> {
    // Over the page and not on the bar at its foot.
    let from = pos2(
        f.size.x / 2.0,
        if by < 0.0 { 0.75 } else { 0.25 } * f.size.y,
    );
    let mut way = Vec::new();
    f.frame(finger(from, true));
    for n in 1..=steps {
        f.time -= 0.034;
        let to = from + vec2(0.0, by * n as f32 / steps as f32);
        f.frame(vec![egui::Event::PointerMoved(to)]);
        way.push(f.l.page_scrolled);
    }
    f.time -= 0.034;
    f.frame(finger(from + vec2(0.0, by), false));
    way
}

/// Lets the page come to rest. Where it was on the way.
fn rests(f: &mut Frames) -> Vec<f32> {
    let way = (0..200)
        .map(|_| {
            f.time -= 0.034;
            f.frame(Vec::new());
            f.l.page_scrolled
        })
        .collect();
    rest(f);
    way
}

fn heading(f: &Frames) -> Option<f32> {
    let bottom = frame::page_rect(&f.ctx).bottom();
    f.placed
        .iter()
        .filter(|(text, ..)| text == "All games")
        .map(|(_, rect, _)| rect.center().y)
        .find(|y| (0.0..bottom).contains(y))
}

/// The second screen: how far down the page it is.
fn second(f: &mut Frames) -> f32 {
    swipe(f, -250.0, 6);
    rests(f);
    f.l.page_scrolled
}

#[test]
fn plugin_one_swipe_goes_to_all_games_and_one_back() {
    for size in PHONES {
        let mut f = phone(size);
        let down = second(&mut f);
        let page = frame::page_rect(&f.ctx).height();
        assert!((down - page).abs() < 1.0, "{size:?}: {down} of {page}");
        let y = heading(&f).expect("the heading");
        assert!(y < 0.25 * page, "{size:?}: the heading stands at {y}");
        swipe(&mut f, 250.0, 6);
        rests(&mut f);
        assert_eq!(f.l.page_scrolled, 0.0, "{size:?}");
    }
}

/// However far or fast the finger goes, the first swipe ends at the top of the games.
#[test]
fn plugin_a_long_swipe_stops_at_the_top_of_all_games() {
    let mut f = phone(PHONES[1]);
    let down = second(&mut f);
    swipe(&mut f, 250.0, 6);
    rests(&mut f);
    for steps in [3, 12] {
        let mut way = swipe(&mut f, -860.0, steps);
        way.extend(rests(&mut f));
        let most = way.iter().copied().fold(0.0, f32::max);
        assert!(most <= down + 0.5, "{steps} steps: {most} past {down}");
        assert!((f.l.page_scrolled - down).abs() < 0.5);
        swipe(&mut f, 250.0, 6);
        rests(&mut f);
    }
}

#[test]
fn plugin_a_small_slow_move_goes_back_where_it_came_from() {
    let mut f = phone(PHONES[1]);
    let slow = |f: &mut Frames, by: f32| {
        swipe(f, by, 40);
        rests(f);
        f.l.page_scrolled
    };
    assert_eq!(slow(&mut f, -60.0), 0.0);
    let down = second(&mut f);
    assert!((slow(&mut f, 60.0) - down).abs() < 0.5);
}

/// A flick up through the games stops at their top. The next one goes back.
#[test]
fn plugin_a_flick_through_all_games_does_not_leave_them() {
    let mut f = phone(PHONES[1]);
    let down = second(&mut f);
    swipe(&mut f, -300.0, 8);
    rests(&mut f);
    let deep = f.l.page_scrolled;
    assert!(deep > down + 200.0, "the games scroll on: {deep}");
    for by in [200.0, 800.0] {
        let mut way = Vec::new();
        while f.l.page_scrolled > down + 0.5 {
            way.extend(swipe(&mut f, by, 3));
            way.extend(rests(&mut f));
            assert!(way.len() < 5000, "it comes to the top");
        }
        let least = way.iter().copied().fold(f32::MAX, f32::min);
        assert!(least >= down - 0.5, "{by}: {least} over {down}");
        assert!((f.l.page_scrolled - down).abs() < 0.5);
        swipe(&mut f, -300.0, 8);
        rests(&mut f);
    }
}

#[test]
fn plugin_the_lines_between_the_screens_take_a_tap() {
    for size in PHONES {
        let mut f = phone(size);
        let mut tap = |name: &str| {
            let id = Id::unique(("home-screen", name));
            let place = f.ctx.read_response(id).expect("the line").rect;
            assert!(frame::page_rect(&f.ctx).contains_rect(place), "{size:?}");
            f.click_at(place.center(), egui::PointerButton::Primary);
            rests(&mut f);
            f.l.page_scrolled
        };
        assert!(tap("All games") > 0.5 * size[1], "{size:?}");
        assert_eq!(tap("Your games"), 0.0, "{size:?}");
    }
}

/// A controller on a phone: down into the games, whose screen comes whole, and up again.
#[test]
fn plugin_keys_take_the_screen_along() {
    let mut f = phone(PHONES[1]);
    let down = second(&mut f);
    swipe(&mut f, 250.0, 6);
    rests(&mut f);
    focus(&mut f, "hero-play");
    let grid = |key: &str| key.starts_with("row:library:game:");
    go(&mut f, Key::ArrowDown, 3, grid);
    rests(&mut f);
    assert!(grid(&at(&f)));
    assert!(
        (f.l.page_scrolled - down).abs() < 0.5,
        "{}",
        f.l.page_scrolled
    );
    go(&mut f, Key::ArrowUp, 3, |key| key == "hero-play");
    rests(&mut f);
    assert_eq!(f.l.page_scrolled, 0.0);
}

/// Only a finger on an upright phone gets them, only in Showcase's grid.
#[test]
fn plugin_everything_else_stays_one_page() {
    let upright = PHONES[1];
    for (form, size, look, touch, layout) in [
        ("tv", [960., 540.], "showcase", false, HomeLayout::Grid),
        (
            "desktop",
            [1280., 800.],
            "showcase",
            false,
            HomeLayout::Grid,
        ),
        ("phone", upright, "showcase", false, HomeLayout::Grid),
        (
            "phone-side",
            [874., 402.],
            "showcase",
            true,
            HomeLayout::Grid,
        ),
        ("phone", upright, "showcase", true, HomeLayout::Rows),
        ("phone", upright, "showcase", true, HomeLayout::List),
        ("phone", upright, "pebble", true, HomeLayout::Grid),
    ] {
        let mut f = keys(form, size, look, "en", false);
        if touch {
            let mut context = crate::ui::safe_area::mobile_context(&f.ctx);
            (context.touch_device, context.finger) = (true, true);
            crate::ui::safe_area::set_mobile_context(&f.ctx, context);
        }
        let mut view = f.l.home_view();
        view.layout = layout;
        f.l.change_view(view, &mut Vec::new());
        f.settle();
        rest(&mut f);
        assert_eq!(f.l.home_layout(), layout);
        let line = Id::unique(("home-screen", "All games"));
        let what = format!("{form} {look} {touch} {layout:?}");
        assert!(f.ctx.read_response(line).is_none(), "{what}");
    }
}

/// The focus a page gives a controller to start from is not the finger's: Play keeps its word, whatever button has it.
#[test]
fn plugin_under_a_finger_only_play_has_its_word() {
    let mut f = phone(PHONES[3]);
    f.l.restore_key = Some("hero-options".into());
    f.settle();
    rest(&mut f);
    assert_eq!(at(&f), "hero-options");
    assert!(!says(&f, "Options"));
    assert!(says(&f, "Play") || says(&f, "Resume"));
}

/// The row stands over the line to all games, and that over the destinations, on a phone of any size.
#[test]
fn plugin_the_line_to_all_games_has_its_room() {
    for size in PHONES {
        let f = phone(size);
        let line = Id::unique(("home-screen", "All games"));
        let line = f.ctx.read_response(line).expect("the line").rect;
        assert!(line.height() >= 28.0, "{size:?}: {line:?}");
    }
}

fn says(f: &Frames, word: &str) -> bool {
    f.drawn.iter().any(|text| text == word)
}
