//! Bitrate, repair share and send speed of the pictures of one stream or one native
//! connection: [`LinkRate`], [`HostAdaptiveFec`], [`AdaptivePacing`], [`KeyframeLoss`] and the
//! congestion [`Control`], wired to each other as `rubylight-session` and the host's video
//! sender wire them today.
//!
//! Nothing in here knows how a packet travels, so the native connection can run the same value.
//! Today the ABR simulator's stream does, and its baseline watches it.
//! Times are microseconds since `base`.
//!
//! Moved out of `abr_sim/stream.rs`, whose control loop comes from Punktfunk's `abr/sim`
//! (<https://github.com/punktfunk/punktfunk>, Copyright (c) 2026 unom - Enrico Bühler, used under
//! the MIT license); modified for Rubylight in 2026 and 2027.

use std::time::{Duration, Instant};

use rubylight_wire::fec_status::Status;

use crate::{
    adaptive_pacing::{AdaptivePacing, PacingStep, Traffic},
    congestion::{self, Control},
    keyframe_loss::{KeyframeLoss, LatchKind, Latched},
    link_control::{BYTE_SHARE, LinkControl},
    link_rate::{self, LinkRate},
    network_pacing,
    packet::VideoPacketizer,
    performance::Block,
    reconfigure::Mode,
    rtsp::{FEC_STATUS_FEATURE, Negotiated},
    statistical_fec::HostAdaptiveFec,
};

/// The repair share taken off the user's bitrate, which a stream starts with, and the most the
/// host raises it to. With a client that tells the speed of its wired port only pictures that
/// repair a loss start with it, the others with [`FEC_WIRED`] (`WIRED_LAN_DEFAULT_PERCENT`).
const FEC: usize = 20;
const FEC_WIRED: usize = 10;
const FEC_MOST: usize = 50;
/// The fewest repair packets of a block, as Nightjar and Moonlight ask.
const FEC_LEAST: usize = 2;
/// The host's own port, unless its client's is faster.
const HOST_PORT_BPS: u64 = 1_000_000_000;

/// What is known of the way to the client.
#[derive(Clone, Copy, Debug, Default)]
pub struct Route {
    /// Route pacing keeps to a multiple of the bitrate.
    pub wireless: bool,
    /// Over the internet, with no speed known for the link.
    pub away: bool,
    /// The speed of the client's wired port, or the measured one; 0 for unknown.
    pub port_bps: u64,
    /// What the client's socket holds; 0 for enough.
    pub recv_buf_kib: u32,
}

/// What a pass over the controllers changed, in the order it did.
#[derive(Default)]
pub struct Changes {
    pub fec: Option<(usize, usize)>,
    pub pacing: Option<PacingStep>,
    pub link: Option<link_rate::Change>,
    pub congestion: Option<congestion::Change>,
}

pub struct PictureControl {
    pub link: LinkControl,
    pub fec: HostAdaptiveFec,
    pub loss: KeyframeLoss,
    pub pacing: AdaptivePacing,
    pub congestion: Control,
    pub traffic: Traffic,
    base: Instant,
    route: Route,
    packet_size: usize,
    period: Duration,
    requested_kbps: u32,
    /// The bitrate after both controllers' limits, and the pace congestion control sets.
    kbps: u32,
    congestion_bps: Option<u64>,
    /// [`AdaptivePacing`] owns the send speed: from the start on Wi-Fi and from afar, after
    /// losses elsewhere.
    automatic: bool,
    seeded: bool,
    last_pace: u64,
    was_fast: bool,
    last_begun: Option<u32>,
}

impl PictureControl {
    /// `congestion` needs a client that reports arrival times.
    pub fn new(
        stream: &Negotiated,
        base: Instant,
        route: Route,
        link_rate: bool,
        congestion: bool,
    ) -> Self {
        let automatic = route.wireless || route.away;
        let start_fec = if route.port_bps > 0 { FEC_WIRED } else { FEC };
        let mut loss = KeyframeLoss::new(!automatic);
        loss.set_reports_losses(stream.moonlight_features & FEC_STATUS_FEATURE != 0);
        let mut pacing = AdaptivePacing::new(automatic);
        pacing.set_wireless_unknown_link(automatic);
        pacing.set_fec_percent(start_fec);
        Self {
            link: LinkControl::new(LinkRate::new(link_rate, stream, 0, start_fec), 0),
            fec: HostAdaptiveFec::new(start_fec, FEC_MOST),
            loss,
            pacing,
            congestion: Control::new(stream, congestion, 0, false),
            traffic: Traffic::default(),
            base,
            route,
            packet_size: stream.packet_size,
            period: Mode::of(stream).period(),
            requested_kbps: stream.bitrate_kbps,
            kbps: stream.bitrate_kbps,
            congestion_bps: None,
            automatic,
            seeded: false,
            last_pace: 0,
            was_fast: false,
            last_begun: None,
        }
    }

    fn at(&self, us: u64) -> Instant {
        self.base + Duration::from_micros(us)
    }

    /// `Session::encoder_bitrate`: while repair is raised, video and repair share the budget.
    pub fn encoder_kbps(&self) -> u32 {
        if !self.fec.boosted() {
            return self.kbps;
        }
        let budget = u64::from(self.requested_kbps) * 100 / (100 - FEC as u64);
        (budget * 100 / (100 + self.fec.percent() as u64)).min(u64::from(self.kbps)) as u32
    }

    /// `Session::frame_fec_percent`.
    pub fn fec_percent(&self, recovery: bool) -> usize {
        let least = if recovery { FEC } else { 0 };
        self.fec.percent().max(least)
    }

    pub fn packetizer(&self, recovery: bool) -> VideoPacketizer {
        VideoPacketizer {
            sequence: 0,
            frame: 1,
            iv_counter: 0,
            packet_size: self.packet_size,
            fec_percent: self.fec_percent(recovery),
            min_fec: FEC_LEAST,
            key: None,
        }
    }

    /// What the route allows, what the stream needs, and the pace after losses.
    fn route(&self) -> (u64, u64, u64) {
        let (kbps, port, held) = (self.kbps, self.route.port_bps, self.route.recv_buf_kib);
        let own = port.max(HOST_PORT_BPS);
        let packetizer = self.packetizer(false);
        let needed = network_pacing::video_wire_rate_bps(&packetizer, kbps, self.period, false);
        let paced = self.route.wireless && !self.automatic;
        let route =
            network_pacing::rate_bps_following_client(0, kbps, own, paced, needed, port, true);
        let route = network_pacing::apply_recv_buf_pace_cap(route, 0, held, kbps, needed);
        let safe = network_pacing::rate_bps(0, kbps, own, true, needed);
        (route, needed, safe)
    }

    /// The most a picture may get so that it takes hardly longer to send.
    pub fn raised_kbps(&self, kbps: u32) -> u32 {
        let (route, needed, safe) = self.route();
        let bps = if self.automatic {
            self.pacing.preview_rate(route, needed, self.kbps)
        } else {
            self.loss.bps(route, safe)
        };
        let bps = bps.min(self.congestion_bps.unwrap_or(u64::MAX));
        network_pacing::raised_kbps(kbps, needed, bps, self.period)
    }

    /// The pace of the picture about to be sent, as the sender's `Pace` and
    /// `Session::video_pacing_bps` choose it. Counts include repair.
    pub fn begin(
        &mut self,
        now_us: u64,
        frame: u32,
        (packets, wire_bytes): (u32, u32),
        keyframe: bool,
        repair: bool,
    ) -> u64 {
        let at = self.at(now_us);
        let (route, needed, safe) = self.route();
        let (kbps, recovery) = (self.kbps, keyframe || repair);
        let mut bps = route;
        if self.automatic {
            self.pacing.set_fec_percent(self.fec.percent());
            bps = self.pacing.rate(route, needed, kbps);
            self.seeded = true;
            if recovery {
                bps = self.pacing.preview_rate(route, needed, kbps);
            }
        }
        if let Some(limit) = self.congestion_bps {
            bps = bps.min(limit);
        }
        self.loss.sending_at(frame, keyframe, at);
        if !(self.automatic && self.seeded) {
            bps = self.loss.bps(bps, safe);
        }
        let Route { wireless, away, .. } = self.route;
        if recovery {
            bps = network_pacing::recovery_pace_bps(bps, safe, 0, false, wireless, away);
        }
        if self.automatic && !(wireless || away) {
            self.last_pace = bps;
        } else if !self.loss.latched() && !self.automatic {
            self.last_pace = if bps > safe { bps } else { 0 };
        }
        self.was_fast = bps > safe;
        if keyframe {
            self.link.rate.on_keyframe_sent(frame, at);
        }
        if self.loss.take_lifted().is_some() {
            self.link.rate.on_unlatch(at, self.was_fast);
        }
        self.link.rate.on_sent(frame, packets, wire_bytes, at);
        self.last_begun = Some(frame);
        self.traffic.frames += 1;
        bps
    }

    /// One validated, deduplicated block report. Returns a change of the repair share.
    pub fn status(
        &mut self,
        now_us: u64,
        status: &Status,
        keyframe: bool,
    ) -> Option<(usize, usize)> {
        let (at, period) = (self.at(now_us), self.period);
        let last = self.last_begun.unwrap_or(0);
        let failed = status.received_data + status.received_parity < status.data;
        let network = failed && self.loss.network_loss(status.frame, at);
        let latched = failed
            .then(|| self.loss.unrecoverable(status.frame, last, period, at))
            .flatten();
        // Match Session::link_status_parsed even during the first keyframe's grace period.
        let startup_loss = failed && !network && self.loss.startup_window(at);
        self.link.rate.on_status(status, at);
        if (network || startup_loss) && self.link.rate.frame_lost(status) {
            if startup_loss {
                self.link.rate.on_startup_loss(status, at);
            } else {
                self.link.rate.on_unrecoverable(status.frame, keyframe, at);
            }
        }
        if let Some(latched) = latched {
            self.latched(latched, at);
        }
        let fec = failed
            .then(|| {
                self.fec
                    .on_unrecoverable(status.frame, at, self.traffic.packets)
            })
            .flatten();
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
        self.pacing
            .on_block_kind(status.frame, last, period, block, keyframe);
        fec
    }

    /// The client could not show `first..=last` and asks for a picture that repairs them.
    pub fn invalidated(&mut self, now_us: u64, first: u32, last: u32) {
        let at = self.at(now_us);
        let network = self.loss.network_request(at);
        self.link
            .rate
            .on_invalidation(u64::from(first), u64::from(last), network, at);
    }

    /// No older picture is left to predict from: the client needs a keyframe.
    pub fn keyframe_requested(&mut self, now_us: u64) {
        let at = self.at(now_us);
        if let Some(latched) = self.loss.requested(at) {
            self.latched(latched, at);
        }
    }

    pub fn ping(&mut self, now_us: u64, payload: &[u8]) {
        let at = self.at(now_us);
        self.link.rate.on_ping(at, payload);
        self.pacing.on_ping(at, payload);
    }

    /// Losses slowed the stream.
    fn latched(&mut self, latched: Latched, at: Instant) {
        let last = self.last_begun.unwrap_or(0);
        self.link
            .rate
            .on_latch(at, self.was_fast, !latched.confirmed);
        if latched.kind == LatchKind::Sustained
            && !latched.host_only
            && self.loss.reports_losses()
            && !(self.route.wireless || self.route.away)
        {
            // Losses went on: the send speed is measured from here, as on Wi-Fi.
            let pace = (self.last_pace > 0).then_some(self.last_pace);
            if !self.automatic {
                self.pacing = AdaptivePacing::new_after_loss(Some(last), pace);
                self.automatic = true;
                self.seeded = false;
            } else if self.pacing.confirm_remembered_loss(Some(last), pace) {
                self.seeded = false;
            }
            self.pacing.set_fec_percent(self.fec.percent());
        }
    }

    /// The control loop's pass over the controllers: `Session::tick_link_rate`, then
    /// `Session::tick_congestion`.
    pub fn tick(&mut self, now_us: u64, rtt: Duration) -> Changes {
        let (at, period) = (self.at(now_us), self.period);
        let mut changes = Changes {
            fec: self.fec.tick(at, self.traffic.packets),
            ..Changes::default()
        };
        let fec = self.fec.percent();
        let current = self.kbps;
        self.pacing.set_fec_percent(fec);
        changes.pacing =
            self.pacing
                .tick_step(at, self.traffic, self.last_begun, period, current, rtt);
        let (frames, bytes) = (self.traffic.frames, self.traffic.bytes);
        let busy = self
            .link
            .busy(at, frames, bytes, period, current, BYTE_SHARE);
        let held = self
            .congestion
            .link_wanted
            .is_some_and(|wanted| current < wanted);
        self.link.rate.set_probe_capped(held);
        let target = self.link.rate.tick(at, rtt, fec, period, current, busy);
        self.kbps = target.unwrap_or(self.requested_kbps);
        changes.link = self.link.rate.take_change();
        if self.congestion.active() {
            self.congestion.link_wanted = target;
            self.kbps = self.congestion.combine(current);
            let (source, running, before) =
                (self.link.source_share(), self.encoder_kbps(), self.kbps);
            self.congestion_bps = self
                .congestion
                .tick(now_us, rtt, fec, period, source, running);
            self.kbps = self.congestion.combine(before);
            if target.is_some_and(|wanted| self.kbps < wanted)
                && let Some(previous) = self.link.rate.cap_probe(at, fec, period)
            {
                self.congestion.link_wanted = Some(previous);
                self.kbps = self.congestion.combine(before);
            }
            changes.congestion = self.congestion.take_change();
        }
        changes
    }
}
