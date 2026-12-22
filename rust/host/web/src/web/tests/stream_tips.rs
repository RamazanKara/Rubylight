//! `/api/advice`: who may use it and what it takes.
use super::{regressions::log_in, *};
use crate::test_support::value;
use butterpollo_stream::state::test_support::Fixture;

const PATHS: [(&str, &str); 3] = [
    ("GET", "/api/advice"),
    ("POST", "/api/advice/answer"),
    ("POST", "/api/advice/undo"),
];

fn body(method: &str) -> Option<Value> {
    (method == "POST").then(|| json!({"id": "loss:80000kbps>55000kbps", "answer": "accept"}))
}

#[tokio::test]
async fn stream_tips_are_for_the_signed_in_console_only() {
    let f = Fixture::new();
    signed_up(&f);
    let catalog = token_catalog();
    assert!(
        !catalog
            .iter()
            .any(|scope| scope.path.starts_with("/api/advice"))
    );
    // A token that may read and save the settings still has no way in.
    let config = catalog.iter().find(|s| s.path == "/api/config").unwrap();
    let scopes = vec![crypto_auth::Scope {
        path: config.path.clone(),
        methods: config.methods.clone(),
    }];
    let (secret, token) = crypto_auth::issue("user".into(), scopes, &catalog).unwrap();
    f.host.aliases.lock().unwrap()["root"]["api_tokens"] = json!([token]);
    let bearer = format!("Bearer {secret}");
    for (method, path) in PATHS {
        let anonymous: &[(&str, &str)] = &[];
        for headers in [anonymous, &[("Authorization", bearer.as_str())]] {
            let response = console_request(&f, method, path, headers, body(method)).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        }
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
    let shown = console_request(&f, "GET", "/api/advice", &signed_in, None).await;
    let shown = value(shown, StatusCode::OK).await;
    assert_eq!(shown, json!({"status": true, "tip": null, "applied": null}));
    for (method, path) in &PATHS[1..] {
        // Without the CSRF token, and from another site.
        let response = console_request(&f, method, path, &signed_in[..1], body(method)).await;
        let refused = value(response, StatusCode::BAD_REQUEST).await;
        assert!(refused.to_string().contains("CSRF"), "{refused}");
        let mut foreign = signed_in.to_vec();
        foreign.push(("Origin", "https://example.com"));
        let response = console_request(&f, method, path, &foreign, body(method)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        // Through every check: there is nothing to answer or undo here.
        let response = console_request(&f, method, path, &signed_in, body(method)).await;
        let refused = value(response, StatusCode::BAD_REQUEST).await;
        assert!(!refused.to_string().contains("CSRF"), "{refused}");
    }
}

#[test]
fn an_answer_needs_an_id_and_a_known_word() {
    let f = Fixture::new();
    let post = |data: Value| {
        super::super::advice::handle(&f.host, "POST", "/api/advice/answer", &data)
            .unwrap_err()
            .to_string()
    };
    assert!(post(json!({"answer": "accept"})).contains("id"));
    assert!(post(json!({"id": "x"})).contains("dismiss"));
    assert!(post(json!({"id": "x", "answer": "yes"})).contains("dismiss"));
    assert!(post(json!({"id": "x", "answer": "dismiss"})).contains("no longer applies"));
}
