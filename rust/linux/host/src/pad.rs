//! A virtual Xbox 360 controller, which games and Steam know without setup.

use anyhow::{Context, Result};
use evdev::{
    AbsInfo, AbsoluteAxisCode as Axis, AttributeSet, BusType, EventSummary, EventType,
    FFEffectCode, FFEffectKind, InputEvent, InputId, KeyCode, UInputCode, UinputAbsSetup,
    uinput::VirtualDevice,
};
use std::{
    collections::HashMap,
    os::fd::{AsRawFd, RawFd},
    time::{Duration, Instant},
};

/// A controller's state, as clients send it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) buttons: u32,
    pub(crate) left_trigger: u8,
    pub(crate) right_trigger: u8,
    /// Left x and y, right x and y; up is positive.
    pub(crate) sticks: [i16; 4],
}

/// The motors' strengths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Motors {
    pub(crate) strong: u16,
    pub(crate) weak: u16,
}

const UP: u32 = 0x1;
const DOWN: u32 = 0x2;
const LEFT: u32 = 0x4;
const RIGHT: u32 = 0x8;
const BUTTONS: [(u32, KeyCode); 11] = [
    (0x10, KeyCode::BTN_START),
    (0x20, KeyCode::BTN_SELECT),
    (0x40, KeyCode::BTN_THUMBL),
    (0x80, KeyCode::BTN_THUMBR),
    (0x100, KeyCode::BTN_TL),
    (0x200, KeyCode::BTN_TR),
    (0x400, KeyCode::BTN_MODE),
    (0x1000, KeyCode::BTN_SOUTH),
    (0x2000, KeyCode::BTN_EAST),
    // The kernel's Xbox driver calls X and Y by these names.
    (0x4000, KeyCode::BTN_NORTH),
    (0x8000, KeyCode::BTN_WEST),
];

struct Effect {
    motors: Motors,
    length: Duration,
    /// When it was started, while it plays.
    playing: Option<Instant>,
}

pub(crate) struct Pad {
    device: VirtualDevice,
    effects: HashMap<i16, Effect>,
    motors: Motors,
}

impl AsRawFd for Pad {
    fn as_raw_fd(&self) -> RawFd {
        self.device.as_raw_fd()
    }
}

/// -1, 0 or 1 for a pair of opposite buttons.
fn hat(buttons: u32, less: u32, more: u32) -> i32 {
    i32::from(buttons & more != 0) - i32::from(buttons & less != 0)
}

impl Pad {
    pub(crate) fn new() -> Result<Self> {
        let keys: AttributeSet<KeyCode> = BUTTONS.iter().map(|(_, key)| *key).collect();
        let effects: AttributeSet<FFEffectCode> = [FFEffectCode::FF_RUMBLE].into_iter().collect();
        let mut builder = VirtualDevice::builder()
            .context("no virtual controllers: /dev/uinput")?
            .name("Microsoft X-Box 360 pad")
            .input_id(InputId::new(BusType::BUS_USB, 0x045e, 0x028e, 0x0110))
            .with_keys(&keys)?
            .with_ff(&effects)?
            .with_ff_effects_max(16);
        let stick = AbsInfo::new(0, -32768, 32767, 16, 128, 0);
        let trigger = AbsInfo::new(0, 0, 255, 0, 0, 0);
        let hat = AbsInfo::new(0, -1, 1, 0, 0, 0);
        for (axis, info) in [
            (Axis::ABS_X, stick),
            (Axis::ABS_Y, stick),
            (Axis::ABS_RX, stick),
            (Axis::ABS_RY, stick),
            (Axis::ABS_Z, trigger),
            (Axis::ABS_RZ, trigger),
            (Axis::ABS_HAT0X, hat),
            (Axis::ABS_HAT0Y, hat),
        ] {
            builder = builder.with_absolute_axis(&UinputAbsSetup::new(axis, info))?;
        }
        let device = builder.build().context("could not make a controller")?;
        // SAFETY: the descriptor is open, and F_SETFL takes an integer.
        let set = unsafe { libc::fcntl(device.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        anyhow::ensure!(set == 0, std::io::Error::last_os_error());
        Ok(Self {
            device,
            effects: HashMap::new(),
            motors: Motors::default(),
        })
    }

    pub(crate) fn hold(&mut self, held: Held) -> Result<()> {
        let axis = |axis: Axis, value| InputEvent::new(EventType::ABSOLUTE.0, axis.0, value);
        // Linux has down as positive; `!` turns around without overflowing.
        let [left_x, left_y, right_x, right_y] = held.sticks;
        let mut events = vec![
            axis(Axis::ABS_X, left_x.into()),
            axis(Axis::ABS_Y, (!left_y).into()),
            axis(Axis::ABS_RX, right_x.into()),
            axis(Axis::ABS_RY, (!right_y).into()),
            axis(Axis::ABS_Z, held.left_trigger.into()),
            axis(Axis::ABS_RZ, held.right_trigger.into()),
            axis(Axis::ABS_HAT0X, hat(held.buttons, LEFT, RIGHT)),
            axis(Axis::ABS_HAT0Y, hat(held.buttons, UP, DOWN)),
        ];
        events.extend(BUTTONS.iter().map(|(flag, key)| {
            InputEvent::new(EventType::KEY.0, key.0, (held.buttons & flag != 0).into())
        }));
        self.device.emit(&events).context("controller")
    }

    /// Handles the game's rumble requests. Returns the motors' strengths when they change.
    pub(crate) fn rumble(&mut self) -> Result<Option<Motors>> {
        let events: Vec<InputEvent> = match self.device.fetch_events() {
            Ok(events) => events.collect(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Vec::new(),
            Err(error) => return Err(error).context("controller"),
        };
        for event in events {
            match event.destructure() {
                EventSummary::UInput(event, UInputCode::UI_FF_UPLOAD, _) => {
                    let mut upload = self.device.process_ff_upload(event)?;
                    let effect = upload.effect();
                    let motors = match effect.kind {
                        FFEffectKind::Rumble {
                            strong_magnitude,
                            weak_magnitude,
                        } => Motors {
                            strong: strong_magnitude,
                            weak: weak_magnitude,
                        },
                        _ => Motors::default(),
                    };
                    // Games change an effect while it plays.
                    let id = upload.effect_id();
                    let playing = self.effects.get(&id).and_then(|known| known.playing);
                    self.effects.insert(
                        id,
                        Effect {
                            motors,
                            length: Duration::from_millis(effect.replay.length.into()),
                            playing,
                        },
                    );
                    upload.set_retval(0);
                }
                EventSummary::UInput(event, UInputCode::UI_FF_ERASE, _) => {
                    let erase = self.device.process_ff_erase(event)?;
                    if let Ok(id) = i16::try_from(erase.effect_id()) {
                        self.effects.remove(&id);
                    }
                }
                EventSummary::ForceFeedback(_, code, value) => {
                    let effect = i16::try_from(code.0)
                        .ok()
                        .and_then(|id| self.effects.get_mut(&id));
                    if let Some(effect) = effect {
                        effect.playing = (value > 0).then(Instant::now);
                    }
                }
                _ => {}
            }
        }
        let mut motors = Motors::default();
        for effect in self.effects.values_mut() {
            // No length means until it is stopped.
            effect.playing = effect
                .playing
                .filter(|began| effect.length.is_zero() || began.elapsed() < effect.length);
            if effect.playing.is_some() {
                motors.strong = motors.strong.max(effect.motors.strong);
                motors.weak = motors.weak.max(effect.motors.weak);
            }
        }
        Ok((std::mem::replace(&mut self.motors, motors) != motors).then_some(motors))
    }
}
