//! Exercise the real two-ended lifecycle without invoking Windows.
use super::*;
use crate::workstation::retained::RetainedDesktop;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const PIPE: &str = "919e2c47-be02-434d-9871-f662fbda9aad";

#[test]
fn helpers_are_exclusive_and_have_no_arbitrary_arguments() {
    let parse = |args: &[&str]| HelperArgs::parse(args.iter().map(OsString::from));
    assert!(parse(&["--config-dir", "here"]).unwrap().is_none());
    for (flag, role) in [
        ("--workstation-worker", Role::Worker),
        ("--workstation-owner", Role::Owner),
    ] {
        let args = parse(&[flag, "42", PIPE]).unwrap().unwrap();
        assert!(args.role == role && args.host == 42 && args.pipe == PIPE);
        for bad in [
            vec![flag],
            vec![flag, "0", PIPE],
            vec![flag, "+42", PIPE],
            vec![flag, "4294967296", PIPE],
            vec![flag, "42", "../abc"],
            vec![flag, "42", "00000000-0000-0000-0000-000000000000"],
            vec![flag, "42", "919e2c47-be02/434d-9871-f662fbda9aad"],
            vec!["--version", flag, "42", PIPE],
            vec![flag, "42", PIPE, "--config-dir", "x"],
            vec![flag, "42", PIPE, flag],
            vec!["--workstation-owner=42", PIPE],
        ] {
            assert!(parse(&bad).is_err());
        }
    }
}

fn req(sequence: u64, command: Command) -> Request {
    Request {
        generation: 4,
        sequence,
        command,
    }
}

#[test]
fn media_requires_the_bound_worker_and_its_original_generation() {
    let scope = bridge::ApprovalScope::new(
        crate::workstation::AttachmentId(uuid::Uuid::new_v4()),
        crate::workstation::PresentationId::new(),
    );
    let bind = |generation| Command::BindVideo {
        pipe: [4; 16],
        selection: Selection::new(generation, scope).unwrap(),
    };
    let enter = Command::Enter {
        parent: 1,
        child: 7,
    };
    let mut unbound = Responder::new(Role::Worker);
    assert!(unbound.answer(req(1, bind(4)), |_, _| panic!()).is_err());
    let mut owner = Responder::new(Role::Owner);
    owner
        .answer(
            req(
                1,
                Command::Open {
                    parent: 1,
                    prompt: false,
                },
            ),
            |_, _| Ok(Status::Connected { child: 7 }),
        )
        .unwrap();
    owner
        .answer(
            req(
                2,
                Command::Pin {
                    pid: 23,
                    created: 99,
                },
            ),
            |_, _| Ok(Status::Pinned { logon: 77 }),
        )
        .unwrap();
    assert!(owner.answer(req(3, bind(4)), |_, _| panic!()).is_err());
    let mut worker = Responder::new(Role::Worker);
    worker
        .answer(req(1, enter.clone()), |_, _| Ok(Status::Ready {}))
        .unwrap();
    worker
        .answer(req(2, bind(4)), |_, _| Ok(Status::VideoMissing {}))
        .unwrap();
    worker
        .answer(req(3, bind(4)), |_, _| Ok(Status::VideoBound {}))
        .unwrap();
    assert!(worker.answer(req(4, bind(5)), |_, _| panic!()).is_err());
    assert!(worker.finished());
}

#[test]
fn application_selection_is_private_to_one_worker_and_exact_catalog_reference() {
    let new_scope = || {
        ApprovalScope::new(
            crate::workstation::AttachmentId(uuid::Uuid::new_v4()),
            crate::workstation::PresentationId::new(),
        )
    };
    let scope = new_scope();
    let app = Application {
        id: 8,
        reopen: Some(19),
    };
    let select = |application| Command::SelectVideo { application, scope };
    let enter = Command::Enter {
        parent: 1,
        child: 7,
    };
    let ready = || {
        let mut worker = Responder::new(Role::Worker);
        worker
            .answer(req(1, enter.clone()), |_, _| Ok(Status::Ready {}))
            .unwrap();
        worker
    };
    for role in [Role::Owner, Role::Worker] {
        let mut endpoint = Responder::new(role);
        assert!(
            endpoint
                .answer(req(1, select(app)), |_, _| panic!())
                .is_err()
        );
    }
    for invalid in [
        Application { id: 0, ..app },
        Application {
            reopen: Some(0),
            ..app
        },
    ] {
        assert!(
            ready()
                .answer(req(2, select(invalid)), |_, _| panic!())
                .is_err()
        );
    }
    for key in ["path", "pid", "hwnd", "args"] {
        let mut message = serde_json::to_value(req(2, select(app))).unwrap();
        message["command"]["application"][key] = 100.into();
        assert!(serde_json::from_value::<Request>(message).is_err());
    }
    for (generation, audience, echoed) in [
        (5, scope, app),
        (4, new_scope(), app),
        (4, scope, Application { id: 9, ..app }),
        (
            4,
            scope,
            Application {
                reopen: None,
                ..app
            },
        ),
    ] {
        let status = Status::VideoSelected {
            application: echoed,
            selection: Selection::new(generation, audience)
                .unwrap()
                .for_application(app.id.try_into().unwrap()),
        };
        assert!(
            ready()
                .answer(req(2, select(app)), |_, _| Ok(status))
                .is_err()
        );
    }
    let mut worker = ready();
    worker
        .answer(req(2, select(app)), |_, _| Ok(Status::VideoMissing {}))
        .unwrap();
    let reply = worker
        .answer(req(3, select(app)), |generation, _| {
            Ok(Status::VideoSelected {
                application: app,
                selection: Selection::new(generation, scope)?
                    .for_application(app.id.try_into().unwrap()),
            })
        })
        .unwrap();
    assert!(serde_json::to_vec(&reply).unwrap().len() < 4096);
    worker
        .answer(req(4, Command::Check {}), |_, _| Ok(Status::Checked {}))
        .unwrap();
}

#[test]
fn wrong_role_invalid_targets_and_bad_sequence_never_call_the_platform() {
    let enter = Command::Enter {
        parent: 1,
        child: 7,
    };
    let open = Command::Open {
        parent: 1,
        prompt: false,
    };
    for (role, r) in [
        (Role::Owner, req(1, enter.clone())),
        (Role::Worker, req(1, open.clone())),
        (Role::Owner, req(1, Command::End {})),
        (Role::Worker, req(1, Command::Stop {})),
        (
            Role::Owner,
            req(
                1,
                Command::Open {
                    parent: 0,
                    prompt: true,
                },
            ),
        ),
        (
            Role::Worker,
            req(
                1,
                Command::Enter {
                    parent: 1,
                    child: 1,
                },
            ),
        ),
        (Role::Worker, req(2, enter.clone())),
        (
            Role::Owner,
            Request {
                generation: 0,
                ..req(1, open.clone())
            },
        ),
    ] {
        let mut endpoint = Responder::new(role);
        assert!(endpoint.answer(r, |_, _| panic!()).is_err());
        assert!(endpoint.finished());
    }
    for bad in [
        req(1, enter.clone()),
        req(3, Command::Check {}),
        req(2, Command::End {}),
        Request {
            generation: 3,
            ..req(2, Command::Check {})
        },
    ] {
        let mut endpoint = Responder::new(Role::Worker);
        endpoint
            .answer(req(1, enter.clone()), |_, _| Ok(Status::Ready {}))
            .unwrap();
        assert!(endpoint.answer(bad, |_, _| panic!()).is_err());
        assert!(
            endpoint
                .answer(req(2, Command::Check {}), |_, _| panic!())
                .is_err()
        );
    }
}

#[test]
fn envelopes_are_strict_and_bounded() {
    let mut value = serde_json::to_value(req(1, Command::Check {})).unwrap();
    value["command"]["extra"] = true.into();
    assert!(serde_json::from_value::<Request>(value).is_err());
    for raw in [
        r#"{"generation":1,"sequence":1,"command":{"op":"open","parent":1,"prompt":false,"extra":"x"}}"#,
        r#"{"generation":1,"sequence":1,"command":{"op":"run"}}"#,
        r#"{"generation":1,"sequence":1,"command":{"op":"end"},"extra":2}"#,
    ] {
        assert!(serde_json::from_str::<Request>(raw).is_err());
    }
    let raw = serde_json::to_vec(&req(
        u64::MAX,
        Command::Pin {
            pid: u32::MAX,
            created: u64::MAX,
        },
    ))
    .unwrap();
    assert!(raw.len() < 256);
}

#[derive(Default)]
struct State {
    prompts: RefCell<Vec<bool>>,
    apps: RefCell<Vec<u64>>,
    left_out: RefCell<Vec<u64>>,
    events: RefCell<Vec<&'static str>>,
    fail: Cell<&'static str>,
    /// Windows still shows the session.
    open: Cell<bool>,
    open_error: Cell<Option<ProviderError>>,
    /// How many of the owner's next checks find that a sound device stirred, and what about it.
    stirs: Cell<u32>,
    stirred: Cell<Option<Refusal>>,
    /// Whether that check says so itself. Else only the End does, after the sign-out.
    named: Cell<bool>,
    over: Cell<bool>,
    verifies: Cell<usize>,
    account: Cell<Option<&'static str>>,
    /// The session that is due.
    generation: Cell<u64>,
    /// What the launcher gave for the opening still lives.
    opening: Cell<bool>,
    while_opening: RefCell<Vec<&'static str>>,
    /// The worker's own reservation of a start.
    queue: RefCell<LaunchQueue<()>>,
    /// The launcher holds every start back.
    held: Cell<bool>,
    /// What the session may go without, and what this PC says to each extra that is on.
    extras: std::cell::OnceCell<extras::Extras>,
    trouble: RefCell<Vec<Refusal>>,
    /// Sound and microphone of every session that was asked for.
    asked: RefCell<Vec<(bool, bool)>>,
}
impl State {
    /// The first trouble this step meets with what the newest session asked for.
    fn trouble_at(&self, step: &str) -> Option<Refusal> {
        use RefusalReason::*;
        let (playback, microphone) = self.asked.borrow().last().copied()?;
        self.trouble.borrow().iter().copied().find(|why| {
            let (on, at) = match why.reason {
                OwnerPlayback => (playback, "open"),
                OwnerMicrophone => (microphone, "open"),
                ChildMicrophone => (microphone, "enter"),
                ChildAudio => (playback || microphone, "enter"),
                _ => (true, "enter"),
            };
            on && at == step
        })
    }
}
struct Programs;
impl LaunchBackend<()> for Programs {
    type Prepared = ();
    fn prepare(&mut self, _: &(), _: u64, _: Application) -> Result<()> {
        Ok(())
    }
    fn start(&mut self, _: &(), _: (), _: std::time::Instant) -> Result<()> {
        Ok(())
    }
}
impl State {
    fn event(&self, event: &'static str) -> Result<()> {
        self.events.borrow_mut().push(event);
        if self.opening.get() {
            self.while_opening.borrow_mut().push(event);
        }
        require(self.fail.get() != event)
    }
}
struct Fake(Rc<State>);
struct Opening(Rc<State>);
impl Drop for Opening {
    fn drop(&mut self) {
        self.0.opening.set(false);
    }
}
struct Handle(Role, Responder, Rc<State>);
impl Channel for Handle {
    fn exchange(&mut self, request: Request) -> Result<Reply> {
        let bytes = serde_json::to_vec(&request).unwrap();
        assert!(bytes.len() <= 4096);
        let request: Request = serde_json::from_slice(&bytes).unwrap();
        let original = request.command();
        let state = &self.2;
        let mut reply = self.1.answer(request, |generation, command| {
            assert_eq!(generation, state.generation.get());
            let (step, status) = match command {
                Command::Open { parent: 1, prompt } => {
                    state.prompts.borrow_mut().push(prompt);
                    ("open", Status::Connected { child: 7 })
                }
                Command::Enter {
                    parent: 1,
                    child: 7,
                } => ("enter", Status::Ready {}),
                Command::Pin {
                    pid: 31,
                    created: 110,
                } => (
                    "pin",
                    Status::Pinned {
                        logon: if state.fail.get() == "logon" { 2 } else { 44 },
                    },
                ),
                Command::Check {} => (
                    if self.0 == Role::Owner {
                        "parent_check"
                    } else {
                        "child_check"
                    },
                    Status::Checked {},
                ),
                Command::ProvisionApplication { approval } => {
                    let key = approval.key;
                    if state.fail.get() == "controller" {
                        return Err(RefusalReason::PcController.into_error());
                    }
                    let status = if state.fail.get() == "unopened" && key.id() == 7 {
                        Status::Unopened {
                            key,
                            error: Some(5),
                        }
                    } else {
                        Status::Provisioned { key }
                    };
                    ("provision", status)
                }
                Command::WithdrawApplication { key } => ("withdraw", Status::Withdrawn { key }),
                Command::ApplicationLaunch { request } => {
                    let step = match request {
                        LaunchRequest::Prepare { .. } => "prepare",
                        LaunchRequest::Start { .. } => "start",
                        LaunchRequest::Cancel { .. } => "cancel",
                    };
                    let mut queue = state.queue.borrow_mut();
                    let reply = queue.dispatch(&mut Programs, &(), generation, request)?;
                    (step, Status::ApplicationLaunch { reply })
                }
                Command::Stop {} => ("stop", Status::Stopped {}),
                Command::End {} => ("end", Status::Ended {}),
                _ => panic!("unexpected operation"),
            };
            state.event(step)?;
            if step == "parent_check" && state.stirs.get() != 0 {
                state.stirs.set(state.stirs.get() - 1);
                state.over.set(true);
                return Err(match state.stirred.get() {
                    Some(why) if state.named.get() => why.into_error(),
                    _ => ProviderError::Unavailable,
                });
            }
            if step == "end" && state.over.take() {
                return Err(state
                    .stirred
                    .get()
                    .map_or(ProviderError::Unavailable, Refusal::into_error));
            }
            if let Some(why) = state.trouble_at(step) {
                return Err(why.into_error());
            }
            if step == "open"
                && let Some(error) = state.open_error.take()
            {
                return Err(error);
            }
            Ok(status)
        })?;
        match (state.fail.get(), original) {
            ("stale_approval", Command::ProvisionApplication { .. }) => reply.sequence -= 1,
            ("lost_withdrawal", Command::WithdrawApplication { .. }) => {
                return Err(ProviderError::Unavailable);
            }
            ("wrong_end", Command::End {}) => reply.status = Status::Checked {},
            ("lost_end", Command::End {}) => return Err(ProviderError::Unavailable),
            ("stale", Command::Check {}) => reply.sequence -= 1,
            ("different", Command::Check {}) => reply.generation += 1,
            _ => {}
        }
        Ok(serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap())
    }
    fn reap(&mut self) -> Result<()> {
        self.2.event(if self.0 == Role::Owner {
            "reap_owner"
        } else {
            "reap_worker"
        })
    }
    fn stop(&mut self) {
        assert!(self.0 == Role::Owner);
        self.2.events.borrow_mut().push("stop_owner");
    }
}
const STAMP: WorkerStamp = WorkerStamp {
    pid: 31,
    created: 110,
    logon: 44,
};
const PAIR: ChildSessions = ChildSessions {
    parent: 1,
    child: 7,
};
impl Launcher for Fake {
    type Handle = Handle;
    fn opening(&self) -> Option<Box<dyn std::any::Any>> {
        self.0.opening.set(true);
        Some(Box::new(Opening(self.0.clone())))
    }
    fn owner(&mut self) -> Result<(Handle, u32)> {
        if let Some(extras) = self.0.extras.get() {
            let on = (extras.playback(), extras.microphone());
            self.0.asked.borrow_mut().push(on);
        }
        self.0.event("owner")?;
        Ok((
            Handle(Role::Owner, Responder::new(Role::Owner), self.0.clone()),
            1,
        ))
    }
    fn worker(&mut self, _: &Handle, pair: ChildSessions) -> Result<(Handle, WorkerStamp)> {
        assert_eq!(pair, PAIR);
        self.0.event("worker")?;
        Ok((
            Handle(Role::Worker, Responder::new(Role::Worker), self.0.clone()),
            STAMP,
        ))
    }
    fn verify(
        &self,
        _: &Handle,
        _: &Handle,
        pair: ChildSessions,
        stamp: WorkerStamp,
    ) -> Result<AccountKey> {
        assert_eq!(pair, PAIR);
        assert!(stamp == STAMP);
        let n = self.0.verifies.get();
        self.0.verifies.set(n + 1);
        self.0.event(if n.is_multiple_of(2) {
            "before"
        } else {
            "after"
        })?;
        let user = self.0.account.get().unwrap_or("user-1");
        let observed = if self.0.fail.get() == "different_account" && n % 2 == 1 {
            "user-2"
        } else {
            user
        };
        AccountKey::from_verified_pair(observed, observed)
    }
    fn application_ids(&self) -> Vec<u64> {
        self.0.apps.borrow().clone()
    }
    fn provision(&self, worker: &Handle, id: u64) -> Result<Option<Provision>> {
        assert!(worker.0 == Role::Worker);
        assert!(self.0.verifies.get() >= 2);
        if self.0.fail.get() == "gone" && id == 8 {
            return Ok(None);
        }
        self.0.event("duplicate")?;
        Ok(Some(fixture_provision(id)))
    }
    fn extras(&self) -> Option<&extras::Extras> {
        self.0.extras.get()
    }
    fn left_out(&mut self, ids: &[u64]) {
        *self.0.left_out.borrow_mut() = ids.to_vec();
    }
    fn forget_application(&mut self, id: u64) {
        self.0.apps.borrow_mut().retain(|other| *other != id);
    }
    fn may_start(&mut self, id: u64, device: &str) -> bool {
        assert!(!device.is_empty());
        assert_eq!(id, 7);
        self.0.events.borrow_mut().push("ask");
        !self.0.held.get()
    }
    fn has_started(&mut self, id: u64) {
        assert_eq!(id, 7);
        self.0.events.borrow_mut().push("runs");
    }
    fn verify_closed(&self, _: &Handle, patient: bool) -> Result<()> {
        self.0.event(if patient { "closed" } else { "look" })?;
        require(!self.0.open.get())
    }
}
struct NoMedia;
impl bridge::Port for NoMedia {
    fn try_send(&mut self, _: &[u8]) -> Result<bool> {
        Err(ProviderError::Unavailable)
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        Err(ProviderError::Unavailable)
    }
}
impl VideoLauncher for Fake {
    type Media = NoMedia;
    fn prepare_media(&self, _: &Handle) -> Result<(NoMedia, String)> {
        Err(ProviderError::Unavailable)
    }
    fn verify_media(&self, _: &Handle, _: &NoMedia) -> Result<()> {
        Err(ProviderError::Unavailable)
    }
}
fn fixture() -> (SupervisedDesktop<Fake>, Rc<State>) {
    let s = Rc::new(State::default());
    s.generation.set(4);
    (SupervisedDesktop::new(Fake(s.clone()), false), s)
}

fn prompted_fixture() -> (SupervisedDesktop<Fake>, Rc<State>) {
    let s = Rc::new(State::default());
    s.generation.set(4);
    (SupervisedDesktop::new(Fake(s.clone()), true), s)
}

#[test]
fn fresh_logins_keep_only_the_same_verified_accounts_catalog_scope() {
    assert!(AccountKey::from_verified_pair("", "").is_err());
    assert!(AccountKey::from_verified_pair("user-1", "user-2").is_err());
    let login = |user| {
        let (mut d, state) = fixture();
        state.account.set(Some(user));
        d.connect(4).unwrap();
        let session = d.session_evidence(4).unwrap();
        assert_eq!(session.target.account, session.console_account);
        assert!(!session.console_account.contains(user));
        d.end(4).unwrap();
        session.target.account
    };
    let key = login("user-1");
    assert_eq!(key, login("user-1"));
    assert_ne!(key, login("user-2"));
}

#[test]
fn account_changes_within_or_between_observations_retire_evidence() {
    for midway in [true, false] {
        let (mut d, state) = fixture();
        d.connect(4).unwrap();
        if midway {
            state.fail.set("different_account");
        } else {
            state.account.set(Some("user-2"));
        }
        assert!(d.session_evidence(4).is_err());
        state.account.set(None);
        state.fail.set("");
        assert!(d.session_evidence(4).is_err());
        d.end(4).unwrap();
    }
}

#[test]
fn each_worker_operation_checks_both_helpers_inside_one_fresh_system_bracket() {
    let (mut d, state) = fixture();
    d.connect(4).unwrap();
    let original = d.pinned_worker(4).unwrap();
    for pass in [true, false, true] {
        state.events.borrow_mut().clear();
        let result = d.with_checked_worker(4, PAIR, |pin| {
            assert_eq!(pin, original.as_ref());
            state.event("operation")?;
            require(pass)
        });
        assert_eq!(result.is_ok(), pass);
        assert_eq!(
            *state.events.borrow(),
            [
                "before",
                "child_check",
                "parent_check",
                "operation",
                "child_check",
                "parent_check",
                "after"
            ]
        );
        assert_eq!(d.pinned_worker(4).unwrap(), original);
    }
    d.end(4).unwrap();
}

#[test]
fn worker_operation_never_returns_data_or_revives_pins_after_boundary_loss() {
    for (failure, during) in [
        ("before", false),
        ("child_check", false),
        ("parent_check", false),
        ("different_account", false),
        ("child_check", true),
        ("parent_check", true),
        ("after", true),
        ("different_account", true),
    ] {
        let (mut d, state) = fixture();
        d.connect(4).unwrap();
        if !during {
            if failure == "different_account" {
                state.account.set(Some("user-2"));
            } else {
                state.fail.set(failure);
            }
        }
        let mut entered = false;
        let result = d.with_checked_worker(4, PAIR, |_| {
            entered = true;
            state.fail.set(failure);
            Ok(123)
        });
        assert_eq!(entered, during);
        assert!(result.is_err());
        state.account.set(None);
        state.fail.set("");
        assert!(d.pinned_worker(4).is_err());
        assert!(d.with_checked_worker::<()>(4, PAIR, |_| panic!()).is_err());
        assert!(d.session_evidence(4).is_err());
        d.end(4).unwrap();
    }
}

#[test]
fn startup_checks_both_helpers_and_survives_repeated_observations() {
    let (mut d, s) = fixture();
    assert!(d.connect(0).is_err());
    assert_eq!(d.connect(4).unwrap(), PAIR);
    assert_eq!(
        *s.events.borrow(),
        [
            "owner",
            "open",
            "worker",
            "pin",
            "enter",
            "before",
            "child_check",
            "parent_check",
            "after"
        ]
    );
    let evidence = d.session_evidence(4).unwrap();
    assert!(evidence.verify().is_ok());
    assert!(d.end(5).is_err() && d.recheck(3).is_err() && d.connect(6).is_err());
    assert_eq!(d.session_evidence(4).unwrap(), evidence);
    s.events.borrow_mut().clear();
    d.end(4).unwrap();
    d.end(4).unwrap();
    assert!(d.recheck(4).is_err() && d.connect(4).is_err());
    assert_eq!(
        *s.events.borrow(),
        ["stop", "reap_worker", "end", "reap_owner", "closed"]
    );
}

/// Windows asked for the password to open this session, and a new one would ask again.
#[test]
fn a_kept_session_is_handed_over_once_and_later_ones_open_without_a_question() {
    let (mut d, s) = prompted_fixture();
    d.connect(4).unwrap();
    assert!(d.prompted());
    let evidence = d.session_evidence(4).unwrap();
    d.keep(&[]);
    s.events.borrow_mut().clear();
    assert_eq!(d.connect(4).unwrap(), PAIR);
    assert!(!s.events.borrow().contains(&"open"), "no second session");
    assert_eq!(d.session_evidence(4).unwrap(), evidence);
    assert!(d.connect(4).is_err() && d.connect(5).is_err(), "only once");
    d.end(4).unwrap();
    assert!(!d.prompt);
    // A later automatic session opens without prompting and is no longer marked prompted.
    s.generation.set(5);
    d.connect(5).unwrap();
    assert!(!d.prompted());
    assert_eq!(s.prompts.borrow().as_slice(), [true, false]);
    d.end(5).unwrap();
}

#[test]
fn a_kept_session_that_was_lost_since_is_ended_like_any_other() {
    let (mut d, s) = fixture();
    d.connect(4).unwrap();
    d.keep(&[]);
    s.fail.set("parent_check");
    assert!(d.connect(4).is_err());
    s.fail.set("");
    d.end(4).unwrap();
    assert!(d.connect(4).is_err(), "nothing is kept any more");
}

#[test]
fn only_a_sign_in_that_windows_could_not_pass_on_needs_the_password() {
    use RefusalStep::*;
    let at = |step, status| Refusal {
        status,
        ..RefusalReason::OwnerSignIn.at(step)
    };
    for needs in [
        at(Disconnected, Some(2055)),
        at(Disconnected2055, Some(5)),
        at(Disconnected2055Credentials, Some(-2_146_893_042)),
    ] {
        assert!(needs.needs_password(), "{needs}");
        assert_eq!(needs.unanswered(), None);
    }
    for other in [
        // A limit of ours is no answer of Windows: a slow sign-in is not asked about.
        at(ConnectTimeout, Some(2)),
        at(Disconnected, Some(516)),
        at(Disconnected, None),
        at(ExtendedDisconnect, Some(2055)),
        RefusalReason::OwnerControl.at(Disconnected2055),
        at(PasswordClosed, None),
    ] {
        assert!(!other.needs_password(), "{other}");
    }
}

#[test]
fn every_question_without_a_password_says_how_it_ended() {
    use RefusalStep::*;
    for step in [PasswordClosed, PasswordLate, PasswordLocked, PasswordFront] {
        assert_eq!(RefusalReason::OwnerSignIn.at(step).unanswered(), Some(step));
    }
    let ended = |status| Refusal {
        status: Some(status),
        ..RefusalReason::OwnerSignIn.at(Disconnected)
    };
    // Closed at once, and closed after a wrong password.
    for closed in [7943, 1] {
        assert_eq!(ended(closed).unanswered(), Some(PasswordClosed));
    }
    for other in [2055, 516] {
        assert_eq!(ended(other).unanswered(), None);
    }
    let locked = RefusalReason::OwnerConsole.at(InputDesktop);
    assert_eq!(locked.unanswered(), Some(PasswordLocked));
    assert_eq!(RefusalReason::OwnerSignIn.at(Connect).unanswered(), None);
}

/// Nothing but where the question stands: no name, no text, no password.
#[test]
fn a_progress_word_has_room_for_nothing_else() {
    for &asking in Asking::ALL {
        let bytes = serde_json::to_vec(&Progress { asking }).unwrap();
        assert!(serde_json::from_slice::<Reply>(&bytes).is_err());
        let back: Progress = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.asking, asking);
    }
    for raw in [
        r#"{"asking":"windows","user":"x"}"#,
        r#"{"asking":"somebody"}"#,
    ] {
        assert!(serde_json::from_str::<Progress>(raw).is_err());
    }
}

#[test]
fn what_an_opening_needs_stays_until_the_first_program_has_the_desktop() {
    let (mut d, s) = fixture();
    d.connect(4).unwrap();
    assert_eq!(
        *s.while_opening.borrow(),
        ["open", "worker", "pin", "enter"]
    );
    assert!(!s.opening.get());
}

#[test]
fn partial_start_can_only_roll_back_owned_resources() {
    for fail in [
        "owner",
        "open",
        "worker",
        "enter",
        "pin",
        "logon",
        "before",
        "parent_check",
        "child_check",
        "after",
    ] {
        let (mut d, s) = fixture();
        s.fail.set(fail);
        assert!(d.connect(4).is_err(), "{fail}");
        assert!(!s.opening.get(), "{fail}");
        s.fail.set("");
        assert!(d.recheck(4).is_err() && d.end(5).is_err());
        d.end(4).unwrap();
        let events = s.events.borrow();
        assert_eq!(events.contains(&"end"), fail != "owner");
        if matches!(fail, "pin" | "logon") {
            assert!(!events.contains(&"enter"));
            assert!(!events.contains(&"stop"));
            assert!(events.ends_with(&["reap_worker", "end", "reap_owner", "closed"]));
        }
        assert_eq!(
            events.contains(&"reap_worker"),
            !matches!(fail, "owner" | "open" | "worker")
        );
    }
}

fn speakers(step: RefusalStep) -> Refusal {
    Refusal {
        status: Some(0x1234),
        ..RefusalReason::OwnerPlayback.at(step)
    }
}

fn opens(s: &State) -> usize {
    s.events.borrow().iter().filter(|e| **e == "open").count()
}

#[test]
fn a_check_whose_virtual_speakers_stirred_opens_once_more_and_no_third_time() {
    for step in [RefusalStep::PlaybackSetting, RefusalStep::PlaybackLate] {
        for named in [false, true] {
            for stirs in [1, 9] {
                let (mut d, s) = fixture();
                s.stirs.set(stirs);
                s.stirred.set(Some(speakers(step)));
                s.named.set(named);
                let first = d.connect(4).unwrap_err();
                // Whoever opened it ends it: a game first takes its controller away.
                assert_eq!(opens(&s), 1, "an opening never repeats itself");
                assert!(!s.events.borrow().contains(&"end"));
                d.end(4).unwrap();
                assert_eq!(s.events.borrow().last(), Some(&"closed"));
                assert!(d.opens_once_more(&first), "{step} {named}");
                s.generation.set(5);
                let second = d.connect(5);
                assert_eq!(second.is_ok(), stirs == 1);
                assert_eq!(opens(&s), 2);
                d.end(5).unwrap();
                let error = second.err().unwrap_or(first);
                assert!(!d.opens_once_more(&error), "{step} {named} {stirs}");
            }
        }
    }
}

#[test]
fn nothing_opens_beside_a_session_that_windows_still_shows() {
    for named in [false, true] {
        let (mut d, s) = fixture();
        s.stirs.set(1);
        s.stirred.set(Some(speakers(RefusalStep::PlaybackSetting)));
        s.named.set(named);
        s.open.set(true);
        assert!(d.connect(4).is_err());
        for _ in 0..3 {
            assert!(d.end(4).is_err(), "not proven closed, so the check is over");
            assert!(d.connect(5).is_err());
        }
        assert_eq!(opens(&s), 1);
        s.open.set(false);
        d.end(4).unwrap();
        s.generation.set(5);
        assert_eq!(d.connect(5), Ok(PAIR));
    }
}

#[test]
fn another_device_or_reason_ends_the_check_at_the_first_try() {
    use RefusalReason::*;
    use RefusalStep::*;
    for why in [
        Some(speakers(PlaybackChanged)),
        Some(speakers(PlaybackDefault)),
        Some(speakers(PlaybackMissing)),
        Some(speakers(PlaybackWatch)),
        Some(OwnerPlayback.into()),
        Some(OwnerIdentity.at(PlaybackSetting)),
        Some(ChildAudio.at(PlaybackSetting)),
        None,
    ] {
        for named in [false, true] {
            let (mut d, s) = fixture();
            s.stirs.set(1);
            s.stirred.set(why);
            s.named.set(named);
            let error = d.connect(4).unwrap_err();
            d.end(4).unwrap();
            assert_eq!(opens(&s), 1, "{why:?}");
            assert!(!d.opens_once_more(&error), "{why:?}");
        }
    }
    // The first reason counts, whatever the owner adds when it is asked to end.
    let (mut d, s) = fixture();
    s.stirs.set(1);
    s.stirred.set(Some(speakers(PlaybackSetting)));
    assert!(d.connect(4).is_err());
    d.end(4).unwrap();
    assert!(!d.opens_once_more(&ChildAudio.into_error()));
}

fn with_extras(trouble: &[Refusal]) -> (SupervisedDesktop<Fake>, Rc<State>, extras::Without) {
    let (d, s) = fixture();
    let without = extras::Without::default();
    let extras = extras::Extras::new(true, true, without.clone());
    assert!(s.extras.set(extras).is_ok());
    *s.trouble.borrow_mut() = trouble.to_vec();
    (d, s, without)
}

fn with_extras_prompted(
    trouble: &[Refusal],
) -> (SupervisedDesktop<Fake>, Rc<State>, extras::Without) {
    let (d, s) = prompted_fixture();
    let without = extras::Without::default();
    let extras = extras::Extras::new(true, true, without.clone());
    assert!(s.extras.set(extras).is_ok());
    *s.trouble.borrow_mut() = trouble.to_vec();
    (d, s, without)
}

#[test]
fn one_press_never_retries_silently_without_a_password_after_an_audio_failure() {
    let (mut d, s, without) = with_extras_prompted(&[RefusalReason::ChildMicrophone.into()]);
    assert_eq!(
        d.connect(4),
        Err(RefusalReason::ChildMicrophone.into_error())
    );
    assert_eq!(s.prompts.borrow().as_slice(), [true]);
    assert!(d.prompted());
    d.end(4).unwrap();
    assert!(!d.opens_once_more(&RefusalReason::ChildMicrophone.into_error()));
    assert_eq!(without.get(), extras::Missing::default());
}

/// Fault 2 replay: password opens the child session, first-sound speakers stir
/// during recheck and report `owner_playback/playback_setting/1030624854` on End.
/// The supervisor must not start a silent generation 2 without a password and must
/// surface the owner's sound-changed refusal instead of losing it behind Unavailable.
#[test]
fn a_prompted_check_whose_speakers_stir_stops_honestly_without_a_silent_retry() {
    let stirred = Refusal {
        status: Some(1_030_624_854),
        ..RefusalReason::OwnerPlayback.at(RefusalStep::PlaybackSetting)
    };
    let (mut d, s, _) = with_extras_prompted(&[]);
    assert_eq!(d.connect(4), Ok(PAIR));
    assert!(d.prompted());
    assert_eq!(s.prompts.borrow().as_slice(), [true]);
    // Recorded order: owner Check fails (unspecified), End reports PlaybackSetting.
    s.stirs.set(1);
    s.stirred.set(Some(stirred));
    s.named.set(false);
    let err = d.recheck(4).unwrap_err();
    assert_eq!(err, ProviderError::Unavailable);
    d.end(4).unwrap();
    assert!(!d.opens_once_more(&err));
    assert_eq!(d.refusal(&err), Some(stirred));
    assert!(sound_changed(stirred));
    assert_eq!(opens(&s), 1);
    assert_eq!(s.prompts.borrow().as_slice(), [true]);
}

/// RL#332: one setting of the PC's own speakers kept everything shut.
#[test]
fn a_session_opens_without_the_extras_this_pc_cant_keep_private() {
    use RefusalReason::*;
    let default = OwnerPlayback.at(RefusalStep::PlaybackDefault);
    for (trouble, asked, missing) in [
        (vec![], vec![(true, true)], (None, None)),
        (
            vec![default],
            vec![(true, true), (false, true)],
            (Some(default), None),
        ),
        (
            vec![ChildMicrophone.into()],
            vec![(true, true), (true, false)],
            (None, Some(ChildMicrophone.into())),
        ),
        (
            vec![default, OwnerMicrophone.into()],
            vec![(true, true), (false, true), (false, false)],
            (Some(default), Some(OwnerMicrophone.into())),
        ),
        // The sound device inside belongs to both, and the sound goes first.
        (
            vec![ChildAudio.into()],
            vec![(true, true), (false, true), (false, false)],
            (Some(ChildAudio.into()), Some(ChildAudio.into())),
        ),
    ] {
        let (mut d, s, without) = with_extras(&trouble);
        assert_eq!(d.connect(4), Ok(PAIR), "{trouble:?}");
        assert_eq!(*s.asked.borrow(), asked);
        let now = without.get();
        assert_eq!((now.playback, now.microphone), missing);
        // Each session before the one that stays was proven closed before the next one opened.
        let events = s.events.borrow();
        let order: Vec<_> = events
            .iter()
            .filter(|e| ["owner", "closed"].contains(e))
            .collect();
        assert_eq!(order.len(), asked.len() * 2 - 1);
        assert!(order.chunks(2).all(|pair| *pair[0] == "owner"));
    }
}

/// Somebody put the PC's speakers right between two sessions: nobody has to press anything.
#[test]
fn the_next_session_tries_the_speakers_of_the_pc_again_but_not_what_failed_inside() {
    use RefusalReason::*;
    let (mut d, s, without) = with_extras(&[OwnerPlayback.into(), ChildMicrophone.into()]);
    d.connect(4).unwrap();
    d.end(4).unwrap();
    s.trouble.borrow_mut().clear();
    s.asked.borrow_mut().clear();
    s.generation.set(5);
    d.connect(5).unwrap();
    assert_eq!(*s.asked.borrow(), [(true, false)]);
    assert_eq!(without.get().playback, None);
    assert_eq!(without.get().microphone, Some(ChildMicrophone.into()));
}

/// Own session, mouse and keyboard stay hard checks, and so does a sound device that is still
/// there although the session was asked for without any.
#[test]
fn nothing_but_an_extra_is_gone_without() {
    use RefusalReason::*;
    for why in [
        OwnerConsole,
        OwnerSignIn,
        OwnerIdentity,
        OwnerRedirection,
        OwnerSecurityKey,
        ChildDesktop,
        ClipboardHistory,
        ClipboardPrivacy,
        WorkerCheck,
    ] {
        let (mut d, s, without) = with_extras(&[why.into()]);
        assert_eq!(d.connect(4), Err(why.into_error()), "{why}");
        assert_eq!(s.asked.borrow().len(), 1);
        assert_eq!(without.get(), extras::Missing::default());
        assert!(!d.opens_once_more(&why.into_error()));
    }
    let extras = extras::Extras::new(false, false, extras::Without::default());
    for why in [OwnerPlayback, ChildAudio, OwnerMicrophone, ChildMicrophone] {
        assert!(!extras.go_without(why.into()), "{why}");
    }
    // Nothing opens beside a session that Windows still shows.
    let (mut d, s, _) = with_extras(&[ChildAudio.into()]);
    s.open.set(true);
    assert_eq!(d.connect(4), Err(ChildAudio.into_error()));
    assert_eq!(opens(&s), 1);
}

#[test]
fn speakers_that_only_stirred_get_one_more_try_with_sound() {
    let stirred = speakers(RefusalStep::PlaybackLate);
    let (mut d, s, without) = with_extras(&[stirred]);
    d.connect(4).unwrap();
    assert_eq!(
        *s.asked.borrow(),
        [(true, true), (true, true), (false, true)]
    );
    assert_eq!(without.get().playback, Some(stirred));
}

/// Windows stirs its virtual speakers now and then. That one try belongs to each session, or the
/// second time on a PC that stays on would cost the sound.
#[test]
fn every_later_session_has_that_one_more_try_too() {
    let (mut d, s, without) = with_extras(&[]);
    for generation in 4..7 {
        s.trouble.borrow_mut().clear();
        s.asked.borrow_mut().clear();
        s.stirs.set(1);
        s.stirred.set(Some(speakers(RefusalStep::PlaybackSetting)));
        s.generation.set(generation);
        d.connect(generation).unwrap();
        assert_eq!(*s.asked.borrow(), [(true, true), (true, true)]);
        assert_eq!(without.get(), extras::Missing::default());
        d.end(generation).unwrap();
    }
}

/// The check loses its speakers while it looks at the open session: what it gives up then stays
/// given up for its next try, however often the speakers stirred before.
#[test]
fn a_check_goes_on_without_an_extra_that_fails_while_the_session_is_open() {
    use RefusalReason::*;
    let (mut d, s, without) = with_extras(&[]);
    s.stirs.set(1);
    s.stirred.set(Some(speakers(RefusalStep::PlaybackSetting)));
    d.connect(4).unwrap();
    d.end(4).unwrap();
    let default = OwnerPlayback.at(RefusalStep::PlaybackDefault);
    assert!(d.opens_once_more(&speakers(RefusalStep::PlaybackLate).into_error()));
    for (generation, why, asked) in [
        (5, default, (true, true)),
        (6, ChildMicrophone.into(), (false, true)),
    ] {
        s.asked.borrow_mut().clear();
        s.generation.set(generation);
        d.connect(generation).unwrap();
        assert_eq!(*s.asked.borrow(), [asked]);
        d.end(generation).unwrap();
        assert!(d.opens_once_more(&why.into_error()), "{why}");
    }
    s.asked.borrow_mut().clear();
    s.generation.set(7);
    d.connect(7).unwrap();
    assert_eq!(*s.asked.borrow(), [(false, false)]);
    assert_eq!(without.get().playback, Some(default));
    d.end(7).unwrap();
    // Nothing is left to go without, and nothing was noted for a session that won't come.
    let noted = without.get();
    assert!(!d.opens_once_more(&default.into_error()));
    assert_eq!(without.get(), noted);
}

/// The check looks at an open session too. A session that is in use only ends.
#[test]
fn speakers_that_stir_in_an_open_session_end_it_and_only_the_check_opens_another() {
    for asks in [true, false] {
        let (mut d, s) = fixture();
        d.connect(4).unwrap();
        s.stirs.set(1);
        s.stirred.set(Some(speakers(RefusalStep::PlaybackSetting)));
        assert!(d.recheck(4).is_err());
        let error = d.recheck(4).unwrap_err();
        d.end(4).unwrap();
        assert_eq!(opens(&s), 1);
        if asks {
            assert!(d.opens_once_more(&error));
            continue;
        }
        // A later session keeps nothing of the last one's reason.
        s.generation.set(5);
        d.connect(5).unwrap();
        d.end(5).unwrap();
        assert!(!d.opens_once_more(&error));
    }
}

#[test]
fn replacement_lost_checks_or_stale_replies_permanently_fence_the_generation() {
    for fail in [
        "stale",
        "different",
        "child_check",
        "parent_check",
        "before",
        "after",
    ] {
        let (mut d, s) = fixture();
        d.connect(4).unwrap();
        s.fail.set(fail);
        assert!(d.recheck(4).is_err());
        s.fail.set("");
        assert!(d.session_evidence(4).is_err());
        d.end(4).unwrap();
    }
}

#[test]
fn only_explicit_cleanup_sends_end_and_lost_acknowledgement_is_never_replayed() {
    let (mut d, s) = fixture();
    d.connect(4).unwrap();
    drop(d);
    assert!(!s.events.borrow().contains(&"end"));
    // Whatever fails, the next tries go on while Windows still shows the session, and end with it.
    for (fail, stopped) in [
        ("reap_worker", false),
        ("reap_owner", true),
        ("closed", false),
        ("lost_end", true),
        ("wrong_end", true),
    ] {
        let (mut d, s) = fixture();
        d.connect(4).unwrap();
        s.fail.set(fail);
        s.open.set(true);
        assert!(d.end(4).is_err());
        assert_eq!(s.events.borrow().contains(&"end"), fail != "reap_worker");
        s.fail.set("");
        for _ in 0..2 {
            assert!(d.recheck(4).is_err());
            assert!(d.end(4).is_err(), "{fail}: Windows still shows the session");
            assert!(d.owner.is_some() && d.connect(5).is_err());
        }
        s.open.set(false);
        d.end(4).unwrap();
        assert!(d.owner.is_none() && d.worker.is_none());
        let events = s.events.borrow();
        assert_eq!(events.iter().filter(|e| **e == "end").count(), 1, "{fail}");
        assert_eq!(events.contains(&"stop_owner"), stopped, "{fail}");
    }
}

#[test]
fn a_sign_out_that_windows_finishes_late_still_ends_work() {
    for fail in ["end", "lost_end", "reap_owner"] {
        // An explicit refusal leaves the helper available to continue. Only
        // a lost reply or failed reap needs a wait here.
        let first = if fail == "end" { "look" } else { "closed" };
        // Closed by the time the host looks itself.
        let (mut d, s) = fixture();
        d.connect(4).unwrap();
        s.fail.set(fail);
        d.end(4).unwrap();
        assert_eq!(s.events.borrow().last(), Some(&first), "{fail}");
        assert!(d.owner.is_none() && d.recheck(4).is_err());
        // Closed only at a later try. Later checks never wait.
        let (mut d, s) = fixture();
        d.connect(4).unwrap();
        s.fail.set(fail);
        s.open.set(true);
        assert!(d.end(4).is_err());
        assert_eq!(s.events.borrow().last(), Some(&first), "{fail}");
        assert!(d.end(4).is_err());
        assert_eq!(s.events.borrow().last(), Some(&"look"), "{fail}");
        s.open.set(false);
        d.end(4).unwrap();
        assert!(d.owner.is_none());
    }
}

#[test]
fn a_helper_that_could_not_sign_out_yet_is_asked_again() {
    let (mut d, s) = fixture();
    d.connect(4).unwrap();
    s.fail.set("end");
    s.open.set(true);
    assert!(d.end(4).is_err());
    s.fail.set("");
    s.open.set(false);
    d.end(4).unwrap();
    let events = s.events.borrow();
    assert_eq!(events.iter().filter(|e| **e == "end").count(), 2);
    assert!(events.ends_with(&["end", "reap_owner", "closed"]));
    assert!(!events.contains(&"stop_owner"));
}

#[test]
fn a_worker_ended_for_its_silence_is_sent_nothing_more_before_the_sign_out() {
    let (mut d, s) = fixture();
    d.connect(4).unwrap();
    assert!(d.end_worker(5).is_err());
    s.events.borrow_mut().clear();
    s.fail.set("reap_worker");
    assert!(d.end_worker(4).is_err());
    s.fail.set("");
    d.end_worker(4).unwrap();
    assert!(d.recheck(4).is_err(), "nothing vouches for it now");
    d.end(4).unwrap();
    assert_eq!(
        *s.events.borrow(),
        [
            "reap_worker",
            "reap_worker",
            "reap_worker",
            "end",
            "reap_owner",
            "closed"
        ]
    );
}

#[test]
fn launch_requests_require_a_bound_worker_and_ordinary_refusal_preserves_it() {
    let scope = ApprovalScope::new(
        crate::workstation::AttachmentId(uuid::Uuid::new_v4()),
        crate::workstation::PresentationId::new(),
    );
    let command = Command::ApplicationLaunch {
        request: LaunchRequest::Prepare {
            application_id: 8,
            scope,
        },
    };
    for role in [Role::Owner, Role::Worker] {
        assert!(
            Responder::new(role)
                .answer(req(1, command.clone()), |_, _| panic!())
                .is_err()
        );
    }
    let mut worker = Responder::new(Role::Worker);
    worker
        .answer(
            req(
                1,
                Command::Enter {
                    parent: 1,
                    child: 7,
                },
            ),
            |_, _| Ok(Status::Ready {}),
        )
        .unwrap();
    worker
        .answer(req(2, command.clone()), |_, _| {
            Ok(Status::ApplicationLaunch {
                reply: LaunchReply::Unavailable {},
            })
        })
        .unwrap();
    worker
        .answer(req(3, Command::Check {}), |_, _| Ok(Status::Checked {}))
        .unwrap();
    assert!(worker.answer(req(2, command), |_, _| panic!()).is_err());
    assert!(worker.finished());
}

fn fixture_provision(id: u64) -> Provision {
    use butterpollo_media_policy::{rtsp::Negotiated, workstation::app_video::AppVideo};
    let negotiated = Negotiated {
        whole_frames: true,
        ..Default::default()
    };
    let config = butterpollo_config::config::Config::parse(
        "encoder = qsv\nprivate_setting = omitted_value\n",
    )
    .unwrap();
    let video = AppVideo::project(&negotiated, &config).unwrap();
    Provision::new(id, 4, [id as u8; 32], video).unwrap()
}

#[test]
fn provision_is_worker_only_bounded_strict_and_bound_to_one_receipt() {
    let app = fixture_provision(u64::MAX);
    let command = Command::ProvisionApplication {
        approval: Box::new(app.clone()),
    };
    let bytes = serde_json::to_string(&Request {
        generation: u64::MAX,
        sequence: u64::MAX,
        command: command.clone(),
    })
    .unwrap();
    assert!(bytes.len() <= 4096 && !bytes.contains("omitted_value"));
    let encoded = serde_json::to_value(req(2, command.clone())).unwrap();
    for field in ["path", "args", "pid", "host", "password"] {
        let mut bad = encoded.clone();
        bad["command"]["approval"][field] = 3.into();
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }
    for role in [Role::Owner, Role::Worker] {
        let mut helper = Responder::new(role);
        assert!(
            helper
                .answer(req(1, command.clone()), |_, _| panic!())
                .is_err()
        );
    }
    let mut owner = Responder::new(Role::Owner);
    owner
        .answer(
            req(
                1,
                Command::Open {
                    parent: 1,
                    prompt: false,
                },
            ),
            |_, _| Ok(Status::Connected { child: 7 }),
        )
        .unwrap();
    owner
        .answer(req(2, Command::Pin { pid: 3, created: 7 }), |_, _| {
            Ok(Status::Pinned { logon: 4 })
        })
        .unwrap();
    assert!(
        owner
            .answer(req(3, command.clone()), |_, _| panic!())
            .is_err()
    );
    for handle in [0, 1, 2, 7, u64::MAX - 3, u64::MAX] {
        let mut bad = encoded.clone();
        bad["command"]["approval"]["handle"] = handle.into();
        let mut worker = Responder::new(Role::Worker);
        worker
            .answer(
                req(
                    1,
                    Command::Enter {
                        parent: 1,
                        child: 7,
                    },
                ),
                |_, _| Ok(Status::Ready {}),
            )
            .unwrap();
        assert!(
            worker
                .answer(serde_json::from_value(bad).unwrap(), |_, _| panic!())
                .is_err()
        );
    }
    let other = fixture_provision(u64::MAX);
    assert!(phase_after(4, command.clone(), Status::Provisioned { key: other.key }).is_err());
    let unopened = |key| Status::Unopened { key, error: None };
    assert!(phase_after(4, command.clone(), unopened(other.key)).is_err());
    assert!(phase_after(4, command.clone(), unopened(app.key)).is_ok());
    assert!(phase_after(4, command, Status::Withdrawn { key: app.key }).is_err());
    let mut approvals = Approvals::default();
    approvals.insert(&app).unwrap();
    assert!(approvals.withdraw(other.key).is_err());
    approvals.withdraw(app.key).unwrap();
    assert!(approvals.insert(&other).is_err());
    assert!(approvals.withdraw(app.key).is_err());
    let mut reused = fixture_provision(7);
    reused.key = app.key;
    assert!(approvals.insert(&reused).is_err());
    assert!(approvals.insert(&fixture_provision(255)).is_err());
}

#[test]
fn partial_or_unacknowledged_provision_never_publishes_worker_and_rolls_back() {
    for fail in [
        "duplicate",
        "provision",
        "stale_approval",
        "duplicate_id",
        "alias",
        "capacity",
    ] {
        let (mut host, state) = fixture();
        *state.apps.borrow_mut() = match fail {
            "duplicate_id" => vec![7, 7],
            "alias" => vec![7, 263],
            "capacity" => (1..=MAX_APPLICATIONS as u64 + 1).collect(),
            _ => vec![7],
        };
        state.fail.set(fail);
        assert!(host.connect(4).is_err(), "{fail}");
        assert!(host.pinned_worker(4).is_err());
        assert!(host.recheck(4).is_err());
        host.end(4).unwrap();
        let events = state.events.borrow();
        assert!(events.ends_with(&["reap_worker", "end", "reap_owner", "closed"]));
        if fail == "capacity" {
            assert!(!events.contains(&"duplicate"));
        }
    }
}

/// A game's worker looks at the controllers before it takes the game's program.
#[test]
fn a_worker_that_refuses_the_program_says_why() {
    let (mut host, state) = fixture();
    *state.apps.borrow_mut() = vec![7];
    state.fail.set("controller");
    assert_eq!(
        host.connect(4).unwrap_err(),
        RefusalReason::PcController.into_error()
    );
}

/// The host has a say before the worker creates anything, and none after that. A start that is
/// held back changes nothing: the session goes on and the next request is asked about again.
#[test]
fn a_start_that_is_held_back_never_reaches_the_worker() {
    use crate::workstation::{
        AccessPath, Attachment, AttachmentId, PresentationId, Role as Member,
        provider::ProviderSession,
    };
    let (mut host, state) = fixture();
    *state.apps.borrow_mut() = vec![7];
    host.connect(4).unwrap();
    let publisher = Attachment {
        id: AttachmentId(uuid::Uuid::new_v4()),
        device: "device".into(),
        role: Member::Control,
        path: AccessPath::Lan,
        presentation: PresentationId::new(),
        generation: 4,
        input_generation: None,
        viewer: None,
    };
    let provider = ProviderSession {
        generation: 4,
        identity: host.session_evidence(4).unwrap().target,
    };
    let surface = Surface::of(publisher, provider);
    let prepare = LaunchRequest::Prepare {
        application_id: 7,
        scope: ApprovalScope::for_surface(&surface),
    };
    // Only what concerns the start, without the checks around every request.
    let steps = || {
        let mut events = state.events.borrow_mut();
        events
            .drain(..)
            .filter(|event| ["ask", "prepare", "start", "runs", "cancel"].contains(event))
            .collect::<Vec<_>>()
    };
    steps();

    state.held.set(true);
    let reply = host.application_launch(&surface, prepare, || true).unwrap();
    assert!(reply == LaunchReply::Unavailable {});
    assert_eq!(steps(), ["ask"]);

    // Nobody is asked about a start that isn't allowed any more.
    let reply = host
        .application_launch(&surface, prepare, || false)
        .unwrap();
    assert!(reply == LaunchReply::Unavailable {});
    assert!(steps().is_empty());

    state.held.set(false);
    let LaunchReply::Prepared { ticket } =
        host.application_launch(&surface, prepare, || true).unwrap()
    else {
        panic!("not prepared")
    };
    assert_eq!(steps(), ["ask", "prepare"]);
    // Prepared is decided: asking again here would end the whole session with the answer no.
    state.held.set(true);
    let start = LaunchRequest::Start { ticket };
    let reply = host.application_launch(&surface, start, || true).unwrap();
    assert!(reply == LaunchReply::Started { ticket });
    assert_eq!(steps(), ["start", "runs"]);

    state.held.set(false);
    let LaunchReply::Prepared { ticket } =
        host.application_launch(&surface, prepare, || true).unwrap()
    else {
        panic!("not prepared")
    };
    let cancel = LaunchRequest::Cancel { ticket };
    host.application_launch(&surface, cancel, || true).unwrap();
    assert_eq!(steps(), ["ask", "prepare", "cancel"]);
    host.end(4).unwrap();
}

/// Rubylight#341: a program the limited worker can't open ended the whole start.
#[test]
fn a_program_the_worker_cannot_open_leaves_the_others_usable() {
    let (mut host, state) = fixture();
    *state.apps.borrow_mut() = vec![7, 8];
    state.fail.set("unopened");
    host.connect(4).unwrap();
    assert_eq!(host.unopened_applications(), &[7]);
    assert!(host.approval(4, 7).is_none() && host.approval(4, 8).is_some());
    assert!(host.recheck(4).is_ok());
    // The next worker may be able to open it, so the approval itself stays.
    assert_eq!(&*state.apps.borrow(), &[7, 8]);
    host.end(4).unwrap();
}

/// An updater may have the program open, or it is gone since the last session.
#[test]
fn a_program_that_is_gone_is_left_out_of_one_session_only() {
    let (mut host, state) = fixture();
    *state.apps.borrow_mut() = vec![7, 8, 9];
    state.fail.set("gone");
    host.connect(4).unwrap();
    assert_eq!(host.unopened_applications(), &[8]);
    assert_eq!(&*state.left_out.borrow(), &[8]);
    let open = |host: &SupervisedDesktop<Fake>, generation| {
        [7, 8, 9].map(|id| host.approval(generation, id).is_some())
    };
    assert_eq!(open(&host, 4), [true, false, true]);
    host.end(4).unwrap();

    // This launcher forgets its programs at the end, the installed one keeps them.
    *state.apps.borrow_mut() = vec![7, 8, 9];
    state.fail.set("");
    state.generation.set(5);
    host.connect(5).unwrap();
    assert!(state.left_out.borrow().is_empty());
    assert_eq!(open(&host, 5), [true; 3]);
    host.end(5).unwrap();
}

/// Only a refusal about the program itself lets the worker go on.
#[test]
fn a_worker_answers_for_a_program_it_cannot_open_and_ends_for_anything_else() {
    struct Child;
    impl HelperPlatform for Child {
        type Worker = ();
        type Peer = ();
        fn owner(&self, _: u32, _: bool) -> Result<RetainedDesktop> {
            unreachable!()
        }
        fn enter(&self, _: ChildSessions) -> Result<()> {
            Ok(())
        }
        fn pin(&self, _: ChildSessions, _: u32, _: u64) -> Result<((), u64)> {
            unreachable!()
        }
        fn check_peer(&self, _: &()) -> Result<()> {
            unreachable!()
        }
        fn check_worker(&self, _: &()) -> Result<()> {
            Ok(())
        }
    }
    struct Programs;
    impl WorkerHandler<()> for Programs {
        fn provision(&mut self, _: &(), approval: Provision) -> Result<()> {
            match approval.into_parts().0 {
                7 => Err(Refusal {
                    status: Some(5),
                    ..RefusalReason::Application.into()
                }
                .into_error()),
                8 => Ok(()),
                _ => Err(RefusalReason::WorkerCheck.into_error()),
            }
        }
        fn launch(&mut self, _: &(), _: u64, _: LaunchRequest) -> Result<LaunchReply> {
            unreachable!()
        }
        fn select(
            &mut self,
            _: &(),
            _: u64,
            _: ApprovalScope,
            _: Application,
        ) -> Result<Selection> {
            unreachable!()
        }
        fn bind(&mut self, _: &(), _: Binding) -> Result<()> {
            unreachable!()
        }
    }
    let mut worker = Endpoint::new(Role::Worker, Child);
    let ChildSessions { parent, child } = PAIR;
    worker
        .answer(req(1, Command::Enter { parent, child }))
        .unwrap();
    let mut open = |sequence, id| {
        let approval = Box::new(fixture_provision(id));
        let key = approval.key;
        let request = req(sequence, Command::ProvisionApplication { approval });
        let reply = worker.answer_with_worker(request, Some(&mut Programs));
        (key, reply.unwrap().status)
    };
    let (key, status) = open(2, 7);
    assert!(
        status
            == Status::Unopened {
                key,
                error: Some(5)
            }
    );
    let (key, status) = open(3, 8);
    assert!(status == Status::Provisioned { key });
    let (_, status) = open(4, 9);
    assert!(matches!(status, Status::Refused { .. }));
}

/// A worker that can only be stopped answers on none of its other pipes, so the host waited 12 s
/// there and 10 s more for its clean-up. It ends itself. One that says no and goes on stays.
#[test]
fn only_a_worker_that_can_do_nothing_more_ends_itself() {
    struct Child<'a>(&'a std::cell::Cell<bool>);
    impl HelperPlatform for Child<'_> {
        type Worker = ();
        type Peer = ();
        fn owner(&self, _: u32, _: bool) -> Result<RetainedDesktop> {
            unreachable!()
        }
        fn enter(&self, _: ChildSessions) -> Result<()> {
            self.check_worker(&())
        }
        fn pin(&self, _: ChildSessions, _: u32, _: u64) -> Result<((), u64)> {
            unreachable!()
        }
        fn check_peer(&self, _: &()) -> Result<()> {
            unreachable!()
        }
        fn check_worker(&self, _: &()) -> Result<()> {
            require(self.0.get())
        }
    }
    /// Has no window and starts nothing.
    struct Nothing;
    impl WorkerHandler<()> for Nothing {
        fn provision(&mut self, _: &(), _: Provision) -> Result<()> {
            Err(RefusalReason::Application.into_error())
        }
        fn launch(&mut self, _: &(), _: u64, _: LaunchRequest) -> Result<LaunchReply> {
            Err(ProviderError::Unavailable)
        }
        fn select(
            &mut self,
            _: &(),
            _: u64,
            _: ApprovalScope,
            _: Application,
        ) -> Result<Selection> {
            Err(ProviderError::Unavailable)
        }
        fn bind(&mut self, _: &(), _: Binding) -> Result<()> {
            Err(ProviderError::Unavailable)
        }
    }
    let scope = ApprovalScope::new(
        crate::workstation::AttachmentId(uuid::Uuid::new_v4()),
        crate::workstation::PresentationId::new(),
    );
    let ChildSessions { parent, child } = PAIR;
    let enter = || req(1, Command::Enter { parent, child });
    let well = std::cell::Cell::new(true);

    // A start that is refused is answered in words, and the host stops the worker then.
    well.set(false);
    let mut worker = Endpoint::new(Role::Worker, Child(&well));
    assert!(!worker.lost());
    assert!(worker.answer(enter()).unwrap().is_refused() && !worker.lost());
    worker.answer(req(2, Command::Stop {})).unwrap();
    assert!(worker.finished() && !worker.lost());

    well.set(true);
    let entered = || {
        let mut worker = Endpoint::new(Role::Worker, Child(&well));
        worker.answer(enter()).unwrap();
        worker
    };
    // Every no after which it goes on.
    let mut worker = entered();
    let application = Application {
        id: 8,
        reopen: None,
    };
    for (sequence, command) in (2..).zip([
        Command::Check {},
        Command::ProvisionApplication {
            approval: Box::new(fixture_provision(7)),
        },
        Command::ApplicationLaunch {
            request: LaunchRequest::Prepare {
                application_id: 7,
                scope,
            },
        },
        Command::SelectVideo { application, scope },
        Command::BindVideo {
            pipe: [4; 16],
            selection: Selection::new(4, scope).unwrap(),
        },
        Command::Check {},
    ]) {
        let reply = worker.answer_with_worker(req(sequence, command), Some(&mut Nothing));
        assert!(!reply.unwrap().is_refused() && !worker.lost(), "{sequence}");
    }
    worker.heartbeat();
    assert!(!worker.lost());
    // Stopped, it leaves in good order.
    worker.answer(req(8, Command::Stop {})).unwrap();
    assert!(worker.finished() && !worker.lost());

    // The host's look finds the session gone first, or the worker's own does.
    let mut worker = entered();
    well.set(false);
    assert!(
        worker
            .answer(req(2, Command::Check {}))
            .unwrap()
            .is_refused()
    );
    assert!(worker.lost() && worker.bound_worker().is_none());
    well.set(true);
    let mut worker = entered();
    well.set(false);
    worker.heartbeat();
    assert!(worker.lost());
}

#[test]
fn local_withdrawal_is_generation_bound_and_lost_ack_retires_the_worker() {
    for fail in ["", "lost_withdrawal"] {
        let (mut host, state) = fixture();
        *state.apps.borrow_mut() = vec![7, 8];
        host.connect(4).unwrap();
        let key = host.approval(4, 7).unwrap();
        assert!(host.withdraw_application(5, key).is_err());
        state.fail.set(fail);
        assert_eq!(host.withdraw_application(4, key).is_ok(), fail.is_empty());
        assert!(host.withdraw_application(4, key).is_err());
        assert!(host.approval(4, 7).is_none());
        assert!(host.approval(4, 8).is_some());
        assert_eq!(&*state.apps.borrow(), &[8]);
        assert_eq!(host.recheck(4).is_ok(), fail.is_empty());
        host.end(4).unwrap();
    }
}

#[test]
fn refusal_reason_propagates_fixed_codes_and_strips_arbitrary_diagnostics() {
    for reason in [
        RefusalReason::ClipboardHistory,
        RefusalReason::ChildMicrophone,
    ] {
        let mut worker = Responder::new(Role::Worker);
        let reply = worker
            .answer(
                req(
                    1,
                    Command::Enter {
                        parent: 1,
                        child: 7,
                    },
                ),
                |_, _| Err(reason.into_error()),
            )
            .unwrap();
        assert!(reply.is_refused());
        assert_eq!(reply.refusal(), Some(reason.into()));
        let wire = serde_json::to_string(&reply).unwrap();
        assert!(wire.contains(&format!("\"{}\"", reason.code())));
        let decoded: Reply = serde_json::from_str(&wire).unwrap();
        assert_eq!(decoded.refusal(), Some(reason.into()));
    }

    // Arbitrary OS/identity strings must never cross the helper pipe.
    let mut secret_worker = Responder::new(Role::Worker);
    let stripped = secret_worker
        .answer(
            req(
                1,
                Command::Enter {
                    parent: 1,
                    child: 7,
                },
            ),
            |_, _| Err(ProviderError::failed("S-1-5-21-secret-user-sid")),
        )
        .unwrap();
    assert!(stripped.is_refused());
    assert_eq!(stripped.refusal(), None);
    let stripped_wire = serde_json::to_string(&stripped).unwrap();
    assert!(!stripped_wire.contains("secret"));
    assert!(!stripped_wire.contains("reason"));
}

#[test]
fn owner_open_refusal_round_trips_only_fixed_reasons_and_still_allows_cleanup() {
    for reason in [
        RefusalReason::OwnerConsole,
        RefusalReason::OwnerControl,
        RefusalReason::OwnerSignIn,
        RefusalReason::OwnerIdentity,
        RefusalReason::OwnerRedirection,
        RefusalReason::OwnerPlayback,
        RefusalReason::OwnerMicrophone,
        RefusalReason::OwnerSecurityKey,
    ] {
        let (mut desktop, state) = fixture();
        state.open_error.set(Some(reason.into_error()));
        assert_eq!(serde_json::to_value(reason).unwrap(), reason.code());
        assert_eq!(desktop.connect(4), Err(reason.into_error()));
        desktop.end(4).unwrap();
        assert_eq!(
            *state.events.borrow(),
            ["owner", "open", "end", "reap_owner", "closed"]
        );
    }
    // The step and one number survive the same trip.
    let refusal = Refusal {
        status: Some(2055),
        ..RefusalReason::OwnerSignIn.at(RefusalStep::Disconnected)
    };
    let (mut desktop, state) = fixture();
    state.open_error.set(Some(refusal.into_error()));
    let error = desktop.connect(4).unwrap_err();
    assert_eq!(Refusal::from_error(&error), Some(refusal));
    assert_eq!(
        RefusalReason::from_error(&error),
        Some(RefusalReason::OwnerSignIn)
    );
    desktop.end(4).unwrap();
    // A sign-in failure can retain the extended reason in the same one-number envelope.
    let extended = Refusal {
        status: Some(5),
        ..RefusalReason::OwnerSignIn.at(RefusalStep::Disconnected2055)
    };
    let (mut desktop, state) = fixture();
    state.open_error.set(Some(extended.into_error()));
    let error = desktop.connect(4).unwrap_err();
    assert_eq!(Refusal::from_error(&error), Some(extended));
    desktop.end(4).unwrap();
    // A non-allowlisted error must produce the same reasonless refusal
    // as an older helper, even if its text begins with a valid code.
    let (mut desktop, state) = fixture();
    state.open_error.set(Some(ProviderError::failed(
        r"owner_sign_in C:\Users\private",
    )));
    assert_eq!(desktop.connect(4), Err(ProviderError::Unavailable));
    desktop.end(4).unwrap();
}

#[test]
fn a_refusal_reads_back_only_the_exact_text_it_writes() {
    let texts = |refusal: Refusal| {
        assert_eq!(Refusal::from_error(&refusal.into_error()), Some(refusal));
        refusal.to_string()
    };
    for &reason in RefusalReason::ALL {
        assert_eq!(texts(reason.into()), reason.code());
        assert_eq!(serde_json::to_value(reason).unwrap(), reason.code());
    }
    for &step in RefusalStep::ALL {
        let refusal = RefusalReason::OwnerControl.at(step);
        assert_eq!(texts(refusal), format!("owner_control/{}", step.code()));
        assert_eq!(serde_json::to_value(step).unwrap(), step.code());
    }
    let mut refusal = Refusal::from(RefusalReason::OwnerSecurityKey);
    refusal.status = Some(-2147024891);
    assert_eq!(texts(refusal), "owner_security_key//-2147024891");
    for text in [
        "",
        "/",
        "owner_sign_in/",
        "owner_sign_in//",
        "owner_sign_in/unknown",
        "owner_sign_in/disconnected/",
        "owner_sign_in/disconnected/+2055",
        "owner_sign_in/disconnected/2055/private",
        "owner_sign_in/disconnected/99999999999",
        "owner_sign_in/disconnected private",
        " owner_sign_in",
    ] {
        assert_eq!(
            Refusal::from_error(&ProviderError::failed(text)),
            None,
            "{text}"
        );
    }
}

#[test]
fn sound_settle_waits_for_three_still_seconds_after_install_and_caps_at_twenty() {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    fn run(
        initial_elapsed: Duration,
        live_until: Duration,
        mut sample: impl FnMut(Duration) -> Option<u32>,
    ) -> (SoundSettle, Duration) {
        let origin = Instant::now();
        let clock = Cell::new(origin + initial_elapsed);
        let outcome = wait_until_sound_still(
            origin,
            SOUND_STILL,
            SOUND_SETTLE_MAX,
            SOUND_SETTLE_POLL,
            || clock.get(),
            |step| clock.set(clock.get() + step),
            || clock.get().saturating_duration_since(origin) < live_until,
            || sample(clock.get().saturating_duration_since(origin)),
        );
        (outcome, clock.get().saturating_duration_since(origin))
    }

    // Already quiet from t=0: settles at exactly 3 s.
    assert_eq!(
        run(Duration::ZERO, Duration::from_secs(60), |_| Some(1)),
        (SoundSettle::Still, SOUND_STILL)
    );

    // Driver installing (None) until t=4 s, then a default switch at t=5 s,
    // then still: finishes at t=8 s (3 s after the last change).
    assert_eq!(
        run(Duration::ZERO, Duration::from_secs(60), |t| {
            if t < Duration::from_secs(4) {
                None
            } else if t < Duration::from_secs(5) {
                Some(1)
            } else {
                Some(2)
            }
        }),
        (SoundSettle::Still, Duration::from_secs(8))
    );

    // A PC whose sound never rests hits the 20 s cap and proceeds as today.
    let mut seq = 0u32;
    assert_eq!(
        run(Duration::ZERO, Duration::from_secs(60), |_| {
            seq += 1;
            Some(seq)
        }),
        (SoundSettle::TimedOut, SOUND_SETTLE_MAX)
    );

    // A late change at t=18.5 s (after earlier churn) cannot extend past the 20 s total cap.
    assert_eq!(
        run(Duration::ZERO, Duration::from_secs(60), |t| {
            if t < Duration::from_millis(18_500) {
                Some((t.as_millis() / 500) as u32)
            } else {
                Some(999)
            }
        }),
        (SoundSettle::TimedOut, SOUND_SETTLE_MAX)
    );

    // Time already spent installing the driver counts toward the 20 s total cap.
    assert_eq!(
        run(Duration::from_secs(19), Duration::from_secs(60), |_| Some(
            7
        )),
        (SoundSettle::TimedOut, SOUND_SETTLE_MAX)
    );

    // Stopping the host cancels the wait immediately.
    assert_eq!(
        run(Duration::ZERO, Duration::from_secs(1), |_| None),
        (SoundSettle::Stopped, Duration::from_secs(1))
    );
}
