//! The stream thread: display preparation, capture admission and pacing, encoding,
//! encoder recovery and the inline video send.
mod run;
mod setup;
mod shown_display;
mod teardown;
use super::*;
use butterpollo_media_policy::{display_swap_chain::Event, reconfigure::Mode};
use butterpollo_session::session::EncoderFailure;
pub(super) use shown_display::ShownDisplay;

/// How soon the stream looks again when another thread held the running app.
const QUIT_SCAN_RETRY: Duration = Duration::from_millis(50);

/// Hand the program the stream's display shows (`pid`) to the running app, for
/// quitting it later. Only the stream of the client that launched the app:
/// another client's display shows its own programs; an app started from the
/// console has no owner. False, having waited for nothing, when another thread
/// holds the app: the stream thread never waits behind housekeeping. Whether
/// the program is a game a store client started takes the PC's process list,
/// read on a thread of its own with the app released.
pub(super) fn observe_foreground_game(h: &Shared, client: &str, program: &str, pid: u32) -> bool {
    let Some(mut current) = h.try_current_app() else {
        return false;
    };
    if let Some(app) = current.as_mut()
        && (app.owner.is_empty() || app.owner == client)
        && let Some(check) = app.observe_foreground(pid, program)
    {
        let host = h.clone();
        let started = thread::Builder::new()
            .name("foreground-game".into())
            .spawn(move || {
                let verdict = check.run();
                if let Some(app) = host.current_app.lock().unwrap().as_mut() {
                    app.finish_foreground(check, verdict);
                }
            });
        if let Err(error) = started {
            tracing::warn!(%error, pid, "the program in front was not checked; looking again");
            app.abandon_foreground();
        }
    }
    true
}

/// How often completed encoder output is collected while a frame is in flight
/// for polling-only encoders (those without an `output_event()`).
pub(super) const OUTPUT_POLL: Duration = Duration::from_micros(100);
/// Stall-watchdog bound for an encoder with an `output_event()` when waiting
/// for queue capacity: the event wakes the wait immediately on completion, and
/// this bound still lets `poll_full` detect a stalled encoder well within its
/// 250 ms limit without waking every 100 µs.
pub(super) const OUTPUT_EVENT_WATCHDOG: Duration = Duration::from_millis(5);

/// The next output poll while frames are in flight.
pub(super) fn next_output_poll(_encoder: Option<&impl EncoderOutput>, now: Instant) -> Instant {
    now + OUTPUT_POLL
}

/// The wait deadline and wake event for a pending encoder before `deadline`:
/// an encoder with an `output_event()` waits directly until `deadline` (waking
/// as soon as the event signals); a polling-only encoder bounds the wait to
/// [`next_output_poll`]. Calls `output_event()` at most once (NVENC and
/// PyroWave arm the event there).
pub(super) fn output_wait<E: EncoderOutput>(
    encoder: Option<&E>,
    now: Instant,
    deadline: Instant,
) -> (Instant, Option<&butterpollo_win_graphics::timing::Signal>) {
    if let Some(event) = encoder.and_then(EncoderOutput::output_event) {
        (deadline, Some(event))
    } else {
        (next_output_poll(encoder, now).min(deadline), None)
    }
}

/// Whether an output poll before `deadline` cannot overshoot it: only a poll
/// that can block (AMF's QueryOutput, for its 1 ms timeout) must leave room.
pub(super) fn poll_fits(
    encoder: Option<&impl EncoderOutput>,
    now: Instant,
    deadline: Instant,
) -> bool {
    encoder.is_none_or(|encoder| !encoder.poll_blocks())
        || encoder_backlog::query_fits(now, deadline)
}

/// After a poll that returned nothing while the encoder is full: an encoder
/// with an output event (AMF's output thread, NVENC's D3D12 fence, PyroWave)
/// sleeps on it with a 5 ms stall-watchdog bound. One whose poll waits in the
/// driver (AMF's QueryOutput) polls again at once; one whose poll returns at
/// once (NVENC without the fence) sleeps one output poll, as the waits with
/// room in the encoder do, where polling again at once spun a core at the
/// stream thread's priority for as long as the encoder stayed full. Nothing
/// waits once no frame is pending, such as after a device loss.
pub(super) fn wait_for_output(
    timer: &butterpollo_win_graphics::timing::Timer,
    recovery: &EncoderRecovery,
    encoder: Option<&impl EncoderOutput>,
) -> Result<()> {
    let Some(encoder) = encoder.filter(|encoder| recovery.pending(*encoder)) else {
        return Ok(());
    };
    if let Some(event) = encoder.output_event() {
        timer.until_or_event(Instant::now() + OUTPUT_EVENT_WATCHDOG, Some(event))?;
    } else if !encoder.poll_blocks() {
        timer.until(Instant::now() + OUTPUT_POLL);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum AdmissionWait {
    Grid,
    Capture,
    FreshRate,
    Repeat,
    Encoder,
    Sender,
}

/// TRACE-only elapsed time in admission branches, including any output polling
/// and sending they perform. One aggregate per claim avoids logging every poll.
#[derive(Default)]
struct AdmissionTrace {
    elapsed: [Duration; 6],
    passes: [u32; 6],
}

impl AdmissionTrace {
    fn measure<T>(trace: &mut Option<Self>, reason: AdmissionWait, run: impl FnOnce() -> T) -> T {
        let started = trace.as_ref().map(|_| Instant::now());
        let result = run();
        if let (Some(trace), Some(started)) = (trace, started) {
            let index = reason as usize;
            trace.elapsed[index] += started.elapsed();
            trace.passes[index] = trace.passes[index].saturating_add(1);
        }
        result
    }
    fn micros(&self, reason: AdmissionWait) -> u64 {
        self.elapsed[reason as usize]
            .as_micros()
            .min(u128::from(u64::MAX)) as u64
    }
}

/// How long an encoder that fails mid-stream is recreated before the session
/// gives up: a GPU busy with a game or a driver reset costs frames, not the
/// stream. Moonlight keeps waiting with a frozen picture meanwhile.
pub(super) const ENCODER_RECOVERY: Duration = Duration::from_secs(20);

/// How soon a stream looks again whether its graphics card answers.
pub(super) const HELD_WAIT: Duration = Duration::from_millis(20);

/// What a player reads when the stream ends because the graphics card hangs, in Nightjar and in
/// the console. Moonlight says that something went wrong on the PC.
pub(super) const CARD_HUNG_END: &str = "The PC's graphics driver stopped responding, so Rubylight ended the stream. Restart the game, or the PC if it happens again.";

/// Ends a stream whose graphics card has answered nothing for too long, from the stall watch's
/// thread: the stream's own may be kept in the driver. The control stream tells the device at
/// once, whatever the teardown still waits for.
pub(super) fn end_on_hung_card(s: &Session, shown: &ShownDisplay) {
    if s.stopping() {
        return;
    }
    shown.report(Event::EncoderStopped);
    s.launch
        .warnings
        .set("stream_failure", format!("Stream ended: {CARD_HUNG_END}"));
    s.fail(CARD_HUNG_END);
}

/// Two encoder failures this close together, while compute was converting,
/// move the session's conversion to the graphics queue.
pub(super) const COMPUTE_FAILURE_WINDOW: Duration = Duration::from_secs(60);
/// A session converting on the graphics queue after failures tries compute
/// again once this long has passed without an encoder failure.
pub(super) const COMPUTE_RETRY_QUIET: Duration = Duration::from_secs(5 * 60);

/// Whether encoder failures have moved a session's colour conversion from the
/// compute queue to the graphics queue. Some drivers accept the compute path
/// at creation and fail on it later, every time; a single failure (a game
/// holding the GPU, a driver reset) must not cost the session the slower
/// path, 6-9 ms a frame beside a GPU-bound game. Only failures while compute
/// was converting count, two within [`COMPUTE_FAILURE_WINDOW`] move it, and
/// [`COMPUTE_RETRY_QUIET`] without a failure moves it back. NVENC's D3D12 path
/// is the unverified one: a creation fallback keeps the graphics queue for the
/// session, and a running D3D12 failure demotes stickily on its second failure
/// in the window rather than stalling twice every retry window.
#[derive(Debug, Default)]
pub(super) struct ComputeDemotion {
    /// The last failure that counted against compute and has no pair yet.
    last_failure: Option<Instant>,
    /// While on the graphics queue: the move or the last failure since.
    quiet_since: Option<Instant>,
    /// No retry for the rest of this session.
    sticky: bool,
}

impl ComputeDemotion {
    pub(super) fn demoted(&self) -> bool {
        self.quiet_since.is_some()
    }
    /// Whether the demotion lasts for the rest of the session.
    pub(super) fn sticky(&self) -> bool {
        self.sticky
    }
    /// Keep the graphics queue for the rest of the session without another
    /// failure: used when NVENC's D3D12 attempt already fell back at creation.
    pub(super) fn demote_sticky(&mut self, at: Instant) {
        self.last_failure = None;
        self.quiet_since = Some(at);
        self.sticky = true;
    }
    /// An encoder failure at `at`, `on_compute` when the failing encoder
    /// converted on a compute queue. `sticky` keeps the graphics queue for the
    /// session. True when it moves the session to the graphics queue.
    pub(super) fn failed(&mut self, at: Instant, on_compute: bool, sticky: bool) -> bool {
        if let Some(quiet) = self.quiet_since.as_mut() {
            *quiet = (*quiet).max(at);
            return false;
        }
        if !on_compute {
            return false;
        }
        match self.last_failure.replace(at) {
            Some(previous) if at.saturating_duration_since(previous) <= COMPUTE_FAILURE_WINDOW => {
                self.last_failure = None;
                self.quiet_since = Some(at);
                self.sticky = sticky;
                true
            }
            _ => false,
        }
    }
    /// True once, when a session on the graphics queue has gone
    /// [`COMPUTE_RETRY_QUIET`] without a failure and may convert on compute
    /// again.
    pub(super) fn retry_due(&mut self, now: Instant) -> bool {
        if self.sticky {
            return false;
        }
        match self.quiet_since {
            Some(since) if now.saturating_duration_since(since) >= COMPUTE_RETRY_QUIET => {
                self.quiet_since = None;
                true
            }
            _ => false,
        }
    }
}

/// Encoder failure events already counted towards [`ComputeDemotion`], by
/// [`EncoderRecovery::failure_epoch`], and the events that were GPU resets or
/// device losses. A rebuild can run more than once for one failure; only a new
/// event counts.
#[derive(Debug, Default)]
pub(super) struct CountedFailures {
    counted: Option<u64>,
    device_loss: Option<u64>,
}

impl CountedFailures {
    /// `epoch` was a GPU reset or device loss, which is not the compute path's
    /// fault and never counts.
    pub(super) fn device_loss(&mut self, epoch: u64) {
        self.device_loss = Some(epoch);
    }

    /// True once per failure event, unless it was a device loss.
    pub(super) fn counts(&mut self, epoch: u64) -> bool {
        if self.counted == Some(epoch) || self.device_loss == Some(epoch) {
            return false;
        }
        self.counted = Some(epoch);
        true
    }
}

/// Count a rebuild's encoder failure against `demotion`: only a new failure
/// event counts, so repeated rebuilds for one failure cannot demote early.
pub(super) fn count_rebuild_failure(
    recovery: &EncoderRecovery,
    counted: &mut CountedFailures,
    demotion: &mut ComputeDemotion,
    at: Instant,
    on_compute: bool,
    sticky: bool,
) -> bool {
    recovery.failing.is_some()
        && counted.counts(recovery.failure_epoch)
        && demotion.failed(at, on_compute, sticky)
}

pub(super) fn encoder_progress(
    failing: &mut Option<Instant>,
    produced_frame: bool,
    now: Instant,
) -> Result<()> {
    if produced_frame {
        if let Some(since) = *failing {
            tracing::info!(
                recovery_ms = now.duration_since(since).as_millis(),
                "encoder output resumed"
            );
        }
        *failing = None;
    } else if failing.is_some_and(|since| now.duration_since(since) >= ENCODER_RECOVERY) {
        return Err(EncoderFailure("the encoder did not produce a frame during recovery").into());
    }
    Ok(())
}

// Keep recovery testable without constructing a GPU or an AMF runtime.
pub(super) trait EncoderOutput {
    fn poll(&mut self) -> Result<Vec<butterpollo_win_graphics::encoder::Encoded>>;
    fn pending(&self) -> bool;
    fn backlog(&self) -> usize;
    fn backlog_limit(&self) -> usize;
    fn log_stall(&self);
    fn input_pending(&self) -> bool {
        false
    }
    fn device_removed(&self) -> Option<DeviceLost> {
        None
    }
    /// An event that ends a wait for output, armed by this call.
    fn output_event(&self) -> Option<&butterpollo_win_graphics::timing::Signal> {
        None
    }
    /// An empty poll made progress and needs another output wake.
    fn output_held(&self) -> bool {
        false
    }
    /// A poll can wait in the driver.
    fn poll_blocks(&self) -> bool {
        true
    }
    /// Whether NVENC fell back from its D3D12 compute path to the graphics queue.
    fn compute_fell_back(&self) -> bool {
        false
    }
}

impl EncoderOutput for Encoder {
    fn poll(&mut self) -> Result<Vec<butterpollo_win_graphics::encoder::Encoded>> {
        self.poll()
    }
    fn pending(&self) -> bool {
        self.pending()
    }
    fn backlog(&self) -> usize {
        self.backlog()
    }
    fn backlog_limit(&self) -> usize {
        self.backlog_limit()
    }
    fn log_stall(&self) {
        self.log_stall();
    }
    fn input_pending(&self) -> bool {
        self.input_pending()
    }
    fn device_removed(&self) -> Option<DeviceLost> {
        self.device_removed()
    }
    fn output_event(&self) -> Option<&butterpollo_win_graphics::timing::Signal> {
        self.output_event()
    }
    fn output_held(&self) -> bool {
        self.output_held()
    }
    fn poll_blocks(&self) -> bool {
        self.poll_blocks()
    }
    fn compute_fell_back(&self) -> bool {
        self.compute_fell_back()
    }
}

/// How many encoders a mode the client asked for gets to return a picture. One alone can miss its
/// limit under a game that fills the card, and only the third converts on the graphics queue
/// ([`ComputeDemotion`]).
const SWITCH_ENCODERS: u32 = 3;

/// A mode the client asked for whose first picture has not come out yet. An encoder that takes a
/// picture may still never return one, so the stream keeps the mode that worked until then.
pub(super) struct Switching {
    from: Mode,
    since: Instant,
    /// The encoder is made for the new mode and has not stopped: its pictures and its stop count,
    /// those of the one before it do not.
    made: bool,
    /// The first picture came out.
    runs: bool,
    /// Encoders that stopped before that, and what the last one said.
    stops: u32,
    error: Option<anyhow::Error>,
}

#[derive(Default)]
pub(super) struct EncoderRecovery {
    pub(super) switching: Option<Switching>,
    pub(super) failing: Option<Instant>,
    /// Counts failure events, not rebuilds: a sequence that fails, rebuilds
    /// and fails again has two epochs even though `failing` never cleared.
    pub(super) failure_epoch: u64,
    pub(super) full_backlog: Option<encoder_backlog::StallTimer>,
    pub(super) recreations: u32,
    /// Encoding failed again before a picture came out: the next encoder waits its turn.
    pub(super) failed_again: bool,
    pub(super) device_loss: Option<DeviceLost>,
    /// Latch set when a failed or device-lost encoder had already fallen back
    /// from NVENC's D3D12 compute path before `*encoder = None` dropped it.
    pub(super) compute_fell_back: bool,
    pub(super) progress: Option<Arc<crate::stall_watch::Progress>>,
    /// The virtual display that a lost card and an encoder that stopped are reported for.
    pub(super) shown: Arc<ShownDisplay>,
    /// Since when the encoder is left alone: it stopped or has to be replaced, and the graphics
    /// card answers nothing. Closing it now would keep this thread in the driver, 50 s on an
    /// RX 7900 XT, where the card may answer again after 10.
    pub(super) held: Option<Instant>,
    /// TRACE only: when each output poll since the last claim began and
    /// ended ([`QueryTrace`]).
    pub(super) queries: Option<Vec<(Instant, Instant)>>,
    #[cfg(any(debug_assertions, test))]
    pub(super) stall: crate::soak_fault::EncoderStall,
}

/// TRACE only: output polls between two claims, and whether the claimed
/// picture was published while one blocked (AMF's QueryOutput waits up to
/// its timeout), with how long it then waited for the poll to end.
#[derive(Debug, Default, PartialEq)]
pub(super) struct QueryTrace {
    pub(super) queries: usize,
    pub(super) query_us: u64,
    pub(super) published_in_query: bool,
    pub(super) held_us: u64,
}

impl QueryTrace {
    pub(super) fn new(queries: &[(Instant, Instant)], published: Instant) -> Self {
        let micros = |d: Duration| d.as_micros().min(u128::from(u64::MAX)) as u64;
        let mut trace = Self {
            queries: queries.len(),
            ..Self::default()
        };
        for &(start, end) in queries {
            trace.query_us += micros(end.saturating_duration_since(start));
            if start <= published && published < end {
                trace.published_in_query = true;
                trace.held_us = trace.held_us.max(micros(end - published));
            }
        }
        trace
    }
}

/// Polls kept for one claim's trace; a stall without claims stops here.
const TRACED_QUERIES: usize = 1024;

impl EncoderRecovery {
    /// Record one encoder failure at `now`, starting the recovery episode if
    /// this is its first failure. Returns the episode's start; the epoch
    /// increments for every failure event.
    pub(super) fn record_failure(&mut self, now: Instant) -> Instant {
        let since = *self.failing.get_or_insert(now);
        self.failure_epoch = self.failure_epoch.wrapping_add(1);
        since
    }
    /// The stream takes a mode the client asked for. One after another without a picture in
    /// between, the first one's `from` is the mode that worked.
    pub(super) fn switch(&mut self, from: Mode, now: Instant) {
        let (from, since) = match self.switching.take() {
            Some(unfinished) => (unfinished.from, unfinished.since),
            None => (from, now),
        };
        self.switching = Some(Switching {
            from,
            since,
            made: false,
            runs: false,
            stops: 0,
            error: None,
        });
    }
    pub(super) fn switching(&self) -> bool {
        self.switching.is_some()
    }
    /// The mode before a switch whose first picture came out, and when the switch began; once.
    pub(super) fn switched(&mut self) -> Option<(Mode, Instant)> {
        let done = self.switching.take_if(|switching| switching.runs)?;
        Some((done.from, done.since))
    }
    /// The mode to go back to when an encoder cannot be made for the new one, or refuses its first
    /// picture.
    pub(super) fn switch_refused(&mut self) -> Option<Mode> {
        self.switching.take().map(|switching| switching.from)
    }
    /// The mode to go back to, and why, once [`SWITCH_ENCODERS`] returned nothing at the new one.
    pub(super) fn switch_failed(&mut self) -> Option<(Mode, anyhow::Error)> {
        let failed = self
            .switching
            .take_if(|switching| switching.stops >= SWITCH_ENCODERS)?;
        Some((failed.from, failed.error?))
    }
    /// The encoder failed or went silent, and another one is made.
    pub(super) fn stopped(&mut self, error: anyhow::Error) {
        if let Some(switching) = self.switching.as_mut().filter(|s| s.made && !s.runs) {
            switching.made = false;
            switching.stops += 1;
            switching.error = Some(error);
        }
    }
    /// Consumes the latched NVENC compute-fallback flag captured before a
    /// failing or device-lost encoder was dropped.
    pub(super) fn take_compute_fell_back(&mut self) -> bool {
        std::mem::take(&mut self.compute_fell_back)
    }
    /// The device loss for the capture to recover from, within its own deadline
    /// ([`device_recovery::TIMEOUT`]). The encoder's budget begins with the next encoder's
    /// first failure: counted from the loss, a GPU that took longer than
    /// [`ENCODER_RECOVERY`] to come back had its new encoder ended before its first frame.
    pub(super) fn take_device_loss(&mut self) -> Option<DeviceLost> {
        let loss = self.device_loss.take()?;
        // The capture may open again, or the display driver end, before the capture's own check.
        self.shown.report(Event::DeviceLost);
        self.failing = None;
        self.card_reset();
        Some(loss)
    }
    /// Windows has reset the graphics card: no hang is left to wait for.
    pub(super) fn card_reset(&mut self) {
        self.held = None;
        if let Some(progress) = &self.progress {
            progress.card_lost();
        }
    }
    fn card_silent(&self) -> bool {
        self.progress
            .as_ref()
            .is_some_and(|progress| progress.card_silent())
    }
    /// Whether the encoder is left alone at `now`. Once the card answers again it has the time of
    /// any other encoder to return its pictures.
    fn holds(&mut self, now: Instant) -> bool {
        let Some(since) = self.held else {
            return false;
        };
        if self.card_silent() {
            return true;
        }
        self.held = None;
        self.full_backlog = None;
        tracing::warn!(
            held_ms = now.duration_since(since).as_millis() as u64,
            "the graphics card answers again; the stream goes on with its encoder"
        );
        false
    }
    fn hold(&mut self, now: Instant) {
        if self.held.is_none() {
            self.held = Some(now);
            self.shown.report(Event::EncoderStopped);
            tracing::warn!(
                "the graphics card answers nothing; the stream's encoder is left alone until it does"
            );
        }
    }
    /// Whether an encoder that stopped, or has to be closed or made anew, waits at `now` because
    /// the graphics card answers nothing. `lost` asks whether Windows has taken the stream's
    /// device away: that ends the wait, and the recovery from it begins.
    pub(super) fn waits_for_card(
        &mut self,
        lost: impl FnOnce() -> Option<DeviceLost>,
        now: Instant,
    ) -> bool {
        if !self.card_silent() {
            self.holds(now);
            return false;
        }
        if let Some(loss) = lost() {
            self.device_loss = Some(loss);
            self.record_failure(now);
        } else {
            self.hold(now);
        }
        true
    }
    pub(super) fn pending(&self, encoder: &impl EncoderOutput) -> bool {
        if self.device_loss.is_some() || self.held.is_some() {
            return false;
        }
        #[cfg(any(debug_assertions, test))]
        if !self.stall.held.is_empty() {
            return true;
        }
        encoder.pending()
    }
    pub(super) fn backlog(&self, encoder: &impl EncoderOutput) -> usize {
        let backlog = encoder.backlog();
        #[cfg(any(debug_assertions, test))]
        let backlog = backlog + self.stall.held.len();
        backlog
    }
    pub(super) fn output(
        &mut self,
        output: Vec<butterpollo_win_graphics::encoder::Encoded>,
        now: impl Fn() -> Instant,
    ) -> Result<Vec<butterpollo_win_graphics::encoder::Encoded>> {
        #[cfg(any(debug_assertions, test))]
        let output = self.stall.output(output, now())?;
        // A capture or repeat wait can collect the next frame before
        // poll_full runs again. Any output ends the previous stall.
        if !output.is_empty() {
            self.full_backlog = None;
            if let Some(switching) = &mut self.switching {
                switching.runs |= switching.made
                    && output.iter().any(|frame| {
                        frame.idr
                            && !frame.bytes.is_empty()
                            && frame.unit == butterpollo_win_graphics::encoder::Unit::Whole
                    });
            }
        }
        encoder_progress(&mut self.failing, !output.is_empty(), now())?;
        Ok(output)
    }
    /// A recreated codec cannot send pictures retained from its predecessor.
    pub(super) fn recreated(&mut self, session: &Session) {
        #[cfg(any(debug_assertions, test))]
        self.stall.held.clear();
        if let Some(switching) = &mut self.switching {
            switching.made = true;
        }
        session.request_host_keyframe();
    }
    /// Output the encoder has finished. Only failures lasting the recovery
    /// budget end the stream; the next frame recreates a dropped encoder.
    pub(super) fn collect(
        &mut self,
        encoder: &mut Option<impl EncoderOutput>,
        warnings: &butterpollo_session::session::Warnings,
        now: impl Fn() -> Instant,
    ) -> Result<Vec<butterpollo_win_graphics::encoder::Encoded>> {
        if self.holds(now()) {
            return Ok(vec![]);
        }
        let Some(active) = encoder.as_mut() else {
            return Ok(vec![]);
        };
        if let Some(progress) = &self.progress {
            progress.mark(crate::stall_watch::Phase::Output);
        }
        let started = self.queries.as_ref().map(|_| Instant::now());
        let polled = active.poll();
        if let (Some(queries), Some(started)) = (self.queries.as_mut(), started)
            && queries.len() < TRACED_QUERIES
        {
            queries.push((started, Instant::now()));
        }
        match polled {
            Ok(output) => self.output(output, now),
            Err(error) => {
                self.compute_fell_back |= active.compute_fell_back();
                if let Some(loss) = active
                    .device_removed()
                    .or_else(|| DeviceLost::from_error(&error))
                {
                    self.device_loss = Some(loss);
                    self.record_failure(now());
                    return Ok(vec![]);
                }
                if self.card_silent() {
                    self.hold(now());
                    return Ok(vec![]);
                }
                self.failed_again = self.failing.is_some();
                let since = self.record_failure(now());
                if now().duration_since(since) >= ENCODER_RECOVERY {
                    return Err(error.context(EncoderFailure("the encoder kept failing")));
                }
                warnings.set("encoder_recovery", format!("Encoder output failed ({error:#}); recreating the same encoder while the picture freezes. Lower game GPU load or update the graphics driver if this repeats."));
                active.log_stall();
                *encoder = None;
                self.stopped(error);
                Ok(vec![])
            }
        }
    }
    pub(super) fn poll_full(
        &mut self,
        encoder: &mut Option<impl EncoderOutput>,
        warnings: &butterpollo_session::session::Warnings,
        now: impl Fn() -> Instant,
    ) -> Result<Option<Vec<butterpollo_win_graphics::encoder::Encoded>>> {
        if self.failing.is_none() {
            self.recreations = 0;
        }
        self.holds(now());
        let mut timer = self
            .full_backlog
            .take()
            .unwrap_or_else(|| encoder_backlog::StallTimer::new(now()));
        // The host can be descheduled while the GPU finishes its work. Poll
        // before declaring a stall, or a late wake destroys healthy output
        // and unnecessarily restarts the encoder.
        let output = self.collect(encoder, warnings, &now)?;
        if !output.is_empty() {
            return Ok(Some(output));
        }
        // collect can have dropped a failed encoder or requested device
        // recovery. Let the session handle that before looking for a stall.
        let Some(active) = encoder.as_ref().filter(|_| self.device_loss.is_none()) else {
            return Ok(None);
        };
        let at = now();
        // A removed device can never complete its conversion. Keep its
        // recovery ahead of any allowance for waiting on that fence.
        if timer.elapsed(at)
            >= butterpollo_media_policy::stream_policy::encoder_stall_limit(self.recreations)
            && let Some(loss) = active.device_removed()
        {
            self.compute_fell_back |= active.compute_fell_back();
            self.device_loss = Some(loss);
            self.record_failure(at);
            return Ok(None);
        }
        if timer.expired(at, self.recreations, || active.input_pending()) {
            if self.card_silent() {
                active.log_stall();
                self.hold(at);
                return Ok(Some(output));
            }
            self.compute_fell_back |= active.compute_fell_back();
            let since = self.record_failure(now());
            if now().duration_since(since) >= ENCODER_RECOVERY {
                return Err(EncoderFailure("the encoder stopped returning frames").into());
            }
            let wait_ms = timer.elapsed(at).as_millis();
            warnings.set("encoder_recovery", format!("The encoder returned no frame for {wait_ms} ms; recreating the same encoder while the picture freezes. Lower game GPU load or update the graphics driver if this repeats."));
            tracing::warn!(
                wait_ms,
                recreation = self.recreations + 1,
                recovery_ms = now().duration_since(since).as_millis(),
                "encoder stall recovery"
            );
            // A game that fills the card alone makes an encoder miss the first limit. A new one that
            // returns nothing either says more.
            if self.recreations > 0 {
                self.shown.report(Event::EncoderStopped);
            }
            active.log_stall();
            self.recreations += 1;
            *encoder = None;
            self.stopped(EncoderFailure("the encoder stopped returning frames").into());
            return Ok(None);
        }
        self.full_backlog = Some(timer);
        Ok(Some(output))
    }
}

/// How long after an AMF reference-invalidation recovery the session sends a
/// keyframe anyway, in case the client's decoder could not follow it.
const RFI_CONFIRM_KEYFRAME: Duration = Duration::from_secs(1);

/// Normalizes the observed source cadence for [`butterpollo_media_policy::phase_sync::PhaseSync`]
/// when arrival pacing captures a display whose refresh rate is at or below the stream rate
/// (for instance, a 120 Hz display streamed at 120 fps). Brief callback or compositor jitter on
/// a 1:1 display does not mean the display can deliver surplus frames, so unless captures show
/// sustained >25% tearing excess, keep phase lock standing aside instead of steering `±250 µs`.
fn effective_phase_source(
    period: Duration,
    picture: Option<Duration>,
    mean: Option<Duration>,
    display_hz: Option<u32>,
) -> (Option<Duration>, Option<Duration>) {
    let Some(hz) = display_hz.filter(|&hz| hz > 1) else {
        return (picture, mean);
    };
    let display_ns = 1_000_000_000u64 / u64::from(hz);
    let period_ns = period.as_nanos().min(u128::from(u64::MAX)) as u64;
    if display_ns.saturating_mul(64) < period_ns.saturating_mul(63) {
        return (picture, mean);
    }
    let tearing_surplus = match (picture, mean) {
        (Some(p), Some(m)) => {
            !p.is_zero() && m.as_nanos().saturating_mul(5) < u128::from(period_ns).saturating_mul(4)
        }
        _ => false,
    };
    if tearing_surplus {
        (picture, mean)
    } else {
        (Some(period), Some(period))
    }
}

/// The interval to the frame after one captured at `at` while the client sends phase
/// lock reports: its refresh with the phase correction. `None` otherwise, and then the
/// caller keeps its original pacing. `picture` and `mean` are the source's median and mean
/// interval between pictures while frames are claimed as they arrive, `None` on the host's
/// own grid.
fn phase_interval(
    s: &Session,
    at: Instant,
    period: Duration,
    picture: Option<Duration>,
    mean: Option<Duration>,
    display_hz: Option<u32>,
) -> Option<(Duration, Option<Duration>)> {
    let (source_picture, source_mean) = effective_phase_source(period, picture, mean, display_hz);
    let mut sync = s.phase_sync.lock().unwrap();
    sync.set_source(source_picture, source_mean, period);
    let interval = sync.interval(at, period);
    match sync.aside_changed() {
        Some(true) => tracing::info!(
            client = %s.launch.client.name,
            picture_ns = picture.map_or(0, |picture| picture.as_nanos() as u64),
            stream_period_ns = period.as_nanos() as u64,
            "phase lock stands aside: the source presents at the stream rate, so frames are claimed as they arrive instead of held"
        ),
        Some(false) => {
            tracing::info!(client = %s.launch.client.name, "phase lock steers frames again")
        }
        None => {}
    }
    let interval = interval?;
    if sync.log_due(at) {
        tracing::info!(
            client = %s.launch.client.name,
            interval_ns = interval.as_nanos() as u64,
            stream_period_ns = period.as_nanos() as u64,
            picture_ns = picture.map_or(0, |picture| picture.as_nanos() as u64),
            "phase lock applied"
        );
    }
    Some((interval, sync.step_interval()))
}

/// A switch the session loop refused or could not make: the stream keeps `from`, codes
/// `applied`, and a rate change the switch carried is answered with `reason`.
fn refuse_switch(
    s: &Session,
    from: butterpollo_media_policy::reconfigure::Mode,
    applied: butterpollo_media_policy::reconfigure::Mode,
    reason: butterpollo_media_policy::rate_change::Reason,
) {
    s.refuse_reconfigure(from, applied, reason);
}

/// What every phase of a session thread reads: the media sockets, the host and the session.
struct SessionThread<'a> {
    m: &'a Arc<Media>,
    h: &'a Shared,
    s: &'a Arc<Session>,
}

impl SessionThread<'_> {
    /// The stream's picture takes `size`: a co-op player's window follows it, and any
    /// other stream's display does. A switch calls this, and so does a refused switch
    /// going back to the size the stream had.
    fn follow_size(&self, prepared: &crate::display_session::Ready, size: (u32, u32)) {
        match self.s.launch.nucleus {
            Some(seat) => {
                if let Err(error) = crate::nucleus::resize(self.h, seat, size) {
                    tracing::warn!(client = %self.s.launch.client.name, error = %format!("{error:#}"), "co-op window resize refused");
                }
            }
            None => prepared.follow_shape(size),
        }
    }
}

/// As `powercfg /requests` shows it.
const GAME_AWAKE: &str = "A background game is played from a device";

/// The capture, display and encoder leases and COM, held by the session thread until its
/// teardown releases them in order. Fields are declared in the reverse of the order the
/// thread created them: a struct drops its fields in declaration order, so an unwind drops
/// them as it dropped the thread's locals, the encoder before the capture and display.
#[derive(Default)]
struct Leases {
    encoder: Option<Encoder>,
    latest: Option<Arc<Source>>,
    // Follows the app's window (`capture_window = window`) from before the first capture.
    // It goes after the capture: its end shows the display again, which a capture still
    // open would switch to just before it closes.
    app_window: Option<app_window::AppWindow>,
    privacy_curtain: Option<crate::privacy_curtain::StreamCurtainGuard>,
    stream_preparation: Option<crate::display_session::StreamPreparation>,
    // Keep GPU scheduling priority, MMCSS and process priority elevated until the
    // encoder, capture and display leases finish tearing down; dropping them earlier
    // lowers GPU scheduling priority while D3D12/NVENC teardown is still in flight.
    streaming: Option<butterpollo_win_graphics::timing::StreamingScope>,
    // Keeps the console display on for the whole stream (issue #117), released on
    // every way out; Windows ends it too if the process exits or crashes.
    display_power: Option<butterpollo_win_io::wake::PowerRequest>,
    // The same for the stream of a background game, whose PC needs no display.
    awake: Option<Box<dyn Send>>,
    priority: Option<Priority>,
    com: Option<ComGuard>,
}

/// The session thread's workers and records, released at teardown before its [`Leases`].
/// Fields in the reverse of the order the thread created them, as in [`Leases`].
struct Workers {
    // A co-op player's stream ends with its Nucleus Co-op session.
    coop_watch: Option<crate::nucleus::Watch>,
    #[cfg(any(test, feature = "test-support"))]
    fixture_preparation: Option<
        Box<
            dyn butterpollo_session::session::Preparation<crate::display_session::StreamPreparation>,
        >,
    >,
    // Ends the host-side timing record's writer, which writes its footer, on every
    // way out of the stream.
    timing_record: crate::timing_record::Detach,
    keyframe_loss_memory: Option<crate::state::loss_memory::Guard>,
    wifi_pace_memory: Option<crate::state::pace_memory::Guard>,
    webrtc_sender: Option<Box<dyn crate::webrtc_bridge::WebRtcVideoSink>>,
    pyrowave_sender: Option<crate::pyrowave_send::Sender>,
    audio: Option<thread::JoinHandle<()>>,
    client_commands: Option<crate::process::ClientCommands>,
}

impl Workers {
    fn new(s: &Arc<Session>) -> Self {
        Workers {
            coop_watch: None,
            #[cfg(any(test, feature = "test-support"))]
            fixture_preparation: None,
            timing_record: crate::timing_record::Detach(s.clone()),
            keyframe_loss_memory: None,
            wifi_pace_memory: None,
            webrtc_sender: None,
            pyrowave_sender: None,
            audio: None,
            client_commands: None,
        }
    }
}

impl Media {
    pub(super) fn spawn_session(
        self: &Arc<Self>,
        h: &Shared,
        s: &Arc<Session>,
    ) -> std::io::Result<thread::JoinHandle<()>> {
        let m = self.clone();
        let worker_h = h.clone();
        let worker_s = s.clone();
        thread::Builder::new()
            .name("session".into())
            .spawn(move || {
                let h = worker_h;
                let s = worker_s;
                let session = SessionThread {
                    m: &m,
                    h: &h,
                    s: &s,
                };
                tracing::info!(client=%s.launch.client.name,"CLIENT CONNECTED");
                session.record_last_seen();
                let mut leases = Leases::default();
                let mut workers = Workers::new(&s);
                // Release builds set `panic = "abort"` (Cargo.toml): a panic there ends the host
                // process, and the service supervisor starts it again, so this catch and the
                // poison recovery in the teardown run only in unwinding builds (tests, debug).
                // A panic ends the session like any failure: the teardown below releases its
                // workers, leases and registration, which an unwind past it would leave in
                // `h.sessions` with the control and audio threads still running.
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                    // A background game in its own Windows session. It never gets
                    // as far as a display, a capture or the PC's sound.
                    if s.launch.isolated {
                        leases.priority = Some(Priority::input());
                        let games = h
                            .background_games
                            .get()
                            .context(butterpollo_session::workstation::game::refusal::Refusal::NotReady)?;
                        configure_video_fec(&s, &effective_config(&h, &s.launch)?)?;
                        // Windows sees nobody at the PC while a device plays, as its
                        // controller counts only in the game's own session.
                        leases.awake = (h.wake.power().hold_awake(GAME_AWAKE))
                            .inspect_err(|error| {
                                tracing::warn!(%error, "this PC may fall asleep during the background game");
                            })
                            .ok();
                        return games.stream(&m, &s);
                    }
                    workers.coop_watch = crate::nucleus::Watch::start(&h, &s)?;
                    #[cfg(any(test, feature = "test-support"))]
                    if let Some(fixture) = h.reconnect_fixture() {
                        workers.fixture_preparation = s.launch.preparation.lock().unwrap().take();
                        return fixture.stream(&m, &h, &s);
                    }
                    if s.launch.mic_only() {
                        let _process_priority =
                            butterpollo_win_graphics::timing::ProcessPriorityScope::enter();
                        session.wait_mic_only();
                        return Ok(());
                    }
                    leases.com = Some(ComGuard::new()?);
                    // This session thread drives the encode loop for the
                    // stream's life, so it keeps the MMCSS boost `input`
                    // preserves (18) instead of the cancelled one `new`
                    // leaves (14); without MMCSS both raise the same way.
                    leases.priority = Some(Priority::input());
                    let timeline = &s.launch.timeline;
                    leases.display_power = timeline.step("display power", stream_display_power);
                    leases.streaming = Some(timeline.step("priorities", || {
                        crate::win_bridge::enter_streaming_scope()
                    }));
                    let configured = timeline.step("settings", || session.configure(&mut workers));
                    let Some(config) = configured? else {
                        return Ok(());
                    };
                    let taken = timeline.step("stream display", || {
                        session.prepare_display(&config.c, &mut leases.stream_preparation)
                    });
                    let Some(display) = taken? else {
                        return Ok(());
                    };
                    leases.privacy_curtain = Some(timeline.step("curtain", || {
                        h.privacy_curtain.begin_stream(
                            s.launch.id.clone(),
                            &config.c,
                            Some(display.output.clone()),
                            &h.directory,
                        )
                    }));
                    leases.app_window = timeline.step("app window", || {
                        session.start_app_window(&config.c, &display.prepared)
                    })?;
                    let Some(capture) = session.start_capture(
                        &config.c,
                        &config.timer,
                        &display.prepared,
                        &mut leases.latest,
                        &mut leases.encoder,
                    )?
                    else {
                        return Ok(());
                    };
                    let started = session.start_media(&config.c, &display.prepared, &mut workers)?;
                    session.run(
                        &mut leases.encoder,
                        &workers,
                        config,
                        display,
                        capture,
                        started,
                    )
                }));
                let result = ran.unwrap_or_else(|panic| {
                    let what = panic_text(panic.as_ref());
                    tracing::error!(client=%s.launch.client.name, panic=%what, "session thread panicked; ending the session");
                    // A panic with the registry locked poisoned it for every later user,
                    // so a new session could not start.
                    h.sessions.clear_poison();
                    Err(anyhow::anyhow!("the stream thread panicked: {what}"))
                });
                session.teardown(result, workers, leases);
            })
    }
}

/// The display-required power request a video stream holds; a refusal is
/// logged and the stream goes on.
fn stream_display_power() -> Option<butterpollo_win_io::wake::PowerRequest> {
    // In a Remote Desktop (non-console) session the physical monitor belongs to the console
    // user: a display-required request from this process would hold it on for the whole
    // stream (#265). The console session's own streams keep the request as before.
    if !butterpollo_win_io::process::is_console_session_for_virtual_hid_quiet() {
        return None;
    }
    butterpollo_win_io::wake::PowerRequest::display_required("Rubylight is streaming this PC")
        .inspect_err(|error| {
            tracing::warn!(error = %format!("{error:#}"), "the console display may switch off during the stream");
        })
        .ok()
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[cfg(test)]
mod wait_tests;
