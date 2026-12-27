//! A finger that comes down on what still coasts after a flick stops it and presses nothing, as
//! everywhere on a phone. egui stops the page too, but takes the finger's release for a click on
//! whatever was under it.

use egui::{Context, Event, LayerId, PointerButton, Pos2, RawInput, Rect, Ui, Vec2, vec2};

#[derive(Default)]
struct Coast {
    /// What still coasted when the last pass drew it.
    moving: Vec<(LayerId, Rect)>,
    /// Where a press landed on one of them, in the pass it did.
    landed: Option<(LayerId, Pos2)>,
    /// egui's own longest click, kept while the press that landed there can be none.
    click: Option<f64>,
}

impl egui::Plugin for Coast {
    fn debug_name(&self) -> &'static str {
        "nightjar-coast"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        let moving = std::mem::take(&mut self.moving);
        self.landed = None;
        for event in &input.events {
            let Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                ..
            } = event
            else {
                continue;
            };
            // The bars float over the page in layers of their own, and go on taking taps.
            self.landed = ctx
                .layer_id_at(*pos)
                .filter(|top| moving.iter().any(|(l, r)| l == top && r.contains(*pos)))
                .map(|layer| (layer, *pos));
            if self.landed.is_some() == self.click.is_some() {
                continue;
            }
            ctx.options_mut(|options| {
                let longest = &mut options.input_options.max_click_duration;
                if let Some(usual) = self.click.take() {
                    *longest = usual;
                } else {
                    // Less than no time: not even a press let go of at once is a click.
                    self.click = Some(std::mem::replace(longest, -1.0));
                }
            });
        }
    }
}

/// Call after each pass of a scroll area a finger can flick.
pub(super) fn note<R>(ui: &Ui, list: &egui::scroll_area::ScrollAreaOutput<R>) {
    if list.state.velocity() != Vec2::ZERO {
        let area = (ui.layer_id(), list.inner_rect);
        let coast = ui.ctx().plugin_or_default::<Coast>();
        coast.lock().moving.push(area);
    }
}

/// Call last in the content of an area that scrolls down and holds others that scroll sideways: a
/// finger that lands on one of those holds only that one, and the page would coast on.
pub(super) fn stop_under_finger(ui: &Ui) {
    let landed = ui
        .ctx()
        .plugin_opt::<Coast>()
        .and_then(|coast| coast.lock().landed);
    if landed.is_some_and(|(layer, at)| layer == ui.layer_id() && ui.clip_rect().contains(at)) {
        // Being sent anywhere ends an area's coasting. This is where it already is.
        let here = vec2(0.0, 0.01);
        ui.scroll_with_delta_animation(here, egui::style::ScrollAnimation::none());
    }
}
