//! One direction through abr_sim's router and socket. Pair the loss draws by
//! traffic kind. Both directions on a radio offer to the same Link, in time order.

use super::{
    super::{
        Agenda, DOWNLOAD_FROM_US, Download, Event, Who,
        link::{Fate, Link},
        stream::Socket,
    },
    Case, WIRE,
};
use rubylight_wire::native_budget::{Air, Budget, Class, Flight, Grant, Path};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

pub(super) struct Report {
    pub path: Path,
    pub samples: Vec<(u64, Option<u64>)>,
    pub stride: u16,
}

pub(super) struct Pipe {
    end: u64,
    pub send: Budget,
    pub path: Path,
    pub link: Rc<RefCell<Link>>,
    picture: Link,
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
    delivery_bps: u64,
    pub drops: [u64; 2],
    pub initial_drops: u64,
    reader_stalled: bool,
    foreground: u64,
    pub file_bytes: u64,
    longest: u64,
    last: u64,
    pub usb: u64,
    pub download: Download,
    pub pending_ack: Option<(u64, u64)>,
    agenda: Agenda,
}

impl Pipe {
    pub fn new(case: Case, up: bool) -> Self {
        let cfg = case.link(up);
        let seed = case.seed() ^ u64::from(up);
        let mut send = Budget::new(if up { 4096 } else { 32768 });
        let buffer = if up { 0 } else { case.buffer() };
        let control = (case.stress != "internet").then_some(buffer);
        send.receiver(buffer, control);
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
        let mut agenda = Agenda::default();
        if cfg.downloads > 0 {
            agenda.add(DOWNLOAD_FROM_US, Who::Download(0), Event::Send);
        }
        Self {
            end: case.end(),
            send,
            path,
            link: Rc::new(RefCell::new(Link::new(cfg.clone(), seed))),
            picture: Link::new(cfg.clone(), seed),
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
            delivery_bps: 0,
            drops: [0; 2],
            initial_drops: 0,
            reader_stalled: false,
            foreground: 0,
            file_bytes: 0,
            longest: 0,
            last: 0,
            usb: 0,
            download: Download::new(),
            pending_ack: None,
            agenda,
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
        self.delivery_bps = 0;
        self.reader_stalled = false;
        self.path = Path::default();
    }

    pub fn cross_traffic(&mut self, now: u64) {
        while let Some((&(at, _), _)) = self.agenda.due.first_key_value()
            && at <= now
        {
            let (_, (who, event)) = self.agenda.due.pop_first().unwrap();
            if let Event::Heard(what) = event {
                self.download.heard(at, what);
            }
            self.download
                .send(at, who, &mut self.link.borrow_mut(), &mut self.agenda);
        }
    }

    pub fn offer(
        &mut self,
        now: u64,
        class: Class,
        track: u16,
        picture: u32,
        bytes: u64,
    ) -> (u64, Option<u64>) {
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
        let loss = match class {
            Class::Picture | Class::Parity => &mut self.picture,
            Class::File | Class::Usb | Class::Answer => &mut self.bulk,
            _ => &mut self.other,
        };
        let mut link = self.link.borrow_mut();
        let arrival = match link.offer_with(now, bytes, Some(loss)) {
            Fate::Arrived(at) => {
                let read = if (class < Class::Resend || class == Class::Answer)
                    && let Some(control) = &mut self.control_socket
                {
                    control.read_us(at)
                } else {
                    let read = self.data.read_us(at);
                    self.reader_stalled |= read != Some(at);
                    read
                };
                self.drops[1] += u64::from(read.is_none());
                self.initial_drops += u64::from(read.is_none() && !self.path.reader_stalled);
                read
            }
            Fate::Refused => {
                self.drops[0] += 1;
                None
            }
            Fate::Lost => None,
        };
        if let Some(at) = arrival {
            // Fastest observed dispersion of successive arrivals. A batch
            // read on wakeup has no measurable spacing.
            if self.last_arrival > 0 && at > self.last_arrival {
                self.delivery_bps = self
                    .delivery_bps
                    .max(bytes * 8_000_000 / (at - self.last_arrival));
            }
            self.last_arrival = self.last_arrival.max(at);
            let delay = at - now - link.base_delay_us(now);
            self.low = self.low.min(delay);
            self.high = self.high.max(delay);
        }
        if !class.quic() && sequence.is_multiple_of(u64::from(self.stride)) {
            self.samples.push((sequence, arrival));
        }
        (sequence, arrival)
    }

    pub fn report(&mut self, peer: Option<Air>) -> Option<(u64, Report)> {
        let samples = std::mem::take(&mut self.samples);
        let at = samples
            .iter()
            .filter_map(|s| s.1)
            .max()?
            .max(self.last_arrival);
        assert!(samples.len() <= 480, "{}", samples.len());
        let path = Path {
            measured_bps: if self.path.measured_bps == 0 {
                self.delivery_bps
            } else {
                self.path.measured_bps
            },
            delivery_bps: self.delivery_bps,
            peer,
            rtt_us: 2 * self.link.borrow().base_delay_us(at) + self.low,
            variation_us: self.low.abs_diff(self.previous),
            growing: self.low > self.previous + 1_000,
            burst: self.high > 3_000,
            return_busy: false,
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
                samples,
                stride: self.stride,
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
            if let Some(at) = self.offer(now, class, 0, 0, bytes).1 {
                self.pending_ack = Some((at, now));
                if class == Class::File {
                    self.longest = self.longest.max(at.saturating_sub(self.last));
                    self.last = at;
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
