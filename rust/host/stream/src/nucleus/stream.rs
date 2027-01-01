//! A co-op player's stream: its slot, its input and feedback, its game window
//! and audio, and the watch that ends it with its session.
use super::*;

/// A co-op launch's slot, shared by every copy of the launch
/// (`Launch::held`): the last copy dropped gives it back with
/// [`Registry::leave`]. That is an expired, replaced or failed launch at
/// once, a started one with its stream's session.
pub struct Held {
    host: Weak<Host>,
    seat: Seat,
    launch: String,
    quit: Option<Arc<std::sync::atomic::AtomicBool>>,
}
impl Held {
    pub(crate) fn new(
        host: &Shared,
        seat: Seat,
        launch: &str,
        opening: Option<&crate::quit::starts::Opening>,
    ) -> Self {
        Self {
            host: Arc::downgrade(host),
            seat,
            launch: launch.into(),
            quit: opening.map(|start| start.quit.clone()),
        }
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        if let Some(h) = self.host.upgrade() {
            // The helper may already have admitted us when Cancel signals
            // the start. Do not retain an orphaned seat or private game.
            if self
                .quit
                .as_ref()
                .is_some_and(|quit| quit.load(std::sync::atomic::Ordering::Acquire))
                && let Some(player) = h
                    .nucleus
                    .player_launches()
                    .into_iter()
                    .find(|p| p.session == self.seat.session && p.id == self.launch)
            {
                if player.background {
                    h.nucleus.end(player.session);
                } else {
                    h.nucleus.release_coop(&player);
                }
            }
            h.nucleus.leave(self.seat, &self.launch);
        }
    }
}

/// End the streams of co-op session `session`, only `device`'s when given:
/// pending launches are removed, running streams stop. The removed launches
/// are dropped after the sessions lock, so their slots are given back
/// outside it.
pub fn end_streams(h: &Host, session: u32, device: Option<&str>) {
    let canceled: Vec<_> = {
        let mut sessions = h.sessions.lock().unwrap();
        let matches = |launch: &Launch| {
            launch.nucleus.is_some_and(|seat| seat.session == session)
                && device.is_none_or(|device| launch.client.uuid == device)
        };
        let ids: Vec<String> = sessions
            .pending
            .values()
            .filter(|launch| matches(launch))
            .chain(
                sessions
                    .active
                    .values()
                    .map(|s| &s.launch)
                    .filter(|launch| matches(launch)),
            )
            .map(|launch| launch.id.clone())
            .collect();
        ids.iter()
            .flat_map(|id| sessions.request_stop(Some(id)))
            .collect()
    };
    if !canceled.is_empty() {
        tracing::info!(
            session,
            launches = canceled.len(),
            "Co-op helper: pending launches canceled"
        );
    }
    drop(canceled);
}

/// What a player's stream says when its session ended.
fn ended_text(session: &coop::Session, end: &End) -> String {
    let (title, what) = (
        &session.title,
        match session.kind {
            Kind::Coop => "co-op session",
            Kind::Background => "background stream",
        },
    );
    match end {
        End::Ended => format!("The {title} {what} was ended on the PC"),
        end => format!("The {title} {what} ended: {end}"),
    }
}

/// A co-op player's input and feedback. Its first controller drives its
/// slot's pad and nothing else: no event reaches the PC's desktop or a pad
/// of its own.
pub struct Player {
    pub instance: Arc<dyn Instance>,
    pub seat: Seat,
    pub device: String,
    /// The rumble setting of the player's stream.
    pub rumble: bool,
    /// The kinds of dropped input the player was told about.
    pub told: Vec<Dropped>,
}
impl Player {
    /// The player `launch` streams; None for any other launch, or once its
    /// session is gone.
    pub fn of(h: &Host, launch: &Launch, config: &Config) -> Option<Self> {
        let seat = launch.nucleus?;
        Some(Self {
            instance: h.nucleus.instance(seat.session)?,
            seat,
            device: launch.client.uuid.clone(),
            rumble: Policy::resolve(config).is_ok_and(|policy| policy.forward_rumble),
            told: Vec::new(),
        })
    }
    /// Drive the slot's pad with `event`. What the pad cannot take is
    /// dropped, and the stream says so once per kind.
    pub fn input(&mut self, event: Input, warnings: &Warnings) {
        let Err(dropped) = self.instance.input(&self.device, event) else {
            return;
        };
        let Some(limit) = dropped.limit() else {
            return;
        };
        if !self.told.contains(&dropped) {
            self.told.push(dropped);
            tracing::info!(
                session = self.seat.session,
                slot = self.seat.slot,
                "Co-op helper: {limit}"
            );
            warnings.set(dropped_code(dropped), limit);
        }
    }
    /// Release any held controller inputs on the player's pad slot.
    pub fn release_all(&self) {
        let _ = self.instance.input(&self.device, neutral_controller());
    }
    /// The slot's rumble and other feedback, for the player's controller 0.
    pub fn feedback(&self, h: &Host) -> Vec<PadReport> {
        h.nucleus.feedback(self.seat)
    }
    /// Whether feedback of `kind` goes to the device: rumble only where
    /// the stream's settings forward it.
    pub fn feedback_allowed(&self, kind: u16) -> bool {
        !matches!(kind, 0x010b | 0x5500 | 0x5503 | 0x5601) || self.rumble
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.release_all();
    }
}
pub(super) fn neutral_controller() -> Input {
    Input::Controller {
        id: 0,
        active: 0,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [0; 4],
    }
}
fn dropped_code(dropped: Dropped) -> &'static str {
    match dropped {
        Dropped::KeyboardMouse => "coop_keyboard_mouse",
        _ => "coop_second_controller",
    }
}

/// Ends a co-op player's stream once its session ends: a crash, a failed
/// start, the console's End or every player gone. It runs beside the
/// stream, never on it, and only for co-op launches.
pub struct Watch {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Watch {
    /// None for a launch that is not a co-op player's.
    pub fn start(h: &Shared, s: &Arc<crate::state::Session>) -> Result<Option<Self>> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let Some(seat) = s.launch.nucleus else {
            return Ok(None);
        };
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new().name("nucleus stream".into()).spawn({
            let (h, s, stop) = (h.clone(), s.clone(), stop.clone());
            move || {
                while !stop.load(Ordering::Acquire) && !s.stopping() {
                    let end = match h.nucleus.instance(seat.session) {
                        Some(instance) => instance
                            .end()
                            .map(|end| (instance.session(|s| ended_text(s, &end)), end)),
                        None => Some(("The co-op session is gone".into(), End::Ended)),
                    };
                    if let Some((text, end)) = end {
                        tracing::warn!(session = seat.session, slot = seat.slot, client = %s.launch.client.name, "Co-op helper: {text}");
                        s.launch.warnings.set("coop_ended", &text);
                        match end {
                            End::Crashed(_) | End::Failed(_) => s.fail(text),
                            End::Ended | End::Empty => s.stop(),
                        }
                        return;
                    }
                    std::thread::park_timeout(WATCH);
                }
            }
        })?;
        Ok(Some(Self {
            stop,
            thread: Some(thread),
        }))
    }
}
/// How long a dropped watch waits for its thread before abandoning it.
const WATCH_JOIN_BUDGET: Duration = Duration::from_secs(2);

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            // Bounded join, as the supervisor's workers: a watch stuck past the
            // budget is abandoned (and detached) rather than hanging its dropper.
            let started = Instant::now();
            while !thread.is_finished() && started.elapsed() < WATCH_JOIN_BUDGET {
                std::thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                if thread.join().is_err() {
                    tracing::error!("the co-op stream watch panicked");
                }
            } else {
                tracing::warn!(
                    "the co-op stream watch did not end within {:?}; it is left running",
                    WATCH_JOIN_BUDGET
                );
            }
        }
    }
}

/// Wakes the PC's screens while they are off and the stream needs them ([`DarkScreens`]), and has
/// Windows go on with the picture of slot `slot`'s window then. If they don't come on, the stream
/// says so. `pictures` is how many it got so far.
fn keep_screens_on(
    instance: &dyn Instance,
    slot: usize,
    screens: &mut DarkScreens,
    pictures: u64,
    warnings: &Warnings,
    now: Instant,
) {
    match screens.look(instance.screens(), pictures, now) {
        Some(Screens::Wake) => instance.wake_screens(),
        Some(Screens::CameOn) => instance.still(slot),
        None => {}
    }
    if screens.stay_off(now) {
        warnings.set("coop_screens_off", SCREENS_OFF);
    } else {
        warnings.clear("coop_screens_off");
    }
}
const SCREENS_OFF: &str = "The PC's screens are off and didn't turn on, so Windows draws no new picture of the game; turn a screen on at the PC";

/// The stream of a co-op launch: its player's game window at the stream's
/// size, once Nucleus Co-op shows it: within `start_wait` while it starts the
/// games, within [`WINDOW_WAIT`] once the session runs, but never longer than
/// `start_wait`: the client gives up then. `stopped` says that the launch was
/// told to stop. `waiting` is called once the window is sized and the display
/// looked up: from there on the launch only waits, and holds up nobody. No
/// display is prepared, changed or kept. The capture follows a window Nucleus
/// replaces; a window that is gone is said loudly and never shown as another
/// window or a display.
pub fn prepare(
    h: &Shared,
    launch: &Launch,
    stream: &butterpollo_media_policy::rtsp::Negotiated,
    config: &Config,
    start_wait: Duration,
    stopped: &crate::display_session::Stop,
    waiting: &mut dyn FnMut(),
) -> Result<crate::display_session::StreamPreparation> {
    let seat = launch.nucleus.context("the launch has no co-op slot")?;
    let instance = h
        .nucleus
        .instance(seat.session)
        .ok_or_else(|| Refusal::unavailable("The co-op session ended: launch it again"))?;
    let canceled = || {
        if h.stop.load(std::sync::atomic::Ordering::Acquire) {
            return Some("The host is stopping".to_owned());
        }
        if stopped() {
            return Some(crate::process::LAUNCH_STOPPED.to_owned());
        }
        let live = {
            let sessions = h.sessions.lock().unwrap();
            sessions.pending.contains_key(&launch.id)
                || sessions
                    .active
                    .get(&launch.id)
                    .is_some_and(|s| !s.stopping())
        };
        if !live {
            return Some("The launch was canceled".to_owned());
        }
        let seated = instance.session(|s| {
            s.slots
                .get(seat.slot)
                .and_then(|slot| slot.seat.as_ref())
                .is_some_and(|seated| seated.device == launch.client.uuid)
        });
        if !seated {
            return Some("This device no longer holds its co-op slot".to_owned());
        }
        None
    };
    // Before the window is sized: the device's next launch may ask for another size.
    if let Some(reason) = canceled() {
        return Err(Refusal::unavailable(reason).into());
    }
    instance.resize(seat.slot, stream.display_size())?;
    // The display only picks the GPU the window is captured on.
    let display = butterpollo_win_graphics::capture::primary_display();
    #[cfg(any(test, feature = "test-support"))]
    let display = display.or_else(|| h.reconnect_fixture().map(|_| "DISPLAY1".to_owned()));
    let display = display.context("no display is on the desktop to capture the game window on")?;
    waiting();
    let waits = Waits {
        start: start_wait,
        running: WINDOW_WAIT.min(start_wait),
        before: START_WAIT.saturating_sub(start_wait),
    };
    let began = Instant::now();
    let first = match first_window_while(instance.as_ref(), seat.slot, &display, waits, canceled) {
        Ok(first) => first,
        Err(WindowWaitError::Canceled(reason)) => {
            return Err(Refusal::unavailable(reason).into());
        }
        // Its request had waited too long already: the game gets its time with the next launch.
        Err(WindowWaitError::Failed(error)) if began.elapsed() < WINDOW_WAIT => return Err(error),
        Err(WindowWaitError::Failed(error)) => {
            return Err(
                match end_without_window(&h.nucleus, seat, instance.as_ref(), WINDOW_WAIT) {
                    Some(ended) => Refusal::unavailable(format!("{error:#}. {ended}")).into(),
                    None => error,
                },
            );
        }
    };
    tracing::info!(session = seat.session, slot = seat.slot, target = %first, "Co-op helper: streaming the player's game window");
    warn_audio(
        butterpollo_win_display::display::windows_build(),
        &launch.warnings,
    );
    let (warnings, mut screens) = (launch.warnings.clone(), DarkScreens::default());
    let mut window = first.clone();
    crate::display_session::Ready::window(
        h,
        stream,
        config,
        first,
        Box::new(move |still, pictures| {
            if still {
                instance.still(seat.slot);
            }
            keep_screens_on(
                instance.as_ref(),
                seat.slot,
                &mut screens,
                pictures,
                &warnings,
                Instant::now(),
            );
            let target = instance.capture_target(seat.slot, &display)?;
            if target != window {
                // What the one before gave says nothing about this one.
                window.clone_from(&target);
                screens = DarkScreens::default();
            }
            Ok(target)
        }),
        launch.warnings.clone(),
    )
}

/// The game audio a co-op player hears: its own slot's instance.
pub fn audio(h: &Host, seat: Seat) -> Result<AudioProcess> {
    h.nucleus
        .instance(seat.session)
        .context("the co-op session ended")?
        .audio(seat.slot)
}

/// The player's window follows the stream's new size.
pub fn resize(h: &Host, seat: Seat, size: (u32, u32)) -> Result<()> {
    h.nucleus
        .instance(seat.session)
        .context("the co-op session ended")?
        .resize(seat.slot, size)
}

/// Below the build with process loopback capture, the stream says it has
/// no audio of the player's own game.
pub fn warn_audio(build: Option<u32>, warnings: &Warnings) {
    if let Some(limit) = butterpollo_win_io::nucleus::session::audio_limit(build) {
        warnings.set("coop_audio", limit);
    }
}

/// A co-op player shares the PC with its user: the stream drives no
/// keyboard or mouse of the desktop, captures only its game's audio, moves
/// no window into focus and leaves the clipboard alone (`crate::pc_access`).
pub fn isolate(config: &mut Config) {
    for (key, value) in butterpollo_session::background::FORCED {
        config.values.insert(key.into(), value.into());
    }
}

/// A running background stream whose game window did not come back within
/// `wait` ends: its game still runs without a window to stream (minimised,
/// or lost by the game), and the session would refuse every other
/// background launch until the game exits by itself (#56). Its device then
/// starts it again. One still starting goes on, and Nucleus Co-op's own
/// start timeout says why it fails. A co-op session goes on for the other
/// players. Returns what the launch answers then.
pub fn end_without_window(
    registry: &Registry,
    seat: Seat,
    instance: &dyn Instance,
    wait: Duration,
) -> Option<String> {
    let running = instance.session(|s| s.phase == Phase::Running && s.kind == Kind::Background);
    if !running {
        return None;
    }
    let end = End::Crashed(format!(
        "Player {}'s game window did not come back within {} s, so Rubylight closed the game; start the stream again",
        seat.slot + 1,
        wait.as_secs()
    ));
    let text = instance.session(|s| ended_text(s, &end));
    registry.end_with(seat.session, end);
    Some(text)
}

enum WindowWaitError {
    Canceled(String),
    Failed(anyhow::Error),
}

/// How long a launch waits for its window: while Nucleus Co-op still starts
/// the games, and once the session runs. `before` had passed since its request.
#[derive(Clone, Copy)]
struct Waits {
    start: Duration,
    running: Duration,
    before: Duration,
}

/// Slot `slot`'s first capture target, waiting up to `wait` for its window.
#[cfg(any(test, feature = "test-support"))]
pub fn first_window(
    instance: &dyn Instance,
    slot: usize,
    display: &str,
    wait: Duration,
) -> Result<String> {
    let waits = Waits {
        start: wait,
        running: wait,
        before: Duration::ZERO,
    };
    match first_window_while(instance, slot, display, waits, || None) {
        Ok(target) => Ok(target),
        Err(WindowWaitError::Canceled(reason)) => Err(Refusal::unavailable(reason).into()),
        Err(WindowWaitError::Failed(error)) => Err(error),
    }
}

fn first_window_while(
    instance: &dyn Instance,
    slot: usize,
    display: &str,
    waits: Waits,
    mut cancel_reason: impl FnMut() -> Option<String>,
) -> std::result::Result<String, WindowWaitError> {
    let began = Instant::now();
    loop {
        if let Some(end) = instance.end() {
            let text = instance.session(|s| ended_text(s, &end));
            return Err(WindowWaitError::Failed(Refusal::unavailable(text).into()));
        }
        if let Some(reason) = cancel_reason() {
            return Err(WindowWaitError::Canceled(reason));
        }
        match instance.capture_target(slot, display) {
            Ok(target) => return Ok(target),
            Err(error) => {
                let starting = instance.session(|s| {
                    let open = s.slots.iter().filter(|slot| slot.window.is_some()).count();
                    (s.phase == Phase::Starting).then(|| (s.title.clone(), open, s.slots.len()))
                });
                let player = slot + 1;
                let why = match starting {
                    Some(_) if began.elapsed() < waits.start => None,
                    // The slot stays the device's for `coop::GRACE`.
                    Some((title, open, all)) => Some(format!(
                        "{title} is still starting on the PC: {open} of {all} games are open, Player {player}'s is not yet. Start it again in a moment, this device keeps its place"
                    )),
                    None if began.elapsed() < waits.running => None,
                    None => Some(format!(
                        "{error:#}: the co-op helper showed no window for Player {} within {} s",
                        slot + 1,
                        (waits.before + began.elapsed()).as_secs()
                    )),
                };
                if let Some(why) = why {
                    return Err(WindowWaitError::Failed(Refusal::unavailable(why).into()));
                }
                std::thread::sleep(WATCH);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_release_all_and_drop_send_neutral_controller_state() {
        let pc = Arc::new(fake::Pc::installed());
        let registry = Registry::new(pc.clone());
        let apps = vec![App {
            name: "Portal 2".into(),
            cmd: format!("\"{}\" -novid", fake::EXE),
            working_dir: String::new(),
            prep: Vec::new(),
            computed_id: None,
            aliases: Vec::new(),
            extra: BTreeMap::new(),
        }];
        let coop = registry.entries(&apps, "").remove(0);
        let client: Client = serde_json::from_value(serde_json::json!({
            "name": "Device A",
            "cert": "",
            "uuid": "A",
            "perm": butterpollo_session::state::PLAY_DEVICE_PERMISSION,
        }))
        .unwrap();
        let seat = registry
            .admit(Admission {
                launch: "a",
                client: &client,
                game: Game::Coop(&coop),
                size: (1920, 1080),
                config: &Config::default(),
                warnings: Default::default(),
                release_parked: &|| Ok(()),
                instances: None,
            })
            .unwrap();
        let mut player = Player {
            instance: registry.instance(seat.session).unwrap(),
            seat,
            device: "A".into(),
            rumble: true,
            told: Vec::new(),
        };
        let warnings = Warnings::default();
        player.input(
            Input::Controller {
                id: 0,
                active: 1,
                buttons: 0x1000,
                left_trigger: 200,
                right_trigger: 255,
                sticks: [10000, -10000, 5000, -5000],
            },
            &warnings,
        );
        player.release_all();
        drop(player);

        let inputs = pc.last().inputs.lock().unwrap().clone();
        assert_eq!(inputs.len(), 3);
        for &idx in &[1usize, 2usize] {
            assert_eq!(inputs[idx].0, seat.slot);
            assert!(matches!(
                inputs[idx].1,
                Input::Controller {
                    buttons: 0,
                    left_trigger: 0,
                    right_trigger: 0,
                    sticks: [0, 0, 0, 0],
                    ..
                }
            ));
        }
    }

    #[test]
    fn first_window_while_aborts_promptly_when_canceled_without_waiting_full_timeout() {
        let pc = Arc::new(fake::Pc::installed());
        let registry = Registry::new(pc.clone());
        let apps = vec![App {
            name: "Portal 2".into(),
            cmd: format!("\"{}\" -novid", fake::EXE),
            working_dir: String::new(),
            prep: Vec::new(),
            computed_id: None,
            aliases: Vec::new(),
            extra: BTreeMap::new(),
        }];
        let coop = registry.entries(&apps, "").remove(0);
        let client: Client = serde_json::from_value(serde_json::json!({
            "name": "Device A",
            "cert": "",
            "uuid": "A",
            "perm": butterpollo_session::state::PLAY_DEVICE_PERMISSION,
        }))
        .unwrap();
        let seat = registry
            .admit(Admission {
                launch: "a",
                client: &client,
                game: Game::Coop(&coop),
                size: (1920, 1080),
                config: &Config::default(),
                warnings: Default::default(),
                release_parked: &|| Ok(()),
                instances: None,
            })
            .unwrap();
        let instance = registry.instance(seat.session).unwrap();
        let started = Instant::now();
        let mut ticks = 0u32;
        let result = first_window_while(
            instance.as_ref(),
            seat.slot,
            "DISPLAY1",
            Waits {
                start: Duration::from_secs(30),
                running: Duration::from_secs(30),
                before: Duration::ZERO,
            },
            || {
                ticks += 1;
                (ticks >= 2).then(|| "The launch was canceled".to_owned())
            },
        );
        assert!(matches!(
            result,
            Err(WindowWaitError::Canceled(ref reason)) if reason == "The launch was canceled"
        ));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "must exit promptly on cancellation instead of waiting full timeout"
        );
    }

    #[test]
    fn screens_that_are_off_are_woken_and_the_stream_says_when_they_stay_off() {
        use std::sync::atomic::Ordering::SeqCst;
        let session = coop::Session::new(
            1,
            Kind::Background,
            fake::GUID,
            "Portal 2",
            &[0],
            ("A", "A"),
        );
        let pc = Arc::new(fake::Instance {
            session: Mutex::new(session.unwrap()),
            stopped: Default::default(),
            sizes: Default::default(),
            still: Default::default(),
            screens: Default::default(),
            woken: Default::default(),
            inputs: Default::default(),
            reports: Default::default(),
        });
        let (mut screens, warnings) = (DarkScreens::default(), Warnings::default());
        let start = Instant::now();
        let mut look = |ms, pictures| {
            let now = start + Duration::from_millis(ms);
            keep_screens_on(&pc, 0, &mut screens, pictures, &warnings, now);
            (pc.woken.load(SeqCst), !warnings.snapshot().is_empty())
        };
        assert_eq!(look(0, 0), (0, false));
        assert_eq!(look(900, 60), (0, false));
        *pc.screens.lock().unwrap() = ScreensNow {
            off: true,
            went_off: 1,
            locked: false,
        };
        assert_eq!(look(1000, 60), (0, false));
        // Half a second from there, not from the last picture.
        assert_eq!(look(1400, 60), (0, false));
        assert_eq!(look(1500, 60), (1, false));
        assert_eq!(look(1600, 60), (1, false));
        assert_eq!(look(2500, 60), (2, false));
        assert_eq!(look(9500, 60), (3, true));
        assert!(pc.still.lock().unwrap().is_empty());
        pc.screens.lock().unwrap().off = false;
        assert_eq!(look(9600, 60), (3, false));
        assert_eq!(look(9700, 60), (3, false));
        assert_eq!(*pc.still.lock().unwrap(), [0], "drawn again, once");
    }

    /// #516: the games start one after another. The first player's stream
    /// needs only their own window; the next one waits past the limit of a
    /// running session, then hears what is going on.
    #[test]
    fn a_launch_waits_for_its_own_window_while_the_games_still_start() {
        let mut session = coop::Session::new(
            1,
            Kind::Coop,
            fake::GUID,
            "Portal 2",
            &[0, 1, 2, 3],
            ("A", "Device A"),
        )
        .unwrap();
        session.show(&[Some(100), None, None, None]);
        assert_eq!(session.phase, Phase::Starting);
        let instance = Arc::new(fake::Instance {
            session: Mutex::new(session),
            stopped: Default::default(),
            sizes: Default::default(),
            still: Default::default(),
            screens: Default::default(),
            woken: Default::default(),
            inputs: Default::default(),
            reports: Default::default(),
        });
        let waits = |start| Waits {
            start: Duration::from_millis(start),
            running: Duration::ZERO,
            before: Duration::from_secs(80),
        };
        let wait = |slot, waits, cancel: &mut dyn FnMut() -> Option<String>| {
            first_window_while(&instance, slot, "D", waits, cancel)
        };
        assert!(matches!(wait(0, waits(0), &mut || None), Ok(target) if target == "window:100@D"));
        let Err(WindowWaitError::Failed(error)) = wait(1, waits(0), &mut || None) else {
            panic!("player 2 has no window")
        };
        assert_eq!(
            error.to_string(),
            "Portal 2 is still starting on the PC: 1 of 4 games are open, Player 2's is not yet. Start it again in a moment, this device keeps its place"
        );
        assert!(error.is::<Refusal>());
        // Its window comes with the third look.
        let mut looks = 0;
        let target = wait(1, waits(30_000), &mut || {
            looks += 1;
            if looks == 3 {
                let windows = [Some(100), Some(101), None, None];
                instance.session.lock().unwrap().show(&windows);
            }
            None
        });
        assert!(matches!(target, Ok(target) if target == "window:101@D"));
        // The session runs without Player 3's game: the wait of a running one counts.
        instance
            .session
            .lock()
            .unwrap()
            .running(&[Some(100), Some(101), None, None]);
        let Err(WindowWaitError::Failed(error)) = wait(2, waits(30_000), &mut || None) else {
            panic!("player 3 has no window")
        };
        assert_eq!(
            error.to_string(),
            "Player 3's game window is not open: the co-op helper showed no window for Player 3 within 80 s"
        );
    }

    /// #516: a launch that already waited for the start, or for its turn, hears why its window is
    /// missing before its client gives up, also once the session runs. That short wait says nothing
    /// about the game, which stays open for the next launch.
    #[test]
    fn a_running_session_gives_a_launch_only_the_time_its_client_has_left() {
        use butterpollo_session::session::Role;
        let f = crate::state::test_support::Fixture::new();
        let h = &f.host;
        h.set_reconnect_fixture(Default::default());
        let pc = Arc::new(fake::Pc::installed());
        h.nucleus.use_pc(pc.clone());
        let mut app = h.apps.read().unwrap()[0].clone();
        app.name = "Portal 2".into();
        app.cmd = format!("\"{}\"", fake::EXE);
        let mut config = h.config.read().unwrap().clone();
        let mode = ("background_mode".to_owned(), "coop_helper".to_owned());
        config.values.extend([mode]);
        let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
        let seat = h
            .nucleus
            .admit(Admission {
                launch: &launch.id,
                client: &launch.client,
                game: Game::Background(&app),
                size: (1920, 1080),
                config: &config,
                warnings: Default::default(),
                release_parked: &|| Ok(()),
                instances: None,
            })
            .unwrap();
        launch.nucleus = Some(seat);
        let queued = h.sessions.lock().unwrap().queue(launch.clone());
        assert!(queued.unwrap().is_empty());
        pc.last().session.lock().unwrap().running(&[None]);
        let stream = butterpollo_media_policy::rtsp::Negotiated::default();
        let began = Instant::now();
        let left = Duration::from_millis(200);
        let error = prepare(h, &launch, &stream, &config, left, &|| false, &mut || {})
            .err()
            .expect("there is no window");
        assert!(began.elapsed() < Duration::from_secs(20));
        assert!(
            error.to_string().ends_with("for Player 1 within 110 s"),
            "{error}"
        );
        assert!(h.nucleus.instance(seat.session).unwrap().end().is_none());
    }
}
