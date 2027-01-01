//! Numeric, nonblocking picture tap shared by GameStream and native.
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

/// Control-side snapshot of the native sender. If a batch is in progress,
/// the worker takes its first completed sample as the origin instead.
pub trait NativeOrigin: Send + Sync {
    fn next_picture(&self) -> Option<(u32, u16, u32, Instant)>;
}

#[derive(Default)]
pub struct Tap {
    pub native: OnceLock<std::sync::Weak<dyn NativeOrigin>>,
    queue: OnceLock<ConcurrentQueue<(u64, Sample)>>,
    generation: AtomicU64,
    lost: AtomicU64,
    pub attachment: AtomicU64,
    /// Numeric five-second aggregates copied by the existing statistics worker.
    pub recent: OnceLock<ConcurrentQueue<(Instant, Second)>>,
    pub consent: AtomicU32,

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
        let recent = self.recent.get_or_init(|| ConcurrentQueue::bounded(2));
        while recent.pop().is_ok() {}
        self.lost.store(0, Ordering::Relaxed);
        self.generation.store(id, Ordering::Release);
    }
    pub fn disconnect(&self) {
        self.disconnected.store(true, Ordering::Release);
        self.generation.store(0, Ordering::Release);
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

use rubylight_native_api::timing_report::*;

/// The transport cannot submit CSV bytes or an arbitrary file. Validate the
/// whole chunk before advancing any cursor, including across a reconnect.
#[derive(Default)]
pub struct Upload {
    pub pictures: Vec<Device>,
    pub clocks: Vec<Clock>,
    pub seconds: Vec<Second>,
    pub lost: u32,
}
impl Upload {
    pub fn append(&mut self, chunk: Chunk, status: &mut Status) -> bool {
        if chunk.index < status.next {
            return true;
        }
        let size = chunk.pictures.len() + chunk.clocks.len() + chunk.seconds.len();
        if chunk.index != status.next
            || size > CHUNK_ROWS
            || (size == 0 && chunk.finished.is_none())
            || self.pictures.len() + chunk.pictures.len() > MAX_PICTURES
            || self.clocks.len() + chunk.clocks.len() > MAX_CLOCKS
            || self.seconds.len() + chunk.seconds.len() > MAX_SECONDS
        {
            return false;
        }
        let known = |n| status.origins.iter().any(|o| o.segment == n);
        let mut last = self.pictures.last().map(|r| (r.segment, r.picture));
        for r in &chunk.pictures {
            let k = (r.segment, r.picture);
            if !r.valid()
                || !known(r.segment)
                || last.is_some_and(|p| p >= k)
                || status.first.is_none_or(|first| k < first)
                || status.last.is_none_or(|end| k > end)
                || (r.render_us.is_some() && r.outcome != 1)
            {
                return false;
            }
            last = Some(k);
        }
        let mut last = self.clocks.last().map(|r| (r.segment, r.at_us));
        for r in &chunk.clocks {
            let k = (r.segment, r.at_us);
            if !r.valid()
                || !known(r.segment)
                || last.is_some_and(|p| p >= k)
                || r.uncertainty_us * 2 < r.rtt_us
            {
                return false;
            }
            last = Some(k);
        }
        let mut last = self.seconds.last().map(|r| (r.segment, r.at_us));
        for r in &chunk.seconds {
            let k = (r.segment, r.at_us);
            if !r.valid() || r.side != 1 || !known(r.segment) || last.is_some_and(|p| p >= k) {
                return false;
            }
            last = Some(k);
        }
        // Preserve the acknowledgement cursor and every table if storage is
        // exhausted. The sender can retry the identical chunk later.
        if self.pictures.try_reserve(chunk.pictures.len()).is_err()
            || self.clocks.try_reserve(chunk.clocks.len()).is_err()
            || self.seconds.try_reserve(chunk.seconds.len()).is_err()
        {
            return false;
        }
        self.pictures.extend(chunk.pictures);
        self.clocks.extend(chunk.clocks);
        self.seconds.extend(chunk.seconds);
        status.next += 1;
        if let Some(lost) = chunk.finished {
            self.lost = lost;
            status.phase = Phase::Preparing;
        }
        true
    }
}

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
