//! Both native ROUTE/FILE and paired HTTPS reach this boundary. The bulk
//! allowlist carries only validated timing rows and bounded archive ranges.
use super::{Failure, Reply, caller, guest, json, read_body, require_view_or_launch};
use axum::{
    Extension,
    extract::{Request, State},
    http::{StatusCode, header},
    response::IntoResponse,
};
use butterpollo_stream::{
    state::Shared,
    timing_report::{self, Reply as Output},
    tls::Connection,
};
use rubylight_native_api::{
    error::ErrorCode,
    timing_report::{Action, Request as Call, TRANSFER},
};

fn fail(code: ErrorCode) -> Failure {
    let name = serde_json::to_value(code).expect("serializable error code");
    let error = Failure::new(code, name.as_str().unwrap_or("internal"));
    if code == ErrorCode::TemporarilyUnavailable {
        error.retry_after(250)
    } else {
        error
    }
}

pub async fn handle(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let authorize = || {
        let client = caller(&h, &c)?;
        require_view_or_launch(&client)?;
        if c.second_screen || guest(&h, &client) {
            return Err(fail(ErrorCode::PermissionRequired));
        }
        Ok(client)
    };
    authorize()?;
    let transfer = request.uri().path() == TRANSFER;
    let bytes = read_body(request).await?;
    let mut call: Call =
        serde_json::from_slice(&bytes).map_err(|_| fail(ErrorCode::InvalidRequest))?;
    if transfer != matches!(call.action, Action::Append(_) | Action::Fetch { .. }) {
        return Err(fail(ErrorCode::InvalidRequest).into());
    }
    if let Action::Wait { revision } = call.action {
        let client = authorize()?;
        timing_report::call(&h, Some(&client), call.clone()).map_err(fail)?;
        h.timing_reports
            .wait(client.uuid, revision)
            .await
            .map_err(fail)?;
        call.action = Action::Status;
    }
    let client = authorize()?;
    let result = timing_report::call(&h, Some(&client), call).map_err(fail)?;
    authorize()?;
    Ok(match result {
        Output::State(status) => json(StatusCode::OK, &status),
        Output::Bytes(bytes) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
    })
}
