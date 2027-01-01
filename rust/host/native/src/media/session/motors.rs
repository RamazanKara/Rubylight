//! Feedback from the same pad worker as GameStream. A motor zero on
//! reliable control shares its sequence with levels only.
use super::Link;
use rubylight_native::wire::{
    datagram::{self as dg, Haptics, Levels, PartHead, haptic, kind},
    record::{Message, Urgent},
};
use rubylight_protocol::steam_controller::SteamHaptic;
use rubylight_wire::{haptics, native_budget::Class};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Motor {
    generation: u16,
    counters: [u16; 3],
    levels: Levels,
    repeat: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Motors {
    pads: [Motor; 16],
    packet: Vec<u8>,
}
impl Motors {
    pub fn follow(&mut self, link: &Link, pads: &[Option<u16>; 16], now: Instant) {
        for (index, pad) in pads.iter().enumerate() {
            let motor = &mut self.pads[index];
            let generation = pad.unwrap_or_default();
            if motor.generation != generation {
                if motor.generation != 0 && motor.repeat.is_some() {
                    motor.stop(link, index as u8);
                }
                // A new input round may announce an unchanged controller.
                // Keep the counter across this gap.
                motor.generation = generation;
            } else if motor.repeat.is_some_and(|at| at <= now) {
                motor.levels(link, index as u8, &mut self.packet, now)
            }
        }
    }
    pub fn report(&mut self, link: &Link, id: u16, bytes: &[u8]) {
        let read = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
        let (controller, data) = match id {
            haptics::PACKET_TYPE => {
                let Some((id, _, samples)) = haptics::parse_pcm(bytes) else {
                    return;
                };
                (id, samples)
            }
            0x010b if bytes.len() == 10 => (read(&bytes[4..]), &bytes[6..]),
            0x5500..=0x5505 if bytes.len() >= 2 => (read(bytes), &bytes[2..]),
            _ => return,
        };
        let Some(motor) = self
            .pads
            .get_mut(usize::from(controller))
            .filter(|m| m.generation != 0)
        else {
            return;
        };
        let pad = controller as u8;
        match id {
            0x010b | 0x5500 if data.len() == 4 => {
                let offset = if id == 0x010b { 0 } else { 2 };
                motor.levels.0[offset] = read(data);
                motor.levels.0[offset + 1] = read(&data[2..]);
                if motor.levels == Levels::default() {
                    motor.stop(link, pad)
                } else {
                    motor.levels(link, pad, &mut self.packet, Instant::now())
                }
            }
            haptics::PACKET_TYPE => motor.send(link, pad, haptic::SAMPLES, data, &mut self.packet),
            0x5504 => {
                if let Ok(report) = SteamHaptic::decode(bytes) {
                    motor.send(link, pad, haptic::REPORT, report.report(), &mut self.packet);
                }
            }
            0x5501..=0x5503 | 0x5505 => link.notify(Urgent::Message(Message {
                action: false,
                scope: controller,
                epoch: motor.generation,
                id,
                payload: bytes,
            })),
            _ => {}
        }
    }
}
impl Motor {
    fn next(&mut self, kind: u8) -> u16 {
        let n = &mut self.counters[usize::from(kind - 1)];
        *n = n.wrapping_add(1);
        *n
    }
    fn stop(&mut self, link: &Link, controller: u8) {
        self.levels = Levels::default();
        self.repeat = None;
        link.notify(Urgent::MotorZero {
            controller,
            generation: self.generation,
            counter: self.next(haptic::LEVELS),
        });
    }
    fn levels(&mut self, link: &Link, controller: u8, out: &mut Vec<u8>, now: Instant) {
        self.repeat = Some(now + Duration::from_millis(100));
        self.send(link, controller, haptic::LEVELS, &self.levels.encode(), out);
    }
    fn send(&mut self, link: &Link, controller: u8, what: u8, bytes: &[u8], out: &mut Vec<u8>) {
        out.clear();
        out.resize(dg::HEADER_BYTES, 0);
        out.extend_from_slice(
            &PartHead {
                kind: kind::HAPTICS,
                ..Default::default()
            }
            .encode(),
        );
        let h = Haptics {
            controller,
            what,
            generation: self.generation,
            counter: self.next(what),
            bytes,
        };
        if h.encode_into(out) {
            out.resize(out.len() + dg::TAG_BYTES, 0);
            let _ = link.output.send(Class::Haptics, 0, 0, out);
        }
    }
}
