//! Async Tokio host server lifecycle, logging, panic hook, and graceful shutdown.
use crate::service_tasks;
use anyhow::{Context, Result};
use butterpollo_gamestream::{
    nvhttp::{self, GamestreamState},
    rtsp_server,
};
use butterpollo_stream::{
    display_session::displays_settling, dsu, game_files, game_settings, host_warnings,
    internet_play, invites, library, logging, mcp_bridge, multiclient, network, nvidia_component,
    paired_https, radeon_session, remote_display, runtime, session_end, state, steamgriddb, stream,
    tls, webrtc_bridge::WebRtcWebService, win_bridge,
};
use butterpollo_web::{native_api, web};
use butterpollo_webrtc::WebRtcRuntime;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

#[cfg(windows)]
fn log_encoder_gpu_check() {
    use butterpollo_media_policy::encoder_gpu::{Refusal, Runtimes, check};
    let adapters = butterpollo_win_graphics::capture::gpus()
        .map(|gpus| butterpollo_win_graphics::capture::gpu_adapters(&gpus))
        .unwrap_or_default();
    match check(&adapters, Runtimes::ALL) {
        Ok(()) => {}
        // No driver may only mean the GPU is not up yet, as at boot.
        Err(refusal @ Refusal::NoGpu) => {
            tracing::warn!(%refusal, "no graphics adapter yet; streams wait for an AMD, NVIDIA or Intel GPU");
        }
        Err(refusal) => {
            tracing::error!(%refusal, "this PC cannot stream; no AMD, NVIDIA or Intel GPU");
        }
    }
}

enum StartupSink {
    Buffer(Vec<u8>),
    Live(tracing_appender::non_blocking::NonBlocking),
}

const STARTUP_LOG_BUFFER_MAX: usize = 1024 * 1024;

#[derive(Clone)]
struct StartupWriter(Arc<std::sync::Mutex<StartupSink>>);

struct StartupWriterGuard(Arc<std::sync::Mutex<StartupSink>>);

impl StartupWriter {
    fn new() -> Self {
        Self(Arc::new(std::sync::Mutex::new(StartupSink::Buffer(
            Vec::new(),
        ))))
    }

    fn attach(
        &self,
        shared_log: &SharedLogFile,
        writer: tracing_appender::non_blocking::NonBlocking,
    ) {
        let mut sink = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let StartupSink::Buffer(buffered) = &*sink
            && !buffered.is_empty()
        {
            use std::io::Write;
            let mut file = shared_log
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = file.write_all(buffered);
            let _ = file.flush();
        }
        *sink = StartupSink::Live(writer);
    }
}

impl std::io::Write for StartupWriterGuard {
    /// `buf` is one whole event: the log library writes each with one call.
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let event = butterpollo_session::logfile::one_event(buf);
        let mut sink = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut *sink {
            StartupSink::Buffer(pending) => {
                let room = STARTUP_LOG_BUFFER_MAX.saturating_sub(pending.len());
                let take = event.len().min(room);
                pending.extend_from_slice(&event[..take]);
            }
            StartupSink::Live(writer) => writer.write_all(&event)?,
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut sink = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut *sink {
            StartupSink::Buffer(_) => Ok(()),
            StartupSink::Live(writer) => writer.flush(),
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for StartupWriter {
    type Writer = StartupWriterGuard;

    fn make_writer(&'a self) -> Self::Writer {
        StartupWriterGuard(self.0.clone())
    }
}

#[derive(Clone)]
struct SharedLogFile(std::sync::Arc<std::sync::Mutex<butterpollo_session::logfile::RotatingFile>>);

impl SharedLogFile {
    fn new(file: butterpollo_session::logfile::RotatingFile) -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(file)))
    }
}

impl std::io::Write for SharedLogFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .flush()
    }
}

fn utc_timestamp(now: std::time::SystemTime) -> String {
    let dt = time::OffsetDateTime::from(now);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.microsecond(),
    )
}

fn panic_payload(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn format_panic_line(
    timestamp: &str,
    thread: &str,
    location: Option<&str>,
    message: &str,
) -> String {
    let location = location.unwrap_or("unknown");
    format!(
        "{timestamp} ERROR butterpollo: host panicked thread={thread:?} location={location:?} message={message:?}\n"
    )
}

/// Writes a line straight to the log file, past the queue of the others, and has `finish` push it
/// on. False when the file stays locked or refuses it.
fn write_direct(
    log: &SharedLogFile,
    line: &str,
    finish: impl Fn(&mut butterpollo_session::logfile::RotatingFile) -> std::io::Result<()>,
) -> bool {
    use std::io::Write;
    let deadline = Instant::now() + Duration::from_millis(50);
    loop {
        let mut file = match log.0.try_lock() {
            Ok(file) => file,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
        };
        return file.write_all(line.as_bytes()).is_ok() && finish(&mut file).is_ok();
    }
}

fn write_panic_line(log: &SharedLogFile, line: &str) -> bool {
    write_direct(log, line, std::io::Write::flush)
}

/// Lines that have to outlive the PC going down ([`butterpollo_session::logfile::on_disk`]).
fn write_on_disk(log: &SharedLogFile, line: &str) -> bool {
    let time = utc_timestamp(std::time::SystemTime::now());
    write_direct(
        log,
        &format!("{time}  INFO butterpollo: {line}\n"),
        |file| file.sync(),
    )
}

/// Logs panics directly to `butterpollo.log` and flushes before the process aborts
/// (`panic = "abort"` in release) or the crash minidump helper runs.
fn install_panic_hook(log: SharedLogFile) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        thread_local! {
            static IN_HOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        if !IN_HOOK.replace(true) {
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
            let message = panic_payload(info);
            let timestamp = utc_timestamp(std::time::SystemTime::now());
            let line = format_panic_line(&timestamp, &thread, location.as_deref(), &message);
            if !write_panic_line(&log, &line) {
                tracing::error!(
                    thread = %thread,
                    location = location.as_deref().unwrap_or("unknown"),
                    panic = %message,
                    "host panicked"
                );
            }
            IN_HOOK.set(false);
        }
        previous(info);
    }));
}

/// Host warning code for a service give-up episode
/// (`butterpollo_stream::host_warnings` codes live alongside this pattern).
const SERVICE_RESTART_LIMIT: &str = "service_restart_limit";
/// The supervisor's restart-limit marker file in the profile directory; the
/// name must match `restart_limit_marker` in the service's `supervisor.rs`
/// exactly (the service writes it in this host's `--config-dir`).
const SERVICE_RESTART_LIMIT_MARKER: &str = "service-restart-limit.json";

/// The restart-limit marker at startup, if the service gave up restarting
/// this host in an earlier episode: its path and body, still on disk. The
/// caller surfaces it first and deletes it after (see
/// [`surface_service_restart_limit`]), so it shows once per episode. An
/// unreadable marker still surfaces, with an empty body.
fn read_restart_limit_marker(directory: &std::path::Path) -> Option<(PathBuf, String)> {
    let marker = directory.join(SERVICE_RESTART_LIMIT_MARKER);
    if !marker.is_file() {
        return None;
    }
    let body = std::fs::read_to_string(&marker).unwrap_or_default();
    Some((marker, body))
}

fn delete_restart_limit_marker(marker: &std::path::Path) {
    if let Err(error) = std::fs::remove_file(marker) {
        // It surfaces again at the next start; say why in the log.
        tracing::warn!(%error, "the restart-limit marker could not be deleted; it will be shown again at the next start");
    }
}

/// Surface a previous service give-up episode (the marker the supervisor
/// wrote when it stopped restarting the host) as a host warning, then
/// delete the marker so it shows once. Only restarting the service (or
/// Windows) revives hosting after a give-up.
fn surface_service_restart_limit(h: &state::Shared) {
    let Some((marker, body)) = read_restart_limit_marker(&h.directory) else {
        return;
    };
    tracing::error!(
        marker = %marker.display(),
        marker_body = %body.trim(),
        "the service gave up restarting the host after repeated failures; hosting stopped until the service is restarted"
    );
    h.warnings.set(
        SERVICE_RESTART_LIMIT,
        "Rubylight had stopped after several failures in a short time. It runs again now. If this comes back, download the support bundle under Help and report it.",
    );
    delete_restart_limit_marker(&marker);
}

#[cfg(any(target_os = "linux", test))]
fn validate_seat_contract_port(port: Option<u16>) -> Result<u16> {
    let port = port.ok_or_else(|| {
        anyhow::anyhow!("--seat-contract requires a seat port in 48100..=48800 (stride 100)")
    })?;
    anyhow::ensure!(
        (48100..=48800).contains(&port) && port.is_multiple_of(100),
        "seat port {port} outside managed seat block 48100..=48800 (stride 100)"
    );
    Ok(port)
}

#[cfg(target_os = "linux")]
fn apply_seat_contract_args(args: &mut crate::cli::Args) -> Result<Option<String>> {
    if !args.seat_contract {
        return Ok(None);
    }
    butterpollo_win_io::process::disable_dumpable()?;
    butterpollo_win_io::input::enable_seat_contract();
    args.no_tray = true;
    if args.config_dir.is_none()
        && let Ok(dir) = std::env::var("RUBYLIGHT_CONFIG_DIR")
        && !dir.is_empty()
    {
        args.config_dir = Some(PathBuf::from(dir));
    }
    if let Ok(port_str) = std::env::var("RUBYLIGHT_SEAT_BASE_PORT") {
        let port: u16 = port_str
            .parse()
            .context("RUBYLIGHT_SEAT_BASE_PORT must be a valid port")?;
        args.port = Some(port);
    }
    args.port = Some(validate_seat_contract_port(args.port)?);
    let seat_name = std::env::var("RUBYLIGHT_SEAT_NAME")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok(seat_name)
}

pub(crate) async fn run(args: crate::cli::Args, assets: PathBuf) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    anyhow::ensure!(
        !butterpollo_win_io::process::elevated()?,
        "Start Rubylight as your desktop user. The host cannot run as root."
    );
    #[cfg(target_os = "linux")]
    let mut args = args;
    #[cfg(target_os = "linux")]
    let seat_contract_name = apply_seat_contract_args(&mut args)?;
    let supervised = args.service_stop_source.is_some();
    anyhow::ensure!(
        !cfg!(target_os = "macos") || !supervised,
        "A host service isn't available on macOS."
    );
    let stop_signal =
        butterpollo_win_io::process::StopSignal::new(args.service_stop_source.as_deref())?;
    let directory = match &args.config_dir {
        Some(directory) => directory.clone(),
        None => butterpollo_session::paths::portable_profile()?,
    };
    #[cfg(target_os = "linux")]
    butterpollo_win_graphics::capture::set_portal_directory(&directory);
    if let Some(dir) = &args.timing_record {
        let resolved = if dir == std::path::Path::new("@parent") {
            directory.parent().unwrap_or(&directory).join("record")
        } else {
            dir.clone()
        };
        butterpollo_stream::timing_record::set_directory(resolved);
    }
    // Before anything reads or changes the profile.
    #[cfg(target_os = "macos")]
    {
        butterpollo_win_display::display_recovery::own(&directory)?;
        butterpollo_win_graphics::timing::disable_power_throttling();
    }
    let startup_writer = StartupWriter::new();
    {
        use tracing_subscriber::prelude::*;
        // Initialize tracing before `Host::load` so startup diagnostics are
        // buffered until the configured log file is opened and attached.
        // The service host has no console; formatting every event a second
        // time for a stdout nobody reads is wasted work.
        let terminal = std::io::IsTerminal::is_terminal(&std::io::stdout());
        tracing_subscriber::registry()
            .with(logging::layer_with_override(
                "info",
                args.rust_log.as_deref(),
            ))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(startup_writer.clone())
                    .with_ansi(false),
            )
            .with(terminal.then(tracing_subscriber::fmt::layer))
            .init();
    }
    let h = state::Host::load(directory, assets, args.port)?;
    #[cfg(target_os = "linux")]
    if args.seat_contract {
        // Seats live in an isolated pasta netns; the owner's host announces seats on mDNS.
        let mut config = h.config.write().unwrap();
        config
            .values
            .insert("enable_discovery".into(), "false".into());
        if let Some(seat_name) = &seat_contract_name
            && config.get("sunshine_name", "").trim().is_empty()
        {
            let pc = butterpollo_win_io::net::host_name().unwrap_or_else(|| "Rubylight".into());
            config
                .values
                .insert("sunshine_name".into(), format!("{pc} \u{2013} {seat_name}"));
        }
    }
    #[cfg(target_os = "linux")]
    {
        use butterpollo_win_graphics::encoder::interrupted;
        let host = std::sync::Arc::downgrade(&h);
        interrupted::initialize(&h.directory, move || {
            if let Some(host) = host.upgrade() {
                host.refresh_card_warning();
            }
        });
        h.refresh_card_warning();
    }
    butterpollo_stream::dvr_store::recover_at_start(&h);
    // Crash reporting must not keep the host from starting, e.g. when the
    // reporter process is blocked.
    let crash_reporting = butterpollo_win_io::crash::initialize(&h.directory).err();
    win_bridge::install_hooks();
    #[cfg(target_os = "linux")]
    if butterpollo_win_io::service::default_profile(&h.directory)
        && let Err(error) = butterpollo_win_io::limiter::publish(&h.directory)
    {
        tracing::warn!(
            error = format!("{error:#}"),
            "games that the host does not start itself have no frame limit"
        );
    }
    let display_recovery = match butterpollo_win_display::display_recovery::initialize_with(
        &h.directory,
        win_bridge::recovery_hooks(),
    ) {
        Ok(outcome) => outcome,
        Err(error) if !error.to_string().contains("another host owns") => {
            tracing::warn!(
                error = format!("{error:#}"),
                "display recovery initialization reported an error; continuing startup"
            );
            Some(error)
        }
        Err(error) => return Err(error),
    };
    #[cfg(windows)]
    if let Err(error) = butterpollo_win_io::audio_route::check_startup_speakers(&h.directory) {
        tracing::warn!(%error, "could not check the PC's speakers at startup");
    }
    let log_path = h
        .config
        .read()
        .unwrap()
        .path("log_path", &h.directory, "logs/butterpollo.log");
    let open = |path: &std::path::Path| -> Result<_> {
        std::fs::create_dir_all(path.parent().context("log directory missing")?)?;
        Ok(butterpollo_session::logfile::RotatingFile::open_default(
            path,
        )?)
    };
    // A log_path that cannot be used (a folder, a missing drive) falls back to
    // the default file instead of keeping the host, and its console, down.
    let default_log = h.directory.join("logs/butterpollo.log");
    let (appender, unusable_log) = match open(&log_path) {
        Ok(appender) => (appender, None),
        Err(error) if log_path != default_log => (open(&default_log)?, Some((log_path, error))),
        Err(error) => return Err(error),
    };
    let log_level = h.config.read().unwrap().log_level();
    let shared_log = SharedLogFile::new(appender);
    let (writer, log_guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(8192)
        .lossy(true)
        .finish(shared_log.clone());
    startup_writer.attach(&shared_log, writer);
    logging::apply(log_level);
    {
        let log = shared_log.clone();
        butterpollo_session::logfile::set_on_disk(move |line| {
            if !write_on_disk(&log, line) {
                tracing::info!("{line}");
            }
        });
    }
    install_panic_hook(shared_log);
    let code = match run_logged(
        &args,
        h.clone(),
        supervised,
        stop_signal,
        unusable_log,
        crash_reporting,
        display_recovery,
    )
    .await
    {
        Ok(code) => code,
        Err(error) => {
            tracing::error!(
                reason = h.stop_reason().unwrap_or("startup_or_runtime_error"),
                error = %format!("{error:#}"),
                exit_code = 1u32,
                "host exiting with error"
            );
            eprintln!("Error: {error:?}");
            1
        }
    };
    drop(log_guard);
    // The shutdown has waited for all that must finish. Returning would drop the runtime, whose
    // timers end at once: a cover download still going on a blocking thread then panics, which
    // aborts the host.
    std::process::exit(code)
}

/// Ends the streams once another user has the screen.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stop_inactive_login(h: &state::Shared) -> impl Fn() + Send + 'static {
    let host = Arc::downgrade(h);
    move || {
        butterpollo_win_io::input::UsbipDriver::revoke();
        if let Some(host) = host.upgrade() {
            host.note_session_switch();
            let canceled = host
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .request_stop(None);
            drop(canceled);
            #[cfg(target_os = "macos")]
            host.device_guests.notify_wake();
            tracing::info!("the graphical login became inactive, stopping its streams");
        }
    }
}

/// The boot service has no desktop environment. Let systemd supply it on
/// the next start, once the last game (including a paused game) has ended.
#[cfg(target_os = "linux")]
fn wait_for_desktop(h: &state::Shared) -> Result<()> {
    let host = Arc::downgrade(h);
    std::thread::Builder::new()
        .name("wait-for-desktop".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let Some(host) = host.upgrade() else { break };
                if host.stop.load(Ordering::Acquire) {
                    break;
                }
                if butterpollo_win_io::process::boot::desktop_ready().unwrap_or(false)
                    && restart_for_desktop(&host)
                {
                    break;
                }
            }
        })?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn restart_for_desktop(host: &state::Shared) -> bool {
    let Some(_gate) = butterpollo_stream::power_action::idle(host) else {
        return false;
    };
    if !host.stop.load(Ordering::Acquire) {
        host.request_stop("desktop_ready", true);
    }
    true
}

#[allow(clippy::too_many_arguments)]
async fn run_logged(
    args: &crate::cli::Args,
    h: state::Shared,
    supervised: bool,
    stop_signal: butterpollo_win_io::process::StopSignal,
    unusable_log: Option<(PathBuf, anyhow::Error)>,
    crash_reporting: Option<anyhow::Error>,
    display_recovery: Option<anyhow::Error>,
) -> Result<i32> {
    #[cfg(target_os = "macos")]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    if let Some((path, error)) = unusable_log {
        tracing::warn!(
            path = %path.display(),
            error = format!("{error:#}"),
            "log_path cannot be used; logging to the default file"
        );
    }
    if let Some(error) = crash_reporting {
        tracing::warn!(
            error = format!("{error:#}"),
            "crash reporting unavailable; the host runs without crash reports"
        );
    }
    butterpollo_win_io::crash::log_earlier(&h.directory, {
        let h = h.clone();
        move |crash| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            let now = now.as_millis() as u64;
            host_warnings::crashed(&h.directory, &h.warnings, &crash, now);
        }
    });
    if let Some(error) = display_recovery {
        tracing::warn!(
            error = format!("{error:#}"),
            "display settings from an interrupted stream were not all restored"
        );
    }
    // A service give-up episode from an earlier run shows once here.
    if !cfg!(target_os = "macos") {
        surface_service_restart_limit(&h);
    }
    #[cfg(target_os = "linux")]
    std::thread::spawn({
        let h = h.clone();
        move || butterpollo_stream::updater::tell_older_gamescope(&h)
    });
    // Games a host that stopped mid-suspend left frozen run again first.
    crate::suspend_recovery::at_start(&h.directory);
    // Once logging runs: an unreadable file says so.
    butterpollo_win_display::display_arrangement::initialize_remembered(&h.directory);
    if !cfg!(target_os = "macos")
        && let Err(error) = butterpollo_win_io::audio_app_route::recover(&h.directory)
    {
        tracing::warn!(
            error = format!("{error:#}"),
            "game audio devices from an interrupted stream were not all restored; retrying"
        );
    }
    if let Some(journal) = h.recover_session() {
        tracing::warn!(
            state = ?journal.state,
            owner = ?journal.owner,
            app = ?journal.app,
            "the previous host stopped during a session; it was cleared"
        );
    }
    if let Err(error) = library::stamp_synced(&h) {
        tracing::error!(error = %format!("{error:#}"), "the synced apps could not be stamped with their sync");
    }
    // NVIDIA's power profile for this executable before any GPU device opens in this process: the
    // driver reads it when the process first loads there, and NVENC at idle clocks encodes slower.
    // The driver panel controls the settings of the GPU the host streams from: Radeon's or
    // NVIDIA's. It is chosen once per host start. A Mac has neither.
    let panel_driver = if cfg!(target_os = "macos") {
        None
    } else {
        let nvidia_config = h.config.read().unwrap().clone();
        Some(
            tokio::task::spawn_blocking(move || {
                butterpollo_win_graphics::nvidia_profile::apply_configured(&nvidia_config);
                butterpollo_win_graphics::capture::panel_driver(&win_bridge::probe_config(
                    &nvidia_config,
                    None,
                ))
            })
            .await
            .unwrap_or_default(),
        )
    };
    // With the NVIDIA component installed, the GPU and driver are asked which image enhancements
    // they offer, after the power profile, off startup's path: serverinfo and the console read
    // the answer. An adapter from an earlier host version is replaced first.
    nvidia_component::start(&h);
    // The first launcher scan for the native library runs on its own thread, so the first request
    // finds it done and startup does not wait.
    library::installed(&h);
    // Radeon settings a crashed run left changed are put back by the Radeon worker thread, which
    // owns every later Radeon write too and queues them behind the recovery. Startup does not
    // wait for it, and with no journal it never touches ADLX. The worker logs failures and retries.
    if let Some(panel_driver) = panel_driver {
        tracing::info!(
            driver = panel_driver.name(),
            "the driver settings panel controls this GPU maker's driver"
        );
        if let Err(error) = radeon_session::start(&h.radeon, &h.directory, panel_driver) {
            tracing::error!(
                error = %error,
                driver = panel_driver.name(),
                "the driver settings worker could not start; settings from an interrupted session stay in the journal"
            );
        }
    }
    // Where RTSS is missing, the NVIDIA driver holds games to the stream's rate instead.
    #[cfg(windows)]
    radeon_session::follow_frame_limit(&h);
    // The restore thread for keys in games' settings files starts, and puts back those a crashed
    // run left changed, as the Windows user once someone is signed in. A stream that writes one
    // of them first puts the PC's own value back itself.
    game_files::start(&h);
    // Game settings files a crashed run left swapped for a device are saved as that device's
    // copies and the PC's own put back, as the Windows user once someone is signed in.
    game_settings::start(&h);
    // Guests from paired devices: their places end with the game or their time.
    multiclient::start(&h);
    // What a Nucleus Co-op session left for the user at the console when an
    // earlier host stopped mid-session is put back before a stream can start
    // a new one.
    if !cfg!(target_os = "macos") {
        service_tasks::restore_nucleus_at_start(
            supervised,
            &h.directory,
            butterpollo_win_io::service::restore_nucleus_layers,
        );
    }
    let installed = butterpollo_win_io::service::is_installed_host(&h.directory);
    // The service's settings, keys, backups, state and crash dumps: SYSTEM and Administrators only,
    // also after a profile was copied in or restored from a backup.
    if butterpollo_win_io::process::is_system() {
        let files =
            butterpollo_session::state::ProfileFiles::new(&h.config.read().unwrap(), &h.directory);
        let networks_error = secure_private_profile(
            &h.directory,
            &files.private(),
            installed,
            butterpollo_win_io::process::restrict_to_administrators,
            butterpollo_win_io::process::create_folder_administrators_only,
        );
        if let Some(reason) = networks_error {
            *h.private_networks_error.lock().unwrap() = Some(reason);
        }
    }
    // A SteamGridDB key typed into sunshine.conf moves to the credentials folder.
    steamgriddb::migrate_key(&h);
    let ports = h.config.read().unwrap().ports()?;
    if !cfg!(target_os = "macos")
        && let Err(error) = butterpollo_win_graphics::vulkan::reconcile(
            h.config.read().unwrap().boolean("vulkan_hdr_layer", true),
        )
    {
        tracing::warn!(%error, "Vulkan HDR registration could not be reconciled");
    }
    let bind = network::bind_address(&h.config.read().unwrap(), args.bind)?;
    if installed
        && let Err(error) = butterpollo_session::port_file::write(&h.directory, &ports, Some(bind))
    {
        tracing::warn!(error = %format!("{error:#}"), "the port could not be saved for Start Rubylight");
    }
    let discovery = match network::Discovery::start(&h.config.read().unwrap(), bind) {
        Ok(discovery) => discovery,
        Err(error) => {
            tracing::warn!(%error, "Moonlight discovery unavailable");
            None
        }
    };
    // Off unless `enable_dsu_server` is set; a taken port is a console warning.
    let (dsu_port, dsu_lan) = {
        let config = h.config.read().unwrap();
        (config.dsu_server_port(), config.dsu_server_lan())
    };
    dsu::start(dsu_port, dsu_lan, &h.warnings);
    let port_forward = network::port_forward(h.clone(), bind);
    let internet_play = internet_play::start(h.clone(), bind);
    let invite_sweep = invites::start(h.clone());
    #[cfg(target_os = "macos")]
    let tray_enabled = butterpollo_win_io::tray::bundled();
    #[cfg(not(target_os = "macos"))]
    let tray_enabled = h.config.read().unwrap().boolean("system_tray", true);
    let (tray, actions) = if args.no_tray || !tray_enabled {
        (None, None)
    } else {
        let icon = h.assets.parent().unwrap_or(&h.assets).join("apollo.ico");
        let icon = if icon.is_file() {
            icon
        } else {
            h.assets.join("images/apollo.ico")
        };
        match butterpollo_win_io::tray::Tray::new_options(
            icon,
            ports.web,
            h.config
                .read()
                .unwrap()
                .boolean("hide_tray_controls", false),
        ) {
            Ok((tray, events)) => (Some(tray), Some(events)),
            Err(e) => {
                tracing::warn!(error=%e,"tray unavailable");
                (None, None)
            }
        }
    };
    #[cfg(target_os = "linux")]
    let _seat = if butterpollo_win_io::process::boot::private_only() {
        tracing::info!("waiting for the desktop, only private Gamescope games are available");
        wait_for_desktop(&h)?;
        None
    } else {
        let watch = butterpollo_win_io::process::SeatWatch::start(stop_inactive_login(&h));
        if butterpollo_win_io::process::boot::needs_seat() {
            Some(watch.context("The boot service requires an active local desktop")?)
        } else {
            watch.inspect_err(|error| {
                tracing::warn!(%error, "no active seat monitor. Input is restricted to the compositor");
            }).ok()
        }
    };
    #[cfg(target_os = "macos")]
    let _seat = butterpollo_win_io::process::SeatWatch::start(stop_inactive_login(&h))
        .inspect_err(
            |error| tracing::warn!(%error, "switching to another user does not end streams"),
        )
        .ok();
    let media = stream::Media::new(h.clone(), bind)?;
    #[cfg(windows)]
    log_encoder_gpu_check();
    #[cfg(target_os = "linux")]
    if h.config.read().unwrap().get("encoder", "auto") != "software"
        && butterpollo_win_graphics::capture::gpus().is_ok_and(|gpus| gpus.is_empty())
    {
        tracing::warn!(
            "no graphics adapter detected. Check the driver and /dev/dri access, or select the software encoder in settings"
        );
    }
    h.probe_codecs();
    let webrtc_service: Arc<dyn WebRtcWebService> =
        Arc::new(WebRtcRuntime::install(&h, Some(media.clone())));
    #[cfg(target_os = "linux")]
    let seat_contract = args.seat_contract;
    #[cfg(not(target_os = "linux"))]
    let seat_contract = false;
    let mut tasks = tokio::task::JoinSet::new();
    let gamestream = GamestreamState::new(h.clone());
    // Disabled inside managed seats (F1 / D6), like guest, WebRTC, workstation and MCP listeners.
    let native = if seat_contract {
        None
    } else {
        butterpollo_native::start_play(&h, bind, ports.http, Some(media.clone()), || {
            let routes = native_api::router().merge(nvhttp::native_page_routes(gamestream.clone()));
            paired_https::router(h.clone(), routes)
        })
    };
    for (port, https, web) in [
        (ports.http, false, false),
        (ports.https, true, false),
        (ports.web, true, true),
    ] {
        // F1 / D6: Managed seats NEVER expose the web console.
        if web && seat_contract {
            continue;
        }
        let router = if web {
            web::router_with(h.clone(), Some(webrtc_service.clone()))
        } else if https {
            paired_https::router(
                h.clone(),
                native_api::router().merge(nvhttp::https_routes(gamestream.clone())),
            )
        } else {
            nvhttp::http_router(gamestream.clone())
        };
        #[cfg(target_os = "linux")]
        let router = if seat_contract {
            if https {
                paired_https::harden_seat_https_router(router)
            } else {
                paired_https::harden_seat_http_router(router)
            }
        } else {
            router
        };
        let acceptor = if web {
            Some(tls::console_acceptor(&h.console)?)
        } else if https {
            Some(tls::acceptor(&h.identity, true)?)
        } else {
            None
        };
        let address = (bind, port).into();
        tasks.spawn(tls::serve(address, router, acceptor));
    }
    tasks.spawn(rtsp_server::serve(
        (bind, ports.rtsp).into(),
        h.clone(),
        media.clone(),
    ));
    // The guest page's own port, which serves the play page too: disabled inside managed seats (F1).
    let guest_listener = if seat_contract {
        None
    } else {
        let address: std::net::SocketAddr = (bind, ports.guest).into();
        let h = h.clone();
        let acceptor = tls::console_acceptor(&h.console)?;
        let router = web::guest_router_with(h.clone(), Some(webrtc_service.clone()));
        Some(tokio::spawn(async move {
            if let Err(error) = tls::serve_guest(address, router, acceptor, &h.guest_net).await {
                let error = format!("{error:#}");
                tracing::error!(%error, %address, "the guest page's listener failed");
                h.warnings.set(
                    host_warnings::GUEST_PORT,
                    format!(
                        "Guests can't open their links: TCP port {} could not be opened ({error}).",
                        address.port()
                    ),
                );
            }
        }))
    };
    // None when the setting is off, the port is taken, or inside a managed seat (F1).
    let webrtc = if seat_contract {
        None
    } else {
        butterpollo_webrtc::server::start(h.clone(), bind, Some(media.clone()))
    };
    if !seat_contract {
        butterpollo_stream::workstation::services::start(
            &h,
            bind,
            Arc::new(butterpollo_webrtc::workstation::Peers::new(bind)),
        );
    }
    // Start the local MCP bridge when opted in via CLI flags or host config (disabled in seats).
    let mcp_watcher = if seat_contract {
        None
    } else {
        let start = mcp_bridge::BridgeStart {
            force: args.enable_mcp_bridge,
            control: args.mcp_allow_control,
            dev: args.mcp_allow_dev,
            endpoint: args.mcp_socket.clone(),
        };
        // Before the first look at the settings, so none changed meanwhile is missed.
        let mut changes = h.config_version.changes();
        if let Err(err) = mcp_bridge::sync_bridge(&h, &start) {
            tracing::error!(%err, "host MCP bridge failed to start");
        }
        let host_watch = h.clone();
        Some(tokio::spawn(async move {
            while changes.changed().await.is_ok() && !host_watch.stop.load(Ordering::Acquire) {
                let (host, start) = (host_watch.clone(), start.clone());
                let synced =
                    tokio::task::spawn_blocking(move || mcp_bridge::sync_bridge(&host, &start));
                if let Ok(Err(err)) = synced.await {
                    tracing::error!(%err, "host MCP bridge failed to start after config update");
                }
            }
        }))
    };
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        web_port = ports.web,
        "Butterpollo Rust host started"
    );
    #[cfg(target_os = "macos")]
    if tray.is_some() {
        butterpollo_win_io::tray::setup(ports.web, &h.config.read().unwrap());
    }
    h.power.log_availability();
    // A block rule, left when Windows' "allow access" prompt was dismissed,
    // overrides the installer's allow rule: say so rather than leave users to
    // open ports by hand. Only a host listening on the network is affected.
    // The console shows it as a host warning; setting it logs it.
    if !cfg!(target_os = "macos") && bind.is_unspecified() {
        let h = h.clone();
        std::thread::spawn(move || {
            let Ok(program) = std::env::current_exe() else {
                return;
            };
            #[cfg(windows)]
            let administrator = butterpollo_win_io::process::elevated().unwrap_or(false);
            host_warnings::watch_firewall(
                &h.warnings,
                || {
                    #[cfg(not(target_os = "macos"))]
                    let found = butterpollo_win_io::firewall::problems_with_play(
                        &program,
                        ports.http,
                        h.native_play_port() == Some(ports.https),
                    )?;
                    #[cfg(target_os = "macos")]
                    let found = butterpollo_win_io::firewall::problems(&program, ports.http)?;
                    #[cfg(windows)]
                    let warnings = host_warnings::firewall(
                        found.blocked.as_slice(),
                        administrator && found.allowable,
                        found.narrower.as_slice(),
                    );
                    #[cfg(not(windows))]
                    let warnings = host_warnings::firewall(&found, false, &[]);
                    Ok(warnings)
                },
                || {
                    std::thread::sleep(Duration::from_secs(60));
                    !h.stop.load(Ordering::Acquire)
                },
            );
        });
    }
    // Who may use the drivers. Nothing here is for a person to act on: a stream that misses a
    // device says so itself.
    #[cfg(windows)]
    {
        let h = h.clone();
        std::thread::spawn(move || {
            // A Windows session that closed while no host ran can have left Xbox controllers
            // silent, also one that is plugged in at the PC and never becomes a stream's.
            butterpollo_win_io::input::ensure_live_dwm();
            if butterpollo_win_io::input::administrator_needed() {
                tracing::info!(
                    "started without administrator rights: no virtual controllers, virtual mouse and keyboard or USB devices"
                );
            }
            // Setup limits the gamepad driver's device; a Windows upgrade can install it again.
            if installed {
                butterpollo_win_io::input::limit_gamepad();
            }
            butterpollo_stream::gamepad_driver::look(&h);
            butterpollo_stream::usb_doctor::check_driver(&h);
        });
    }
    // A host that crashed can have left controllers attached. Removing one can take
    // seconds, so the start does not wait for it.
    #[cfg(target_os = "macos")]
    {
        let h = h.clone();
        std::thread::spawn(move || butterpollo_stream::gamepad_driver::look(&h));
    }
    // Only this host gets a successor when Windows moves the console to another session.
    if supervised {
        butterpollo_win_io::process::serve_console();
    }
    // Windows ends the host with the session when it shuts down, before the service hears of
    // it: the session's end runs the shutdown below as the service's stop does. Whether Windows
    // also sends the end-session messages at sign-out to this host, which runs with SYSTEM's
    // token, is unverified; without them a sign-out ends the host as before.
    let session_end = std::sync::Arc::new(session_end::SessionEnd::default());
    let session_end_watch = if cfg!(target_os = "macos") {
        None
    } else {
        let session_end = session_end.clone();
        butterpollo_win_io::session_end::SessionEndWatch::start(move |ending| {
            tracing::info!(
                logoff = ending.logoff,
                critical = ending.critical,
                close_app = ending.close_app,
                "the login session is ending, shutting down the host and notifying clients"
            );
            if ending.logoff && supervised {
                // A sign-out, not the PC shutting down: the service starts the next session's
                // host, so clients that can come back to it hear so.
                butterpollo_session::session::note_session_switch();
            }
            if !session_end.ended(session_end::WAIT) {
                tracing::warn!(
                    "the host had not finished with its clients, displays and virtual input devices when the session's end went on"
                );
            }
        }).inspect_err(|error| {
            tracing::warn!(%error, "session end notifications are unavailable. Clients will disconnect on timeout")
        })
        .ok()
    };
    #[cfg(target_os = "macos")]
    let terminate = terminate.recv();
    #[cfg(not(target_os = "macos"))]
    let terminate = std::future::pending::<Option<()>>();
    let mut session_ended = false;
    let stop_source: Option<&'static str>;
    let outcome: Result<()> = tokio::select! {
        _=terminate=>{
            tracing::info!("SIGTERM received; host shutting down");
            stop_source = Some("sigterm");
            Ok(())
        },
        signal=tokio::signal::ctrl_c()=>{
            match signal {
                Ok(()) => {
                    tracing::info!("Ctrl+C received; host shutting down");
                    stop_source = Some("ctrl_c");
                    Ok(())
                }
                Err(error) => {
                    tracing::error!(error = %format!("{error:#}"), "Ctrl+C listener failed; host shutting down");
                    stop_source = Some("ctrl_c_error");
                    Err(error.into())
                }
            }
        },
        _=session_end.requested()=>{
            session_ended = true;
            stop_source = Some("windows_session_end");
            Ok(())
        },
        task=tasks.join_next()=>{
            stop_source = Some("listener_failed");
            let error = match task {
                Some(Ok(Err(error))) => error.context("host listener failed"),
                Some(Err(error)) => error.into(),
                _ => anyhow::anyhow!("host listener stopped unexpectedly"),
            };
            tracing::error!(error = %format!("{error:#}"), "host listener stopped; shutting down");
            Err(error)
        },
        _=runtime::maintain(h.clone(), stop_signal, actions, ports.web, bind)=>{
            stop_source = h.stop_reason().or(Some("maintenance_stopped"));
            Ok(())
        }
    };
    // The service ends the host 20 s after it asked it to stop (`shutdown_host`). Every wait
    // below takes at most what is left of SHUTDOWN_WAITS, so the host finishes on its own.
    let shutdown_deadline = Instant::now() + SHUTDOWN_WAITS;
    let left = |cap: Duration| cap.min(shutdown_deadline.saturating_duration_since(Instant::now()));
    // A launch still running its preparation commands stops too, at once: the undo commands of
    // those that finished run while the host shuts down, and it starts no game.
    h.stop_launch_for_shutdown();
    h.hooks.shutdown(left(Duration::from_secs(2)));
    // A game moved to another device whose new stream came since the last tick stays with that
    // device: the move is settled while the stream still counts as arrived (telling
    // the clients below stops their sessions). A launch that holds
    // the lock settles its own.
    if let Ok(_transition) = h.launch_transition.try_lock() {
        h.settle_move();
    }
    // Clients hear the host stop before its sockets close: the control worker sends the USB
    // detaches and the 0x0109 termination through the path a normal stop uses, within what is
    // left of a second. What it could not tell then ends with the process, as before.
    // The service stops the host when Windows moves the console to another session (signing
    // in from "I forgot my PIN", switching user): clients that asked hear the host restarts
    // for it, so they come back to the next one and start their game again.
    if butterpollo_win_io::process::console_moved_on() {
        butterpollo_session::session::note_session_switch();
    }
    if butterpollo_session::session::session_switching() {
        tracing::info!(
            "the host restarts for a Windows session switch; a device in use may come back to the next one"
        );
    }
    // Send the native close alongside the control worker's notice. The listener
    // drains with the others after the displays are back and Windows may go on.
    let native_drain = native.map(butterpollo_native::Listener::shutdown);
    match media.clients_told_of_shutdown(left(session_end.time_for(session_end::Step::Clients))) {
        Some((clients, elapsed_ms)) => {
            tracing::info!(clients, elapsed_ms, "shutdown: clients told")
        }
        None => tracing::warn!(
            "shutdown: the control worker had not told the clients when its wait ran out"
        ),
    }
    // Forwarded USB devices end with the host too, including any a session without a control
    // peer still held; the clients told above detach theirs already.
    h.usb.disable();
    h.stop.store(true, Ordering::Release);
    h.rehearsal_note.host_stops();
    h.encoder_starts.host_stops();
    // A background game closes with its own Windows session, which can take longer than the
    // host has. It gets all the time there is, and nothing below waits behind it.
    let games = h.background_games.get().and_then(|games| {
        step("background game stop at shutdown", move || {
            games.stop(butterpollo_session::workstation::game::refusal::End::HostStopping);
            // Windows may confirm the end later, and a helper that hangs is ended first.
            while games.busy() {
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    });
    game_settings::wake_shutdown();
    h.invites.wake_shutdown();
    // UPnP mappings and IPv6 pinholes come down while the rest shuts down.
    if let Some(port_forward) = &port_forward {
        port_forward.stop();
    }
    // Nothing waits on a monitor's wake on the way out; the next start puts back what is left.
    if let Some(mcp_watcher) = mcp_watcher {
        mcp_watcher.abort();
    }
    if let Some(bridge) = mcp_bridge::remove_bridge(&h) {
        let _ = within(
            left(session_end.time_for(session_end::Step::McpBridge)),
            "mcp bridge shutdown",
            move || {
                bridge.shutdown();
            },
        )
        .await;
    }
    let setup_desktop = h.work_runtime.get().and_then(|work| {
        let pending = work.clone();
        let done = step("Work setup desktop at shutdown", move || {
            pending.end_unused_check();
            pending.interrupt();
        });
        if done.is_none() {
            work.interrupt();
        }
        done
    });
    butterpollo_win_display::display_arrangement::close_wake_watch();
    let canceled = h.sessions.lock().unwrap().request_stop(None);
    drop(canceled);
    // The Radeon settings and game file keys the sessions changed go back from now on, on
    // their own threads, while the streams and the game close: neither needs the game gone
    // (End session puts them back under a running game too).
    h.radeon.release_all();
    let files = h.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("game file restore at shutdown".into())
        .spawn(move || files.game_files.release_all(&files.directory))
    {
        tracing::error!(%error, "the game file restore could not start early; it runs below");
    }
    // Wait for session threads to drop capture, encoder and display leases, then release
    // retained stream and remote-monitor displays before letting WM_ENDSESSION proceed,
    // so shutting down Windows mid-stream restores physical monitors and unplugs virtual
    // displays before Explorer and DWM tear down.
    let deadline = Instant::now() + left(session_end.time_for(session_end::Step::Streams));
    while !h.sessions.lock().unwrap().idle() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let releasing = h.clone();
    // Audio can outlive every display, e.g. a paused game on the physical desktop.
    let retained_audio = cfg!(windows) && h.app_audio.lock().unwrap().is_some();
    if !displays_then_devices(
        |step| left(session_end.time_for(step)),
        // On macOS one that a finished stream used may still be on its way out.
        (cfg!(target_os = "macos")
            || retained_audio
            || h.has_displays_to_release()
            || displays_settling())
        .then_some(move || releasing.release_displays_for_shutdown()),
        butterpollo_win_io::input::remove_virtual_devices_at_host_end,
    )
    .await
    {
        tracing::warn!(
            "the displays had not finished restoring when the host's shutdown wait ran out"
        );
    }
    // Every step has been taken, or its time ran out: the session's end, if it waits, may go on.
    session_end.ready();
    drop(webrtc);
    if let Some(guest_listener) = guest_listener {
        guest_listener.abort();
    }
    tasks.abort_all();
    if let Some(drain) = native_drain {
        tasks.spawn(async move {
            drain.await;
            Ok(())
        });
    }
    // Bounded drain: a listener task that ignores its abort must not hold
    // the shutdown past the service's 20 s kill window. What is left is
    // aborted again when the set drops.
    let drain_deadline = Instant::now() + left(Duration::from_secs(2));
    loop {
        let remaining_time = drain_deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining_time, tasks.join_next()).await {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => {
                tracing::warn!(
                    remaining = tasks.len(),
                    "host listener tasks had not ended within the shutdown wait"
                );
                break;
            }
        }
    }
    // Tunnelled devices are told the host stops; their streams ended above.
    invite_sweep.abort();
    if let Some(internet_play) = internet_play {
        internet_play.stop();
    }
    // Closing the game waits for it and runs its undo commands: for what is left of the
    // shutdown's time, after which the host goes on and the rest ends with it.
    let stopping = h.clone();
    let stop_deadline = shutdown_deadline - SHUTDOWN_MARGIN;
    if !within(
        left(Duration::from_secs(8)),
        "application stop at shutdown",
        move || stopping.stop_app_for_shutdown(stop_deadline),
    )
    .await
    {
        tracing::warn!("the application had not closed when the host's shutdown time ran out");
    }
    let resetting = h.clone();
    within(
        left(Duration::from_secs(5)),
        "session reset at shutdown",
        move || resetting.session_shutdown(),
    )
    .await;
    // Wait for any USB/IP detach relays woken by `h.usb.disable()` (or started right
    // before HTTP listeners aborted) to unplug from `usbip-win2` before the Tokio
    // runtime drops.
    h.usb.disable();
    if !h.usb.wait_drained(left(Duration::from_secs(6))).await {
        tracing::warn!(
            "USB forwarding devices had not finished detaching when the host's shutdown wait ran out"
        );
    }
    // Whatever a session changed goes back before the host exits; the restore thread has had the
    // work since the start of the shutdown. The wait is blocking, so it leaves the async executor.
    // It is shorter than the worker's 150 s limit on one driver call: a restore still stuck
    // then stays journaled, is logged, and the next host start puts it back.
    let radeon = h.clone();
    let wait = left(Duration::from_secs(30));
    if let Err(error) = tokio::task::spawn_blocking(move || radeon.radeon.shutdown(wait)).await {
        tracing::error!(%error, "waiting for the Radeon restore at shutdown failed; the next host start restores what is left");
    }
    // Every game file key goes back too, on its own thread; one it cannot reach in time stays
    // journaled for the next start.
    let files = h.clone();
    let wait = left(Duration::from_secs(10));
    if let Err(error) =
        tokio::task::spawn_blocking(move || files.game_files.shutdown(&files.directory, wait)).await
    {
        tracing::error!(%error, "waiting for the game file restore at shutdown failed; the next host start restores what is left");
    }
    remote_display::disconnect(&h, None);
    drop(discovery);
    if let Some(port_forward) = port_forward {
        port_forward.finish(left(Duration::from_secs(10))).await;
    }
    if let Some(tray) = tray {
        // The tray's own drop joins its worker without a bound; run it on
        // a thread and wait only within the shutdown budget, as the other
        // shutdown steps do. A tray worker still running then ends with
        // the host process.
        if !within(
            left(Duration::from_secs(2)),
            "tray at shutdown",
            move || drop(tray),
        )
        .await
        {
            tracing::warn!("the tray had not ended when the host's shutdown wait ran out");
        }
    }
    // Give Windows the remaining shutdown budget to confirm both sign-outs.
    if let Some(setup_desktop) = setup_desktop
        && !finished(setup_desktop, left(SHUTDOWN_WAITS)).await
    {
        tracing::warn!("the Work setup desktop did not close within the shutdown wait");
    }
    if let Some(games) = games
        && !finished(games, left(SHUTDOWN_WAITS)).await
    {
        tracing::warn!(
            "a background game's Windows session had not closed when the host's shutdown time ran out; the next start says what is left"
        );
    }
    drop(session_end_watch);
    let reason = stop_source.or_else(|| h.stop_reason()).unwrap_or("unknown");
    if let Some(code) = session_end::exit_code(supervised, session_ended) {
        tracing::info!(reason, exit_code = code, "host exiting");
        return Ok(code as i32);
    }
    if h.restart.load(Ordering::Acquire) {
        #[cfg(target_os = "macos")]
        if butterpollo_win_io::tray::bundled() {
            return Ok(75);
        }
        let exit_code = if supervised {
            butterpollo_win_io::service::RESTART_EXIT_CODE
        } else {
            0
        };
        tracing::info!(reason, exit_code, supervised, "host exiting for restart");
        if supervised {
            return Ok(exit_code as i32);
        } else {
            use butterpollo_win_io::os::process::CommandExt;
            std::process::Command::new(std::env::current_exe()?)
                .args(std::env::args_os().skip(1))
                .creation_flags(0x08000000)
                .spawn()?;
            outcome?;
            return Ok(0);
        }
    }
    outcome?;
    tracing::info!(reason, exit_code = 0u32, "host exiting");
    Ok(0)
}
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Locks the profile's private folders to administrators and ensures the installed service's
/// networks folder exists before any provider can open it. Returns why networks must stay closed.
fn secure_private_profile(
    directory: &Path,
    named: &[PathBuf],
    installed: bool,
    restrict: impl Fn(&Path) -> anyhow::Result<()>,
    create: impl Fn(&Path) -> std::io::Result<()>,
) -> Option<String> {
    let networks = directory.join("networks");
    let mut networks_error = None;
    if installed {
        match create(&networks) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                tracing::warn!(%error, path = %networks.display(), "the private networks folder could not be created");
                networks_error = Some(format!(
                    "The private networks folder could not be created: {error}"
                ));
            }
        }
    }
    let private = butterpollo_session::private_files::Private::of(directory, named.to_vec());
    let mut paths = private.folders;
    if installed {
        // `Host::load` told the saves about them.
        paths.extend(private.files);
        paths.extend(private.previous);
    } else {
        // A test host's dumps belong to whoever runs it, and its networks folder stays usable.
        paths.retain(|path| !path.ends_with("crashes") && path != &networks);
    }
    paths.sort();
    paths.dedup();
    for path in paths {
        let is_networks = installed && path == networks;
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if is_networks && networks_error.is_none() {
                    tracing::warn!(%error, path = %path.display(), "the private networks folder could not be inspected");
                    networks_error = Some(format!(
                        "The private networks folder could not be inspected: {error}"
                    ));
                }
                continue;
            }
            Err(error) if is_networks => {
                tracing::warn!(%error, path = %path.display(), "the private networks folder could not be inspected");
                if networks_error.is_none() {
                    networks_error = Some(format!(
                        "The private networks folder could not be inspected: {error}"
                    ));
                }
                continue;
            }
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "the private path could not be inspected");
            }
            Ok(meta) if is_networks => {
                if meta.file_type().is_symlink() || is_reparse_point(&meta) || !meta.is_dir() {
                    let reason = format!(
                        "The private networks folder {} is not a plain folder",
                        path.display()
                    );
                    tracing::warn!(path = %path.display(), "the private networks folder is not a plain folder");
                    if networks_error.is_none() {
                        networks_error = Some(reason);
                    }
                    continue;
                }
            }
            Ok(_) => {}
        }
        if is_networks && networks_error.is_some() {
            continue;
        }
        if let Err(error) = restrict(&path) {
            tracing::warn!(%error, path = %path.display(), "the permissions could not be repaired");
            if is_networks && networks_error.is_none() {
                networks_error = Some(format!(
                    "The private networks folder could not be locked: {error:#}"
                ));
            }
        }
    }
    networks_error
}

/// What the host's own waits at a service stop take together, at most: under the 20 s after
/// which the service ends it, with room for the steps that do not wait.
const SHUTDOWN_WAITS: Duration = Duration::from_secs(17);
/// Kept free at the end of the shutdown deadline for the audio route to go
/// back and the rest of the stop to finish.
const SHUTDOWN_MARGIN: Duration = Duration::from_secs(1);
/// Runs `work` on a thread of its own and waits for it, at most `wait`. A thread still running
/// then ends with the host, and does not hold up the runtime's shutdown as a blocking task
/// would. True when it finished.
async fn within(wait: Duration, name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    match step(name, work) {
        Some(step) => finished(step, wait).await,
        None => false,
    }
}
/// The start of [`within`], for a step that runs beside the ones after it.
fn step(name: &str, work: impl FnOnce() + Send + 'static) -> Option<std::sync::mpsc::Receiver<()>> {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            work();
            let _ = done.send(());
        })
        .map_err(|error| tracing::error!(%error, name, "a shutdown step could not start"))
        .ok()
        .map(|_| finished)
}
async fn finished(step: std::sync::mpsc::Receiver<()>, wait: Duration) -> bool {
    matches!(ended(step, wait).await, Ok(true))
}
/// Whether the step came to its end or failed, or the step itself while it still runs.
async fn ended(
    step: std::sync::mpsc::Receiver<()>,
    wait: Duration,
) -> Result<bool, std::sync::mpsc::Receiver<()>> {
    use std::sync::mpsc::RecvTimeoutError;
    tokio::task::spawn_blocking(move || match step.recv_timeout(wait) {
        Ok(()) => Ok(true),
        Err(RecvTimeoutError::Disconnected) => Ok(false),
        Err(RecvTimeoutError::Timeout) => Err(step),
    })
    .await
    .unwrap_or(Ok(false))
}
/// The last steps before Windows may end the host: gives the displays back, then removes the
/// virtual input devices, one after the other, as with the process they would all go at once
/// (#362). Displays that need longer than their time get what the devices leave of theirs. True
/// when the displays are back.
async fn displays_then_devices(
    time_for: impl Fn(session_end::Step) -> Duration,
    displays: Option<impl FnOnce() + Send + 'static>,
    devices: impl FnOnce(Duration) + Send + 'static,
) -> bool {
    use session_end::Step;
    let mut restored = match displays.map(|work| step("display restore at shutdown", work)) {
        Some(Some(step)) => ended(step, time_for(Step::Displays)).await,
        Some(None) => Ok(false),
        None => Ok(true),
    };
    let wait = time_for(Step::InputDevices);
    within(wait, "virtual input devices at shutdown", move || {
        devices(wait)
    })
    .await;
    if let Err(late) = restored {
        restored = ended(late, time_for(Step::LateDisplays)).await;
    }
    matches!(restored, Ok(true))
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn a_shutdown_step_is_waited_for_only_while_the_shutdown_has_time_left() {
        // The service ends the host 20 s after it asked it to stop.
        assert!(SHUTDOWN_WAITS < Duration::from_secs(20));
        let started = Instant::now();
        // A game that ignores the close request: the host goes on without it.
        let slow = within(Duration::from_millis(200), "slow step", || {
            std::thread::sleep(Duration::from_secs(3))
        })
        .await;
        assert!(!slow);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(within(Duration::from_secs(5), "quick step", || {}).await);
    }

    #[tokio::test]
    async fn a_background_game_that_closes_slowly_holds_up_no_other_step() {
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let games = step("background game", move || {
            let _ = hold.recv();
        })
        .unwrap();
        let (told, app) = std::sync::mpsc::channel();
        let closed = within(Duration::from_secs(5), "application", move || {
            told.send(()).unwrap();
        });
        assert!(closed.await && app.try_recv().is_ok());
        release.send(()).unwrap();
        assert!(finished(games, Duration::from_secs(5)).await);

        let server = include_str!("server.rs").replace("\r\n", "\n");
        let at = |text: &str| server.find(text).unwrap_or_else(|| panic!("{text}"));
        let begun = at("step(\"background game stop at shutdown\"");
        assert!(at("h.stop.store(true, Ordering::Release);") < begun);
        assert!(begun < at("\"application stop at shutdown\""));
        assert!(at("while games.busy()") < at("\"application stop at shutdown\""));
        // The host waits for it only after everything it has to put back.
        assert!(at("files.game_files.shutdown(") < at("!finished(games, left("));
    }

    /// A crash has its line only once: written before the log file is open, it could be lost.
    #[test]
    fn earlier_crashes_are_logged_once_the_log_file_is_open() {
        let server = include_str!("server.rs").replace("\r\n", "\n");
        let (start, _) = server.split_once("\n#[cfg(test)]\n").unwrap();
        let at = |text: &str| start.find(text).unwrap_or_else(|| panic!("{text}"));
        assert!(at("startup_writer.attach(") < at("crash::log_earlier(&h.directory, {"));
    }

    #[test]
    fn the_restart_limit_marker_is_read_then_deleted_so_it_surfaces_once() {
        let dir = std::env::temp_dir().join(format!(
            "butterpollo-restart-limit-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            read_restart_limit_marker(&dir).is_none(),
            "no marker, nothing to surface"
        );
        let marker = dir.join(SERVICE_RESTART_LIMIT_MARKER);
        std::fs::write(&marker, "{\"failures\":5,\"cause\":\"host exit\"}\n").unwrap();
        let (path, body) = read_restart_limit_marker(&dir).expect("the marker is there");
        assert_eq!(path, marker);
        assert!(body.contains("\"failures\":5"), "{body}");
        assert!(marker.exists(), "still on disk until surfaced and deleted");
        delete_restart_limit_marker(&marker);
        assert!(!marker.exists());
        assert!(read_restart_limit_marker(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn panic_line_is_written_and_flushed_to_rotating_log() {
        let dir = std::env::temp_dir().join(format!(
            "butterpollo-panic-log-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("butterpollo.log");
        let file = butterpollo_session::logfile::RotatingFile::open_default(&path).unwrap();
        let shared = SharedLogFile::new(file);
        let stamp = utc_timestamp(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1));
        assert_eq!(stamp, "1970-01-01T00:00:01.000000Z");
        let line = format_panic_line(&stamp, "session", Some("src/foo.rs:42:5"), "boom");
        assert!(write_panic_line(&shared, &line));
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains("ERROR butterpollo: host panicked"),
            "{on_disk}"
        );
        assert!(on_disk.contains("thread=\"session\""), "{on_disk}");
        assert!(
            on_disk.contains("location=\"src/foo.rs:42:5\""),
            "{on_disk}"
        );
        assert!(on_disk.contains("message=\"boom\""), "{on_disk}");
        // The log's own append handle has to be allowed to push its lines to the disk.
        assert!(write_on_disk(&shared, "removing the virtual mouse"));
        let on_disk = std::fs::read_to_string(&path).unwrap();
        let last = on_disk.lines().last().unwrap();
        assert!(
            last.ends_with("Z  INFO butterpollo: removing the virtual mouse"),
            "{on_disk}"
        );
        drop(shared);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_end_waits_for_sessions_and_display_release_before_unblocking_windows() {
        let server = include_str!("server.rs").replace("\r\n", "\n");
        let shutdown = &server
            [server.find("close_wake_watch();").unwrap()..server.find("drop(webrtc);").unwrap()];
        let sessions_idle = shutdown
            .find("while !h.sessions.lock().unwrap().idle()")
            .expect("shutdown must wait for active sessions to become idle");
        let display_release = shutdown
            .find("releasing.release_displays_for_shutdown()")
            .expect("shutdown must release retained and remote displays");
        let unblock_windows = shutdown
            .find("session_end.ready()")
            .expect("shutdown must release the WM_ENDSESSION wait");
        assert!(
            sessions_idle < display_release && display_release < unblock_windows,
            "WM_ENDSESSION must wait until sessions stop and displays release"
        );
        // A stream that ended just before leaves no display to release, but its monitors' scales
        // still go back on a thread of their own.
        assert!(shutdown[..display_release].contains("|| displays_settling())"));
        assert!(shutdown[..display_release].contains("|| retained_audio"));
        let lifecycle = include_str!("../stream/src/state/lifecycle.rs");
        let release = &lifecycle[lifecycle
            .find("pub fn release_displays_for_shutdown")
            .unwrap()..];
        let release = &release[..release.find("\n    }").unwrap()];
        assert!(release.contains("join_pending_restore()"));
    }

    #[test]
    fn every_wait_before_windows_may_go_on_is_a_step_of_the_session_end() {
        let server = include_str!("server.rs").replace([' ', '\r', '\n'], "");
        let begin = server.find("matchmedia.clients_told_of_shutdown(").unwrap();
        let shutdown = &server[begin..server.find("session_end.ready();").unwrap()];
        let steps: Vec<_> = shutdown
            .split("left(")
            .skip(1)
            .map(|wait| wait.split([')', ';']).next().unwrap())
            .collect();
        let [first @ .., _, _, _] = session_end::Step::ORDER;
        let mut known = first
            .map(|step| format!("session_end.time_for(session_end::Step::{step:?}"))
            .to_vec();
        // The last three, in `displays_then_devices`.
        known.push("session_end.time_for(step".into());
        assert_eq!(steps, known);
        assert!(!shutdown.contains("Duration::from_secs("));
    }

    /// Displays that are late, and devices that need `devices`, after which there is `left`.
    /// Returns whether the displays came back, and the steps that were asked for their time.
    async fn late_displays(devices: Duration, left: Duration) -> (bool, Vec<session_end::Step>) {
        use session_end::Step;
        let (restored, waits) = std::sync::mpsc::channel::<()>();
        let asked = std::cell::RefCell::new(Vec::new());
        let back = displays_then_devices(
            |step| {
                asked.borrow_mut().push(step);
                if step != Step::LateDisplays {
                    return Duration::from_millis(50);
                }
                // They come back once the devices are done, if there is time left for it.
                if !left.is_zero() {
                    restored.send(()).unwrap();
                }
                left
            },
            Some(move || {
                let _ = waits.recv();
            }),
            move |_| std::thread::sleep(devices),
        )
        .await;
        (back, asked.into_inner())
    }

    #[tokio::test]
    async fn late_displays_are_waited_for_again_when_no_device_was_connected() {
        let started = Instant::now();
        let (back, asked) = late_displays(Duration::ZERO, Duration::from_secs(20)).await;
        assert!(back, "the displays came back within what the devices left");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(asked, session_end::Step::ORDER[3..]);
    }

    #[tokio::test]
    async fn late_displays_get_no_more_time_when_the_devices_used_all_of_theirs() {
        let started = Instant::now();
        let (back, asked) = late_displays(Duration::from_secs(20), Duration::ZERO).await;
        assert!(!back, "the displays are not back");
        assert_eq!(asked, session_end::Step::ORDER[3..]);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "Windows goes on"
        );
    }

    #[tokio::test]
    async fn displays_in_time_are_not_waited_for_twice() {
        let asked = std::cell::RefCell::new(Vec::new());
        let time_for = |step| {
            asked.borrow_mut().push(step);
            Duration::from_secs(20)
        };
        assert!(displays_then_devices(time_for, Some(|| ()), |_| ()).await);
        assert!(displays_then_devices(time_for, None::<fn()>, |_| ()).await);
        use session_end::Step::{Displays, InputDevices};
        assert_eq!(asked.into_inner(), [Displays, InputDevices, InputDevices]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn boot_service_never_restarts_under_a_launch_or_active_stream() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        let host = &f.host;
        let gate = host.launch_transition.lock().unwrap();
        assert!(!restart_for_desktop(host));
        drop(gate);
        let session = f.session(
            f.client(u32::MAX),
            butterpollo_session::session::Role::Stream,
        );
        assert!(!restart_for_desktop(host));
        assert!(!host.stop.load(Ordering::Acquire));
        host.sessions
            .lock()
            .unwrap()
            .active
            .remove(&session.launch.id);
        assert!(restart_for_desktop(host));
        assert!(host.restart.load(Ordering::Acquire));
        assert_eq!(host.stop_reason(), Some("desktop_ready"));
    }

    #[test]
    fn host_request_stop_records_first_reason_and_restart_flag() {
        let fixture = butterpollo_stream::state::test_support::Fixture::new();
        let host = &fixture.host;
        assert_eq!(host.stop_reason(), None);
        host.request_stop("tray_restart", true);
        host.note_stop_reason("service_stop");
        assert_eq!(host.stop_reason(), Some("tray_restart"));
        assert!(host.stop.load(Ordering::Acquire));
        assert!(host.restart.load(Ordering::Acquire));
    }

    #[test]
    fn startup_writer_buffers_early_events_and_flushes_them_before_live_writes() {
        use std::io::Write;
        use tracing_subscriber::fmt::MakeWriter;

        let dir = std::env::temp_dir().join(format!(
            "butterpollo-startup-writer-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("butterpollo.log");

        let startup = StartupWriter::new();
        {
            let mut w = startup.make_writer();
            w.write_all(b"early startup line\n").unwrap();
            w.flush().unwrap();
        }

        let file = butterpollo_session::logfile::RotatingFile::open_default(&path).unwrap();
        let shared = SharedLogFile::new(file);
        let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
            .buffered_lines_limit(1024)
            .lossy(false)
            .finish(shared.clone());
        startup.attach(&shared, writer);
        {
            let mut w = startup.make_writer();
            w.write_all(b"live line\n").unwrap();
            w.flush().unwrap();
        }
        drop(guard);
        drop(shared);

        let contents = std::fs::read_to_string(&path).unwrap();
        let early = contents.find("early startup line").expect(&contents);
        let live = contents.find("live line").expect(&contents);
        assert!(
            early < live,
            "early line must precede live line: {contents}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod private_profile_tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn profile() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "butterpollo-private-profile-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn secure(
        directory: &Path,
        installed: bool,
        restrict: impl Fn(&Path) -> anyhow::Result<()>,
        create: impl Fn(&Path) -> std::io::Result<()>,
    ) -> Option<String> {
        secure_private_profile(directory, &[], installed, restrict, create)
    }

    #[cfg(windows)]
    fn icacls(path: &Path, args: &[&str]) {
        let output = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "icacls {} {args:?}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[cfg(windows)]
    fn names_users(path: &Path) -> bool {
        let output = std::process::Command::new("icacls")
            .arg(path)
            .args(["/findsid", "*S-1-5-32-545", "/Q"])
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        text.contains(&path.display().to_string())
    }

    #[test]
    fn an_installed_host_creates_and_locks_a_missing_networks_folder() {
        #[cfg(windows)]
        if !butterpollo_win_io::process::elevated().unwrap_or(false) {
            return;
        }
        let directory = profile();
        let networks = directory.join("networks");
        assert!(!networks.exists());
        let result = secure(
            &directory,
            true,
            butterpollo_win_io::process::restrict_to_administrators,
            butterpollo_win_io::process::create_folder_administrators_only,
        );
        assert_eq!(result, None);
        assert!(networks.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&networks).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        #[cfg(windows)]
        assert!(!names_users(&networks));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_installed_host_locks_an_existing_open_networks_folder_and_its_key() {
        #[cfg(windows)]
        if !butterpollo_win_io::process::elevated().unwrap_or(false) {
            return;
        }
        let directory = profile();
        let networks = directory.join("networks");
        let key = networks.join("node/tailscaled.state");
        std::fs::create_dir_all(key.parent().unwrap()).unwrap();
        std::fs::write(&key, b"secret").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&networks, std::fs::Permissions::from_mode(0o777)).unwrap();
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o666)).unwrap();
        }
        #[cfg(windows)]
        {
            icacls(
                &networks,
                &["/grant", "*S-1-5-32-545:(OI)(CI)(RX)", "/T", "/Q"],
            );
            assert!(names_users(&networks) && names_users(&key));
        }
        let result = secure(
            &directory,
            true,
            butterpollo_win_io::process::restrict_to_administrators,
            butterpollo_win_io::process::create_folder_administrators_only,
        );
        assert_eq!(result, None);
        assert_eq!(std::fs::read(&key).unwrap(), b"secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&networks).unwrap().permissions().mode() & 0o077,
                0
            );
            assert_eq!(
                std::fs::metadata(&key).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        #[cfg(windows)]
        assert!(!names_users(&networks) && !names_users(&key));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_installed_host_refuses_networks_when_the_folder_cannot_be_locked() {
        let directory = profile();
        let result = secure(
            &directory,
            true,
            |_| anyhow::bail!("access denied"),
            |path| std::fs::create_dir_all(path),
        );
        assert!(
            result
                .as_deref()
                .is_some_and(|reason| reason.contains("access denied")),
            "{result:?}"
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_test_host_running_as_system_does_not_create_or_lock_networks() {
        let directory = profile();
        let networks = directory.join("networks");
        let result = secure(
            &directory,
            false,
            |path| panic!("test host locked {}", path.display()),
            |path| -> std::io::Result<()> { panic!("test host created {}", path.display()) },
        );
        assert_eq!(result, None);
        assert!(!networks.exists());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn an_installed_host_refuses_networks_when_it_is_a_dangling_symlink() {
        let directory = profile();
        let networks = directory.join("networks");
        std::os::unix::fs::symlink(directory.join("missing-target"), &networks).unwrap();
        let result = secure(
            &directory,
            true,
            |path| {
                assert_ne!(path, networks, "must not lock through a dangling symlink");
                Ok(())
            },
            |path| std::fs::create_dir(path),
        );
        assert!(
            result
                .as_deref()
                .is_some_and(|reason| reason.contains("not a plain folder")),
            "{result:?}"
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_installed_host_refuses_networks_when_missing_after_create() {
        let directory = profile();
        let result = secure(&directory, true, |_| Ok(()), |_| Ok(()));
        assert!(
            result
                .as_deref()
                .is_some_and(|reason| reason.contains("could not be inspected")),
            "{result:?}"
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn seat_contract_enforces_managed_port_range_f1() {
        assert!(super::validate_seat_contract_port(None).is_err());
        assert!(super::validate_seat_contract_port(Some(47989)).is_err());
        assert!(super::validate_seat_contract_port(Some(48101)).is_err());
        assert_eq!(
            super::validate_seat_contract_port(Some(48100)).unwrap(),
            48100
        );
        assert_eq!(
            super::validate_seat_contract_port(Some(48800)).unwrap(),
            48800
        );
    }

    /// Walks EVERY `.route(...)` registered across `nvhttp.rs`, `paired_https.rs`,
    /// `power_action.rs`, and `native_api.rs` and hits the real hardened seat HTTP and HTTPS
    /// routers. Any route not on the strict allowlist — including any route added in the future —
    /// MUST be refused with `403` (`SEAT_DISABLED_BODY`). Also asserts WebRTC is skipped in seats.
    #[tokio::test]
    async fn every_registered_host_route_is_either_seat_allowed_or_403_f1() {
        fn extract_routes(src: &str, file: &str) -> Vec<String> {
            let code = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
            let mut out = Vec::new();
            // `Routes::route` only hands on what its callers register, and they are read here too.
            let code = code.replace("self.router.route(path, methods)", "");
            let mut rest = code.as_str();
            while let Some(idx) = rest.find(".route(") {
                rest = &rest[idx + ".route(".len()..];
                let arg = rest
                    .split(',')
                    .next()
                    .expect("route first arg")
                    .trim()
                    .to_owned();
                let resolved = if let Some(s) =
                    arg.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                {
                    s.to_owned()
                } else if let Some(inner) = arg
                    .strip_prefix("&path(\"")
                    .and_then(|s| s.strip_suffix("\")"))
                {
                    format!("/api/native/v1{inner}")
                } else if let Some(c) = arg.strip_prefix("&path(").and_then(|s| s.strip_suffix(')'))
                {
                    let suffix = match c.trim() {
                        "native_api::workstation_workspaces::PATH" => "/workstation/workspaces",
                        "native_api::workstation::STATUS_PATH" => "/workstation/status",
                        "native_api::workstation::SESSION_PATH" => "/workstation/session",
                        "native_api::workstation::VIEWERS_PATH" => "/workstation/viewers",
                        "native_api::workstation::DISPLAYS_PATH" => "/workstation/displays",
                        "native_api::workstation::APPS_PATH" => "/workstation/apps",
                        "native_api::workstation::FILES_PATH" => "/workstation/files",
                        "native_api::workstation::MANAGE_PATH" => "/workstation/manage",
                        "native_api::workstation::BROWSER_PATH" => "/workstation/browser",
                        "native_api::workstation_agent::PATH" => "/workstation/agent",
                        "native_api::usb::TUNNEL_PATH" => "/usb/tunnel",
                        "native_api::usb::SETUP_PATH" => "/usb/setup",
                        "native_api::usb::ATTACH_PATH" => "/usb/attach",
                        other => panic!("unmapped native_api route constant in {file}: {other}"),
                    };
                    format!("/api/native/v1{suffix}")
                } else {
                    match arg.as_str() {
                        "crate::internet_play::ROUTE" => "/internet-play/v1".into(),
                        "butterpollo_media_policy::bandwidth_probe::ROUTE" => {
                            butterpollo_media_policy::bandwidth_probe::ROUTE.into()
                        }
                        "PAKE_START_PATH" => "/access/v1/pake/start".into(),
                        "PAKE_FINISH_PATH" => "/access/v1/pake/finish".into(),
                        "native_api::PREFIX" => "/api/native/v1".into(),
                        other => panic!("unmapped .route(...) path in {file}: {other}"),
                    }
                };
                let concrete = resolved
                    .replace("{id}", "x")
                    .replace("{index}", "0")
                    .replace("{ticket}", "x")
                    .replace("{app_id}", "1")
                    .replace("{*rest}", "future-route");
                out.push(concrete);
            }
            out
        }

        let mut routes = Vec::new();
        for (file, src) in [
            ("nvhttp.rs", include_str!("../gamestream/src/nvhttp.rs")),
            (
                "paired_https.rs",
                include_str!("../stream/src/paired_https.rs"),
            ),
            (
                "power_action.rs",
                include_str!("../stream/src/power_action.rs"),
            ),
            ("native_api.rs", include_str!("../web/src/native_api.rs")),
        ] {
            routes.extend(extract_routes(src, file));
        }
        // Synthetic future routes must also fail closed with 403.
        routes.push("/brand-new-root-route".into());
        routes.push("/api/native/v1/brand-new-admin".into());
        routes.sort();
        routes.dedup();
        assert!(
            routes.len() >= 70,
            "expected all registered host routes, got {}",
            routes.len()
        );

        let f = butterpollo_stream::state::test_support::Fixture::new();
        let gs = super::GamestreamState::new(f.host.clone());
        let http =
            super::paired_https::harden_seat_http_router(super::nvhttp::http_router(gs.clone()));
        let https = super::paired_https::harden_seat_https_router(super::paired_https::router(
            f.host.clone(),
            super::native_api::router().merge(super::nvhttp::https_routes(gs)),
        ));

        for path in &routes {
            for method in ["GET", "POST"] {
                let (http_status, http_body) =
                    super::paired_https::test_seat_route_response(http.clone(), method, path).await;
                if super::paired_https::seat_http_allows_path(path) {
                    assert_ne!(
                        http_body,
                        super::paired_https::SEAT_DISABLED_BODY,
                        "HTTP allowlisted {method} {path} must not be seat-blocked"
                    );
                } else {
                    assert_eq!(
                        (http_status, http_body.as_str()),
                        (403, super::paired_https::SEAT_DISABLED_BODY),
                        "HTTP non-allowlisted {method} {path} must fail closed with 403"
                    );
                }

                let (https_status, https_body) =
                    super::paired_https::test_seat_route_response(https.clone(), method, path)
                        .await;
                if super::paired_https::seat_https_allows_path(path) {
                    assert_ne!(
                        https_body,
                        super::paired_https::SEAT_DISABLED_BODY,
                        "HTTPS allowlisted {method} {path} must not be seat-blocked"
                    );
                } else {
                    assert_eq!(
                        (https_status, https_body.as_str()),
                        (403, super::paired_https::SEAT_DISABLED_BODY),
                        "HTTPS non-allowlisted {method} {path} must fail closed with 403"
                    );
                }
            }
        }

        // Spot-check that every sensitive route named in Round 2 is refused on HTTPS.
        for must_block in [
            "/pair",
            "/pair/",
            "/unpair",
            "/access/v1/pake/start",
            "/access/v1/pake/finish",
            "/internet-play/v1",
            "/power-actions/v1",
            "/power-actions/v1/sleep",
            "/api/native/v1/session/switch-user",
            "/api/native/v1/session/restore-pc",
            "/api/native/v1/session/guests",
            "/api/native/v1/files",
            "/api/native/v1/folders",
            "/api/native/v1/usb/setup",
            "/api/native/v1/usb/attach",
            "/api/native/v1/usb/tunnel",
            "/api/native/v1/radeon",
            "/api/native/v1/stream/doctor",
            "/api/native/v1/dvr",
            "/api/native/v1/audio",
            "/api/native/v1/hub/snapshot",
            "/api/native/v1/coop",
            "/api/native/v1/library/update",
            "/api/native/v1/session/displays",
            "/api/native/v1/session/privacy-curtain",
            "/api/native/v1/power",
            "/api/native/v1/update",
            "/api/native/v1/wake",
            "/api/native/v1/pairing/requests",
            "/api/native/v1/workstation/status",
            "/api/v1/file-transfer/x/0",
            "/api/v1/file-transfer/chunk/x",
        ] {
            assert!(
                routes.iter().any(|r| r == must_block),
                "audit walker must cover {must_block}"
            );
            assert!(
                !super::paired_https::seat_https_allows_path(must_block),
                "{must_block} must NOT be on the seat allowlist"
            );
        }

        // WebRTC server must not start under `--seat-contract`.
        let server_src = include_str!("server.rs");
        let webrtc_idx = server_src
            .find("butterpollo_webrtc::server::start(")
            .expect("webrtc start call");
        let prefix = &server_src[webrtc_idx.saturating_sub(120)..webrtc_idx];
        assert!(
            prefix.contains("if seat_contract") && prefix.contains("None"),
            "butterpollo_webrtc::server::start must be skipped under --seat-contract"
        );
    }
}
