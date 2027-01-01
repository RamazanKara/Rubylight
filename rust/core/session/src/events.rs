//! Host lifecycle events: vocabulary, bounded catch-up ring, wildcard matching,
//! and sanitized environment projection for command hooks.
//!
//! Pure and runtime-agnostic: the host's stream/web layers wrap [`EventBus`]
//! with async broadcast channels for SSE (`GET /api/v1/events`) without coupling
//! `butterpollo-session` to `tokio`. Every JSON envelope keeps `schema_version`
//! additive-only within v1 (`docs/designs/00-protocol-reservations.md` §10.5–10.6).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current schema version of [`HostEvent`] JSON payloads.
pub const SCHEMA_VERSION: u32 = 1;

/// Maximum events retained in the in-memory catch-up ring for `since` replay.
pub const RING_CAPACITY: usize = 1024;

/// Maximum length of a flattened `RL_EVENT_*` leaf value (bytes, UTF-8 boundary safe).
pub const MAX_ENV_VALUE_BYTES: usize = 4096;

/// All reserved host event names: existing webhook names plus §10.6 additions.
pub const EVENTS: &[&str] = &[
    // Existing webhook events (`crate::webhook::EVENTS`)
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
    // Reserved §10.6 lifecycle events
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

    /// Returns the device certificate fingerprint carried by this event, if any.
    pub fn fingerprint(&self) -> Option<&str> {
        self.data
            .get("fingerprint")
            .and_then(Value::as_str)
            .or_else(|| {
                self.data
                    .get("device")
                    .and_then(|v| v.get("fingerprint"))
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                self.data
                    .get("client")
                    .and_then(|v| v.get("fingerprint"))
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
                        match id {
                            Value::String(s) if s == want => return true,
                            Value::Number(n) if n.to_string() == want => return true,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(app_id) = self.data.get("app_id") {
            match app_id {
                Value::String(s) if s == want => return true,
                Value::Number(n) if n.to_string() == want => return true,
                _ => {}
            }
        }
        false
    }

    /// Checks whether `want` matches this event's preset id or name (ASCII case-insensitive).
    pub fn matches_preset(&self, want: &str) -> bool {
        matches_id_or_name(self.data.get("preset"), want, true)
    }

    /// Checks whether `want` matches this event's profile id.
    pub fn matches_profile(&self, want: &str) -> bool {
        matches_id_or_name(self.data.get("profile"), want, false)
    }
}

fn matches_id_or_name(value: Option<&Value>, want: &str, match_name: bool) -> bool {
    match value {
        Some(Value::String(s)) => s == want || (match_name && s.eq_ignore_ascii_case(want)),
        Some(Value::Object(map)) => {
            if map.get("id").and_then(Value::as_str) == Some(want) {
                return true;
            }
            match_name
                && map
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(want))
        }
        _ => false,
    }
}

/// Validates a hook or SSE event pattern: either an exact non-empty event name
/// (ASCII alphanumeric, `.`, `_`, `-`) or a `domain.*` prefix wildcard.
pub fn is_valid_pattern(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() || trimmed != pattern {
        return false;
    }
    if let Some(domain) = trimmed.strip_suffix(".*") {
        return !domain.is_empty()
            && !domain.contains('*')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && domain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    }
    if trimmed.contains('*') {
        return false;
    }
    !trimmed.starts_with('.')
        && !trimmed.ends_with('.')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Returns `true` when `pattern` matches `event`: exact name or `domain.*` prefix.
///
/// For example, `"stream.*"` matches `"stream.started"` and `"stream.ended"`
/// but not `"stream"` or `"streaming.started"`.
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
    /// Matching events strictly newer than the requested `since_seq`, in order.
    pub events: Vec<HostEvent>,
    /// `true` if one or more events after `since_seq` were already evicted from
    /// the ring and the caller must resync from REST snapshots.
    pub dropped: bool,
    /// Latest sequence number emitted by the bus (`0` if none yet).
    pub latest_seq: u64,
}

struct BusState {
    next_seq: u64,
    ring: VecDeque<HostEvent>,
    capacity: usize,
}

/// Bounded in-memory catch-up ring with monotonic sequence numbers.
///
/// [`Self::emit`] never blocks on consumers and recovers from poisoned mutexes.
pub struct EventBus {
    state: Mutex<BusState>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(RING_CAPACITY)
    }
}

impl EventBus {
    /// Creates an event bus retaining at most `capacity` recent events (minimum 1).
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(BusState {
                next_seq: 1,
                ring: VecDeque::with_capacity(capacity.clamp(1, RING_CAPACITY)),
                capacity: capacity.max(1),
            }),
        }
    }

    /// Emits `event` stamped with the current UNIX time in milliseconds.
    pub fn emit(&self, event: &str, data: Value) -> HostEvent {
        self.emit_at(event, data, now_unix_ms())
    }

    /// Emits `event` with an explicit timestamp (useful for deterministic tests).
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

    /// Latest sequence number emitted by this bus, or `0` before the first event.
    pub fn latest_seq(&self) -> u64 {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.next_seq.saturating_sub(1)
    }

    /// Returns events with `seq > since_seq` matching `patterns` (if supplied).
    ///
    /// When `since_seq` predates the oldest retained event, `dropped` is `true`
    /// so the subscriber knows to resync state before trusting the tail.
    pub fn replay_since(&self, since_seq: u64, patterns: Option<&[String]>) -> ReplayBatch {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let latest_seq = state.next_seq.saturating_sub(1);
        let oldest_seq = state.ring.front().map(|e| e.seq);
        let dropped = since_seq > latest_seq
            || match oldest_seq {
                Some(oldest) => since_seq.saturating_add(1) < oldest,
                None => false,
            };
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

/// Projects `ev` into sanitized `RL_EVENT_*` environment pairs for a hook process.
///
/// Control characters (including `\r`, `\n`, `\0`) are stripped from values so
/// device or app names cannot inject newlines into shell scripts.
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
    let json = serde_json::to_string(ev).unwrap_or_else(|_| "{}".to_owned());
    out.push(("RL_EVENT_JSON".into(), strip_controls(&json)));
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
    use serde_json::json;

    #[test]
    fn event_catalog_includes_every_webhook_event() {
        for name in crate::webhook::EVENTS {
            assert!(
                EVENTS.contains(name),
                "EVENTS is missing webhook event {name:?}"
            );
        }
        for name in HOLDABLE_EVENTS {
            assert!(
                EVENTS.contains(name),
                "EVENTS is missing holdable event {name:?}"
            );
        }
    }

    #[test]
    fn pattern_validation_and_matching() {
        assert!(is_valid_pattern("stream.started"));
        assert!(is_valid_pattern("stream.*"));
        assert!(is_valid_pattern("game.launching"));
        assert!(!is_valid_pattern(""));
        assert!(!is_valid_pattern("*"));
        assert!(!is_valid_pattern(".*"));
        assert!(!is_valid_pattern("stream*"));
        assert!(!is_valid_pattern("stream.*.*"));
        assert!(!is_valid_pattern(" stream.started"));
        assert!(!is_valid_pattern(".stream"));
        assert!(!is_valid_pattern("stream."));

        assert!(kind_matches("stream.started", "stream.started"));
        assert!(!kind_matches("stream.started", "stream.ended"));
        assert!(kind_matches("stream.*", "stream.started"));
        assert!(kind_matches("stream.*", "stream.a.b"));
        assert!(!kind_matches("stream.*", "stream"));
        assert!(!kind_matches("stream.*", "stream."));
        assert!(!kind_matches("stream.*", "streaming.started"));
    }

    #[test]
    fn ring_replays_in_order_filters_and_reports_overflow() {
        let bus = EventBus::new(3);
        assert_eq!(bus.latest_seq(), 0);
        let empty = bus.replay_since(0, None);
        assert!(!empty.dropped);
        assert!(empty.events.is_empty());

        bus.emit_at("stream.started", json!({"n": 1}), 100);
        bus.emit_at("game.launching", json!({"n": 2}), 200);
        bus.emit_at("stream.ended", json!({"n": 3}), 300);

        let batch = bus.replay_since(1, None);
        assert!(!batch.dropped);
        assert_eq!(batch.latest_seq, 3);
        assert_eq!(
            batch.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 3]
        );

        let filtered = bus.replay_since(0, Some(&["stream.*".to_owned()]));
        assert!(!filtered.dropped);
        assert_eq!(
            filtered
                .events
                .iter()
                .map(|e| e.event.as_str())
                .collect::<Vec<_>>(),
            vec!["stream.started", "stream.ended"]
        );

        // Emit two more so seq 1 and 2 are evicted.
        bus.emit_at("host.sleeping", json!({"n": 4}), 400);
        bus.emit_at("host.waking", json!({"n": 5}), 500);

        let overflow = bus.replay_since(1, None);
        assert!(overflow.dropped);
        assert_eq!(
            overflow.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );

        // Asking exactly at the oldest - 1 (seq 2) keeps every retained event without dropping.
        let exact = bus.replay_since(2, None);
        assert!(!exact.dropped);
        assert_eq!(exact.events.len(), 3);

        // A cursor ahead of latest_seq (e.g. after a host restart) requires resync.
        let restarted = bus.replay_since(99, None);
        assert!(restarted.dropped);
        assert!(restarted.events.is_empty());
    }

    #[test]
    fn flatten_env_strips_control_characters_and_nested_keys() {
        let ev = HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 42,
            time_unix_ms: 123456,
            event: "game.launching".into(),
            data: json!({
                "device": {"name": "Living\r\nRoom\0TV", "uuid": "abc"},
                "app": {"id": 7, "name": "Hades"},
                "hdr": true,
                "ignored_null": null,
                "ignored_arr": [1, 2]
            }),
        };
        let env: std::collections::BTreeMap<_, _> = flatten_env(&ev).into_iter().collect();
        assert_eq!(env.get("RL_EVENT_SEQ").map(String::as_str), Some("42"));
        assert_eq!(
            env.get("RL_EVENT_NAME").map(String::as_str),
            Some("game.launching")
        );
        assert_eq!(
            env.get("RL_EVENT_DATA_DEVICE_NAME").map(String::as_str),
            Some("LivingRoomTV")
        );
        assert_eq!(
            env.get("RL_EVENT_DATA_APP_ID").map(String::as_str),
            Some("7")
        );
        assert_eq!(
            env.get("RL_EVENT_DATA_HDR").map(String::as_str),
            Some("true")
        );
        assert!(!env.contains_key("RL_EVENT_DATA_IGNORED_NULL"));
        assert!(!env.contains_key("RL_EVENT_DATA_IGNORED_ARR"));
        assert!(!env["RL_EVENT_JSON"].contains('\0'));
    }

    #[test]
    fn identity_helpers_cover_device_and_app_shapes() {
        let ev = HostEvent {
            schema_version: 1,
            seq: 1,
            time_unix_ms: 0,
            event: "game.launching".into(),
            data: json!({
                "device": {"name": "Deck", "fingerprint": "AbCd"},
                "app": {"id": 12, "name": "Portal"},
                "preset": {"id": "p1", "name": "Balanced"},
                "profile": {"id": "prof-1"}
            }),
        };
        assert_eq!(ev.client_name(), Some("Deck"));
        assert_eq!(ev.fingerprint(), Some("AbCd"));
        assert!(ev.matches_app("12"));
        assert!(ev.matches_app("Portal"));
        assert!(!ev.matches_app("Other"));
        assert!(ev.matches_preset("p1"));
        assert!(ev.matches_preset("balanced"));
        assert!(ev.matches_profile("prof-1"));
        assert!(!ev.matches_profile("prof-2"));
    }
}
