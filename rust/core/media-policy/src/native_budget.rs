//! Native picture policy. One aggregate encoder target and one path controller for
//! the connection. Track numbers never enter the legacy frame counter: assign each
//! picture a local ordinal and translate receiver block reports to that ordinal.
//! The egress clock and wire history are shared with Nightjar in rubylight-wire.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use rubylight_wire::{
    fec_status::Status,
    native_budget::{Budget, Class, Path, Sent},
};

use crate::{
    adaptive_bitrate::WireBudget,
    congestion::{Control, Feedback, PacketResult},
    fec_gf16::Gf16Fec,
    keyframe_loss::KeyframeLoss,
    link_control::{BYTE_SHARE, LinkControl},
    link_rate::LinkRate,
    network_pacing,
    reconfigure::Mode,
    statistical_fec::{HostAdaptiveFec, MINIMUM_PERCENT},
    stream_settings::Negotiated,
};

/// Payload storage belongs to the sender. Cache the original plaintext in slot
/// sequence % SHARDS and seal again with a fresh number on every accepted repair.
pub const SHARDS: usize = 8192;
const PICTURES: usize = 128;
const MARGIN_US: u64 = 1_000;
// Outer header, part, picture fields, authentication tag and IPv4 wire overhead.
const SHARD_OVERHEAD: u64 = 16 + 6 + 18 + 16 + 66;

#[derive(Clone, Copy, Default)]
struct Repair {
    ordinal: u32,
    moment: u32,
    deadline_us: u64,
    remaining: u32,
}

pub struct Pictures {
    base: Instant,
    period: Duration,
    weights: BTreeMap<u16, u32>,
    link: LinkControl,
    cc: Control,
    wire: WireBudget,
    fec: HostAdaptiveFec,
    loss: KeyframeLoss,
    kbps: u32,
    frames: u64,
    packets: u64,
    bytes: u64,
    pictures: u32,
    capture_us: Option<u64>,
    totals: (u32, u32),
    recent: [Option<Repair>; PICTURES],
    lost: [bool; PICTURES],
    expected: Option<u64>,
    datagram: u64,
    port_bps: u64,
    clean: u8,
    retried: Box<[u64]>,
}

impl Pictures {
    /// Aggregate mode describes the connection's requested sum and fastest cadence.
    /// Use the GF16 wire estimate, with the audio/control reserve counted only once.
    pub fn new(mode: &Negotiated, base: Instant) -> Self {
        let mut mode = mode.clone();
        mode.fec_gf16 = true;
        let mut loss = KeyframeLoss::new(true);
        loss.set_reports_losses(true);
        Self {
            base,
            period: Mode::of(&mode).period(),
            weights: BTreeMap::new(),
            link: LinkControl::new(LinkRate::new(true, &mode, 0, 10), 0),
            cc: Control::new(&mode, true, 0, false),
            wire: WireBudget::of(&mode),
            fec: HostAdaptiveFec::new(10, 50),
            loss,
            kbps: mode.bitrate_kbps,
            frames: 0,
            packets: 0,
            bytes: 0,
            pictures: 0,
            capture_us: None,
            totals: (0, 0),
            recent: [None; PICTURES],
            lost: [false; PICTURES],
            expected: None,
            port_bps: u64::from(mode.pyrowave_client_link_mbps) * 1_000_000,
            clean: 0,
            datagram: mode.packet_size as u64 + 16 + network_pacing::overhead(false) as u64,
            retried: vec![u64::MAX; SHARDS].into_boxed_slice(),
        }
    }

    pub fn reset(&mut self, send: &mut Budget, now_us: u64, mode: &Negotiated) {
        send.reset(now_us);
        let mut fresh = Self::new(mode, self.base);
        fresh.weights = std::mem::take(&mut self.weights);
        fresh.pictures = self.pictures;
        fresh.kbps = fresh.kbps.min(self.kbps);
        *self = fresh;
    }

    /// A zero weight ends this track. Remaining tracks recover its share immediately.
    pub fn weight(&mut self, track: u16, weight: u32) {
        if weight == 0 {
            self.weights.remove(&track);
        } else {
            self.weights.insert(track, weight);
        }
    }

    pub fn kbps(&self, track: u16) -> u32 {
        let Some(&weight) = self.weights.get(&track) else {
            return 0;
        };
        let sum: u64 = self.weights.values().copied().map(u64::from).sum();
        (u64::from(self.kbps) * u64::from(weight) / sum) as u32
    }

    /// One capture being sent, one waiting. A keyframe occupies both slots.
    pub fn admit(queued: usize, keyframe: bool) -> bool {
        queued.saturating_add(usize::from(keyframe)) < crate::encoder_backlog::DEFAULT_LIMIT
    }

    /// The client cannot predict from the missing interval. Charge the loss
    /// even if a newer repair is already in flight on this track.
    pub fn invalidated(&mut self, now_us: u64, first: u32, last: u32, repaired: u32) -> bool {
        let Some(end) = self.record(last) else {
            return false;
        };
        let start = self.record(first).unwrap_or(end);
        let at = self.base + Duration::from_micros(now_us);
        let network = self.loss.network_request(at);
        self.link
            .rate
            .on_invalidation(u64::from(start.moment), u64::from(end.moment), network, at);
        !network_pacing::newer_frame(repaired, last)
    }

    /// Highest plan weight first. Rotate ties once per capture.
    pub fn order(&self, tracks: &mut [u16]) {
        if tracks.is_empty() {
            return;
        }
        tracks.rotate_left(self.frames as usize % tracks.len());
        tracks.sort_by_key(|t| std::cmp::Reverse(self.weights.get(t).copied().unwrap_or(0)));
    }

    /// One packet per track per turn within the same capture. Supply
    /// (sent, data, parity) in plan order. Never let a burst hit the
    /// same block twice when another data block is still on its turn.
    pub fn next_shard(blocks: impl Iterator<Item = (u16, u16, u16)>) -> Option<(usize, Class)> {
        blocks
            .enumerate()
            .filter_map(|(i, (sent, data, parity))| {
                let (class, index) = if sent < data {
                    (Class::Picture, sent)
                } else if sent - data < parity {
                    (Class::Parity, sent - data)
                } else {
                    return None;
                };
                Some((class, index, i))
            })
            .min()
            .map(|(class, _, i)| (i, class))
    }

    pub fn batch(&self, send: &Budget, datagram: usize) -> usize {
        network_pacing::batch_payload_limit_for_period(
            send.pace(),
            datagram,
            false,
            network_pacing::recv_buf_batch_cap(send.data_kib(), 64 * 1024),
            self.period,
        ) / datagram.max(1)
    }

    /// Keep four repair shards even on tiny pictures. Split those pictures
    /// into at least four equal (shorter, even-sized) data shards so GF16's
    /// 100% limit holds. Apply to each independently recoverable block.
    pub fn shards(data: usize, percentage: usize) -> (usize, usize) {
        let data = data.max(4);
        (
            data,
            Gf16Fec {
                percentage: percentage.max(1),
                minimum: 4,
            }
            .parity(data),
        )
    }

    pub fn parity(&self) -> usize {
        self.fec.percent().max(usize::from(MINIMUM_PERCENT))
    }

    /// Record immediately before the first batch. All counts include parity except
    /// data_bytes, which limits the *whole picture's* retries to a tenth of its data.
    pub fn begin(
        &mut self,
        now_us: u64,
        deadline_us: u64,
        packets: u32,
        bytes: u32,
        data_bytes: u32,
        keyframe: bool,
    ) -> u32 {
        let at = self.base + Duration::from_micros(now_us);
        if self.capture_us != Some(now_us) {
            self.frames += 1;
            self.capture_us = Some(now_us);
            self.totals = (0, 0);
            self.lost[self.frames as usize % PICTURES] = false;
            self.loss.sending_at(self.frames as u32, keyframe, at);
        }
        let moment = self.frames as u32;
        self.totals.0 = self.totals.0.saturating_add(packets);
        self.totals.1 = self.totals.1.saturating_add(bytes);
        self.link
            .rate
            .on_sent(moment, self.totals.0, self.totals.1, at);
        self.bytes += u64::from(bytes);
        self.packets += u64::from(packets);
        self.pictures = self.pictures.wrapping_add(1);
        let ordinal = self.pictures;
        self.recent[ordinal as usize % PICTURES] = Some(Repair {
            ordinal,
            moment,
            deadline_us,
            remaining: data_bytes / 10,
        });
        ordinal
    }

    /// Call at dispatch time, after winning a grant. Repeated gap reports cannot
    /// consume the same slot twice. A reused or expired slot never repairs a new frame.
    pub fn resend(&mut self, send: &Budget, now_us: u64, sequence: u64) -> Option<Sent> {
        let sent = send.lookup(sequence)?;
        let slot = sequence as usize % SHARDS;
        let repair = self.recent[sent.picture as usize % PICTURES].as_mut()?;
        if sent.class != Class::Picture
            || self.retried[slot] == sequence
            || !send.recent(sequence, SHARDS)
            || !self.weights.contains_key(&sent.track)
            || repair.ordinal != sent.picture
            || self.cc.queue_stands()
            || !send.timely(now_us, repair.deadline_us, MARGIN_US)
        {
            return None;
        }
        repair.remaining = repair.remaining.checked_sub(sent.bytes)?;
        self.retried[slot] = sequence;
        Some(sent)
    }

    /// Once per validated, deduplicated block, after parity and timely resends.
    pub fn status(&mut self, now_us: u64, status: &Status) {
        let at = self.base + Duration::from_micros(now_us);
        let Some(repair) = self.record(status.frame) else {
            return;
        };
        let frame = repair.moment;
        let status = &Status { frame, ..*status };
        self.link.rate.on_status(status, at);
        if self.link.rate.frame_lost(status)
            && !std::mem::replace(&mut self.lost[frame as usize % PICTURES], true)
        {
            self.fec.on_unrecoverable(frame, at, self.packets);
            if self.loss.network_loss(frame, at) {
                self.link
                    .rate
                    .on_unrecoverable(frame, self.loss.is_keyframe(frame), at);
            } else if self.loss.startup_window(at) {
                self.link.rate.on_startup_loss(status, at);
            }
            if let Some(latch) = self
                .loss
                .unrecoverable(frame, self.frames as u32, self.period, at)
            {
                self.link.rate.on_latch(at, true, !latch.confirmed);
            }
        }
    }

    fn record(&self, ordinal: u32) -> Option<Repair> {
        self.recent[ordinal as usize % PICTURES].filter(|r| r.ordinal == ordinal)
    }

    fn skipped(&mut self, first: u64, last: u64, stride: u16) -> u32 {
        use rubylight_protocol::transport_feedback::{MAX_ENTRIES, MAX_GAP_REPORTS};
        let step = u64::from(stride.max(1));
        let limit = (MAX_ENTRIES * MAX_GAP_REPORTS) as u64 * step;
        let gap = self
            .expected
            .and_then(|seq| first.checked_sub(seq))
            .unwrap_or(0);
        self.expected = self.expected.max(last.checked_add(step));
        if gap < limit { gap as u32 } else { 0 }
    }

    /// Validated arrival samples, in sequence order. Ignore stale paths and evicted
    /// records. The peer's clock may have a constant offset from the send clock.
    pub fn feedback(
        &mut self,
        send: &mut Budget,
        now_us: u64,
        mut path: Path,
        samples: &[(u64, Option<u64>)],
        stride: u16,
        bytes: usize,
    ) {
        let mut packets = [PacketResult::default(); 480];
        let mut count = 0;
        let mut first = None;
        let mut last = 0;
        let mut progress = None;
        for &(sequence, arrival_us) in samples.iter().take(packets.len()) {
            if let Some(s) = send.lookup(sequence) {
                first.get_or_insert(sequence);
                last = sequence;
                if arrival_us.is_some()
                    && let Some(r) = self.record(s.picture)
                {
                    progress = Some(r.moment);
                }
                packets[count] = PacketResult {
                    sent_us: s.at_us,
                    arrival_us,
                    wire_bytes: s.bytes,
                };
                count += 1;
            }
        }
        let Some(first) = first else {
            return;
        };
        let skipped = self.skipped(first, last, stride);
        self.link
            .rate
            .matched_report(self.base + Duration::from_micros(now_us), progress);
        self.cc.joined(
            now_us,
            Feedback {
                packets: &packets[..count],
                stride,
                skipped,
                ..Feedback::default()
            },
            bytes,
        );
        path.standing |= self.cc.queue_stands();
        // A quiet delivery sample can reflect what we sent. Reclaim
        // one packet of the conservative allowance per clean report,
        // keeping the actual rolling socket window at dispatch.
        self.clean = if path.reader_stalled
            && !path.standing
            && !path.growing
            && !path.burst
            && send.clear(now_us)
            && skipped == 0
            && packets[..count].iter().all(|p| p.arrival_us.is_some())
        {
            self.clean.saturating_add(1)
        } else {
            0
        };
        send.feedback(now_us, path);
    }

    /// Tick with the measured total path rate. The same link and congestion algorithms
    /// as a single stream constrain the aggregate, before dividing it among tracks.
    /// Supply the worst encoder's recent 95th percentile of service time
    /// at this cadence. Zero means no samples yet.
    pub fn tick(&mut self, send: &mut Budget, now_us: u64, path: Path, encode_p95: Duration) {
        let at = self.base + Duration::from_micros(now_us);
        let rtt = Duration::from_micros(path.rtt_us);
        self.fec.tick(at, self.packets);
        let fec = self.fec.percent();
        let busy = self.link.busy(
            at,
            self.frames,
            self.bytes,
            self.period,
            self.kbps,
            BYTE_SHARE,
        );
        self.link
            .rate
            .set_probe_capped(self.cc.link_wanted.is_some_and(|k| k > self.kbps));
        self.cc.link_wanted = self
            .link
            .rate
            .tick(at, rtt, fec, self.period, self.kbps, busy);
        let pace_bps = self.cc.tick(
            now_us,
            rtt,
            fec,
            self.period,
            self.link.source_share(),
            self.kbps,
        );
        let limit = self.cc.combine(self.cc.ceiling_kbps());
        let bound = if path.measured_bps == 0 {
            send.pace()
        } else {
            path.measured_bps
        };
        // A small socket alone says nothing about reader scheduling.
        // On evidence of a pause, keep sustained demand within the drain allowance.
        let mut ceiling = limit;
        let capacity = if path.reader_stalled {
            let clean = if send.clear(now_us) { self.clean } else { 0 };
            bound.min(send.picture_bps(self.datagram, clean))
        } else {
            bound
        };
        if path.measured_bps == 0 || encode_p95 > self.period {
            ceiling = ceiling.min(self.kbps);
        }
        // Where four parity shards per track dominate, even 100% parity
        // plus headers must leave enough room for sound and small answers.
        let tiny = self.weights.len() as u64 * 8 * self.datagram * 8_000_000
            / self.period.as_micros().max(1) as u64;
        let spare = bound.saturating_sub(1_000_000);
        let four_parity = if spare < tiny {
            // Four short data shards and four equally short repairs.
            spare.saturating_sub(tiny * SHARD_OVERHEAD / self.datagram) / 2
        } else {
            // Four full-sized repairs plus the data they protect.
            (spare - tiny / 2).saturating_mul(self.datagram.saturating_sub(SHARD_OVERHEAD))
                / self.datagram
        };
        ceiling = ceiling.min((four_parity / 1_000).clamp(1, u64::from(u32::MAX)) as u32);
        self.kbps = self.wire.encoder_kbps(capacity, ceiling, fec, self.period);
        let needed = self.wire.video_bps(self.kbps, fec, self.period);
        // Use the ordinary wired route margin. Neither a fast port nor
        // a packetized rate floor can override the measured path speed.
        let port = self.port_bps;
        let route = network_pacing::rate_bps_following_client(
            0,
            self.kbps,
            port.max(1_000_000_000),
            false,
            needed,
            port,
            true,
        );
        // The usual wire estimate assumes a single block. Leave only
        // as much margin as every track's four mandatory repairs allow.
        let margin = four_parity.saturating_sub(u64::from(self.kbps) * 1_000);
        let route = route.max(bound.saturating_sub(margin));
        let pace = pace_bps.unwrap_or(bound).min(bound).min(route);
        send.set_pace(if path.reader_stalled {
            network_pacing::apply_recv_buf_pace_cap(pace, 0, send.data_kib(), self.kbps, needed)
        } else {
            pace
        });
        if self.cc.link_wanted.is_some_and(|k| k > self.kbps)
            && let Some(previous) = self.link.rate.cap_probe(at, fec, self.period)
        {
            self.cc.link_wanted = Some(previous);
            self.kbps = self.kbps.min(previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clean_matched_report_can_raise_the_receiver_target() {
        let mut p = Pictures::new(&Negotiated::default(), Instant::now());
        let mut send = Budget::new(8);
        send.receiver(256, None);
        let path = Path {
            measured_bps: 150_000_000,
            reader_stalled: true,
            ..Default::default()
        };
        send.feedback(0, path);
        let floor = send.receiver_bps(1474);
        for (i, lost) in [false, true, false, false].into_iter().enumerate() {
            let at = i as u64 * 50_000;
            let seq = i as u64;
            send.media(at, 0, 0, Class::Feedback, 120, || Ok::<_, ()>(seq))
                .unwrap();
            let report = Path {
                growing: i == 3,
                ..path
            };
            let arrival = (!lost).then_some(at + 1_000);
            p.feedback(&mut send, at + 2_000, report, &[(seq, arrival)], 1, 120);
            assert_eq!(send.picture_bps(1474, p.clean) > floor, !lost && i != 3);
            assert_eq!(send.receiver_bps(1474), floor);
        }
    }

    #[test]
    fn picture_pace_respects_both_the_port_and_the_path() {
        let mode = Negotiated {
            bitrate_kbps: 10_000,
            packet_size: 1392,
            fps: 60,
            pyrowave_client_link_mbps: 100,
            ..Default::default()
        };
        for (measured_bps, expected) in [(150_000_000, 80_000_000), (45_000_000, 45_000_000)] {
            let mut p = Pictures::new(&mode, Instant::now());
            let mut send = Budget::new(1);
            let path = Path {
                measured_bps,
                delivery_bps: 1_000_000,
                ..Path::default()
            };
            send.feedback(0, path);
            p.tick(&mut send, 0, path, Duration::ZERO);
            assert_eq!(send.pace(), expected);
        }
    }

    #[test]
    fn only_a_loss_since_the_repair_needs_another() {
        let mut p = Pictures::new(&Negotiated::default(), Instant::now());
        let lost = p.begin(0, 1000, 8, 8000, 4000, true);
        let fixed = p.begin(1, 2000, 8, 8000, 4000, false);
        assert!(!p.invalidated(2, lost, lost, fixed));
        assert!(p.invalidated(3, lost, fixed, fixed));
        assert!(Pictures::admit(1, false));
        assert!(!Pictures::admit(1, true));
        assert!(!Pictures::admit(2, false));
    }

    #[test]
    fn weighted_shares_follow_track_lifetime() {
        let mut p = Pictures::new(
            &Negotiated {
                bitrate_kbps: 40_000,
                ..Default::default()
            },
            Instant::now(),
        );
        p.weight(5, 1);
        p.weight(7, 3);
        assert_eq!((p.kbps(5), p.kbps(7)), (10_000, 30_000));
        p.weight(7, 0);
        assert_eq!((p.kbps(5), p.kbps(7)), (40_000, 0));
    }

    #[test]
    fn priorities_rotate_ties_and_every_block_survives_four_erasures() {
        let mut p = Pictures::new(&Negotiated::default(), Instant::now());
        p.weight(0, 1);
        p.weight(1, 1);
        p.weight(2, 3);
        let mut tracks = [0, 1, 2];
        p.order(&mut tracks);
        assert_eq!(tracks, [2, 0, 1]);
        p.begin(0, 1000, 8, 8000, 4000, false);
        tracks = [0, 1, 2];
        p.order(&mut tracks);
        assert_eq!(tracks, [2, 1, 0]);
        assert_eq!(
            Pictures::next_shard([(1, 4, 4), (0, 4, 4)].into_iter()),
            Some((1, Class::Picture))
        );
        assert_eq!(
            Pictures::next_shard([(4, 4, 4), (3, 4, 4)].into_iter()),
            Some((1, Class::Picture))
        );
        assert_eq!(
            Pictures::next_shard([(8, 8, 4), (4, 4, 4)].into_iter()),
            Some((0, Class::Parity))
        );
        for n in [1, 2, 3, 4, 7, 10, 120, 2048] {
            let (data, parity) = Pictures::shards(n, 5);
            assert!(data >= n && parity >= 4 && parity <= data);
        }
    }

    #[test]
    fn a_lost_capture_counts_once_and_old_reports_cannot_boost_the_new_path() {
        let mode = Negotiated::default();
        let mut p = Pictures::new(&mode, Instant::now());
        let mut send = Budget::new(1);
        let mut losses = Vec::new();
        for at in [0, 16_667, 33_333, 50_000] {
            for _ in 0..4 {
                let frame = p.begin(at, at + 16_000, 8, 8000, 4000, false);
                losses.push(Status {
                    frame,
                    highest_received: 2,
                    next_contiguous: 0,
                    missing_before_highest: 1,
                    data: 4,
                    parity: 4,
                    received_data: 2,
                    received_parity: 0,
                    percentage: 10,
                    block: 0,
                    blocks: 1,
                });
            }
        }
        assert_eq!(p.frames, 4);
        for status in &losses[..4] {
            p.status(80_000, status);
        }
        assert_eq!(p.lost.iter().filter(|&&b| b).count(), 1);
        assert!(!p.fec.boosted());
        p.reset(&mut send, 100_000, &mode);
        for status in &losses {
            p.status(120_000, status);
        }
        assert!(!p.fec.boosted());
        assert!(!p.lost.iter().any(|b| *b));
    }

    #[test]
    fn strided_reports_count_only_short_forward_gaps() {
        let mut p = Pictures::new(&Negotiated::default(), Instant::now());
        let n = 1 << 34;
        assert_eq!(p.skipped(n, n + 20, 2), 0);
        assert_eq!(p.skipped(n + 32, n + 52, 2), 10);
        assert_eq!(p.skipped(n, n + 20, 2), 0);
        assert_eq!(p.skipped(n + 54, n + 58, 2), 0);
        assert_eq!(p.skipped(n + 1_000_000, n + 1_000_100, 2), 0);
    }

    #[test]
    fn repair_is_bounded_per_picture_and_rechecked_at_dispatch() {
        let mut b = Budget::new(SHARDS + 1);
        let mut p = Pictures::new(&Negotiated::default(), Instant::now());
        p.weight(3, 1);
        let path = Path {
            measured_bps: 100_000_000,
            rtt_us: 2_000,
            variation_us: 500,
            ..Path::default()
        };
        b.feedback(0, path);
        assert!(p.parity() >= 10);
        assert!(b.timely(0, 4_001, MARGIN_US));
        assert!(!b.timely(0, 4_000, MARGIN_US));
        let id = p.begin(0, 10_000, 24, 24_000, 20_000, false);
        for i in 0..4 {
            b.media(0, 3, id, Class::Picture, 1_000, || Ok::<_, ()>(i))
                .unwrap();
        }
        assert!(p.resend(&b, 5_000, 0).is_some());
        assert!(p.resend(&b, 5_001, 0).is_none());
        b.feedback(
            5_002,
            Path {
                standing: true,
                ..path
            },
        );
        assert!(p.resend(&b, 5_003, 1).is_none());
        assert!(p.parity() >= 10);
        b.feedback(5_004, path);
        assert!(p.resend(&b, 5_005, 1).is_some());
        assert!(p.resend(&b, 5_006, 2).is_none());
        let next = p.begin(5_007, 10_000, 24, 24_000, 20_000, false);
        b.media(5_007, 3, next, Class::Picture, 1_000, || Ok::<_, ()>(4))
            .unwrap();
        assert!(p.resend(&b, 6_000, 4).is_none());
        let last = p.begin(6_001, 50_000, 24, 24_000, 20_000, false);
        b.media(6_001, 3, last, Class::Picture, 1_000, || Ok::<_, ()>(5))
            .unwrap();
        for i in 0..SHARDS {
            b.media(6_001, 0, 0, Class::Sound, 1, || Ok::<_, ()>(6 + i as u64))
                .unwrap();
        }
        assert!(b.lookup(5).is_some());
        assert!(b.timely(6_002, 50_000, MARGIN_US));
        assert!(p.resend(&b, 6_002, 5).is_none());
    }

    #[test]
    fn only_a_reported_reader_pause_limits_the_picture_rate() {
        let mode = Negotiated {
            bitrate_kbps: 450_000,
            packet_size: 1392,
            fps: 60,
            ..Default::default()
        };
        let mut p = Pictures::new(&mode, Instant::now());
        p.weight(0, 1);
        for control in [None, Some(256)] {
            let mut send = Budget::new(0);
            send.receiver(256, control);
            let mut path = Path {
                measured_bps: 900_000_000,
                ..Path::default()
            };
            send.feedback(0, path);
            p.tick(&mut send, 0, path, Duration::ZERO);
            assert_eq!(p.kbps(0), mode.bitrate_kbps);
            path.reader_stalled = true;
            send.feedback(50_000, path);
            p.tick(&mut send, 50_000, path, Duration::ZERO);
            assert!(u64::from(p.kbps(0)) * 1000 < send.receiver_bps(p.datagram));
        }
    }

    #[test]
    fn a_move_does_not_restore_the_requested_rate_before_a_measurement() {
        let mode = Negotiated {
            bitrate_kbps: 75_000,
            packet_size: 1392,
            fps: 60,
            ..Default::default()
        };
        let mut p = Pictures::new(&mode, Instant::now());
        p.weight(0, 1);
        p.kbps = 25_000;
        let mut send = Budget::new(1);
        send.feedback(
            0,
            Path {
                measured_bps: 100_000_000,
                ..Path::default()
            },
        );
        send.set_pace(50_000_000);
        p.reset(&mut send, 1_000_000, &mode);
        p.tick(&mut send, 1_008_000, Path::default(), Duration::ZERO);
        assert!(p.kbps(0) <= 25_000 && send.pace() <= 50_000_000);
        assert!(send.pace() > 0);
    }

    #[test]
    fn only_a_matched_report_on_the_new_path_can_reopen_bulk() {
        let mode = Negotiated::default();
        let mut p = Pictures::new(&mode, Instant::now());
        let mut b = Budget::new(8);
        p.weight(4, 1);
        b.media(0, 4, 1, Class::Picture, 1_200, || Ok::<_, ()>(0))
            .unwrap();
        p.reset(&mut b, 5_000, &mode);
        let path = Path {
            measured_bps: 45_000_000,
            rtt_us: 2_000,
            ..Path::default()
        };
        p.feedback(&mut b, 6_000, path, &[(0, Some(1_000))], 1, 120);
        assert!(!b.clear(6_000));
        b.media(6_000, 0, 0, Class::Feedback, 120, || Ok::<_, ()>(1))
            .unwrap();
        p.feedback(&mut b, 8_000, path, &[(1, Some(7_000))], 1, 120);
        assert!(b.clear(8_000));
        assert_eq!(p.kbps(4), mode.bitrate_kbps);
    }
}
