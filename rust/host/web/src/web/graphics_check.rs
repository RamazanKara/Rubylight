//! `/api/graphics-check`: the graphics card check under Help
//! (`butterpollo_stream::state::graphics_check`). For the signed-in console only; no token has a
//! scope. The report goes nowhere but into the console that asked for it.

use butterpollo_stream::{state::Shared, win_bridge};
use serde_json::{Value, json};

pub(super) const PATH: &str = "/api/graphics-check";

pub(super) fn handle(h: &Shared, method: &str, data: &Value) -> anyhow::Result<Value> {
    if method == "POST" {
        match data["action"].as_str() {
            Some("start") => h
                .start_graphics_check(win_bridge::check_graphics)
                .map_err(anyhow::Error::msg)?,
            Some("stop") => h.graphics_check.stop(),
            Some("forget") => h.graphics_check.forget(),
            _ => anyhow::bail!("action must be start, stop or forget"),
        }
    }
    Ok(json!({"status": true, "check": h.graphics_check.progress()}))
}
