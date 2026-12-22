//! The start page's stream tip: what to show, the owner's answer and the way back
//! (`butterpollo_stream::stream_tips`). For the signed-in console only; no token has a scope.

use anyhow::Context;
use butterpollo_stream::{
    state::Shared,
    stream_tips::{self, View},
};
use rubylight_native_api::advice::Answer;
use serde_json::{Value, json};

pub(super) fn handle(h: &Shared, method: &str, path: &str, data: &Value) -> anyhow::Result<Value> {
    Ok(match (method, path) {
        ("GET", "/api/advice") => reply(stream_tips::view(h)),
        // "OK" on the card that says what was set.
        ("POST", "/api/advice/answer") if data["answer"] == "done" => reply(stream_tips::done(h)?),
        ("POST", "/api/advice/answer") => {
            let id = data
                .get("id")
                .and_then(Value::as_str)
                .context("id is missing")?;
            let answer: Answer = data
                .get("answer")
                .cloned()
                .and_then(|answer| serde_json::from_value(answer).ok())
                .context("answer must be accept or dismiss")?;
            reply(stream_tips::answer(h, id, answer)?)
        }
        ("POST", "/api/advice/undo") => reply(stream_tips::undo(h)?),
        _ => anyhow::bail!("unknown API endpoint"),
    })
}

fn reply(view: View) -> Value {
    json!({"status": true, "tip": view.tip, "applied": view.applied})
}
