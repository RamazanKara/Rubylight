//! Saves the one-click display choice for games that offer HDR only on a real HDR display
//! (`butterpollo_session::card_hdr`), for the console and the Stream Doctor alike.
use anyhow::{Context, Result};
use butterpollo_media_policy::hdr_picture::{Plan, Screen};
use butterpollo_session::{card_hdr, state::App};
use butterpollo_stream::state::Shared;
use serde_json::{Value, json};
use std::sync::PoisonError;

fn is(app: &App, uuid: &str) -> bool {
    app.extra.get("uuid").and_then(Value::as_str) == Some(uuid)
}

/// The PC's displays; none when Windows does not list them, which reads as "connect one".
pub(crate) fn screens() -> Vec<Screen> {
    butterpollo_win_display::display::screens().unwrap_or_else(|error| {
        tracing::warn!(error = %format!("{error:#}"), "the PC's HDR displays cannot be read");
        Vec::new()
    })
}

/// The library's app `uuid`.
pub(crate) fn app(h: &Shared, uuid: &str) -> Option<App> {
    let apps = h.apps.read().unwrap_or_else(PoisonError::into_inner);
    apps.iter().find(|app| is(app, uuid)).cloned()
}

/// The running game's app, `None` while another thread holds it.
pub(crate) fn running(h: &Shared) -> Option<App> {
    let id = h.try_current_app()?.as_ref().map(|app| app.id)?;
    let apps = h.apps.read().unwrap_or_else(PoisonError::into_inner);
    apps.iter().find(|app| app.id() == id).cloned()
}

/// `POST /api/apps/hdr-display` with `uuid` and `action`: `play` on the HDR display, `undo`, and
/// `hdr10` or `windows` for how the game's picture is read there. Answers with the plan after it.
pub(crate) fn console(h: &Shared, data: &Value) -> Result<Value> {
    let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or_default();
    let uuid = text("uuid");
    let action = text("action");
    anyhow::ensure!(
        matches!(action, "play" | "undo" | "hdr10" | "windows"),
        "action must be play, undo, hdr10 or windows"
    );
    let screens = screens();
    let view = h.change_app(uuid, |app| {
        let plan = card_hdr::plan(app, &screens).context("this game asks Windows for HDR")?;
        match (action, plan) {
            ("undo", _) => anyhow::ensure!(
                card_hdr::undo(app),
                "There is nothing to undo: this game's display settings were chosen in its own settings. Change them there."
            ),
            ("play", Plan::PlayOn(screen)) => card_hdr::play_on(app, &screen),
            ("play", Plan::Connect) => anyhow::bail!(
                "No HDR display is connected to this PC's graphics card. Connect an HDR monitor or TV, or a dummy plug that reports HDR, then try again."
            ),
            ("play", Plan::Ready(_)) => {}
            _ => card_hdr::read_as_hdr10(app, action == "hdr10"),
        }
        Ok(card_hdr::plan(app, &screens).map(|plan| card_hdr::view(app, &plan)))
    })?;
    Ok(json!({"status": true, "uuid": uuid, card_hdr::VIEW: view}))
}
