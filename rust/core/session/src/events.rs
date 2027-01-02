//! Host lifecycle events: vocabulary, bounded catch-up ring, wildcard matching,
//! and sanitized environment projection for command hooks.
//!
//! Pure and runtime-agnostic. Every JSON envelope keeps `schema_version`
//! additive-only within v1 (`docs/designs/00-protocol-reservations.md` §10.5–10.6).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: u32 = 1;
pub const RING_CAPACITY: usize = 1024;
/// Maximum byte length of a flattened `RL_EVENT_*` leaf value (UTF-8 boundary safe).
pub const MAX_ENV_VALUE_BYTES: usize = 4096;
/// Maximum byte length of `RL_EVENT_JSON` so Windows environment blocks stay bounded.
pub const MAX_JSON_BYTES: usize = 16 * 1024;

/// Reserved host event names: existing webhook names plus §10.6 additions.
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
    "stream.started",
    "stream.ended",
    "game.launching",
    "access.requested",
    "access.expiring",
    "access.ended",
    "host.sleeping",
    "host.waking",
    "display.disturbed",
    "display.recovered",
    "console.switching",
];

/// Events on which a hook may set `hold: true`.
pub const HOLDABLE_EVENTS: &[&str] = &["game.launching", "host.sleeping"];

/// One host lifecycle event stored in the catch-up ring and handed to hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEvent {
    pub schema_version: u32,
    pub seq: u64,
    pub time_unix_ms: u64,
    pub event: String,
    pub data: Value,
}

impl HostEvent {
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

/// Result of replaying missed events from an [`EventBus`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayBatch {
    pub events: Vec<HostEvent>,
    pub dropped: bool,
    pub latest_seq: u64,
}

struct BusState {
    next_seq: u64,
    ring: VecDeque<HostEvent>,
    capacity: usize,
}

/// Bounded in-memory catch-up ring with monotonic sequence numbers.
pub struct EventBus {
    state: Mutex<BusState>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(RING_CAPACITY)
    }
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(BusState {
                next_seq: 1,
                ring: VecDeque::with_capacity(capacity.clamp(1, RING_CAPACITY)),
                capacity: capacity.max(1),
            }),
        }
    }

    pub fn emit(&self, event: &str, data: Value) -> HostEvent {
        self.emit_at(event, data, now_unix_ms())
    }

    pub fn emit_at(&self, event: &str, data: Value, time_unix_ms: u64) -> HostEvent {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let seq = state.next_seq;
        state.next_seq = state.next_seq.saturating_add(1);
        let ev = HostEvent {
            schema_version: SCHEMA_VERSION,
            seq,
            time_unix_ms,
            event: event.to_owned(),
            data,
        };
        if state.ring.len() == state.capacity {
            state.ring.pop_front();
        }
        state.ring.push_back(ev.clone());
        ev
    }

    pub fn latest_seq(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .next_seq
            .saturating_sub(1)
    }

    pub fn replay_since(&self, since_seq: u64, patterns: Option<&[String]>) -> ReplayBatch {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let latest_seq = state.next_seq.saturating_sub(1);
        let dropped = since_seq > latest_seq
            || state
                .ring
                .front()
                .is_some_and(|oldest| since_seq.saturating_add(1) < oldest.seq);
        let events = state
            .ring
            .iter()
            .filter(|ev| ev.seq > since_seq)
            .filter(|ev| match patterns {
                None | Some([]) => true,
                Some(pats) => pats.iter().any(|p| kind_matches(p, &ev.event)),
            })
            .cloned()
            .collect();
        ReplayBatch {
            events,
            dropped,
            latest_seq,
        }
    }
}

/// Serializes `ev` as JSON for stdin (uncapped) or `RL_EVENT_JSON` (capped to [`MAX_JSON_BYTES`]).
pub fn event_json(ev: &HostEvent) -> String {
    serde_json::to_string(ev).unwrap_or_else(|_| "{}".to_owned())
}

/// Projects `ev` into sanitized, size-capped `RL_EVENT_*` environment pairs.
/// Control characters are stripped; values never enter any command line.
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

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_catalog_includes_every_webhook_and_holdable_event() {
        for name in crate::webhook::EVENTS.iter().chain(HOLDABLE_EVENTS) {
            assert!(EVENTS.contains(name), "EVENTS missing {name:?}");
        }
    }

    #[test]
    fn pattern_validation_and_matching() {
        assert!(is_valid_pattern("stream.started"));
        assert!(is_valid_pattern("stream.*"));
        for bad in [
            "",
            "*",
            ".*",
            "stream*",
            "stream.*.*",
            " stream",
            ".a",
            "a.",
        ] {
            assert!(!is_valid_pattern(bad), "expected invalid: {bad}");
        }
        assert!(kind_matches("stream.*", "stream.started"));
        assert!(!kind_matches("stream.*", "stream"));
        assert!(!kind_matches("stream.*", "streaming.started"));
    }

    #[test]
    fn ring_replays_filters_reports_overflow_and_restart() {
        let bus = EventBus::new(3);
        bus.emit_at("stream.started", json!({"n": 1}), 100);
        bus.emit_at("game.launching", json!({"n": 2}), 200);
        bus.emit_at("stream.ended", json!({"n": 3}), 300);
        assert_eq!(bus.replay_since(1, None).events.len(), 2);
        assert_eq!(
            bus.replay_since(0, Some(&["stream.*".into()])).events.len(),
            2
        );
        bus.emit_at("host.sleeping", json!({"n": 4}), 400);
        bus.emit_at("host.waking", json!({"n": 5}), 500);
        assert!(bus.replay_since(1, None).dropped);
        assert!(!bus.replay_since(2, None).dropped);
        assert!(bus.replay_since(99, None).dropped);
    }

    #[test]
    fn flatten_env_strips_controls_and_caps_json_size() {
        let ev = HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 42,
            time_unix_ms: 1234,
            event: "game.launching".into(),
            data: json!({
                "device": {"name": "Living\r\nRoom\0TV"},
                "app": {"id": 7, "name": "Hades"},
                "blob": "x".repeat(MAX_JSON_BYTES + 2048),
            }),
        };
        let env: std::collections::BTreeMap<_, _> = flatten_env(&ev).into_iter().collect();
        assert_eq!(env["RL_EVENT_DATA_DEVICE_NAME"], "LivingRoomTV");
        assert!(env["RL_EVENT_DATA_BLOB"].len() <= MAX_ENV_VALUE_BYTES);
        assert!(env["RL_EVENT_JSON"].len() <= MAX_JSON_BYTES);
        let parsed: Value = serde_json::from_str(&env["RL_EVENT_JSON"]).unwrap();
        assert_eq!(parsed["truncated"], json!(true));
        assert_eq!(parsed["seq"], json!(42));
    }

    #[test]
    fn identity_helpers_cover_device_and_app_shapes() {
        let ev = HostEvent {
            schema_version: 1,
            seq: 1,
            time_unix_ms: 0,
            event: "game.launching".into(),
            data: json!({
                "device": {"name": "Deck & TV"},
                "app": {"id": 12, "name": "Portal"},
            }),
        };
        assert_eq!(ev.client_name(), Some("Deck & TV"));
        assert!(ev.matches_app("12"));
        assert!(ev.matches_app("Portal"));
        assert!(!ev.matches_app("Other"));
    }
}
