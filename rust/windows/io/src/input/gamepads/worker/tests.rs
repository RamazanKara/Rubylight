//! Exercise native feedback waits and injector handoff with device-free pads.
use super::*;
use crate::input::{GamepadThread, PadReport};
use butterpollo_session::{
    gamepad_thread::testing::{self, Gate, Polling, state},
    idle_gamepad as idle,
};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
const RUMBLE_DATA: u16 = 0x010b;

pub(crate) fn fake() -> (GamepadThread, Arc<Gate>, Arc<Mutex<Vec<String>>>) {
    testing::fake::<Gamepads>()
}

/// A virtual Steam Controller: the reports the test queues are what Steam
/// wrote to it since the last poll.
#[derive(Default)]
struct SteamReports {
    tones: Mutex<Vec<SteamHaptic>>,
    released: AtomicBool,
}
struct SteamFake {
    reports: Arc<SteamReports>,
    plugged: bool,
}
impl Pads<WaitSource> for SteamFake {
    fn apply(&mut self, _: &Event) -> Result<()> {
        self.plugged = true;
        Ok(())
    }
    idle!(refresh feedback motion_supported);
    fn release_all(&mut self) -> Result<()> {
        self.reports.released.store(true, Ordering::Release);
        Ok(())
    }
    fn steam_haptics(&mut self) -> Vec<SteamHaptic> {
        std::mem::take(&mut self.reports.tones.lock().unwrap())
    }
    /// Controller 0's pad, once plugged, is the Steam Controller.
    fn steam_pads(&self) -> u16 {
        u16::from(self.plugged)
    }
    fn plugged(&self) -> bool {
        self.plugged
    }
}
fn steam_fake() -> (GamepadThread, Arc<SteamReports>) {
    let reports = Arc::new(SteamReports::default());
    let pads = GamepadThread::spawn_reported(
        {
            let reports = reports.clone();
            move || {
                Ok(SteamFake {
                    reports: reports.clone(),
                    plugged: false,
                })
            }
        },
        Default::default(),
    )
    .unwrap();
    (pads, reports)
}

/// A Steam Controller that Automatic chose (on-screen Steam Controller controls while Steam
/// runs) has every back grip: an unmapped press says nothing, unlike on another controller's pad.
#[test]
fn an_automatic_steam_controller_keeps_its_back_grips_without_a_hint() {
    let (pads, _) = steam_fake();
    let warnings = Arc::new(Warnings::default());
    pads.set_warnings(warnings.clone());
    pads.set_policy(Policy::resolve(&Default::default()).unwrap());
    pads.send(Event::Arrival {
        id: 0,
        kind: 1,
        capabilities: 0x600,
        buttons: 0x0f_0000,
    });
    assert!(pads.wait_ready(1, Duration::from_secs(10)));
    pads.send(state(0, 1, 0x01_0000, 0));
    assert!(warnings.snapshot().is_empty());
    pads.send(state(1, 0b11, 0x01_0000, 0));
    let entries = warnings.snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].code, "input_back_grips");
}

/// Steam's 0x82 tone on both pads at full gain, held 10 s unless stopped.
fn steam_tone(reports: &SteamReports) {
    let tone = SteamHaptic::new(0, &[0x82, 2, 3, 0]).unwrap();
    reports.tones.lock().unwrap().push(tone);
}
const ON: [u8; 4] = [0xff; 4];
const OFF: [u8; 4] = [0; 4];
/// Controller 0's rumble reports, collected until `last` comes or a
/// second passes.
fn rumbles_until(pads: &GamepadThread, last: Option<[u8; 4]>) -> Vec<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut rumbles = Vec::new();
    while Instant::now() < deadline {
        for report in pads.reports() {
            if let PadReport::Feedback {
                id: 0,
                kind: RUMBLE_DATA,
                data,
            } = report
            {
                rumbles.push(data);
            }
        }
        if last.is_some_and(|last| rumbles.last().is_some_and(|data| *data == last)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    rumbles
}
/// No rumble for 100 ms, a dozen feedback polls.
fn quiet(pads: &GamepadThread) -> bool {
    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline {
        if pads.reports().any(|report| {
            matches!(
                report,
                PadReport::Feedback {
                    kind: RUMBLE_DATA,
                    ..
                }
            )
        }) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

#[test]
fn steam_rumble_stops_when_its_controller_leaves() {
    let (pads, reports) = steam_fake();
    pads.send(state(0, 1, 0, 0));
    steam_tone(&reports);
    assert_eq!(rumbles_until(&pads, Some(ON)), [ON]);
    pads.send(state(0, 0, 0, 0));
    assert_eq!(rumbles_until(&pads, Some(OFF)), [OFF]);
    // Its held tone does not come back.
    assert!(quiet(&pads));
}

#[test]
fn steam_rumble_follows_the_clients_haptics_setting() {
    let (pads, reports) = steam_fake();
    let mut injector = crate::input::Injector::new(r"\\.\DISPLAY99", "vhf").unwrap();
    let pads = Arc::new(pads);
    injector.use_gamepads(pads.clone());
    pads.send(state(0, 1, 0, 0));
    steam_tone(&reports);
    assert_eq!(rumbles_until(&pads, Some(ON)), [ON]);
    injector.apply(&Event::Haptics(false)).unwrap();
    assert_eq!(rumbles_until(&pads, Some(OFF)), [OFF]);
    // Reports while haptics are off are dropped, not held for later.
    steam_tone(&reports);
    assert!(quiet(&pads));
    injector.apply(&Event::Haptics(true)).unwrap();
    assert!(quiet(&pads));
    steam_tone(&reports);
    assert_eq!(rumbles_until(&pads, Some(ON)), [ON]);
}

#[test]
fn steam_rumble_does_not_outlive_a_parked_session() {
    let (pads, reports) = steam_fake();
    pads.send(state(0, 1, 0, 0));
    steam_tone(&reports);
    assert_eq!(rumbles_until(&pads, Some(ON)), [ON]);
    // The session ends with the motors running. Its reconnect starts
    // from stopped motors, so the same tone reaches the new client.
    pads.park();
    // The thread takes the release before it polls again.
    Gate::default().wait_until(|| reports.released.load(Ordering::Acquire));
    pads.activate();
    pads.send(state(0, 1, 0, 0));
    steam_tone(&reports);
    let rumbles = rumbles_until(&pads, Some(ON));
    assert_eq!(rumbles.last(), Some(&ON.to_vec()), "{rumbles:?}");
}

struct DualSenseHarness {
    pads: Gamepads,
    playing: Arc<AtomicBool>,
    one_shot: Arc<AtomicBool>,
    phase: usize,
}
impl Pads<WaitSource> for DualSenseHarness {
    fn set_policy(&mut self, policy: Policy) -> Result<()> {
        Pads::set_policy(&mut self.pads, policy)
    }
    fn set_haptics(&mut self, enabled: bool) {
        Pads::set_haptics(&mut self.pads, enabled);
    }
    fn reset_feedback_state(&mut self) {
        Pads::reset_feedback_state(&mut self.pads);
    }
    fn apply(&mut self, event: &Event) -> Result<()> {
        Pads::apply(&mut self.pads, event)
    }
    fn refresh(&mut self) -> Result<()> {
        Pads::refresh(&mut self.pads)
    }
    fn feedback(&mut self) -> Vec<(u16, u16, Vec<u8>)> {
        if let Some(pad) = self.pads.dualsenses.get(&0) {
            if self.one_shot.swap(false, Ordering::AcqRel) {
                pad.actuator_hit();
            } else if self.playing.load(Ordering::Acquire) {
                for _ in 0..4 {
                    pad.actuator_wave(self.phase);
                    self.phase += 1;
                }
            }
        }
        Pads::feedback(&mut self.pads)
    }
    fn motion_supported(&self, id: u16) -> bool {
        Pads::motion_supported(&self.pads, id)
    }
    fn plugged(&self) -> bool {
        Pads::plugged(&self.pads)
    }
    fn release_all(&mut self) -> Result<()> {
        Pads::release_all(&mut self.pads)
    }
}

fn dualsense_fake() -> (GamepadThread, Arc<AtomicBool>, Arc<AtomicBool>) {
    let playing = Arc::new(AtomicBool::new(false));
    let one_shot = Arc::new(AtomicBool::new(false));
    let pads = GamepadThread::spawn_reported(
        {
            let playing = playing.clone();
            let one_shot = one_shot.clone();
            move || {
                let mut pads = super::super::tests::scripted_pads();
                let pad =
                    super::super::UsbDualSense::unlinked(super::super::Slot::reserve().unwrap());
                pads.dualsenses.insert(0, pad);
                Ok(DualSenseHarness {
                    pads,
                    playing: playing.clone(),
                    one_shot: one_shot.clone(),
                    phase: 0,
                })
            }
        },
        Default::default(),
    )
    .unwrap();
    (pads, playing, one_shot)
}

fn first_nonzero_rumble(pads: &GamepadThread) -> Option<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        for report in pads.reports() {
            if let PadReport::Feedback {
                id: 0,
                kind: RUMBLE_DATA,
                data,
            } = report
                && data != OFF
            {
                return Some(data);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    None
}

#[test]
fn converted_rumble_follows_the_clients_haptics_setting() {
    let (pads, playing, _) = dualsense_fake();
    let mut injector = crate::input::Injector::new(r"\\.\DISPLAY99", "vhf").unwrap();
    let pads = Arc::new(pads);
    injector.use_gamepads(pads.clone());
    playing.store(true, Ordering::Release);
    pads.send(state(0, 1, 0, 0));
    assert!(
        first_nonzero_rumble(&pads).is_some(),
        "converted rumble must start while actuator audio plays"
    );
    injector.apply(&Event::Haptics(false)).unwrap();
    assert_eq!(
        rumbles_until(&pads, Some(OFF)).last().map(Vec::as_slice),
        Some(OFF.as_slice()),
        "turning client haptics off must emit a stop message"
    );
    // Steady actuator audio continues while haptics are off, and stays silent.
    assert!(quiet(&pads));
    injector.apply(&Event::Haptics(true)).unwrap();
    assert!(
        first_nonzero_rumble(&pads).is_some(),
        "turning client haptics back on must resume converted rumble at once"
    );
    playing.store(false, Ordering::Release);
}

#[test]
fn converted_rumble_restarts_after_rapid_park_and_activate() {
    let (pads, _, one_shot) = dualsense_fake();
    pads.send(state(0, 1, 0, 0));
    one_shot.store(true, Ordering::Release);
    let first = first_nonzero_rumble(&pads).expect("initial converted rumble");
    // Rapid park + activate (< 8 ms, before any parked poll clears sent state).
    pads.park();
    pads.activate();
    // An immediately repeated hit at the exact same quantized level must reach the new client.
    one_shot.store(true, Ordering::Release);
    let resumed = first_nonzero_rumble(&pads)
        .expect("reconnected client must receive converted rumble again");
    assert_eq!(resumed, first);
}

/// A pad whose driver signals an event when its feedback request
/// completes, as ViGEmBus's notification does.
struct Signalled {
    event: Arc<Signal>,
    ready: Arc<AtomicBool>,
    plugged: bool,
}
impl Pads<WaitSource> for Signalled {
    fn apply(&mut self, _: &Event) -> Result<()> {
        self.plugged = true;
        Ok(())
    }
    idle!(refresh motion_supported release_all);
    fn feedback(&mut self) -> Vec<(u16, u16, Vec<u8>)> {
        // Taking the report re-arms the request.
        if self.ready.swap(false, Ordering::SeqCst) {
            vec![(0, 4, vec![0xff; 8])]
        } else {
            vec![]
        }
    }
    fn wait_handles(&self, handles: &mut Vec<WaitSource>) {
        handles.push(self.event.source());
    }
    fn feedback_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }
    fn plugged(&self) -> bool {
        self.plugged
    }
}

#[test]
fn a_drivers_feedback_event_is_forwarded_without_waiting_for_the_poll() {
    #[cfg(windows)]
    let event = Arc::new(Signal::manual().unwrap());
    #[cfg(target_os = "linux")]
    let event = Arc::new(Signal::new().unwrap());
    let ready = Arc::new(AtomicBool::new(false));
    // No poll comes within the test: only the event can bring the report.
    let pads = testing::spawn_polled::<Gamepads, _>(
        {
            let (event, ready) = (event.clone(), ready.clone());
            move || {
                Ok(Signalled {
                    event: event.clone(),
                    ready: ready.clone(),
                    plugged: false,
                })
            }
        },
        Default::default(),
        Polling {
            every: Duration::from_secs(3600),
            ..Polling::default()
        },
    )
    .unwrap();
    pads.send(testing::arrival(0, 1, 0));
    assert!(pads.wait_ready(1, Duration::from_secs(2)));
    std::thread::sleep(Duration::from_millis(20));
    for _ in 0..3 {
        ready.store(true, Ordering::SeqCst);
        event.set().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let report = loop {
            if let Some(report) = pads.reports().next() {
                break report;
            }
            assert!(Instant::now() < deadline, "feedback waited for the poll");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(
            report,
            PadReport::Feedback {
                id: 0,
                kind: 4,
                data: vec![0xff; 8]
            }
        );
        event.reset().unwrap();
    }
}

#[test]
fn keyboard_and_mouse_do_not_wait_for_a_stalled_driver() {
    static INJECTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let (pads, gate, _) = fake();
    let mut injector = crate::input::Injector::new(r"\\.\DISPLAY99", "vhf").unwrap();
    injector.use_gamepads(Arc::new(pads));
    injector.inject = |inputs| {
        INJECTED.fetch_add(inputs.len(), Ordering::Relaxed);
        inputs.len()
    };
    let controller = |buttons| Event::Controller {
        id: 0,
        active: 1,
        buttons,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    };
    injector.apply(&controller(0)).unwrap();
    gate.wait_entered(1);
    // Nothing reaches the desktop, but keyboard and mouse take the
    // production batching path while the driver call cannot return.
    for buttons in 1..20 {
        assert!(
            injector
                .apply_all(&[
                    controller(buttons),
                    Event::Keyboard {
                        key: 0x46,
                        down: true,
                        flags: 0,
                        modifiers: 0,
                    },
                    Event::Keyboard {
                        key: 0x46,
                        down: false,
                        flags: 0,
                        modifiers: 0,
                    },
                    Event::Relative { x: 0, y: 0 },
                ])
                .is_empty()
        );
    }
    let entered = gate.entered.load(Ordering::SeqCst);
    gate.open();
    assert_eq!(entered, 1);
    assert_eq!(INJECTED.load(Ordering::Relaxed), 19 * 3);
}

#[test]
fn disconnect_does_not_wait_for_the_gamepad_driver() {
    let (pads, gate, log) = fake();
    let mut injector = crate::input::Injector::new(r"\\.\DISPLAY99", "vhf").unwrap();
    injector.use_gamepads(Arc::new(pads));
    injector.apply(&state(0, 1, 1, 42)).unwrap();
    gate.wait_entered(1);
    injector.detach_gamepads();
    drop(injector);
    assert!(log.lock().unwrap().is_empty());
    gate.open();
    gate.wait_until(|| {
        log.lock()
            .unwrap()
            .last()
            .is_some_and(|entry| entry == "unplugged")
    });
}

#[cfg(windows)]
#[test]
fn the_refusal_warning_identifies_the_device_to_restart() {
    let notice = Gamepads::refusal("", "retry");
    assert!(notice.contains("Rubylight Virtual Gamepad"));
    assert!(notice.contains("Device Manager"));
}

#[test]
fn missing_driver_is_visible_without_blocking_other_input() {
    let warnings = Arc::new(butterpollo_session::session::Warnings::default());
    let pads = GamepadThread::spawn_reported::<Gamepads>(
        || anyhow::bail!("test driver missing"),
        warnings.clone(),
    )
    .unwrap();
    pads.send(state(0, 1, 0, 0));
    let deadline = Instant::now() + Duration::from_secs(2);
    while warnings.snapshot().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    let entries = warnings.snapshot();
    // Whether the driver itself needs a repair depends on the PC running the test.
    assert!(matches!(
        entries[0].code.as_str(),
        "input_gamepad" | "input_gamepad_repair"
    ));
    assert!(entries[0].message.contains("test driver missing"));
    assert!(
        entries[0]
            .message
            .contains("keyboard and mouse remain available")
    );
}
