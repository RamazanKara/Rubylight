//! Owner-configured command hooks and launch/sleep holds (pure host logic).
//!
//! No administrator rights and no shell: every hook is a full executable path
//! plus literal argument list (`run: Vec<String>`), always running as the
//! signed-in player with their ordinary rights. Event values arrive only via
//! sanitized `RL_EVENT_*` environment variables and JSON on standard input.
//! Logs, support bundles, and device screens expose only the hook's own name
//! from the file, never its path or arguments.

use crate::events::{HOLDABLE_EVENTS, HostEvent, is_valid_pattern, kind_matches};
use rubylight_protocol::launch_curtain::{MAX_REASON_BYTES, clip};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_HOOKS: usize = 32;
pub const MAX_CONCURRENT_HOOKS: usize = 8;
pub const MAX_HOOKS_FILE_BYTES: usize = 64 * 1024;
pub const MAX_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 4096;
pub const DEFAULT_OBSERVER_TIMEOUT_S: u32 = 30;
pub const MAX_OBSERVER_TIMEOUT_S: u32 = 600;
pub const DEFAULT_HOLD_TIMEOUT_S: u32 = 10;
pub const MAX_HOLD_TIMEOUT_S: u32 = 60;
pub const DEFAULT_HOLD_REASON: &str = "Waiting for a host script to finish.";

/// Operator hook configuration stored in `hooks.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HooksConfig {
    #[serde(default)]
    pub hooks: Vec<HookEntry>,
}

/// One command hook entry (always unprivileged, always direct exec, no shell).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookEntry {
    /// Human-facing hook name shown in logs and on the player's screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional stable identifier used for debounce tracking and fallback display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Exact event name (e.g. `game.launching`) or `domain.*` wildcard.
    pub on: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<HookFilter>,
    /// Full path to executable followed by literal arguments (`run[0]` is program).
    pub run: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Timeout in seconds (`None` => 10 s for holds, 30 s for observers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u32>,
    /// Minimum gap between observer firings in milliseconds (ignored for holds).
    #[serde(default)]
    pub debounce_ms: u64,
    /// Hold `game.launching` or `host.sleeping` until this hook completes or is dismissed.
    #[serde(default)]
    pub hold: bool,
}

/// Exact-match filters on fields actually populated by host events.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

impl HookFilter {
    pub fn matches(&self, ev: &HostEvent) -> bool {
        if let Some(want) = &self.client
            && ev.client_name() != Some(want.as_str())
        {
            return false;
        }
        if let Some(want) = &self.app
            && !ev.matches_app(want)
        {
            return false;
        }
        true
    }
}

/// Validates a hook executable path: full local path required, no UNC paths,
/// no `.bat`/`.cmd` batch scripts (which implicitly run `cmd.exe`), no NUL/controls.
pub fn validate_program_path(program: &str) -> Result<(), String> {
    if program.is_empty() || program.chars().any(char::is_control) {
        return Err("program path must not be empty or contain control characters".into());
    }
    if program.starts_with(r"\\") || program.starts_with("//") {
        return Err("UNC network paths are not allowed for hook programs".into());
    }
    let bytes = program.as_bytes();
    let is_win_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let is_unix_abs = program.starts_with('/');
    if !(is_win_abs || is_unix_abs) {
        return Err("hook program must use a full absolute path".into());
    }
    let lower = program.to_ascii_lowercase();
    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        return Err(
            "batch files (.bat/.cmd) are not supported; name the interpreter executable directly (for example powershell.exe or python.exe with its full path)"
                .into(),
        );
    }
    Ok(())
}

impl HookEntry {
    pub fn effective_timeout(&self) -> Duration {
        let secs = self.timeout_s.unwrap_or(if self.hold {
            DEFAULT_HOLD_TIMEOUT_S
        } else {
            DEFAULT_OBSERVER_TIMEOUT_S
        });
        let cap = if self.hold {
            MAX_HOLD_TIMEOUT_S
        } else {
            MAX_OBSERVER_TIMEOUT_S
        };
        Duration::from_secs(u64::from(secs.clamp(1, cap)))
    }

    pub fn debounce_key(&self, index: usize) -> String {
        match self.id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(id) => format!("id:{id}"),
            None => format!("idx:{index}:{}", self.on),
        }
    }

    /// Hook name from `name` or `id` only — never leaks any part of `run`.
    pub fn display_name(&self, index: usize) -> String {
        for candidate in [self.name.as_deref(), self.id.as_deref()] {
            if let Some(raw) = candidate {
                let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
                let trimmed = clean.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_owned();
                }
            }
        }
        format!("hook {}", index + 1)
    }

    /// Log-safe label: only the hook's own name and index, never path or args.
    pub fn log_label(&self, index: usize) -> String {
        format!("{} (#{})", self.display_name(index), index + 1)
    }

    /// Player-facing waiting text naming the hook and (when set) its reason.
    pub fn waiting_message(&self, index: usize) -> String {
        let name = self.display_name(index);
        let text = match self
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(reason) => format!("Waiting for {name}: {reason}"),
            None => format!("Waiting for {name}."),
        };
        sanitize_reason(Some(&text))
    }

    pub fn matches_event(&self, ev: &HostEvent) -> bool {
        kind_matches(&self.on, &ev.event) && self.filter.as_ref().is_none_or(|f| f.matches(ev))
    }
}

impl HooksConfig {
    /// Validates every entry structurally without ever echoing `run`.
    pub fn validate(&self) -> Result<(), String> {
        if self.hooks.len() > MAX_HOOKS {
            return Err(format!("too many hooks (max {MAX_HOOKS})"));
        }
        for (i, h) in self.hooks.iter().enumerate() {
            let at = |msg: &str| format!("hooks[{i}]: {msg}");
            if !is_valid_pattern(&h.on) {
                return Err(at("`on` must be an event name or `domain.*` pattern"));
            }
            let Some(program) = h.run.first() else {
                return Err(at("`run` must be a non-empty list [program, ...args]"));
            };
            if h.run.len() > MAX_ARGS + 1 {
                return Err(at(&format!("`run` has more than {MAX_ARGS} arguments")));
            }
            validate_program_path(program).map_err(|m| at(&m))?;
            if h.run
                .iter()
                .any(|arg| arg.len() > MAX_ARG_BYTES || arg.contains('\0'))
            {
                return Err(at(&format!(
                    "`run` argument exceeds {MAX_ARG_BYTES} bytes or contains NUL"
                )));
            }
            if let Some(secs) = h.timeout_s {
                let max = if h.hold {
                    MAX_HOLD_TIMEOUT_S
                } else {
                    MAX_OBSERVER_TIMEOUT_S
                };
                if secs == 0 || secs > max {
                    return Err(at(&format!("`timeout_s` must be 1–{max}")));
                }
            }
            if h.hold && !HOLDABLE_EVENTS.contains(&h.on.as_str()) {
                return Err(at(&format!(
                    "`hold` needs `on` set to one of: {}",
                    HOLDABLE_EVENTS.join(", ")
                )));
            }
            if let Some(reason) = &h.reason
                && reason.contains('\0')
            {
                return Err(at("`reason` contains a NUL byte"));
            }
        }
        Ok(())
    }

    pub fn holding_indices(&self, ev: &HostEvent) -> Vec<usize> {
        self.hooks
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.disabled && h.hold && h.matches_event(ev))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn observer_indices(&self, ev: &HostEvent) -> Vec<usize> {
        self.hooks
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.disabled && !h.hold && h.matches_event(ev))
            .map(|(i, _)| i)
            .collect()
    }
}

pub fn parse_hooks(text: &str) -> Result<HooksConfig, String> {
    if text.len() > MAX_HOOKS_FILE_BYTES {
        return Err(format!(
            "hooks.json exceeds {MAX_HOOKS_FILE_BYTES} byte limit"
        ));
    }
    let config: HooksConfig =
        serde_json::from_str(text).map_err(|e| format!("hooks.json is invalid JSON: {e}"))?;
    config.validate()?;
    Ok(config)
}

fn sanitize_reason(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    let text = if trimmed.is_empty() {
        DEFAULT_HOLD_REASON
    } else {
        trimmed
    };
    clip(text, MAX_REASON_BYTES).to_owned()
}

/// Per-hook debounce tracker for non-holding observer events.
#[derive(Default)]
pub struct DebounceState {
    last_fired: HashMap<String, Instant>,
}

impl DebounceState {
    pub fn should_fire(&mut self, key: &str, debounce_ms: u64, now: Instant) -> bool {
        if debounce_ms == 0 {
            return true;
        }
        let window = Duration::from_millis(debounce_ms);
        if self
            .last_fired
            .get(key)
            .is_some_and(|prev| now.saturating_duration_since(*prev) < window)
        {
            return false;
        }
        self.last_fired.insert(key.to_owned(), now);
        true
    }
}

/// Bounded concurrency gate for observer hooks (excess firings drop immediately).
pub struct ConcurrencyGate {
    limit: usize,
    active: AtomicUsize,
}

impl Default for ConcurrencyGate {
    fn default() -> Self {
        Self::new(MAX_CONCURRENT_HOOKS)
    }
}

impl ConcurrencyGate {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            active: AtomicUsize::new(0),
        }
    }

    pub fn try_acquire_owned(self: &Arc<Self>) -> Option<OwnedHookPermit> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.limit).then_some(n + 1)
            })
            .ok()
            .map(|_| OwnedHookPermit {
                gate: Arc::clone(self),
            })
    }

    pub fn active(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

pub struct OwnedHookPermit {
    gate: Arc<ConcurrencyGate>,
}

impl Drop for OwnedHookPermit {
    fn drop(&mut self) {
        self.gate.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoldResult {
    Completed,
    Released,
    Cancelled,
    TimedOut,
    Failed(String),
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHold {
    pub hook_index: usize,
    pub label: String,
    pub reason: String,
    pub timeout: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoldOutcome {
    pub hook_index: usize,
    pub label: String,
    pub reason: String,
    pub result: HoldResult,
    pub elapsed: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoldStatus {
    pub token: String,
    pub event: String,
    pub reason: String,
    pub remaining: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoldError {
    AlreadyHolding,
}

struct ActiveHold {
    token: String,
    event: String,
    reason: String,
    deadline: Instant,
    released: bool,
}

/// Coordinates a single active hold cycle with recursion guard, shared deadline,
/// explicit release, and fail-open completion.
#[derive(Default)]
pub struct HoldCoordinator {
    active: Mutex<Option<ActiveHold>>,
}

impl HoldCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(
        &self,
        token: String,
        event: &str,
        reason: &str,
        timeout: Duration,
        now: Instant,
    ) -> Result<HoldStatus, HoldError> {
        let clamped = timeout.clamp(
            Duration::from_secs(1),
            Duration::from_secs(u64::from(MAX_HOLD_TIMEOUT_S)),
        );
        let reason = sanitize_reason(Some(reason));
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Err(HoldError::AlreadyHolding);
        }
        *guard = Some(ActiveHold {
            token: token.clone(),
            event: event.to_owned(),
            reason: reason.clone(),
            deadline: now + clamped,
            released: false,
        });
        Ok(HoldStatus {
            token,
            event: event.to_owned(),
            reason,
            remaining: clamped,
        })
    }

    pub fn set_reason(&self, token: &str, reason: &str) -> bool {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_mut().filter(|a| a.token == token) else {
            return false;
        };
        active.reason = sanitize_reason(Some(reason));
        true
    }

    pub fn release(&self, token: &str) -> bool {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_mut().filter(|a| a.token == token) else {
            return false;
        };
        active.released = true;
        true
    }

    pub fn is_released(&self, token: &str) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|a| a.token == token && a.released)
    }

    pub fn status(&self, now: Instant) -> Option<HoldStatus> {
        let guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let active = guard.as_ref()?;
        Some(HoldStatus {
            token: active.token.clone(),
            event: active.event.clone(),
            reason: active.reason.clone(),
            remaining: active.deadline.saturating_duration_since(now),
        })
    }

    pub fn finish(&self, token: &str) {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|a| a.token == token) {
            *guard = None;
        }
    }
}

/// Runs matching holding hooks sequentially under a single shared deadline.
pub fn run_holds_with_deadline(
    holds: &[PendingHold],
    shared_deadline: Duration,
    cancel: &AtomicBool,
    released: impl Fn() -> bool,
    mut on_reason: impl FnMut(&str),
    mut runner: impl FnMut(&PendingHold, Duration, &AtomicBool) -> HoldResult,
) -> Vec<HoldOutcome> {
    let deadline = Instant::now() + shared_deadline;
    let mut outcomes = Vec::with_capacity(holds.len());
    for hold in holds {
        if cancel.load(Ordering::Acquire) {
            outcomes.push(outcome(hold, HoldResult::Cancelled, Duration::ZERO));
            continue;
        }
        if released() {
            outcomes.push(outcome(hold, HoldResult::Released, Duration::ZERO));
            continue;
        }
        let now = Instant::now();
        if now >= deadline {
            outcomes.push(outcome(hold, HoldResult::TimedOut, Duration::ZERO));
            continue;
        }
        let budget = hold.timeout.min(deadline.saturating_duration_since(now));
        on_reason(&hold.reason);
        let started = Instant::now();
        let result = runner(hold, budget, cancel);
        outcomes.push(outcome(hold, result, started.elapsed()));
    }
    outcomes
}

fn outcome(hold: &PendingHold, result: HoldResult, elapsed: Duration) -> HoldOutcome {
    HoldOutcome {
        hook_index: hold.hook_index,
        label: hold.label.clone(),
        reason: hold.reason.clone(),
        result,
        elapsed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::SCHEMA_VERSION;
    use serde_json::json;

    #[test]
    fn parse_rejects_shell_elevated_batch_unc_relative_and_oversized() {
        let ok = parse_hooks(
            r#"{"hooks":[
                {"name":"AVR switch","id":"avr","on":"game.launching","run":["/usr/bin/avr","--on"],"reason":"HDMI 2","hold":true,"timeout_s":15},
                {"on":"stream.*","run":["C:\\Tools\\notify.exe","hello"],"debounce_ms":500,"filter":{"client":"TV"}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(ok.hooks.len(), 2);
        assert_eq!(ok.hooks[0].effective_timeout(), Duration::from_secs(15));
        assert_eq!(ok.hooks[1].effective_timeout(), Duration::from_secs(30));

        for bad in [
            // Legacy string run, shell, elevated, removed filter fields rejected
            r#"{"hooks":[{"on":"stream.started","run":"/usr/bin/a"}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["/usr/bin/a"],"shell":true}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["/usr/bin/a"],"elevated":true}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["/usr/bin/a"],"filter":{"preset":"low"}}]}"#,
            // Relative, UNC, batch files rejected
            r#"{"hooks":[{"on":"stream.started","run":["avr.exe"]}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["C:avr.exe"]}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["\\\\server\\share\\a.exe"]}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["//server/share/a.exe"]}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["C:\\tools\\run.bat"]}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["C:\\tools\\run.CMD"]}]}"#,
            // Invalid event / hold / timeout
            r#"{"hooks":[{"on":"*","run":["/usr/bin/a"]}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["/usr/bin/a"],"hold":true}]}"#,
            r#"{"hooks":[{"on":"game.launching","run":["/usr/bin/a"],"hold":true,"timeout_s":61}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":["/usr/bin/a"],"timeout_s":0}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":[]}]}"#,
        ] {
            assert!(parse_hooks(bad).is_err(), "expected error for {bad}");
        }
        let huge = " ".repeat(MAX_HOOKS_FILE_BYTES + 1);
        assert!(parse_hooks(&huge).is_err());
    }

    #[test]
    fn labels_and_waiting_text_never_leak_command_or_inline_secrets() {
        let entry = HookEntry {
            name: None,
            id: None,
            on: "game.launching".into(),
            disabled: false,
            filter: None,
            run: vec![
                "/opt/tools/notify".into(),
                "--token=SUPER_SECRET_123".into(),
            ],
            reason: None,
            timeout_s: None,
            debounce_ms: 0,
            hold: true,
        };
        assert_eq!(entry.display_name(0), "hook 1");
        assert_eq!(entry.log_label(0), "hook 1 (#1)");
        assert_eq!(entry.waiting_message(0), "Waiting for hook 1.");
        assert!(!entry.log_label(0).contains("notify"));
        assert!(!entry.log_label(0).contains("SUPER_SECRET"));
    }

    #[test]
    fn hold_and_observer_lists_are_disjoint_and_filtered() {
        let cfg = parse_hooks(
            r#"{"hooks":[
                {"on":"game.launching","run":["/bin/a"],"hold":true,"filter":{"app":"42"}},
                {"on":"game.launching","run":["/bin/b"],"hold":true,"filter":{"client":"Phone"}},
                {"on":"game.*","run":["/bin/c"]},
                {"on":"game.launching","run":["/bin/d"],"disabled":true}
            ]}"#,
        )
        .unwrap();
        let ev = HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 1,
            time_unix_ms: 0,
            event: "game.launching".into(),
            data: json!({"device": {"name": "TV"}, "app": {"id": 42, "name": "Hades"}}),
        };
        assert_eq!(cfg.holding_indices(&ev), vec![0]);
        assert_eq!(cfg.observer_indices(&ev), vec![2]);
    }

    #[test]
    fn debounce_concurrency_coordinator_and_deadline() {
        let mut deb = DebounceState::default();
        let t0 = Instant::now();
        assert!(deb.should_fire("a", 200, t0));
        assert!(!deb.should_fire("a", 200, t0 + Duration::from_millis(100)));
        assert!(deb.should_fire("a", 200, t0 + Duration::from_millis(200)));

        let gate = Arc::new(ConcurrencyGate::new(1));
        let p = gate.try_acquire_owned().unwrap();
        assert!(gate.try_acquire_owned().is_none());
        drop(p);
        assert_eq!(gate.active(), 0);

        let coord = HoldCoordinator::new();
        assert!(
            coord
                .begin(
                    "t1".into(),
                    "game.launching",
                    "r\r\n1",
                    Duration::from_secs(5),
                    t0
                )
                .is_ok()
        );
        assert_eq!(coord.status(t0).unwrap().reason, "r1");
        assert_eq!(
            coord.begin(
                "t2".into(),
                "game.launching",
                "x",
                Duration::from_secs(5),
                t0
            ),
            Err(HoldError::AlreadyHolding)
        );
        assert!(coord.release("t1"));
        assert!(coord.is_released("t1"));
        coord.finish("t1");
        assert!(coord.status(t0).is_none());

        let holds = vec![
            PendingHold {
                hook_index: 0,
                label: "h1".into(),
                reason: "r1".into(),
                timeout: Duration::from_secs(5),
            },
            PendingHold {
                hook_index: 1,
                label: "h2".into(),
                reason: "r2".into(),
                timeout: Duration::from_secs(5),
            },
        ];
        let cancel = AtomicBool::new(false);
        let out = run_holds_with_deadline(
            &holds,
            Duration::from_millis(25),
            &cancel,
            || false,
            |_| {},
            |_, _, _| {
                std::thread::sleep(Duration::from_millis(40));
                HoldResult::TimedOut
            },
        );
        assert_eq!(out[0].result, HoldResult::TimedOut);
        assert_eq!(out[1].result, HoldResult::TimedOut);
    }
}
