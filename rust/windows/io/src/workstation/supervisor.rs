//! Installed host ownership of the limited console owner and child worker.
//!
//! The service already runs the host as SYSTEM in the console session. Only
//! that host can mint a launch target. Helpers receive neither a user token
//! nor a caller-supplied path, account, session or command on the command line.

use super::{
    ConnectionStatus, Inventory, approval::PasswordPrompt, identity, inventory, logon_snapshot,
};
use crate::{
    ipc::{Pipe, WorkstationMedia},
    process,
};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_session::workstation::{
    awake::Awake,
    child::ChildSessions,
    presentation::bridge::Port,
    provider::ProviderError,
    supervisor::{
        AccountKey, Asking, Channel, Command, LaunchRequest, Launcher, MAX_APPLICATIONS, Progress,
        Provision, Refusal, RefusalReason, RefusalStep, Reply, Request, SupervisedDesktop,
        VideoLauncher, WorkerStamp, extras::Extras,
    },
};
use std::time::{Duration, Instant};

mod approved;
mod confirmation;
mod helper;
mod microphone;
mod rehearsal;
pub mod service;
pub mod setup;
pub mod share;
mod starts;
pub use approved::{ApprovedApplication, LeftOut, patience_ends, patiently};
pub use helper::{PlaybackSource, WindowFactory, run_helper};
use service::{LastWords, Setup, WorkerLink};

pub(crate) use butterpollo_session::workstation::supervisor::valid_pipe_id;

// A session number alone is reusable. Keep the WTS logon timestamp and
// authentication LUID in addition to the SID. None of these are serializable.
#[derive(Clone, PartialEq, Eq)]
struct Login {
    session: u32,
    time: i64,
    sid: String,
    luid: u64,
}

impl Login {
    fn check_principal(&self, session: u32, principal: (String, u64)) -> Result<()> {
        ensure!(
            session == self.session && principal.0 == self.sid && principal.1 == self.luid,
            "workstation logon changed"
        );
        Ok(())
    }

    fn sample(session: u32) -> Result<Self> {
        ensure!(
            !matches!(session, 0 | u32::MAX),
            "invalid workstation session"
        );
        let (time, state) = logon_snapshot(session).context("workstation user missing")?;
        ensure!(
            state == ConnectionStatus::Active,
            "workstation session inactive"
        );
        let (sid, luid) = identity::session_principal(session)?;
        ensure!(
            logon_snapshot(session) == Some((time, state)),
            "workstation sign-in changed"
        );
        Ok(Self {
            session,
            time,
            sid,
            luid,
        })
    }
}

/// A capability private to the supervisor. There is deliberately no constructor
/// from a caller-selected session number, SID or elevation flag.
#[derive(Clone)]
pub(crate) struct LaunchTarget {
    console: Login,
    worker: Option<Login>,
    readback: confirmation::Readback,
}

impl LaunchTarget {
    fn owner() -> Result<Self> {
        ensure!(
            process::is_system(),
            "the installed workstation host is required"
        );
        let snapshot = inventory()?;
        snapshot.check_child_parent()?;
        let console = Login::sample(snapshot.current_session_id)?;
        let target = Self {
            console,
            worker: None,
            readback: Default::default(),
        };
        target.recheck()?;
        Ok(target)
    }

    fn child(&self, pair: ChildSessions, started: u64) -> Result<Self> {
        ensure!(
            !self.is_worker() && pair.parent == self.session(),
            "unexpected workstation parent"
        );
        self.check_pair(pair)?;
        let worker = Login::sample(pair.child)?;
        validate_logins(&self.console, &worker, started, process::now())?;
        let target = Self {
            console: self.console.clone(),
            worker: Some(worker),
            readback: Default::default(),
        };
        target.recheck()?;
        Ok(target)
    }

    fn check_pair(&self, pair: ChildSessions) -> Result<()> {
        ensure!(process::is_system(), "workstation host identity lost");
        verify_pair(&inventory()?, pair)?;
        ensure!(
            self.console.session == pair.parent && Login::sample(pair.parent)? == self.console,
            "workstation console logon changed"
        );
        if let Some(worker) = &self.worker {
            ensure!(
                worker.session == pair.child && Login::sample(pair.child)? == *worker,
                "workstation child logon changed"
            );
        }
        Ok(())
    }

    /// Always verify the current Windows session pair, active protocols,
    /// accounts and authentication LUIDs. Only the duplicate WTS logon-time
    /// queries are shared with this worker's independent, sticky monitor.
    fn observe_pair(&self, pair: ChildSessions) -> Result<Inventory> {
        let worker = self.worker.as_ref().context("missing worker logon")?;
        ensure!(process::is_system(), "workstation host identity lost");
        let snapshot = inventory()?;
        verify_pair(&snapshot, pair)?;
        self.console
            .check_principal(pair.parent, identity::session_principal(pair.parent)?)?;
        worker.check_principal(pair.child, identity::session_principal(pair.child)?)?;
        if !self.readback.recent(Instant::now())? {
            ensure!(
                Login::sample(pair.parent)? == self.console
                    && Login::sample(pair.child)? == *worker,
                "workstation session pair changed"
            );
            // A concurrent monitor failure always wins, including during startup.
            self.readback.recent(Instant::now())?;
        }
        Ok(snapshot)
    }

    pub(crate) fn recheck(&self) -> Result<()> {
        if let Some(worker) = &self.worker {
            return self.check_pair(ChildSessions {
                parent: self.console.session,
                child: worker.session,
            });
        }
        ensure!(process::is_system(), "workstation host identity lost");
        let snapshot = inventory()?;
        snapshot.check_child_parent()?;
        ensure!(
            Login::sample(snapshot.current_session_id)? == self.console,
            "workstation console logon changed before launch"
        );
        Ok(())
    }

    fn login(&self) -> &Login {
        self.worker.as_ref().unwrap_or(&self.console)
    }
    pub(crate) fn session(&self) -> u32 {
        self.login().session
    }
    pub(crate) fn is_worker(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn account_sid(&self) -> &str {
        &self.login().sid
    }
    pub(crate) fn logon_luid(&self) -> u64 {
        self.login().luid
    }
}

fn validate_logins(console: &Login, worker: &Login, started: u64, now: u64) -> Result<()> {
    ensure!(
        console.session != worker.session
            && !console.sid.is_empty()
            && console.sid == worker.sid
            && console.luid != 0
            && worker.luid != 0
            && console.luid != worker.luid
            && started != 0
            && u64::try_from(console.time).is_ok_and(|t| t != 0 && t <= started)
            && u64::try_from(worker.time).is_ok_and(|t| t > started && t <= now),
        "worker does not belong to this workstation sign-in"
    );
    Ok(())
}

fn verify_pair(snapshot: &Inventory, pair: ChildSessions) -> Result<()> {
    identity::validate_console_pair(
        snapshot,
        pair.parent,
        pair.child,
        snapshot.current_session_id,
    )?;
    ensure!(
        snapshot.sessions.len() == 2
            && snapshot
                .sessions
                .iter()
                .all(|s| s.belongs_to_console_account == Some(true)),
        "workstation session pair unavailable"
    );
    Ok(())
}

type ProviderResult<T> = Result<T, ProviderError>;

/// The installed host's private desktop provider. No process runs until connect, and
/// only locally provisioned Windows services can supply the private side channel. The
/// full local catalog is validated before a desktop opens; the worker must independently
/// reopen and verify each image before startup succeeds. With `needs_one` a session
/// without a single program is refused before Windows opens anything.
pub fn provisioned_desktop(
    sign_in: super::desktop::SignIn,
    apps: Vec<ApprovedApplication>,
    link: WorkerLink,
    playback: bool,
    microphone: bool,
    needs_one: bool,
) -> Result<SupervisedDesktop<impl VideoLauncher<Media = WorkstationMedia, Handle: Send> + Send>> {
    ensure!(
        (link.2.is_some() || !apps.is_empty())
            && apps.len() <= MAX_APPLICATIONS
            && apps.iter().enumerate().all(|(i, a)| apps[..i]
                .iter()
                .all(|b| a.id != b.id && !a.program.same_file(&b.program)))
    );
    Ok(SupervisedDesktop::new(
        Installed {
            apps,
            extras: Extras::new(playback, microphone, link.without()),
            link,
            needs_one,
        },
        matches!(sign_in, super::desktop::SignIn::LocalWindowsPrompt),
    ))
}

/// The launcher of one background game: that executable alone, its sound on
/// the isolated output, no microphone and no sign-in window.
pub fn game_launcher(
    app: u32,
    image: identity::ApprovedExecutable,
    video: (&Negotiated, &Config),
    link: WorkerLink,
) -> Result<impl VideoLauncher<Media = WorkstationMedia, Handle: Send> + Send + 'static + use<>> {
    let mut approved =
        ApprovedApplication::new(app.into(), image.path(), &image, video.0, video.1)?;
    ensure!(link.3 == Some(app) && link.2.is_some(), "not a game's link");
    // Open from this order until the game ends. A second look could find it gone.
    approved.program.held = Some(image);
    Ok(Installed {
        apps: vec![approved],
        extras: Extras::new(true, false, link.without()),
        link,
        needs_one: true,
    })
}

struct Installed {
    apps: Vec<ApprovedApplication>,
    link: WorkerLink,
    extras: Extras,
    needs_one: bool,
}

impl Installed {
    fn for_game(&self) -> bool {
        self.link.3.is_some()
    }

    /// Before any process of ours exists. The programs stay open until
    /// `finish_applications`, on every way out of the session.
    fn open_programs(&mut self) -> ProviderResult<()> {
        if self.for_game() {
            return Ok(());
        }
        let missing = approved::open(&mut self.apps);
        let nothing = missing.len() == self.apps.len();
        self.link.leave_out(missing);
        if let Some(console) = self.apps.first().map(|app| app.console.session) {
            let programs = self.apps.iter().map(|app| (app.id, &app.program));
            self.link
                .set_store_apps(starts::StoreApps::new(console, programs));
            self.link.set_order(self.application_ids());
        }
        if self.needs_one && nothing {
            return Err(RefusalReason::Application.into_error());
        }
        Ok(())
    }
}

struct Helper {
    // Drop confirmation authority before releasing the process job.
    confirmation: Option<confirmation::Console>,
    target: LaunchTarget,
    process: process::Process,
    pipe: Pipe,
    created: u64,
    opened: Option<u64>,
    may_have_apps: bool,
    last_words: Option<LastWords>,
    link: WorkerLink,
    channels: Option<(WorkstationMedia, WorkstationMedia, WorkstationMedia)>,
    display: Option<(WorkstationMedia, WorkstationMedia)>,
    microphone: Option<WorkstationMedia>,
    // Dropped after the process job, including on an aborted launch.
    companion: Option<super::webauthn::Staged>,
}

const POLL: Duration = Duration::from_millis(10);

// A single frame can need many independent confirmation exchanges.
// A normal Windows wait can round each short poll up to a scheduler tick.
// Reuse a thread-local timer without changing system timer resolution.
pub(super) fn wait_for_pipe(delay: Duration) {
    thread_local! {static TIMER:Option<crate::os_helpers::Timer>=crate::os_helpers::Timer::new().ok();}
    TIMER.with(|timer| match timer {
        Some(timer) => timer.until(std::time::Instant::now() + delay),
        None => std::thread::sleep(delay),
    });
}

impl Helper {
    fn launch(
        target: LaunchTarget,
        link: WorkerLink,
        playback: bool,
        microphone_enabled: bool,
    ) -> Result<Self> {
        let (pipe, id) = Pipe::workstation_server()?;
        let confirmation = target
            .is_worker()
            .then(|| Pipe::workstation_confirmation_server(&id))
            .transpose()?;
        let process = process::Process::spawn_workstation_helper(&target, &id)?;
        let created = process::creation_time(process.pid);
        let mut helper = Self {
            confirmation: None,
            target,
            process,
            pipe,
            created,
            opened: None,
            may_have_apps: false,
            last_words: None,
            link,
            channels: None,
            display: None,
            microphone: None,
            companion: None,
        };
        helper.alive()?;
        let start = Instant::now();
        while !helper.pipe.connected(helper.process.pid)? {
            ensure!(
                start.elapsed() < Duration::from_secs(12) && helper.process.exit_code()?.is_none(),
                "workstation helper did not connect"
            );
            std::thread::sleep(POLL);
        }
        helper.target.recheck()?;
        helper.alive()?;
        if let Some(server) = confirmation {
            helper.confirmation = Some(confirmation::Console::start(server, &helper)?);
        }
        let pipes = if helper.target.is_worker() {
            let (rpc, id) = WorkstationMedia::server()?;
            let (fence, stop) = WorkstationMedia::server()?;
            let (playback, playback_id) = WorkstationMedia::server()?;
            helper.channels = Some((rpc, fence, playback));
            Some((id, stop, playback_id))
        } else {
            None
        };
        let display = if !helper.target.is_worker() {
            let (pipe, id) = WorkstationMedia::server()?;
            let (keys, channel) = WorkstationMedia::server()?;
            helper.display = Some((pipe, keys));
            let dll = helper.companion.insert(super::webauthn::Staged::create()?);
            Some((id, channel, dll.id.to_le_bytes()))
        } else {
            None
        };
        let microphone = if !helper.target.is_worker() && microphone_enabled {
            let (pipe, id) = WorkstationMedia::server()?;
            helper.microphone = Some(pipe);
            Some(id)
        } else {
            None
        };
        helper.pipe.send(&Setup {
            video: helper.link.2.clone(),
            playback,
            microphone_enabled,
            pipes,
            display,
            microphone,
            game: helper.link.3,
        })?;
        Ok(helper)
    }

    /// Why the helper ended, if it still said so.
    fn last_words(&mut self) -> Option<LastWords> {
        self.last_words.take().or_else(|| {
            // Answers that nobody waited for can be in front of it.
            (0..8)
                .map_while(|_| self.pipe.receive_bytes().ok().flatten())
                .find_map(|bytes| serde_json::from_slice(&bytes).ok())
        })
    }

    fn alive(&self) -> Result<()> {
        ensure!(
            self.created != 0
                && self.process.exit_code()?.is_none()
                && !self.process.elevated()?
                && process::process_session(self.process.pid)? == self.target.session()
                && process::creation_time(self.process.pid) == self.created,
            "workstation helper changed"
        );
        Ok(())
    }

    fn stamp(&self) -> WorkerStamp {
        WorkerStamp {
            pid: self.process.pid,
            created: self.created,
            logon: self.target.logon_luid(),
        }
    }

    fn request(&mut self, request: Request) -> Result<Reply> {
        self.alive()?;
        let command = request.command();
        if !matches!(command, Command::Stop {}) {
            ensure!(
                self.confirmation
                    .as_ref()
                    .is_none_or(confirmation::Console::running),
                "workstation worker confirmation lost"
            );
        }
        let timeout = match command {
            Command::Enter { .. } => {
                ensure!(self.confirmation.is_some(), "unverified workstation worker");
                self.target.recheck()?;
                // Up to 15 seconds for the initial desktop, followed by
                // the worker's independent endpoint and privacy checks.
                Duration::from_secs(25)
            }
            Command::Open { prompt, .. } => {
                self.target.recheck()?;
                self.opened = Some(process::now());
                open_answer_limit(prompt)
            }
            Command::ApplicationLaunch {
                request: LaunchRequest::Start { .. },
            } => {
                ensure!(self.target.is_worker(), "workstation worker required");
                self.target.recheck()?;
                if !self.may_have_apps {
                    // Set this before sending Start. A lost acknowledgement
                    // can still mean an app is running in this job.
                    self.process.preserve_workstation_applications()?;
                    self.may_have_apps = true;
                }
                self.alive()?;
                Duration::from_secs(10)
            }
            Command::End {} => Duration::from_secs(55),
            _ => Duration::from_secs(10),
        };
        let asks = matches!(command, Command::Open { prompt: true, .. });
        let closed = || {
            anyhow::anyhow!("local sign-in unavailable")
                .context(RefusalReason::OwnerSignIn.at(RefusalStep::PasswordClosed))
        };
        let password = if asks {
            ensure!(
                !self.target.is_worker(),
                "the owner alone can ask for sign-in"
            );
            let owner = &self.process;
            Some(
                PasswordPrompt::try_open(move || {
                    // Only this owner job, never the worker with the user's apps.
                    // Windows' modal credential dialog can ignore the helper's timers.
                    if owner.stop().is_err()
                        && let Err(error) = owner.stop_alone()
                    {
                        tracing::error!(%error, "waiting for the sign-in helper to close");
                        let _ = owner.wait(Duration::MAX);
                    }
                })
                .ok_or_else(closed)?,
            )
        } else {
            None
        };
        let start = Awake::now();
        let mut deadline = start + if asks { QUESTION_LIMIT } else { timeout };
        let mut signing_in = false;
        let mut next_lock_check = start;
        let generation = request.generation();
        self.pipe.send(&request)?;
        // Read a queued dismissal before deciding whether a visible question expired.
        loop {
            // Even while a dialog is being moved, this host loop checks
            // cancellation between nonblocking pipe reads (at most POLL apart).
            if password.as_ref().is_some_and(PasswordPrompt::cancelled) {
                return Err(closed());
            }
            // The very last response can be buffered after a clean exit.
            if let Some(bytes) = self.pipe.receive_bytes()? {
                // The control can say a last word about its window after the answer.
                if let Ok(Progress { asking }) = serde_json::from_slice(&bytes) {
                    if asks {
                        signing_in = asking == Asking::SigningIn;
                        deadline = prompt_deadline(start, Awake::now(), asking);
                        self.link.ask(Some(asking));
                    }
                    continue;
                }
                let reply = read_reply(&bytes, &mut self.last_words, password)?;
                if reply.is_refused() {
                    self.display = None;
                    self.microphone = None;
                    self.channels = None;
                    return Ok(reply);
                }
                if matches!(command, Command::Open { .. })
                    && let Some(display) = self.display.take()
                {
                    let microphone = self.microphone.take();
                    self.link
                        .display_owner(self, generation, display, microphone)?;
                }
                if matches!(command, Command::Enter { .. })
                    && let Some((rpc, fence, playback)) = self.channels.take()
                {
                    self.link.connect(self, generation, rpc, fence, playback)?;
                }
                if matches!(command, Command::ProvisionApplication { .. }) && !self.may_have_apps {
                    self.process.preserve_workstation_applications()?;
                    self.may_have_apps = true;
                }
                return Ok(reply);
            }
            let now = Awake::now();
            if asks && !signing_in && now >= next_lock_check {
                next_lock_check = now + Duration::from_millis(200);
                if process::session_locked().unwrap_or(true) {
                    return Err(anyhow::anyhow!("the PC is locked")
                        .context(RefusalReason::OwnerSignIn.at(RefusalStep::PasswordLocked)));
                }
            }
            if now >= deadline {
                break;
            }
            wait_for_pipe(if asks {
                POLL
            } else {
                Duration::from_micros(500)
            });
        }
        if asks && !signing_in {
            return Err(anyhow::anyhow!("nobody typed the password in time")
                .context(RefusalReason::OwnerSignIn.at(RefusalStep::PasswordLate)));
        }
        anyhow::bail!("workstation helper response timed out")
    }
}

fn read_reply(
    bytes: &[u8],
    last_words: &mut Option<LastWords>,
    password: Option<PasswordPrompt<impl FnOnce()>>,
) -> Result<Reply> {
    let reply: Reply = serde_json::from_slice(bytes).inspect_err(|_| {
        *last_words = serde_json::from_slice(bytes).ok();
    })?;
    // The control can time out or lose the foreground with Windows' own
    // dialog still open. Keep the guard armed until the owner has exited.
    if !reply.is_refused()
        && let Some(password) = password
    {
        password.answered();
    }
    Ok(reply)
}

// Never propagate Windows identity details, pipe identifiers or arbitrary
// deserialization diagnostics into a broker response.
fn private<T>(result: Result<T>) -> ProviderResult<T> {
    result.map_err(|_| ProviderError::Unavailable)
}

fn private_stage<T>(stage: &'static str, started: Instant, result: Result<T>) -> ProviderResult<T> {
    result.map_err(|error| {
        // Only the fixed step and the number. The text can hold paths or identities.
        tracing::warn!(
            stage,
            step = error.downcast_ref::<RefusalStep>().map(|step| step.code()),
            status = super::refusal::status(&error),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "Workstation supervisor step failed"
        );
        ProviderError::Unavailable
    })
}

/// How long the host waits for an opened desktop. Without a question the helper gives up before
/// that, see [`super::desktop::SignIn::open_limit`], so that the reason still arrives. With one
/// it is the other way round: only the host can close Windows' window.
fn open_answer_limit(prompt: bool) -> Duration {
    Duration::from_secs(if prompt { 360 } else { 100 })
}

/// Once Windows has dismissed its dialog, leave the helper time to finish
/// identifying the child and to roll it back, even at the last possible click.
fn prompt_deadline(start: Awake, heard: Awake, asking: Asking) -> Awake {
    if asking == Asking::SigningIn {
        heard + super::desktop::SignIn::Automatic.open_limit() + Duration::from_secs(5)
    } else {
        (start + open_answer_limit(true)).min(heard + QUESTION_LIMIT)
    }
}

/// How long each window may stay without an answer. Ours closes itself a moment before.
const QUESTION_LIMIT: Duration =
    super::desktop::PROMPT_CONNECT_TIMEOUT.saturating_add(Duration::from_secs(5));

fn command_stage(command: &Command) -> &'static str {
    match command {
        Command::Open { .. } => "open_err",
        Command::Enter { .. } => "enter_err",
        Command::Pin { .. } => "pin_cmd_err",
        Command::ProvisionApplication { .. } => "provision_cmd_err",
        Command::WithdrawApplication { .. } => "withdraw_cmd_err",
        Command::ApplicationLaunch { .. } => "app_launch_err",
        Command::SelectVideo { .. } => "select_video_err",
        Command::BindVideo { .. } => "bind_video_err",
        Command::Check {} => "check_err",
        Command::Stop {} => "stop_err",
        Command::End {} => "end_err",
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.link.forget(self.process.pid)
    }
}
impl Channel for Helper {
    fn exchange(&mut self, request: Request) -> ProviderResult<Reply> {
        let command = request.command();
        let stage = command_stage(&command);
        // Keep time spent answering Windows out of diagnostics.
        let started = (!matches!(command, Command::Open { prompt: true, .. })).then(Instant::now);
        let reply = self.request(request);
        self.link.ask(None);
        let reply = reply.map_err(|error| {
            // Only numbers. The text can hold paths or identities. A helper
            // that crashed breaks its pipe a moment before it exits.
            let last = self.last_words();
            tracing::warn!(
                stage,
                helper_step = last.map(|last| tracing::field::debug(last.step)),
                helper_status = last.and_then(|last| last.status),
                status = super::refusal::status(&error),
                elapsed_ms = started.map(|start| start.elapsed().as_millis() as u64),
                exit_code = self.process.wait(Duration::from_millis(20)).ok(),
                "Workstation helper gave no answer"
            );
            (error.downcast_ref::<Refusal>())
                .map_or(ProviderError::Unavailable, |refusal| refusal.into_error())
        })?;
        if reply.is_refused() {
            let mut refusal = reply.refusal();
            // Keep the original step and status searchable in support logs.
            let (mut extended_reason, mut credentials_status) = (None, None);
            if let Some(r) = &mut refusal {
                let detail = match r.step {
                    Some(RefusalStep::Disconnected2055) => Some(&mut extended_reason),
                    Some(RefusalStep::Disconnected2055Credentials) => Some(&mut credentials_status),
                    _ => None,
                };
                if let Some(detail) = detail {
                    r.step = Some(RefusalStep::Disconnected);
                    *detail = r.status.replace(2055);
                }
            }
            tracing::warn!(
                stage,
                role = if self.target.is_worker() {
                    "worker"
                } else {
                    "owner"
                },
                reason = refusal.map_or("unspecified", |r| r.reason.code()),
                step = refusal.and_then(|r| r.step).map(RefusalStep::code),
                status = refusal.and_then(|r| r.status),
                extended_reason,
                credentials_status = credentials_status.map(|status| format!("{status:#010x}")),
                elapsed_ms = started.map(|start| start.elapsed().as_millis() as u64),
                "Workstation helper refused command"
            );
        }
        Ok(reply)
    }

    fn reap(&mut self) -> ProviderResult<()> {
        let started = Instant::now();
        match self.process.wait(Duration::from_secs(3)) {
            Ok(0) => Ok(()),
            Ok(_) if self.target.is_worker() => Ok(()),
            // The user's programs share its job. They close with the sign-out,
            // which lets them save, and never with a helper that hangs.
            Err(_) if self.target.is_worker() && self.may_have_apps => {
                private_stage("reap_alone_err", started, self.process.stop_alone())
            }
            Err(_) if self.target.is_worker() => {
                private_stage("reap_stop_err", started, self.process.stop())
            }
            _ => {
                tracing::warn!(
                    stage = "reap_err",
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "Workstation supervisor step failed"
                );
                Err(ProviderError::Unavailable)
            }
        }
    }

    fn stop(&mut self) {
        // Its job holds no program of the user's: those run in the worker's.
        let _ = private_stage("stop_owner_err", Instant::now(), self.process.stop());
    }
}

impl Port for WorkstationMedia {
    fn wait_for_retry(&self, delay: Duration) {
        wait_for_pipe(delay);
    }

    fn try_send(&mut self, data: &[u8]) -> ProviderResult<bool> {
        private(WorkstationMedia::try_send(self, data))
    }
    fn try_receive(&mut self) -> ProviderResult<Option<Vec<u8>>> {
        private(WorkstationMedia::try_receive(self))
    }
}

impl VideoLauncher for Installed {
    type Media = WorkstationMedia;
    fn prepare_media(&self, worker: &Helper) -> ProviderResult<(WorkstationMedia, String)> {
        let started = Instant::now();
        if !worker.target.is_worker() {
            return Err(ProviderError::Unavailable);
        }
        private_stage("prepare_alive_err", started, worker.alive())?;
        private_stage("prepare_recheck_err", started, worker.target.recheck())?;
        private_stage("prepare_pipe_err", started, WorkstationMedia::server())
    }

    fn verify_media(&self, worker: &Helper, media: &WorkstationMedia) -> ProviderResult<()> {
        let started = Instant::now();
        // The helper has already opened its end before acknowledging BindVideo.
        // Match the OS client PID with the still-live, job-pinned worker.
        private_stage("verify_media_alive_err", started, worker.alive())?;
        if !worker.target.is_worker()
            || !private_stage(
                "verify_media_connected_err",
                started,
                media.connected(worker.process.pid),
            )?
        {
            return Err(ProviderError::Unavailable);
        }
        private_stage("verify_media_recheck_err", started, worker.target.recheck())?;
        private_stage("verify_media_alive2_err", started, worker.alive())
    }
}

impl Launcher for Installed {
    type Handle = Helper;
    fn opening(&self) -> Option<Box<dyn std::any::Any>> {
        let fps = self.link.5;
        let raised = (fps > 30).then(|| super::session_rate::raise(fps))??;
        Some(Box::new(raised))
    }
    fn owner(&mut self) -> ProviderResult<(Helper, u32)> {
        let started = Instant::now();
        let target = private_stage("owner_target_err", started, LaunchTarget::owner())?;
        if self.apps.iter().any(|app| app.console != target.console) {
            return Err(ProviderError::Unavailable);
        }
        self.open_programs()?;
        let owner = private_stage(
            "owner_launch_err",
            started,
            Helper::launch(
                target,
                self.link.clone(),
                self.extras.playback(),
                self.extras.microphone(),
            ),
        )?;
        let parent = owner.target.session();
        Ok((owner, parent))
    }

    fn worker(
        &mut self,
        owner: &Helper,
        pair: ChildSessions,
    ) -> ProviderResult<(Helper, WorkerStamp)> {
        let started = Instant::now();
        private_stage("worker_owner_alive_err", started, owner.alive())?;
        let target = private_stage(
            "worker_target_err",
            started,
            owner
                .target
                .child(pair, owner.opened.ok_or(ProviderError::Unavailable)?),
        )?;
        let worker = private_stage(
            "worker_launch_err",
            started,
            Helper::launch(
                target,
                self.link.clone(),
                self.extras.playback(),
                self.extras.microphone(),
            ),
        )?;
        let stamp = worker.stamp();
        self.verify(owner, &worker, pair, stamp)?;
        // The child's window manager named itself to Windows' Xbox controller drivers when it
        // started. The PC's own controllers stay the console's: a child session uses none of them.
        crate::input::ensure_live_dwm();
        Ok((worker, stamp))
    }

    fn verify(
        &self,
        owner: &Helper,
        worker: &Helper,
        pair: ChildSessions,
        stamp: WorkerStamp,
    ) -> ProviderResult<AccountKey> {
        let started = Instant::now();
        if owner.target.is_worker()
            || !worker.target.is_worker()
            || worker.target.console != owner.target.console
            || stamp != worker.stamp()
        {
            return Err(ProviderError::Unavailable);
        }
        let monitor = worker
            .confirmation
            .as_ref()
            .ok_or(ProviderError::Unavailable)?;
        if !monitor.running() {
            return Err(ProviderError::Unavailable);
        }
        private_stage("verify_pair_err", started, worker.target.observe_pair(pair))?;
        private_stage("verify_owner_alive_err", started, owner.alive())?;
        private_stage("verify_worker_alive_err", started, worker.alive())?;
        if !monitor.running() {
            return Err(ProviderError::Unavailable);
        }
        AccountKey::from_verified_pair(owner.target.account_sid(), worker.target.account_sid())
    }

    /// A game without its sound would only look like a game that works.
    fn extras(&self) -> Option<&Extras> {
        (!self.for_game()).then_some(&self.extras)
    }

    /// The worker opens the first one by itself, so apps that are open at the PC come last.
    fn application_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.apps.iter().map(|app| app.id).collect();
        ids.sort_by_key(|id| self.link.was_open_at_pc(*id));
        ids
    }

    fn may_start(&mut self, id: u64, device: &str) -> bool {
        self.link.may_start(id, device)
    }

    fn has_started(&mut self, id: u64) {
        self.link.has_started(id);
    }

    fn provision(&self, worker: &Helper, id: u64) -> ProviderResult<Option<Provision>> {
        let started = Instant::now();
        let app = self
            .apps
            .iter()
            .find(|app| app.id == id)
            .ok_or(ProviderError::Unavailable)?;
        if !worker.target.is_worker() || worker.target.console != app.console {
            return Err(ProviderError::Unavailable);
        }
        let Some(image) = &app.program.held else {
            // Work goes on without it. A game's session is there for nothing else.
            return if self.for_game() {
                Err(ProviderError::Unavailable)
            } else {
                Ok(None)
            };
        };
        private_stage("provision_recheck_err", started, worker.target.recheck())?;
        private_stage("provision_alive_err", started, worker.alive())?;
        let (handle, fingerprint) = private_stage(
            "provision_image_err",
            started,
            worker.process.provision_workstation_image(image),
        )?;
        private_stage("provision_recheck2_err", started, worker.target.recheck())?;
        private_stage("provision_alive2_err", started, worker.alive())?;
        Provision::new(id, handle, fingerprint, app.video.clone()).map(Some)
    }

    fn left_out(&mut self, ids: &[u64]) {
        // The core also names what the worker could not open, without a reason.
        let known = self.link.left_out();
        let reason = |id| known.get(id).copied().flatten();
        self.link
            .leave_out(ids.iter().map(|id| (*id, reason(id))).collect());
    }

    /// The approvals stay, the files don't: a program can be updated until the
    /// next session opens it again, and each new worker receives a fresh handle.
    fn finish_applications(&mut self) {
        approved::release(&mut self.apps);
        self.link.set_store_apps(Default::default());
    }
    fn forget_application(&mut self, id: u64) {
        self.apps.retain(|app| app.id != id);
    }

    fn verify_closed(&self, owner: &Helper, patient: bool) -> ProviderResult<()> {
        if !patient {
            // Asked again and again until it is so, which is nothing for the log.
            return private(owner.target.recheck());
        }
        let started = Instant::now();
        // The limited owner may already see an empty slot while SYSTEM
        // still sees the signed-out child's WTSDown row. Never issue a
        // second logoff or weaken the independent parent check.
        private_stage(
            "verify_closed_err",
            started,
            wait_for_closed(
                || owner.target.recheck(),
                || std::thread::sleep(Duration::from_millis(100)),
            ),
        )
    }
}

fn wait_for_closed(mut verify: impl FnMut() -> Result<()>, mut pause: impl FnMut()) -> Result<()> {
    for _ in 0..120 {
        if verify().is_ok() {
            return Ok(());
        }
        pause();
    }
    verify()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workstation::{SessionInfo, SessionProtocol, desktop::SignIn};

    fn refused_password(step: RefusalStep) {
        use crate::workstation::approval::{showing, try_console_input};
        let reason = RefusalReason::OwnerSignIn.at(step);
        let bytes = serde_json::to_vec(&serde_json::json!({
            "generation": 1, "sequence": 1,
            "status": {"status": "refused", "reason": reason}
        }))
        .unwrap();
        // Windows can still own the foreground after the RDP control
        // has given up. Simulate waiting for the owner helper to exit.
        let mut open = true;
        let password = PasswordPrompt::try_open(|| {
            assert!(showing());
            assert!(try_console_input().is_none());
            open = false;
        })
        .unwrap();
        let reply = read_reply(&bytes, &mut None, Some(password)).unwrap();
        assert_eq!(reply.refusal(), Some(reason));
        assert!(!open, "released input with the password window still open");
        assert!(!showing());
        assert!(try_console_input().is_some());
    }

    #[test]
    fn password_connect_timeout_waits_for_the_owner_to_exit() {
        refused_password(RefusalStep::ConnectTimeout);
    }

    #[test]
    fn password_front_lost_waits_for_the_owner_to_exit() {
        refused_password(RefusalStep::PasswordFront);
    }

    #[test]
    fn only_a_successful_password_reply_keeps_the_owner_running() {
        let reply = br#"{"generation":1,"sequence":1,"status":{"status":"connected","child":2}}"#;
        for (bytes, accepted, status) in [
            (reply.as_slice(), true, None),
            (b"{".as_slice(), false, None),
            (
                br#"{"step":"control","status":5}"#.as_slice(),
                false,
                Some(5),
            ),
        ] {
            let mut closed = false;
            let password = PasswordPrompt::try_open(|| closed = true).unwrap();
            let mut last = None;
            let result = read_reply(bytes, &mut last, Some(password));
            assert_eq!(result.is_ok(), accepted);
            assert_eq!(closed, !accepted);
            assert_eq!(last.and_then(|why| why.status), status);
        }
    }

    #[test]
    fn a_desktop_that_opens_too_slowly_says_so_before_the_host_stops_listening() {
        // Time for the answer itself on a busy PC.
        let answered = SignIn::Automatic.open_limit() + Duration::from_secs(3);
        assert!(answered <= open_answer_limit(false));
    }

    /// Windows reports the control as connected first and signs the person in after that.
    #[test]
    fn a_slow_sign_in_does_not_cost_the_typed_password() {
        let spare = SignIn::Automatic.open_limit() - SignIn::Automatic.timeout();
        assert!(spare > Duration::from_secs(40), "a busy PC took 36 seconds");
        // Both windows answered at the last moment, and then a PC this slow.
        let asked = 2 * QUESTION_LIMIT + SignIn::Automatic.open_limit();
        assert!(asked <= open_answer_limit(true));
    }

    #[test]
    fn signing_in_at_the_question_deadline_keeps_its_own_time() {
        let start = Awake::now();
        let latest = start + open_answer_limit(true);
        assert!(
            prompt_deadline(start, latest, Asking::SigningIn)
                > latest + SignIn::Automatic.open_limit()
        );
        assert_eq!(prompt_deadline(start, latest, Asking::Again), latest);
        assert_eq!(
            prompt_deadline(start, start, Asking::Windows),
            start + QUESTION_LIMIT
        );
    }

    /// The control does not hear its own timer while Windows' window is open.
    #[test]
    fn the_host_ends_a_question_that_nobody_answers_before_the_helper_forgets_it() {
        let asked = SignIn::LocalWindowsPrompt;
        assert!(QUESTION_LIMIT > asked.timeout());
        assert!(QUESTION_LIMIT < open_answer_limit(true));
        assert!(open_answer_limit(true) < asked.open_limit());
    }

    #[test]
    fn a_recent_logon_readback_still_requires_the_exact_session_sid_and_luid() {
        let login = Login {
            session: 7,
            time: 23,
            sid: "account".into(),
            luid: 19,
        };
        assert!(login.check_principal(7, ("account".into(), 19)).is_ok());
        assert!(login.check_principal(6, ("account".into(), 19)).is_err());
        assert!(login.check_principal(7, ("other".into(), 19)).is_err());
        assert!(login.check_principal(7, ("account".into(), 20)).is_err());
    }

    #[test]
    fn independent_close_waits_for_wts_to_drain_but_never_assumes_success() {
        let mut polls = 0;
        wait_for_closed(
            || {
                polls += 1;
                ensure!(polls > 6);
                Ok(())
            },
            || {},
        )
        .unwrap();
        assert_eq!(polls, 7);
        let mut pauses = 0;
        assert!(wait_for_closed(|| anyhow::bail!("still present"), || pauses += 1).is_err());
        assert_eq!(pauses, 120);
    }

    fn session(session_id: u32, console: bool) -> SessionInfo {
        SessionInfo {
            session_id,
            connection_status: ConnectionStatus::Active,
            connection_status_code: 0,
            protocol: if console {
                SessionProtocol::Console
            } else {
                SessionProtocol::RemoteDesktop
            },
            protocol_type: Some(if console { 0 } else { 2 }),
            is_console_session: console,
            belongs_to_console_account: Some(true),
        }
    }

    #[test]
    fn only_a_known_pair_in_the_hosts_physical_session_may_launch() {
        let pair = ChildSessions {
            parent: 1,
            child: 7,
        };
        let snapshot = Inventory {
            console_session_id: Some(1),
            current_session_id: 1,
            child_sessions_enabled: Some(true),
            child_session_id: Some(7),
            child_session_id_known: true,
            sessions: vec![session(1, true), session(7, false)],
        };
        assert!(verify_pair(&snapshot, pair).is_ok());
        let changes: &[fn(&mut Inventory)] = &[
            |v| v.current_session_id = 7,
            |v| v.sessions.push(session(8, false)),
            |v| v.child_session_id_known = false,
            |v| v.child_session_id = Some(8),
            |v| v.sessions[1].belongs_to_console_account = None,
            |v| v.sessions[0].belongs_to_console_account = Some(false),
            |v| v.sessions[1].connection_status = ConnectionStatus::Disconnected,
            |v| v.sessions[0].protocol_type = Some(2),
        ];
        for change in changes {
            let mut changed = snapshot.clone();
            change(&mut changed);
            assert!(verify_pair(&changed, pair).is_err());
        }
    }

    #[test]
    fn a_matching_account_needs_a_new_logon_during_this_attempt() {
        let parent = Login {
            session: 1,
            time: 40,
            sid: "account".into(),
            luid: 8,
        };
        let child = Login {
            session: 7,
            time: 120,
            sid: "account".into(),
            luid: 11,
        };
        assert!(validate_logins(&parent, &child, 100, 120).is_ok());
        for time in [-1, 0, 20, 100, 121] {
            assert!(
                validate_logins(
                    &parent,
                    &Login {
                        time,
                        ..child.clone()
                    },
                    100,
                    120
                )
                .is_err()
            );
        }
        for other in [
            Login {
                session: 1,
                ..child.clone()
            },
            Login {
                luid: 0,
                ..child.clone()
            },
            Login {
                luid: 8,
                ..child.clone()
            },
            Login {
                sid: "other".into(),
                ..child.clone()
            },
        ] {
            assert!(validate_logins(&parent, &other, 100, 120).is_err());
        }
        assert!(validate_logins(&parent, &child, 39, 120).is_err());
    }
}
