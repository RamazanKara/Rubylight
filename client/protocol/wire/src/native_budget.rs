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
    pub variation_us: u64,
    pub growing: bool,
    pub standing: bool,
    /// A peak within the report, separate from a rise in the delay floor.
    pub burst: bool,
    /// A file would also need acknowledgements on a busy return path.
    pub return_busy: bool,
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
const DRAIN_US: u64 = 16_000;

// Conservative packet accounting as in abr_sim's Linux socket model. Every
// datagram, even a small ACK, can pin a whole page while the reader is away.
#[derive(Default)]
struct Socket {
    kib: u32,
    packets: usize,
    sent: VecDeque<u64>,
}

impl Socket {
    fn new(kib: u32) -> Self {
        Self {
            kib,
            packets: if kib == 0 {
                0
            } else {
                (u64::from(kib) * 2048 / 4400).max(1) as usize
            },
            sent: VecDeque::new(),
        }
    }

    fn room(&mut self, now: u64, reserve: usize) -> usize {
        if self.packets == 0 {
            return usize::MAX;
        }
        while self
            .sent
            .front()
            .is_some_and(|&t| now.saturating_sub(t) >= DRAIN_US)
        {
            self.sent.pop_front();
        }
        // Keep one slot for a packet that reaches the socket a little
        // earlier than its predecessor one drain interval ago.
        self.packets.saturating_sub(
            self.sent.len() + reserve.min(self.packets / 2) + usize::from(self.packets > 1),
        )
    }
}

pub struct Budget {
    path: Path,
    report_us: Option<u64>,
    due_us: u64,
    pace_bps: u64,
    safe_bps: u64,
    sockets: [Socket; 2],
    split: bool,
    since_us: u64,
    foreground: u64,
    used_bps: u64,
    room_bps: u64,
    speeds: [(u64, u64, u64); 3],
    constrained: bool,
    bulk_due: u64,
    usb_debt: u64,
    answer_since: Option<u64>,
    history: Box<[Option<Sent>]>,
    highest: u64,
}

impl Budget {
    /// Size the history locally for the feedback horizon (e.g. 131072 packets at
    /// 2 Gbit/s for 500 ms). Sealing numbers belong exclusively to the sealer.
    pub fn new(slots: usize) -> Self {
        Self {
            path: Path::default(),
            report_us: None,
            due_us: 0,
            pace_bps: u64::MAX,
            safe_bps: 5_000_000,
            sockets: Default::default(),
            split: false,
            since_us: 0,
            foreground: 0,
            used_bps: 0,
            room_bps: 0,
            speeds: [(0, 0, 0); 3],
            constrained: false,
            bulk_due: 0,
            usb_debt: 0,
            answer_since: None,
            history: vec![None; slots].into_boxed_slice(),
            highest: 0,
        }
    }

    /// The second socket, if present, isolates time-critical small datagrams
    /// from both pictures and files. Zero means no reported limit.
    pub fn receiver(&mut self, data_kib: u32, control_kib: Option<u32>) {
        self.split = control_kib.is_some();
        self.sockets = [Socket::new(data_kib), Socket::new(control_kib.unwrap_or(0))];
    }

    pub fn data_kib(&self) -> u32 {
        self.sockets[0].kib
    }

    fn socket(&self, class: Class) -> usize {
        usize::from(self.split && (class < Class::Resend || class == Class::Answer))
    }

    pub fn reset(&mut self, now_us: u64) {
        self.safe_bps = self.pace();
        self.path = Path::default();
        self.report_us = None;
        self.due_us = now_us;
        self.since_us = now_us;
        self.foreground = 0;
        self.speeds.fill((0, 0, 0));
        self.constrained = false;
        self.used_bps = 0;
        self.room_bps = 0;
        self.bulk_due = now_us;
        self.usb_debt = 0;
        self.answer_since = None;
        self.history.fill(None);
        for socket in &mut self.sockets {
            socket.sent.clear();
        }
    }

    pub fn set_pace(&mut self, bps: u64) {
        self.pace_bps = bps.max(MIN_BPS);
    }

    pub fn pace(&self) -> u64 {
        let bound = if self.path.measured_bps == 0 {
            self.safe_bps
        } else {
            self.path.measured_bps
        };
        bound.min(self.pace_bps).max(MIN_BPS)
    }

    /// Sustained full-size data rate while leaving room for control traffic.
    pub fn receiver_bps(&self, datagram: u64) -> u64 {
        self.picture_bps(datagram, 0)
    }

    /// Probe only the target. Grants still reserve the control burst
    /// and charge every actual datagram against the 16 ms window.
    pub fn picture_bps(&self, datagram: u64, clean_reports: u8) -> u64 {
        let n = self.sockets[0].packets as u64;
        if n == 0 {
            return u64::MAX;
        }
        // On a shared socket account for small packets already in the
        // window as well as the eight slots kept clear for a control burst and ACKs.
        let reserve = if self.split { 0 } else { 20.min(n / 2) };
        (n - reserve.saturating_sub(u64::from(clean_reports)))
            .saturating_mul(datagram)
            .saturating_mul(8_000_000)
            / DRAIN_US
    }

    /// A delayed ACK can reveal a growing queue before the next media report.
    /// The caller subtracts the receiver's delay before sending the ACK.
    pub fn bulk_delayed(&mut self, now_us: u64) {
        self.room_bps = 0;
        self.bulk_due = self.bulk_due.max(now_us);
    }

    /// Keep a bulk transmission below two milliseconds even on slow uplinks.
    pub fn file_datagram(&self, mtu: u64) -> u64 {
        mtu.min((self.bulk_speed() / 5000).max(512))
    }

    /// Report only local pressure. Echoing the peer's signal back would
    /// keep both directions at the minimum indefinitely.
    pub fn constrained(&self) -> bool {
        self.constrained
    }

    pub fn air(&self, now_us: u64) -> Air {
        Air {
            speed_bps: self.bulk_speed(),
            used_bps: self.used_bps,
            queued: !self.clear(now_us),
        }
    }

    // The speed check bounds subsequent dispersion estimates.
    fn bulk_speed(&self) -> u64 {
        match self.path.delivery_bps {
            0 => self.path.measured_bps,
            bps => self.path.measured_bps.min(bps),
        }
    }

    /// Only call for fresh feedback matched to this path (or a completed speed check).
    pub fn feedback(&mut self, now_us: u64, path: Path) {
        let interval = self
            .report_us
            .map_or(REPORT_US, |last| now_us.saturating_sub(last));
        if path.reader_stalled && !self.path.reader_stalled {
            // Foreground demand before the receiver cap no longer applies.
            self.used_bps = 0;
            self.foreground = 0;
            self.since_us = now_us;
        }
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
        // A drained burst and a queue that keeps growing need different
        // responses. Keep the low and high rates of the last few seconds.
        let second = now_us / 1_000_000;
        let speed = self.bulk_speed();
        let sample = if path.reader_stalled {
            speed
        } else {
            path.delivery_bps
        };
        if sample != 0 {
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
            .filter(|&&(s, bps, _)| second.saturating_sub(s) <= 2 && bps != 0)
            .fold((u64::MAX, 0), |(lo, hi), &(_, a, b)| (lo.min(a), hi.max(b)));
        // A train of pictures can show a change beyond our 5% margin.
        // On sparse return traffic wait for a swing of more than half.
        let margin = if self.pace_bps == u64::MAX {
            high / 2
        } else {
            high / 20
        };
        let was_constrained = self.constrained;
        self.constrained = path.standing || path.growing || path.burst || high - margin > low;
        if !self.drained(now_us) || path.peer.is_some_and(|p| p.queued) {
            self.bulk_delayed(now_us);
            return;
        }
        let speed = speed
            .min(low)
            .min(path.peer.map_or(u64::MAX, |p| p.speed_bps));
        // A report may cover an old train and a new bottleneck together.
        // Leave headroom for packet rounding and for the next reports.
        let recovered = speed.min(self.receiver_bps(MTU));
        let speed = (speed - speed / 20).min(recovered);
        let spare = speed
            .saturating_sub(self.used_bps)
            .saturating_sub(path.peer.map_or(0, |p| p.used_bps));
        let share = if path.peer.is_some() {
            spare / 2
        } else {
            spare
        };
        // One datagram can still fit a real gap when a quiet train
        // underestimated capacity. Never borrow shared airtime or buffer room.
        let probe = if share == 0 {
            path.delivery_bps > self.used_bps
        } else {
            self.constrained || path.return_busy
        };
        if path.peer.is_none() && probe {
            self.room_bps = MTU * 8 * 4;
            return;
        }
        // On leaving a trickle take one full additive step at the newly
        // measured rate. The usual headroom still caps the grant.
        let ramp = if was_constrained { recovered } else { speed };
        let increment = ramp.saturating_mul(interval.min(REPORT_US)) / 4_000_000;
        self.room_bps = share.min(self.room_bps.saturating_add(increment.max(1)));
    }

    pub fn clear(&self, now_us: u64) -> bool {
        self.drained(now_us) && !self.path.burst
    }

    fn drained(&self, now_us: u64) -> bool {
        self.report_us
            .is_some_and(|t| now_us.saturating_sub(t) < 3 * REPORT_US)
            && !self.path.standing
            && !self.path.growing
            && (self.path.peer.is_none() || !self.path.burst)
            && self.path.measured_bps > 0
    }

    pub fn timely(&self, now_us: u64, deadline_us: u64, margin_us: u64) -> bool {
        self.clear(now_us)
            && self.path.rtt_us > 0
            && self
                .path
                .rtt_us
                .saturating_add(self.path.variation_us.saturating_mul(2))
                .saturating_add(margin_us)
                < deadline_us.saturating_sub(now_us.max(self.due_us))
    }

    /// On the primary connection, include both urgent and answer flight.
    /// On bulk, pass data flight for Usb/File. For a PTO probe pass only
    /// outstanding probes as Answer (independent of blocked file data).
    /// ACK-only packets need a grant as Answer but no window credit.
    pub fn window(&self, now_us: u64, class: Class, flight: Flight) -> Window {
        let room = if self.drained(now_us) {
            self.room_bps
        } else {
            0
        };
        let bdp = room.saturating_mul(self.path.rtt_us.saturating_add(REPORT_US)) / 8_000_000;
        let (bytes, limit) = if class.bulk() {
            let bulk = if room > 0 { bdp.max(MTU) } else { 0 };
            (bulk, bulk)
        } else {
            let answers = bdp.clamp(RESERVE, 16 * MTU);
            let held = flight.in_flight.saturating_add(flight.queued).min(16 * MTU);
            let first = answers.max(held) + RESERVE;
            (
                first,
                if class == Class::Urgent {
                    first
                } else {
                    answers
                },
            )
        };
        Window {
            bytes,
            writable: limit
                .saturating_sub(flight.in_flight)
                .min(32 * 1024)
                .saturating_sub(flight.queued),
        }
    }

    /// Only present QUIC work allowed by its window. A queued picture wins
    /// between batches too. Predict the next input or picture, whichever is due first.
    pub fn grant(
        &mut self,
        now_us: u64,
        next_foreground_us: u64,
        ready: impl IntoIterator<Item = Class>,
    ) -> Option<Grant> {
        let mut class = None;
        let mut file = false;
        let mut answer = false;
        for head in ready {
            file |= head == Class::File;
            answer |= head == Class::Answer;
            class = Some(head.min(class.unwrap_or(head)));
        }
        // Drain a waiting group of answers together, even if the encoder
        // never leaves a gap. Urgent and real-time producers always win.
        let overdue = if answer {
            now_us.saturating_sub(*self.answer_since.get_or_insert(now_us)) >= 8_000
        } else {
            self.answer_since = None;
            false
        };
        let mut class = class?;
        if overdue && class > Class::Sound {
            class = Class::Answer;
        }
        if class == Class::Usb && file && self.usb_debt != 0 {
            class = Class::File;
        }
        if class <= Class::Sound || overdue {
            return Some(Grant {
                class,
                bytes: 2 * MTU,
                packets: 1,
            });
        }
        let ahead = self.due_us.saturating_sub(now_us);
        let mut span = 1_000u64.saturating_sub(ahead);
        let mut rate = self.pace();
        let mut until = u64::MAX;
        let packets = if class.bulk() || (self.path.reader_stalled && self.socket(class) == 0) {
            self.sockets[0].room(now_us, if self.split { 0 } else { 8 })
        } else {
            usize::MAX
        };
        if packets == 0 {
            return None;
        }
        if class.bulk() {
            if !self.drained(now_us) || self.room_bps == 0 || self.bulk_due > now_us {
                return None;
            }
            rate = self.bulk_speed().min(self.receiver_bps(MTU)).max(MIN_BPS);
            if next_foreground_us > now_us {
                until = next_foreground_us.saturating_sub(now_us.max(self.due_us));
            }
            span = span.min(until);
        }
        let mut bytes = rate.saturating_mul(span) / 8_000_000;
        if ahead == 0 {
            bytes = bytes.max(MTU.min(rate.saturating_mul(until) / 8_000_000));
        }
        if class == Class::Usb && file {
            bytes = bytes.min(MTU);
        }
        (bytes > 0).then_some(Grant {
            class,
            bytes,
            packets,
        })
    }

    fn charge(&mut self, now: u64, class: Class, bytes: u32) {
        let socket = &mut self.sockets[self.socket(class)];
        if socket.packets != 0 {
            // Foreground may run without a file grant for the entire session.
            // Only the newest bufferful can affect the next room calculation.
            if socket.sent.len() == socket.packets {
                socket.sent.pop_front();
            }
            socket.sent.push_back(now);
        }
        let bits = u64::from(bytes) * 8_000_000;
        let rate = if class.bulk() {
            // Save at most one frame of unused file credit for the next gap.
            self.bulk_due = self
                .bulk_due
                .max(now.saturating_sub(DRAIN_US))
                .saturating_add(bits.div_ceil(self.room_bps.max(1)))
                .min(now.saturating_add(250_000));
            if class == Class::Usb {
                self.usb_debt = self.usb_debt.saturating_add(u64::from(bytes)).min(MTU);
            } else {
                self.usb_debt = self.usb_debt.saturating_sub(u64::from(bytes));
            }
            self.bulk_speed().min(self.receiver_bps(MTU)).max(MIN_BPS)
        } else {
            self.foreground = self.foreground.saturating_add(u64::from(bytes));
            if self.pace_bps == u64::MAX && self.path.delivery_bps > 0 {
                // In the upload direction there is no picture controller
                // to adjust the wire clock after a change of serialization.
                self.path.delivery_bps.max(MIN_BPS)
            } else {
                self.pace()
            }
        };
        self.due_us = self
            .due_us
            .max(now)
            .saturating_add(bits.div_ceil(rate))
            .min(now.saturating_add(MTU * 8_000_000 / MIN_BPS));
    }

    pub fn quic_sent(&mut self, now: u64, class: Class, bytes: u32) {
        debug_assert!(class.quic());
        self.charge(now, class, bytes);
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
        self.charge(now, class, bytes);
        self.highest = self.highest.max(sequence);
        let slots = self.history.len();
        if self.recent(sequence, slots) {
            self.history[(sequence % slots as u64) as usize] = Some(Sent {
                sequence,
                at_us: now,
                track,
                picture,
                class,
                bytes,
            });
        }
        Ok(sequence)
    }

    pub fn recent(&self, sequence: u64, slots: usize) -> bool {
        self.highest
            .checked_sub(sequence)
            .is_some_and(|gap| gap < slots as u64)
    }

    pub fn lookup(&self, sequence: u64) -> Option<Sent> {
        let slots = self.history.len();
        if !self.recent(sequence, slots) {
            return None;
        }
        self.history[(sequence % slots as u64) as usize].filter(|s| s.sequence == sequence)
    }
}
#[cfg(test)]
mod tests {
    use super::{Budget, Class::*, Flight, Path, RESERVE};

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
        b.media(0, 2, 1, Picture, bytes as u32, || Ok::<_, ()>(1))
            .unwrap();
        assert!(b.grant(0, 4_000, [Picture, File]).is_none());
        assert_eq!(b.grant(200, 4_000, [Picture]).unwrap().bytes, 2_000);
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
        assert!(usb > 512 && usb <= files, "{usb}/{files}");
    }

    #[test]
    fn unmeasured_paths_are_paced_and_a_bad_sample_cannot_run_up_seconds_of_debt() {
        let mut b = Budget::new(0);
        assert!(b.grant(0, 0, [Picture]).is_some());
        b.media(0, 0, 1, Picture, 1474, || Ok::<_, ()>(0)).unwrap();
        assert!(b.grant(0, 0, [Picture]).is_none());
        b.feedback(
            0,
            Path {
                measured_bps: 1_000,
                ..path()
            },
        );
        for i in 1..11 {
            b.media(0, 0, 0, Sound, 320, || Ok::<_, ()>(i)).unwrap();
        }
        b.feedback(50_000, path());
        assert!(b.grant(50_000, 0, [Picture]).is_some());
        b.set_pace(30_000_000);
        b.reset(50_000);
        b.set_pace(100_000_000);
        assert_eq!(b.pace(), 30_000_000);
        assert!(b.grant(50_000, 0, [File]).is_none());
    }

    #[test]
    fn buffers_count_control_packets_and_respect_the_second_socket() {
        for split in [true, false] {
            let mut b = Budget::new(0);
            b.feedback(0, path());
            b.receiver(256, split.then_some(256));
            let grant = b.grant(0, 0, [File]).unwrap();
            assert_eq!(grant.packets, if split { 118 } else { 110 });
            for i in 0..grant.packets {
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
            assert!(b.grant(14_000, 0, [Picture]).is_none());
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
        assert_eq!(b.pace(), path().measured_bps);
        assert_eq!(b.window(0, File, Flight::default()).writable, super::MTU);
        b.feedback(50_000, path());
        assert!(b.window(50_000, File, Flight::default()).writable > super::MTU);
    }

    #[test]
    fn a_slow_train_limits_file_room_but_not_picture_speed() {
        let mut b = Budget::new(0);
        let speed = |delivery_bps| Path {
            delivery_bps,
            ..path()
        };
        b.feedback(0, speed(1_000_000));
        for n in 1..60 {
            b.feedback(n * 50_000, speed(80_000_000));
            assert!(b.room_bps <= 1_000_000);
            assert_eq!(b.pace(), 80_000_000);
        }
        b.feedback(3_000_000, speed(80_000_000));
        assert!(b.room_bps > 1_000_000);
    }

    #[test]
    fn answer_and_bulk_probes_cannot_wait_behind_a_permanent_picture_backlog() {
        let mut b = Budget::new(0);
        let pending = [Answer, Picture, File];
        assert_eq!(b.grant(0, 0, pending).unwrap().class, Picture);
        for at in [8_000, 8_010, 8_020] {
            assert_eq!(b.grant(at, 0, pending).unwrap().class, Answer);
            b.quic_sent(at, Answer, 1200);
            assert_eq!(b.grant(at, 0, [Answer, Urgent]).unwrap().class, Urgent);
        }
        assert!(b.grant(8_030, 0, [File]).is_none());
    }

    #[test]
    fn a_foreign_queue_takes_file_credit_but_never_the_picture_pace() {
        let mut b = Budget::new(0);
        b.feedback(0, path());
        let initial = b.window(0, File, Flight::default()).writable;
        b.feedback(50_000, path());
        assert!(b.window(50_000, File, Flight::default()).writable > initial);
        b.bulk_delayed(55_000);
        assert!(b.grant(55_000, 0, [File]).is_none());
        assert_eq!(b.pace(), path().measured_bps);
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
        assert_eq!(b.pace(), path().measured_bps);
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
}
