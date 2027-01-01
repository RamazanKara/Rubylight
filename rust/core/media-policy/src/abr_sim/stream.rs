//! One Rubylight stream on the simulator's link: the host's own controllers and sender, wired as
//! `rubylight-session` and the host's video sender wire them, and the reports of its client.
//! `RecvBurst`, which lets some pictures skip the pace of a small buffer, is left out.
//!
//! The control loop comes from Punktfunk's `abr/sim` (<https://github.com/punktfunk/punktfunk>,
//! Copyright (c) 2026 unom - Enrico Bühler, used under the MIT license); modified for Rubylight
//! in 2026.
//!
//! The controllers are the production ones: [`LinkRate`] (bitrate), [`HostAdaptiveFec`]
//! (repair packets), [`AdaptivePacing`] and [`KeyframeLoss`] (send speed), the optional
//! congestion [`Control`], [`BitrateShare`] (what a slower game's pictures get), and the sender's
//! [`Pacer`] with its batches.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::link::{Fate, Link};
use super::{Agenda, Event, Fnv, Rng, StreamCfg, Who};
use crate::adaptive_pacing::{AdaptivePacing, Traffic};
use crate::congestion::{self, Control, PacketResult};
use crate::encoder_backlog;
use crate::keyframe_loss::{KeyframeLoss, LatchKind, Latched};
use crate::link_control::{BYTE_SHARE, LinkControl};
use crate::link_rate::{self, LinkRate};
use crate::network_pacing::{self, Pacer};
use crate::packet::VideoPacketizer;
use crate::performance::Block;
use crate::rtsp::{FEC_STATUS_FEATURE, Negotiated};
use crate::statistical_fec::HostAdaptiveFec;
use crate::stream_policy::BitrateShare;
use rubylight_protocol::transport_feedback::INTERVAL_US;
use rubylight_wire::fec_status::Status;

/// The repair share taken off the user's bitrate, which a stream starts with, and the most the
/// host raises it to. With a client that tells the speed of its wired port only pictures that
/// repair a loss start with it, the others with [`FEC_WIRED`] (`WIRED_LAN_DEFAULT_PERCENT`).
const FEC: usize = 20;
const FEC_WIRED: usize = 10;
const FEC_MOST: usize = 50;
/// The fewest repair packets of a block, as Nightjar and Moonlight ask.
const FEC_LEAST: usize = 2;
/// Nightjar's packet size, the datagram with its RTP header, and that on the wire.
const PACKET_SIZE: usize = 1392;
const DATAGRAM: usize = PACKET_SIZE + 16;
fn wire_bytes() -> usize {
    DATAGRAM + network_pacing::overhead(false)
}
/// The host's own port, unless its client's is faster.
const HOST_PORT_BPS: u64 = 1_000_000_000;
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

/// The host's controllers and the few flags the session keeps between them.
struct Host {
    link: LinkControl,
    fec: HostAdaptiveFec,
    loss: KeyframeLoss,
    pacing: AdaptivePacing,
    /// [`AdaptivePacing`] owns the send speed: from the start on Wi-Fi and from afar, after
    /// losses elsewhere.
    automatic: bool,
    seeded: bool,
    last_pace: u64,
    was_fast: bool,
    /// The session's bitrate, after both controllers' limits, and the pace congestion control sets.
    kbps: u32,
    congestion: Control,
    congestion_bps: Option<u64>,
    share: BitrateShare,
}

impl Host {
    fn new(cfg: &StreamCfg, stream: &Negotiated, period: Duration) -> Self {
        let automatic = cfg.wireless || cfg.away;
        let start_fec = if cfg.port_mbps > 0 { FEC_WIRED } else { FEC };
        let mut loss = KeyframeLoss::new(!automatic);
        loss.set_reports_losses(cfg.reports);
        let mut pacing = AdaptivePacing::new(automatic);
        pacing.set_wireless_unknown_link(automatic);
        pacing.set_fec_percent(start_fec);
        Host {
            link: LinkControl::new(LinkRate::new(cfg.link_rate, stream, 0, start_fec), 0),
            fec: HostAdaptiveFec::new(start_fec, FEC_MOST),
            loss,
            pacing,
            automatic,
            seeded: false,
            last_pace: 0,
            was_fast: false,
            kbps: cfg.requested_kbps,
            congestion: Control::new(stream, cfg.congestion, 0, false),
            congestion_bps: None,
            share: BitrateShare::new(period),
        }
    }

    /// `Session::encoder_bitrate`: while repair is raised, video and repair share the budget.
    fn encoder_kbps(&self, requested: u32) -> u32 {
        if !self.fec.boosted() {
            return self.kbps;
        }
        let budget = u64::from(requested) * 100 / (100 - FEC as u64);
        (budget * 100 / (100 + self.fec.percent() as u64)).min(u64::from(self.kbps)) as u32
    }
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
    host: Host,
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
    traffic: Traffic,
    last_begun: Option<u32>,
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
            host: Host::new(cfg, &stream, period),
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
            traffic: Traffic::default(),
            last_begun: None,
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

    /// `Session::frame_fec_percent`.
    fn share(&self, recovery: bool) -> usize {
        let least = if recovery { FEC } else { 0 };
        self.host.fec.percent().max(least)
    }

    fn packetizer(&self, recovery: bool) -> VideoPacketizer {
        VideoPacketizer {
            sequence: 0,
            frame: 1,
            iv_counter: 0,
            packet_size: PACKET_SIZE,
            fec_percent: self.share(recovery),
            min_fec: FEC_LEAST,
            key: None,
        }
    }

    pub(super) fn on(&mut self, now: u64, event: Event, link: &mut Link, agenda: &mut Agenda) {
        match event {
            Event::Capture => self.capture(now, agenda),
            Event::Send => self.send(now, link, agenda),
            Event::Tick => {
                self.tick(now);
                agenda.add(now + TICK_US, self.who, Event::Tick);
            }
            Event::Ping => {
                let at = self.at(now);
                let ping = rubylight_protocol::control::progress_ping(self.latest_seen);
                self.host.link.rate.on_ping(at, &ping);
                self.host.pacing.on_ping(at, &ping);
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
            kbps: self.host.encoder_kbps(self.cfg.requested_kbps),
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
        let kbps = self.host.encoder_kbps(self.cfg.requested_kbps);
        let keyframe = std::mem::take(&mut self.keyframe_due);
        let repair = !keyframe && std::mem::take(&mut self.repair_due);
        let budget = |kbps: u32| u64::from(kbps) * 125 * self.period.as_micros() as u64 / 1_000_000;
        let at = self.at(now);
        let most = self.raised_kbps(kbps);
        let share = &mut self.host.share;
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
                let fec = Gf16Fec::of(&self.packetizer(keyframe || repair));
                plan(data, fec)
                    .unwrap()
                    .iter()
                    .map(|b| (b.data, b.parity))
                    .collect()
            } else {
                self.packetizer(keyframe || repair)
                    .block_layout(bytes as usize)
            },
            keyframe,
            repair,
        });
    }

    /// What the route allows, what the stream needs, and the pace after losses.
    fn route(&self) -> (u64, u64, u64) {
        let kbps = self.host.kbps;
        let port = u64::from(self.cfg.port_mbps) * 1_000_000;
        let own = port.max(HOST_PORT_BPS);
        let packetizer = self.packetizer(false);
        let needed = network_pacing::video_wire_rate_bps(&packetizer, kbps, self.period, false);
        let paced = self.cfg.wireless && !self.host.automatic;
        let route =
            network_pacing::rate_bps_following_client(0, kbps, own, paced, needed, port, true);
        let held = self.cfg.recv_buf_kib;
        let route = network_pacing::apply_recv_buf_pace_cap(route, 0, held, kbps, needed);
        let safe = network_pacing::rate_bps(0, kbps, own, true, needed);
        (route, needed, safe)
    }

    /// The most a picture may get so that it takes hardly longer to send.
    fn raised_kbps(&self, kbps: u32) -> u32 {
        let ((route, needed, safe), host) = (self.route(), &self.host);
        let bps = if host.automatic {
            host.pacing.preview_rate(route, needed, host.kbps)
        } else {
            host.loss.bps(route, safe)
        };
        let bps = bps.min(host.congestion_bps.unwrap_or(u64::MAX));
        network_pacing::raised_kbps(kbps, needed, bps, self.period)
    }

    /// The pace of one picture, as the sender's `Pace` and `Session::video_pacing_bps` choose it.
    fn pace(&mut self, picture: &Picture, now: u64) -> u64 {
        let (wireless, at) = (self.cfg.wireless, self.at(now));
        let (route, needed, safe) = self.route();
        let host = &mut self.host;
        let kbps = host.kbps;
        let mut base = route;
        if host.automatic {
            host.pacing.set_fec_percent(host.fec.percent());
            base = host.pacing.rate(route, needed, kbps);
            host.seeded = true;
            if picture.keyframe || picture.repair {
                base = host.pacing.preview_rate(route, needed, kbps);
            }
        }
        if let Some(limit) = host.congestion_bps {
            base = base.min(limit);
        }
        host.loss.sending_at(picture.frame, picture.keyframe, at);
        let mut bps = if host.automatic && host.seeded {
            base
        } else {
            host.loss.bps(base, safe)
        };
        if picture.keyframe || picture.repair {
            bps = network_pacing::recovery_pace_bps(bps, safe, 0, false, wireless, self.cfg.away);
        }
        if host.automatic && !(wireless || self.cfg.away) {
            host.last_pace = bps;
        } else if !host.loss.latched() && !host.automatic {
            host.last_pace = if bps > safe { bps } else { 0 };
        }
        host.was_fast = bps > safe;
        if picture.keyframe {
            host.link.rate.on_keyframe_sent(picture.frame, at);
        }
        if host.loss.take_lifted().is_some() {
            host.link.rate.on_unlatch(at, host.was_fast);
        }
        bps
    }

    /// The send thread: one batch, then the pacer's wait.
    fn send(&mut self, now: u64, link: &mut Link, agenda: &mut Agenda) {
        if self.sending.is_none() {
            let Some(picture) = self.waiting.pop_front() else {
                return;
            };
            let bps = self.pace(&picture, now);
            let packets: usize = picture
                .blocks
                .iter()
                .map(|(data, parity)| data + parity)
                .sum();
            let wire = (packets * wire_bytes()) as u32;
            let at = self.at(now);
            self.host
                .link
                .rate
                .on_sent(picture.frame, packets as u32, wire, at);
            self.last_begun = Some(picture.frame);
            self.traffic.frames += 1;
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
            let arrival_us = match link.offer(now, bytes) {
                Fate::Arrived(us) => self.socket.read_us(us),
                Fate::Lost | Fate::Refused => None,
            };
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
        self.traffic.packets += batch as u64;
        self.traffic.bytes += (batch * DATAGRAM) as u64;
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
                        percentage: self.host.fec.percent() as u8,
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
        let at = self.at(now);
        match report {
            Report::Progress(frame) => self.latest_seen = self.latest_seen.max(frame),
            Report::Status(status, keyframe) => self.status(&status, keyframe, now),
            Report::Lost(first, last) => {
                let host = &mut self.host;
                let network = host.loss.network_request(at);
                let (from, to) = (u64::from(first), u64::from(last));
                host.link.rate.on_invalidation(from, to, network, at);
                // As `ltr.rs` answers: a repair on its way is enough, and a loss right after a
                // keyframe leaves no older picture to predict from.
                if last >= self.repaired {
                    if first > self.keyframe {
                        self.repair_due = true;
                    } else {
                        self.keyframe_due = true;
                        if let Some(latched) = host.loss.requested(at) {
                            self.latched(latched, at);
                        }
                    }
                }
            }
            Report::Arrivals(packets) => self.host.congestion.on_packets(now, &packets),
        }
    }

    fn status(&mut self, status: &Status, keyframe: bool, now: u64) {
        let (at, period) = (self.at(now), self.period);
        let last = self.last_begun.unwrap_or(0);
        let failed = status.received_data + status.received_parity < status.data;
        let host = &mut self.host;
        let network = failed && host.loss.network_loss(status.frame, at);
        let latched = failed
            .then(|| host.loss.unrecoverable(status.frame, last, period, at))
            .flatten();
        // Match Session::link_status_parsed even during the first keyframe's grace period.
        let startup_loss = failed && !network && host.loss.startup_window(at);
        host.link.rate.on_status(status, at);
        if (network || startup_loss) && host.link.rate.frame_lost(status) {
            if startup_loss {
                host.link.rate.on_startup_loss(status, at);
            } else {
                host.link.rate.on_unrecoverable(status.frame, keyframe, at);
            }
        }
        if let Some(latched) = latched {
            self.latched(latched, at);
        }
        let host = &mut self.host;
        let sent = self.traffic.packets;
        if failed && let Some((from, to)) = host.fec.on_unrecoverable(status.frame, at, sent) {
            self.trace
                .decisions
                .log(now, format_args!("fec {from} {to}"));
        }
        let block = if failed {
            Block::Unrecoverable
        } else if status.received_data < status.data {
            Block::Recovered {
                lost: status.data - status.received_data,
                data: status.data,
            }
        } else {
            Block::Clean
        };
        host.pacing
            .on_block_kind(status.frame, last, period, block, keyframe);
    }

    /// Losses slowed the stream.
    fn latched(&mut self, latched: Latched, at: Instant) {
        let (host, last) = (&mut self.host, self.last_begun.unwrap_or(0));
        host.link
            .rate
            .on_latch(at, host.was_fast, !latched.confirmed);
        if latched.kind == LatchKind::Sustained
            && !latched.host_only
            && self.cfg.reports
            && !(self.cfg.wireless || self.cfg.away)
        {
            // Losses went on: the send speed is measured from here, as on Wi-Fi.
            let pace = (host.last_pace > 0).then_some(host.last_pace);
            if !host.automatic {
                host.pacing = AdaptivePacing::new_after_loss(Some(last), pace);
                host.automatic = true;
                host.seeded = false;
            } else if host.pacing.confirm_remembered_loss(Some(last), pace) {
                host.seeded = false;
            }
            host.pacing.set_fec_percent(host.fec.percent());
        }
    }

    /// The control loop's pass over the controllers.
    fn tick(&mut self, now: u64) {
        let (at, period, trace) = (self.at(now), self.period, &mut self.trace);
        let rtt = Duration::from_millis(self.rtt_ms.unwrap_or(0));
        let host = &mut self.host;
        if let Some((from, to)) = host.fec.tick(at, self.traffic.packets) {
            trace.decisions.log(now, format_args!("fec {from} {to}"));
        }
        let fec = host.fec.percent();
        let current = host.kbps;
        host.pacing.set_fec_percent(fec);
        let last = self.last_begun;
        if let Some(step) = host
            .pacing
            .tick_step(at, self.traffic, last, period, current, rtt)
        {
            let to = step.new_bps / 1_000;
            trace.decisions.log(now, format_args!("pace {to}"));
        }
        let (frames, bytes) = (self.traffic.frames, self.traffic.bytes);
        let busy = host
            .link
            .busy(at, frames, bytes, period, current, BYTE_SHARE);
        // `Session::tick_link_rate`, then `Session::tick_congestion`.
        let held = host.congestion.link_wanted;
        let held = held.is_some_and(|wanted| current < wanted);
        host.link.rate.set_probe_capped(held);
        let target = host.link.rate.tick(at, rtt, fec, period, current, busy);
        host.kbps = target.unwrap_or(self.cfg.requested_kbps);
        if let Some(change) = host.link.rate.take_change() {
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
        if host.congestion.active() {
            host.congestion.link_wanted = target;
            host.kbps = host.congestion.combine(current);
            let (source, running) = (
                host.link.source_share(),
                host.encoder_kbps(self.cfg.requested_kbps),
            );
            let (congestion, before) = (&mut host.congestion, host.kbps);
            host.congestion_bps = congestion.tick(now, rtt, fec, period, source, running);
            host.kbps = congestion.combine(before);
            if target.is_some_and(|wanted| host.kbps < wanted)
                && let Some(previous) = host.link.rate.cap_probe(at, fec, period)
            {
                congestion.link_wanted = Some(previous);
                host.kbps = congestion.combine(before);
            }
            if let Some(change) = congestion.take_change() {
                use congestion::ChangeKind;
                if matches!(change.kind, ChangeKind::Overuse | ChangeKind::Loss) {
                    trace.cuts += 1;
                }
                let (kind, to) = (change.kind, change.to_bps / 1_000);
                trace.decisions.log(now, format_args!("cc {kind:?} {to}"));
            }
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
