//! Times a few of the display driver's copies a second for the log
//! (`butterpollo_media_policy::display_copy_times`).
//!
//! The driver hands a picture over as soon as its copy is queued, and the card says when the copy
//! is done. A thread of its own waits for that, so neither the capture nor the encoder does. The
//! same moment, passed on with the picture, tells a stream how long it waited for the card
//! (`butterpollo_media_policy::drawing_wait`).
//!
//! Reading the line in a report: the first copies of a stream can take 0.4 to 0.8 s with either swap
//! chain, on a card that copies normally afterwards (seen on a Radeon 780M). So a high `copy_max_ms`
//! or a few `unfinished` in the first line mean nothing by themselves; `copy_p50_ms` and
//! `copy_p95_ms` say how the card copies. `queue` is the driver's D3D12 queue, and `ran_p50_ms` how
//! long the card itself worked on a copy, without the wait for its turn.

use super::{Fences, frame_ring::qpc_micros, qpc_frequency, qpc_now};
use butterpollo_media_policy::{
    display_copy_times::{CopyTimes, EVERY, LONGEST, REPORT, SlowCopies, slow},
    display_swap_chain::path,
    drawing_wait::Drawn,
};
use rubylight_vdisplay_proto::ring::{self, CopyRun};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    time::{Duration, Instant},
};
use windows::Win32::{
    Graphics::Direct3D12::ID3D12Fence,
    System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST},
};

/// One picture: when the driver got it from Windows, and the fence value that ends its copy.
struct Picture {
    shape: Shape,
    written: ID3D12Fence,
    seq: u64,
    acquired: u64,
    /// The copy was done when the host took the picture, at this time.
    done: Option<u64>,
    /// Set when the copy is done, for the streams that show the picture.
    drawn: Drawn,
    /// The driver's newest finished copy, an earlier picture's.
    run: Option<CopyRun>,
}
// SAFETY: D3D12 fences are free-threaded, and the other fields are plain numbers.
unsafe impl Send for Picture {}

impl Picture {
    /// How long its copy took; None when it is not done after `longest`.
    fn took(&self, longest: Duration) -> Option<Duration> {
        let done = match self.done {
            Some(done) => done,
            None => {
                crate::compute::wait_fence_until(&self.written, self.seq, Instant::now() + longest)
                    .ok()?;
                let _ = self.drawn.set(Instant::now());
                qpc_now().max(0) as u64
            }
        };
        let micros = qpc_micros(self.acquired, done, qpc_frequency());
        (micros > 0).then(|| Duration::from_micros(micros))
    }
}

/// What a copy moves: a slow card can be slow with large pictures only (issue #256).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) width: u32,
    pub(super) height: u32,
    /// The `DXGI_FORMAT`.
    pub(super) format: u32,
}
impl Shape {
    fn bytes(self) -> u64 {
        let pixel = match ring::Format::from_wire(self.format) {
            Some(ring::Format::Rgba16F) => 8,
            _ => 4,
        };
        u64::from(self.width) * u64::from(self.height) * pixel
    }
}
impl std::fmt::Display for Shape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            width,
            height,
            format,
        } = self;
        match ring::Format::from_wire(*format) {
            Some(ring::Format::Bgra8) => write!(f, "{width}x{height} BGRA8"),
            Some(ring::Format::Rgba16F) => write!(f, "{width}x{height} RGBA16F"),
            None => write!(f, "{width}x{height} format {format}"),
        }
    }
}

/// Ends with the capture: its thread writes the last line and stops when this is dropped.
pub(super) struct Sampler {
    due: Instant,
    pictures: Sender<Picture>,
    slow: SlowCopies,
    /// The card has the PC's memory, so its copies may take longer.
    shared_memory: bool,
    /// The card was just found to copy far too slowly.
    too_slow: bool,
}

impl Sampler {
    pub(super) fn new(
        output: &str,
        gpu: &str,
        d3d12: bool,
        refresh_hz: Option<u32>,
        shared_memory: bool,
    ) -> Self {
        let (pictures, waiting) = channel();
        let (output, gpu) = (output.to_owned(), gpu.to_owned());
        let thread = std::thread::Builder::new().name("copy-times".into());
        if let Err(error) = thread.spawn(move || run(&output, &gpu, d3d12, refresh_hz, &waiting)) {
            tracing::debug!(%error, "the display driver's copies are not timed");
        }
        Self {
            due: Instant::now(),
            pictures,
            slow: SlowCopies::default(),
            shared_memory,
            too_slow: false,
        }
    }

    /// Whether the card was found to copy far too slowly since the last call: true once at most.
    pub(super) fn too_slow(&mut self) -> bool {
        std::mem::take(&mut self.too_slow)
    }

    /// The host took the picture `seq` of `shape`, which the driver got at `acquired`, at `taken`; `run`
    /// is the driver's newest finished copy. Returns where the time it was drawn at will stand, for the
    /// few pictures that are timed.
    pub(super) fn picture(
        &mut self,
        fences: &Fences,
        shape: Shape,
        run: Option<CopyRun>,
        (seq, acquired): (u32, u64),
        taken: u64,
    ) -> Option<Drawn> {
        let seq = u64::from(seq);
        let now = Instant::now();
        if now < self.due {
            return None;
        }
        self.due = now + EVERY;
        let limit = slow(shape.bytes(), self.shared_memory);
        if let Some(run) = run
            && let Some(typical) = self.slow.see(now, run.count, worked(run), limit)
        {
            self.too_slow = true;
            tracing::warn!(
                queue = ?run.queue,
                card_worked_ms = typical.as_secs_f64() * 1000.,
                limit_ms = limit.as_millis() as u64,
                picture = %shape,
                "this graphics card copies the virtual display's pictures far too slowly with D3D12; Rubylight makes the display again and asks the driver for D3D11"
            );
        }
        // SAFETY: reads a counter of a live fence.
        let done = unsafe { fences.written.GetCompletedValue() } >= seq;
        let drawn = Drawn::default();
        if done {
            let _ = drawn.set(now);
        }
        let _ = self.pictures.send(Picture {
            shape,
            written: fences.written.clone(),
            seq,
            acquired,
            done: done.then_some(taken),
            drawn: drawn.clone(),
            run,
        });
        Some(drawn)
    }
}

/// How long the card worked on a copy.
fn worked(run: CopyRun) -> Duration {
    Duration::from_micros(u64::from(run.micros))
}

fn run(
    output: &str,
    gpu: &str,
    d3d12: bool,
    refresh_hz: Option<u32>,
    pictures: &Receiver<Picture>,
) {
    // A game that fills the processor must not make a copy look slow.
    // SAFETY: changes only this thread's own priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    let mut times = CopyTimes::default();
    // A capture keeps the shape of its first picture: another one opens the capture again.
    let mut shape = None;
    let mut queue = None;
    let refresh = refresh_hz
        .filter(|hz| *hz > 0)
        .map(|hz| Duration::from_secs(1) / hz);
    let mut told = false;
    let mut report = Instant::now() + REPORT;
    loop {
        let next = pictures.recv_timeout(report.saturating_duration_since(Instant::now()));
        if let Ok(picture) = &next {
            shape = Some(picture.shape);
            times.add(picture.took(LONGEST));
            if let Some(run) = picture.run {
                queue = Some(run.queue);
                times.add_run(worked(run));
            }
        }
        let ended = matches!(next, Err(RecvTimeoutError::Disconnected));
        if !ended && Instant::now() < report {
            continue;
        }
        report = Instant::now() + REPORT;
        if let Some(all) = times.take() {
            tracing::info!(
                output,
                gpu,
                swap_chain = path(d3d12),
                queue = queue.map(tracing::field::debug),
                picture = %shape.map(|shape| shape.to_string()).unwrap_or_default(),
                pictures = all.pictures,
                copy_p50_ms = all.p50_ms,
                copy_p95_ms = all.p95_ms,
                copy_max_ms = all.max_ms,
                unfinished = all.unfinished,
                ran_p50_ms = all.ran_p50_ms,
                ran_max_ms = all.ran_max_ms,
                "copy times of the virtual display's pictures"
            );
            if !told && refresh.is_some_and(|refresh| all.waits(refresh)) {
                told = true;
                tracing::warn!(
                    output,
                    copy_p50_ms = all.p50_ms,
                    ran_p50_ms = all.ran_p50_ms,
                    refresh_hz,
                    "the virtual display's pictures wait longer than one refresh for their turn on the graphics card, which copies them quickly"
                );
            }
        }
        if ended {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::{
        Direct3D::D3D_FEATURE_LEVEL_11_0,
        Direct3D12::{D3D12_FENCE_FLAG_NONE, D3D12CreateDevice, ID3D12Device},
    };

    #[test]
    fn the_log_names_a_pictures_size_and_format() {
        let name = |format| {
            Shape {
                width: 3840,
                height: 2160,
                format,
            }
            .to_string()
        };
        assert_eq!(name(ring::FORMAT_RGBA16F), "3840x2160 RGBA16F");
        assert_eq!(name(ring::FORMAT_BGRA8), "3840x2160 BGRA8");
        assert_eq!(name(24), "3840x2160 format 24");
    }

    #[test]
    fn a_copy_is_timed_until_the_card_says_that_it_is_done() -> anyhow::Result<()> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: the default adapter, software where there is no other, and a live local.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device)? };
        // SAFETY: the device is live, and the fence owns itself.
        let fence: ID3D12Fence = unsafe { device.unwrap().CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        let picture = || Picture {
            shape: Shape {
                width: 64,
                height: 64,
                format: ring::FORMAT_BGRA8,
            },
            written: fence.clone(),
            seq: 1,
            acquired: qpc_now() as u64,
            done: None,
            drawn: Drawn::default(),
            run: None,
        };
        let endless = picture();
        assert_eq!(endless.took(LONGEST), None, "a copy that never ends");
        assert_eq!(endless.drawn.get(), None);
        // The limit leaves room for a PC that is overloaded while it tests.
        let limit = Duration::from_secs(20);
        let slow = picture();
        let (drawn, before) = (slow.drawn.clone(), Instant::now());
        let waiting = std::thread::spawn(move || slow.took(limit));
        std::thread::sleep(Duration::from_millis(30));
        // SAFETY: signals our own live fence.
        unsafe { fence.Signal(1)? };
        let took = waiting.join().unwrap().expect("this copy ended");
        assert!(
            (Duration::from_millis(29)..limit).contains(&took),
            "{took:?}"
        );
        let drawn = drawn
            .get()
            .expect("the stream hears of it")
            .duration_since(before);
        assert!(
            (Duration::from_millis(29)..limit).contains(&drawn),
            "{drawn:?}"
        );
        // The host found the copy done: what passes until this thread looks doesn't count.
        let mut quick = picture();
        quick.done = Some(quick.acquired + qpc_frequency() as u64 / 1000);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(quick.took(LONGEST), Some(Duration::from_millis(1)));
        Ok(())
    }
}
