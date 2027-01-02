//! Play is one more device of the shared launch. A return replaces an
//! attachment on the held session and never replays launch side effects.
pub(crate) mod plan;

use crate::{
    device::Device,
    media::{Link, Recovery},
    operations::device_key,
    pairing::json_answer,
};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::stream_settings::Negotiated;
use butterpollo_session::{
    remote::{self, Control},
    session::Transport,
    state::Client,
};
use butterpollo_stream::{
    device_access::same_device,
    launch::{self, Action, DeviceOutcome, DeviceProtocol, LaunchRefusal, negotiate},
    quit::game_target,
    state::{Launch, Shared},
};
use rubylight_native::{Request, wire::stream::method};
use rubylight_native_api::stream::{self as api, Answer, Reason, Refusal};
use serde_json::json;
use std::sync::Arc;

pub(crate) struct Failure(u16, Refusal);
impl Failure {
    pub fn holding(mut self, answer: &Answer) -> Self {
        self.1.holding = Some(Box::new(answer.clone()));
        self
    }
}
pub(crate) fn fail(reason: Reason, message: impl ToString) -> Failure {
    let code = match reason {
        Reason::Invalid => 400,
        Reason::Unpaired => 401,
        Reason::Forbidden => 403,
        Reason::ApplicationNotFound => 404,
        Reason::ConfirmReplacement => 410,
        Reason::Unavailable | Reason::NoEncoder | Reason::OtherAccount => 503,
        _ => 409,
    };
    Failure(
        code,
        Refusal {
            reason,
            message: message.to_string(),
            holding: None,
        },
    )
}

fn refused(refusal: LaunchRefusal) -> Failure {
    let reason = match refusal {
        LaunchRefusal::Invalid(_) => Reason::Invalid,
        LaunchRefusal::Unpaired => Reason::Unpaired,
        LaunchRefusal::Forbidden(_) => Reason::Forbidden,
        LaunchRefusal::ApplicationNotFound => Reason::ApplicationNotFound,
        LaunchRefusal::Guest(_) => Reason::Guest,
        LaunchRefusal::Conflict(_) => Reason::Conflict,
        LaunchRefusal::ConfirmReplacement => Reason::ConfirmReplacement,
        LaunchRefusal::Unavailable(_) => Reason::Unavailable,
        LaunchRefusal::NoEncoder => Reason::NoEncoder,
    };
    let mut error = fail(reason, refusal.message());
    if let LaunchRefusal::Guest(reason) = refusal {
        error.0 = reason.status();
    }
    error
}

pub(crate) fn failed(error: anyhow::Error) -> Failure {
    if let Some(refusal) = error.downcast_ref::<LaunchRefusal>() {
        return refused(*refusal);
    }
    let text = format!("{error:#}");
    if error.is::<butterpollo_stream::session_return::OtherAccount>() {
        return fail(Reason::OtherAccount, text);
    }
    if let Some(refusal) = error.downcast_ref::<butterpollo_stream::nucleus::Refusal>() {
        let mut failure = fail(Reason::Conflict, text);
        failure.0 = refusal.status;
        return failure;
    }
    use butterpollo_session::error_catalog::{Explanation, for_detail};
    match for_detail(&text) {
        Some(Explanation {
            title,
            next_step: Some(next_step),
        }) => fail(
            Reason::Unavailable,
            format!("{title}. {next_step} Details: {text}"),
        ),
        _ => fail(Reason::Unavailable, text),
    }
}

pub fn handles(method: u16) -> bool {
    matches!(
        method,
        method::LAUNCH | method::PLAN | method::END | method::RESUME
    )
}

pub async fn dispatch(device: &Device, request: Request) -> Result<rubylight_native::Answer> {
    let device = device.clone();
    let result = tokio::task::spawn_blocking(move || run(&device, request)).await?;
    Ok(match result {
        Ok(Some(answer)) => json_answer(200, serde_json::to_value(answer)?),
        Ok(None) => json_answer(200, json!({})),
        Err(Failure(status, failure)) => json_answer(status, serde_json::to_value(failure)?),
    })
}

fn decode<T: serde::de::DeserializeOwned>(request: &Request) -> Result<T, Failure> {
    serde_json::from_slice(&request.json)
        .map_err(|_| fail(Reason::Invalid, "Invalid stream request."))
}

fn run(device: &Device, request: Request) -> Result<Option<Answer>, Failure> {
    let link = device
        .link
        .as_ref()
        .filter(|link| link.live() && device.viewer())
        .ok_or_else(|| fail(Reason::Forbidden, "This device cannot view streams."))?;
    let service = &device.service;
    match request.method {
        method::LAUNCH => {
            let launch: api::Launch = decode(&request)?;
            if service.pipeline.is_none() {
                return Err(fail(
                    Reason::Unavailable,
                    "Streaming is not available on this connection.",
                ));
            }
            if remote::identify(launch.app_id, launch.app_uuid.as_deref().unwrap_or(""))
                .is_some_and(|control| !matches!(control, Control::Resume | Control::RunningGame))
            {
                return Err(fail(
                    Reason::UnsupportedSource,
                    "This action is not a game or desktop launch.",
                ));
            }
            play(device, link, launch, None).map(Some)
        }
        method::RESUME => service
            .sessions
            .resume(device, link, decode(&request)?)
            .map(Some),
        method::PLAN => link.require()?.revise(link, decode(&request)?).map(Some),
        method::END => {
            link.require()?.end(link, decode(&request)?)?;
            Ok(None)
        }
        _ => Err(fail(Reason::Invalid, "Unknown stream request.")),
    }
}

/// After the shared loss timeout, rejoin only the saved generation. Do
/// not repeat a replace, a pause request or any other one-shot launch action.
pub(crate) fn recover(
    device: &Device,
    link: &Arc<Link>,
    saved: Arc<Recovery>,
) -> Result<Answer, Failure> {
    let mut launch = api::Launch {
        app_id: saved.game.as_ref().map_or(0, |g| g.app_id),
        running: saved.game.clone(),
        plan: saved.answer.plan.clone(),
        options: saved.options.clone(),
        ..Default::default()
    };
    launch.plan.revision = 0;
    launch.options.pause_and_play = None;
    launch.options.confirm_replace = None;
    play(device, link, launch, Some(saved))
}

fn play(
    device: &Device,
    link: &Arc<Link>,
    launch: api::Launch,
    returning: Option<Arc<Recovery>>,
) -> Result<Answer, Failure> {
    let service = &device.service;
    let (request, settings) = plan::prepare(&link.hello, &launch)?;
    let resume = launch.resume || launch.running.is_some();
    let audio = tokio::runtime::Handle::current().block_on(negotiate::probe_play_audio(
        &service.h,
        &request,
        settings.clone(),
    ));
    let protocol = Native {
        audio: std::cell::Cell::new(Some(audio)),
        device,
        link,
        launch,
        settings,
        returning,
    };
    launch::start_stream(
        service.h.clone(),
        device.peer(),
        request,
        resume,
        None,
        protocol,
    )
}

struct Native<'a> {
    audio: std::cell::Cell<Option<negotiate::AudioProbe>>,
    device: &'a Device,
    link: &'a Arc<Link>,
    launch: api::Launch,
    settings: Negotiated,
    returning: Option<Arc<Recovery>>,
}

// The native track receives sealed microphone data under its attachment.
// Leave Negotiated.mic off: it selects sessions on the GameStream UDP port.
pub(crate) fn check_microphone(h: &Shared, launch: &Launch) -> Result<()> {
    let config = butterpollo_stream::stream::effective_config(h, launch)?;
    ensure!(
        config.boolean("stream_mic", true),
        LaunchRefusal::Forbidden("Client microphones are off on this PC.")
    );
    Ok(())
}

impl DeviceProtocol for Native<'_> {
    type Ticket = ();
    type Started = Answer;
    type Reply = Result<Answer, Failure>;

    fn transport(&self) -> Transport {
        Transport::Native
    }
    fn check_turn(&self, h: &Shared, client: &Client) -> Result<()> {
        ensure!(
            self.device.viewer() && self.link.live(),
            LaunchRefusal::Unpaired
        );
        // An operation replay has already returned its saved answer. A
        // different launch cannot replace this link's attachment in place.
        ensure!(
            self.link.current().is_none(),
            LaunchRefusal::Conflict("This connection already has a stream.")
        );
        if let Some(saved) = &self.returning {
            let service = &self.device.service;
            ensure!(
                service.sessions.holds(saved)
                    && saved.answer.attachment.owner_revision == h.moves.owner_revision()
                    && !*service.stopping.borrow(),
                LaunchRefusal::Conflict(launch::RESUME_GAME_CHANGED)
            );
            let sessions = h.sessions.lock().unwrap();
            let overlaps = |l: &Launch| {
                if self.launch.plan.pictures.is_empty() {
                    l.client.uuid == client.uuid
                        && l.sound_only()
                        && l.mic_only() == self.launch.plan.microphone
                } else {
                    l.role == butterpollo_session::session::Role::Stream
                }
            };
            ensure!(
                !sessions.pending.values().any(overlaps)
                    && !sessions
                        .active
                        .values()
                        .any(|s| !s.stopping() && overlaps(&s.launch)),
                LaunchRefusal::Conflict("Another stream already took this place.")
            );
        }
        if let Some(target) = &self.launch.running {
            let current = launch::remote_game(h).map(|game| game_target(h, &game));
            ensure!(
                current.as_ref() == Some(target),
                LaunchRefusal::Conflict(launch::RESUME_GAME_CHANGED)
            );
        }
        Ok(())
    }
    fn stream_key(&self) -> Result<([u8; 16], u32)> {
        // The legacy fields must never contain a native connection key.
        Ok((rand::random(), rand::random()))
    }
    fn prepare(&self, h: &Shared, launch: &Launch) -> Result<()> {
        if self.launch.plan.microphone {
            check_microphone(h, launch)?;
        }
        ensure!(
            launch.options.guest.is_none() && launch.background != Some(true),
            LaunchRefusal::Invalid("This stream needs a separate desktop or guest connection.")
        );
        ensure!(
            launch.role != butterpollo_session::session::Role::RemoteMonitor,
            LaunchRefusal::Invalid("This stream needs a remote monitor connection.")
        );
        Ok(())
    }
    fn started(
        &self,
        h: &Shared,
        launch: &Launch,
        control: Option<Control>,
        (): (),
    ) -> Result<Self::Started> {
        let result = tokio::runtime::Handle::current().block_on(self.start(h, launch, control));
        if result.is_err() {
            let canceled = h.sessions.lock().unwrap().pending.remove(&launch.id);
            drop(canceled);
            if let Some(media) = &self.device.service.pipeline {
                media.remove_native(&launch.id, true);
            }
        }
        result
    }
    fn reply(&self, outcome: DeviceOutcome<Self::Started>) -> Self::Reply {
        match outcome {
            DeviceOutcome::Stream { result, .. } => result.map_err(failed),
            DeviceOutcome::Unauthorized(message) => {
                let mut error = fail(Reason::Forbidden, message);
                error.0 = 401;
                Err(error)
            }
            DeviceOutcome::Refused(failure) => Err(refused(failure)),
            DeviceOutcome::Action(action) => Err(match action {
                Action::GameChanged => fail(
                    Reason::Conflict,
                    "The game changed before it could be closed.",
                ),
                Action::Installing => fail(
                    Reason::Unavailable,
                    "Rubylight is installing an update. Reconnect shortly.",
                ),
                Action::RemoteSessionActive => fail(
                    Reason::Conflict,
                    "This device already has a Remote Input or Remote Monitor session. End it first, then try again.",
                ),
                _ => fail(Reason::Invalid, "This action is not a stream launch."),
            }),
        }
    }
}

impl Native<'_> {
    async fn start(&self, h: &Shared, launch: &Launch, control: Option<Control>) -> Result<Answer> {
        let service = &self.device.service;
        let media = service.pipeline.as_ref().context("missing media workers")?;
        let mut n = self.settings.clone();
        h.sessions.lock().unwrap().claim(&launch.id)?;
        // Preserve the launch's permission checks and rollback on a probe failure.
        let (dolby, _, check) = self.audio.take().context("missing audio probe")??;
        if let Some(refused) = negotiate::check(
            h,
            launch,
            self.device.peer().peer,
            &mut n,
            dolby,
            check,
            || false,
        )
        .await?
        {
            return Err(match refused {
                negotiate::Refusal::Encryption => {
                    LaunchRefusal::Forbidden("Encryption is required.")
                }
                negotiate::Refusal::Codec => LaunchRefusal::NoEncoder,
                negotiate::Refusal::Packed => {
                    LaunchRefusal::Unavailable("Packed 4:4:4 is unavailable.")
                }
                #[cfg(windows)]
                negotiate::Refusal::Display => {
                    LaunchRefusal::Unavailable("This display is unavailable.")
                }
            }
            .into());
        }
        ensure!(!h.launch_stopped(), "launch stopped during media checks");
        ensure!(
            self.link.live() && self.device.viewer(),
            LaunchRefusal::Unpaired
        );
        if n.references != 1 {
            let config = butterpollo_stream::stream::effective_config(h, launch)?;
            let flags = butterpollo_stream::extensions::offered_codecs(h, &config);
            let backend = *h.probed_encoder.lock().unwrap();
            if !negotiate::offers_invalidation_for(flags, backend, &config, launch, &n) {
                n.references = 1;
            }
        }
        let game =
            launch::remote_game(h).filter(|game| launch::names_game(h, launch.app_id, Some(game)));
        let mut plan = self.launch.plan.clone();
        plan::apply(&mut plan, &n);
        plan.revision = 1;
        let answer = Answer {
            plan,
            desktop: game.as_ref().is_some_and(|game| game.app.desktop),
            controllers_only: launch.nucleus.is_some(),
            game: game
                .filter(|game| same_device(&game.owner, &launch.client.uuid))
                .map(|game| game_target(h, &game)),
            warnings: launch::steps::launch_warning(launch, control)
                .into_iter()
                .map(|(code, message)| api::Warning { code, message })
                .collect(),
            ..Default::default()
        };
        let (active, answer) = service.sessions.begin(
            service,
            device_key(self.device)?,
            self.link,
            answer,
            &self.launch.options,
            self.returning.as_deref(),
        )?;
        media.register_native(&launch.id, active);
        negotiate::start(h, launch, media, n, "native_play", || {}).await?;
        Ok(answer)
    }
}

#[test]
fn native_stream_launch_failures_keep_the_shared_reasons_and_status() {
    use butterpollo_session::multiclient::Refusal as Guest;
    for (failure, status, reason) in [
        (LaunchRefusal::Invalid("invalid"), 400, Reason::Invalid),
        (LaunchRefusal::Unpaired, 401, Reason::Unpaired),
        (
            LaunchRefusal::Forbidden("forbidden"),
            403,
            Reason::Forbidden,
        ),
        (
            LaunchRefusal::ApplicationNotFound,
            404,
            Reason::ApplicationNotFound,
        ),
        (LaunchRefusal::Conflict("conflict"), 409, Reason::Conflict),
        (
            LaunchRefusal::ConfirmReplacement,
            410,
            Reason::ConfirmReplacement,
        ),
        (
            LaunchRefusal::Unavailable("unavailable"),
            503,
            Reason::Unavailable,
        ),
        (LaunchRefusal::NoEncoder, 503, Reason::NoEncoder),
    ] {
        let Failure(code, body) = failed(anyhow::Error::new(failure));
        assert_eq!((code, body.reason), (status, reason));
        assert_eq!(body.message, failure.message());
    }
    for guest in [
        Guest::Full,
        Guest::Denied,
        Guest::Unanswered,
        Guest::GameEnded,
        Guest::Revoked,
        Guest::Kicked,
        Guest::InvitedJoinsOnly,
        Guest::LeaveFirst,
    ] {
        let Failure(code, body) = refused(LaunchRefusal::Guest(guest));
        assert_eq!((code, body.reason), (guest.status(), Reason::Guest));
        assert_eq!(body.message, guest.message());
    }
}
