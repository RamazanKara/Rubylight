//! What a paired device asks about this PC beside its streams: the network between them, what the PC
//! measures, and how to reach it from outside.

use crate::{
    device_access::{authenticated, authenticated_viewer},
    state::Shared,
    tls::Connection,
};
use axum::{
    Extension,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

pub(super) async fn network_path(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
) -> Response {
    if authenticated_viewer(&h, &c).is_err() {
        return ([(header::CACHE_CONTROL, "no-store")], StatusCode::FORBIDDEN).into_response();
    }
    let report = crate::network_path::inspect(c.peer.ip().to_canonical()).await;
    if authenticated_viewer(&h, &c).is_err() {
        return ([(header::CACHE_CONTROL, "no-store")], StatusCode::FORBIDDEN).into_response();
    }
    ([(header::CACHE_CONTROL, "no-store")], axum::Json(report)).into_response()
}

pub(super) async fn hardware_metrics(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    let result = match authenticated_viewer(&h, &connection) {
        Ok(client) => {
            let result = crate::telemetry::sample(&h, client.uuid).await;
            if authenticated_viewer(&h, &connection).is_err() {
                Err((StatusCode::FORBIDDEN, "An authenticated viewer is required"))
            } else {
                result
            }
        }
        Err(_) => Err((StatusCode::FORBIDDEN, "An authenticated viewer is required")),
    };
    let response = match result {
        Ok(value) => (StatusCode::OK, axum::Json(value)),
        Err((status, error)) => (status, axum::Json(json!({"error": error}))),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}
/// `GET /internet-play/v1` (`docs/internet-play.md`): what a paired device keeps to reach this
/// PC from outside its network. Paired HTTPS only: it carries the device's rendezvous secret.
pub(super) async fn internet_play(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    let client = match authenticated(&h, &connection, 0) {
        Ok(client) => client,
        Err(error) => {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(json!({"error": error.to_string()})),
            )
                .into_response();
        }
    };
    let state = h.clone();
    match tokio::task::spawn_blocking(move || crate::internet_play::describe(&state, &client.cert))
        .await
    {
        Ok(Ok(value)) => ([(header::CACHE_CONTROL, "no-store")], axum::Json(value)).into_response(),
        Ok(Err(error)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"error": format!("{error:#}")})),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
