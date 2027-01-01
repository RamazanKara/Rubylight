//! The console session and CSRF guard run before this adapter. No token scopes.
use axum::{
    Json,
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use butterpollo_stream::{
    state::Shared,
    timing_report::{call, console},
};
use rubylight_native_api::timing_report::{Action, MAJOR, Request};
use serde_json::Value;

pub(super) const PATH: &str = "/api/stream-timing";

pub(super) fn handle(h: &Shared, method: &Method, data: &Value) -> Response {
    if method == Method::GET {
        return Json(console::list(h)).into_response();
    }
    if method != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let (Some(stream), Some(attachment), Some(handle), Some(op)) = (
        data["stream"].as_str(),
        data["attachment"].as_str().and_then(|v| v.parse().ok()),
        data["handle"].as_str().and_then(|v| v.parse().ok()),
        data["action"].as_str(),
    ) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let action = match op {
        "start" => Action::Start,
        "stop" => Action::Stop,
        "discard" => Action::Discard,
        "host_only" => Action::HostOnly,
        "retry" => Action::Retry,
        "download" => Action::Status,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let request = Request {
        version: MAJOR,
        stream: stream.to_owned(),
        attachment,
        handle,
        action,
    };
    if op == "download" {
        return match console::download(h, request) {
            Ok(zip) => (
                [
                    (header::CONTENT_TYPE, "application/zip"),
                    (
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=stream-timing.zip",
                    ),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                zip,
            )
                .into_response(),
            Err(_) => StatusCode::CONFLICT.into_response(),
        };
    }
    match call(h, None, request) {
        Ok(_) => Json(console::list(h)).into_response(),
        Err(code) => StatusCode::from_u16(code.status()).unwrap().into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::session::Role;
    use butterpollo_stream::state::test_support::Fixture;
    use serde_json::json;
    #[test]
    fn timing_report_console_never_arms_a_future_stream_or_consents_for_the_player() {
        let f = Fixture::new();
        assert!(console::list(&f.host).is_empty());
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let mut row = console::list(&f.host).remove(0);
        assert!(row.get("origins").is_none());
        row["action"] = json!("start");
        assert_eq!(handle(&f.host, &Method::POST, &row).status(), 200);
        let mut job = console::list(&f.host).remove(0);
        assert!(job["consent"].is_null());
        job["action"] = json!("consent");
        assert_eq!(handle(&f.host, &Method::POST, &job).status(), 400);
        job["action"] = json!("discard");
        assert_eq!(handle(&f.host, &Method::POST, &job).status(), 200);
        assert!(!s.stopping());
        s.stop();
        assert_ne!(handle(&f.host, &Method::POST, &row).status(), 200);
    }
}
