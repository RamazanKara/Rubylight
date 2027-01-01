//! One direction through abr_sim's router and socket. Pair the loss draws by traffic
//! kind: a file changes the queue and the available CPU, never the seed of a picture.

use super::{
    super::{
        Agenda, Download, Event, Who,
        link::{Fate, Link},
        stream::Socket,
    },
    Case, END, WIRE,
};
use rubylight_wire::native_budget::{Budget, Class, Flight, Path};
use std::collections::VecDeque;

pub(super) type Samples = Vec<(u64, Option<u64>)>;

pub(super) struct Report {
    pub path: Path,
    pub samples: Samples,
    pub stride: u16,
}

/// A 50 ms feedback interval with the path's minimum one-way delay. A gap
/// report runs independently, at the arrival of the first following shard.
pub(super) struct Pipe {
    pub send: Budget,
    pub path: Path,
    link: Link,
    picture: Link,
    other: Link,
    bulk: Link,
    socket: Socket,
    flight: VecDeque<(u64, u64)>,
    flying: u64,
    control: VecDeque<(u64, u64)>,
    samples: Samples,
    stride: u16,
    low: u64,
    previous: u64,
    pub drops: [u64; 2],
    pub foreground: u64,
    pub file_bytes: u64,
    pub longest: u64,
    last: u64,
    pub usb: u64,
    download: Download,
    agenda: Agenda,
}

impl Pipe {
    pub fn new(case: Case, up: bool) -> Self {
        let cfg = case.link(up);
        let seed = case.seed() ^ u64::from(up);
        let clean = super::super::LinkCfg {
            loss_ppm: 0,
            burst_in_ppm: 0,
            ..cfg.clone()
        };
        let path = Self::probe(case, up, 0);
        let train_bps = path.measured_bps;
        let mut send = Budget::new(if up { 1024 } else { 32768 });
        send.feedback(0, path);
        let mut agenda = Agenda::default();
        if cfg.downloads > 0 {
            agenda.add(300_000, Who::Download(0), Event::Send);
        }
        Self {
            send,
            path,
            link: Link::new(clean, seed),
            picture: Link::new(cfg.clone(), seed),
            other: Link::new(cfg.clone(), seed ^ 20),
            bulk: Link::new(cfg, seed ^ 30),
            socket: Socket::new(if up { 0 } else { case.buffer() }, seed),
            flight: VecDeque::new(),
            flying: 0,
            control: VecDeque::new(),
            samples: Vec::new(),
            stride: (train_bps / (WIRE * 160)).div_ceil(380).max(1) as u16,
            low: u64::MAX,
            previous: 0,
            drops: [0; 2],
            foreground: 0,
            file_bytes: 0,
            longest: 0,
            last: 0,
            usb: 0,
            download: Download::new(),
            agenda,
        }
    }

    fn probe(case: Case, up: bool, now: u64) -> Path {
        let cfg = case.link(up);
        let clean = super::super::LinkCfg {
            loss_ppm: 0,
            burst_in_ppm: 0,
            ..cfg.clone()
        };
        let seed = case.seed() ^ u64::from(up);
        // A pre-flight train, including the link model's whole-us serialization
        // rounding. No access to queue length or capacity in the sending policy.
        let mut probe = Link::new(clean, seed);
        let mut last = 0;
        for _ in 0..32 {
            if let Fate::Arrived(at) = probe.offer(now, WIRE) {
                last = at;
            }
        }
        let train_bps = (32 * WIRE * 8_000_000).div_ceil(last - now - cfg.base_delay_us(now));
        Path {
            measured_bps: train_bps,
            rtt_us: 2 * cfg.base_delay_us(now),
            ..Path::default()
        }
    }

    pub fn reset(&mut self, case: Case, up: bool, now: u64) {
        self.samples.clear();
        self.flight.clear();
        self.control.clear();
        self.flying = 0;
        self.low = u64::MAX;
        self.previous = 0;
        // MOVE is the moment of path confirmation. No propagation or
        // serialization measurement from the previous address survives.
        self.path = Self::probe(case, up, now);
        self.send.feedback(now, self.path);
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
                .send(at, who, &mut self.link, &mut self.agenda);
        }
    }

    pub fn offer(
        &mut self,
        now: u64,
        class: Class,
        track: u16,
        picture: u32,
        bytes: u64,
    ) -> Option<u64> {
        let sequence = self.send.next_sequence().unwrap();
        self.send.sent(now, track, picture, class, bytes as u32);
        if now < END && !class.bulk() {
            self.foreground += bytes;
        }
        let loss = match class {
            Class::Picture | Class::Parity => &mut self.picture,
            Class::File | Class::Usb => &mut self.bulk,
            _ => &mut self.other,
        };
        let arrival = match self.link.offer(now, bytes) {
            Fate::Arrived(at) if !loss.loses() => {
                let read = self.socket.read_us(at);
                self.drops[1] += u64::from(read.is_none());
                read
            }
            Fate::Refused => {
                self.drops[0] += 1;
                None
            }
            _ => None,
        };
        if !class.quic() && sequence.is_multiple_of(u64::from(self.stride)) {
            self.samples.push((sequence, arrival));
            if let Some(at) = arrival {
                self.low = self.low.min(at - now - self.link.base_delay_us(now));
            }
        }
        arrival
    }

    pub fn report(&mut self) -> Option<(u64, Report)> {
        let samples = std::mem::take(&mut self.samples);
        let at = samples.iter().filter_map(|s| s.1).max()?;
        assert!(samples.len() <= 480);
        let path = Path {
            measured_bps: self.path.measured_bps,
            rtt_us: 2 * self.link.base_delay_us(at) + self.low,
            variation_us: self.low.abs_diff(self.previous),
            growing: self.low > self.previous + 1_000,
            standing: self.low >= 2_000,
        };
        self.previous = self.low;
        self.low = u64::MAX;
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
        self.control.push_back((now + self.path.rtt_us, bytes));
        true
    }

    /// Model QUIC ACK/loss by flight (one RTT per batch). A lost file byte must
    /// be sent again out of the same saturated offer and earns no useful credit.
    pub fn bulk(&mut self, now: u64, class: Class, grant: u64, offer: u64) -> bool {
        while let Some(&(due, bytes)) = self.flight.front()
            && due <= now
        {
            self.flying -= bytes;
            self.flight.pop_front();
        }
        let flight = Flight {
            in_flight: self.flying,
            queued: 0,
        };
        let room = self
            .send
            .window(now, class, flight)
            .bytes
            .saturating_sub(self.flying);
        let bytes = if class == Class::Usb { 512 } else { WIRE };
        let count = (room.min(grant) / bytes).min(offer);
        if count == 0 {
            return false;
        }
        let mut ack = now + self.path.rtt_us;
        for _ in 0..count {
            if let Some(at) = self.offer(now, class, 0, 0, bytes) {
                ack = ack.max(at + self.link.base_delay_us(at));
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
        self.flight.push_back((ack, count * bytes));
        true
    }

    /// Independent denominator: even idle, blocked and lost file slots count
    /// against us. Use the actual serialized capacity, never our window estimate.
    pub fn files(&self, mbps: u32) -> (u64, u64) {
        let capacity = END / (WIRE * 8).div_ceil(u64::from(mbps)) * WIRE;
        let slack = capacity
            .saturating_sub(self.foreground + self.usb * 512 + self.download.delivered_bytes);
        (
            self.file_bytes * 1_000 / slack.max(1),
            self.longest.max(END.saturating_sub(self.last)),
        )
    }
}
