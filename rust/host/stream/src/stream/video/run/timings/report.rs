//! What follows from a stream's timings, on a thread of its own: the display's refresh and the
//! frame limit that follows it, the source-rate warning, and the 5 s `stream timings` line.
//!
//! The stream's thread did this between two pictures. Reading the display's mode asks Windows,
//! which can hold the caller while a display changes, and the line's 130 fields alone took 0.26 ms
//! (p50, 0.5 ms at most) on a gaming PC. The stream's thread now only hands over what it counted.
//! Should the thread die, the stream's own thread moves the frame limit again ([`Follower`]):
//! the warnings and the line stop, the limit does not.

use super::super::super::*;
use butterpollo_media_policy::pipeline_rates::PipelineRates;
use std::sync::{
    atomic::AtomicBool,
    mpsc::{Sender, channel},
};

/// What the stream's thread knows at a tick.
pub(super) struct Tick {
    /// The display the stream shows, and the one it was started with.
    pub(super) shown: String,
    pub(super) output: String,
    pub(super) backend: &'static str,
    pub(super) stream_mhz: u32,
    /// The five seconds that ended with this tick.
    pub(super) window: Option<Window>,
}

/// What the stream's thread counted in five seconds.
pub(super) struct Window {
    pub(super) at: Instant,
    pub(super) counts: butterpollo_media_policy::pipeline_rates::Counts,
    pub(super) enhancement: Option<butterpollo_media_policy::enhancement_cost::Cost>,
    pub(super) claims: Option<super::ClaimSamples>,
    pub(super) checks: crate::video_send::link_watch::CheckTimes,
    pub(super) link_lookup: Duration,
    pub(super) reencoded_cuts: u64,
    pub(super) keyframes_over_cap: u64,
    pub(super) keyframe_cap_scale: f64,
    pub(super) webrtc_simulated_losses: Option<u64>,
    pub(super) focus: Option<(
        Option<&'static str>,
        butterpollo_media_policy::encoder_focus::Stats,
    )>,
}

/// Reads the refresh rate of the display shown, else of the stream's own, in millihertz.
type ReadDisplay = dyn Fn(&str, &str) -> Option<u32> + Send + Sync;

fn display_mhz(shown: &str, output: &str) -> Option<u32> {
    butterpollo_win_display::display::mode(shown)
        .or_else(|_| butterpollo_win_display::display::mode(output))
        .ok()
        .map(|mode| mode.dmDisplayFrequency)
        .filter(|hz| *hz > 1)
        .map(|hz| hz.saturating_mul(1000))
}

/// The thread. It ends with the stream: a tick under way is waited for, so that none touches the
/// frame limit of the next stream.
pub(super) struct Reports {
    ticks: Option<Sender<Tick>>,
    busy: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// What the stream's thread needs to move the frame limit itself, once the thread is gone.
    spare: Spare,
}

enum Spare {
    Waiting(Shared, Arc<Session>, String, Arc<ReadDisplay>),
    Used(Box<Follower>),
}

impl Reports {
    pub(super) fn start(host: &Shared, session: &Arc<Session>, gpu_adapter: String) -> Self {
        Self::reading(host, session, gpu_adapter, Arc::new(display_mhz))
    }

    pub(super) fn reading(
        host: &Shared,
        session: &Arc<Session>,
        gpu_adapter: String,
        read_display: Arc<ReadDisplay>,
    ) -> Self {
        let mut reporter = Reporter {
            follower: Follower::new(host, session, gpu_adapter.clone(), read_display.clone()),
            input_window: Default::default(),
            source_rate: Default::default(),
            warned_virtual_display: false,
        };
        let (ticks, due) = channel();
        let busy = Arc::new(AtomicBool::new(false));
        let done = busy.clone();
        let thread = std::thread::Builder::new()
            .name("stream-timings".into())
            .spawn(move || {
                for tick in due {
                    reporter.tick(tick);
                    done.store(false, Ordering::Release);
                }
            })
            .inspect_err(|error| tracing::warn!(%error, "the stream's timings are not reported"))
            .ok();
        Self {
            ticks: Some(ticks),
            busy,
            thread,
            spare: Spare::Waiting(host.clone(), session.clone(), gpu_adapter, read_display),
        }
    }

    /// The last tick is still under way: the next one waits for it, with all it counts.
    /// A thread that is gone is never busy, so that the counts don't pile up for it.
    pub(super) fn busy(&self) -> bool {
        self.busy.load(Ordering::Acquire) && self.alive()
    }

    fn alive(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    pub(super) fn send(&mut self, tick: Tick) {
        if self.alive()
            && let Some(ticks) = &self.ticks
        {
            self.busy.store(true, Ordering::Release);
            // A thread that dies between the check and here loses one tick; the next finds it.
            let _ = ticks.send(tick);
            return;
        }
        if let Spare::Waiting(host, session, gpu_adapter, read_display) = &self.spare {
            tracing::warn!(
                client = %session.launch.client.name,
                "the thread that reports the stream's timings is gone; the stream's own thread follows the display's frame limit again"
            );
            let follower = Follower::new(host, session, gpu_adapter.clone(), read_display.clone());
            self.spare = Spare::Used(Box::new(follower));
        }
        if let Spare::Used(follower) = &mut self.spare {
            follower.tick(&tick);
        }
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        self.ticks = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The part of a tick that moves the frame limit.
struct Follower {
    host: Shared,
    session: Arc<Session>,
    gpu_adapter: String,
    read_display: Arc<ReadDisplay>,
    /// The longest read of the display since the last line.
    display_read: Duration,
    display_refresh_mhz: Option<u32>,
    pipeline_log: butterpollo_media_policy::pipeline_rates::Sampler,
}

/// What a tick found, for the warnings and the line.
struct Followed {
    display_mhz: Option<u32>,
    /// Of the five seconds that ended with the tick.
    pipeline: Option<PipelineRates>,
}

impl Follower {
    fn new(
        host: &Shared,
        session: &Arc<Session>,
        gpu_adapter: String,
        read_display: Arc<ReadDisplay>,
    ) -> Self {
        let mut pipeline_log = butterpollo_media_policy::pipeline_rates::Sampler::default();
        // Baseline the rate sampler at the instant the first window starts,
        // so the first timing window is the stream's first five seconds
        // instead of a start-up grace window; a slow game then warns after
        // three complete windows (15 s).
        let _ = pipeline_log.sample(
            Instant::now(),
            session.pipeline_counts(),
            Duration::from_secs(5),
        );
        Self {
            host: host.clone(),
            session: session.clone(),
            gpu_adapter,
            read_display,
            display_read: Duration::ZERO,
            display_refresh_mhz: None,
            pipeline_log,
        }
    }

    fn tick(&mut self, tick: &Tick) -> Followed {
        let session = self.session.clone();
        let s = &*session;
        // What the stream can show: its own rate, or the captured
        // display's where that is lower. A 60 Hz monitor streamed at 120 fps
        // presents 60 frames a second at best, so a source at 60 is not the
        // limit. The display's mode is read with each window (a virtual
        // display is retimed when the stream's is), and at every live tick
        // while a frame cap follows it, so a game's mode change takes the cap
        // off within 250 ms, not at the next window. A window target names
        // no display, so the display it is laid over is asked instead.
        let mut display_mhz = None;
        if butterpollo_win_io::limiter::display_read_due(
            tick.window.is_some(),
            butterpollo_win_io::limiter::following(),
        ) {
            let started = Instant::now();
            display_mhz = (self.read_display)(&tick.shown, &tick.output);
            self.display_read = self.display_read.max(started.elapsed());
            // A game in exclusive fullscreen sets the display to a
            // mode of its own, which nothing else in the log
            // shows. The automatic frame limit of a virtual
            // display counts on the refresh the host gave it, and
            // stands down while the game's is too slow for it.
            if let Some(now_mhz) = display_mhz {
                if let Some(was_mhz) = self.display_refresh_mhz.filter(|was| *was != now_mhz) {
                    tracing::warn!(
                        client = %s.launch.client.name,
                        from_hz = was_mhz / 1000,
                        to_hz = now_mhz / 1000,
                        stream_fps = tick.stream_mhz as f64 / 1000.,
                        "the stream's display changed its refresh rate; a game in exclusive fullscreen sets its own"
                    );
                }
                self.display_refresh_mhz = Some(now_mhz);
            }
            butterpollo_win_io::limiter::follow_display(
                display_mhz.map(butterpollo_media_policy::framegen::Rate),
            );
        }
        let gpu_busy = if butterpollo_win_io::limiter::queue_clamping() {
            crate::telemetry::poll_and_read_gpu_busy(
                &self.host,
                &s.launch.client.uuid,
                &self.gpu_adapter,
            )
        } else {
            crate::telemetry::clear_gpu_busy();
            None
        };
        // Pipeline frame rates since the last summary; the
        // sampler was baselined at stream start. The
        // source-rate warning is not a logging concern: it
        // feeds the console at every `min_log_level`, so it
        // samples and runs before the INFO-only timing line.
        let pipeline = tick.window.as_ref().and_then(|window| {
            self.pipeline_log
                .sample(window.at, window.counts, Duration::from_secs(5))
                .as_ref()
                .map(PipelineRates::from)
        });
        if let Some(source_mhz) = pipeline.as_ref().and_then(|r| r.source_mhz)
            && butterpollo_win_io::limiter::queue_clamping()
        {
            let card_full = tick.backend == "idd-push"
                && tick
                    .window
                    .as_ref()
                    .and_then(|w| w.counts.drawing)
                    .is_some_and(|d| d.card_full);
            tracing::debug!(
                target: "pacing",
                source_mhz,
                gpu_busy_percent = gpu_busy,
                card_full,
                "checking RTSS queue clamp"
            );
            butterpollo_win_io::limiter::follow_queue_clamp(source_mhz, gpu_busy, card_full);
        }
        Followed {
            display_mhz,
            pipeline,
        }
    }
}

struct Reporter {
    follower: Follower,
    input_window: butterpollo_input_policy::input_latency::InputLatency,
    source_rate: butterpollo_media_policy::pipeline_rates::SourceRate,
    warned_virtual_display: bool,
}

impl Reporter {
    fn tick(&mut self, tick: Tick) {
        let session = self.follower.session.clone();
        let s = &*session;
        let Followed {
            display_mhz,
            pipeline,
        } = self.follower.tick(&tick);
        let Some(window) = tick.window else {
            return;
        };
        let raw_source_mhz = pipeline.as_ref().and_then(|r| r.source_mhz);
        let capture_mhz = pipeline.as_ref().and_then(|r| r.capture_mhz);
        // What the stream can show: its own rate, or the
        // captured display's where that is lower (read above).
        // The source rate against what the stream can show. A
        // game below it is the limit that every per-stage
        // number hides. A new warning or a re-word writes one
        // WARN line; `SourceRate` limits re-words to one per
        // 60 s (`REWORD`).
        if let Some(change) =
            self.source_rate
                .window(window.at, tick.stream_mhz, display_mhz, raw_source_mhz)
        {
            use butterpollo_media_policy::pipeline_rates::{
                SourceRateWarning, below_message, virtual_display_limited,
            };
            match change {
                SourceRateWarning::Below {
                    source_mhz,
                    limit_mhz,
                } => {
                    // Blame `idd-push` only when `capture_fps` itself is low, not paired frames (< 2 ms).
                    let pushed = virtual_display_limited(
                        tick.backend == "idd-push",
                        capture_mhz,
                        display_mhz,
                        raw_source_mhz.unwrap_or(source_mhz),
                        limit_mhz,
                    );
                    self.warned_virtual_display = pushed;
                    let reason = if pushed {
                        "the virtual display capture is below the stream's frame rate"
                    } else {
                        "the game or desktop is the frame-rate limit"
                    };
                    tracing::warn!(
                        client = %s.launch.client.name,
                        source_fps = source_mhz / 1000,
                        capture_fps = capture_mhz.map(|mhz| mhz as f64 / 1000.),
                        stream_fps = tick.stream_mhz as f64 / 1000.,
                        display_fps = display_mhz.map(|mhz| mhz as f64 / 1000.),
                        capture = tick.backend,
                        "{reason}"
                    );
                    let message = below_message(
                        pushed,
                        crate::stream::launch_app(&self.follower.host, &s.launch).is_some(),
                        source_mhz,
                        limit_mhz,
                    );
                    s.launch.warnings.set("source_frame_rate", message);
                }
                SourceRateWarning::Cleared => {
                    s.launch.warnings.clear("source_frame_rate");
                    let msg = if std::mem::take(&mut self.warned_virtual_display) {
                        "the virtual display keeps up with the stream's frame rate again"
                    } else {
                        "the game or desktop keeps up with the stream's frame rate again"
                    };
                    tracing::info!(
                        client = %s.launch.client.name,
                        capture = tick.backend,
                        "{msg}"
                    );
                }
            }
        }
        let focus = window.focus;
        self.log_timings(window, pipeline.as_ref());
        if let Some((mode, stats)) = focus {
            tracing::info!(
                mode,
                maps = stats.maps,
                uniform = stats.uniform,
                stale = stats.stale,
                skipped_recovery = stats.skipped_recovery,
                qp_delta = stats.qp_delta,
                "encoder focus"
            );
        }
    }

    fn log_timings(
        &mut self,
        mut window: Window,
        pipeline: Option<&butterpollo_media_policy::pipeline_rates::PipelineRates>,
    ) {
        let Some(claims) = &mut window.claims else {
            return;
        };
        let s = &self.follower.session;
        // Sorted after the lock the sender records into is released.
        let (pictures, send_gaps) = {
            let mut performance = s.stats.performance.lock().unwrap();
            (
                performance.window(Instant::now()),
                performance.send_gaps.take(),
            )
        };
        let timing = pictures.snapshot();
        let drawing = window.counts.drawing;
        let drawing_ms = |us: fn(&butterpollo_media_policy::drawing_wait::Drawing) -> u32| {
            drawing.as_ref().map(|all| f64::from(us(all)) / 1000.)
        };
        let link = s.link_rate_snapshot();
        // Congestion control (`congestion_control`, or its shadow run): state,
        // and the queueing delay over this window, for `congestion_ab.py`.
        let cc = s.congestion_snapshot();
        let (cc_queue_p50, cc_queue_p95, cc_samples) = s.take_congestion_window();
        let cc_u64 = |key: &str| cc[key].as_u64();
        let ms = |key: &str| timing[key].as_f64().unwrap_or(0.);
        let input = self.input_window.take_from(&s.stats.input_latency);
        if s.timing_report.enabled()
            && let Some(q) = s.timing_report.recent.get()
        {
            let from_ms = |ms: f64| (ms * 1000.).round() as i64;
            let row = rubylight_native_api::timing_report::Second {
                input_p50_us: (input.passes != 0).then(|| from_ms(input.p50_ms)),
                input_p99_us: (input.passes != 0).then(|| from_ms(input.p99_ms)),
                applied: Some(input.passes as i64),
                queue_us: cc_queue_p95.map(from_ms),
                rtt_us: link["rtt_ms"].as_i64().filter(|v| *v > 0).map(|v| v * 1000),
                lost: timing["fec_missing_packets"].as_i64(),
                unrepaired: timing["fec_unrecoverable_frames"].as_i64(),
                limiter: if cc_u64("wanted_kbps").is_some() {
                    Some(1)
                } else if cc_u64("link_wanted_kbps").is_some() {
                    Some(2)
                } else {
                    None
                },
                ..Default::default()
            };
            let _ = q.force_push((window.at, row));
        }
        let stalls = s.stats.control_stalls.take();
        let fps_of =
            |pick: fn(&butterpollo_media_policy::pipeline_rates::PipelineRates) -> Option<u32>| {
                pipeline.and_then(pick).map(|mhz| f64::from(mhz) / 1000.)
            };
        let mut sorted = Vec::with_capacity(claims.ages.len());
        let mut split = |pick: fn(&(u64, u64)) -> u64| {
            sorted.clear();
            sorted.extend(claims.ages.iter().map(pick));
            sorted.sort_unstable();
            let mean = sorted.iter().sum::<u64>() as f64 / sorted.len().max(1) as f64 / 1000.;
            let p95 = sorted
                .get(sorted.len().saturating_sub(1) * 95 / 100)
                .copied()
                .unwrap_or(0) as f64
                / 1000.;
            (mean, p95)
        };
        let (detect_mean_ms, detect_p95_ms) = split(|age| age.0);
        let (claim_wait_mean_ms, claim_wait_p95_ms) = split(|age| age.1);
        claims.wgc_stamp_ages.sort_by(f64::total_cmp);
        let wgc_stamp_frames = claims.wgc_stamp_ages.len();
        let wgc_stamp_future_frames = claims
            .wgc_stamp_ages
            .iter()
            .filter(|age| **age < 0.)
            .count();
        let wgc_stamp_to_host_mean_ms = (wgc_stamp_frames > 0)
            .then(|| claims.wgc_stamp_ages.iter().sum::<f64>() / wgc_stamp_frames as f64);
        let wgc_stamp_to_host_p95_ms = claims
            .wgc_stamp_ages
            .get(wgc_stamp_frames.saturating_sub(1) * 95 / 100)
            .copied();
        // New pictures' stages over the last five seconds: mean/p95/p99 ms.
        let stage = |name: &str| {
            let ms = |key: &str| timing["stages"][name][key].as_f64().unwrap_or(0.);
            format!(
                "{:.2}/{:.2}/{:.2}",
                ms("mean_ms"),
                ms("p95_ms"),
                ms("p99_ms")
            )
        };
        let stage_frames = timing["stages"]["frames"].as_u64().unwrap_or(0);
        let encode_without_wait = drawing.and_then(|all| {
            let mean = |name: &str| timing["stages"][name]["mean_ms"].as_f64().unwrap_or(0.);
            let encoding = ["convert", "encode_hw", "collect"].map(mean).iter().sum();
            all.encoding_ms(encoding, stage_frames)
        });
        // How old the newest capture is when the stream takes it: p50/p95/p99 ms.
        let age = |name: &str| {
            let ms = |key: &str| timing["stages"][name][key].as_f64().unwrap_or(0.);
            format!(
                "{:.2}/{:.2}/{:.2}",
                ms("p50_ms"),
                ms("p95_ms"),
                ms("p99_ms")
            )
        };
        tracing::info!(
            fps = ms("fps"),
            source_fps = fps_of(|r| r.source_mhz),
            capture_fps = fps_of(|r| r.capture_mhz),
            submit_fps = fps_of(|r| r.submit_mhz),
            output_fps = fps_of(|r| r.output_mhz),
            repeat_fps = fps_of(|r| r.repeat_mhz),
            host_mean_ms = ms("host_processing_mean_ms"),
            host_p95_ms = ms("host_processing_p95_ms"),
            host_p99_ms = ms("host_processing_p99_ms"),
            host_max_ms = ms("host_processing_max_ms"),
            encode_mean_ms = ms("encode_mean_ms"),
            encode_p95_ms = ms("encode_p95_ms"),
            encode_p99_ms = ms("encode_p99_ms"),
            frame_age_mean_ms = ms("frame_age_mean_ms"),
            frame_age_p95_ms = ms("frame_age_p95_ms"),
            present_to_send_mean_ms = ms("present_to_send_mean_ms"),
            present_to_send_p99_ms = ms("present_to_send_p99_ms"),
            present_to_sent_ms = %stage("present_to_sent"),
            stage_delivery_ms = %stage("delivery"),
            stage_capture_ms = %stage("capture"),
            stage_hold_ms = %stage("hold"),
            stage_claim_ms = %stage("claim"),
            stage_convert_ms = %stage("convert"),
            stage_encode_hw_ms = %stage("encode_hw"),
            stage_collect_ms = %stage("collect"),
            stage_queue_ms = %stage("queue"),
            stage_packetize_ms = %stage("packetize"),
            stage_send_queue_ms = %stage("send_queue"),
            stage_send_ms = %stage("send"),
            moonlight_host_ms = %stage("moonlight_host"),
            capture_age_at_claim_ms = %age("acquire_to_claim"),
            capture_age_at_submit_ms = %age("acquire_to_submit"),
            stage_frames,
            // Inside `encode_*` and `stage_encode_hw_ms`, but not the encoder's: how long the
            // card still drew the desktop's picture after the stream took it. Four pictures a
            // second of a virtual display; nothing for other captures.
            drawing_wait_p50_ms = drawing_ms(|all| all.p50_us),
            drawing_wait_p95_ms = drawing_ms(|all| all.p95_us),
            drawing_wait_max_ms = drawing_ms(|all| all.max_us),
            drawing_wait_pictures = drawing.map(|all| all.pictures),
            // New pictures from the claim to the encoded picture, without that wait.
            encode_without_wait_mean_ms = encode_without_wait,
            // Also inside `encode_*` and `stage_encode_hw_ms`: what RTX HDR or RTX Video took on
            // the card, four pictures a second.
            enhancement = window.enhancement.map(|cost| cost.enhancement),
            enhancement_p50_ms = window.enhancement.map(|cost| f64::from(cost.p50_us) / 1000.),
            enhancement_p95_ms = window.enhancement.map(|cost| f64::from(cost.p95_us) / 1000.),
            enhancement_max_ms = window.enhancement.map(|cost| f64::from(cost.max_us) / 1000.),
            detect_mean_ms,
            detect_p95_ms,
            claim_wait_mean_ms,
            claim_wait_p95_ms,
            // Compare like samples. Stage timings cover sent frames and a missing
            // capture timestamp alone does not identify a cursor-only update.
            fresh_claims = claims.ages.len(),
            cursor_only_claims = claims.cursor_only,
            wgc_stamp_to_host_mean_ms,
            wgc_stamp_to_host_p95_ms,
            wgc_stamp_frames,
            wgc_stamp_future_frames,
            // The encode loop's remaining display and route reads a frame:
            // mean/max ms; the watcher's longest lookup, off the hot path.
            stage_checks_ms = %window.checks.take(),
            // The longest read of the display's mode, on this thread.
            display_read_max_ms = std::mem::take(&mut self.follower.display_read).as_secs_f64() * 1000.,
            link_lookup_max_ms = window.link_lookup.as_secs_f64() * 1000.,
            send_interval_p95_ms = timing["send_interval_p95_ms"].as_f64().unwrap_or(0.),
            send_interval_p99_ms = timing["send_interval_p99_ms"].as_f64().unwrap_or(0.),
            send_interval_max_ms = timing["send_interval_max_ms"].as_f64().unwrap_or(0.),
            // Keep reference feedback distinct from IDR recovery.
            idr_requests = s.stats.idr_requests.load(Ordering::Relaxed),
            reference_invalidations = s.stats.reference_invalidations.load(Ordering::Relaxed),
            send_loss_recoveries = s.stats.send_loss_recoveries.load(Ordering::Relaxed),
            // Inter frames past the full-FEC bound, sent as keyframes instead.
            reencoded_cuts = window.reencoded_cuts,
            keyframes_over_cap = window.keyframes_over_cap,
            keyframe_cap_scale = window.keyframe_cap_scale,
            keyframes_past_fec = s.stats.keyframes_past_fec.load(Ordering::Relaxed),
            fec_reports = timing["fec_reports"].as_u64().unwrap_or(0),
            fec_invalid_reports = timing["fec_invalid_reports"].as_u64().unwrap_or(0),
            fec_duplicate_reports = timing["fec_duplicate_reports"].as_u64().unwrap_or(0),
            fec_recovered_frames = timing["fec_recovered_frames"].as_u64().unwrap_or(0),
            fec_unrecoverable_frames = timing["fec_unrecoverable_frames"].as_u64().unwrap_or(0),
            fec_missing_packets = timing["fec_missing_packets"].as_u64().unwrap_or(0),
            fec_loss_reports = timing["fec_loss_reports"].as_u64().unwrap_or(0),
            fec_loss_refused_reports = timing["fec_loss_refused_reports"].as_u64().unwrap_or(0),
            bitrate_kbps = s.bitrate.load(Ordering::Relaxed),
            sent_mbps = ms("bitrate_mbps"),
            link_state = %link["state"].as_str().unwrap_or(""),
            link_ceiling_kbps = link["ceiling_kbps"].as_u64().unwrap_or(0),
            link_learned_kbps = link["learned_kbps"].as_u64().unwrap_or(0),
            link_current_kbps = link["current_kbps"].as_u64().unwrap_or(0),
            link_delivered_kbps = link["delivered_kbps"].as_u64().unwrap_or(0),
            link_steps_down = link["steps_down"].as_u64().unwrap_or(0),
            link_held_cuts = link["held_cuts"].as_u64().unwrap_or(0),
            link_probes = link["probes"].as_u64().unwrap_or(0),
            link_failed_probes = link["failed_probes"].as_u64().unwrap_or(0),
            link_rtt_ms = link["rtt_ms"].as_u64().unwrap_or(0),
            link_rtt_floor_ms = link["rtt_floor_ms"].as_u64().unwrap_or(0),
            // Only with webrtc_loss_permille on: the video datagrams it has thrown away.
            webrtc_simulated_losses = window.webrtc_simulated_losses,
            // ENet keyboard, mouse, touch and pen passes: the control worker's
            // read of a pass's first datagram to its input injected, p50/p99/max ms.
            input_receive_to_injected_ms = %input,
            input_passes = input.passes,
            // The longest pass of the control worker, which all clients' input shares, and
            // the longest single call into a virtual device's driver by any client's input:
            // keyboard/mouse/touchpad/gamepad ms. Gamepads have threads of their own, so
            // their calls don't hold the pass up. ENet clients only: a browser stream's line
            // reads 0, though its driver calls count in the lines of others.
            control_pass_max_ms = stalls.pass_ms,
            input_driver_max_ms = %stalls,
            cc_state = %cc["state"].as_str().unwrap_or("off"),
            cc_shadow = cc["shadow"].as_bool().unwrap_or(false),
            cc_usage = cc["usage"].as_str(),
            cc_target_kbps = cc_u64("target_kbps"),
            cc_wanted_kbps = cc_u64("wanted_kbps"),
            cc_acked_kbps = cc_u64("acked_kbps"),
            cc_pace_kbps = cc_u64("pace_kbps"),
            cc_loss_permille = cc_u64("loss_permille"),
            cc_trend = cc["trend"].as_f64(),
            cc_threshold = cc["threshold"].as_f64(),
            cc_queue_p50_ms = cc_queue_p50.map(|v| (v * 100.).round() / 100.),
            cc_queue_p95_ms = cc_queue_p95.map(|v| (v * 100.).round() / 100.),
            cc_queue_samples = cc_samples,
            cc_overuse_cuts = cc_u64("overuse_cuts"),
            cc_overuse_held = cc_u64("overuse_held"),
            cc_loss_held = cc_u64("loss_held"),
            cc_sent_kbps = cc_u64("sent_kbps"),
            cc_loss_cuts = cc_u64("loss_cuts"),
            cc_reports = cc_u64("reports"),
            cc_feedback_bytes = cc_u64("feedback_bytes"),
            "stream timings"
        );
        // Each new picture's gap against the frame period or the game's own
        // (`send_gaps`), beside the microphone's and the pointer's arrival gaps:
        // whether the host sent evenly.
        if send_gaps.frames > 0 {
            let to_ms = |us: u32| f64::from(us) / 1000.;
            tracing::info!(
                client = %s.launch.client.name,
                frames = send_gaps.frames,
                period_ms = to_ms(send_gaps.period_us),
                bunched = send_gaps.bunched,
                short = send_gaps.short,
                on_time = send_gaps.on_time,
                late = send_gaps.late,
                skipped = send_gaps.skipped,
                pauses = send_gaps.pauses,
                jitter_ms = to_ms(send_gaps.jitter_us),
                max_gap_ms = to_ms(send_gaps.max_gap_us),
                "video send gaps"
            );
        }
    }
}
