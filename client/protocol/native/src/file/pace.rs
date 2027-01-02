//! One delay controller per file sender, shared across its streams. Before
//! Play or a path sample, retain Cubic. ACK callbacks only publish counters.
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicU8, AtomicU64,
            Ordering::{AcqRel, Acquire, Relaxed},
        },
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const FIRST: u64 = 5_000_000;
const TOP: u64 = 1_000_000_000;
const MTU: u64 = 1200;
// Leave space for QUIC headers, authentication and control frames. A
// 1200-byte write can cost two queue slots on a path with a 1200-byte MTU.
const PAYLOAD: u64 = MTU - 80;
const FLIGHT_US: u64 = 1_500;

// Input travels with uploads. A download competes with picture batches
// lasting up to a millisecond and sees their serialization delay too.
// Use the same control law, with tighter delay tolerance for input.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Direction {
    #[default]
    Upload,
    Download,
}
impl Direction {
    fn target_us(self) -> u64 {
        match self {
            // Single-packet wire serialization is subtracted separately, so
            // 1.35 ms of pure upload queueing keeps 20 Mbit/s input <= 35 ms
            // while keeping 5 Mbit/s uplinks well above 3 Mbit/s.
            Self::Upload => 1_350,
            Self::Download => 2_000,
        }
    }
    fn flight_us(self) -> u64 {
        match self {
            Self::Upload => 750,
            Self::Download => FLIGHT_US,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    #[default]
    Idle = 0,
    Playing = 1,
    Busy = 2,
    Hold = 3,
}

#[derive(Default)]
pub struct Delivery {
    direction: Direction,
    bytes: AtomicU64,
    rtt: AtomicU64,
    smoothed: AtomicU64,
    cap: AtomicU64,
    cwnd: AtomicU64,
    lost: AtomicU64,
    pressure: AtomicU8,
    generation: AtomicU64,
    rate: Mutex<Option<Rate>>,
}
impl Delivery {
    pub fn download() -> Self {
        Self {
            direction: Direction::Download,
            ..Self::default()
        }
    }
    pub fn set_pressure(&self, pressure: Pressure) {
        self.pressure.store(pressure as u8, Relaxed);
    }
    pub fn pressure(&self) -> Pressure {
        match self.pressure.load(Relaxed) {
            1 => Pressure::Playing,
            2 => Pressure::Busy,
            3 => Pressure::Hold,
            _ => Pressure::Idle,
        }
    }
    pub fn ack(&self, bytes: u64, rtt: Duration, smoothed: Duration) {
        self.bytes.fetch_add(bytes, Relaxed);
        if let Ok(us) = u64::try_from(smoothed.as_micros())
            && us > 0
        {
            self.smoothed.store(us.min(2_000_000), Relaxed);
        }
        // The smoothed RTT in QUIC can still describe the previous
        // network. Keep the quickest new delivery in this sample, ignoring
        // zero-microsecond samples so they never poison the 10 s base.
        if let Ok(us) = u64::try_from(rtt.as_micros())
            && us > 0
        {
            self.rtt.fetch_max(2_000_001 - us.min(2_000_000), Relaxed);
        }
    }
    pub fn window(&self, cubic: u64) -> u64 {
        self.cwnd.store(cubic, Relaxed);
        match self.cap.load(Relaxed) {
            0 => cubic,
            n => cubic.min(n),
        }
    }
    /// A blocked writer cannot take a new turn until QUIC delivers
    /// something. Retire lost capacity immediately, even in that gap.
    pub fn lost(&self, bytes: u64) {
        self.lost.fetch_add(bytes, Relaxed);
        let _ = self.cap.fetch_update(Relaxed, Relaxed, |window| {
            (window > 3 * MTU).then(|| window.saturating_sub(bytes).max(3 * MTU))
        });
    }
    fn clear(&self) {
        self.bytes.store(0, Relaxed);
        self.rtt.store(0, Relaxed);
        self.smoothed.store(0, Relaxed);
        self.cap.store(0, Relaxed);
        self.cwnd.store(0, Relaxed);
        self.lost.store(0, Relaxed);
    }
    pub fn reset(&self) {
        self.generation.fetch_add(1, AcqRel);
        self.clear();
    }
    /// Reset pacing counters at most once for a route generation so a deferred
    /// controller callback cannot wipe post-move ACKs or first-flight caps.
    pub fn reset_to(&self, generation: u64) {
        if self
            .generation
            .fetch_update(AcqRel, Acquire, |current| {
                (generation > current).then_some(generation)
            })
            .is_ok()
        {
            self.clear();
        }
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
        let generation = self.generation.load(Acquire);
        let rate = state.get_or_insert_with(|| Rate::start(now, all, self.direction));
        if generation != rate.generation
            || all < rate.last
            || now.saturating_duration_since(rate.active) > Duration::from_secs(1)
        {
            *rate = Rate::start(now, all, self.direction);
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
        let (base, sampled) = rate.update(now, all, rtt, smoothed, pressure);
        if sampled {
            self.lost.store(0, Relaxed);
        }
        // Keep at most 16 ms of the admitted rate in the actual receive
        // buffer. Unknown buffer sizes use the conservative 256 KiB value.
        let buffer = u64::from(if kib == 0 { 256 } else { kib }) * 1024;
        let bps = rate.bps.min(buffer * 500);
        // Give Quinn room for one baseline flight and a small queue.
        // Using the current queue-inflated RTT to size the window would
        // make each delay spike permit an even longer queue. Keep any
        // loss deduction within the current interval monotonic.
        let window = (bps * (base + self.direction.flight_us()) / 8_000_000)
            .saturating_sub(self.lost.load(Relaxed));
        // Until an ACK has crossed this path, bound upload's first flight to
        // four packets so a move never dumps Cubic's full initial window
        // back-to-back onto a slow uplink; downloads keep Cubic's start.
        self.cap.store(
            if base == 0 {
                if self.direction == Direction::Upload {
                    4 * MTU
                } else {
                    0
                }
            } else {
                window.clamp(3 * MTU, buffer.max(3 * MTU))
            },
            Relaxed,
        );
        // Never queue an unsent upload backlog ahead of Cubic while Cubic is
        // still ramping out of its initial window after a move; unlike `cap`,
        // `cwnd` grows monotonically without loss so it cannot create a cut spiral.
        if self.direction == Direction::Upload {
            let cwnd = self.cwnd.load(Relaxed);
            if cwnd > 0 && rate.issued.saturating_sub(all) >= cwnd + 2 * MTU {
                let since = *rate.stalled_since.get_or_insert(now);
                if now.saturating_duration_since(since) < Duration::from_millis(200) {
                    return Err(Duration::from_millis(2));
                }
                rate.issued = all;
            }
        }
        rate.stalled_since = None;
        // Limit a turn to about half a millisecond. Carry a small amount
        // of late wake-up time forward without building a catch-up burst.
        let packets = (bps / 16_000 / PAYLOAD).max(1);
        let bytes = (limit as u64).min(packets * PAYLOAD);
        let elapsed = Duration::from_nanos(bytes * 8_000_000_000 / bps.max(1));
        rate.due = rate.due.max(now - elapsed / 3) + elapsed;
        rate.issued = rate.issued.max(all) + bytes;
        Ok(bytes as usize)
    }
}

struct Rate {
    direction: Direction,
    target_us: u64,
    bps: u64,
    start: Instant,
    last: u64,
    sampled: Instant,
    due: Instant,
    active: Instant,
    bins: [(u64, u64, u64); 10],
    busy: bool,
    busy_cut: Option<Instant>,
    generation: u64,
    fastest: u64,
    measuring: bool,
    probed: bool,
    issued: u64,
    stalled_since: Option<Instant>,
}
impl Rate {
    fn start(now: Instant, all: u64, direction: Direction) -> Self {
        Self {
            direction,
            target_us: direction.target_us(),
            bps: FIRST,
            start: now,
            last: all,
            sampled: now,
            due: now,
            active: now,
            bins: [(0, 0, 0); 10],
            busy: false,
            busy_cut: None,
            generation: 0,
            fastest: u64::MAX,
            measuring: false,
            probed: false,
            issued: all,
            stalled_since: None,
        }
    }
    fn update(
        &mut self,
        now: Instant,
        all: u64,
        rtt: u64,
        smoothed: u64,
        pressure: Pressure,
    ) -> (u64, bool) {
        let second = now.duration_since(self.start).as_secs();
        if rtt != 0 {
            self.fastest = self.fastest.min(rtt);
            let bin = &mut self.bins[(second % 10) as usize];
            if bin.0 != second {
                *bin = (second, rtt, 0);
            } else if bin.1 == 0 || bin.1 > rtt {
                bin.1 = rtt;
            }
        }
        let base = self
            .bins
            .iter()
            .filter(|&&(t, d, _)| d != 0 && second - t < 10)
            .map(|p| p.1)
            .min()
            .unwrap_or(0);
        // A single packet can wait for the peer's ACK timer. Quinn
        // subtracts that delay from its smoothed estimate. Ignore a stale
        // smoothed RTT below base right after moving from a faster network.
        let sample = if smoothed >= base {
            self.fastest.min(smoothed)
        } else {
            self.fastest
        };
        let delay = sample.saturating_sub(base);
        let elapsed = (now - self.sampled).as_micros() as u64;
        // A report of trouble cuts the rate on the next turn, at most once
        // per interval. No report is required to send, including on paused
        // and microphone streams.
        let interval = Duration::from_micros(40_000.max(base));
        let busy = pressure == Pressure::Busy;
        if busy
            && !self.busy
            && self
                .busy_cut
                .is_none_or(|at| now.saturating_duration_since(at) >= interval)
        {
            self.bps = (self.bps / 2).clamp(128_000, FIRST);
            self.busy_cut = Some(now);
        }
        self.busy = busy;
        let mut sampled = false;
        if !self.measuring && all > self.last {
            // Path validation and the wait for the first ACK tell us
            // nothing about delivery speed. Time a complete interval.
            self.measuring = true;
            self.sampled = now;
            self.last = all;
            self.fastest = u64::MAX;
        } else if self.measuring && elapsed >= 40_000.max(base) && self.fastest != u64::MAX {
            sampled = true;
            self.fastest = u64::MAX;
            let delivered = all.saturating_sub(self.last).saturating_mul(8_000_000) / elapsed;
            self.last = all;
            self.sampled = now;
            let rate_sample = delivered.min(self.bps);
            let bin = &mut self.bins[(second % 10) as usize];
            if bin.0 != second {
                *bin = (second, 0, rate_sample);
            } else {
                bin.2 = bin.2.max(rate_sample);
            }
            // Subtract one full-sized packet's own wire serialization time
            // (estimated from the recent peak delivery rate) so a slow uplink
            // (e.g. 5 Mbit/s, ~1.9 ms/packet) does not mistake its own packet
            // for router queueing.
            let peak = self
                .bins
                .iter()
                .filter(|&&(t, _, d)| d != 0 && second - t < 10)
                .map(|p| p.2)
                .max()
                .unwrap_or(delivered)
                .max(1_000_000);
            let packet_us = MTU * 8_000_000 / peak;
            let queue = delay.saturating_sub(packet_us);
            let next = if busy {
                self.bps.min(FIRST)
            } else if queue > 2 * self.target_us {
                self.probed = true;
                self.bps * 7 / 8
            } else if queue > self.target_us {
                self.probed = true;
                self.bps * 15 / 16
            } else {
                // Add no more than a few packets per round trip. Once the
                // bottleneck queue has been touched, keep one growth step
                // within the delay target so slow and medium uplinks do not
                // add a burst of standing queue in a single RTT.
                let limit = if queue > self.target_us / 2 {
                    2
                } else if self.direction == Direction::Upload {
                    4
                } else {
                    5
                };
                let packets = if self.probed && self.direction == Direction::Upload {
                    (self.target_us / packet_us.max(1)).clamp(1, limit)
                } else {
                    limit
                };
                let step = packets * MTU * 8_000_000 / base.max(1);
                self.bps + step.min(self.bps * 3 / 8)
            };
            // Missing ACKs cannot grow the rate. Keep a packet trickle
            // so that a new baseline can be learned after a route change.
            self.bps = next.min(delivered.saturating_mul(2)).clamp(128_000, TOP);
        }
        (base, sampled)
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
            let mut r = Rate::start(start, 0, Direction::Download);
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
    fn first_ack_and_sparse_delayed_acks_do_not_cut_delivery() {
        let start = Instant::now();
        let mut r = Rate::start(start, 0, Direction::Download);
        let first = start + Duration::from_secs(1);
        r.update(first, 1200, 400, 400, Pressure::Playing);
        assert_eq!(r.bps, FIRST);
        // ACK timer delays the wire sample, while the adjusted RTT stays low.
        r.update(
            first + Duration::from_millis(40),
            1200 + 25_000,
            4400,
            400,
            Pressure::Playing,
        );
        assert!(r.bps > FIRST && r.bps <= 2 * FIRST);
    }
    #[test]
    fn a_long_rtt_bounds_the_extra_flight_even_with_fast_delivery() {
        let start = Instant::now();
        let mut r = Rate::start(start, 0, Direction::Download);
        r.bps = 15_000_000;
        r.update(start, 1200, 60000, 60000, Pressure::Playing);
        r.update(
            start + Duration::from_millis(100),
            201_200,
            60000,
            60000,
            Pressure::Playing,
        );
        assert!(r.bps > 15_000_000);
        assert!((r.bps - 15_000_000) * 60_000 <= 5 * MTU * 8_000_000);
    }

    #[test]
    fn input_gets_the_tighter_delay_target() {
        let start = Instant::now();
        for direction in [Direction::Upload, Direction::Download] {
            let mut r = Rate::start(start, 0, direction);
            r.update(start, 1000, 60_000, 60_000, Pressure::Playing);
            // At FIRST = 5 Mbit/s one packet takes 1_920 us to serialize, so
            // 3_700 us extra RTT is 1_780 us of queueing: above Upload's 1.5 ms
            // target and below Download's 2.0 ms target.
            r.update(
                start + Duration::from_millis(61),
                101_000,
                63_700,
                63_700,
                Pressure::Playing,
            );
            match direction {
                Direction::Upload => assert!(r.bps < FIRST),
                Direction::Download => assert!(r.bps > FIRST),
            }
        }
    }

    #[test]
    fn window_never_exceeds_cubic() {
        let sender = Delivery::default();
        sender.cap.store(120_000, Relaxed);
        assert_eq!(sender.window(40_000), 40_000);
        assert_eq!(sender.window(200_000), 120_000);
        sender.ack(20_000, Duration::from_millis(20), Duration::from_millis(20));
        assert!(sender.take(1200, Pressure::Playing, 1024).is_ok());
        let before = sender.window(1 << 20);
        assert!(before > 3 * MTU);
        sender.lost(before / 2);
        // Subsequent turns inside the same interval must not overwrite the loss deduction.
        if let Err(wait) = sender.take(1200, Pressure::Playing, 1024) {
            std::thread::sleep(wait + Duration::from_millis(1));
        }
        assert!(sender.take(1200, Pressure::Playing, 1024).is_ok());
        assert!(sender.window(1 << 20) <= before - before / 2);
    }

    #[test]
    fn slow_five_mbps_uplink_does_not_throttle_itself() {
        let start = Instant::now();
        let mut r = Rate::start(start, 0, Direction::Upload);
        // Baseline from a small packet (60 ms), followed by full MTU packets on
        // a 5 Mbit/s uplink (+1_920 us wire serialization, zero router queue).
        let mut all = 100u64;
        r.update(start, all, 60_000, 60_000, Pressure::Playing);
        for step in 1..=50 {
            let dt_ms = 60;
            let delivered = r.bps.min(5_000_000);
            all += delivered * dt_ms / 8_000;
            r.update(
                start + Duration::from_millis(step * dt_ms),
                all,
                61_920,
                61_920,
                Pressure::Playing,
            );
        }
        assert!(
            r.bps >= 4_500_000,
            "5 Mbit/s uplink must not throttle itself on single-packet serialization: {}",
            r.bps
        );
    }

    #[test]
    fn loss_shrinks_an_outstanding_window_without_an_application_turn() {
        let sender = Delivery::default();
        sender.lost(50_000);
        assert_eq!(sender.window(12345), 12345);
        sender.cap.store(120_000, Relaxed);
        sender.lost(60_000);
        assert_eq!(sender.window(1 << 20), 60_000);
        sender.lost(120_000);
        assert_eq!(sender.window(1 << 20), 3 * MTU);
    }

    #[test]
    fn separate_directions_and_foreground_pressure() {
        let up = Delivery::default();
        let down = Delivery::download();
        assert!(up.take(65536, Pressure::Hold, 1024).is_err());
        assert_eq!(down.take(65536, Pressure::Idle, 1024), Ok(65536));
        assert!(down.take(65536, Pressure::Playing, 1024).unwrap() > 0);
        assert!(up.window(1 << 20) < down.window(1 << 20));
        let t = Instant::now();
        let mut r = Rate::start(t, 0, Direction::Upload);
        r.bps = 500_000_000;
        r.update(t, 0, 500, 500, Pressure::Busy);
        assert_eq!(r.bps, FIRST);
    }

    #[test]
    fn two_uploads_with_different_signals_stay_above_the_floor() {
        let start = Instant::now();
        let mut r = Rate::start(start, 0, Direction::Upload);
        r.bps = 20_000_000;
        // Rapidly alternating signals within a single interval must cut at most
        // once and never collapse below the 128 kbit/s floor.
        for i in 0..40 {
            let pressure = if i % 2 == 0 {
                Pressure::Busy
            } else {
                Pressure::Playing
            };
            r.update(
                start + Duration::from_millis(i),
                i * 1200,
                1000,
                1000,
                pressure,
            );
            assert!(
                r.bps >= 128_000,
                "alternating signals dropped below floor at step {i}: {}",
                r.bps
            );
        }
        assert_eq!(
            r.bps, FIRST,
            "at most one Busy cut may apply inside one 40 ms interval"
        );

        // Two uploads sharing one Delivery observe one shared connection-level
        // pressure rather than conflicting per-stream signals.
        let shared = Delivery::default();
        shared.set_pressure(Pressure::Busy);
        assert_eq!(shared.pressure(), Pressure::Busy);
        shared.set_pressure(Pressure::Playing);
        assert_eq!(shared.pressure(), Pressure::Playing);
    }

    #[test]
    fn zero_rtt_and_stale_low_smoothed_rtt_after_move() {
        // A 0 us RTT artifact must never clamp to 1 us and poison the 10 s base.
        let sender = Delivery::default();
        sender.ack(1200, Duration::ZERO, Duration::from_millis(60));
        sender.ack(1200, Duration::from_millis(60), Duration::from_millis(60));
        assert!(sender.take(1200, Pressure::Playing, 4096).is_ok());
        assert!(
            sender.window(1 << 20) >= 30_000,
            "0 us sample poisoned pacing window to {} bytes",
            sender.window(1 << 20)
        );

        // After moving from a fast LAN (0.1 ms) to a 60 ms path, Quinn's
        // smoothed RTT starts below the new path's base. A stale smoothed RTT
        // below base must not hide real queueing on the new path.
        let start = Instant::now();
        let mut r = Rate::start(start, 0, Direction::Upload);
        r.update(start, 1200, 60_000, 7_500, Pressure::Playing);
        r.update(
            start + Duration::from_millis(61),
            1200 + 38_000,
            70_000,
            15_000,
            Pressure::Playing,
        );
        assert!(
            r.bps < FIRST,
            "stale smoothed RTT below base hid 10 ms queue (bps={})",
            r.bps
        );

        // Once a slow 5 Mbit/s uplink has hit its queue ceiling, a single
        // growth step stays within one packet (~160 kbit/s at 60 ms RTT)
        // instead of adding five packets (~11 ms of wire queue at once).
        let mut slow = Rate::start(start, 0, Direction::Upload);
        slow.bps = 4_200_000;
        let mut all = 1200u64;
        slow.update(start, all, 60_000, 60_000, Pressure::Playing);
        all += 4_200_000 * 61 / 8_000;
        // Touch the bottleneck queue (> 2 * target_us above packet_us).
        slow.update(
            start + Duration::from_millis(61),
            all,
            66_000,
            66_000,
            Pressure::Playing,
        );
        let after_cut = slow.bps;
        all += after_cut * 61 / 8_000;
        slow.update(
            start + Duration::from_millis(122),
            all,
            60_000,
            60_000,
            Pressure::Playing,
        );
        let max_one_packet = MTU * 8_000_000 / 60_000;
        assert!(
            slow.bps > after_cut && slow.bps - after_cut <= max_one_packet,
            "slow uplink step grew by {} bps (> one packet {max_one_packet} bps)",
            slow.bps.saturating_sub(after_cut)
        );
    }

    #[test]
    fn reset_to_same_generation_keeps_post_move_acks_and_cap() {
        let sender = Delivery::default();
        sender.ack(1200, Duration::from_micros(200), Duration::from_micros(200));
        sender.reset_to(1);
        sender.ack(1200, Duration::from_millis(60), Duration::from_millis(60));
        // A deferred controller callback seeing the same generation must not
        // wipe the post-move ACK or first-flight cap.
        sender.reset_to(1);
        assert!(sender.take(1200, Pressure::Playing, 4096).is_ok());
        let cap = sender.window(1 << 20);
        assert!(
            cap >= 30_000,
            "duplicate reset_to(1) wiped post-move ACK (cap={cap})"
        );
        // Advancing to generation 2 clears the previous path state.
        sender.reset_to(2);
        assert!(sender.take(1200, Pressure::Playing, 4096).is_ok());
        assert_eq!(sender.window(1 << 20), 4 * MTU);
    }
}
