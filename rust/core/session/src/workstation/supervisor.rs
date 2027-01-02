//! Private, same-machine lifecycle of a console owner and a child worker.
//!
//! The transport must authenticate both peers with OS handles before using
//! this protocol. A request cannot supply a command line or executable path.
//! Neither endpoint transports credentials, input, user content or permissions.

use super::{
    SessionEvidence, SessionIdentity,
    child::{ChildDesktop, ChildSessions},
    presentation::{
        Surface,
        bridge::{self, AccessUnit, ApprovalScope, Binding, Port, Reserved, Selection},
        feed::{Feed, WindowSource},
    },
    provider::ProviderError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsString;

pub mod approved;
pub mod beside;
pub mod confirmation;
mod endpoint;
pub mod extras;
pub mod handshake;
mod launch;
mod provision;
mod refusal;
pub mod rpc;
pub mod standing;
pub use endpoint::{Endpoint, HelperPlatform, WorkerHandler};
pub use launch::{LaunchBackend, LaunchQueue, LaunchReply, LaunchRequest, LaunchTicket};
use provision::Approvals;
pub use provision::{ApprovalKey, Provision};
pub use refusal::{Asking, InputStop, Refusal, RefusalReason, RefusalStep};

/// Whether `refusal` came from the PC's virtual speakers stirring on first use
/// (or a late sound readback), so a fresh automatic session may pass.
pub fn sound_changed(refusal: Refusal) -> bool {
    refusal.can_pass_next_time()
}

/// How long devices and default roles must remain unchanged before a second
/// desktop check treats the PC's sound as still.
pub const SOUND_STILL: std::time::Duration = std::time::Duration::from_secs(3);
/// Hard upper bound on waiting for the PC's sound to settle so a PC whose
/// sound keeps changing is never blocked.
pub const SOUND_SETTLE_MAX: std::time::Duration = std::time::Duration::from_secs(20);
/// Interval between sound stability samples while waiting.
pub const SOUND_SETTLE_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// Result of waiting for the PC's sound devices and defaults to rest before a
/// second desktop check (and before Windows asks for the password).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSettle {
    /// Devices and default roles stayed unchanged for the full quiet window.
    Still,
    /// Sound kept changing or remained busy until the cap; proceed as today.
    TimedOut,
    /// The check was cancelled or the host is stopping.
    Stopped,
}

/// Waits until `sample` returns the same `Some(snapshot)` continuously for
/// `quiet` while `live()` stays true, bounded by `max_wait` starting at
/// `started`. `sample` returns `None` while a driver installation or audio
/// restore is still in flight or when reading devices fails transiently.
#[allow(
    clippy::too_many_arguments,
    reason = "injectable clock, sleep, liveness and sound-state seams for zero-sleep tests"
)]
pub fn wait_until_sound_still<S: PartialEq>(
    started: std::time::Instant,
    quiet: std::time::Duration,
    max_wait: std::time::Duration,
    poll: std::time::Duration,
    mut now: impl FnMut() -> std::time::Instant,
    mut sleep: impl FnMut(std::time::Duration),
    mut live: impl FnMut() -> bool,
    mut sample: impl FnMut() -> Option<S>,
) -> SoundSettle {
    let mut last: Option<S> = None;
    let mut quiet_since: Option<std::time::Instant> = None;
    loop {
        if !live() {
            return SoundSettle::Stopped;
        }
        let t = now();
        match sample() {
            Some(current) => {
                if last.as_ref() == Some(&current) {
                    let since = *quiet_since.get_or_insert(t);
                    if t.saturating_duration_since(since) >= quiet {
                        return SoundSettle::Still;
                    }
                } else {
                    last = Some(current);
                    quiet_since = Some(t);
                }
            }
            None => {
                last = None;
                quiet_since = None;
            }
        }
        let elapsed = t.saturating_duration_since(started);
        if elapsed >= max_wait {
            return SoundSettle::TimedOut;
        }
        let remaining_cap = max_wait.saturating_sub(elapsed);
        let step = match quiet_since {
            Some(since) => {
                let remaining_quiet = quiet.saturating_sub(t.saturating_duration_since(since));
                poll.min(remaining_cap).min(remaining_quiet)
            }
            None => poll.min(remaining_cap),
        };
        if step.is_zero() {
            if quiet_since.is_some_and(|since| t.saturating_duration_since(since) >= quiet) {
                return SoundSettle::Still;
            }
            return SoundSettle::TimedOut;
        }
        sleep(step);
    }
}
pub use rubylight_native_api::workspace::{Application, MAX_APPLICATIONS};

type Result<T> = std::result::Result<T, ProviderError>;

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(ProviderError::Unavailable)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Owner,
    Worker,
}

pub struct HelperArgs {
    pub role: Role,
    pub host: u32,
    pub pipe: String,
}

pub fn valid_pipe_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, ch)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
        && id.bytes().any(|b| b != b'-' && b != b'0')
}

impl HelperArgs {
    /// Called before normal host dispatch. A malformed or combined helper
    /// invocation must never run the host, even if another option comes first.
    pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let args: Vec<_> = args.collect();
        if !args
            .iter()
            .any(|arg| arg.to_string_lossy().starts_with("--workstation-"))
        {
            return Ok(None);
        }
        let [flag, host, pipe] = args.as_slice() else {
            return Err(ProviderError::Unavailable);
        };
        let role = match flag.to_str() {
            Some("--workstation-owner") => Role::Owner,
            Some("--workstation-worker") => Role::Worker,
            _ => return Err(ProviderError::Unavailable),
        };
        let host = host.to_str().ok_or(ProviderError::Unavailable)?;
        require(host.bytes().all(|b| b.is_ascii_digit()))?;
        let host = host.parse().map_err(|_| ProviderError::Unavailable)?;
        let pipe = pipe.to_str().ok_or(ProviderError::Unavailable)?;
        require(!matches!(host, 0 | u32::MAX) && valid_pipe_id(pipe))?;
        Ok(Some(Self {
            role,
            host,
            pipe: pipe.to_owned(),
        }))
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "snake_case")]
pub enum Command {
    Open {
        parent: u32,
        prompt: bool,
    },
    Enter {
        parent: u32,
        child: u32,
    },
    Pin {
        pid: u32,
        created: u64,
    },
    ProvisionApplication {
        approval: Box<Provision>,
    },
    WithdrawApplication {
        key: ApprovalKey,
    },
    ApplicationLaunch {
        request: LaunchRequest,
    },
    SelectVideo {
        application: Application,
        scope: ApprovalScope,
    },
    BindVideo {
        pipe: [u8; 16],
        selection: Selection,
    },
    Check {},
    Stop {},
    End {},
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, tag = "status", rename_all = "snake_case")]
pub enum Status {
    Connected {
        child: u32,
    },
    Ready {},
    Pinned {
        logon: u64,
    },
    Provisioned {
        key: ApprovalKey,
    },
    /// Windows does not let the worker open this one program. It holds nothing
    /// of it and goes on; the number is why.
    Unopened {
        key: ApprovalKey,
        error: Option<i32>,
    },
    Withdrawn {
        key: ApprovalKey,
    },
    ApplicationLaunch {
        reply: LaunchReply,
    },
    VideoSelected {
        application: Application,
        selection: Selection,
    },
    VideoBound {},
    VideoMissing {},
    Checked {},
    Stopped {},
    Ended {},
    Refused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Refusal>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    generation: u64,
    sequence: u64,
    command: Command,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    generation: u64,
    sequence: u64,
    status: Status,
}

impl Reply {
    pub fn is_refused(&self) -> bool {
        matches!(self.status, Status::Refused { .. })
    }

    pub fn refusal(&self) -> Option<Refusal> {
        match self.status {
            Status::Refused { reason } => reason,
            _ => None,
        }
    }
}

/// What a helper sends while an [`Command::Open`] still waits for the person at the PC. The
/// answer itself stays a [`Reply`].
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub asking: Asking,
}

impl Request {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn command(&self) -> Command {
        self.command.clone()
    }
}

#[derive(Clone, Copy)]
enum Phase {
    New,
    Connected,
    Bound,
    Fenced,
    Finished,
}

// Validate status on both sides. A reply for another operation must not
// complete the current one or leave the channel available for another End.
fn phase_after(generation: u64, command: Command, status: Status) -> Result<Phase> {
    use Command::*;
    Ok(match (command, status) {
        (Open { parent, .. }, Status::Connected { child }) => {
            ChildSessions { parent, child }.validate()?;
            Phase::Connected
        }
        (Enter { .. }, Status::Ready {}) | (Check {}, Status::Checked {}) => Phase::Bound,
        (Pin { .. }, Status::Pinned { logon }) if logon != 0 => Phase::Bound,
        (
            ProvisionApplication { approval },
            Status::Provisioned { key } | Status::Unopened { key, .. },
        ) if approval.key == key => Phase::Bound,
        (WithdrawApplication { key }, Status::Withdrawn { key: echo }) if key == echo => {
            Phase::Bound
        }
        (ApplicationLaunch { request }, Status::ApplicationLaunch { reply })
            if request.accepts(generation, reply) =>
        {
            Phase::Bound
        }
        (
            SelectVideo { application, scope },
            Status::VideoSelected {
                application: echoed,
                selection,
            },
        ) if application == echoed
            && selection.application_id() == Some(application.id)
            && selection.matches(generation, scope) =>
        {
            Phase::Bound
        }
        (SelectVideo { .. }, Status::VideoMissing {})
        | (BindVideo { .. }, Status::VideoBound {} | Status::VideoMissing {}) => Phase::Bound,
        (Stop {}, Status::Stopped {}) | (End {}, Status::Ended {}) => Phase::Finished,
        (_, Status::Refused { .. }) => Phase::Fenced,
        _ => return Err(ProviderError::Unavailable),
    })
}

/// One lifetime per authenticated pipe. Only explicit cleanup remains
/// possible after a refusal. A framing error terminates the conversation.
pub struct Responder {
    role: Role,
    phase: Phase,
    generation: Option<u64>,
    sequence: u64,
}

impl Responder {
    pub fn new(role: Role) -> Self {
        Self {
            role,
            phase: Phase::New,
            generation: None,
            sequence: 0,
        }
    }

    pub fn finished(&self) -> bool {
        matches!(self.phase, Phase::Finished)
    }

    pub fn answer(
        &mut self,
        request: Request,
        run: impl FnOnce(u64, Command) -> Result<Status>,
    ) -> Result<Reply> {
        use Command::*;
        let phase = std::mem::replace(&mut self.phase, Phase::Finished);
        let Request {
            generation,
            sequence,
            command,
        } = request;
        require(
            generation != 0
                && self.generation.is_none_or(|g| g == generation)
                && self.sequence.checked_add(1) == Some(sequence),
        )?;
        match (self.role, phase, &command) {
            (Role::Owner, Phase::New, Open { parent, .. }) => {
                require(!matches!(*parent, 0 | u32::MAX))?
            }
            (Role::Worker, Phase::New, Enter { parent, child }) => ChildSessions {
                parent: *parent,
                child: *child,
            }
            .validate()?,
            (Role::Owner, Phase::Connected, Pin { pid, created }) => {
                require(!matches!(*pid, 0 | u32::MAX) && *created != 0)?
            }
            (_, Phase::Bound, Check {}) => (),
            (Role::Worker, Phase::Bound, ProvisionApplication { approval }) => {
                approval.validate()?
            }
            (Role::Worker, Phase::Bound, WithdrawApplication { key }) => key.validate()?,
            (Role::Worker, Phase::Bound, ApplicationLaunch { request }) => {
                request.validate(generation)?
            }
            (Role::Worker, Phase::Bound, SelectVideo { application, scope }) => {
                require(application.id != 0 && application.reopen != Some(0) && scope.valid())?;
            }
            (Role::Worker, Phase::Bound, BindVideo { pipe, selection }) => {
                Binding::new(generation, *selection, *pipe)?;
            }
            (Role::Owner, Phase::Connected | Phase::Bound | Phase::Fenced, End {})
            | (Role::Worker, Phase::Bound | Phase::Fenced, Stop {}) => (),
            _ => return Err(ProviderError::Unavailable),
        }
        self.generation = Some(generation);
        self.sequence = sequence;
        let status = match run(generation, command.clone()) {
            Ok(status) => status,
            Err(err) => Status::Refused {
                reason: Refusal::from_error(&err),
            },
        };
        self.phase = phase_after(generation, command, status)?;
        Ok(Reply {
            generation,
            sequence,
            status,
        })
    }
}

/// A separate data pipe for a pinned helper. Both ends authenticate before
/// exchanging media. The control pipe keeps its existing bounds and lifetime.
pub trait VideoLauncher: Launcher {
    type Media: Port + Send + 'static;
    fn prepare_media(&self, worker: &Self::Handle) -> Result<(Self::Media, String)>;
    fn verify_media(&self, worker: &Self::Handle, media: &Self::Media) -> Result<()>;
}

/// A job-pinned helper on a private OS-authenticated channel.
pub trait Channel {
    fn exchange(&mut self, request: Request) -> Result<Reply>;
    /// Wait for this exact helper. A worker that doesn't leave is ended, but
    /// no program that it started for the user. An unacknowledged desktop
    /// sign-out is never inferred.
    fn reap(&mut self) -> Result<()>;
    /// End a desktop owner that nothing can be asked of any more. Signs nobody out.
    fn stop(&mut self);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WorkerStamp {
    pub pid: u32,
    pub created: u64,
    pub logon: u64,
}

/// Local catalog scope only. The launcher derives it from the canonical
/// account identity it just verified at both OS sessions. Neither a SID nor
/// this key travels over either helper pipe. Every login must still establish
/// its own worker, generation, isolation, grants and attachment.
#[derive(PartialEq, Eq)]
pub struct AccountKey {
    digest: String,
    provider: &'static str,
    desktop: &'static str,
}

impl AccountKey {
    pub fn matches(&self, account: &str) -> bool {
        self.digest == account
    }
    pub fn from_verified_pair(console: &str, worker: &str) -> Result<Self> {
        require(!console.trim().is_empty() && console == worker)?;
        Ok(Self::derive(
            b"Rubylight.Workstation.WindowsAccount.v1\0",
            console.as_bytes(),
            "native child session",
            r"WinSta0\Default",
        ))
    }
    /// Both IDs are read by the supervisor in the host's user namespace.
    /// A UID from inside the child's user namespace is not account evidence.
    pub fn from_unix_pair(console: u32, worker: u32) -> Result<Self> {
        require(console == worker && !matches!(console, 0 | u32::MAX))?;
        Ok(Self::derive(
            b"Rubylight.Workstation.UnixAccount.v1\0",
            &console.to_be_bytes(),
            "Linux private session",
            "X11",
        ))
    }
    fn derive(
        namespace: &[u8],
        account: &[u8],
        provider: &'static str,
        desktop: &'static str,
    ) -> Self {
        let mut digest = Sha256::new();
        digest.update(namespace);
        digest.update(account);
        Self {
            digest: hex::encode(digest.finalize()),
            provider,
            desktop,
        }
    }
    /// Reconstruct the session identity only from the verified pair and the
    /// launcher-owned process stamp. No service request supplies this data.
    pub fn evidence(self, pair: ChildSessions, stamp: WorkerStamp) -> Result<SessionEvidence> {
        let ChildSessions { parent, child } = pair;
        let WorkerStamp {
            pid,
            created,
            logon,
        } = stamp;
        let account = self.digest;
        let evidence = SessionEvidence {
            target: SessionIdentity {
                provider: self.provider.into(),
                session_id: child,
                account: account.clone(),
                logon_id: logon,
                desktop: self.desktop.into(),
                worker_pid: pid,
                worker_created: created,
            },
            console_session_id: parent,
            console_account: account,
            console_active: true,
            target_active: true,
        };
        evidence.verify().map_err(|_| ProviderError::Unavailable)?;
        Ok(evidence)
    }
    fn matches_session(&self, session: &SessionIdentity) -> bool {
        self.matches(&session.account)
            && self.provider == session.provider
            && self.desktop == session.desktop
    }
}

/// Implemented by the installed host. Launches are fixed-purpose. The
/// implementation must independently validate the OS session pair, worker
/// stamp and parent login, including before and after each live recheck.
pub trait Launcher {
    type Handle: Channel;
    /// Asked for right before Windows opens the session. Dropped once its first program has the
    /// desktop, or when nothing came of it.
    fn opening(&self) -> Option<Box<dyn std::any::Any>> {
        None
    }
    fn owner(&mut self) -> Result<(Self::Handle, u32)>;
    fn worker(
        &mut self,
        owner: &Self::Handle,
        pair: ChildSessions,
    ) -> Result<(Self::Handle, WorkerStamp)>;
    fn verify(
        &self,
        owner: &Self::Handle,
        worker: &Self::Handle,
        pair: ChildSessions,
        stamp: WorkerStamp,
    ) -> Result<AccountKey>;
    /// Windows' own answer that nothing of the session is left. Only looks, for a while if
    /// `patient`, as Windows needs a moment after a sign-out.
    fn verify_closed(&self, owner: &Self::Handle, patient: bool) -> Result<()>;

    /// Local pins only. An empty registry grants no launch authority.
    fn application_ids(&self) -> Vec<u64> {
        Vec::new()
    }
    /// `None`: the program can't be opened in this session. The others go on.
    fn provision(&self, _worker: &Self::Handle, _id: u64) -> Result<Option<Provision>> {
        Err(ProviderError::Unavailable)
    }
    /// The approved programs this session goes on without.
    fn left_out(&mut self, _ids: &[u64]) {}
    /// What this session may go on without. `None`: nothing, as for a background game.
    fn extras(&self) -> Option<&extras::Extras> {
        None
    }
    fn forget_application(&mut self, _id: u64) {}
    /// Asked before the worker prepares an approved program. `false` holds this one start back
    /// and changes nothing else. It never replaces a proof of the worker.
    fn may_start(&mut self, _id: u64, _device: &str) -> bool {
        true
    }
    /// The worker let the program run.
    fn has_started(&mut self, _id: u64) {}
    /// Retire the worker's approvals. A launcher with separate persistent
    /// local policy can provision fresh pins at the next sign-in.
    fn finish_applications(&mut self) {
        for id in self.application_ids() {
            self.forget_application(id);
        }
    }
}

struct Link<H> {
    handle: H,
    generation: u64,
    sequence: u64,
    lost: bool,
    acknowledged: bool,
}

impl<H: Channel> Link<H> {
    fn new(handle: H, generation: u64) -> Self {
        Self {
            handle,
            generation,
            sequence: 0,
            lost: false,
            acknowledged: false,
        }
    }

    fn call(&mut self, command: Command) -> Result<Status> {
        require(!self.lost && !self.acknowledged)?;
        self.lost = true;
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(ProviderError::Unavailable)?;
        let reply = self.handle.exchange(Request {
            generation: self.generation,
            sequence: self.sequence,
            command: command.clone(),
        })?;
        require(reply.sequence == self.sequence && reply.generation == self.generation)?;
        phase_after(self.generation, command, reply.status)?;
        self.lost = false;
        if let Status::Refused { reason } = reply.status {
            return Err(reason.map_or(ProviderError::Unavailable, Refusal::into_error));
        }
        Ok(reply.status)
    }

    fn finish(&mut self, role: Role) -> Result<()> {
        if !self.acknowledged {
            match role {
                Role::Owner => require(self.call(Command::End {})? == Status::Ended {})?,
                Role::Worker => {
                    // A worker has no sign-out authority. Even a broken pipe
                    // must allow bounded teardown of this job before End.
                    // A failed owner pin leaves an inert, unentered worker.
                    // Reap only our own job without sending it any command.
                    if self.sequence != 0 {
                        let _ = self.call(Command::Stop {});
                    }
                }
            }
            self.acknowledged = true;
        }
        self.handle.reap()
    }
}

/// Retains both helpers across Nightjar detach. Dropping this value releases
/// the jobs but never sends End. Only explicit shutdown or startup rollback
/// requests sign-out. No session proof can grant a media or input capability.
pub struct SupervisedDesktop<L: Launcher> {
    launcher: L,
    /// Let Windows ask for the password. Else it signs in by itself or not at all.
    prompt: bool,
    /// Whether the last opening asked Windows for the password. A retry after a
    /// prompted opening must never proceed silently without a password.
    prompted: bool,
    /// The check opened this session and left it open, see [`Self::keep`].
    kept: bool,
    /// An End of this generation failed before.
    end_failed: bool,
    /// What the owner gave as its reason when it was asked to end this generation.
    last_word: Option<Refusal>,
    /// The one repeat of a check for speakers that stirred is used up, see
    /// [`Self::opens_once_more`].
    repeated: bool,
    /// The next session is the check's next try, and keeps what the last one gave up.
    goes_on: bool,
    generation: u64,
    owner: Option<Link<L::Handle>>,
    worker: Option<Link<L::Handle>>,
    evidence: Option<SessionEvidence>,
    pending_launch: Option<LaunchTicket>,
    approvals: Approvals,
    unopened: Vec<u64>,
}

impl<L: Launcher> SupervisedDesktop<L> {
    pub fn new(launcher: L, prompt: bool) -> Self {
        Self {
            launcher,
            prompt,
            prompted: false,
            kept: false,
            end_failed: false,
            last_word: None,
            repeated: false,
            goes_on: false,
            generation: 0,
            owner: None,
            worker: None,
            evidence: None,
            pending_launch: None,
            approvals: Approvals::default(),
            unopened: Vec::new(),
        }
    }

    /// What the desktop or its owner gave as the reason for `error`.
    pub fn refusal(&self, error: &ProviderError) -> Option<Refusal> {
        Refusal::from_error(error).or(self.last_word)
    }

    /// Whether the last opening asked Windows for the password.
    pub fn prompted(&self) -> bool {
        self.prompted
    }

    /// For a check that opens a session only to end it, once Windows has confirmed that end:
    /// whether `error` came from sound or the microphone alone, so that one more session may
    /// pass. True once for speakers that stirred, and once for each extra that the next session
    /// goes without. The owner disconnects at once and signs out before it answers, so its reason
    /// can come with the End alone. Never retries silently after a password prompt.
    pub fn opens_once_more(&mut self, error: &ProviderError) -> bool {
        let Some(why) = self.refusal(error) else {
            return false;
        };
        if self.prompted {
            if why.can_pass_next_time() {
                tracing::warn!(
                    step = why.step.map(RefusalStep::code),
                    status = why.status,
                    again = false,
                    "the PC's sound changed during the check of Work"
                );
            }
            return false;
        }
        // A sound device that changed while the session was open counts too: the next opening
        // looks at it anew, and goes without sound if it has to.
        let stirred = why.can_pass_next_time() && !std::mem::replace(&mut self.repeated, true);
        let extra = |extras: &extras::Extras| extras.go_without(why);
        let again = stirred || self.launcher.extras().is_some_and(extra);
        if !again && !why.can_pass_next_time() {
            return false;
        }
        self.goes_on = again;
        tracing::warn!(
            step = why.step.map(RefusalStep::code),
            status = why.status,
            again,
            "the PC's sound changed during the check of Work"
        );
        again
    }

    /// The next [`connect`](ChildDesktop::connect) gets the session that is open now, instead of a
    /// new one: somebody typed the Windows password for it, and would have to once more. Every
    /// later session opens without a question, and without the applications in `unopened`.
    pub fn keep(&mut self, unopened: &[u64]) {
        self.kept = true;
        for &id in unopened {
            self.launcher.forget_application(id);
        }
    }

    /// The approved programs that the newest session goes on without.
    pub fn unopened_applications(&self) -> &[u64] {
        &self.unopened
    }

    /// Requires both the limited worker's local desktop observation and the
    /// console owner's independent process/token check on every use.
    pub fn session_evidence(&mut self, generation: u64) -> Result<SessionEvidence> {
        require(generation != 0 && generation == self.generation)?;
        let evidence = self.evidence.take().ok_or(ProviderError::Unavailable)?;
        let pair = ChildSessions {
            parent: evidence.console_session_id,
            child: evidence.target.session_id,
        };
        let stamp = Self::worker_stamp(&evidence);
        require(
            self.check_pair(pair, stamp)?
                .matches_session(&evidence.target),
        )?;
        self.evidence = Some(evidence.clone());
        Ok(evidence)
    }

    /// One try to open the session with what the launcher gives it now.
    fn open(&mut self, generation: u64) -> Result<ChildSessions> {
        self.generation = generation;
        self.prompted = false;
        self.end_failed = false;
        self.last_word = None;
        let (handle, parent) = self.launcher.owner()?;
        require(!matches!(parent, 0 | u32::MAX))?;
        let owner = self.owner.insert(Link::new(handle, generation));
        // Windows says "connected" before it has made the session's display.
        let opening = self.launcher.opening();
        // The local press authorizes one question; record it so a later sound
        // failure never triggers a silent retry without a password.
        let prompt = std::mem::take(&mut self.prompt);
        self.prompted = prompt;
        let Status::Connected { child } = owner.call(Command::Open { parent, prompt })? else {
            return Err(ProviderError::Unavailable);
        };
        let pair = ChildSessions { parent, child };
        pair.validate()?;
        let (handle, stamp) = self.launcher.worker(&owner.handle, pair)?;
        let worker = self.worker.insert(Link::new(handle, generation));
        let WorkerStamp {
            pid,
            created,
            logon,
        } = stamp;
        require(!matches!(pid, 0 | u32::MAX) && created != 0 && logon != 0)?;
        // Establish the independent desktop owner's pin before the worker
        // may initialize routes, including during delayed desktop startup.
        require(owner.call(Command::Pin { pid, created })? == Status::Pinned { logon })?;
        require(worker.call(Command::Enter { parent, child })? == Status::Ready {})?;
        drop(opening);
        let verified = self.check_pair(pair, stamp)?;
        self.provision_applications(pair, stamp, &verified)?;
        let evidence = verified.evidence(pair, stamp)?;
        self.evidence = Some(evidence);
        Ok(pair)
    }

    fn worker_stamp(evidence: &SessionEvidence) -> WorkerStamp {
        WorkerStamp {
            pid: evidence.target.worker_pid,
            created: evidence.target.worker_created,
            logon: evidence.target.logon_id,
        }
    }

    fn check_helpers(owner: &mut Link<L::Handle>, worker: &mut Link<L::Handle>) -> Result<()> {
        require(worker.call(Command::Check {})? == Status::Checked {})?;
        require(owner.call(Command::Check {})? == Status::Checked {})
    }

    fn check_pair(&mut self, pair: ChildSessions, stamp: WorkerStamp) -> Result<AccountKey> {
        let owner = self.owner.as_mut().ok_or(ProviderError::Unavailable)?;
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        let before = self
            .launcher
            .verify(&owner.handle, &worker.handle, pair, stamp)?;
        Self::check_helpers(owner, worker)?;
        let after = self
            .launcher
            .verify(&owner.handle, &worker.handle, pair, stamp)?;
        require(before == after)?;
        Ok(after)
    }
}

impl<L: VideoLauncher> SupervisedDesktop<L> {
    pub(super) fn application_launch(
        &mut self,
        surface: &Surface,
        request: LaunchRequest,
        still_allowed: impl FnOnce() -> bool,
    ) -> Result<LaunchReply> {
        let provider = &surface.provider;
        request.validate(provider.generation)?;
        require(request.scope() == ApprovalScope::for_surface(surface))?;
        require(self.session_evidence(provider.generation)?.target == provider.identity)?;
        if let LaunchRequest::Start { ticket } | LaunchRequest::Cancel { ticket } = request {
            require(self.pending_launch == Some(ticket))?;
        }
        if self.approvals.current(request.application_id()).is_none() {
            return Ok(LaunchReply::Unavailable {});
        }
        if !still_allowed() {
            if let LaunchRequest::Start { ticket } = request {
                self.cancel_application(provider.generation)?;
                return Ok(LaunchReply::Cancelled { ticket });
            }
            return Ok(LaunchReply::Unavailable {});
        }
        if matches!(request, LaunchRequest::Prepare { .. })
            && !self
                .launcher
                .may_start(request.application_id(), surface.controller_device())
        {
            return Ok(LaunchReply::Unavailable {});
        }
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        let status = worker.call(Command::ApplicationLaunch { request })?;
        if let Status::ApplicationLaunch { reply } = status {
            match (request, reply) {
                (_, LaunchReply::Prepared { ticket }) => self.pending_launch = Some(ticket),
                (LaunchRequest::Start { ticket } | LaunchRequest::Cancel { ticket }, _)
                    if self.pending_launch == Some(ticket) =>
                {
                    self.pending_launch = None
                }
                _ => {}
            }
            if matches!(reply, LaunchReply::Started { .. }) {
                self.launcher.has_started(request.application_id());
            }
        }
        require(self.session_evidence(provider.generation)?.target == provider.identity)?;
        match status {
            Status::ApplicationLaunch { reply } => Ok(reply),
            _ => Err(ProviderError::Unavailable),
        }
    }

    /// Ask the pinned worker for an already-approved app instance. No
    /// process identity, title or handle crosses the helper boundary.
    pub(super) fn select_video(
        &mut self,
        surface: &Surface,
        application: Application,
    ) -> Result<Selection> {
        require(application.id != 0 && application.reopen != Some(0))?;
        let provider = &surface.provider;
        require(self.session_evidence(provider.generation)?.target == provider.identity)?;
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        let reply = worker.call(Command::SelectVideo {
            application,
            scope: ApprovalScope::for_surface(surface),
        })?;
        require(self.session_evidence(provider.generation)?.target == provider.identity)?;
        match reply {
            Status::VideoSelected { selection, .. } => Ok(selection),
            _ => Err(ProviderError::Unavailable),
        }
    }

    /// Mint a fresh pipe only for a surface authorized on this exact worker.
    /// Failure drops the pipe. A new selection cannot inherit its frame queue.
    pub(super) fn video(
        &mut self,
        lease: Reserved,
        selection: Selection,
        surface: Surface,
    ) -> Result<Feed<impl WindowSource<Encoded = AccessUnit> + use<L>>> {
        let provider = surface.provider.clone();
        let generation = provider.generation;
        require(selection.accepts(&surface))?;
        require(self.session_evidence(generation)?.target == provider.identity)?;
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        let (media, id) = self.launcher.prepare_media(&worker.handle)?;
        require(valid_pipe_id(&id))?;
        let pipe = uuid::Uuid::parse_str(&id)
            .map_err(|_| ProviderError::Unavailable)?
            .into_bytes();
        let binding = Binding::new(generation, selection, pipe)?;
        require(worker.call(Command::BindVideo { pipe, selection })? == Status::VideoBound {})?;
        self.launcher.verify_media(&worker.handle, &media)?;
        require(self.session_evidence(generation)?.target == provider.identity)?;
        bridge::connect(lease, media, binding, &provider, surface)
    }
}

impl<L: Launcher> ChildDesktop for SupervisedDesktop<L> {
    fn cancel_application(&mut self, generation: u64) -> Result<()> {
        let Some(ticket) = self.pending_launch else {
            return Ok(());
        };
        require(generation == self.generation)?;
        self.pending_launch = None;
        // The helper may already have expired this ticket. Neither response
        // can start an app. A lost pipe still has the independent deadline.
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        worker.call(Command::ApplicationLaunch {
            request: LaunchRequest::Cancel { ticket },
        })?;
        Ok(())
    }

    fn end_worker(&mut self, generation: u64) -> Result<()> {
        require(generation != 0 && generation == self.generation)?;
        self.evidence = None;
        self.pending_launch = None;
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        // It answers nothing, so nothing is sent to it any more.
        worker.acknowledged = true;
        worker.handle.reap()
    }

    fn connect(&mut self, generation: u64) -> Result<ChildSessions> {
        if std::mem::take(&mut self.kept) {
            return self.recheck(generation);
        }
        require(generation > self.generation && self.owner.is_none() && self.worker.is_none())?;
        if !std::mem::take(&mut self.goes_on)
            && let Some(extras) = self.launcher.extras()
        {
            extras.begin();
        }
        let mut repeated = false;
        loop {
            let error = match self.open(generation) {
                Ok(pair) => return Ok(pair),
                Err(error) => error,
            };
            // Nothing opens beside a session that Windows still shows, and a
            // prompted opening never retries silently without a password.
            if self.prompted
                || self.launcher.extras().is_none()
                || !extras::may_name_an_extra(&error)
                || self.end(generation).is_err()
            {
                return Err(error);
            }
            let why = Refusal::from_error(&error).or(self.last_word);
            let stirred = why.is_some_and(Refusal::can_pass_next_time) && !repeated;
            if stirred {
                // The speakers may hold still the next time, so the sound gets one more try.
                repeated = true;
            } else if !why.is_some_and(|why| {
                self.launcher
                    .extras()
                    .is_some_and(|extras| extras.go_without(why))
            }) {
                return Err(error);
            }
        }
    }

    fn recheck(&mut self, generation: u64) -> Result<ChildSessions> {
        let evidence = self.session_evidence(generation)?;
        Ok(ChildSessions {
            parent: evidence.console_session_id,
            child: evidence.target.session_id,
        })
    }

    fn pinned_worker(&self, generation: u64) -> Result<Option<SessionEvidence>> {
        require(generation != 0 && generation == self.generation)?;
        self.evidence
            .clone()
            .map(Some)
            .ok_or(ProviderError::Unavailable)
    }

    fn with_checked_worker<T>(
        &mut self,
        generation: u64,
        pair: ChildSessions,
        run: impl FnOnce(Option<&SessionEvidence>) -> Result<T>,
    ) -> Result<T> {
        require(generation != 0 && generation == self.generation)?;
        // A single SYSTEM bracket covers both sets of helper checks and this
        // one operation. Keep the pin unavailable until every check succeeds.
        // Standalone session_evidence still has its own complete bracket.
        let evidence = self.evidence.take().ok_or(ProviderError::Unavailable)?;
        require(
            pair.parent == evidence.console_session_id && pair.child == evidence.target.session_id,
        )?;
        let stamp = Self::worker_stamp(&evidence);
        let owner = self.owner.as_mut().ok_or(ProviderError::Unavailable)?;
        let worker = self.worker.as_mut().ok_or(ProviderError::Unavailable)?;
        let before = self
            .launcher
            .verify(&owner.handle, &worker.handle, pair, stamp)?;
        require(before.matches_session(&evidence.target))?;
        Self::check_helpers(owner, worker)?;
        let result = run(Some(&evidence));
        Self::check_helpers(owner, worker)?;
        require(
            self.launcher
                .verify(&owner.handle, &worker.handle, pair, stamp)?
                == before,
        )?;
        self.evidence = Some(evidence);
        result
    }

    fn end(&mut self, generation: u64) -> Result<()> {
        require(generation != 0 && generation == self.generation)?;
        self.evidence = None;
        self.kept = false;
        // The authority and encoder settings are for one worker lifetime.
        // Leave no pins for a later sign-in, even on failed initialization.
        self.launcher.finish_applications();
        self.approvals = Approvals::default();
        self.pending_launch = None;
        if let Some(worker) = &mut self.worker {
            worker.finish(Role::Worker)?;
            self.worker = None;
        }
        if let Some(owner) = &mut self.owner {
            let ended = owner.finish(Role::Owner);
            if let Err(error) = &ended {
                self.last_word = Refusal::from_error(error).or(self.last_word);
            }
            if ended.is_err() && (owner.lost || owner.acknowledged) {
                // End is never replayed: the channel can't be recovered, or the sign-out is
                // confirmed and only the helper itself does not leave.
                owner.handle.stop();
            }
            // An unnamed refusal from a live helper can mean WTS has yet
            // to disconnect. Give that helper time to continue the verified
            // close. A final refusal (e.g. audio failure) or lost reply
            // still gets one full wait for Windows to finish on its own.
            let final_answer = owner.lost || owner.acknowledged || self.last_word.is_some();
            let patient = ended.is_ok() || (!self.end_failed && final_answer);
            if let Err(open) = self.launcher.verify_closed(&owner.handle, patient) {
                self.end_failed = true;
                return Err(ended.err().unwrap_or(open));
            }
            self.owner = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
