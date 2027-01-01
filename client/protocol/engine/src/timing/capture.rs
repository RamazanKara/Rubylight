//! Numeric samples only. Producers do a single atomic load while idle. The
//! worker rotates completed samples independently of long control waits.
use concurrent_queue::ConcurrentQueue;
use rubylight_native_api::timing_report::*;
use std::collections::VecDeque;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU32, AtomicU64, Ordering::*},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy)]
pub struct Sample {
    pub wire: u32,
    pub first_packet: u64,
    pub assembled: u64,
    pub input: u64,
    pub output: u64,
    pub target: u64,
    pub release: u64,
    pub handoff: u64,
    pub render: u64,
    pub queue: Option<u16>,
    pub repaired: Option<u16>,
    pub missing: Option<u16>,
    pub drop_reason: u8,
    pub repeated: bool,
    pub clock: Option<(i64, i64)>,
}

#[derive(Default)]
pub struct Tap {
    active: AtomicU64,
    lost: AtomicU32,
    pictures: OnceLock<ConcurrentQueue<(u64, Sample)>>,
    seconds: OnceLock<ConcurrentQueue<(u64, Second)>>,
}
impl Tap {
    pub(super) fn arm(&self, id: u64) {
        let q = self.pictures.get_or_init(|| ConcurrentQueue::bounded(2048));
        let s = self.seconds.get_or_init(|| ConcurrentQueue::bounded(8));
        while q.pop().is_ok() {}
        while s.pop().is_ok() {}
        self.lost.store(0, Relaxed);
        self.active.store(id, Release);
    }
    pub(super) fn disarm(&self, id: u64) {
        let _ = self.active.compare_exchange(id, 0, AcqRel, Acquire);
    }
    #[cfg(test)]
    pub(super) fn allocated(&self) -> bool {
        self.pictures.get().is_some()
    }
    pub(super) fn lost(&self) -> u32 {
        self.lost.load(Relaxed)
    }
    #[inline]
    pub fn enabled(&self) -> bool {
        self.active.load(Acquire) != 0
    }
    #[inline]
    pub fn picture(&self, build: impl FnOnce() -> Sample) {
        let id = self.active.load(Acquire);
        if id != 0 && self.pictures.get().unwrap().push((id, build())).is_err() {
            self.lost.fetch_add(1, Relaxed);
        }
    }
    /// Invoked by an existing statistics sample, never by a new hardware poll.
    pub fn second(&self, build: impl FnOnce() -> Second) {
        let id = self.active.load(Acquire);
        if id != 0 && self.seconds.get().unwrap().push((id, build())).is_err() {
            self.lost.fetch_add(1, Relaxed);
        }
    }
}

pub(super) struct Collector {
    pub id: u64,
    tap: Arc<Tap>,
    worker: Option<JoinHandle<Window>>,
}
impl Collector {
    pub fn start(tap: Arc<Tap>, elapsed: u32) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Relaxed);
        let base = crate::session::now_us() as i64 - i64::from(elapsed) * 1000;
        let end =
            Instant::now() + Duration::from_millis(u64::from(1_800_000u32.saturating_sub(elapsed)));
        let copy = tap.clone();
        tap.arm(id);
        let worker = thread::Builder::new()
            .name("timing-samples".into())
            .spawn(move || {
                crate::priority::background();
                let mut rows = Window::new(base);
                loop {
                    let active = copy.active.load(Acquire) == id && Instant::now() < end;
                    if !active {
                        copy.disarm(id);
                    }
                    let now = crate::session::now_us() as i64;
                    for _ in 0..2048 {
                        let Ok((token, r)) = copy.pictures.get().unwrap().pop() else {
                            break;
                        };
                        if token == id {
                            rows.add(r, now);
                        }
                    }
                    while let Ok((token, r)) = copy.seconds.get().unwrap().pop() {
                        if token == id {
                            rows.summary(r, now);
                        }
                    }
                    rows.expire(now);
                    if !active {
                        rows.lost = rows.lost.saturating_add(copy.lost());
                        return rows;
                    }
                    thread::park_timeout(Duration::from_millis(100));
                }
            })
            .ok();
        if worker.is_none() {
            tap.disarm(id);
            return None;
        }
        Some(Self { id, tap, worker })
    }
    pub fn stop(mut self) -> Option<Window> {
        self.tap.disarm(self.id);
        let worker = self.worker.take()?;
        worker.thread().unpark();
        worker.join().ok()
    }
}
impl Drop for Collector {
    fn drop(&mut self) {
        self.tap.disarm(self.id);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

type Key = (i64, i64);
pub(super) struct Window {
    base: i64,
    rows: VecDeque<(i64, Sample)>,
    seconds: VecDeque<Second>,
    lost: u32,
}
impl Window {
    pub fn new(base: i64) -> Self {
        Self {
            base,
            rows: VecDeque::new(),
            seconds: VecDeque::new(),
            lost: 0,
        }
    }
    fn expire(&mut self, now: i64) {
        let first = now - WINDOW_US;
        while self.rows.front().is_some_and(|(t, _)| *t < first) {
            self.rows.pop_front();
        }
        while self
            .seconds
            .front()
            .is_some_and(|r| r.at_us + self.base < first)
        {
            self.seconds.pop_front();
        }
    }
    pub fn add(&mut self, r: Sample, now: i64) {
        self.expire(now);
        if self.rows.len() >= MAX_PICTURES {
            self.rows.pop_front();
            self.lost += 1;
        }
        if self.rows.try_reserve(1).is_err() {
            self.lost += 1;
            return;
        }
        self.rows.push_back((now, r));
    }
    fn summary(&mut self, mut row: Second, now: i64) {
        self.expire(now);
        row.at_us = now - self.base;
        row.side = 1;
        if !row.valid() || self.seconds.back().is_some_and(|r| r.at_us >= row.at_us) {
            return;
        }
        if self.seconds.len() == MAX_SECONDS {
            self.seconds.pop_front();
        }
        self.seconds.push_back(row);
    }
    pub fn finish(mut self, origins: &[Origin], bounds: Option<(Key, Key)>, now: i64) -> Data {
        self.expire(now);
        let mut data = Data {
            lost: self.lost,
            ..Default::default()
        };
        let Some((_, first)) = self.rows.front() else {
            data.seconds.extend(self.seconds);
            return data;
        };
        let local = Origin {
            segment: 0,
            wire: first.wire,
            epoch: 0,
            path: 0,
            base_us: 0,
            at_us: 0,
        };
        let standalone = origins.is_empty();
        let origins = if standalone {
            std::slice::from_ref(&local)
        } else {
            origins
        };
        let segment = |t: i64| origins.iter().rev().find(|o| o.at_us <= t);
        for mut summary in self.seconds {
            if let Some(o) = segment(summary.at_us) {
                summary.segment = o.segment;
                data.seconds.push(summary);
            }
        }
        let stamp = |t: u64| (t != 0).then(|| (t as i64).saturating_sub(self.base));
        if data.pictures.try_reserve_exact(self.rows.len()).is_err() {
            data.lost += self.rows.len() as u32;
            return data;
        }
        let mut next_clock = 0;
        for (now, s) in self.rows {
            let at = stamp(s.first_packet).unwrap_or(now - self.base);
            let Some(o) = segment(at) else { continue };
            let picture = i64::from(s.wire.wrapping_sub(o.wire));
            let key = (o.segment, picture);
            if picture > i64::from(i32::MAX) || bounds.is_some_and(|(a, b)| key < a || key > b) {
                continue;
            }
            let shown = s.render != 0 && s.drop_reason == 0 && !s.repeated;
            let r = Device {
                segment: o.segment,
                picture,
                outcome: if s.drop_reason != 0 {
                    2
                } else if s.repeated {
                    3
                } else if shown {
                    1
                } else {
                    4
                },
                first_packet_us: stamp(s.first_packet),
                assembled_us: stamp(s.assembled),
                decoder_in_us: stamp(s.input),
                decoder_out_us: stamp(s.output),
                target_us: stamp(s.target),
                release_us: stamp(s.release),
                handoff_us: stamp(s.handoff),
                render_us: if shown { stamp(s.render) } else { None },
                queue: s.queue.map(Into::into),
                repaired: s.repaired.map(Into::into),
                missing: s.missing.map(Into::into),
                evidence: if shown {
                    Some(2)
                } else if s.handoff != 0 {
                    Some(1)
                } else {
                    None
                },
                reason: (s.drop_reason != 0).then_some(i64::from(s.drop_reason)),
            };
            if !r.valid() {
                data.lost += 1;
                continue;
            }
            data.pictures.push(r);
            if !standalone
                && at >= next_clock
                && data.clocks.len() < MAX_CLOCKS
                && let Some((offset_us, rtt_us)) = s.clock
            {
                let mut clock = Clock {
                    segment: o.segment,
                    at_us: at + self.base,
                    offset_us,
                    rtt_us,
                    ..Default::default()
                };
                if clock.rebase(o.base_us, self.base).is_some() {
                    data.clocks.push(clock);
                    next_clock = at + 250_000;
                }
            }
        }
        data.pictures
            .sort_unstable_by_key(|r| (r.segment, r.picture, r.outcome));
        data.pictures.dedup_by_key(|r| (r.segment, r.picture));
        data
    }
}
#[derive(Default)]
pub(super) struct Data {
    pub pictures: Vec<Device>,
    pub seconds: Vec<Second>,
    pub clocks: Vec<Clock>,
    pub lost: u32,
}
