//! Native egress, shared by the PC and Nightjar. One value per sending direction, under
//! the caller's send lock. A producer checks all ready heads, seals and sends at most one
//! grant, records it and releases the lock. Never sleep, encode or wait for a worker here.
//! Times are monotonic microseconds. All sizes and rates include transport overhead.

use std::collections::VecDeque;

/// In send order. Feedback includes gap reports. Sound includes the microphone.
/// Bulk acknowledgements and probes are Answers, on the bulk connection.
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
    /// Recently observed serialization speed (zero for no sample).
    pub delivery_bps: u64,
    /// On shared air both endpoints advertise their non-file demand.
    pub peer: Option<Air>,
    pub rtt_us: u64,
    pub growing: bool,
    pub standing: bool,
    /// A peak within the report, separate from a rise in the delay floor.
    pub burst: bool,
    /// A file would also need acknowledgements on a busy return path.
    pub return_busy: bool,
    /// Even a bulk ACK would have to enter a standing queue or stalled socket.
    pub return_blocked: bool,
    /// Peer has seen a stalled reader or a drop at its data socket on this path.
    pub reader_stalled: bool,
}

/// Advertised on shared air. The two sides use the lower speed estimate
/// and subtract both foreground rates before splitting the remainder.
#[derive(Clone, Copy, Debug, Default)]
pub struct Air {
    pub speed_bps: u64,
    pub used_bps: u64,
    pub queued: bool,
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
    /// Maximum number of datagrams, independent of byte length.
    pub packets: usize,
    pub class: Class,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Sent {
    generation: u64,
    pub sequence: u64,
    pub at_us: u64,
    pub track: u16,
    pub picture: u32,
    pub class: Class,
    pub bytes: u32,
}

const REPORT_US: u64 = 50_000;
const MTU: u64 = 1_500;
const RESERVE: u64 = 4 * MTU;
const MIN_BPS: u64 = 1_000_000;
const MAX_BPS: u64 = 2_000_000_000;
const MAX_WINDOW: u64 = 16 * 1024 * 1024;
const MAX_SLOTS: usize = 131_072;
const MAX_SOCKET: u64 = 4096;
const MAX_BULK: u64 = 16 * 1024;
const SHARED_TURN: u64 = 2 * MTU;
const DRAIN_US: u64 = 16_000;

// Conservative packet accounting as in abr_sim's Linux socket model. Every
// datagram, even a small ACK, can pin a whole page while the reader is away.
#[derive(Default)]
struct Socket {
    packets: usize,
    used: usize,
    sent: VecDeque<(u64, usize)>,
}

impl Socket {
    /// One entry per send, but each datagram still uses one receive slot.
    fn record(&mut self, now: u64, count: usize) {
        let count = count.min(self.packets);
        let mut excess = (self.used + count).saturating_sub(self.packets);
        self.used = (self.used + count).min(self.packets);
        while excess != 0 {
            let (_, oldest) = self.sent.front_mut().unwrap();
            if *oldest > excess {
                *oldest -= excess;
                break;
            }
            excess -= *oldest;
            self.sent.pop_front();
        }
        self.sent.push_back((now, count));
    }

    fn room(&mut self, now: u64, reserve: usize) -> usize {
        if self.packets == 0 {
            return 32;
        }
        while let Some(&(t, count)) = self.sent.front()
            && now.saturating_sub(t) >= DRAIN_US
        {
            self.used -= count;
            self.sent.pop_front();
        }
        // Keep one slot for a packet that reaches the socket a little
        // earlier than its predecessor one drain interval ago.
        self.packets.saturating_sub(
            self.used + reserve.min(self.packets / 2) + usize::from(self.packets > 1),
        )
    }
}

#[derive(Default)]
pub struct Budget {
    path: Path,
    speed: u64,
    report_us: Option<u64>,
    // Serialization debt only limits bulk. A picture comes with its own pacer.
    busy_until: u64,
    pictures: bool,
    data: Socket,
    split: bool,
    since_us: u64,
    foreground: u64,
    used_bps: u64,
    room_bps: u64,
    speeds: [(u64, u64, u64); 3],
    constrained: bool,
    bulk_due: u64,
    train_bytes: u64,
    usb_debt: Option<i64>,
    picture_since: Option<u64>,
    generation: u64,
    answer_since: Option<u64>,
    history: Box<[Option<Sent>]>,
    highest: u64,
}

impl Budget {
    /// Size the history locally for the feedback horizon (e.g. 131072 packets at
    /// 2 Gbit/s for 500 ms). Sealing numbers belong exclusively to the sealer.
    pub fn new(slots: usize) -> Self {
        Self {
            history: vec![
                None;
                if slots == 0 {
                    0
                } else {
                    slots.min(MAX_SLOTS).next_power_of_two()
                }
            ]
            .into_boxed_slice(),
            ..Self::default()
        }
    }

    /// The second socket, if present, isolates time-critical small datagrams
    /// from both pictures and files. Zero means no reported limit.
    pub fn receiver(&mut self, data_kib: u32, split: bool) {
        self.split = split;
        self.data.used = 0;
        self.data.sent.clear();
        let n = (u64::from(data_kib) * 2048 / 4400).min(MAX_SOCKET);
        self.data.packets = n.max(u64::from(data_kib != 0)) as usize;
    }

    pub fn reset(&mut self, now_us: u64) {
        self.data.used = 0;
        self.data.sent.clear();
        *self = Self {
            generation: self.generation.wrapping_add(1),
            since_us: now_us,
            pictures: self.pictures,
            data: std::mem::take(&mut self.data),
            split: self.split,
            history: std::mem::take(&mut self.history),
            highest: self.highest,
            ..Self::default()
        };
    }

    fn receiver_bps(&self) -> u64 {
        let n = self.data.packets as u64;
        if n == 0 {
            return u64::MAX;
        }
        // On a shared socket account for small packets already in the
        // window as well as the eight slots kept clear for a control burst and ACKs.
        let reserve = if self.split { 0 } else { 20.min(n / 2) };
        (n - reserve).saturating_mul(MTU).saturating_mul(8_000_000) / DRAIN_US
    }

    /// Advertise this to the opposite sender. On a shared socket an
    /// upload ACK can displace a picture even before the first stall report.
    pub fn ack_blocked(&self) -> bool {
        // Fall back to the path speed only until a foreground sample arrives.
        let bps = match self.used_bps {
            0 => self.path.measured_bps,
            used => used,
        };
        self.path.standing
            || (!self.split && (self.path.reader_stalled || bps > self.receiver_bps()))
    }

    /// A delayed ACK can reveal a growing queue before the next media report.
    /// The caller subtracts the receiver's delay before sending the ACK.
    pub fn bulk_delayed(&mut self, now_us: u64) {
        self.room_bps = 0;
        self.pause_bulk_until(now_us);
    }

    /// Let a short queue drain without saving up credit for a burst.
    /// A later report may lower the rate or stop bulk entirely.
    pub fn pause_bulk_until(&mut self, until_us: u64) {
        self.bulk_due = self.bulk_due.max(until_us);
    }

    /// Keep a bulk transmission below two milliseconds even on slow uplinks.
    pub fn file_datagram(&self, mtu: u64) -> u64 {
        mtu.min(MTU).min((self.speed / 5000).max(512))
    }

    /// Report only local pressure. Echoing the peer's signal back would
    /// keep both directions at the minimum indefinitely.
    pub fn constrained(&self) -> bool {
        self.constrained
    }

    pub fn air(&self, now_us: u64) -> Air {
        Air {
            speed_bps: self.speed,
            used_bps: self.used_bps,
            queued: !self.clear(now_us),
        }
    }

    /// Only call for fresh feedback matched to this path (or a completed speed check).
    pub fn feedback(&mut self, now_us: u64, path: Path) {
        self.feedback_with_bulk(now_us, path, 0);
    }

    /// The caller can supply a rate earned from clean, acknowledged bulk
    /// deliveries. Do not apply a second additive ramp to these same bytes.
    /// All gates, the socket cap and the foreground reserve still apply.
    pub fn feedback_with_bulk(&mut self, now_us: u64, mut path: Path, earned_bps: u64) {
        path.measured_bps = path.measured_bps.min(MAX_BPS);
        path.rtt_us = path.rtt_us.min(2_000_000);
        // Spacing of isolated input and ACK packets measures the sender, not the link.
        let train = std::mem::take(&mut self.train_bytes) >= 2 * MTU;
        path.delivery_bps = path.delivery_bps.min(path.measured_bps);
        self.speed = if train && path.delivery_bps > 0 {
            path.delivery_bps
        } else {
            path.measured_bps
        };
        if let Some(peer) = &mut path.peer {
            peer.speed_bps = peer.speed_bps.min(MAX_BPS);
            peer.used_bps = peer.used_bps.min(MAX_BPS);
        }
        if self.report_us.is_some_and(|last| now_us < last) {
            self.speeds = [(0, 0, 0); 3];
        }
        let interval = self
            .report_us
            .map_or(REPORT_US, |last| now_us.saturating_sub(last));
        self.path = path;
        self.report_us = Some(now_us);
        let elapsed = now_us.saturating_sub(self.since_us);
        if elapsed >= REPORT_US {
            let used = self.foreground.saturating_mul(8_000_000) / elapsed;
            self.used_bps = if self.used_bps == 0 {
                used
            } else {
                (3 * self.used_bps + used) / 4
            };
            self.since_us = now_us;
            self.foreground = 0;
        }
        // Keep only the last three seconds of packet trains.
        let second = now_us / 1_000_000;
        let sample = path.delivery_bps;
        if train && sample != 0 {
            let bin = &mut self.speeds[(second % 3) as usize];
            if bin.0 != second || bin.1 == 0 {
                *bin = (second, sample, sample);
            }
            bin.1 = bin.1.min(sample);
            bin.2 = bin.2.max(sample);
        }
        let (low, high) = self
            .speeds
            .iter()
            .filter(|&&(s, bps, _)| s <= second && second - s <= 2 && bps != 0)
            .fold((u64::MAX, 0), |(lo, hi), &(_, a, b)| (lo.min(a), hi.max(b)));
        // Picture trains are steadier than bursts of uploads.
        let margin = if self.pictures { high / 20 } else { high / 2 };
        let was_constrained = self.constrained;
        self.constrained =
            path.standing || path.growing || path.burst || (train && high - margin > low);
        if !self.drained(now_us) || path.peer.is_some_and(|p| p.queued) {
            self.room_bps = 0;
            return;
        }
        let speed = self
            .speed
            .min(low)
            .min(path.peer.map_or(u64::MAX, |p| p.speed_bps));
        // Keep 5% headroom for stale measurements and packet rounding.
        let recovered = speed.min(self.receiver_bps());
        let speed = (speed - speed / 20).min(recovered);
        let spare = speed
            .saturating_sub(self.used_bps)
            .saturating_sub(path.peer.map_or(0, |p| p.used_bps));
        let sides = 1 + u64::from(path.peer.is_some());
        let share = spare / sides;
        // Probe only below both the measured speed and the receive limit.
        let current = self.speed.min(self.receiver_bps());
        if path.peer.is_none()
            && current > self.used_bps
            && (share == 0 || self.constrained || path.return_busy)
        {
            self.room_bps = (MTU * 8 * 4).min(current - self.used_bps);
            return;
        }
        // Leave a trickle with a full additive step.
        let ramp = if was_constrained { recovered } else { speed };
        let increment = ramp.saturating_mul(interval.min(REPORT_US)) / 4_000_000;
        let earned = if path.peer.is_none() && !self.constrained && !path.return_busy {
            earned_bps
        } else {
            0
        };
        self.room_bps = share.min(self.room_bps.saturating_add(increment.max(1)).max(earned));
    }

    pub fn clear(&self, now_us: u64) -> bool {
        self.drained(now_us) && !self.path.burst
    }

    fn drained(&self, now_us: u64) -> bool {
        self.report_us
            .is_some_and(|t| now_us.saturating_sub(t) < 3 * REPORT_US)
            && !self.path.reader_stalled
            && !self.path.return_blocked
            && !self.path.standing
            && !self.path.growing
            && (self.path.peer.is_none() || !self.path.burst)
            && self.path.measured_bps > 0
    }

    /// Include primary urgent and answer flight together. On bulk, count data for
    /// Usb/File and only probes for Answer. ACKs need a grant but no window credit.
    pub fn window(&self, now_us: u64, class: Class, flight: Flight) -> Window {
        let room = if self.drained(now_us) {
            self.room_bps
        } else {
            0
        };
        let bdp = room * (self.path.rtt_us + REPORT_US) / 8_000_000;
        let (bytes, limit) = if class.bulk() {
            let bulk = if room > 0 {
                bdp.clamp(MTU, MAX_WINDOW)
            } else {
                0
            };
            (bulk, bulk)
        } else {
            let answers = bdp.clamp(RESERVE, 16 * MTU);
            let held = flight.in_flight.saturating_add(flight.queued).min(16 * MTU);
            let first = answers.max(held) + RESERVE;
            let limit = if class == Class::Urgent {
                first
            } else {
                answers
            };
            (first, limit)
        };
        Window {
            bytes,
            writable: limit
                .saturating_sub(flight.in_flight)
                .min(32 * 1024)
                .saturating_sub(flight.queued),
        }
    }

    /// Present QUIC work allowed by its window, and at most one already
    /// paced picture batch per track. A due batch takes the first turn after
    /// waiting 1 ms. The controller still caps each batch. Suppress bulk while a
    /// picture is pending and supply the next capture or input deadline.
    pub fn grant(
        &mut self,
        now_us: u64,
        next_foreground_us: u64,
        ready: impl IntoIterator<Item = Class>,
    ) -> Option<Grant> {
        use Class::*;
        let mut best = None;
        let (mut file, mut answer, mut picture) = (false, false, None);
        for head in ready {
            file |= head == File;
            answer |= head == Answer;
            if matches!(head, Picture | Parity) {
                picture = Some(head.min(picture.unwrap_or(head)));
            }
            best = Some(head.min(best.unwrap_or(head)));
        }
        let overdue = |start: &mut Option<u64>, ready: bool, limit| {
            if !ready {
                *start = None;
                return false;
            }
            now_us.saturating_sub(*start.get_or_insert(now_us)) >= limit
        };
        let serve_answer = overdue(&mut self.answer_since, answer, 8_000);
        let serve_picture = overdue(&mut self.picture_since, picture.is_some(), 1_000);
        let mut class = best?;
        if serve_picture {
            class = picture?;
        } else if serve_answer && class > Sound {
            class = Answer;
        }
        if Some(class) == picture {
            self.picture_since = None;
        }
        if class == Answer {
            self.answer_since = None;
        }
        let both = class == Usb && file;
        if both && self.usb_debt.unwrap_or(0) > 0 {
            class = File;
        }
        if !class.bulk() {
            // The producer has bounded a due picture batch. Other heads
            // get just one packet before we check for urgent work again.
            let batch = matches!(class, Class::Picture | Class::Parity);
            return Some(Grant {
                class,
                bytes: if batch { 64 * MTU } else { 2 * MTU },
                packets: if batch { 64 } else { 1 },
            });
        }
        if !self.drained(now_us) || self.room_bps == 0 || self.bulk_due > now_us {
            return None;
        }
        let reserve = if self.split { 0 } else { 8 };
        let packets = self.data.room(now_us, reserve).min(32);
        if packets == 0 {
            return None;
        }
        let start = now_us.max(self.busy_until);
        let until = match next_foreground_us {
            at if at > now_us => at.saturating_sub(start),
            _ => u64::MAX,
        };
        let span = 1_000u64.saturating_sub(start - now_us).min(until);
        let rate = self.speed.min(self.receiver_bps()).max(MIN_BPS);
        let mut bytes = rate.saturating_mul(span) / 8_000_000;
        if start == now_us {
            bytes = bytes.max(MTU.min(rate.saturating_mul(until) / 8_000_000));
        }
        self.usb_debt = both.then_some(self.usb_debt.unwrap_or(0));
        let limit = if both { SHARED_TURN } else { MAX_BULK };
        (bytes > 0).then_some(Grant {
            class,
            bytes: bytes.min(limit),
            packets,
        })
    }

    fn charge(&mut self, now: u64, class: Class, wire: u32, count: usize) {
        let bytes = wire.saturating_mul(count as u32);
        let socket = &mut self.data;
        let picture = matches!(class, Class::Picture | Class::Parity | Class::Resend);
        self.pictures |= picture;
        if picture || class.bulk() {
            self.train_bytes = self.train_bytes.saturating_add(u64::from(bytes));
        }
        if socket.packets != 0 && (!self.split || picture || class.bulk()) {
            // Foreground may run without a file grant for the entire session.
            // Only the newest bufferful can affect the next room calculation.
            socket.record(now, count);
        }
        let bits = u64::from(wire) * 8_000_000;
        let rate = if class.bulk() {
            // Save at most one frame of unused file credit for the next gap.
            self.bulk_due = self
                .bulk_due
                .max(now.saturating_sub(DRAIN_US))
                .saturating_add(bits.div_ceil(self.room_bps.max(1)))
                .min(now.saturating_add(250_000));
            if let Some(debt) = &mut self.usb_debt {
                let sign = if class == Class::Usb { 1 } else { -1 };
                *debt = (*debt + sign * i64::from(bytes))
                    .clamp(-(SHARED_TURN as i64), SHARED_TURN as i64);
            }
            self.speed.min(self.receiver_bps()).max(MIN_BPS)
        } else {
            self.foreground = self.foreground.saturating_add(u64::from(bytes));
            self.speed.max(MIN_BPS)
        };
        self.busy_until = self
            .busy_until
            .max(now)
            .saturating_add(bits.div_ceil(rate).saturating_mul(count as u64))
            .min(now.saturating_add(MTU * 8_000_000 / MIN_BPS));
    }

    pub fn quic_sent(&mut self, now: u64, class: Class, bytes: u32) {
        debug_assert!(class.quic());
        self.charge(now, class, bytes, 1);
    }

    /// Supply Sealer::seal or Batch::seal (including preclaimed runs). Never
    /// infer a nonce from send order. A failed send after this call stays lost.
    pub fn media<E>(
        &mut self,
        now: u64,
        track: u16,
        picture: u32,
        class: Class,
        bytes: u32,
        seal: impl FnOnce() -> Result<u64, E>,
    ) -> Result<u64, E> {
        debug_assert!(!class.quic());
        let sequence = seal()?;
        self.charge(now, class, bytes, 1);
        self.remember(now, track, picture, class, bytes, sequence);
        Ok(sequence)
    }

    /// Data and parity share a single paced UDP send. Record the actual seal
    /// result for every shard, including a partial run if the sealer stops.
    pub fn picture_batch<E>(
        &mut self,
        now: u64,
        track: u16,
        picture: u32,
        wire: u32,
        packets: impl IntoIterator<Item = Result<(Class, u64), E>>,
    ) -> Result<(), E> {
        let mut count = 0;
        for result in packets {
            let (class, sequence) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    if count != 0 {
                        self.charge(now, Class::Picture, wire, count);
                    }
                    return Err(error);
                }
            };
            debug_assert!(matches!(class, Class::Picture | Class::Parity));
            self.remember(now, track, picture, class, wire, sequence);
            count += 1;
        }
        if count != 0 {
            self.charge(now, Class::Picture, wire, count);
        }
        Ok(())
    }

    #[inline]
    fn remember(
        &mut self,
        now: u64,
        track: u16,
        picture: u32,
        class: Class,
        bytes: u32,
        sequence: u64,
    ) {
        self.highest = self.highest.max(sequence);
        if self.recent(sequence) {
            let slot = (sequence as usize) & (self.history.len() - 1);
            self.history[slot] = Some(Sent {
                generation: self.generation,
                sequence,
                at_us: now,
                track,
                picture,
                class,
                bytes,
            });
        }
    }

    fn recent(&self, sequence: u64) -> bool {
        self.highest
            .checked_sub(sequence)
            .is_some_and(|gap| gap < self.history.len() as u64)
    }

    pub fn lookup(&self, sequence: u64) -> Option<Sent> {
        let slots = self.history.len();
        if !self.recent(sequence) {
            return None;
        }
        self.history[(sequence as usize) & (slots - 1)]
            .filter(|s| s.sequence == sequence && s.generation == self.generation)
    }
}
#[cfg(test)]
mod tests {
    use super::{Budget, Class::*, Flight, Path, RESERVE};

    fn path() -> Path {
        Path {
            measured_bps: 80_000_000,
            rtt_us: 2_000,
            ..Path::default()
        }
    }

    #[test]
    fn acknowledged_file_rate_respects_foreground_socket_and_queue_limits() {
        let mut b = Budget::default();
        b.quic_sent(0, Urgent, 50_000);
        b.feedback_with_bulk(50_000, path(), u64::MAX);
        assert_eq!(b.room_bps, 76_000_000 - 8_000_000);
        b.receiver(64, false);
        b.feedback_with_bulk(100_000, path(), u64::MAX);
        assert!(b.room_bps <= b.receiver_bps());
        b.feedback_with_bulk(
            150_000,
            Path {
                standing: true,
                ..path()
            },
            u64::MAX,
        );
        assert_eq!(b.window(150_000, File, Flight::default()).writable, 0);
        b.feedback_with_bulk(200_000, path(), u64::MAX);
        assert_eq!(b.window(400_000, File, Flight::default()).writable, 0);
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
        b.media(0, 2, 1, Picture, 10_000, || Ok::<_, ()>(1))
            .unwrap();
        assert!(b.grant(0, 4_000, [File]).is_none());
        assert_eq!(b.grant(0, 4_000, [Picture, File]).unwrap().class, Picture);
        assert_eq!(b.grant(999, 4_000, [Sound, File]).unwrap().class, Sound);
        assert_eq!(b.grant(1_000, 1_300, [File]).unwrap().bytes, 3_000);
    }

    #[test]
    fn old_turns_and_old_paths_cannot_alias_even_on_32_bit_targets() {
        let mut b = Budget::new(2);
        let mut seal = |at, number, class| {
            b.media(at, 3, 10, class, 1_200, || Ok::<_, ()>(number))
                .unwrap();
        };
        let n = 1 << 33;
        seal(9, n + 1, Picture);
        seal(11, n, Input);
        assert!(b.lookup(0).is_none());
        assert!(b.lookup(u64::MAX).is_none());
        assert_eq!(b.lookup(n).unwrap().class, Input);
        assert_eq!(b.lookup(n + 1).unwrap().track, 3);
        b.media(12, 0, 0, Sound, 380, || Ok::<_, ()>(n + 2))
            .unwrap();
        assert!(b.lookup(n).is_none());
        assert!(b.media(13, 0, 0, Sound, 380, || Err(())).is_err());
        assert!(b.lookup(n + 3).is_none());
        b.reset(50);
        assert!(b.lookup(n + 2).is_none());
    }

    #[test]
    fn slow_links_require_a_gap_but_a_missed_capture_does_not_block_files() {
        for rate in [5_000_000, 10_000_000] {
            let mut b = Budget::new(0);
            b.feedback(
                0,
                Path {
                    measured_bps: rate,
                    ..path()
                },
            );
            assert!(b.grant(0, 500, [File]).unwrap().bytes < 1474);
            assert!(b.grant(100, 4_000, [File]).unwrap().bytes >= 1474);
            assert!(b.grant(100, 50, [File]).unwrap().bytes >= 1474);
        }
    }

    #[test]
    fn always_ready_usb_cannot_consume_the_file_share() {
        let mut b = Budget::new(0);
        b.feedback(0, path());
        let both = [Usb, File];
        let first = b.grant(100, u64::MAX, both).unwrap();
        assert_eq!(first.class, Usb);
        b.quic_sent(100, Usb, 512);
        b.feedback(50_000, path());
        assert_eq!(b.grant(50_000, u64::MAX, both).unwrap().class, File);
        let (mut usb, mut files) = (512, 0);
        for now in (50_000..150_000).step_by(1000) {
            if let Some(grant) = b.grant(now, u64::MAX, both) {
                let bytes = if grant.class == Usb { 512 } else { 1474 };
                if grant.bytes >= bytes {
                    b.quic_sent(now, grant.class, bytes as u32);
                    if grant.class == Usb {
                        usb += bytes;
                    } else {
                        files += bytes;
                    }
                }
            }
        }
        assert!(
            usb > 512 && files > 0 && usb.abs_diff(files) <= super::MTU,
            "{usb}/{files}"
        );
    }

    #[test]
    fn unmeasured_paths_and_bulk_debt_never_repace_a_due_picture() {
        let mut b = Budget::new(0);
        for at in [0, 50_000] {
            b.reset(at);
            assert!(b.grant(at, 0, [File]).is_none());
            b.media(at, 0, 1, Picture, 1474, || Ok::<_, ()>(at))
                .unwrap();
            assert_eq!(b.grant(at, 0, [File, Picture]).unwrap().class, Picture);
            b.feedback(at, path());
            assert!(b.grant(at + 12_000, 0, [File]).is_some());
        }
    }

    #[test]
    fn buffers_count_control_packets_and_respect_the_second_socket() {
        for split in [true, false] {
            let mut b = Budget::new(0);
            b.feedback(0, path());
            b.receiver(256, split);
            let grant = b.grant(0, 0, [File]).unwrap();
            let capacity = if split { 118 } else { 110 };
            assert_eq!(grant.packets, 32);
            assert_eq!(b.data.room(0, if split { 0 } else { 8 }), capacity);
            for i in 0..capacity {
                b.quic_sent(i as u64, File, 500);
            }
            assert!(b.grant(14_000, 0, [File]).is_none());
            assert!(b.grant(14_000, 0, [Picture]).is_some());
            b.feedback(
                14_000,
                Path {
                    reader_stalled: true,
                    ..path()
                },
            );
            assert!(b.grant(14_000, 0, [Picture]).is_some());
            assert!(b.grant(14_000, 0, [Sound]).is_some());
            assert!(b.grant(17_000, 0, [Picture]).is_some());
        }
    }

    #[test]
    fn a_drained_burst_allows_progress_while_a_rising_floor_stops_bulk() {
        let mut b = Budget::new(0);
        let busy = Path {
            burst: true,
            ..path()
        };
        b.feedback(0, busy);
        assert!(!b.clear(0));
        assert_eq!(b.window(0, File, Flight::default()).writable, super::MTU);
        assert!(b.grant(0, 0, [File]).is_some());
        b.quic_sent(0, File, 1500);
        b.feedback(
            50_000,
            Path {
                growing: true,
                ..busy
            },
        );
        assert_eq!(b.window(50_000, File, Flight::default()).bytes, 0);
        b.feedback(100_000, busy);
        assert!(b.grant(100_000, 0, [File]).is_none());
        assert!(b.grant(250_000, 0, [File]).is_none());
        b.feedback(250_000, busy);
        assert!(b.grant(250_000, 0, [File]).is_some());
    }

    #[test]
    fn return_pressure_limits_files_without_echoing_or_changing_picture_pace() {
        let mut b = Budget::new(0);
        let busy = Path {
            return_busy: true,
            ..path()
        };
        b.feedback(0, busy);
        assert!(!b.constrained());
        assert!(b.grant(0, 0, [Picture]).is_some());
        assert_eq!(b.window(0, File, Flight::default()).writable, super::MTU);
        b.feedback(50_000, path());
        assert!(b.window(50_000, File, Flight::default()).writable > super::MTU);
    }

    #[test]
    fn upload_acks_need_room_in_a_shared_buffer() {
        let mut b = Budget::default();
        b.receiver(256, false);
        b.feedback(0, path());
        assert!(b.ack_blocked());
        b.receiver(256, true);
        assert!(!b.ack_blocked());
        b.receiver(256, false);
        b.media(0, 0, 1, Picture, 1_474, || Ok::<_, ()>(1)).unwrap();
        b.feedback(50_000, path());
        assert!(!b.ack_blocked());
    }

    #[test]
    fn no_bulk_when_data_or_ack_would_enter_a_stalled_socket() {
        for pressure in [
            Path {
                reader_stalled: true,
                ..path()
            },
            Path {
                return_blocked: true,
                ..path()
            },
        ] {
            let mut b = Budget::default();
            b.feedback(0, pressure);
            assert_eq!(b.window(0, File, Flight::default()).bytes, 0);
            assert!(b.grant(0, 0, [File]).is_none());
            assert_eq!(b.grant(0, 0, [File, Picture]).unwrap().class, Picture);
            b.feedback(50_000, path());
            assert!(b.grant(50_000, 0, [File]).is_some());
        }
    }

    #[test]
    fn a_slow_train_limits_file_room_but_not_picture_speed() {
        let mut b = Budget::new(0);
        let speed = |delivery_bps| Path {
            delivery_bps,
            ..path()
        };
        b.quic_sent(0, File, 4_000);
        b.feedback(0, speed(1_000_000));
        for n in 1..60 {
            b.feedback(n * 50_000, speed(80_000_000));
            assert!(b.room_bps <= 1_000_000);
            assert!(b.grant(n * 50_000, 0, [Picture]).is_some());
        }
        b.feedback(3_000_000, speed(80_000_000));
        assert!(b.room_bps > 1_000_000);
    }

    #[test]
    fn answer_and_bulk_probes_cannot_wait_behind_a_permanent_picture_backlog() {
        let mut b = Budget::new(0);
        let pending = [Answer, Picture, File];
        assert_eq!(b.grant(0, 0, pending).unwrap().class, Picture);
        for at in [8_000, 16_000, 24_000] {
            let grant = b.grant(at, 0, pending).unwrap();
            assert_eq!((grant.class, grant.packets), (Answer, 1));
            b.quic_sent(at, Answer, 1200);
            assert_eq!(b.grant(at, 0, pending).unwrap().class, Picture);
            assert_eq!(b.grant(at + 10, 0, [Answer, Urgent]).unwrap().class, Urgent);
        }
        assert!(b.grant(24_030, 0, [File]).is_none());
    }

    #[test]
    fn a_foreign_queue_takes_file_credit_but_never_the_picture_pace() {
        let mut b = Budget::new(0);
        b.feedback(0, path());
        let initial = b.window(0, File, Flight::default()).writable;
        b.feedback(50_000, path());
        assert!(b.window(50_000, File, Flight::default()).writable > initial);
        b.pause_bulk_until(54_000);
        b.pause_bulk_until(53_000);
        assert!(b.grant(53_999, 0, [File]).is_none());
        assert!(b.grant(53_999, 0, [Picture]).is_some());
        assert!(b.grant(54_000, 0, [File]).is_some());
        b.bulk_delayed(55_000);
        assert!(b.grant(55_000, 0, [File]).is_none());
        assert!(b.grant(0, 0, [Picture]).is_some());
        b.feedback(
            100_000,
            Path {
                peer: Some(super::Air {
                    speed_bps: path().measured_bps,
                    used_bps: path().measured_bps,
                    queued: false,
                }),
                ..path()
            },
        );
        assert!(b.grant(100_000, 0, [File]).is_none());
        assert!(b.grant(0, 0, [Picture]).is_some());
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
            assert!(b.window(at, Answer, empty).writable >= RESERVE);
            let clear = at == 3 || at == 160_000;
            assert_eq!(b.window(at, File, empty).bytes > 0, clear);
            assert_eq!(b.grant(at, u64::MAX, [Usb]).is_some(), clear);
            assert!(b.window(at, Urgent, empty).writable >= RESERVE);
        }
        let used = Flight {
            in_flight: b.window(160_000, Answer, empty).writable,
            queued: 0,
        };
        assert_eq!(b.window(160_000, Answer, used).writable, 0);
        assert_eq!(b.window(160_000, Urgent, used).writable, RESERVE);
        b.feedback(
            160_000,
            Path {
                standing: true,
                ..path()
            },
        );
        assert_eq!(b.window(160_000, Urgent, used).writable, RESERVE);
        b.feedback(160_000, path());
        b.media(160_001, 0, 0, Sound, 2_000_000, || Ok::<_, ()>(0))
            .unwrap();
        b.quic_sent(160_002, File, 150_000);
        b.feedback(210_000, path());
        assert_eq!(b.window(210_000, File, empty).bytes, 0);
    }

    #[test]
    fn picture_batch_preserves_per_packet_history_and_file_allowance() {
        let mut batch = Budget::new(19);
        let mut singles = Budget::new(32);
        for b in [&mut batch, &mut singles] {
            b.receiver(64, true);
            b.feedback(0, path());
        }
        let packets = (0..24).map(|i| (if i < 20 { Picture } else { Parity }, 100 + i));
        for at in [1, 2001] {
            batch
                .picture_batch(at, 3, 5, 1242, packets.clone().map(Ok::<_, ()>))
                .unwrap();
            for (class, sequence) in packets.clone() {
                singles
                    .media(at, 3, 5, class, 1242, || Ok::<_, ()>(sequence))
                    .unwrap();
                let sent = batch.lookup(sequence).unwrap();
                assert_eq!(
                    (sent.class, sent.picture, sent.bytes, sent.at_us),
                    (class, 5, 1242, at)
                );
            }
            assert_eq!(singles.busy_until, batch.busy_until);
            assert_eq!(singles.foreground, batch.foreground);
            assert_eq!(singles.train_bytes, batch.train_bytes);
        }
        for now in [2002, super::DRAIN_US + 1, super::DRAIN_US + 2001] {
            assert_eq!(singles.data.room(now, 0), batch.data.room(now, 0));
        }
    }

    #[test]
    fn bounded_windows_and_turns_at_extreme_inputs() {
        let mut b = Budget::new(usize::MAX);
        assert_eq!(b.history.len(), super::MAX_SLOTS);
        b.receiver(u32::MAX, false);
        assert_eq!(b.data.packets, super::MAX_SOCKET as usize);
        for at in 0..10_000 {
            b.media(at, u16::MAX, u32::MAX, Picture, u32::MAX, || {
                Ok::<_, ()>(at)
            })
            .unwrap();
        }
        assert_eq!(b.data.sent.len(), b.data.packets);
        let before = b.generation;
        b.reset(10_000);
        assert_ne!(before, b.generation);
        assert!(b.history[9000].is_some() && b.lookup(9000).is_none());
        let huge = Path {
            measured_bps: u64::MAX,
            delivery_bps: u64::MAX,
            rtt_us: u64::MAX,
            ..path()
        };
        for i in 1..=4 {
            b.quic_sent(i * 50_000, File, u32::MAX);
            b.feedback(i * 50_000, huge);
        }
        assert_eq!(
            (b.path.measured_bps, b.path.delivery_bps, b.path.rtt_us),
            (super::MAX_BPS, super::MAX_BPS, 2_000_000)
        );
        let at = 500_000;
        b.feedback(at, huge);
        let window = b.window(at, File, Flight::default());
        assert_eq!(window.bytes, super::MAX_WINDOW);
        let full = Flight {
            in_flight: u64::MAX,
            queued: u64::MAX,
        };
        assert_eq!(b.window(at, File, full).writable, 0);
        b.feedback(at, huge);
        let grant = b.grant(at, u64::MAX, [File]).unwrap();
        assert!(grant.bytes <= super::MAX_BULK && grant.packets <= 32);
        for class in [Picture, Parity, Resend, Answer, Input, Usb] {
            let grant = b.grant(at, u64::MAX, [class]).unwrap();
            assert!(grant.bytes <= 64 * super::MTU && grant.packets <= 64);
        }
    }

    #[test]
    fn a_fast_delivery_report_never_borrows_a_full_socket_or_link() {
        for (kib, measured_bps) in [(0, 10_000_000), (16, 150_000_000)] {
            let mut b = Budget::default();
            b.receiver(kib, false);
            b.media(0, 1, 1, Picture, 100_000, || Ok::<_, ()>(1))
                .unwrap();
            b.feedback(
                50_000,
                Path {
                    measured_bps,
                    delivery_bps: u64::MAX,
                    ..path()
                },
            );
            assert_eq!(b.window(50_000, File, Flight::default()).bytes, 0);
            assert!(b.grant(50_000, 0, [File]).is_none());
        }
    }

    #[test]
    fn ignored_sparse_and_future_samples_cannot_throttle_a_clear_path() {
        let mut b = Budget::default();
        for n in 0..8 {
            let at = n * 50_000;
            b.quic_sent(at, Answer, 100);
            b.feedback(
                at,
                Path {
                    delivery_bps: if n % 2 == 0 { 80_000_000 } else { 1_000_000 },
                    ..path()
                },
            );
            assert!(!b.constrained());
        }
        b.quic_sent(3_000_000, File, 4000);
        b.feedback(
            3_000_000,
            Path {
                delivery_bps: 1_000_000,
                ..path()
            },
        );
        b.quic_sent(2_000_000, File, 4000);
        b.feedback(
            2_000_000,
            Path {
                delivery_bps: 80_000_000,
                ..path()
            },
        );
        assert!(!b.constrained());
        b.quic_sent(3_000_000, File, 4000);
        b.feedback(
            3_000_000,
            Path {
                delivery_bps: 80_000_000,
                ..path()
            },
        );
        assert!(!b.constrained());
    }

    #[test]
    fn every_priority_flood_yields_a_picture_turn_after_one_millisecond() {
        for high in [Urgent, Input, Feedback, Sound, Metadata, Haptics, Resend] {
            for low in [Picture, Parity] {
                let mut b = Budget::default();
                for now in [0, 2_000, 4_000] {
                    let heads = [low, high, Answer, File];
                    assert_eq!(b.grant(now, 0, heads).unwrap().class, high);
                    assert_eq!(b.grant(now + 999, 0, heads).unwrap().class, high);
                    assert_eq!(b.grant(now + 1_000, 0, heads).unwrap().class, low);
                }
            }
        }
    }
}
