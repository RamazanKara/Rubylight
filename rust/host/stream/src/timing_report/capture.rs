//! Only the recorder worker owns this window. All picture times use the same
//! private origin, including stages a little before the start request.
use crate::state::Session;
use butterpollo_session::session::timing_report::Sample;
use rubylight_native_api::timing_report::*;
use std::{collections::VecDeque, sync::atomic::Ordering::Relaxed, time::Instant};

pub struct Window {
    pub start: Instant,
    pub rows: VecDeque<(i64, Host)>,
    pub seconds: VecDeque<Second>,
    pub origins: VecDeque<Origin>,
    pub lost: u64,
    pub segment: i64,
    pub reset: Option<Instant>,
    previous: [u64; 7],
    last_second: i64,
    sent_in_window: i64,
}

fn micros(at: Instant, start: Instant) -> i64 {
    if at >= start {
        (at - start).as_micros() as i64
    } else {
        -((start - at).as_micros() as i64)
    }
}

impl Window {
    pub fn new(start: Instant) -> Self {
        Self {
            start,
            rows: VecDeque::new(),
            seconds: VecDeque::new(),
            origins: VecDeque::new(),
            lost: 0,
            segment: 0,
            reset: None,
            previous: [0; 7],
            last_second: 0,
            sent_in_window: 0,
        }
    }
    pub fn start_counts(&mut self, s: &Session) {
        self.previous = counts(s);
        let seed = match s.launch.transport {
            super::Transport::Native => s
                .timing_report
                .native
                .get()
                .and_then(std::sync::Weak::upgrade)
                .and_then(|native| native.next_picture()),
            super::Transport::GameStream => s.media_epoch.try_read().ok().and_then(|epoch| {
                let wire = s
                    .stats
                    .video_frame
                    .load(std::sync::atomic::Ordering::Acquire);
                epoch.map(|start| (wire.max(1) as u32, 0, s.roams(), start))
            }),
            _ => None,
        };
        if let Some((wire, epoch, path, start)) = seed {
            self.origins.push_back(Origin {
                segment: 0,
                wire,
                epoch,
                path,
                base_us: micros(self.start, start),
                at_us: 0,
            });
        }
    }
    pub fn expire(&mut self, at: i64) {
        let first = at - WINDOW_US;
        while self.rows.front().is_some_and(|(t, _)| *t < first) {
            self.rows.pop_front();
        }
        while self.seconds.front().is_some_and(|r| r.at_us < first) {
            self.seconds.pop_front();
        }
        while self.origins.len() > 1 && self.origins[1].at_us < first {
            self.origins.pop_front();
        }
    }
    pub fn add(&mut self, r: Sample, game: bool) {
        let origin = self.start;
        let us = |i| micros(i, origin);
        let at = us(r.at);
        if !(0..=DEADLINE_US).contains(&at) {
            return;
        }
        self.expire(at);
        let base_us = micros(self.start, r.clock);
        // The worker can drain both sides of a clock reset in one batch.
        let reset = self.reset.is_some_and(|boundary| r.at >= boundary);
        let changed = self.origins.back().is_some_and(|o| {
            reset || o.epoch != r.epoch || o.path != r.path || o.base_us != base_us
        });
        if changed || self.origins.is_empty() {
            let next = self.segment + i64::from(changed);
            if self.origins.len() >= MAX_ORIGINS || next > 65535 {
                self.lost += 1;
                // Keep a pending reset until its origin can be represented.
                return;
            }
            if reset {
                self.reset = None;
            }
            self.segment = next;
            self.origins.push_back(Origin {
                segment: self.segment,
                wire: r.wire,
                epoch: r.epoch,
                path: r.path,
                base_us,
                at_us: at,
            });
        }
        let picture = i64::from(r.wire.wrapping_sub(self.origins.back().unwrap().wire));
        // A picture offered before Start can complete while arming the tap.
        if picture > i64::from(i32::MAX) {
            return;
        }
        let mut h = Host {
            segment: self.segment,
            picture,
            outcome: if r.abandoned { 3 } else { 1 },
            first_sent_us: r.first.map(us),
            last_sent_us: (!r.abandoned).then_some(at),
            bytes: Some(r.bytes as i64),
            kind: Some(i64::from(r.kind)),
            data: r.shards.map(|x| x.0 as i64),
            parity: r.shards.map(|x| x.1 as i64),
            ..Default::default()
        };
        if let Some(s) = r.stamps {
            h.present_us = Some(us(s.presented));
            h.source = Some(1);
            if game && let Some(rtp) = r.rtp {
                // Pick the RTP wrap nearest this picture, before rebasing.
                let anchor = micros(s.presented, r.clock);
                let ticks = anchor * 90 / 1000;
                let delta = i64::from(rtp.wrapping_sub(ticks as u32) as i32);
                if delta.abs() < 180_000 {
                    h.game_us = Some((ticks + delta) * 1000 / 90 - base_us);
                    h.source = Some(2);
                }
            }
            h.acquired_us = Some(us(s.acquired));
            h.published_us = Some(us(s.published));
            h.claimed_us = Some(us(s.claimed));
            h.submitted_us = Some(us(s.submitted));
            h.encoded_us = Some(us(s.encoded));
            h.packetized_us = Some(us(s.packetized));
            h.prepared_us = Some(us(s.prepared));
            h.first_unit_us = s.streamed.map(|u| us(u.first_unit));
            h.early_blocks = s.streamed.map(|u| i64::from(u.early_blocks));
        }
        if !h.valid()
            || self
                .rows
                .back()
                .is_some_and(|(_, prev)| (prev.segment, prev.picture) >= (h.segment, h.picture))
        {
            self.lost += 1;
            return;
        }
        if self.rows.len() == MAX_PICTURES {
            self.rows.pop_front();
            self.lost += 1;
        }
        if self.rows.try_reserve(1).is_err() {
            self.lost += 1;
            return;
        }
        self.sent_in_window += i64::from(!r.abandoned);
        self.rows.push_back((at, h));
    }

    pub fn collect(&mut self, s: &Session, id: u64, now: Instant, final_tick: bool) {
        for row in s.timing_report.drain(id) {
            if row.at <= now || !final_tick {
                self.add(row, s.timing_report.game_present.load(Relaxed));
            }
        }
        let at = micros(now, self.start).min(DEADLINE_US);
        self.expire(at);
        if (at - self.last_second < 1_000_000 && !final_tick)
            || (at == self.last_second && !self.seconds.is_empty())
        {
            return;
        }
        let current = counts(s);
        let [
            source,
            claimed,
            sent,
            replaced,
            drops,
            key_requests,
            recovery,
        ] = std::array::from_fn(|i| Some(current[i].saturating_sub(self.previous[i]) as i64));
        self.previous = current;
        let observed = std::mem::take(&mut self.sent_in_window);
        let sent = match s.launch.transport {
            super::Transport::Native => Some(observed),
            _ => sent,
        };
        let mode = s.stream_mode();
        let c = &s.config;
        let refresh = s.measured_refresh_mhz.load(Relaxed);
        let capture = s.timing_report.capture.load(Relaxed);
        let backend = s.encoder.try_read().ok().and_then(|e| match e.as_str() {
            "amf" => Some(1),
            "nvenc" => Some(2),
            "quicksync" | "qsv" => Some(3),
            "software" => Some(4),
            "vaapi" => Some(5),
            "videotoolbox" => Some(6),
            _ => None,
        });
        let mut recent = Second::default();
        if let Some(q) = s.timing_report.recent.get() {
            while let Ok((end, row)) = q.pop() {
                if end >= self.start && end <= now {
                    recent = row;
                    recent.age_us = Some(micros(now, end));
                }
            }
        }
        let row = Second {
            at_us: at,
            segment: self.segment,
            source,
            claimed,
            sent,
            replaced,
            drops,
            key_requests,
            recovery,
            requested_width: Some(c.width.into()),
            requested_height: Some(c.height.into()),
            requested_rate_mhz: Some(c.fps_millihz().into()),
            width: Some(mode.width.into()),
            height: Some(mode.height.into()),
            rate_mhz: Some(mode.fps_millihz.into()),
            refresh_mhz: (refresh != 0).then_some(refresh.into()),
            hdr: Some(s.hdr_active.load(Relaxed).into()),
            capture: (capture != 0).then_some(capture.into()),
            codec: Some(i64::from(c.codec) + 1),
            depth: Some(c.bit_depth().into()),
            chroma: Some(c.yuv444.into()),
            slices: Some(c.slices.into()),
            backend,
            hardware: backend.map(|b| i64::from(b != 4)),
            requested_kbps: Some(c.bitrate_kbps.into()),
            kbps: Some(s.paced_bitrate().into()),
            packet_size: Some(c.packet_size as i64),
            audio_block_us: Some(i64::from(c.audio_packet_ms) * 1000),
            link: s.client_wireless().then_some(1),
            ..recent
        };
        if self.seconds.len() == MAX_SECONDS {
            self.seconds.pop_front();
        }
        if row.valid() {
            if self.seconds.try_reserve(1).is_ok() {
                self.seconds.push_back(row);
            } else {
                self.lost += 1;
            }
        }
        self.last_second = at;
    }
}

fn counts(s: &Session) -> [u64; 7] {
    let stats = &s.stats;
    let c = stats.pipeline.counts(stats.frames.load(Relaxed));
    [
        c.source,
        c.submit,
        c.output,
        stats.frames_replaced.load(Relaxed),
        stats.frames_lost_on_send.load(Relaxed),
        stats.idr_requests.load(Relaxed),
        stats.send_loss_recoveries.load(Relaxed),
    ]
}
