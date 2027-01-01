//! One Rubylight stream on the simulator's link: the host's own controllers and sender, wired as
//! `rubylight-session` and the host's video sender wire them, and the reports of its client.
//! `RecvBurst`, which lets some pictures skip the pace of a small buffer, is left out.
//!
//! The control loop comes from Punktfunk's `abr/sim` (<https://github.com/punktfunk/punktfunk>,
//! Copyright (c) 2026 unom - Enrico Bühler, used under the MIT license); modified for Rubylight
//! in 2026.
//!
//! The controllers are the production ones, wired in [`PictureControl`]; beside them the sender
//! has [`BitrateShare`] (what a slower game's pictures get) and its [`Pacer`] with its batches.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::link::{Fate, Link};
use super::{Agenda, Event, Fnv, Rng, StreamCfg, Who};
use crate::congestion::{self, PacketResult};
use crate::encoder_backlog;
use crate::link_rate;
use crate::network_pacing::{self, Pacer};
use crate::picture_control::{PictureControl, Route};
use crate::rtsp::{FEC_STATUS_FEATURE, Negotiated};
use crate::stream_policy::BitrateShare;
use rubylight_protocol::transport_feedback::INTERVAL_US;
use rubylight_wire::fec_status::Status;

/// Nightjar's packet size, the datagram with its RTP header, and that on the wire.
const PACKET_SIZE: usize = 1392;
const DATAGRAM: usize = PACKET_SIZE + 16;
fn wire_bytes() -> usize {
    DATAGRAM + network_pacing::overhead(false)
}
/// How often the control loop runs the controllers, the client pings, and ENet does.
const TICK_US: u64 = 8_000;
const PING_US: u64 = 100_000;
const ENET_PING_US: u64 = 125_000;
/// The memory Linux counts for a packet where the driver keeps it in a page of its own, against
/// twice the size of the socket's buffer.
const PACKET_HELD: u64 = 4_400;
const SOCKET_AWAY_US: u64 = 16_000;
/// How long one send call takes, and how late the sender's timer wakes: up to
/// [`TIMER_LATE_US`], and a whole millisecond now and then. Assumed, not measured.
const SEND_CALL_US: u64 = 10;
const TIMER_LATE_US: u64 = 80;
const TIMER_MISS_PPM: u32 = 10_000;

/// A client report on its way to the host.
pub(super) enum Report {
    /// One packet has reached the client, even if the picture will not finish.
    Progress(u32),
    Status(Status, bool),
    /// The client could not rebuild the last of these frames and has shown none of them:
    /// Moonlight asks for a reference invalidation.
    Lost(u32, u32),
    Arrivals(Vec<PacketResult>),
}

/// The client's socket. A small one overflows when the thread that reads it is away: once a
/// second here, for the 16 ms the host reckons with. How long real devices are away has not been
/// measured.
pub(super) struct Socket {
    packets: u64,
    seed: u64,
    unread: u64,
}

impl Socket {
    pub(super) fn new(recv_buf_kib: u32, seed: u64) -> Self {
        Self {
            packets: u64::from(recv_buf_kib) * 2 * 1_024 / PACKET_HELD,
            seed: seed ^ 0x534F_434B,
            unread: 0,
        }
    }

    /// When the client has a packet that reaches it at `us`; `None` if the buffer was full.
    pub(super) fn read_us(&mut self, us: u64) -> Option<u64> {
        const SECOND_US: u64 = 1_000_000;
        let second = us / SECOND_US;
        let from =
            second * SECOND_US + Rng::new(self.seed ^ second).below(SECOND_US - SOCKET_AWAY_US);
        if self.packets == 0 || us < from || us >= from + SOCKET_AWAY_US {
            self.unread = 0;
            return Some(us);
        }
        self.unread += 1;
        (self.unread <= self.packets).then_some(from + SOCKET_AWAY_US)
    }
}

/// A picture not encoded yet: its place in [`Trace::frames`], when it was captured, and its size
/// in percent of what such pictures take.
struct Captured {
    index: usize,
    at_us: u64,
    size_pct: u64,
}

/// A picture on its way through the sender.
struct Picture {
    /// Its place in [`Trace::frames`], and its number on the wire: a skipped one has none.
    index: usize,
    frame: u32,
    captured_us: u64,
    blocks: Vec<(usize, usize)>,
    keyframe: bool,
    repair: bool,
}

/// The picture the sender is at.
struct Sending {
    picture: Picture,
    bps: u64,
    block: usize,
    /// Packets of the block sent, and of those that arrived: when, and whether they are data.
    next: usize,
    got: Vec<(u64, bool)>,
    first_receipt: u64,
    /// When every block so far could be rebuilt, or when the client gave the picture up.
    rebuilt_us: u64,
    given_up: Option<u64>,
}

/// One picture the host captured: when, at which bitrate, and how long it took from there to
/// the client having enough packets for it; `None` when it never did.
pub(super) struct Seen {
    pub at_us: u64,
    pub kbps: u32,
    pub delay_us: Option<u64>,
}

/// What one stream did.
pub(super) struct Trace {
    pub frames: Vec<Seen>,
    /// Packets sent, and how many of them for repair.
    pub packets: (u64, u64),
    /// Wire bytes sent in each second.
    pub offered: Vec<u64>,
    pub delivered_bytes: u64,
    pub cuts: u32,
    pub probes: u32,
    pub failed_probes: u32,
    pub decisions: Fnv,
}

pub(super) struct Stream {
    cfg: StreamCfg,
    who: Who,
    base: Instant,
    start_us: u64,
    period: Duration,
    /// The timer's chances, and what the pictures show, which no controller may change.
    rng: Rng,
    content: Rng,
    control: PictureControl,
    share: BitrateShare,
    pub(super) socket: Socket,
    captured: u64,
    frame: u32,
    keyframe_due: bool,
    repair_due: bool,
    /// The last keyframe and the last picture that repairs a loss.
    keyframe: u32,
    repaired: u32,
    /// The client shows nothing from this frame on until one of those arrives.
    unshown: Option<u32>,
    /// Packets the client has yet to report, and when the first of them arrived.
    tally: Vec<PacketResult>,
    tally_from: Option<u64>,
    /// Bytes a large picture took beyond its share, which the next ones pay back.
    debt: u64,
    /// The newest captured picture, while the sender has no room for it.
    newest: Option<Captured>,
    waiting: VecDeque<Picture>,
    sending: Option<Sending>,
    pacer: Pacer,
    latest_seen: u32,
    rtt_ms: Option<u64>,
    pub trace: Trace,
}

/// ENet's smoothed round trip in whole milliseconds, rounded up as the host sets it.
pub(super) fn smoothed_ms(mean: Option<u64>, sample: u64) -> u64 {
    match mean {
        None => sample,
        Some(mean) if sample >= mean => mean + (sample - mean).div_ceil(8),
        Some(mean) => mean - (mean - sample).div_ceil(8),
    }
}

impl Stream {
    pub(super) fn new(
        cfg: &StreamCfg,
        seed: u64,
        who: Who,
        base: Instant,
        start_us: u64,
        seconds: usize,
        agenda: &mut Agenda,
    ) -> Self {
        let stream = Negotiated {
            width: cfg.width,
            height: cfg.height,
            fps: cfg.fps,
            bitrate_kbps: cfg.requested_kbps,
            packet_size: PACKET_SIZE,
            fec_gf16: cfg.gf16,
            client_wireless: cfg.wireless,
            moonlight_features: if cfg.reports { FEC_STATUS_FEATURE } else { 0 },
            ..Default::default()
        };
        let period = crate::reconfigure::Mode::of(&stream).period();
        agenda.add(start_us, who, Event::Capture);
        agenda.add(start_us, who, Event::Ping);
        agenda.add(start_us + ENET_PING_US / 2, who, Event::RoundTrip);
        agenda.add(start_us.next_multiple_of(TICK_US), who, Event::Tick);
        Stream {
            who,
            base,
            start_us,
            period,
            rng: Rng::new(seed ^ 0x5157_0001),
            content: Rng::new(seed ^ 0x434F_4E54),
            control: PictureControl::new(
                &stream,
                base,
                Route {
                    wireless: cfg.wireless,
                    away: cfg.away,
                    port_bps: u64::from(cfg.port_mbps) * 1_000_000,
                    recv_buf_kib: cfg.recv_buf_kib,
                },
                cfg.link_rate,
                cfg.congestion,
            ),
            share: BitrateShare::new(period),
            socket: Socket::new(cfg.recv_buf_kib, seed),
            cfg: cfg.clone(),
            captured: 0,
            frame: 0,
            keyframe_due: true,
            repair_due: false,
            keyframe: 0,
            repaired: 0,
            unshown: None,
            tally: Vec::new(),
            tally_from: None,
            debt: 0,
            newest: None,
            waiting: VecDeque::new(),
            sending: None,
            pacer: Pacer::new(base),
            latest_seen: 0,
            rtt_ms: None,
            trace: Trace {
                frames: Vec::new(),
                packets: (0, 0),
                offered: vec![0; seconds],
                delivered_bytes: 0,
                cuts: 0,
                probes: 0,
                failed_probes: 0,
                decisions: Fnv::new(),
            },
        }
    }

    fn at(&self, us: u64) -> Instant {
        self.base + Duration::from_micros(us)
    }

    pub(super) fn on(&mut self, now: u64, event: Event, link: &mut Link, agenda: &mut Agenda) {
        match event {
            Event::Capture => self.capture(now, agenda),
            Event::Send => self.send(now, link, agenda, |_, _, _, _, _| {}),
            Event::Tick => {
                self.tick(now);
                agenda.add(now + TICK_US, self.who, Event::Tick);
            }
            Event::Ping => {
                let ping = rubylight_protocol::control::progress_ping(self.latest_seen);
                self.control.ping(now, &ping);
                agenda.add(now + PING_US, self.who, Event::Ping);
            }
            Event::RoundTrip => {
                let us =
                    2 * link.base_delay_us(now) + link.wait_us(now) + self.cfg.feedback_ms * 1_000;
                self.rtt_ms = Some(smoothed_ms(self.rtt_ms, us.div_ceil(1_000)));
                agenda.add(now + ENET_PING_US, self.who, Event::RoundTrip);
            }
            Event::Report(report) => self.report(now, report),
            Event::Heard(_) => unreachable!("a download's"),
        }
    }

    fn capture(&mut self, now: u64, agenda: &mut Agenda) {
        self.captured += 1;
        let next = self.start_us + self.captured * 1_000_000 / u64::from(self.cfg.fps.max(1));
        agenda.add(next, self.who, Event::Capture);
        if !self
            .captured
            .is_multiple_of(self.cfg.phase(now / 1_000).every)
        {
            return;
        }
        self.trace.frames.push(Seen {
            at_us: now,
            kbps: self.control.encoder_kbps(),
            delay_us: None,
        });
        let jitter = u64::from(self.cfg.size_jitter_pct);
        self.newest = Some(Captured {
            index: self.trace.frames.len() - 1,
            at_us: now,
            size_pct: 100 + self.content.below(2 * jitter + 1) - jitter,
        });
        let idle = self.sending.is_none() && self.waiting.is_empty();
        self.encode(now);
        if idle && !self.waiting.is_empty() {
            agenda.add(now, self.who, Event::Send);
        }
    }

    /// Encodes the newest picture once the sender has room for it, as `check_admission` admits
    /// it: one picture is being sent, one waits, and a keyframe counts as two.
    fn encode(&mut self, now: u64) {
        let unsent = self.sending.iter().map(|s| &s.picture).chain(&self.waiting);
        let unsent: usize = unsent.map(|p| 1 + usize::from(p.keyframe)).sum();
        if unsent >= encoder_backlog::DEFAULT_LIMIT {
            return;
        }
        let Some(captured) = self.newest.take() else {
            return;
        };
        let (phase, scale) = (self.cfg.phase(captured.at_us / 1_000), captured.size_pct);
        let kbps = self.control.encoder_kbps();
        let keyframe = std::mem::take(&mut self.keyframe_due);
        let repair = !keyframe && std::mem::take(&mut self.repair_due);
        let budget = |kbps: u32| u64::from(kbps) * 125 * self.period.as_micros() as u64 / 1_000_000;
        let at = self.at(now);
        let most = self.control.raised_kbps(kbps);
        let share = &mut self.share;
        let raised = if keyframe || repair || phase.idle {
            share.end(at);
            kbps
        } else {
            let drawn = self.period * phase.every as u32;
            share.new_picture(at, Some(drawn), kbps, most)
        };
        share.sent(at);
        let allowance = budget(raised);
        let mut bytes = if phase.idle {
            1_500
        } else {
            let full = allowance * u64::from(phase.fill_pct) / 100;
            full.min(budget(phase.need_kbps)) * scale / 100
        };
        // Rate control holds the average: a large picture is paid back by the next ones, half
        // an allowance each at most.
        let large_pct = match (keyframe, repair) {
            (true, _) => self.cfg.keyframe_pct,
            (_, true) => self.cfg.repair_pct,
            _ => 0,
        };
        if large_pct > 0 {
            let large = bytes.max(allowance) * u64::from(large_pct) / 100;
            self.debt += large.saturating_sub(bytes);
            bytes = large;
        } else {
            let pay = self.debt.min(bytes / 2);
            self.debt -= pay;
            bytes -= pay;
        }
        if !phase.idle {
            bytes = bytes.max(budget(self.cfg.lowest_kbps));
        }
        let bytes = bytes.max(1);
        self.frame += 1;
        if keyframe {
            self.keyframe = self.frame;
        }
        if keyframe || repair {
            self.repaired = self.frame;
        }
        self.waiting.push_back(Picture {
            index: captured.index,
            frame: self.frame,
            captured_us: captured.at_us,
            blocks: if self.cfg.gf16 {
                use crate::fec_gf16::{Gf16Fec, plan, slice_bytes};
                let data = (bytes as usize + 8).div_ceil(slice_bytes(PACKET_SIZE).unwrap());
                let fec = Gf16Fec::of(&self.control.packetizer(keyframe || repair));
                plan(data, fec)
                    .unwrap()
                    .iter()
                    .map(|b| (b.data, b.parity))
                    .collect()
            } else {
                self.control
                    .packetizer(keyframe || repair)
                    .block_layout(bytes as usize)
            },
            keyframe,
            repair,
        });
    }

    /// The native simulation may only spend a gap once every track has drained.
    pub(super) fn pending(&self) -> usize {
        self.waiting.len()
            + usize::from(self.sending.is_some())
            + usize::from(self.newest.is_some())
    }

    /// The send thread: one batch, then the pacer's wait. The observer accounts
    /// packets in the native budget, without any control over their pace or fate.
    pub(super) fn send(
        &mut self,
        now: u64,
        link: &mut Link,
        agenda: &mut Agenda,
        mut observe: impl FnMut(u32, bool, u64, Fate, Option<u64>),
    ) {
        if self.sending.is_none() {
            let Some(picture) = self.waiting.pop_front() else {
                return;
            };
            let packets: usize = picture
                .blocks
                .iter()
                .map(|(data, parity)| data + parity)
                .sum();
            let size = (packets as u32, (packets * wire_bytes()) as u32);
            let bps =
                self.control
                    .begin(now, picture.frame, size, picture.keyframe, picture.repair);
            self.trace.packets.0 += packets as u64;
            self.trace.packets.1 += picture.blocks.iter().map(|&(_, p)| p as u64).sum::<u64>();
            self.sending = Some(Sending {
                rebuilt_us: picture.captured_us,
                picture,
                bps,
                block: 0,
                next: 0,
                got: Vec::new(),
                first_receipt: u64::MAX,
                given_up: None,
            });
        }
        let due = self.pacer.due().saturating_duration_since(self.base);
        let due = due.as_micros() as u64;
        if due > now {
            let missed = u64::from(self.rng.chance_ppm(TIMER_MISS_PPM)) * 1_000;
            let late = self.rng.below(TIMER_LATE_US) + missed;
            agenda.add(due + late, self.who, Event::Send);
            return;
        }
        let at = self.at(now);
        let s = self.sending.as_mut().unwrap();
        let limit = network_pacing::startup_batch_payload_limit_for_period_with_overhead(
            s.picture.frame,
            s.bps,
            DATAGRAM,
            network_pacing::overhead(false),
            network_pacing::recv_buf_batch_cap(self.cfg.recv_buf_kib, 64 * 1_024),
            self.period,
        );
        // A batch stays within one repair block, as the sender's slabs do.
        let (data, parity) = s.picture.blocks[s.block];
        let batch = (limit / DATAGRAM).clamp(1, data + parity - s.next);
        let back_us = link.base_delay_us(now) + self.cfg.feedback_ms * 1_000;
        for i in s.next..s.next + batch {
            let bytes = wire_bytes() as u64;
            let fate = link.offer(now, bytes);
            let arrival_us = match fate {
                Fate::Arrived(us) => self.socket.read_us(us),
                Fate::Lost | Fate::Refused => None,
            };
            observe(s.picture.frame, i < data, bytes, fate, arrival_us);
            if let Some(second) = self.trace.offered.get_mut((now / 1_000_000) as usize) {
                *second += bytes;
            }
            if let Some(us) = arrival_us {
                self.trace.delivered_bytes += bytes;
                s.got.push((us, i < data));
                // The next host ping sees the newest picture heard one
                // return trip ago. A later packet can overtake the first.
                if us < s.first_receipt
                    && self.cfg.wireless
                    && self.cfg.progress_pings
                    && self.cfg.link_rate
                    && !self.cfg.congestion
                    && self.cfg.reports
                {
                    s.first_receipt = us;
                    let progress = Report::Progress(s.picture.frame);
                    agenda.add(us + back_us, self.who, Event::Report(progress));
                }
            }
            if self.cfg.congestion && self.cfg.reports {
                self.tally.push(PacketResult {
                    sent_us: now,
                    arrival_us,
                    wire_bytes: bytes as u32,
                });
                if let Some(us) = arrival_us {
                    // The packet after a report opens the next one.
                    let opened = *self.tally_from.get_or_insert(us);
                    if us >= opened + INTERVAL_US {
                        let report = Report::Arrivals(std::mem::take(&mut self.tally));
                        agenda.add(us + back_us, self.who, Event::Report(report));
                        self.tally_from = None;
                    }
                }
            }
        }
        s.next += batch;
        self.control.traffic.packets += batch as u64;
        self.control.traffic.bytes += (batch * DATAGRAM) as u64;
        self.pacer.sent(at, batch * DATAGRAM, batch, false, s.bps);
        if s.next == data + parity {
            // The client rebuilds a block from the first packets that are enough, and reports it
            // then if data was missing. What comes later no longer counts.
            let mut got = std::mem::take(&mut s.got);
            got.sort_by_key(|&(us, _)| us);
            got.truncate(data);
            let got_data = got.iter().filter(|(_, data)| *data).count();
            let heard = got.last().map(|&(us, _)| us);
            if s.given_up.is_none() {
                if got.len() == data {
                    s.rebuilt_us = s.rebuilt_us.max(heard.unwrap_or(0));
                } else {
                    // It gives the picture up when the next block begins, or the next picture.
                    let last = s.block + 1 == s.picture.blocks.len();
                    let next = if last { self.period } else { Duration::ZERO };
                    let us = heard.unwrap_or(now + link.base_delay_us(now));
                    s.given_up = Some(us + next.as_micros() as u64);
                }
                if let Some(us) = heard
                    && got_data < data
                    && self.cfg.reports
                {
                    let status = Status {
                        frame: s.picture.frame,
                        highest_received: 0,
                        next_contiguous: 0,
                        missing_before_highest: 0,
                        data: data as u16,
                        parity: parity as u16,
                        received_data: got_data as u16,
                        received_parity: (got.len() - got_data) as u16,
                        percentage: self.control.fec.percent() as u8,
                        block: s.block as u8,
                        blocks: s.picture.blocks.len() as u8,
                    };
                    let report = Report::Status(status, s.picture.keyframe);
                    agenda.add(
                        s.given_up.unwrap_or(us) + back_us,
                        self.who,
                        Event::Report(report),
                    );
                }
            }
            s.next = 0;
            s.block += 1;
        }
        if s.block == s.picture.blocks.len() {
            let s = self.sending.take().unwrap();
            let frame = s.picture.frame;
            if s.given_up.is_none() && (s.picture.keyframe || s.picture.repair) {
                self.unshown = None;
            }
            if let Some(us) = s.given_up {
                let first = *self.unshown.get_or_insert(frame);
                let report = Report::Lost(first, frame);
                agenda.add(us + back_us, self.who, Event::Report(report));
            } else if self.unshown.is_none() {
                let seen = &mut self.trace.frames[s.picture.index];
                seen.delay_us = Some(s.rebuilt_us - s.picture.captured_us);
            }
            self.encode(now);
        }
        if self.sending.is_some() || !self.waiting.is_empty() {
            agenda.add(now + SEND_CALL_US, self.who, Event::Send);
        }
    }

    fn report(&mut self, now: u64, report: Report) {
        match report {
            Report::Progress(frame) => self.latest_seen = self.latest_seen.max(frame),
            Report::Status(status, keyframe) => {
                if let Some((from, to)) = self.control.status(now, &status, keyframe) {
                    self.trace
                        .decisions
                        .log(now, format_args!("fec {from} {to}"));
                }
            }
            Report::Lost(first, last) => {
                self.control.invalidated(now, first, last);
                // As `ltr.rs` answers: a repair on its way is enough, and a loss right after a
                // keyframe leaves no older picture to predict from.
                if last >= self.repaired {
                    if first > self.keyframe {
                        self.repair_due = true;
                    } else {
                        self.keyframe_due = true;
                        self.control.keyframe_requested(now);
                    }
                }
            }
            Report::Arrivals(packets) => self.control.congestion.on_packets(now, &packets),
        }
    }

    /// The control loop's pass over the controllers.
    fn tick(&mut self, now: u64) {
        let rtt = Duration::from_millis(self.rtt_ms.unwrap_or(0));
        let changes = self.control.tick(now, rtt);
        let trace = &mut self.trace;
        if let Some((from, to)) = changes.fec {
            trace.decisions.log(now, format_args!("fec {from} {to}"));
        }
        if let Some(step) = changes.pacing {
            let to = step.new_bps / 1_000;
            trace.decisions.log(now, format_args!("pace {to}"));
        }
        if let Some(change) = changes.link {
            use link_rate::ChangeKind;
            match change.kind {
                ChangeKind::StepDown | ChangeKind::Floor => trace.cuts += 1,
                ChangeKind::Probe => trace.probes += 1,
                ChangeKind::ProbeFailed => trace.failed_probes += 1,
                ChangeKind::EncoderFloor | ChangeKind::Full => {}
            }
            let (kind, to) = (change.kind, change.to_kbps);
            trace.decisions.log(now, format_args!("lr {kind:?} {to}"));
        }
        if let Some(change) = changes.congestion {
            use congestion::ChangeKind;
            if matches!(change.kind, ChangeKind::Overuse | ChangeKind::Loss) {
                trace.cuts += 1;
            }
            let (kind, to) = (change.kind, change.to_bps / 1_000);
            trace.decisions.log(now, format_args!("cc {kind:?} {to}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_socket_overflows_only_while_nobody_reads_it() {
        let mut socket = Socket {
            packets: 119,
            seed: 1,
            unread: 0,
        };
        // A packet every 100 µs is 160 in the 16 ms the reader is away; one every 200 µs is 80.
        let mut lost = |every: u64| {
            (0..10_000_000 / every)
                .filter(|n| socket.read_us(n * every).is_none())
                .count()
        };
        assert_eq!(lost(200), 0);
        assert!((400..=420).contains(&lost(100)));
    }
}
