//! Numeric, nonblocking picture tap shared by GameStream and native.
#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;

    #[test]
    fn timing_report_no_queue_until_start_and_no_wait_for_consumer() {
        let tap = Tap::default();
        tap.record(|| panic!("off"));
        assert!(tap.queue.get().is_none());
        tap.begin(1);
        for _ in 0..=CAPACITY {
            tap.record(|| Sample::test(Instant::now()));
        }
        tap.end(1);
        assert_eq!(tap.lost(), 1);
        assert_eq!(tap.drain(1).count(), CAPACITY);
        tap.record(|| panic!("after stop"));
    }

    #[ignore = "release microbenchmark"]
    #[test]
    fn timing_report_tap_cost() {
        let tap = Tap::default();
        let sample = Sample::test(Instant::now());
        for active in [false, true] {
            if active {
                tap.begin(1);
            }
            let mut timings = vec![];
            for _ in 0..2000 {
                let start = Instant::now();
                for _ in 0..512 {
                    black_box(&tap).record(|| black_box(sample));
                }
                timings.push(start.elapsed().as_nanos());
                if active {
                    assert_eq!(tap.drain(1).count(), 512);
                }
            }
            timings.sort_unstable();
            println!(
                "active={active} median ns/picture {}",
                timings[1000] as f64 / 512.
            );
        }
    }
}

use butterpollo_media_policy::performance::Stamps;
use concurrent_queue::ConcurrentQueue;
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};

const CAPACITY: usize = 1024;
#[derive(Clone, Copy)]
pub struct Sample {
    pub wire: u32,
    pub epoch: u16,
    pub path: u32,
    pub clock: Instant,
    pub at: Instant,
    pub stamps: Option<Stamps>,
    pub first: Option<Instant>,
    pub rtp: Option<u32>,
    pub bytes: usize,
    pub kind: u8,
    pub abandoned: bool,
    pub shards: Option<(usize, usize)>,
}

#[cfg(test)]
impl Sample {
    fn test(at: Instant) -> Self {
        Self {
            wire: 1,
            epoch: 0,
            path: 0,
            clock: at,
            at,
            stamps: None,
            first: None,
            rtp: None,
            bytes: 1,
            kind: 1,
            abandoned: false,
            shards: None,
        }
    }
}

#[derive(Default)]
pub struct Tap {
    queue: OnceLock<ConcurrentQueue<(u64, Sample)>>,
    generation: AtomicU64,
    lost: AtomicU64,
    pub attachment: AtomicU64,

    pub game_present: AtomicBool,
    pub capture: AtomicU32,
    pub disconnected: AtomicBool,
}

impl Tap {
    /// Called only on the control side, once the previous worker has drained.
    pub fn begin(&self, id: u64) {
        let q = self
            .queue
            .get_or_init(|| ConcurrentQueue::bounded(CAPACITY));
        while q.pop().is_ok() {}
        self.lost.store(0, Ordering::Relaxed);
        self.generation.store(id, Ordering::Release);
    }
    pub fn end(&self, id: u64) {
        let _ = self
            .generation
            .compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed);
    }
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
    #[inline]
    pub fn enabled(&self) -> bool {
        self.generation.load(Ordering::Relaxed) != 0
    }
    #[inline]
    pub fn record(&self, build: impl FnOnce() -> Sample) {
        let id = self.generation.load(Ordering::Acquire);
        if id != 0 {
            let item = build();
            if self.generation.load(Ordering::Acquire) == id
                && self.queue.get().unwrap().push((id, item)).is_err()
            {
                self.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    pub fn drain(&self, id: u64) -> impl Iterator<Item = Sample> + '_ {
        let q = self.queue.get().unwrap();
        std::iter::from_fn(|| q.pop().ok())
            .take(CAPACITY)
            .filter_map(move |(g, row)| (g == id).then_some(row))
    }
}
