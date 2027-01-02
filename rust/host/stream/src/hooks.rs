//! Host command hook runner, reusing `butterpollo_win_io::process` (the same
//! process-group / job-object / signed-in-user-token machinery used by prep and
//! undo commands) with stricter containment:
//!
//! - Always runs as the signed-in player's ordinary rights (`Target::User { elevated: false }`).
//!   Never `LocalSystem`, never elevated, never via a shell (`cmd.exe` / `/bin/sh`).
//! - Working directory is the executable's own folder (`program.parent()`).
//! - Event payload arrives only via sanitized, size-capped `RL_EVENT_*` env vars
//!   and JSON on standard input (where pipes are available).
//! - `hooks.json` is opened unfollowed, owner/writer verified, capped at 64 KiB,
//!   and cached by `(mtime, len)`. Logs and devices see only the hook's own name.
//! - Windows hook jobs omit `JOB_OBJECT_LIMIT_BREAKAWAY_OK`; observer threads are
//!   cancelled and joined on host shutdown.

use butterpollo_session::acl::grants_alone;
use butterpollo_session::events::{EventBus, HostEvent, event_json, flatten_env};
use butterpollo_session::hooks::{
    ConcurrencyGate, DebounceState, HoldCoordinator, HoldOutcome, HoldResult, HookEntry,
    HooksConfig, MAX_HOLD_TIMEOUT_S, MAX_HOOKS_FILE_BYTES, PendingHold, parse_hooks,
    run_holds_with_deadline, validate_program_path,
};
use butterpollo_win_io::process::{
    CommandCancellation, Process, open_file_owner, open_file_writers, open_unfollowed,
    trusted_owner,
};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

pub const HOOKS_FILE: &str = "hooks.json";

/// One prepared direct-exec hook invocation passed to a [`Runner`].
#[derive(Clone, Debug)]
pub struct HookRunRequest {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: BTreeMap<String, String>,
    pub stdin_json: Vec<u8>,
    pub label: String,
}

impl HookRunRequest {
    pub fn from_entry(entry: &HookEntry, index: usize, ev: &HostEvent) -> Result<Self, String> {
        let program = entry
            .run
            .first()
            .ok_or_else(|| "hook has no executable".to_owned())?;
        validate_program_path(program)?;
        Ok(Self {
            program: PathBuf::from(program),
            args: entry.run[1..].iter().map(OsString::from).collect(),
            env: flatten_env(ev).into_iter().collect(),
            stdin_json: event_json(ev).into_bytes(),
            label: entry.log_label(index),
        })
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

/// Production hook runner backed by `butterpollo_win_io::process::Process::spawn_hook`.
pub struct OsRunner;

impl Runner for OsRunner {
    fn run(
        &self,
        req: &HookRunRequest,
        timeout: Duration,
        cancel: Option<&CommandCancellation>,
    ) -> HoldResult {
        if let Err(reason) = validate_program_path(&req.program.to_string_lossy()) {
            tracing::warn!(hook = %req.label, reason, "hook refused");
            return HoldResult::Refused(reason);
        }
        let working = req.program.parent().filter(|p| p.is_dir());
        let mut child = match Process::spawn_hook(&req.program, &req.args, working, &req.env) {
            Ok(child) => child,
            Err(error) => {
                tracing::warn!(hook = %req.label, error = %format!("{error:#}"), "hook failed to start");
                return HoldResult::Failed(format!("failed to start: {error}"));
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let payload = req.stdin_json.clone();
            let _ = std::thread::Builder::new()
                .name("rubylight-hook-stdin".into())
                .spawn(move || {
                    let _ = stdin.write_all(&payload);
                });
        }
        let process = child.process;
        let waited = match cancel {
            Some(cancel) => process.wait_cancellable(timeout, cancel),
            None => process.wait(timeout).map(Some),
        };
        match waited {
            Ok(Some(0)) => HoldResult::Completed,
            Ok(Some(code)) => {
                tracing::warn!(hook = %req.label, code, "hook exited non-zero (fail-open)");
                HoldResult::Failed(format!("exited with code {code}"))
            }
            Ok(None) => HoldResult::Cancelled,
            Err(error) => {
                // Windows `wait_cancellable` already called `stop()`; Linux/macOS do not.
                if cancel.is_none() || cfg!(not(windows)) {
                    let _ = process.stop();
                }
                tracing::warn!(hook = %req.label, error = %format!("{error:#}"), "hook timed out (fail-open)");
                HoldResult::TimedOut
            }
        }
    }
}

struct CachedConfig {
    stamp: (Option<SystemTime>, u64),
    config: HooksConfig,
}

/// Host-wide event ring, verified `hooks.json` loader, debounce, concurrency gate,
/// shutdown-tracked observer workers, and hold coordinator.
pub struct Hooks {
    config_dir: PathBuf,
    pub events: EventBus,
    pub holds: HoldCoordinator,
    cache: Mutex<Option<CachedConfig>>,
    debounce: Mutex<DebounceState>,
    gate: Arc<ConcurrencyGate>,
    shutdown: Arc<CommandCancellation>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Hooks {
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            events: EventBus::default(),
            holds: HoldCoordinator::new(),
            cache: Mutex::new(None),
            debounce: Mutex::new(DebounceState::default()),
            gate: Arc::new(ConcurrencyGate::default()),
            shutdown: Arc::new(
                CommandCancellation::new().expect("cannot allocate hook shutdown event"),
            ),
            workers: Mutex::new(Vec::new()),
        }
    }

    /// Cancels and joins all running observer hook threads during host shutdown.
    pub fn shutdown(&self, wait: Duration) {
        let _ = self.shutdown.cancel();
        let deadline = Instant::now() + wait;
        let workers = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|e| e.into_inner()));
        for handle in workers {
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }

    /// Opens `config_dir` and `hooks.json` unfollowed, verifies owner and writers,
    /// enforces [`MAX_HOOKS_FILE_BYTES`], and caches by `(mtime, len)`.
    pub fn load_config(&self) -> HooksConfig {
        let _dir = match open_unfollowed(&self.config_dir, true) {
            Ok(dir) => dir,
            Err(_) => return HooksConfig::default(),
        };
        let path = self.config_dir.join(HOOKS_FILE);
        let file = match open_unfollowed(&path, false) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return HooksConfig::default();
            }
            Err(error) => {
                tracing::warn!(%error, "hooks.json refused (not a regular unlinked file)");
                return HooksConfig::default();
            }
        };
        if let Err(reason) = verify_trusted_file(&file) {
            tracing::warn!(reason, "hooks.json refused (untrusted owner or writers)");
            return HooksConfig::default();
        }
        let meta = match file.metadata() {
            Ok(meta) if meta.is_file() => meta,
            _ => return HooksConfig::default(),
        };
        let stamp = (meta.modified().ok(), meta.len());
        if meta.len() > MAX_HOOKS_FILE_BYTES as u64 {
            tracing::warn!(
                bytes = meta.len(),
                limit = MAX_HOOKS_FILE_BYTES,
                "hooks.json exceeds size limit; hooks disabled"
            );
            return HooksConfig::default();
        }
        if let Some(cached) = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            && cached.stamp == stamp
        {
            return cached.config.clone();
        }
        let mut bytes = Vec::new();
        if let Err(error) = file
            .take(MAX_HOOKS_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
        {
            tracing::warn!(%error, "could not read hooks.json; hooks disabled");
            return HooksConfig::default();
        }
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                tracing::warn!("hooks.json is not valid UTF-8; hooks disabled");
                return HooksConfig::default();
            }
        };
        match parse_hooks(&text) {
            Ok(config) => {
                *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(CachedConfig {
                    stamp,
                    config: config.clone(),
                });
                config
            }
            Err(error) => {
                tracing::warn!(%error, "hooks.json invalid; hooks disabled");
                HooksConfig::default()
            }
        }
    }

    /// Records `ev` in the event ring and dispatches matching observer hooks off-thread.
    /// Acquires the concurrency permit *before* recording debounce so dropped bursts
    /// do not consume the debounce window.
    pub fn emit(&self, event: &str, data: serde_json::Value) -> HostEvent {
        let ev = self.events.emit(event, data);
        if self.shutdown.requested() {
            return ev;
        }
        let cfg = self.load_config();
        let indices = cfg.observer_indices(&ev);
        if indices.is_empty() {
            return ev;
        }
        self.reap_finished_workers();
        let now = Instant::now();
        for idx in indices {
            let entry = &cfg.hooks[idx];
            let Some(permit) = self.gate.try_acquire_owned() else {
                tracing::warn!(hook = %entry.log_label(idx), event, "hook dropped: concurrency limit reached");
                continue;
            };
            if entry.debounce_ms > 0 {
                let key = entry.debounce_key(idx);
                let mut debounce = self.debounce.lock().unwrap_or_else(|e| e.into_inner());
                if !debounce.should_fire(&key, entry.debounce_ms, now) {
                    tracing::debug!(hook = %entry.log_label(idx), event, "hook debounced");
                    continue;
                }
            }
            let req = match HookRunRequest::from_entry(entry, idx, &ev) {
                Ok(req) => req,
                Err(reason) => {
                    tracing::warn!(hook = %entry.log_label(idx), reason, "hook refused");
                    continue;
                }
            };
            let label = req.label.clone();
            let timeout = entry.effective_timeout();
            let cancel = Arc::clone(&self.shutdown);
            match std::thread::Builder::new()
                .name("rubylight-hook".into())
                .spawn(move || {
                    let _ = OsRunner.run(&req, timeout, Some(&cancel));
                    drop(permit);
                }) {
                Ok(handle) => {
                    self.workers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(handle);
                }
                Err(error) => {
                    tracing::warn!(hook = %label, %error, "could not spawn hook thread");
                }
            }
        }
        ev
    }

    fn reap_finished_workers(&self) {
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < workers.len() {
            if workers[i].is_finished() {
                let _ = workers.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
    }

    /// Runs matching `hold: true` hooks under one shared deadline (10 s default, 60 s max).
    /// `on_waiting(reason, skip)` lets the launching player dismiss the hold and continue
    /// without cancelling the launch itself. Always cleans up even on panic or unwind.
    pub fn run_holds(
        self: &Arc<Self>,
        ev: &HostEvent,
        cancel: Option<&CommandCancellation>,
        on_waiting: impl FnMut(&str, Arc<dyn Fn() + Send + Sync>),
    ) -> Vec<HoldOutcome> {
        let cfg = self.load_config();
        self.run_holds_with(&cfg, ev, cancel, &OsRunner, on_waiting)
    }

    pub fn run_holds_with(
        self: &Arc<Self>,
        cfg: &HooksConfig,
        ev: &HostEvent,
        cancel: Option<&CommandCancellation>,
        runner: &dyn Runner,
        mut on_waiting: impl FnMut(&str, Arc<dyn Fn() + Send + Sync>),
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
                    label: entry.log_label(idx),
                    reason: entry.waiting_message(idx),
                    timeout: entry.effective_timeout(),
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
        struct FinishGuard<'a> {
            holds: &'a HoldCoordinator,
            token: String,
        }
        impl Drop for FinishGuard<'_> {
            fn drop(&mut self) {
                self.holds.finish(&self.token);
            }
        }
        let _finish = FinishGuard {
            holds: &self.holds,
            token: token.clone(),
        };
        let hold_cancel =
            Arc::new(CommandCancellation::new().expect("cannot allocate hook hold cancellation"));
        let skip_hooks = Arc::clone(self);
        let skip_token = token.clone();
        let skip_cancel = Arc::clone(&hold_cancel);
        let skip_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            skip_hooks.holds.release(&skip_token);
            let _ = skip_cancel.cancel();
        });
        let cancel_flag = AtomicBool::new(cancel.is_some_and(CommandCancellation::requested));
        run_holds_with_deadline(
            &pending,
            shared,
            &cancel_flag,
            || self.holds.is_released(&token),
            |reason| {
                self.holds.set_reason(&token, reason);
                on_waiting(reason, Arc::clone(&skip_cb));
            },
            |hold, budget, flag| {
                if cancel.is_some_and(CommandCancellation::requested) {
                    flag.store(true, Ordering::Release);
                    return HoldResult::Cancelled;
                }
                if self.holds.is_released(&token) {
                    return HoldResult::Released;
                }
                let entry = &cfg.hooks[hold.hook_index];
                let req = match HookRunRequest::from_entry(entry, hold.hook_index, ev) {
                    Ok(req) => req,
                    Err(reason) => return HoldResult::Refused(reason),
                };
                // Bridge launch cancel to this hold's cancel so dismiss skips only the hold.
                let done = AtomicBool::new(false);
                let result = std::thread::scope(|scope| {
                    let forward = cancel.map(|launch_cancel| {
                        let done = &done;
                        let hc = &hold_cancel;
                        scope.spawn(move || {
                            while !done.load(Ordering::Acquire) {
                                if launch_cancel.requested() {
                                    let _ = hc.cancel();
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(20));
                            }
                        })
                    });
                    let result = runner.run(&req, budget, Some(&hold_cancel));
                    done.store(true, Ordering::Release);
                    if let Some(t) = forward {
                        let _ = t.join();
                    }
                    result
                });
                if self.holds.is_released(&token) {
                    return HoldResult::Released;
                }
                if cancel.is_some_and(CommandCancellation::requested) {
                    flag.store(true, Ordering::Release);
                    return HoldResult::Cancelled;
                }
                if matches!(result, HoldResult::Cancelled) {
                    flag.store(true, Ordering::Release);
                }
                result
            },
        )
    }
}

fn verify_trusted_file(file: &std::fs::File) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Err("file is a reparse point / symlink".into());
        }
    }
    let owner = open_file_owner(file).map_err(|e| format!("reading owner: {e:#}"))?;
    if !trusted_owner(&owner).map_err(|e| format!("checking owner: {e:#}"))? {
        return Err(format!("owner {owner} is not trusted"));
    }
    let writers = open_file_writers(file).map_err(|e| format!("reading writers: {e:#}"))?;
    if let Some(sid) = writers
        .iter()
        .find(|sid| grants_alone(sid) && !trusted_owner(sid).unwrap_or(false))
    {
        return Err(format!("writable by untrusted account {sid}"));
    }
    Ok(())
}

impl Drop for Hooks {
    fn drop(&mut self) {
        let _ = self.shutdown.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::events::SCHEMA_VERSION;
    use serde_json::json;
    use std::path::Path;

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
                "app": {"id": 7, "name": "Hades & Co"},
                "device": {"name": "Living Room TV & Box"}
            }),
        }
    }

    /// Invoked by `real_os_runner_self_test` via `std::env::current_exe()` so both
    /// Linux and Windows test a real executable owned by the test itself.
    #[test]
    fn hook_test_child_entry() {
        if std::env::var_os("RL_HOOK_TEST_CHILD").is_none() {
            return;
        }
        let out = std::env::var_os("RL_HOOK_TEST_OUT").expect("RL_HOOK_TEST_OUT");
        let sleep_ms: u64 = std::env::var("RL_HOOK_TEST_SLEEP_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut stdin_buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut stdin_buf);
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let report = json!({
            "event": std::env::var("RL_EVENT_NAME").unwrap_or_default(),
            "device": std::env::var("RL_EVENT_DATA_DEVICE_NAME").unwrap_or_default(),
            "stdin_len": stdin_buf.len(),
            "cwd": cwd,
            "arg1": std::env::args().skip(1).find(|a| a.starts_with("literal:")).unwrap_or_default(),
        });
        std::fs::write(out, report.to_string()).unwrap();
        if sleep_ms > 0 {
            std::thread::sleep(Duration::from_millis(sleep_ms));
        }
    }

    #[test]
    fn real_os_runner_direct_exec_env_stdin_cwd_timeout_and_cancel() {
        let dir = TempDir::new();
        let out = dir.path().join("report.json");
        let exe = std::env::current_exe().unwrap();
        let ev = sample_event("game.launching");
        let mut env: BTreeMap<String, String> = flatten_env(&ev).into_iter().collect();
        env.insert("RL_HOOK_TEST_CHILD".into(), "1".into());
        env.insert("RL_HOOK_TEST_OUT".into(), out.to_string_lossy().into());

        // 1) Normal execution: literal metacharacters, sanitized env, stdin JSON, cwd == exe.parent().
        let req = HookRunRequest {
            program: exe.clone(),
            args: vec![
                OsString::from("--exact"),
                OsString::from("hooks::tests::hook_test_child_entry"),
                OsString::from("--nocapture"),
                OsString::from("literal:$RL_EVENT_NAME&calc"),
            ],
            env: env.clone(),
            stdin_json: event_json(&ev).into_bytes(),
            label: "self (#1)".into(),
        };
        assert_eq!(
            OsRunner.run(&req, Duration::from_secs(10), None),
            HoldResult::Completed
        );
        let report: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(report["event"], "game.launching");
        assert_eq!(report["device"], "Living Room TV & Box");
        assert_eq!(report["arg1"], "literal:$RL_EVENT_NAME&calc");
        assert!(report["stdin_len"].as_u64().unwrap_or(0) > 0);
        assert_eq!(
            Path::new(report["cwd"].as_str().unwrap()),
            exe.parent().unwrap()
        );

        // 2) Timeout stops the running child.
        let mut slow = req.clone();
        slow.env
            .insert("RL_HOOK_TEST_SLEEP_MS".into(), "5000".into());
        assert_eq!(
            OsRunner.run(&slow, Duration::from_millis(200), None),
            HoldResult::TimedOut
        );

        // 3) Cancel stops promptly.
        let cancel = Arc::new(CommandCancellation::new().unwrap());
        let cancel_clone = Arc::clone(&cancel);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            cancel_clone.cancel().unwrap();
        });
        let started = Instant::now();
        assert_eq!(
            OsRunner.run(&slow, Duration::from_secs(10), Some(&cancel)),
            HoldResult::Cancelled
        );
        t.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn hold_banner_is_scoped_monotonic_dismissible_and_panic_safe() {
        let f = crate::state::test_support::Fixture::new();
        let released = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        f.host.curtain.set_hold(
            "launch-a",
            "owner-a",
            "Waiting for avr: HDMI 2".into(),
            Arc::new(move || flag.store(true, Ordering::Release)),
        );
        // Other device sees nothing.
        assert!(!f.host.curtain.snapshot("owner-b").active);
        assert_ne!(
            f.host.curtain.state_for("launch-b").reason,
            "Waiting for avr: HDMI 2"
        );
        // Owner sees reason and can dismiss to skip waiting.
        let snap = f.host.curtain.snapshot("owner-a");
        assert!(snap.active && snap.dismissible);
        assert_eq!(snap.reason.as_deref(), Some("Waiting for avr: HDMI 2"));
        let hold_seq = f.host.curtain.state_for("launch-a").sequence;
        let _ = f.host.curtain.dismiss("owner-a").unwrap();
        assert!(released.load(Ordering::Acquire));
        assert!(f.host.curtain.hold_reason_for("owner-a").is_none());
        // Sequence never regresses when the real curtain begins afterwards.
        f.host
            .curtain
            .begin("launch-a", "owner-a", "gen-1".into(), false);
        assert!(f.host.curtain.state_for("launch-a").sequence > hold_seq);

        // Panic inside runner still releases HoldCoordinator (FinishGuard).
        let hooks = Arc::new(Hooks::new(TempDir::new().path().to_path_buf()));
        let cfg = parse_hooks(
            r#"{"hooks":[{"name":"boom","on":"game.launching","run":["/bin/a"],"hold":true}]}"#,
        )
        .unwrap();
        struct PanicRunner;
        impl Runner for PanicRunner {
            fn run(
                &self,
                _: &HookRunRequest,
                _: Duration,
                _: Option<&CommandCancellation>,
            ) -> HoldResult {
                panic!("boom");
            }
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hooks.run_holds_with(
                &cfg,
                &sample_event("game.launching"),
                None,
                &PanicRunner,
                |_, _| {},
            )
        }));
        assert!(res.is_err());
        assert!(hooks.holds.status(Instant::now()).is_none());
    }

    #[test]
    fn host_webhook_feeds_bus_and_debounce_waits_for_permit() {
        let f = crate::state::test_support::Fixture::new();
        f.host
            .webhook("app.started", json!({"app": {"id": 9, "name": "Hades"}}));
        assert_eq!(f.host.hooks.events.replay_since(0, None).events.len(), 1);

        // Holding all permits prevents debounce from consuming the window.
        let dir = TempDir::new();
        let hooks = Hooks::new(dir.path().to_path_buf());
        let _p: Vec<_> = (0..butterpollo_session::hooks::MAX_CONCURRENT_HOOKS)
            .map(|_| hooks.gate.try_acquire_owned().unwrap())
            .collect();
        std::fs::write(
            dir.path().join(HOOKS_FILE),
            r#"{"hooks":[{"id":"obs","on":"app.started","run":["/bin/true"],"debounce_ms":60000}]}"#,
        )
        .unwrap();
        hooks.emit("app.started", json!({}));
        assert!(
            hooks
                .debounce
                .lock()
                .unwrap()
                .should_fire("id:obs", 60_000, Instant::now()),
            "dropped event must not consume debounce window"
        );
    }

    #[cfg(unix)]
    #[test]
    fn load_config_refuses_symlink_and_oversized_file() {
        let dir = TempDir::new();
        let target = dir.path().join("real.json");
        std::fs::write(&target, r#"{"hooks":[]}"#).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(HOOKS_FILE)).unwrap();
        let hooks = Hooks::new(dir.path().to_path_buf());
        assert!(hooks.load_config().hooks.is_empty());

        std::fs::remove_file(dir.path().join(HOOKS_FILE)).unwrap();
        std::fs::write(
            dir.path().join(HOOKS_FILE),
            " ".repeat(MAX_HOOKS_FILE_BYTES + 1),
        )
        .unwrap();
        assert!(hooks.load_config().hooks.is_empty());
    }
}
