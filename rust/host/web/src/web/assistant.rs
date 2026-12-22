//! `/api/assistant`: the owner's side of AI troubleshooting. Shows who asks, who
//! has access, what was read and what was proposed; a click allows, refuses,
//! ends, applies, declines or undoes. Only for a signed-in console, never an API
//! token, which an assistant could hold itself (`web::guard`).
use super::error;
use axum::{
    body::Bytes,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use butterpollo_session::mcp_bridge::unix_time_ms;
use butterpollo_stream::{mcp_bridge::active_bridge, state::Shared};
use rubylight_native_api::mcp_ipc::{AgentActionEntry, assist::AssistRight};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const PATH: &str = "/api/assistant";
const MAX_BODY: usize = 1024;
/// How long after an agent's last action a click may still be its own: it can press the
/// button, give up control and so let the release finish the click.
const AGENT_CLICK_MS: u64 = 10_000;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Click {
    Allow {
        id: String,
    },
    /// One more right for the access `id`, on or off.
    Right {
        id: String,
        right: AssistRight,
        on: bool,
    },
    Deny {
        id: String,
    },
    End,
    Apply {
        id: String,
    },
    Decline {
        id: String,
    },
    Undo {
        id: String,
    },
}

pub(super) async fn handle(h: &Shared, method: Method, body: Bytes) -> Response {
    let click = match method {
        Method::GET => None,
        Method::POST if body.len() > MAX_BODY => {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large.");
        }
        Method::POST => match serde_json::from_slice::<Click>(&body) {
            Ok(click) => Some(click),
            Err(_) => return error(StatusCode::BAD_REQUEST, "Unknown assistant action."),
        },
        _ => return error(StatusCode::METHOD_NOT_ALLOWED, "Use GET or POST."),
    };
    let h = h.clone();
    // Applying writes the settings file.
    match tokio::task::spawn_blocking(move || run(&h, click)).await {
        Ok(Ok(value)) => axum::Json(value).into_response(),
        Ok(Err(message)) => error(StatusCode::CONFLICT, &message),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

/// Whether an assistant waits for the owner's answer, and whether one has access.
pub(super) fn open(h: &Shared) -> (bool, bool) {
    active_bridge(h).map_or((false, false), |bridge| {
        (bridge.assist().waiting(), bridge.assist().has_access())
    })
}

fn run(h: &Shared, click: Option<Click>) -> Result<Value, String> {
    let Some(bridge) = active_bridge(h) else {
        return match click {
            None => Ok(json!({
                "status": true, "enabled": false, "pending": null, "grant": null,
                "activity": [], "proposals": [], "devices": [],
            })),
            Some(_) => Err("AI troubleshooting is off.".into()),
        };
    };
    // An assistant steering the mouse on this PC could click here itself.
    if matches!(
        click,
        Some(Click::Allow { .. } | Click::Right { on: true, .. } | Click::Apply { .. })
    ) {
        let now = unix_time_ms();
        let agent = bridge.hud_snapshot(now);
        // A clock set back makes an entry look new, which only refuses longer.
        let lately =
            |entry: &AgentActionEntry| now.saturating_sub(entry.timestamp_ms) < AGENT_CLICK_MS;
        if agent.active || agent.recent_actions.iter().any(lately) {
            return Err("An AI agent controls this PC, or did so a moment ago. Pause it, wait ten seconds, then decide.".into());
        }
    }
    let service = bridge.assist();
    let gone = "This request is no longer open.";
    let answered = |open: bool| open.then_some(()).ok_or_else(|| gone.to_owned());
    match click {
        None => {}
        Some(Click::Allow { id }) => answered(service.allow(&id))?,
        Some(Click::Right { id, right, on }) => answered(service.set_right(&id, right, on))?,
        Some(Click::Deny { id }) => answered(service.deny(&id))?,
        // Ending twice is what the owner wanted either way.
        Some(Click::End) => {
            service.end();
        }
        Some(Click::Apply { id }) => service.apply(&id).map_err(|why| why.to_string())?,
        Some(Click::Decline { id }) => service.decline(&id).map_err(|why| why.to_string())?,
        Some(Click::Undo { id }) => service.undo(&id).map_err(|why| why.to_string())?,
    }
    let mut value = service.console();
    value["status"] = json!(true);
    Ok(value)
}

#[cfg(test)]
mod tests;
