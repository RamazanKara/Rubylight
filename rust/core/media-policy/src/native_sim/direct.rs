//! Today's senders run on both paths. A reference run divides the request
//! directly and sends files over TCP. A native run asks the budget for
//! each share and for a turn before each paced batch.

use super::{
    super::{Agenda, DOWNLOAD_FROM_US, Download, Event, Stream, Who, link::Link},
    CLEAN, Case, DRAIN, END, Pictures, Quality, Run, START, STEP, Sender, Trace,
};
use std::time::Instant;

pub(super) fn available(at: u64) -> bool {
    // Rotate the 30% slice so a periodic producer can miss it too.
    (at / STEP + at / 1_000) % 10 < 3
}

pub(super) fn reference(case: Case, gf16: bool, files: usize) -> Trace {
    Run::simulate(
        case,
        files,
        if gf16 { Sender::Gf16 } else { Sender::Current },
    )
}

pub(super) struct Senders {
    streams: Vec<Stream>,
    agenda: Agenda,
    tcp: [Download; 3],
    loss: [Link; 3],
    clock: u64,
    pub next: u64,
}

impl Senders {
    pub fn new(case: Case, sender: Sender, files: usize) -> Self {
        let seed = case.seed();
        let mut agenda = Agenda::default();
        let mut plan = Pictures::default();
        for id in 0..case.tracks {
            plan.weight(id, 1);
        }
        let base = Instant::now();
        let streams = (0..case.tracks)
            .map(|id| {
                let mut cfg = case.stream();
                if sender.reference() {
                    cfg.gf16 = sender == Sender::Gf16;
                    cfg.requested_kbps /= u32::from(case.tracks);
                } else {
                    cfg.requested_kbps = plan.kbps(id, cfg.requested_kbps);
                }
                Stream::new(
                    &cfg,
                    seed,
                    Who::Stream(id as usize),
                    base,
                    0,
                    (case.end() + DRAIN).div_ceil(1_000_000) as usize,
                    &mut agenda,
                )
            })
            .collect();
        if sender.reference() {
            for i in 0..files {
                agenda.add(0, Who::Download(i), Event::Send);
            }
        }
        if case.stress == "cubic" {
            agenda.add(DOWNLOAD_FROM_US, Who::Download(2), Event::Send);
        }
        Self {
            streams,
            agenda,
            tcp: [(); 3].map(|_| Download::new()),
            loss: [
                Link::new(case.link(false), seed ^ 30),
                Link::new(case.link(true), seed ^ 31),
                Link::new(case.link(false), seed),
            ],
            clock: 0,
            next: 0,
        }
    }

    pub fn competing_bytes(&self) -> u64 {
        self.tcp[2].delivered_bytes
    }

    pub fn pending(&self) -> usize {
        self.streams.iter().map(Stream::pending).sum()
    }

    pub fn drive(&mut self, at: u64, run: &mut Run) {
        while let Some((&(due, _), _)) = self.agenda.due.first_key_value()
            && due <= at
        {
            let (_, (who, event)) = self.agenda.due.pop_first().unwrap();
            // Reports about a block can predate its last send.
            self.clock = self.clock.max(due);
            let now = self.clock;
            if let Who::Download(i) = who {
                if let Event::Heard(what) = event {
                    self.tcp[i].heard(now, what);
                }
                let pipe = &run.pipe[usize::from(i == 1)];
                self.tcp[i].send_with(
                    now,
                    who,
                    &mut pipe.link.borrow_mut(),
                    &mut self.agenda,
                    Some(&mut self.loss[i]),
                );
                continue;
            }
            let Who::Stream(i) = who else { unreachable!() };
            let stream = &mut self.streams[i];
            if matches!(event, Event::Send) {
                if run.case.stress == "busy" && !available(now) {
                    self.agenda
                        .add((now + 1).next_multiple_of(STEP), who, event);
                    continue;
                }
                // Input and sound win the lock even between batches.
                while run.dispatch(0, now, self.next, false, true) {}
                run.pipe[0].picture(now, i as u16, stream, &mut self.agenda);
            } else {
                if matches!(event, Event::Capture) {
                    if now >= run.case.end() {
                        continue;
                    }
                    if i == 0 {
                        self.next = (stream.trace.frames.len() as u64 + 1) * 1_000_000
                            / u64::from(run.case.fps);
                        run.ready[0].push(super::Work::small(now, super::Metadata, 180));
                    }
                }
                stream.on(
                    now,
                    event,
                    &mut run.pipe[0].link.borrow_mut(),
                    &mut self.agenda,
                );
            }
        }
        if at == run.case.end() {
            run.trace.download = self.tcp[2].delivered_bytes;
            if run.reference {
                run.trace.file_kbps =
                    [0, 1].map(|i| self.tcp[i].delivered_bytes * 1460 / 1500 * 8_000 / at);
            }
        }
    }

    pub fn finish(self, case: Case, trace: &mut Trace) {
        trace.unsent = self.pending();
        let mut rates = Vec::<u64>::new();
        for stream in self.streams {
            let mut q = Quality::default();
            for (i, f) in stream.trace.frames.into_iter().enumerate() {
                if i == rates.len() {
                    rates.push(0);
                }
                rates[i] += u64::from(f.kbps);
                if (START..case.end()).contains(&f.at_us) {
                    q.add(f.at_us, f.kbps, f.delay_us);
                    trace.pictures.push(f.delay_us);
                }
            }
            trace.tracks.push(q);
        }
        trace.end_kbps = rates.last().copied().unwrap_or(0);
        if case.stress == "recover" {
            let requested = u64::from(case.stream().requested_kbps);
            if trace.end_kbps != requested {
                trace.recovered_us = END + 1;
            } else if let Some(i) = rates.iter().rposition(|&rate| rate < requested) {
                trace.recovered_us =
                    ((i as u64 + 1) * 1_000_000 / u64::from(case.fps)).saturating_sub(CLEAN);
            }
        }
    }
}
