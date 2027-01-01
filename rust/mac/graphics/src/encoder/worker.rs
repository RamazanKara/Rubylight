//! The encoder's thread and its queues.
//!
//! VideoToolbox's low-latency control works on one picture inside the call that takes it, for up
//! to 15 ms at 4K. That, the colour conversion and a second attempt at an oversize picture stay
//! off the stream's thread.

use super::{
    Encoded, Unit,
    annexb::Picture,
    convert::{Converter, Input as Converted},
    failure::Gone,
    limit::Limit,
    plan::{self, Control, Plan},
    references::References,
    session::{Answer, Session},
};
use crate::{
    capture::{GpuImage, Loan},
    overlay::Overlay,
    timing::Signal,
};
use anyhow::{Error, Result, anyhow};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// How long closing waits for a picture under way. A driver that hangs must not take the stream's
/// thread with it: its encoder is then left to end by itself.
const CLOSING: Duration = Duration::from_secs(1);
/// Low-latency control leaves pictures out to keep to a very low bitrate, one or two at a time.
/// This many in a row means that no picture will ever come.
const MOST_LEFT_OUT: u64 = 60;
/// How long each picture may take while it is not certain that macOS takes the rate. The first took
/// 20 ms.
const UNTRIED: Duration = Duration::from_secs(1);
/// How a keyframe of the streaming control compares with the bitrate's share for one picture.
const STREAMING_KEYFRAME: f64 = 14.;

pub(super) struct Job {
    pub image: GpuImage,
    pub metadata: Option<butterpollo_media_policy::hdr::Metadata>,
    pub idr: bool,
    /// An unchanged picture, sent again.
    pub repeat: bool,
    pub kbps: u32,
    /// The most bytes the host wants a picture to take.
    pub cap: Option<u64>,
    /// The host's own bound for a scene cut's inter picture, 0 when it has none.
    pub cut: u64,
    pub overlay: Option<Overlay>,
    pub submitted: Instant,
}

#[derive(Default)]
struct Input {
    jobs: VecDeque<Job>,
    stop: bool,
}

#[derive(Default)]
struct Output {
    ready: Vec<Encoded>,
    references: References,
    /// Picture order of the next HEVC picture, excluding unfinished jobs.
    next_poc: u64,
    error: Option<Error>,
    /// The session failed; only a new encoder goes on.
    failed: bool,
    ended: bool,
}

impl Output {
    fn rollover_due(&self, pending: usize, limit: Option<u64>) -> bool {
        limit.is_some_and(|limit| self.next_poc + pending as u64 >= limit)
    }

    fn delivered(&mut self, idr: bool) {
        self.next_poc = if idr { 1 } else { self.next_poc + 1 };
    }
}

pub(super) struct Shared {
    input: Mutex<Input>,
    work: Condvar,
    loans: Mutex<Vec<std::sync::Weak<Loan>>>,
    output: Mutex<Output>,
    ended: Condvar,
    signal: Signal,
    /// Submitted and not finished.
    backlog: AtomicUsize,
    /// The next picture has to be a keyframe: the encoder left one out.
    owes_keyframe: AtomicBool,
    left_out: AtomicU64,
    /// What the ordinary control finished since this was last read.
    made: Mutex<Made>,
    keyframes_over_cap: AtomicU64,
    reencoded: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct Worker(Arc<Shared>);

impl Worker {
    pub fn start(plan: Plan, session: Session, probe: bool) -> Result<Self> {
        let shared = Arc::new(Shared {
            input: Mutex::default(),
            work: Condvar::new(),
            loans: Mutex::default(),
            output: Mutex::default(),
            ended: Condvar::new(),
            signal: Signal::new()?,
            backlog: AtomicUsize::new(0),
            owes_keyframe: AtomicBool::new(true),
            left_out: AtomicU64::new(0),
            made: Mutex::default(),
            keyframes_over_cap: AtomicU64::new(0),
            reencoded: AtomicU64::new(0),
        });
        let state = shared.clone();
        std::thread::Builder::new()
            .name("encoder".into())
            .spawn(move || {
                let _priority = crate::capture::Priority::encoder(probe);
                let ran = objc2::rc::autoreleasepool(|_| run(plan, session, &state));
                if let Err(error) = ran {
                    state.fail(error);
                }
                lock(&state.output).ended = true;
                state.ended.notify_all();
            })?;
        Ok(Self(shared))
    }

    pub fn acknowledge(&self, repair: &butterpollo_media_policy::ltr::Repair) {
        lock(&self.0.output).references.acknowledge(repair);
    }

    pub fn repair(&self, first: u64, last: u64) -> bool {
        lock(&self.0.output)
            .references
            .repair(first, last, self.backlog())
    }

    pub fn restart(&self, next: u64) {
        lock(&self.0.output).references = References::starting_at(next);
    }

    pub fn submit(&self, mut job: Job, rollover: Option<u64>) -> Result<bool> {
        // Checked first, so the reason reaches the host with the call that finds out.
        let mut output = lock(&self.0.output);
        if output.failed {
            return Err(output
                .error
                .take()
                .unwrap_or_else(|| anyhow!("the video encoder has stopped")));
        }
        // Reserve unfinished pictures as on Linux. VideoToolbox may omit a
        // picture or retry an inter picture as an IDR, so only the final
        // output in Shared::end advances or resets the actual count.
        if output.rollover_due(self.backlog(), rollover) {
            job.idr = true;
        }
        let idr = job.idr;
        drop(output);
        // Counted under the same lock as it is queued: a thread that ends takes every job it
        // finds back off the count.
        let mut input = lock(&self.0.input);
        anyhow::ensure!(!input.stop, "the video encoder has stopped");
        self.0.backlog.fetch_add(1, Ordering::AcqRel);
        input.jobs.push_back(job);
        drop(input);
        self.0.work.notify_one();
        Ok(idr)
    }

    #[cfg(test)]
    pub(super) fn set_next_poc(&self, next: u64) {
        lock(&self.0.output).next_poc = next;
    }

    /// Whether the worker takes no more pictures, within a second.
    #[cfg(test)]
    pub(super) fn ends(&self) -> bool {
        let output = lock(&self.0.output);
        let second = Duration::from_secs(1);
        let waited = self
            .0
            .ended
            .wait_timeout_while(output, second, |output| !output.ended);
        waited.unwrap_or_else(PoisonError::into_inner).0.ended
    }

    pub fn backlog(&self) -> usize {
        self.0.backlog.load(Ordering::Acquire)
    }

    pub fn pending(&self) -> bool {
        self.backlog() > 0 || {
            let output = lock(&self.0.output);
            !output.ready.is_empty() || output.error.is_some()
        }
    }

    pub fn signal(&self) -> &Signal {
        &self.0.signal
    }

    /// Clears the event, unless it tells of something that was not taken yet. Output is stored
    /// before the event is set, so none is missed.
    pub fn arm(&self) {
        let output = lock(&self.0.output);
        if output.ready.is_empty() && output.error.is_none() {
            let _ = self.0.signal.reset();
        }
    }

    pub fn take(&self) -> Result<Vec<Encoded>> {
        let mut done = Vec::new();
        self.take_into(&mut done)?;
        Ok(done)
    }

    pub fn take_into(&self, done: &mut Vec<Encoded>) -> Result<()> {
        let mut output = lock(&self.0.output);
        if output.ready.is_empty()
            && let Some(error) = output.error.take()
        {
            return Err(error);
        }
        done.append(&mut output.ready);
        Ok(())
    }

    pub fn finish(&self) -> Result<Vec<Encoded>> {
        let timer = crate::timing::Timer::new()?;
        let until = Instant::now() + Duration::from_secs(10);
        while self.backlog() > 0 {
            anyhow::ensure!(Instant::now() < until, "the encoder does not answer");
            self.0.signal.reset()?;
            if self.backlog() > 0 {
                let turn = Instant::now() + Duration::from_millis(100);
                timer.until_or_signal(turn, &self.0.signal)?;
            }
        }
        self.take()
    }

    pub fn keyframes_over_cap(&self) -> u64 {
        self.0.keyframes_over_cap.load(Ordering::Relaxed)
    }

    pub fn reencoded(&self) -> u64 {
        self.0.reencoded.load(Ordering::Relaxed)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        {
            let mut input = lock(&self.0.input);
            input.stop = true;
            input.jobs.clear();
        }
        self.0.work.notify_one();
        let (output, _) = self
            .0
            .ended
            .wait_timeout_while(lock(&self.0.output), CLOSING, |output| !output.ended)
            .unwrap_or_else(PoisonError::into_inner);
        if !output.ended {
            for loan in lock(&self.0.loans)
                .iter()
                .filter_map(std::sync::Weak::upgrade)
            {
                loan.finish(true);
            }
            tracing::warn!("the video encoder does not answer; it is left to close by itself");
        }
    }
}

impl Shared {
    fn next(&self) -> Option<Job> {
        let mut input = lock(&self.input);
        loop {
            if input.stop {
                return None;
            }
            if let Some(job) = input.jobs.pop_front() {
                return Some(job);
            }
            input = self
                .work
                .wait(input)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn stopped(&self) -> bool {
        lock(&self.input).stop
    }

    /// Ends one picture. The encoder counts as free in the same moment its output is there:
    /// whoever takes it, or waits for the encoder to finish, sees both or neither.
    fn end(&self, result: Result<Option<Encoded>>) {
        // A stream that ends drops what the encoder still worked on; that is no fault.
        let stopped = self.stopped();
        let mut output = lock(&self.output);
        match result {
            Ok(Some(encoded)) => {
                self.left_out.store(0, Ordering::Relaxed);
                output.delivered(encoded.idr);
                output.ready.push(encoded);
            }
            Ok(None) => {
                let row = self.left_out.fetch_add(1, Ordering::Relaxed) + 1;
                if row >= MOST_LEFT_OUT && !output.failed {
                    output.failed = true;
                    output.error = Some(anyhow!(
                        "the Mac's video encoder left out {row} pictures in a row"
                    ));
                }
            }
            Err(error) if !output.failed => {
                if !stopped {
                    tracing::warn!(error = %format!("{error:#}"), "a picture could not be encoded");
                }
                output.failed = true;
                output.error = Some(error);
            }
            Err(_) => {}
        }
        self.backlog.fetch_sub(1, Ordering::AcqRel);
        drop(output);
        let _ = self.signal.set();
    }

    /// Ends the encoder: also the pictures that nobody will encode now.
    fn fail(&self, error: Error) {
        let mut output = lock(&self.output);
        if !output.failed {
            output.failed = true;
            output.error = Some(error);
        }
        drop(output);
        let left = {
            let mut input = lock(&self.input);
            input.stop = true;
            std::mem::take(&mut input.jobs).len()
        };
        self.backlog.fetch_sub(left, Ordering::AcqRel);
        let _ = self.signal.set();
    }
}

/// What of a job its output needs, once the captured picture is given back.
#[derive(Clone, Copy)]
struct Asked {
    repeat: bool,
    metadata: Option<butterpollo_media_policy::hdr::Metadata>,
    submitted: Instant,
    presentation: Instant,
    cap: Option<u64>,
    /// The time of one picture, and its share of the bitrate in bytes.
    period: Duration,
    share: u64,
}

impl Asked {
    fn output(self, mut picture: Picture, reencoded: bool, shared: &Shared) -> Encoded {
        if picture.keyframe
            && let Some(metadata) = self.metadata
        {
            butterpollo_media_policy::hdr_static_sei::ensure_static_hdr_metadata(
                butterpollo_media_policy::hdr_dynamic::Codec::Hevc,
                &mut picture.bytes,
                &metadata,
            );
        }
        if picture.keyframe && self.cap.is_some_and(|cap| picture.bytes.len() as u64 > cap) {
            shared.keyframes_over_cap.fetch_add(1, Ordering::Relaxed);
        }
        Encoded {
            bytes: picture.bytes,
            framing: None,
            unit: Unit::Whole,
            idr: picture.keyframe,
            after_invalidation: false,
            ltr_marked: false,
            // VideoToolbox has no limit for one picture to read back.
            frame_cap_bytes: None,
            reencoded,
            frame_cap_target: self.cap,
            latency: Some(self.submitted.elapsed()),
            ready_at: Some(Instant::now()),
            presentation: Some(self.presentation),
        }
    }
}

/// A picture that VideoToolbox works on by itself. One it loses must not count as pending
/// forever, so whatever drops this ends the picture.
struct Ticket {
    shared: Arc<Shared>,
    asked: Asked,
    keyframe: bool,
    answered: AtomicBool,
    loan: Option<Arc<Loan>>,
}

impl Ticket {
    fn answer(&self, answer: Answer) {
        if self.answered.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(loan) = &self.loan {
            loan.finish(false);
        }
        if let Ok(picture) = &answer {
            lock(&self.shared.made).add(picture.as_ref().map(|picture| picture.bytes.len()));
        }
        if self.keyframe && matches!(answer, Ok(None)) {
            self.shared.owes_keyframe.store(true, Ordering::Release);
        }
        self.shared.end(
            answer.map(|picture| {
                picture.map(|picture| self.asked.output(picture, false, &self.shared))
            }),
        );
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.answer(Err(anyhow!("the Mac's video encoder lost a picture")));
    }
}

fn run(plan: Plan, mut session: Session, shared: &Arc<Shared>) -> Result<()> {
    let mut converter = Converter::new(plan)?;
    let mut limit = Limit::new(plan.width, plan.height, plan.fps());
    let mut unspent = Unspent::new(Instant::now());
    // Faster streams have `session::Rhythm` against saved-up bits.
    let mut hold = (plan.rate_millihz <= 60_000).then(|| Hold::new(Instant::now()));
    while let Some(job) = shared.next() {
        // Converted pictures and options are autoreleased in part.
        objc2::rc::autoreleasepool(|_| -> Result<()> {
            let Converted { picture, loan } =
                match converter.convert(&job.image, job.overlay.as_ref()) {
                    Ok(picture) => picture,
                    Err(error) => {
                        shared.end(Err(error));
                        return Err(anyhow!("a picture could not be converted"));
                    }
                };
            if let Some(loan) = &loan {
                let mut loans = lock(&shared.loans);
                loans.retain(|entry| entry.strong_count() != 0);
                loans.push(Arc::downgrade(loan));
            }
            let mut job = job;
            let burst = unspent.earn(job.submitted, job.kbps);
            if plan.control == Control::Bounded
                && burst
                && let Some(cap) = job.cap.filter(|&cap| cap > 0)
            {
                // What the pace sends in the time of two pictures. The host's own bound comes from the
                // repair data alone: at 4K a page that moves on after a rest cost up to 1.7 MB.
                // In steady motion that bound is enough, and a cut keeps its picture.
                job.cut = if job.cut > 0 { job.cut.min(cap) } else { cap };
            }
            let asked = Asked {
                repeat: job.repeat,
                metadata: job.metadata,
                submitted: job.submitted,
                presentation: job.image.captured,
                cap: job.cap,
                period: Duration::from_secs_f64(1. / plan.fps()),
                share: (f64::from(job.kbps) * 125. / plan.fps()) as u64,
            };
            // Release the job before submission. Only a native input still
            // refers to the captured surface. The backlog limit allows up to
            // three outstanding pictures per encoder (capture depth is eight).
            let Job {
                image,
                idr,
                kbps,
                cap,
                cut,
                ..
            } = job;
            drop(image);
            let keyframe = shared.owes_keyframe.swap(false, Ordering::AcqRel) || idr;
            match plan.control {
                Control::Streaming => {
                    let untried = session.untried > 0;
                    let ticket = Ticket {
                        shared: shared.clone(),
                        asked,
                        keyframe,
                        answered: AtomicBool::new(false),
                        // After a time limit VideoToolbox may still read an untried one.
                        loan: loan.clone().filter(|_| !untried),
                    };
                    let held = keyframe_kbps(kbps, cap, plan.fps());
                    let made = std::mem::take(&mut *lock(&shared.made));
                    let share = f64::from(held) * 125. / plan.fps();
                    let hold = match (&mut hold, cap.filter(|&cap| cap > 0)) {
                        (Some(hold), Some(cap)) => {
                            // What the pace sends in the time of one picture. A small receive buffer
                            // lowers the cap to two pictures of the stream, but not the pace.
                            let usual = f64::from(kbps) * 125. / plan.fps();
                            let sent = (cap as f64 / 2.).max(usual * 1.5);
                            hold.next(asked.submitted, kbps, made, share, sent, asked.period)
                        }
                        _ => false,
                    };
                    let rate = if keyframe || hold { held } else { kbps };
                    session.set_kbps(rate)?;
                    session.limit_after_idle(asked.submitted, kbps);
                    if untried {
                        session.untried -= 1;
                        let encode = |session: &mut Session, kbps| {
                            session.set_kbps(kbps)?;
                            let (send, answers) = mpsc::channel();
                            session.encode(
                                &picture,
                                keyframe,
                                None,
                                asked.repeat,
                                asked.submitted,
                                bounded_callback(send, loan.clone()),
                            )?;
                            wait(&answers, Instant::now() + UNTRIED, || shared.stopped())
                        };
                        let slower = || {
                            anyhow::ensure!(!shared.stopped(), "the stream has ended");
                            Session::open(&plan, false)
                        };
                        // A new session starts with a keyframe.
                        let rates = (rate, held);
                        let answer = try_picture(
                            &mut session,
                            rates,
                            |session, kbps| session.opening_picture(&plan, cap, kbps, encode),
                            slower,
                            plan::give_up_fast,
                        );
                        let failed = answer.is_err();
                        ticket.answer(answer);
                        anyhow::ensure!(!failed, "a picture could not be encoded");
                        return Ok(());
                    }
                    session.encode(
                        &picture,
                        keyframe,
                        None,
                        asked.repeat,
                        asked.submitted,
                        move |answer| ticket.answer(answer),
                    )
                }
                Control::Bounded => {
                    let made = session.set_kbps(kbps).and_then(|()| {
                        bounded(
                            &mut session,
                            &mut limit,
                            Converted { picture, loan },
                            keyframe,
                            asked,
                            cut,
                            shared,
                        )
                    });
                    if let Ok(Some(made)) = &made {
                        unspent.spend(made.bytes.len());
                    }
                    let failed = made.is_err();
                    shared.end(made);
                    if failed {
                        return Err(anyhow!("a picture could not be encoded"));
                    }
                    Ok(())
                }
            }
        })?;
    }
    Ok(())
}

/// One of the first pictures of a session that expects more than macOS may take. Where it gives none,
/// what `slower` opens encodes the same picture and goes on with the stream. A session that is gone,
/// as when the Mac sleeps, is the host's to replace. `rates` are the bitrates for the two, and `refused`
/// hears of it only once the slower one has given the picture.
fn try_picture<S>(
    session: &mut S,
    rates: (u32, u32),
    encode: impl Fn(&mut S, u32) -> Answer,
    slower: impl FnOnce() -> Result<S>,
    refused: impl FnOnce(),
) -> Answer {
    let answer = encode(session, rates.0);
    match &answer {
        Ok(Some(_)) => return answer,
        Err(error) if error.is::<Gone>() => return answer,
        _ => {}
    }
    *session = slower()?;
    let answer = encode(session, rates.1);
    if matches!(answer, Ok(Some(_))) {
        refused();
    }
    answer
}

/// Finished pictures, in bytes.
#[derive(Clone, Copy, Default)]
struct Made {
    largest: f64,
    all: f64,
}

impl Made {
    /// None for a picture the encoder left out, which says nothing about a rest.
    fn add(&mut self, bytes: Option<usize>) {
        let bytes = bytes.map(|bytes| bytes as f64);
        self.largest = self.largest.max(bytes.unwrap_or(f64::INFINITY));
        self.all += bytes.unwrap_or(0.);
    }
}

/// When the ordinary control gets only a keyframe's bitrate, which makes a large picture smaller by a
/// third to a half.
/// It has no limit for one picture: another page after a rest took up to 2 MB at 3200x2080, and so did
/// those after it while it scrolled. They held up the next ones, and a quarter was passed over.
struct Hold {
    /// The last picture handed over.
    at: Instant,
    /// When a finished picture was last no small one, or the stream's bitrate went up.
    large: Instant,
    kbps: u32,
    /// What the pace has not sent yet, in bytes.
    waiting: f64,
}

impl Hold {
    /// After small pictures for so long, a page may come all at once.
    const QUIET: Duration = Duration::from_millis(250);
    /// The part of the lower bitrate's share that a small picture takes at most. A pointer on a page
    /// takes a twentieth. A film or a slow pan takes the whole share at the lower bitrate, and has to
    /// get its own back.
    const SMALL: f64 = 0.25;

    fn new(at: Instant) -> Self {
        Self {
            at,
            large: at,
            kbps: 0,
            waiting: 0.,
        }
    }

    /// For the picture at `at`, of a stream with `kbps`. `share` is what the lower bitrate gives a
    /// picture, and `sent` what the pace sends in a `period`.
    fn next(
        &mut self,
        at: Instant,
        kbps: u32,
        made: Made,
        share: f64,
        sent: f64,
        period: Duration,
    ) -> bool {
        let gap = at.saturating_duration_since(self.at);
        self.at = at;
        if made.largest > share * Self::SMALL || kbps > self.kbps {
            self.large = at;
        }
        self.kbps = kbps;
        let gone = sent * gap.as_secs_f64() / period.as_secs_f64();
        self.waiting = (self.waiting + made.all - gone).max(0.);
        at.saturating_duration_since(self.large) >= Self::QUIET || self.waiting > sent
    }
}

/// What the encoder left of its bitrate, in bytes, for a second at most. After a rest the rate
/// control spends it at once, on the first pictures that move. In steady motion there is hardly any:
/// with the tight limit there too, a game was up to 6 dB softer for a third of a second after a cut.
struct Unspent {
    bytes: f64,
    at: Instant,
}

impl Unspent {
    /// So many seconds of the bitrate are enough for pictures that hold up the next ones.
    const BURST: f64 = 0.3;

    fn new(at: Instant) -> Self {
        Self { bytes: 0., at }
    }

    /// Up to the picture at `at`. Whether a burst may come.
    fn earn(&mut self, at: Instant, kbps: u32) -> bool {
        let second = f64::from(kbps) * 125.;
        let gap = at.saturating_duration_since(self.at).as_secs_f64();
        self.at = at;
        self.bytes = (self.bytes + second * gap).min(second);
        self.bytes >= second * Self::BURST
    }

    fn spend(&mut self, bytes: usize) {
        self.bytes = (self.bytes - bytes as f64).max(0.);
    }
}

/// The most bytes an inter picture should take: what the pace sends of it before the next one is due,
/// once it is encoded. `cap` is what the pace sends in the time of two. Never less than a little over
/// its share, or the stream would stay below its bitrate.
fn room(cap: u64, share: u64, encoding: Duration, period: Duration) -> u64 {
    let left = 1. - (encoding.as_secs_f64() / period.as_secs_f64()).min(1.);
    ((cap as f64 / 2. * left) as u64).max(share * 23 / 20)
}

/// The bitrate for one keyframe of the streaming control, and while [`Hold`] says so. It cuts a
/// keyframe to about half.
fn keyframe_kbps(kbps: u32, cap: Option<u64>, fps: f64) -> u32 {
    let Some(cap) = cap.filter(|&cap| cap > 0) else {
        return kbps;
    };
    let fits = cap as f64 * 8. * fps / STREAMING_KEYFRAME / 1000.;
    (fits as u32).clamp((kbps / 20).max(1), kbps.max(1))
}

/// Encodes one picture and waits for it, again and coarser while it is too large.
fn bounded(
    session: &mut Session,
    limit: &mut Limit,
    input: Converted,
    mut keyframe: bool,
    asked: Asked,
    cut: u64,
    shared: &Shared,
) -> Result<Option<Encoded>> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let (wire, feedback) = if session.view.is_some() {
        lock(&shared.output).references.next()
    } else {
        (0, None)
    };
    let refresh = feedback.and_then(super::references::Feedback::anchor);
    let mut floor = limit.floor(keyframe, asked.cap);
    let mut attempt = 0;
    let mut before = None;
    loop {
        session.set_floor(floor)?;
        let began = Instant::now();
        let (send, answers) = mpsc::channel();
        session.encode(
            &input.picture,
            keyframe,
            feedback,
            asked.repeat,
            asked.submitted,
            bounded_callback(send, input.loan.clone()),
        )?;
        let Some(made) = wait(&answers, deadline, || shared.stopped())? else {
            // Also when it only became one here: the picture it replaces was never sent.
            if keyframe || refresh.is_some() {
                shared.owes_keyframe.store(true, Ordering::Release);
            }
            return Ok(None);
        };
        let bytes = made.bytes.len() as u64;
        if let Some(large) = before.take() {
            limit.compared(large, (floor, bytes));
        }
        if let Some(coarser) = limit.again(attempt, keyframe, floor, bytes, asked.cap, cut) {
            tracing::debug!(bytes, cap = ?asked.cap, floor, coarser, keyframe, "a picture is too large; encoding it again");
            butterpollo_media_policy::frame_pool::give(made.bytes);
            before = keyframe.then_some((floor, bytes));
            (floor, keyframe) = (coarser, true);
            attempt += 1;
            shared.reencoded.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let repaired_from = if made.keyframe { None } else { refresh };
        if let Some(view) = &mut session.view {
            let verified = super::references::verified(
                view,
                wire,
                &made.bytes,
                feedback.filter(|_| !made.keyframe),
            );
            if !verified && repaired_from.is_some() {
                anyhow::ensure!(
                    !keyframe,
                    "the encoder did not produce the requested keyframe"
                );
                butterpollo_media_policy::frame_pool::give(made.bytes);
                keyframe = true;
                floor = limit.floor(true, asked.cap);
                continue;
            }
        }
        let room = asked
            .cap
            .map(|cap| room(cap, asked.share, began.elapsed(), asked.period));
        limit.sent(made.keyframe, floor, bytes, room);
        let marked = session.view.is_some()
            && lock(&shared.output)
                .references
                .record(made.keyframe, made.token, repaired_from);
        let mut output = asked.output(made, attempt > 0, shared);
        output.ltr_marked = marked;
        output.after_invalidation = repaired_from.is_some();
        return Ok(Some(output));
    }
}

// A timeout ends the wait, but VideoToolbox can still own the picture.
// Keep a separate reference for each attempt, including coarser retries.
fn bounded_callback(send: mpsc::Sender<Answer>, loan: Option<Arc<Loan>>) -> impl Fn(Answer) {
    move |answer| {
        let _keep_alive = &loan;
        let _ = send.send(answer);
    }
}

fn wait(answers: &mpsc::Receiver<Answer>, deadline: Instant, stopped: impl Fn() -> bool) -> Answer {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match answers.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(answer) => return answer,
            Err(mpsc::RecvTimeoutError::Timeout) if stopped() => return Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the Mac's video encoder did not return a picture in time",
                )
                .into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(anyhow!("the Mac's video encoder lost a picture"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_delivered_refresh_restarts_picture_order() {
        let mut output = Output::default();
        output.delivered(true);
        output.delivered(false);
        // A pending picture reserves its place. If left out, it consumes none.
        assert!(output.rollover_due(1, Some(3)));
        assert!(!output.rollover_due(0, Some(3)));
        output.delivered(false);
        assert!(output.rollover_due(0, Some(3)));
        assert!(!output.rollover_due(0, None));
        // A retry that became an IDR counts only its final output.
        output.delivered(true);
        assert_eq!(output.next_poc, 1);
        assert!(!output.rollover_due(1, Some(3)));
    }

    #[test]
    fn retained_callback_times_out_but_shutdown_is_quiet() {
        let gpu = crate::capture::Device::none();
        let held = [gpu.surfaces.lend().unwrap(), gpu.surfaces.lend().unwrap()];
        let (send, answers) = mpsc::channel();
        let retained = bounded_callback(send, gpu.surfaces.lend());
        let error = wait(&answers, Instant::now() + Duration::from_millis(5), || {
            false
        })
        .err()
        .unwrap();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(wait(&answers, Instant::now(), || true).unwrap().is_none());
        assert!(gpu.surfaces.lend().is_none());
        drop(retained);
        assert!(gpu.surfaces.lend().is_some());
        drop(held);
    }

    #[test]
    fn a_burst_may_come_after_a_rest_and_not_in_steady_motion() {
        let (kbps, share) = (20_000, 20_000 * 125 / 60);
        let mut at = Instant::now();
        let mut unspent = Unspent::new(at);
        let mut picture = |gap: u64, bytes: usize| {
            at += Duration::from_millis(gap);
            let burst = unspent.earn(at, kbps);
            unspent.spend(bytes);
            burst
        };
        // A cut among them may take twelve times its share.
        for turn in 0..300 {
            assert!(!picture(
                17,
                if turn % 180 == 179 { share * 12 } else { share }
            ));
        }
        // A page at rest costs next to nothing.
        assert!((0..30).any(|_| picture(50, 500)));
        assert!(picture(400, share * 12));
        // The pictures after it have spent it all.
        for _ in 0..3 {
            picture(17, share * 12);
        }
        assert!(!picture(17, share));
    }

    #[test]
    fn a_page_after_a_rest_is_held_to_a_lower_bitrate_and_a_game_is_not() {
        // 64 Mbps at 60 fps: a lower share of 43 KB, and a pace of three times the bitrate.
        let (share, sent, period) = (43_000., 300_000., Duration::from_micros(16_667));
        let mut at = Instant::now();
        let mut hold = Hold::new(at);
        // How many of `count` pictures are held, each after one of `bytes`. None: left out.
        let mut held = |count: u32, gap: u64, kbps: u32, bytes: Option<usize>| {
            (0..count)
                .map(|_| {
                    at += Duration::from_millis(gap);
                    let mut made = Made::default();
                    made.add(bytes);
                    u32::from(hold.next(at, kbps, made, share, sent, period))
                })
                .sum::<u32>()
        };
        let full = 64_000;
        // A game, a film, and something slow with its picture sent again in between.
        assert_eq!(held(60, 17, full, Some(133_000)), 0);
        assert_eq!(held(60, 42, full, Some(300_000)), 0);
        for _ in 0..20 {
            assert_eq!(held(1, 50, full, Some(300_000)), 0);
            assert_eq!(held(2, 50, full, Some(2_000)), 0);
        }
        // A cut in the game holds back one picture after it.
        assert_eq!(held(1, 17, full, Some(133_000)), 0);
        assert_eq!(held(1, 17, full, Some(700_000)), 1);
        assert_eq!(held(20, 17, full, Some(133_000)), 0);
        // A rest, or a pointer that moves.
        assert_eq!(held(14, 17, full, Some(2_000)), 0);
        assert_eq!(held(60, 17, full, Some(2_000)), 60);
        assert_eq!(held(4, 500, full, Some(2_000)), 4);
        // A scroll whose pictures the pace can't send in time, until it has caught up.
        assert_eq!(held(1, 17, full, Some(560_000)), 0);
        assert_eq!(held(3, 17, full, Some(900_000)), 3);
        assert_eq!(held(20, 17, full, Some(50_000)), 6);
        // A dark film after a rest fits the lower bitrate, and gets its own back at once.
        assert_eq!(held(60, 17, full, Some(2_000)), 46);
        assert_eq!(held(60, 17, full, Some(20_000)), 0);
        // So does a bitrate that goes up, and a picture that was left out.
        assert_eq!(held(60, 17, full, Some(2_000)), 46);
        assert_eq!(held(1, 17, full + 1, Some(2_000)), 0);
        assert_eq!(held(60, 17, full + 1, Some(2_000)), 46);
        assert_eq!(held(1, 17, full + 1, None), 0);
    }

    #[test]
    fn a_rate_counts_as_refused_only_once_a_slower_session_gives_the_picture() {
        type Encodes = fn(u32) -> Answer;
        // Whether the picture came, and the rate was given up.
        let tried = |fast: Encodes, slower: Result<Encodes>| {
            let (mut session, mut refused) = (fast, false);
            let encode = |session: &mut Encodes, kbps| session(kbps);
            let answer = try_picture(&mut session, (9, 4), encode, || slower, || refused = true);
            (answer.is_ok_and(|picture| picture.is_some()), refused)
        };
        fn made(kbps: u32, wanted: u32) -> Answer {
            assert_eq!(kbps, wanted);
            Ok(Some(Picture {
                bytes: vec![1],
                keyframe: true,
                token: None,
            }))
        }
        let slower: Encodes = |kbps| made(kbps, 4);
        let (none, refused): (Encodes, Encodes) = (|_| Ok(None), |_| Err(anyhow!("refused")));
        assert_eq!(tried(|kbps| made(kbps, 9), Ok(slower)), (true, false));
        // Left out, refused, or no answer in time. The new session's keyframe gets its own bitrate.
        assert_eq!(tried(none, Ok(slower)), (true, true));
        assert_eq!(tried(refused, Ok(slower)), (true, true));
        // The stream ended, or the Mac gives no picture at any rate.
        assert_eq!(tried(none, Err(anyhow!("ended"))), (false, false));
        assert_eq!(tried(none, Ok(none)), (false, false));
        assert_eq!(tried(refused, Ok(refused)), (false, false));
        // A Mac that sleeps ends the session, whatever rate it was told.
        let asleep: Encodes = |_| Err(super::super::failure::check(-12903, "asleep").unwrap_err());
        assert_eq!(tried(asleep, Ok(slower)), (false, false));
    }

    #[test]
    fn a_streaming_keyframe_gets_a_lower_rate_only_where_the_cap_asks_for_it() {
        assert_eq!(keyframe_kbps(20_000, None, 60.), 20_000);
        // Fourteen shares or more: nothing to hold back.
        assert_eq!(keyframe_kbps(20_000, Some(700_000), 60.), 20_000);
        assert_eq!(keyframe_kbps(20_000, Some(280_000), 60.), 9_600);
        assert_eq!(keyframe_kbps(20_000, Some(10), 60.), 1_000);
        assert_eq!(keyframe_kbps(0, Some(10), 60.), 1);
    }
}
