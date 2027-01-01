//! The encoder's thread and its queues.
use super::{
    Encoded, Unit, focus,
    framing::{self, Framer, Notice, Plan},
    picture::Writer,
};
use crate::capture::{
    Picture,
    route::{self, Import},
};
use crate::{capture::GpuImage, frame_pool, overlay::Overlay, timing::Signal};
use anyhow::{Error, Result, anyhow};
use butterpollo_media_policy::pyrowave::repeat::{self, RepeatCache};
use butterpollo_media_policy::{
    WarningSink, encoder_padding, pyrowave, rate_change::Settled, rtsp::Negotiated,
};
use rubylight_linux_encode as native;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(super) struct Job {
    pub focus: Option<focus::Request>,
    pub image: GpuImage,
    pub plan: Option<Plan>,
    pub repeat: bool,
    pub number: u64,
    pub idr: bool,
    pub kbps: u32,
    pub vbv_kbits: u32,
    /// The most bytes the rate control lets a picture take, and what the host asked for.
    pub cap: Option<u64>,
    pub target: Option<u64>,
    pub white_nits: f32,
    pub metadata: native::Hdr,
    pub overlay: Option<Overlay>,
    pub submitted: Instant,
}
#[derive(Default)]
struct Input {
    jobs: VecDeque<Job>,
    /// The first picture the client lost.
    lost: Option<u64>,
    stop: bool,
    flush: bool,
}
#[derive(Default)]
struct Output {
    focus: focus::Stats,
    focus_failure: Option<Error>,
    ready: Vec<Encoded>,
    error: Option<Error>,
}
struct Shared {
    input: Mutex<Input>,
    work: Condvar,
    output: Mutex<Output>,
    signal: Signal,
    /// Submitted and not finished.
    backlog: AtomicUsize,
    /// The oldest picture is not drawn yet: its compositor is late, not the encoder.
    drawing: AtomicBool,
    /// The oldest picture is the first of its size: the driver may still build what converts it.
    setting_up: AtomicBool,
    recording: Option<Arc<super::interrupted::Recording>>,
    amd_warnings: Option<Arc<dyn WarningSink>>,
    card: native::Card,
    /// Slices are put together into whole pictures.
    joined: AtomicBool,
    /// Last completed rate request and the corresponding encoder rate.
    rate: AtomicU64,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
/// How long the end waits for the thread. A driver may keep it for ever, and a slow one that is
/// well (the first picture opens the device) is not to run beside the next encoder.
const PATIENCE: Duration = Duration::from_secs(2);
pub(super) struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    patience: Duration,
    amd: Option<Arc<super::amd::Lease>>,
    on_gpu: bool,
}
impl Worker {
    pub fn start(
        active: super::amd::Active<native::Encoder>,
        settings: native::Settings,
        stream: Negotiated,
        on_gpu: bool,
        fec: u32,
        warnings: Arc<dyn WarningSink>,
    ) -> Result<Self> {
        let mut shared = Shared::new(settings.whole_frames)?;
        shared.card = native::Card::new(settings.device.as_deref());
        shared.recording = active
            .lease
            .as_ref()
            .and_then(|lease| lease.recording.clone());
        if on_gpu && active.lease.is_some() {
            shared.amd_warnings = Some(warnings.clone());
        }
        let shared = Arc::new(shared);
        let state = shared.clone();
        let amd = active.lease.clone();
        if let Some(lease) = &amd {
            super::amd::track(lease);
        }
        let thread = std::thread::Builder::new()
            .name("encoder".into())
            .spawn(move || {
                // Encoding on the CPU is long work, which must not hold up the real-time
                // threads that capture and send.
                // On a GPU the first picture opens the device and the encoder, which may take
                // longer than a real-time thread may run without a pause.
                let gpu = settings.backend != native::Backend::Software;
                let mut priority = None;
                let mut last_size = None;
                let mut encoding = Encoding {
                    size: (settings.width, settings.height),
                    focus: None,
                    imported: false,
                    converted: None,
                    metadata: settings.hdr,
                    av1: settings.codec == native::Codec::Av1,
                    padded: settings.codec == native::Codec::Hevc
                        && settings
                            .options
                            .as_deref()
                            .is_some_and(|options| options.starts_with(super::CONSTANT_RATE)),
                    hevc_gop: (settings.codec == native::Codec::Hevc).then_some(0),
                    kbps: settings.bitrate_kbps,
                    vbv_kbits: settings.vbv_kbits,
                    writer: Writer::new(&settings, &stream),
                    wave: (settings.codec == native::Codec::PyroWave).then(|| Box::new(Wave {
                        stream, fec, warnings,
                        row_order: Notice::default(), size: Notice::default(),
                        repeats: RepeatCache::default(),
                    })),
                    active,
                    pending: None,
                    on_gpu,
                    spent: Spent::default(),
                };
                loop {
                    let Some((job, lost)) = state.next(encoding.pending.is_some()) else {
                        // Draining NVENC closes the codec. The next input opens it again.
                        priority = None;
                        if let Err(error) = encoding.drain(&state) {
                            state.fail_drain(error);
                        }
                        if lock(&state.input).stop {
                            break;
                        }
                        continue;
                    };
                    // A change of source size can build the downscale shader.
                    // Keep the first use lazy without compiling on a realtime thread.
                    let size = (job.image.width, job.image.height);
                    state.setting_up.store(last_size != Some(size), Ordering::Release);
                    if last_size != Some(size) || encoding.reopens(&job) {
                        priority = None;
                    }
                    last_size = Some(size);
                    let mut finished = false;
                    state.drawing.store(true, Ordering::Release);
                    let drawn = job.image.texture.drawn();
                    state.drawing.store(false, Ordering::Release);
                    let result = drawn.and_then(|()| {
                        if let Some(record) = &state.recording {
                            record.submitted(Instant::now());
                        }
                        let result = encoding.run(job, lost, &state, &mut finished);
                        if let Some(record) = &state.recording {
                            record.finished(result.is_err() && state.card.stopped() && !state.card.stale());
                        }
                        result
                    });
                    state.setting_up.store(false, Ordering::Release);
                    let failed = result.is_err();
                    if failed {
                        priority = None;
                    } else if gpu && priority.is_none() {
                        priority = Some(crate::capture::EncoderPriority::new());
                    }
                    if let Err(error) = result {
                        // Conversion may have failed before submission, or the codec
                        // may already have released both pictures on a fatal error.
                        if let Err(tail) = encoding.drain_before_input(&state) {
                            tracing::warn!(%tail, "could not drain NVENC after an error");
                        }
                        let loss = if settings.backend == native::Backend::Software {
                            None
                        } else {
                            state.native_loss()
                        };
                        if let Some(loss) = loss {
                            let mut input = lock(&state.input);
                            input.stop = true;
                            state.backlog.fetch_sub(input.jobs.len(), Ordering::AcqRel);
                            input.jobs.clear();
                            lock(&state.output).error = Some(error.context(loss));
                        } else {
                            let mut output = lock(&state.output);
                            if output.error.is_none() {
                                tracing::warn!(error = %format!("{error:#}"), "a picture could not be encoded");
                                output.error = Some(error);
                            }
                        }
                    }
                    if !finished {
                        state.backlog.fetch_sub(1, Ordering::AcqRel);
                    }
                    // Output already gave its signal, and may be taken by now.
                    if failed || !finished {
                        let _ = state.signal.set();
                    }
                }
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
            patience: PATIENCE,
            amd,
            on_gpu,
        })
    }
    pub fn focus_stats(&self) -> focus::Stats {
        lock(&self.shared.output).focus
    }
    pub fn take_focus_failure(&self) -> Option<Error> {
        lock(&self.shared.output).focus_failure.take()
    }
    pub fn submit(&self, job: Job) {
        let mut input = lock(&self.shared.input);
        if input.stop {
            return;
        }
        self.shared.backlog.fetch_add(1, Ordering::AcqRel);
        input.jobs.push_back(job);
        drop(input);
        self.shared.work.notify_one();
    }
    pub fn invalidate(&self, first: u64) {
        let mut input = lock(&self.shared.input);
        input.lost = Some(input.lost.map_or(first, |lost| lost.min(first)));
    }
    pub fn settled(&self, kbps: u32) -> Option<Settled> {
        let value = self.shared.rate.load(Ordering::Acquire);
        let actual = value as u32;
        (actual != 0 && value >> 32 == u64::from(kbps)).then_some(if actual == kbps {
            Settled::AsAsked
        } else {
            Settled::Refused(actual)
        })
    }
    pub fn on_gpu(&self) -> bool {
        self.on_gpu
    }
    pub fn backlog(&self) -> usize {
        self.shared.backlog.load(Ordering::Acquire)
    }
    pub fn native_loss(&self) -> Option<crate::device_loss::DeviceLost> {
        self.shared.native_loss()
    }
    pub fn card(&self) -> native::Card {
        self.shared.card
    }
    pub fn amd(&self) -> Option<&super::amd::Lease> {
        self.amd.as_deref()
    }
    pub fn setting_up(&self) -> bool {
        self.shared.setting_up.load(Ordering::Acquire)
    }
    pub fn drawing(&self) -> bool {
        self.shared.drawing.load(Ordering::Acquire)
    }
    pub fn pending(&self) -> bool {
        self.backlog() > 0 || {
            let output = lock(&self.shared.output);
            !output.ready.is_empty() || output.error.is_some()
        }
    }
    pub fn signal(&self) -> &Signal {
        &self.shared.signal
    }
    /// Clears the event, unless it tells of something that was not taken yet. Output is stored
    /// before the event is set, so none is missed.
    pub fn arm(&self) {
        let output = lock(&self.shared.output);
        if output.ready.is_empty() && output.error.is_none() {
            let _ = self.shared.signal.reset();
        }
    }
    pub fn take(&self) -> Result<Vec<Encoded>> {
        let mut frames = Vec::new();
        self.take_into(&mut frames)?;
        Ok(frames)
    }
    pub fn take_into(&self, frames: &mut Vec<Encoded>) -> Result<()> {
        if self.amd().is_some_and(super::amd::Lease::paused) {
            return Err(crate::device_loss::DeviceLost::AMD_TIMEOUT.into());
        }
        if let Some(record) = &self.shared.recording {
            record.heartbeat(Instant::now());
        }
        let mut output = lock(&self.shared.output);
        if output.ready.is_empty()
            && let Some(error) = output.error.take()
        {
            return Err(error);
        }
        if frames.is_empty() && !output.ready.is_empty() {
            std::mem::swap(frames, &mut output.ready);
        } else {
            frames.append(&mut output.ready);
        }
        Ok(())
    }
    pub fn finish(&self) -> Result<Vec<Encoded>> {
        {
            let mut input = lock(&self.shared.input);
            input.flush = self.backlog() != 0;
            if input.flush {
                self.shared.work.notify_one();
            }
        }
        let timer = crate::timing::Timer::new()?;
        let mut last = Instant::now();
        let mut until = last + Duration::from_secs(10);
        while self.backlog() > 0 {
            let at = Instant::now();
            if at.duration_since(last) > Duration::from_millis(500) {
                until = at + Duration::from_secs(10);
            }
            last = at;
            if let Some(record) = &self.shared.recording {
                record.heartbeat(at);
            }
            if at >= until {
                if let Some(amd) = &self.amd {
                    amd.pause();
                    return Err(crate::device_loss::DeviceLost::AMD_TIMEOUT.into());
                }
                anyhow::bail!("the encoder does not answer");
            }
            self.shared.signal.reset()?;
            if self.backlog() > 0 {
                let turn = Instant::now() + std::time::Duration::from_millis(100);
                timer.until_or_signal(turn, &self.shared.signal)?;
            }
        }
        // A synchronous completion may have retired the final credit before
        // next() saw the request. It must not carry over to a future submission.
        lock(&self.shared.input).flush = false;
        // Polling can defer an error behind ready pictures. Finish may be the
        // last call, so report the error now and leave ready pictures retrievable.
        let mut output = lock(&self.shared.output);
        if let Some(error) = output.error.take() {
            return Err(error);
        }
        Ok(std::mem::take(&mut output.ready))
    }
    /// The end gives the thread only a moment: somebody waits for the desktop to close.
    pub fn leave_behind(&mut self) {
        self.patience = Duration::from_millis(200);
    }
    pub fn joined(&self) -> bool {
        self.shared.joined.load(Ordering::Acquire)
    }
    pub fn join_slices(&self) {
        self.shared.joined.store(true, Ordering::Release);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(amd) = &self.amd {
            amd.closing();
        }
        let mut input = lock(&self.shared.input);
        input.stop = true;
        input.jobs.clear();
        drop(input);
        self.shared.work.notify_one();
        let Some(thread) = self.thread.take() else {
            return;
        };
        if !join_within(thread, self.patience) {
            // Closing a cold encoder or leaving a desktop does not prove a
            // hang. Its lease still prevents another open until it closes.
            tracing::warn!("the graphics driver does not answer; its encoder is left behind");
        }
    }
}
/// Whether the thread ended within `patience`. One that did not goes on by itself.
fn join_within(thread: JoinHandle<()>, patience: Duration) -> bool {
    let until = Instant::now() + patience;
    while !thread.is_finished() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = thread.join();
    true
}
impl Shared {
    fn native_loss(&self) -> Option<crate::device_loss::DeviceLost> {
        use crate::device_loss::DeviceLost;
        self.card.stopped().then(|| {
            if self.card.stale() {
                DeviceLost::SLEEP
            } else {
                DeviceLost(libc::EIO)
            }
        })
    }
    fn new(whole_frames: bool) -> Result<Self> {
        Ok(Self {
            input: Mutex::default(),
            work: Condvar::new(),
            output: Mutex::default(),
            signal: Signal::new()?,
            backlog: AtomicUsize::new(0),
            drawing: AtomicBool::new(false),
            setting_up: AtomicBool::new(false),
            recording: None,
            amd_warnings: None,
            card: native::Card::default(),
            joined: AtomicBool::new(whole_frames),
            rate: AtomicU64::default(),
        })
    }

    /// A clean refusal before the first packet changes the capture
    /// route. A second attempt uses the same AMD codec and render node.
    fn retry_in_memory(&self, gpu: &crate::capture::Device, maker: Option<route::Maker>) -> bool {
        let Some(warnings) = &self.amd_warnings else {
            return false;
        };
        if maker != Some(route::Maker::Capture) {
            return false;
        }
        // Only native::refused_buffer above proves an import limitation.
        // Never learn a permanent refusal from one busy encoder or ENOMEM.
        gpu.retry_memory();
        warnings.set("encoder_memory", super::interrupted::messages::MEMORY);
        true
    }

    /// Return `None` for a drain request, idle tail or shutdown.
    fn next(&self, held: bool) -> Option<(Job, Option<u64>)> {
        let mut input = lock(&self.input);
        loop {
            if input.stop {
                return None;
            }
            // Preserve a live finish request across queued inputs, including
            // the first one, which can itself become a held picture.
            if !held && input.jobs.is_empty() {
                input.flush = false;
            }
            if let Some(job) = input.jobs.pop_front() {
                return Some((job, input.lost.take()));
            }
            if held && std::mem::take(&mut input.flush) {
                return None;
            }
            if held {
                // A static desktop may never send the second picture.
                let (guard, timeout) = self
                    .work
                    .wait_timeout_while(input, Duration::from_millis(50), |i| {
                        !i.stop && !i.flush && i.jobs.is_empty()
                    })
                    .unwrap_or_else(PoisonError::into_inner);
                if timeout.timed_out() {
                    return None;
                }
                input = guard;
                continue;
            }
            input = self
                .work
                .wait(input)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
    fn fail_drain(&self, error: Error) {
        // Make the failure visible before finish sees zero backlog.
        lock(&self.output).error.get_or_insert(error);
        self.backlog.fetch_sub(1, Ordering::AcqRel);
        let _ = self.signal.set();
    }

    /// Hands over a piece. With a picture's last one the encoder counts as free in the same
    /// moment: whoever takes it, or waits for the encoder to finish, sees both or neither.
    fn deliver(&self, piece: Encoded, ends: bool) {
        let mut output = lock(&self.output);
        output.ready.push(piece);
        if ends {
            self.setting_up.store(false, Ordering::Release);
            self.backlog.fetch_sub(1, Ordering::AcqRel);
        }
        drop(output);
        let _ = self.signal.set();
    }
}

struct Wave {
    stream: Negotiated,
    fec: u32,
    warnings: Arc<dyn WarningSink>,
    row_order: Notice,
    size: Notice,
    repeats: RepeatCache<Picture>,
}
struct Encoding {
    size: (u32, u32),
    focus: Option<Box<focus::Map>>,
    wave: Option<Box<Wave>>,
    active: super::amd::Active<native::Encoder>,
    /// The compositor may recycle its DMA-BUF when the last Picture goes away.
    /// Keep it alive across the asynchronous Vulkan read until NVENC returns output.
    pending: Option<(Stamp, Arc<Picture>)>,
    writer: Writer,
    converted: Option<Converted>,
    av1: bool,
    /// AMD's HEVC encoder fills still pictures up to their share of the rate.
    padded: bool,
    /// Pictures accepted since and including the last HEVC keyframe.
    hevc_gop: Option<u64>,
    on_gpu: bool,
    /// The encoder read a GPU buffer before.
    imported: bool,
    metadata: Option<native::Hdr>,
    kbps: u32,
    vbv_kbits: u32,
    spent: Spent,
}
/// Weak ownership keeps an allocation identifiable without withholding a
/// PipeWire buffer while waiting for the next desktop update.
struct Converted {
    source: std::sync::Weak<Picture>,
    size: (u32, u32),
    pixel: crate::capture::Pixel,
    cursor: Option<crate::cursor::Cursor>,
    overlay: Option<Overlay>,
    white: f32,
    hdr: native::Hdr,
}

impl Converted {
    fn new(job: &Job) -> Self {
        Self {
            source: Arc::downgrade(&job.image.texture),
            size: (job.image.width, job.image.height),
            pixel: job.image.pixel,
            cursor: job.image.cursor.clone(),
            overlay: job.overlay.clone(),
            white: job.white_nits,
            hdr: job.metadata,
        }
    }

    fn matches(&self, job: &Job) -> bool {
        self.source.as_ptr() == Arc::as_ptr(&job.image.texture)
            && self.size == (job.image.width, job.image.height)
            && self.pixel == job.image.pixel
            && self.white == job.white_nits
            && self.hdr == job.metadata
            && self.cursor == job.image.cursor
            && self.overlay == job.overlay
    }
}

/// Where the encoder thread's time went, for the log when a stream ends.
#[derive(Default)]
struct Spent {
    pictures: u32,
    waited: Duration,
    converted: Duration,
    encoded: Duration,
}
impl Drop for Spent {
    fn drop(&mut self) {
        let mean = |total: Duration| total.as_secs_f64() * 1e3 / f64::from(self.pictures.max(1));
        tracing::info!(
            pictures = self.pictures,
            wait_mean_ms = mean(self.waited),
            convert_mean_ms = mean(self.converted),
            encode_mean_ms = mean(self.encoded),
            "video encoder closed"
        );
    }
}
/// Whether a new rate is worth the keyframe that some encoders need for it. Less than a tenth
/// is within what the link estimate moves by itself.
fn worth_a_keyframe(from: u32, to: u32) -> bool {
    from.abs_diff(to) >= from.max(1).div_ceil(10)
}
/// Whether the encoder takes a new rate with this picture: always if it is `live`, or else with
/// a keyframe that comes anyway or that the step is worth.
fn takes_rate(from: u32, to: u32, idr: bool, live: bool) -> bool {
    live || idr || worth_a_keyframe(from, to)
}
/// Learn a successful import once. A mode change can bring a different modifier,
/// so a refusal still has to reach capture after earlier layouts worked.
fn learn_import(imported: &mut bool, image: &GpuImage, success: bool, refused: bool) {
    if (success && !*imported || refused)
        && let Some(maker) = image.texture.maker()
    {
        let gpu = image.gpu.key();
        if refused || route::import(gpu, maker) == Import::Untried {
            route::learn(gpu, maker, success);
        }
        *imported = success;
    }
}

/// Output tags for one submission. HDR and forced IDR travel on the AVFrame.
#[derive(Clone, Copy)]
struct Stamp {
    cap: Option<u64>,
    target: Option<u64>,
    submitted: Instant,
    captured: Instant,
    recovers: bool,
}
impl Stamp {
    fn output(pending: Option<Self>, current: Self) -> Self {
        pending.unwrap_or(current)
    }

    fn piece(self, bytes: Vec<u8>, unit: Unit, keyframe: bool) -> Encoded {
        Encoded {
            bytes,
            framing: None,
            unit,
            idr: keyframe,
            after_invalidation: self.recovers && !keyframe,
            ltr_marked: false,
            frame_cap_bytes: self.cap,
            reencoded: false,
            frame_cap_target: self.target,
            latency: Some(self.submitted.elapsed()),
            ready_at: Some(Instant::now()),
            presentation: Some(self.captured),
        }
    }
}

fn copy_packet(av1: bool, packet: &native::Packet<'_>, whole: Option<Vec<u8>>) -> Vec<u8> {
    // Some VA-API drivers start each AV1 temporal unit directly with the sequence
    // or frame header. Give raw OBU readers the delimiter during the one required copy.
    let prefix = av1
        && packet
            .data
            .first()
            .is_some_and(|byte| (byte >> 3) & 15 != 2);
    let room = packet.data.len() + if prefix { 2 } else { 0 };
    let mut bytes = whole.unwrap_or_else(|| frame_pool::take(room));
    if prefix && bytes.is_empty() {
        bytes.extend_from_slice(&[0x12, 0]);
    }
    bytes.extend_from_slice(packet.data);
    bytes
}

/// Leaves out what a constant rate fills a finished HEVC picture up with, which only costs the
/// link: one filler unit at the end, as long as the rest of the picture's share. Before the copy,
/// or a still picture of 2 KB would hold 170 KB for as long as the recorder keeps it.
fn leave_out_padding(padded: bool, packet: native::Packet<'_>) -> native::Packet<'_> {
    if !padded || !packet.last {
        return packet;
    }
    native::Packet {
        data: encoder_padding::without_hevc_padding(packet.data),
        ..packet
    }
}

/// A failed send/receive is no completion fence. On a hung GPU, leave the
/// capture alive with the abandoned conversion resources.
pub(super) fn retire_failed_input(source: Arc<Picture>, wait: impl FnOnce() -> bool) {
    if !wait() {
        std::mem::forget(source);
    }
}

impl Encoding {
    fn drain(&mut self, shared: &Shared) -> Result<()> {
        let Some((stamp, source)) = self.pending.take() else {
            return Ok(());
        };
        let mut tail = None;
        let result = self.active.encoder.drain_nvenc(&mut |packet| {
            let packet = leave_out_padding(self.padded, packet);
            let bytes = copy_packet(self.av1, &packet, None);
            tail = Some(stamp.piece(bytes, Unit::Whole, packet.keyframe));
        });
        // A failed submission may already have torn down the codec. In that
        // case drain returns without a callback and the old source still needs a fence.
        if result.is_err() || tail.is_none() {
            retire_failed_input(source, || self.active.encoder.wait_for_inputs());
        }
        result?;
        shared.deliver(
            tail.ok_or_else(|| anyhow!("NVENC lost a pending picture"))?,
            true,
        );
        Ok(())
    }

    /// The current job still owns its credit until the worker reports its result.
    fn drain_before_input(&mut self, shared: &Shared) -> Result<()> {
        self.drain(shared).inspect_err(|_| {
            shared.backlog.fetch_sub(1, Ordering::AcqRel);
        })
    }

    fn wave(&mut self, job: &Job, plan: Plan, shared: &Shared, finished: &mut bool) -> Result<()> {
        let wave = self
            .wave
            .as_mut()
            .ok_or_else(|| anyhow!("no PyroWave session"))?;
        let start = Instant::now();
        // Just one encode in flight. A fresh capture can invalidate the cache right
        // here without waiting for any earlier SDK submissions to complete.
        let cache = if job.repeat && wave.stream.pyrowave_records {
            let overlay = job.overlay.as_ref();
            let peak = self.writer.tone_map_peak(job);
            let image = &job.image;
            let candidate = repeat::Frame {
                texture: &image.texture,
                source: (image.width, image.height, image.pixel),
                display_in_hdr: image.in_hdr(),
                origin: image.origin,
                ready: None,
                cursor: image.pointer(),
            }
            .candidate([job.white_nits, peak.into()], overlay, job.kbps);
            let limit = pyrowave::max_frame_bytes_for_header_and_scheme(
                wave.stream.packet_size,
                wave.fec > 0,
                pyrowave::frame_header_bytes(wave.stream.capture_timing),
                wave.stream.fec_scheme(),
            );
            if let Some(bytes) = wave.repeats.try_hit(&candidate, limit) {
                *finished = true;
                shared.deliver(
                    framing::picture(bytes, None, job.submitted, job.image.captured),
                    true,
                );
                return Ok(());
            }
            Some(candidate.retain(overlay))
        } else {
            None
        };
        wave.repeats.clear();
        let image;
        let view;
        let picture = if self.on_gpu {
            image = job
                .image
                .texture
                .dmabuf()?
                .ok_or_else(|| anyhow!("the capture gave up its GPU buffers"))?;
            view = self.writer.view(job)?;
            Some((&image, &view))
        } else {
            self.writer.write(job, &mut self.active.encoder.planes()?)?;
            None
        };
        let converted = Instant::now();
        let boundary = if wave.stream.pyrowave_records {
            u32::MAX as usize
        } else {
            pyrowave::PACKET_BOUNDARY
        };
        let (bytes, packets) = match self.active.encoder.encode_pyrowave(
            picture,
            plan.budget,
            boundary,
            frame_pool::take_filled,
        ) {
            Ok(frame) => frame,
            Err(error) => {
                learn_import(
                    &mut self.imported,
                    &job.image,
                    false,
                    self.active.encoder.refused_buffer(),
                );
                return Err(error.into());
            }
        };
        if self.on_gpu {
            learn_import(&mut self.imported, &job.image, true, false);
        }
        let framer = Framer {
            config: &wave.stream,
            critical_fec_percentage: wave.fec,
            warnings: &*wave.warnings,
            row_order_notice: &mut wave.row_order,
            size_notice: &mut wave.size,
        };
        let packets = packets.iter().map(|packet| (packet.offset, packet.size));
        let offset = wave.repeats.seq_offset();
        if let Some(encoded) = framer.frame(
            bytes,
            packets,
            plan,
            job.submitted,
            job.image.captured,
            |bytes| wave.repeats.shift_sequence(bytes, offset),
        )? {
            if let Some(key) = cache
                && let Ok(payload) = encoded.payload()
                && let Err(error) = wave.repeats.store(key, payload, offset)
            {
                tracing::debug!(%error, "PyroWave repeat cache skipped");
            }
            *finished = true;
            shared.deliver(encoded, true);
        }
        self.spent.pictures += 1;
        self.spent.waited += start - job.submitted;
        self.spent.converted += converted - start;
        self.spent.encoded += converted.elapsed();
        Ok(())
    }

    fn reopens(&self, job: &Job) -> bool {
        job.plan.is_none()
            && ((job.kbps, job.vbv_kbits) != (self.kbps, self.vbv_kbits)
                && takes_rate(self.kbps, job.kbps, job.idr, false)
                && !self.active.encoder.live_bitrate()
                || self.pending.is_some() && self.metadata.is_some_and(|hdr| hdr != job.metadata))
    }

    fn run(
        &mut self,
        job: Job,
        lost: Option<u64>,
        shared: &Shared,
        finished: &mut bool,
    ) -> Result<()> {
        if let Some(plan) = job.plan {
            return self.wave(&job, plan, shared, finished);
        }
        if (job.kbps, job.vbv_kbits) != (self.kbps, self.vbv_kbits)
            && takes_rate(
                self.kbps,
                job.kbps,
                job.idr,
                self.active.encoder.live_bitrate(),
            )
        {
            self.drain_before_input(shared)?;
            self.converted = None;
            self.active.encoder.set_bitrate(job.kbps, job.vbv_kbits)?;
            (self.kbps, self.vbv_kbits) = (job.kbps, job.vbv_kbits);
        }
        if self
            .metadata
            .is_some_and(|metadata| metadata != job.metadata)
        {
            self.drain_before_input(shared)?;
            self.active.encoder.set_hdr(job.metadata);
            self.metadata = Some(job.metadata);
        }
        // Older decoders count signed 16-bit picture order values. Prefer
        // resetting on a repeat, with a firm deadline even in continuous motion.
        let mut idr = job.idr
            || self.hevc_gop.is_some_and(|pictures| {
                pictures >= butterpollo_media_policy::ltr::hevc_rollover_frames(job.repeat)
            });
        let mut recovers = false;
        if let Some(lost) = lost
            && !idr
        {
            recovers = self.active.encoder.invalidate(lost as i64);
            idr = !recovers;
        }
        // Only a whole picture can carry the reference-repair packet type.
        let joined = recovers || shared.joined.load(Ordering::Acquire);
        let (av1, padded) = (self.av1, self.padded);
        let mut whole: Option<Vec<u8>> = None;
        let mut index = 0;
        let current = Stamp {
            cap: job.cap,
            target: job.target,
            submitted: job.submitted,
            captured: job.image.captured,
            recovers,
        };
        let prior = self.pending.as_ref().map(|(stamp, _)| *stamp);
        let stamp = Stamp::output(prior, current);
        let mut emitted_idr = false;
        let mut emit = |packet: native::Packet<'_>| {
            let packet = leave_out_padding(padded, packet);
            emitted_idr |= packet.keyframe;
            let ends = packet.last && !std::mem::replace(finished, true);
            if joined || packet.keyframe || whole.is_some() || (packet.last && index == 0) {
                let bytes = copy_packet(av1, &packet, whole.take());
                if packet.last {
                    shared.deliver(stamp.piece(bytes, Unit::Whole, packet.keyframe), ends);
                } else {
                    whole = Some(bytes);
                }
                return;
            }
            let bytes = copy_packet(av1, &packet, None);
            let unit = if packet.last {
                Unit::Last { index }
            } else {
                Unit::Slice { index }
            };
            index += 1;
            shared.deliver(stamp.piece(bytes, unit, false), ends);
        };
        let number = job.number as i64;
        let rate = u64::from(job.kbps) << 32 | u64::from(self.kbps);
        let start = Instant::now();
        self.spent.waited += start - job.submitted;
        let converted;
        let last = self.converted.take();
        if job.repeat
            && job.focus.is_none()
            && last.as_ref().is_some_and(|last| last.matches(&job))
            && let Some(result) = self.active.encoder.repeat(number, idr, &mut emit)
        {
            result?;
            converted = start;
            self.converted = last;
        } else if self.on_gpu {
            let image = job
                .image
                .texture
                .dmabuf()?
                .ok_or_else(|| anyhow!("the capture gave up its GPU buffers"))?;
            let view = self.writer.view(&job)?;
            converted = Instant::now();
            let result = self
                .active
                .encoder
                .encode_view(&image, &view, number, idr, &mut emit);
            learn_import(
                &mut self.imported,
                &job.image,
                result.is_ok(),
                self.active.encoder.refused_buffer(),
            );
            if let Err(error) = result {
                let maker = job.image.texture.maker();
                retire_failed_input(job.image.texture, || self.active.encoder.wait_for_inputs());
                if !shared.card.stopped()
                    && !*finished
                    && self.spent.pictures == 0
                    && shared.retry_in_memory(&job.image.gpu, maker)
                {
                    tracing::warn!(%error, "first AMD encode failed; retrying the same encoder through system memory");
                }
                return Err(error.into());
            }
            if prior.is_none() && *finished {
                self.converted = Some(Converted::new(&job));
            }
            // The codec verifies FIFO PTS before calling emit. An old packet
            // retires only its own backlog credit. Keep the new credit until output.
            if prior.is_some() || !*finished {
                self.pending = Some((current, job.image.texture));
                *finished = true;
            }
        } else {
            let mut planes = self.active.encoder.planes()?;
            self.writer.write(&job, &mut planes)?;
            if let Some(request) = job.focus {
                let map = self.focus.get_or_insert_with(|| {
                    Box::new(focus::Map::new(self.size, lock(&shared.output).focus))
                });
                map.prepare(request, &planes, idr || self.spent.pictures == 0, recovers);
                converted = Instant::now();
                let result = map.encode(&mut self.active.encoder, number, idr, &mut emit);
                let mut output = lock(&shared.output);
                output.focus = map.stats;
                if let Err(error) = result {
                    output.focus_failure = Some(anyhow!("x264 focus: {error:#}"));
                    return Err(error);
                }
            } else {
                self.focus = None;
                converted = Instant::now();
                self.active.encoder.encode(number, idr, &mut emit)?;
                self.converted = Some(Converted::new(&job));
            }
        }
        self.spent.pictures += 1;
        self.spent.converted += converted - start;
        self.spent.encoded += converted.elapsed();
        if let Some(pictures) = &mut self.hevc_gop {
            // Account at submission so two in-flight pictures cannot both
            // request the reset. A codec reopen can also emit its own IDR.
            *pictures = if idr {
                1
            } else if emitted_idr {
                1 + u64::from(prior.is_some())
            } else {
                *pictures + 1
            };
        }
        shared.rate.store(rate, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_picture_goes_out_without_the_padding_of_a_constant_rate() {
        // As VCN 4 writes them: the filler unit comes last, with a start code of four bytes.
        let picture = [0, 0, 0, 1, 0x02, 0x01, 0xD0, 0x24, 0x80];
        let filler = [&[0, 0, 0, 1, 0x4C, 1][..], &[0xFF; 170_000], &[0x80]].concat();
        let written = [&picture[..], &filler].concat();
        let packet = |last| native::Packet {
            data: &written,
            last,
            keyframe: false,
        };
        let left = leave_out_padding(true, packet(true));
        assert_eq!(left.data, picture);
        // Only the picture itself is copied: what is kept takes no more room than it needs.
        assert!(copy_packet(false, &left, None).capacity() < written.len());
        assert_eq!(leave_out_padding(true, left).data, picture);
        // Every other encoder's pictures go out as they are, and so does all but the last piece.
        assert!(leave_out_padding(false, packet(true)).data == written);
        assert!(leave_out_padding(true, packet(false)).data == written);
        let zeros = native::Packet {
            data: &[0; 9],
            last: true,
            keyframe: false,
        };
        assert_eq!(leave_out_padding(true, zeros).data, [0; 9]);
    }

    #[test]
    fn failed_input_keeps_the_compositor_picture_until_the_wait_completes() {
        let source = super::super::tests::picture(&crate::capture::Device::none(), 0).texture;
        let weak = Arc::downgrade(&source);
        let mut waited = false;
        retire_failed_input(source, || {
            assert!(weak.upgrade().is_some());
            waited = true;
            true
        });
        assert!(waited);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn a_small_bitrate_step_waits_only_where_it_costs_a_keyframe() {
        let (live, idr) = (true, true);
        for (to, worth) in [(3800, false), (4399, false), (4400, true), (2000, true)] {
            assert_eq!(takes_rate(4000, to, !idr, !live), worth, "{to}");
            assert!(takes_rate(4000, to, idr, !live), "{to} with a keyframe");
            assert!(takes_rate(4000, to, !idr, live), "{to} in place");
        }
    }

    #[test]
    fn nvenc_idle_tail_requests_a_drain() {
        let state = Shared::new(true).unwrap();
        let start = Instant::now();
        assert!(state.next(true).is_none());
        assert!(start.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn first_amd_refusal_moves_only_capture_to_memory_and_tells_the_player() -> Result<()> {
        let mut state = Shared::new(true)?;
        let mut device = crate::capture::Device::none();
        device.luid = (810, 22);
        let gpu = device.key();
        let same_capture = device.clone();
        let mut next = crate::capture::Device::none();
        next.luid = device.luid;
        let maker = route::Maker::Capture;
        route::learn(gpu, maker, true);
        assert!(!state.retry_in_memory(&device, Some(maker)));
        let warnings = butterpollo_media_policy::recorded_warnings();
        state.amd_warnings = Some(warnings.clone());
        assert!(!state.retry_in_memory(&device, None));
        assert!(!state.retry_in_memory(&device, Some(route::Maker::Display)));
        assert_eq!(route::import(gpu, maker), Import::Works);
        assert!(state.retry_in_memory(&device, Some(maker)));
        assert!(same_capture.through_memory());
        assert!(!next.through_memory());
        assert_eq!(route::import(gpu, maker), Import::Works);
        route::learn(gpu, maker, false);
        assert!(next.through_memory());
        assert_eq!(route::import(gpu, route::Maker::Display), Import::Untried);
        assert_eq!(warnings.snapshot()[0].code, "encoder_memory");
        Ok(())
    }

    fn test_worker() -> Worker {
        Worker {
            shared: Arc::new(Shared::new(true).unwrap()),
            thread: None,
            patience: PATIENCE,
            amd: None,
            on_gpu: true,
        }
    }

    fn test_job() -> Job {
        Job {
            image: super::super::tests::picture(&crate::capture::Device::none(), 0),
            focus: None,
            plan: None,
            repeat: false,
            number: 1,
            idr: true,
            kbps: 4000,
            vbv_kbits: 100,
            cap: None,
            target: None,
            white_nits: 80.,
            metadata: native::Hdr::default(),
            overlay: None,
            submitted: Instant::now(),
        }
    }

    #[test]
    fn repeats_require_the_same_source_and_colour_conversion() {
        let mut job = test_job();
        let saved = Converted::new(&job);
        job.idr = false;
        job.number += 1;
        assert!(saved.matches(&job));
        job.metadata.max_cll = 1000;
        assert!(!saved.matches(&job));
        job.metadata = saved.hdr;
        job.white_nits += 1.;
        assert!(!saved.matches(&job));
        job.white_nits = saved.white;
        job.image = test_job().image;
        assert!(!saved.matches(&job));
        assert!(saved.source.upgrade().is_none());
    }

    #[test]
    fn idle_finish_does_not_flush_the_next_submission() {
        let worker = test_worker();
        assert!(worker.finish().unwrap().is_empty());
        assert!(!lock(&worker.shared.input).flush);
        worker.submit(test_job());
        assert_eq!(worker.shared.next(false).unwrap().0.number, 1);
        assert!(!lock(&worker.shared.input).flush);
    }

    #[test]
    fn finish_reports_failed_eos_even_with_ready_output() {
        let worker = test_worker();
        let state = &worker.shared;
        state.backlog.store(2, Ordering::Release);
        let now = Instant::now();
        let first = Stamp {
            cap: None,
            target: None,
            submitted: now,
            captured: now,
            recovers: false,
        };
        state.deliver(first.piece(vec![17], Unit::Whole, true), true);
        state.fail_drain(anyhow!("failed EOS"));
        assert_eq!(worker.finish().err().unwrap().to_string(), "failed EOS");
        assert_eq!(worker.backlog(), 0);
        assert_eq!(worker.take().unwrap()[0].bytes, [17]);
    }

    #[test]
    fn nvenc_delayed_output_uses_the_older_capture_and_packet_key_flag() {
        let now = Instant::now();
        let older = Stamp {
            cap: Some(111),
            target: Some(99),
            submitted: now - Duration::from_millis(20),
            captured: now - Duration::from_millis(25),
            recovers: true,
        };
        let current = Stamp {
            cap: Some(222),
            target: None,
            submitted: now,
            captured: now,
            recovers: false,
        };
        let stamp = Stamp::output(Some(older), current);
        let idr = stamp.piece(vec![], Unit::Whole, true);
        assert!(idr.idr && !idr.after_invalidation);
        assert_eq!(idr.presentation, Some(older.captured));
        assert_eq!(
            (idr.frame_cap_bytes, idr.frame_cap_target),
            (Some(111), Some(99))
        );
        assert!(idr.latency.unwrap() >= Duration::from_millis(20));
        let tail = Stamp::output(None, current).piece(vec![], Unit::Whole, false);
        assert!(!tail.idr && !tail.after_invalidation);
        assert_eq!(tail.presentation, Some(now));
        assert_eq!(tail.frame_cap_bytes, Some(222));
    }

    #[test]
    fn a_thread_the_driver_keeps_is_left_and_a_finished_one_is_joined() {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = held.recv();
        });
        assert!(!join_within(stuck, Duration::from_millis(20)));
        drop(release);
        assert!(join_within(
            std::thread::spawn(|| {}),
            Duration::from_secs(10)
        ));
    }
}
