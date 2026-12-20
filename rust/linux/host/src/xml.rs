//! The escaped XML replies Moonlight clients read.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/nvhttp.rs` of Rubylight, by RamazanKara
//! <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use axum::{
    http::header::CONTENT_TYPE,
    response::{IntoResponse, Response},
};

/// What the `status_code` attribute says. HTTP itself always answers 200, as clients expect.
#[derive(Clone, Copy)]
pub(crate) enum Status {
    Ok,
    BadRequest,
    Unauthorized,
    Internal,
    Unavailable,
}

impl Status {
    fn code(self) -> u16 {
        match self {
            Self::Ok => 200,
            Self::BadRequest => 400,
            Self::Unauthorized => 401,
            Self::Internal => 500,
            Self::Unavailable => 503,
        }
    }
}

fn is_xml10_char(c: char) -> bool {
    matches!(c, '\u{9}' | '\u{A}' | '\u{D}' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars().filter(|c| is_xml10_char(*c)) {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// One element holding text.
pub(crate) fn element(name: &'static str, value: &str) -> String {
    format!("<{name}>{}</{name}>", escape(value))
}

/// A whole reply around `body`, which comes from [`element`].
pub(crate) fn document(status: Status, message: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><root status_code="{}" status_message="{}">{body}</root>"#,
        status.code(),
        escape(message)
    )
}

pub(crate) fn reply(status: Status, message: &str, fields: &[(&'static str, &str)]) -> Response {
    let body: String = fields
        .iter()
        .map(|(name, value)| element(name, value))
        .collect();
    response(document(status, message, &body))
}

pub(crate) fn response(document: String) -> Response {
    ([(CONTENT_TYPE, "application/xml; charset=utf-8")], document).into_response()
}

#[cfg(test)]
mod properties {
    use super::{Status, document, element, escape, is_xml10_char};
    use proptest::prelude::*;

    fn unescape(text: &str) -> String {
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    }

    proptest! {
        /// Escaping keeps exactly the characters XML 1.0 allows, and leaves no markup.
        #[test]
        fn escape_roundtrips_and_has_no_markup(text in any::<String>()) {
            let escaped = escape(&text);
            prop_assert!(!escaped.contains(['<', '>', '"', '\'']));
            let kept: String = text.chars().filter(|c| is_xml10_char(*c)).collect();
            prop_assert_eq!(unescape(&escaped), kept);
        }

        /// A client-supplied value cannot close its element or the document early.
        #[test]
        fn element_holds_one_tag_pair(value in any::<String>(), message in any::<String>()) {
            let body = element("x", &value);
            prop_assert_eq!(body.matches('<').count(), 2);
            let whole = document(Status::Ok, &message, &body);
            prop_assert_eq!(whole.matches("<x>").count(), 1);
            prop_assert_eq!(whole.matches("</root>").count(), 1);
        }
    }
}
