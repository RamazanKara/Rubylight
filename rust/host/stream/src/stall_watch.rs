//! Logs where a stream thread is when it stops making progress
//! (`butterpollo_media_policy::stall_watch`), with how long a trivial query on the
//! stream's GPU has been outstanding. A stalled GPU holds both; a thread stuck
//! on the host's own work (a lock, a fence, the network) only the thread.
//! Observation only: nothing in the stream changes. On an NVIDIA GPU the same
//! query also follows a picture of a still screen
//! (`butterpollo_media_policy::after_picture`).
use butterpollo_media_policy::{
    after_picture::{Next, Pace, Queries},
    stall_watch::{Event, Watch},
};
use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Longer than any normal wait in a stream thread (a 50 ms repeat, a 20 fps
/// static picture), short of a freeze anyone would report.
const LIMIT: Duration = Duration::from_millis(500);
/// Before a picture is claimed every wait is bounded by about a stream period
/// (a 50 ms capture wait, a repeat, a pacing deadline), so a stall there is
/// reported sooner: a 285 ms gap while a game launched stayed under `LIMIT`
/// and named no phase. At most two stream periods, so a very low frame rate
/// is not reported every frame.
const CLAIM_LIMIT: Duration = Duration::from_millis(150);
const TICK: Duration = Duration::from_millis(50);
const PROBE_EVERY: Duration = Duration::from_millis(100);
/// A probe query slower than this is logged even without a thread stall.
const PROBE_LATE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Loop,
    Picture,
    EncoderCreate,
    Encode,
    Output,
    Send,
    Capture,
    Reopen,
    /// Handing the game on the stream's display to the running app.
    AppTracking,
    /// Opening what the thread works with, before its first phase.
    Setup,
}
impl Phase {
    fn name(phase: u8) -> &'static str {
        [
            "stream loop",
            "waiting for a picture",
            "creating the encoder",
            "encoding",
            "collecting encoder output",
            "sending",
            "capturing",
            "reopening capture",
            "tracking the app's game",
            "setting up",
        ]
        .get(usize::from(phase))
        .copied()
        .unwrap_or("unknown")
    }
    /// How long a thread whose stream period is `period` may stay in `phase`
    /// before it is reported. The encoder, the network and capture reopening
    /// have longer waits of their own (encoder recovery at 250 ms, slow sends)
    /// and keep `LIMIT`.
    fn limit(phase: u8, period: Duration) -> Duration {
        const CLAIM_PHASES: [Phase; 3] = [Phase::Loop, Phase::Picture, Phase::AppTracking];
        if CLAIM_PHASES.iter().any(|claim| *claim as u8 == phase) {
            CLAIM_LIMIT.max(period * 2)
        } else {
            LIMIT
        }
    }
}

fn now() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1
}

pub struct Progress {
    thread: &'static str,
    stream: String,
    phase: AtomicU8,
    at: AtomicU64,
    /// The stream's frame period in nanoseconds; 0 until set.
    period: AtomicU64,
    gpu: Option<Arc<GpuProbe>>,
}
impl Progress {
    pub fn mark(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::Relaxed);
        self.at.store(now(), Ordering::Release);
    }
    /// The stream's frame period, which a claim may take twice before it is
    /// reported.
    pub fn set_period(&self, period: Duration) {
        self.period
            .store(period.as_nanos() as u64, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Watched {
    streams: Mutex<Vec<(Weak<Progress>, Watch)>>,
    wake: Condvar,
}

/// Watched until the returned handle is dropped.
/// The thread starts in `Phase::Setup`.
pub fn register(thread: &'static str, stream: &str, gpu: Option<Arc<GpuProbe>>) -> Arc<Progress> {
    static WATCHED: OnceLock<Arc<Watched>> = OnceLock::new();
    let progress = Arc::new(Progress {
        thread,
        stream: stream.to_owned(),
        phase: AtomicU8::new(Phase::Setup as u8),
        at: AtomicU64::new(now()),
        period: AtomicU64::new(0),
        gpu,
    });
    let watched = WATCHED.get_or_init(|| {
        let watched = Arc::new(Watched::default());
        let watcher = watched.clone();
        if let Err(error) = thread::Builder::new()
            .name("stall watch".into())
            .spawn(move || watch(&watcher))
        {
            tracing::warn!(%error, "stream stalls are not reported");
        }
        watched
    });
    watched
        .streams
        .lock()
        .unwrap()
        .push((Arc::downgrade(&progress), Watch::default()));
    watched.wake.notify_one();
    progress
}

fn watch(watched: &Watched) {
    loop {
        thread::sleep(TICK);
        let mut streams = watched.streams.lock().unwrap();
        streams.retain(|(progress, _)| progress.strong_count() > 0);
        while streams.is_empty() {
            streams = watched.wake.wait(streams).unwrap();
            streams.retain(|(progress, _)| progress.strong_count() > 0);
        }
        for (progress, watch) in streams.iter_mut() {
            let Some(progress) = progress.upgrade() else {
                continue;
            };
            let at = progress.at.load(Ordering::Acquire);
            let phase = progress.phase.load(Ordering::Relaxed);
            let period = Duration::from_nanos(progress.period.load(Ordering::Relaxed));
            let limit = Phase::limit(phase, period).as_nanos() as u64;
            let event = watch.check(at, phase, false, now(), limit);
            let (gpu_query_outstanding_ms, gpu_query_last_ms) = progress
                .gpu
                .as_ref()
                .map_or((None, None), |gpu| gpu.state());
            match event {
                Some(Event::Stalled { phase, ms }) => tracing::warn!(
                    thread = progress.thread,
                    stream_id = %progress.stream,
                    phase = Phase::name(phase),
                    stalled_ms = ms,
                    gpu_query_outstanding_ms,
                    gpu_query_last_ms,
                    "stream thread stopped making progress"
                ),
                Some(Event::Resumed { phase, ms }) => tracing::warn!(
                    thread = progress.thread,
                    stream_id = %progress.stream,
                    phase = Phase::name(phase),
                    stalled_ms = ms,
                    gpu_query_outstanding_ms,
                    gpu_query_last_ms,
                    "stream thread resumed after a stall"
                ),
                None => {}
            }
        }
    }
}

/// Times an event query on the stream's GPU every 100 ms, on a thread and
/// device of its own, until the last handle is dropped.
#[derive(Default)]
pub struct GpuProbe {
    /// When the outstanding query was issued (`now()`); 0 when none is.
    issued: AtomicU64,
    last_us: AtomicU64,
    /// The probe's thread, where its query also ends what Windows counts after
    /// a picture (`Probe::ends_a_count`).
    follows: OnceLock<thread::Thread>,
    /// When a picture last went into the encoder, and last came out while the
    /// screen was quiet; both only where `follows` is set.
    submitted: AtomicU64,
    collected: AtomicU64,
}

/// The stream thread's side of the query after a picture. It stores a time
/// and wakes the probe's thread: no lock, no wait, and no wake at a game's pace.
#[derive(Default)]
pub struct Pictures {
    gpu: Option<Arc<GpuProbe>>,
    pace: Pace,
    nvenc: bool,
}
impl Pictures {
    pub fn new(gpu: Arc<GpuProbe>) -> Self {
        Self {
            gpu: Some(gpu),
            ..Self::default()
        }
    }
    /// A picture goes into the encoder; `new` unless it repeats the last one.
    pub fn submitted(&mut self, new: bool, nvenc: bool) {
        self.submitted_at(now(), new, nvenc);
    }
    fn submitted_at(&mut self, now: u64, new: bool, nvenc: bool) {
        let Some(gpu) = self.gpu.as_ref().filter(|gpu| gpu.follows.get().is_some()) else {
            return;
        };
        self.nvenc = nvenc;
        if new {
            self.pace.new_picture(now);
        }
        gpu.submitted.store(now, Ordering::Relaxed);
    }
    /// The encoder has given a picture back.
    pub fn collected(&self) {
        self.collected_at(now());
    }
    fn collected_at(&self, now: u64) {
        let Some(gpu) = &self.gpu else { return };
        let Some(thread) = gpu.follows.get() else {
            return;
        };
        if self.nvenc && self.pace.quiet(now) {
            gpu.collected.store(now, Ordering::Release);
            thread.unpark();
        }
    }
    /// For tests: a probe whose query thread is the caller's.
    #[cfg(test)]
    pub fn followed_by_this_thread() -> (Arc<GpuProbe>, Self) {
        let probe = Arc::new(GpuProbe::default());
        probe.follows.set(thread::current()).unwrap();
        (probe.clone(), Self::new(probe))
    }
}
impl GpuProbe {
    pub fn start(display: &str, stream: &str) -> Arc<Self> {
        let probe = Arc::new(Self::default());
        let weak = Arc::downgrade(&probe);
        let (display, stream) = (display.to_owned(), stream.to_owned());
        let started = thread::Builder::new().name("gpu probe".into()).spawn(move || {
            let query = match butterpollo_win_graphics::gpu_probe::Probe::new(&display) {
                Ok(query) => query,
                Err(error) => {
                    let output = &display;
                    tracing::info!(error = %format!("{error:#}"), display = %output, "GPU stall probe unavailable");
                    return;
                }
            };
            let output = &display;
            let follows = query.ends_a_count();
            tracing::info!(display = %output, stream_id = %stream, follows_pictures = follows, "GPU stall probe opened");
            if follows && let Some(probe) = weak.upgrade() {
                let _ = probe.follows.set(thread::current());
            }
            let mut told = false;
            let mut sent = 0;
            let mut finished = now();
            loop {
                if follows {
                    let Some(after_picture) = Self::wait(&weak, sent, finished) else { return };
                    if after_picture && !std::mem::replace(&mut told, true) {
                        tracing::info!(stream_id = %stream, "the screen is quiet: an empty GPU query now follows each picture, so that Windows stops counting the graphics card's 3D part as busy");
                    }
                } else {
                    thread::sleep(PROBE_EVERY);
                }
                let Some(probe) = weak.upgrade() else { return };
                let issued = now();
                sent = issued;
                probe.issued.store(issued, Ordering::Release);
                // The probe holds no handle while it waits: the stream can end.
                drop(probe);
                query.issue();
                let mut reported = false;
                let done = loop {
                    match query.done() {
                        Ok(true) => break true,
                        Ok(false) => {}
                        Err(error) => {
                            tracing::info!(error = %format!("{error:#}"), %stream, "GPU stall probe stopped");
                            break false;
                        }
                    }
                    let waited = Duration::from_nanos(now() - issued);
                    if !reported && waited >= LIMIT {
                        reported = true;
                        tracing::warn!(stream_id = %stream, waited_ms = waited.as_millis(), "the GPU has not finished a trivial query");
                    }
                    if weak.strong_count() == 0 {
                        return;
                    }
                    thread::sleep(Duration::from_millis(1));
                };
                finished = now();
                let took = Duration::from_nanos(finished - issued);
                let Some(probe) = weak.upgrade() else { return };
                probe.issued.store(0, Ordering::Release);
                probe.last_us.store(took.as_micros() as u64, Ordering::Relaxed);
                if !done {
                    return;
                }
                if took >= PROBE_LATE {
                    tracing::warn!(stream_id = %stream, gpu_query_ms = took.as_millis(), "a trivial GPU query finished late");
                }
            }
        });
        if let Err(error) = started {
            tracing::warn!(%error, "GPU stall probe not started");
        }
        probe
    }
    /// Waits until the next query is due: true for one after a picture, `None`
    /// once the stream has ended.
    fn wait(probe: &Weak<Self>, sent: u64, finished: u64) -> Option<bool> {
        loop {
            // Held for the look only: the stream can end during the wait.
            let queries = {
                let probe = probe.upgrade()?;
                Queries {
                    sent,
                    finished,
                    collected: probe.collected.load(Ordering::Acquire),
                    submitted: probe.submitted.load(Ordering::Relaxed),
                }
            };
            match queries.next(now(), PROBE_EVERY) {
                Next::Query { after_picture } => return Some(after_picture),
                Next::Park(wait) => thread::park_timeout(wait),
                Next::Sleep(wait) => thread::sleep(wait),
            }
        }
    }
    /// Milliseconds the outstanding query has waited, and the last one took.
    fn state(&self) -> (Option<u64>, Option<u64>) {
        let issued = self.issued.load(Ordering::Acquire);
        let last = self.last_us.load(Ordering::Relaxed);
        (
            (issued != 0).then(|| now().saturating_sub(issued) / 1_000_000),
            (last != 0).then_some(last / 1000),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_a_quiet_screen_wakes_the_probe_and_a_game_s_never_does() {
        let ms = |ms: u64| ms * 1_000_000;
        let woken = |gap: u64, nvenc: bool| {
            let (probe, mut pictures) = Pictures::followed_by_this_thread();
            let mut woken = 0;
            for picture in 1..=60 {
                pictures.submitted_at(ms(picture * gap), true, nvenc);
                pictures.collected_at(ms(picture * gap + 5));
                assert_eq!(probe.submitted.load(Ordering::Relaxed), ms(picture * gap));
                woken +=
                    u32::from(probe.collected.load(Ordering::Relaxed) == ms(picture * gap + 5));
            }
            woken
        };
        // All but the first second of a desktop that changes nine times a second.
        assert_eq!(woken(109, true), 50);
        assert_eq!(woken(16, true), 0, "a game at 60 fps");
        assert_eq!(woken(33, true), 0, "a game at 30 fps");
        assert_eq!(woken(109, false), 0, "another encoder");
    }

    #[test]
    fn repeats_between_the_changes_are_no_game() {
        let ms = |ms: u64| ms * 1_000_000;
        let (probe, mut pictures) = Pictures::followed_by_this_thread();
        for picture in 0..200 {
            let at = ms(1 + picture * 16);
            pictures.submitted_at(at, picture % 7 == 0, true);
            pictures.collected_at(at + ms(5));
        }
        assert_eq!(
            probe.collected.load(Ordering::Relaxed),
            ms(1 + 199 * 16 + 5)
        );
    }

    #[test]
    fn a_probe_that_does_not_follow_pictures_is_left_alone() {
        let probe = Arc::new(GpuProbe::default());
        let mut pictures = Pictures::new(probe.clone());
        pictures.submitted(true, true);
        pictures.collected();
        assert_eq!(probe.submitted.load(Ordering::Relaxed), 0);
        assert_eq!(probe.collected.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_query_after_a_picture_does_not_wait_for_the_next_check() {
        let (probe, _pictures) = Pictures::followed_by_this_thread();
        let weak = Arc::downgrade(&probe);
        let begin = now();
        let waker = {
            let (probe, waiting) = (probe.clone(), thread::current());
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                probe.collected.store(now(), Ordering::Release);
                waiting.unpark();
            })
        };
        assert_eq!(GpuProbe::wait(&weak, begin, begin), Some(true));
        let waited = Duration::from_nanos(now() - begin);
        assert!(waited < PROBE_EVERY, "{waited:?}");
        waker.join().unwrap();
        // The stream has ended: so does the wait.
        drop((probe, _pictures));
        assert_eq!(GpuProbe::wait(&weak, now(), now()), None);
    }

    #[test]
    fn a_stall_before_the_claim_is_reported_sooner_than_one_in_the_encoder_or_capture() {
        let ms = |ms: u64| ms * 1_000_000;
        // 160 ms in the steps before a claim, the app's game look among them.
        for phase in [Phase::Loop, Phase::Picture, Phase::AppTracking] {
            let limit = Phase::limit(phase as u8, Duration::from_millis(8)).as_nanos() as u64;
            assert_eq!(
                Watch::default().check(ms(100), phase as u8, false, ms(260), limit),
                Some(Event::Stalled {
                    phase: phase as u8,
                    ms: 160
                }),
                "{}",
                Phase::name(phase as u8)
            );
        }
        // Encoder creation, capture reopening and a thread still setting up
        // have longer waits of their own.
        for phase in [
            Phase::Setup,
            Phase::EncoderCreate,
            Phase::Encode,
            Phase::Output,
            Phase::Send,
            Phase::Capture,
            Phase::Reopen,
        ] {
            let limit = Phase::limit(phase as u8, Duration::from_millis(8)).as_nanos() as u64;
            assert_eq!(
                Watch::default().check(ms(100), phase as u8, false, ms(260), limit),
                None,
                "{}",
                Phase::name(phase as u8)
            );
        }
        // A stream at 5 fps waits 200 ms for a picture as a matter of course.
        let slow = Duration::from_millis(200);
        assert_eq!(
            Phase::limit(Phase::Picture as u8, slow),
            Duration::from_millis(400)
        );
        assert_eq!(Phase::limit(Phase::Encode as u8, slow), LIMIT);
        assert_eq!(
            Phase::name(Phase::AppTracking as u8),
            "tracking the app's game"
        );
        assert_eq!(Phase::name(Phase::Setup as u8), "setting up");
    }
}
