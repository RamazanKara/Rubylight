//! The virtual keyboard and mice every stream shares, and the way from session records to them.
use super::{
    Key, Record,
    ei::Ei,
    reconnect::Link,
    typing::{LEVEL_KEYS, Text},
    uinput::{
        Axis, Description, Device, EV_ABS, EV_KEY, EV_REL, Emit, LED_CAPSL, Report, SYN, available,
    },
    wayland::Virtual,
};
use anyhow::{Context, Result};
use rubylight_linux_desktop::{
    game_mode,
    gamescope::{self, Session},
};
use std::sync::{
    Arc, Mutex, PoisonError, Weak,
    atomic::{AtomicU8, Ordering},
};

const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_HI_RES: u16 = 11;
const REL_HWHEEL_HI_RES: u16 = 12;
const BTN_LEFT: u16 = 0x110;

enum Backend {
    Uinput {
        keyboard: Device,
        mouse: Device,
        /// Absolute motion across the whole desktop, a device of its own as in a VM's tablet:
        /// games that read relative motion must not see it.
        tablet: Device,
    },
    Wayland(Box<Link<Virtual>>),
    Gamescope(Box<Link<Ei>>),
}
pub(super) struct Devices {
    backend: Backend,
    /// Scroll not yet a whole notch, vertical and horizontal, for `REL_WHEEL`.
    notches: Mutex<[i32; 2]>,
    text: Mutex<Text>,
    /// The keys of [`LEVEL_KEYS`] that a client holds.
    held: AtomicU8,
}
/// Keeps the shared devices plugged.
pub(super) struct Lease(Arc<Devices>);

static DESKTOP: Mutex<Weak<Devices>> = Mutex::new(Weak::new());
static GAME: Mutex<Weak<Devices>> = Mutex::new(Weak::new());

pub(super) fn acquire(game: Option<&Session>) -> Result<Lease> {
    let owner = if game.is_some() { &GAME } else { &DESKTOP };
    let mut slot = owner.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(devices) = slot.upgrade() {
        return Ok(Lease(devices));
    }
    let backend = match game {
        Some(game) => Backend::Gamescope(Box::new(Link::new(
            Ei::connect(game)?,
            Ei::game_mode,
            Ei::game_mode_ended,
        ))),
        None => desktop_devices()?,
    };
    let devices = Arc::new(Devices::new(backend));
    *slot = Arc::downgrade(&devices);
    Ok(Lease(devices))
}

fn desktop_devices() -> Result<Backend> {
    crate::process::ensure_streaming_session()?;
    anyhow::ensure!(
        !gamescope::reserved(),
        "desktop input is unavailable during a gamescope session"
    );
    if game_mode::active() {
        match Ei::game_mode() {
            Ok(ei) => {
                return Ok(Backend::Gamescope(Box::new(Link::new(
                    ei,
                    Ei::game_mode,
                    Ei::game_mode_ended,
                ))));
            }
            Err(error) => tracing::warn!(
                "Gamescope takes no input directly, so the mouse can't jump to a position: {error:#}"
            ),
        }
    }
    if super::seat_pads::enabled() {
        return Virtual::open()
            .map(|wayland| {
                tracing::info!("seat input goes to the seat compositor's virtual devices");
                Backend::Wayland(Box::new(Link::new(
                    wayland,
                    Virtual::open,
                    Virtual::disconnected,
                )))
            })
            .context("seat keyboard and mouse need the seat Wayland compositor's virtual input");
    }
    match uinput_devices() {
        Ok(backend) => {
            tracing::info!("input goes to uinput devices");
            Ok(backend)
        }
        Err(uinput) => match Virtual::open() {
            Ok(wayland) => {
                tracing::info!(
                    reason = %format!("{uinput:#}"),
                    "input goes to the compositor's virtual devices"
                );
                Ok(Backend::Wayland(Box::new(Link::new(
                    wayland,
                    Virtual::open,
                    Virtual::disconnected,
                ))))
            }
            Err(wayland) => {
                tracing::debug!(%wayland, "no virtual input through the compositor");
                Err(uinput)
            }
        },
    }
}
fn uinput_devices() -> Result<Backend> {
    let none = &mut std::iter::empty::<u16>();
    let plain = Description {
        name: "",
        id: None,
        phys: None,
        keys: none,
        relative: &[],
        axes: &[],
        properties: &[],
        force_feedback: false,
        leds: &[],
    };
    let keyboard = Device::create(Description {
        name: "Rubylight Keyboard",
        // Every key below the buttons, and the few media keys above them.
        keys: &mut (1u16..=0xf8).chain(0x160..=0x1bd).chain(0x1d0..=0x1df),
        // The desktop tells every keyboard with this light when Caps Lock is on.
        leds: &[LED_CAPSL],
        ..plain
    })?;
    let mouse = Device::create(Description {
        name: "Rubylight Mouse",
        id: None,
        phys: None,
        keys: &mut (BTN_LEFT..BTN_LEFT + 8),
        relative: &[
            REL_X,
            REL_Y,
            REL_WHEEL,
            REL_HWHEEL,
            REL_WHEEL_HI_RES,
            REL_HWHEEL_HI_RES,
        ],
        axes: &[],
        properties: &[],
        force_feedback: false,
        leds: &[],
    })?;
    let whole = Axis {
        maximum: 65535,
        ..Default::default()
    };
    let tablet = Device::create(Description {
        name: "Rubylight Absolute Mouse",
        id: None,
        phys: None,
        keys: &mut (BTN_LEFT..BTN_LEFT + 3),
        relative: &[],
        axes: &[(0, whole), (1, whole)],
        properties: &[],
        force_feedback: false,
        leds: &[],
    })?;
    Ok(Backend::Uinput {
        keyboard,
        mouse,
        tablet,
    })
}

/// The evdev key of a key record: a set-1 scan code, extended or not, or a virtual key.
pub(super) fn evdev_key(code: Key, extended: bool) -> Option<u16> {
    match code {
        // Keypad Enter shares its virtual key with Enter.
        Key::Virtual(0x0d) if extended => Some(96),
        Key::Virtual(vk) => crate::keylayout::evdev_of_vk(vk, None),
        Key::Scan(scan) => scan_evdev(scan, extended),
    }
}

/// USB keyboard usage on a Linux evdev keymap. Pause is a key of its
/// own there, separate from the extended Break scan code.
pub(crate) fn hid_evdev(usage: u8) -> Option<u16> {
    if usage == 0x48 {
        return Some(119);
    }
    let (scan, extended) = butterpollo_input_policy::hid_keymap::keyboard_scancode(usage)?;
    scan_evdev(scan, extended)
}

fn scan_evdev(scan: u16, extended: bool) -> Option<u16> {
    if extended {
        return Some(match scan {
            0x1c => 96,
            0x1d => 97,
            0x35 => 98,
            0x37 => 99,
            0x38 => 100,
            0x45 => 69,
            0x46 => 0x19b,
            0x47 => 102,
            0x48 => 103,
            0x49 => 104,
            0x4b => 105,
            0x4d => 106,
            0x4f => 107,
            0x50 => 108,
            0x51 => 109,
            0x52 => 110,
            0x53 => 111,
            0x5b => 125,
            0x5c => 126,
            0x5d => 127,
            0x5e => 116,
            0x5f => 142,
            0x63 => 143,
            0x10 => 165,
            0x19 => 163,
            0x20 => 113,
            0x21 => 140,
            0x22 => 164,
            0x24 => 166,
            0x2e => 114,
            0x30 => 115,
            0x32 => 172,
            0x65 => 217,
            0x66 => 156,
            0x67 => 173,
            0x68 => 128,
            0x69 => 159,
            0x6a => 158,
            0x6b => 157,
            0x6c => 155,
            0x6d => 226,
            _ => return None,
        });
    }
    Some(match scan {
        0x54 => 99,
        1..=0x58 => scan,
        0x64..=0x6e => 183 + scan - 0x64,
        0x76 => 194,
        0x70 => 93,
        0x73 => 89,
        0x79 => 92,
        0x7b => 94,
        0x7d => 124,
        0x7e => 121,
        0xf1 => 123,
        0xf2 => 122,
        _ => return None,
    })
}

impl Devices {
    fn new(backend: Backend) -> Self {
        let mut text = Text::default();
        text.discover(matches!(backend, Backend::Uinput { .. }));
        Self {
            backend,
            notches: Mutex::default(),
            text: Mutex::new(text),
            held: AtomicU8::new(0),
        }
    }

    /// The agent has its own devices. Dropping them releases any unfinished chord or drag
    /// without touching buttons or keys held by a stream.
    pub(super) fn separate_desktop() -> Result<Self> {
        let backend = desktop_devices()?;
        if matches!(backend, Backend::Uinput { .. }) {
            // Give the seat its usual time to discover newly plugged devices before first use.
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        Ok(Self::new(backend))
    }

    fn keys(&self, events: &[(u16, bool)]) -> Result<()> {
        match &self.backend {
            Backend::Uinput { keyboard, .. } => {
                if let &[(code, down)] = events {
                    return keyboard.emit(&[Emit(EV_KEY, code, i32::from(down)), SYN]);
                }
                // Most characters fit in one write. Each key gets a SYN.
                let mut report = [[SYN; 2]; 20];
                for chunk in events.chunks(report.len()) {
                    for (pair, &(code, down)) in report.iter_mut().zip(chunk) {
                        pair[0] = Emit(EV_KEY, code, i32::from(down));
                    }
                    keyboard.emit(report[..chunk.len()].as_flattened())?;
                }
                Ok(())
            }
            Backend::Wayland(wayland) => wayland.send(|w| w.keys(events)),
            Backend::Gamescope(ei) => ei.send(|e| e.keys(events)),
        }
    }
    /// Types the character that `unit` completes.
    fn unicode(&self, unit: u16) -> Result<()> {
        let mut text = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(c) = text.character(unit) else {
            return Ok(());
        };
        let keyboard = match &self.backend {
            Backend::Uinput { keyboard, .. } => Some(keyboard),
            _ => None,
        };
        text.follow(keyboard);
        if let Backend::Wayland(wayland) = &self.backend {
            text.caps = wayland.send(|w| Ok(w.caps()))?;
        }
        let Some(events) = text.events(c, self.held.load(Ordering::Relaxed)) else {
            return Ok(());
        };
        // Use the same device as ordinary keys so a release stays ordered
        // without waiting for the compositor to acknowledge each character.
        if keyboard.is_some() {
            // Each press and each release is a report of its own.
            text.make_room(events.len() * 2);
        }
        self.keys(&events)
    }
    fn emit(&self, input: Record, out: &mut Report) -> Result<()> {
        match input {
            Record::Key {
                code,
                extended,
                down,
            } => {
                let code =
                    evdev_key(code, extended).context("the client key has no Linux mapping")?;
                self.keys(&[(code, down)])?;
                if let Some(bit) = LEVEL_KEYS.iter().position(|key| *key == code) {
                    if down {
                        self.held.fetch_or(1 << bit, Ordering::Relaxed);
                    } else {
                        self.held.fetch_and(!(1 << bit), Ordering::Relaxed);
                    }
                }
            }
            Record::Unicode { unit, down } => {
                if down {
                    self.unicode(unit)?;
                }
            }
            Record::Absolute { x, y } => {
                debug_assert!(out.is_empty());
                let (x, y) = (x.clamp(0, 65535), y.clamp(0, 65535));
                match &self.backend {
                    Backend::Uinput { tablet, .. } => {
                        tablet.emit(&[Emit(EV_ABS, 0, x), Emit(EV_ABS, 1, y), SYN])?;
                    }
                    Backend::Wayland(wayland) => {
                        wayland.send(|w| w.absolute(x as u32, y as u32))?
                    }
                    Backend::Gamescope(ei) => ei.send(|e| e.absolute(x, y))?,
                }
            }
            Record::Relative { x, y } => {
                if x != 0 {
                    out.push(Emit(EV_REL, REL_X, x));
                }
                if y != 0 {
                    out.push(Emit(EV_REL, REL_Y, y));
                }
                out.push(SYN);
            }
            Record::Button { button, down } => {
                // Moonlight sends middle before right. Evdev puts right first.
                let offset = match button {
                    1 => 0,
                    2 => 2,
                    3 => 1,
                    5 => 4,
                    _ => 3,
                };
                out.extend([Emit(EV_KEY, BTN_LEFT + offset, i32::from(down)), SYN]);
            }
            Record::Scroll { amount, horizontal } => {
                let index = usize::from(horizontal);
                let (hi_res, notch) = if horizontal {
                    (REL_HWHEEL_HI_RES, REL_HWHEEL)
                } else {
                    (REL_WHEEL_HI_RES, REL_WHEEL)
                };
                let mut left = self.notches.lock().unwrap_or_else(PoisonError::into_inner);
                left[index] = left[index].saturating_add(amount);
                let whole = left[index] / 120;
                left[index] -= whole * 120;
                out.push(Emit(EV_REL, hi_res, amount));
                if whole != 0 {
                    out.push(Emit(EV_REL, notch, whole));
                }
                out.push(SYN);
            }
        }
        Ok(())
    }
    /// Writes the mouse events collected so far.
    fn flush(&self, out: &mut Report) -> Result<()> {
        if out.is_empty() {
            return Ok(());
        }
        let result = match &self.backend {
            Backend::Uinput { mouse, .. } => mouse.emit(out),
            Backend::Wayland(wayland) => wayland.send(|w| w.mouse(out)),
            Backend::Gamescope(ei) => ei.send(|e| e.mouse(out)),
        };
        out.clear();
        result
    }
    /// How many of `inputs` went out, in order, and why the next did not.
    pub(super) fn inject(&self, inputs: &[Record]) -> (usize, Result<()>) {
        if crate::process::console_moved_on() {
            return (0, Err(anyhow::anyhow!("the graphical login is inactive")));
        }
        if !matches!(self.backend, Backend::Gamescope(_)) && gamescope::reserved() {
            return (
                0,
                Err(anyhow::anyhow!(
                    "desktop input is unavailable during a gamescope session"
                )),
            );
        }
        let mut mouse = Report::new();
        // Keyboard and tablet writes cannot overtake the buffered mouse. Count a
        // press only once the write that carries it has actually succeeded.
        let mut sent = 0;
        for (index, input) in inputs.iter().enumerate() {
            if matches!(
                input,
                Record::Key { .. } | Record::Unicode { .. } | Record::Absolute { .. }
            ) {
                if let Err(error) = self.flush(&mut mouse) {
                    return (sent, Err(error));
                }
                sent = index;
            }
            if let Err(error) = self.emit(*input, &mut mouse) {
                return (sent, Err(error));
            }
            if mouse.is_empty() {
                sent = index + 1;
            }
        }
        match self.flush(&mut mouse) {
            Ok(()) => (inputs.len(), Ok(())),
            Err(error) => (sent, Err(error)),
        }
    }
}

impl Lease {
    /// Keep a game's handshake moving even before the first key arrives.
    pub(super) fn refresh(&self) -> Result<()> {
        if let Backend::Gamescope(ei) = &self.0.backend {
            ei.send(Ei::update)?;
        }
        Ok(())
    }

    /// The route stays fixed for the life of this injector. A disconnected game
    /// must never deliver a key (even its release) to the login desktop.
    pub(super) fn inject(&self, inputs: &[Record]) -> (usize, Result<()>) {
        self.0.inject(inputs)
    }
}

/// Moves the mouse by nothing visible, which counts as activity and lights the displays.
pub(crate) fn nudge() -> Result<()> {
    anyhow::ensure!(
        !gamescope::reserved(),
        "a headless game does not wake the desktop"
    );
    let lease = acquire(None)?;
    let motion = |x| Record::Relative { x, y: 0 };
    // A device plugged just now is opened by the desktop first.
    if available() && Arc::strong_count(&lease.0) == 1 {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    lease
        .0
        .inject(&[motion(1), motion(-1)])
        .1
        .context("moving the mouse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_mouse_batch_cannot_claim_a_press_before_a_key() {
        let sink = || Device::test_file(tempfile::tempfile().unwrap());
        let devices = Devices::new(Backend::Uinput {
            keyboard: sink(),
            mouse: Device::test_file(std::fs::File::open("/dev/null").unwrap()),
            tablet: sink(),
        });
        let (sent, result) = devices.inject(&[
            Record::virtual_key(0x41, true),
            Record::Button {
                button: 1,
                down: true,
            },
            Record::Button {
                button: 2,
                down: true,
            },
            Record::virtual_key(0x41, false),
        ]);
        assert_eq!(sent, 1);
        assert!(result.is_err());
    }

    #[test]
    fn a_stalled_layout_query_cannot_hold_up_a_key_release() {
        let (keyboard, recorded) = Device::recording();
        let sink = || Device::test_file(tempfile::tempfile().unwrap());
        let devices = Devices::new(Backend::Uinput {
            keyboard,
            mouse: sink(),
            tablet: sink(),
        });
        let _pending = devices.text.lock().unwrap().stall_discovery();
        let (sent, received) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let records = [
                Record::Unicode {
                    unit: b'a'.into(),
                    down: true,
                },
                Record::virtual_key(0x08, false),
            ];
            sent.send(devices.inject(&records).0).unwrap();
        });
        assert_eq!(
            received
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            2
        );
        worker.join().unwrap();
        let keys: Vec<_> = recorded
            .events()
            .into_iter()
            .filter(|e| e.0 == EV_KEY)
            .map(|e| (e.1, e.2))
            .collect();
        assert_eq!(keys, [(30, 1), (30, 0), (14, 0)]);
    }

    /// A client on a PC with a German keyboard sends a long text at once, with a key in between.
    #[test]
    fn long_text_keeps_its_letters_and_its_order_on_the_desktops_layout() {
        let Some(text) = Text::on("de", "") else {
            return;
        };
        let (keyboard, recorded) = Device::recording();
        let sink = || Device::test_file(tempfile::tempfile().unwrap());
        let devices = Devices::new(Backend::Uinput {
            keyboard,
            mouse: sink(),
            tablet: sink(),
        });
        *devices.text.lock().unwrap() = text;
        let sentence = "Zwölf Boxkämpfer jagen Viktor quer über den Sylter Deich: yz@{[]}~^! ";
        let units = |down| {
            let unit = move |unit| Record::Unicode { unit, down };
            sentence.encode_utf16().map(unit)
        };
        let mut records: Vec<_> = units(true)
            .zip(units(false))
            .flat_map(<[_; 2]>::from)
            .collect();
        records.extend([
            Record::virtual_key(0x08, true),
            Record::virtual_key(0x08, false),
        ]);
        let started = std::time::Instant::now();
        assert!(devices.inject(&records).1.is_ok());
        let took = started.elapsed();
        let written = recorded.events();
        let keys: Vec<_> = written
            .iter()
            .filter(|event| event.0 == EV_KEY)
            .map(|event| (event.1, event.2 != 0))
            .collect();
        assert_eq!(
            written.len(),
            keys.len() * 2,
            "each key has a report of its own"
        );
        assert_eq!(keys[keys.len() - 2..], [(14, true), (14, false)]);
        let (shown, held) = devices
            .text
            .lock()
            .unwrap()
            .shown(&keys[..keys.len() - 2], vec![]);
        assert_eq!((shown.as_str(), held), (sentence, vec![]));
        // The kernel holds 64 events for the desktop and drops them all when one more comes.
        let least = std::time::Duration::from_millis(4) * (written.len() as u32 / 64);
        assert!(took >= least, "{} events in {took:?}", written.len());
    }

    fn scan(code: u16, extended: bool) -> Option<u16> {
        evdev_key(Key::Scan(code), extended)
    }
    #[test]
    fn scan_codes_become_evdev_keys() {
        assert_eq!(hid_evdev(0x04), Some(30));
        assert_eq!(hid_evdev(0x48), Some(119));
        assert_eq!(hid_evdev(0x58), Some(96));
        assert_eq!(hid_evdev(0xe4), Some(97));
        assert_eq!(scan(0x1e, false), Some(30));
        assert_eq!(scan(0x4b, true), Some(105));
        assert_eq!(scan(0x4b, false), Some(75));
        assert_eq!(scan(0x1c, true), Some(96));
        assert_eq!(scan(0x64, false), Some(183));
        assert_eq!(scan(0x76, false), Some(194));
    }
}
