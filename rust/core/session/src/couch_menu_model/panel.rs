//! Where everything on a page is: one geometry for drawing and for taps. All
//! lengths here are pixels of a 1080p picture; [`Layout::px`] turns them into
//! panel pixels.
use butterpollo_input_policy::couch_menu::{
    font::{Type, Weight},
    layout::{ALIGN, Layout, Rect},
};

use super::model::{Hint, Line, Tint, View, Widget};
use super::widgets::SWITCH;

/// From the panel's edge to a row's box, and from there to its content.
const EDGE: f32 = 14.;
const PAD: f32 = 18.;
/// The header: its top and height, and the space below it.
const TOP: f32 = 24.;
const HEAD: f32 = 40.;
const HEAD_GAP: f32 = 14.;
const ROW: f32 = 56.;
/// The space between two groups of rows.
const GROUP: f32 = 14.;
/// A message under the rows: the space above it, inside it and a line of it.
const BANNER_GAP: f32 = 12.;
const BANNER_PAD: f32 = 14.;
pub(super) const BANNER_LINE: f32 = 24.;
const BANNER_LINES: usize = 3;
/// From a banner's edge to its words, past the mark.
pub(super) const BANNER_TEXT: f32 = 38.;
/// The footer: the space above it, its height and the space below it.
const FOOT_GAP: f32 = 18.;
const FOOT: f32 = 28.;
const BOTTOM: f32 = 22.;
/// The least space around the panel.
const MARGIN: f32 = 16.;
/// The space between a label and what is on its right.
const GAP: f32 = 16.;
/// A slider's rail, and the least room for the number after it.
pub(super) const RAIL: f32 = 168.;
const NUMBER: f32 = 58.;
/// What a chevron takes beside a value, with the space between the two.
pub(super) const CHEVRON: f32 = 10.;
pub(super) const CHEVRON_GAP: f32 = 12.;

/// The menu's text styles at one size.
pub(super) struct Types {
    pub title: Type,
    pub label: Type,
    pub value: Type,
    pub note: Type,
    pub message: Type,
    pub key: Type,
}

impl Types {
    pub fn new(layout: &Layout) -> Self {
        // Whole pixels, so stems and baselines look alike in every row.
        let style = |weight, size: f32| Type::new(weight, (size * layout.unit).round());
        Self {
            title: style(Weight::Bold, 26.),
            label: style(Weight::Semibold, 20.),
            value: style(Weight::Regular, 20.),
            note: style(Weight::Regular, 15.),
            message: style(Weight::Regular, 17.),
            key: style(Weight::Semibold, 14.),
        }
    }
}

/// Where a stream position falls on the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Outside,
    Row(usize),
    /// On the panel, on no row.
    Panel,
}

/// One row on the panel.
#[derive(Clone, Debug)]
pub(super) struct Placed {
    /// Its index in [`View::rows`].
    pub index: usize,
    /// The box that takes the focus and taps: x, y, width, height.
    pub area: [i32; 4],
    pub label: String,
    /// The line under the label: the row's note, or why it is locked.
    pub note: Option<String>,
    pub value: String,
    /// The width of the value and its control.
    pub side: f32,
}

/// A message under the rows.
#[derive(Clone, Debug)]
pub(super) struct Banner {
    pub tint: Tint,
    pub area: [i32; 4],
    pub lines: Vec<String>,
}

/// A page laid out for a stream.
pub(super) struct Panel {
    pub view: View,
    pub layout: Layout,
    /// The panel in target pixels.
    pub rect: Rect,
    /// The same size in panel pixels.
    pub size: [i32; 2],
    /// The left and right edge of all content.
    pub content: [i32; 2],
    /// The header's middle and the footer's.
    pub header: f32,
    pub footer: f32,
    pub rows: Vec<Placed>,
    pub banner: Option<Banner>,
    /// The hints that fit the footer.
    pub hints: Vec<Hint>,
    /// The space after a key cap and between two hints.
    pub hint_gaps: [f32; 2],
    /// The scroll bar's track and thumb (top and height each), if rows are
    /// scrolled out.
    pub scroll: Option<[[i32; 2]; 2]>,
}

/// `value` rounded up to [`ALIGN`].
fn aligned(value: i32) -> i32 {
    (value as u32).next_multiple_of(ALIGN) as i32
}

/// The height around the rows without a message.
fn around(layout: &Layout) -> i32 {
    [TOP, HEAD, HEAD_GAP, FOOT_GAP, FOOT, BOTTOM]
        .map(|v| layout.px(v))
        .iter()
        .sum()
}

fn banner_height(layout: &Layout, lines: usize) -> i32 {
    2 * layout.px(BANNER_PAD) + lines as i32 * layout.px(BANNER_LINE)
}

/// The room for rows on the largest panel: always less the largest message,
/// so rows never move when one appears.
fn room(layout: &Layout) -> i32 {
    let message = layout.px(BANNER_GAP) + banner_height(layout, BANNER_LINES);
    let slack = ALIGN as i32 - 1;
    layout.stage()[1] - 2 * layout.px(MARGIN) - around(layout) - message - 2 * slack
}

/// The width of a row's value and its control, at most `most` for the value;
/// a value too wide for that is cut.
fn side(row: &Line, types: &Types, layout: &Layout, most: f32) -> (String, f32) {
    let u = layout.unit;
    let value = |around: f32| {
        let value = types.value.fit(&row.value, (most - around).max(0.));
        let width = types.value.width(&value);
        (value, width)
    };
    match row.widget {
        Widget::Switch(_) => (String::new(), SWITCH[0] * u),
        Widget::Link => (String::new(), CHEVRON * u),
        Widget::Text => value(0.),
        Widget::Choice { .. } => {
            let chevrons = 2. * (CHEVRON + CHEVRON_GAP) * u;
            let (value, width) = value(chevrons);
            (value, width + chevrons)
        }
        Widget::Slider { .. } => {
            let rail = (RAIL + GAP) * u;
            let (value, width) = value(rail);
            (value, width.max(NUMBER * u) + rail)
        }
    }
}

/// A key cap's width and height.
pub(super) fn cap(name: &str, types: &Types, layout: &Layout) -> [f32; 2] {
    let height = layout.px(FOOT - 2.) as f32;
    let width = types.key.width(name) + 16. * layout.unit;
    [width.round().max(height), height]
}

/// The hints for a footer of `room` pixels and their gaps: closer together
/// when they need it, and without the one that closes the menu when that is
/// not enough. Back leads out too.
fn fitting(hints: &[Hint], types: &Types, layout: &Layout, room: f32) -> (Vec<Hint>, [f32; 2]) {
    let width = |hint: &Hint, [small, _]: [f32; 2]| {
        let caps = hint
            .keys
            .iter()
            .map(|key| cap(key, types, layout)[0] + small);
        let between = if hint.together {
            hint.keys.len().saturating_sub(1) as f32 * (types.note.width("+") + small)
        } else {
            0.
        };
        caps.sum::<f32>() + between + types.note.width(&hint.action)
    };
    let [wide, tight] = [[8., 22.], [6., 14.]].map(|gaps| gaps.map(|v| layout.px(v) as f32));
    let without: Vec<Hint> = hints.iter().filter(|h| !h.together).cloned().collect();
    for shown in [hints, without.as_slice()] {
        for gaps in [wide, tight] {
            let between = shown.len().saturating_sub(1) as f32 * gaps[1];
            let all: f32 = shown.iter().map(|hint| width(hint, gaps)).sum();
            if all + between <= room {
                return (shown.to_vec(), gaps);
            }
        }
    }
    (without, tight)
}

impl Panel {
    /// The rows a page shows when not all fit, and what PageUp and PageDown
    /// move by.
    pub fn rows_per_page(layout: &Layout) -> usize {
        (room(layout) / layout.px(ROW)).clamp(1, 12) as usize
    }
    pub fn new(view: View, layout: &Layout) -> Self {
        let px = |v| layout.px(v);
        let types = Types::new(layout);
        let u = layout.unit;
        let width = layout.width();
        let edge = px(EDGE);
        let content = [edge + px(PAD), width - edge - px(PAD)];
        let inner = (content[1] - content[0]) as f32;

        let top = px(TOP) + px(HEAD) + px(HEAD_GAP);
        let row_height = px(ROW);
        let gaps = view.rows.windows(2).filter(|w| w[0].group != w[1].group);
        let all = view.rows.len() as i32 * row_height + gaps.count() as i32 * px(GROUP);
        // Rows that do not all fit scroll by whole rows without group gaps,
        // so a page is filled exactly; the focus stays in view.
        let scrolls = all > room(layout);
        let shown = if scrolls {
            Self::rows_per_page(layout)
        } else {
            view.rows.len()
        };
        let first = (view.focus + 1).saturating_sub(shown);
        let mut y = top;
        let mut overflow = None;
        let mut rows: Vec<Placed> = Vec::with_capacity(shown);
        for (index, row) in view.rows.iter().enumerate().skip(first).take(shown) {
            if !scrolls && index > first && view.rows[index - 1].group != row.group {
                y += px(GROUP);
            }
            let focused = index == view.focus;
            // A long value gives way to the label, but only up to half.
            let label = types.label.width(&row.label);
            let most = inner - label.min(inner * 0.45) - GAP * u;
            let (value, side) = side(row, &types, layout, most);
            let room = if side > 0. {
                inner - side - GAP * u
            } else {
                inner
            };
            let fitted = types.label.fit(&row.label, room);
            let reason = row.locked.as_ref().filter(|_| focused);
            let note = match reason {
                Some(reason) if types.note.width(reason) <= room => Some(reason.clone()),
                Some(reason) => {
                    overflow = Some(reason.clone());
                    row.note.clone()
                }
                None => row.note.clone(),
            };
            if focused && fitted != row.label && overflow.is_none() {
                overflow = Some(row.label.clone());
            }
            rows.push(Placed {
                index,
                area: [edge, y, width - 2 * edge, row_height],
                label: fitted,
                note: note.map(|note| types.note.fit(&note, room)),
                value,
                side,
            });
            y += row_height;
        }
        let bottom = y;
        let scroll = scrolls.then(|| {
            let track = bottom - top;
            let part = |rows: usize| track * rows as i32 / view.rows.len() as i32;
            [[top, track], [top + part(first), part(shown)]]
        });

        let message = view
            .message
            .clone()
            .or(overflow.map(|text| (Tint::Info, text)));
        let banner = message.map(|(tint, text)| {
            let room = (width - 2 * edge) as f32 - (BANNER_TEXT + PAD) * u;
            let lines = types.message.wrap(&text, room, BANNER_LINES);
            let height = banner_height(layout, lines.len());
            Banner {
                tint,
                area: [edge, bottom + px(BANNER_GAP), width - 2 * edge, height],
                lines,
            }
        });

        // The top stays where it is without a message, unless the largest one
        // would then leave the stream.
        let height = |message: i32| aligned(around(layout) + bottom - top + message);
        let message = |lines| px(BANNER_GAP) + banner_height(layout, lines);
        let stage = layout.stage();
        let align = ALIGN as i32;
        let place = |free: i32| free.max(0) / align * align;
        let y = place((stage[1] - height(0)) / 2)
            .min(place(stage[1] - height(message(BANNER_LINES)) - px(MARGIN)));
        let content_height = banner
            .as_ref()
            .map_or(0, |banner| message(banner.lines.len()));
        let size = [width, height(content_height)];
        // What rounding up to the alignment adds goes around the footer.
        let slack = size[1] - (around(layout) + bottom - top + content_height);
        let footer = size[1] - px(BOTTOM) - slack / 2 - px(FOOT);
        let (hints, hint_gaps) = fitting(&view.hints, &types, layout, inner);
        let origin = [place((stage[0] - width) / 2), y];
        Self {
            rect: Rect {
                origin: origin.map(|v| v as u32 * layout.scale),
                size: size.map(|v| v as u32 * layout.scale),
            },
            size,
            content,
            header: px(TOP) as f32 + px(HEAD) as f32 / 2.,
            footer: footer as f32 + px(FOOT) as f32 / 2.,
            rows,
            banner,
            hints,
            hint_gaps,
            scroll,
            view,
            layout: *layout,
        }
    }
    /// What a stream position (`0..=1` on each axis) hits.
    pub fn hit(&self, at: [f32; 2]) -> Hit {
        let [x, y] = [0, 1].map(|i| {
            let target = at[i] * self.layout.target[i] as f32 - self.rect.origin[i] as f32;
            target / self.layout.scale as f32
        });
        let within = |[left, top, w, h]: [i32; 4]| {
            (left as f32..(left + w) as f32).contains(&x)
                && (top as f32..(top + h) as f32).contains(&y)
        };
        if !within([0, 0, self.size[0], self.size[1]]) {
            return Hit::Outside;
        }
        let row = self.rows.iter().find(|row| within(row.area));
        row.map_or(Hit::Panel, |row| Hit::Row(row.index))
    }
}
