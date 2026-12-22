//! Drawing primitives over the menu's canvas (anti-aliased rounded
//! rectangles, lines and convex polygons, all from distances) and the widgets
//! built from them: switch, slider, chevrons and gem.
//! Lengths are panel pixels; `u` is the layout's unit.
use super::theme::{
    ACCENT, ACCENT_INK, BRAND, EDGE, GLINT, INK, INK_2, KEYCAP, MUTED, OUTLINE, PANEL, Rgb, SHADE,
};
use butterpollo_input_policy::couch_menu::font::Type;

/// The panel's corner radius, in 1080p pixels.
const CORNER: f32 = 18.;

/// A premultiplied RGBA8 image, drawn back to front. Everything after the
/// panel itself keeps the alpha and stays inside the rounded corners.
pub(super) struct Canvas {
    pub size: [i32; 2],
    pub rgba: Vec<u8>,
}

/// How a row's controls are coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Normal,
    Focused,
    Locked,
}

impl Canvas {
    /// The empty panel: `PANEL` with a hairline `EDGE` and round corners.
    pub fn panel(size: [i32; 2], u: f32) -> Self {
        let mut canvas = Self {
            size,
            rgba: vec![0; (size[0] * size[1] * 4) as usize],
        };
        let line = u.round().max(1.);
        let [w, h] = size.map(|v| v as f32);
        canvas.shape([0., 0., w, h], CORNER * u, |pixel, coverage| {
            let alpha = (coverage * 255.).round();
            for (value, colour) in pixel.iter_mut().zip(EDGE) {
                *value = (f32::from(colour) * alpha / 255.).round() as u8;
            }
            pixel[3] = alpha as u8;
        });
        canvas.rounded(
            [line, line, w - 2. * line, h - 2. * line],
            CORNER * u - line,
            PANEL,
        );
        canvas
    }
    /// Mixes `colour` over the pixel at (`x`, `y`) by `coverage`, 0 to 1.
    pub fn blend(&mut self, x: i32, y: i32, colour: Rgb, coverage: f32) {
        let [w, h] = self.size;
        if (0..w).contains(&x) && (0..h).contains(&y) {
            let at = ((y * w + x) * 4) as usize;
            mix(&mut self.rgba[at..at + 4], colour, coverage);
        }
    }
    /// Calls `paint` with each pixel of a rounded rectangle and its coverage.
    fn shape(
        &mut self,
        [x, y, w, h]: [f32; 4],
        radius: f32,
        mut paint: impl FnMut(&mut [u8], f32),
    ) {
        let radius = radius.min(w / 2.).min(h / 2.).max(0.);
        let [cx, cy] = [x + w / 2., y + h / 2.];
        let [hx, hy] = [w / 2. - radius, h / 2. - radius];
        let [cw, ch] = self.size;
        let columns = (x.floor() as i32).max(0)..((x + w).ceil() as i32).min(cw);
        for row in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(ch) {
            let dy = (row as f32 + 0.5 - cy).abs() - hy;
            // Between the corners a row of pixels has one coverage.
            let flat = (radius - dy + 0.5).clamp(0., 1.);
            let start = (row * cw) as usize;
            for column in columns.clone() {
                let dx = (column as f32 + 0.5 - cx).abs() - hx;
                let coverage = if dx <= 0. {
                    flat
                } else if dy <= 0. {
                    (radius - dx + 0.5).clamp(0., 1.)
                } else {
                    (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0., 1.)
                };
                if coverage > 0. {
                    let at = (start + column as usize) * 4;
                    paint(&mut self.rgba[at..at + 4], coverage);
                }
            }
        }
    }
    /// A filled rectangle with corners of `radius`.
    pub fn rounded(&mut self, rect: [f32; 4], radius: f32, colour: Rgb) {
        self.shape(rect, radius, |pixel, coverage| mix(pixel, colour, coverage));
    }
    /// The same with a `line`-wide outline inside its edge.
    pub fn outlined(&mut self, rect: [f32; 4], radius: f32, line: f32, outline: Rgb, fill: Rgb) {
        self.rounded(rect, radius, outline);
        let [x, y, w, h] = rect;
        let inner = [x + line, y + line, w - 2. * line, h - 2. * line];
        self.rounded(inner, radius - line, fill);
    }
    pub fn circle(&mut self, [cx, cy]: [f32; 2], radius: f32, colour: Rgb) {
        let size = 2. * radius;
        self.rounded([cx - radius, cy - radius, size, size], radius, colour);
    }
    /// Pixels by a signed distance (negative inside) at their centres.
    fn distance(&mut self, bounds: [f32; 4], colour: Rgb, alpha: f32, d: impl Fn(f32, f32) -> f32) {
        let [x0, y0, x1, y1] = bounds;
        for y in y0.floor() as i32 - 1..y1.ceil() as i32 + 1 {
            for x in x0.floor() as i32 - 1..x1.ceil() as i32 + 1 {
                let coverage = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0., 1.);
                if coverage > 0. {
                    self.blend(x, y, colour, coverage * alpha);
                }
            }
        }
    }
    /// A polyline `width` wide with round ends and joins.
    pub fn stroke(&mut self, points: &[[f32; 2]], width: f32, colour: Rgb) {
        let half = width / 2.;
        let [x0, y0, x1, y1] = bounds(points);
        let around = [x0 - half, y0 - half, x1 + half, y1 + half];
        self.distance(around, colour, 1., |px, py| {
            let segments = points.windows(2).map(|ends| {
                let [[ax, ay], [bx, by]] = [ends[0], ends[1]];
                let (dx, dy) = (bx - ax, by - ay);
                let length = (dx * dx + dy * dy).max(f32::EPSILON);
                let t = (((px - ax) * dx + (py - ay) * dy) / length).clamp(0., 1.);
                let (ex, ey) = (px - ax - t * dx, py - ay - t * dy);
                (ex * ex + ey * ey).sqrt()
            });
            segments.fold(f32::MAX, f32::min) - half
        });
    }
    /// A convex polygon, its corners clockwise on the screen.
    pub fn polygon(&mut self, points: &[[f32; 2]], colour: Rgb, alpha: f32) {
        self.distance(bounds(points), colour, alpha, |px, py| {
            let mut last = points[points.len() - 1];
            points.iter().fold(f32::MIN, |nearest, &[bx, by]| {
                let [ax, ay] = std::mem::replace(&mut last, [bx, by]);
                let (dx, dy) = (bx - ax, by - ay);
                let length = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
                nearest.max(((px - ax) * dy - (py - ay) * dx) / length)
            })
        });
    }
    /// `text` from `x` on the baseline `y`.
    pub fn text(&mut self, text: &str, style: Type, at: [f32; 2], colour: Rgb) {
        style.draw(text, at, |x, y, coverage| {
            self.blend(x, y, colour, coverage);
        });
    }
}

#[inline]
fn mix(pixel: &mut [u8], colour: Rgb, coverage: f32) {
    if coverage >= 1. {
        pixel[..3].copy_from_slice(&colour);
        return;
    }
    for (under, over) in pixel.iter_mut().zip(colour) {
        let from = f32::from(*under);
        *under = (from + (f32::from(over) - from) * coverage).round() as u8;
    }
}

fn bounds(points: &[[f32; 2]]) -> [f32; 4] {
    points.iter().fold(
        [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
        |[x0, y0, x1, y1], &[x, y]| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
    )
}

/// A switch of [`SWITCH`] size at `x`, centred on `cy`: ruby with its knob on
/// the right when on, an outline with its knob on the left when off.
pub(super) fn switch(canvas: &mut Canvas, x: f32, cy: f32, u: f32, on: bool, tone: Tone) {
    let [w, h] = SWITCH.map(|v| (v * u).round());
    let rect = [x, (cy - h / 2.).round(), w, h];
    let line = (2. * u).round().max(1.);
    let knob = match (tone, on) {
        (Tone::Locked, _) => {
            let fill = if on { KEYCAP } else { PANEL };
            canvas.outlined(rect, h / 2., line, OUTLINE, fill);
            MUTED
        }
        (_, true) => {
            canvas.rounded(rect, h / 2., ACCENT);
            ACCENT_INK
        }
        (tone, false) => {
            canvas.outlined(rect, h / 2., line, rail(tone), PANEL);
            INK_2
        }
    };
    let inset = h / 2.;
    let at = if on { x + w - inset } else { x + inset };
    let radius = if on { h / 2. - 4. * u } else { h / 2. - 6. * u };
    canvas.circle([at, rect[1] + inset], radius, knob);
}
/// A switch's width and height in 1080p pixels.
pub(super) const SWITCH: [f32; 2] = [50., 28.];

fn rail(tone: Tone) -> Rgb {
    if tone == Tone::Focused {
        MUTED
    } else {
        OUTLINE
    }
}

/// A slider over `[x, x + w)`, centred on `cy`, its knob at `fraction` (0 to
/// 1) of the travel.
pub(super) fn slider(
    canvas: &mut Canvas,
    [x, w]: [f32; 2],
    cy: f32,
    u: f32,
    fraction: f32,
    tone: Tone,
) {
    let height = (6. * u).round().max(2.);
    let y = (cy - height / 2.).round();
    let cy = y + height / 2.;
    let radius = 10. * u;
    let at = x + radius + (w - 2. * radius) * fraction.clamp(0., 1.);
    let (fill, knob) = match tone {
        Tone::Locked => (OUTLINE, MUTED),
        _ => (ACCENT, INK),
    };
    canvas.rounded([x, y, w, height], height / 2., rail(tone));
    canvas.rounded([x, y, at - x, height], height / 2., fill);
    canvas.circle([at, cy], radius, knob);
}

/// A chevron centred on `at`, pointing right or left.
pub(super) fn chevron(canvas: &mut Canvas, [x, y]: [f32; 2], u: f32, right: bool, colour: Rgb) {
    let [half, height] = [if right { 3. } else { -3. }, 6.].map(|v| v * u);
    let points = [
        [x - half, y - height],
        [x + half, y],
        [x - half, y + height],
    ];
    canvas.stroke(&points, 2.2 * u, colour);
}

/// The gem of `rust/web/src/components/BrandMark.svelte` in a square of
/// `size` at (`x`, `y`).
pub(super) fn gem(canvas: &mut Canvas, [x, y]: [f32; 2], size: f32) {
    let mut facet = |points: &[[f32; 2]], colour, alpha| {
        let points: Vec<_> = points
            .iter()
            .map(|[px, py]| [x + px * size / 32., y + py * size / 32.])
            .collect();
        canvas.polygon(&points, colour, alpha);
    };
    facet(&[[16., 0.], [32., 16.], [16., 32.], [0., 16.]], BRAND, 1.);
    facet(&[[0., 16.], [16., 0.], [16., 16.]], GLINT, 0.15);
    facet(&[[16., 0.], [12., 16.], [5., 16.]], GLINT, 0.24);
    facet(&[[16., 0.], [32., 16.], [20., 16.]], GLINT, 0.09);
    facet(&[[0., 16.], [16., 16.], [16., 32.]], SHADE, 0.15);
    facet(&[[16., 16.], [32., 16.], [16., 32.]], SHADE, 0.3);
    facet(&[[16., 32.], [20., 16.], [26., 16.]], SHADE, 0.24);
    facet(&[[16., 0.], [17., 16.], [16., 32.]], GLINT, 0.18);
}
