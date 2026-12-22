//! Launch warnings: one non-fatal setup fallback that a successful `/launch` or `/resume` reports
//! to the client as `<clientWarning>` (a code) and `<clientWarningMessage>` (plain text). Older
//! clients ignore the tags. Validation and text cleaning live in
//! [`rubylight_protocol::launch_warning`] so host and client share one definition.

use crate::session::Warning;
pub use rubylight_protocol::launch_warning::{
    MAX_CODE_BYTES, MAX_LINE_BREAKS, MAX_MESSAGE_BYTES, STEAM_ACCOUNT_KEPT,
    VIRTUAL_DISPLAY_DISABLED_BY_CLIENT, VIRTUAL_DISPLAY_UNAVAILABLE, code, is_control_or_format,
    message,
};

/// Session warning codes a launch reports, first match wins, with the code sent for each.
const SETUP_WARNINGS: &[(&str, &str)] = &[
    // Whose saves the game opens comes before how it looks.
    (STEAM_ACCOUNT_KEPT, STEAM_ACCOUNT_KEPT),
    ("display_virtual", VIRTUAL_DISPLAY_UNAVAILABLE),
    ("display_second_screen", "display_second_screen"),
    ("display_scale", "display_scale"),
    ("display_layout", "display_layout"),
];

/// The launch's warning: the first setup fallback among the session's warnings, cleaned.
pub fn pick(warnings: &[Warning]) -> Option<(String, String)> {
    SETUP_WARNINGS.iter().find_map(|(session, wire)| {
        let warning = warnings.iter().find(|w| w.code == *session)?;
        Some((code(wire)?, message(&warning.message)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warning(code: &str, message: &str) -> Warning {
        Warning {
            code: code.into(),
            message: message.into(),
        }
    }

    #[test]
    fn picks_the_first_setup_fallback_in_priority_order() {
        let warnings = [
            warning("audio_route", "not a setup fallback"),
            warning("display_scale", "Scale lowered to 150%."),
            warning("display_virtual", "Using a physical display."),
        ];
        assert_eq!(
            pick(&warnings),
            Some((
                VIRTUAL_DISPLAY_UNAVAILABLE.into(),
                "Using a physical display.".into()
            ))
        );
        assert_eq!(
            pick(&warnings[..2]),
            Some(("display_scale".into(), "Scale lowered to 150%.".into()))
        );
        let kept = warning(STEAM_ACCOUNT_KEPT, "Another account.");
        assert_eq!(
            pick(&[warnings[2].clone(), kept]),
            Some((STEAM_ACCOUNT_KEPT.into(), "Another account.".into()))
        );
        assert_eq!(pick(&warnings[..1]), None);
        assert_eq!(pick(&[warning("display_virtual", "<b>x</b>")]), None);
    }

    #[test]
    fn codes_are_lower_snake_case_ascii_only() {
        assert_eq!(code(" display_scale ").as_deref(), Some("display_scale"));
        for bad in ["", "Display", "a-b", "a b", "ä", "x<y", &"a".repeat(65)] {
            assert_eq!(code(bad), None, "{bad}");
        }
        assert!(code(&"a".repeat(64)).is_some());
    }

    #[test]
    fn hostile_messages_are_cleaned_or_dropped() {
        assert_eq!(message("  plain  ").as_deref(), Some("plain"));
        assert_eq!(message("<script>alert(1)</script>"), None);
        assert_eq!(message("a > b"), None);
        assert_eq!(message(" \t\r\n\u{200B} "), None);
        assert_eq!(
            message("a\u{0}b\u{7}c\u{1B}[31md").as_deref(),
            Some("abc[31md")
        );
        assert_eq!(
            message("rtl\u{202E}gnp.exe\u{2066}x\u{FEFF}y\u{AD}z").as_deref(),
            Some("rtlgnp.exexyz")
        );
        assert_eq!(
            message("\u{E0041}tag\u{110BD}\u{1D173}").as_deref(),
            Some("tag")
        );
        assert_eq!(
            message("zw\u{200D}j zw\u{200C}nj").as_deref(),
            Some("zw\u{200D}j zw\u{200C}nj"),
            "ZWJ and ZWNJ are kept"
        );
        assert_eq!(message("a\tb").as_deref(), Some("a b"));
        assert_eq!(
            message("1\r\n2\r3\u{2028}4\u{2029}5\n6").as_deref(),
            Some("1\n2\n3\n4 5 6")
        );
        let limit = "é".repeat(MAX_MESSAGE_BYTES / 2);
        assert_eq!(message(&limit).as_deref(), Some(limit.as_str()));
        assert_eq!(message(&format!("{limit}x")), None);
        assert_eq!(message(&"x".repeat(1 << 20)), None);
        assert_eq!(
            message(&format!("{}ok", "\u{200B}".repeat(10_000))).as_deref(),
            Some("ok"),
            "removed characters do not count toward the limit"
        );
    }

    #[test]
    fn control_and_format_ranges_spare_ordinary_text() {
        for c in ['a', 'é', 'ß', 'ア', '😀', '\u{200C}', '\u{200D}', ' '] {
            assert!(!is_control_or_format(c), "{c:?}");
        }
        for c in [
            '\u{0}', '\u{9F}', '\u{200B}', '\u{200F}', '\u{2060}', '\u{FEFF}',
        ] {
            assert!(is_control_or_format(c), "{c:?}");
        }
    }
}
