//! The couch menu's colours: the single home of every colour the panel draws.
//! They mirror the dark tokens of `rust/web/src/styles/tokens.css`, and a test
//! keeps the two equal.

/// An opaque sRGB colour.
pub type Rgb = [u8; 3];

const fn hex(value: u32) -> Rgb {
    [(value >> 16) as u8, (value >> 8) as u8, value as u8]
}

/// The panel (`--panel`).
pub const PANEL: Rgb = hex(0x131217);
/// The panel's hairline edge against a dark game (`--line`).
pub const EDGE: Rgb = hex(0x25232a);
/// The focused row's fill (`--control-hover`).
pub const ROW_FOCUS: Rgb = hex(0x302e36);
/// The ring around the focused row (`--focus`).
pub const FOCUS: Rgb = hex(0xf6f5f8);
/// A key cap in the footer, and a locked switch that is on (`--control`).
pub const KEYCAP: Rgb = hex(0x25232a);
/// The title and the focused row's text (`--ink`).
pub const INK: Rgb = hex(0xf6f5f8);
/// Labels, and messages' words (`--ink-2`).
pub const INK_2: Rgb = hex(0xcac7cf);
/// Values, notes, hints and locked rows (`--muted`).
pub const MUTED: Rgb = hex(0xa4a1ab);
/// An off switch's outline, a slider's rail, the scroll bar and locked controls (`--line-strong`).
pub const OUTLINE: Rgb = hex(0x76727d);
/// What is switched on, and a slider's filled part (`--accent`).
pub const ACCENT: Rgb = hex(0xce1e49);
/// The knob on `ACCENT` (`--accent-ink`).
pub const ACCENT_INK: Rgb = hex(0xffffff);
/// Rows that end something, and a failure's mark (`--danger`).
pub const DANGER: Rgb = hex(0xfb8763);
/// A failure's banner (`--danger-soft`).
pub const DANGER_SOFT: Rgb = hex(0x391b13);
/// A confirmation's mark (`--warn`).
pub const WARN: Rgb = hex(0xf1bf4e);
/// A confirmation's banner (`--warn-soft`).
pub const WARN_SOFT: Rgb = hex(0x31250e);
/// A plain message's banner and the row under the mouse (`--sunken`).
pub const QUIET: Rgb = hex(0x1d1b21);
/// The gem (`--brand`).
pub const BRAND: Rgb = hex(0xc41242);
/// The gem's light facets (`--brand-ink`).
pub const GLINT: Rgb = hex(0xffffff);
/// The gem's dark facets (`--mask-solid`).
pub const SHADE: Rgb = hex(0x000000);

#[cfg(test)]
mod tests {
    use super::*;

    const TOKENS: &str = include_str!("../../../../web/src/styles/tokens.css");

    fn luminance(colour: Rgb) -> f64 {
        let [r, g, b] = colour.map(|c| {
            let c = f64::from(c) / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The value of `--name` in the block that starts with `selector`.
    fn token(selector: &str, name: &str) -> Rgb {
        let start = TOKENS.find(selector).expect(selector);
        let block = &TOKENS[start..start + TOKENS[start..].find('}').unwrap()];
        let key = format!("--{name}:");
        let at = block.find(&key).unwrap_or_else(|| panic!("{name}")) + key.len();
        let value = block[at..].trim_start();
        let digits = value.strip_prefix('#').unwrap();
        hex(u32::from_str_radix(&digits[..6], 16).unwrap())
    }

    #[test]
    fn couch_menu_theme_matches_the_console_tokens() {
        let dark = ":root[data-theme='dark'] {";
        for (name, colour) in [
            ("panel", PANEL),
            ("line", EDGE),
            ("control-hover", ROW_FOCUS),
            ("focus", FOCUS),
            ("control", KEYCAP),
            ("ink", INK),
            ("ink-2", INK_2),
            ("muted", MUTED),
            ("line-strong", OUTLINE),
            ("accent", ACCENT),
            ("accent-ink", ACCENT_INK),
            ("danger", DANGER),
            ("danger-soft", DANGER_SOFT),
            ("warn", WARN),
            ("warn-soft", WARN_SOFT),
            ("sunken", QUIET),
            ("brand", BRAND),
            ("brand-ink", GLINT),
        ] {
            assert_eq!(token(dark, name), colour, "--{name}");
        }
        assert_eq!(token(":root {", "mask-solid"), SHADE);
    }

    #[test]
    fn couch_menu_theme_text_reaches_wcag_aa_on_everything_it_is_drawn_on() {
        for (name, ink, grounds) in [
            ("a label", INK_2, &[PANEL, QUIET][..]),
            ("the title and focused text", INK, &[PANEL, ROW_FOCUS]),
            ("a focused locked label", INK_2, &[ROW_FOCUS]),
            ("values, notes and hints", MUTED, &[PANEL, QUIET, ROW_FOCUS]),
            ("a focused value", INK_2, &[ROW_FOCUS]),
            ("an ending action", DANGER, &[PANEL, QUIET, ROW_FOCUS]),
            ("a banner", INK, &[WARN_SOFT, DANGER_SOFT, QUIET]),
            ("a key cap", INK_2, &[KEYCAP]),
        ] {
            for ground in grounds {
                let ratio = contrast(ink, *ground);
                assert!(ratio >= 4.5, "{name} on {ground:?}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn couch_menu_theme_controls_reach_three_to_one() {
        for (name, colour, grounds) in [
            ("the focus ring", FOCUS, &[PANEL, ROW_FOCUS][..]),
            ("an off switch and a rail", OUTLINE, &[PANEL, QUIET]),
            ("the same on the focused row", MUTED, &[ROW_FOCUS]),
            ("an off knob", INK_2, &[PANEL, ROW_FOCUS]),
            ("a locked knob", MUTED, &[PANEL, ROW_FOCUS, KEYCAP]),
            ("what is on", ACCENT, &[PANEL, QUIET]),
            // On the focused row the white knob carries the state.
            ("an on knob", ACCENT_INK, &[ACCENT, PANEL, ROW_FOCUS]),
            ("a confirmation's mark", WARN, &[WARN_SOFT]),
            ("a failure's mark", DANGER, &[DANGER_SOFT]),
        ] {
            for ground in grounds {
                let ratio = contrast(colour, *ground);
                assert!(ratio >= 3., "{name} on {ground:?}: {ratio:.2}");
            }
        }
        // The focused row stands out from the panel without the ring too.
        assert!(contrast(ROW_FOCUS, PANEL) > 1.3);
    }
}
