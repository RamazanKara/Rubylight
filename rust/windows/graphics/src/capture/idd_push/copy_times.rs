//! Times a few of the display driver's copies a second for the log
//! (`butterpollo_media_policy::display_copy_times`).
//!
//! The driver hands a picture over as soon as its copy is queued, and the card says when the copy
//! is done. A thread of its own waits for that, so neither the capture nor the encoder does.
//!
//! Reading the line in a report: the first copies of a stream can take 0.4 to 0.8 s with either swap
//! chain, on a card that copies normally afterwards (seen on a Radeon 780M). So a high `copy_max_ms`
//! or a few `unfinished` in the first line mean nothing by themselves; `copy_p50_ms` and
//! `copy_p95_ms` say how the card copies.

use super::{Fences, frame_ring::qpc_micros, qpc_frequency, qpc_now};
use butterpollo_media_policy::{
    display_copy_times::{CopyTimes, EVERY, LONGEST, REPORT},
    display_swap_chain::path,
};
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
    written: ID3D12Fence,
    seq: u64,
    acquired: u64,
    /// The copy was done when the host took the picture, at this time.
    done: Option<u64>,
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
                qpc_now().max(0) as u64
            }
        };
        let micros = qpc_micros(self.acquired, done, qpc_frequency());
        (micros > 0).then(|| Duration::from_micros(micros))
    }
}

/// Ends with the capture: its thread writes the last line and stops when this is dropped.
pub(super) struct Sampler {
    due: Instant,
    pictures: Sender<Picture>,
}

impl Sampler {
    pub(super) fn new(output: &str, copy_queue: bool) -> Self {
        let (pictures, waiting) = channel();
        let output = output.to_owned();
        let thread = std::thread::Builder::new().name("copy-times".into());
        if let Err(error) = thread.spawn(move || run(&output, copy_queue, &waiting)) {
            tracing::debug!(%error, "the display driver's copies are not timed");
        }
        Self {
            due: Instant::now(),
            pictures,
        }
    }

    /// The host took the picture `seq` at `taken`.
    pub(super) fn picture(&mut self, fences: &Fences, seq: u64, acquired: u64, taken: u64) {
        let now = Instant::now();
        if now < self.due {
            return;
        }
        self.due = now + EVERY;
        // SAFETY: reads a counter of a live fence.
        let done = unsafe { fences.written.GetCompletedValue() } >= seq;
        let _ = self.pictures.send(Picture {
            written: fences.written.clone(),
            seq,
            acquired,
            done: done.then_some(taken),
        });
    }
}

fn run(output: &str, copy_queue: bool, pictures: &Receiver<Picture>) {
    // A game that fills the processor must not make a copy look slow.
    // SAFETY: changes only this thread's own priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    let mut times = CopyTimes::default();
    let mut report = Instant::now() + REPORT;
    loop {
        let next = pictures.recv_timeout(report.saturating_duration_since(Instant::now()));
        if let Ok(picture) = &next {
            times.add(picture.took(LONGEST));
        }
        let ended = matches!(next, Err(RecvTimeoutError::Disconnected));
        if !ended && Instant::now() < report {
            continue;
        }
        report = Instant::now() + REPORT;
        if let Some(all) = times.take() {
            tracing::info!(
                output,
                swap_chain = path(copy_queue),
                pictures = all.pictures,
                copy_p50_ms = all.p50_ms,
                copy_p95_ms = all.p95_ms,
                copy_max_ms = all.max_ms,
                unfinished = all.unfinished,
                "copy times of the virtual display's pictures"
            );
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
    fn a_copy_is_timed_until_the_card_says_that_it_is_done() -> anyhow::Result<()> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: the default adapter, software where there is no other, and a live local.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device)? };
        // SAFETY: the device is live, and the fence owns itself.
        let fence: ID3D12Fence = unsafe { device.unwrap().CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        let picture = || Picture {
            written: fence.clone(),
            seq: 1,
            acquired: qpc_now() as u64,
            done: None,
        };
        assert_eq!(picture().took(LONGEST), None, "a copy that never ends");
        // The limit leaves room for a PC that is overloaded while it tests.
        let limit = Duration::from_secs(20);
        let slow = picture();
        let waiting = std::thread::spawn(move || slow.took(limit));
        std::thread::sleep(Duration::from_millis(30));
        // SAFETY: signals our own live fence.
        unsafe { fence.Signal(1)? };
        let took = waiting.join().unwrap().expect("this copy ended");
        assert!(
            (Duration::from_millis(29)..limit).contains(&took),
            "{took:?}"
        );
        // The host found the copy done: what passes until this thread looks doesn't count.
        let mut quick = picture();
        quick.done = Some(quick.acquired + qpc_frequency() as u64 / 1000);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(quick.took(LONGEST), Some(Duration::from_millis(1)));
        Ok(())
    }
}
