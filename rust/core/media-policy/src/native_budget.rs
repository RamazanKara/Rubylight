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

#[derive(Clone, Copy, Default)]
struct Repair {
    ordinal: u32,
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
    recent: [Repair; PICTURES],
    retried: Box<[u64]>,
    pace_bps: Option<u64>,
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
            recent: [Repair::default(); PICTURES],
            retried: vec![u64::MAX; SHARDS].into_boxed_slice(),
            pace_bps: None,
        }
    }

    pub fn reset(&mut self, send: &mut Budget, now_us: u64, mode: &Negotiated) {
        send.reset(now_us);
        let mut fresh = Self::new(mode, self.base);
        fresh.weights = std::mem::take(&mut self.weights);
        fresh.frames = self.frames;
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

    pub fn batch(&self, path_bps: u64, recv_kib: u32, datagram: usize) -> usize {
        let needed = self
            .wire
            .video_bps(self.kbps, self.fec.percent(), self.period);
        let pace = self.pace_bps.unwrap_or(path_bps).min(path_bps);
        let pace = network_pacing::apply_recv_buf_pace_cap(pace, 0, recv_kib, self.kbps, needed);
        network_pacing::batch_payload_limit_for_period(
            pace,
            datagram,
            false,
            network_pacing::recv_buf_batch_cap(recv_kib, 64 * 1024),
            self.period,
        ) / datagram.max(1)
    }

    /// A burst that already caused a FEC boost keeps the full protection.
    pub fn parity(
        &self,
        send: &Budget,
        now_us: u64,
        deadline_us: u64,
        pending_bytes: u64,
    ) -> usize {
        // Even a gap near the end must have time for a return trip.
        let last = send.finish_us(now_us, pending_bytes);
        if !self.fec.boosted() && send.timely(last, deadline_us, MARGIN_US) {
            5
        } else {
            self.fec.percent().max(usize::from(MINIMUM_PERCENT))
        }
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
        self.frames += 1;
        self.bytes += u64::from(bytes);
        self.packets += u64::from(packets);
        let ordinal = self.frames as u32;
        let at = self.base + Duration::from_micros(now_us);
        self.link.rate.on_sent(ordinal, packets, bytes, at);
        self.loss.sending_at(ordinal, keyframe, at);
        self.recent[ordinal as usize % PICTURES] = Repair {
            ordinal,
            deadline_us,
            remaining: data_bytes / 10,
        };
        ordinal
    }

    /// Call at dispatch time, after winning a grant. Repeated gap reports cannot
    /// consume the same slot twice. A reused or expired slot never repairs a new frame.
    pub fn resend(&mut self, send: &Budget, now_us: u64, sequence: u64) -> Option<Sent> {
        let sent = send.lookup(sequence)?;
        let slot = sequence as usize % SHARDS;
        let repair = &mut self.recent[sent.picture as usize % PICTURES];
        if sent.class != Class::Picture
            || self.retried[slot] == sequence
            || send.next_sequence()?.checked_sub(sequence)? > SHARDS as u64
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
        let frame = status.frame;
        self.link.rate.on_status(status, at);
        if self.link.rate.frame_lost(status) {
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
        for &(sequence, arrival_us) in samples.iter().take(packets.len()) {
            if let Some(s) = send.lookup(sequence) {
                packets[count] = PacketResult {
                    sent_us: s.at_us,
                    arrival_us,
                    wire_bytes: s.bytes,
                };
                count += 1;
            }
        }
        if count == 0 {
            return;
        }
        self.cc.joined(
            now_us,
            Feedback {
                packets: &packets[..count],
                stride,
                ..Feedback::default()
            },
            bytes,
        );
        path.standing |= self.cc.queue_stands();
        send.feedback(now_us, path);
    }

    /// Tick with the measured total path rate. The same link and congestion algorithms
    /// as a single stream constrain the aggregate, before dividing it among tracks.
    pub fn tick(&mut self, now_us: u64, path: Path) {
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
        self.pace_bps = self.cc.tick(
            now_us,
            rtt,
            fec,
            self.period,
            self.link.source_share(),
            self.kbps,
        );
        let limit = self.cc.combine(self.cc.ceiling_kbps());
        self.kbps = if path.measured_bps == 0 {
            limit
        } else {
            self.wire
                .encoder_kbps(path.measured_bps, limit, fec, self.period)
        };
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
        assert!(p.parity(&b, 0, 4_001, 0) < 10);
        assert!(p.parity(&b, 0, 4_000, 0) >= 10);
        assert!(p.parity(&b, 0, 4_001, 1_200) >= 10);
        let id = p.begin(0, 10_000, 24, 24_000, 20_000, false);
        for _ in 0..4 {
            b.sent(0, 3, id, Class::Picture, 1_000);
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
        assert!(p.parity(&b, 5_003, 10_000, 0) >= 10);
        b.feedback(5_004, path);
        assert!(p.resend(&b, 5_005, 1).is_some());
        assert!(p.resend(&b, 5_006, 2).is_none());
        let next = p.begin(5_007, 10_000, 24, 24_000, 20_000, false);
        b.sent(5_007, 3, next, Class::Picture, 1_000);
        assert!(p.resend(&b, 6_000, 4).is_none());
        let last = p.begin(6_001, 50_000, 24, 24_000, 20_000, false);
        b.sent(6_001, 3, last, Class::Picture, 1_000);
        for _ in 0..SHARDS {
            b.sent(6_001, 0, 0, Class::Sound, 1);
        }
        assert!(b.lookup(5).is_some());
        assert!(b.timely(6_002, 50_000, MARGIN_US));
        assert!(p.resend(&b, 6_002, 5).is_none());
    }

    #[test]
    fn only_a_matched_report_on_the_new_path_can_reopen_bulk() {
        let mode = Negotiated::default();
        let mut p = Pictures::new(&mode, Instant::now());
        let mut b = Budget::new(8);
        p.weight(4, 1);
        b.sent(0, 4, 1, Class::Picture, 1_200);
        p.reset(&mut b, 5_000, &mode);
        let path = Path {
            measured_bps: 45_000_000,
            rtt_us: 2_000,
            ..Path::default()
        };
        p.feedback(&mut b, 6_000, path, &[(0, Some(1_000))], 1, 120);
        assert!(!b.clear(6_000));
        b.sent(6_000, 0, 0, Class::Feedback, 120);
        p.feedback(&mut b, 8_000, path, &[(1, Some(7_000))], 1, 120);
        assert!(b.clear(8_000));
        assert_eq!(p.kbps(4), mode.bitrate_kbps);
    }
}
