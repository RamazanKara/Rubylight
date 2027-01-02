//! Operations that need the owning capture thread, window registry and
//! encoder. Only the authenticated child service loop can invoke them.
use super::super::{CapturePin, LocalApp, Reservation, WindowOffers, completion};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{rtsp::Negotiated, workstation::StreamMode};
use butterpollo_session::workstation::{
    presentation::feed::{Output, input::Event},
    supervisor::{Application, LaunchBackend},
};
use butterpollo_win_graphics::{capture::ExactWindow, encoder::Encoder};
#[cfg(windows)]
use butterpollo_win_io::workstation::{identity::PreparedApplication, refusal};
use butterpollo_win_io::workstation::{
    identity::{BoundProcess, BoundWindow, WindowInput, WorkerIdentity},
    supervisor::service::{self, Answer, HelperStep, Operation, Process, during},
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(in crate::workstation) struct Local {
    pub first: Option<u64>,
    pub main: std::collections::BTreeMap<u64, usize>,
    pub pictures: Rc<RefCell<Pictures>>,
    pub video: Option<(Negotiated, Config)>,
    #[cfg(target_os = "linux")]
    pub tell: Option<super::card::Tell>,
    /// Every picture is sent in its own size (`AppVideo::own_size`).
    pub own_size: bool,
    pub terminal: Option<u64>,
    pub shell: Option<BoundProcess>,
    input: Option<(u64, Weak<CapturePin>, WindowInput)>,
    /// A copy that never runs, for the host's own check. It ends with this.
    #[cfg(windows)]
    rehearsed: Option<PreparedApplication>,
    started: bool,
    checked: Option<Instant>,
}

mod pictures;
mod playback;
pub(in crate::workstation) use pictures::Pictures;

impl Local {
    /// The stream of a window or desktop of `size`.
    pub fn sized(&self, stream: &Negotiated, size: (u32, u32)) -> Negotiated {
        let mut stream = stream.clone();
        if self.own_size {
            let mode = StreamMode::own_size(size, stream.fps);
            (stream.width, stream.height) = (mode.width, mode.height);
            stream.bitrate_kbps = mode.bitrate_kbps;
        }
        stream
    }
}
fn picture(mut capture: ExactWindow<'_>, n: &Negotiated, config: &Config) -> Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(trouble) = capture.off_card() {
        return during(HelperStep::FirstEncoder, Err(trouble));
    }
    let until = Instant::now() + Duration::from_secs(4);
    let frame = loop {
        capture.recheck()?;
        ensure!(Instant::now() < until, "missing Work frame");
        if let Some(frame) = capture.next_gpu(0)? {
            break frame;
        }
        butterpollo_win_graphics::timing::wait(Duration::from_millis(1));
    };
    ensure!(frame.wgc_stamp.is_some());
    #[cfg(target_os = "linux")]
    if let Some(trouble) = capture.off_card() {
        return during(HelperStep::FirstEncoder, Err(trouble));
    }
    #[cfg(target_os = "linux")]
    let left = until.saturating_duration_since(Instant::now());
    #[cfg(target_os = "linux")]
    let encoder = Encoder::new_in_time(n, &frame, config, left);
    #[cfg(any(windows, target_os = "macos"))]
    let encoder = Encoder::new_gpu_options(n, &frame, config);
    let mut encoder = during(HelperStep::FirstEncoder, encoder)?;
    let units = encoder.encode_gpu(&frame, true, n.bitrate_kbps);
    let mut units = during(HelperStep::FirstEncoder, units)?;
    loop {
        capture.recheck()?;
        let done = completion(&mut encoder, units);
        let done = done.map_err(|_| anyhow::anyhow!("Second desktop encode refused"));
        match during(HelperStep::FirstEncoder, done)? {
            Output::Whole { independent, data } => {
                let whole = independent && !data.is_empty();
                let whole = whole.then_some(()).context("unusable Work picture");
                during(HelperStep::FirstEncoder, whole)?;
                return capture.recheck();
            }
            Output::Pending => {
                let late = || anyhow::anyhow!("the encoder doesn't answer");
                let in_time = (Instant::now() < until).then_some(()).ok_or_else(late);
                // Another look won't help on Linux, but the processor will.
                if cfg!(target_os = "linux") {
                    during(HelperStep::FirstEncoder, in_time)?;
                } else {
                    in_time?;
                }
                butterpollo_win_graphics::timing::wait(Duration::from_millis(1));
                units = during(HelperStep::FirstEncoder, encoder.poll())?;
            }
        }
    }
}

/// How long a program that has just started may take to show its first window.
const FIRST_WINDOW: Duration = Duration::from_secs(5);

/// Look at the first window until it could be shown.
///
/// A new program's window moves, grows or gives way to the next one, and in a new session the
/// taskbar still settles. Whatever changes during a look fails it and nothing else, so the next
/// look starts with the window as it is then. `alive` ends that when the worker is no longer what
/// it was, and an encoder that refuses a picture won't take the next one either.
fn until_shown(
    until: Instant,
    mut look: impl FnMut() -> Result<()>,
    mut alive: impl FnMut() -> Result<()>,
    mut wait: impl FnMut(Duration),
) -> Result<()> {
    let mut pause = Duration::from_millis(10);
    loop {
        let Err(error) = look() else {
            return Ok(());
        };
        during(HelperStep::Worker, alive())?;
        let step = error.downcast_ref::<HelperStep>().copied();
        if step == Some(HelperStep::FirstEncoder) || service::fenced() || Instant::now() >= until {
            return Err(error);
        }
        wait(pause);
        if step != Some(HelperStep::FirstWindow) {
            // Each of these looks opened a capture.
            pause = (pause * 2).min(Duration::from_millis(320));
        }
    }
}

impl WindowOffers {
    pub(super) fn initial_target(&self, w: &WorkerIdentity, id: u64) -> Result<BoundWindow> {
        let app = self
            .approved
            .get(&id)
            .filter(|a| !a.withdrawn.get())
            .context("approval missing")?;
        let running = self.running.target(id).context("application missing")?;
        w.recheck_process(&running.process)?;
        app.executable.verify_instance(&running.process)?;
        if self.local.terminal == Some(id) {
            w.terminal_window(
                &running.process,
                self.local.shell.as_ref().context("missing shell")?,
            )
        } else {
            let mut windows = w.application_windows(&running.process)?.main;
            let index = windows
                .iter()
                .position(|p| self.local.main.get(&id) == Some(&p.handle()))
                .unwrap_or(0);
            ensure!(!windows.is_empty());
            Ok(windows.swap_remove(index))
        }
    }
    pub(in crate::workstation) fn prove(
        &self,
        w: &WorkerIdentity,
        hwnd: usize,
        size: (u32, u32),
    ) -> Result<()> {
        let (n, c) = self
            .local
            .video
            .as_ref()
            .context("missing Work video configuration")?;
        let n = self.local.sized(n, size);
        self.encoded(c, |c| {
            let open = ExactWindow::open(hwnd, std::process::id(), size, false, c, || w.recheck());
            picture(open?, &n, c)
        })
    }
    /// One look with the settings `config`. Where the graphics card can't encode what it sees, the
    /// processor does.
    fn encoded(&self, config: &Config, look: impl Fn(&Config) -> Result<()>) -> Result<()> {
        let seen = look(config);
        #[cfg(target_os = "linux")]
        if let Err(error) = &seen
            && error.downcast_ref::<HelperStep>() == Some(&HelperStep::FirstEncoder)
            && let Some(config) = super::card::instead(config, error, self.local.tell.as_ref())
        {
            return look(&config);
        }
        seen
    }
    pub(in crate::workstation) fn first_picture(
        &mut self,
        #[cfg(windows)] store: Option<u64>,
        w: &WorkerIdentity,
        generation: u64,
        allowed: &dyn Fn() -> bool,
    ) -> Result<()> {
        self.prune_exited();
        let id = self.local.first.context("missing initial app")?;
        let id = if self.local.started {
            let alternate = self.approved.keys().copied().find(|app| {
                self.local.terminal != Some(*app) && self.initial_target(w, *app).is_ok()
            });
            if alternate.is_none() && self.running.target(id).is_none() {
                self.local.started = false;
            }
            alternate.unwrap_or(id)
        } else {
            id
        };
        if !self.local.started {
            #[cfg(windows)]
            {
                let app = self.approved.get(&id).context("withdrawn")?;
                ensure!(
                    may_open_first(id, app.executable.is_store_app(), store),
                    "unconfirmed first application"
                );
            }
            let started = self.start_first(w, generation, id, allowed);
            during(HelperStep::FirstProgram, started)?;
            self.local.started = true;
        }
        until_shown(
            Instant::now() + FIRST_WINDOW,
            || self.look_at(w, id),
            || w.recheck(),
            butterpollo_win_graphics::timing::wait,
        )
    }
    fn start_first(
        &mut self,
        w: &WorkerIdentity,
        generation: u64,
        id: u64,
        allowed: &dyn Fn() -> bool,
    ) -> Result<()> {
        let pending = self
            .prepare(w, generation, Application { id, reopen: None })
            .map_err(|_| anyhow::anyhow!("cannot prepare initial application"))?;
        ensure!(allowed());
        self.start(w, pending, Instant::now() + Duration::from_secs(3))
            .map_err(|_| anyhow::anyhow!("cannot start initial application"))
    }
    /// One capture and one encoded picture of the program's window.
    fn look_at(&self, w: &WorkerIdentity, id: u64) -> Result<()> {
        let pin = during(HelperStep::FirstWindow, self.initial_target(w, id))?;
        let app = self.approved.get(&id).context("withdrawn")?;
        let stream = self.local.sized(&app.negotiated, pin.size());
        self.encoded(&app.config, |config| {
            let capture =
                ExactWindow::open(pin.handle(), pin.pid(), pin.size(), false, config, || {
                    pin.recheck()
                });
            let capture = during(HelperStep::FirstCapture, capture)?;
            during(HelperStep::FirstPicture, picture(capture, &stream, config))
        })?;
        during(HelperStep::FirstPicture, pin.recheck_worker(w))
    }
    pub(in crate::workstation) fn processes(&mut self, w: &WorkerIdentity) -> Result<Vec<Process>> {
        self.prune_exited();
        let mut prior = std::mem::take(&mut self.extra);
        let result = self.list_processes(w, &mut prior);
        if result.is_err() {
            // A window that closes during the look fails it. The others keep their IDs and
            // go on streaming.
            self.extra.append(&mut prior);
        }
        result
    }
    fn list_processes(
        &mut self,
        w: &WorkerIdentity,
        prior: &mut std::collections::BTreeMap<u64, super::super::SurfaceSlot>,
    ) -> Result<Vec<Process>> {
        let mut result = vec![];
        for (&app, approval) in &self.approved {
            if !approval.withdrawn.get()
                && let Some(running) = self.running.target(app)
            {
                let process = &running.process;
                w.recheck_process(process)?;
                approval.executable.verify_instance(process)?;
                let (mut windows, dialogs) = if self.local.terminal == Some(app) {
                    let shell = self.local.shell.as_ref().context("missing shell")?;
                    let window = w.terminal_window(process, shell);
                    (window.into_iter().collect::<Vec<_>>(), vec![])
                } else {
                    let windows = w.application_windows(process)?;
                    // Left out, a window that is shown already would come back with another ID,
                    // and one of the others would take over the app's own. So the whole list
                    // waits for it: it is asked for again at once, and all pictures go on.
                    let known = |handle: &usize| {
                        self.local.main.get(&app) == Some(handle)
                            || prior
                                .values()
                                .any(|slot| slot.app == app && slot.window.handle() == *handle)
                    };
                    ensure!(
                        !windows.unproven.iter().any(known),
                        "a window of Work is changing"
                    );
                    (windows.main, windows.dialogs)
                };
                let index = windows
                    .iter()
                    .position(|p| self.local.main.get(&app) == Some(&p.handle()))
                    .unwrap_or(0);
                let mut additional = vec![];
                let size = if windows.is_empty() {
                    self.local.main.remove(&app);
                    None
                } else {
                    let main = windows.remove(index);
                    self.local.main.insert(app, main.handle());
                    for pin in windows.into_iter().chain(dialogs) {
                        let found = prior.iter().find_map(|(&id, slot)| {
                            (slot.app == app
                                && slot.window.handle() == pin.handle()
                                && slot.window.recheck_worker(w).is_ok())
                            .then_some(id)
                        });
                        let (id, slot) = if let Some(id) = found {
                            (id, prior.remove(&id).context("capture retired")?)
                        } else {
                            let id = loop {
                                let candidate = rand::random::<u64>() & ((1 << 52) - 1);
                                if candidate != 0
                                    && !self.approved.contains_key(&candidate)
                                    && !prior.contains_key(&candidate)
                                    && !self.extra.contains_key(&candidate)
                                {
                                    break candidate;
                                }
                            };
                            (
                                id,
                                super::super::SurfaceSlot {
                                    app,
                                    window: pin,
                                    registry: Default::default(),
                                },
                            )
                        };
                        additional.push(id);
                        self.extra.insert(id, slot);
                    }
                    Some(main.size())
                };
                result.push(Process {
                    app,
                    pid: process.pid(),
                    created: process.creation_stamp(),
                    size,
                    additional,
                });
            }
        }
        Ok(result)
    }
    pub(in crate::workstation) fn work_command(
        &mut self,
        w: &WorkerIdentity,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        match op {
            Operation::GameVideo { app, video } => {
                let (negotiated, config) = video.expand()?;
                super::super::validate_format(&negotiated)?;
                let game = self.game.as_ref().context("not a game's worker")?;
                game.check(app.into())?;
                ensure!(allowed());
                let running = self
                    .running
                    .target_mut(app.into())
                    .context("the game is not running")?;
                (running.negotiated, running.config) = (negotiated, config);
                return Ok(Answer::Done);
            }
            Operation::Desktop { app, generation } => {
                ensure!(
                    app != 0
                        && generation != 0
                        && !self.approved.contains_key(&app)
                        && self.game.is_none()
                );
                let (n, c) = self
                    .local
                    .video
                    .as_ref()
                    .context("desktop video not configured")?;
                let target = CapturePin::monitor(
                    app,
                    w,
                    #[cfg(windows)]
                    self.programs.clone(),
                )?;
                ensure!(allowed());
                let n = self.local.sized(n, target.size());
                self.encoded(c, |c| {
                    picture(target.capture(&n, c, || target.check())?, &n, c)
                })?;
                if self.desktop.target(app).is_none() {
                    self.desktop
                        .register(
                            generation,
                            Application {
                                id: app,
                                reopen: None,
                            },
                            std::process::id(),
                            (),
                        )
                        .map_err(|_| anyhow::anyhow!("could not bind desktop"))?;
                }
                return Ok(Answer::Done);
            }
            Operation::Terminal { app, generation } => {
                self.prune_exited();
                ensure!(
                    app != 0
                        && generation != 0
                        && self.game.is_none()
                        && self.running.target(app).is_none()
                        && (self.local.terminal == Some(app) || !self.approved.contains_key(&app))
                );
                let (negotiated, config) =
                    self.local.video.clone().context("missing terminal video")?;
                let (executable, instance) = w.prepare_terminal()?;
                let approval = Rc::new(LocalApp {
                    executable,
                    negotiated,
                    config,
                    withdrawn: Default::default(),
                });
                ensure!(allowed());
                self.local.terminal = Some(app);
                self.local.shell = None;
                self.approved.insert(app, approval.clone());
                self.start(
                    w,
                    Reservation {
                        approval,
                        instance,
                        application: Application {
                            id: app,
                            reopen: None,
                        },
                        generation,
                    },
                    Instant::now() + Duration::from_secs(3),
                )
                .map_err(|_| anyhow::anyhow!("terminal launch refused"))?;
            }
            Operation::Restart { generation } => {
                // Close only windows owned by our original approved processes.
                // A veto or an unsaved-document prompt precludes relaunch.
                let mut apps = self.processes(w)?;
                apps.retain(|p| Some(p.app) != self.local.terminal);
                ensure!(!apps.is_empty());
                let until = Instant::now() + Duration::from_secs(5);
                let mut pins = Vec::new();
                for app in &apps {
                    let window = self.initial_target(w, app.app)?;
                    let process = self
                        .running
                        .target(app.app)
                        .context("application lost")?
                        .process
                        .clone();
                    ensure!(process.pid() == app.pid && process.creation_stamp() == app.created);
                    pins.push((window, process));
                }
                for (window, _) in &pins {
                    ensure!(allowed());
                    window.request_close()?;
                }
                wait_for_restart_exits(
                    pins.len(),
                    until,
                    |index| pins[index].1.exited(),
                    service::fenced,
                    Instant::now,
                    butterpollo_win_graphics::timing::wait,
                )?;
                self.prune_exited();
                for app in apps {
                    let prepared = self
                        .prepare(
                            w,
                            generation,
                            Application {
                                id: app.app,
                                reopen: None,
                            },
                        )
                        .map_err(|_| anyhow::anyhow!("restart refused"))?;
                    ensure!(allowed());
                    self.start(w, prepared, Instant::now() + Duration::from_secs(2))
                        .map_err(|_| anyhow::anyhow!("restart failed"))?;
                }
            }
            #[cfg(windows)]
            Operation::Rehearse { app, hold } => {
                if let Some(copy) = self.local.rehearsed.take() {
                    copy.end_rehearsal()?;
                }
                if hold {
                    let approval = self
                        .approved
                        .get(&app)
                        .filter(|approval| !approval.withdrawn.get())
                        .context("approval missing")?;
                    ensure!(self.running.target(app).is_none() && allowed());
                    match w.prepare_rehearsal(&approval.executable)? {
                        Ok(copy) => self.local.rehearsed = Some(copy),
                        Err(error) => return Ok(Answer::Refused(refusal::status(&error))),
                    }
                }
            }
            Operation::Close {
                app,
                pid,
                created,
                wait,
            } => {
                let pin = self.initial_target(w, app)?;
                let running = self.running.target(app).context("application exited")?;
                ensure!(
                    pid == running.process.pid()
                        && created == running.process.creation_stamp()
                        && allowed()
                );
                pin.request_close()?;
                if wait {
                    let until = Instant::now() + Duration::from_secs(3);
                    while !running.process.exited()? {
                        ensure!(!service::fenced() && Instant::now() < until);
                        butterpollo_win_graphics::timing::wait(Duration::from_millis(5));
                    }
                }
            }
            Operation::Browser {
                visit,
                app,
                event,
                wheel,
            } => {
                ensure!(visit != 0);
                let pin = self.local.pictures.borrow().get(app);
                let pin = pin.context("capture retired")?;
                pin.check_worker(w)?;
                let event = Event::decode(&event).map_err(|_| anyhow::anyhow!("invalid input"))?;
                let target_pin = Rc::downgrade(&pin);
                if should_rebind_browser_input(
                    self.local
                        .input
                        .as_ref()
                        .map(|(active, capture, _)| (*active, capture)),
                    visit,
                    &target_pin,
                ) {
                    self.stop_routes(false)?;
                }
                if self.local.input.is_none() {
                    ensure!(allowed());
                    if matches!(event, Event::Release) {
                        pin.check()?;
                        return Ok(Answer::Done);
                    }
                    self.local.input = Some((visit, target_pin.clone(), pin.private_input()?));
                }
                let (active, capture, input) =
                    self.local.input.as_mut().context("input retired")?;
                ensure!(*active == visit && capture.ptr_eq(&target_pin) && allowed());
                if let Some((delta, horizontal)) = wheel {
                    let Event::Move { x, y } = event else {
                        bail!("invalid wheel")
                    };
                    input.wheel(x, y, delta, horizontal)?;
                } else if matches!(event, Event::Release) {
                    self.stop_routes(false)?;
                } else {
                    input.send(event)?;
                }
                pin.check()?;
            }
            Operation::ReleaseBrowser(visit) => {
                if self
                    .local
                    .input
                    .as_ref()
                    .is_some_and(|(v, _, _)| *v == visit)
                {
                    self.stop_routes(false)?;
                }
            }
            _ => bail!("unsupported child command"),
        }
        Ok(Answer::Done)
    }
    pub(in crate::workstation) fn check_held(&mut self) -> Result<()> {
        if self.local.input.is_none()
            || self
                .local
                .checked
                .is_some_and(|t| t.elapsed() < Duration::from_millis(40))
        {
            return Ok(());
        }
        self.local.checked = Some(Instant::now());
        if let Some((_, pin, input)) = &mut self.local.input
            && (pin.strong_count() == 0 || !input.current())
        {
            self.stop_routes(false)?;
        }
        Ok(())
    }
    pub(in crate::workstation) fn stop_routes(&mut self, media: bool) -> Result<()> {
        if media {
            self.local.pictures.borrow_mut().clear();
        }
        if let Some((_, _, mut input)) = self.local.input.take() {
            input.release()?;
        }
        Ok(())
    }
}

fn wait_for_restart_exits(
    count: usize,
    until: Instant,
    mut exited: impl FnMut(usize) -> Result<bool>,
    mut fenced: impl FnMut() -> bool,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> Result<()> {
    for index in 0..count {
        loop {
            ensure!(!fenced(), "workstation restart revoked");
            if exited(index)? {
                break;
            }
            ensure!(now() < until, "application did not exit before restart");
            sleep(Duration::from_millis(5));
        }
    }
    ensure!(!fenced(), "workstation restart revoked");
    Ok(())
}

fn should_rebind_browser_input<T>(
    current: Option<(u64, &Weak<T>)>,
    visit: u64,
    target: &Weak<T>,
) -> bool {
    current.is_some_and(|(active, capture)| {
        active == visit && (capture.strong_count() == 0 || !capture.ptr_eq(target))
    })
}

/// A failed inventory, or the last window closing since inventory, cannot turn a request to
/// show an existing window into permission to start a new copy of a Store app.
#[cfg(any(windows, test))]
fn may_open_first(id: u64, packaged: bool, confirmed: Option<u64>) -> bool {
    confirmed == packaged.then_some(id)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_confirmed_store_app_may_be_started_for_the_first_picture() {
        assert!(super::may_open_first(7, true, Some(7)));
        assert!(!super::may_open_first(7, true, None));
        assert!(!super::may_open_first(7, true, Some(8)));
        assert!(!super::may_open_first(7, false, Some(7)));
        assert!(super::may_open_first(7, false, None));
    }

    use super::*;
    use std::cell::Cell;

    /// The program's window as Windows would show it, changed by the script during a look.
    struct Desk {
        window: Cell<Option<(usize, (u32, u32))>>,
        looks: Cell<usize>,
        waited: RefCell<Vec<Duration>>,
    }

    impl Desk {
        fn new(window: Option<(usize, (u32, u32))>) -> Self {
            Self {
                window: Cell::new(window),
                looks: Cell::new(0),
                waited: RefCell::default(),
            }
        }

        /// Pins the window, lets `meanwhile` happen and proves the pin, as a real look does.
        fn look(&self, meanwhile: impl Fn(usize)) -> Result<()> {
            let look = self.looks.get();
            self.looks.set(look + 1);
            let pin = during(
                HelperStep::FirstWindow,
                self.window.get().context("no window yet"),
            );
            let pin = pin.inspect_err(|_| meanwhile(look))?;
            meanwhile(look);
            let same = (self.window.get() == Some(pin)).then_some(());
            during(HelperStep::FirstPicture, same.context("the window changed"))
        }

        fn show(&self, meanwhile: impl Fn(usize), alive: impl Fn() -> Result<()>) -> Result<()> {
            let until = Instant::now() + Duration::from_secs(5);
            let wait = |pause| self.waited.borrow_mut().push(pause);
            until_shown(until, || self.look(&meanwhile), alive, wait)
        }
    }

    #[test]
    fn a_window_that_opens_or_changes_during_the_look_gets_another_look() {
        let desk = Desk::new(None);
        let program = |look| match look {
            // The window comes up, grows, and gives way to the program's real one.
            0 => desk.window.set(Some((1, (320, 200)))),
            1 => desk.window.set(Some((1, (1280, 720)))),
            2 => desk.window.set(Some((2, (1280, 720)))),
            _ => {}
        };
        desk.show(program, || Ok(())).unwrap();
        assert_eq!(desk.looks.get(), 4);
        let ms: Vec<_> = desk
            .waited
            .borrow()
            .iter()
            .map(Duration::as_millis)
            .collect();
        assert_eq!(ms, [10, 10, 20]);
    }

    #[test]
    fn only_a_lost_worker_an_encoder_or_the_time_ends_the_looks() {
        let step = |error: &anyhow::Error| error.downcast_ref::<HelperStep>().copied();
        let grows = |desk: &Desk, look: usize| desk.window.set(Some((1, (look as u32 + 1, 9))));

        let desk = Desk::new(Some((1, (9, 9))));
        let gone = || anyhow::bail!("another sign-in");
        let error = desk.show(|look| grows(&desk, look), gone).unwrap_err();
        assert_eq!(
            (step(&error), desk.looks.get()),
            (Some(HelperStep::Worker), 1)
        );

        let looks = Cell::new(0);
        let refused = || {
            looks.set(looks.get() + 1);
            during(HelperStep::FirstEncoder, Err(anyhow::anyhow!("refused")))
        };
        let until = Instant::now() + Duration::from_secs(5);
        let error = until_shown(until, refused, || Ok(()), |_| {}).unwrap_err();
        assert_eq!(
            (step(&error), looks.get()),
            (Some(HelperStep::FirstEncoder), 1)
        );

        let desk = Desk::new(Some((1, (9, 9))));
        let look = || desk.look(|look| grows(&desk, look));
        let error = until_shown(Instant::now(), look, || Ok(()), |_| {}).unwrap_err();
        assert_eq!(
            (step(&error), desk.looks.get()),
            (Some(HelperStep::FirstPicture), 1)
        );
    }

    #[test]
    fn browser_input_rebinds_only_same_visit_on_target_switch_or_stale_pin() {
        let pin_a = Rc::new(1u64);
        let pin_b = Rc::new(2u64);
        let weak_a = Rc::downgrade(&pin_a);
        let weak_b = Rc::downgrade(&pin_b);

        // No active route needs no teardown before bind.
        assert!(!should_rebind_browser_input(None, 42, &weak_a));
        // Same visit + same live pin reuses the existing WindowInput.
        assert!(!should_rebind_browser_input(
            Some((42, &weak_a)),
            42,
            &weak_a
        ));
        // Same visit switched to a different app's capture pin must release and rebind.
        assert!(should_rebind_browser_input(
            Some((42, &weak_a)),
            42,
            &weak_b
        ));
        // A different visit must never release or steal another visit's active route.
        assert!(!should_rebind_browser_input(
            Some((42, &weak_a)),
            99,
            &weak_b
        ));
        // Same visit whose old capture pin was dropped must also release and rebind.
        drop(pin_a);
        assert!(should_rebind_browser_input(
            Some((42, &weak_a)),
            42,
            &weak_b
        ));
        assert!(!should_rebind_browser_input(
            Some((42, &weak_a)),
            99,
            &weak_b
        ));
    }

    #[test]
    fn restart_exit_wait_survives_multi_second_shutdown_without_auth_exchanges_and_cancels_on_fence()
     {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        // 1) Multi-second wait across two slow-closing apps (600 ticks = 3.0 s,
        // nearly 10x the 64-exchange budget) completes cleanly while consuming IPC
        // authorization exchanges only for close (2) and relaunch (2) mutations.
        let start = Instant::now();
        let until = start + Duration::from_secs(5);
        let clock = Cell::new(start);
        let auth_exchanges = AtomicUsize::new(0);
        let authorize = || {
            auth_exchanges.fetch_add(1, Ordering::AcqRel);
            true
        };
        let fence_tripped = AtomicBool::new(false);
        let ticks = Cell::new(0usize);
        // Close phase: 1 authorization per app.
        for _ in 0..2 {
            assert!(authorize());
        }
        assert_eq!(auth_exchanges.load(Ordering::Acquire), 2);
        let result = wait_for_restart_exits(
            2,
            until,
            |index| {
                let threshold = if index == 0 { 200 } else { 600 };
                Ok(ticks.get() >= threshold)
            },
            || fence_tripped.load(Ordering::Acquire),
            || clock.get(),
            |step| {
                assert_eq!(step, Duration::from_millis(5));
                ticks.set(ticks.get() + 1);
                clock.set(clock.get() + step);
            },
        );
        assert!(
            result.is_ok(),
            "3-second shutdown should succeed: {result:?}"
        );
        assert_eq!(ticks.get(), 600);
        assert_eq!(
            auth_exchanges.load(Ordering::Acquire),
            2,
            "600 exit-wait ticks must consume zero IPC authorization exchanges"
        );
        // Relaunch phase: 1 authorization per app.
        for _ in 0..2 {
            assert!(authorize());
        }
        assert_eq!(auth_exchanges.load(Ordering::Acquire), 4);

        // 2) Tripping the worker fence cancels immediately on the next tick
        // without waiting out the 5-second timeout or issuing IPC auth exchanges.
        let clock = Cell::new(start);
        let fence_tripped = AtomicBool::new(false);
        let ticks = Cell::new(0usize);
        let err = wait_for_restart_exits(
            2,
            until,
            |_| Ok(false),
            || fence_tripped.load(Ordering::Acquire),
            || clock.get(),
            |step| {
                let next_ticks = ticks.get() + 1;
                ticks.set(next_ticks);
                clock.set(clock.get() + step);
                if next_ticks == 120 {
                    fence_tripped.store(true, Ordering::Release);
                }
            },
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("workstation restart revoked"),
            "{err:#}"
        );
        assert_eq!(ticks.get(), 120, "fence cancellation must stop immediately");
        assert_eq!(auth_exchanges.load(Ordering::Acquire), 4);

        // 3) An app that never exits (e.g. unsaved-changes dialog) still hits the
        // 5-second timeout cleanly with 0 additional authorization exchanges consumed.
        let clock = Cell::new(start);
        let ticks = Cell::new(0usize);
        let err = wait_for_restart_exits(
            1,
            until,
            |_| Ok(false),
            || false,
            || clock.get(),
            |step| {
                ticks.set(ticks.get() + 1);
                clock.set(clock.get() + step);
            },
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("application did not exit before restart"),
            "{err:#}"
        );
        assert_eq!(ticks.get(), 1000);
        assert_eq!(auth_exchanges.load(Ordering::Acquire), 4);
    }
}
