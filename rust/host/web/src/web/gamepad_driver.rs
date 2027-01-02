//! The virtual gamepad driver, for Home's "Set up again". `GET /api/gamepad-driver` says whether it
//! works, whether it is being set up and how the last time ended; `POST /api/gamepad-driver/repair`
//! has setup do it, only when somebody asks. Console-only: API tokens cannot reach them.

use super::error;
use axum::{
    Json,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use butterpollo_stream::{gamepad_driver, state::Shared};
use serde_json::json;

pub(super) async fn handle(h: &Shared, method: &Method, path: &str) -> Response {
    let h = h.clone();
    match (method.as_str(), path) {
        ("GET", "/api/gamepad-driver") => {
            match tokio::task::spawn_blocking(move || gamepad_driver::status(&h)).await {
                Ok(status) => Json(status).into_response(),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        ("POST", "/api/gamepad-driver/repair") => {
            match tokio::task::spawn_blocking(move || gamepad_driver::repair(&h)).await {
                Ok(Ok(())) => (StatusCode::ACCEPTED, Json(json!({"status": true}))).into_response(),
                Ok(Err(reason)) => error(StatusCode::CONFLICT, &reason),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        ("GET", "/api/display-driver") => {
            match tokio::task::spawn_blocking(move || gamepad_driver::display_status(&h)).await {
                Ok(status) => Json(status).into_response(),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        ("POST", "/api/display-driver/repair") => {
            match tokio::task::spawn_blocking(move || gamepad_driver::repair_display(&h)).await {
                Ok(Ok(())) => (StatusCode::ACCEPTED, Json(json!({"status": true}))).into_response(),
                Ok(Err(reason)) => error(StatusCode::CONFLICT, &reason),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        _ => error(StatusCode::NOT_FOUND, "not found"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn api_tokens_cannot_set_up_a_driver() {
        assert!(!super::super::token_catalog().iter().any(|scope| {
            scope.path.contains("gamepad-driver") || scope.path.contains("display-driver")
        }));
    }
}
