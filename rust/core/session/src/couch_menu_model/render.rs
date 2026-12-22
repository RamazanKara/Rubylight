//! Draws a page into the panel the encoder composites
//! (`docs/couch-menu-design.md` section 6.5), at the size the viewer sees.
//! [`super::panel`] says where everything is and [`super::theme`] holds the
//! colours.
use butterpollo_input_policy::couch_menu::{Frame, Layout, font::Type};

use super::model::{Line, Menu, Snapshot, Tint, Widget};
use super::panel::{
    BANNER_LINE, BANNER_TEXT, CHEVRON, CHEVRON_GAP, Panel, Placed, RAIL, Types, cap,
};
use super::theme::{
    DANGER, DANGER_SOFT, FOCUS, INK, INK_2, KEYCAP, MUTED, OUTLINE, QUIET, ROW_FOCUS, Rgb, WARN,
    WARN_SOFT,
};
use super::widgets::{self, Canvas, Tone};

/// Draws `menu`'s current page for `snap`, centred on `layout`'s stream.
pub fn render(menu: &Menu, snap: &Snapshot, layout: &Layout) -> Frame {
    let panel = Panel::new(menu.view(snap), layout);
    let mut pen = Pen {
        canvas: Canvas::panel(panel.size, layout.unit),
        types: Types::new(layout),
        u: layout.unit,
        content: panel.content.map(|v| v as f32),
    };
    pen.header(&panel);
    for row in &panel.rows {
        let ground = match row.index {
            index if index == panel.view.focus => Ground::Focus,
            index if Some(index) == panel.view.hover => Ground::Hover,
            _ => Ground::Panel,
        };
        pen.row(row, &panel.view.rows[row.index], ground);
    }
    pen.scroll_bar(&panel);
    pen.banner(&panel);
    pen.footer(&panel);
    Frame {
        origin: panel.rect.origin,
        size: panel.rect.size,
        target: layout.target,
        scale: layout.scale,
        rgba: pen.canvas.rgba.into(),
    }
}

/// The baseline that centres capitals on `middle`.
fn baseline(style: Type, middle: f32) -> f32 {
    // Figtree's capitals are 0.7 em tall.
    (middle + 0.35 * style.px).round()
}

/// What a row stands on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ground {
    Panel,
    /// The mouse is over it.
    Hover,
    Focus,
}

struct Pen {
    canvas: Canvas,
    types: Types,
    u: f32,
    content: [f32; 2],
}

impl Pen {
    fn header(&mut self, panel: &Panel) {
        let [left, right] = self.content;
        let gem = (30. * self.u).round();
        let top = (panel.header - gem / 2.).round();
        widgets::gem(&mut self.canvas, [left, top], gem);
        let title = left + gem + (12. * self.u).round();
        let line = baseline(self.types.title, panel.header);
        let style = self.types.title;
        let words = style.fit(&panel.view.title, right - title);
        self.canvas.text(&words, style, [title, line], INK);

        // Whole facts that fit beside the title, on its baseline.
        let start = title + style.width(&words) + 24. * self.u;
        let style = self.types.note;
        let mut facts = panel.view.info.as_str();
        while style.width(facts) > right - start {
            match facts.rsplit_once(" · ") {
                Some((kept, _)) => facts = kept,
                None => break,
            }
        }
        let facts = style.fit(facts, right - start);
        let x = right - style.width(&facts);
        self.canvas.text(&facts, style, [x, line], MUTED);
    }

    fn row(&mut self, placed: &Placed, row: &Line, ground: Ground) {
        let u = self.u;
        let [x, y, w, h] = placed.area.map(|v| v as f32);
        let focused = ground == Ground::Focus;
        match ground {
            Ground::Panel => {}
            Ground::Hover => self.canvas.rounded([x, y, w, h], 12. * u, QUIET),
            Ground::Focus => {
                let ring = (2. * u).round().max(2.);
                self.canvas
                    .outlined([x, y, w, h], 12. * u, ring, FOCUS, ROW_FOCUS);
            }
        }
        let tone = match (&row.locked, focused) {
            (Some(_), _) => Tone::Locked,
            (None, true) => Tone::Focused,
            (None, false) => Tone::Normal,
        };
        let label = match (tone, focused) {
            (Tone::Locked, false) => MUTED,
            (Tone::Locked, true) => INK_2,
            _ if row.danger => DANGER,
            (_, true) => INK,
            (_, false) => INK_2,
        };
        let middle = y + h / 2.;
        let [left, _] = self.content;
        let style = self.types.label;
        match &placed.note {
            None => {
                let at = [left, baseline(style, middle)];
                self.canvas.text(&placed.label, style, at, label);
            }
            Some(note) => {
                let at = [left, (middle - 3. * u).round()];
                self.canvas.text(&placed.label, style, at, label);
                let at = [left, (middle + 17. * u).round()];
                self.canvas.text(note, self.types.note, at, MUTED);
            }
        }
        self.value(placed, row, tone, middle);
    }

    /// A row's right side: its value and control, ending at the content edge.
    fn value(&mut self, placed: &Placed, row: &Line, tone: Tone, middle: f32) {
        let u = self.u;
        let right = self.content[1];
        let left = right - placed.side;
        let style = self.types.value;
        let line = baseline(style, middle);
        let ink = if tone == Tone::Focused { INK_2 } else { MUTED };
        let width = style.width(&placed.value);
        let half = CHEVRON * u / 2.;
        match row.widget {
            Widget::Switch(on) => {
                widgets::switch(&mut self.canvas, left.round(), middle, u, on, tone);
            }
            Widget::Slider { value, min, max } => {
                let span = max.saturating_sub(min).max(1) as f32;
                let fraction = value.saturating_sub(min) as f32 / span;
                let rail = [left.round(), (RAIL * u).round()];
                widgets::slider(&mut self.canvas, rail, middle, u, fraction, tone);
                self.canvas
                    .text(&placed.value, style, [right - width, line], ink);
            }
            Widget::Choice { back, forward } => {
                let colour = |on: bool| if on { ink } else { OUTLINE };
                let start = left + (CHEVRON + CHEVRON_GAP) * u;
                self.canvas.text(&placed.value, style, [start, line], ink);
                // The one at an end of the list is dim, so values line up.
                for (x, right, on) in [(left + half, false, back), (right - half, true, forward)] {
                    widgets::chevron(&mut self.canvas, [x, middle], u, right, colour(on));
                }
            }
            Widget::Link => {
                widgets::chevron(&mut self.canvas, [right - half, middle], u, true, ink);
            }
            Widget::Text => {
                self.canvas
                    .text(&placed.value, style, [right - width, line], ink);
            }
        }
    }

    fn scroll_bar(&mut self, panel: &Panel) {
        let Some([_, [top, height]]) = panel.scroll else {
            return;
        };
        let width = (4. * self.u).round().max(2.);
        let x = panel.size[0] as f32 - (5. * self.u).round() - width;
        let thumb = [x, top as f32, width, height as f32];
        self.canvas.rounded(thumb, width / 2., OUTLINE);
    }

    fn banner(&mut self, panel: &Panel) {
        let Some(banner) = &panel.banner else {
            return;
        };
        let u = self.u;
        let (ground, mark): (Rgb, Rgb) = match banner.tint {
            Tint::Confirm => (WARN_SOFT, WARN),
            Tint::Error => (DANGER_SOFT, DANGER),
            Tint::Info => (QUIET, MUTED),
        };
        let [x, y, w, h] = banner.area.map(|v| v as f32);
        self.canvas.rounded([x, y, w, h], 12. * u, ground);
        let step = (BANNER_LINE * u).round();
        let first = y + (h - step * banner.lines.len() as f32) / 2. + step / 2.;
        let dot = [self.content[0] + 4. * u, first];
        self.canvas.circle(dot, 4. * u, mark);
        let style = self.types.message;
        for (index, line) in banner.lines.iter().enumerate() {
            let at = [
                x + BANNER_TEXT * u,
                baseline(style, first + index as f32 * step),
            ];
            self.canvas.text(line, style, at, INK);
        }
    }

    /// The key hints: a cap for each key, "+" between keys held together, and
    /// what they do.
    fn footer(&mut self, panel: &Panel) {
        let middle = panel.footer;
        let [small, large] = panel.hint_gaps;
        let (note, key) = (self.types.note, self.types.key);
        let words = baseline(note, middle);
        let mut x = self.content[0];
        for hint in &panel.hints {
            for (index, name) in hint.keys.iter().enumerate() {
                if hint.together && index > 0 {
                    self.canvas.text("+", note, [x, words], MUTED);
                    x += note.width("+") + small;
                }
                let [width, height] = cap(name, &self.types, &panel.layout);
                let area = [x, (middle - height / 2.).round(), width, height];
                self.canvas.rounded(area, 6. * self.u, KEYCAP);
                let start = x + (width - key.width(name)) / 2.;
                self.canvas
                    .text(name, key, [start, baseline(key, middle)], INK_2);
                x += width + small;
            }
            self.canvas.text(&hint.action, note, [x, words], MUTED);
            x += note.width(&hint.action) + large;
        }
    }
}

#[cfg(test)]
mod tests;
