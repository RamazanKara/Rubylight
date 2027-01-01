//! A session thread's teardown: the failure report, the session's end, and its workers,
//! records and leases released in a fixed order.
use super::*;
use butterpollo_media_policy::stutter_report::Stage;
use std::sync::PoisonError;

/// How long the lines of one ending may wait for the disk in all: a slow one does not hold up the
/// device that wants to come back.
const DISK_WAIT: Duration = Duration::from_millis(250);
/// How long a step of a stream's end may take before the log names it.
const SLOW_STEP: Duration = Duration::from_secs(1);

/// The steps that give the graphics card and the displays back. Each can wait in a driver or in
/// Windows for tens of seconds, or take the whole PC down, and then it has to be known in which.
struct Ending<'a> {
    client: &'a str,
    /// The card hung as the stream ended: every step is logged, also as it begins, so that one
    /// that never returns is known too.
    card_hung: bool,
    /// Set as the PC's last stream ends: writes a line that is on the disk before the step begins.
    on_disk: Option<fn(&str)>,
    waited: std::cell::Cell<Duration>,
}
impl Ending<'_> {
    fn step(&self, step: &'static str, work: impl FnOnce()) {
        if let Some(on_disk) = self.on_disk
            && self.waited.get() < DISK_WAIT
        {
            let began = Instant::now();
            on_disk(&format!(
                "the last stream ends: {step} client={:?}",
                self.client
            ));
            self.waited.set(self.waited.get() + began.elapsed());
        } else if self.card_hung {
            tracing::info!(client = %self.client, step, "stream teardown step begins on a graphics card that does not answer");
        }
        let began = Instant::now();
        work();
        let took = began.elapsed();
        if self.card_hung || took >= SLOW_STEP {
            tracing::warn!(client = %self.client, step, ms = took.as_millis() as u64, "stream teardown step timing");
        }
    }
}

// The moved code still borrows `m`, `h`, `s` and the other values it now receives by
// reference, as it did when it owned them.
#[allow(clippy::needless_borrow)]
impl SessionThread<'_> {
    /// Ends the session with the setup and loop's `result`. The workers and leases are
    /// bound in the order the thread created them, so what is not released explicitly
    /// (the co-op watch) drops last, as before.
    #[rustfmt::skip]
    pub(super) fn teardown(&self, result: Result<()>, workers: Workers, leases: Leases) {
        let SessionThread { m, h, s } = *self;
        let Leases { com, priority, display_power, streaming, stream_preparation, privacy_curtain, app_window, latest, encoder, awake } = leases;
        let Workers {
            client_commands,
            audio,
            pyrowave_sender,
            webrtc_sender,
            keyframe_loss_memory,
            wifi_pace_memory,
            timing_record,
            #[cfg(any(test, feature = "test-support"))]
            fixture_preparation,
            coop_watch: _coop_watch,
        } = workers;
        if s.launch.transport == butterpollo_session::session::Transport::Native {
            m.remove_native(&s.launch.id, result.is_err());
        }
        if let Err(e) = result {
            s.launch.warnings.set("stream_failure", format!("Stream ended: {e:#}"));
            s.fail_with(&e);
            tracing::error!(error=%format!("{e:#}"),client=%s.launch.client.name,"session failed; check the reported encoder, capture or socket error before reconnecting");
        }
        // The control stream records it as it tells the client; this covers a client it no
        // longer reaches.
        h.record_failure(&s);
        s.stop();
        s.monitor_switch_eligible.store(false, Ordering::Release);
        s.monitor_switch_generation.store(0, Ordering::Release);
        // A recording is finished and a clip being written completes (at most a few seconds).
        crate::stream::dvr::end(&h, &s);
        // Congestion control over the whole stream, for the A/B (`congestion_ab.py`).
        if s.congestion_active() {
            let cc = s.congestion_snapshot();
            tracing::info!(client=%s.launch.client.name, shadow=cc["shadow"].as_bool().unwrap_or(false), reports=cc["reports"].as_u64(), packets=cc["packets"].as_u64(), lost=cc["lost"].as_u64(), late=cc["late"].as_u64(), unmatched=cc["unmatched"].as_u64(), overuse_cuts=cc["overuse_cuts"].as_u64(), overuse_held=cc["overuse_held"].as_u64(), loss_cuts=cc["loss_cuts"].as_u64(), loss_held=cc["loss_held"].as_u64(), queue_p50_ms=cc["queue_p50_ms"].as_f64(), queue_p95_ms=cc["queue_p95_ms"].as_f64(), recovery_p50_ms=cc["recovery_p50_ms"].as_u64(), recovery_max_ms=cc["recovery_max_ms"].as_u64(), feedback_bytes=cc["feedback_bytes"].as_u64(), "congestion summary");
        }
        // Where this stream's pictures lost time, from the stamps the send path
        // took: one line for the log and the support bundle, naming the stage.
        let period = s.stream_mode().period();
        let stutter = s.stats.stutter_window().report(period);
        if stutter.pictures() > 0 {
            let ms = |us: u64| (us as f64 / 100.0).round() / 10.0;
            let dominant = stutter.dominant();
            let counts = s.pipeline_counts();
            tracing::info!(
                client = %s.launch.client.name,
                windows = stutter.windows(),
                pictures = stutter.pictures(),
                late_pictures = stutter.late_pictures(),
                lost_ms = ms(stutter.total_lost_us()),
                dominant = dominant.map_or("none", Stage::name),
                dominant_percent = dominant.map_or(0, |stage| stutter.share_percent(stage)),
                capture_ms = ms(stutter.lost_us(Stage::Capture)),
                convert_ms = ms(stutter.lost_us(Stage::Convert)),
                encode_ms = ms(stutter.lost_us(Stage::Encode)),
                packetize_ms = ms(stutter.lost_us(Stage::Packetize)),
                send_ms = ms(stutter.lost_us(Stage::Send)),
                source_frames = counts.source,
                repeated_frames = counts.repeat,
                "stream stutter report"
            );
        }
        // A failed stream must not count as a healthy fast-rate probe.
        drop(keyframe_loss_memory);
        drop(wifi_pace_memory);
        // A panic on the session thread may have poisoned what the teardown takes; it
        // must still finish, so its own locks recover.
        let last_stream = {
            let mut sessions = h.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            sessions.begin_teardown(&s);
            sessions.active.values().all(|other| other.stopping())
        };
        // For the Sessions page: one entry per stream, with why it ended.
        let reason = if s.failed() {
            butterpollo_session::session_history::REASON_FAILED
        } else {
            butterpollo_session::session_history::REASON_ENDED
        };
        h.record_session(&s, reason);
        h.session_webhook("session.ended", &s);
        for (audio, peer) in m.peers.lock().unwrap_or_else(PoisonError::into_inner).remove(&s.launch.id) {
            if audio { &m.audio } else { &m.video }.forget(peer);
        }
        // Keep capture and display leases owned until the encoder has
        // terminated, even if a driver blocks its drop indefinitely.
        drop(pyrowave_sender);
        tracing::info!(
            stream_id = %s.launch.id,
            qsv_readbacks = s.stats.qsv_readbacks.load(Ordering::Relaxed),
            gso_fallback_batches = s.stats.gso_fallback_batches.load(Ordering::Relaxed),
            compute_fallbacks = s.stats.compute_fallbacks.load(Ordering::Relaxed),
            shared_capture_fallbacks = latest.as_ref().map_or(0, |source| source.fallbacks.load(Ordering::Relaxed)),
            "video fallback totals"
        );
        // Frees the WebRTC media port; a link the worker never took goes with it.
        drop(webrtc_sender);
        h.webrtc_links.discard(&s.launch.id);
        drop(timing_record);
        drop(client_commands);
        let ending = Ending {
            client: &s.launch.client.name,
            card_hung: h.cards.hung(),
            on_disk: last_stream.then_some(butterpollo_session::logfile::on_disk as fn(&str)),
            waited: Default::default(),
        };
        ending.step("encoder", || { drop(encoder); });
        ending.step("capture", || { drop(latest); });
        ending.step("app window", || { drop(app_window); });
        ending.step("privacy curtain", || { drop(privacy_curtain); });
        ending.step("displays", || { drop(stream_preparation); });
        #[cfg(any(test, feature = "test-support"))]
        drop(fixture_preparation);
        // Release display leases before joining the audio worker and dropping the
        // session's audio route so Windows restores display topology first (#217).
        if let Some(audio) = audio {
            ending.step("sound", || { finish_worker(audio, "audio"); });
        }
        let audio_preparation = s
            .launch
            .audio_preparation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        ending.step("sound output", || { drop(audio_preparation); });
        drop(streaming);
        // The display may switch off again once the stream is gone (#117).
        drop(display_power);
        drop(awake);
        drop(priority);
        drop(com);
        // The encoders' reused frame buffers go with the last stream that used them; this
        // session's streaming scope ended above, after the encoder, capture and display leases.
        ending.step("frame buffers", || {
            crate::idle_memory::release();
            butterpollo_win_graphics::compute::drain_retained();
        });
        if s.launch.role == Role::RemoteMonitor && !crate::remote_display::has_newer_stream(&h, &s) {
            if h.config
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .removes_remote_monitor_at_stream_end()
            {
                crate::remote_display::disconnect(&h, Some(&s.launch.client.uuid));
            } else {
                // Keep any Windows Display Settings move the user made while the
                // remote monitor stays attached for resume.
                crate::remote_display::remember_placement(&h, &s.launch.client.uuid);
            }
        }
        h.monitor_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&s.launch.id);
        let device_still_streaming = {
            let mut sessions = h
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            sessions.end_teardown(&s.launch.id);
            sessions.active.values().any(|other| {
                other.launch.id != s.launch.id
                    && !other.stopping()
                    && other.launch.client.uuid == s.launch.client.uuid
            })
        };
        if !device_still_streaming {
            crate::stream::clipboard_blobs::CLIPBOARD_BLOBS
                .release_device_blobs(&s.launch.client.uuid);
        }
        tracing::info!(client=%s.launch.client.name,"CLIENT DISCONNECTED");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScopeCheck(Arc<AtomicBool>);
    impl butterpollo_session::session::Preparation<crate::display_session::StreamPreparation>
        for ScopeCheck
    {
        fn prepared(&self) -> &crate::display_session::StreamPreparation {
            unreachable!("unused in teardown test")
        }
        fn into_prepared(self: Box<Self>) -> crate::display_session::StreamPreparation {
            unreachable!("unused in teardown test")
        }
    }
    impl Drop for ScopeCheck {
        fn drop(&mut self) {
            self.0.store(
                butterpollo_win_graphics::timing::StreamingScope::active() > 0,
                Ordering::Release,
            );
        }
    }

    /// What the steps of an ending wrote before each began, and the steps themselves.
    fn steps(on_disk: fn(&str), last_stream: bool) -> Vec<String> {
        LINES.with(|lines| lines.borrow_mut().clear());
        let ending = Ending {
            client: "fixture",
            card_hung: false,
            on_disk: last_stream.then_some(on_disk),
            waited: Default::default(),
        };
        for step in ["encoder", "displays", "sound"] {
            ending.step(step, || push(&format!("{step} done")));
        }
        LINES.with(|lines| lines.take())
    }
    thread_local! {
        static LINES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
    }
    fn push(line: &str) {
        LINES.with(|lines| lines.borrow_mut().push(line.to_owned()));
    }

    #[test]
    fn the_last_streams_end_says_each_step_before_it_begins() {
        assert_eq!(
            steps(push, true),
            [
                "the last stream ends: encoder client=\"fixture\"",
                "encoder done",
                "the last stream ends: displays client=\"fixture\"",
                "displays done",
                "the last stream ends: sound client=\"fixture\"",
                "sound done",
            ]
        );
        assert_eq!(
            steps(push, false),
            ["encoder done", "displays done", "sound done"],
            "another stream still runs: nothing waits for the disk"
        );
    }

    #[test]
    fn only_the_pcs_last_stream_waits_for_the_disk_as_it_ends() -> Result<()> {
        static LINES: Mutex<Vec<(thread::ThreadId, String)>> = Mutex::new(vec![]);
        // For the whole process: other tests' streams end on threads of their own.
        butterpollo_session::logfile::set_on_disk(|line| {
            let line = (thread::current().id(), line.to_owned());
            LINES.lock().unwrap().push(line);
        });
        let lines = || {
            let mut lines = LINES.lock().unwrap();
            lines.retain(|(thread, _)| *thread == thread::current().id());
            lines.drain(..).map(|(_, line)| line).collect::<Vec<_>>()
        };
        let f = crate::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        let first = f.session(client.clone(), Role::Stream);
        let last = f.session(client, Role::Stream);
        assert_ne!(first.launch.id, last.launch.id);
        let media = Media::loopback()?;
        let end = |session: &Arc<Session>| {
            SessionThread {
                m: &media,
                h: &f.host,
                s: session,
            }
            .teardown(Ok(()), Workers::new(session), Leases::default());
        };
        end(&first);
        assert_eq!(lines(), Vec::<String>::new(), "the other one still runs");
        end(&last);
        let said = lines();
        let steps: Vec<_> = said
            .iter()
            .map(|line| {
                let step = line.strip_prefix("the last stream ends: ").unwrap();
                step.split_once(" client=").unwrap().0
            })
            .collect();
        assert_eq!(
            steps[..5],
            [
                "encoder",
                "capture",
                "app window",
                "privacy curtain",
                "displays"
            ]
        );
        assert_eq!(steps.last(), Some(&"frame buffers"));
        Ok(())
    }

    #[test]
    fn a_slow_disk_holds_the_end_up_only_once() {
        fn slow(line: &str) {
            push(line);
            thread::sleep(DISK_WAIT);
        }
        assert_eq!(
            steps(slow, true),
            [
                "the last stream ends: encoder client=\"fixture\"",
                "encoder done",
                "displays done",
                "sound done",
            ]
        );
    }

    #[test]
    fn teardown_keeps_streaming_scope_active_until_leases_drop() -> Result<()> {
        let f = crate::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        let session = f.session(client, Role::Stream);
        let media = Media::loopback()?;
        let thread = SessionThread {
            m: &media,
            h: &f.host,
            s: &session,
        };
        let scope_was_active = Arc::new(AtomicBool::new(false));
        let mut workers = Workers::new(&session);
        workers.fixture_preparation = Some(Box::new(ScopeCheck(scope_was_active.clone())));
        let before = butterpollo_win_graphics::timing::StreamingScope::active();
        let leases = Leases {
            streaming: Some(butterpollo_win_graphics::timing::StreamingScope::enter()),
            ..Leases::default()
        };
        thread.teardown(Ok(()), workers, leases);
        assert!(
            scope_was_active.load(Ordering::Acquire),
            "StreamingScope dropped before encoder, capture and display leases finished tearing down"
        );
        assert_eq!(
            butterpollo_win_graphics::timing::StreamingScope::active(),
            before,
            "StreamingScope was not released by teardown"
        );
        Ok(())
    }

    #[test]
    fn teardown_releases_display_preparation_before_joining_and_dropping_audio_route() -> Result<()>
    {
        struct PrepOrder(Arc<Mutex<Vec<&'static str>>>);
        impl butterpollo_session::session::Preparation<crate::display_session::StreamPreparation>
            for PrepOrder
        {
            fn prepared(&self) -> &crate::display_session::StreamPreparation {
                unreachable!("unused in teardown test")
            }
            fn into_prepared(self: Box<Self>) -> crate::display_session::StreamPreparation {
                unreachable!("unused in teardown test")
            }
        }
        impl Drop for PrepOrder {
            fn drop(&mut self) {
                self.0.lock().unwrap().push("preparation");
            }
        }

        struct AudioRouteOrder {
            route: Arc<butterpollo_win_io::audio_route::Route>,
            order: Arc<Mutex<Vec<&'static str>>>,
        }
        impl butterpollo_session::session::AudioPreparation<butterpollo_win_io::audio_route::Route>
            for AudioRouteOrder
        {
            fn route(&self) -> Arc<butterpollo_win_io::audio_route::Route> {
                self.route.clone()
            }
        }
        impl Drop for AudioRouteOrder {
            fn drop(&mut self) {
                self.order.lock().unwrap().push("audio_route");
            }
        }

        let f = crate::state::test_support::Fixture::new();
        let client = f.client(u32::MAX);
        let session = f.session(client, Role::Stream);
        let order = Arc::new(Mutex::new(Vec::new()));
        *session.launch.audio_preparation.lock().unwrap() = Some(Box::new(AudioRouteOrder {
            route: Arc::new(butterpollo_win_io::audio_route::Route::detached(
                &f.host.directory,
            )),
            order: order.clone(),
        }));

        let media = Arc::new(Media {
            video: Arc::new(ReplySocket::bind("127.0.0.1:0")?),
            audio: Arc::new(ReplySocket::bind("127.0.0.1:0")?),
            control_wake: Arc::new(UdpSocket::bind("127.0.0.1:0")?),
            ping_wake: None,
            mic_wake: None,
            workers_stop: Arc::new(AtomicBool::new(false)),
            mic: None,
            peers: Mutex::default(),
            native: Mutex::default(),
            screen: Default::default(),
            captures: Mutex::new(HashMap::new()),
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            shutdown_requested: AtomicBool::new(false),
            shutdown_told: std::sync::atomic::AtomicUsize::new(0),
            shutdown_elapsed_ms: std::sync::atomic::AtomicU64::new(0),
            shutdown_done: AtomicBool::new(false),
            roam_seqs: Default::default(),
            control_seqs: Default::default(),
        });
        let thread = SessionThread {
            m: &media,
            h: &f.host,
            s: &session,
        };
        let audio_session = session.clone();
        let mut workers = Workers::new(&session);
        workers.fixture_preparation = Some(Box::new(PrepOrder(order.clone())));
        workers.audio = Some(thread::spawn(move || {
            while !audio_session.stopping() {
                thread::sleep(Duration::from_millis(2));
            }
        }));

        thread.teardown(Ok(()), workers, Leases::default());

        assert_eq!(
            *order.lock().unwrap(),
            vec!["preparation", "audio_route"],
            "display preparation must drop strictly before audio route"
        );
        assert!(session.launch.audio_preparation.lock().unwrap().is_none());
        Ok(())
    }

    #[test]
    fn a_stuck_remote_monitor_stream_that_ends_late_leaves_the_newer_ones_monitor() -> Result<()> {
        let f = crate::state::test_support::Fixture::new();
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("remove_remote_monitor".into(), "stream_end".into());
        let client = f.client(u32::MAX);
        let stuck = f.session(client.clone(), Role::RemoteMonitor);
        // The host gave it up, and the device opened its Remote Monitor again.
        f.host
            .sessions
            .lock()
            .unwrap()
            .active
            .remove(&stuck.launch.id);
        let newer = f.session(client.clone(), Role::RemoteMonitor);
        f.host.monitors.lock().unwrap().insert(
            client.uuid.clone(),
            Arc::new(butterpollo_win_display::display::Retained::inert("newer")),
        );
        let media = Arc::new(Media {
            video: Arc::new(ReplySocket::bind("127.0.0.1:0")?),
            audio: Arc::new(ReplySocket::bind("127.0.0.1:0")?),
            control_wake: Arc::new(UdpSocket::bind("127.0.0.1:0")?),
            ping_wake: None,
            mic_wake: None,
            workers_stop: Arc::new(AtomicBool::new(false)),
            mic: None,
            peers: Mutex::default(),
            native: Mutex::default(),
            screen: Default::default(),
            captures: Mutex::new(HashMap::new()),
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            shutdown_requested: AtomicBool::new(false),
            shutdown_told: std::sync::atomic::AtomicUsize::new(0),
            shutdown_elapsed_ms: std::sync::atomic::AtomicU64::new(0),
            shutdown_done: AtomicBool::new(false),
            roam_seqs: Default::default(),
            control_seqs: Default::default(),
        });
        let thread = SessionThread {
            m: &media,
            h: &f.host,
            s: &stuck,
        };
        thread.teardown(Ok(()), Workers::new(&stuck), Leases::default());
        assert!(!newer.stopping());
        assert!(f.host.monitors.lock().unwrap().contains_key(&client.uuid));
        Ok(())
    }

    /// What the steps of a stream's end write to the log.
    fn logged(card_hung: bool, on_disk: Option<fn(&str)>, steps: impl FnOnce(&Ending)) -> String {
        #[derive(Clone, Default)]
        struct Log(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Log {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            steps(&Ending {
                client: "fixture",
                card_hung,
                on_disk,
                waited: Default::default(),
            });
        });
        let bytes = log.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_stream_that_ends_on_a_hung_card_logs_each_step_as_it_begins_and_ends() {
        let mut order = vec![];
        let log = logged(true, None, |ending| {
            ending.step("encoder", || order.push("encoder"));
            ending.step("displays", || order.push("displays"));
        });
        assert_eq!(order, ["encoder", "displays"]);
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 4, "{log}");
        for (line, step, end) in [
            (0, "encoder", false),
            (1, "encoder", true),
            (2, "displays", false),
            (3, "displays", true),
        ] {
            assert!(lines[line].contains(&format!("step=\"{step}\"")), "{log}");
            assert_eq!(lines[line].contains(" ms="), end, "{log}");
        }
    }

    #[test]
    fn the_last_stream_on_a_hung_card_says_once_that_a_step_begins() {
        LINES.with(|lines| lines.borrow_mut().clear());
        let log = logged(true, Some(push), |ending| ending.step("encoder", || ()));
        assert_eq!(
            LINES.with(|lines| lines.take()),
            ["the last stream ends: encoder client=\"fixture\""]
        );
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("step=\"encoder\" ms="), "{log}");
    }

    #[test]
    fn any_other_stream_logs_only_the_step_that_took_a_second() {
        let log = logged(false, None, |ending| {
            ending.step("encoder", || ());
            ending.step("displays", || thread::sleep(SLOW_STEP));
        });
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("step=\"displays\""), "{log}");
    }

    #[test]
    fn teardown_drops_stream_preparation_before_audio_worker_and_route() {
        let source = include_str!("teardown.rs").replace("\r\n", "\n");
        let prod = &source[..source.find("#[cfg(test)]").expect("teardown test module")];
        let stream_prep = prod
            .find("drop(stream_preparation);")
            .expect("drop(stream_preparation) in teardown");
        let audio_join = prod
            .find("finish_worker(audio, \"audio\");")
            .expect("finish_worker(audio) in teardown");
        let audio_prep_drop = prod
            .find("drop(audio_preparation);")
            .expect("drop(audio_preparation) in teardown");
        let streaming_drop = prod
            .find("drop(streaming);")
            .expect("drop(streaming) in teardown");
        assert!(
            stream_prep < audio_join
                && audio_join < audio_prep_drop
                && audio_prep_drop < streaming_drop,
            "teardown must drop stream_preparation before joining audio and dropping audio_preparation, while keeping StreamingScope active"
        );
    }
}
