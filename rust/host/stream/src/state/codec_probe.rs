//! Standard video codec capability probing, encoder focus checks, throughput recording,
//! and PyroWave optional probe retry handling.

use super::*;

pub(super) const STANDARD_CODECS: u32 = 0x1 | 0x100 | 0x200 | 0x10000 | 0x20000;
/// Bits from the separate PyroWave (Vulkan) probe.
pub(super) const PYROWAVE_CODECS: u32 = 0x0780_0000;
pub(super) const CODEC_RETRY_MIN: Duration = Duration::from_secs(5);
pub(super) const CODEC_RETRY_MAX: Duration = Duration::from_secs(60);

pub(super) struct CodecRetry {
    partial: u8,
    pub(super) delay: Duration,
    pub(super) next: Option<Instant>,
    pub(super) on_demand: Instant,
    pub(super) warning: Option<Instant>,
}
impl CodecRetry {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            partial: 0,
            delay: CODEC_RETRY_MIN,
            next: None,
            on_demand: now,
            warning: None,
        }
    }
    /// One working profile, another check still missing. Three retries
    /// after 5, 10 and 20 seconds, also used by optional GPU checks.
    pub(super) fn partial_delay(failures: u8) -> Option<Duration> {
        (failures < 3).then(|| CODEC_RETRY_MIN * (1 << failures))
    }

    pub(super) fn completed(
        &mut self,
        flags: u32,
        error: Option<&str>,
        warnings: &Warnings,
        now: Instant,
    ) -> bool {
        if flags & !0x40000000 == 0 {
            if self.warn(now) {
                // Clearing makes an unchanged warning log its next reminder.
                warnings.clear("video_encoder");
                warnings.set(
                    "video_encoder",
                    format!(
                        "No video encoder available: {}. Retrying.",
                        error.unwrap_or("the encoder produced no packets")
                    ),
                );
            }
        } else {
            warnings.clear("video_encoder");
            self.warning = None;
        }
        if flags & STANDARD_CODECS != 0 {
            // A driver can still be starting even after a different profile works.
            // Don't keep waking a GPU that permanently refuses one profile.
            let Some(delay) = error.and_then(|_| Self::partial_delay(self.partial)) else {
                self.next = None;
                self.delay = CODEC_RETRY_MIN;
                return false;
            };
            self.delay = delay;
            self.partial += 1;
        }
        self.next = Some(now + self.delay);
        self.on_demand = now + CODEC_RETRY_MIN;
        self.delay = (self.delay * 2).min(CODEC_RETRY_MAX);
        true
    }
    pub(super) fn due(&self, now: Instant, requested: bool) -> bool {
        self.next
            .is_some_and(|next| now >= next || (requested && now >= self.on_demand))
    }
    // Sleep or a launch may interrupt the first pass before completed()
    // sets a deadline. An outstanding request must still wait for the GPU.
    fn after_interruption(&mut self, now: Instant) {
        self.on_demand = now + CODEC_RETRY_MIN;
        self.next = Some(self.on_demand);
    }
    pub(super) fn warn(&mut self, now: Instant) -> bool {
        if self.warning.is_some_and(|next| now < next) {
            return false;
        }
        self.warning = Some(now + CODEC_RETRY_MAX);
        true
    }
}

/// A finished probe pass: the codec flags, the first encoder error, and
/// when to probe PyroWave again if its probe is worth repeating.
type ProbePass = (u32, Option<String>, Option<Duration>);

/// How long the host must have had no stream before an optional probe
/// starts, so a client that reconnects at once finds the encoder free.
pub(super) const PROBE_IDLE: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(5)
};

pub(super) const PROBE_POLL: Duration =
    Duration::from_millis(if cfg!(any(test, feature = "test-support")) {
        25
    } else {
        250
    });

/// PyroWave probes whose worker crashed, counting the startup probe, before
/// PyroWave stays off until a restart: a crash of the graphics driver is worse
/// than a missing codec.
pub(super) const CRASH_ATTEMPTS: u32 = 3;

/// PyroWave probes in a row that are tried at once while the helper cannot start, as while
/// Windows still signs the user in. From then on it is a failed check like any other.
const NOT_READY_TRIES: u32 = 6;

/// How long a PyroWave probe that failed waits before the next one, unless a
/// device asks for the host's information.
pub(super) const PYROWAVE_AGAIN: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(600)
};

/// The least time from a failed check to the first one a device asks for; it doubles up to
/// [`PYROWAVE_AGAIN`].
const PYROWAVE_FIRST_GAP: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(30)
};

/// When a failed PyroWave check runs again.
pub(super) fn new_pyrowave_gate() -> pyrowave_gate::Gate {
    pyrowave_gate::Gate::new(
        PYROWAVE_FIRST_GAP,
        PYROWAVE_AGAIN,
        butterpollo_win_graphics::host_diag::adapters,
    )
}

/// Why the console lists PyroWave as not offered.
pub(super) const PYROWAVE_WARNING: &str = "pyrowave_check";

/// Checks PyroWave on the encoder: `codec_probe::pyrowave`, or a fake in
/// tests. The closure says a stream wants the encoder.
pub(crate) type PyroWaveProbe = fn(&Config, &dyn Fn() -> bool) -> Result<u32>;

/// Checks one packed 4:4:4 mode on the encoder: `codec_probe::packed`, or a
/// fake in tests. The closure says a stream wants the encoder.
pub(crate) type PackedProbe =
    fn(&Config, &butterpollo_media_policy::rtsp::Negotiated, &dyn Fn() -> bool) -> Result<()>;

/// The focus check's verdict. Its error marks only this codec unsupported:
/// the codec itself passed and stays offered.
pub(super) fn focus_verdict(
    probe: Result<butterpollo_media_policy::encoder_focus::Support>,
) -> butterpollo_media_policy::encoder_focus::Support {
    probe.unwrap_or_else(
        |error| butterpollo_media_policy::encoder_focus::Support::Unsupported {
            reason: butterpollo_media_policy::encoder_focus::Reason::CodecUnsupported,
            message: format!("the focus check failed: {error:#}"),
        },
    )
}

/// Focus after the driver crashed with it ([`super::encoder_starts`]).
fn focus_left_out() -> butterpollo_media_policy::encoder_focus::Support {
    butterpollo_media_policy::encoder_focus::Support::Unsupported {
        reason: butterpollo_media_policy::encoder_focus::Reason::CodecUnsupported,
        message: "the graphics driver crashed with it; update the driver, or choose Try again in the Rubylight console".into(),
    }
}

/// The stream an encoder is rehearsed for.
fn rehearsed_stream(codec: u8, hdr: bool) -> butterpollo_media_policy::rtsp::Negotiated {
    butterpollo_media_policy::rtsp::Negotiated {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: 20_000,
        codec,
        hdr,
        ..Default::default()
    }
}

/// What an encoder that did not open says about its codec.
fn failed_outcome(error: &anyhow::Error) -> butterpollo_media_policy::codec_support::Outcome {
    use butterpollo_media_policy::codec_support::Outcome;
    if error.is::<butterpollo_win_graphics::encoder::NotOnThisGpu>() {
        Outcome::NoEncoder
    } else {
        Outcome::Failed(format!("{error:#}"))
    }
}

/// Why a probed encoder cannot open a native 4:4:4 mode, where the backend
/// refuses it before the probe tries one.
fn native_444_refusal(backend: &str, codec: u8) -> Option<&'static str> {
    match backend {
        #[cfg(target_os = "linux")]
        "software" => None,
        #[cfg(target_os = "linux")]
        "amf" => {
            Some("AMD VA-API encodes 4:2:0 here. Use PyroWave or the software encoder for 4:4:4")
        }
        "nvenc" => butterpollo_media_policy::nvenc::sdk_444_refusal(codec),
        "qsv" => Some("Intel Quick Sync encodes 4:2:0 only; PyroWave can stream 4:4:4"),
        #[cfg(target_os = "macos")]
        "videotoolbox" if codec == 1 => None,
        "videotoolbox" => Some("Choose HEVC for 4:4:4 on a Mac"),
        _ => Some(butterpollo_media_policy::codec_support::AMF_NATIVE_444),
    }
}

/// `h264=verified(+10.0) hevc=... av1_10=not_probed`.
pub(super) fn focus_summary(
    support: &[butterpollo_media_policy::encoder_focus::Support; 5],
) -> String {
    butterpollo_media_policy::encoder_focus::SUPPORT_NAMES
        .iter()
        .zip(support)
        .map(|(name, support)| format!("{name}={}", support.summary()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// When the startup PyroWave probe is worth trying again, and after how
/// long: it ran before the user's session was ready, or it timed out, as
/// under a busy CPU, which a game that keeps running would busy again soon
/// after. A worker that crashed is probed [`CRASH_ATTEMPTS`] times in all:
/// on one RTX 5070 half of the host starts found PyroWave and half crashed
/// (issue #94), and each crash had left it off until a restart. Any other
/// failure, such as a driver that says no or no usable mode, may pass later
/// too, as after a driver was still starting: it waits [`PYROWAVE_AGAIN`].
pub(super) fn pyrowave_retry_delay(error: &anyhow::Error) -> Duration {
    use butterpollo_win_graphics::codec_probe::{Crashed, SessionNotReady, TimedOut};
    if error.is::<SessionNotReady>() || error.is::<Crashed>() {
        Duration::from_secs(5)
    } else if error.is::<TimedOut>() {
        Duration::from_secs(60)
    } else {
        PYROWAVE_AGAIN
    }
}

/// The PyroWave flags a codec pass advertises, and when to probe PyroWave
/// again. A stream that stopped the probe keeps `previous`, what the last
/// probe found, and the probe runs again once the stream has ended: the
/// pass still completes, and its standard codecs are not probed again.
pub(super) fn pyrowave_pass(result: Result<u32>, previous: u32) -> (u32, Option<Duration>) {
    match result {
        Ok(optional) => (optional, None),
        Err(error) if error.is::<butterpollo_win_graphics::codec_probe::Interrupted>() => {
            tracing::debug!(
                "optional PyroWave probe stopped for a stream or a hung card; it runs again later"
            );
            (previous, Some(Duration::from_secs(5)))
        }
        Err(error) => {
            let retry = pyrowave_retry_delay(&error);
            tracing::debug!(error = %format!("{error:#}"), retry_in_s = retry.as_secs(), "optional PyroWave probe failed");
            (0, Some(retry))
        }
    }
}

#[cfg(target_os = "linux")]
fn card_warning(warnings: &Warnings, selected: Option<&str>) {
    use crate::win_bridge::GPU_STOPPED;
    use butterpollo_win_graphics::encoder::interrupted::{
        WARNING,
        messages::{BUSY, STOPPED},
    };
    if let Some(reason @ (STOPPED | BUSY)) = selected {
        warnings.set(WARNING, reason);
    } else {
        warnings.clear(WARNING);
    }
    if let Some(reason) = selected {
        warnings.set("video_encoder", reason);
    } else if warnings.snapshot().iter().any(|w| {
        w.code == "video_encoder" && matches!(w.message.as_str(), STOPPED | BUSY | GPU_STOPPED)
    }) {
        warnings.clear("video_encoder");
    }
}

impl Host {
    /// A pause belongs to one render node. Re-evaluate on a failure and
    /// on settings changes, without enumerating cards for each Home poll.
    #[cfg(target_os = "linux")]
    pub fn refresh_card_warning(&self) {
        let config = self.config.read().unwrap();
        card_warning(
            &self.warnings,
            crate::win_bridge::encoder_stop_reason(&config),
        );
    }

    /// A pause ends the startup probe, including its retry loop. Claim
    /// that failure once when settings switch to a working card, even
    /// if the save raced the original probe's final result.
    #[cfg(target_os = "linux")]
    fn needs_card_probe(&self, before: &Config) -> bool {
        use butterpollo_win_graphics::encoder::interrupted::messages::{BUSY, STOPPED};
        let now = self.config.read().unwrap();
        ["adapter_name", "adapter_pnp_id", "encoder"]
            .iter()
            .any(|key| before.get(key, "") != now.get(key, ""))
            && !crate::win_bridge::encoder_stopped(&now)
            && self
                .encoder_probe_error
                .lock()
                .unwrap()
                .take_if(|error| {
                    matches!(
                        error.as_str(),
                        STOPPED | BUSY | crate::win_bridge::GPU_STOPPED
                    )
                })
                .is_some()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn card_changed(self: &Arc<Self>, before: &Config) {
        self.refresh_card_warning();
        if self.needs_card_probe(before) {
            self.probe_when_idle();
        }
    }

    pub fn request_codec_probe(&self) {
        if self.codecs.load(std::sync::atomic::Ordering::Acquire) & STANDARD_CODECS == 0 {
            self.codec_probe_requested
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// A paired device asks: a PyroWave check that failed may run again ([`pyrowave_gate`]).
    /// Never for a request that has not proved who it is.
    pub fn ask_pyrowave(&self) {
        self.pyrowave_gate.ask();
    }

    /// A device has asked since the last PyroWave check.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pyrowave_asked(&self) -> bool {
        self.pyrowave_gate.was_asked()
    }

    /// A stream asks for PyroWave while it is not offered.
    pub fn stream_asks_pyrowave(&self) {
        self.pyrowave_gate.stream_asks();
    }

    /// Wait up to `limit` for the startup probe's standard codecs. A client
    /// that wakes or starts the host and connects at once otherwise caches no
    /// HEVC, AV1 or HDR, or has its first launch refused. Once that probe has
    /// finished, even without finding an encoder, nothing waits again: a
    /// probe retried while no user is signed in or a driver fails holds back
    /// no request.
    pub async fn wait_for_startup_codecs(&self, limit: Duration) {
        let mut ready = self.startup_codecs.subscribe();
        let _ = tokio::time::timeout(limit, ready.wait_for(|ready| *ready)).await;
    }

    /// Wait until `deadline` for the startup pass's packed 4:4:4 probe, which runs after the
    /// standard codecs are published. `/serverinfo` offers `Packed444Modes` from it; a launch
    /// does not wait, because packed 4:4:4 is negotiated in the RTSP handshake from what
    /// serverinfo offered, never asked for in `/launch`.
    pub async fn wait_for_startup_packed(&self, deadline: Instant) {
        let mut ready = self.startup_packed.subscribe();
        let _ = tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            ready.wait_for(|ready| *ready),
        )
        .await;
    }

    /// `wait_for_startup_codecs` for a launch, which runs on a blocking thread.
    pub fn wait_for_startup_codecs_blocking(&self, limit: Duration) {
        let deadline = Instant::now() + limit;
        while !*self.startup_codecs.borrow() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    // A Windows recheck has an offer already. Only startup may publish
    // one codec at a time while the first launch waits for the others.
    fn has_codec_offer(&self) -> bool {
        cfg!(windows) && *self.startup_codecs.borrow()
    }

    fn announce_early_codecs(&self, flags: u32) {
        if !self.has_codec_offer() {
            self.codecs
                .fetch_or(flags, std::sync::atomic::Ordering::AcqRel);
        }
    }

    pub fn probe_codecs(self: &Arc<Self>) {
        let h = self.clone();
        std::thread::spawn(move || {
            use std::sync::atomic::Ordering;
            let mut retry = CodecRetry::new(Instant::now());
            let mut retrying = h.has_codec_offer();
            let mut rehearse = false;
            #[cfg(target_os = "macos")]
            let mut checked_rates = 0;
            loop {
                if h.stop.load(Ordering::Acquire) {
                    return;
                }
                h.codec_probe_requested.store(false, Ordering::Release);
                h.probing_codecs.store(true, Ordering::Release);
                let mut config = h.config.read().unwrap().clone();
                // Probe the driver's ability independently of the stream's
                // opt-in: the default asks for long-term references in AV1.
                config.values.remove("amd_ltr_frames");
                // Nor may a codec depend on the map; the focus check asks for it by itself.
                config.values.remove("encoder_focus");
                #[cfg(target_os = "linux")]
                let slept =
                    butterpollo_win_graphics::device_loss::DeviceLost::interrupted_by_sleep();
                #[cfg(not(target_os = "linux"))]
                let slept = || false;
                let result = butterpollo_win_io::input::on_input_desktop(|| {
                    #[cfg(windows)]
                    let (selected, render) = crate::win_bridge::probe_selection(&config, None);
                    #[cfg(windows)]
                    if let std::borrow::Cow::Owned(selected) = selected {
                        config = selected;
                    }
                    // A driver becoming ready between attempts changes the
                    // card. Never add its flags to the other card's offer.
                    #[cfg(windows)]
                    if retry.partial != 0 && h.display_codecs.rendered() != render {
                        retry.partial = 0;
                    }
                    h.probe_codecs_once(
                        &config,
                        || slept() || (retrying && h.launching_or_streaming()),
                        retry.partial != 0,
                        #[cfg(windows)]
                        render,
                    )
                });
                retrying = true;
                crate::idle_memory::release();
                let Some((mut flags, error, retry_pyrowave)) =
                    result.unwrap_or_else(|error| Some((0, Some(format!("{error:#}")), None)))
                else {
                    // A stream or sleep interrupted this pass. It tells us
                    // nothing about the codecs the card supports.
                    h.probing_codecs.store(false, Ordering::Release);
                    h.startup_codecs.send_replace(true);
                    h.startup_packed.send_replace(true);
                    h.metadata.lock().unwrap().take();
                    let interrupted = slept();
                    if interrupted || retry.next.is_none() {
                        retry.after_interruption(Instant::now());
                    }
                    if interrupted {
                        tracing::debug!("encoder capability probe paused for sleep");
                    } else {
                        tracing::debug!("encoder capability probe paused for a stream");
                    }
                    if !h.wait_for_codec_retry(&retry) {
                        return;
                    }
                    continue;
                };
                if retry.partial != 0 {
                    // Optional checks publish independently after the startup pass.
                    flags |= h
                        .codecs
                        .fetch_or(flags & !PYROWAVE_CODECS, Ordering::AcqRel);
                } else {
                    h.codecs.store(flags, Ordering::Release);
                }
                *h.encoder_probe_error.lock().unwrap() = (flags & !0x40000000 == 0).then(|| {
                    error
                        .clone()
                        .unwrap_or_else(|| "the encoder produced no packets".into())
                });
                h.probing_codecs.store(false, Ordering::Release);
                h.startup_codecs.send_replace(true);
                h.startup_packed.send_replace(true);
                if h.stop.load(Ordering::Acquire) {
                    return;
                }
                if let Some(reason) = crate::win_bridge::encoder_stop_reason(&config) {
                    h.codecs.store(0, Ordering::Release);
                    h.metadata.lock().unwrap().take();
                    *h.encoder_probe_error.lock().unwrap() = Some(reason.into());
                    #[cfg(target_os = "linux")]
                    h.card_changed(&config);
                    #[cfg(not(target_os = "linux"))]
                    h.warnings.set("video_encoder", reason);
                    return;
                }
                let now = Instant::now();
                let first_success = retry.partial == 0 && flags & STANDARD_CODECS != 0;
                let again = retry.completed(flags, error.as_deref(), &h.warnings, now);
                if flags & !0x40000000 != 0 {
                    tracing::info!(codec_flags = flags, "encoder capability probe completed");
                }
                h.metadata.lock().unwrap().take();
                // A stream stopped the pass's packed probe: probe those modes
                // once it has ended, not every codec again.
                h.resume_packed_probe();
                #[cfg(target_os = "macos")]
                {
                    // A partial pass can find HEVC after H.264 was already
                    // available. Start at most one retry loop per new codec.
                    h.retry_throughput(flags & !checked_rates);
                    checked_rates |= flags;
                }
                // The missing codecs are tried again first: two encoders at once can be one too
                // many for the card, and that would end the rehearsals for good.
                rehearse |= first_success;
                if !again && std::mem::take(&mut rehearse) {
                    // On its own thread: a driver that never returns holds up nothing else.
                    let (host, rehearsed) = (h.clone(), config.clone());
                    std::thread::Builder::new()
                        .name("encoder-rehearsal".into())
                        .spawn(move || {
                            host.rehearse_encoder(&rehearsed, flags);
                            crate::idle_memory::release();
                        })
                        .ok();
                }
                if first_success && let Some(delay) = retry_pyrowave {
                    let host = h.clone();
                    std::thread::spawn(move || {
                        host.retry_pyrowave_probe(delay, crate::win_bridge::probe_pyrowave);
                    });
                }
                if !again || !h.wait_for_codec_retry(&retry) {
                    return;
                }
            }
        });
    }

    /// Uses again what the warning `code` says is left out since the graphics driver crashed:
    /// checked once no stream runs, and left out again if the host dies of it.
    pub fn retry_encoder_starts(self: &Arc<Self>, code: &str) -> Result<()> {
        let retry = || {
            self.encoder_starts
                .try_again(code)
                .with_context(|| format!("there is nothing to try again for {code:?}"))
        };
        #[cfg(target_os = "linux")]
        let forgotten = if code == butterpollo_win_graphics::encoder::interrupted::WARNING {
            let resumed = butterpollo_win_graphics::encoder::interrupted::retry()?;
            self.warnings.clear("video_encoder");
            resumed
        } else {
            retry()?
        };
        #[cfg(not(target_os = "linux"))]
        let forgotten = retry()?;
        self.warnings.clear(code);
        if !forgotten {
            #[cfg(target_os = "linux")]
            self.resume_packed_probe();
            return Ok(());
        }
        self.probe_when_idle();
        Ok(())
    }

    pub(super) fn probe_when_idle(self: &Arc<Self>) {
        let host = self.clone();
        std::thread::spawn(move || {
            if host.wait_until_idle("encoder", || true) {
                host.probe_codecs();
            }
        });
    }

    /// A launch is being prepared, or a stream runs or closes.
    pub(super) fn launching_or_streaming(&self) -> bool {
        matches!(
            self.launch_transition.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ) || !self.sessions.lock().unwrap().idle()
    }

    /// Sign-in and a launch take precedence. Only a check the player
    /// requested can run with a game open after disconnect. An interrupted
    /// attempt does not use a retry. The callback sees the last attempt
    /// so only a lasting failure needs a warning.
    pub(crate) fn optional_check(
        &self,
        name: &str,
        requested: bool,
        mut failures: u8,
        current: impl Fn() -> bool,
        mut check: impl FnMut(&dyn Fn() -> bool, bool) -> bool,
    ) {
        let stopped = || crate::win_bridge::hardware_stopped(&self.config.read().unwrap());
        while current() && !stopped() {
            if failures > 0 || !self.probe_session_ready(requested) {
                let delay = failures
                    .checked_sub(1)
                    .and_then(CodecRetry::partial_delay)
                    .unwrap_or_default();
                #[cfg(test)]
                let delay = delay.min(PROBE_POLL);
                if !self.wait_for_session(delay, name, || requested) || !current() {
                    return;
                }
            }
            let _probe = self.optional_probe.lock().unwrap();
            let stop = || self.check_blocked(requested) || !current() || stopped();
            if stop() {
                if self.stop.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                continue;
            }
            let last = CodecRetry::partial_delay(failures).is_none();
            if check(&stop, last) {
                return;
            }
            if !stop() {
                if last {
                    return;
                }
                failures += 1;
            }
        }
    }

    // A disconnected Desktop session stays open but runs no game. A status
    // read can briefly hold current_app, so distinguish it from a busy GPU.
    fn optional_probe_idle(&self) -> Option<bool> {
        if self.stop.load(std::sync::atomic::Ordering::Acquire) || self.launching_or_streaming() {
            return Some(false);
        }
        match self.current_app.try_lock() {
            Ok(app) => Some(app.as_ref().is_none_or(|app| app.is_desktop())),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(_) => Some(false),
        }
    }

    pub(crate) fn optional_probe_busy(&self) -> bool {
        self.optional_probe_idle() != Some(true)
    }

    pub(super) fn check_blocked(&self, requested: bool) -> bool {
        if requested {
            self.stop.load(std::sync::atomic::Ordering::Acquire) || self.launching_or_streaming()
        } else {
            self.optional_probe_busy()
        }
    }

    /// Serverinfo reads current_app too. Give a short read time to finish,
    /// but check for a launch at every step and never wait for the lock itself.
    pub(super) fn rehearsal_stop(&self, config: &Config, mut pause: impl FnMut()) -> bool {
        for attempt in 0..=4 {
            if crate::win_bridge::hardware_stopped(config) {
                return true;
            }
            match self.optional_probe_idle() {
                Some(idle) => return !idle,
                None if attempt < 4 => pause(),
                None => return true,
            }
        }
        true
    }

    /// Makes a stream's encoder once, after a quiet spell, so that the driver has
    /// loaded and compiled what the first stream needs before anyone presses Play
    /// ([`butterpollo_win_graphics::encoder::Encoder::rehearse`]). Never beside a launch or a
    /// stream, which would wait for the driver behind it, and never again with a driver that failed
    /// in it or kept not ending it ([`butterpollo_media_policy::rehearsal`]).
    fn rehearse_encoder(&self, config: &Config, flags: u32) {
        if crate::win_bridge::hardware_stopped(config)
            || !matches!(
                *self.probed_encoder.lock().unwrap(),
                "nvenc" | "amf" | "videotoolbox"
            )
        {
            return;
        }
        let stop = || self.rehearsal_stop(config, || std::thread::sleep(Duration::from_millis(1)));
        // A launch during the grace period cancels this one-shot rehearsal.
        #[cfg(windows)]
        {
            let since = Instant::now();
            while since.elapsed() < PROBE_IDLE {
                if stop() {
                    return;
                }
                std::thread::sleep(PROBE_POLL);
            }
        }
        if stop() {
            return;
        }
        let gpu = self.encoder_starts.checked();
        if self.encoder_starts.codec_failed(&gpu) {
            tracing::info!("no encoder rehearsal: the graphics driver crashed in an encoder");
            return;
        }
        // The card the encoder runs on, not the one Windows lists first.
        let key = format!("{} {} {}", env!("CARGO_PKG_VERSION"), gpu.card, gpu.driver);
        let path = self.directory.join("encoder-rehearsal.txt");
        let ran = self.rehearsal_note.run(
            &path,
            &key,
            || self.rehearse_streams(config, flags, &gpu, &stop),
            || self.check_stream_focus(config, flags, &gpu, &stop),
        );
        match ran {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                %key,
                "encoder rehearsals did not end well with this graphics driver; they stay off until the driver or Rubylight is updated"
            ),
            Err(error) => {
                tracing::debug!(error = %format!("{error:#}"), "no encoder rehearsal: its note could not be written");
            }
        }
    }

    fn rehearse_streams(
        &self,
        config: &Config,
        flags: u32,
        gpu: &butterpollo_media_policy::encoder_start::Gpu,
        stop: &dyn Fn() -> bool,
    ) -> butterpollo_media_policy::rehearsal::Ended {
        use butterpollo_media_policy::rehearsal::{self, Ended};
        use butterpollo_win_graphics::device_loss::DeviceLost;
        // Until one ended, it proved nothing.
        let mut last = Ended::Stopped;
        for (codec, hdr) in rehearsal::streams(flags) {
            if stop() {
                tracing::debug!("the encoder rehearsal leaves the GPU to a stream");
                break;
            }
            let stream = rehearsed_stream(codec, hdr);
            let began = Instant::now();
            // A crash here is one for every stream with this codec.
            let start = self.encoder_starts.begin(gpu, codec, false);
            let rehearsed = butterpollo_win_graphics::capture::ComGuard::new().and_then(|_com| {
                butterpollo_win_graphics::encoder::Encoder::rehearse(&stream, config, stop)
            });
            drop(start);
            let ended = match &rehearsed {
                Ok(Some(done)) if done.picture.is_some() => Ended::Encoded,
                Ok(Some(_)) => Ended::NoPicture,
                Ok(None) => Ended::Stopped,
                Err(error) if DeviceLost::from_error(error).is_some() => Ended::DeviceLost,
                Err(_) => Ended::Refused,
            };
            match &rehearsed {
                Ok(Some(done)) => tracing::info!(
                    encoder = done.backend,
                    codec,
                    hdr,
                    total_ms = done.total.as_millis() as u64,
                    conversion_setup_ms = done.conversion.map(|time| time.as_millis() as u64),
                    first_picture_ms = done.picture.map(|time| time.as_millis() as u64),
                    all_ms = began.elapsed().as_millis() as u64,
                    "encoder rehearsal timing"
                ),
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(error = %format!("{error:#}"), codec, hdr, "encoder rehearsal failed");
                }
            }
            last = ended;
            if matches!(ended, Ended::NoPicture | Ended::DeviceLost) {
                tracing::warn!(
                    ?ended,
                    codec,
                    hdr,
                    ?gpu,
                    "the graphics driver failed in the encoder rehearsal; it is not tried again with this driver"
                );
            }
            if !ended.goes_on() {
                break;
            }
        }
        last
    }

    /// Where focus is on in the settings, NVENC's maps once more the way streams use them
    /// ([`butterpollo_win_graphics::encoder::Encoder::check_stream_focus`]): if the driver
    /// crashes with them, it does so here, before anybody streams. The result is only logged:
    /// the streams' own conditions differ, and a driver that refuses the map says so there.
    fn check_stream_focus(
        &self,
        config: &Config,
        flags: u32,
        gpu: &butterpollo_media_policy::encoder_start::Gpu,
        stop: &dyn Fn() -> bool,
    ) -> butterpollo_media_policy::rehearsal::Ended {
        use butterpollo_media_policy::{encoder_focus::Support, rehearsal::Ended};
        use butterpollo_win_graphics::device_loss::DeviceLost;
        if *self.probed_encoder.lock().unwrap() != "nvenc"
            || self.config.read().unwrap().get("encoder_focus", "off") == "off"
        {
            return Ended::Encoded;
        }
        for (codec, hdr) in butterpollo_media_policy::rehearsal::streams(flags) {
            if stop() {
                break;
            }
            if !matches!(self.focus_support(codec, hdr), Support::Verified { .. }) {
                continue;
            }
            let start = self.encoder_starts.begin(gpu, codec, true);
            let checked = butterpollo_win_graphics::capture::ComGuard::new().and_then(|_com| {
                butterpollo_win_graphics::encoder::Encoder::check_stream_focus(
                    &rehearsed_stream(codec, hdr),
                    config,
                    stop,
                )
            });
            drop(start);
            match checked {
                Ok(Some(support)) => tracing::info!(
                    codec,
                    hdr,
                    support = %support.summary(),
                    "encoder focus check on the streams' D3D12 session"
                ),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), codec, hdr, "encoder focus check on the streams' D3D12 session failed");
                    if DeviceLost::from_error(&error).is_some() {
                        tracing::warn!(
                            ?gpu,
                            "the GPU was lost in it, so this driver gets no more encoder rehearsals"
                        );
                        return Ended::DeviceLost;
                    }
                }
            }
        }
        Ended::Encoded
    }

    /// The encoder focus check's verdict for a codec and bit depth.
    pub fn focus_support(
        &self,
        codec: u8,
        ten_bit: bool,
    ) -> butterpollo_media_policy::encoder_focus::Support {
        butterpollo_media_policy::encoder_focus::support_index(codec, ten_bit).map_or(
            butterpollo_media_policy::encoder_focus::Support::NotProbed,
            |index| self.focus_support.lock().unwrap()[index].clone(),
        )
    }

    /// Keeps the throughput the encoder reports for its codec, for the WebRTC frame-rate
    /// offer. A driver that reports none leaves it 0, which limits the codec to 60 fps.
    #[cfg(target_os = "macos")]
    fn retry_throughput(self: &Arc<Self>, flags: u32) {
        use std::sync::atomic::Ordering;
        for (codec, bit) in [(0usize, 1), (1, 0x100)] {
            if flags & bit == 0 || self.encoder_mb_rates[codec].load(Ordering::Acquire) != 0 {
                continue;
            }
            let host = self.clone();
            std::thread::spawn(move || {
                let needed = || {
                    host.codecs.load(Ordering::Acquire) & bit != 0
                        && host.encoder_mb_rates[codec].load(Ordering::Acquire) == 0
                };
                host.optional_check("VideoToolbox speed", false, 1, needed, |stop, last| {
                    let rate = butterpollo_win_graphics::encoder::Encoder::measure_codec(
                        codec as u8,
                        &host.directory,
                        stop,
                    );
                    if let Some(rate) = rate {
                        host.encoder_mb_rates[codec].store(rate, Ordering::Release);
                        host.metadata.lock().unwrap().take();
                        return true;
                    }
                    if last && !stop() {
                        tracing::warn!(
                            codec,
                            "VideoToolbox speed measurement failed; WebRTC offers up to 60 fps"
                        );
                    }
                    false
                });
            });
        }
    }

    fn record_throughput(&self, codec: u8, encoder: &butterpollo_win_graphics::encoder::Encoder) {
        static WARNED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
        let name = match codec {
            0 => "MaxThroughput",
            1 => "HevcMaxThroughput",
            _ => "Av1CapMaxThroughput",
        };
        // Encoders without a throughput query (QSV, PyroWave) report none:
        // the WebRTC offer then keeps its generic 60 fps ceiling.
        #[cfg(target_os = "macos")]
        let Some(rate) =
            encoder.measured_throughput(&self.directory, &|| self.optional_probe_busy())
        else {
            // Keep a previous good value. A missing measurement is retried
            // independently, without re-opening the codec capability checks.
            return;
        };
        #[cfg(not(target_os = "macos"))]
        let rate = encoder
            .capability(name)
            .and_then(|rate| u64::try_from(rate).ok())
            .unwrap_or(0);
        tracing::info!(
            codec,
            rate,
            cap = name,
            backend = encoder.backend(),
            "encoder throughput (16x16 macroblocks per second)"
        );
        let bit = 1 << codec.min(2);
        if rate == 0 && WARNED.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
            tracing::warn!(
                codec,
                cap = name,
                "the encoder reports no throughput; WebRTC offers this codec at 60 fps and below"
            );
        }
        self.encoder_mb_rates[codec as usize].store(rate, std::sync::atomic::Ordering::Release);
    }

    /// One pass over every codec. Sleep interrupts any pass, and a launch
    /// or stream interrupts a retry. Return None before opening another
    /// encoder so the interrupted pass can try again later. Once the
    /// standard codecs are probed, it completes instead and leaves the
    /// optional probes for after the stream.
    fn probe_codecs_once(
        &self,
        config: &Config,
        busy: impl Fn() -> bool,
        partial: bool,
        #[cfg(windows)] render: bool,
    ) -> Result<Option<ProbePass>> {
        self.refresh_vdisplay_capabilities();
        let _com = butterpollo_win_graphics::capture::ComGuard::new()?;
        // Until this pass publishes its result, keep advertising what the
        // separate PyroWave probe found last time.
        let pyrowave = self.codecs.load(std::sync::atomic::Ordering::Acquire) & PYROWAVE_CODECS;
        let previous = self.codecs.load(std::sync::atomic::Ordering::Acquire);

        let image = butterpollo_win_graphics::capture::Image {
            width: 640,
            height: 480,
            stride: 2560,
            bytes: vec![128; 640 * 480 * 4],
            captured: Instant::now(),
            pixel: butterpollo_win_graphics::capture::Pixel::Bgra8,
        };
        let mut flags = if partial {
            previous & !PYROWAVE_CODECS
        } else {
            0
        };
        let mut outcomes: Vec<(
            butterpollo_media_policy::codec_support::Codec,
            butterpollo_media_policy::codec_support::Outcome,
        )> = Vec::new();
        // The GPU the first encoder opened on, which wording a missing codec
        // must name: the probe may encode on a card other than the biggest.
        let mut adapter = String::new();
        // A later probe can open a different GPU after an adapter change.
        // Use this pass's first 4:2:0 encoder even when H.264 is unavailable.
        let mut selected_backend = partial.then(|| *self.probed_encoder.lock().unwrap());
        let mut focus: [butterpollo_media_policy::encoder_focus::Support; 5] =
            std::array::from_fn(|_| butterpollo_media_policy::encoder_focus::Support::NotProbed);
        if partial {
            focus = self.focus_support.lock().unwrap().clone();
        }
        // Bits follow moonlight-common-c's SCM_* values. Native 4:4:4 is
        // probed after the 4:2:0 modes, as Sunshine's encoder check does
        // (`src/video.cpp`), and only where its 4:2:0 mode works: a real
        // session opens in 4:4:4 and must return a frame, so NVENC's
        // NV_ENC_CAPS_SUPPORT_YUV444_ENCODE on this GPU decides, never its
        // name. AMF and Intel Quick Sync encode 4:2:0 only and are not opened
        // for it.
        use butterpollo_media_policy::codec_support::{Codec, Outcome};
        let mut shared = butterpollo_win_graphics::encoder::SharedDevice::default();
        let mut checked = None;
        for probed in Codec::ALL.into_iter().chain(Codec::NATIVE_444) {
            anyhow::ensure!(
                !crate::win_bridge::encoder_stopped(config),
                crate::win_bridge::GPU_STOPPED
            );
            let (codec, hdr, bit) = (probed.id, probed.hdr, probed.bit());
            let mode = config.integer(if codec == 1 { "hevc_mode" } else { "av1_mode" }, 0);
            if matches!(codec, 1 | 2) && mode == 1 {
                flags &= !bit;
                outcomes.push((probed, Outcome::Disabled));
                continue;
            }
            if flags & bit != 0 {
                outcomes.push((probed, Outcome::Available));
                continue;
            }
            if probed.yuv444 {
                // A 4:2:0 gap is explained already.
                if flags & probed.chroma_420().bit() == 0 {
                    let left_out = |gpu| self.encoder_starts.left_out(gpu, codec, false);
                    if checked.as_ref().is_some_and(left_out) {
                        outcomes.push((probed, Outcome::LeftOut));
                    }
                    continue;
                }
                let refusal = native_444_refusal(selected_backend.unwrap_or_default(), codec);
                if let Some(reason) = refusal {
                    outcomes.push((probed, Outcome::Failed(reason.into())));
                    continue;
                }
            }
            if self.stop.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            if busy() {
                return Ok(None);
            }
            let gpu = match shared.next_gpu(config.get("output_name", ""), config) {
                Ok(gpu) => gpu,
                Err(error) => {
                    tracing::debug!(%error, codec, hdr, "encoder capability probe found no GPU");
                    outcomes.push((probed, failed_outcome(&error)));
                    continue;
                }
            };
            if partial && gpu != self.encoder_starts.checked() {
                anyhow::bail!("graphics card changed during codec retry");
            }
            if checked.as_ref() != Some(&gpu) {
                if !self.has_codec_offer() {
                    self.encoder_starts.checks(&gpu, &self.warnings);
                }
                checked = Some(gpu.clone());
            }
            if self.encoder_starts.left_out(&gpu, codec, false) {
                outcomes.push((probed, Outcome::LeftOut));
                continue;
            }
            let negotiated = butterpollo_media_policy::rtsp::Negotiated {
                width: 640,
                height: 480,
                fps: 30,
                bitrate_kbps: 2000,
                codec,
                hdr,
                yuv444: probed.yuv444,
                ..Default::default()
            };
            if busy() {
                return Ok(None);
            }
            let start = self.encoder_starts.begin(&gpu, codec, false);
            match butterpollo_win_graphics::encoder::Encoder::new_checking(
                &negotiated,
                config.get("output_name", ""),
                config,
                &mut shared,
            ) {
                Ok(mut encoder) => {
                    if adapter.is_empty() {
                        adapter = encoder.adapter().unwrap_or_default().to_string();
                    }
                    if !probed.yuv444 && selected_backend.is_none() {
                        selected_backend = Some(encoder.backend());
                        if !self.has_codec_offer() {
                            *self.probed_encoder.lock().unwrap() = encoder.backend();
                        }
                    }
                    if !hdr && !probed.yuv444 {
                        self.record_throughput(codec, &encoder);
                    }
                    let mut outcome = butterpollo_media_policy::codec_support::Outcome::Failed(
                        "the encoder produced no packets".into(),
                    );
                    for frame in 0..8 {
                        if busy() {
                            return Ok(None);
                        }
                        match encoder.encode(&image, frame == 0, negotiated.bitrate_kbps) {
                            Ok(packets) if !packets.is_empty() => {
                                flags |= bit;
                                outcome =
                                    butterpollo_media_policy::codec_support::Outcome::Available;
                                // An interrupted retry must find this codec missing again: its
                                // focus and packed 4:4:4 checks come with the end of the pass.
                                if !partial {
                                    self.announce_early_codecs(flags);
                                }
                                if encoder.supports_invalidation() {
                                    flags |= 0x40000000;
                                }
                                break;
                            }
                            Err(error) => {
                                tracing::debug!(%error, codec, hdr, "encoder capability probe failed");
                                outcome = butterpollo_media_policy::codec_support::Outcome::Failed(
                                    format!("{error:#}"),
                                );
                                break;
                            }
                            _ => std::thread::sleep(Duration::from_millis(5)),
                        }
                    }
                    drop(start);
                    if busy() {
                        return Ok(None);
                    }
                    // The focus check is a 4:2:0 verdict per codec and depth.
                    if outcome == butterpollo_media_policy::codec_support::Outcome::Available
                        && !probed.yuv444
                        && let Some(index) =
                            butterpollo_media_policy::encoder_focus::support_index(codec, hdr)
                    {
                        focus[index] = if self.encoder_starts.left_out(&gpu, codec, true) {
                            focus_left_out()
                        } else {
                            let _start = self.encoder_starts.begin(&gpu, codec, true);
                            focus_verdict(encoder.probe_focus())
                        };
                    }
                    outcomes.push((probed, outcome));
                }
                Err(error) => {
                    tracing::debug!(%error, codec, hdr, "encoder capability initialization failed");
                    outcomes.push((probed, failed_outcome(&error)));
                }
            }
        }
        drop(shared);
        if busy() {
            return Ok(None);
        }
        // Only a failed standard check warrants another pass. A disabled,
        // crash-quarantined or absent encoder and optional 4:4:4 do not.
        let first_error = outcomes.iter().find_map(|(codec, outcome)| match outcome {
            Outcome::Failed(reason) if !codec.yuv444 => Some(reason.clone()),
            _ => None,
        });
        // An interrupted recheck must not change the card that ANNOUNCE
        // compares with the advertised codecs.
        if self.has_codec_offer()
            && let Some(gpu) = &checked
        {
            self.encoder_starts.checks(gpu, &self.warnings);
        }
        *self.probed_encoder.lock().unwrap() = selected_backend.unwrap_or_default();
        self.explain_codecs(&adapter, &outcomes, flags & STANDARD_CODECS != 0);
        tracing::info!("encoder focus check: {}", focus_summary(&focus));
        *self.focus_support.lock().unwrap() = focus;
        // Publish standard codecs together before the optional Vulkan
        // probe. A driver/overlay failure in that child cannot kill them.
        if partial {
            if flags & STANDARD_CODECS != previous & STANDARD_CODECS {
                self.publish_standard_codecs(config, flags, crate::win_bridge::probe_packed);
            }
            return Ok(Some((flags | pyrowave, first_error, None)));
        }
        // Publish the known modes before waking a launch waiting for startup.
        let cached = self.pyrowave_before_sign_in(checked.as_ref());
        #[cfg(windows)]
        self.display_codecs.publish(render);
        self.codecs.store(
            flags | cached.unwrap_or(pyrowave),
            std::sync::atomic::Ordering::Release,
        );
        self.publish_standard_codecs(config, flags, crate::win_bridge::probe_packed);
        if let Some(modes) = cached {
            tracing::info!("using the last successful PyroWave check before sign-in");
            return Ok(Some((flags | modes, first_error, None)));
        }
        let mut retry_pyrowave = None;
        if !self.stop.load(std::sync::atomic::Ordering::Acquire)
            && !crate::win_bridge::hardware_stopped(config)
            && !cfg!(target_os = "macos")
        {
            let (optional, retry) = self.pass_pyrowave_probe(
                config,
                pyrowave,
                flags & STANDARD_CODECS != 0,
                crate::win_bridge::probe_pyrowave,
            );
            flags |= optional;
            retry_pyrowave = retry;
        }
        Ok(Some((flags, first_error, retry_pyrowave)))
    }

    /// Nobody is signed in when Windows starts the service, and the check would find less then.
    /// The last verified result for this graphics card stands in.
    #[cfg(windows)]
    fn pyrowave_before_sign_in(
        &self,
        gpu: Option<&butterpollo_media_policy::encoder_start::Gpu>,
    ) -> Option<u32> {
        use butterpollo_win_io::process;
        gpu.filter(|_| process::is_system() && !process::user_signed_in())
            .and_then(|gpu| self.cached_pyrowave(gpu))
    }

    /// The host starts with the user's session on the other systems.
    #[cfg(not(windows))]
    fn pyrowave_before_sign_in(
        &self,
        _: Option<&butterpollo_media_policy::encoder_start::Gpu>,
    ) -> Option<u32> {
        None
    }

    /// Run the optional PyroWave probe after standard codecs publish, serialized
    /// behind [`Self::optional_probe`] and yielding unconditionally to any active
    /// or pending stream even on the initial startup pass.
    pub(super) fn pass_pyrowave_probe(
        &self,
        config: &Config,
        pyrowave: u32,
        standard: bool,
        probe: PyroWaveProbe,
    ) -> (u32, Option<Duration>) {
        let _probe = self.optional_probe.lock().unwrap();
        if self.stop.load(std::sync::atomic::Ordering::Acquire) || self.pyrowave_crashed_out() {
            return (pyrowave, None);
        }
        let streaming = || self.launching_or_streaming();
        // Nothing new is started on a hung card either.
        let result = if streaming() || self.cards.hung() {
            Err(butterpollo_win_graphics::codec_probe::Interrupted.into())
        } else {
            probe(config, &streaming)
        };
        pyrowave_pass(self.note_pyrowave(result, standard, false), pyrowave)
    }

    fn pyrowave_crashed_out(&self) -> bool {
        self.pyrowave_crashes
            .load(std::sync::atomic::Ordering::Acquire)
            >= CRASH_ATTEMPTS
    }

    /// Counts a PyroWave probe's crash and tells the console why PyroWave is not
    /// offered, or that it is again. A probe that found no usable mode failed.
    /// `tried_enough`: the quick retries are used up.
    fn note_pyrowave(
        &self,
        result: Result<u32>,
        standard: bool,
        tried_enough: bool,
    ) -> Result<u32> {
        use butterpollo_win_graphics::codec_probe::{
            Crashed, Interrupted, NoUsableMode, SessionNotReady,
        };
        let result = result.and_then(|flags| match flags {
            0 => Err(NoUsableMode::new("no mode worked").into()),
            flags => Ok(flags),
        });
        let error = match &result {
            Ok(_flags) => {
                #[cfg(windows)]
                self.remember_pyrowave(*_flags);
                self.warnings.clear(PYROWAVE_WARNING);
                return result;
            }
            // Nothing was tried: a stream started, or the helper cannot start yet. One that
            // still cannot after the quick retries, as when something blocks it, failed.
            Err(error)
                if error.is::<Interrupted>()
                    || (error.is::<SessionNotReady>() && !tried_enough) =>
            {
                return result;
            }
            Err(error) => error,
        };
        #[cfg(windows)]
        if !error.is::<SessionNotReady>() {
            self.remember_pyrowave(0);
        }
        // A crash while a card is hung is not one of the three.
        if error.is::<Crashed>() && !self.cards.hung() {
            self.pyrowave_crashes
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        let lasting = error.is::<NoUsableMode>();
        self.pyrowave_gate.failed(Instant::now(), lasting);
        // With no video encoder at all, that warning says more.
        if standard {
            let reason: String = format!("{error:#}").chars().take(300).collect();
            let reason = reason.trim_end_matches('.');
            let codec = "PyroWave";
            let crashes = CRASH_ATTEMPTS;
            let message = if self.pyrowave_crashed_out() {
                format!(
                    "{codec} isn't offered to devices: its check crashed {crashes} times ({reason}). Rubylight tries it again after a restart."
                )
            } else if lasting {
                format!(
                    "{codec} isn't offered to devices: its check failed ({reason}). Rubylight checks it again after a graphics driver update or a restart."
                )
            } else {
                format!(
                    "{codec} isn't offered to devices: its check failed ({reason}). Rubylight tries it again while no stream runs."
                )
            };
            self.warnings.set(PYROWAVE_WARNING, message);
        }
        result
    }

    /// Say why each missing codec is missing, once per pass: a log line per
    /// codec, the reason kept for a refused launch, and a console warning when
    /// another standard codec works. With none working, `CodecRetry` already
    /// warns "No video encoder available".
    pub(super) fn explain_codecs(
        &self,
        adapter: &str,
        outcomes: &[(
            butterpollo_media_policy::codec_support::Codec,
            butterpollo_media_policy::codec_support::Outcome,
        )],
        any_codec: bool,
    ) {
        let backend = *self.probed_encoder.lock().unwrap();
        let missing = butterpollo_media_policy::codec_support::explain_all_with_backend(
            adapter, backend, outcomes,
        );
        for m in &missing {
            // A setting is the user's choice, not a fault, and neither is a
            // codec the GPU was built without; most encode 4:2:0 only.
            if m.codec.yuv444
                || m.cause == butterpollo_media_policy::codec_support::Cause::NotOnThisGpu
                || m.reason.contains("turned off in the host settings")
            {
                tracing::info!(adapter, codec = m.codec.label(), reason = %m.reason, "codec not advertised");
            } else {
                tracing::warn!(adapter, codec = m.codec.label(), reason = %m.reason, "codec not advertised");
            }
        }
        match butterpollo_media_policy::codec_support::warning(&missing).filter(|_| any_codec) {
            Some(message) => self.warnings.set("codec_support", message),
            None => self.warnings.clear("codec_support"),
        }
        *self.codec_missing.lock().unwrap() = missing;
    }

    pub(super) fn wait_for_codec_retry(&self, retry: &CodecRetry) -> bool {
        use std::sync::atomic::Ordering;
        let mut session_check = Instant::now();
        loop {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            let now = Instant::now();
            if now >= session_check
                && retry.due(now, self.codec_probe_requested.load(Ordering::Acquire))
            {
                // Standard encoders also serve the sign-in screen. Only the
                // optional user-session helper must wait for a signed-in user.
                if !self.launching_or_streaming() {
                    return true;
                }
                session_check = now + CODEC_RETRY_MIN;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Wait until a user is signed in, the startup probe has finished and no
    /// stream has run or started for `PROBE_IDLE`: a client that reconnects
    /// at once finds the encoder free. False when the host is stopping.
    fn wait_until_idle(&self, probe: &str, requested: impl Fn() -> bool) -> bool {
        use std::sync::atomic::Ordering;
        let mut idle_since = None;
        let mut waiting = false;
        loop {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            if !self.probing_codecs.load(Ordering::Acquire) && self.probe_session_ready(requested())
            {
                if idle_since.get_or_insert_with(Instant::now).elapsed() >= PROBE_IDLE {
                    return true;
                }
            } else {
                idle_since = None;
                if !std::mem::replace(&mut waiting, true) {
                    tracing::info!(
                        probe,
                        "optional codec probe waits for a signed-in user and an idle host"
                    );
                }
            }
            std::thread::sleep(PROBE_POLL);
        }
    }

    /// A user is signed in, and no stream runs or is being launched: a
    /// launch asks for a probe, which must wait until its stream has ended.
    pub(crate) fn probe_session_ready(&self, requested: bool) -> bool {
        !(butterpollo_win_io::process::is_system()
            && !butterpollo_win_io::process::user_signed_in())
            && !self.check_blocked(requested)
    }

    /// Wait `delay`, then until a user is signed in and no stream has run or
    /// started for `PROBE_IDLE`. False when the host is stopping.
    pub(super) fn wait_for_session(
        &self,
        delay: Duration,
        probe: &str,
        requested: impl Fn() -> bool,
    ) -> bool {
        use std::sync::atomic::Ordering;
        let until = Instant::now() + delay;
        while Instant::now() < until {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            std::thread::sleep(PROBE_POLL);
        }
        // Wait for a sign-in, and leave the GPU to a running stream.
        self.wait_until_idle(probe, requested)
    }

    /// Probe PyroWave again after a probe that failed: it must not stay away
    /// until a restart (nightjar #453). The first try waits `delay`, and a
    /// probe that ran before the signed-in user's session was ready, as when the
    /// host starts with Windows, or crashed once, is tried again at once. After
    /// that [`pyrowave_gate`] says when. A stream that starts stops the probe until it has
    /// ended, which counts as no attempt. Ends once PyroWave is offered, once
    /// [`CRASH_ATTEMPTS`] probes have crashed (issue #94), or with the host.
    /// Returns the attempts made.
    pub(super) fn retry_pyrowave_probe(&self, delay: Duration, probe: PyroWaveProbe) -> u32 {
        use std::sync::atomic::Ordering;
        // A second codec probe asks for no second loop.
        if self.pyrowave_retrying.swap(true, Ordering::AcqRel) {
            return 0;
        }
        let attempts = self.pyrowave_tries(delay, probe);
        self.pyrowave_retrying.store(false, Ordering::Release);
        attempts
    }

    fn pyrowave_tries(&self, delay: Duration, probe: PyroWaveProbe) -> u32 {
        use butterpollo_win_graphics::codec_probe;
        use std::sync::atomic::Ordering;
        // A short wait, or `None` for the long one.
        let mut soon = (delay < PYROWAVE_AGAIN).then_some(delay);
        let mut attempts = 0;
        loop {
            if crate::win_bridge::hardware_stopped(&self.config.read().unwrap())
                || self.pyrowave_crashed_out()
                || self.codecs.load(Ordering::Acquire) & PYROWAVE_CODECS != 0
            {
                return attempts;
            }
            let ready = match soon {
                Some(delay) => self.wait_for_session(delay, "PyroWave", || false),
                None => self.wait_for_pyrowave_again(),
            };
            // Another check may have found it while this one waited.
            if !ready || self.codecs.load(Ordering::Acquire) & PYROWAVE_CODECS != 0 {
                return attempts;
            }
            if self.cards.hung() {
                continue;
            }
            let config = self.config.read().unwrap().clone();
            let result = {
                let _probe = self.optional_probe.lock().unwrap();
                let streaming = || self.launching_or_streaming();
                if streaming() {
                    Err(codec_probe::Interrupted.into())
                } else {
                    probe(&config, &streaming)
                }
            };
            if matches!(&result, Err(error) if error.is::<codec_probe::Interrupted>()) {
                tracing::debug!(
                    "optional PyroWave probe stopped for a stream; it runs again once no stream runs"
                );
                continue;
            }
            attempts += 1;
            if result.is_err() && self.codecs.load(Ordering::Acquire) & PYROWAVE_CODECS != 0 {
                return attempts;
            }
            let standard = self.codecs.load(Ordering::Acquire) & STANDARD_CODECS != 0;
            let tried_enough = attempts >= NOT_READY_TRIES;
            let error = match self.note_pyrowave(result, standard, tried_enough) {
                Ok(optional) => {
                    let flags = self.codecs.fetch_or(optional, Ordering::AcqRel) | optional;
                    self.metadata.lock().unwrap().take();
                    tracing::info!(
                        codec_flags = flags,
                        attempts,
                        "optional PyroWave probe completed when probed again"
                    );
                    return attempts;
                }
                Err(error) => error,
            };
            tracing::debug!(error = %format!("{error:#}"), attempts, "optional PyroWave probe failed again");
            let again = (error.is::<codec_probe::SessionNotReady>() && !tried_enough)
                || (error.is::<codec_probe::Crashed>() && attempts < CRASH_ATTEMPTS - 1);
            soon = again.then(|| {
                soon.map_or(Duration::from_secs(5), |delay| {
                    (delay * 2).min(Duration::from_secs(60))
                })
            });
        }
    }

    /// Wait until [`pyrowave_gate`] is due, a user is signed in and no stream has run or started for
    /// `PROBE_IDLE`. False when the host is stopping.
    fn wait_for_pyrowave_again(&self) -> bool {
        use std::sync::atomic::Ordering;
        let mut idle_since = None;
        loop {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            if self.probing_codecs.load(Ordering::Acquire) || !self.sessions.lock().unwrap().idle()
            {
                idle_since = None;
            } else if idle_since.get_or_insert_with(Instant::now).elapsed() >= PROBE_IDLE
                && self.probe_session_ready(false)
                && self.pyrowave_gate.due(Instant::now())
            {
                return true;
            }
            std::thread::sleep(PROBE_POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;
    use butterpollo_win_graphics::codec_probe::Interrupted;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    const PYROWAVE: u32 = 0x0080_0000;

    #[cfg(windows)]
    #[test]
    fn display_recheck_yields_to_a_launch_without_changing_the_offer() {
        let f = Fixture::new();
        let host = &f.host;
        let old = host.codecs.load(Ordering::Acquire);
        let retrying = host.has_codec_offer();
        let busy = || retrying && host.launching_or_streaming();
        assert!(!busy());
        host.announce_early_codecs(0x10000);
        let launch = host.launch_transition.lock().unwrap();
        assert!(busy());
        assert_eq!(host.codecs.load(Ordering::Acquire), old);
        let now = Instant::now();
        let mut retry = CodecRetry::new(now);
        retry.after_interruption(now);
        drop(launch);
        assert!(retry.due(now + CODEC_RETRY_MIN, false) && !busy());
        host.startup_codecs.send_replace(false);
        host.announce_early_codecs(0x10000);
        assert_eq!(host.codecs.load(Ordering::Acquire), old | 0x10000);
    }

    /// A codec that a retry found, but whose focus and packed 4:4:4 checks did not run, must be
    /// found again: with it in the offer the next retry would pass both over until a restart.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_retry_interrupted_at_any_step_leaves_the_codec_to_the_next_one() {
        use butterpollo_media_policy::encoder_focus::Support;
        use butterpollo_win_graphics::encoder::SharedDevice;
        let f = Fixture::new();
        let host = &f.host;
        host.codecs.store(0, Ordering::Release);
        *host.probed_encoder.lock().unwrap() = "software";
        let config = Config::parse("encoder=software\nhevc_mode=1\nav1_mode=1").unwrap();
        *host.config.write().unwrap() = config.clone();
        let gpu = SharedDevice::default().next_gpu("", &config).unwrap();
        host.encoder_starts.checks(&gpu, &host.warnings);
        let mut steps = 0;
        let flags = loop {
            let asked = std::cell::Cell::new(0);
            let busy = || asked.replace(asked.get() + 1) >= steps;
            match host.probe_codecs_once(&config, busy, true).unwrap() {
                Some((flags, ..)) => break flags,
                None => {
                    assert_eq!(
                        host.codecs.load(Ordering::Acquire),
                        0,
                        "after {steps} steps"
                    );
                    assert_eq!(host.focus_support(0, false), Support::NotProbed);
                }
            }
            steps += 1;
        };
        assert!(steps >= 4 && flags & 0x1 != 0, "{steps} {flags:#x}");
        assert_ne!(host.focus_support(0, false), Support::NotProbed);
    }

    #[test]
    fn sleep_reschedules_the_first_codec_pass_and_delays_an_overdue_retry() {
        let now = Instant::now();
        let mut retry = CodecRetry::new(now);
        assert!(!retry.due(now, true));
        for interrupted in [now, now + CODEC_RETRY_MAX] {
            retry.after_interruption(interrupted);
            let deadline = interrupted + CODEC_RETRY_MIN;
            assert!(!retry.due(deadline - Duration::from_nanos(1), true));
            assert!(retry.due(deadline, false));
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn switching_away_from_a_paused_startup_restarts_the_probe_once() {
        use butterpollo_win_graphics::encoder::interrupted::messages::STOPPED;
        let f = Fixture::new();
        let host = &f.host;
        host.codecs.store(0, Ordering::Release);
        *host.encoder_probe_error.lock().unwrap() = Some(STOPPED.into());
        let before = host.config.read().unwrap().clone();
        assert!(!host.needs_card_probe(&before));
        host.config
            .write()
            .unwrap()
            .values
            .insert("adapter_pnp_id".into(), "other".into());
        assert!(host.needs_card_probe(&before));
        assert!(!host.needs_card_probe(&before));
        *host.encoder_probe_error.lock().unwrap() = Some("unrelated failure".into());
        assert!(!host.needs_card_probe(&before));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn card_warning_follows_selection_without_clearing_an_unrelated_error() {
        use butterpollo_win_graphics::encoder::interrupted::{
            WARNING,
            messages::{BUSY, STOPPED},
        };
        let warnings = Warnings::default();
        for reason in [STOPPED, BUSY] {
            card_warning(&warnings, Some(reason));
            assert!(
                warnings
                    .snapshot()
                    .iter()
                    .any(|w| w.code == WARNING && w.message == reason)
            );
            card_warning(&warnings, None);
            assert!(warnings.snapshot().is_empty());
        }
        card_warning(&warnings, Some(STOPPED));
        warnings.set("video_encoder", "Other GPU");
        card_warning(&warnings, None);
        assert_eq!(warnings.snapshot().len(), 1);
        assert_eq!(warnings.snapshot()[0].message, "Other GPU");
    }

    #[test]
    fn a_codec_the_gpu_lacks_is_not_a_failure() {
        use butterpollo_media_policy::codec_support::Outcome;
        let lacking = butterpollo_win_graphics::encoder::NotOnThisGpu("no AV1".into());
        assert_eq!(
            failed_outcome(&anyhow::Error::new(lacking).context("probing")),
            Outcome::NoEncoder
        );
        assert_eq!(
            failed_outcome(&anyhow::anyhow!("no runtime").context("probing")),
            Outcome::Failed("probing: no runtime".into())
        );
    }

    #[test]
    fn native_444_refusal_words_qsv_without_amf_or_nvidia() {
        let qsv = native_444_refusal("qsv", 0).unwrap();
        assert!(qsv.contains("Intel Quick Sync"), "{qsv}");
        assert!(!qsv.contains("AMF"), "{qsv}");
        assert!(!qsv.contains("AMD"), "{qsv}");
        assert!(!qsv.contains("NVIDIA"), "{qsv}");
        #[cfg(target_os = "linux")]
        assert_eq!(native_444_refusal("software", 0), None);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(native_444_refusal("videotoolbox", 1), None);
            assert!(native_444_refusal("videotoolbox", 0).is_some());
        }
        assert_eq!(native_444_refusal("nvenc", 0), None);
        assert!(native_444_refusal("nvenc", 2).unwrap().contains("NVENC"));
        assert!(native_444_refusal("amf", 0).unwrap().contains("AMD"));
    }

    #[test]
    fn pass_pyrowave_probe_defers_when_session_is_not_idle_and_yields_mid_probe() {
        static CALLS: AtomicU32 = AtomicU32::new(0);
        fn probe(_: &Config, stop: &dyn Fn() -> bool) -> Result<u32> {
            CALLS.fetch_add(1, Ordering::AcqRel);
            if stop() {
                return Err(Interrupted.into());
            }
            Ok(PYROWAVE)
        }

        let f = Fixture::new();
        let config = f.host.config.read().unwrap().clone();
        let client = f.client(u32::MAX);
        let session = f.session(client, Role::Stream);

        let (flags, retry) = f.host.pass_pyrowave_probe(&config, 0, true, probe);
        assert_eq!((flags, retry), (0, Some(Duration::from_secs(5))));
        assert_eq!(CALLS.load(Ordering::Acquire), 0);

        // A launch that has no session yet comes first too.
        let sessions = std::mem::take(&mut f.host.sessions.lock().unwrap().active);
        let launch = f.host.launch_transition.lock().unwrap();
        let (flags, retry) = f.host.pass_pyrowave_probe(&config, 0, true, probe);
        assert_eq!((flags, retry), (0, Some(Duration::from_secs(5))));
        assert_eq!(CALLS.load(Ordering::Acquire), 0);
        drop(launch);
        f.host.sessions.lock().unwrap().active = sessions;

        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .remove(&session.launch.id);
        let (flags, retry) = f.host.pass_pyrowave_probe(&config, 0, true, probe);
        assert_eq!((flags, retry), (PYROWAVE, None));
        assert_eq!(CALLS.load(Ordering::Acquire), 1);
    }

    #[test]
    fn pass_pyrowave_probe_serializes_with_optional_probe_mutex() {
        static ENTERED: AtomicBool = AtomicBool::new(false);
        fn probe(_: &Config, _: &dyn Fn() -> bool) -> Result<u32> {
            ENTERED.store(true, Ordering::Release);
            Ok(PYROWAVE)
        }

        let f = Fixture::new();
        let config = f.host.config.read().unwrap().clone();
        let guard = f.host.optional_probe.lock().unwrap();
        let host = f.host.clone();
        let worker = std::thread::spawn(move || host.pass_pyrowave_probe(&config, 0, true, probe));
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            !ENTERED.load(Ordering::Acquire),
            "PyroWave pass probe must wait on optional_probe"
        );
        drop(guard);
        assert_eq!(worker.join().unwrap(), (PYROWAVE, None));
        assert!(ENTERED.load(Ordering::Acquire));
    }
}
