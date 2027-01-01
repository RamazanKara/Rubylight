//! Today's sender and separate TCP files. The same link, pauses, sound,
//! microphone and input as the native comparison. On a busy CPU only the
//! sending calls wait for a slice, on both sides.

use super::{
    super::{
        Agenda, DOWNLOAD_FROM_US, Download, Event, Stream, Who,
        link::{Fate, Link},
        stream::Socket,
    },
    Case, DRAIN, START, STEP, StreamCfg, Trace,
};
use std::time::Instant;

pub(super) fn available(at: u64) -> bool {
    // Rotate the 30% slice so a periodic producer can miss it too.
    (at / STEP + at / 1_000) % 10 < 3
}

pub(super) fn reference(case: Case, gf16: bool, files: usize) -> Trace {
    if case.tracks == 0 {
        return Trace::default();
    }
    let seed = case.seed();
    let mut agenda = Agenda::default();
    let end = case.end();
    // One of today's senders per track, sharing the request, content,
    // capture clock and bottleneck. A track has its own controllers.
    let mut cfg = StreamCfg {
        gf16,
        ..case.stream()
    };
    cfg.requested_kbps /= u32::from(case.tracks);
    let base = Instant::now();
    let mut streams: Vec<_> = (0..case.tracks)
        .map(|id| {
            Stream::new(
                &cfg,
                seed,
                Who::Stream(id as usize),
                base,
                0,
                (end + DRAIN).div_ceil(1_000_000) as usize,
                &mut agenda,
            )
        })
        .collect();
    let mut down = Link::new(case.link(false), seed);
    let mut up = Link::new(case.link(true), seed ^ 1);
    let mut other = [false, true].map(|up| Link::new(case.link(up), seed ^ u64::from(up) ^ 20));
    let mut speaker = Socket::new(case.buffer(), seed ^ 21);
    let mut trace = Trace::default();
    let mut tcp = [(); 3].map(|_| Download::new());
    let mut loss = [
        Link::new(case.link(false), seed ^ 30),
        Link::new(case.link(true), seed ^ 31),
        Link::new(case.link(false), seed),
    ];
    for i in 0..files {
        agenda.add(0, Who::Download(i), Event::Send);
    }
    if case.stress == "cubic" {
        agenda.add(DOWNLOAD_FROM_US, Who::Download(2), Event::Send);
    }
    let (mut input, mut sound) = (31, 61);
    let ready = |at| case.stress != "busy" || available(at);
    let mut now = 0;
    for at in (0..end + DRAIN).step_by(STEP as usize) {
        while let Some((&(due, _), _)) = agenda.due.first_key_value()
            && due <= at
        {
            let (_, (who, event)) = agenda.due.pop_first().unwrap();
            // Reports about a block can predate its last send.
            now = now.max(due);
            let due = now;
            if due >= end && matches!(event, Event::Capture) {
                continue;
            }
            if let Who::Download(i) = who {
                if let Event::Heard(what) = event {
                    tcp[i].heard(due, what);
                }
                let link = if i == 1 { &mut up } else { &mut down };
                tcp[i].send_with(due, who, link, &mut agenda, Some(&mut loss[i]));
            } else if matches!(event, Event::Send) && !ready(due) {
                agenda.add((due + 1).next_multiple_of(STEP), who, event);
            } else if let Who::Stream(i) = who {
                streams[i].on(due, event, &mut down, &mut agenda);
            }
        }
        if at == end {
            trace.download = tcp[2].delivered_bytes;
            trace.file_kbps = [0, 1].map(|i| tcp[i].delivered_bytes * 1460 / 1500 * 8_000 / end);
        }
        if !ready(at) {
            continue;
        }
        let mut send = |side: usize, ready: u64, bytes| {
            let link = if side == 0 || case.stress == "air" {
                &mut down
            } else {
                &mut up
            };
            let arrival = match link.offer_with(at, bytes, Some(&mut other[side])) {
                Fate::Arrived(us) if side == 1 => Some(us),
                Fate::Arrived(us) if case.stress == "internet" => streams[0].socket.read_us(us),
                Fate::Arrived(us) => speaker.read_us(us),
                _ => None,
            };
            (at - ready, arrival.map(|us| us - ready))
        };
        if input <= at && input < end {
            trace.input.push(send(1, input, 180));
            input += 1_000;
        }
        if sound <= at && sound < end {
            trace.sound.push(send(0, sound, 320));
            trace.mic.push(send(1, sound, 180));
            sound += 5_000;
        }
    }
    for stream in streams {
        let mut q = super::Quality::default();
        for f in stream.trace.frames {
            if (START..end).contains(&f.at_us) {
                q.add(f.at_us, f.kbps, f.delay_us);
            }
        }
        trace.tracks.push(q);
    }
    trace
}
