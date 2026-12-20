//! Encodes the newest captured frame, splits it into packets and sends them.

use crate::{
    frames::{Frames, News, Recovery, SURFACES},
    lock,
    media::{self, Media},
    nvenc::{Cuda, Encoder, Mapped, Picture, Scaler, Surface},
    pace::Pace,
    scale::Fit,
};
use anyhow::{Context, Result, bail};
use butterpollo_media_policy::{packet::VideoPacketizer, rtsp::Negotiated};
use serde::Serialize;
use std::{
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Extra packets per hundred, so a few lost ones can be rebuilt.
const FEC_PERCENT: usize = 10;
/// How long a still picture goes without being sent again.
const REPEAT: Duration = Duration::from_millis(100);
/// What is sent at once before the rest of a frame is spread out.
const BURST_BYTES: usize = 32 * 1024;
/// What is sent at once after that.
const STEP_BYTES: usize = 8 * 1024;

struct Shared {
    frames: Frames,
    closed: Option<String>,
}

/// Where the capture leaves frames for the encoders. Outlives the streams that show it.
pub(crate) struct Feed {
    cuda: Arc<Cuda>,
    surfaces: Vec<Arc<Surface>>,
    size: (u32, u32),
    fps: u32,
    shared: Mutex<Shared>,
    changed: Condvar,
}

/// Why the encoder woke up.
enum Wake {
    Frame(usize, Instant),
    Recover,
    Idle,
}

impl Feed {
    /// A feed for an app that draws `fps` frames a second at most. It is black until the app
    /// draws: that can take longer than clients wait for a picture.
    pub(crate) fn new(width: u32, height: u32, fps: u32) -> Result<Self> {
        let cuda = Cuda::open()?;
        let surfaces = (0..SURFACES)
            .map(|_| Surface::new(&cuda, width, height).map(Arc::new))
            .collect::<Result<Vec<_>>>()?;
        let feed = Self {
            cuda,
            surfaces,
            size: (width, height),
            fps,
            shared: Mutex::new(Shared {
                frames: Frames::default(),
                closed: None,
            }),
            changed: Condvar::new(),
        };
        let stride = width as usize * 4;
        let black = vec![0; stride * height as usize];
        feed.store(Instant::now(), |surface| surface.upload(&black, stride))?;
        Ok(feed)
    }

    /// For frames in memory that the GPU reads directly.
    pub(crate) fn mapped(&self) -> Result<Mapped> {
        Mapped::new(&self.cuda)
    }

    /// Fills a surface with `fill` and makes it the newest frame.
    pub(crate) fn store(
        &self,
        captured: Instant,
        fill: impl FnOnce(&Surface) -> Result<()>,
    ) -> Result<()> {
        let slot = lock(&self.shared).frames.fill();
        let slot = slot.context("no surface is free")?;
        let filled = self
            .surfaces
            .get(slot)
            .context("unknown surface")
            .and_then(|surface| fill(surface));
        lock(&self.shared)
            .frames
            .filled(filled.is_ok().then_some(captured));
        self.changed.notify_all();
        filled
    }

    /// No more frames come; the first reason is kept.
    pub(crate) fn close(&self, reason: String) {
        lock(&self.shared).closed.get_or_insert(reason);
        self.changed.notify_all();
    }

    /// Why no more frames come, if none do.
    pub(crate) fn closed(&self) -> Option<String> {
        lock(&self.shared).closed.clone()
    }
}

/// One stream's view of the feed.
pub(crate) struct Viewer {
    feed: Arc<Feed>,
    place: usize,
}

impl Viewer {
    pub(crate) fn new(feed: Arc<Feed>) -> Result<Self> {
        let place = lock(&feed.shared).frames.join();
        let place = place.context("too many devices show this app")?;
        Ok(Self { feed, place })
    }

    pub(crate) fn recover(&self, recovery: Recovery) {
        lock(&self.feed.shared).frames.recover(self.place, recovery);
        self.feed.changed.notify_all();
    }

    /// Waits for a newer frame that `pace` lets through. The one the encoder had may be filled
    /// again then.
    fn next(&self, pace: Option<&Pace>) -> Result<(Wake, Option<Recovery>)> {
        let began = Instant::now();
        let mut shared = lock(&self.feed.shared);
        loop {
            if let Some(reason) = &shared.closed {
                bail!("{reason}");
            }
            let ready = match (shared.frames.news(self.place), pace) {
                (None, _) => began + REPEAT,
                (Some(_), None) => break,
                (Some(News::Recovery), Some(pace)) => pace.open(),
                (Some(News::Frame { captured, drawn }), Some(pace)) => pace.when(captured, drawn),
            };
            let left = ready.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            (shared, _) = self
                .feed
                .changed
                .wait_timeout(shared, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let recovery = shared.frames.recovery(self.place);
        let wake = match shared.frames.show(self.place) {
            Some((slot, captured)) => Wake::Frame(slot, captured),
            None if recovery.is_some() => Wake::Recover,
            None => Wake::Idle,
        };
        Ok((wake, recovery))
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        lock(&self.feed.shared).frames.leave(self.place);
    }
}

/// Draws frames in the client's size.
enum Drawer {
    Gpu(Scaler),
    /// Several milliseconds slower: each frame leaves the GPU and comes back.
    Cpu {
        from: Vec<u8>,
        to: Vec<u8>,
    },
}

/// Frames in the client's size, when the app has another: it keeps the one it was started with.
struct Scaled {
    fit: Fit,
    drawer: Drawer,
    surface: Arc<Surface>,
}

impl Scaled {
    fn new(cuda: &Arc<Cuda>, fit: Fit) -> Result<Self> {
        let (width, height) = fit.to();
        let drawer = match Scaler::new(cuda) {
            Ok(scaler) => Drawer::Gpu(scaler),
            Err(error) => {
                tracing::warn!("scaling on the CPU, which adds delay: {error:#}");
                Drawer::Cpu {
                    from: Vec::new(),
                    to: Vec::new(),
                }
            }
        };
        Ok(Self {
            fit,
            drawer,
            surface: Arc::new(Surface::new(cuda, width, height)?),
        })
    }

    fn show(&mut self, frame: &Surface) -> Result<()> {
        match &mut self.drawer {
            Drawer::Gpu(scaler) => scaler.draw(&self.fit, frame, &self.surface),
            Drawer::Cpu { from, to } => {
                frame.download(from)?;
                self.fit.draw(from, to)?;
                self.surface.upload(to, self.fit.stride())
            }
        }
    }
}

/// What the stream did, for the log.
#[derive(Default)]
struct Totals {
    frames: u64,
    repeats: u64,
    whole: u64,
    bytes: u64,
    prepare: Duration,
    encode: Duration,
    encode_max: Duration,
    send: Duration,
    total: Duration,
    total_max: Duration,
}

/// Streams what `viewer` sees to the client until `stop` is set or something fails.
pub(crate) fn run(
    stream: &Negotiated,
    key: [u8; 16],
    viewer: &Viewer,
    mut media: Media,
    figures: &Mutex<Option<Figures>>,
    stop: &AtomicBool,
) -> Result<()> {
    crate::priority::raise_current("video");
    let feed = &*viewer.feed;
    let size = (stream.width, stream.height);
    let mut scaled = if size == feed.size {
        None
    } else {
        tracing::info!(app = ?feed.size, client = ?size, "scaling the picture");
        Some(Scaled::new(&feed.cuda, Fit::new(feed.size, size)?)?)
    };
    let mut encoder = Encoder::new(
        &feed.cuda,
        stream,
        match &scaled {
            Some(scaled) => std::slice::from_ref(&scaled.surface),
            None => &feed.surfaces,
        },
    )?;
    let mut pace = Pace::new(feed.fps, stream.fps_millihz(), Instant::now());
    let mut packetizer = VideoPacketizer {
        sequence: 0,
        iv_counter: 0,
        // Clients count frames from 1.
        frame: 1,
        packet_size: stream.packet_size,
        fec_percent: FEC_PERCENT,
        min_fec: stream.min_fec,
        key: (stream.encryption & 2 != 0).then_some(key),
    };
    let began = Instant::now();
    let mut current: Option<usize> = None;
    let mut first = true;
    let mut totals = Totals::default();
    let mut reported = began;
    while !stop.load(Ordering::Relaxed) {
        if !media.learn() {
            // Nobody to send to yet; frames only replace each other meanwhile.
            media.wait(Duration::from_millis(5));
            continue;
        }
        let (wake, mut recovery) = viewer.next(pace.as_ref())?;
        let captured = match wake {
            Wake::Frame(slot, captured) => {
                current = Some(match &mut scaled {
                    Some(scaled) => {
                        scaled.show(feed.surfaces.get(slot).context("unknown surface")?)?;
                        0
                    }
                    None => slot,
                });
                captured
            }
            Wake::Recover | Wake::Idle => Instant::now(),
        };
        if let Some(pace) = &mut pace {
            pace.shown(captured);
        }
        let Some(slot) = current else {
            // A request before the first frame is met by that frame.
            continue;
        };
        if first {
            recovery = Some(Recovery::Whole);
            first = false;
        }
        let (picture, invalidated) = match recovery {
            None => (Picture::Next, false),
            Some(Recovery::Without { first, last })
                if last < packetizer.frame
                    && encoder.forget(first, last.max(packetizer.frame - 1))? =>
            {
                (Picture::Next, true)
            }
            Some(_) => (Picture::Whole, false),
        };
        let prepare = captured.elapsed();
        let encoding = Instant::now();
        let encoded = encoder.encode(slot, packetizer.frame, picture)?;
        let encode = encoding.elapsed();
        let latency = u64::try_from(captured.elapsed().as_micros()).unwrap_or(u64::MAX);
        let packets = packetizer.encode_recovery(
            &encoded.data,
            encoded.whole,
            invalidated,
            timestamp(captured.saturating_duration_since(began)),
            latency,
        )?;
        let sending = Instant::now();
        send(&media, &packets, stream.bitrate_kbps, stream.fps_millihz());

        let total = captured.elapsed();
        totals.frames += 1;
        totals.repeats += u64::from(!matches!(wake, Wake::Frame(..)));
        totals.whole += u64::from(encoded.whole);
        totals.bytes += encoded.data.len() as u64;
        totals.prepare += prepare;
        totals.encode += encode;
        totals.send += sending.elapsed();
        totals.encode_max = totals.encode_max.max(encode);
        totals.total += total;
        totals.total_max = totals.total_max.max(total);
        if reported.elapsed() >= Duration::from_secs(10) {
            *lock(figures) = Some(report(&totals, reported.elapsed()));
            totals = Totals::default();
            reported = Instant::now();
        }
    }
    Ok(())
}

/// How a stream went in the last seconds.
#[derive(Clone, Copy, Serialize)]
pub(crate) struct Figures {
    fps: f64,
    /// Frames sent only because the picture stood still or the client lost one.
    repeats: u64,
    mbps: f64,
    /// From the capture of a frame until its encoding began: copying, resizing and waiting.
    prepare_ms: f64,
    encode_ms: f64,
    encode_max_ms: f64,
    send_ms: f64,
    /// From the capture of a frame until it was sent.
    total_ms: f64,
    total_max_ms: f64,
    #[serde(skip)]
    pub(crate) taken: Instant,
}

fn report(totals: &Totals, time: Duration) -> Figures {
    let frames = totals.frames.max(1) as f64;
    let ms = |time: Duration| (time.as_secs_f64() * 1e5).round() / 1e2;
    let figures = Figures {
        fps: (totals.frames as f64 / time.as_secs_f64() * 10.).round() / 10.,
        repeats: totals.repeats,
        mbps: (totals.bytes as f64 * 8. / time.as_secs_f64() / 1e5).round() / 10.,
        prepare_ms: ms(totals.prepare.div_f64(frames)),
        encode_ms: ms(totals.encode.div_f64(frames)),
        encode_max_ms: ms(totals.encode_max),
        send_ms: ms(totals.send.div_f64(frames)),
        total_ms: ms(totals.total.div_f64(frames)),
        total_max_ms: ms(totals.total_max),
        taken: Instant::now(),
    };
    tracing::info!(
        fps = figures.fps,
        repeats = figures.repeats,
        whole = totals.whole,
        mbps = figures.mbps,
        prepare_ms = figures.prepare_ms,
        encode_ms = figures.encode_ms,
        encode_max_ms = figures.encode_max_ms,
        send_ms = figures.send_ms,
        total_ms = figures.total_ms,
        total_max_ms = figures.total_max_ms,
        "video"
    );
    figures
}

/// The stream's 90 kHz clock, which wraps around.
pub(crate) fn timestamp(elapsed: Duration) -> u32 {
    (elapsed.as_micros() * 9 / 100) as u32
}

/// How long a frame's packets may wait for room in a full socket queue: half a frame period of
/// the stream, and at most 8 ms. Without a frame rate, 4 ms.
fn send_budget(fps_millihz: u32) -> media::Budget {
    let wait = match fps_millihz {
        0 => Duration::from_millis(4),
        millihz => Duration::from_secs_f64(500. / f64::from(millihz)).min(Duration::from_millis(8)),
    };
    media::Budget::within(wait)
}

/// Sends one frame, spread out enough not to overflow the buffers on the way. Packets dropped
/// for lack of room still count towards the pacing, so later ones are not sent in a burst.
fn send(media: &Media, packets: &[Vec<u8>], bitrate_kbps: u32, fps_millihz: u32) {
    let mut budget = send_budget(fps_millihz);
    let bytes_per_second = (f64::from(bitrate_kbps) * 1000. * 6.).max(200e6) / 8.;
    let began = Instant::now();
    let mut sent = 0_usize;
    let mut rest = packets;
    while !rest.is_empty() {
        let limit = match sent.checked_sub(BURST_BYTES) {
            None => BURST_BYTES - sent,
            Some(ahead) => {
                let due = Duration::from_secs_f64(ahead as f64 / bytes_per_second);
                let early = due.saturating_sub(began.elapsed());
                if early > Duration::from_micros(100) {
                    std::thread::sleep(early);
                }
                STEP_BYTES
            }
        };
        let (batch, later) = media::batch(rest, limit);
        media.send_all(batch, &mut budget);
        sent += batch.iter().map(Vec::len).sum::<usize>();
        rest = later;
    }
}
