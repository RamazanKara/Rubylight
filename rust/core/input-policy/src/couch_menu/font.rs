//! The menu's text: Figtree in three weights (SIL Open Font License 1.1,
//! `rust/web/public/licenses/Figtree-OFL.txt`), the static cuts Nightjar
//! ships, drawn at any size as anti-aliased coverage. `ttf-parser` reads the
//! outlines and the kerning, `ab_glyph_rasterizer` fills them.
use std::sync::OnceLock;

use ab_glyph_rasterizer::{Point, Rasterizer, point};
use ttf_parser::{
    Face, GlyphId, OutlineBuilder, Tag,
    gpos::{PairAdjustment, PositioningSubtable},
};

const FILES: [&[u8]; 3] = [
    include_bytes!("../../../../../client/protocol/desktop/assets/Figtree-400.ttf"),
    include_bytes!("../../../../../client/protocol/desktop/assets/Figtree-600.ttf"),
    include_bytes!("../../../../../client/protocol/desktop/assets/Figtree-700.ttf"),
];
/// Takes no room and draws nothing; the font has no glyph for it.
const SOFT_HYPHEN: char = '\u{ad}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Semibold,
    Bold,
}

/// A text style: the weight and the em size in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub weight: Weight,
    pub px: f32,
}

fn faces() -> &'static [Face<'static>; 3] {
    static FACES: OnceLock<[Face<'static>; 3]> = OnceLock::new();
    FACES.get_or_init(|| FILES.map(|file| Face::parse(file, 0).expect("the embedded Figtree")))
}

/// Whether every weight can draw `c`: all of Latin-1 and common punctuation.
pub fn has(c: char) -> bool {
    c == SOFT_HYPHEN
        || (!c.is_control() && faces().iter().all(|face| face.glyph_index(c).is_some()))
}

/// The first character of `text` the menu cannot draw.
pub fn uncovered(text: &str) -> Option<char> {
    text.chars().find(|c| !has(*c))
}

/// The pair's kerning in font units: in each `kern` lookup the first subtable
/// that knows the pair decides.
fn kerning(face: &Face, left: GlyphId, right: GlyphId) -> i32 {
    let Some(gpos) = face.tables().gpos else {
        return 0;
    };
    let Some(feature) = gpos.features.find(Tag::from_bytes(b"kern")) else {
        return 0;
    };
    let pair = |table: PositioningSubtable| -> Option<i32> {
        let PositioningSubtable::Pair(pair) = table else {
            return None;
        };
        let index = pair.coverage().get(left)?;
        let (value, _) = match pair {
            PairAdjustment::Format1 { sets, .. } => sets.get(index)?.get(right)?,
            PairAdjustment::Format2 {
                classes, matrix, ..
            } => matrix.get((classes.0.get(left), classes.1.get(right)))?,
        };
        Some(value.x_advance.into())
    };
    feature
        .lookup_indices
        .into_iter()
        .filter_map(|index| gpos.lookups.get(index))
        .filter_map(|lookup| {
            lookup
                .subtables
                .into_iter::<PositioningSubtable>()
                .find_map(pair)
        })
        .sum()
}

impl Type {
    pub fn new(weight: Weight, px: f32) -> Self {
        Self { weight, px }
    }
    fn face(self) -> &'static Face<'static> {
        &faces()[self.weight as usize]
    }
    /// Pixels per font unit.
    fn scale(self) -> f32 {
        self.px / f32::from(self.face().units_per_em())
    }
    /// Calls `place` with each glyph and its pen position; returns the end.
    /// A character the font lacks is drawn as `?`: the catalogue is checked,
    /// so only text from outside it can reach that.
    fn shape(self, text: &str, mut place: impl FnMut(GlyphId, f32)) -> f32 {
        let (face, scale) = (self.face(), self.scale());
        let mut pen = 0;
        let mut last = None;
        for c in text.chars().filter(|c| *c != SOFT_HYPHEN) {
            let glyph = face
                .glyph_index(c)
                .or_else(|| face.glyph_index('?'))
                .unwrap_or_default();
            if let Some(last) = last {
                pen += kerning(face, last, glyph);
            }
            place(glyph, pen as f32 * scale);
            pen += i32::from(face.glyph_hor_advance(glyph).unwrap_or(0));
            last = Some(glyph);
        }
        pen as f32 * scale
    }
    /// The width of `text` in pixels.
    pub fn width(self, text: &str) -> f32 {
        self.shape(text, |_, _| {})
    }
    /// Draws `text` from the pen position `x` on the baseline `y`: `paint`
    /// gets every touched pixel with its coverage, 0 to 1.
    pub fn draw(self, text: &str, [x, y]: [f32; 2], mut paint: impl FnMut(i32, i32, f32)) {
        let (face, scale) = (self.face(), self.scale());
        self.shape(text, |glyph, pen| {
            let Some(bounds) = face.glyph_bounding_box(glyph) else {
                return;
            };
            let pen = x + pen;
            // A pixel to spare all around: the rasterizer keeps nothing left
            // of or above its image, not even an edge a rounding error off.
            let left = (pen + f32::from(bounds.x_min) * scale).floor() - 1.;
            let right = (pen + f32::from(bounds.x_max) * scale).ceil() + 1.;
            let top = (y - f32::from(bounds.y_max) * scale).floor() - 1.;
            let bottom = (y - f32::from(bounds.y_min) * scale).ceil() + 1.;
            let size = [right - left, bottom - top].map(|v| v as usize);
            let mut outline = Outline {
                raster: Rasterizer::new(size[0], size[1]),
                origin: [pen - left, y - top],
                scale,
                start: point(0., 0.),
                at: point(0., 0.),
            };
            face.outline_glyph(glyph, &mut outline);
            outline.raster.for_each_pixel_2d(|gx, gy, coverage| {
                // Rounding leaves traces beside a glyph far too faint to see.
                if coverage > 0.002 {
                    let at = [left as i32 + gx as i32, top as i32 + gy as i32];
                    paint(at[0], at[1], coverage.min(1.));
                }
            });
        });
    }
    /// `text` cut to `width` pixels, ending in "…" when cut.
    pub fn fit(self, text: &str, width: f32) -> String {
        if self.width(text) <= width {
            return text.to_owned();
        }
        let mut kept = text;
        while let Some((at, _)) = kept.char_indices().next_back() {
            kept = &kept[..at];
            let cut = format!("{}…", kept.trim_end());
            if self.width(&cut) <= width {
                return cut;
            }
        }
        String::new()
    }
    /// `text` in at most `lines` lines of `width` pixels, broken between
    /// words; a word wider than a line is split, and what does not fit is cut
    /// with "…" on the last line.
    pub fn wrap(self, text: &str, width: f32, lines: usize) -> Vec<String> {
        let mut out = vec![String::new()];
        let mut words = text.split_whitespace();
        while let Some(word) = words.next() {
            let more = lines.saturating_sub(out.len());
            let line = out.last_mut().expect("one line");
            let joined = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if self.width(&joined) <= width {
                *line = joined;
            } else if more > 0 && !line.is_empty() && self.width(word) <= width {
                out.push(word.to_owned());
            } else if more > 0 {
                // Too wide for any line: fill this one and carry on below.
                let split = joined
                    .char_indices()
                    .map(|(at, _)| at)
                    .take_while(|at| self.width(&joined[..*at]) <= width)
                    .last()
                    .filter(|at| *at > 0)
                    .unwrap_or(joined.len());
                *line = joined[..split].to_owned();
                let rest: Vec<&str> = std::iter::once(&joined[split..]).chain(words).collect();
                out.extend(self.wrap(&rest.join(" "), width, more));
                return out;
            } else {
                let rest: Vec<&str> = std::iter::once(joined.as_str()).chain(words).collect();
                *line = self.fit(&rest.join(" "), width);
                return out;
            }
        }
        out
    }
}

/// One glyph's outline, scaled and flipped into the rasterizer's pixels.
struct Outline {
    raster: Rasterizer,
    origin: [f32; 2],
    scale: f32,
    start: Point,
    at: Point,
}

impl Outline {
    fn map(&self, x: f32, y: f32) -> Point {
        point(
            self.origin[0] + x * self.scale,
            self.origin[1] - y * self.scale,
        )
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.map(x, y);
        self.at = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let to = self.map(x, y);
        self.raster.draw_line(self.at, to);
        self.at = to;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (control, to) = (self.map(x1, y1), self.map(x, y));
        self.raster.draw_quad(self.at, control, to);
        self.at = to;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (first, second, to) = (self.map(x1, y1), self.map(x2, y2), self.map(x, y));
        self.raster.draw_cubic(self.at, first, second, to);
        self.at = to;
    }
    fn close(&mut self) {
        self.raster.draw_line(self.at, self.start);
        self.at = self.start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEIGHTS: [Weight; 3] = [Weight::Regular, Weight::Semibold, Weight::Bold];

    #[test]
    fn couch_menu_font_covers_printable_latin1() {
        for code in (0x20..0x7f).chain(0xa0..0x100) {
            assert!(has(char::from_u32(code).unwrap()), "U+{code:04X}");
        }
        for c in ['…', '–', '€', '„', '“', '’'] {
            assert!(has(c), "{c}");
        }
        for c in ['\n', '\u{7f}', '\u{85}', '▸', 'Ж', '日'] {
            assert!(!has(c), "{c:?}");
        }
        assert_eq!(uncovered("Host-Menü 72 °C 95% …"), None);
        assert_eq!(uncovered("Menü ▸"), Some('▸'));
    }

    #[test]
    fn couch_menu_font_draws_smooth_glyphs_on_the_baseline() {
        for weight in WEIGHTS {
            let style = Type::new(weight, 40.);
            let mut pixels = Vec::new();
            style.draw("H", [10., 50.], |x, y, c| pixels.push((x, y, c)));
            // Cap height is 0.7 em: 28 rows that end on the baseline. Bold's H stands
            // a thousandth of an em taller, a trace in the row above.
            let rows = pixels.iter().filter(|p| p.2 > 0.1).map(|p| p.1);
            assert_eq!(rows.clone().min(), Some(22), "{weight:?}");
            assert_eq!(rows.max(), Some(49), "{weight:?}");
            assert!(pixels.iter().any(|p| p.2 > 0.99), "{weight:?}: solid stems");
            let mut round = Vec::new();
            style.draw("o", [10., 50.], |_, _, c| round.push(c));
            assert!(
                round.iter().any(|c| (0.2..0.8).contains(c)),
                "{weight:?}: anti-aliased curves"
            );
        }
        let style = Type::new(Weight::Regular, 20.);
        let mut spaces = 0;
        style.draw(" \u{ad}", [0., 20.], |_, _, _| spaces += 1);
        assert_eq!(spaces, 0);
        assert!(style.width(" ") > 0. && style.width("\u{ad}") == 0.);
        assert_eq!(style.width("▸"), style.width("?"), "a missing glyph");
    }

    /// Where a glyph starts within a pixel must not change how much of it is
    /// drawn, whichever edges then fall on the pixel grid.
    #[test]
    fn couch_menu_font_draws_every_glyph_whole_at_any_position() {
        for weight in WEIGHTS {
            for px in [9., 15., 20., 27., 40.] {
                let style = Type::new(weight, px);
                for code in (0x21..0x7f).chain(0xa1..0x100) {
                    let text = char::from_u32(code).unwrap().to_string();
                    let ink = |x: f32| {
                        let mut sum = 0.;
                        style.draw(&text, [x, 60.], |_, _, c| sum += c);
                        sum
                    };
                    let whole = ink(100.);
                    // A position that puts the left edge on the grid, and some around.
                    let face = style.face();
                    let glyph = face.glyph_index(text.chars().next().unwrap());
                    let edge = glyph
                        .and_then(|glyph| face.glyph_bounding_box(glyph))
                        .map_or(0., |bounds| f32::from(bounds.x_min) * style.scale());
                    for x in [100. - edge, 100.25, 100.5, 100.8, 257.3 - edge] {
                        let ink = ink(x);
                        // Overlapping outlines (µ, ¤) add up a little differently.
                        assert!(
                            (ink - whole).abs() < 0.06 * whole + 0.6,
                            "{text} {weight:?} {px} at {x}: {ink} of {whole}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn couch_menu_font_kerns_and_scales() {
        for weight in WEIGHTS {
            let style = Type::new(weight, 100.);
            assert!(
                style.width("To") < style.width("T") + style.width("o") - 1.,
                "{weight:?} kerns To"
            );
            let double = Type::new(weight, 200.).width("Host-Menü");
            assert!((double - 2. * style.width("Host-Menü")).abs() < 0.01);
        }
    }

    #[test]
    fn couch_menu_font_fits_and_wraps_by_width() {
        let style = Type::new(Weight::Regular, 20.);
        assert_eq!(style.fit("Stream preset", 400.), "Stream preset");
        let cut = style.fit("Disconnect (game keeps running)", 150.);
        assert!(cut.starts_with("Disconnect") && cut.ends_with('…'), "{cut}");
        assert!(style.width(&cut) <= 150.);
        assert_eq!(style.fit("abc", 1.), "");

        let text = "The host could not write its driver settings journal, so nothing changed";
        let lines = style.wrap(text, 300., 4);
        assert_eq!(lines.join(" "), text, "nothing is lost");
        assert!(lines.len() > 1 && lines.iter().all(|line| style.width(line) <= 300.));
        let lines = style.wrap(text, 300., 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…') && style.width(&lines[1]) <= 300.);
        let lines = style.wrap(&"x".repeat(100), 300., 9);
        assert_eq!(lines.concat(), "x".repeat(100), "a long word is split");
        assert!(lines.iter().all(|line| style.width(line) <= 300.));
        assert_eq!(style.wrap("", 300., 2), [""]);
    }
}
