//! On an upright phone Showcase's Home is two screens: the stage with its row, and all games. A finger goes from one to the
//! other with one swipe, and the page rests on either, never between the two.
use super::*;

/// The least height of the line that leads on at the foot of the first screen.
const LINE_LEAST: f32 = 28.0;
/// Past this part of the way a finger that lifts slowly goes on, before it goes back.
const TURNS: f32 = 0.18;
/// A finger that lifts faster than this, in points a second, goes where it was moving.
const FLICK: f32 = 300.0;
/// How long the page takes from one to the other.
const GLIDE_SECONDS: f32 = 0.32;

/// The page on its way to one of its screens.
#[derive(Clone, Copy, Debug)]
struct Glide {
    from: f32,
    to: f32,
    start: f64,
    /// It is there, and the next frame keeps it there: a flick ends one frame after the page is sent anywhere.
    there: bool,
}

#[derive(Debug, Default)]
pub(in crate::ui) struct Screens {
    /// Where the second one starts on the page. None while Home is one page.
    split: Option<f32>,
    /// The page rests on the second one, or is on its way there.
    second: bool,
    /// Where the page was when the finger on it came down.
    from: Option<f32>,
    /// A flick through the games still moves the page.
    coasts: bool,
    /// Where the page was in the last frame.
    last: f32,
    /// A line that leads to the other screen was pressed.
    turn: Option<bool>,
    glide: Option<Glide>,
    /// Where the page is to be in the next frame.
    sent: Option<f32>,
}

impl Screens {
    pub(super) fn sent(&mut self) -> ToTop {
        self.sent.take().map_or(ToTop::No, ToTop::At)
    }
}

impl Launcher {
    /// Whether all games, which would start at `ui`'s cursor, can be a screen of their own.
    pub(super) fn two_screens(&self, ui: &Ui) -> bool {
        Form::of(ui.ctx()) == Form::Phone
            && safe_area::is_touch_device(ui.ctx())
            && left_over(ui) >= 0.0
    }

    /// Ends the first screen, with a line to the second, which starts under it with one back.
    pub(super) fn split_screens(&mut self, ui: &mut Ui, count: usize) {
        let room = left_over(ui);
        let line = room.min(shelves::HEAD_H);
        if line >= LINE_LEAST {
            ui.add_space(room - line);
            if lead(ui, line, Icon::Up, tr("All games"), Some(count)) {
                self.screens.turn = Some(true);
            }
        } else {
            ui.add_space(room);
        }
        self.screens.split = Some(ui.cursor().top() - ui.max_rect().top());
        ui.add_space(frame::page_top(ui.ctx()) - ui.ctx().content_rect().top());
        let yours = tr(nightjar_desktop_config::plugin_text::YOURS);
        if lead(ui, shelves::HEAD_H, Icon::Down, yours, None) {
            self.screens.turn = Some(false);
        }
    }

    /// Call after Home's page has scrolled: it comes to rest on one of its screens.
    pub(super) fn rest_on_screen(&mut self, ctx: &egui::Context) {
        let screens = &mut self.screens;
        let split = screens.split.take();
        let Some(split) = split.filter(|_| self.page_to_top == ToTop::No) else {
            *screens = Screens::default();
            return;
        };
        let at = self.page_scrolled;
        let (now, pressed, down, speed) = ctx.input(|i| {
            let p = &i.pointer;
            let speed = -p.velocity().y;
            (i.time, p.primary_pressed(), p.primary_down(), speed)
        });
        let moves = (at - std::mem::replace(&mut screens.last, at)).abs() > 0.01;
        let between = at > 0.5 && at < split - 0.5;
        let to = |second: bool| if second { split } else { 0.0 };
        let glide = |to: f32| Glide {
            from: at,
            to,
            start: now,
            there: false,
        };
        if pressed || down && screens.from.is_none() {
            (screens.from, screens.coasts, screens.glide) = (Some(at), false, None);
        }
        let from = if down {
            screens.from
        } else {
            screens.from.take()
        };
        // From the first screen no further than to the second, and out of the games no further than to their top.
        let past = from.is_some_and(|from| {
            from < split - 0.5 && at > split - 0.5 || from > split + 0.5 && at < split + 0.5
        });
        if let Some(second) = screens.turn.take() {
            (screens.second, screens.coasts) = (second, false);
            screens.glide = Some(glide(to(second)));
        } else if past || between && screens.coasts {
            (screens.second, screens.coasts) = (true, false);
            screens.glide = Some(Glide {
                from: split,
                ..glide(split)
            });
        } else if !down && screens.glide.is_none() {
            if !between {
                screens.second = at >= split - 0.5;
                screens.coasts = at > split + 0.5 && (from.is_some() || screens.coasts && moves);
            } else if let Some(from) = from {
                if speed.abs() > FLICK {
                    screens.second = speed > 0.0;
                } else if (at - from).abs() > TURNS * split {
                    screens.second = at > from;
                }
                screens.glide = Some(glide(to(screens.second)));
            } else if moves {
                ctx.request_repaint();
            } else {
                // Keys, a wheel or a window of another size left it here.
                screens.second ^= (at - to(screens.second)).abs() > TURNS * split;
                screens.glide = Some(glide(to(screens.second)));
            }
        }
        let Some(glide) = &mut screens.glide else {
            return;
        };
        let t = ((now - glide.start) as f32 / GLIDE_SECONDS).min(1.0);
        let arrived = t >= 1.0 || glide.from == glide.to || !spring::motion(ctx);
        let at = if arrived {
            glide.to
        } else {
            egui::lerp(glide.from..=glide.to, 1.0 - (1.0 - t).powi(3))
        };
        if arrived && std::mem::replace(&mut glide.there, true) {
            screens.glide = None;
        }
        screens.last = at;
        self.page_scrolled = at;
        screens.sent = Some(at);
        ctx.request_repaint();
    }
}

/// What the first screen has under what was drawn in `ui` so far.
fn left_over(ui: &Ui) -> f32 {
    frame::page_rect(ui.ctx()).height() - (ui.cursor().top() - ui.max_rect().top())
}

/// A line that leads to the other screen, for a finger: keys go from game to game. True when it was pressed.
fn lead(ui: &mut Ui, height: f32, icon: Icon, name: &str, count: Option<usize>) -> bool {
    const CHEVRON: f32 = 18.0;
    const GAP: f32 = 6.0;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let quiet = *ON_SURFACE_VARIANT;
    let words = count.map_or_else(|| name.to_owned(), |count| format!("{name}  {count}"));
    let painter = ui.painter();
    let words = painter.layout_no_wrap(words, semibold(t::TYPE_SUB_SIZE), quiet);
    let size = vec2(CHEVRON + GAP + words.size().x, height);
    let place = Rect::from_center_size(row.center(), size);
    let chevron = Rect::from_center_size(
        pos2(place.left() + CHEVRON / 2.0, place.center().y),
        Vec2::splat(CHEVRON),
    );
    painter.extend(icons::shapes(icon, chevron, quiet));
    let at = pos2(
        chevron.right() + GAP,
        place.center().y - words.size().y / 2.0,
    );
    painter.galley(at, words, quiet);
    let id = Id::unique(("home-screen", name));
    let press = ui.interact(place.expand2(vec2(24.0, 0.0)), id, Sense::CLICK);
    press.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    press.clicked()
}
