//! One delay controller per file sender, shared across its streams. Before
//! Play or a path sample, retain Cubic. ACK callbacks only publish counters.
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const FIRST: u64 = 5_000_000;
const TOP: u64 = 1_000_000_000;
const MTU: u64 = 1200;
const TARGET_US: u64 = 1_500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    #[default]
    Idle,
    Playing,
    Busy,
    Hold,
}

#[derive(Default)]
pub struct Delivery {
    bytes: AtomicU64,
    rtt: AtomicU64,
    smoothed: AtomicU64,
    cap: AtomicU64,
    generation: AtomicU64,
    rate: Mutex<Option<Rate>>,
}
impl Delivery {
    pub fn ack(&self, bytes: u64, rtt: Duration, smoothed: Duration) {
        self.smoothed
            .store((smoothed.as_micros() as u64).clamp(1, 2_000_000), Relaxed);
        self.bytes.fetch_add(bytes, Relaxed);
        // The smoothed RTT in QUIC can still describe the previous
        // network. Keep the quickest new delivery in this sample.
        let us = (rtt.as_micros() as u64).clamp(1, 2_000_000);
        self.rtt.fetch_max(2_000_001 - us, Relaxed);
    }
    pub fn window(&self, cubic: u64) -> u64 {
        match self.cap.load(Relaxed) {
            0 => cubic,
            n => n,
        }
    }
    pub fn reset(&self) {
        self.generation.fetch_add(1, Relaxed);
        self.bytes.store(0, Relaxed);
        self.rtt.store(0, Relaxed);
        self.smoothed.store(0, Relaxed);
        self.cap.store(0, Relaxed);
    }
    fn take(&self, limit: usize, pressure: Pressure, kib: u32) -> Result<usize, Duration> {
        let mut state = self.rate.lock().unwrap();
        if pressure == Pressure::Idle {
            *state = None;
            self.cap.store(0, Relaxed);
            return Ok(limit);
        }
        if pressure == Pressure::Hold {
            *state = None;
            self.cap.store(MTU * 2, Relaxed);
            return Err(Duration::from_millis(2));
        }
        let now = Instant::now();
        let all = self.bytes.load(Relaxed);
        let generation = self.generation.load(Relaxed);
        let rate = state.get_or_insert_with(|| Rate::start(now, all));
        if generation != rate.generation
            || all < rate.last
            || now.saturating_duration_since(rate.active) > Duration::from_secs(1)
        {
            *rate = Rate::start(now, all);
            rate.generation = generation;
        }
        rate.active = now;
        if rate.due > now {
            return Err(rate.due - now);
        }
        let rtt = match self.rtt.swap(0, Relaxed) {
            0 => 0,
            encoded => 2_000_001 - encoded,
        };
        let smoothed = self.smoothed.load(Relaxed);
        let base = rate.update(now, all, rtt, smoothed, pressure);
        // Keep at most 16 ms of the admitted rate in the actual receive
        // buffer. Unknown buffer sizes use the conservative 256 KiB value.
        let buffer = u64::from(if kib == 0 { 256 } else { kib }) * 1024;
        let bps = rate.bps.min(buffer * 500);
        // Quinn also paces at window / smoothed RTT. Use the same
        // clock here so a delayed ACK cannot compound two rate cuts.
        let window = bps * (base.max(smoothed) + 2 * TARGET_US) / 8_000_000;
        // Until an ACK has crossed this path, use Cubic's starting
        // window. A guessed LAN window could throttle a long path for
        // a whole credit when all of the bytes are already in flight.
        self.cap.store(
            if base == 0 {
                0
            } else {
                window.clamp(3 * MTU, buffer.max(3 * MTU))
            },
            Relaxed,
        );
        // Limit a turn to about half a millisecond. Carry a small amount
        // of late wake-up time forward without building a catch-up burst.
        let bytes = (limit as u64).min((bps / 16_000).max(MTU));
        let elapsed = Duration::from_nanos(bytes * 8_000_000_000 / bps.max(1));
        rate.due = rate.due.max(now - elapsed / 3) + elapsed;
        Ok(bytes as usize)
    }
}

struct Rate {
    bps: u64,
    start: Instant,
    last: u64,
    sampled: Instant,
    due: Instant,
    active: Instant,
    bins: [(u64, u64); 10],
    busy: bool,
    generation: u64,
    fastest: u64,
}
impl Rate {
    fn start(now: Instant, all: u64) -> Self {
        Self {
            bps: FIRST,
            start: now,
            last: all,
            sampled: now,
            due: now,
            active: now,
            bins: [(0, 0); 10],
            busy: false,
            generation: 0,
            fastest: u64::MAX,
        }
    }
    fn update(
        &mut self,
        now: Instant,
        all: u64,
        rtt: u64,
        smoothed: u64,
        pressure: Pressure,
    ) -> u64 {
        let second = now.duration_since(self.start).as_secs();
        if rtt != 0 {
            self.fastest = self.fastest.min(rtt);
            let bin = &mut self.bins[(second % 10) as usize];
            if bin.0 != second || bin.1 == 0 || bin.1 > rtt {
                *bin = (second, rtt);
            }
        }
        let base = self
            .bins
            .iter()
            .filter(|&&(t, d)| d != 0 && second - t < 10)
            .map(|p| p.1)
            .min()
            .unwrap_or(0);
        // A single packet can wait for the peer's ACK timer. Quinn
        // subtracts that delay from its smoothed estimate.
        let delay = self.fastest.min(smoothed).saturating_sub(base);
        let elapsed = (now - self.sampled).as_micros() as u64;
        // A report of trouble cuts the rate on the next turn. No report
        // is required to send, including on paused and microphone streams.
        let busy = pressure == Pressure::Busy;
        if busy && !self.busy {
            self.bps = (self.bps / 2).min(FIRST).max(64_000);
        }
        self.busy = busy;
        if elapsed >= 40_000.max(base + base / 2) && self.fastest != u64::MAX {
            self.fastest = u64::MAX;
            let delivered = all.saturating_sub(self.last).saturating_mul(8_000_000) / elapsed;
            self.last = all;
            self.sampled = now;
            let next = if busy {
                self.bps.min(FIRST)
            } else if delay > 2 * TARGET_US {
                self.bps / 2
            } else if delay > TARGET_US {
                self.bps * 7 / 8
            } else if delay > TARGET_US / 2 {
                self.bps * 17 / 16
            } else {
                self.bps * 11 / 8
            };
            // Missing ACKs cannot grow the rate. Keep a packet trickle
            // so that a new baseline can be learned after a route change.
            self.bps = next.min(delivered.saturating_mul(2)).clamp(128_000, TOP);
        }
        base
    }
}

struct Pull {
    limit: usize,
    ready: oneshot::Sender<usize>,
}
/// One outstanding turn per stream. Wait off both the media and QUIC
/// threads, including platforms whose async timer wakes only every 15 ms.
pub struct Turns(mpsc::Sender<Pull>);
impl Turns {
    pub fn new(
        delivery: Arc<Delivery>,
        kib: u32,
        pressure: impl Fn() -> Pressure + Send + 'static,
        wait: impl Fn(Duration) + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, rx) = mpsc::channel::<Pull>();
        std::thread::Builder::new()
            .name("file pace".into())
            .spawn(move || {
                while let Ok(pull) = rx.recv() {
                    while !pull.ready.is_closed() {
                        match delivery.take(pull.limit, pressure(), kib) {
                            Ok(n) => {
                                let _ = pull.ready.send(n);
                                break;
                            }
                            Err(time) => wait(time),
                        }
                    }
                }
            })?;
        Ok(Self(sender))
    }
    pub async fn take(&self, limit: usize) -> io::Result<usize> {
        let (ready, rx) = oneshot::channel();
        self.0
            .send(Pull { limit, ready })
            .map_err(|_| io::ErrorKind::Interrupted)?;
        rx.await.map_err(|_| io::ErrorKind::Interrupted.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_by_delivery_and_forgets_baseline_shifts() {
        for shift in [3000, 8000] {
            let start = Instant::now();
            let mut r = Rate::start(start, 0);
            let mut all = 0;
            for step in 0..=300 {
                let delivered = if step <= 30 {
                    10_000_000
                } else {
                    r.bps.min(10_000_000)
                };
                all += delivered / 200;
                let rtt = 1000 + if step <= 30 { 0 } else { shift };
                r.update(
                    start + Duration::from_millis(step * 40),
                    all,
                    rtt,
                    rtt,
                    Pressure::Playing,
                );
                assert!(r.bps <= 20_000_000);
                if step == 100 {
                    assert!(r.bps < 1_000_000);
                }
            }
            assert!(r.bps >= 10_000_000);
        }
    }

    #[test]
    fn separate_directions_and_foreground_pressure() {
        let up = Delivery::default();
        let down = Delivery::default();
        assert!(up.take(65536, Pressure::Hold, 1024).is_err());
        assert_eq!(down.take(65536, Pressure::Idle, 1024), Ok(65536));
        assert!(down.take(65536, Pressure::Playing, 1024).unwrap() > 0);
        assert!(up.window(1 << 20) < down.window(1 << 20));
        let t = Instant::now();
        let mut r = Rate::start(t, 0);
        r.bps = 500_000_000;
        r.update(t, 0, 500, 500, Pressure::Busy);
        assert_eq!(r.bps, FIRST);
    }
}
