//! Host command hook runner, reusing `butterpollo_win_io::process` (the same
//! process-group / job-object / signed-in-user-token machinery used by prep and
//! undo commands) instead of a second process spawner.
//!
//! - On Linux: each hook runs in its own session/process group (`setsid()`),
//!   with extra file descriptors marked close-on-exec (`close_range`), stdio
//!   closed to `/dev/null`, and no shell unless `entry.shell` is `true`.
//! - On Windows: each hook runs via `Target::User { elevated }` (the signed-in
//!   user's token in a `KILL_ON_JOB_CLOSE` job object, never `LocalSystem`).
//!   `elevated: true` is refused unless the CLI-only marker file exists.
//! - On timeout or cancellation, the entire process group / job is stopped.

use butterpollo_session::events::{EventBus, HostEvent, flatten_env};
use butterpollo_session::hooks::{
    ConcurrencyGate, DebounceState, HoldCoordinator, HoldOutcome, HoldResult, HookEntry,
    HooksConfig, MAX_HOLD_TIMEOUT_S, PendingHold, cmd_label, elevated_refusal, parse_hooks,
    run_holds_with_deadline, split_command_line,
};
use butterpollo_win_io::process::{CommandCancellation, Process, Target};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// File name of the operator-owned hooks list inside the host profile directory.
pub const HOOKS_FILE: &str = "hooks.json";

/// One prepared hook invocation passed to a [`Runner`].
#[derive(Clone, Debug)]
pub struct HookRunRequest {
    pub command: String,
    pub shell: bool,
    pub elevated: bool,
    pub env: BTreeMap<String, String>,
    pub label: String,
}

impl HookRunRequest {
    /// Builds a sanitized invocation request from a hook entry and lifecycle event.
    pub fn from_entry(entry: &HookEntry, ev: &HostEvent) -> Self {
        Self {
            command: entry.run.clone(),
            shell: entry.shell,
            elevated: entry.elevated,
            env: flatten_env(ev).into_iter().collect(),
            label: cmd_label(&entry.run),
        }
    }
}

/// Execution seam shared between production [`OsRunner`] and contract tests.
pub trait Runner: Send + Sync {
    fn run(
        &self,
        req: &HookRunRequest,
        timeout: Duration,
        cancel: Option<&CommandCancellation>,
    ) -> HoldResult;
}

/// Production hook runner backed by `butterpollo_win_io::process::Process`.
pub struct OsRunner {
    config_dir: PathBuf,
}

impl OsRunner {
    pub fn new(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }
}

impl Runner for OsRunner {
    fn run(
        &self,
        req: &HookRunRequest,
        timeout: Duration,
        cancel: Option<&CommandCancellation>,
    ) -> HoldResult {
        if req.elevated
            && let Some(reason) = elevated_refusal(&self.config_dir, cfg!(windows))
        {
            tracing::warn!(cmd = %req.label, reason, "elevated hook refused");
            return HoldResult::Refused(reason.to_owned());
        }
        let started = if req.shell {
            Process::shell(&req.command, None, req.elevated, &req.env)
        } else {
            let (program, raw_args) = match split_command_line(&req.command) {
                Ok(parsed) => parsed,
                Err(error) => return HoldResult::Failed(error),
            };
            let args: Vec<OsString> = raw_args.into_iter().map(OsString::from).collect();
            Process::spawn(
                Path::new(&program),
                &args,
                None,
                Target::User {
                    elevated: req.elevated,
                },
                &req.env,
                true,
            )
        };
        let child = match started {
            Ok(child) => child,
            Err(error) => {
                tracing::warn!(cmd = %req.label, error = %format!("{error:#}"), "hook failed to start");
                return HoldResult::Failed(format!("failed to start: {error}"));
            }
        };
        match wait_hook(&child, timeout, cancel) {
            Ok(Some(0)) => HoldResult::Completed,
            Ok(Some(code)) => {
                tracing::warn!(cmd = %req.label, code, "hook exited non-zero (fail-open)");
                HoldResult::Failed(format!("exited with code {code}"))
            }
            Ok(None) => HoldResult::Cancelled,
            Err(error) => {
                let _ = child.stop();
                tracing::warn!(cmd = %req.label, error = %format!("{error:#}"), "hook timed out (fail-open)");
                HoldResult::TimedOut
            }
        }
    }
}

fn wait_hook(
    child: &Process,
    timeout: Duration,
    cancel: Option<&CommandCancellation>,
) -> anyhow::Result<Option<u32>> {
    match cancel {
        Some(cancel) => child.wait_cancellable(timeout, cancel),
        None => child.wait(timeout).map(Some),
    }
}

/// Host-wide event ring, hook loader/debouncer, concurrency gate, and hold coordinator.
pub struct Hooks {
    config_dir: PathBuf,
    pub events: EventBus,
    pub holds: HoldCoordinator,
    debounce: Mutex<DebounceState>,
    gate: Arc<ConcurrencyGate>,
}

impl Hooks {
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            events: EventBus::default(),
            holds: HoldCoordinator::new(),
            debounce: Mutex::new(DebounceState::default()),
            gate: Arc::new(ConcurrencyGate::default()),
        }
    }

    /// Reads `<config_dir>/hooks.json`, returning an empty config if missing or invalid.
    /// Rejects symlinks so a non-admin cannot point the path elsewhere.
    pub fn load_config(&self) -> HooksConfig {
        let path = self.config_dir.join(HOOKS_FILE);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            _ => return HooksConfig::default(),
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "could not read hooks.json; hooks disabled");
                return HooksConfig::default();
            }
        };
        match parse_hooks(&text) {
            Ok(cfg) => cfg,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "hooks.json invalid; hooks disabled");
                HooksConfig::default()
            }
        }
    }

    /// Records `ev` in the event ring and dispatches any matching non-holding observer hooks
    /// off-thread (bounded by [`ConcurrencyGate`] and per-hook debounce).
    pub fn emit(&self, event: &str, data: serde_json::Value) -> HostEvent {
        let ev = self.events.emit(event, data);
        let cfg = self.load_config();
        let indices = cfg.observer_indices(&ev);
        if indices.is_empty() {
            return ev;
        }
        let now = Instant::now();
        for idx in indices {
            let entry = &cfg.hooks[idx];
            if entry.debounce_ms > 0 {
                let key = entry.debounce_key(idx);
                let mut debounce = self.debounce.lock().unwrap_or_else(|e| e.into_inner());
                if !debounce.should_fire(&key, entry.debounce_ms, now) {
                    tracing::debug!(hook = %entry.display_name(idx), event, "hook debounced");
                    continue;
                }
            }
            let Some(permit) = self.gate.try_acquire_owned() else {
                tracing::warn!(hook = %entry.display_name(idx), event, "hook dropped: concurrency limit reached");
                continue;
            };
            let req = HookRunRequest::from_entry(entry, &ev);
            let label = req.label.clone();
            let timeout = entry.effective_timeout();
            let config_dir = self.config_dir.clone();
            let spawned = std::thread::Builder::new()
                .name("rubylight-hook".into())
                .spawn(move || {
                    let _ = OsRunner::new(config_dir).run(&req, timeout, None);
                    drop(permit);
                });
            if let Err(error) = spawned {
                tracing::warn!(cmd = %label, %error, "could not spawn hook thread");
            }
        }
        ev
    }

    /// Runs all matching `hold: true` hooks for `ev` sequentially under one shared deadline
    /// (default 10 s, hard cap 60 s). Calls `on_waiting(message)` before each hook runs so
    /// the player's launch curtain names the hook, and always fails open.
    pub fn run_holds(
        &self,
        ev: &HostEvent,
        cancel: Option<&CommandCancellation>,
        on_waiting: impl FnMut(&str),
    ) -> Vec<HoldOutcome> {
        let cfg = self.load_config();
        let runner = OsRunner::new(self.config_dir.clone());
        self.run_holds_with(&cfg, ev, cancel, &runner, on_waiting)
    }

    /// Same as [`Self::run_holds`] with an explicit config and [`Runner`] (for tests).
    pub fn run_holds_with(
        &self,
        cfg: &HooksConfig,
        ev: &HostEvent,
        cancel: Option<&CommandCancellation>,
        runner: &dyn Runner,
        mut on_waiting: impl FnMut(&str),
    ) -> Vec<HoldOutcome> {
        let indices = cfg.holding_indices(ev);
        if indices.is_empty() {
            return Vec::new();
        }
        let pending: Vec<PendingHold> = indices
            .iter()
            .map(|&idx| {
                let entry = &cfg.hooks[idx];
                PendingHold {
                    hook_index: idx,
                    label: entry.log_label(),
                    reason: entry.waiting_message(idx),
                    timeout: entry.effective_timeout(),
                    elevated: entry.elevated,
                }
            })
            .collect();
        let shared = pending
            .iter()
            .map(|h| h.timeout)
            .fold(Duration::ZERO, Duration::saturating_add)
            .clamp(
                Duration::from_secs(1),
                Duration::from_secs(u64::from(MAX_HOLD_TIMEOUT_S)),
            );
        let token = uuid::Uuid::new_v4().to_string();
        if self
            .holds
            .begin(
                token.clone(),
                &ev.event,
                &pending[0].reason,
                shared,
                Instant::now(),
            )
            .is_err()
        {
            tracing::warn!(event = %ev.event, "recursive hold refused (fail-open)");
            return Vec::new();
        }
        let cancel_flag = AtomicBool::new(cancel.is_some_and(CommandCancellation::requested));
        let outcomes = run_holds_with_deadline(
            &pending,
            shared,
            &cancel_flag,
            || self.holds.is_released(&token),
            |reason| {
                self.holds.set_reason(&token, reason);
                on_waiting(reason);
            },
            |hold, budget, flag| {
                if cancel.is_some_and(CommandCancellation::requested) {
                    flag.store(true, Ordering::Release);
                    return HoldResult::Cancelled;
                }
                let entry = &cfg.hooks[hold.hook_index];
                let req = HookRunRequest::from_entry(entry, ev);
                let result = runner.run(&req, budget, cancel);
                if matches!(result, HoldResult::Cancelled) {
                    flag.store(true, Ordering::Release);
                }
                result
            },
        );
        self.holds.finish(&token);
        outcomes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::events::SCHEMA_VERSION;
    use serde_json::json;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let base = std::env::temp_dir()
                .canonicalize()
                .unwrap_or_else(|_| std::env::temp_dir());
            let dir = base.join(format!("rl-hooks-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_event(name: &str) -> HostEvent {
        HostEvent {
            schema_version: SCHEMA_VERSION,
            seq: 1,
            time_unix_ms: 1000,
            event: name.into(),
            data: json!({
                "app": {"id": 7, "name": "Hades"},
                "device": {"name": "Living Room TV"}
            }),
        }
    }

    #[derive(Clone)]
    struct ContractCase {
        name: &'static str,
        shell: bool,
        command: String,
        timeout: Duration,
        cancel_after: Option<Duration>,
        expected_ok: bool,
        expected_kind: &'static str,
    }

    fn shared_contract_table() -> Vec<ContractCase> {
        vec![
            ContractCase {
                name: "quick_ready_200ms",
                shell: true,
                command: "sleep 0.2 && exit 0".into(),
                timeout: Duration::from_secs(2),
                cancel_after: None,
                expected_ok: true,
                expected_kind: "completed",
            },
            ContractCase {
                name: "nonzero_fails_open",
                shell: true,
                command: "exit 3".into(),
                timeout: Duration::from_secs(2),
                cancel_after: None,
                expected_ok: false,
                expected_kind: "failed",
            },
            ContractCase {
                name: "stalled_times_out",
                shell: true,
                command: "sleep 5".into(),
                timeout: Duration::from_millis(150),
                cancel_after: None,
                expected_ok: false,
                expected_kind: "timed_out",
            },
            ContractCase {
                name: "cancel_stops_promptly",
                shell: true,
                command: "sleep 5".into(),
                timeout: Duration::from_secs(5),
                cancel_after: Some(Duration::from_millis(100)),
                expected_ok: false,
                expected_kind: "cancelled",
            },
            ContractCase {
                name: "direct_no_shell",
                shell: false,
                command: "/bin/sh -c 'exit 0'".into(),
                timeout: Duration::from_secs(2),
                cancel_after: None,
                expected_ok: true,
                expected_kind: "completed",
            },
        ]
    }

    fn kind_of(res: &HoldResult) -> &'static str {
        match res {
            HoldResult::Completed => "completed",
            HoldResult::Released => "released",
            HoldResult::Cancelled => "cancelled",
            HoldResult::TimedOut => "timed_out",
            HoldResult::Failed(_) => "failed",
            HoldResult::Refused(_) => "refused",
        }
    }

    struct FakeRunner;
    impl Runner for FakeRunner {
        fn run(
            &self,
            req: &HookRunRequest,
            timeout: Duration,
            cancel: Option<&CommandCancellation>,
        ) -> HoldResult {
            if req.command.contains("exit 3") {
                return HoldResult::Failed("exited with code 3".into());
            }
            if req.command.contains("sleep 5") {
                let deadline = Instant::now() + timeout;
                while Instant::now() < deadline {
                    if cancel.is_some_and(CommandCancellation::requested) {
                        return HoldResult::Cancelled;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                return HoldResult::TimedOut;
            }
            HoldResult::Completed
        }
    }

    fn run_contract_table(runner: &dyn Runner) {
        let ev = sample_event("game.launching");
        for case in shared_contract_table() {
            let cancel = case
                .cancel_after
                .map(|_| Arc::new(CommandCancellation::new().unwrap()));
            let cancel_thread = case.cancel_after.zip(cancel.clone()).map(|(delay, c)| {
                std::thread::spawn(move || {
                    std::thread::sleep(delay);
                    c.cancel().unwrap();
                })
            });
            let req = HookRunRequest {
                command: case.command,
                shell: case.shell,
                elevated: false,
                env: flatten_env(&ev).into_iter().collect(),
                label: "test #0".into(),
            };
            let result = runner.run(&req, case.timeout, cancel.as_deref());
            if let Some(t) = cancel_thread {
                t.join().unwrap();
            }
            assert_eq!(
                matches!(result, HoldResult::Completed),
                case.expected_ok,
                "case {}",
                case.name
            );
            assert_eq!(kind_of(&result), case.expected_kind, "case {}", case.name);
        }
    }

    #[test]
    fn shared_contract_table_passes_with_fake_runner() {
        run_contract_table(&FakeRunner);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shared_contract_table_passes_with_real_linux_processes() {
        let dir = TempDir::new();
        let runner = OsRunner::new(dir.path().to_path_buf());
        run_contract_table(&runner);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_hook_runs_in_own_group_without_shell_and_closes_extra_fds() {
        let dir = TempDir::new();
        let runner = OsRunner::new(dir.path().to_path_buf());
        let ev = sample_event("game.launching");

        // 1) shell: false passes literal "$RL_EVENT_NAME" to echo-style check; no shell expansion.
        let out = dir.path().join("arg.txt");
        let req = HookRunRequest {
            command: format!(
                "/usr/bin/env python3 -c \"import sys, pathlib; pathlib.Path(sys.argv[1]).write_text(sys.argv[2])\" '{}' '$RL_EVENT_NAME;echo bad'",
                out.display()
            ),
            shell: false,
            elevated: false,
            env: flatten_env(&ev).into_iter().collect(),
            label: "py #1".into(),
        };
        assert_eq!(
            runner.run(&req, Duration::from_secs(2), None),
            HoldResult::Completed
        );
        assert_eq!(
            std::fs::read_to_string(&out).unwrap(),
            "$RL_EVENT_NAME;echo bad"
        );

        // 2) shell: false still receives sanitized RL_EVENT_* env vars.
        let env_out = dir.path().join("env.txt");
        let req_env = HookRunRequest {
            command: format!(
                "/usr/bin/env python3 -c \"import os, sys, pathlib; pathlib.Path(sys.argv[1]).write_text(os.environ['RL_EVENT_DATA_APP_NAME'])\" '{}'",
                env_out.display()
            ),
            shell: false,
            elevated: false,
            env: flatten_env(&ev).into_iter().collect(),
            label: "py #2".into(),
        };
        assert_eq!(
            runner.run(&req_env, Duration::from_secs(2), None),
            HoldResult::Completed
        );
        assert_eq!(std::fs::read_to_string(&env_out).unwrap(), "Hades");

        // 3) Extra non-CLOEXEC fd is closed in the child via close_range(CLOSE_RANGE_CLOEXEC).
        let mut fds = [0i32; 2];
        // SAFETY: valid 2-element stack array.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let leaked_fd = fds[0];
        let fd_out = dir.path().join("fd.txt");
        let req_fd = HookRunRequest {
            command: format!(
                "/usr/bin/env python3 -c \"import os, sys, pathlib; open_ok = True\ntry:\n os.fstat(int(sys.argv[2]))\nexcept OSError:\n open_ok = False\npathlib.Path(sys.argv[1]).write_text(str(open_ok))\" '{}' '{leaked_fd}'",
                fd_out.display()
            ),
            shell: false,
            elevated: false,
            env: BTreeMap::new(),
            label: "py #3".into(),
        };
        let res = runner.run(&req_fd, Duration::from_secs(2), None);
        // SAFETY: owned pipe fds returned by libc::pipe above.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        assert_eq!(res, HoldResult::Completed);
        assert_eq!(std::fs::read_to_string(&fd_out).unwrap(), "False");

        // 4) Process-group timeout kills both leader and spawned grandchild.
        let pid_file = dir.path().join("grandchild.pid");
        let req_pg = HookRunRequest {
            command: format!("sleep 30 & echo $! > '{}' && sleep 30", pid_file.display()),
            shell: true,
            elevated: false,
            env: BTreeMap::new(),
            label: "sh #4".into(),
        };
        assert_eq!(
            runner.run(&req_pg, Duration::from_millis(250), None),
            HoldResult::TimedOut
        );
        let gc_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        // SAFETY: signal 0 only checks whether the pid exists.
        assert_eq!(unsafe { libc::kill(gc_pid, 0) }, -1);
    }

    #[test]
    fn waiting_text_names_hook_and_prevents_recursive_holds() {
        let dir = TempDir::new();
        let hooks = Hooks::new(dir.path().to_path_buf());
        let cfg = parse_hooks(
            r#"{"hooks":[{"id":"avr-switch","on":"game.launching","run":"avr","reason":"HDMI 2","hold":true,"timeout_s":5}]}"#,
        )
        .unwrap();
        let ev = sample_event("game.launching");
        let mut messages = Vec::new();
        let outcomes = hooks.run_holds_with(&cfg, &ev, None, &FakeRunner, |msg| {
            messages.push(msg.to_owned());
            // Re-entrant hold must fail open without blocking.
            assert!(
                hooks
                    .run_holds_with(&cfg, &ev, None, &FakeRunner, |_| {})
                    .is_empty()
            );
        });
        assert_eq!(messages, vec!["Waiting for avr-switch: HDMI 2"]);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].result, HoldResult::Completed);
    }

    #[tokio::test]
    async fn host_webhook_feeds_event_bus_and_hold_sets_curtain_reason() {
        let f = crate::state::test_support::Fixture::new();
        f.host
            .webhook("app.started", json!({"app": {"id": 9, "name": "Hades"}}));
        let replay = f.host.hooks.events.replay_since(0, None);
        assert_eq!(replay.events.len(), 1);
        assert_eq!(replay.events[0].event, "app.started");

        let ev = sample_event("game.launching");
        let cfg = parse_hooks(
            r#"{"hooks":[{"id":"avr-switch","on":"game.launching","run":"avr","reason":"Switching HDMI","hold":true,"timeout_s":5}]}"#,
        )
        .unwrap();
        let outcomes = f
            .host
            .hooks
            .run_holds_with(&cfg, &ev, None, &FakeRunner, |msg| {
                f.host.curtain.set_hold_reason(Some(msg.to_owned()));
                let snap = f.host.curtain.snapshot("dev-1");
                assert!(snap.active);
                assert_eq!(
                    snap.phase,
                    rubylight_native_api::curtain::CurtainPhase::StartingApp
                );
                assert_eq!(
                    snap.reason.as_deref(),
                    Some("Waiting for avr-switch: Switching HDMI")
                );
                assert_eq!(
                    f.host.curtain.state_for("launch-1").reason,
                    "Waiting for avr-switch: Switching HDMI"
                );
            });
        f.host.curtain.set_hold_reason(None);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].result, HoldResult::Completed);
        assert!(f.host.curtain.hold_reason().is_none());
    }
}
