//! Seeded, paired native budget simulations. Reuses abr_sim's link, air, Cubic
//! download, socket, RNG and single-stream reference (Punktfunk abr/sim, Copyright
//! (c) 2026 unom - Enrico Bühler, MIT). See baseline.rs for the matrix and units.

mod baseline;
mod direct;
mod paired;
mod path;

use super::{LATE_US, LinkCfg, StreamCfg};
use crate::native_budget::Pictures;
use path::{Pipe, Report};
use rubylight_wire::native_budget::{
    Class::{self, *},
    Grant,
};
use std::collections::BTreeMap;

const END: u64 = 20_000_000;
const CLEAN: u64 = 1_500_000;
const START: u64 = 500_000;
const DRAIN: u64 = 500_000;
const MOVE: u64 = 1_000_000;
const DATAGRAM: u64 = 1_408; // after size discovery, as in abr_sim
const WIRE: u64 = DATAGRAM + 66;
const STEP: u64 = 100;
const INTERVAL: u64 = 50_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sender {
    Current,
    Gf16,
    Native,
    Null,
}

impl Sender {
    fn reference(self) -> bool {
        matches!(self, Self::Current | Self::Gf16)
    }
}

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

    fn changing(self) -> bool {
        matches!(self.stress, "swing" | "fall" | "cubic")
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Quality {
    rates: Vec<u32>,
    shown: Vec<u64>,
    completed: Vec<u64>,
    hidden: u64,
}

impl Quality {
    fn add(&mut self, captured: u64, kbps: u32, delay: Option<u64>) {
        self.rates.push(kbps);
        if let Some(us) = delay {
            self.shown.push(us);
            self.completed.push(captured + us);
        } else {
            self.hidden += 1;
        }
    }

    fn mean(&self) -> u64 {
        self.rates.iter().map(|&r| u64::from(r)).sum::<u64>() / (self.rates.len() as u64).max(1)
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
    healthy: Vec<[bool; 2]>,
    gaps: [Vec<(u64, u64)>; 2],
    usb: u64,
}

enum Message {
    Probe,
    Report(Report),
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

struct Run {
    case: Case,
    reference: bool,
    pipe: [Pipe; 2],
    ready: [Vec<Work>; 2],
    incoming: BTreeMap<u64, Vec<(usize, Message)>>,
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
                        pipe.send.feedback(now, r.path);
                    }
                    Message::Probe => unreachable!("answered by the peer"),
                    Message::Ack { through, arrived } => {
                        pipe.ack(through);
                        if arrived.saturating_sub(through) > pipe.path.rtt_us / 2 + 1_500 {
                            pipe.send.bulk_delayed(now);
                        }
                    }
                }
            }
        }
    }

    fn dispatch(&mut self, side: usize, now: u64, next: u64, files: bool, picture: bool) -> bool {
        let pipe = &mut self.pipe[side];
        let pending = self.ready[side]
            .iter()
            .filter(|w| w.at <= now)
            .map(|w| w.class);
        let files = files && now < self.case.end();
        let offer = if self.case.stress == "24m" {
            (now * 3).saturating_sub(pipe.file_bytes) / (WIRE - 100)
        } else {
            u64::MAX
        };
        let usb = (files && (self.case.stress == "usb" || pipe.usb <= now / 10_000)).then_some(Usb);
        let heads = pending
            .chain(picture.then_some(Picture))
            .chain(usb)
            .chain((files && offer > 0).then_some(File));
        // Reference handoffs are direct, with no native grant or window.
        let grant = if self.reference {
            heads.min().map(|class| Grant {
                class,
                bytes: u64::MAX,
                packets: usize::MAX,
            })
        } else {
            pipe.send.grant(now, next, heads)
        };
        let Some(grant) = grant else {
            assert!(!picture, "a ready picture may not be held");
            return false;
        };
        let class = grant.class;
        match class {
            Picture => return false,
            Usb | File => {
                let count = if class == Usb { 1 } else { offer };
                return self.pipe[side].bulk(now, grant, count);
            }
            _ => {
                let ix = self.ready[side]
                    .iter()
                    .position(|w| w.class == class && w.at <= now)
                    .unwrap();
                let size = self.ready[side][ix].bytes;
                if size > grant.bytes
                    || (!self.reference
                        && class.quic()
                        && self.ready[side][ix].message.is_none()
                        && !self.pipe[side].control(now, class, size))
                {
                    return false;
                }
                let w = self.ready[side].remove(ix);
                let arrival = self.pipe[side].offer(now, class, w.bytes);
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
                        }
                    }
                    _ => {}
                }
            }
        }
        true
    }

    fn run(case: Case, directions: usize) -> Trace {
        Self::simulate(case, directions, Sender::Native)
    }

    fn simulate(case: Case, directions: usize, sender: Sender) -> Trace {
        let mut senders = direct::Senders::new(case, sender, directions);
        let mut run = Run {
            case,
            reference: sender.reference(),
            pipe: [Pipe::new(case, false), Pipe::new(case, true)],
            ready: Default::default(),
            incoming: BTreeMap::new(),
            trace: Trace::default(),
        };
        if run.pipe[0].send.ack_blocked() {
            let up = &mut run.pipe[1];
            up.path.return_blocked = true;
            up.send.feedback(0, up.path);
        }
        if case.stress == "air" {
            run.pipe[1].link = run.pipe[0].link.clone();
            for side in 0..2 {
                let peer = run.pipe[1 - side].send.air(0);
                let p = &mut run.pipe[side];
                p.path.peer = Some(peer);
                p.send.feedback(0, p.path);
            }
        }
        let mut competing = 0;
        for now in (0..case.end() + DRAIN).step_by(STEP as usize) {
            if now == MOVE && case.stress == "move" {
                for p in &mut run.pipe {
                    p.send.reset(now);
                    p.reset();
                }
                run.incoming.clear();
                for ready in &mut run.ready {
                    ready.retain(|w| w.message.is_none());
                }
            }
            run.hear(now);
            if now % INTERVAL == 0
                && let Some(previous) = run.trace.healthy.last_mut()
            {
                // A free instant in an otherwise congested interval is
                // insufficient. Check both the data and reverse ACK path.
                let bytes = senders.competing_bytes();
                if bytes != competing || run.pipe.iter().any(|p| p.missed) {
                    *previous = [false; 2];
                }
                competing = bytes;
                for pipe in &mut run.pipe {
                    pipe.missed = false;
                }
            }
            if now < case.end() {
                if sender == Sender::Null && now % 1_000_000 == 0 {
                    run.ready[0].push(Work::small(now, Answer, 100));
                }
                if now % INTERVAL == 0 {
                    run.trace.healthy.push([false; 2]);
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
                            let back = &run.pipe[1 - side];
                            r.path.return_busy = back.send.constrained();
                            r.path.return_blocked = back.send.ack_blocked();
                            let bytes = 100 + 2 * r.samples as u64;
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
            senders.drive(now, &mut run);
            if case.stress == "busy" && !direct::available(now) {
                continue;
            }
            for side in 0..2 {
                let deadline = if side == 0 {
                    senders.next
                } else if run.pipe[side].path.measured_bps >= WIRE * 8_000 {
                    now.saturating_sub(31).next_multiple_of(1_000) + 31
                } else {
                    u64::MAX
                };
                let free = side == 1 || senders.pending() == 0;
                // Measure opportunities on each path independently of grants.
                if sender == Sender::Native && now < case.end() && free {
                    let p = &run.pipe[side];
                    let healthy = run.trace.healthy.last_mut().unwrap();
                    if !healthy[side]
                        && !p.path.standing
                        && !p.path.growing
                        && !p.path.reader_stalled
                        && !p.path.return_blocked
                        && p.path.measured_bps != 0
                        && (side == 1
                            || deadline.saturating_sub(now)
                                >= (WIRE * 8_000_000).div_ceil(p.path.measured_bps))
                        && p.link.borrow().wait_us(now) == 0
                    {
                        healthy[side] = true;
                    }
                }
                let files = !run.reference && directions > side && free;
                run.dispatch(side, now, deadline, files, false);
            }
        }
        let mut trace = run.trace;
        senders.finish(case, &mut trace);
        for (i, mut p) in run.pipe.into_iter().enumerate() {
            trace.files[i] = p.files(if i == 0 { trace.download } else { 0 });
            if !run.reference {
                trace.file_kbps[i] = p.file_bytes * 8_000 / case.end();
            }
            p.record_gap(case.end());
            trace.gaps[i] = p.gaps;
            trace.usb += p.usb;
            trace.initial_drops += p.initial_drops;
            for (d, n) in trace.drops.iter_mut().zip(p.drops) {
                *d += n;
            }
        }
        trace
    }
}
