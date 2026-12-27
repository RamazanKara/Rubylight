//! The same Work supervisor runs on a private X server and user-session audio graph.
use super::unsupported;
use crate::ipc::WorkstationMedia;
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{rtsp::Negotiated, workstation::app_video::AppVideo};
use butterpollo_session::workstation::{
    child::ChildSessions,
    presentation::{
        bridge::{ApprovalScope, Selection},
        feed::WindowSource,
    },
    provider::ProviderError,
    supervisor::{
        AccountKey, Application, Channel, LaunchBackend, Launcher, Reply, Request,
        SupervisedDesktop, VideoLauncher, WorkerStamp,
    },
};
use service::{Answer, Operation, Process};

mod card;
mod display;
mod launcher;
mod owner;
mod sandbox;
mod screen;
pub mod service;
pub mod setup;
pub mod share;
mod worker;

type ProviderResult<T> = std::result::Result<T, ProviderError>;

use super::identity::ApprovedExecutable;
use butterpollo_session::workstation::supervisor::approved;

/// No Windows executable-sharing delay applies on this platform.
pub fn patience_ends() -> std::time::Instant {
    std::time::Instant::now()
}

pub fn patiently(path: &std::path::Path, _: std::time::Instant) -> Result<ApprovedExecutable> {
    ApprovedExecutable::pin(path)
}
pub use super::identity::{PlaybackSource, WorkerIdentity};

#[derive(Clone)]
pub struct ApprovedApplication {
    id: u64,
    program: approved::Program<ApprovedExecutable, [u8; 32]>,
    video: AppVideo,
}
impl ApprovedApplication {
    pub fn new(
        id: u64,
        image: &ApprovedExecutable,
        settings: &Negotiated,
        config: &Config,
    ) -> Result<Self> {
        ensure!(id != 0);
        Ok(Self {
            id,
            program: approved::Program::seen(image)?,
            video: AppVideo::project(settings, config)?,
        })
    }
    pub fn id(&self) -> u64 {
        self.id
    }
}

pub trait WindowFactory: LaunchBackend<WorkerIdentity> {
    type Source: WindowSource<Encoded = Vec<u8>>;
    fn damage_fd(source: &Self::Source) -> Option<std::os::fd::BorrowedFd<'_>>;
    /// Encodes a picture of this size on the graphics card, in a sandbox like Work's own.
    fn try_card(video: &AppVideo) -> Result<()>;
    /// Reads the desktop of this private X server and encodes it, all on the graphics card.
    fn try_desktop(server: u32, video: &AppVideo) -> Result<()>;
    /// Hears when the graphics card stops doing its part for a picture.
    fn on_trouble(&mut self, tell: std::rc::Rc<dyn Fn(service::Trouble)>);
    fn configure_video(&mut self, video: AppVideo) -> Result<()>;
    fn approve(&mut self, id: u64, image: ApprovedExecutable, video: AppVideo) -> Result<()>;
    fn withdraw(&mut self, id: u64);
    fn enter_game(
        &mut self,
        game: u32,
        devices: std::rc::Rc<super::controllers::WorkerDevices>,
        speakers: Box<dyn Fn() -> Result<()>>,
    ) -> Result<()>;
    fn select(
        &mut self,
        worker: &WorkerIdentity,
        generation: u64,
        scope: ApprovalScope,
        application: Application,
    ) -> ProviderResult<Selection>;
    fn claim(
        &mut self,
        worker: &WorkerIdentity,
        selection: Selection,
    ) -> ProviderResult<Self::Source>;
    fn clear(&mut self);
    fn prove_capture(&self, worker: &WorkerIdentity, hwnd: usize, size: (u32, u32)) -> Result<()>;
    fn first(
        &mut self,
        worker: &WorkerIdentity,
        generation: u64,
        allowed: &dyn Fn() -> bool,
    ) -> Result<()>;
    fn inventory(&mut self, worker: &WorkerIdentity) -> Result<Vec<Process>>;
    fn dispatch(
        &mut self,
        worker: &WorkerIdentity,
        op: Operation,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Answer>;
    fn release(&mut self, media: bool) -> Result<()>;
    fn check_input(&mut self) -> Result<()>;
    fn playback_sources(&mut self, _worker: &WorkerIdentity) -> Result<Vec<PlaybackSource>> {
        Ok(Vec::new())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Setup {
    parent: u32,
    child: u32,
    video: AppVideo,
    playback: bool,
    microphone: bool,
}

fn private<T>(result: Result<T>) -> ProviderResult<T> {
    result.map_err(|error| {
        let refusal=super::refusal::classify(&error,butterpollo_session::workstation::supervisor::RefusalReason::WorkerCheck);
        tracing::debug!(status=refusal.status,reason=?refusal.reason,"Work helper declined a request");
        refusal.into_error()
    })
}

fn checked<T>(result: ProviderResult<T>) -> Result<T> {
    result.map_err(|_| anyhow::anyhow!("Work rejected a helper operation"))
}

pub fn run_helper<F: WindowFactory>(factory: F) -> Option<Result<()>> {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next()?;
    match flag.to_str()? {
        sandbox::OWNER if args.next().is_none() => Some(owner::run()),
        card::TRY if args.next().is_none() => Some(card::answer::<F>()),
        screen::SCREEN => Some(screen::run(args)),
        sandbox::WORKER => Some((|| {
            let mut pid = || {
                args.next()
                    .and_then(|v| v.to_str()?.parse::<u32>().ok())
                    .context("missing display process")
            };
            let (display, manager) = (pid()?, pid()?);
            ensure!(args.next().is_none());
            worker::run(factory, display, manager)
        })()),
        super::identity::RUN_APPROVED if args.next().is_none() => {
            Some(super::identity::run_approved())
        }
        _ => None,
    }
}

pub fn provisioned_desktop(
    sign_in: super::desktop::SignIn,
    apps: Vec<ApprovedApplication>,
    link: service::WorkerLink,
    playback: bool,
    microphone: bool,
    needs_one: bool,
) -> Result<
    SupervisedDesktop<impl VideoLauncher<Media = WorkstationMedia, Handle: Send> + Send + use<>>,
> {
    ensure!(matches!(sign_in, super::desktop::SignIn::Automatic));
    let launcher = launcher::Private::new(link, apps, playback, microphone, needs_one)?;
    Ok(SupervisedDesktop::new(launcher, false))
}

pub fn game_launcher(
    _app: u32,
    _image: ApprovedExecutable,
    _video: (&Negotiated, &Config),
    _link: service::WorkerLink,
) -> Result<impl VideoLauncher<Media = WorkstationMedia, Handle: Send> + Send + 'static + use<>> {
    Err::<launcher::Private, _>(unsupported())
}
