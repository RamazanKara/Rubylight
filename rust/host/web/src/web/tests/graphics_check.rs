//! `/api/graphics-check`: who may use it. The check itself is never started here.
use super::{regressions::log_in, *};
use crate::test_support::value;
use butterpollo_stream::state::test_support::Fixture;

const PATH: &str = super::super::graphics_check::PATH;

#[tokio::test]
async fn the_graphics_card_check_is_for_the_signed_in_console_only() {
    let f = Fixture::new();
    // Without an encoder there is nothing to start.
    f.host.codecs.store(0, std::sync::atomic::Ordering::Release);
    signed_up(&f);
    assert!(!token_catalog().iter().any(|scope| scope.path == PATH));
    let start = || Some(json!({"action": "start"}));
    for (method, body) in [("GET", None), ("POST", start())] {
        let response = console_request(&f, method, PATH, &[], body).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let login = log_in(&f).await;
    let cookie = format!(
        "__Host-apollo_session={}",
        login["access_token"].as_str().unwrap()
    );
    let signed_in = [
        ("Cookie", cookie.as_str()),
        ("X-CSRF-Token", login["csrf_token"].as_str().unwrap()),
    ];
    let response = console_request(&f, "GET", PATH, &signed_in, None).await;
    let shown = value(response, StatusCode::OK).await;
    assert_eq!(shown["check"]["running"], false);
    assert_eq!(shown["check"]["report"], Value::Null);

    let response = console_request(&f, "POST", PATH, &signed_in[..1], start()).await;
    let refused = value(response, StatusCode::BAD_REQUEST).await;
    assert!(refused.to_string().contains("CSRF"), "{refused}");
    let response = console_request(&f, "POST", PATH, &signed_in, start()).await;
    let refused = value(response, StatusCode::BAD_REQUEST).await;
    assert!(
        refused.to_string().contains("no video encoder"),
        "{refused}"
    );
    let response = console_request(&f, "POST", PATH, &signed_in, Some(json!({}))).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}
