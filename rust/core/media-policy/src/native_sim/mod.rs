//! Seeded, paired native budget simulations. Reuses abr_sim's link, air, Cubic
//! download, socket, RNG and single-stream reference (Punktfunk abr/sim, Copyright
//! (c) 2026 unom - Enrico Bühler, MIT). See baseline.rs for the matrix and units.

mod baseline;
mod direct;
mod path;

use super::{LATE_US, LinkCfg, Rng, StreamCfg};
use crate::{
    native_budget::Pictures,
    stream_settings::{FEC_STATUS_FEATURE, Negotiated},
};
use path::{Pipe, Report};
use rubylight_wire::{
    fec_status::Status,
    native_budget::Class::{self, *},
};
use std::{collections::BTreeMap, time::Instant};

const END: u64 = 20_000_000;
const CLEAN: u64 = 1_500_000;
const START: u64 = 500_000;
const DRAIN: u64 = 500_000;
const MOVE: u64 = 1_000_000;
const DATAGRAM: u64 = 1_408; // after size discovery, as in abr_sim
const WIRE: u64 = DATAGRAM + 66;
const STEP: u64 = 100;

#[derive(Clone, Copy, Debug)]
struct Case {
    mbps: u32,
    fps: u32,
    rtt: u64,
    loss: i32, // negative for bursts
    queue: u64,
    tracks: u16,
    requested: u32,
    seed: u64,
    stress: &'static str,
}

impl Case {
    fn seed(self) -> u64 {
        556 + self.seed
            + u64::from(self.mbps) * 123
            + u64::from(self.fps) * 57
            + self.rtt * 301
            + self.queue
    }

    fn buffer(self) -> u32 {
        if matches!(self.stress, "small" | "busy" | "internet") {
            256
        } else {
            0
        }
    }

    fn end(self) -> u64 {
        if self.stress == "recover" {
            END + CLEAN
        } else {
            END
        }
    }

    fn link(self, up: bool) -> LinkCfg {
        let ppm = self.loss.unsigned_abs() * 10_000;
        LinkCfg {
            capacity: if self.stress == "fall" {
                vec![(0, 150_000), (1_000, 60_000)]
            } else {
                vec![(0, self.mbps * 1_000)]
            },
            swings: (self.stress == "swing").then_some(super::link::RESTAURANT),
            loss_until_us: if self.stress == "recover" {
                CLEAN
            } else {
                u64::MAX
            },
            base_delay_ms: self.rtt / 2,
            buffer_ms: self.queue,
            loss_ppm: if self.loss > 0 { ppm } else { 0 },
            // Gilbert-Elliott. Mean burst of four, stationary loss ppm.
            burst_in_ppm: if self.loss < 0 {
                250_000 * (ppm / 100) / ((1_000_000 - ppm) / 100)
            } else {
                0
            },
            burst_out_ppm: 250_000,
            burst_loss_ppm: 1_000_000,
            neighbours: (self.stress == "air" && !up).then_some(0),
            downloads: usize::from(self.stress == "cubic" && !up),
            moves: (self.stress == "move").then_some((MOVE / 1_000, self.rtt / 2 + 5)),
            ..LinkCfg::default()
        }
    }

    fn stream(self) -> StreamCfg {
        StreamCfg {
            requested_kbps: self.mbps * self.requested * 10,
            fps: self.fps,
            port_mbps: self.mbps,
            congestion: true,
            recv_buf_kib: self.buffer(),
            ..StreamCfg::default()
        }
    }

    fn period(self) -> u64 {
        1_000_000 / u64::from(self.fps)
    }

    fn changing(self) -> bool {
        matches!(self.stress, "swing" | "fall" | "cubic")
    }
}

#[derive(Default, Debug)]
struct Quality {
    rate: u64,
    shown: Vec<u64>,
    completed: Vec<u64>,
    hidden: u64,
}

impl Quality {
    fn add(&mut self, captured: u64, kbps: u32, delay: Option<u64>) {
        self.rate += u64::from(kbps);
        if let Some(us) = delay {
            self.shown.push(us);
            self.completed.push(captured + us);
        } else {
            self.hidden += 1;
        }
    }

    fn mean(&self) -> u64 {
        self.rate / (self.shown.len() as u64 + self.hidden).max(1)
    }

    fn hitches(&self) -> u64 {
        let median = baseline::percentile(self.shown.clone(), 50);
        self.shown
            .iter()
            .filter(|&&d| d > median.saturating_add(LATE_US))
            .count() as u64
    }
}

#[derive(Default)]
struct Trace {
    // Handoff to send, handoff to receipt. Never substitute zero for a lost sample.
    input: Vec<(u64, Option<u64>)>,
    sound: Vec<(u64, Option<u64>)>,
    mic: Vec<(u64, Option<u64>)>,
    answer: u64,
    answers: u64,
    acks: u64,
    download: u64,
    file_kbps: [u64; 2],
    tracks: Vec<Quality>,
    end_kbps: u64,
    recovered_us: u64,
    pictures: Vec<Option<u64>>,
    stop: u64,
    unsent: usize,
    drops: [u64; 2],
    initial_drops: u64,
    files: [(u64, u64); 2],
    retries: u64,
    usb: u64,
}

struct Frame {
    captured: u64,
    first: u32,
    track: u16,
    kbps: u32,
    status: Status,
    recovery: bool,
    wire: u64,
    sent: u16,
    done: Option<u64>,
    gap: Vec<u64>,
}

impl Frame {
    fn receive(&mut self, at: u64, data: bool) {
        if self.done.is_some() {
            return;
        }
        let s = &mut self.status;
        if data {
            s.received_data += 1;
        } else {
            s.received_parity += 1;
        }
        if s.received_data + s.received_parity == s.data {
            self.done = Some(at);
        }
    }
}

enum Message {
    Probe,
    Report(Report),
    Gap(Vec<u64>),
    Status(usize),
    Ack { through: u64, arrived: u64 },
}

struct Work {
    at: u64,
    class: Class,
    bytes: u64,
    message: Option<Message>,
}

impl Work {
    fn small(at: u64, class: Class, bytes: u64) -> Self {
        Self {
            at,
            class,
            bytes,
            message: None,
        }
    }
}

#[derive(Clone, Default)]
struct Track {
    repair: bool,
    repaired: u32,
    missing: Option<u32>,
    debt: u64,
}

struct Run {
    case: Case,
    mode: Negotiated,
    policy: Pictures,
    pipe: [Pipe; 2],
    ready: [Vec<Work>; 2],
    incoming: BTreeMap<u64, Vec<(usize, Message)>>,
    frames: Vec<Frame>,
    sending: usize,
    retries: Vec<u64>,
    trace: Trace,
    tracks: Vec<Track>,
    newest: Option<(u64, u64)>,
}

impl Run {
    fn report(&mut self, side: usize, at: u64, message: Message, bytes: u64) {
        self.ready[1 - side].push(Work {
            at,
            class: Feedback,
            message: Some(message),
            bytes,
        });
    }

    fn hear(&mut self, now: u64) {
        while let Some((&at, _)) = self.incoming.first_key_value()
            && at <= now
        {
            for (side, message) in self.incoming.pop_first().unwrap().1 {
                let pipe = &mut self.pipe[side];
                match message {
                    Message::Report(r) => {
                        pipe.path = r.path;
                        if side == 0 {
                            self.policy.feedback(
                                &mut pipe.send,
                                now,
                                r.path,
                                &r.samples,
                                r.stride,
                                100 + 2 * r.samples.len(),
                            );
                        } else {
                            pipe.send.feedback(now, r.path);
                        }
                    }
                    Message::Gap(missing) => self.retries.extend(missing),
                    Message::Probe => unreachable!("answered by the peer"),
                    Message::Ack { through, arrived } => {
                        pipe.ack(through);
                        if arrived.saturating_sub(through) > pipe.path.rtt_us / 2 + 1_500 {
                            pipe.send.bulk_delayed(now);
                        }
                    }
                    Message::Status(i) => {
                        let f = &self.frames[i];
                        self.policy.status(now, &f.status);
                        if f.done.is_none() {
                            let track = &mut self.tracks[f.track as usize];
                            track.repair |= self.policy.invalidated(
                                now,
                                f.first,
                                f.status.frame,
                                track.repaired,
                            );
                        }
                    }
                }
            }
        }
    }

    fn admit(&mut self, now: u64) {
        let Some((at, scale)) = self.newest else {
            return;
        };
        let pending = &self.frames[self.sending..];
        if !Pictures::admit(
            pending.len() / self.tracks.len(),
            pending.first().is_some_and(|f| f.captured == 0),
        ) {
            return;
        }
        self.newest = None;
        let period = self.case.period();
        let key = at == 0;
        let share = self.policy.parity();
        self.ready[0].push(Work::small(at, Metadata, 180));
        let mut tracks: Vec<_> = (0..self.case.tracks).collect();
        self.policy.order(&mut tracks);
        for track in tracks {
            let kbps = self.policy.kbps(track);
            let budget = u64::from(kbps) * 125 * period / 1_000_000;
            let mut size = budget * 90 / 100 * scale / 100;
            let state = &mut self.tracks[track as usize];
            let owing = &mut state.debt;
            // Same initial keyframe, variation and rate-control debt as abr_sim.
            let recovery = key || std::mem::take(&mut state.repair);
            if recovery {
                let large = size.max(budget) * if key { 300 } else { 150 } / 100;
                *owing += large - size;
                size = large;
            } else {
                let pay = (*owing).min(size / 2);
                size -= pay;
                *owing -= pay;
            }
            let shards = (size + 24).div_ceil(DATAGRAM - 56);
            let wire = (size + 24).div_ceil(shards.max(4)).next_multiple_of(2) + 56 + 66;
            let percentage = if recovery { share.max(20) } else { share };
            let (data, parity) = Pictures::shards(shards as usize, percentage);
            let (data, parity) = (data as u16, parity as u16);
            let count = u32::from(data + parity);
            assert!(count <= 4096);
            let frame = self.policy.begin(
                now,
                at + period + LATE_US,
                count,
                count * wire as u32,
                u32::from(data) * wire as u32,
                key,
            );
            if recovery {
                self.tracks[track as usize].repaired = frame;
            }
            let status = Status {
                frame,
                highest_received: 0,
                next_contiguous: 0,
                missing_before_highest: 0,
                data,
                parity,
                received_data: 0,
                received_parity: 0,
                percentage: percentage as u8,
                block: 0,
                blocks: 1,
            };
            self.frames.push(Frame {
                captured: at,
                first: frame,
                track,
                kbps,
                status,
                recovery,
                wire,
                sent: 0,
                done: None,
                gap: Vec::new(),
            });
        }
    }

    fn head(&self) -> Option<(usize, Class)> {
        let start = self.sending;
        let end = (start + self.case.tracks as usize).min(self.frames.len());
        Pictures::next_shard(
            self.frames[start..end]
                .iter()
                .map(|f| (f.sent, f.status.data, f.status.parity)),
        )
        .map(|(offset, class)| (start + offset, class))
    }

    fn batch(&mut self, now: u64, class: Class, mut bytes: u64, packets: usize) {
        let limit = self
            .policy
            .batch(&self.pipe[0].send, DATAGRAM as usize)
            .min(packets);
        for _ in 0..limit {
            let Some((i, kind)) = self.head() else {
                break;
            };
            let f = &mut self.frames[i];
            if kind != class || bytes < f.wire {
                break;
            }
            bytes -= f.wire;
            let (sequence, arrival) =
                self.pipe[0].offer(now, class, f.track, f.status.frame, f.wire);
            let mut gaps = Vec::new();
            if let Some(at) = arrival {
                f.receive(at, class == Picture);
                gaps = std::mem::take(&mut f.gap);
            } else if class == Picture {
                f.gap.push(sequence);
            }
            f.sent += 1;
            let finished = f.sent == f.status.data + f.status.parity;
            if finished {
                let t = &mut self.tracks[f.track as usize];
                if f.done.is_none() {
                    f.first = *t.missing.get_or_insert(f.status.frame);
                } else if f.recovery {
                    t.missing = None;
                }
            }
            let last = arrival.unwrap_or(now + self.case.rtt * 500);
            let report_at = f.done.unwrap_or(last + self.case.period());
            let repair = f.status.received_data < f.status.data;
            if !gaps.is_empty() && repair {
                self.report(0, last, Message::Gap(gaps), 140);
            }
            if finished {
                if repair {
                    self.report(0, report_at + 2_000, Message::Status(i), 140);
                }
                if self.head().is_none() {
                    self.sending += self.case.tracks as usize;
                    break;
                }
            }
        }
    }

    fn dispatch(&mut self, side: usize, now: u64, next: u64, files: bool) -> bool {
        let head = if side == 0 { self.head() } else { None };
        let pipe = &mut self.pipe[side];
        let pending = self.ready[side]
            .iter()
            .filter(|w| w.at <= now)
            .map(|w| w.class);
        let video = if side != 0 {
            None
        } else if !self.retries.is_empty() {
            Some(Resend)
        } else {
            head.map(|h| h.1)
        };
        let files = files && now < self.case.end();
        let offer = if self.case.stress == "24m" {
            (now * 3).saturating_sub(pipe.file_bytes) / (WIRE - 100)
        } else {
            u64::MAX
        };
        let usb = (files && (self.case.stress == "usb" || pipe.usb <= now / 10_000)).then_some(Usb);
        let Some(grant) = pipe.send.grant(
            now,
            next,
            pending
                .chain(video)
                .chain(usb)
                .chain((files && offer > 0).then_some(File)),
        ) else {
            return false;
        };
        let class = grant.class;
        let required = match class {
            Picture | Parity => self.frames[head.unwrap().0].wire,
            Resend => WIRE,
            File => pipe.send.file_datagram(WIRE),
            _ => 0,
        };
        if grant.bytes < required {
            return false;
        }
        match class {
            Usb | File => {
                let count = if class == Usb { 1 } else { offer };
                return self.pipe[side].bulk(now, grant, count);
            }
            Picture | Parity => self.batch(now, class, grant.bytes, grant.packets),
            Resend => {
                let p = &mut self.pipe[0];
                for _ in 0..(grant.bytes / WIRE).min(grant.packets as u64) {
                    let Some(seq) = self.retries.pop() else {
                        break;
                    };
                    if let Some(s) = self.policy.resend(&p.send, now, seq) {
                        self.trace.retries += 1;
                        if let Some(at) = p
                            .offer(now, Resend, s.track, s.picture, u64::from(s.bytes))
                            .1
                        {
                            self.frames[s.picture as usize - 1].receive(at, true);
                        }
                    }
                }
            }
            _ => {
                let ix = self.ready[side]
                    .iter()
                    .position(|w| w.class == class && w.at <= now)
                    .unwrap();
                let size = self.ready[side][ix].bytes;
                if size > grant.bytes
                    || (class.quic()
                        && self.ready[side][ix].message.is_none()
                        && !self.pipe[side].control(now, class, size))
                {
                    return false;
                }
                let w = self.ready[side].remove(ix);
                let arrival = self.pipe[side].offer(now, class, 0, 0, w.bytes).1;
                let sample = (now - w.at, arrival.map(|a| a - w.at));
                match class {
                    Input => self.trace.input.push(sample),
                    Sound if side == 1 => self.trace.mic.push(sample),
                    Sound => self.trace.sound.push(sample),
                    Urgent => {
                        self.trace.stop = self.trace.stop.max(sample.0);
                        // Time from handing over a retry to transmission, separate
                        // from the RTT needed to learn of a loss.
                        if arrival.is_none() {
                            let retry = now + self.pipe[side].path.rtt_us;
                            self.ready[side].push(Work::small(retry, Urgent, w.bytes));
                        }
                    }
                    Answer if w.message.is_none() => {
                        self.trace.answer = self.trace.answer.max(sample.0);
                        self.trace.answers += 1;
                    }
                    Feedback | Answer => {
                        if class == Answer {
                            self.trace.acks += 1;
                            self.trace.answer = self.trace.answer.max(sample.0);
                        }
                        if let Some(at) = arrival
                            && matches!(w.message, Some(Message::Probe))
                        {
                            self.pipe[side].pending_ack = Some((at, now));
                        } else if let Some(at) = arrival {
                            self.incoming
                                .entry(at)
                                .or_default()
                                .push((1 - side, w.message.unwrap()));
                        } else if let Some(Message::Status(i)) = w.message
                            && self.frames[i].done.is_none()
                        {
                            // Reference invalidations are reliable. A lost
                            // request is tried again one round trip later.
                            self.report(
                                0,
                                now + self.pipe[side].path.rtt_us.max(2_000),
                                Message::Status(i),
                                140,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        true
    }

    fn run(case: Case, directions: usize) -> Trace {
        let stream = case.stream();
        let mode = Negotiated {
            width: stream.width,
            height: stream.height,
            fps: case.fps,
            packet_size: 1392,
            pyrowave_client_link_mbps: stream.port_mbps,
            bitrate_kbps: stream.requested_kbps,
            moonlight_features: FEC_STATUS_FEATURE,
            ..Default::default()
        };
        let mut policy = Pictures::new(&mode, Instant::now());
        for track in 0..case.tracks {
            policy.weight(track, 1);
        }
        let mut run = Run {
            case,
            mode,
            policy,
            pipe: [Pipe::new(case, false), Pipe::new(case, true)],
            frames: Vec::new(),
            sending: 0,
            retries: Vec::new(),
            ready: Default::default(),
            incoming: BTreeMap::new(),
            trace: Trace::default(),
            tracks: vec![Track::default(); case.tracks as usize],
            newest: None,
        };
        if case.stress == "air" {
            run.pipe[1].link = run.pipe[0].link.clone();
            for side in 0..2 {
                let peer = run.pipe[1 - side].send.air(0);
                let p = &mut run.pipe[side];
                p.path.peer = Some(peer);
                p.send.feedback(0, p.path);
            }
        }
        let mut content = Rng::new(case.seed() ^ 0x434F_4E54);
        let (mut frame, mut next) = (0, 0);
        run.trace
            .tracks
            .resize_with(case.tracks as usize, Quality::default);
        for now in (0..case.end() + DRAIN).step_by(STEP as usize) {
            if now == case.end() {
                run.trace.download = run.pipe[0].download.delivered_bytes;
            }
            if now == MOVE && case.stress == "move" {
                run.policy.reset(&mut run.pipe[0].send, now, &run.mode);
                run.pipe[1].send.reset(now);
                for p in &mut run.pipe {
                    p.reset();
                }
                run.incoming.clear();
                run.retries.clear();
                for ready in &mut run.ready {
                    ready.retain(|w| w.message.is_none());
                }
            }
            run.hear(now);
            if now % 8_000 == 0 {
                let pipe = &mut run.pipe[0];
                run.policy
                    .tick(&mut pipe.send, now, pipe.path, std::time::Duration::ZERO);
            }
            run.admit(now);
            if now < case.end() {
                if case.tracks > 0 && now >= next {
                    if let Some((old, _)) = run.newest.replace((next, 80 + content.below(41)))
                        && old >= START
                    {
                        for i in 0..case.tracks {
                            run.trace.tracks[i as usize].add(old, run.policy.kbps(i), None);
                        }
                    }
                    run.admit(now);
                    frame += 1;
                    next = frame * 1_000_000 / u64::from(case.fps);
                }
                if case.tracks > 0 && now % 1_000 == 0 {
                    run.ready[1].push(Work::small(now + 31, Input, 180));
                }
                if case.tracks > 0 && now % 5_000 == 0 {
                    run.ready[0].push(Work::small(now + 61, Sound, 320));
                    run.ready[1].push(Work::small(now + 61, Sound, 180));
                }
                if case.tracks > 0 && now % 20_000 == 0 {
                    run.ready[0].push(Work::small(now + 19, Haptics, 150));
                }
                if now % 10_000 == 0 {
                    for side in 0..2 {
                        if run.pipe[side].probe_due(now) {
                            run.ready[side].push(Work {
                                at: now,
                                class: Answer,
                                bytes: 100,
                                message: Some(Message::Probe),
                            });
                        }
                        if let Some((at, through)) = run.pipe[side].pending_ack.take() {
                            run.ready[1 - side].push(Work {
                                at: at.max(now),
                                class: Answer,
                                bytes: 100,
                                message: Some(Message::Ack {
                                    through,
                                    arrived: at,
                                }),
                            });
                        }
                    }
                }
                if now % 50_000 == 0 {
                    run.ready[0].push(Work::small(now + 53, Answer, 900));
                    for side in 0..2 {
                        let peer = (case.stress == "air").then(|| run.pipe[1 - side].send.air(now));
                        if let Some((at, mut r)) = run.pipe[side].report(peer) {
                            r.path.return_busy = run.pipe[1 - side].send.constrained();
                            let bytes = 100 + 2 * r.samples.len() as u64;
                            run.report(side, at, Message::Report(r), bytes);
                        }
                    }
                }
                if now % 97_000 == 0 {
                    for side in 0..2 {
                        run.ready[side].push(Work::small(now + 17, Urgent, 210));
                    }
                }
            }
            // The same 10 us send call as abr_sim. Each producer competes
            // again on release, even between two receiver-limited segments.
            // A busy processor gives the sender three 100 us pieces per ms.
            if case.stress == "busy" && !direct::available(now) {
                continue;
            }
            let mut active = [true; 2];
            for at in (now..now + STEP).step_by(10) {
                for (side, active) in active.iter_mut().enumerate() {
                    if !*active {
                        continue;
                    }
                    // On the return path the analogous deadline is the
                    // next periodic input. A slower link still needs a gap
                    // for a single packet even when that takes over 1 ms.
                    let deadline = if side == 0 {
                        next
                    } else if run.pipe[side].path.measured_bps >= WIRE * 8_000 {
                        at.saturating_sub(31).next_multiple_of(1_000) + 31
                    } else {
                        u64::MAX
                    };
                    if side == 0 && case.stress == "cubic" {
                        run.pipe[side].cross_traffic(at);
                    }
                    *active = run.dispatch(side, at, deadline, directions > side);
                }
                if active == [false, false] {
                    break;
                }
            }
        }
        let mut trace = run.trace;
        trace.unsent = run.frames.len() - run.sending + usize::from(run.newest.is_some());
        // Keep a slot for every capture and track, even when it was
        // skipped before encoding or the track order rotated.
        let index = |at: u64| {
            ((at - START) * u64::from(case.fps)).div_ceil(1_000_000) as usize * case.tracks as usize
        };
        trace.pictures.resize(index(case.end()), None);
        let mut hidden = vec![false; case.tracks as usize];
        for f in run.frames {
            let waiting = &mut hidden[f.track as usize];
            if f.done.is_none() {
                *waiting = true;
            } else if f.recovery {
                *waiting = false;
            }
            if f.captured < START {
                continue;
            }
            let delay = f.done.filter(|_| !*waiting).map(|at| at - f.captured);
            trace.tracks[f.track as usize].add(f.captured, f.kbps, delay);
            trace.pictures[index(f.captured) + f.track as usize] = delay;
            if f.track == 0 {
                trace.end_kbps = u64::from(f.kbps) * u64::from(case.tracks);
                if f.captured >= CLEAN && trace.end_kbps < u64::from(stream.requested_kbps) {
                    trace.recovered_us = (f.captured + case.period() - CLEAN).min(END);
                }
            }
        }
        if case.stress == "recover" && trace.end_kbps != u64::from(stream.requested_kbps) {
            trace.recovered_us = END + 1;
        }
        for (i, p) in run.pipe.iter().enumerate() {
            trace.files[i] = p.files(if i == 0 { trace.download } else { 0 });
            trace.file_kbps[i] = p.file_bytes * 8_000 / case.end();
            trace.usb += p.usb;
            trace.initial_drops += p.initial_drops;
            for (d, n) in trace.drops.iter_mut().zip(p.drops) {
                *d += n;
            }
        }
        trace
    }
}
