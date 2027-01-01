//! Seeded, paired native budget simulations. Reuses abr_sim's link, air, Cubic
//! download, socket, RNG and single-stream reference (Punktfunk abr/sim, Copyright
//! (c) 2026 unom - Enrico Bühler, MIT). See baseline.rs for the matrix and units.

mod baseline;
mod direct;
mod path;

use super::{LATE_US, LinkCfg, Rng, Scenario, StreamCfg, simulate};
use crate::{
    fec_gf16::Gf16Fec,
    native_budget::Pictures,
    stream_settings::{FEC_STATUS_FEATURE, Negotiated},
};
use path::{Pipe, Report};
use rubylight_wire::{
    fec_status::Status,
    native_budget::Class::{self, *},
};
use std::{collections::BTreeMap, time::Instant};

const END: u64 = 2_500_000;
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
    stress: &'static str,
}

impl Case {
    fn seed(self) -> u64 {
        556 + u64::from(self.mbps) * 123 + u64::from(self.fps) * 57 + self.rtt * 301 + self.queue
    }

    fn buffer(self) -> u32 {
        if matches!(self.stress, "small" | "busy") {
            256
        } else {
            0
        }
    }

    fn link(self, up: bool) -> LinkCfg {
        let ppm = self.loss.unsigned_abs() * 10_000;
        LinkCfg {
            capacity: vec![(0, self.mbps * 1_000)],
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
            requested_kbps: self.mbps * 500,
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

    fn legacy(self) -> Trace {
        if self.stress == "busy" {
            return direct::reference(self);
        }
        let sc = Scenario {
            name: "reference",
            seed: self.seed(),
            duration_ms: END / 1_000,
            link: self.link(false),
            stream: self.stream(),
            achievable_kbps: 0,
            recover_from_ms: 0,
        };
        let run = simulate(&sc, self.seed());
        let mut quality = Quality::default();
        for f in &run.streams[0].frames {
            quality.add(self, f.kbps, f.delay_us);
        }
        Trace {
            quality,
            ..Trace::default()
        }
    }
}

#[derive(Default, Debug)]
struct Quality {
    rate: u64,
    frames: u64,
    late: u64,
    lost: u64,
}

impl Quality {
    fn add(&mut self, case: Case, kbps: u32, delay: Option<u64>) {
        self.rate += u64::from(kbps);
        self.frames += 1;
        self.lost += u64::from(delay.is_none());
        self.late += u64::from(delay.is_none_or(|d| d > case.period() + LATE_US));
    }

    fn mean(&self) -> u64 {
        self.rate / self.frames.max(1)
    }
}

#[derive(Default)]
struct Trace {
    // Handoff to send, handoff to receipt. Never substitute zero for a lost sample.
    input: Vec<(u64, Option<u64>)>,
    sound: Vec<(u64, Option<u64>)>,
    mic: Vec<(u64, Option<u64>)>,
    pictures: Vec<Option<u64>>,
    stop: u64,
    quality: Quality,
    unsent: usize,
    drops: [u64; 2],
    files: [(u64, u64); 2],
    retries: u64,
    usb: u64,
}

struct Frame {
    captured: u64,
    track: u16,
    kbps: u32,
    status: Status,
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
    Report(Report),
    Gap(Vec<u64>),
    Status(usize),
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
                    Message::Status(i) => self.policy.status(now, &self.frames[i].status),
                }
            }
        }
    }

    fn capture(&mut self, at: u64, scale: u64, debt: &mut [u64]) {
        let period = self.case.period();
        let mut pending = 0;
        self.ready[0].push(Work::small(at, Metadata, 180));
        for track in 0..self.case.tracks {
            let kbps = self.policy.kbps(track);
            let budget = u64::from(kbps) * 125 * period / 1_000_000;
            let mut size = budget * 90 / 100 * scale / 100;
            let owing = &mut debt[track as usize];
            let key = at == 0;
            // Same initial keyframe, variation and rate-control debt as abr_sim.
            if key {
                *owing = 3 * budget - size;
                size = 3 * budget;
            } else {
                let pay = (*owing).min(size / 2);
                size -= pay;
                *owing -= pay;
            }
            let data = (size + 24).div_ceil(DATAGRAM - 56) as u16;
            let data_bytes = u64::from(data) * WIRE;
            let percentage = if key {
                20
            } else {
                self.policy.parity(
                    &self.pipe[0].send,
                    at,
                    at + period + LATE_US,
                    pending + data_bytes,
                )
            };
            let parity = Gf16Fec {
                percentage,
                minimum: 2,
            }
            .parity(data as usize) as u16;
            let count = u32::from(data + parity);
            assert!(count <= 4096);
            pending += u64::from(count) * WIRE;
            let frame = self.policy.begin(
                at,
                at + period + LATE_US,
                count,
                count * WIRE as u32,
                u32::from(data) * WIRE as u32,
                key,
            );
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
                track,
                kbps,
                status,
                sent: 0,
                done: None,
                gap: Vec::new(),
            });
        }
    }

    fn batch(&mut self, now: u64, class: Class, bytes: u64) {
        let pipe = &mut self.pipe[0];
        let limit = self.policy.batch(
            pipe.path.measured_bps,
            self.case.buffer(),
            DATAGRAM as usize,
        );
        let f = &mut self.frames[self.sending];
        let (data, parity) = (f.status.data, f.status.parity);
        let end = if class == Picture {
            data
        } else {
            data + parity
        };
        let count = (end - f.sent).min(limit as u16).min((bytes / WIRE) as u16);
        let mut gaps = Vec::new();
        let mut last = now;
        for _ in 0..count {
            let sequence = pipe.send.next_sequence().unwrap();
            if let Some(at) = pipe.offer(now, class, f.track, f.status.frame, WIRE) {
                f.receive(at, class == Picture);
                last = at;
                gaps.append(&mut f.gap);
            } else if class == Picture {
                f.gap.push(sequence);
            }
            f.sent += 1;
        }
        let finished = f.sent == data + parity;
        let report_at = f
            .done
            .unwrap_or_else(|| last.max(f.captured + self.case.period() + LATE_US));
        let repair = f.status.received_data < data;
        if !gaps.is_empty() && repair {
            self.report(0, last, Message::Gap(gaps), 140);
        }
        if finished {
            if repair {
                self.report(0, report_at, Message::Status(self.sending), 140);
            }
            self.sending += 1;
        }
    }

    fn dispatch(&mut self, side: usize, now: u64, next: u64, files: bool) -> bool {
        let pipe = &self.pipe[side];
        let pending = self.ready[side]
            .iter()
            .filter(|w| w.at <= now)
            .map(|w| w.class);
        let video = if side != 0 {
            None
        } else if !self.retries.is_empty() {
            Some(Resend)
        } else {
            self.frames.get(self.sending).map(|f| {
                if f.sent < f.status.data {
                    Picture
                } else {
                    Parity
                }
            })
        };
        let bulk =
            (files && now < END).then_some(if pipe.usb <= now / 10_000 { Usb } else { File });
        let Some(grant) = pipe.send.grant(now, next, pending.chain(video).chain(bulk)) else {
            return false;
        };
        let class = grant.class;
        if matches!(class, Picture | Parity | Resend | File) && grant.bytes < WIRE {
            return false;
        }
        match class {
            Usb | File => {
                let count = if class == Usb {
                    1
                } else if self.case.stress == "24m" {
                    (now * 3).saturating_sub(pipe.file_bytes) / (WIRE - 100)
                } else {
                    u64::MAX
                };
                return self.pipe[side].bulk(now, class, grant.bytes, count);
            }
            Picture | Parity => self.batch(now, class, grant.bytes),
            Resend => {
                let p = &mut self.pipe[0];
                for _ in 0..grant.bytes / WIRE {
                    let Some(seq) = self.retries.pop() else {
                        break;
                    };
                    if let Some(s) = self.policy.resend(&p.send, now, seq) {
                        self.trace.retries += 1;
                        if let Some(at) = p.offer(now, Resend, s.track, s.picture, WIRE) {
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
                    || (class.quic() && !self.pipe[side].control(now, class, size))
                {
                    return false;
                }
                let w = self.ready[side].remove(ix);
                let arrival = self.pipe[side].offer(now, class, 0, 0, w.bytes);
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
                    Feedback => {
                        if let Some(at) = arrival {
                            self.incoming
                                .entry(at)
                                .or_default()
                                .push((1 - side, w.message.unwrap()));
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
        };
        let mut content = Rng::new(case.seed() ^ 0x434F_4E54);
        let (mut frame, mut next) = (0, 0);
        let mut debt = vec![0; case.tracks as usize];
        for now in (0..END + 150_000).step_by(STEP as usize) {
            if now == MOVE && case.stress == "move" {
                run.policy.reset(&mut run.pipe[0].send, now, &run.mode);
                run.pipe[1].send.reset(now);
                for (i, p) in run.pipe.iter_mut().enumerate() {
                    p.reset(case, i == 1, now);
                }
                run.incoming.clear();
                run.retries.clear();
                for ready in &mut run.ready {
                    ready.retain(|w| w.message.is_none());
                }
            }
            run.hear(now);
            if now % 8_000 == 0 {
                run.policy.tick(now, run.pipe[0].path);
            }
            if now < END {
                if now >= next {
                    run.capture(next, 80 + content.below(41), &mut debt);
                    frame += 1;
                    next = frame * 1_000_000 / u64::from(case.fps);
                }
                if now % 1_000 == 0 {
                    run.ready[1].push(Work::small(now + 31, Input, 180));
                }
                if now % 5_000 == 0 {
                    run.ready[0].push(Work::small(now + 61, Sound, 320));
                    run.ready[1].push(Work::small(now + 61, Sound, 180));
                }
                if now % 20_000 == 0 {
                    run.ready[0].push(Work::small(now + 19, Haptics, 150));
                }
                if now % 50_000 == 0 {
                    run.ready[0].push(Work::small(now + 53, Answer, 900));
                    for side in 0..2 {
                        if let Some((at, r)) = run.pipe[side].report() {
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
            for side in 0..2 {
                let capture = if side == 0 { next } else { u64::MAX };
                for at in (now..now + STEP).step_by(10) {
                    if side == 0 && case.stress == "cubic" {
                        run.pipe[side].cross_traffic(at);
                    }
                    if !run.dispatch(side, at, capture, directions > side) {
                        break;
                    }
                }
            }
        }
        let mut trace = run.trace;
        trace.unsent = run.frames.len() - run.sending;
        for f in run.frames {
            let delay = f.done.map(|at| at - f.captured);
            trace.quality.add(case, f.kbps, delay);
            trace.pictures.push(delay);
        }
        for (i, p) in run.pipe.iter().enumerate() {
            trace.files[i] = p.files(case.mbps);
            trace.usb += p.usb;
            for (d, n) in trace.drops.iter_mut().zip(p.drops) {
                *d += n;
            }
        }
        trace
    }
}
