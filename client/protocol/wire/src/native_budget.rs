//! Native egress, shared by the PC and Nightjar. One value per sending direction, under
//! the caller's send lock. A producer checks all ready heads, seals and sends at most one
//! grant, records it and releases the lock. Never sleep, encode or wait for a worker here.
//! Times are monotonic microseconds. All sizes and rates include transport overhead.

use std::collections::VecDeque;

/// In send order. Feedback includes gap reports. Sound includes the microphone.
/// Every QUIC transmission, including a retry or a probe, competes in its own class.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Class {
    Urgent,
    Input,
    Feedback,
    Sound,
    Metadata,
    Haptics,
    Resend,
    Picture,
    Parity,
    Answer,
    Usb,
    File,
}

impl Class {
    pub fn bulk(self) -> bool {
        matches!(self, Self::Usb | Self::File)
    }

    pub fn quic(self) -> bool {
        matches!(self, Self::Urgent | Self::Answer) || self.bulk()
    }
}

/// From a speed measurement and the peer's reports on this path. Zero rate means unknown.
#[derive(Clone, Copy, Debug, Default)]
pub struct Path {
    pub measured_bps: u64,
    pub rtt_us: u64,
    pub variation_us: u64,
    pub growing: bool,
    pub standing: bool,
}

/// QUIC's current occupancy on one connection. Include retransmissions in flight once.
/// Queued bytes are unsent, including retries waiting for a grant.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flight {
    pub in_flight: u64,
    pub queued: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    /// Congestion window for this connection, in bytes.
    pub bytes: u64,
    /// How much new data the application may hand to QUIC now.
    pub writable: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Grant {
    pub class: Class,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Sent {
    pub sequence: u64,
    pub at_us: u64,
    pub track: u16,
    pub picture: u32,
    pub class: Class,
    pub bytes: u32,
}

const REPORT_US: u64 = 50_000;
const MTU: u64 = 1_200;
const URGENT_RESERVE: u64 = 4 * MTU;

pub struct Budget {
    path: Path,
    report_us: Option<u64>,
    due_us: u64,
    // Measure what actually went out, including small responses and retries. Bulk
    // itself must never eat into its estimate of the next interval's residual rate.
    since_us: u64,
    foreground: u64,
    used_bps: u64,
    sequence: u64,
    history: VecDeque<Sent>,
    slots: usize,
}

impl Budget {
    /// Size the history locally for the feedback horizon (e.g. 131072 packets at
    /// 2 Gbit/s for 500 ms). Expired numbers never match a newer turn of the ring.
    pub fn new(slots: usize) -> Self {
        Self {
            path: Path::default(),
            report_us: None,
            due_us: 0,
            since_us: 0,
            foreground: 0,
            used_bps: 0,
            sequence: 0,
            history: VecDeque::with_capacity(slots),
            slots,
        }
    }

    /// Keep the sealing sequence across a move. Old reports cannot refresh the path.
    pub fn reset(&mut self, now_us: u64) {
        self.path = Path::default();
        self.report_us = None;
        self.due_us = now_us;
        self.since_us = now_us;
        self.foreground = 0;
        self.used_bps = 0;
        self.history.clear();
    }

    /// Only call for fresh feedback matched to this path (or a completed speed check).
    pub fn feedback(&mut self, now_us: u64, path: Path) {
        self.path = path;
        self.report_us = Some(now_us);
        let elapsed = now_us.saturating_sub(self.since_us);
        if elapsed >= REPORT_US {
            let used = self.foreground.saturating_mul(8_000_000) / elapsed;
            self.used_bps = if self.used_bps == 0 {
                used
            } else {
                (self.used_bps * 3 + used) / 4
            };
            self.since_us = now_us;
            self.foreground = 0;
        }
    }

    pub fn clear(&self, now_us: u64) -> bool {
        self.report_us
            .is_some_and(|t| now_us.saturating_sub(t) < 3 * REPORT_US)
            && !self.path.standing
            && !self.path.growing
            && self.path.measured_bps > 0
    }

    pub fn timely(&self, now_us: u64, deadline_us: u64, margin_us: u64) -> bool {
        let path = self.path;
        self.clear(now_us)
            && path.rtt_us > 0
            && path
                .rtt_us
                .saturating_add(path.variation_us.saturating_mul(2))
                .saturating_add(margin_us)
                < deadline_us.saturating_sub(now_us.max(self.due_us))
    }

    /// The first connection keeps four datagrams free for urgent traffic even when
    /// small answers fill their share. The second has no floor. Limit *unsent* bytes
    /// independently of the bandwidth-delay product, which may be many megabytes.
    pub fn window(&self, now_us: u64, class: Class, flight: Flight) -> Window {
        let available = if self.clear(now_us) {
            self.path.measured_bps.saturating_sub(self.used_bps)
        } else {
            0
        };
        // A short RTT's average slack BDP runs out in the middle of a gap.
        // Permit one report interval of slack, capped by the flight that can
        // actually fit at line rate plus one batch. The egress clock still
        // stops at the next picture. No residual rate means no bulk window.
        let bdp = available
            .saturating_mul(self.path.rtt_us.saturating_add(REPORT_US))
            .min(
                self.path
                    .measured_bps
                    .saturating_mul(self.path.rtt_us.saturating_add(1_000)),
            )
            / 8_000_000;
        let (bytes, limit) = if class.bulk() {
            (bdp, bdp)
        } else {
            // Don't shrink the urgent reserve around answers already outstanding.
            let answers = bdp.min(16 * MTU);
            let held = flight.in_flight.saturating_add(flight.queued).min(16 * MTU);
            let first = answers.max(held) + URGENT_RESERVE;
            (
                first,
                if class == Class::Urgent {
                    first
                } else {
                    answers
                },
            )
        };
        let writable = limit
            .saturating_sub(flight.in_flight)
            .min(32 * 1024)
            .saturating_sub(flight.queued);
        Window { bytes, writable }
    }

    /// Earliest finish of the queued bytes plus this much new work.
    pub fn finish_us(&self, now_us: u64, bytes: u64) -> u64 {
        now_us.max(self.due_us).saturating_add(
            bytes
                .saturating_mul(8_000_000)
                .div_ceil(self.path.measured_bps.max(1)),
        )
    }

    /// The caller presents only QUIC packets allowed by their window. A pending
    /// picture excludes files even between its batches. Stop at the next capture
    /// even if QUIC has space for many more bytes. Urgent reports, sound and input
    /// can go straight out between calls, charging time to the same wire clock.
    pub fn grant(
        &self,
        now_us: u64,
        next_picture_us: u64,
        ready: impl IntoIterator<Item = Class>,
    ) -> Option<Grant> {
        let class = ready.into_iter().min()?;
        if class <= Class::Sound {
            return Some(Grant {
                class,
                bytes: 2 * MTU,
            });
        }
        // Keep at most one millisecond outstanding across *all* batches.
        // Small segmented sends (receiver cap, track boundaries) may fill the
        // remainder without an extra timer wake for each segment.
        let ahead = self.due_us.saturating_sub(now_us);
        let mut span_us = 1_000u64.saturating_sub(ahead);
        if class.bulk() {
            if !self.clear(now_us) || self.path.measured_bps <= self.used_bps {
                return None;
            }
            span_us = span_us.min(next_picture_us.saturating_sub(now_us.max(self.due_us)));
        }
        let bytes = self.path.measured_bps.saturating_mul(span_us) / 8_000_000;
        // A single datagram is indivisible, even before a measurement.
        let bytes = if !class.bulk() && ahead == 0 {
            bytes.max(1_500)
        } else {
            bytes
        };
        (bytes > 0).then_some(Grant { class, bytes })
    }

    /// Next number for sealing under the lock. QUIC has its own number space.
    /// Exhaustion ends the connection. Never issue the last number.
    pub fn next_sequence(&self) -> Option<u64> {
        (self.sequence != u64::MAX).then_some(self.sequence)
    }

    /// Charge every datagram of the grant, including framing, and remember media
    /// in wire order. A consumed sealing number must also be retired on send error.
    pub fn sent(&mut self, now_us: u64, track: u16, picture: u32, class: Class, bytes: u32) {
        let rate = self.path.measured_bps;
        if rate > 0 {
            self.due_us = self
                .due_us
                .max(now_us)
                .saturating_add((u64::from(bytes) * 8_000_000).div_ceil(rate));
        }
        if !class.bulk() {
            self.foreground += u64::from(bytes);
        }
        if !class.quic() {
            let sequence = self.next_sequence().expect("sealing sequence exhausted");
            self.sequence += 1;
            if self.slots > 0 {
                if self.history.len() == self.slots {
                    self.history.pop_front();
                }
                self.history.push_back(Sent {
                    sequence,
                    at_us: now_us,
                    track,
                    picture,
                    class,
                    bytes,
                });
            }
        }
    }

    pub fn lookup(&self, sequence: u64) -> Option<Sent> {
        let offset = sequence.checked_sub(self.history.front()?.sequence)?;
        self.history.get(usize::try_from(offset).ok()?).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, Class::*, Flight, Path, URGENT_RESERVE};

    fn path() -> Path {
        Path {
            measured_bps: 80_000_000,
            rtt_us: 2_000,
            variation_us: 500,
            ..Path::default()
        }
    }

    #[test]
    fn one_order_even_between_batches_and_on_the_way_back() {
        let mut b = Budget::new(4);
        b.feedback(0, path());
        let order = [
            Urgent, Input, Feedback, Sound, Metadata, Haptics, Resend, Picture, Parity, Answer,
            Usb, File,
        ];
        for (i, &class) in order.iter().enumerate() {
            assert_eq!(
                b.grant(0, 4_000, order[i..].iter().copied().rev())
                    .unwrap()
                    .class,
                class
            );
        }
        let bytes = b.grant(0, 4_000, [Picture, File]).unwrap().bytes;
        assert_eq!(bytes, 10_000);
        b.sent(0, 2, 1, Picture, bytes as u32);
        assert!(b.grant(0, 4_000, [Picture, File]).is_none());
        assert_eq!(b.grant(200, 4_000, [Picture]).unwrap().bytes, 2_000);
        assert_eq!(b.grant(999, 4_000, [Sound, File]).unwrap().class, Sound);
        assert_eq!(b.grant(1_000, 1_300, [File]).unwrap().bytes, 3_000);
    }

    #[test]
    fn old_turns_and_old_paths_cannot_alias_even_on_32_bit_targets() {
        let mut b = Budget::new(2);
        b.sequence = 1 << 33;
        b.sent(9, 3, 10, Picture, 1_200);
        b.sent(10, 0, 0, File, 800);
        b.sent(11, 0, 0, Input, 90);
        assert!(b.lookup(0).is_none());
        assert!(b.lookup(u64::MAX).is_none());
        assert_eq!(b.lookup(1 << 33).unwrap().track, 3);
        b.sent(12, 0, 0, Sound, 380);
        assert!(b.lookup(1 << 33).is_none());
        let next = b.next_sequence();
        b.reset(50);
        assert_eq!(next, b.next_sequence());
        assert!(b.lookup(next.unwrap() - 1).is_none());
        b.sequence = u64::MAX - 1;
        b.sent(51, 0, 0, Feedback, 100);
        assert!(b.next_sequence().is_none());
    }

    #[test]
    fn bulk_stops_and_recovers_without_using_the_urgent_reserve() {
        let mut b = Budget::new(0);
        let empty = Flight::default();
        for (at, report) in [
            (0, None),
            (
                1,
                Some(Path {
                    growing: true,
                    ..path()
                }),
            ),
            (
                2,
                Some(Path {
                    standing: true,
                    ..path()
                }),
            ),
            (3, Some(path())),
            (150_003, None),
            (160_000, Some(path())),
        ] {
            if let Some(p) = report {
                b.feedback(at, p);
            }
            let clear = at == 3 || at == 160_000;
            assert_eq!(b.window(at, File, empty).bytes > 0, clear);
            assert_eq!(b.grant(at, u64::MAX, [Usb]).is_some(), clear);
            assert!(b.window(at, Urgent, empty).writable >= URGENT_RESERVE);
        }
        let used = Flight {
            in_flight: b.window(160_000, Answer, empty).writable,
            queued: 0,
        };
        assert_eq!(b.window(160_000, Answer, used).writable, 0);
        assert_eq!(b.window(160_000, Urgent, used).writable, URGENT_RESERVE);
        b.feedback(
            160_000,
            Path {
                standing: true,
                ..path()
            },
        );
        assert_eq!(b.window(160_000, Urgent, used).writable, URGENT_RESERVE);
        b.feedback(160_000, path());
        b.sent(160_001, 0, 0, Sound, 500_000);
        b.sent(160_002, 0, 0, File, 150_000);
        b.feedback(210_000, path());
        assert_eq!(b.window(210_000, File, empty).bytes, 0);
    }
}
