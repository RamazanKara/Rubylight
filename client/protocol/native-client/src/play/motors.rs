//! Ordered levels and stops per pad, independent of PCM and reports. Expiry is serviced
//! by the existing sound receive deadline, including during a picture pause.
use super::{Active, Live};
use nightjar_engine::{
    control::{ControlEvent as Event, haptics::Pcm},
    session::Shared,
};
use rubylight_native::wire::{
    datagram::{HAPTICS_HOLD_MS, Haptics, Levels, haptic, newer},
    record::Message,
};
use rubylight_protocol::steam_controller::{SteamHaptic, SteamSettings};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Motors([Pad; 16]);

#[derive(Default)]
struct Pad {
    generation: u16,
    last: [Option<u16>; 3],
    off: Option<Instant>,
    sequence: u32,
}

impl Pad {
    fn accept(&mut self, current: u16, generation: u16, counter: u16, kind: u8) -> bool {
        if current == 0 || current != generation {
            return false;
        }
        if self.generation != generation {
            self.last.fill(None);
            self.generation = generation;
        }
        let Some(last) = self.last.get_mut(usize::from(kind.wrapping_sub(1))) else {
            return false;
        };
        if last.is_some_and(|last| !newer(counter, last)) {
            return false;
        }
        *last = Some(counter);
        true
    }
    fn levels(&mut self, shared: &Shared, controller: u16, levels: Levels) {
        let [low_frequency, high_frequency, left, right] = levels.0;
        self.off = (levels != Levels::default())
            .then(|| Instant::now() + Duration::from_millis(HAPTICS_HOLD_MS.into()));
        shared.listener.control_event(Event::Rumble {
            controller,
            low_frequency,
            high_frequency,
        });
        shared.listener.control_event(Event::RumbleTriggers {
            controller,
            left,
            right,
        });
    }
}
impl Active {
    pub fn haptics(&self, live: &Live, h: Haptics<'_>) {
        let Some(shared) = live.listener() else {
            return;
        };
        let index = usize::from(h.controller);
        let mut motors = self.sockets.motors.lock().unwrap();
        let pad = &mut motors.0[index];
        let current = live.input.generations[index].load(Ordering::Acquire);
        let controller = h.controller.into();
        // An unplug may be published before the old reliable zero arrives.
        // Silence the old generation even if the first new packet is PCM.
        if pad.off.is_some() && pad.generation != current {
            pad.levels(&shared, controller, Levels::default());
        }
        if shared.stopping.load(Ordering::Acquire)
            || !pad.accept(current, h.generation, h.counter, h.what)
        {
            return;
        }
        match h.what {
            haptic::LEVELS => {
                if let Some(levels) = Levels::decode(h.bytes) {
                    pad.levels(&shared, controller, levels)
                }
            }
            haptic::SAMPLES => {
                pad.sequence = pad.sequence.wrapping_add(1);
                shared.listener.control_event(Event::ControllerHaptics(Pcm {
                    controller,
                    sequence: pad.sequence,
                    samples: h.bytes.to_vec(),
                }));
            }
            haptic::REPORT => {
                if let Ok(report) = SteamHaptic::new(controller, h.bytes) {
                    shared.listener.control_event(Event::SteamHaptic(report))
                }
            }
            _ => {}
        }
    }
    pub fn motor_deadline(
        &self,
        live: &Live,
        shared: &Shared,
        mut wait: Duration,
        ending: bool,
    ) -> Duration {
        let now = Instant::now();
        for (index, pad) in self.sockets.motors.lock().unwrap().0.iter_mut().enumerate() {
            if let Some(at) = pad.off {
                if ending
                    || now >= at
                    || pad.generation != live.input.generations[index].load(Ordering::Acquire)
                {
                    pad.levels(shared, index as u16, Levels::default());
                } else {
                    wait = wait.min(at - now);
                }
            }
        }
        wait
    }
}
impl Live {
    pub fn listener(&self) -> Option<std::sync::Arc<Shared>> {
        self.shared.get()?.upgrade()
    }
    pub fn pad_message(&self, m: Message<'_>) {
        let Some(shared) = self.listener() else {
            return;
        };
        let controller = m.scope;
        let Some(current) = self.input.generations.get(usize::from(controller)) else {
            return;
        };
        let p = m.payload;
        if shared.stopping.load(Ordering::Acquire)
            || m.epoch == 0
            || m.epoch != current.load(Ordering::Acquire)
            || !p.starts_with(&controller.to_le_bytes())
        {
            return;
        }
        let event = match (m.id, p.len()) {
            (0x5501, 5) => Event::SetMotionEventState {
                controller,
                report_rate_hz: u16::from_le_bytes([p[2], p[3]]),
                motion_type: p[4],
            },
            (0x5502, 5) => Event::SetControllerLed {
                controller,
                r: p[2],
                g: p[3],
                b: p[4],
            },
            (0x5503, 25) => Event::AdaptiveTriggers {
                controller,
                event_flags: p[2],
                type_left: p[3],
                type_right: p[4],
                left: p[5..15].try_into().unwrap(),
                right: p[15..25].try_into().unwrap(),
            },
            (0x5505, 31) => match SteamSettings::decode(p) {
                Ok(settings) => Event::SteamSettings(settings),
                Err(_) => return,
            },
            _ => return,
        };
        shared.listener.control_event(event)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_input_stale_generation_and_rumble_behind_urgent_zero() {
        let mut p = Pad::default();
        assert!(!p.accept(0, 0, 1, haptic::LEVELS));
        assert!(p.accept(1, 1, 65534, haptic::LEVELS));
        assert!(p.accept(1, 1, 0, haptic::LEVELS));
        assert!(!p.accept(1, 1, 65535, haptic::LEVELS));
        assert!(!p.accept(2, 1, 1, haptic::LEVELS));
        assert!(p.accept(2, 2, 1, haptic::LEVELS));
        assert!(!p.accept(2, 2, 1, haptic::LEVELS));
    }
}

#[cfg(test)]
#[test]
fn native_input_samples_cannot_cancel_urgent_zero() {
    let mut pad = Pad::default();
    assert!(pad.accept(1, 1, 7, haptic::LEVELS));
    assert!(pad.accept(1, 1, 9, haptic::SAMPLES));
    assert!(pad.accept(1, 1, 10, haptic::REPORT));
    assert!(pad.accept(1, 1, 8, haptic::LEVELS));
    assert!(!pad.accept(1, 1, 7, haptic::LEVELS));
}
