//! Numeric samples only. Producers do a single atomic load while idle. The
//! worker rotates completed samples independently of long control waits.
use concurrent_queue::ConcurrentQueue;
use rubylight_native_api::timing_report::*;
use rubylight_protocol::{control::ClockSyncReply, present_clock::ClockOffset};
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
}

#[derive(Default)]
pub struct Tap {
    active: AtomicU64,
    reset: AtomicU64,
    on_change: OnceLock<Arc<dyn Fn(u64) + Send + Sync>>,
    exchanges: OnceLock<ConcurrentQueue<(u64, ClockSyncReply, u64)>>,
    lost: AtomicU32,
    pictures: OnceLock<ConcurrentQueue<(u64, Sample)>>,
    seconds: OnceLock<ConcurrentQueue<(u64, Second)>>,
}
impl Tap {
    /// Registers a callback fired off media threads whenever the armed generation changes.
    pub fn set_on_change(&self, cb: Arc<dyn Fn(u64) + Send + Sync>) {
        let _ = self.on_change.set(cb);
    }
    pub(super) fn arm(&self, id: u64) {
        let q = self.pictures.get_or_init(|| ConcurrentQueue::bounded(2048));
        let s = self.seconds.get_or_init(|| ConcurrentQueue::bounded(8));
        let c = self.exchanges.get_or_init(|| ConcurrentQueue::bounded(32));
        while c.pop().is_ok() {}
        while q.pop().is_ok() {}
        while s.pop().is_ok() {}
        self.lost.store(0, Relaxed);
        self.active.store(id, Release);
        if let Some(cb) = self.on_change.get() {
            cb(id);
        }
    }
    pub(super) fn disarm(&self, id: u64) {
        if self.active.compare_exchange(id, 0, AcqRel, Acquire).is_ok()
            && let Some(cb) = self.on_change.get()
        {
            cb(0);
        }
    }
    #[cfg(test)]
    pub(super) fn allocated(&self) -> bool {
        self.pictures.get().is_some()
    }
    pub(super) fn lost(&self) -> u32 {
        self.lost.load(Relaxed)
    }
    /// Android guards the JNI call with the generation sampled by its UI.
    /// Ignore an old decoder completing frames after a stream switch.
    pub fn generation(&self) -> u64 {
        self.active.load(Acquire)
    }
    pub fn picture_for(&self, token: u64, build: impl FnOnce() -> Sample) {
        if token != 0
            && self.generation() == token
            && self.pictures.get().unwrap().push((token, build())).is_err()
        {
            self.lost.fetch_add(1, Relaxed);
        }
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
    /// Record the existing four timestamps. Never schedule a probe here.
    pub fn exchange(
        &self,
        client: u64,
        host_in: u64,
        host_out: u64,
        received: u64,
        client_origin: u64,
    ) {
        let id = self.generation();
        if id == 0 {
            return;
        }
        let (Some(client_us), Some(at)) = (
            client.checked_sub(client_origin),
            received.checked_sub(client_origin),
        ) else {
            return;
        };
        let reply = ClockSyncReply {
            sequence: 0,
            client_us,
            host_receive_us: host_in,
            host_send_us: host_out,
        };
        if self.exchanges.get().unwrap().push((id, reply, at)).is_err() {
            self.lost.fetch_add(1, Relaxed);
        }
    }
    pub(super) fn take_reset(&self) -> bool {
        let id = self.reset.swap(0, Relaxed);
        id != 0 && id == self.generation()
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
    pub fn start(
        tap: Arc<Tap>,
        elapsed: u32,
        on_reset: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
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
                    while let Ok((token, reply, at)) = copy.exchanges.get().unwrap().pop() {
                        if token == id && rows.exchange(reply, at) {
                            copy.reset.store(id, Relaxed);
                            if let Some(wake) = &on_reset {
                                wake();
                            }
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
    pub(super) rows: VecDeque<(i64, Sample)>,
    pub(super) seconds: VecDeque<Second>,
    pub(super) clocks: VecDeque<(i64, ClockSyncReply)>,
    last_offset: Option<i64>,
    pub(super) lost: u32,
}
impl Window {
    pub fn new(base: i64) -> Self {
        Self {
            base,
            rows: VecDeque::new(),
            seconds: VecDeque::new(),
            clocks: VecDeque::new(),
            last_offset: None,
            lost: 0,
        }
    }
    fn expire(&mut self, now: i64) {
        let first = now - WINDOW_US;
        while self.clocks.front().is_some_and(|r| r.0 < first) {
            self.clocks.pop_front();
        }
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
    /// Keep raw exchanges private. The final host segment list determines
    /// where the shortest-RTT estimator must restart, including route changes.
    pub(super) fn exchange(&mut self, reply: ClockSyncReply, at: u64) -> bool {
        let mut sample = ClockOffset::default();
        if sample.add(&reply, at).is_none() {
            return false;
        }
        let at = at as i64;
        let Some(offset) = sample.offset_at(at) else {
            return false;
        };
        let reset = self
            .last_offset
            .replace(offset)
            .is_some_and(|old| old.abs_diff(offset) > 1_000_000);
        if self
            .clocks
            .back()
            .is_none_or(|(t, _)| at > *t && (at / 250_000 > *t / 250_000 || reset))
        {
            if self.clocks.len() == MAX_CLOCKS {
                self.clocks.pop_front();
            }
            self.clocks.push_back((at, reply));
        }
        reset
    }
    pub fn add(&mut self, r: Sample, now: i64) {
        self.expire(now);
        // A later compositor callback upgrades the already recorded handoff.
        // Match only the recent presentation queue, never a new track.
        if r.render != 0 && r.first_packet == 0 {
            if let Some((_, row)) = self
                .rows
                .iter_mut()
                .rev()
                .take(512)
                .find(|(_, s)| s.wire == r.wire && s.handoff != 0 && s.drop_reason == 0)
            {
                row.render = r.render;
            }
            return;
        }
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
    pub(super) fn summary(&mut self, mut row: Second, now: i64) {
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
    // Rule: each picture belongs to the latest origin in its epoch whose wire number is
    // wrap-safely at or before it (pre-start allowed only when origins[0].at_us == 0), and each
    // segment emits clocks only at or after its origin, stopping after an in-segment >1 s jump.
    pub fn finish(mut self, origins: &[Origin], bounds: Option<(Key, Key)>, now: i64) -> Data {
        self.expire(now);
        let mut data = Data {
            lost: self.lost,
            ..Default::default()
        };
        let min_wire = self.rows.front().map_or(0, |(_, first)| {
            self.rows.iter().fold(first.wire, |min, (_, r)| {
                if min.wrapping_sub(r.wire) <= i32::MAX as u32 {
                    r.wire
                } else {
                    min
                }
            })
        });
        let local = Origin {
            segment: 0,
            wire: min_wire,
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
        let origin_idx_at = |t: i64| {
            origins
                .iter()
                .rposition(|o| o.at_us <= t)
                .or_else(|| (origins[0].at_us == 0 && t >= -2_000_000).then_some(0))
        };
        let picture_origin = |t: i64, wire: u32| -> Option<&Origin> {
            let anchor =
                origin_idx_at(t).or_else(|| (t >= origins[0].at_us - 2_000_000).then_some(0))?;
            let epoch = origins[anchor].epoch;
            let mut lo = anchor;
            while lo > 0 && origins[lo - 1].epoch == epoch {
                lo -= 1;
            }
            let mut hi = anchor;
            while hi + 1 < origins.len() && origins[hi + 1].epoch == epoch {
                hi += 1;
            }
            origins[lo..=hi]
                .iter()
                .rev()
                .find(|o| wire.wrapping_sub(o.wire) <= i32::MAX as u32)
        };
        for mut summary in self.seconds {
            if let Some(i) = origin_idx_at(summary.at_us) {
                summary.segment = origins[i].segment;
                data.seconds.push(summary);
            }
        }
        let stamp = |t: u64| (t != 0).then(|| (t as i64).saturating_sub(self.base));
        if data.pictures.try_reserve_exact(self.rows.len()).is_err() {
            data.lost += self.rows.len() as u32;
            return data;
        }
        for (now, s) in self.rows {
            let at = stamp(s.first_packet).unwrap_or(now - self.base);
            let Some(o) = picture_origin(at, s.wire) else {
                continue;
            };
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
        }
        if !standalone {
            let mut estimate = ClockOffset::default();
            let mut previous = None;
            let mut seg_offset: Option<i64> = None;
            let mut jumped = false;
            for (at_us, reply) in self.clocks {
                let Some(i) = origin_idx_at(at_us - self.base) else {
                    continue;
                };
                let o = &origins[i];
                if previous.replace(o.segment) != Some(o.segment) {
                    estimate.clear();
                    seg_offset = None;
                    jumped = false;
                }
                if jumped {
                    continue;
                }
                let mut probe = ClockOffset::default();
                if probe.add(&reply, at_us as u64).is_none() {
                    continue;
                }
                if let Some(raw_off) = probe.offset_at(at_us) {
                    if seg_offset.is_some_and(|prev| prev.abs_diff(raw_off) > 1_000_000) {
                        jumped = true;
                        continue;
                    }
                    seg_offset = Some(raw_off);
                }
                if estimate.add(&reply, at_us as u64).is_none() {
                    continue;
                }
                let (Some(offset_us), Some(rtt_us), Some(age_us)) = (
                    estimate.offset_at(at_us),
                    estimate.rtt_us(),
                    estimate.sample_age_us(at_us),
                ) else {
                    continue;
                };
                let mut clock = Clock {
                    segment: o.segment,
                    at_us,
                    offset_us,
                    rtt_us,
                    age_us,
                    uncertainty_us: 0,
                };
                if clock.rebase(o.base_us, self.base).is_some() {
                    data.clocks.push(clock);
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
