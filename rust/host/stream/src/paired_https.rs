//! What every paired device's HTTPS request goes through, whatever protocol its streams use.

use crate::tls::Connection;

/// Request parameter of Nightjar's Dual screen mode: `1` on every HTTPS request of a device's
/// second screen, its `/launch` and `/resume` included.
const SECOND_SCREEN: &str = "rlSecondScreen";
fn second_screen_query(query: Option<&str>) -> bool {
    query.is_some_and(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .any(|(key, value)| key == SECOND_SCREEN && value == "1")
    })
}
/// Marks the request of a device's second screen on its [`Connection`], before any handler
/// resolves the sender.
pub async fn mark_second_screen(mut request: axum::extract::Request) -> axum::extract::Request {
    let second_screen = second_screen_query(request.uri().query());
    if let Some(connection) = request.extensions_mut().get_mut::<Connection>() {
        connection.second_screen = second_screen;
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rl_second_screen_1_marks_a_request_of_the_second_screen() {
        for (query, second) in [
            (None, false),
            (Some(""), false),
            (Some("bitrate=1"), false),
            (Some("rlSecondScreen=0"), false),
            (Some("rlSecondScreen=true"), false),
            (Some("xrlSecondScreen=1"), false),
            (Some("rlSecondScreen=1"), true),
            (Some("appid=1&rlSecondScreen=1&rikeyid=2"), true),
            (Some("rlSecondScreen=%31"), true),
        ] {
            assert_eq!(second_screen_query(query), second, "{query:?}");
        }
    }
}
