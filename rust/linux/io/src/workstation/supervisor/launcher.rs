//! Host side of the private desktop. Bind kernel credentials, the actual
//! session leader, both pidfds and the login before enabling the worker.
use super::{
    card::{Report, Trouble},
    sandbox::{Login, Peer, Sandbox},
    service::{Client, WorkerLink},
    *,
};
use butterpollo_session::workstation::{
    SessionEvidence,
    provider::ProviderSession,
    supervisor::{Command, MAX_APPLICATIONS, Provision, extras::Extras},
};
use std::{
    os::fd::AsFd,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) struct Private {
    link: WorkerLink,
    apps: Vec<ApprovedApplication>,
    extras: Extras,
    needs_one: bool,
    /// The processor encodes this desktop, whatever the settings say: the graphics card can't.
    without_card: bool,
}

/// Both channels refer to the same independently started session. The
/// owner outlives the worker and any one presentation or attachment.
pub(super) struct Session {
    login: Login,
    pub(super) sandbox: Sandbox,
    owner: Peer,
    worker: OnceLock<Peer>,
    pair: ChildSessions,
    generation: AtomicU64,
    pub lost: AtomicBool,
    pub(super) report: Option<Report>,
}

pub(super) struct Handle {
    session: Arc<Session>,
    pipe: WorkstationMedia,
    role: Role,
}
enum Role {
    Owner(Mutex<Option<WorkstationMedia>>),
    Worker {
        _client: Arc<Client>,
        image: Mutex<Option<ApprovedExecutable>>,
        video: Mutex<Option<([u8; 16], WorkstationMedia)>>,
    },
}

impl Session {
    fn peer(&self) -> Result<&Peer> {
        self.worker.get().context("missing Work helper")
    }
    pub fn live(&self) -> Result<()> {
        ensure!(
            !self.lost.load(Ordering::Acquire)
                && !crate::process::console_moved_on()
                && self.owner.alive()
                && self.peer()?.alive(),
            "Work session ended"
        );
        Ok(())
    }
    fn stamp(&self) -> Result<WorkerStamp> {
        let w = self.peer()?;
        Ok(WorkerStamp {
            pid: w.pid,
            created: w.created,
            logon: w.logon,
        })
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    /// The worker and owner pins are immutable once the link is published.
    /// Check both pidfds and the same login around each service exchange.
    pub fn recheck(&self, generation: u64, watched: bool) -> Result<()> {
        ensure!(generation != 0 && self.generation() == generation);
        self.live()?;
        self.login.recheck(watched)?;
        self.live()
    }
    fn account(&self) -> Result<AccountKey> {
        self.recheck(self.generation(), false)?;
        checked(AccountKey::from_unix_pair(self.login.uid, self.peer()?.uid))
    }
    pub fn evidence(&self) -> Result<SessionEvidence> {
        checked(self.account()?.evidence(self.pair, self.stamp()?))
    }
    /// Observing isolation proves identity. It does not authorize a user action.
    pub fn verify(&self, s: &ProviderSession) -> Result<SessionEvidence> {
        ensure!(s.generation != 0 && self.generation() == s.generation);
        let evidence = checked(self.account()?.evidence(self.pair, self.stamp()?))?;
        ensure!(evidence.target == s.identity);
        Ok(evidence)
    }
    pub fn exited(&self) -> bool {
        self.worker.get().is_none_or(|w| !w.alive())
    }
}

impl Private {
    pub fn new(
        link: WorkerLink,
        apps: Vec<ApprovedApplication>,
        playback: bool,
        microphone: bool,
        needs_one: bool,
    ) -> Result<Self> {
        ensure!(
            link.video.is_some()
                && link.profile.is_absolute()
                && apps.len() <= MAX_APPLICATIONS
                && apps.iter().enumerate().all(|(i, a)| apps[..i]
                    .iter()
                    .all(|b| a.id != b.id && !a.program.same_file(&b.program)))
        );
        Ok(Self {
            extras: Extras::new(playback, microphone, link.without()),
            link,
            apps,
            needs_one,
            without_card: false,
        })
    }

    fn video(&self, wanted: &AppVideo) -> Result<AppVideo> {
        if self.without_card {
            wanted.on_processor()
        } else {
            Ok(wanted.clone())
        }
    }

    fn launch(&mut self) -> Result<(Handle, u32)> {
        let missing = super::approved::open_programs(
            self.apps.iter_mut().map(|app| (app.id, &mut app.program)),
            super::patience_ends(),
        );
        self.link
            .leave_out(missing.iter().map(|&id| (id, None)).collect());
        use butterpollo_session::workstation::supervisor::RefusalReason;
        ensure!(
            !self.needs_one || missing.len() != self.apps.len(),
            RefusalReason::Application
        );
        let login = Login::current().context(RefusalReason::OwnerConsole)?;
        let video = self.link.video.as_ref().context("missing Work video")?;
        // First, so that no other desktop is on the card meanwhile.
        let mut desk = Some(sandbox::Desk::take(&self.link.profile, Duration::ZERO)?);
        let mut card = self
            .link
            .card
            .as_ref()
            .map(|card| (card, card.tried(video)));
        let node = card.as_ref().and_then(|(_, tried)| tried.node);
        let ((sandbox, pipe, owner), trouble) = super::card::or_without(node, |node| {
            let desk = match desk.take() {
                Some(desk) => desk,
                None => sandbox::Desk::take(&self.link.profile, Duration::from_secs(1))?,
            };
            let (pipe, peer) = Peer::channel()?;
            let sandbox = Sandbox::spawn(desk, node, peer)?;
            match Peer::pin(&pipe, None) {
                Ok(owner) => Ok((sandbox, pipe, owner)),
                Err(error) => {
                    sandbox.stop();
                    sandbox.exited(Duration::from_secs(1));
                    Err(error.context(RefusalReason::OwnerControl))
                }
            }
        })?;
        if let Some((_, tried)) = &mut card
            && let Some(error) = trouble
        {
            *tried = super::card::Tried::without(&error);
        }
        let node = card.as_ref().and_then(|(_, tried)| tried.node);
        let draws = card.as_ref().is_some_and(|(_, tried)| tried.draws);
        self.without_card = node.is_none();
        let pair = ChildSessions {
            parent: login.leader,
            child: owner.session,
        };
        checked(pair.validate())?;
        login.recheck(false)?;
        let (worker, peer) = Peer::channel()?;
        pipe.transfer(
            // A new desktop has the stream's own size, so that it is shown pixel for pixel.
            &(
                pair.parent,
                pair.child,
                video.desktop_size(),
                video.fps(),
                node.filter(|_| draws),
            ),
            peer.as_fd(),
            Instant::now() + Duration::from_secs(2),
        )?;
        let session = Arc::new(Session {
            login,
            sandbox,
            owner,
            pair,
            worker: OnceLock::new(),
            generation: AtomicU64::new(0),
            lost: AtomicBool::new(false),
            report: card.map(|(offer, tried)| Report::new(offer, tried)),
        });
        Ok((
            Handle {
                session,
                pipe,
                role: Role::Owner(Mutex::new(Some(worker))),
            },
            pair.parent,
        ))
    }
    fn connect(&self, owner: &Handle, pair: ChildSessions) -> Result<(Handle, WorkerStamp)> {
        let Role::Owner(worker) = &owner.role else {
            anyhow::bail!("missing Work owner")
        };
        let session = owner.session.clone();
        ensure!(session.pair == pair && session.generation() != 0);
        let pipe = worker
            .lock()
            .unwrap()
            .take()
            .context("worker already in use")?;
        let pin = Peer::pin(&pipe, Some(&session.owner))?;
        ensure!(session.worker.set(pin).is_ok());
        session.account()?;
        let setup = Setup {
            parent: pair.parent,
            child: pair.child,
            video: self.video(self.link.video.as_ref().context("missing Work video")?)?,
            playback: self.extras.playback(),
            microphone: self.extras.microphone(),
        };
        let client = self.link.connect(session.clone(), &pipe, &setup)?;
        if let Some(report) = &session.report {
            report.opened();
        }
        let role = Role::Worker {
            _client: client,
            image: Mutex::default(),
            video: Mutex::default(),
        };
        let stamp = session.stamp()?;
        Ok((
            Handle {
                session,
                pipe,
                role,
            },
            stamp,
        ))
    }
}

impl Handle {
    fn ask(&self, request: Request) -> Result<Reply> {
        let s = &self.session;
        let until = Instant::now() + Duration::from_secs(12);
        let generation = request.generation();
        let dispatch = match &self.role {
            Role::Worker { _client, .. } => (_client.epoch(), &request),
            Role::Owner(_) => (0, &request),
        };
        match (&self.role, request.command()) {
            (
                Role::Owner(_),
                Command::Open {
                    parent,
                    prompt: false,
                },
            ) => {
                ensure!(s.owner.alive() && s.pair.parent == parent && generation != 0);
                s.login.recheck(false)?;
                ensure!(
                    s.generation
                        .compare_exchange(0, generation, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                );
                self.pipe.write(&request, until)?;
                let trouble = self.pipe.receive::<Option<String>>(until);
                if let Some(report) = &s.report {
                    match &trouble {
                        // It could draw just before, but not now.
                        Ok(Some(reason)) => report.note(Trouble::Drawing(reason.clone())),
                        Ok(None) => (),
                        Err(_) => report.broke("it didn't open in time"),
                    }
                }
                trouble?;
            }
            (Role::Owner(_), Command::End {}) | (Role::Worker { .. }, Command::Stop {}) => {
                ensure!(s.generation() == generation);
                match self.role {
                    Role::Worker { .. } => self.pipe.write(&dispatch, until)?,
                    Role::Owner(_) => {
                        self.pipe.write(&request, until)?;
                        if let Some(reason) = self.pipe.receive::<Option<String>>(until)?
                            && let Some(report) = &s.report
                        {
                            report.broke(&reason);
                        }
                    }
                }
            }
            _ if s.generation() != generation => anyhow::bail!("stale Work session"),
            (Role::Owner(_), Command::Pin { pid, created }) => {
                s.live()?;
                let w = s.peer()?;
                ensure!(pid == w.pid && created == w.created);
                self.pipe.transfer(&request, w.handle.as_fd(), until)?;
            }
            (Role::Worker { image, .. }, Command::ProvisionApplication { .. }) => {
                s.live()?;
                let program = image
                    .lock()
                    .unwrap()
                    .take()
                    .context("missing approved image")?;
                self.pipe.transfer(&dispatch, program.fd(), until)?;
            }
            (Role::Worker { video, .. }, Command::BindVideo { pipe, .. }) => {
                s.live()?;
                let (expected, channel) = video
                    .lock()
                    .unwrap()
                    .take()
                    .context("missing Work video pipe")?;
                ensure!(expected == pipe);
                self.pipe.transfer(&dispatch, channel.as_fd(), until)?;
            }
            _ => {
                s.live()?;
                match self.role {
                    Role::Worker { .. } => self.pipe.write(&dispatch, until)?,
                    Role::Owner(_) => self.pipe.write(&request, until)?,
                }
            }
        }
        self.pipe.receive(until)
    }
}

impl Channel for Handle {
    fn exchange(&mut self, request: Request) -> ProviderResult<Reply> {
        private(self.ask(request))
    }
    fn reap(&mut self) -> ProviderResult<()> {
        let session = &self.session;
        let done = match self.role {
            Role::Worker { .. } => {
                let w = session.peer().map_err(|_| ProviderError::Unavailable)?;
                if crate::process::wait_fd(&w.handle, Duration::from_secs(3)) {
                    return Ok(());
                }
                // A failed Stop must not strand the owner. Signal only the
                // pidfd received and pinned for this exact worker.
                self.stop();
                self.session
                    .peer()
                    .is_ok_and(|w| crate::process::wait_fd(&w.handle, Duration::from_secs(1)))
            }
            Role::Owner(_) => session.sandbox.exited(Duration::from_secs(3)),
        };
        done.then_some(()).ok_or(ProviderError::Unavailable)
    }
    fn stop(&mut self) {
        self.session.lost.store(true, Ordering::Release);
        match self.role {
            Role::Owner(_) => self.session.sandbox.stop(),
            Role::Worker { .. } => {
                if let Ok(peer) = self.session.peer() {
                    let _ = rustix::process::pidfd_send_signal(
                        &peer.handle,
                        rustix::process::Signal::KILL,
                    );
                }
            }
        }
    }
}

impl Launcher for Private {
    type Handle = Handle;
    fn owner(&mut self) -> ProviderResult<(Handle, u32)> {
        private(self.launch())
    }
    fn extras(&self) -> Option<&Extras> {
        Some(&self.extras)
    }
    fn worker(
        &mut self,
        owner: &Handle,
        pair: ChildSessions,
    ) -> ProviderResult<(Handle, WorkerStamp)> {
        private(self.connect(owner, pair))
    }
    fn verify(
        &self,
        owner: &Handle,
        worker: &Handle,
        pair: ChildSessions,
        stamp: WorkerStamp,
    ) -> ProviderResult<AccountKey> {
        let s = &owner.session;
        if Arc::ptr_eq(s, &worker.session)
            && matches!(owner.role, Role::Owner(_))
            && matches!(worker.role, Role::Worker { .. })
            && pair == s.pair
            && private(s.stamp())? == stamp
        {
            private(s.account())
        } else {
            Err(ProviderError::Unavailable)
        }
    }
    fn verify_closed(&self, owner: &Handle, patient: bool) -> ProviderResult<()> {
        let s = &owner.session;
        let wait = if patient {
            Duration::from_secs(3)
        } else {
            Duration::ZERO
        };
        (s.sandbox.exited(wait)
            && !s.owner.alive()
            && s.exited()
            && sandbox::closed(&self.link.profile, patient).is_ok())
        .then_some(())
        .ok_or(ProviderError::Unavailable)
    }
    fn application_ids(&self) -> Vec<u64> {
        self.apps.iter().map(|app| app.id).collect()
    }
    fn provision(&self, worker: &Handle, id: u64) -> ProviderResult<Option<Provision>> {
        let Role::Worker { image, .. } = &worker.role else {
            return Err(ProviderError::Unavailable);
        };
        let (index, app) = self
            .apps
            .iter()
            .enumerate()
            .find(|(_, a)| a.id == id)
            .ok_or(ProviderError::Unavailable)?;
        let Some(pin) = &app.program.held else {
            return Ok(None);
        };
        let Ok(stamp) = pin.fingerprint() else {
            return Ok(None);
        };
        let video = private(self.video(&app.video))?;
        let approval = Provision::new(id, (index as u64 + 1) * 4, stamp, video)?;
        *image.lock().unwrap() = Some(pin.clone());
        Ok(Some(approval))
    }
    fn left_out(&mut self, ids: &[u64]) {
        self.link
            .leave_out(ids.iter().map(|&id| (id, None)).collect());
    }
    fn forget_application(&mut self, id: u64) {
        self.apps.retain(|a| a.id != id);
    }
    fn finish_applications(&mut self) {
        for app in &mut self.apps {
            app.program.held = None;
        }
    }
}

impl VideoLauncher for Private {
    type Media = WorkstationMedia;
    fn prepare_media(&self, worker: &Handle) -> ProviderResult<(WorkstationMedia, String)> {
        let Role::Worker { video, .. } = &worker.role else {
            return Err(ProviderError::Unavailable);
        };
        private(worker.session.live())?;
        let id = uuid::Uuid::new_v4();
        let (host, peer) = private(Peer::channel())?;
        *video.lock().unwrap() = Some((id.into_bytes(), peer));
        Ok((host, id.to_string()))
    }
    fn verify_media(&self, worker: &Handle, media: &WorkstationMedia) -> ProviderResult<()> {
        private((|| {
            let s = &worker.session;
            s.live()?;
            let ((), fd, cred) = media.accept::<()>(Instant::now() + Duration::from_secs(2))?;
            let cred = cred.context("missing Work video sender")?;
            ensure!(
                fd.is_none()
                    && cred.pid.as_raw_nonzero().get() as u32 == s.peer()?.pid
                    && cred.uid.as_raw() == s.login.uid
            );
            rustix::net::sockopt::set_socket_passcred(media, false)?;
            s.live()
        })())
    }
}
