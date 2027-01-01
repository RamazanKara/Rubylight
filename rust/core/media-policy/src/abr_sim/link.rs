//! The simulator's bottleneck: a capacity trace, one drop-tail queue measured in time, a base
//! one-way delay, and the loss processes, all in integer microseconds.
//!
//! Adapted from Punktfunk's `abr/sim/link.rs` (<https://github.com/punktfunk/punktfunk>,
//! Copyright (c) 2026 unom - Enrico Bühler, used under the MIT license); modified for Rubylight
//! in 2026: packets instead of a fluid byte queue, so every packet has an arrival time the
//! congestion controller's trendline can read, and loss drawn per packet in wire order.
//!
//! A packet waits for the packets ahead of it, then takes its own serialisation time at the
//! capacity in force; one that would wait longer than the buffer holds is refused (tail
//! drop). Airtime stalls carry nothing; foreign packets wait in the same queue.
//!
//! Several streams and downloads may share one link: whoever offers a packet waits in the same
//! queue. A queue can also be given in bytes, as a switch port has it, and a Wi-Fi link takes
//! turns with the other devices on its channel ([`Air`]).

use std::collections::VecDeque;

use super::Rng;
use super::air::Air;
use super::pie::Pie;

/// One link's physical parameters. Every field is a rate, a time or a ratio, so a scenario
/// reads as the link it describes.
#[derive(Clone, Debug)]
pub(super) struct LinkCfg {
    /// Capacity steps `(from_ms, kbps)`, ascending. The last one holds.
    pub capacity: Vec<(u64, u32)>,
    /// Faster than that for a while: `(kbps, bytes)`. What the link does not carry it saves, up to
    /// this many bytes, and they go at this speed (a token bucket, full at first). The metrics judge
    /// a stream by the lasting speed, so what the boost carries still counts as over the link.
    pub boost: Option<(u32, u64)>,
    /// Capacity wanders ± this many percent, re-drawn every `wander_ms`.
    pub wander_pct: u32,
    pub wander_ms: u64,
    /// Capacity swings around the given one as somebody recorded it.
    pub swings: Option<Swings>,
    /// Queue depth, in milliseconds of sending.
    pub buffer_ms: u64,
    /// Queue depth in KiB, whichever is reached first; 0 for the time alone.
    pub buffer_kib: u64,
    /// A cable modem's upload, which drops packets to keep the queue short ([`super::pie`]).
    pub short_queue: bool,
    pub base_delay_ms: u64,
    /// From this time on the way is this long instead, both in ms.
    pub moves: Option<(u64, u64)>,
    /// Every packet takes up to this much longer by itself, so that some overtake others.
    pub strays_us: u64,
    /// The client gets what arrives in each such time at once, at its end.
    pub bundle_us: u64,
    /// A 5G cell sends it ([`Link::through_cell`]).
    pub cell: bool,
    /// Stop both loss processes at this time.
    pub loss_until_us: u64,
    /// Independent packet loss.
    pub loss_ppm: u32,
    /// Gilbert-Elliott, stepped per packet: odds to enter and leave the bad state, and the
    /// loss while in it.
    pub burst_in_ppm: u32,
    pub burst_out_ppm: u32,
    pub burst_loss_ppm: u32,
    /// Airtime stalls, which carry nothing: `(from_ms, to_ms)`, ascending and apart.
    pub stalls: Vec<(u64, u64)>,
    /// Foreign traffic that queues with the stream packet by packet, at random times, from the
    /// first on: `(from_ms, kbps)`.
    pub cross: Option<(u64, u32)>,
    /// Long TCP downloads through the same queue ([`super::download`]).
    pub downloads: usize,
    /// Wi-Fi, with this many neighbours on the channel that always have something to send.
    pub neighbours: Option<usize>,
}

impl Default for LinkCfg {
    fn default() -> Self {
        LinkCfg {
            capacity: vec![(0, 1_000_000)],
            boost: None,
            wander_pct: 0,
            wander_ms: 60_000,
            swings: None,
            buffer_ms: 50,
            buffer_kib: 0,
            short_queue: false,
            base_delay_ms: 1,
            moves: None,
            strays_us: 0,
            bundle_us: 1,
            cell: false,
            loss_until_us: u64::MAX,
            loss_ppm: 0,
            burst_in_ppm: 0,
            burst_out_ppm: 500_000,
            burst_loss_ppm: 0,
            stalls: vec![],
            cross: None,
            downloads: 0,
            neighbours: None,
        }
    }
}

impl LinkCfg {
    pub(super) fn base_delay_us(&self, at_us: u64) -> u64 {
        match self.moves {
            Some((from_ms, ms)) if at_us >= from_ms * 1_000 => ms * 1_000,
            _ => self.base_delay_ms * 1_000,
        }
    }
}

/// What became of one packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fate {
    /// Reached the client at this µs.
    Arrived(u64),
    /// Crossed the bottleneck and was lost after it (air loss).
    Lost,
    /// The queue was full: dropped before the bottleneck.
    Refused,
}

pub(super) struct Link {
    cfg: LinkCfg,
    rng: Rng,
    /// When the bottleneck has sent everything queued so far.
    busy_until_us: u64,
    wander_seed: u64,
    ge_bad: bool,
    /// When each packet still in the queue has left it, how long it takes, and its size.
    waiting: VecDeque<(u64, u64, u64)>,
    waiting_us: u64,
    waiting_bytes: u64,
    /// When the last packet came through the cell.
    through_us: u64,
    cross_rng: Rng,
    cross_at_us: u64,
    air: Option<Air>,
    pie: Option<Pie>,
    /// What the boost has saved, in bytes times 8000, and when that was so.
    saved: (u64, u64),
}

/// How the speed of a link spreads around its median, in percent, and how often it is not drawn
/// anew after [`SWING_MS`], which makes neighbouring values as alike as they were. Measured on the
/// recordings of SparkTraces (<https://github.com/hkust-spark/SparkTraces>, GPL-3.0).
#[derive(Clone, Copy, Debug)]
pub(super) struct Swings {
    spread: [u32; 20],
    stays_pct: u64,
}
const SWING_MS: u64 = 200;

/// Wi-Fi in a restaurant, 77 minutes. The speed fell below a fifth of the median 25 times in 5
/// minutes, for 0.8 s on average; here it does 27 times, for 0.6 s.
pub(super) const RESTAURANT: Swings = Swings {
    spread: [
        1, 21, 39, 52, 63, 71, 79, 85, 91, 97, 103, 109, 114, 120, 127, 133, 140, 149, 160, 175,
    ],
    stays_pct: 62,
};

/// A phone on 4G, 14 recordings of 5 minutes, each around its own median; two of about 1 Mbps are
/// left out. The speed fell below a fifth of the median 39 times in 5 minutes, for 0.3 s on
/// average; here it does as often, for 0.4 s.
pub(super) const MOBILE: Swings = Swings {
    spread: [
        10, 43, 51, 65, 67, 80, 90, 95, 98, 100, 100, 102, 102, 109, 120, 133, 144, 163, 191, 256,
    ],
    stays_pct: 46,
};

/// A 5G cell: slots, five to a round of which the last is the upload's; how often one does not
/// come through at first, which is what a cell aims for; and how much later it then does, which
/// is what ns-3 gives (5G-LENA 4.1: 2.5 to 5 ms, half of them 3 or less).
const SLOT_US: u64 = 500;
const ROUND: u64 = 5;
const RESENT_PCT: u64 = 10;
const RESENT_US: u64 = 3_000;

/// What a foreign packet takes on the wire.
const CROSS_BYTES: u64 = 1_400;

impl Link {
    pub(super) fn new(cfg: LinkCfg, seed: u64) -> Self {
        let air = cfg.neighbours.map(|n| Air::new(n, seed ^ 0x5455_524E));
        let pie = cfg.short_queue.then(|| Pie::new(seed ^ 0x5049_4500));
        Link {
            cross_at_us: cfg.cross.map_or(0, |(from_ms, _)| from_ms * 1_000),
            saved: (cfg.boost.map_or(0, |(_, bytes)| bytes * 8_000), 0),
            cfg,
            rng: Rng::new(seed),
            busy_until_us: 0,
            wander_seed: seed ^ 0x5741_4E44,
            ge_bad: false,
            waiting: VecDeque::new(),
            waiting_us: 0,
            waiting_bytes: 0,
            through_us: 0,
            cross_rng: Rng::new(seed ^ 0x4352_4F53),
            air,
            pie,
        }
    }

    pub(super) fn base_delay_us(&self, at_us: u64) -> u64 {
        self.cfg.base_delay_us(at_us)
    }

    /// The trace's capacity at `now_ms` with the wander applied: what the buffer was sized
    /// for and what the metrics judge the stream against. Stalls and foreign traffic aside.
    pub(super) fn nominal_kbps(&self, now_ms: u64) -> u32 {
        let mut base = self.cfg.capacity[0].1;
        for &(from, kbps) in &self.cfg.capacity {
            if now_ms >= from {
                base = kbps;
            }
        }
        if self.cfg.wander_pct > 0 {
            // Drawn from the time alone, so asking about one moment never changes another.
            let step = now_ms / self.cfg.wander_ms.max(1);
            let span = 2 * u64::from(self.cfg.wander_pct) + 1;
            let off = Rng::new(self.wander_seed ^ (step + 1)).below(span) as i64
                - i64::from(self.cfg.wander_pct);
            base = (i64::from(base) * (100 + off) / 100).max(1) as u32;
        }
        if let Some(swings) = self.cfg.swings {
            let mut step = now_ms / SWING_MS;
            let draw = |step| Rng::new(self.wander_seed ^ (step + 1));
            while step > 0 && draw(step).below(100) < swings.stays_pct {
                step -= 1;
            }
            let mut rng = draw(step);
            rng.next_u64();
            let pick = rng.below(swings.spread.len() as u64) as usize;
            base = (base / 100 * swings.spread[pick]).max(1);
        }
        base
    }

    /// The end of the stall `t_us` falls in, if it does.
    fn stall_end_us(&self, t_us: u64) -> Option<u64> {
        let stalls = &self.cfg.stalls;
        let after = stalls.partition_point(|&(from, _)| from * 1_000 <= t_us);
        let (_, to) = stalls[after.checked_sub(1)?];
        (t_us < to * 1_000).then_some(to * 1_000)
    }

    /// How long a packet offered now would wait, µs: the queue delay.
    pub(super) fn queue_us(&self, now_us: u64) -> u64 {
        self.busy_until_us.saturating_sub(now_us)
    }

    /// How long a packet offered now would wait, µs, a stall included.
    pub(super) fn wait_us(&self, now_us: u64) -> u64 {
        let start = self.busy_until_us.max(now_us);
        self.stall_end_us(start).unwrap_or(start) - now_us
    }

    /// Whether a packet of `bytes` offered at `t_us` finds room behind what still waits.
    fn has_room(&mut self, t_us: u64, bytes: u64) -> bool {
        while let Some(&(left, takes, size)) = self.waiting.front()
            && left <= t_us
        {
            self.waiting.pop_front();
            self.waiting_us -= takes;
            self.waiting_bytes -= size;
        }
        let first = self.waiting.front();
        let begun = first.map_or(0, |&(left, takes, _)| takes.saturating_sub(left - t_us));
        self.waiting_us - begun <= self.cfg.buffer_ms * 1_000
            && (self.cfg.buffer_kib == 0
                || self.waiting_bytes + bytes <= self.cfg.buffer_kib * 1_024)
    }

    /// Puts one packet in the queue: false when it is full.
    fn enqueue(&mut self, t_us: u64, bytes: u64) -> bool {
        if !self.has_room(t_us, bytes) {
            if let Some(pie) = &mut self.pie {
                pie.full();
            }
            return false;
        }
        if let Some(pie) = &mut self.pie {
            let busy_until_us = self.busy_until_us;
            pie.update(t_us, |at_us| busy_until_us.saturating_sub(at_us));
            let most = self.cfg.buffer_ms * u64::from(self.cfg.capacity[0].1) / 8;
            if pie.drops(bytes, self.waiting_bytes, most) {
                return false;
            }
        }
        let mut start = self.busy_until_us.max(t_us);
        if let Some(end) = self.stall_end_us(start) {
            start = end;
        }
        // The speed when it is sent, which may have changed while it waited.
        let capacity = self.nominal_kbps(start / 1_000).max(1);
        // bits / kbps is ms; times 1000 is µs.
        let takes = match self.cfg.boost {
            Some((most_kbps, most)) => {
                let rate = u64::from(capacity);
                let earned = (start - self.saved.1) * rate;
                let saved = (self.saved.0 + earned).min(most * 8_000);
                let missing = (bytes * 8_000).saturating_sub(saved);
                let quick = (bytes * 8_000).div_ceil(u64::from(most_kbps));
                let takes = quick.max(missing.div_ceil(rate));
                self.saved = (saved + takes * rate - bytes * 8_000, start + takes);
                takes
            }
            None => (bytes * 8_000).div_ceil(u64::from(capacity)),
        };
        if let Some(air) = &mut self.air {
            start = air.start_us(t_us, start, takes);
        }
        self.busy_until_us = start + takes;
        if let Some(air) = &mut self.air {
            air.sent(self.busy_until_us);
        }
        self.waiting.push_back((self.busy_until_us, takes, bytes));
        self.waiting_us += takes;
        self.waiting_bytes += bytes;
        true
    }

    /// The foreign packets that came up to `t_us` take their place in the queue. Their gaps are
    /// uniform over 0 to 2 mean gaps.
    fn admit_cross(&mut self, t_us: u64) {
        let Some((_, kbps)) = self.cfg.cross else {
            return;
        };
        while self.cross_at_us <= t_us {
            self.enqueue(self.cross_at_us, CROSS_BYTES);
            let gap = CROSS_BYTES * 8_000 / u64::from(kbps);
            self.cross_at_us += 1 + self.cross_rng.below(2 * gap);
        }
    }

    /// When the client has what the cell sends at `us`: at the end of its slot, or of a later one
    /// if that did not come through. Nothing overtakes what is sent again.
    fn through_cell(&mut self, us: u64) -> u64 {
        let slot = us / SLOT_US;
        let slot = slot + u64::from(slot % ROUND == ROUND - 1);
        let again = Rng::new(self.wander_seed ^ !slot).below(100) < RESENT_PCT;
        let end = (slot + 1) * SLOT_US + u64::from(again) * RESENT_US;
        self.through_us = self.through_us.max(end);
        self.through_us
    }

    /// Also used by the native simulator to pair the same erasures across file loads.
    pub(super) fn loses(&mut self) -> bool {
        let random = self.cfg.loss_ppm > 0 && self.rng.chance_ppm(self.cfg.loss_ppm);
        let burst = if self.cfg.burst_in_ppm > 0 {
            self.ge_bad = if self.ge_bad {
                !self.rng.chance_ppm(self.cfg.burst_out_ppm)
            } else {
                self.rng.chance_ppm(self.cfg.burst_in_ppm)
            };
            self.ge_bad && self.rng.chance_ppm(self.cfg.burst_loss_ppm)
        } else {
            false
        };
        random || burst
    }

    /// Offer one packet of `bytes` at `t_us`. Offers must come in time order.
    pub(super) fn offer(&mut self, t_us: u64, bytes: u64) -> Fate {
        self.offer_with(t_us, bytes, None)
    }

    /// An independent sequence of erasures lets paired runs share their
    /// media loss draws even when one has extra bulk packets.
    pub(super) fn offer_with(&mut self, t_us: u64, bytes: u64, loss: Option<&mut Link>) -> Fate {
        self.admit_cross(t_us);
        if !self.enqueue(t_us, bytes) {
            return Fate::Refused;
        }
        if t_us < self.cfg.loss_until_us && loss.unwrap_or(self).loses() {
            Fate::Lost
        } else {
            let left = if self.cfg.cell {
                self.through_cell(self.busy_until_us)
            } else {
                self.busy_until_us
            };
            let stray = self.rng.below(self.cfg.strays_us);
            let us = left + self.base_delay_us(t_us) + stray;
            Fate::Arrived(us.next_multiple_of(self.cfg.bundle_us))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 8 Mbps is one byte a µs: a packet of 1000 bytes takes 1 ms, and the queue refuses
    /// what would wait past its depth.
    #[test]
    fn the_queue_serialises_at_the_capacity_and_refuses_past_its_depth() {
        let mut link = Link::new(
            LinkCfg {
                capacity: vec![(0, 8_000)],
                buffer_ms: 10,
                base_delay_ms: 2,
                ..LinkCfg::default()
            },
            1,
        );
        assert_eq!(link.offer(0, 1_000), Fate::Arrived(1_000 + 2_000));
        assert_eq!(link.offer(0, 1_000), Fate::Arrived(2_000 + 2_000));
        for _ in 0..8 {
            link.offer(0, 1_000);
        }
        assert_eq!(link.queue_us(0), 10_000);
        assert_eq!(
            link.offer(0, 1_000),
            Fate::Arrived(11_000 + 2_000),
            "exactly full"
        );
        assert_eq!(link.offer(0, 1_000), Fate::Refused);
        assert_eq!(link.offer(5_000, 1_000), Fate::Arrived(12_000 + 2_000));
    }

    /// What a stall holds up fills the queue only as far as it takes time to send.
    #[test]
    fn a_stall_longer_than_the_queue_refuses_nothing_by_itself() {
        let mut link = Link::new(
            LinkCfg {
                capacity: vec![(0, 8_000)],
                buffer_ms: 60,
                stalls: vec![(900, 1_000)],
                ..LinkCfg::default()
            },
            2,
        );
        assert!((0..61).all(|n| link.offer(900_000 + n, 1_000) != Fate::Refused));
        assert_eq!(link.offer(900_061, 1_000), Fate::Refused);
    }

    /// 8 Mbps is one byte a µs, twice that while 10,000 saved bytes last: they do for 20,000.
    #[test]
    fn a_boost_lasts_until_what_was_saved_is_spent() {
        let cfg = LinkCfg {
            capacity: vec![(0, 8_000)],
            boost: Some((16_000, 10_000)),
            base_delay_ms: 0,
            ..LinkCfg::default()
        };
        let mut link = Link::new(cfg, 4);
        for n in 1..=20 {
            assert_eq!(link.offer(0, 1_000), Fate::Arrived(n * 500));
        }
        assert_eq!(link.offer(0, 1_000), Fate::Arrived(11_000));
        // 5 ms of rest save 5,000 bytes again.
        for n in 1..=10 {
            assert_eq!(link.offer(16_000, 1_000), Fate::Arrived(16_000 + n * 500));
        }
        assert_eq!(link.offer(16_000, 1_000), Fate::Arrived(22_000));
    }

    #[test]
    fn what_comes_within_one_bundle_arrives_at_its_end() {
        let cfg = LinkCfg {
            capacity: vec![(0, 8_000)],
            bundle_us: 5_000,
            base_delay_ms: 0,
            ..LinkCfg::default()
        };
        let mut link = Link::new(cfg, 5);
        let at = [5_000, 5_000, 5_000, 5_000, 5_000, 10_000];
        assert!(
            at.iter()
                .all(|&us| link.offer(0, 1_000) == Fate::Arrived(us))
        );
    }

    #[test]
    fn a_cell_resends_a_tenth_and_lets_nothing_overtake() {
        let cfg = LinkCfg {
            cell: true,
            base_delay_ms: 0,
            ..LinkCfg::default()
        };
        let mut link = Link::new(cfg, 3);
        let (mut last, mut late) = (0, 0);
        for n in 0..50_000 {
            let sent = n * 500;
            let Fate::Arrived(at) = link.offer(sent, 100) else {
                panic!("the cell loses nothing");
            };
            assert!(at >= last && at.is_multiple_of(SLOT_US));
            late += u64::from(at - sent > 2 * SLOT_US);
            last = at;
        }
        // One that fails holds up those of the next 2.5 ms, too.
        assert!((17_000..23_000).contains(&late), "{late}");
    }

    #[test]
    fn listed_stalls_hold_packets_until_they_end() {
        let mut link = Link::new(
            LinkCfg {
                capacity: vec![(0, 8_000)],
                buffer_ms: 200,
                base_delay_ms: 0,
                stalls: vec![(100, 130), (320, 350)],
                ..LinkCfg::default()
            },
            2,
        );
        assert_eq!(link.offer(99_000, 1_000), Fate::Arrived(100_000));
        assert_eq!(link.wait_us(110_000), 20_000);
        assert_eq!(link.offer(110_000, 1_000), Fate::Arrived(131_000));
        assert_eq!(link.offer(130_000, 1_000), Fate::Arrived(132_000));
        assert_eq!(link.wait_us(200_000), 0);
        assert_eq!(link.offer(349_999, 1_000), Fate::Arrived(351_000));
    }

    #[test]
    fn independent_loss_spends_its_ppm_and_a_clean_link_draws_nothing() {
        let mut link = Link::new(
            LinkCfg {
                loss_ppm: 10_000,
                buffer_ms: 1_000_000,
                ..LinkCfg::default()
            },
            3,
        );
        let lost = (0..100_000)
            .filter(|i| link.offer(*i, 100) == Fate::Lost)
            .count();
        assert!((900..=1_100).contains(&lost), "1 % of 100 000: {lost}");
        let mut clean = Link::new(LinkCfg::default(), 4);
        assert!((0..1_000).all(|i| matches!(clean.offer(i * 100, 100), Fate::Arrived(_))));
    }

    #[test]
    fn capacity_wander_stays_inside_its_band() {
        let link = Link::new(
            LinkCfg {
                capacity: vec![(0, 12_000)],
                wander_pct: 30,
                wander_ms: 100,
                ..LinkCfg::default()
            },
            5,
        );
        for t in 0..5_000 {
            let c = link.nominal_kbps(t);
            assert!((8_400..=15_600).contains(&c), "{c} kbps is outside ±30 %");
        }
        // The run and the figures it is judged by ask about the same moments.
        let ask = || (0..5_000).map(|t| link.nominal_kbps(t)).collect::<Vec<_>>();
        assert_eq!(ask(), ask());
        assert_ne!(link.nominal_kbps(50), link.nominal_kbps(4_950));
    }

    #[test]
    fn a_queue_in_bytes_holds_its_bytes_at_any_speed() {
        for kbps in [10_000, 900_000] {
            let mut link = Link::new(
                LinkCfg {
                    capacity: vec![(0, kbps)],
                    buffer_ms: 1_000,
                    buffer_kib: 64,
                    ..LinkCfg::default()
                },
                6,
            );
            let took = (0..100)
                .filter(|_| matches!(link.offer(0, 1_024), Fate::Arrived(_)))
                .count();
            assert_eq!(took, 64, "{kbps} kbps");
        }
    }

    #[test]
    fn a_packet_goes_at_the_speed_of_when_it_is_sent() {
        let mut link = Link::new(
            LinkCfg {
                capacity: vec![(0, 8_000), (10, 80_000)],
                base_delay_ms: 0,
                ..LinkCfg::default()
            },
            9,
        );
        for ms in 1..=10 {
            assert_eq!(link.offer(0, 1_000), Fate::Arrived(ms * 1_000));
        }
        assert_eq!(link.offer(0, 1_000), Fate::Arrived(10_100));
    }

    #[test]
    fn foreign_packets_wait_in_the_same_queue() {
        let mut link = Link::new(
            LinkCfg {
                capacity: vec![(0, 100_000)],
                cross: Some((1_000, 60_000)),
                ..LinkCfg::default()
            },
            8,
        );
        let mut wait = |from: u64| {
            (from..from + 1_000)
                .map(|ms| match link.offer(ms * 1_000, 1_000) {
                    Fate::Arrived(us) => us - ms * 1_000,
                    other => panic!("{other:?}"),
                })
                .sum::<u64>()
                / 1_000
        };
        assert_eq!(wait(0), 1_080, "alone: 80 µs and the base delay");
        assert!(wait(1_000) > 1_120);
    }
}
