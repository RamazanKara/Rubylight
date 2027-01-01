//! Owner-configured command hooks and launch/sleep holds (pure host logic).
//!
//! Separate from outbound HTTP webhooks (`crate::webhook`): command hooks run
//! local scripts as the signed-in user on lifecycle events (`crate::events`).
//! A hook with `hold: true` may hold `game.launching` or `host.sleeping` up to
//! a shared deadline (default 10 s, hard cap 60 s) with a visible reason clipped
//! for the launch curtain (`0x5548`). Failures, timeouts, cancellations, and
//! recursive holds always fail open so a hung script never blocks the PC.
//!
//! Elevated execution requires the CLI-only marker file
//! `<config_dir>/hooks-allow-elevated` ([`elevated_allowed`]); neither the
//! console nor any API may enable it.

use crate::events::{HOLDABLE_EVENTS, HostEvent, is_valid_pattern, kind_matches};
use rubylight_protocol::launch_curtain::{MAX_REASON_BYTES, clip};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Maximum hooks allowed in one `hooks.json` configuration.
pub const MAX_HOOKS: usize = 32;

/// Maximum concurrent non-holding observer hook executions.
pub const MAX_CONCURRENT_HOOKS: usize = 8;

/// Longest command line Windows accepts.
pub const MAX_COMMAND_BYTES: usize = 32_767;

/// Default timeout for a non-holding observer hook (seconds).
pub const DEFAULT_OBSERVER_TIMEOUT_S: u32 = 30;

/// Maximum timeout for a non-holding observer hook (seconds).
pub const MAX_OBSERVER_TIMEOUT_S: u32 = 600;

/// Default timeout and shared deadline for holding hooks (seconds).
pub const DEFAULT_HOLD_TIMEOUT_S: u32 = 10;

/// Hard maximum timeout and shared deadline for holding hooks (seconds).
pub const MAX_HOLD_TIMEOUT_S: u32 = 60;

/// Marker file created only by `butterpollo hooks allow-elevated on`.
pub const ELEVATED_MARKER_FILE: &str = "hooks-allow-elevated";

/// Default visible reason shown on the player's screen while a hook holds a launch.
pub const DEFAULT_HOLD_REASON: &str = "Waiting for a host script to finish.";

/// Operator hook configuration stored in `hooks.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HooksConfig {
    #[serde(default)]
    pub hooks: Vec<HookEntry>,
}

/// One command hook entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookEntry {
    /// Optional stable identifier used for debounce tracking and status reporting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Exact event name (e.g. `game.launching`) or `domain.*` wildcard.
    pub on: String,
    /// When `true`, the entry stays configured but never runs.
    #[serde(default)]
    pub disabled: bool,
    /// Exact-match constraints; every present field must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<HookFilter>,
    /// Local command line to execute as the signed-in user.
    pub run: String,
    /// When `false` (default), `run` is split into argv and executed directly
    /// with no shell. Set `true` only when shell features are explicitly needed.
    #[serde(default)]
    pub shell: bool,
    /// Plain reason shown on the player's screen while holding a launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Per-hook timeout in seconds (`None` => 10 s for holds, 30 s for observers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u32>,
    /// Minimum interval between observer firings in milliseconds (ignored when `hold` is true).
    #[serde(default)]
    pub debounce_ms: u64,
    /// Hold `game.launching` or `host.sleeping` until this hook finishes or releases its token.
    #[serde(default)]
    pub hold: bool,
    /// Request elevated execution on Windows (refused unless [`elevated_allowed`] is true).
    #[serde(default)]
    pub elevated: bool,
}

/// Exact-match filters on event identity fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl HookFilter {
    /// Returns `true` when every configured filter field matches `ev`.
    pub fn matches(&self, ev: &HostEvent) -> bool {
        if let Some(want) = &self.client
            && ev.client_name() != Some(want.as_str())
        {
            return false;
        }
        if let Some(want) = &self.fingerprint
            && !ev
                .fingerprint()
                .is_some_and(|fp| fp.eq_ignore_ascii_case(want))
        {
            return false;
        }
        if let Some(want) = &self.app
            && !ev.matches_app(want)
        {
            return false;
        }
        if let Some(want) = &self.preset
            && !ev.matches_preset(want)
        {
            return false;
        }
        if let Some(want) = &self.profile
            && !ev.matches_profile(want)
        {
            return false;
        }
        true
    }
}

impl HookEntry {
    /// Effective timeout for this hook, defaulting by whether it holds.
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

    /// Key used for debounce tracking.
    pub fn debounce_key(&self, index: usize) -> String {
        match self.id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(id) => format!("id:{id}"),
            None => format!("idx:{index}:{}", self.on),
        }
    }

    /// Visible reason clipped to [`MAX_REASON_BYTES`] on a UTF-8 boundary.
    pub fn display_reason(&self) -> String {
        sanitize_reason(self.reason.as_deref())
    }

    /// Short human-facing name for the hook (its `id`, else executable basename).
    pub fn display_name(&self, index: usize) -> String {
        if let Some(id) = self.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let clean: String = id.chars().filter(|c| !c.is_control()).collect();
            if !clean.is_empty() {
                return clean;
            }
        }
        let first = self
            .run
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches(['"', '\'']);
        let base = first.rsplit(['/', '\\']).next().unwrap_or(first);
        if base.is_empty() {
            format!("hook {}", index + 1)
        } else {
            base.to_owned()
        }
    }

    /// Waiting text shown on the player's screen while this hook holds a launch,
    /// naming the hook and (when set) its reason.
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

    /// Log-safe command label: executable basename plus a short hash, never arguments.
    pub fn log_label(&self) -> String {
        cmd_label(&self.run)
    }

    /// Whether this entry matches `ev` (ignoring `disabled` and debounce).
    pub fn matches_event(&self, ev: &HostEvent) -> bool {
        kind_matches(&self.on, &ev.event) && self.filter.as_ref().is_none_or(|f| f.matches(ev))
    }
}

impl HooksConfig {
    /// Validates every entry structurally without echoing command arguments.
    pub fn validate(&self) -> Result<(), String> {
        if self.hooks.len() > MAX_HOOKS {
            return Err(format!("too many hooks (max {MAX_HOOKS})"));
        }
        for (i, h) in self.hooks.iter().enumerate() {
            let at = |msg: &str| format!("hooks[{i}]: {msg}");
            if !is_valid_pattern(&h.on) {
                return Err(at("`on` must be an event name or `domain.*` pattern"));
            }
            if h.run.trim().is_empty() {
                return Err(at("`run` must not be empty"));
            }
            if h.run.len() > MAX_COMMAND_BYTES || h.run.contains('\0') {
                return Err(at("`run` is too long or contains a NUL byte"));
            }
            if !h.shell
                && let Err(msg) = split_command_line(&h.run)
            {
                return Err(at(&msg));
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

    /// Indices of enabled holding hooks matching `ev`.
    pub fn holding_indices(&self, ev: &HostEvent) -> Vec<usize> {
        self.hooks
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.disabled && h.hold && h.matches_event(ev))
            .map(|(i, _)| i)
            .collect()
    }

    /// Indices of enabled non-holding observer hooks matching `ev`.
    ///
    /// Holding hooks are excluded so they never run twice for the same event.
    pub fn observer_indices(&self, ev: &HostEvent) -> Vec<usize> {
        self.hooks
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.disabled && !h.hold && h.matches_event(ev))
            .map(|(i, _)| i)
            .collect()
    }
}

/// Parses and validates a `hooks.json` document.
pub fn parse_hooks(text: &str) -> Result<HooksConfig, String> {
    let config: HooksConfig =
        serde_json::from_str(text).map_err(|e| format!("hooks.json is invalid JSON: {e}"))?;
    config.validate()?;
    Ok(config)
}

/// Path of the CLI-only marker allowing elevated Windows hooks.
pub fn elevated_marker_path(config_dir: &Path) -> PathBuf {
    config_dir.join(ELEVATED_MARKER_FILE)
}

/// Returns `true` only when the CLI-only elevated marker exists as a regular
/// file (never a symlink) inside `config_dir`.
///
/// The Windows runtime additionally checks that the file was not planted by a
/// non-administrator before trusting it.
pub fn elevated_allowed(config_dir: &Path) -> bool {
    std::fs::symlink_metadata(elevated_marker_path(config_dir)).is_ok_and(|m| m.is_file())
}

/// Reason an elevated hook must be refused on this host, or `None` if allowed.
pub fn elevated_refusal(config_dir: &Path, is_windows: bool) -> Option<&'static str> {
    if !is_windows {
        return Some("elevated hooks are only supported on Windows");
    }
    (!elevated_allowed(config_dir))
        .then_some("elevated hooks are off; run `butterpollo hooks allow-elevated on` at this PC")
}

/// Log-safe command label: executable basename plus an 8-hex-digit hash of the
/// full command string so arguments (which may contain tokens) never reach logs.
pub fn cmd_label(cmd: &str) -> String {
    let first = cmd
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(['"', '\'']);
    let basename = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let label = if basename.is_empty() {
        "hook"
    } else {
        basename
    };
    let hash = fnv1a_32(cmd.as_bytes());
    format!("{label} #{hash:08x}")
}

/// Splits a direct-exec (`shell: false`) command line into `(program, args)`.
///
/// Supports ASCII whitespace separation, single quotes (literal), and double
/// quotes (with `\"` and `\\` escapes). Rejects empty commands and unclosed quotes.
pub fn split_command_line(cmd: &str) -> Result<(String, Vec<String>), String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            Some('"') => match ch {
                '"' => quote = None,
                '\\' => {
                    if let Some(&next) = chars.peek()
                        && matches!(next, '"' | '\\')
                    {
                        cur.push(chars.next().unwrap());
                    } else {
                        cur.push('\\');
                    }
                }
                other => cur.push(other),
            },
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                c if c.is_ascii_whitespace() => {
                    if in_token {
                        parts.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                other => {
                    cur.push(other);
                    in_token = true;
                }
            },
            Some(_) => unreachable!(),
        }
    }
    if quote.is_some() {
        return Err("`run` has an unclosed quote".into());
    }
    if in_token {
        parts.push(cur);
    }
    let mut iter = parts.into_iter();
    let Some(program) = iter.next().filter(|p| !p.is_empty()) else {
        return Err("`run` must name an executable".into());
    };
    Ok((program, iter.collect()))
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

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Per-hook debounce tracker for non-holding observer events.
#[derive(Default)]
pub struct DebounceState {
    last_fired: HashMap<String, Instant>,
}

impl DebounceState {
    /// Returns `true` and records `now` if `key` may fire, or `false` if it
    /// fired within the last `debounce_ms` milliseconds.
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

    /// Acquires one slot if below the limit, returning `None` when saturated.
    pub fn try_acquire(&self) -> Option<HookPermit<'_>> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.limit).then_some(n + 1)
            })
            .ok()
            .map(|_| HookPermit { gate: self })
    }

    /// Acquires one owned slot suitable for moving into a worker thread.
    pub fn try_acquire_owned(self: &std::sync::Arc<Self>) -> Option<OwnedHookPermit> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.limit).then_some(n + 1)
            })
            .ok()
            .map(|_| OwnedHookPermit {
                gate: std::sync::Arc::clone(self),
            })
    }

    pub fn active(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

/// Owned RAII permit released when a background observer hook thread exits.
pub struct OwnedHookPermit {
    gate: std::sync::Arc<ConcurrencyGate>,
}

impl Drop for OwnedHookPermit {
    fn drop(&mut self) {
        self.gate.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// RAII permit released when an observer hook finishes or fails to spawn.
pub struct HookPermit<'a> {
    gate: &'a ConcurrencyGate,
}

impl Drop for HookPermit<'_> {
    fn drop(&mut self) {
        self.gate.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Outcome of one holding hook invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoldResult {
    /// Script exited cleanly with code 0.
    Completed,
    /// Released early by `POST /api/holds/{token}/release`.
    Released,
    /// Launch or sleep was cancelled before or during the hook.
    Cancelled,
    /// Hook exceeded its own timeout or the shared launch hold deadline.
    TimedOut,
    /// Script failed to start or exited with a non-zero code (fail-open).
    Failed(String),
    /// Elevated hook was skipped because the CLI-only marker is absent.
    Refused(String),
}

/// One holding hook ready to run under a shared deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHold {
    pub hook_index: usize,
    pub label: String,
    pub reason: String,
    pub timeout: Duration,
    pub elevated: bool,
}

/// Recorded result for one holding hook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoldOutcome {
    pub hook_index: usize,
    pub label: String,
    pub reason: String,
    pub result: HoldResult,
    pub elapsed: Duration,
}

/// Visible hold status surfaced to the launch curtain (`0x5548`) or status API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoldStatus {
    pub token: String,
    pub event: String,
    pub reason: String,
    pub remaining: Duration,
}

/// Errors returned when starting a hold cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoldError {
    /// A hold is already active on this coordinator (prevents recursive holds).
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
/// explicit token release, and fail-open completion.
#[derive(Default)]
pub struct HoldCoordinator {
    active: Mutex<Option<ActiveHold>>,
}

impl HoldCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Begins a hold for `event` with a shared deadline clamped to
    /// `1..=MAX_HOLD_TIMEOUT_S`. Refuses re-entrant calls to prevent recursive holds.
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
        let deadline = now + clamped;
        *guard = Some(ActiveHold {
            token: token.clone(),
            event: event.to_owned(),
            reason: reason.clone(),
            deadline,
            released: false,
        });
        Ok(HoldStatus {
            token,
            event: event.to_owned(),
            reason,
            remaining: clamped,
        })
    }

    /// Updates the visible reason for the current hold token (used as hooks advance).
    pub fn set_reason(&self, token: &str, reason: &str) -> bool {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_mut() else {
            return false;
        };
        if active.token != token {
            return false;
        }
        active.reason = sanitize_reason(Some(reason));
        true
    }

    /// Releases the active hold matching `token` (e.g. from `POST /api/holds/{token}/release`).
    /// Returns `true` if the token matched an active hold.
    pub fn release(&self, token: &str) -> bool {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_mut() else {
            return false;
        };
        if active.token != token {
            return false;
        }
        active.released = true;
        true
    }

    /// Returns whether the hold matching `token` was explicitly released.
    pub fn is_released(&self, token: &str) -> bool {
        let guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|a| a.token == token && a.released)
    }

    /// Current visible status for the launch curtain, or `None` when not held.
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

    /// Clears the active hold when `token` matches.
    pub fn finish(&self, token: &str) {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|a| a.token == token) {
            *guard = None;
        }
    }
}

/// Runs matching holding hooks sequentially under a single shared deadline.
///
/// Each hook receives `min(hook.timeout, remaining_shared_deadline)`. If the
/// shared deadline expires, the launch is cancelled, or the hold token is
/// released, remaining hooks record the matching outcome and never run.
/// Always returns control so the caller fails open.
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
            outcomes.push(HoldOutcome {
                hook_index: hold.hook_index,
                label: hold.label.clone(),
                reason: hold.reason.clone(),
                result: HoldResult::Cancelled,
                elapsed: Duration::ZERO,
            });
            continue;
        }
        if released() {
            outcomes.push(HoldOutcome {
                hook_index: hold.hook_index,
                label: hold.label.clone(),
                reason: hold.reason.clone(),
                result: HoldResult::Released,
                elapsed: Duration::ZERO,
            });
            continue;
        }
        let now = Instant::now();
        if now >= deadline {
            outcomes.push(HoldOutcome {
                hook_index: hold.hook_index,
                label: hold.label.clone(),
                reason: hold.reason.clone(),
                result: HoldResult::TimedOut,
                elapsed: Duration::ZERO,
            });
            continue;
        }
        let budget = hold.timeout.min(deadline.saturating_duration_since(now));
        on_reason(&hold.reason);
        let started = Instant::now();
        let result = runner(hold, budget, cancel);
        outcomes.push(HoldOutcome {
            hook_index: hold.hook_index,
            label: hold.label.clone(),
            reason: hold.reason.clone(),
            result,
            elapsed: started.elapsed(),
        });
    }
    outcomes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::SCHEMA_VERSION;
    use serde_json::json;

    fn sample_event(event: &str) -> HostEvent {
        HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 1,
            time_unix_ms: 1_000,
            event: event.to_owned(),
            data: json!({
                "device": {"name": "Living Room TV", "fingerprint": "AABBCC"},
                "app": {"id": 42, "name": "Elden Ring"},
                "preset": {"id": "low", "name": "Lowest latency"},
                "profile": {"id": "owner"}
            }),
        }
    }

    #[test]
    fn parse_and_validate_accepts_valid_and_rejects_bad_hooks() {
        let ok = parse_hooks(
            r#"{"hooks":[
                {"id":"avr","on":"game.launching","run":"/usr/bin/avr --on","reason":"Switching AVR input","hold":true,"timeout_s":15},
                {"on":"stream.*","run":"notify.sh","debounce_ms":500,"filter":{"client":"Living Room TV"}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(ok.hooks.len(), 2);
        assert_eq!(ok.hooks[0].effective_timeout(), Duration::from_secs(15));
        assert_eq!(ok.hooks[1].effective_timeout(), Duration::from_secs(30));

        let bad_cases = [
            // Invalid event pattern
            r#"{"hooks":[{"on":"*","run":"a"}]}"#,
            // Empty run
            r#"{"hooks":[{"on":"stream.started","run":"   "}]}"#,
            // Hold on non-holdable event
            r#"{"hooks":[{"on":"stream.started","run":"a","hold":true}]}"#,
            // Hold timeout > 60 s
            r#"{"hooks":[{"on":"game.launching","run":"a","hold":true,"timeout_s":61}]}"#,
            // Observer timeout = 0 or > 600
            r#"{"hooks":[{"on":"stream.started","run":"a","timeout_s":0}]}"#,
            r#"{"hooks":[{"on":"stream.started","run":"a","timeout_s":601}]}"#,
            // NUL byte in run
            r#"{"hooks":[{"on":"stream.started","run":"a\u0000b"}]}"#,
            // Unknown field rejected
            r#"{"hooks":[{"on":"stream.started","run":"a","extra":1}]}"#,
        ];
        for bad in bad_cases {
            assert!(parse_hooks(bad).is_err(), "expected error for {bad}");
        }

        // Too many hooks
        let too_many = HooksConfig {
            hooks: (0..=MAX_HOOKS)
                .map(|_| HookEntry {
                    id: None,
                    on: "stream.started".into(),
                    disabled: false,
                    filter: None,
                    run: "echo hi".into(),
                    shell: false,
                    reason: None,
                    timeout_s: None,
                    debounce_ms: 0,
                    hold: false,
                    elevated: false,
                })
                .collect(),
        };
        assert!(too_many.validate().is_err());
    }

    #[test]
    fn split_command_line_and_waiting_message_behave() {
        let (prog, args) =
            split_command_line(r#""/opt/my tool/avr" --input 'HDMI 2' "a \"b\"""#).unwrap();
        assert_eq!(prog, "/opt/my tool/avr");
        assert_eq!(args, vec!["--input", "HDMI 2", r#"a "b""#]);
        assert!(split_command_line("   ").is_err());
        assert!(split_command_line(r#"/bin/foo "unclosed"#).is_err());

        let entry = HookEntry {
            id: Some("avr".into()),
            on: "game.launching".into(),
            disabled: false,
            filter: None,
            run: "/usr/bin/avr".into(),
            shell: false,
            reason: Some("Switching input".into()),
            timeout_s: None,
            debounce_ms: 0,
            hold: true,
            elevated: false,
        };
        assert!(!entry.shell);
        assert_eq!(entry.waiting_message(0), "Waiting for avr: Switching input");
        assert_eq!(
            HookEntry {
                id: None,
                reason: None,
                ..entry.clone()
            }
            .waiting_message(0),
            "Waiting for avr."
        );
    }

    #[test]
    fn hold_and_observer_lists_are_disjoint_and_filtered() {
        let cfg = parse_hooks(
            r#"{"hooks":[
                {"on":"game.launching","run":"hold-tv","hold":true,"filter":{"fingerprint":"aabbcc","app":"42"}},
                {"on":"game.launching","run":"hold-other","hold":true,"filter":{"client":"Phone"}},
                {"on":"game.*","run":"obs-all"},
                {"on":"game.launching","run":"obs-disabled","disabled":true}
            ]}"#,
        )
        .unwrap();
        let ev = sample_event("game.launching");
        assert_eq!(cfg.holding_indices(&ev), vec![0]);
        assert_eq!(cfg.observer_indices(&ev), vec![2]);
    }

    #[test]
    fn debounce_skips_duplicate_events_within_window() {
        let mut state = DebounceState::default();
        let t0 = Instant::now();
        assert!(state.should_fire("id:avr", 500, t0));
        assert!(!state.should_fire("id:avr", 500, t0 + Duration::from_millis(200)));
        assert!(!state.should_fire("id:avr", 500, t0 + Duration::from_millis(499)));
        assert!(state.should_fire("id:avr", 500, t0 + Duration::from_millis(500)));
        assert!(state.should_fire("id:other", 500, t0 + Duration::from_millis(10)));
        assert!(state.should_fire("id:avr", 0, t0 + Duration::from_millis(501)));
    }

    #[test]
    fn concurrency_gate_caps_in_flight_observers() {
        let gate = ConcurrencyGate::new(2);
        let p1 = gate.try_acquire().unwrap();
        let p2 = gate.try_acquire().unwrap();
        assert!(gate.try_acquire().is_none());
        assert_eq!(gate.active(), 2);
        drop(p1);
        assert_eq!(gate.active(), 1);
        let _p3 = gate.try_acquire().unwrap();
        drop(p2);
        assert_eq!(gate.active(), 1);
    }

    #[test]
    fn coordinator_prevents_recursion_tracks_reason_and_releases_by_token() {
        let coord = HoldCoordinator::new();
        let now = Instant::now();
        let status = coord
            .begin(
                "tok-1".into(),
                "game.launching",
                "Switching TV input",
                Duration::from_secs(10),
                now,
            )
            .unwrap();
        assert_eq!(status.reason, "Switching TV input");
        assert_eq!(
            coord.begin(
                "tok-2".into(),
                "game.launching",
                "Nested",
                Duration::from_secs(5),
                now,
            ),
            Err(HoldError::AlreadyHolding)
        );
        assert!(!coord.release("wrong-token"));
        assert!(!coord.is_released("tok-1"));
        assert!(coord.set_reason("tok-1", "Waiting for NAS mount"));
        assert_eq!(coord.status(now).unwrap().reason, "Waiting for NAS mount");
        assert!(coord.release("tok-1"));
        assert!(coord.is_released("tok-1"));
        coord.finish("tok-1");
        assert!(coord.status(now).is_none());
    }

    #[test]
    fn run_holds_honors_order_shared_deadline_cancel_and_release() {
        let holds = vec![
            PendingHold {
                hook_index: 0,
                label: "avr #1".into(),
                reason: "Switching AVR".into(),
                timeout: Duration::from_secs(5),
                elevated: false,
            },
            PendingHold {
                hook_index: 1,
                label: "nas #2".into(),
                reason: "Mounting library".into(),
                timeout: Duration::from_secs(5),
                elevated: false,
            },
        ];

        // 1) Normal ordered completion with visible reason updates.
        let mut seen_reasons = Vec::new();
        let cancel = AtomicBool::new(false);
        let outcomes = run_holds_with_deadline(
            &holds,
            Duration::from_secs(10),
            &cancel,
            || false,
            |r| seen_reasons.push(r.to_owned()),
            |h, budget, _| {
                assert!(budget <= Duration::from_secs(5));
                if h.hook_index == 0 {
                    std::thread::sleep(Duration::from_millis(20));
                }
                HoldResult::Completed
            },
        );
        assert_eq!(seen_reasons, vec!["Switching AVR", "Mounting library"]);
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|o| o.result == HoldResult::Completed));

        // 2) Stalled first hook eats shared deadline -> second hook times out without running.
        let mut ran_second = false;
        let outcomes = run_holds_with_deadline(
            &holds,
            Duration::from_millis(40),
            &cancel,
            || false,
            |_| {},
            |h, budget, _| {
                if h.hook_index == 0 {
                    assert!(budget <= Duration::from_millis(40));
                    std::thread::sleep(Duration::from_millis(50));
                    HoldResult::TimedOut
                } else {
                    ran_second = true;
                    HoldResult::Completed
                }
            },
        );
        assert!(!ran_second);
        assert_eq!(outcomes[0].result, HoldResult::TimedOut);
        assert_eq!(outcomes[1].result, HoldResult::TimedOut);

        // 3) Cancellation stops before running the next hook.
        let cancel_mid = AtomicBool::new(false);
        let outcomes = run_holds_with_deadline(
            &holds,
            Duration::from_secs(10),
            &cancel_mid,
            || false,
            |_| {},
            |_, _, flag| {
                flag.store(true, Ordering::Release);
                HoldResult::Cancelled
            },
        );
        assert_eq!(outcomes[0].result, HoldResult::Cancelled);
        assert_eq!(outcomes[1].result, HoldResult::Cancelled);

        // 4) Early release skips remaining hooks.
        let released = AtomicBool::new(false);
        let outcomes = run_holds_with_deadline(
            &holds,
            Duration::from_secs(10),
            &cancel,
            || released.load(Ordering::Acquire),
            |_| {},
            |_, _, _| {
                released.store(true, Ordering::Release);
                HoldResult::Released
            },
        );
        assert_eq!(outcomes[0].result, HoldResult::Released);
        assert_eq!(outcomes[1].result, HoldResult::Released);
    }

    #[test]
    fn elevated_gate_is_off_without_marker_and_hides_args_in_labels() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!elevated_allowed(dir.path()));
        assert!(elevated_refusal(dir.path(), false).is_some());
        assert!(elevated_refusal(dir.path(), true).is_some());

        std::fs::write(elevated_marker_path(dir.path()), b"on\n").unwrap();
        assert!(elevated_allowed(dir.path()));
        assert!(elevated_refusal(dir.path(), true).is_none());
        assert!(elevated_refusal(dir.path(), false).is_some());

        let label = cmd_label(r#""C:\Tools\switch.exe" --token=SUPER_SECRET"#);
        assert!(label.starts_with("switch.exe #"), "{label}");
        assert!(!label.contains("SUPER_SECRET"), "{label}");
    }

    #[test]
    fn display_reason_clips_utf8_and_strips_controls() {
        let entry = HookEntry {
            id: None,
            on: "game.launching".into(),
            disabled: false,
            filter: None,
            run: "avr".into(),
            shell: false,
            reason: Some(format!("ok\r\n{}", "é".repeat(200))),
            timeout_s: None,
            debounce_ms: 0,
            hold: true,
            elevated: false,
        };
        let reason = entry.display_reason();
        assert!(!reason.contains('\r') && !reason.contains('\n'));
        assert!(reason.len() <= MAX_REASON_BYTES);

        let coord = HoldCoordinator::new();
        let status = coord
            .begin(
                "tok-clean".into(),
                "game.launching",
                "Line1\r\nLine2\0",
                Duration::from_secs(5),
                Instant::now(),
            )
            .unwrap();
        assert_eq!(status.reason, "Line1Line2");
    }
}
