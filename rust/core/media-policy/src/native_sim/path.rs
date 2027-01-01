//! One direction through abr_sim's router and socket. Pair the loss draws by
//! traffic kind. Both directions on a radio offer to the same Link, in time order.

use super::{
    super::{
        Agenda, Stream,
        link::{Fate, Link},
        stream::Socket,
    },
    Case, WIRE,
};
use rubylight_wire::native_budget::{Air, Budget, Class, Flight, Grant, Path};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

pub(super) struct Report {
    pub path: Path,
    pub samples: usize,
}

pub(super) struct Pipe {
    end: u64,
    pub send: Budget,
    pub path: Path,
    pub link: Rc<RefCell<Link>>,
    other: Link,
    bulk: Link,
    data: Socket,
    control_socket: Option<Socket>,
    flight: VecDeque<(u64, u64)>,
    flying: u64,
    control: VecDeque<(u64, u64)>,
    sequence: u64,
    samples: Vec<(u64, Option<u64>)>,
    stride: u16,
    low: u64,
    high: u64,
    previous: u64,
    last_arrival: u64,
    train: (u64, u64, u8),
    measured_bps: u64,
    delivery_bps: u64,
    pub drops: [u64; 2],
    pub initial_drops: u64,
    pub missed: bool,
    reader_stalled: bool,
    foreground: u64,
    pub file_bytes: u64,
    longest: u64,
    pub gaps: Vec<(u64, u64)>,
    last: u64,
    pub usb: u64,
    pub pending_ack: Option<(u64, u64)>,
}

impl Pipe {
    pub fn new(case: Case, up: bool) -> Self {
        let cfg = case.link(up);
        let seed = case.seed() ^ u64::from(up);
        let mut send = Budget::new(if up { 4096 } else { 32768 });
        let buffer = if up { 0 } else { case.buffer() };
        let control = (case.stress != "internet").then_some(buffer);
        send.receiver(buffer, control.is_some());
        let mut path = Path::default();
        if case.stress != "page" {
            // A pre-flight train, counting only received packets. No such
            // measurement is available at the instant an address changes.
            let mut probe = Link::new(cfg.clone(), seed);
            let mut received = 0;
            let mut last = 0;
            for _ in 0..32 {
                if let Fate::Arrived(at) = probe.offer(0, WIRE) {
                    received += WIRE;
                    last = at;
                }
            }
            path.measured_bps =
                (received * 8_000_000).div_ceil(last.saturating_sub(cfg.base_delay_us(0)).max(1));
            path.rtt_us = 2 * cfg.base_delay_us(0);
            send.feedback(0, path);
        }
        Self {
            end: case.end(),
            send,
            path,
            link: Rc::new(RefCell::new(Link::new(cfg.clone(), seed))),
            other: Link::new(cfg.clone(), seed ^ 20),
            bulk: Link::new(cfg, seed ^ 30),
            data: Socket::new(buffer, seed),
            control_socket: control.map(|kib| Socket::new(kib, seed ^ 21)),
            flight: VecDeque::new(),
            flying: 0,
            control: VecDeque::new(),
            sequence: 0,
            samples: Vec::new(),
            stride: (u64::from(case.mbps) * 1_000_000 / (WIRE * 160))
                .div_ceil(340)
                .max(1) as u16,
            low: u64::MAX,
            high: 0,
            previous: 0,
            last_arrival: 0,
            train: Default::default(),
            measured_bps: path.measured_bps,
            delivery_bps: 0,
            drops: [0; 2],
            initial_drops: 0,
            missed: false,
            reader_stalled: false,
            foreground: 0,
            file_bytes: 0,
            longest: 0,
            gaps: Vec::new(),
            last: 0,
            usb: 0,
            pending_ack: None,
        }
    }

    pub fn reset(&mut self) {
        self.samples.clear();
        self.flight.clear();
        self.control.clear();
        self.flying = 0;
        self.pending_ack = None;
        self.low = u64::MAX;
        self.high = 0;
        self.previous = 0;
        self.last_arrival = 0;
        self.train = Default::default();
        self.measured_bps = 0;
        self.delivery_bps = 0;
        self.reader_stalled = false;
        self.path = Path::default();
    }

    /// The sender owns the pacer, packetizer and reports. All senders use
    /// the same downstream socket as files. Observe what actually arrived.
    pub fn picture(&mut self, now: u64, track: u16, stream: &mut Stream, agenda: &mut Agenda) {
        let link = self.link.clone();
        let mut link = link.borrow_mut();
        let base = link.base_delay_us(now);
        std::mem::swap(&mut self.data, &mut stream.socket);
        stream.send(
            now,
            &mut link,
            agenda,
            |picture, data, bytes, fate, arrival| {
                let class = if data { Class::Picture } else { Class::Parity };
                let seq = self.charge(now, class, track, picture, bytes);
                self.observe(now, base, bytes, seq, fate, arrival);
            },
        );
        std::mem::swap(&mut self.data, &mut stream.socket);
    }

    fn charge(
        &mut self,
        now: u64,
        class: Class,
        track: u16,
        picture: u32,
        bytes: u64,
    ) -> Option<u64> {
        let sequence = if class.quic() {
            self.send.quic_sent(now, class, bytes as u32);
            0
        } else {
            self.send
                .media(now, track, picture, class, bytes as u32, || {
                    let seq = self.sequence;
                    self.sequence += 1;
                    Ok::<_, ()>(seq)
                })
                .unwrap()
        };
        if now < self.end && !class.bulk() {
            self.foreground += bytes;
        }
        (!class.quic() && sequence.is_multiple_of(u64::from(self.stride))).then_some(sequence)
    }

    pub fn offer(&mut self, now: u64, class: Class, bytes: u64) -> Option<u64> {
        let seq = self.charge(now, class, 0, 0, bytes);
        let loss = if class.bulk() || class == Class::Answer {
            &mut self.bulk
        } else {
            &mut self.other
        };
        let base = self.link.borrow().base_delay_us(now);
        let fate = self.link.borrow_mut().offer_with(now, bytes, Some(loss));
        let arrival = match fate {
            Fate::Arrived(at) if !class.bulk() && self.control_socket.is_some() => {
                self.control_socket.as_mut().unwrap().read_us(at)
            }
            Fate::Arrived(at) => self.data.read_us(at),
            _ => None,
        };
        self.observe(now, base, bytes, seq, fate, arrival);
        arrival
    }

    fn observe(
        &mut self,
        now: u64,
        base: u64,
        bytes: u64,
        seq: Option<u64>,
        fate: Fate,
        arrival: Option<u64>,
    ) {
        self.missed |= arrival.is_none();
        if let Fate::Arrived(at) = fate {
            self.reader_stalled |= arrival != Some(at);
            self.drops[1] += u64::from(arrival.is_none());
            self.initial_drops += u64::from(arrival.is_none() && !self.path.reader_stalled);
        } else if fate == Fate::Refused {
            self.drops[0] += 1;
        }
        if let Some(at) = arrival {
            // Fastest observed dispersion of successive arrivals. A batch
            // read on wakeup has no measurable spacing.
            if self.last_arrival > 0 && at > self.last_arrival {
                self.delivery_bps = self
                    .delivery_bps
                    .max(bytes * 8_000_000 / (at - self.last_arrival));
            }
            // The initial speed check can land in a brief dip. A new measurement
            // needs 32 actual arrivals, never a single pair or a reader wakeup.
            if at > self.last_arrival && !self.reader_stalled {
                let (start, total, count) = &mut self.train;
                if *count == 0 {
                    *start = at;
                    *total = 0;
                } else {
                    *total += bytes;
                }
                *count += 1;
                if *count == 32 {
                    self.measured_bps = self.measured_bps.max(*total * 8_000_000 / (at - *start));
                    *count = 0;
                }
            } else {
                self.train = Default::default();
            }
            self.last_arrival = self.last_arrival.max(at);
            let delay = at - now - base;
            self.low = self.low.min(delay);
            self.high = self.high.max(delay);
        }
        if let Some(sequence) = seq {
            self.samples.push((sequence, arrival));
        }
    }

    pub fn report(&mut self, peer: Option<Air>) -> Option<(u64, Report)> {
        let samples = std::mem::take(&mut self.samples);
        // A synchronized burst from several tracks can exceed the nominal
        // samples per report. Increase the stride for this interval only.
        use rubylight_protocol::transport_feedback::MAX_ENTRIES;
        let stride = samples.len().div_ceil(MAX_ENTRIES).max(1);
        let at = samples
            .iter()
            .step_by(stride)
            .filter_map(|s| s.1)
            .max()?
            .max(self.last_arrival);
        let count = samples.len().div_ceil(stride);
        assert!(count <= MAX_ENTRIES);
        let path = Path {
            measured_bps: self.measured_bps,
            delivery_bps: self.delivery_bps,
            peer,
            rtt_us: 2 * self.link.borrow().base_delay_us(at) + self.low,
            growing: self.low > self.previous + 1_000,
            burst: self.high > 3_000,
            return_busy: false,
            return_blocked: false,
            standing: self.low >= 2_000,
            reader_stalled: self.reader_stalled,
        };
        self.previous = self.low;
        self.low = u64::MAX;
        self.high = 0;
        self.delivery_bps = 0;
        Some((
            at,
            Report {
                path,
                samples: count,
            },
        ))
    }

    pub fn control(&mut self, now: u64, class: Class, bytes: u64) -> bool {
        while self.control.front().is_some_and(|&(due, _)| due <= now) {
            self.control.pop_front();
        }
        let flight = Flight {
            in_flight: self.control.iter().map(|p| p.1).sum(),
            queued: 0,
        };
        if self.send.window(now, class, flight).writable < bytes {
            return false;
        }
        self.control.push_back((
            now + self
                .path
                .rtt_us
                .max(2 * self.link.borrow().base_delay_us(now)),
            bytes,
        ));
        true
    }

    pub fn ack(&mut self, through: u64) {
        while let Some(&(sent, bytes)) = self.flight.front()
            && sent <= through
        {
            self.flying -= bytes;
            self.flight.pop_front();
        }
    }

    /// A timeout can require a probe even when file data has no window.
    pub fn probe_due(&mut self, now: u64) -> bool {
        if let Some(expired) = now.checked_sub((3 * self.path.rtt_us).max(50_000))
            && self.flight.front().is_some_and(|p| p.0 <= expired)
        {
            self.ack(expired);
            return true;
        }
        false
    }

    /// Cumulative ACKs travel on the opposite path. Lost bytes earn no useful credit.
    pub fn bulk(&mut self, now: u64, grant: Grant, offer: u64) -> bool {
        let class = grant.class;
        let flight = Flight {
            in_flight: self.flying,
            queued: 0,
        };
        let room = self.send.window(now, class, flight).writable;
        let bytes = if class == Class::Usb {
            512
        } else {
            self.send.file_datagram(WIRE)
        };
        let count = (room.min(grant.bytes) / bytes)
            .min(offer)
            .min(grant.packets as u64);
        if count == 0 {
            return false;
        }
        for _ in 0..count {
            if let Some(at) = self.offer(now, class, bytes) {
                self.pending_ack = Some((at, now));
                if class == Class::File {
                    self.record_gap(at);
                    self.file_bytes += bytes - 100;
                }
            }
        }
        if class == Class::Usb {
            self.usb += count;
        }
        self.flying += count * bytes;
        self.flight.push_back((now, count * bytes));
        true
    }

    pub fn record_gap(&mut self, at: u64) {
        let duration = at.saturating_sub(self.last);
        self.longest = self.longest.max(duration);
        if duration >= super::INTERVAL {
            self.gaps.push((self.last, at));
        }
        self.last = self.last.max(at);
    }

    pub fn files(&self, download_bytes: u64) -> (u64, u64) {
        let link = self.link.borrow();
        let capacity = (0..self.end / 1000)
            .step_by(200)
            .map(|ms| {
                (self.end - ms * 1_000).min(200_000)
                    / (WIRE * 8000).div_ceil(u64::from(link.nominal_kbps(ms)))
                    * WIRE
            })
            .sum::<u64>();
        let slack = capacity.saturating_sub(self.foreground + self.usb * 512 + download_bytes);
        (
            self.file_bytes * 1_000 / slack.max(1),
            self.longest.max(self.end.saturating_sub(self.last)),
        )
    }
}
