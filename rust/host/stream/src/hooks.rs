//! Host command hook runner, reusing `butterpollo_win_io::process` (the same
//! process-group / job-object / signed-in-user-token machinery used by prep and
//! undo commands) with stricter containment:
//!
//! - Always runs as the signed-in player's ordinary rights (`Target::User { elevated: false }`).
//!   Never `LocalSystem`, never elevated, never via a shell (`cmd.exe` / `/bin/sh`).
//! - Working directory is the executable's own folder (`directory_exists(p, false)`).
//! - Event data arrives only via sanitized, capped `RL_EVENT_*` env vars and JSON on stdin.
//! - Both `config_dir` and `hooks.json` are opened unfollowed, owner/writer verified,
//!   capped at 64 KiB, and cached by `(mtime, len)`. Logs and warnings show only the
//!   hook's own name from `hooks.json`, never its path or arguments.
//! - Windows hook jobs omit `JOB_OBJECT_LIMIT_BREAKAWAY_OK`; observer threads are
//!   cancelled and joined on host shutdown.

use butterpollo_session::acl::grants_alone;
use butterpollo_session::events::{EventSeq, HostEvent, event_json, flatten_env};
use butterpollo_session::hooks::{
    ConcurrencyGate, DebounceState, HoldResult, HookEntry, HooksConfig, MAX_HOLD_TIMEOUT_S,
    MAX_HOOKS_FILE_BYTES, parse_hooks, validate_program_path,
};
use butterpollo_win_io::process::{
    CommandCancellation, Process, directory_exists, open_file_owner, open_file_writers,
    open_unfollowed, trusted_owner,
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

/// Execution seam shared between production [`OsRunner`] and tests.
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
        // Use `directory_exists(..., false)` so mapped drives work under a SYSTEM service.
        let working = req.program.parent().filter(|p| directory_exists(p, false));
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

/// Host command hook runner: verified `hooks.json` loader, debounce, concurrency
/// gate, shutdown-tracked observer workers, and pre-lock launch hold tracking.
pub struct Hooks {
    config_dir: PathBuf,
    seq: EventSeq,
    cache: Mutex<Option<CachedConfig>>,
    debounce: Mutex<DebounceState>,
    gate: Arc<ConcurrencyGate>,
    holding: AtomicBool,
    active_holds: Mutex<Vec<(String, Arc<CommandCancellation>)>>,
    shutdown: Arc<CommandCancellation>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Hooks {
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            seq: EventSeq::default(),
            cache: Mutex::new(None),
            debounce: Mutex::new(DebounceState::default()),
            gate: Arc::new(ConcurrencyGate::default()),
            holding: AtomicBool::new(false),
            active_holds: Mutex::new(Vec::new()),
            shutdown: Arc::new(
                CommandCancellation::new().expect("cannot allocate hook shutdown event"),
            ),
            workers: Mutex::new(Vec::new()),
        }
    }

    /// Cancels any active pre-launch hold matching `device_may`.
    pub fn cancel_holds_for(&self, device_may: &dyn Fn(&str) -> bool) {
        let holds = self.active_holds.lock().unwrap_or_else(|e| e.into_inner());
        for (device, cancel) in holds.iter() {
            if device_may(device) {
                let _ = cancel.cancel();
            }
        }
    }

    /// Cancels active holds and joins running observer threads during host shutdown.
    pub fn shutdown(&self, wait: Duration) {
        let _ = self.shutdown.cancel();
        self.cancel_holds_for(&|_| true);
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

    /// Opens `config_dir` and `hooks.json` unfollowed, verifies owner and writers
    /// on both handles (blocking Windows directory junctions), enforces 64 KiB cap,
    /// and caches by `(mtime, len)`.
    pub fn load_config(&self) -> HooksConfig {
        let dir = match open_unfollowed(&self.config_dir, true) {
            Ok(dir) => dir,
            Err(_) => return HooksConfig::default(),
        };
        if let Err(reason) = verify_trusted_file(&dir) {
            tracing::warn!(reason, "config directory refused for hooks.json");
            return HooksConfig::default();
        }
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
        if meta.len() > MAX_HOOKS_FILE_BYTES as u64 {
            tracing::warn!(
                bytes = meta.len(),
                limit = MAX_HOOKS_FILE_BYTES,
                "hooks.json exceeds size limit; hooks disabled"
            );
            return HooksConfig::default();
        }
        let stamp = (meta.modified().ok(), meta.len());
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
        let Ok(text) = String::from_utf8(bytes) else {
            tracing::warn!("hooks.json is not valid UTF-8; hooks disabled");
            return HooksConfig::default();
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

    /// Emits an event and dispatches matching observer hooks off-thread.
    /// Acquires the concurrency permit before updating debounce.
    pub fn emit(&self, event: &str, data: serde_json::Value) -> HostEvent {
        let ev = HostEvent::now(self.seq.next(), event, data);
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
                Ok(handle) => self
                    .workers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(handle),
                Err(error) => tracing::warn!(hook = %label, %error, "could not spawn hook thread"),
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

    /// Emits `game.launching` and runs matching `hold: true` hooks **without**
    /// holding `launch_transition`, so other devices' launches and reconnects
    /// never wait. Returns `false` only when the player cancelled/disconnected.
    pub fn wait_before_launch(
        &self,
        warnings: &butterpollo_session::session::Warnings,
        device_uuid: &str,
        device_name: &str,
        app_id: u32,
        app_name: &str,
    ) -> bool {
        let cfg = self.load_config();
        let ev = HostEvent::now(
            self.seq.next(),
            "game.launching",
            serde_json::json!({
                "app": {"id": app_id, "name": app_name},
                "device": {"name": device_name, "uuid": device_uuid},
            }),
        );
        // Also dispatch any matching non-holding observers for `game.launching`.
        if !cfg.observer_indices(&ev).is_empty() {
            let _ = self.emit("game.launching", ev.data.clone());
        }
        let Some(timed_out_name) = self.run_holds_with(&cfg, device_uuid, &ev, &OsRunner) else {
            return false;
        };
        let Some(name) = timed_out_name else {
            // The program works again, so the last time is no news any more.
            if !cfg.holding_indices(&ev).is_empty() {
                warnings.clear(crate::host_warnings::HOOK_TIMED_OUT);
            }
            return true;
        };
        let msg = format!(
            "The launch hook \"{name}\" did not finish before its time limit, so the game started anyway."
        );
        tracing::warn!(hook = %name, "{msg}");
        warnings.set(crate::host_warnings::HOOK_TIMED_OUT, msg);
        true
    }

    /// Returns `None` if cancelled, `Some(None)` if completed/failed open cleanly,
    /// or `Some(Some(hook_name))` if a hook hit its time limit.
    pub fn run_holds_with(
        &self,
        cfg: &HooksConfig,
        device_uuid: &str,
        ev: &HostEvent,
        runner: &dyn Runner,
    ) -> Option<Option<String>> {
        let indices = cfg.holding_indices(ev);
        if indices.is_empty() {
            return Some(None);
        }
        if self
            .holding
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            tracing::warn!(event = %ev.event, "recursive hold refused (fail-open)");
            return Some(None);
        }
        let cancel =
            Arc::new(CommandCancellation::new().expect("cannot allocate hook hold cancellation"));
        self.active_holds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((device_uuid.to_owned(), Arc::clone(&cancel)));
        struct HoldGuard<'a> {
            hooks: &'a Hooks,
            cancel: Arc<CommandCancellation>,
        }
        impl Drop for HoldGuard<'_> {
            fn drop(&mut self) {
                self.hooks
                    .active_holds
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|(_, c)| !Arc::ptr_eq(c, &self.cancel));
                self.hooks.holding.store(false, Ordering::Release);
            }
        }
        let _guard = HoldGuard {
            hooks: self,
            cancel: Arc::clone(&cancel),
        };
        if self.shutdown.requested() || cancel.requested() {
            return None;
        }
        let total = indices
            .iter()
            .map(|&i| cfg.hooks[i].effective_timeout())
            .fold(Duration::ZERO, Duration::saturating_add)
            .clamp(
                Duration::from_secs(1),
                Duration::from_secs(u64::from(MAX_HOLD_TIMEOUT_S)),
            );
        let deadline = Instant::now() + total;
        let mut timed_out = None;
        for idx in indices {
            if self.shutdown.requested() || cancel.requested() {
                return None;
            }
            let entry = &cfg.hooks[idx];
            let now = Instant::now();
            if now >= deadline {
                timed_out.get_or_insert_with(|| entry.display_name(idx));
                break;
            }
            let budget = entry
                .effective_timeout()
                .min(deadline.saturating_duration_since(now));
            let req = match HookRunRequest::from_entry(entry, idx, ev) {
                Ok(req) => req,
                Err(reason) => {
                    tracing::warn!(hook = %entry.log_label(idx), reason, "hold hook refused");
                    continue;
                }
            };
            match runner.run(&req, budget, Some(&cancel)) {
                HoldResult::Cancelled => return None,
                HoldResult::TimedOut => {
                    timed_out.get_or_insert_with(|| entry.display_name(idx));
                }
                HoldResult::Completed | HoldResult::Failed(_) | HoldResult::Refused(_) => {}
            }
        }
        Some(timed_out)
    }
}

fn verify_trusted_file(file: &std::fs::File) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Err("path is a reparse point / symlink".into());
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
        self.cancel_holds_for(&|_| true);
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
                "device": {"name": "Living Room TV"}
            }),
        }
    }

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
        assert_eq!(report["device"], "Living Room TV");
        assert_eq!(report["arg1"], "literal:$RL_EVENT_NAME&calc");
        assert!(report["stdin_len"].as_u64().unwrap_or(0) > 0);
        assert_eq!(
            Path::new(report["cwd"].as_str().unwrap()),
            exe.parent().unwrap()
        );

        let mut slow = req.clone();
        slow.env
            .insert("RL_HOOK_TEST_SLEEP_MS".into(), "5000".into());
        assert_eq!(
            OsRunner.run(&slow, Duration::from_millis(200), None),
            HoldResult::TimedOut
        );

        let cancel = Arc::new(CommandCancellation::new().unwrap());
        let cc = Arc::clone(&cancel);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            cc.cancel().unwrap();
        });
        assert_eq!(
            OsRunner.run(&slow, Duration::from_secs(10), Some(&cancel)),
            HoldResult::Cancelled
        );
        t.join().unwrap();
    }

    #[test]
    fn docs_hooks_examples_parse_and_match_real_events() {
        // A checkout on Windows may have put CRLF at the line ends.
        let doc = include_str!("../../../../docs/hooks.md").replace("\r\n", "\n");
        let mut blocks = Vec::new();
        let mut rest = doc.as_str();
        while let Some(start) = rest.find("```json\n") {
            let after = &rest[start + 8..];
            let end = after.find("\n```").expect("unclosed json block");
            blocks.push(&after[..end]);
            rest = &after[end + 4..];
        }
        assert_eq!(
            blocks.len(),
            2,
            "expected two JSON examples in docs/hooks.md"
        );

        let cfg1: HooksConfig = serde_json::from_str(blocks[0]).unwrap();
        assert!(
            butterpollo_session::hooks::validate_program_path_for(&cfg1.hooks[0].run[0], false)
                .is_ok()
        );
        assert_eq!(
            cfg1.holding_indices(&sample_event("game.launching")),
            vec![0]
        );

        let cfg2: HooksConfig = serde_json::from_str(blocks[1]).unwrap();
        assert!(
            butterpollo_session::hooks::validate_program_path_for(&cfg2.hooks[0].run[0], true)
                .is_ok()
        );
        assert_eq!(
            cfg2.observer_indices(&sample_event("session.started")),
            vec![0]
        );
    }

    #[test]
    fn hold_cancels_on_device_stop_and_recovers_from_panic() {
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
        let hooks = Hooks::new(TempDir::new().path().to_path_buf());
        let exe = if cfg!(windows) {
            r"C:\\Tools\\a.exe"
        } else {
            "/bin/a"
        };
        let cfg = parse_hooks(&format!(
            r#"{{"hooks":[{{"name":"boom","on":"game.launching","run":["{exe}"],"hold":true}}]}}"#
        ))
        .unwrap();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hooks.run_holds_with(&cfg, "dev-a", &sample_event("game.launching"), &PanicRunner)
        }));
        assert!(res.is_err());
        assert!(!hooks.holding.load(Ordering::Acquire));

        struct WaitCancelRunner;
        impl Runner for WaitCancelRunner {
            fn run(
                &self,
                _: &HookRunRequest,
                _: Duration,
                c: Option<&CommandCancellation>,
            ) -> HoldResult {
                let c = c.unwrap();
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until {
                    if c.requested() {
                        return HoldResult::Cancelled;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                HoldResult::Completed
            }
        }
        let hooks2 = Arc::new(Hooks::new(TempDir::new().path().to_path_buf()));
        let h = Arc::clone(&hooks2);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            h.cancel_holds_for(&|d| d == "dev-a");
        });
        assert_eq!(
            hooks2.run_holds_with(
                &cfg,
                "dev-a",
                &sample_event("game.launching"),
                &WaitCancelRunner
            ),
            None
        );
        t.join().unwrap();
    }

    #[test]
    fn debounce_waits_for_permit_and_symlink_or_oversized_refused() {
        let dir = TempDir::new();
        let hooks = Hooks::new(dir.path().to_path_buf());
        let _p: Vec<_> = (0..butterpollo_session::hooks::MAX_CONCURRENT_HOOKS)
            .map(|_| hooks.gate.try_acquire_owned().unwrap())
            .collect();
        let exe = if cfg!(windows) {
            r"C:\\Tools\\obs.exe"
        } else {
            "/bin/true"
        };
        std::fs::write(
            dir.path().join(HOOKS_FILE),
            format!(
                r#"{{"hooks":[{{"id":"obs","on":"app.started","run":["{exe}"],"debounce_ms":60000}}]}}"#
            ),
        )
        .unwrap();
        hooks.emit("app.started", json!({}));
        assert!(
            hooks
                .debounce
                .lock()
                .unwrap()
                .should_fire("id:obs", 60_000, Instant::now())
        );

        #[cfg(unix)]
        {
            std::fs::remove_file(dir.path().join(HOOKS_FILE)).unwrap();
            let target = dir.path().join("real.json");
            std::fs::write(&target, r#"{"hooks":[]}"#).unwrap();
            std::os::unix::fs::symlink(&target, dir.path().join(HOOKS_FILE)).unwrap();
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
}
