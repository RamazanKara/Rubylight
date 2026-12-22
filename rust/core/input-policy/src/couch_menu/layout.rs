//! How large the menu is drawn on a stream (`docs/couch-menu-design.md`
//! section 6.4). Every length of the menu is given in pixels of a 1080p
//! picture and multiplied by [`Layout::unit`], which follows the stream's
//! shorter side. The panel is drawn at the size the viewer sees. Only an 8K
//! stream magnifies a 4K panel, by the whole number [`Layout::scale`].
use std::fmt;

/// Target-pixel alignment of the panel's origin and size, the strictest block
/// size of every format.
pub const ALIGN: u32 = 16;
/// The panel's width in 1080p pixels.
pub const WIDTH: f32 = 640.;
/// The least height, in 1080p pixels, that shows a useful part of a page.
const MIN_HEIGHT: f32 = 600.;
/// The same for a text size the user forces above the automatic one: most
/// pages still show whole.
const FORCED_HEIGHT: f32 = 820.;
/// Below this the text cannot be read: opening is refused.
const MIN_UNIT: f32 = 0.45;

/// The stream cannot fit the panel even at the smallest size: opening is
/// refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooSmall {
    pub width: u32,
    pub height: u32,
}

impl fmt::Display for TooSmall {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "couch menu: stream too small ({}x{})",
            self.width, self.height
        )
    }
}

impl std::error::Error for TooSmall {}

/// A panel rectangle in target pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub origin: [u32; 2],
    pub size: [u32; 2],
}

/// The menu's size on one encoder target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub target: [u32; 2],
    /// Panel pixels for one pixel of the 1080p design.
    pub unit: f32,
    /// Target pixels for one panel pixel, a whole number.
    pub scale: u32,
}

/// The size for a stream whose shorter side is `side`: in proportion from
/// 1080p up (4K is twice 1080p), and less than proportionally smaller below,
/// so 720p stays readable from a sofa.
fn automatic(side: f32) -> f32 {
    if side >= 1080. {
        side / 1080.
    } else if side >= 720. {
        0.5 + side / 2160.
    } else {
        (0.55 + (side - 360.) * 0.2833 / 360.).max(MIN_UNIT)
    }
}

impl Layout {
    /// The automatic size for a `width`×`height` target.
    pub fn for_stream(width: u32, height: u32) -> Result<Self, TooSmall> {
        Self::for_stream_with_scale(width, height, None)
    }
    /// [`Layout::for_stream`] with the caller's text size: step 1, 2 or 3 is
    /// what a 1080p, 1440p or 4K stream gets, less where the stream cannot
    /// fit it, and step 3 never less than automatic. `None` is automatic.
    pub fn for_stream_with_scale(
        width: u32,
        height: u32,
        step: Option<u32>,
    ) -> Result<Self, TooSmall> {
        let [w, h] = [width, height].map(|v| v as f32);
        let automatic = automatic(w.min(h));
        let wanted = match step {
            None => automatic,
            Some(..=1) => automatic.min(1.),
            Some(2) => (4_f32 / 3.).min((h / FORCED_HEIGHT).max(automatic)),
            Some(_) => automatic.max(2.).min((h / FORCED_HEIGHT).max(automatic)),
        };
        let unit = wanted.min(w / WIDTH).min(h / MIN_HEIGHT);
        if unit < MIN_UNIT {
            return Err(TooSmall { width, height });
        }
        let scale = if unit >= 3.5 { 2 } else { 1 };
        Ok(Self {
            target: [width, height],
            unit: unit / scale as f32,
            scale,
        })
    }
    /// A length of the 1080p design in whole panel pixels.
    pub fn px(&self, length: f32) -> i32 {
        (length * self.unit).round() as i32
    }
    /// The target's size in panel pixels.
    pub fn stage(&self) -> [i32; 2] {
        self.target.map(|v| (v / self.scale) as i32)
    }
    /// The panel's width in panel pixels.
    pub fn width(&self) -> i32 {
        let align = ALIGN as i32;
        (self.px(WIDTH) / align * align).max(align)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn couch_menu_layout_grows_with_the_picture() {
        for (target, unit, scale) in [
            ([640, 360], 0.55, 1),
            ([1280, 720], 0.833, 1),
            ([1280, 800], 0.87, 1),
            ([1920, 1080], 1., 1),
            ([2560, 1080], 1., 1),
            ([2560, 1440], 1.333, 1),
            ([3840, 2160], 2., 1),
            ([7680, 4320], 2., 2),
            ([1080, 2400], 1., 1),
        ] {
            let layout = Layout::for_stream(target[0], target[1]).unwrap();
            assert!((layout.unit - unit).abs() < 0.001, "{target:?}: {layout:?}");
            assert_eq!(layout.scale, scale, "{target:?}");
            assert_eq!(layout.width() as u32 % ALIGN, 0, "{target:?}");
            assert!(layout.width() <= layout.stage()[0], "{target:?}");
        }
        for [w, h] in [[320, 240], [287, 400], [400, 269]] {
            let error = Layout::for_stream(w, h).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("couch menu: stream too small ({w}x{h})")
            );
        }
        // The smallest stream the menu ever opened on.
        assert!(Layout::for_stream(288, 272).is_ok());
    }

    #[test]
    fn couch_menu_layout_text_size_steps_are_ordered_and_fit() {
        for [w, h] in [
            [640, 360],
            [1280, 720],
            [1920, 1080],
            [2560, 1440],
            [3840, 2160],
            [7680, 4320],
            [1080, 2400],
        ] {
            let unit = |step| {
                let layout = Layout::for_stream_with_scale(w, h, step).unwrap();
                layout.unit * layout.scale as f32
            };
            let [auto, small, normal, large] = [None, Some(1), Some(2), Some(3)].map(unit);
            assert!(small <= normal && normal <= large, "{w}x{h}");
            assert!(small <= auto && auto <= large, "{w}x{h}");
            assert!(large * MIN_HEIGHT <= h as f32 + 0.1, "{w}x{h}");
        }
        let small = Layout::for_stream_with_scale(3840, 2160, Some(1)).unwrap();
        assert_eq!(small.unit, 1.);
    }
}
