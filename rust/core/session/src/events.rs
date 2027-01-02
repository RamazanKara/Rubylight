//! Host lifecycle events: vocabulary, pattern matching, and sanitized env projection
//! for command hooks.
//!
//! Lists only events the host actually emits today (`crate::webhook::EVENTS` plus
//! `game.launching`). Event data arrives only via `RL_EVENT_*` environment variables
//! (size-capped, control characters stripped) and JSON on standard input.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: u32 = 1;
/// Maximum byte length of a flattened `RL_EVENT_*` leaf value (UTF-8 boundary safe).
pub const MAX_ENV_VALUE_BYTES: usize = 4096;
/// Maximum byte length of `RL_EVENT_JSON` so Windows environment blocks stay bounded.
pub const MAX_JSON_BYTES: usize = 16 * 1024;

/// Events the host actually emits today (`crate::webhook::EVENTS` plus `game.launching`).
pub const EVENTS: &[&str] = &[
    "pairing.paired",
    "pairing.unpaired",
    "app.started",
    "app.stopped",
    "session.started",
    "session.ended",
    "power.restart",
    "power.shutdown",
    "power.hibernate",
    "update.started",
    "game.launching",
];

/// Events on which a hook may set `hold: true`.
pub const HOLDABLE_EVENTS: &[&str] = &["game.launching"];

/// One host lifecycle event handed to command hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEvent {
    pub schema_version: u32,
    pub seq: u64,
    pub time_unix_ms: u64,
    pub event: String,
    pub data: Value,
}

impl HostEvent {
    /// Creates an event stamped with the current UNIX time and `seq`.
    pub fn now(seq: u64, event: &str, data: Value) -> Self {
        let time_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        Self {
            schema_version: SCHEMA_VERSION,
            seq,
            time_unix_ms,
            event: event.to_owned(),
            data,
        }
    }

    /// Returns the client/device name carried by this event, if any.
    pub fn client_name(&self) -> Option<&str> {
        self.data
            .get("client")
            .and_then(|v| match v {
                Value::String(s) => Some(s.as_str()),
                Value::Object(map) => map.get("name").and_then(Value::as_str),
                _ => None,
            })
            .or_else(|| {
                self.data
                    .get("device")
                    .and_then(|v| v.get("name"))
                    .and_then(Value::as_str)
            })
            .filter(|s| !s.is_empty())
    }

    /// Checks whether `want` matches this event's app id (decimal) or name.
    pub fn matches_app(&self, want: &str) -> bool {
        if let Some(app) = self.data.get("app") {
            match app {
                Value::String(name) if name == want => return true,
                Value::Number(id) if id.to_string() == want => return true,
                Value::Object(map) => {
                    if map.get("name").and_then(Value::as_str) == Some(want) {
                        return true;
                    }
                    if let Some(id) = map.get("id") {
                        return match id {
                            Value::String(s) => s == want,
                            Value::Number(n) => n.to_string() == want,
                            _ => false,
                        };
                    }
                }
                _ => {}
            }
        }
        match self.data.get("app_id") {
            Some(Value::String(s)) => s == want,
            Some(Value::Number(n)) => n.to_string() == want,
            _ => false,
        }
    }
}

/// Lock-free monotonic event sequence counter.
pub struct EventSeq(AtomicU64);

impl Default for EventSeq {
    fn default() -> Self {
        Self(AtomicU64::new(1))
    }
}

impl EventSeq {
    pub fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}

/// Validates an exact event name or `domain.*` wildcard prefix.
pub fn is_valid_pattern(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() || trimmed != pattern {
        return false;
    }
    let body = trimmed.strip_suffix(".*").unwrap_or(trimmed);
    !body.is_empty()
        && !body.contains('*')
        && !body.starts_with('.')
        && !body.ends_with('.')
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Returns `true` when `pattern` matches `event` (exact or `domain.*`).
pub fn kind_matches(pattern: &str, event: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix(".*") {
        return event
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1);
    }
    pattern == event
}

/// Serializes `ev` as JSON for stdin (uncapped) or `RL_EVENT_JSON` (capped to [`MAX_JSON_BYTES`]).
pub fn event_json(ev: &HostEvent) -> String {
    serde_json::to_string(ev).unwrap_or_else(|_| "{}".to_owned())
}

/// Projects `ev` into sanitized, size-capped `RL_EVENT_*` environment pairs.
pub fn flatten_env(ev: &HostEvent) -> Vec<(String, String)> {
    let mut out = vec![
        (
            "RL_EVENT_SCHEMA_VERSION".into(),
            ev.schema_version.to_string(),
        ),
        ("RL_EVENT_SEQ".into(), ev.seq.to_string()),
        ("RL_EVENT_TIME_UNIX_MS".into(), ev.time_unix_ms.to_string()),
        ("RL_EVENT_NAME".into(), sanitize_env_value(&ev.event)),
    ];
    let raw_json = strip_controls(&event_json(ev));
    let env_json = if raw_json.len() <= MAX_JSON_BYTES {
        raw_json
    } else {
        json!({
            "schema_version": ev.schema_version,
            "seq": ev.seq,
            "time_unix_ms": ev.time_unix_ms,
            "event": sanitize_env_value(&ev.event),
            "truncated": true
        })
        .to_string()
    };
    out.push(("RL_EVENT_JSON".into(), env_json));
    walk_env("RL_EVENT_DATA", &ev.data, &mut out);
    out
}

fn walk_env(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let seg: String = k
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() {
                            c.to_ascii_uppercase()
                        } else {
                            '_'
                        }
                    })
                    .collect();
                walk_env(&format!("{prefix}_{seg}"), v, out);
            }
        }
        Value::String(s) => out.push((prefix.to_owned(), sanitize_env_value(s))),
        Value::Bool(b) => out.push((prefix.to_owned(), b.to_string())),
        Value::Number(n) => out.push((prefix.to_owned(), n.to_string())),
        Value::Null | Value::Array(_) => {}
    }
}

fn strip_controls(input: &str) -> String {
    input.chars().filter(|c| !c.is_control()).collect()
}

fn sanitize_env_value(input: &str) -> String {
    let cleaned = strip_controls(input);
    if cleaned.len() <= MAX_ENV_VALUE_BYTES {
        return cleaned;
    }
    let mut end = MAX_ENV_VALUE_BYTES;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_catalog_matches_emitted_events() {
        for name in crate::webhook::EVENTS.iter().chain(HOLDABLE_EVENTS) {
            assert!(EVENTS.contains(name), "EVENTS missing {name:?}");
        }
        assert_eq!(EVENTS.len(), crate::webhook::EVENTS.len() + 1);
        assert_eq!(HOLDABLE_EVENTS, &["game.launching"]);
    }

    #[test]
    fn pattern_validation_and_matching() {
        assert!(is_valid_pattern("session.*"));
        for bad in ["", "*", ".*", "session*", "a.*.*", " a", ".a", "a."] {
            assert!(!is_valid_pattern(bad), "expected invalid: {bad}");
        }
        assert!(kind_matches("session.*", "session.started"));
        assert!(!kind_matches("session.*", "session"));
        assert!(!kind_matches("session.*", "sessions.started"));
    }

    #[test]
    fn flatten_env_strips_controls_and_caps_json() {
        let ev = HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 42,
            time_unix_ms: 1234,
            event: "game.launching".into(),
            data: json!({
                "device": {"name": "Living\r\nRoom\0TV"},
                "blob": "x".repeat(MAX_JSON_BYTES + 2048),
            }),
        };
        let env: std::collections::BTreeMap<_, _> = flatten_env(&ev).into_iter().collect();
        assert_eq!(env["RL_EVENT_DATA_DEVICE_NAME"], "LivingRoomTV");
        assert!(env["RL_EVENT_DATA_BLOB"].len() <= MAX_ENV_VALUE_BYTES);
        assert!(env["RL_EVENT_JSON"].len() <= MAX_JSON_BYTES);
        let parsed: Value = serde_json::from_str(&env["RL_EVENT_JSON"]).unwrap();
        assert_eq!(parsed["truncated"], json!(true));
    }
}
