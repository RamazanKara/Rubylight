//! Shared capture worker thread, capture key deduplication, device recovery, and
//! exclusive-fullscreen fallback for streaming sessions.

mod state;

use super::*;
pub(super) use state::CaptureKey;
use state::{ClaimGridTracker, Targets};

pub(super) struct Source {
    pub(super) warnings: Arc<butterpollo_session::session::Warnings>,
    pub(super) latest: Arc<Latest>,
    /// The display or window name the worker currently captures (follows live monitor switches).
    pub(super) active_output: Arc<std::sync::RwLock<String>>,
    /// The capture backend that opened, after every reopen: `auto` is planned
    /// as WGC, so the plan cannot say whether frames come from WGC or the
    /// display driver.
    pub(super) backend: Arc<Mutex<&'static str>>,
    pub(super) grid: Arc<Mutex<butterpollo_win_graphics::capture::ClaimGrid>>,
    claim_grids: ClaimGridTracker,
    targets: Arc<Targets>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) thread: Option<thread::JoinHandle<()>>,
}

pub(super) fn finish_worker(worker: thread::JoinHandle<()>, name: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !worker.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    if worker.is_finished() {
        let _ = worker.join();
    } else {
        tracing::error!(
            worker = name,
            "teardown did not return within five seconds; detaching the driver worker"
        );
    }
}

/// Keep a lost capture alive until every consumer of its latest frame has
/// released its encoder and images ([`Latest::consumers_released`]), then
/// return it for the caller to drop before a replacement is opened. A consumer
/// hands a lent capture texture back only to a live producer: the WGC helper
/// owns the shared textures and their keyed mutexes, and ending its process
/// first would return the texture to a dead producer.
///
/// Every failure returns the capture with the error instead of dropping it:
/// a recovery that fails while a stream still holds a lent texture must hand
/// the capture to [`release_deferred_capture`], which waits for the stream to
/// release it. `check` surfaces a capture failure, `stopped` ends a worker
/// whose stream stopped, `wait` paces the retries, and `deadline` bounds them.
fn keep_until_consumers_released<C>(
    capture: C,
    mut consumers_released: impl FnMut() -> Result<bool>,
    mut check: impl FnMut() -> Result<()>,
    stopped: impl Fn() -> bool,
    mut wait: impl FnMut(),
    deadline: Instant,
) -> std::result::Result<C, (C, anyhow::Error)> {
    loop {
        match consumers_released() {
            Ok(true) => return Ok(capture),
            Ok(false) => {}
            Err(error) => return Err((capture, error)),
        }
        if let Err(error) = check() {
            return Err((capture, error));
        }
        if stopped() {
            return Err((
                capture,
                anyhow::anyhow!("capture stopped while releasing resources"),
            ));
        }
        if Instant::now() >= deadline {
            return Err((
                capture,
                anyhow::anyhow!("streams did not release the lost capture device"),
            ));
        }
        wait();
    }
}

/// Drop a lost capture only once every stream that may still read a texture it
/// lent is gone. [`Latest::fail`] has already ended the streams whose capture
/// failed; `released` says that every one of them has dropped the stream's
/// [`Source`] and therefore its encoder (a teardown drops the encoder before
/// the capture lease), keeping a WGC helper alive until no lent texture can
/// return to it. A stream that never ends keeps the capture and its helper
/// alive instead of returning a texture to an ended producer.
fn release_deferred_capture<C>(mut released: impl FnMut() -> bool, deferred: Option<C>) {
    let Some(capture) = deferred else {
        return;
    };
    while !released() {
        thread::sleep(Duration::from_millis(10));
    }
    drop(capture);
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.thread.take() {
            finish_worker(worker, "capture");
        }
    }
}

impl Source {
    pub(super) fn backend(&self) -> &'static str {
        *self.backend.lock().unwrap()
    }

    pub(super) fn attach_target(&self, prepared: &Arc<crate::display_session::Ready>) {
        self.targets.attach(prepared);
    }

    pub(super) fn update_claim_grid(
        &self,
        consumer: &Arc<capture::Consumer>,
        period: Duration,
        anchor: Instant,
    ) {
        self.claim_grids
            .update(&self.grid, consumer, period, anchor);
    }

    pub(super) fn output(&self) -> String {
        self.active_output.read().unwrap().clone()
    }

    pub(super) fn published_refresh_hz(&self) -> Option<u32> {
        let output = self.active_output.read().unwrap();
        butterpollo_win_graphics::capture::published_refresh_hz(output.as_str())
    }
}

impl std::ops::Deref for Source {
    type Target = Latest;
    fn deref(&self) -> &Latest {
        &self.latest
    }
}

pub(super) fn capture_config(config: &Config) -> Config {
    let mut capture = config.clone();
    // Keep the effective interval choice with the shared capture and its helper.
    // A 1 ms request skipped updates in the 120 FPS motion comparison; use
    // explicit zero at every rate unless the user opts into the legacy limit.
    capture.values.insert(
        "wgc_high_rate_capture".into(),
        config::wgc_high_rate_capture(config).to_string(),
    );
    capture
}

impl Media {
    pub(super) fn capture(
        &self,
        hdr: bool,
        config: &Config,
        rate: butterpollo_media_policy::framegen::Rate,
        phase: &str,
        switch_scope: Option<String>,
        prepared: Arc<crate::display_session::Ready>,
    ) -> Result<Arc<Source>> {
        let kind = prepared.capture();
        let output = prepared.prepared_display_target().0;
        // The user's Capture method, not the resolved backend: an explicit method is
        // never moved to another backend (`capture_policy::automatic_capture`).
        let automatic = butterpollo_media_policy::capture_policy::automatic_capture(
            config::capture_setting(config),
        );
        let capture_config = capture_config(config);
        let key = CaptureKey::new(&kind, &output, hdr, &capture_config, phase)
            .with_switch_scope(switch_scope);
        {
            let mut captures = self.captures.lock().unwrap();
            captures.retain(|_, source| source.strong_count() > 0);
            if let Some(existing) = captures.get(&key).and_then(Weak::upgrade)
                && existing.check().is_ok()
            {
                drop(captures);
                existing.attach_target(&prepared);
                return Ok(existing);
            }
        }
        let targets = Arc::new(Targets::new(&prepared));
        let worker_targets = targets.clone();
        let latest = Arc::new(Latest::new());
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = latest.clone();
        let warnings = Arc::new(butterpollo_session::session::Warnings::default());
        let capture_warnings = warnings.clone();
        let grid = Arc::new(Mutex::new(butterpollo_win_graphics::capture::ClaimGrid {
            anchor: Instant::now(),
            period: rate.period(),
        }));
        let worker_grid = grid.clone();
        let backend = Arc::new(Mutex::new(""));
        let worker_backend = backend.clone();
        let active_output = Arc::new(std::sync::RwLock::new(output.clone()));
        let worker_active_output = active_output.clone();
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        // Before the wait below begins: the capture's tries end within it.
        let started = Instant::now();
        let thread = thread::Builder::new().name("capture".into()).spawn(move || {
            let _com = match ComGuard::new() {
                Ok(com) => com,
                Err(e) => {
                    let _ = started_tx.send(Err(format!("{e:#}")));
                    let _ = worker.fail(format!("{e:#}"));
                    tracing::error!(error = %format!("{e:#}"), "capture worker stopped");
                    return;
                }
            };
            // The active capture and any lost capture from a failed reopen stay
            // outside the closure that reports the failure, so every exit (a `?`
            // error, normal stop, or failed recovery) notifies consumers and
            // waits for them to release lent textures before dropping the
            // capture, while `_com` is still alive.
            let mut lost_cleanup: Option<Capture> = None;
            let mut active_capture: Option<Capture> = None;
            let result = (|| -> Result<()> {
                let _priority = Priority::new();
                let _display_awake = butterpollo_win_graphics::timing::DisplayAwake::enter()
                    .inspect_err(
                        |error| tracing::warn!(%error, "capture cannot keep the display awake"),
                    )
                    .ok();
                let timer = butterpollo_win_graphics::timing::Timer::new()?;
                // Duplicate the desktop that is showing, including the secure
                // desktop of a UAC prompt or the lock screen.
                butterpollo_win_io::input::follow_input_desktop();
                let opened = open_first(
                    || worker_targets.capture_target(),
                    |target| {
                        wb::open_capture(
                            &target.0,
                            &kind,
                            hdr,
                            &capture_config,
                            capture_warnings.clone(),
                        )
                    },
                    |tried| {
                        let replaced = worker_targets.capture_target() != *tried;
                        wait_to_open_again(started, &worker_stop, replaced)
                    },
                );
                let (opened_capture, mut target) = match opened {
                    Ok(opened) => opened,
                    Err(e) => {
                        let _ = started_tx.send(Err(format!("{e:#}")));
                        return Ok(());
                    }
                };
                active_capture = Some(opened_capture);
                // The stream's display (and its revision) when the capture last opened on a
                // new device: a window target switches on that device only while it stays.
                let mut opened_display = worker_targets.display_target();
                *worker_active_output.write().unwrap() = target.0.clone();
                {
                    let capture = active_capture.as_mut().expect("active capture");
                    capture.set_claim_grid(worker_grid.clone());
                    *worker_backend.lock().unwrap() = capture.backend();
                    tracing::info!(requested=%kind, backend=capture.backend(), output=%target.0, "capture backend opened");
                }
                // Re-create the capture on a new device. Windows keeps handing
                // out the stale adapter while anything holds the old device, so
                // every duplication made then loses access at once (a display
                // arriving for another client does this). The old capture is
                // dropped and consumers acknowledge releasing their frames
                // and encoders before the new device is made.
                // The capture, whether it shows the primary display in
                // place of the stream's, which is gone, and the stream's
                // display it was opened for. The display can be recreated
                // while capture opens; the next check then sees that.
                // `chosen` is normally the stream's own backend; a display whose
                // Windows Graphics Capture picture stopped asks for Desktop
                // Duplication instead. A refused switch keeps the working one.
                let mut reopen = |lost: Capture,
                                  target: &(String, u64),
                                  previous_output: &str,
                                  chosen: &str|
                 -> Result<(Capture, bool, (String, u64), u64)> {
                    let recovery_started = Instant::now();
                    // Desktop Duplication reports the pointer's shape only
                    // when it changes; the new capture starts from this one.
                    let mut pointer = lost.pointer();
                    // A capture the worker already failed on still keeps its
                    // lent textures with the streams; every exit from here
                    // parks it for deferred release.
                    if let Err(error) = worker.begin_recovery() {
                        lost_cleanup = Some(lost);
                        return Err(error);
                    }
                    let deadline = Instant::now() + Duration::from_secs(30);
                    // The lost capture (and, for a window, the WGC helper that
                    // lent its textures) stays alive until every stream has
                    // released its encoder and frames: a lent texture goes back
                    // to its producer, and no device is freed under an encoder.
                    // It still drops before a new device is made, so Windows
                    // cannot hand out the stale adapter (see above).
                    let lost = match keep_until_consumers_released(
                        lost,
                        || Ok(worker.consumers_released()),
                        || worker.check(),
                        || worker_stop.load(Ordering::Acquire),
                        || timer.until(Instant::now() + Duration::from_millis(2)),
                        deadline,
                    ) {
                        Ok(lost) => lost,
                        Err((lost, error)) => {
                            lost_cleanup = Some(lost);
                            return Err(error);
                        }
                    };
                    drop(lost);
                    let release_ms = recovery_started.elapsed().as_millis();
                    let mut missing_since = None;
                    let mut override_fail: Option<(String, Instant)> = None;
                    let mut reset_backend = false;
                    loop {
                        worker.check()?;
                        anyhow::ensure!(
                            Instant::now() < deadline,
                            "capture did not recover within 30 seconds"
                        );
                        if worker_stop.load(Ordering::Acquire) {
                            bail!("capture stopped while recovering");
                        }
                        let rev = worker_targets.target_revision();
                        let (next, is_override) = worker_targets.capture_target_with_override();
                        // A UAC prompt or the lock screen switches the input
                        // desktop; duplication must be made on that desktop.
                        butterpollo_win_io::input::follow_input_desktop();
                        let background = butterpollo_session::background::enabled(&capture_config);
                        let present = butterpollo_win_graphics::capture::display_present(&next.0);
                        if is_override && !present {
                            if worker_targets.clear_monitor_override_if(&next.0) {
                                tracing::warn!(
                                    output = %next.0,
                                    "overridden monitor disappeared; falling back to the stream's prepared display"
                                );
                            }
                            capture_warnings.clear("capture_backend");
                            override_fail = None;
                            reset_backend = true;
                            continue;
                        }
                        if next.0 != previous_output && !reset_backend {
                            capture_warnings.clear("capture_backend");
                            reset_backend = true;
                        }
                        let chosen = if reset_backend { kind.as_str() } else { chosen };
                        let on = reopen_on(
                            present,
                            background,
                            &mut missing_since,
                            Instant::now(),
                        );
                        let opened: Result<(Capture, String)> = match on {
                            ReopenOn::Wait => {
                                if background {
                                    capture_warnings.set("capture_display", "The background display disappeared. Waiting for it to recover; the PC's monitor is not captured.");
                                }
                                thread::sleep(RECOVERY_RETRY);
                                continue;
                            }
                            ReopenOn::Stream => match wb::open_capture(
                                &next.0,
                                chosen,
                                hdr,
                                &capture_config,
                                capture_warnings.clone(),
                            ) {
                                Ok(opened) => Ok((opened, next.0.clone())),
                                // Keep the backend that was working: Desktop
                                // Duplication cannot capture this display (another
                                // vendor's GPU drives it, or it is turned), and a
                                // frozen picture is worse than a picture. The
                                // warning says so after the reopen: opening the
                                // stream's own backend clears it otherwise.
                                Err(error) if chosen != kind.as_str() => {
                                    match wb::open_capture(
                                        &next.0,
                                        &kind,
                                        hdr,
                                        &capture_config,
                                        capture_warnings.clone(),
                                    ) {
                                        Ok(opened) => {
                                            if opened.backend() == "wgc" {
                                                capture_warnings.set("capture_backend", format!("Capturing with Windows Graphics Capture: Desktop Duplication cannot capture this display ({error:#})."));
                                            }
                                            Ok((opened, next.0.clone()))
                                        }
                                        Err(failure) => Err(failure),
                                    }
                                }
                                Err(error) => Err(error),
                            },
                            // By name: the WGC helper checks it opened the display asked for.
                            ReopenOn::Primary => {
                                butterpollo_win_graphics::capture::primary_display()
                                    .context("no display is on the desktop")
                                    .and_then(|primary| {
                                        wb::open_capture(
                                            &primary,
                                            &kind,
                                            hdr,
                                            &capture_config,
                                            capture_warnings.clone(),
                                        )
                                        .map(|opened| (opened, primary))
                                    })
                            }
                        };
                        match opened {
                            Ok((mut recovered, opened_output)) => {
                                if on == ReopenOn::Primary {
                                    capture_warnings.set("capture_display", format!("The stream's display {} disappeared and did not return within {} s; showing the primary display until it returns. A game or Windows changed the display layout; reconnect if the picture does not return.", next.0, DISPLAY_RETURN_WAIT.as_secs()));
                                } else {
                                    capture_warnings.clear("capture_display");
                                }
                                if next != *target {
                                    tracing::info!(output = %next.0, "capture moved to the recreated display");
                                }
                                if let Some(pointer) = pointer.take()
                                    && let Err(error) = recovered.resume_pointer(pointer)
                                {
                                    tracing::warn!(%error, "the pointer appears once it moves or changes");
                                }
                                *worker_active_output.write().unwrap() = opened_output;
                                tracing::info!(release_ms, elapsed_ms=recovery_started.elapsed().as_millis(), backend=recovered.backend(), "capture reopened after resource release");
                                return Ok((recovered, on == ReopenOn::Primary, next, rev));
                            }
                            Err(error) if is_override => {
                                let since = match &mut override_fail {
                                    Some((name, since)) if name.eq_ignore_ascii_case(&next.0) => {
                                        *since
                                    }
                                    slot => {
                                        let now = Instant::now();
                                        *slot = Some((next.0.clone(), now));
                                        now
                                    }
                                };
                                if since.elapsed() >= Duration::from_secs(2)
                                    || Instant::now() >= deadline
                                {
                                    if worker_targets.clear_monitor_override_if(&next.0) {
                                        tracing::warn!(
                                            output = %next.0,
                                            error = %format!("{error:#}"),
                                            "overridden monitor could not be captured; falling back to the stream's prepared display"
                                        );
                                    }
                                    capture_warnings.clear("capture_backend");
                                    override_fail = None;
                                    reset_backend = true;
                                    continue;
                                }
                                thread::sleep(RECOVERY_RETRY);
                            }
                            Err(error) if Instant::now() >= deadline => return Err(error),
                            Err(_) => thread::sleep(RECOVERY_RETRY),
                        }
                    }
                };
                // A stream that stopped waiting for its capture has none to feed.
                if started_tx.send(Ok(())).is_err() {
                    return Ok(());
                }
                let progress = crate::stall_watch::register("capture", &output, None);
                let mut check_target = Instant::now();
                let mut target_rev = worker_targets.target_revision();
                let mut user_desktop = kind == "wgc"
                    && butterpollo_win_graphics::capture::wgc_desktop_available();
                let mut on_primary = false;
                let poll_interval = Duration::from_micros(500);
                let mut last_frame = Instant::now();
                // When to ask again whether a frozen display's picture is one
                // Windows Graphics Capture cannot see; see the `Ok(None)` arm.
                let mut stall_check = Instant::now();
                let mut exit_probe = Instant::now();
                // One attempt per capture worker while exclusive fullscreen stays
                // in front; clears once the display exits exclusive fullscreen.
                let mut duplication_tried = false;
                let mut switched_to_duplication = false;
                let mut fullscreen_exited_since: Option<Instant> = None;
                let mut origin = 0u64;
                while !worker_stop.load(Ordering::Acquire) {
                    if Instant::now() >= check_target
                        || worker_targets.target_revision() != target_rev
                    {
                        check_target = Instant::now() + Duration::from_millis(100);
                        let next_rev = worker_targets.target_revision();
                        let next = worker_targets.capture_target();
                        let available = kind == "wgc"
                            && butterpollo_win_graphics::capture::wgc_desktop_available();
                        let current_backend = active_capture
                            .as_ref()
                            .expect("active capture")
                            .backend();
                        let return_to_wgc = returns_to_wgc(
                            available,
                            user_desktop,
                            current_backend,
                            &kind,
                            switched_to_duplication,
                        );
                        user_desktop = available;
                        let now = Instant::now();
                        let exit_duplication_to_wgc = if switched_to_duplication
                            && current_backend == "ddx"
                            && !matches!(kind.as_str(), "ddx" | "dxgi")
                            && fullscreen_probe_due(now, &mut exit_probe)
                        {
                            let exclusive =
                                butterpollo_win_graphics::foreground::exclusive_fullscreen();
                            let in_front = if exclusive {
                                butterpollo_win_graphics::foreground::in_front(&target.0)
                            } else {
                                butterpollo_media_policy::capture_policy::InFront::Nothing
                            };
                            if !exclusive
                                || in_front
                                    != butterpollo_media_policy::capture_policy::InFront::Covering
                            {
                                let since = *fullscreen_exited_since.get_or_insert(now);
                                butterpollo_media_policy::capture_policy::return_to_wgc_from_duplication(
                                    switched_to_duplication,
                                    current_backend,
                                    &kind,
                                    exclusive,
                                    in_front,
                                    now.saturating_duration_since(since),
                                    false,
                                )
                            } else {
                                fullscreen_exited_since = None;
                                false
                            }
                        } else {
                            false
                        };
                        if exit_duplication_to_wgc {
                            tracing::info!(
                                output = %target.0,
                                "exclusive-fullscreen app left the display; returning capture to Windows Graphics Capture"
                            );
                            switched_to_duplication = false;
                            duplication_tried = false;
                            fullscreen_exited_since = None;
                            capture_warnings.clear("capture_backend");
                        }
                        // Back from the primary display once the stream's returns.
                        let returned = on_primary
                            && butterpollo_win_graphics::capture::display_present(&next.0);
                        let restart = worker.take_device_restart()?;
                        // The app's window found, minimised or restored on the same display
                        // and not recreated: the new target opens on the capture's own device
                        // and the encoder keeps going. A device problem, another display or
                        // backend reopens on a new device below, releasing the encoder.
                        let in_place = !restart
                            && !return_to_wgc
                            && !exit_duplication_to_wgc
                            && !returned
                            && next != target
                            && worker_targets.display_target() == opened_display;
                        if in_place
                            && let Some(switched) = wb::switch_capture(
                                active_capture.as_mut().expect("active capture"),
                                &next.0,
                                &kind,
                                hdr,
                                &capture_config,
                                capture_warnings.clone(),
                            )
                        {
                            match switched {
                                Ok(switched) => {
                                    drop(active_capture.replace(switched));
                                    let capture = active_capture.as_mut().expect("active capture");
                                    tracing::info!(from = %target.0, to = %next.0, "capture switched target on its device");
                                    target = next.clone();
                                    *worker_active_output.write().unwrap() = next.0.clone();
                                    capture.set_claim_grid(worker_grid.clone());
                                    *worker_backend.lock().unwrap() = capture.backend();
                                    last_frame = Instant::now();
                                    target_rev = next_rev;
                                    continue;
                                }
                                Err(error) => tracing::info!(error = %format!("{error:#}"), to = %next.0, "the capture could not switch target on its device; reopening it"),
                            }
                        }
                        if restart
                            || next != target
                            || return_to_wgc
                            || exit_duplication_to_wgc
                            || returned
                        {
                            let previous_output = target.0.clone();
                            let want_duplication =
                                switched_to_duplication && next.0 == previous_output;
                            let lost = active_capture.take().expect("active capture");
                            progress.mark(crate::stall_watch::Phase::Reopen);
                            let (reopened, reopened_rev);
                            (reopened, on_primary, target, reopened_rev) = match reopen(
                                lost,
                                &next,
                                &previous_output,
                                reopen_backend_for_output(
                                    &kind,
                                    switched_to_duplication,
                                    &next.0,
                                    &previous_output,
                                ),
                            ) {
                                Ok(capture) => capture,
                                Err(_) if worker_stop.load(Ordering::Acquire) => return Ok(()),
                                Err(error) => return Err(error),
                            };
                            let capture = active_capture.insert(reopened);
                            if target.0 != previous_output {
                                switched_to_duplication = false;
                                duplication_tried = false;
                                fullscreen_exited_since = None;
                                capture_warnings.clear("capture_backend");
                            } else if want_duplication && capture.backend() == "ddx" {
                                capture_warnings.set("capture_backend", DUPLICATION_WARNING);
                            } else if switched_to_duplication {
                                switched_to_duplication = false;
                                fullscreen_exited_since = None;
                                capture_warnings.clear("capture_backend");
                            }
                            opened_display = worker_targets.display_target();
                            capture.set_claim_grid(worker_grid.clone());
                            *worker_backend.lock().unwrap() = capture.backend();
                            last_frame = Instant::now();
                            target_rev = reopened_rev;
                        } else {
                            target_rev = next_rev;
                        }
                    }
                    // Reset before the helper's announcements are read: one
                    // that comes after them ends the wait below.
                    if let Some(signal) = active_capture
                        .as_ref()
                        .expect("active capture")
                        .frame_signal()
                    {
                        signal.reset()?;
                    }
                    progress.mark(crate::stall_watch::Phase::Capture);
                    // Monotonic non-zero publication identity for every fresh
                    // desktop capture. Constant-rate repeats (`capture = wgcc`)
                    // and static-desktop cursor-only updates (`idd-push`, `ddx`)
                    // preserve the cached desktop's origin so repeat caches and
                    // NVIDIA enhancements recognize unchanged desktop pixels. A
                    // capture that returns `None` must not spend an origin.
                    let publication = origin.wrapping_add(1).max(1);
                    let captured = (|| {
                        #[cfg(debug_assertions)]
                        crate::soak_fault::check("DXGI_ERROR_ACCESS_LOST")?;
                        active_capture
                            .as_mut()
                            .expect("active capture")
                            .next_gpu(publication)
                    })();
                    match captured {
                        Ok(Some(image)) => {
                            last_frame = Instant::now();
                            capture_warnings.clear("capture_recovery");
                            let (captured, focus, desktop_updated) =
                                (image.captured, image.focus, image.desktop_updated);
                            if desktop_updated || image.origin == publication {
                                origin = publication;
                            }
                            worker.publish_capture(image, captured, focus, desktop_updated)?;
                        }
                        Ok(None) => {
                            // Windows Graphics Capture reads the compositor's output. An
                            // app in exclusive fullscreen presents past it, so the picture
                            // stops with no error while the display keeps changing; Desktop
                            // Duplication reads what the display shows (issue #123). Only
                            // Automatic moves: an explicit Capture method is the user's,
                            // including for the one-reconnect comparison.
                            let now = Instant::now();
                            let idle = now.saturating_duration_since(last_frame);
                            let display = butterpollo_win_graphics::capture::WindowTarget::parse(
                                &target.0,
                            )
                            .ok()
                            .flatten()
                            .is_none();
                            // The shell's own answer first, at most twice a second: enumerating
                            // the windows and the displays behind it is the expensive part of
                            // the probe, and most still pictures have no exclusive-fullscreen
                            // app.
                            let current_backend = active_capture
                                .as_ref()
                                .expect("active capture")
                                .backend();
                            if automatic
                                && !duplication_tried
                                && current_backend == "wgc"
                                && display
                                && idle
                                    >= butterpollo_media_policy::capture_policy::FULLSCREEN_STALL
                                && fullscreen_probe_due(now, &mut stall_check)
                                && butterpollo_win_graphics::foreground::exclusive_fullscreen()
                            {
                                // The display's rectangle as it is now: a game that
                                // changed its mode after the capture opened (issue #123)
                                // would not match the rectangle the capture opened on.
                                let in_front =
                                    butterpollo_win_graphics::foreground::in_front(&target.0);
                                if butterpollo_media_policy::capture_policy::duplication_for_fullscreen(
                                    automatic,
                                    current_backend,
                                    display,
                                    idle,
                                    in_front,
                                    true,
                                ) {
                                    duplication_tried = true;
                                    tracing::info!(idle_ms = idle.as_millis(), output = %target.0, "an exclusive-fullscreen app is in front and no picture came; capturing the display with Desktop Duplication");
                                    let previous_output = target.0.clone();
                                    let lost = active_capture.take().expect("active capture");
                                    progress.mark(crate::stall_watch::Phase::Reopen);
                                    let reopened;
                                    (reopened, on_primary, target, target_rev) =
                                        match reopen(lost, &target, &previous_output, "ddx") {
                                            Ok(capture) => capture,
                                            Err(_) if worker_stop.load(Ordering::Acquire) => {
                                                return Ok(());
                                            }
                                            Err(error) => return Err(error),
                                        };
                                    let capture = active_capture.insert(reopened);
                                    if target.0 != previous_output {
                                        switched_to_duplication = false;
                                        duplication_tried = false;
                                        fullscreen_exited_since = None;
                                        capture_warnings.clear("capture_backend");
                                    } else if capture.backend() == "ddx" {
                                        switched_to_duplication = true;
                                        fullscreen_exited_since = None;
                                        capture_warnings.set("capture_backend", DUPLICATION_WARNING);
                                    }
                                    opened_display = worker_targets.display_target();
                                    capture.set_claim_grid(worker_grid.clone());
                                    *worker_backend.lock().unwrap() = capture.backend();
                                    last_frame = Instant::now();
                                    continue;
                                }
                            }
                            let capture = active_capture.as_ref().expect("active capture");
                            let interval = capture.wait_interval(last_frame.elapsed(), poll_interval);
                            let now = Instant::now();
                            let deadline = now + interval;
                            let until = capture
                                .publication_deadline()
                                .unwrap_or(deadline)
                                .min(deadline);
                            match capture.frame_signal() {
                                // Frame announcements interrupt both active polling
                                // and the longer wait used by a static source.
                                Some(signal) => {
                                    timer.until_or_signal(until, signal)?;
                                }
                                None => timer.until(until),
                            }
                        }
                        Err(e) => {
                            // The app's window shown over the display was minimised or closed:
                            // its worker lays the display back within its check, and the next
                            // target check switches to it on this device, without releasing
                            // the encoder. Any other failure reopens on a new device.
                            if DeviceLost::from_error(&e).is_none()
                                && target != worker_targets.display_target()
                                && butterpollo_win_graphics::capture::WindowTarget::parse(&target.0)
                                    .ok()
                                    .flatten()
                                    .is_some()
                            {
                                let deadline = Instant::now() + WINDOW_TARGET_WAIT;
                                while worker_targets.capture_target() == target
                                    && Instant::now() < deadline
                                    && !worker_stop.load(Ordering::Acquire)
                                {
                                    timer.until(Instant::now() + Duration::from_millis(10));
                                }
                                if worker_targets.capture_target() != target {
                                    tracing::info!(error = %format!("{e:#}"), "the app's window is unavailable; the capture follows its target");
                                    check_target = Instant::now();
                                    continue;
                                }
                            }
                            if let Some(loss) = DeviceLost::from_error(&e) {
                                worker.device_lost(loss, &capture_warnings, Instant::now())?;
                                worker.take_device_restart()?;
                            } else {
                                capture_warnings.set("capture_recovery", format!("Capture interrupted ({e:#}); reopening capture, with a frozen picture until frames resume. If this repeats, keep the display mode stable and check the WGC helper and graphics driver."));
                            }
                            if switched_to_duplication {
                                let current_backend = active_capture
                                    .as_ref()
                                    .expect("active capture")
                                    .backend();
                                let exclusive =
                                    butterpollo_win_graphics::foreground::exclusive_fullscreen();
                                let in_front =
                                    butterpollo_win_graphics::foreground::in_front(&target.0);
                                if butterpollo_media_policy::capture_policy::return_to_wgc_from_duplication(
                                    switched_to_duplication,
                                    current_backend,
                                    &kind,
                                    exclusive,
                                    in_front,
                                    Duration::ZERO,
                                    true,
                                ) {
                                    tracing::info!(
                                        output = %target.0,
                                        "exclusive-fullscreen app is no longer covering the display during recovery; returning capture to Windows Graphics Capture"
                                    );
                                    switched_to_duplication = false;
                                    duplication_tried = false;
                                    fullscreen_exited_since = None;
                                    capture_warnings.clear("capture_backend");
                                }
                            }
                            let previous_output = target.0.clone();
                            let lost = active_capture.take().expect("active capture");
                            progress.mark(crate::stall_watch::Phase::Reopen);
                            let reopened;
                            (reopened, on_primary, target, target_rev) = match reopen(
                                lost,
                                &target,
                                &previous_output,
                                reopen_backend(&kind, switched_to_duplication),
                            ) {
                                Ok(capture) => capture,
                                Err(_) if worker_stop.load(Ordering::Acquire) => return Ok(()),
                                Err(error) => return Err(error),
                            };
                            let capture = active_capture.insert(reopened);
                            if target.0 != previous_output {
                                switched_to_duplication = false;
                                duplication_tried = false;
                                fullscreen_exited_since = None;
                                capture_warnings.clear("capture_backend");
                            } else if switched_to_duplication && capture.backend() == "ddx" {
                                capture_warnings.set("capture_backend", DUPLICATION_WARNING);
                            } else if switched_to_duplication {
                                switched_to_duplication = false;
                                fullscreen_exited_since = None;
                                capture_warnings.clear("capture_backend");
                            }
                            opened_display = worker_targets.display_target();
                            capture.set_claim_grid(worker_grid.clone());
                            *worker_backend.lock().unwrap() = capture.backend();
                            last_frame = Instant::now();
                        }
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                if DeviceLost::from_error(&e).is_some() {
                    capture_warnings.set("gpu_recovery", format!("{e:#}"));
                }
                let _ = worker.fail(format!("{e:#}"));
                tracing::error!(error=%format!("{e:#}"),"capture worker stopped");
            }
            // A failed recovery's or error exit's capture outlives the streams it
            // was reporting to: `Source::drop` runs after its last session's
            // teardown dropped that session's encoder, so a lent helper texture
            // never goes back to a process that has gone. The stopped path returns
            // `Ok` above, so this must run on every exit while `_com` is still alive.
            release_deferred_capture(
                || worker_stop.load(Ordering::Acquire),
                lost_cleanup.take().or_else(|| active_capture.take()),
            );
        })?;
        let latest = Arc::new(Source {
            warnings,
            latest,
            active_output,
            backend,
            grid,
            claim_grids: ClaimGridTracker::default(),
            targets,
            stop,
            thread: Some(thread),
        });
        if let Err(error) = started_rx
            .recv_timeout(CAPTURE_START_WAIT)
            .map_err(anyhow::Error::from)
            .and_then(|res| res.map_err(|e| anyhow::anyhow!(e)))
        {
            drop(latest);
            return Err(error);
        }
        let existing = {
            let mut captures = self.captures.lock().unwrap();
            captures.retain(|_, source| source.strong_count() > 0);
            if let Some(existing) = captures.get(&key).and_then(Weak::upgrade)
                && existing.check().is_ok()
            {
                Some(existing)
            } else {
                captures.insert(key, Arc::downgrade(&latest));
                None
            }
        };
        if let Some(existing) = existing {
            drop(latest);
            existing.attach_target(&prepared);
            return Ok(existing);
        }
        Ok(latest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lost capture whose drop the test can see.
    #[derive(Debug)]
    struct Capture(Arc<AtomicBool>);
    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    #[test]
    fn a_lost_capture_drops_only_after_its_consumers_released_it() -> Result<()> {
        let alive = Arc::new(AtomicBool::new(true));
        let checked = std::cell::Cell::new(0u32);
        let probe = alive.clone();
        let kept = keep_until_consumers_released(
            Capture(alive.clone()),
            || {
                checked.set(checked.get() + 1);
                Ok(checked.get() > 2)
            },
            || {
                assert!(
                    probe.load(Ordering::Acquire),
                    "the lost capture dropped before a consumer released its frames"
                );
                Ok(())
            },
            || false,
            || {},
            Instant::now() + Duration::from_secs(5),
        )
        .expect("the capture is kept until its consumers released it");
        assert_eq!(checked.get(), 3);
        assert!(alive.load(Ordering::Acquire));
        drop(kept);
        assert!(!alive.load(Ordering::Acquire));
        Ok(())
    }

    /// A failed recovery keeps its capture alive until the consumer that holds
    /// its lent texture releases it, then drops it.
    fn failure_keeps_capture_until_release(failure: (Capture, anyhow::Error), expected: &str) {
        let (capture, error) = failure;
        assert!(error.to_string().contains(expected), "{error}");
        let alive = capture.0.clone();
        assert!(
            alive.load(Ordering::Acquire),
            "the capture dropped on the failed recovery"
        );
        let calls = std::cell::Cell::new(0u32);
        let probe = alive.clone();
        release_deferred_capture(
            || {
                calls.set(calls.get() + 1);
                assert!(
                    probe.load(Ordering::Acquire),
                    "the capture dropped before its consumer released it"
                );
                calls.get() > 1
            },
            Some(capture),
        );
        assert!(
            !alive.load(Ordering::Acquire),
            "the capture stayed after its consumer released it"
        );
    }

    #[test]
    fn a_lost_capture_stays_alive_on_every_failed_recovery_path_until_consumers_release() {
        let stopped = keep_until_consumers_released(
            Capture(Arc::new(AtomicBool::new(true))),
            || Ok(false),
            || Ok(()),
            || true,
            || {},
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        failure_keeps_capture_until_release(stopped, "capture stopped while releasing resources");

        let check_failed = keep_until_consumers_released(
            Capture(Arc::new(AtomicBool::new(true))),
            || Ok(false),
            || -> Result<()> { anyhow::bail!("capture failed") },
            || false,
            || {},
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        failure_keeps_capture_until_release(check_failed, "capture failed");

        let released_failed = keep_until_consumers_released(
            Capture(Arc::new(AtomicBool::new(true))),
            || -> Result<bool> { anyhow::bail!("acknowledgement failed") },
            || Ok(()),
            || false,
            || {},
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        failure_keeps_capture_until_release(released_failed, "acknowledgement failed");

        let expired = keep_until_consumers_released(
            Capture(Arc::new(AtomicBool::new(true))),
            || Ok(false),
            || Ok(()),
            || false,
            || {},
            Instant::now(),
        )
        .unwrap_err();
        failure_keeps_capture_until_release(expired, "did not release the lost capture device");
    }
}
