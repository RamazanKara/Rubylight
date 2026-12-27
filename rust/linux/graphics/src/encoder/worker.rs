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
use butterpollo_media_policy::{WarningSink, pyrowave, rate_change::Settled, rtsp::Negotiated};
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
    /// Slices are put together into whole pictures.
    joined: AtomicBool,
    /// Last completed rate request and the corresponding encoder rate.
    rate: AtomicU64,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
pub(super) struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// How long the end waits for the thread. None: until it is done.
    patience: Option<Duration>,
    on_gpu: bool,
}
impl Worker {
    pub fn start(
        encoder: native::Encoder,
        settings: native::Settings,
        stream: Negotiated,
        on_gpu: bool,
        fec: u32,
        warnings: Arc<dyn WarningSink>,
    ) -> Result<Self> {
        let shared = Arc::new(Shared {
            input: Mutex::default(),
            work: Condvar::new(),
            output: Mutex::default(),
            signal: Signal::new()?,
            backlog: AtomicUsize::new(0),
            drawing: AtomicBool::new(false),
            joined: AtomicBool::new(settings.whole_frames),
            rate: AtomicU64::default(),
        });
        let state = shared.clone();
        let thread = std::thread::Builder::new()
            .name("encoder".into())
            .spawn(move || {
                // Encoding on the CPU is long work, which must not hold up the real-time
                // threads that capture and send.
                // On a GPU the first picture opens the device and the encoder, which may take
                // longer than a real-time thread may run without a pause.
                let mut waits_for_gpu = settings.backend != native::Backend::Software;
                let mut _priority = None;
                let mut encoding = Encoding {
                    size: (settings.width, settings.height),
                    focus: None,
                    imported: false,
                    metadata: settings.hdr,
                    av1: settings.codec == native::Codec::Av1,
                    kbps: settings.bitrate_kbps,
                    vbv_kbits: settings.vbv_kbits,
                    writer: Writer::new(&settings, &stream),
                    wave: (settings.codec == native::Codec::PyroWave).then(|| Box::new(Wave {
                        stream, fec, warnings,
                        row_order: Notice::default(), size: Notice::default(),
                        repeats: RepeatCache::default(),
                    })),
                    encoder,
                    on_gpu,
                    live_rate: settings.backend == native::Backend::Software
                        && settings.codec == native::Codec::H264,
                    spent: Spent::default(),
                };
                while let Some((job, lost)) = state.next() {
                    let mut finished = false;
                    state.drawing.store(true, Ordering::Release);
                    let drawn = job.image.texture.drawn();
                    state.drawing.store(false, Ordering::Release);
                    let result =
                        drawn.and_then(|()| encoding.run(job, lost, &state, &mut finished));
                    let failed = result.is_err();
                    if !failed && std::mem::take(&mut waits_for_gpu) {
                        _priority = Some(crate::capture::EncoderPriority::new());
                    }
                    if let Err(error) = result {
                        let loss = if settings.backend == native::Backend::Software {
                            None
                        } else {
                            crate::device_loss::DeviceLost::latched()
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
            patience: None,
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
        let mut output = lock(&self.shared.output);
        if output.ready.is_empty()
            && let Some(error) = output.error.take()
        {
            return Err(error);
        }
        Ok(std::mem::take(&mut output.ready))
    }
    pub fn finish(&self) -> Result<Vec<Encoded>> {
        let timer = crate::timing::Timer::new()?;
        let until = Instant::now() + std::time::Duration::from_secs(10);
        while self.backlog() > 0 {
            anyhow::ensure!(Instant::now() < until, "the encoder does not answer");
            self.shared.signal.reset()?;
            if self.backlog() > 0 {
                let turn = Instant::now() + std::time::Duration::from_millis(100);
                timer.until_or_signal(turn, &self.shared.signal)?;
            }
        }
        self.take()
    }
    /// The end gives the thread only a moment. A driver may keep it for ever.
    pub fn leave_behind(&mut self) {
        self.patience = Some(Duration::from_millis(200));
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
        let mut input = lock(&self.shared.input);
        input.stop = true;
        input.jobs.clear();
        drop(input);
        self.shared.work.notify_one();
        let Some(thread) = self.thread.take() else {
            return;
        };
        if let Some(patience) = self.patience {
            let until = Instant::now() + patience;
            while !thread.is_finished() {
                if Instant::now() >= until {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let _ = thread.join();
    }
}
impl Shared {
    /// The next picture and the loss reported before it; `None` at the end.
    fn next(&self) -> Option<(Job, Option<u64>)> {
        let mut input = lock(&self.input);
        loop {
            if input.stop {
                return None;
            }
            if let Some(job) = input.jobs.pop_front() {
                return Some((job, input.lost.take()));
            }
            input = self
                .work
                .wait(input)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
    /// Hands over a piece. With a picture's last one the encoder counts as free in the same
    /// moment: whoever takes it, or waits for the encoder to finish, sees both or neither.
    fn deliver(&self, piece: Encoded, ends: bool) {
        let mut output = lock(&self.output);
        output.ready.push(piece);
        if ends {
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
    encoder: native::Encoder,
    writer: Writer,
    av1: bool,
    on_gpu: bool,
    /// The encoder takes a new rate without starting over.
    live_rate: bool,
    /// The encoder read a GPU buffer before.
    imported: bool,
    metadata: Option<native::Hdr>,
    kbps: u32,
    vbv_kbits: u32,
    spent: Spent,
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
/// Whether a new rate is worth the keyframe that most encoders need for it. Less than a tenth
/// is within what the link estimate moves by itself.
fn worth_a_keyframe(from: u32, to: u32) -> bool {
    from.abs_diff(to) >= from.max(1).div_ceil(10)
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

impl Encoding {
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
            self.writer.write(job, &mut self.encoder.planes()?)?;
            None
        };
        let converted = Instant::now();
        let boundary = if wave.stream.pyrowave_records {
            u32::MAX as usize
        } else {
            pyrowave::PACKET_BOUNDARY
        };
        let (bytes, packets) = match self.encoder.encode_pyrowave(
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
                    self.encoder.refused_buffer(),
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
            && (self.live_rate || job.idr || worth_a_keyframe(self.kbps, job.kbps))
        {
            self.encoder.set_bitrate(job.kbps, job.vbv_kbits)?;
            (self.kbps, self.vbv_kbits) = (job.kbps, job.vbv_kbits);
        }
        if let Some(metadata) = &mut self.metadata
            && *metadata != job.metadata
        {
            self.encoder.set_hdr(job.metadata);
            *metadata = job.metadata;
        }
        let mut idr = job.idr;
        let mut recovers = false;
        if let Some(lost) = lost
            && !idr
        {
            recovers = self.encoder.invalidate(lost as i64);
            idr = !recovers;
        }
        // Only a whole picture can carry the reference-repair packet type.
        let joined = recovers || shared.joined.load(Ordering::Acquire);
        let av1 = self.av1;
        let mut whole: Option<Vec<u8>> = None;
        let mut index = 0;
        let piece = |bytes: Vec<u8>, unit: Unit, keyframe: bool| Encoded {
            bytes,
            framing: None,
            unit,
            idr: keyframe,
            after_invalidation: recovers && !keyframe,
            ltr_marked: false,
            frame_cap_bytes: job.cap,
            reencoded: false,
            frame_cap_target: job.target,
            latency: Some(job.submitted.elapsed()),
            ready_at: Some(Instant::now()),
            presentation: Some(job.image.captured),
        };
        let mut emit = |packet: native::Packet<'_>| {
            let ends = packet.last && !std::mem::replace(finished, true);
            // Some VA-API drivers start each AV1 temporal unit directly with the sequence
            // or frame header. Give raw OBU readers the delimiter during the one required copy.
            let prefix = av1
                && packet
                    .data
                    .first()
                    .is_some_and(|byte| (byte >> 3) & 15 != 2);
            let room = packet.data.len() + if prefix { 2 } else { 0 };
            let copy = |mut bytes: Vec<u8>| {
                if prefix && bytes.is_empty() {
                    bytes.extend_from_slice(&[0x12, 0]);
                }
                bytes.extend_from_slice(packet.data);
                bytes
            };
            if joined || packet.keyframe || whole.is_some() || (packet.last && index == 0) {
                let bytes = whole.take().unwrap_or_else(|| frame_pool::take(room));
                let bytes = copy(bytes);
                if packet.last {
                    shared.deliver(piece(bytes, Unit::Whole, packet.keyframe), ends);
                } else {
                    whole = Some(bytes);
                }
                return;
            }
            let bytes = copy(frame_pool::take(room));
            let unit = if packet.last {
                Unit::Last { index }
            } else {
                Unit::Slice { index }
            };
            index += 1;
            shared.deliver(piece(bytes, unit, false), ends);
        };
        let number = job.number as i64;
        let rate = u64::from(job.kbps) << 32 | u64::from(self.kbps);
        let start = Instant::now();
        self.spent.waited += start - job.submitted;
        let converted;
        if self.on_gpu {
            let image = job
                .image
                .texture
                .dmabuf()?
                .ok_or_else(|| anyhow!("the capture gave up its GPU buffers"))?;
            let view = self.writer.view(&job)?;
            converted = Instant::now();
            let result = self
                .encoder
                .encode_view(&image, &view, number, idr, &mut emit);
            learn_import(
                &mut self.imported,
                &job.image,
                result.is_ok(),
                self.encoder.refused_buffer(),
            );
            result?;
        } else {
            let mut planes = self.encoder.planes()?;
            self.writer.write(&job, &mut planes)?;
            if let Some(request) = job.focus {
                let map = self.focus.get_or_insert_with(|| {
                    Box::new(focus::Map::new(self.size, lock(&shared.output).focus))
                });
                map.prepare(request, &planes, idr || self.spent.pictures == 0, recovers);
                converted = Instant::now();
                let result = map.encode(&mut self.encoder, number, idr, &mut emit);
                let mut output = lock(&shared.output);
                output.focus = map.stats;
                if let Err(error) = result {
                    output.focus_failure = Some(anyhow!("x264 focus: {error:#}"));
                    return Err(error);
                }
            } else {
                self.focus = None;
                converted = Instant::now();
                self.encoder.encode(number, idr, &mut emit)?;
            }
        }
        self.spent.pictures += 1;
        self.spent.converted += converted - start;
        self.spent.encoded += converted.elapsed();
        shared.rate.store(rate, Ordering::Release);
        Ok(())
    }
}
