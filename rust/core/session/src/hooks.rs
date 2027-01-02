//! Owner-configured command hooks and launch holds (pure host logic).
//!
//! No administrator rights and no shell: every hook is a full local executable
//! path plus literal arguments (`run: Vec<String>`), running as the signed-in
//! player with ordinary rights. Event data arrives only via sanitized `RL_EVENT_*`
//! environment variables and JSON on standard input. Logs and warnings expose
//! only the hook's own name from `hooks.json`, never its path or arguments.

use crate::events::{HOLDABLE_EVENTS, HostEvent, is_valid_pattern, kind_matches};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const MAX_HOOKS: usize = 32;
pub const MAX_CONCURRENT_HOOKS: usize = 8;
pub const MAX_HOOKS_FILE_BYTES: usize = 64 * 1024;
pub const MAX_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 4096;
pub const DEFAULT_OBSERVER_TIMEOUT_S: u32 = 30;
pub const MAX_OBSERVER_TIMEOUT_S: u32 = 600;
pub const DEFAULT_HOLD_TIMEOUT_S: u32 = 30;
pub const MAX_HOLD_TIMEOUT_S: u32 = 60;

/// Operator hook configuration stored in `hooks.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HooksConfig {
    #[serde(default)]
    pub hooks: Vec<HookEntry>,
}

/// One command hook entry (always unprivileged, direct exec, no shell).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HookEntry {
    /// Human-facing name shown in logs and warnings (never `run`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional stable identifier for debounce tracking and fallback display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Exact event name or `domain.*` wildcard.
    pub on: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<HookFilter>,
    /// Full local path to executable followed by literal arguments.
    pub run: Vec<String>,
    /// Timeout in seconds (`None` => 30 s default; cap 60 s for holds, 600 s otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u32>,
    /// Minimum gap between observer firings in milliseconds (ignored for holds).
    #[serde(default)]
    pub debounce_ms: u64,
    /// Hold `game.launching` until this program ends or its time limit expires.
    #[serde(default)]
    pub hold: bool,
}

/// Exact-match filters on fields emitted by the host.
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

/// Normalizes a single path component the way Windows does (strips ADS `:$DATA`
/// / `:stream` suffixes and trailing dots or spaces).
fn strip_win_component(name: &str) -> &str {
    name.split(':')
        .next()
        .unwrap_or(name)
        .trim_end_matches(['.', ' '])
}

/// Checks whether a hook executable path is safe on the current OS.
pub fn validate_program_path(program: &str) -> Result<(), String> {
    validate_program_path_for(program, cfg!(windows))
}

/// Platform-explicit path check (lets Linux tests verify Windows spellings too):
/// rejects network/device paths via [`crate::network_path::refused`], trailing
/// dots/spaces, NTFS alternate data streams (`::$DATA`), relative paths, and
/// `.bat`/`.cmd` scripts (which implicitly run `cmd.exe`).
pub fn validate_program_path_for(program: &str, windows: bool) -> Result<(), String> {
    if program.is_empty() || program.chars().any(char::is_control) {
        return Err("program path must not be empty or contain control characters".into());
    }
    if let Some(refusal) = crate::network_path::refused(program) {
        return Err(format!("hook program path refused: {refusal:?}"));
    }
    if windows {
        let bytes = program.as_bytes();
        let is_win_abs = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/');
        if !is_win_abs {
            return Err(
                "hook program must use a full local path (for example C:\\Tools\\hook.exe)".into(),
            );
        }
        let rest = &program[3..];
        if rest.contains(':') {
            return Err("alternate data streams (such as ::$DATA) are not allowed".into());
        }
        if let Some(last) = rest.rsplit(['\\', '/']).next() {
            if last.ends_with(['.', ' ']) {
                return Err("hook program path must not end with a dot or space".into());
            }
            let lower = strip_win_component(last).to_ascii_lowercase();
            if lower.ends_with(".bat") || lower.ends_with(".cmd") {
                return Err(
                    "batch files (.bat/.cmd) are not supported; name the interpreter executable directly (for example powershell.exe or python.exe with its full path)"
                        .into(),
                );
            }
        }
    } else {
        if !program.starts_with('/') {
            return Err("hook program must use a full absolute path".into());
        }
        if let Some(last) = program.rsplit('/').next() {
            if last.ends_with(['.', ' ']) || last.contains("::") {
                return Err(
                    "hook program path must not end with a dot, space, or stream suffix".into(),
                );
            }
            let lower = strip_win_component(last).to_ascii_lowercase();
            if lower.ends_with(".bat") || lower.ends_with(".cmd") {
                return Err(
                    "batch files (.bat/.cmd) are not supported; name the interpreter executable directly"
                        .into(),
                );
            }
        }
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

    /// Hook name from `name` or `id` only — never exposes `run`.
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

    pub fn log_label(&self, index: usize) -> String {
        format!("{} (#{})", self.display_name(index), index + 1)
    }

    pub fn matches_event(&self, ev: &HostEvent) -> bool {
        kind_matches(&self.on, &ev.event) && self.filter.as_ref().is_none_or(|f| f.matches(ev))
    }
}

impl HooksConfig {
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
    Cancelled,
    TimedOut,
    Failed(String),
    Refused(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::SCHEMA_VERSION;
    use serde_json::json;

    #[test]
    fn path_validation_blocks_unc_mixed_slashes_trailing_dots_spaces_ads_and_batch() {
        for bad_win in [
            r"\\server\share\x.exe",
            r"//server/share/x.exe",
            r"/\server\share\x.exe",
            r"\/server/share/x.exe",
            r"\\?\UNC\server\share\x.exe",
            r"C:\Tools\run.bat",
            r"C:\Tools\run.CMD",
            r"C:\Tools\run.bat.",
            r"C:\Tools\run.bat ",
            r"C:\Tools\run.exe::$DATA",
            r"C:\Tools\run.bat::$DATA",
            r"C:\Tools\run.exe.",
            r"C:\Tools\run.exe ",
            r"C:rel.exe",
            r"/unix/path",
            r"relative.exe",
        ] {
            assert!(
                validate_program_path_for(bad_win, true).is_err(),
                "expected Windows refusal for {bad_win:?}"
            );
        }
        assert!(validate_program_path_for(r"C:\Tools\hook.exe", true).is_ok());

        for bad_unix in [
            r"/\server/share/x",
            r"\/server/share/x",
            "/tmp/run.bat",
            "/tmp/run.bat.",
            "/tmp/run.bat ",
            "/tmp/run::$DATA",
            "relative",
        ] {
            assert!(
                validate_program_path_for(bad_unix, false).is_err(),
                "expected Unix refusal for {bad_unix:?}"
            );
        }
        assert!(validate_program_path_for("/usr/local/bin/avr-switch", false).is_ok());
    }

    #[test]
    fn parse_enforces_schema_limits_and_never_leaks_command() {
        for bad in [
            r#"{"hooks":[{"on":"session.started","run":"/usr/bin/a"}]}"#,
            r#"{"hooks":[{"on":"session.started","run":["/usr/bin/a"],"shell":true}]}"#,
            r#"{"hooks":[{"on":"session.started","run":["/usr/bin/a"],"elevated":true}]}"#,
            r#"{"hooks":[{"on":"session.started","run":["/usr/bin/a"],"reason":"x"}]}"#,
            r#"{"hooks":[{"on":"session.started","run":["/usr/bin/a"],"hold":true}]}"#,
            r#"{"hooks":[{"on":"game.launching","run":["/usr/bin/a"],"hold":true,"timeout_s":61}]}"#,
            r#"{"hooks":[{"on":"host.sleeping","run":["/usr/bin/a"],"hold":true}]}"#,
            r#"{"hooks":[{"on":"session.started","run":[]}]}"#,
        ] {
            assert!(parse_hooks(bad).is_err(), "expected error for {bad}");
        }
        let huge = " ".repeat(MAX_HOOKS_FILE_BYTES + 1);
        assert!(parse_hooks(&huge).is_err());

        let entry = HookEntry {
            name: None,
            id: None,
            on: "game.launching".into(),
            disabled: false,
            filter: None,
            run: vec!["/opt/secret-tool".into(), "--token=XYZ".into()],
            timeout_s: None,
            debounce_ms: 0,
            hold: true,
        };
        assert_eq!(entry.effective_timeout(), Duration::from_secs(30));
        assert_eq!(entry.display_name(0), "hook 1");
        assert_eq!(entry.log_label(0), "hook 1 (#1)");
        assert!(!entry.log_label(0).contains("secret"));
        assert!(!entry.log_label(0).contains("XYZ"));
    }

    #[test]
    fn disjoint_matching_and_debounce_gate() {
        let (a, c) = if cfg!(windows) {
            (r"C:\\Tools\\a.exe", r"C:\\Tools\\c.exe")
        } else {
            ("/bin/a", "/bin/c")
        };
        let cfg = parse_hooks(&format!(
            r#"{{"hooks":[
                {{"on":"game.launching","run":["{a}"],"hold":true,"filter":{{"app":"42"}}}},
                {{"on":"game.*","run":["{c}"]}}
            ]}}"#
        ))
        .unwrap();
        let ev = HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 1,
            time_unix_ms: 0,
            event: "game.launching".into(),
            data: json!({"app": {"id": 42, "name": "Hades"}}),
        };
        assert_eq!(cfg.holding_indices(&ev), vec![0]);
        assert_eq!(cfg.observer_indices(&ev), vec![1]);

        let mut deb = DebounceState::default();
        let t0 = Instant::now();
        assert!(deb.should_fire("a", 200, t0));
        assert!(!deb.should_fire("a", 200, t0 + Duration::from_millis(50)));
        assert!(deb.should_fire("a", 200, t0 + Duration::from_millis(200)));

        let gate = Arc::new(ConcurrencyGate::new(1));
        let p = gate.try_acquire_owned().unwrap();
        assert!(gate.try_acquire_owned().is_none());
        drop(p);
        assert_eq!(gate.active(), 0);
    }
}
