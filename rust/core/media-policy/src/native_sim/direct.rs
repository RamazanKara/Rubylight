//! Busy CPU reference. Drive abr_sim's existing single sender with the same CPU
//! slices as the native one. Today's sound and input producers can issue a send
//! independently. Sound shares the downstream router but has its own receive buffer.

use super::{
    super::{
        Agenda, Event, Stream, Who,
        link::{Fate, Link},
        stream::Socket,
    },
    Case, DRAIN, END, START, STEP, StreamCfg, Trace,
};
use std::time::Instant;

pub(super) fn available(at: u64) -> bool {
    // Rotate the 30% slice so a periodic producer can miss it too.
    (at / STEP + at / 1_000) % 10 < 3
}

pub(super) fn reference(case: Case, gf16: bool) -> Trace {
    let seed = case.seed();
    let mut agenda = Agenda::default();
    let mut stream = Stream::new(
        &StreamCfg {
            gf16,
            ..case.stream()
        },
        seed,
        Who::Stream(0),
        Instant::now(),
        0,
        21,
        &mut agenda,
    );
    let mut down = Link::new(case.link(false), seed);
    let mut up = Link::new(case.link(true), seed ^ 1);
    let mut trace = Trace::default();
    let mut speaker = Socket::new(case.buffer(), seed ^ 21);
    let (mut input, mut sound) = (31, 61);
    for at in (0..END + DRAIN).step_by(STEP as usize) {
        while let Some((&(due, _), _)) = agenda.due.first_key_value()
            && due <= at
            && due < END + DRAIN
        {
            let (_, (who, event)) = agenda.due.pop_first().unwrap();
            if due >= END && matches!(event, Event::Capture) {
                continue;
            }
            if matches!(event, Event::Send) && !available(due) {
                agenda.add((due + 1).next_multiple_of(STEP), who, event);
            } else {
                stream.on(due, event, &mut down, &mut agenda);
            }
        }
        // 1 kHz input and a 5 ms audio packet, on the same timer grid.
        if available(at) {
            let direct = |link: &mut Link, ready: u64, bytes| {
                let arrival = match link.offer(at, bytes) {
                    Fate::Arrived(us) => Some(us - ready),
                    _ => None,
                };
                (at - ready, arrival)
            };
            if input <= at && input < END {
                trace.input.push(direct(&mut up, input, 180));
                input += 1_000;
            }
            if sound <= at && sound < END {
                let (wait, delay) = direct(&mut down, sound, 320);
                let read = delay.and_then(|us| speaker.read_us(sound + us));
                trace.sound.push((wait, read.map(|us| us - sound)));
                sound += 5_000;
            }
        }
    }
    for f in &stream.trace.frames {
        if (START..END).contains(&f.at_us) {
            trace.quality.add(f.kbps, f.delay_us);
        }
    }
    trace
}
