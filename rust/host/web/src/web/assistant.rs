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
    Requests {
        on: bool,
    },
    Acknowledge,
    RestoreShortcut,
    /// Separate owner confirmation, scoped to this request only.
    SignedIn {
        id: String,
    },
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

pub(super) async fn handle(h: &Shared, method: Method, body: Bytes, local: bool) -> Response {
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
    match tokio::task::spawn_blocking(move || {
        let mut status = run(&h, click)?;
        status["local"] = json!(local);
        if local && status["requests"] == true {
            use rubylight_native_api::mcp_ipc::{McpTarget, setup::Setup};
            status["setup"] = json!(Setup::installed(McpTarget::Host));
        }
        Ok::<_, String>(status)
    })
    .await
    {
        Ok(Ok(value)) => axum::Json(value).into_response(),
        Ok(Err(message)) => error(StatusCode::CONFLICT, &message),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

/// Whether an assistant waits for the owner's answer, and whether one has access.
pub(super) fn open(h: &Shared) -> (bool, bool) {
    active_bridge(h).map_or((false, false), |bridge| {
        let hud = bridge.hud_snapshot(unix_time_ms());
        (
            bridge.assist().waiting()
                || matches!(
                    hud.state,
                    rubylight_native_api::mcp_ipc::AgentState::AwaitingApproval
                ),
            bridge.assist().has_access() || hud.active,
        )
    })
}

fn run(h: &Shared, click: Option<Click>) -> Result<Value, String> {
    let click = match click {
        Some(Click::Requests { on }) => {
            if on
                && active_bridge(h)
                    .is_some_and(|bridge| bridge.dispatcher().decisions_blocked(unix_time_ms()))
            {
                return Err("Pause control and wait ten seconds before deciding.".into());
            }
            super::config::save_setting(h, "mcp_allow_requests", |_| Ok(on.to_string()))
                .map_err(|e| e.to_string())?;
            if !on && let Some(bridge) = active_bridge(h) {
                bridge.assist().set_enabled(false);
                let mut config = bridge.dispatcher().config();
                config.enabled = false;
                let _ = bridge.update_config(config);
            }
            None
        }
        Some(Click::Acknowledge) => {
            super::config::save_setting(h, "mcp_local_notice", |_| Ok(String::new()))
                .map_err(|e| e.to_string())?;
            None
        }
        Some(Click::RestoreShortcut) => {
            if active_bridge(h)
                .is_some_and(|bridge| bridge.dispatcher().decisions_blocked(unix_time_ms()))
            {
                return Err("End control before changing the shortcut.".into());
            }
            super::config::save_setting(h, "mcp_local_shortcut", |_| Ok(String::new()))
                .map_err(|e| e.to_string())?;
            None
        }
        other => other,
    };
    let (on, notice, target) = {
        let config = h.config.read().unwrap_or_else(|e| e.into_inner());
        (
            config.boolean("mcp_allow_requests", false),
            config.integer("mcp_local_notice", 0),
            config.get("mcp_local_target", "ask").to_owned(),
        )
    };
    let Some(bridge) = active_bridge(h) else {
        return match click {
            None => Ok(json!({
                "status": true, "enabled": false, "pending": null, "grant": null, "requests":on, "notice":notice,
                "activity": [], "proposals": [], "devices": [],
            })),
            Some(_) => Err("AI troubleshooting is off.".into()),
        };
    };
    // An assistant steering the mouse on this PC could click here itself.
    if matches!(
        click,
        Some(
            Click::Allow { .. }
                | Click::Right { on: true, .. }
                | Click::Apply { .. }
                | Click::Undo { .. }
        )
    ) {
        let now = unix_time_ms();
        let agent = bridge.hud_snapshot(now);
        // A clock set back makes an entry look new, which only refuses longer.
        let lately =
            |entry: &AgentActionEntry| now.saturating_sub(entry.timestamp_ms) < AGENT_CLICK_MS;
        if bridge.dispatcher().decisions_blocked(now) || agent.recent_actions.iter().any(lately) {
            return Err("An AI agent controls this PC, or did so a moment ago. Pause it, wait ten seconds, then decide.".into());
        }
    }
    let service = bridge.assist();
    let gone = "This request is no longer open.";
    let answered = |open: bool| open.then_some(()).ok_or_else(|| gone.to_owned());
    match click {
        None => {}
        Some(Click::Requests { .. } | Click::Acknowledge | Click::RestoreShortcut) => {
            unreachable!()
        }
        Some(Click::SignedIn { id }) => {
            if !on || target != "ask" {
                return Err("The approved display cannot be changed.".into());
            }
            bridge
                .dispatcher()
                .approve_signed_in_for_request(&id, unix_time_ms())
                .map_err(|_| {
                    "The request ended, the desktop changed or the access notice could not be shown.".to_owned()
                })?;
        }
        Some(Click::Allow { id }) => {
            if !service.allow(&id) {
                if service.console()["pending"]["id"].as_str() == Some(id.as_str()) {
                    return Err("Rubylight could not show the access notice on this desktop. Check that the PC is unlocked and the notice can stay visible, then try again.".into());
                }
                return Err(gone.into());
            }
        }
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
    value["requests"] = json!(on);
    value["notice"] = json!(notice);
    value["agent"] = super::workstations::agent_hud_json(h).unwrap_or_default();
    value["target"] = json!(target);
    value["separate_available"] = json!(cfg!(windows));
    Ok(value)
}

#[cfg(test)]
mod tests;
