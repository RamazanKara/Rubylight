//! What the video session loop counts for the 5-second timings, its stutter totals and pacing
//! claim traces. [`report`] judges and logs them on a thread of its own.

mod refresh;
mod report;

use super::super::*;
use butterpollo_media_policy::enhancement_cost::{EnhancementCost, SLOW_WARNING};
use report::{Reports, Tick, Window};

/// The session warning while RTX Video takes too much of a picture's time.
const RTX_VIDEO_SLOW: &str = "rtx_video_slow";

/// A window of capture claims travels to the reporter as one unit. Only WGC
/// supplies signed stamp ages, so there may be fewer stamps than claims.
#[derive(Default)]
struct ClaimSamples {
    ages: Vec<(u64, u64)>,
    cursor_only: usize,
    wgc_stamp_ages: Vec<f64>,
}

impl ClaimSamples {
    // These samples measure an attempt to take a fresh capture, before encoder
    // submission. The encoder can subsequently refuse it or drop it.
    fn record(
        &mut self,
        desktop_updated: bool,
        captured: Instant,
        acquired: Instant,
        wgc_stamp: Option<Instant>,
        begin: Instant,
    ) {
        if self.ages.len() < 4096 {
            let micros = |d: Duration| d.as_micros().min(u128::from(u64::MAX)) as u64;
            self.cursor_only += usize::from(!desktop_updated);
            self.ages.push((
                micros(acquired.saturating_duration_since(captured)),
                micros(begin.saturating_duration_since(acquired)),
            ));
            if let Some(stamp) = wgc_stamp {
                let age = if acquired >= stamp {
                    acquired.duration_since(stamp).as_secs_f64()
                } else {
                    -stamp.duration_since(acquired).as_secs_f64()
                };
                self.wgc_stamp_ages.push(age * 1000.);
            }
        }
    }

    /// Collect samples only while the five-second INFO report is enabled.
    fn start() -> Option<Self> {
        tracing::enabled!(tracing::Level::INFO).then(|| Self {
            ages: Vec::with_capacity(512),
            ..Default::default()
        })
    }
}

/// State for the 5-second timing/stutter window and source frame-rate warnings.
pub(super) struct TimingsWindow {
    session: Arc<Session>,
    stream_period: Duration,
    timing_due: Instant,
    stutter_totals: butterpollo_media_policy::stutter_report::Totals,
    drawing: butterpollo_media_policy::drawing_wait::DrawingWait,
    /// What RTX HDR or RTX Video costs the pictures, inside the encoding time.
    pub(super) enhancement: EnhancementCost,
    claims: Option<ClaimSamples>,
    refresh: refresh::Refresh,
    reports: Reports,
}

impl TimingsWindow {
    pub(super) fn new(
        h: &Shared,
        s: &Arc<Session>,
        stream_period: Duration,
        gpu_adapter: String,
    ) -> Self {
        Self {
            reports: Reports::start(h, s, gpu_adapter),
            session: s.clone(),
            stream_period,
            timing_due: Instant::now() + Duration::from_secs(5),
            stutter_totals: butterpollo_media_policy::stutter_report::Totals::default(),
            drawing: Default::default(),
            refresh: Default::default(),
            enhancement: Default::default(),
            claims: ClaimSamples::start(),
        }
    }

    /// Ends a window of the wait for the card's drawing, and says when the card is full:
    /// in the encoding time alone that would read as a slow encoder.
    fn end_drawing_window(&mut self, now: Instant) {
        let s = &self.session;
        let (drawing, full) = self.drawing.window(now);
        *s.stats.drawing.lock().unwrap() = drawing;
        let ms = |us: fn(&butterpollo_media_policy::drawing_wait::Drawing) -> u32| {
            drawing.as_ref().map(|all| f64::from(us(all)) / 1000.)
        };
        match full {
            Some(true) => tracing::warn!(
                client = %s.launch.client.name,
                drawing_wait_p50_ms = ms(|all| all.p50_us),
                drawing_wait_p95_ms = ms(|all| all.p95_us),
                "the graphics card is full, so Windows draws the pictures of the desktop late; the encoder waits for them"
            ),
            Some(false) => tracing::info!(
                client = %s.launch.client.name,
                "the graphics card draws the pictures of the desktop in time again"
            ),
            None => {}
        }
    }

    /// Ends a window of an NVIDIA enhancement's time, and warns while RTX Video takes too much.
    fn end_enhancement_window(&mut self) {
        let s = &self.session;
        let (cost, slow) = self.enhancement.window(self.stream_period);
        *s.stats.enhancement.lock().unwrap() = cost;
        match slow {
            Some(true) => s.launch.warnings.set(RTX_VIDEO_SLOW, SLOW_WARNING),
            Some(false) => {
                s.launch.warnings.clear(RTX_VIDEO_SLOW);
                tracing::info!(
                    client = %s.launch.client.name,
                    "RTX Video enhancement no longer takes too much of a picture's time"
                );
            }
            None => {}
        }
    }

    pub(super) fn flush_stutter(&mut self) {
        let pictures = self
            .session
            .stats
            .performance
            .lock()
            .unwrap()
            .advance_stutter();
        if let Some(pictures) = pictures {
            self.stutter_totals.add(&pictures, self.stream_period);
            self.session.stats.publish_stutter(&self.stutter_totals);
        }
    }

    /// Hands the stream's timings to the report's thread: every 250 ms while the frame limit
    /// follows the display, and otherwise when the 5 s window ends. A report still under way
    /// keeps the window open.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn live_tick(
        &mut self,
        prepared: &crate::display_session::Ready,
        output: &str,
        stream: &butterpollo_media_policy::rtsp::Negotiated,
        stream_period: Duration,
        backend: &'static str,
        encoder: &Option<Encoder>,
        focus: Option<&crate::stream_focus::Focus>,
        checks: &mut crate::video_send::link_watch::CheckTimes,
        link_watch: &crate::video_send::link_watch::LinkWatch,
        webrtc_sender: &Option<Box<dyn crate::webrtc_bridge::WebRtcVideoSink>>,
    ) {
        use butterpollo_win_io::limiter;
        let now = Instant::now();
        let window_due = now >= self.timing_due;
        if !window_due && !limiter::following() && !limiter::queue_clamping() {
            crate::telemetry::clear_gpu_busy();
            return;
        }
        if self.reports.busy() {
            return;
        }
        let window = window_due.then(|| {
            self.stream_period = stream_period;
            self.end_window(now, |window| {
                window.checks = std::mem::take(checks);
                window.link_lookup = link_watch.take_slowest();
                window.webrtc_simulated_losses = webrtc_sender
                    .as_ref()
                    .and_then(|sender| sender.simulated_losses());
                if let Some(encoder) = encoder {
                    window.reencoded_cuts = encoder.reencoded_cuts();
                    window.keyframes_over_cap = encoder.keyframes_over_cap();
                    window.keyframe_cap_scale = encoder.keyframe_cap_scale();
                    window.focus = focus.filter(|focus| focus.on()).and_then(|focus| {
                        let mode = focus
                            .settings(|| None)
                            .map(|settings| settings.mode.as_str());
                        Some((mode, encoder.focus_stats().ok()?))
                    });
                }
            })
        });
        self.reports.send(Tick {
            shown: prepared.output(),
            output: output.to_owned(),
            backend,
            stream_mhz: stream.fps_millihz(),
            window,
        });
    }

    /// Ends the 5 s window: what was counted in it, and with `more` what others counted.
    fn end_window(&mut self, now: Instant, more: impl FnOnce(&mut Window)) -> Window {
        self.timing_due = now + Duration::from_secs(5);
        self.flush_stutter();
        self.end_drawing_window(now);
        self.end_enhancement_window();
        let mut window = Window {
            at: now,
            counts: self.session.pipeline_counts(),
            enhancement: *self.session.stats.enhancement.lock().unwrap(),
            claims: self.claims.take(),
            checks: Default::default(),
            link_lookup: Duration::ZERO,
            reencoded_cuts: 0,
            keyframes_over_cap: 0,
            keyframe_cap_scale: 1.,
            webrtc_simulated_losses: None,
            focus: None,
        };
        more(&mut window);
        self.claims = ClaimSamples::start();
        window
    }

    pub(super) fn source_picture(&mut self, image: &GpuImage, hz: Option<u32>) {
        if self.claims.is_some() && image.desktop_updated {
            self.refresh
                .observe(image.wgc_stamp.unwrap_or(image.captured), hz);
        }
    }

    pub(super) fn record_claim_age(
        &mut self,
        fresh: bool,
        desktop_updated: bool,
        image: &GpuImage,
        begin: Instant,
    ) {
        if fresh && let Some(drawn) = &image.drawn {
            self.drawing.take(begin, drawn);
        }
        self.record_claim_times(
            fresh,
            desktop_updated,
            image.captured,
            image.acquired,
            image.wgc_stamp,
            begin,
        );
    }

    fn record_claim_times(
        &mut self,
        fresh: bool,
        desktop_updated: bool,
        captured: Instant,
        acquired: Instant,
        wgc_stamp: Option<Instant>,
        begin: Instant,
    ) {
        if fresh && let Some(claims) = &mut self.claims {
            claims.record(desktop_updated, captured, acquired, wgc_stamp, begin);
        }
    }

    pub(super) fn on_mode_switched(
        &mut self,
        s: &Session,
        from: butterpollo_media_policy::reconfigure::Mode,
        started: Instant,
        stream: &butterpollo_media_policy::rtsp::Negotiated,
    ) {
        // The new size or rate has its own usual path; the old one
        // would report its first slower windows as a stutter. The
        // old mode's last window is copied out under the sender's
        // lock and added after it is released.
        let pictures = s.stats.performance.lock().unwrap().forget_stutter_usual();
        if let Some(pictures) = pictures {
            self.stutter_totals.add(&pictures, from.period());
        }
        self.stream_period = butterpollo_media_policy::reconfigure::Mode::of(stream).period();
        self.stutter_totals.forget_usual();
        s.stats.publish_stutter(&self.stutter_totals);
        s.rate_changes.switched(
            butterpollo_media_policy::reconfigure::Mode::of(stream),
            None,
        );
        tracing::info!(
            client = %s.launch.client.name,
            from = %from,
            to = %butterpollo_media_policy::reconfigure::Mode::of(stream),
            switch_ms = started.elapsed().as_millis() as u64,
            "reconfigure"
        );
    }
}

/// Emits the per-claim trace line when `pacing` trace logging is enabled.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_claim_trace(
    admission: &mut AdmissionTrace,
    trace_attempt: &mut u64,
    start: Instant,
    first_seen: Option<(usize, Instant, Option<Duration>, Option<Instant>)>,
    raw_image: &Arc<GpuImage>,
    image: &GpuImage,
    begin: Instant,
    pacing_picture_interval: Option<Duration>,
    latest: &Source,
    recovery: &mut EncoderRecovery,
    s: &Session,
    fresh: bool,
    recovering: bool,
    encoding: usize,
    sending: usize,
    encoding_limit: usize,
    rebuilt: bool,
) {
    *trace_attempt = trace_attempt.wrapping_add(1);
    let us = |at: Instant| at.saturating_duration_since(start).as_micros() as u64;
    let key = Arc::as_ptr(raw_image) as usize;
    let (seen, interval, deadline) = match first_seen {
        Some((k, seen, interval, deadline)) if k == key => (seen, interval, deadline),
        _ => (begin, pacing_picture_interval, None),
    };
    let (capture_id, selected_is_latest, latest_capture_id) = latest.trace_selection(raw_image);
    let query = recovery
        .queries
        .as_ref()
        .map_or_else(QueryTrace::default, |queries| {
            QueryTrace::new(queries, image.published)
        });
    if let Some(queries) = recovery.queries.as_mut() {
        queries.clear();
    }
    tracing::trace!(
        target: "pacing",
        capture_id,
        attempt = *trace_attempt,
        host_acquired = ?image.acquired,
        presented = us(image.captured),
        acquired = us(image.acquired),
        published = us(image.published),
        seen = us(seen),
        claim = us(begin),
        interval = interval.map_or(0, |i| i.as_micros() as u64),
        deadline = deadline.map_or(0, us),
        source_id = latest.trace_source_id(),
        stream_id = %s.launch.id,
        fresh,
        choice = if fresh {
            "fresh"
        } else if recovering {
            "recovery_repeat"
        } else {
            "static_repeat"
        },
        selected_is_latest,
        latest_capture_id,
        encoder_pending = encoding,
        sender_pending = sending,
        encoder_limit = encoding_limit,
        rebuilt,
        grid_us = admission.micros(AdmissionWait::Grid),
        capture_check_us = admission.micros(AdmissionWait::Capture),
        fresh_rate_us = admission.micros(AdmissionWait::FreshRate),
        repeat_us = admission.micros(AdmissionWait::Repeat),
        encoder_pressure_us = admission.micros(AdmissionWait::Encoder),
        sender_pressure_us = admission.micros(AdmissionWait::Sender),
        admission_passes = ?admission.passes,
        output_polls = query.queries,
        output_poll_us = query.query_us,
        published_in_poll = query.published_in_query,
        poll_held_us = query.held_us,
        "claim"
    );
    *admission = AdmissionTrace::default();
}

impl Drop for TimingsWindow {
    fn drop(&mut self) {
        self.flush_stutter();
        if self.claims.is_some() {
            self.refresh.report();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_media_policy::performance::Claim;
    use butterpollo_session::session::Role;

    #[test]
    fn cursor_only_claims_are_a_subset_of_fresh_samples_in_one_window() {
        let f = Fixture::new();
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let mut timings =
            TimingsWindow::new(&f.host, &s, Duration::from_micros(16_667), String::new());
        let at = Instant::now();
        timings.claims = None;
        timings.record_claim_times(true, false, at, at, None, at);
        let _log = crate::test_log::capture(tracing_subscriber::registry());
        assert!(timings.end_window(at, |_| {}).claims.is_none());
        timings.record_claim_times(false, false, at, at, None, at);
        let claims = timings.claims.as_ref().unwrap();
        assert!(claims.ages.is_empty());
        assert_eq!(claims.cursor_only, 0);
        // Missing capture timestamps also occur on real desktop frames.
        timings.record_claim_times(true, true, at, at, None, at);
        timings.record_claim_times(true, false, at, at, Some(at), at);
        let claims = timings.claims.as_ref().unwrap();
        assert_eq!(claims.ages.len(), 2);
        assert_eq!(claims.cursor_only, 1);
        for _ in 2..4100 {
            timings.record_claim_times(true, false, at, at, None, at);
        }
        let claims = timings.claims.as_ref().unwrap();
        assert_eq!(claims.ages.len(), 4096);
        assert_eq!(claims.cursor_only, 4095);
        // The window's end hands them over and starts the next window without them.
        let window = timings.end_window(at, |window| window.keyframes_over_cap = 7);
        let claims = window.claims.unwrap();
        assert_eq!((claims.ages.len(), claims.cursor_only), (4096, 4095));
        assert_eq!(claims.wgc_stamp_ages, [0.]);
        assert_eq!(window.keyframes_over_cap, 7);
        let next = timings.claims.as_ref().unwrap();
        assert!(next.ages.is_empty());
        assert_eq!(next.cursor_only, 0);
        assert!(next.wgc_stamp_ages.is_empty());
        assert!(timings.timing_due > at + Duration::from_secs(4));
    }

    #[test]
    fn claim_intervals_saturate_but_future_capture_stamps_stay_negative() {
        let mut window = ClaimSamples::default();
        let at = Instant::now();
        let ms = |n| at + Duration::from_millis(n);
        window.record(true, at, ms(2), Some(at), ms(5));
        window.record(false, ms(3), ms(2), Some(ms(3)), at);
        window.record(true, at, at, None, at);
        assert_eq!(window.ages, [(2_000, 3_000), (0, 0), (0, 0)]);
        assert_eq!(window.wgc_stamp_ages, [2., -1.]);
        assert_eq!(window.cursor_only, 1);
    }

    #[test]
    fn a_display_that_does_not_answer_holds_neither_the_stream_nor_a_window_back() {
        let f = Fixture::new();
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let (asked, asks) = std::sync::mpsc::channel();
        let (answer, answers) = std::sync::mpsc::channel::<()>();
        // Shared with the thread and with what would stand in for it, so it needs a lock.
        let answers = std::sync::Mutex::new(answers);
        let limit = Duration::from_secs(20);
        let mut timings =
            TimingsWindow::new(&f.host, &s, Duration::from_micros(16_667), String::new());
        timings.reports = Reports::reading(
            &f.host,
            &s,
            String::new(),
            Arc::new(move |shown, output| {
                asked.send((shown.to_owned(), output.to_owned())).unwrap();
                let _ = answers.lock().unwrap().recv_timeout(limit);
                Some(60_000)
            }),
        );
        let tick = |timings: &mut TimingsWindow| {
            let window = timings.end_window(Instant::now(), |_| {});
            timings.reports.send(Tick {
                shown: "shown".into(),
                output: "own".into(),
                backend: "idd-push",
                stream_mhz: 60_000,
                window: Some(window),
            });
        };
        assert!(!timings.reports.busy());
        // The stream goes on while Windows is still asked, and leaves the next tick alone.
        tick(&mut timings);
        assert_eq!(
            asks.recv_timeout(limit).unwrap(),
            ("shown".into(), "own".into())
        );
        assert!(timings.reports.busy());
        // With the answer the thread is free again.
        answer.send(()).unwrap();
        let waited = Instant::now();
        while timings.reports.busy() && waited.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!timings.reports.busy());
        // The end of the stream waits for a tick under way.
        tick(&mut timings);
        asks.recv_timeout(limit).unwrap();
        let (gone, ended) = std::sync::mpsc::channel();
        let end = std::thread::spawn(move || {
            drop(timings);
            gone.send(()).unwrap();
        });
        assert!(ended.recv_timeout(Duration::from_millis(50)).is_err());
        drop(answer);
        ended
            .recv_timeout(limit)
            .expect("the thread ends with its stream");
        end.join().unwrap();
    }

    /// The frame limit follows the display's mode: it must not stop with the thread.
    #[test]
    fn a_report_thread_that_dies_leaves_the_display_to_the_stream_thread() {
        let f = Fixture::new();
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let readers = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = readers.clone();
        let mut timings =
            TimingsWindow::new(&f.host, &s, Duration::from_micros(16_667), String::new());
        timings.reports = Reports::reading(
            &f.host,
            &s,
            String::new(),
            Arc::new(move |_, _| {
                let thread = std::thread::current();
                let name = thread.name().unwrap_or_default().to_owned();
                seen.lock().unwrap().push(name.clone());
                assert_ne!(name, "stream-timings", "the report thread dies here");
                Some(60_000)
            }),
        );
        let tick = |timings: &mut TimingsWindow| {
            let window = timings.end_window(Instant::now(), |_| {});
            timings.reports.send(Tick {
                shown: "shown".into(),
                output: "own".into(),
                backend: "idd-push",
                stream_mhz: 60_000,
                window: Some(window),
            });
        };
        tick(&mut timings);
        let waited = Instant::now();
        while timings.reports.busy() && waited.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!timings.reports.busy());
        tick(&mut timings);
        tick(&mut timings);
        let here = std::thread::current().name().unwrap_or_default().to_owned();
        assert_eq!(
            *readers.lock().unwrap(),
            ["stream-timings".to_owned(), here.clone(), here]
        );
    }

    #[test]
    fn the_wait_for_a_full_card_reaches_the_statistics_apart_from_the_encoder() {
        let f = Fixture::new();
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let mut timings =
            TimingsWindow::new(&f.host, &s, Duration::from_micros(16_667), String::new());
        let at = Instant::now();
        timings.end_drawing_window(at);
        assert_eq!(
            *s.stats.drawing.lock().unwrap(),
            None,
            "a monitor's capture"
        );
        for window in 0..6 {
            for picture in 0..20 {
                let drawn = butterpollo_media_policy::drawing_wait::Drawn::default();
                timings.drawing.take(at, &drawn);
                let _ = drawn.set(at + Duration::from_millis(picture));
            }
            timings.end_drawing_window(at);
            let drawing = s.stats.drawing.lock().unwrap().unwrap();
            assert_eq!((drawing.p50_us, drawing.max_us), (9_000, 19_000));
            assert_eq!(drawing.card_full, window >= 4, "window {window}");
        }
        assert_eq!(
            s.info()["performance"]["encode_p95_ms"],
            0.0,
            "no other figure"
        );
    }

    #[test]
    fn a_slow_rtx_video_is_warned_about_and_leaves_what_clients_get_alone() {
        use butterpollo_media_policy::nvidia_enhance::Enhancement;
        use butterpollo_media_policy::pipeline_rates;
        let f = Fixture::new();
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let period = Duration::from_micros(16_667);
        let mut timings = TimingsWindow::new(&f.host, &s, period, String::new());
        // Pictures are sent all the while, with 17 ms from submit to coded, RTX Video's in it.
        let base = Instant::now();
        let at = |us: u64| base + Duration::from_micros(us);
        let stamps = Claim {
            key: at(0),
            presented: at(0),
            detected: at(0),
            acquired: at(100),
            published: at(150),
            claimed: at(200),
            submitted: at(700),
            ready: at(17_700),
        }
        .sent(at(17_800), at(17_900), at(18_000), at(18_500));
        {
            let mut perf = s.stats.performance.lock().unwrap();
            for _ in 0..30 {
                perf.record(Instant::now(), 17_100, 50_000);
                perf.record_stages(&stamps, 17_100);
            }
        }
        s.stats.latency_us.store(17_100, Ordering::Relaxed);
        let request = butterpollo_media_policy::host_timing::HostTimingRequest {
            enabled: true,
            ..Default::default()
        };
        assert_eq!(s.host_timings.on_request(&request.encode()), Some(true));
        let clients = || {
            let info = s.info();
            s.host_timings.record(7, &stamps, base);
            (
                pipeline_rates::report(&Default::default(), &s.pipeline_counts(), period, period),
                info["performance"]["encode_p95_ms"].clone(),
                info["performance"]["stages"]["encode_hw"].clone(),
                info["encode_latency_ms"].clone(),
                s.host_timings.take_report().expect("the client asked"),
            )
        };
        let before = clients();
        assert_eq!(before.1, 17.1);
        assert_eq!(before.3, 17.1);
        let mut window = |ms: u64| {
            for _ in 0..20 {
                timings
                    .enhancement
                    .picture(Enhancement::RtxVideo, Some(Duration::from_millis(ms)));
            }
            let logged = timings.end_window(Instant::now(), |_| {}).enhancement;
            assert_eq!(logged.map(|cost| cost.p50_us as u64), Some(ms * 1000));
            let info = s.info();
            assert_eq!(info["enhancement"]["p50_us"], ms * 1000);
            assert_eq!(info["enhancement"]["enhancement"], "rtx_video");
            info["warnings"].to_string()
        };
        assert!(!window(13).contains(RTX_VIDEO_SLOW));
        let warned = window(13);
        assert!(warned.contains(RTX_VIDEO_SLOW), "{warned}");
        assert_eq!(window(20), warned, "not repeated");
        assert_eq!(clients(), before);
        window(3);
        assert!(!window(3).contains(RTX_VIDEO_SLOW));
        assert_eq!(clients(), before);
    }

    #[test]
    fn dropping_timings_window_flushes_final_partial_stutter_window() {
        let f = Fixture::new();
        let s = f.session(f.client(u32::MAX), Role::Stream);
        let period = Duration::from_micros(16_667);
        let base = Instant::now();
        let at = |us: u64| base + Duration::from_micros(us);
        let stamps = Claim {
            key: at(0),
            presented: at(0),
            detected: at(0),
            acquired: at(100),
            published: at(150),
            claimed: at(200),
            submitted: at(700),
            ready: at(700),
        }
        .sent(at(1000), at(1100), at(1500), at(2000));
        {
            let _timings = TimingsWindow::new(&f.host, &s, period, String::new());
            let mut perf = s.stats.performance.lock().unwrap();
            let count = butterpollo_media_policy::stutter_report::MIN_PICTURES;
            for _ in 0..count {
                perf.record_stages(&stamps, 1_000);
            }
            assert_eq!(perf.uncounted_stutter().count(), count);
            drop(perf);
            assert_eq!(s.stats.stutter_window().report(period).windows(), 1);
        }
        assert_eq!(
            s.stats
                .performance
                .lock()
                .unwrap()
                .uncounted_stutter()
                .count(),
            0,
            "dropping TimingsWindow must flush the final partial stutter window"
        );
        let report = s.stats.stutter_window().report(period);
        assert_eq!(report.windows(), 1);
        assert_eq!(
            report.pictures(),
            butterpollo_media_policy::stutter_report::MIN_PICTURES as u64
        );
    }
}
