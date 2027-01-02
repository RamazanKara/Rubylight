//! Application video for an approved process in the limited child worker.
//! The worker resolves a saved reference to one verified top-level window.
//! Only worker-local approvals may be claimed over the private media pipe.

pub mod approval;
mod game_audio;
pub mod games;
pub mod listener;
pub mod recovery;
pub mod runtime;
pub mod services;
pub mod worker;
pub use runtime::WorkstationRuntime;
pub(crate) mod local;
#[cfg(windows)]
mod password;

use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{
    rtsp::Negotiated,
    workstation::{app_video::AppVideo, drawn::PictureBits},
};
use butterpollo_session::workstation::{
    game::audio,
    presentation::{
        bridge::{Applications, ApprovalScope, Selection},
        feed::{
            InputTarget, Output, StreamFormat, TargetObservation, TargetPin, WindowSource,
            video::{Topology, WindowFormat},
        },
    },
    provider::ProviderError,
    supervisor::{
        Application, InputStop, LaunchBackend, MAX_APPLICATIONS, Refusal, RefusalReason,
        RefusalStep,
    },
};
use butterpollo_win_graphics::{
    capture::{ExactWindow, GpuImage, SurfaceLoss},
    encoder::{Encoded, Encoder, Unit},
};
use butterpollo_win_io::workstation::{
    controllers::WorkerDevices,
    identity::{
        ApprovedExecutable, BoundProcess, BoundWindow, ChildDisplayPin, PreparedApplication,
        WorkerIdentity, stop_of,
    },
    refusal::classify,
    supervisor::{PlaybackSource, WindowFactory},
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

/// The installed helper starts empty. Only a trusted local launcher may
/// register a pinned instance and its negotiated encoder configuration.
struct Running {
    process: BoundProcess,
    negotiated: Negotiated,
    config: Config,
}

struct LocalApp {
    executable: ApprovedExecutable,
    withdrawn: Cell<bool>,
    negotiated: Negotiated,
    config: Config,
}

pub struct Reservation {
    approval: Rc<LocalApp>,
    application: Application,
    generation: u64,
    instance: PreparedApplication,
}

struct SurfaceSlot {
    app: u64,
    window: BoundWindow,
    registry: Applications<(), (CapturePin, Negotiated, Config)>,
}

#[derive(Default)]
pub struct WindowOffers {
    running: Applications<Running, (CapturePin, Negotiated, Config)>,
    desktop: Applications<(), (CapturePin, Negotiated, Config)>,
    extra: BTreeMap<u64, SurfaceSlot>,
    approved: BTreeMap<u64, Rc<LocalApp>>,
    game: Option<Rc<game_audio::Route>>,
    local: services::child::Local,
    #[cfg(windows)]
    programs: DesktopPrograms,
}

fn validate_format(negotiated: &Negotiated) -> Result<()> {
    negotiated.validate()?;
    ensure!(
        negotiated.whole_frames && negotiated.codec <= 2,
        "workstation windows need whole H.264, HEVC or AV1 pictures"
    );
    Ok(())
}

impl WindowOffers {
    /// Only a dedicated game worker performs this check. Recheck before
    /// preparing, resuming the suspended game and selecting it on reconnect.
    /// No device is assigned or redirected by this observation.
    fn check_game_before_launch(&self, app: u64) -> Result<(), ProviderError> {
        if let Some(game) = &self.game {
            game.check_devices(app)
                .map_err(|_| ProviderError::Unavailable)?;
        }
        Ok(())
    }

    fn prune_exited(&mut self) {
        self.running
            .prune_exited(|running| matches!(running.process.exited(), Ok(true)));
        // A revoked executable can still be running. Hold its file identity
        // until exit so it cannot be approved again under a second ID.
        self.approved
            .retain(|id, app| !app.withdrawn.get() || self.running.target(*id).is_some());
    }

    /// Local provisioning only. No path, command, argument or working
    /// directory can be supplied by a paired device or saved workspace.
    pub fn approve_desktop_app(
        &mut self,
        application_id: u64,
        executable: ApprovedExecutable,
        negotiated: Negotiated,
        config: Config,
    ) -> Result<()> {
        validate_format(&negotiated)?;
        if let Some(game) = &self.game {
            game.check(application_id)?;
        }
        self.prune_exited();
        ensure!(
            application_id != 0
                && self.approved.len() < MAX_APPLICATIONS
                && !self.approved.contains_key(&application_id)
                && self
                    .approved
                    .values()
                    .all(|other| !other.executable.same_file(&executable))
                && self.running.target(application_id).is_none(),
            "application approval unavailable"
        );
        self.approved.insert(
            application_id,
            Rc::new(LocalApp {
                executable,
                withdrawn: Cell::new(false),
                negotiated,
                config,
            }),
        );
        Ok(())
    }

    pub fn register(
        &mut self,
        worker: &WorkerIdentity,
        generation: u64,
        application: Application,
        process: BoundProcess,
        negotiated: Negotiated,
        config: Config,
    ) -> Result<()> {
        if let Some(game) = &self.game {
            game.check(application.id)?;
            ensure!(
                self.approved.contains_key(&application.id) && application.reopen.is_none(),
                "game approval unavailable"
            );
        }
        if let Some(approval) = self.approved.get(&application.id) {
            ensure!(!approval.withdrawn.get(), "application approval withdrawn");
            approval.executable.verify_instance(&process)?;
        }
        worker.recheck_process(&process)?;
        validate_format(&negotiated)?;
        #[cfg(windows)]
        let instance = (process.pid(), process.creation_stamp());
        self.running
            .register(
                generation,
                application,
                process.pid(),
                Running {
                    process,
                    negotiated,
                    config,
                },
            )
            .map_err(|_| anyhow::anyhow!("window approval unavailable"))?;
        #[cfg(windows)]
        if self.approved.contains_key(&application.id) {
            self.programs
                .lock()
                .map_err(|_| anyhow::anyhow!("approval unavailable"))?
                .insert(application.id, instance);
        }
        Ok(())
    }

    pub fn remove(&mut self, application_id: u64) {
        if let Some(approval) = self.approved.get(&application_id) {
            approval.withdrawn.set(true);
        }
        self.running.withdraw(application_id);
        #[cfg(windows)]
        if let Ok(mut programs) = self.programs.lock() {
            programs.remove(&application_id);
        }
        self.extra.retain(|_, s| s.app != application_id);
        self.prune_exited();
    }
}

impl LaunchBackend<WorkerIdentity> for WindowOffers {
    type Prepared = Reservation;

    fn prepare(
        &mut self,
        worker: &WorkerIdentity,
        generation: u64,
        application: Application,
    ) -> Result<Reservation, ProviderError> {
        self.check_game_before_launch(application.id)?;
        if self.local.terminal == Some(application.id) {
            return Err(ProviderError::Unavailable);
        }
        self.prune_exited();
        let approval = self
            .approved
            .get(&application.id)
            .filter(|app| !app.withdrawn.get() && generation != 0 && application.reopen.is_none())
            .ok_or(ProviderError::Unavailable)?
            .clone();
        if self.running.target(application.id).is_some() {
            return Err(ProviderError::Unavailable);
        }
        let instance = worker
            .prepare_application(&approval.executable)
            .map_err(|_| ProviderError::Unavailable)?;
        Ok(Reservation {
            approval,
            application,
            generation,
            instance,
        })
    }

    fn start(
        &mut self,
        worker: &WorkerIdentity,
        reservation: Reservation,
        until: Instant,
    ) -> Result<(), ProviderError> {
        let Reservation {
            approval,
            application,
            generation,
            instance,
        } = reservation;
        if !self
            .approved
            .get(&application.id)
            .is_some_and(|now| !now.withdrawn.get() && Rc::ptr_eq(now, &approval))
        {
            return Err(ProviderError::Unavailable);
        }
        // Reserve the PID and app slot while the thread is suspended. Only
        // this worker loop can service a selection after the start returns.
        self.register(
            worker,
            generation,
            application,
            instance.process().clone(),
            approval.negotiated.clone(),
            approval.config.clone(),
        )
        .map_err(|_| ProviderError::Unavailable)?;
        let started = self.check_game_before_launch(application.id).is_ok() && {
            if self.local.terminal == Some(application.id) {
                self.local.shell = instance.start_terminal(until).ok();
                self.local.shell.is_some()
            } else {
                instance.start(until).is_ok()
            }
        };
        if !started {
            self.running.withdraw(application.id);
            #[cfg(windows)]
            if let Ok(mut programs) = self.programs.lock() {
                programs.remove(&application.id);
            }
            return Err(ProviderError::Unavailable);
        }
        Ok(())
    }
}

impl WindowFactory for WindowOffers {
    type Source = WindowVideo;
    #[cfg(windows)]
    fn password_words(language: &str) -> butterpollo_win_io::workstation::desktop::Words {
        password::words(language)
    }
    #[cfg(target_os = "linux")]
    fn damage_fd(source: &Self::Source) -> Option<std::os::fd::BorrowedFd<'_>> {
        source.capture.damage_fd()
    }
    #[cfg(target_os = "linux")]
    fn try_card(video: &AppVideo) -> Result<()> {
        let (stream, config) = video.expand()?;
        let tried = Encoder::rehearse(&stream, &config, &|| false)?;
        ensure!(
            tried.is_some_and(|tried| tried.picture.is_some()),
            "the encoder gave no picture"
        );
        Ok(())
    }
    #[cfg(target_os = "linux")]
    fn on_trouble(&mut self, tell: services::card::Tell) {
        self.local.tell = Some(tell);
    }
    #[cfg(target_os = "linux")]
    fn try_desktop(server: u32, video: &AppVideo) -> Result<()> {
        ExactWindow::try_desktop(server, &video.expand()?.1)
    }
    fn configure_video(&mut self, video: AppVideo) -> Result<()> {
        self.local.own_size = video.own_size;
        self.local.video = Some(video.expand()?);
        Ok(())
    }
    fn approve(&mut self, id: u64, image: ApprovedExecutable, video: AppVideo) -> Result<()> {
        let (negotiated, config) = video.expand()?;
        self.approve_desktop_app(id, image, negotiated, config)?;
        self.local.first.get_or_insert(id);
        Ok(())
    }

    fn withdraw(&mut self, id: u64) {
        self.remove(id);
    }

    fn enter_game(
        &mut self,
        game: u32,
        devices: Rc<WorkerDevices>,
        speakers: Box<dyn Fn() -> Result<()>>,
    ) -> Result<()> {
        ensure!(
            self.game.is_none() && self.approved.is_empty(),
            "this worker already serves something else"
        );
        self.game = Some(Rc::new(game_audio::Route::new(game, devices, speakers)?));
        Ok(())
    }

    fn prove_capture(&self, w: &WorkerIdentity, hwnd: usize, size: (u32, u32)) -> Result<()> {
        self.prove(w, hwnd, size)
    }
    fn first(
        &mut self,
        #[cfg(windows)] store: Option<u64>,
        w: &WorkerIdentity,
        generation: u64,
        allowed: &dyn Fn() -> bool,
    ) -> Result<()> {
        self.first_picture(
            #[cfg(windows)]
            store,
            w,
            generation,
            allowed,
        )
    }
    fn inventory(
        &mut self,
        w: &WorkerIdentity,
    ) -> Result<Vec<butterpollo_win_io::workstation::supervisor::service::Process>> {
        self.processes(w)
    }
    fn dispatch(
        &mut self,
        w: &WorkerIdentity,
        op: butterpollo_win_io::workstation::supervisor::service::Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<butterpollo_win_io::workstation::supervisor::service::Answer> {
        self.work_command(w, op, allowed)
    }
    fn release(&mut self, media: bool) -> Result<()> {
        self.stop_routes(media)
    }
    fn check_input(&mut self) -> Result<()> {
        self.check_held()
    }
    fn playback_sources(&mut self, worker: &WorkerIdentity) -> Result<Vec<PlaybackSource>> {
        self.verified_playback_sources(worker)
    }
    fn clear(&mut self) {
        self.local = Default::default();
        self.running.clear();
        #[cfg(windows)]
        if let Ok(mut programs) = self.programs.lock() {
            programs.clear();
        }
        self.desktop.clear();
        self.extra.clear();
        self.approved.clear();
    }

    fn select(
        &mut self,
        worker: &WorkerIdentity,
        generation: u64,
        scope: ApprovalScope,
        application: Application,
    ) -> Result<Selection, ProviderError> {
        self.check_game_before_launch(application.id)?;
        let id = application.id;
        if self.desktop.target(id).is_some() {
            return self.desktop.select(generation, scope, application, |_| {
                let (n, c) = self.local.video.clone().ok_or(ProviderError::Unavailable)?;
                let target = CapturePin::monitor(
                    id,
                    worker,
                    #[cfg(windows)]
                    self.programs.clone(),
                )
                .map_err(|_| ProviderError::Unavailable)?;
                Ok((target, n, c))
            });
        }
        if let Some(slot) = self.extra.get_mut(&id) {
            let target = self
                .running
                .target(slot.app)
                .ok_or(ProviderError::Unavailable)?;
            let invalid = |_: anyhow::Error| ProviderError::Unavailable;
            slot.window.recheck_worker(worker).map_err(invalid)?;
            if slot.registry.target(id).is_none() {
                slot.registry
                    .register(generation, application, target.process.pid(), ())?;
            }
            return slot.registry.select(generation, scope, application, |_| {
                let pin = worker
                    .bind_window(&target.process, slot.window.handle())
                    .map_err(invalid)?;
                slot.window.recheck_worker(worker).map_err(invalid)?;
                Ok((
                    CapturePin::Window(id, Box::new(pin)),
                    target.negotiated.clone(),
                    target.config.clone(),
                ))
            });
        }
        let terminal = self.local.terminal == Some(id);
        self.running
            .select(generation, scope, application, |target| {
                let pin = if terminal {
                    worker.terminal_window(
                        &target.process,
                        self.local
                            .shell
                            .as_ref()
                            .ok_or(ProviderError::Unavailable)?,
                    )
                } else if self.game.is_some() {
                    worker.application_window(&target.process)
                } else {
                    let handle = *self.local.main.get(&id).ok_or(ProviderError::Unavailable)?;
                    worker
                        .application_windows(&target.process)
                        .and_then(|windows| {
                            windows
                                .main
                                .into_iter()
                                .find(|w| w.handle() == handle)
                                .ok_or_else(|| anyhow::anyhow!("window retired"))
                        })
                }
                .map_err(|_| ProviderError::Unavailable)?;
                Ok((
                    CapturePin::Window(id, Box::new(pin)),
                    target.negotiated.clone(),
                    target.config.clone(),
                ))
            })
    }

    fn claim(
        &mut self,
        worker: &WorkerIdentity,
        selection: Selection,
    ) -> Result<WindowVideo, ProviderError> {
        let (lease, (pin, mut negotiated, config)) = self
            .running
            .claim(selection)
            .or_else(|_| self.desktop.claim(selection))
            .or_else(|_| {
                self.extra
                    .values_mut()
                    .find_map(|s| s.registry.claim(selection).ok())
                    .ok_or(ProviderError::Unavailable)
            })?;
        if self.game.is_some()
            && let CapturePin::Window(_, w) = &pin
        {
            w.recheck_application(worker)
                .map_err(|_| ProviderError::Unavailable)?;
        }
        pin.check_worker(worker)
            .map_err(|_| ProviderError::Unavailable)?;
        // A window or desktop that changes its size is claimed again.
        negotiated = self.local.sized(&negotiated, pin.size());
        // Selection and capture are separate worker requests. Recheck after
        // consuming the offer so failure also retires the delayed selection.
        let sound = self
            .game
            .as_ref()
            .map(|route| game_audio::Playback::new(route.clone()))
            .transpose()
            .map_err(|_| ProviderError::Unavailable)?;
        let target = Rc::new(pin);
        let pin = target.clone();
        let capture = target
            .capture(&negotiated, &config, move || {
                lease
                    .recheck()
                    .map_err(|_| anyhow::anyhow!(RefusalStep::FeedApproval))?;
                pin.check().context(RefusalStep::FeedWindow)
            })
            .map_err(failed(RefusalStep::FeedCapture))?;
        self.local.pictures.borrow_mut().insert(&target);
        #[cfg_attr(not(target_os = "linux"), expect(unused_mut))]
        let mut video = WindowVideo {
            bits: self
                .game
                .is_none()
                .then(|| PictureBits::new(negotiated.fps_millihz())),
            pictures: self.local.pictures.clone(),
            sound,
            displays: None,
            target,
            target_lost: TargetLost::default(),
            input_refused: None,
            #[cfg(windows)]
            whole_desktop: false,
            encoder: None,
            negotiated,
            config,
            capture,
            #[cfg(target_os = "linux")]
            tell: self.local.tell.clone(),
            #[cfg(target_os = "linux")]
            asked: None,
            #[cfg(target_os = "linux")]
            starting: None,
        };
        #[cfg(target_os = "linux")]
        if let Some(trouble) = video.capture.off_card() {
            video.on_processor(&trouble);
        }
        Ok(video)
    }
}

// Shared by the captured monitor and the restricted input route. A process
// ID alone can be reused after a program exits. The window also rechecks its
// pinned live process handle on every delivery.
#[cfg(windows)]
type DesktopPrograms = std::sync::Arc<std::sync::Mutex<BTreeMap<u64, (u32, u64)>>>;

struct Monitor(
    WorkerIdentity,
    ChildDisplayPin,
    #[cfg(windows)] DesktopPrograms,
);

enum CapturePin {
    Window(u64, Box<BoundWindow>),
    Monitor(u64, Box<Monitor>),
}
impl CapturePin {
    fn monitor(
        id: u64,
        worker: &WorkerIdentity,
        #[cfg(windows)] programs: DesktopPrograms,
    ) -> Result<Self> {
        let pin = ChildDisplayPin::desktop(worker)?;
        pin.monitor(worker)?;
        Ok(Self::Monitor(
            id,
            Box::new(Monitor(
                worker.clone(),
                pin,
                #[cfg(windows)]
                programs,
            )),
        ))
    }
    fn id(&self) -> u64 {
        match self {
            Self::Window(id, _) | Self::Monitor(id, _) => *id,
        }
    }
    /// Its picture's size in pixels.
    fn size(&self) -> (u32, u32) {
        match self {
            Self::Window(_, w) => w.size(),
            Self::Monitor(_, d) => {
                let m = d.1.topology().displays()[0];
                (m.width, m.height)
            }
        }
    }
    fn check(&self) -> Result<()> {
        match self {
            Self::Window(_, w) => w.recheck(),
            Self::Monitor(_, d) => d.1.check_desktop(&d.0),
        }
    }
    fn check_worker(&self, worker: &WorkerIdentity) -> Result<()> {
        match self {
            Self::Window(_, w) => w.recheck_worker(worker),
            Self::Monitor(_, d) => d.1.check_desktop(worker),
        }
    }
    fn format(&self, n: &Negotiated) -> Result<WindowFormat, ProviderError> {
        match self {
            Self::Window(_, w) => {
                WindowFormat::from_negotiated(n, w.client_origin(), w.size(), w.dpi())
                    .map(|format| format.of(w.instance()))
            }
            Self::Monitor(_, d) => {
                let (_, _, dpi) = d.1.monitor(&d.0).map_err(|_| ProviderError::Unavailable)?;
                let m = d.1.topology().displays()[0];
                // There is one desktop, and no window has handle 0.
                WindowFormat::from_negotiated(n, (m.x, m.y), (m.width, m.height), dpi)
                    .map(|format| format.of([0; 3]))
            }
        }
    }
    fn capture<'a>(
        &self,
        n: &Negotiated,
        c: &Config,
        verify: impl Fn() -> Result<()> + 'a,
    ) -> Result<ExactWindow<'a>> {
        match self {
            Self::Window(_, w) => {
                ExactWindow::open(w.handle(), w.pid(), w.size(), n.hdr, c, verify)
            }
            Self::Monitor(_, d) => {
                let (device, handle, _) = d.1.monitor(&d.0)?;
                let m = d.1.topology().displays()[0];
                ExactWindow::open_child_monitor(
                    device,
                    handle,
                    (m.width, m.height),
                    n.hdr,
                    c,
                    verify,
                )
            }
        }
    }
    fn focus<T>(&self, f: impl FnOnce(&BoundWindow, Option<(i32, i32)>) -> Result<T>) -> Result<T> {
        self.check()?;
        match self {
            Self::Window(_, w) => f(w, None),
            Self::Monitor(_, d) => {
                let m = d.1.topology().displays()[0];
                f(&d.0.desktop_foreground()?, Some((m.x, m.y)))
            }
        }
    }
    fn private_input(&self) -> Result<butterpollo_win_io::workstation::identity::WindowInput> {
        #[cfg(target_os = "linux")]
        if let Self::Monitor(_, d) = self {
            self.check()?;
            return d.0.desktop_input();
        }
        self.focus(|w, origin| {
            if origin.is_none() {
                w.activate_for_control()?;
            }
            let input = w.private_input()?;
            #[cfg(windows)]
            let input = if let Self::Monitor(_, d) = self {
                let programs = d.2.clone();
                input.restrict_to(move |window| {
                    let [_, pid, stamp] = window.instance();
                    programs.lock().is_ok_and(|programs| {
                        programs
                            .values()
                            .any(|&(p, t)| u64::from(p) == pid && t == stamp)
                    })
                })
            } else {
                input
            };
            Ok(if let Some(p) = origin {
                input.for_monitor(p)
            } else {
                input
            })
        })
    }
    /// `lost` gets the reason when the pin or a later look through it fails.
    fn focus_pin(&self, target: InputTarget, lost: &TargetLost) -> Result<TargetPin> {
        // A whole-desktop grant addresses the worker's private seat. An
        // application grant must never be widened to that seat, even briefly.
        #[cfg(target_os = "linux")]
        if let Self::Monitor(_, d) = self {
            self.check()?;
            let pin = note_lost(lost, d.0.pin_desktop_input())?;
            if let InputTarget::Pointer { x, y } = target {
                note_lost(lost, pin.recheck_pointer(x, y))?;
            }
            let lost = lost.clone();
            return Ok(Box::new(move |next| {
                let check = match next {
                    Some(InputTarget::Pointer { x, y }) => pin.recheck_pointer(x, y),
                    _ => pin.recheck(),
                };
                note_lost(&lost, check).is_ok()
            }));
        }
        let result = self.focus(|w, origin| {
            let pin = match (target, origin) {
                (InputTarget::Keyboard {}, _) => w.pin_keyboard_target()?,
                (InputTarget::Pointer { x, y }, None) => w.pin_pointer_target(x, y)?,
                (InputTarget::Pointer { x, y }, Some(origin)) => {
                    w.pin_desktop_pointer(origin, x, y)?
                }
            };
            let lost = lost.clone();
            Ok(Box::new(move |next| {
                let look = match next {
                    None => pin.recheck(),
                    Some(InputTarget::Pointer { x, y }) if origin.is_none() => {
                        pin.recheck_pointer(x, y)
                    }
                    // The pin is about the program in front, wherever the pointer goes.
                    Some(InputTarget::Pointer { .. }) => pin.recheck(),
                    Some(InputTarget::Keyboard {}) => {
                        if !matches!(target, InputTarget::Keyboard {}) {
                            return false;
                        }
                        pin.recheck()
                    }
                };
                note_lost(&lost, look).is_ok()
            }) as TargetPin)
        });
        note_lost(lost, result)
    }
}

/// Why a window's input lost its target last. Shared with the pins, which can only say no.
type TargetLost = Rc<Cell<Option<InputStop>>>;

fn note_lost<T>(lost: &TargetLost, look: Result<T>) -> Result<T> {
    // A look that succeeds clears it, or a later end would be logged with an old reason.
    lost.set(look.as_ref().err().and_then(stop_of));
    look
}

/// One encoder and its exact WGC item, held on the worker thread.
pub struct WindowVideo {
    sound: Option<game_audio::Playback>,
    // Drop the hardware session before the capture's thread-local COM guard.
    encoder: Option<Encoder>,
    target: Rc<CapturePin>,
    target_lost: TargetLost,
    /// Why the last request for the keyboard got none.
    input_refused: Option<InputStop>,
    #[cfg(windows)]
    whole_desktop: bool,
    pictures: Rc<RefCell<services::child::Pictures>>,
    displays: Option<ChildDisplayPin>,
    negotiated: Negotiated,
    config: Config,
    capture: ExactWindow<'static>,
    /// None for a background game, whose pictures all have the stream's own bitrate.
    bits: Option<PictureBits>,
    #[cfg(target_os = "linux")]
    tell: Option<services::card::Tell>,
    /// Since when the graphics card owes a picture.
    #[cfg(target_os = "linux")]
    asked: Option<Instant>,
    /// The graphics card's encoder before it is there.
    #[cfg(target_os = "linux")]
    starting: Option<services::card::Starting>,
}

/// The step for the host's log. A more exact one inside the error wins.
/// Codes and numbers only: the text may name windows, devices or people.
fn failed(step: RefusalStep) -> impl Fn(anyhow::Error) -> ProviderError {
    move |error| {
        let mut refusal = classify(&error, RefusalReason::Application);
        refusal.step.get_or_insert(step);
        if refusal.status.is_none() {
            refusal.status = error.downcast_ref::<SurfaceLoss>().map(|loss| *loss as i32);
        }
        refusal.into_error()
    }
}

/// A window that is still the right one can be busy or behind another one for a moment. It gets
/// no input then, but its picture goes on. Only a failed check of the window ends that too.
fn input_if_ready<T>(
    input: Result<T>,
    checked: Result<(), ProviderError>,
) -> Result<Option<T>, ProviderError> {
    checked.map(|()| input.ok())
}

/// The number says how the encoder's answer differed from one whole picture.
fn not_whole(number: i32) -> ProviderError {
    Refusal {
        status: Some(number),
        ..RefusalReason::Application.at(RefusalStep::FeedEncoded)
    }
    .into_error()
}

fn completion(
    encoder: &mut Encoder,
    mut units: Vec<Encoded>,
) -> Result<Output<Vec<u8>>, ProviderError> {
    if encoder.take_dropped() {
        return Err(not_whole(1));
    }
    if encoder.device_removed().is_some() {
        return Err(not_whole(2));
    }
    // A picture belongs to exactly one capture ticket. Never guess which
    // submission an extra, fragmented or delayed access unit came from.
    match (encoder.pending(), units.len()) {
        (true, 0) => Ok(Output::Pending),
        (false, 1) => {
            let mut data = units.pop().ok_or(ProviderError::Unavailable)?;
            if !matches!(data.unit, Unit::Whole) {
                return Err(not_whole(3));
            }
            if data.framing.is_some() {
                return Err(not_whole(4));
            }
            if data.bytes.is_empty() {
                return Err(not_whole(5));
            }
            Ok(Output::Whole {
                independent: data.idr,
                data: std::mem::take(&mut data.bytes),
            })
        }
        // 10 plus the units while nothing is left to come, 20 plus them otherwise.
        (pending, units) => Err(not_whole(
            if pending { 20 } else { 10 } + i32::try_from(units).unwrap_or(9).min(9),
        )),
    }
}

impl WindowSource for WindowVideo {
    type Image = Arc<GpuImage>;
    type Encoded = Vec<u8>;

    fn stream_format(&self) -> Result<StreamFormat, ProviderError> {
        self.target
            .check()
            .map_err(|_| ProviderError::Unavailable)?;
        let window = self.target.format(&self.negotiated)?;
        StreamFormat::new(
            self.negotiated.fps_millihz(),
            self.negotiated.bitrate_kbps,
            self.negotiated.yuv444 || self.negotiated.chroma_packing != 0,
        )?
        .with_window(window)
    }

    fn workspace_displays(&mut self) -> Result<Topology, ProviderError> {
        let target = match &*self.target {
            CapturePin::Monitor(_, _) => {
                // The worker request already brackets this observation with
                // full source checks; only return the pinned monitor topology.
                let CapturePin::Monitor(_, d) = &*self.target else {
                    return Err(ProviderError::Unavailable);
                };
                return Ok(d.1.topology().clone());
            }
            CapturePin::Window(_, w) => w,
        };
        let pin = match &mut self.displays {
            Some(pin) => {
                pin.recheck(target)
                    .map_err(failed(RefusalStep::FeedDisplays))?;
                pin
            }
            None => self.displays.insert(
                ChildDisplayPin::acquire(target).map_err(failed(RefusalStep::FeedDisplays))?,
            ),
        };
        Ok(pin.topology().clone())
    }

    fn recheck(&mut self) -> Result<(), ProviderError> {
        if let Some(sound) = &self.sound {
            sound.recheck().map_err(failed(RefusalStep::FeedSpeakers))?;
        }
        self.capture
            .recheck()
            .map_err(failed(RefusalStep::FeedSurface))
    }

    fn game_audio(&mut self, format: audio::Format) -> Result<Vec<audio::Packet>, ProviderError> {
        let CapturePin::Window(_, target) = &*self.target else {
            return Err(ProviderError::Unavailable);
        };
        self.sound
            .as_mut()
            .ok_or(ProviderError::Unavailable)?
            .poll(target, format)
            .map_err(failed(RefusalStep::FeedSound))
    }

    fn game_sound_news(&mut self) -> Option<butterpollo_session::workstation::game::sound::News> {
        self.sound.as_ref()?.news()
    }

    #[cfg(windows)]
    fn open_input_for(
        &mut self,
        whole_desktop: bool,
    ) -> Result<
        Option<Box<dyn butterpollo_session::workstation::presentation::feed::input::Endpoint>>,
        ProviderError,
    > {
        self.whole_desktop = false;
        if !whole_desktop {
            return self.open_input();
        }
        self.recheck()?;
        let CapturePin::Monitor(_, d) = &*self.target else {
            return Ok(None);
        };
        if self.sound.is_some() {
            return Ok(None);
        }
        let input = d.1.desktop_input(&d.0).ok();
        self.recheck()?;
        self.whole_desktop = input.is_some();
        Ok(input)
    }

    #[cfg(windows)]
    fn input_closed(&mut self) {
        self.whole_desktop = false;
    }

    fn open_input(
        &mut self,
    ) -> Result<
        Option<Box<dyn butterpollo_session::workstation::presentation::feed::input::Endpoint>>,
        ProviderError,
    > {
        self.input_closed();
        if self.sound.is_some() {
            return Ok(None);
        }
        self.recheck()?;
        let input = self.target.private_input();
        // The code only: the text may name windows or devices.
        self.input_refused = input
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<InputStop>().copied());
        let checked = self.recheck();
        Ok(input_if_ready(input, checked)?.map(|input| Box::new(input) as _))
    }

    fn observe_target(&mut self, target: InputTarget) -> Result<TargetObservation, ProviderError> {
        // The WGC item and the foreground check share the very same binding.
        // Losing focus alone must not end a background video feed.
        Ok(if self.input_pin(target).is_ok() {
            TargetObservation::Matched
        } else {
            TargetObservation::Unconfirmed
        })
    }

    fn pin_target(&mut self, target: InputTarget) -> Result<Option<TargetPin>, ProviderError> {
        let pin = self.input_pin(target);
        self.recheck()?;
        Ok(pin.ok())
    }

    fn observe_and_pin_target(
        &mut self,
        target: InputTarget,
    ) -> Result<Option<TargetPin>, ProviderError> {
        // focus_pin already performs the full stable observation for this
        // exact event. Keep that pin for the before/after delivery checks.
        self.pin_target(target)
    }

    fn input_refused_by(&self) -> Option<InputStop> {
        self.input_refused
    }

    fn target_lost_by(&self) -> Option<InputStop> {
        self.target_lost.get()
    }

    fn shows_desktop(&self) -> bool {
        matches!(*self.target, CapturePin::Monitor(..))
    }

    fn capture_lead(&self) -> std::time::Duration {
        ExactWindow::MAX_CAPTURE_LEAD
    }

    fn refresh_capture(&mut self) -> Result<(), ProviderError> {
        self.capture
            .refresh()
            .map_err(failed(RefusalStep::FeedRefresh))
    }

    #[cfg(windows)]
    fn windows_updates(&self) -> Option<u64> {
        self.capture.windows_updates()
    }

    fn arrived(&mut self) -> Result<Option<bool>, ProviderError> {
        Ok(self.capture.arrived())
    }

    /// The worker checks this source right before and right after every request.
    fn acquire(&mut self) -> Result<Option<(Instant, Self::Image)>, ProviderError> {
        // The host asks for pictures only after it sent the device the list with this window.
        self.pictures.borrow_mut().listed(&self.target);
        let Some(image) = self
            .capture
            .next_gpu_between_checks(0)
            .map_err(failed(RefusalStep::FeedCapture))?
        else {
            return Ok(None);
        };
        Ok(Some((image.captured, image)))
    }

    fn encode(
        &mut self,
        image: Self::Image,
        key: bool,
        bitrate_kbps: u32,
    ) -> Result<Output<Vec<u8>>, ProviderError> {
        if !(1..=self.negotiated.bitrate_kbps).contains(&bitrate_kbps) {
            return Err(ProviderError::failed(
                "window bitrate exceeds the stream budget",
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(trouble) = self.capture.off_card() {
            let lost = Lost::Encoder(RefusalStep::FeedCapture, trouble);
            return self.or_without_card(Err(lost), bitrate_kbps);
        }
        let done = self.encoded(&image, key, bitrate_kbps);
        self.or_without_card(done, bitrate_kbps)
    }

    fn poll(&mut self) -> Result<Output<Vec<u8>>, ProviderError> {
        #[cfg(target_os = "linux")]
        if let Some(done) = self.started() {
            return self.or_without_card(done, self.negotiated.bitrate_kbps);
        }
        let encoder = self.encoder.as_mut().ok_or(ProviderError::Unavailable)?;
        let done = match encoder.poll() {
            Ok(units) => completion(encoder, units).map_err(Lost::Unusable),
            Err(error) => Err(Lost::Encoder(RefusalStep::FeedEncode, error)),
        };
        // A key frame may have the whole budget. The next picture gets its own bitrate again.
        self.or_without_card(done, self.negotiated.bitrate_kbps)
    }
}

/// Why a picture was not encoded.
enum Lost {
    /// The window or its approval is gone.
    Source(ProviderError),
    Encoder(RefusalStep, anyhow::Error),
    /// The encoder's answer was not one whole picture.
    Unusable(ProviderError),
}
impl From<Lost> for ProviderError {
    fn from(lost: Lost) -> Self {
        match lost {
            Lost::Source(error) | Lost::Unusable(error) => error,
            Lost::Encoder(step, error) => failed(step)(error),
        }
    }
}

impl WindowVideo {
    fn input_pin(&self, target: InputTarget) -> Result<TargetPin> {
        #[cfg(windows)]
        if self.whole_desktop {
            let CapturePin::Monitor(_, d) = &*self.target else {
                anyhow::bail!("no desktop")
            };
            let panel = d.1.topology().displays()[0];
            let monitor = self.target.clone();
            let check = move |next: Option<InputTarget>| {
                !matches!(next, Some(InputTarget::Pointer { x, y }) if x >= panel.width || y >= panel.height)
                    && monitor.check().is_ok()
            };
            ensure!(check(Some(target)));
            return Ok(Box::new(check));
        }
        self.target.focus_pin(target, &self.target_lost)
    }

    fn encoded(
        &mut self,
        image: &GpuImage,
        key: bool,
        bitrate_kbps: u32,
    ) -> Result<Output<Vec<u8>>, Lost> {
        #[cfg(target_os = "linux")]
        if self.start_on_card(image, key, bitrate_kbps)? {
            return Ok(Output::Pending);
        }
        if self.encoder.is_none() {
            self.encoder = Some(
                Encoder::new_gpu_options(&self.negotiated, image, &self.config)
                    .map_err(|error| Lost::Encoder(RefusalStep::FeedEncoderStart, error))?,
            );
            // Cold encoder creation can wait before the binding is replaced.
            // Recheck after that wait; warm encodes already hold the worker's
            // full pre/post request checks around this operation.
            self.recheck().map_err(Lost::Source)?;
        }
        let encoder = self
            .encoder
            .as_mut()
            .ok_or(Lost::Source(ProviderError::Unavailable))?;
        let mut kbps = bitrate_kbps;
        if let Some(bits) = &mut self.bits {
            // x264 takes a new bitrate with any picture. A graphics card on Linux starts over for it.
            let limit = if cfg!(target_os = "linux") && encoder.backend() == "software" {
                Some(u32::MAX)
            } else {
                encoder.raise_limit()
            };
            kbps = bits.picture(image.captured, bitrate_kbps, limit);
            encoder.set_raised(kbps > bitrate_kbps);
        }
        let units = encoder
            .encode_gpu(image, key, kbps)
            .map_err(|error| Lost::Encoder(RefusalStep::FeedEncode, error))?;
        completion(encoder, units).map_err(Lost::Unusable)
    }

    /// `done`, or on Linux, where Work's graphics card failed, a key frame from the processor.
    fn or_without_card(
        &mut self,
        done: Result<Output<Vec<u8>>, Lost>,
        bitrate_kbps: u32,
    ) -> Result<Output<Vec<u8>>, ProviderError> {
        #[cfg(target_os = "linux")]
        let done = self.in_time(done);
        #[cfg(target_os = "linux")]
        if let Err(lost) = &done {
            let image = match lost {
                Lost::Source(_) => None,
                Lost::Encoder(_, error) => self.leave_card(error),
                Lost::Unusable(_) => {
                    self.leave_card(&anyhow::anyhow!("the graphics card gave no whole picture"))
                }
            };
            if let Some(image) = image {
                return Ok(self.encoded(&image, true, bitrate_kbps)?);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = bitrate_kbps;
        Ok(done?)
    }
}

/// Refusal shared by Work startup and the console.
pub const MACOS_UNAVAILABLE: &str = "The second desktop isn't available on macOS yet.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_not_ready_for_input_keeps_its_picture() {
        let busy = || Err(anyhow::anyhow!("not in front yet"));
        assert_eq!(input_if_ready(Ok(1), Ok(())).unwrap(), Some(1));
        assert_eq!(input_if_ready::<u8>(busy(), Ok(())).unwrap(), None);
        // It isn't the approved window any more.
        for input in [Ok(1), busy()] {
            assert!(input_if_ready(input, Err(ProviderError::Unavailable)).is_err());
        }
    }
}
