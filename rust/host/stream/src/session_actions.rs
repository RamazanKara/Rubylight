//! Session action execution and permission checks shared by `couch_menu`, `native_api`, and
//! `reconnect_tests`, decoupled from `axum` response types.

use crate::{quit::QuitTarget, session_control::CloseGame, state::Shared};
use butterpollo_session::error_catalog;
use butterpollo_session::{
    native::{self, LAUNCH, VIEW},
    session_state::Refusal,
    state::Client,
};
use rubylight_native_api::error::{ApiError, ErrorCode};

/// How soon a client retries after `session_busy`.
const BUSY_RETRY_MS: u64 = 1000;

/// A refused or failed request, answered with the error body of the native API spec.
#[derive(Debug)]
pub struct Failure {
    pub code: ErrorCode,
    pub message: String,
    pub setting: Option<String>,
    pub retry_after_ms: Option<u64>,
    /// Boxed, so the many `Result<_, Failure>` stay small.
    explained: Option<Box<Explained>>,
}

/// What the cause adds to the error body.
#[derive(Debug, Default)]
struct Explained {
    /// The cause's own headline; without one the body takes `error_catalog`'s.
    title: Option<String>,
    next_step: Option<String>,
    /// Codes and error chains, already redacted and cut by [`error_catalog::detail`].
    technical_detail: Option<String>,
}

impl Failure {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            setting: None,
            retry_after_ms: None,
            explained: None,
        }
    }

    /// The error chain goes in the technical detail, redacted; the host log has it whole.
    pub fn internal(what: &str, error: impl std::fmt::Display) -> Self {
        let detail = format!("{error:#}");
        tracing::error!(%error, "native API: {what}");
        Self::new(ErrorCode::Internal, format!("The host failed to {what}.")).with_detail(detail)
    }

    /// A headline and next step this cause knows better than its code; `None` leaves the next
    /// step out rather than taking the code's.
    pub fn explained(mut self, title: &str, next_step: Option<&str>) -> Self {
        let explained = self.explained.get_or_insert_with(Box::default);
        explained.title = Some(title.to_owned());
        explained.next_step = next_step.map(str::to_owned);
        self
    }

    /// The codes or error chain behind the failure, for a bug report.
    pub fn with_detail(mut self, detail: impl AsRef<str>) -> Self {
        self.explained
            .get_or_insert_with(Box::default)
            .technical_detail = Some(error_catalog::detail(detail.as_ref()));
        self
    }

    /// The error body: the message as it was, with the title and next step of the cause, else
    /// of the known failure in the technical detail, else of the code.
    pub fn into_api_error(self) -> ApiError {
        let mut error = ApiError::new(self.code, self.message);
        error.setting = self.setting;
        error.retry_after_ms = self.retry_after_ms;
        if let Some(explained) = self.explained {
            let Explained {
                title,
                next_step,
                technical_detail,
            } = *explained;
            error.title = title;
            error.next_step = next_step;
            error.technical_detail = technical_detail;
        }
        error_catalog::explain(error)
    }

    pub fn code(&self) -> ErrorCode {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Name the setting the error is about.
    pub fn for_setting(mut self, id: &str) -> Self {
        self.setting = Some(id.to_owned());
        self
    }

    pub fn retry_after(mut self, milliseconds: u64) -> Self {
        self.retry_after_ms = Some(milliseconds);
        self
    }
}

impl From<crate::continue_here::Refused> for Failure {
    fn from(refused: crate::continue_here::Refused) -> Self {
        match refused {
            crate::continue_here::Refused::Session(refusal) => refusal.into(),
            // Nightjar matches this sentence to say it in the player's language.
            crate::continue_here::Refused::GuestsWatching => Self::new(
                ErrorCode::HostInUse,
                "Guests are watching the other device's stream.",
            ),
            // The words a join gets. Waiting until the PC is free would not help this device.
            crate::continue_here::Refused::Blocked => Self::new(
                ErrorCode::HostInUse,
                butterpollo_session::multiclient::REVOKED,
            )
            .explained("The PC is in use", None),
            crate::continue_here::Refused::Launch(message) => {
                Self::new(ErrorCode::HostInUse, message)
            }
        }
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::NoSession => Self::new(ErrorCode::NoSession, "There is no session."),
            Refusal::Busy => Self::new(
                ErrorCode::SessionBusy,
                "A launch or a stop is in progress. Try again in a moment.",
            )
            .retry_after(BUSY_RETRY_MS),
            Refusal::NotOwner => Self::new(
                ErrorCode::NotSessionOwner,
                "This session belongs to another device.",
            ),
        }
    }
}

/// `name` is the switch as the console's device editor labels it: the message sends the owner there.
pub fn permission_required(name: &str) -> Failure {
    Failure::new(
        ErrorCode::PermissionRequired,
        format!("Turn on {name} for this device in the Rubylight console."),
    )
}

pub(crate) const GUEST_SESSION: &str = "_guest_session";

fn guest_refusal(client: &Client, code: ErrorCode) -> Option<Failure> {
    client
        .extra
        .get(GUEST_SESSION)
        .is_some_and(|v| v == true)
        .then(|| {
            let message = "This action is unavailable while you play as a guest.";
            Failure::new(code, message).explained(message, None)
        })
}

pub fn permission_required_for(client: &Client, name: &str) -> Failure {
    guest_refusal(client, ErrorCode::PermissionRequired)
        .unwrap_or_else(|| permission_required(name))
}

pub fn require(client: &Client, bits: u32, name: &str) -> Result<(), Failure> {
    client
        .allows(bits)
        .then_some(())
        .ok_or_else(|| permission_required_for(client, name))
}

/// View streams or Launch apps: what seeing and leaving a session needs.
pub fn require_view_or_launch(client: &Client) -> Result<(), Failure> {
    require(client, VIEW, "View streams").or_else(|_| require(client, LAUNCH, "Launch apps"))
}

pub fn require_host_control(client: &Client) -> Result<(), Failure> {
    native::host_control(client).then_some(()).ok_or_else(|| {
        if let Some(refused) = guest_refusal(client, ErrorCode::HostControlRequired) {
            return refused;
        }
        Failure::new(
            ErrorCode::HostControlRequired,
            "Turn on Host control for this device in the Rubylight console.",
        )
    })
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Disconnect,
    End,
    CloseGame,
}

/// Checks `client`'s permissions, then runs the action. The native API endpoints
/// and the couch menu's rows both run session actions through here.
pub fn session_action(h: &Shared, client: &Client, action: Action) -> Result<(), Failure> {
    session_action_at(h, client, action, QuitTarget::capture(h))
}

/// Restore display and audio for the confirmed foreground game. Never stop
/// an intervening launch, a separate game or a previous game that just returned.
pub fn restore_pc_for(
    h: &Shared,
    client: &Client,
    target: &rubylight_native_api::session::GameTarget,
) -> Result<(), Failure> {
    require(client, LAUNCH, "Launch apps")?;
    let _transition = h.transition()?;
    h.restore_pc_locked(&client.uuid, target)?;
    Ok(())
}

/// An explicit foreground game never cancels a pending launch or a co-op
/// slot. Its identity is checked under the transition and again at teardown.
pub fn close_named_game(
    h: &Shared,
    client: &Client,
    target: &rubylight_native_api::session::GameTarget,
) -> Result<(), Failure> {
    require(client, LAUNCH, "Launch apps")?;
    require_host_control(client)?;
    if target.separate {
        return crate::quit::quit_separate(h, &client.uuid, target).map_err(Failure::from);
    }
    if let Some(outcome) = crate::quit::quit_held(h, &client.uuid, target) {
        return match outcome {
            crate::quit::QuitOutcome::Done => Ok(()),
            _ => Err(butterpollo_session::session_state::Refusal::NoSession.into()),
        };
    }
    h.close_game_for(&client.uuid, CloseGame::Confirmed(target))
        .map(drop)
        .map_err(Failure::from)
}

/// Queueing is part of the wait. A queued End or Close must not follow a
/// failed launch back to the game the user chose to keep.
pub fn session_action_at(
    h: &Shared,
    client: &Client,
    action: Action,
    target: Option<QuitTarget>,
) -> Result<(), Failure> {
    match action {
        Action::Disconnect => require_view_or_launch(client)?,
        Action::End => require(client, LAUNCH, "Launch apps")?,
        Action::CloseGame => {
            require(client, LAUNCH, "Launch apps")?;
            require_host_control(client)?;
        }
    }
    let device = client.uuid.as_str();
    let disconnect = matches!(action, Action::Disconnect);
    if h.device_guests.guest_id(h, device).is_some() {
        if !disconnect {
            return Err(Refusal::NotOwner.into());
        }
        let stream = target.as_ref().and_then(QuitTarget::stream_id);
        let mut sessions = h.sessions.lock().unwrap();
        let mut stopped = false;
        for session in sessions.active.values() {
            if !session.stopping()
                && session.launch.client.uuid == device
                && stream.map_or_else(
                    || session.launch.guest().is_some(),
                    |id| id == session.launch.id,
                )
            {
                session.stop();
                stopped = true;
            }
        }
        // A named menu action must not cancel a newer reconnect. An API
        // disconnect without a stream id also withdraws this screen's pending join.
        let canceled: Vec<_> = sessions
            .pending
            .extract_if(.., |_, launch| {
                stream.is_none() && launch.client.uuid == device && launch.guest().is_some()
            })
            .collect();
        drop(sessions);
        return (stopped || !canceled.is_empty())
            .then_some(())
            .ok_or_else(|| Refusal::NoSession.into());
    }
    // End returns the PC's display to normal. Like Disconnect, it must
    // leave a background game open. Only an explicit Quit may close it.
    let keep_game = !matches!(action, Action::CloseGame);
    if target
        .as_ref()
        .is_some_and(|target| target.quit_isolated(h, device, keep_game))
    {
        return Ok(());
    }
    let target = if disconnect {
        target
            .as_ref()
            .filter(|target| target.stream_id().is_some())
    } else {
        let received = target.as_ref().ok_or(Refusal::Busy)?;
        if !received.matches(h) {
            return Ok(());
        }
        Some(received)
    };
    let stopped_launch = match action {
        Action::Disconnect => false,
        Action::End => h.stop_launch_at(target, |launching| launching == device),
        Action::CloseGame => h.stop_launch_at(target, |launching| {
            crate::device_access::same_device(launching, device)
        }),
    };
    if target.is_some_and(|received| !received.matches(h)) {
        return Ok(());
    }
    if crate::quit::quit_nucleus_stream_at(h, device, keep_game, target)? {
        return Ok(());
    }
    let done = match action {
        Action::Disconnect | Action::End => {
            // The owner check and second-screen fallback must be one operation.
            let _transition = h.transition()?;
            if target.is_some_and(|target| !target.matches(h)) {
                return Ok(());
            }
            let done = if disconnect {
                h.disconnect_session_locked(Some(device))
            } else {
                h.end_session_locked(Some(device))
            };
            // The screen launched last owns the session: the device's other one ends its own part.
            let own_part = matches!(done, Err(Refusal::NotOwner))
                && (device.ends_with(butterpollo_session::state::SECOND_SCREEN_SUFFIX)
                    || h.with_session(|machine, _, _| {
                        machine
                            .owner()
                            .is_some_and(|owner| crate::device_access::same_device(owner, device))
                    }));
            if own_part {
                end_second_screen(
                    h,
                    device,
                    !disconnect,
                    target.and_then(QuitTarget::stream_id),
                );
                return Ok(());
            }
            done
        }
        Action::CloseGame => {
            h.close_game_for(device, CloseGame::Received(target.ok_or(Refusal::Busy)?))
        }
    };
    match done {
        Err(Refusal::NoSession) if stopped_launch => Ok(()),
        done => done.map(drop).map_err(Failure::from),
    }
}

fn end_second_screen(h: &Shared, screen: &str, end: bool, stream: Option<&str>) {
    let mut sessions = h.sessions.lock().unwrap();
    let canceled = if let Some(id) = stream {
        let Some(session) = sessions.active.get(id) else {
            return;
        };
        if session.stopping() || session.launch.client.uuid != screen {
            return;
        }
        session.stop();
        // An overlapping reconnect owns the screen and its display now.
        if sessions.pending.values().any(|l| l.client.uuid == screen)
            || sessions
                .active
                .values()
                .any(|s| s.launch.client.uuid == screen && !s.stopping())
        {
            return;
        }
        Vec::new()
    } else {
        sessions.request_stop(Some(screen))
    };
    drop(sessions);
    drop(canceled);
    crate::remote_display::disconnect(h, Some(screen));
    if end {
        let display = h.app_display.lock().unwrap().remove(screen);
        drop(display);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_internal_failure_keeps_its_chain_in_the_redacted_detail_only() {
        let body = Failure::internal(
            "read the library",
            r"open C:\Users\Alice\library.json: Access is denied. (os error 5)",
        )
        .into_api_error();
        assert_eq!(body.code, ErrorCode::Internal);
        assert_eq!(body.message, "The host failed to read the library.");
        assert_eq!(
            body.title.as_deref(),
            Some("Something went wrong on the PC")
        );
        let next_step = body.next_step.as_deref().unwrap();
        assert!(!next_step.contains("os error"), "{next_step}");
        let detail = body.technical_detail.as_deref().unwrap();
        assert!(detail.contains("(os error 5)"), "{detail}");
        assert!(!detail.contains("Alice"), "{detail}");
    }

    #[test]
    fn a_refusal_without_a_known_cause_takes_its_codes_words() {
        let body = Failure::from(Refusal::NotOwner).into_api_error();
        assert_eq!(body.message, "This session belongs to another device.");
        assert_eq!(
            body.title.as_deref(),
            Some("Another device owns this session")
        );
        assert!(body.next_step.is_some());
        assert_eq!(body.technical_detail, None);
        let body = Failure::from(Refusal::Busy).into_api_error();
        assert_eq!(body.retry_after_ms, Some(BUSY_RETRY_MS));
        assert_eq!(body.next_step, None, "the message already says to retry");
    }

    #[test]
    fn a_blocked_device_reads_the_words_of_its_block() {
        let body = Failure::from(crate::continue_here::Refused::Blocked).into_api_error();
        assert_eq!(body.code, ErrorCode::HostInUse);
        assert_eq!(body.message, butterpollo_session::multiclient::REVOKED);
        assert_eq!(body.next_step, None, "waiting does not help");
    }

    #[test]
    fn the_first_screen_can_disconnect_or_end_when_its_second_screen_owns_the_session() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::{
            native::{LAUNCH, VIEW},
            session::Role,
        };

        for action in [Action::Disconnect, Action::End] {
            let f = Fixture::new();
            let device = f.client(VIEW | LAUNCH);
            let first = f.session(device.clone(), Role::Stream);
            let second = device.clone().second_screen();
            let second_stream = f.session(second.clone(), Role::Stream);
            let mut launch = f.host.session_begin(&second.uuid, None);
            launch.succeed();
            drop(launch);
            assert_eq!(
                f.host.session_snapshot().owner.as_deref(),
                Some(second.uuid.as_str())
            );
            let target = crate::quit::QuitTarget::capture(&f.host)
                .expect("a quit target")
                .on_stream(&first);
            let result = session_action_at(&f.host, &device, action, Some(target));
            assert!(result.is_ok(), "{action:?}: {result:?}");
            assert!(first.stopping(), "{action:?}");
            assert!(!second_stream.stopping(), "{action:?}");
        }
    }
}
