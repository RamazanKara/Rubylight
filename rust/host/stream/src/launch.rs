//! Starting and resuming a stream, whatever protocol asked for it: the typed request, its refusals
//! and the order of a launch.

#[cfg(any(test, feature = "test-support"))]
use self::test_support::ensure_streaming_session as ensure_windows_streaming_session;
use crate::{
    device_access::{
        CLIENT_ACCESS_ENDED, CLIENT_DISABLED, CLIENT_NOT_PAIRED, CLIENT_NOT_PERMITTED, VIEW,
        authenticated, authenticated_viewer, remote_owner, same_device,
    },
    quit::{QuitTarget, release_parked_pads, wait_for_teardown},
    state::{AppStop, Launch, Shared},
    tls::Connection,
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_config::config::Config;
use butterpollo_crypto::crypto;
use butterpollo_media_policy::launch_timeline::Timeline;
use butterpollo_session::{
    remote::{self, Control},
    session::{Role, Transport},
    state::{App, Client, device_uuid},
};
#[cfg(not(any(test, feature = "test-support")))]
use butterpollo_win_io::process::ensure_streaming_session as ensure_windows_streaming_session;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub const APPLICATION_NOT_FOUND: &str = "application not found";
const SPEAKERS_PERMISSION: u32 =
    butterpollo_session::state::VIEW_STREAMS | butterpollo_session::state::LAUNCH_APPS;

/// What a client wants to launch. Invalid individual choices are checked at the step
/// that uses them, after authorization and in the same order as a successful launch.
#[derive(Default)]
pub struct LaunchRequest {
    pub app_id: u32,
    pub app_uuid: Option<String>,
    pub input_only: bool,
    pub remote_monitor: bool,
    pub mic_only: bool,
    pub speakers_only: bool,
    pub pause_and_play: Option<String>,
    pub confirm_replace: Option<bool>,
    pub replace_on_pause: bool,
    pub usb_start: Option<String>,
    pub vrr: bool,
    pub host_audio: bool,
    pub encrypted: bool,
    pub mode: Option<String>,
    pub display: butterpollo_session::session::DisplayRequest,
    pub hdr: Option<bool>,
    pub hdr_dynamic: butterpollo_media_policy::extensions::LaunchSwitch,
    pub enhancements: butterpollo_media_policy::nvidia_enhance::LaunchChoices,
    pub sops: bool,
    pub audio: butterpollo_media_policy::audio_dsp::LaunchChoices,
    pub surround_audio_info: Option<String>,
    pub surround_params: Option<String>,
    pub scale_factor: Option<String>,
    pub controllers: Option<String>,
    pub gcmap: Option<String>,
    pub stock_controllers: Option<String>,
    pub extensions: butterpollo_session::session::LaunchExtensions,
    pub nightjar: bool,
    pub gamepad: Option<&'static str>,
    pub psmap: Option<String>,
    pub auto_rate: Option<crate::auto_rate::LaunchCheck>,
    pub rate_change: butterpollo_media_policy::extensions::LaunchSwitch,
}
pub mod bitrate;
pub mod negotiate;
pub mod steps;
use std::ops::ControlFlow;
use steps::*;
pub use steps::{
    Action, CARD_HUNG, NOTHING_TO_RESUME, RESUME_GAME_CHANGED, STILL_CLOSING, WEBRTC_HELD_BY_OTHER,
    check_background_mode,
};
#[cfg(any(test, feature = "test-support"))]
pub use steps::{validate_background_launch, validate_launch_client};
/// How a paired transport checks its key and endpoint and formats a reply. The calls
/// occur inside the launch turn: an early return must not let a second launch through
/// while its predecessor is still constructing the answer.
pub trait DeviceProtocol {
    type Ticket;
    type Started;
    type Reply;
    fn transport(&self) -> Transport {
        Transport::GameStream
    }
    fn check_turn(&self, _h: &Shared, _client: &Client) -> Result<()> {
        Ok(())
    }
    fn stream_key(&self) -> Result<([u8; 16], u32)>;
    fn prepare(&self, h: &Shared, launch: &Launch) -> Result<Self::Ticket>;
    fn started(
        &self,
        h: &Shared,
        launch: &Launch,
        control: Option<Control>,
        ticket: Self::Ticket,
    ) -> Result<Self::Started>;
    fn log_parameters(&self, _launch: &Launch, _resume: bool, _mode: &str) {}
    fn reply(&self, outcome: DeviceOutcome<Self::Started>) -> Self::Reply;
}

pub enum DeviceOutcome<T> {
    Unauthorized(String),
    Refused(LaunchRefusal),
    Action(Action),
    Stream {
        result: Result<T>,
        resume: bool,
        auto_rate: Option<String>,
    },
}

pub fn start_stream<P: DeviceProtocol>(
    h: Shared,
    connection: Connection,
    request: LaunchRequest,
    resume: bool,
    target: Option<QuitTarget>,
    protocol: P,
) -> P::Reply {
    use DeviceOutcome::*;
    let began = Instant::now();
    let timing = TimedLaunch::since(began);
    // A game an earlier host run left running with its settings files swapped in is the running
    // app this launch joins, not one to start beside it (issue #187).
    crate::game_settings::adopt(&h);
    let requested = request.app_id;
    let active = remote_game(&h);
    let control =
        remote::identify(requested, request.app_uuid.as_deref().unwrap_or("")).or_else(|| {
            active
                .as_ref()
                .filter(|game| requested == remote::running_game_id(game.app.id))
                .map(|_| Control::RunningGame)
        });
    // A device streams its second screen under one pairing: the launch carries `rlSecondScreen=1`
    // and the client is the device's second screen (`as_requested`), which every session rule
    // treats as a device of its own, so it neither replaces the first screen's stream nor shares
    // its display. Only a launch of a paired, authorized device gets there.
    let names_running = |game: Option<&remote::Game>| {
        control.is_none()
            && game.is_some_and(|game| {
                game.app.id == launch_target(&h, request.app_uuid.as_ref(), requested)
            })
    };
    let joins_running = !resume && names_running(active.as_ref());
    let mut invited_view = false;
    let mut guest_view_only = false;
    let authorized = validate_launch_client(&h, &connection, control, resume).or_else(|error| {
        // A device paired from an invite may not launch: it joins the game being played with
        // View streams alone, as a resume of it would.
        if !joins_running {
            return Err(error);
        }
        match validate_launch_client(&h, &connection, control, true) {
            Ok(client) if crate::invites::invited_live(&client) => {
                invited_view = true;
                Ok(client)
            }
            // A later-paired stock Moonlight device with View streams sees `currentgame=0`
            // in `/serverinfo` and sends `/launch?appid=X` when clicking the running game.
            // When `guest_join` is enabled, admit it to the guest-join gate instead of 401.
            Ok(client)
                if h.config.read().unwrap().get("guest_join", "off") != "off"
                    && !request.input_only
                    && !request.remote_monitor
                    && !request.mic_only =>
            {
                guest_view_only = true;
                Ok(client)
            }
            _ => Err(error),
        }
    });
    let failed = |error| {
        protocol.reply(Stream {
            result: Err(error),
            resume,
            auto_rate: None,
        })
    };
    let refuse_guest = |refusal| failed(LaunchRefusal::Guest(refusal).into());
    let client = match authorized {
        Ok(c) => c,
        Err(error) => {
            // A device paired from an invite starts nothing. Its friend is told that, not which
            // permission to turn on in the console of a PC that is not theirs.
            if control != Some(Control::Terminate)
                && validate_launch_client(&h, &connection, control, true)
                    .is_ok_and(|client| crate::invites::invited_live(&client))
            {
                return refuse_guest(butterpollo_session::multiclient::Refusal::InvitedJoinsOnly);
            }
            tracing::warn!(%error, app_id = requested, resume, "Moonlight launch authorization failed");
            return protocol.reply(Unauthorized(error.to_string()));
        }
    };
    // The USB devices it brought ahead stay for as long as this takes.
    let _usb = h.usb.launching(&client.uuid, request.usb_start.as_deref());
    if let Some(generation) = &request.pause_and_play
        && (resume
            || control.is_some()
            || invited_view
            || guest_view_only
            || joins_running
            || requested == 0
            || request.replace_on_pause
            || !rubylight_native_api::quick_suspend::valid_generation(generation))
    {
        return protocol.reply(Refused(LaunchRefusal::Conflict(
            crate::quick_suspend::switch::REFUSED,
        )));
    }
    // Terminate and disconnect tiles act before app resolution. A sound
    // session must never dispatch a stale action from the PC's app list.
    if control.is_some() {
        if request.speakers_only {
            return protocol.reply(Refused(LaunchRefusal::Invalid(
                "Speakers only needs a new session without a microphone or remote action",
            )));
        }
        if request.mic_only {
            return protocol.reply(Refused(LaunchRefusal::Invalid(
                "a microphone-only session is a launch, not a resume or a remote session action",
            )));
        }
    }
    // A device joining another device's game becomes its guest when `guest_join` lets it
    // (`multiclient`), and may wait for the owner's answer: before the launch lock, so other
    // launches, the owner's among them, go on meanwhile. Otherwise it streams as it always did.
    let plain = matches!(control, None | Some(Control::Resume | Control::RunningGame))
        && !request.input_only
        && !request.remote_monitor;
    // A seat beside another person's desktop is not a request to join
    // their desktop. Bind it before the launch waits for the transition.
    let returning =
        if plain && (resume || matches!(control, Some(Control::Resume | Control::RunningGame))) {
            match resume_seat(&h, &client, active.as_ref(), requested, control) {
                Ok(seat) => seat,
                Err(error) => return failed(error),
            }
        } else {
            None
        };
    let mut gate_attempts = 0u8;
    let (guest, transition) = loop {
        let active_now = remote_game(&h);
        let joins_game = resume
            || matches!(control, Some(Control::Resume | Control::RunningGame))
            || names_running(active_now.as_ref());
        // These two tiles only disconnect the caller's own peripheral session.
        let guest = if returning.is_some()
            || matches!(
                control,
                Some(Control::DisconnectMonitor | Control::DisconnectInput)
            ) {
            None
        } else {
            match h.device_guests.gate(
                &h,
                &crate::multiclient::Join {
                    client: &client,
                    joins_game,
                    plain,
                },
            ) {
                Ok(crate::multiclient::Gate::Guest { id, .. }) => Some(id),
                Ok(crate::multiclient::Gate::NotGuest) => None,
                Err(refusal) => return refuse_guest(refusal),
            }
        };
        // The device's earlier launch that still prepares is given up for this one, as its
        // queued launch is (`Sessions::supersede`), rather than waited for.
        if plain {
            h.stop_launch(|device| device == client.uuid);
            if !resume && guest.is_none() && control.is_none() {
                let target_id = launch_target(&h, request.app_uuid.as_ref(), requested);
                let target_name = h
                    .apps
                    .read()
                    .unwrap()
                    .iter()
                    .find(|a| a.id() == target_id)
                    .map(|a| a.name.clone())
                    .unwrap_or_default();
                if !h.hooks.wait_before_launch(
                    &h.warnings,
                    &client.uuid,
                    &client.name,
                    target_id,
                    &target_name,
                ) {
                    return failed(anyhow::anyhow!(crate::process::LAUNCH_STOPPED));
                }
            }
        }
        let transition = h.launch_transition.lock().unwrap();
        let joins_now = resume
            || matches!(control, Some(Control::Resume | Control::RunningGame))
            || names_running(remote_game(&h).as_ref());
        if returning.is_none()
            && guest.is_none()
            && plain
            && joins_now
            && h.device_guests.requires_guest_gate(&h, &client)
        {
            drop(transition);
            gate_attempts += 1;
            if gate_attempts >= 3 {
                return failed(still_closing(&h));
            }
            continue;
        }
        break (guest, transition);
    };
    if let Err(error) = protocol.check_turn(&h, &client) {
        return failed(error);
    }
    // If the running game exited (or changed) before the launch lock was acquired, a
    // View-streams-only client admitted for guest-join or an invite must not fall through
    // to launching an app.
    let running_app_id = remote_game(&h).map(|game| game.app.id);
    if view_only_launch_refused(
        guest_view_only,
        invited_view,
        client.allows(butterpollo_session::state::LAUNCH_APPS),
        guest.is_some(),
        launch_target(&h, request.app_uuid.as_ref(), requested),
        running_app_id,
    ) {
        tracing::warn!(
            client = %client.name,
            app_id = requested,
            invited_view,
            guest_view_only,
            "view-only launch refused after running game ended"
        );
        if invited_view {
            return refuse_guest(butterpollo_session::multiclient::Refusal::GameEnded);
        }
        return protocol.reply(Unauthorized("There is no game to watch right now. To start one, this device needs Launch apps, in the Rubylight console under Devices.".into()));
    }
    // A queued Terminate tile must never close a restored game, including
    // for the original owner who normally needs no second confirmation.
    if control == Some(Control::Terminate) && !target.is_some_and(|target| target.matches(&h)) {
        return protocol.reply(Action(steps::Action::GameChanged));
    }
    h.auto_rate.cancel_idle();
    let mut turn = Some(Turn {
        _started: h.launch_started(&client.uuid),
        _transition: transition,
    });
    let own_gpu = crate::stream::first_picture::OwnGpu::before();
    // Whatever refuses this launch below, a press of Continue here it was for ends with it.
    let attempt = crate::continue_here::Attempt::new(
        &h,
        &client.uuid,
        matches!(control, None | Some(Control::Resume | Control::RunningGame))
            && !request.input_only
            && !request.remote_monitor,
    );
    // A new stream: the last one's failure no longer describes it.
    h.clear_failure(&client.uuid);
    if control != Some(Control::Terminate)
        && let Err(error) = timed("session check", || {
            check_streaming_session(
                &h,
                if resume {
                    "resume_request"
                } else {
                    "launch_request"
                },
            )
        })
    {
        return failed(error);
    }
    h.request_codec_probe();
    h.ask_pyrowave();
    let owner = match validate_launch_request(&h, &client, control) {
        ControlFlow::Continue(owner) => owner,
        ControlFlow::Break(action) => return protocol.reply(Action(action)),
    };
    // A guest streams the running game, also when it named the game in a `/launch`.
    let required_permission = Some(if request.speakers_only {
        SPEAKERS_PERMISSION
    } else if returning.is_some() {
        butterpollo_session::state::LAUNCH_APPS
    } else if resume
        || invited_view
        || guest.is_some()
        || matches!(control, Some(Control::Resume | Control::RunningGame))
    {
        1 << 25
    } else {
        1 << 26
    });
    let resume = effective_resume(resume, invited_view, control, owner, guest.is_some());
    // Stock clients can omit mode on /resume. The fallback (usually 1080p)
    // cannot acquire a still-live Mac virtual display of a different size.
    #[cfg(target_os = "macos")]
    let request = {
        let mut request = request;
        if resume && request.mode.is_none() {
            let display = h
                .app_display
                .lock()
                .unwrap()
                .get(&client.uuid)
                .and_then(|(lease, _)| lease.display_identity().map(str::to_owned));
            if let Some((width, height, mhz)) = display
                .as_deref()
                .and_then(butterpollo_win_display::display::joinable_mode)
            {
                request.mode = Some(format!("{width}x{height}x{}.{:03}", mhz / 1000, mhz % 1000));
            }
        }
        request
    };
    let mut auto_rate = None;
    let result = (|| -> Result<P::Started> {
        if let Some(id) = guest
            && !h.device_guests.guest_live(&h, id)
        {
            let lost = h.device_guests.place_lost(id, &client);
            return Err(LaunchRefusal::Guest(lost).into());
        }
        let (key, key_id) = protocol.stream_key()?;
        let (role, app, app_id, coop) = timed("app lookup", || {
            resolve_launch_app(&h, &request, &client, requested, control, owner, resume)
        })?;
        if returning.is_some() {
            // Access or Join may have changed while waiting for the launch lock.
            let live = validate_launch_client(&h, &connection, control, resume)?;
            if returning != held_coop_for(&h, &live, remote_game(&h).as_ref()) {
                bail!(NOTHING_TO_RESUME);
            }
        }
        // A library reload inside resolve_launch_app can change the target
        // after admission. Never turn that change into an unapproved join.
        if returning.is_none()
            && guest.is_none()
            && plain
            && role == Role::Stream
            && names_game(&h, app_id, remote_game(&h).as_ref())
            && h.device_guests.requires_guest_gate(&h, &client)
        {
            return Err(still_closing(&h));
        }
        if role != Role::InputOnly {
            timed("codec wait", || {
                h.wait_for_startup_codecs_blocking(STARTUP_CODEC_WAIT)
            });
        }
        if role != Role::InputOnly
            && h.codecs.load(std::sync::atomic::Ordering::Acquire) & 0x0783_0301 == 0
        {
            return Err(no_encoder(&h, &client.uuid));
        }
        let mut launch = build_launch(
            connection.peer.ip(),
            &request,
            client,
            app_id,
            role,
            key,
            key_id,
        );
        launch.transport = protocol.transport();
        launch.timeline = timing.0.clone();
        crate::session_return::bind(&h, &mut launch)?;
        launch.options.guest = guest;
        if launch.speakers_only() {
            crate::stream::check_speakers(&crate::stream::effective_config(&h, &launch)?)?;
        }
        // A refused `rlFecPercentage` fails the launch rather than streaming
        // with protection the client did not ask for.
        launch.options.extensions.fec.choice()?;
        // And a refused `rlHdrDynamic`.
        butterpollo_media_policy::extensions::hdr_dynamic_choice(launch.options.hdr_dynamic)?;
        // So does a refused `rlRateChange`, rather than a stream without 0x553C.
        butterpollo_media_policy::rate_change::launch_choice(launch.options.rate_change)?;
        // And a display scale Windows does not offer (`rlDisplayScale`).
        butterpollo_media_policy::display_policy::client_display_scale(
            launch.options.display.scale.as_ref(),
        )?;
        // Co-op entries keep their dedicated path regardless of background settings.
        launch.background = Some(coop.is_none() && validate_background_launch(&h, &launch)?);
        // Beside another device's game a Moonlight stream never ends what that device streams,
        // whether it joins by `/resume` or by a `/launch` of the Resume or Running Game tile.
        if resume
            && coop.is_none()
            && launch.plain_stream()
            && !plays_game(&h, &launch.client.uuid)
            && h.sessions
                .lock()
                .unwrap()
                .plain_webrtc_held_by_other(&launch.client.uuid)
        {
            return Err(LaunchRefusal::Conflict(WEBRTC_HELD_BY_OTHER).into());
        }
        if launch.transport == Transport::Native && coop.is_some() {
            return Err(LaunchRefusal::Invalid("This game needs a separate desktop.").into());
        }
        let ticket = protocol.prepare(&h, &launch)?;
        let launch = launch_back_half(
            &h,
            &request,
            launch,
            app,
            coop,
            resume,
            owner,
            required_permission,
            &mut turn,
            |launch, resume, mode| protocol.log_parameters(launch, resume, mode),
        )?;
        if let Some(id) = guest
            && (!h.device_guests.guest_live(&h, id) || !h.device_guests.joined(id, &launch))
        {
            let canceled = h.sessions.lock().unwrap().pending.remove(&launch.id);
            drop(canceled);
            let previous = h.app_display.lock().unwrap().remove(&launch.client.uuid);
            drop(previous);
            h.device_guests.unplug_guest_pad(&h, id);
            h.controller_sessions
                .unplug(&crate::controller_sessions::key(&launch));
            let lost = h.device_guests.place_lost(id, &launch.client);
            return Err(LaunchRefusal::Guest(lost).into());
        }
        // Continue here rolls back under this turn. Without it a newer
        // launch could already own the claim and the prepared GPU devices.
        let response = protocol.started(&h, &launch, control, ticket)?;
        if !resume
            && control.is_none()
            && !joins_running
            && !connection.second_screen
            && request.pause_and_play.is_none()
        {
            auto_rate = request
                .auto_rate
                .as_ref()
                .and_then(|check| crate::auto_rate::launch(&h, &connection, &launch, check));
        }
        Ok(response)
    })();
    // Without its turn, a failed launch leaves a press of Continue here alone: it may be newer, and
    // one whose stream never comes ends by itself.
    if result.is_ok() || turn.is_none() {
        attempt.succeeded();
    }
    if result.is_err() {
        own_gpu.failed(turn.is_some());
    }
    timing.0.mark("reply");
    tracing::info!(
        ok = result.is_ok(),
        ms = began.elapsed().as_millis() as u64,
        "launch request timing"
    );
    protocol.reply(Stream {
        result,
        resume,
        auto_rate,
    })
}

/// How long discovery and launches wait for the startup encoder probe. Its
/// standard codecs took 0.6–1.3 s to publish on test PCs; five seconds also
/// cover a driver still starting with Windows. A probe stuck longer keeps
/// each request for no more than that, where 2.2.1 waited ten seconds.
pub const STARTUP_CODEC_WAIT: Duration = Duration::from_secs(5);
/// A refusal the transport should report as such, distinct from a preparation error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchRefusal {
    Invalid(&'static str),
    Unpaired,
    Forbidden(&'static str),
    ApplicationNotFound,
    Guest(butterpollo_session::multiclient::Refusal),
    Conflict(&'static str),
    ConfirmReplacement,
    Unavailable(&'static str),
    NoEncoder,
}
impl LaunchRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid(s) | Self::Forbidden(s) | Self::Conflict(s) | Self::Unavailable(s) => s,
            Self::Unpaired => CLIENT_NOT_PAIRED,
            Self::ApplicationNotFound => APPLICATION_NOT_FOUND,
            Self::Guest(reason) => reason.message(),
            Self::ConfirmReplacement => {
                "An app is already running. Launch this app again within 60 seconds to confirm that you want to close it."
            }
            Self::NoEncoder => butterpollo_media_policy::encoder_gpu::NO_ENCODER_LAUNCH,
        }
    }
}
impl std::fmt::Display for LaunchRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
impl std::error::Error for LaunchRefusal {}
/// Bind a named Resume before guest admission, including when a tick
/// already removed the player's seat. Never prompt a different game.
fn resume_seat(
    h: &Shared,
    client: &Client,
    game: Option<&remote::Game>,
    requested: u32,
    control: Option<Control>,
) -> Result<Option<(u32, u32)>> {
    let seat = held_coop_for(h, client, game);
    let previous = h.nucleus.last_coop(&client.uuid);
    // Resume and Running Game tiles carry a control id, not an app id.
    // Like /resume without an id, they still belong to the last player.
    if requested == 0 || control.is_some() {
        if seat.is_none()
            && previous.is_some()
            && game.is_none_or(|g| !same_device(&g.owner, &client.uuid))
        {
            bail!(NOTHING_TO_RESUME);
        }
    } else if let Some((_, app_id)) = seat {
        ensure!(app_id == requested, NOTHING_TO_RESUME);
    } else if previous == Some(requested)
        || (!names_game(h, requested, game)
            && h.apps
                .read()
                .unwrap()
                .iter()
                .any(|app| crate::nucleus::entry_app(&app.name).id() == requested))
    {
        bail!(NOTHING_TO_RESUME);
    }
    Ok(seat)
}

/// The game this device can resume when its usual game is absent. Never
/// replace its desktop, a guest's return path, or a remote monitor. The
/// slot and the launcher use the same permission and lifetime checks.
pub(crate) fn held_coop_for(
    h: &Shared,
    client: &Client,
    game: Option<&remote::Game>,
) -> Option<(u32, u32)> {
    let seat = h.nucleus.held_coop(client)?;
    if remote_owner(h, &client.uuid) != remote::Owner::None
        || crate::invites::invited(client).is_some()
        || game.is_some_and(|game| {
            same_device(&game.owner, &client.uuid)
                || crate::device_access::comes_back(h, client, &game.generation)
                || h.confirmations.lock().unwrap().active(
                    &client.uuid,
                    remote::Confirmation::Replace,
                    &game.generation,
                )
        })
    {
        return None;
    }
    Some(seat)
}

pub fn remote_game(h: &Shared) -> Option<butterpollo_session::remote::Game> {
    let (id, name, owner, generation, desktop) =
        h.current_app.lock().unwrap().as_ref().map(|app| {
            (
                app.id,
                app.name.clone(),
                app.owner.clone(),
                app.generation.clone(),
                app.is_only_desktop(),
            )
        })?;
    // As the devices' app lists have it.
    let id = h.app_id_now(id);
    let uuid = h
        .apps
        .read()
        .unwrap()
        .iter()
        .find(|app| app.id() == id)
        .and_then(|app| app.extra.get("uuid"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some(butterpollo_session::remote::Game {
        app: butterpollo_session::remote::Entry {
            id,
            title: name,
            uuid,
            art_version: id.to_string(),
            desktop,
            ..Default::default()
        },
        owner,
        generation,
    })
}
/// Whether `requested` names the running game, also by an id its app had before: a device can have
/// an older app list, and joining a game asks its owner whatever the device calls it.
pub fn names_game(
    h: &Shared,
    requested: u32,
    game: Option<&butterpollo_session::remote::Game>,
) -> bool {
    requested != 0 && game.is_some_and(|game| game.app.id == h.app_id_now(requested))
}
pub fn check_streaming_session(h: &Shared, phase: &'static str) -> Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    let result = match h.reconnect_fixture() {
        Some(fixture) => fixture.check_streaming_session(),
        None => ensure_windows_streaming_session(),
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let result = {
        let _ = h;
        ensure_windows_streaming_session()
    };
    // Success is useful evidence too: launch preparation can take seconds or
    // minutes, so the final accepted-launch timestamp is not the first check.
    tracing::info!(
        phase,
        ready = result.is_ok(),
        "streaming session gate sampled"
    );
    result
}
/// Runs `work` and logs how long it took, so a launch's waits show in the log: the codec wait,
/// the previous streams' teardown, the display and the app. Moonlight times a launch request out,
/// and none of these had a measurement.
pub(crate) fn timed<T>(step: &'static str, work: impl FnOnce() -> T) -> T {
    let began = Instant::now();
    let result = work();
    let took = began.elapsed();
    TIMELINE.with_borrow(|timeline| {
        if let Some(timeline) = timeline {
            timeline.took(step, began, took);
        }
    });
    tracing::info!(step, ms = took.as_millis() as u64, "launch step timing");
    result
}
thread_local! {
    /// The launch this thread works on, for [`timed`]: many steps run before its [`Launch`] is
    /// built, or in code that never sees it.
    static TIMELINE: std::cell::RefCell<Option<Arc<Timeline>>> = const { std::cell::RefCell::new(None) };
}
/// [`timed`] steps on this thread count for one launch until this is dropped.
pub(crate) struct TimedLaunch(pub(crate) Arc<Timeline>);
impl TimedLaunch {
    pub(crate) fn since(began: Instant) -> Self {
        let timeline = Arc::new(Timeline::since(began));
        TIMELINE.set(Some(timeline.clone()));
        Self(timeline)
    }
}
impl Drop for TimedLaunch {
    fn drop(&mut self) {
        TIMELINE.set(None);
    }
}
/// A background stream leaves the PC to whoever uses it, so its game is heard
/// only on the stream, whatever the device's "play audio on the PC" says: that
/// setting stays for its normal streams (#56). A co-op player's choice stands.
pub fn keep_background_sound_off_the_pc(launch: &mut Launch) {
    if launch.background == Some(true) && launch.host_audio {
        tracing::info!(client = %launch.client.name, "background stream: the game's sound stays off the PC, whatever the device asks");
        launch.host_audio = false;
    }
}

/// A launch's turn: nobody else starts, resumes or quits until it drops.
pub struct Turn<'a> {
    // Drops first: whoever stops launches looks for a name while the lock is held.
    pub(crate) _started: crate::session_control::LaunchStarted<'a>,
    pub(crate) _transition: std::sync::MutexGuard<'a, ()>,
}

/// What a launch does once its client is known and the request is parsed, the same for a
/// Moonlight and a WebRTC launch: end the sessions it replaces, wait for their resources, begin
/// the session state, queue the launch, prepare the display, controllers and app, and keep the
/// app. The caller holds `launch_transition` in `turn`, which a game in a Windows session of its
/// own gives back as soon as it needs nothing of the PC's, and a co-op launch before it waits for
/// its player's game window. The launch stays queued until its
/// transport starts it.
/// Co-op and private background games leave the host's own app running.
#[allow(
    clippy::too_many_arguments,
    reason = "the launch's parts, as both transports parse them"
)]
pub fn launch_back_half(
    h: &Shared,
    args: &LaunchRequest,
    launch: Launch,
    app: Option<App>,
    coop: Option<crate::nucleus::CoopApp>,
    resume: bool,
    owner: remote::Owner,
    required_permission: Option<u32>,
    turn: &mut Option<Turn<'_>>,
    log_parameters: impl FnOnce(&Launch, bool, &str),
) -> Result<Launch> {
    // The app as this device streams it: the device's block in its `device-overrides` on top,
    // for its Radeon profile and its managed game files.
    let app = app.map(|app| {
        butterpollo_session::device_overrides::for_device(
            &app,
            butterpollo_session::state::device_uuid(&launch.client.uuid),
        )
    });
    let role = launch.role;
    let app_id = launch.app_id;
    let id = launch.id.clone();
    card_answers(h, role)?;
    // Refuse an incompatible pair before pausing or replacing the current game.
    if let Some(game) = app.as_ref()
        && crate::process::split_games::check_app(game)?.is_some()
        && (coop.is_some()
            || !crate::stream::pair_display(&launch, &crate::stream::effective_config(h, &launch)?))
    {
        return Err(LaunchRefusal::Invalid("Two games on one TV needs the whole display. Turn off background streaming and single-window capture for this pair.").into());
    }
    #[cfg(target_os = "linux")]
    let mut app = app;
    #[cfg(target_os = "linux")]
    if let Some(game) = app.as_mut() {
        let config =
            crate::stream::gamescope_config(&h.config.read().unwrap(), Some(&launch.client), game)?;
        crate::gamescope::prepare(game, &config);
    }
    #[cfg(target_os = "linux")]
    let gamescope = crate::gamescope::requested(h, &launch, app.as_ref(), coop.is_some(), resume)?;
    // A failed switch must restore the game before LaunchSession reads the
    // resulting facts on drop. Declare the session guard first for that order.
    let mut session;
    #[cfg(target_os = "linux")]
    let private = gamescope.is_some();
    #[cfg(not(target_os = "linux"))]
    let private = false;
    let switch = pause_before_launch(
        h,
        args,
        &launch,
        app.as_ref(),
        !resume && owner == remote::Owner::None && !private && coop.is_none(),
    )?;
    // On an error drop the second display before the switch restores the first.
    let mut launch = launch;
    // Before anything of this launch reaches Windows as input.
    h.steam_account.launching();
    // Select before supersede, display preparation, controller parking
    // or any co-op probing. A refusal must leave existing streams alone.
    if coop.is_none()
        && launch.background == Some(true)
        && background_provider(h)? == butterpollo_session::nucleus::mode::Mode::Workstation
    {
        let (provider, game) =
            crate::workstation::games::checked(h, &launch).map_err(LaunchRefusal::Unavailable)?;
        if app
            .as_ref()
            .is_none_or(|app| app.id() != game.id() || app.cmd.trim().is_empty())
        {
            return Err(LaunchRefusal::Invalid(
                "Choose an approved game executable for background streaming.",
            )
            .into());
        }
        let size = launch_size(args, &crate::stream::effective_config(h, &launch)?)?;
        keep_background_sound_off_the_pc(&mut launch);
        let permission =
            required_permission.ok_or(LaunchRefusal::Forbidden(CLIENT_NOT_PERMITTED))?;
        recheck_launch_client(
            &h.paired.read().unwrap().clients,
            &mut launch.client,
            permission,
        )?;
        return provider
            .start(h, launch, game, size, &mut || drop(turn.take()))
            .inspect(|launch| h.nucleus.playing_elsewhere(&launch.client.uuid))
            .map_err(|error| {
                match error
                    .downcast_ref::<butterpollo_session::workstation::game::refusal::Refusal>()
                {
                    Some(refusal) => LaunchRefusal::Unavailable(refusal.text()).into(),
                    None => error,
                }
            });
    }
    // A stream of Nucleus Co-op's (a co-op or a background launch) streams a
    // game window of its own: it neither ends the other transport's streams
    // nor takes the host's session from whoever owns it.
    let in_nucleus = coop.is_some() || launch.background == Some(true);
    let running_app = h
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .map(|running| (running.id, running.owner.clone()));
    launch.options.resumes_game = should_resume_game_display(
        resume,
        role,
        in_nucleus,
        launch.is_guest_room(),
        app_id,
        &launch.client.uuid,
        running_app
            .as_ref()
            .map(|(id, owner)| (*id, owner.as_str())),
    );
    keep_background_sound_off_the_pc(&mut launch);
    if !in_nucleus {
        ask_before_replacing(h, &launch, resume, owner)?;
    }
    // Stopping streams can still own displays shared with this launch.
    // Read both maps under one lock so a worker moving into teardown
    // cannot disappear from the wait before releasing its resources.
    let (canceled, stopping) = {
        let mut sessions = h.sessions.lock().unwrap();
        let mut canceled = sessions.supersede(&launch.client.uuid, role);
        // A Moonlight stream and a WebRTC stream never run together: the newer one ends the older.
        // Any normal stream also ends an open PC-owned browser guest room.
        if !in_nucleus {
            canceled.extend(sessions.supersede_other_transport(role, launch.transport));
            if role == Role::Stream && !launch.is_guest_room() {
                canceled.extend(sessions.supersede_guest_rooms());
            }
        }
        let stopping: Vec<_> = sessions
            .active
            .values()
            .filter(|s| s.stopping())
            .map(|s| s.launch.id.clone())
            .chain(sessions.teardown.keys().cloned())
            .collect();
        (canceled, stopping)
    };
    drop(canceled);
    if !stopping.is_empty() {
        tracing::info!(client = %launch.client.name, "waiting for previous streams to release their resources");
        if !timed("previous streams' teardown", || {
            wait_for_teardown(&h.sessions, &stopping, Duration::from_secs(5))
        }) {
            return Err(still_closing(h));
        }
    }
    if h.launch_stopped() {
        return Err(LaunchRefusal::Unavailable(crate::process::LAUNCH_STOPPED).into());
    }
    // The state machine follows non-guest stream launches; a failure before the
    // reply returns it to what it was.
    session = (role == Role::Stream
        && !in_nucleus
        && launch.guest().is_none()
        && !launch.is_guest_room())
    .then(|| {
        h.moves.forget(&launch.client.uuid);
        h.session_begin(&launch.client.uuid, app.as_ref())
    });
    let game = match (&coop, launch.background == Some(true)) {
        (Some(coop), _) => Some(crate::nucleus::Game::Coop(coop)),
        // Only an explicit helper selection reaches this path.
        (None, true) => Some(crate::nucleus::Game::Background(
            app.as_ref()
                .ok_or_else(|| anyhow::Error::new(LaunchRefusal::ApplicationNotFound))?,
        )),
        (None, false) => None,
    };
    // The game a Nucleus stream's notice on the PC names (`stream_notice`).
    let announced = match &game {
        Some(crate::nucleus::Game::Coop(coop)) => Some(coop.app.name.clone()),
        Some(crate::nucleus::Game::Background(app)) => Some(app.name.clone()),
        None => None,
    };
    match game {
        Some(game) => {
            let config = crate::stream::effective_config(h, &launch)?;
            let on_pc = crate::stream::plays_on_pc(
                &config,
                crate::stream::plays_host_audio(&config, &launch),
            );
            let instances = crate::stream::instance_routes(h, &config, on_pc);
            let size = launch_size(args, &config)?;
            h.privacy_curtain.before_app(h, &launch, &config)?;
            let seat = h.nucleus.admit(crate::nucleus::Admission {
                launch: &id,
                client: &launch.client,
                game,
                size,
                config: &config,
                warnings: launch.warnings.clone(),
                release_parked: &|| {
                    release_parked_pads(h, &crate::controller_sessions::under_way(h))
                },
                instances,
            })?;
            tracing::info!(client = %launch.client.name, session = seat.session, slot = seat.slot, "Co-op seat taken");
            // A slot another player held, or whose instance started before
            // its player was known, follows this player's choice.
            if let Some(message) = h.nucleus.plays_on_pc(seat, on_pc) {
                launch.warnings.set("audio_game_pc", message);
            }
            launch.nucleus = Some(seat);
            // Every copy holds the slot: a failure here, the launch's expiry
            // or replacement, or the end of its stream gives it back.
            launch.held = Some(std::sync::Arc::new(crate::nucleus::Held::new(h, seat, &id)));
        }
        None => replace_launch_app(h, &launch, resume)?,
    }
    #[cfg(target_os = "linux")]
    if let Some(game) = gamescope {
        game.attach(&mut launch)?;
    }
    // Preparing can outlast the pending launch's 30 s (prep commands may
    // run for minutes); it expires only from the reply on, on every path.
    struct Preparing(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Preparing {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    launch
        .preparing
        .store(true, std::sync::atomic::Ordering::Release);
    let preparing = Preparing(launch.preparing.clone());
    #[cfg(target_os = "linux")]
    let command_output = if role == Role::Stream
        && launch.nucleus.is_none()
        && !launch.is_guest_room()
        && !crate::gamescope::held(&launch)
        && let Some(app) = &app
    {
        crate::display_session::command_output(h, &mut launch, app, resume)?
    } else {
        None
    };
    let canceled = {
        let paired = h.paired.read().unwrap();
        let mut sessions = h.sessions.lock().unwrap();
        // Browser launches check their own permissions. The same live pairing
        // and its current deadline are required for every hand-off.
        recheck_launch_client(
            &paired.clients,
            &mut launch.client,
            required_permission.unwrap_or(0),
        )?;
        sessions.queue(launch.clone())?
    };
    drop(canceled);
    #[cfg(target_os = "linux")]
    let after_commands = command_output.is_some();
    #[cfg(not(target_os = "linux"))]
    let after_commands = false;
    // Windows takes this only once the layout is known. Linux saves the endpoints
    // even for a window stream, before its audio routing can change them.
    let pre_display_audio = std::sync::OnceLock::new();
    #[cfg(not(windows))]
    if role != Role::InputOnly {
        pre_display_audio
            .get_or_init(|| butterpollo_win_io::audio_route::snapshot_before_display(&h.directory));
    }
    if let Some(switch) = &switch {
        switch.prepare_stream(h);
    }
    // This launch's own, also once its turn is over: `Host::launch_stopped` is the next one's then.
    let cancellation = h.launch_cancellation();
    // A host that stops tells only the launch whose turn it is.
    let stopped = || {
        h.stop.load(std::sync::atomic::Ordering::Acquire)
            || cancellation
                .as_ref()
                .is_some_and(|cancel| cancel.requested())
    };
    // A co-op stream takes nothing of the PC's display, sound or app once it waits for its player's
    // game, for minutes if that starts slowly. Others launch, quit and end meanwhile, and what is
    // meant for this launch removes it from the pending ones.
    let mut turn_over = || {
        if switch.is_none() {
            drop(turn.take());
        }
    };
    if role != Role::InputOnly {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(fixture) = h.reconnect_fixture()
            && (launch.nucleus.is_none()
                || !fixture
                    .coop_waits_for_window
                    .load(std::sync::atomic::Ordering::Acquire))
        {
            let output = crate::display_session::launch_monitor::fixture_output(h, &launch);
            fixture.prepare(&launch);
            fixture.prepare_monitor(h, &launch, output.as_deref());
            fixture.launch_outputs.lock().unwrap().push(output);
        }
        if !after_commands && launch.preparation.lock().unwrap().is_none() {
            let prepared = timed("display preparation", || {
                prepare_launch_display(
                    h,
                    args,
                    &launch,
                    &pre_display_audio,
                    &stopped,
                    &mut turn_over,
                )
            });
            match prepared {
                Ok(prepared) => *launch.preparation.lock().unwrap() = Some(Box::new(prepared)),
                Err(error) => {
                    let canceled = h.sessions.lock().unwrap().pending.remove(&id);
                    drop(canceled);
                    return Err(error);
                }
            }
        }
    }
    // The rest of the launch and the client's handshake need no GPU: open it meanwhile.
    let gpu = if !after_commands
        && role != Role::InputOnly
        && launch.nucleus.is_none()
        && !crate::gamescope::held(&launch)
    {
        let hdr = args.hdr == Some(true);
        crate::stream::first_picture::prepare_gpu(
            h,
            &launch,
            hdr,
            #[cfg(windows)]
            app.as_ref().is_none_or(|app| {
                app.name.eq_ignore_ascii_case("Desktop")
                    && !app.extra.contains_key("launcher-launch")
                    && !crate::process::runs_commands(h, app)
            }),
        )
    } else {
        None
    };
    // A co-op player's controller drives its slot's pad, never one of its own; a view-only
    // guest has none on the PC.
    let prepared_controllers = if launch.nucleus.is_none()
        && !crate::gamescope::held(&launch)
        && h.device_guests.gamepads_allowed(&launch)
    {
        if let Some(value) = args.controllers.as_ref() {
            match crate::controller_sessions::prepare(h, &launch, value) {
                Ok(prepared) => prepared,
                Err(error) => {
                    let canceled = h.sessions.lock().unwrap().pending.remove(&id);
                    drop(canceled);
                    return Err(error);
                }
            }
        } else if let Some(spec) = args.stock_controllers.as_deref() {
            // Stock Moonlight sends `gcmap` / `remoteControllersBitmap` (and optional `psmap`):
            // pre-attach those controllers best-effort when controller types are unambiguous
            // (explicit `psmap` or fixed host gamepad profile) with a short timeout so launches
            // never stall without a driver or churn Xbox->DualSense under `gamepad=auto`.
            match crate::controller_sessions::prepare_best_effort(
                h,
                &launch,
                spec,
                args.psmap.is_some(),
            ) {
                Ok(prepared) => prepared,
                Err(error) => {
                    tracing::debug!(
                        client = %launch.client.name,
                        %error,
                        "stock controller pre-attach skipped"
                    );
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };
    if let Some(session) = &session {
        session.app_starting();
    }
    // Before the game starts: it reads Vertical sync then.
    let vsync = (role == Role::Stream
        && launch.guest().is_none()
        && launch.nucleus.is_none()
        && !launch.is_guest_room())
    .then(|| force_vsync(h, args, app.as_ref(), &launch));
    let prepared_app = if launch.nucleus.is_some() {
        // Nucleus Co-op started the game when it admitted the launch.
        Ok(None)
    } else {
        timed("app preparation", || {
            prepare_launch_app(
                h,
                args,
                app.as_ref(),
                &launch,
                resume,
                #[cfg(target_os = "linux")]
                command_output.as_deref(),
                pre_display_audio.get().and_then(Option::as_ref),
                prepared_controllers
                    .as_ref()
                    .map_or(0, |pads| pads.vhf_xbox),
            )
        })
    };
    let prepared_app = match prepared_app {
        Ok(prepared_app) => prepared_app,
        Err(error) => {
            // Any failure here, including a config or app lookup error, must
            // release the pending slot now: the client got an error and will
            // never connect, so waiting for expiry would count it for 30 s.
            let canceled = h.sessions.lock().unwrap().pending.remove(&id);
            drop(canceled);
            return Err(error);
        }
    };
    // If a global or app preparation command resized a physical/RDP display
    // (e.g. multiseat RDP or QRes), re-read the display mode outside the lock
    // so the stream uses the new size without a stale display_resolution warning (#229).
    if let Some(running) = &prepared_app {
        #[cfg(any(test, feature = "test-support"))]
        let real_display = h.reconnect_fixture().is_none();
        #[cfg(not(any(test, feature = "test-support")))]
        let real_display = true;
        if real_display {
            let display = launch
                .preparation
                .lock()
                .unwrap()
                .as_ref()
                .filter(|prep| !prep.prepared().on_virtual_display())
                .map(|prep| std::sync::Arc::clone(&prep.prepared().display));
            if let Some(display) = display {
                display.recheck_mode_after_prep(running.ran_prep_command());
            }
        }
    }
    crate::stream::first_picture::wait_for_conversion(h, &launch, gpu.as_ref());
    if let Err(error) = check_streaming_session(
        h,
        if resume {
            "resume_prepared"
        } else {
            "launch_prepared"
        },
    ) {
        let canceled = h.sessions.lock().unwrap().pending.remove(&id);
        // A newly started app still belongs to this attempt. Its RAII
        // teardown stops it and undoes prep commands, outside host locks.
        // An existing/resumed app has never been moved out of current_app.
        drop(prepared_app);
        drop(canceled);
        return Err(error);
    }
    // Stopped meanwhile (Quit, End session, the device's next launch): the game this launch
    // started is closed again, and nothing of it is kept.
    if stopped() {
        let canceled = h.sessions.lock().unwrap().pending.remove(&id);
        drop(prepared_app);
        drop(canceled);
        return Err(LaunchRefusal::Unavailable(crate::process::LAUNCH_STOPPED).into());
    }
    // The client has 30 s to connect from now on.
    match h.sessions.lock().unwrap().pending.get_mut(&id) {
        Some(pending) => pending.created = Instant::now(),
        None => bail!("the launch was replaced by a newer one from this device"),
    }
    if switch.is_some() && prepared_app.is_none() {
        let canceled = h.sessions.lock().unwrap().pending.remove(&id);
        drop(canceled);
        return Err(LaunchRefusal::Conflict(crate::quick_suspend::switch::REFUSED).into());
    }
    if launch.nucleus.is_none() && !launch.is_guest_room() {
        retain_launch_app(h, &launch, prepared_app);
    }
    if let Some(switch) = switch {
        switch.wait_for_stream(&launch);
    } else {
        crate::quick_suspend::switch::superseded(h, &launch);
    }
    if !launch.is_guest_room() {
        crate::launch_curtain::begin_for(h, &launch, resume, app.as_ref());
    }
    if let Some(vsync) = vsync {
        vsync.keep();
    }
    if let Some(controllers) = prepared_controllers {
        controllers.keep();
    }
    drop(preparing);
    let mode = args.mode.as_ref().map_or("", String::as_str);
    let hdr = args.hdr == Some(true);
    match launch.transport {
        Transport::WebRtc => {
            tracing::info!(client = %launch.client.name, app_id, role = ?role, mode, hdr, resume, "WebRTC session launched");
        }
        Transport::Native => {
            tracing::info!(client = %launch.client.name, app_id, role = ?role, mode, hdr, resume, "Native session launched");
        }
        Transport::GameStream => {
            tracing::info!(client = %launch.client.name, app_id, role = ?role, mode, hdr, resume, "Moonlight session launched");
        }
    }
    log_parameters(&launch, resume, mode);
    if let Some(session) = &mut session {
        session.succeed();
    }
    // Without a turn the device's next launch, or an End, may have come since: the profile is theirs.
    let wanted = !stopped() && h.sessions.lock().unwrap().pending.contains_key(&id);
    if wanted
        && role == Role::Stream
        && (launch.nucleus.is_none() || launch.background == Some(true))
    {
        h.nucleus.playing_elsewhere(&launch.client.uuid);
    }
    if wanted && role == Role::Stream && launch.guest().is_none() {
        // Off the launch path: the profile's settings are written on a thread of their own.
        crate::radeon_profile::launched(
            h,
            &launch.client.uuid,
            app.as_ref(),
            args.mode
                .as_ref()
                .and_then(|mode| crate::radeon_profile::stream_fps(mode)),
        );
    }
    if let Some(app) = &announced {
        crate::stream_notice::started(
            &launch.client.uuid,
            &launch.client.name,
            app,
            launch.background == Some(true),
            launch.nucleus,
        );
    }
    Ok(launch)
}
/// The width and height a launch asks for (`mode`, else `fallback_mode`),
/// even like the stream's and validated against the same bounds as `prepare_launch_display`.
pub(crate) fn launch_size(args: &LaunchRequest, config: &Config) -> Result<(u32, u32)> {
    let mode = args
        .mode
        .as_deref()
        .unwrap_or(config.get("fallback_mode", "1920x1080x60"));
    let (width, height, _) = parse_launch_mode(mode)?;
    Ok((width, height))
}

fn parse_launch_mode(mode: &str) -> Result<(u32, u32, butterpollo_media_policy::framegen::Rate)> {
    let mut dimensions = mode.split('x');
    let (Some(width), Some(height), Some(fps), None) = (
        dimensions.next(),
        dimensions.next(),
        dimensions.next(),
        dimensions.next(),
    ) else {
        bail!("launch mode must be WIDTHxHEIGHTxFPS");
    };
    let width = width.parse::<u32>().context("invalid launch width")? & !1;
    let height = height.parse::<u32>().context("invalid launch height")? & !1;
    let rate = parse_launch_mode_rate(fps)?;
    if !(64..=16384).contains(&width) || !(64..=16384).contains(&height) {
        bail!("invalid stream dimensions");
    }
    Ok((width, height, rate))
}
/// What a WebRTC start-session asks the launch for. The settings are the validated ones.
pub struct WebRtcLaunch {
    pub client: Client,
    /// An explicit press in the signed-in console only.
    pub continue_from: Option<butterpollo_session::webrtc::protocol::ContinueFrom>,
    pub pause_and_play: Option<String>,
    pub peer: std::net::IpAddr,
    /// The browser runs on this PC ([`crate::network::browser_on_this_pc`]).
    pub this_pc: bool,
    pub app_id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hdr: bool,
    /// 2, 6 or 8.
    pub audio_channels: u32,
    /// Opens this PC directly to browser guests with no local browser-tab receiver, leaving
    /// physical displays, audio playback, and running apps untouched.
    pub guest_room: bool,
    /// Optional physical monitor override when `guest_room` is true.
    pub output: Option<String>,
}
impl WebRtcLaunch {
    fn request(&self) -> LaunchRequest {
        // The channel count and speaker mask are also visible to prep commands.
        let mask = match self.audio_channels {
            6 => 0x3f,
            8 => 0x63f,
            _ => 0x3,
        };
        let surround = (mask << 16 | self.audio_channels).to_string();
        LaunchRequest {
            app_id: self.app_id,
            mode: Some(format!("{}x{}x{}", self.width, self.height, self.fps)),
            pause_and_play: self.pause_and_play.clone(),
            hdr: Some(self.hdr),
            host_audio: self.guest_room,
            surround_audio_info: Some(surround),
            ..Default::default()
        }
    }
}
/// Why a WebRTC launch did not happen.
#[derive(Debug, PartialEq, Eq)]
pub enum WebRtcLaunchError {
    InvalidApplication,
    /// Another app, or another device's WebRTC stream, holds the host.
    SessionActive(String),
    /// A stream operation of another session has not finished.
    HostBusy,
    Failed(String),
}
/// The launch of a WebRTC session: the same preparation as a Moonlight launch, for the device
/// that signalled start-session. The returned launch is queued; `Sessions::start` takes it over
/// once the peer connection is up. Waits for displays and apps, so never on the async runtime.
pub fn launch_webrtc(
    h: &Shared,
    request: WebRtcLaunch,
) -> std::result::Result<Launch, WebRtcLaunchError> {
    let timing = TimedLaunch::since(Instant::now());
    h.stop_launch(|device| device == request.client.uuid);
    if !request.guest_room && request.continue_from.is_none() {
        let target_name = h
            .apps
            .read()
            .unwrap()
            .iter()
            .find(|a| a.id() == request.app_id)
            .map(|a| a.name.clone())
            .unwrap_or_default();
        if !h.hooks.wait_before_launch(
            &h.warnings,
            &request.client.uuid,
            &request.client.name,
            request.app_id,
            &target_name,
        ) {
            return Err(WebRtcLaunchError::Failed(
                crate::process::LAUNCH_STOPPED.into(),
            ));
        }
    }
    let transition = h.launch_transition.lock().unwrap();
    // See [`start_stream`]: an orphaned game is the running app a launch joins.
    crate::game_settings::adopt(h);
    let mut turn = Some(Turn {
        _started: h.launch_started(&request.client.uuid),
        _transition: transition,
    });
    let own_gpu = crate::stream::first_picture::OwnGpu::before();
    let attempt = crate::continue_here::Attempt::new(h, &request.client.uuid, true);
    let outcome = (|| -> Result<Launch> {
        check_streaming_session(h, "launch_request")?;
        // Browser/WebRTC streams (including guest rooms) must respect an active intentional
        // user switch reserving the Windows sign-in screen for the requesting device.
        crate::session_return::allow_device(h, &request.client.uuid)?;
        h.request_codec_probe();
        if crate::updater::installing(h) {
            return Err(LaunchRefusal::Unavailable(
                "Rubylight is installing an update. Reconnect shortly.",
            )
            .into());
        }
        if request.pause_and_play.is_some()
            && (request.continue_from.is_some() || request.guest_room)
        {
            return Err(LaunchRefusal::Conflict(crate::quick_suspend::switch::REFUSED).into());
        }
        let args = request.request();
        let owner = remote_owner(h, &request.client.uuid);
        let (role, app, app_id, coop) = if request.guest_room {
            if h.sessions.lock().unwrap().has_stream_session() {
                return Err(LaunchRefusal::Conflict(
                    "A stream is already active; stop it before opening this PC to guests",
                )
                .into());
            }
            (Role::Stream, None, 0, None)
        } else {
            let resolved = resolve_launch_app(
                h,
                &args,
                &request.client,
                request.app_id,
                None,
                owner,
                false,
            )
            .map_err(launch_app_error)?;
            // A co-op game runs beside the host's app, as on a Moonlight launch.
            if request.pause_and_play.is_none()
                && resolved.3.is_none()
                && h.current_app
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|running| running.id != resolved.2)
            {
                return Err(LaunchRefusal::Conflict(
                    "Another app is running; switch to this one or stop the host session first",
                )
                .into());
            }
            if request.continue_from.is_none()
                && h.sessions.lock().unwrap().held_by_other(
                    Role::Stream,
                    Transport::WebRtc,
                    &request.client.uuid,
                )
            {
                return Err(
                    LaunchRefusal::Conflict("Another device is streaming over WebRTC").into(),
                );
            }
            resolved
        };
        h.wait_for_startup_codecs_blocking(STARTUP_CODEC_WAIT);
        if h.codecs.load(std::sync::atomic::Ordering::Acquire) & 0x0783_0301 == 0 {
            return Err(no_encoder(h, &request.client.uuid));
        }
        // The stream key belongs to GameStream's RTSP; nothing on this launch uses it.
        let mut launch = build_launch(
            request.peer,
            &args,
            request.client,
            app_id,
            role,
            crypto::random::<16>(),
            rand::random(),
        );
        launch.transport = Transport::WebRtc;
        launch.timeline = timing.0.clone();
        launch.options.browser_on_this_pc = request.this_pc;
        if request.guest_room {
            launch.options.guest_room = true;
            launch.options.guest_room_output = request
                .output
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            launch.background = Some(false);
        } else {
            launch.background = Some(coop.is_none() && validate_background_launch(h, &launch)?);
        }
        let continuing = request.continue_from.is_some();
        if let Some(from) = request.continue_from {
            if request.guest_room
                || coop.is_some()
                || !launch.plain_stream()
                || launch.client.console().is_none()
            {
                return Err(LaunchRefusal::Conflict("This stream cannot move here.").into());
            }
            h.continue_from_home(&launch.client, app_id, &from)
                .map_err(|why| {
                    anyhow::anyhow!("{}", crate::session_actions::Failure::from(why).message())
                })?;
        }
        launch_back_half(
            h,
            &args,
            launch,
            app,
            coop,
            continuing,
            owner,
            None,
            &mut turn,
            |launch, resume, mode| {
                let (channels, host_audio) = (request.audio_channels, request.guest_room);
                tracing::info!(client = %launch.client.name, resume, app_id, mode, hdr = request.hdr, channels, host_audio, "WebRTC launch parameters");
            },
        )
    })();
    // See [`start_stream`].
    if outcome.is_ok() || turn.is_none() {
        attempt.succeeded();
    }
    if outcome.is_err() {
        own_gpu.failed(turn.is_some());
    }
    outcome.map_err(|error| match error.downcast_ref::<LaunchRefusal>() {
        Some(LaunchRefusal::ApplicationNotFound) => WebRtcLaunchError::InvalidApplication,
        Some(LaunchRefusal::Conflict(message)) => {
            WebRtcLaunchError::SessionActive((*message).into())
        }
        Some(LaunchRefusal::Unavailable(message))
            if butterpollo_session::nucleus::mode::Closed::refused_with(message)
                || *message == crate::workstation::games::MAIN_SCREEN
                || *message == CARD_HUNG =>
        {
            WebRtcLaunchError::Failed((*message).into())
        }
        Some(LaunchRefusal::Unavailable(_)) => WebRtcLaunchError::HostBusy,
        _ => match error.downcast_ref::<crate::nucleus::Refusal>() {
            // Busy or refused by the session; a missing handler or an
            // unavailable Nucleus keeps its own text.
            Some(refusal) if refusal.status == 409 => {
                WebRtcLaunchError::SessionActive(refusal.message.clone())
            }
            _ => WebRtcLaunchError::Failed(format!("{error:#}")),
        },
    })
}
/// The launch refused for want of an encoder, with the encoder check's own cause
/// first (the device's `/serverinfo` keeps it too), then what to do.
pub(crate) fn no_encoder(h: &Shared, uuid: &str) -> anyhow::Error {
    let refused = anyhow::Error::new(LaunchRefusal::NoEncoder);
    let Some(cause) = h.encoder_probe_error.lock().unwrap().clone() else {
        h.record_launch_failure(
            uuid,
            butterpollo_media_policy::encoder_gpu::NO_ENCODER_LAUNCH,
        );
        return refused;
    };
    let cause = format!("The encoder check failed: {cause}");
    h.record_launch_failure(uuid, &cause);
    refused.context(cause)
}

/// Whether a launch should set [`crate::display_session::RESUMES_GAME`] so
/// `display_session_machine::joined_display` joins the running app's display
/// instead of spawning a second empty virtual display (including when another
/// device joins the same running app via `/launch` under `guest_join = "off"`).
pub(super) fn should_resume_game_display(
    resume: bool,
    role: Role,
    in_nucleus: bool,
    guest_room: bool,
    app_id: u32,
    client_uuid: &str,
    running_app: Option<(u32, &str)>,
) -> bool {
    resume
        || (role == Role::Stream
            && !in_nucleus
            && !guest_room
            && app_id != 0
            && running_app.is_some_and(|(id, owner)| {
                id == app_id && !owner.is_empty() && owner != client_uuid
            }))
}

/// Whether a View-streams-only `/launch` admitted before `launch_transition` must be
/// rejected with `401` once the lock is held.
pub(crate) fn view_only_launch_refused(
    guest_view_only: bool,
    invited_view: bool,
    can_launch: bool,
    has_guest: bool,
    requested: u32,
    running_app_id: Option<u32>,
) -> bool {
    if has_guest {
        return false;
    }
    if guest_view_only {
        return true;
    }
    invited_view && !can_launch && !(requested != 0 && running_app_id == Some(requested))
}

/// Whether this launch request enters the resume/join path rather than cold-launching an app.
pub(crate) fn effective_resume(
    resume: bool,
    invited_view: bool,
    control: Option<Control>,
    owner: remote::Owner,
    has_guest: bool,
) -> bool {
    resume
        || invited_view
        || matches!(control, Some(Control::Resume | Control::RunningGame))
        || (control == Some(Control::Monitor) && owner == remote::Owner::Monitor)
        || has_guest
}

/// Check the live roster at the last hand-off to either launch path. The
/// provider must also check again when it publishes a prepared game.
fn recheck_launch_client(clients: &[Client], device: &mut Client, permission: u32) -> Result<()> {
    let uuid = device_uuid(&device.uuid);
    let mut current = None;
    for c in clients
        .iter()
        .filter(|c| c.uuid == uuid && crypto::equal(c.cert.as_bytes(), device.cert.as_bytes()))
    {
        if c.access_ended() || device.access_ended() {
            return Err(LaunchRefusal::Forbidden(CLIENT_ACCESS_ENDED).into());
        }
        let permitted = if permission == butterpollo_session::state::VIEW_STREAMS {
            c.perm & VIEW != 0
        } else {
            c.allows(permission)
        };
        let enabled = c.active();
        current = Some((enabled, permitted));
        if enabled && permitted {
            device.refresh_access(c);
            break;
        }
    }
    if let Some(refusal) = client_launch_refusal(current) {
        return Err(refusal.into());
    }
    Ok(())
}

/// The refusal for a launch whose paired record is `(enabled, permitted)`, or `None` when the
/// record (if any) allows it. `None` input means no record matched the device and its
/// certificate. Each refusal carries its own status and words, so the client can say which
/// fix on the PC unblocks the stream instead of one text for all three.
fn client_launch_refusal(entry: Option<(bool, bool)>) -> Option<LaunchRefusal> {
    match entry {
        None => Some(LaunchRefusal::Unpaired),
        Some((false, _)) => Some(LaunchRefusal::Forbidden(CLIENT_DISABLED)),
        Some((true, false)) => Some(LaunchRefusal::Forbidden(CLIENT_NOT_PERMITTED)),
        Some((true, true)) => None,
    }
}

/// A failed app lookup keeps its own typed status. An unknown app is refused by its producers
/// as `LaunchRefusal::ApplicationNotFound`; statuses are never guessed from message
/// text, so a failure that merely says the same words keeps the status it arrived with.
pub fn launch_app_error(error: anyhow::Error) -> anyhow::Error {
    error
}

#[cfg(test)]
mod app_tests;
#[cfg(test)]
mod coop_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_media_policy::display_session_machine::{
        JoinAsk, JoinedGame, SessionRole, joined_display,
    };

    #[test]
    fn a_browsers_launch_names_its_channels_as_moonlight_does() {
        use crate::stream::audio_encoder::{surround_audio_info, surround_channels};
        let f = crate::state::test_support::Fixture::new();
        for (audio_channels, mask) in [(2, 0x3), (6, 0x3f), (8, 0x63f)] {
            for guest_room in [false, true] {
                let args = WebRtcLaunch {
                    client: f.client(u32::MAX),
                    continue_from: None,
                    pause_and_play: None,
                    peer: std::net::Ipv4Addr::LOCALHOST.into(),
                    this_pc: false,
                    app_id: 7,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    hdr: false,
                    audio_channels,
                    guest_room,
                    output: None,
                }
                .request();
                let info = args.surround_audio_info.as_deref().unwrap();
                assert_eq!(u32::from(surround_channels(Some(info))), audio_channels);
                assert_eq!(surround_audio_info(info).unwrap() >> 16, mask);
                assert_eq!(args.mode.as_deref(), Some("1920x1080x60"));
                assert_eq!(args.host_audio, guest_room);
            }
        }
    }

    #[test]
    fn an_unpaired_device_and_a_disabled_one_are_refused_differently() {
        let unpaired = client_launch_refusal(None).expect("no record refuses");
        let disabled = client_launch_refusal(Some((false, true))).expect("disabled refuses");
        let unpermitted = client_launch_refusal(Some((true, false))).expect("unpermitted refuses");
        assert_eq!(unpaired, LaunchRefusal::Unpaired);
        assert!(matches!(disabled, LaunchRefusal::Forbidden(_)));
        assert_ne!(unpaired.message(), disabled.message(), "distinct words");
        assert_ne!(
            unpermitted.message(),
            disabled.message(),
            "the permission refusal is its own words too"
        );
        assert!(matches!(unpermitted, LaunchRefusal::Forbidden(_)));
        assert!(
            client_launch_refusal(Some((true, true))).is_none(),
            "an allowed record launches"
        );
    }

    #[test]
    fn launch_failures_keep_their_status_instead_of_matching_message_text() {
        let typed = launch_app_error(LaunchRefusal::ApplicationNotFound.into());
        assert_eq!(
            typed.downcast_ref::<LaunchRefusal>(),
            Some(&LaunchRefusal::ApplicationNotFound)
        );
        let words = launch_app_error(anyhow::anyhow!(APPLICATION_NOT_FOUND));
        assert!(
            words.downcast_ref::<LaunchRefusal>().is_none(),
            "message text alone never becomes a 404: {words}"
        );
    }

    #[test]
    fn joining_running_app_sets_resumes_game_display_without_affecting_replacement() {
        // Explicit /resume always sets RESUMES_GAME.
        assert!(should_resume_game_display(
            true,
            Role::Stream,
            false,
            false,
            7,
            "device-1",
            Some((7, "device-1"))
        ));
        // Second client joining the same running app via /launch (e.g. guest_join = "off").
        assert!(should_resume_game_display(
            false,
            Role::Stream,
            false,
            false,
            7,
            "device-2",
            Some((7, "device-1"))
        ));
        // Same owner or unowned running app on plain /launch does NOT set RESUMES_GAME.
        assert!(!should_resume_game_display(
            false,
            Role::Stream,
            false,
            false,
            7,
            "device-1",
            Some((7, "device-1"))
        ));
        assert!(!should_resume_game_display(
            false,
            Role::Stream,
            false,
            false,
            7,
            "device-1",
            Some((7, ""))
        ));
        // Launching a different app (replacement) does NOT set RESUMES_GAME.
        assert!(!should_resume_game_display(
            false,
            Role::Stream,
            false,
            false,
            8,
            "device-2",
            Some((7, "device-1"))
        ));
        // Fresh launch when nothing is running does NOT set RESUMES_GAME.
        assert!(!should_resume_game_display(
            false,
            Role::Stream,
            false,
            false,
            7,
            "device-2",
            None
        ));
        // Background/co-op, guest room, and non-stream roles do NOT inherit display.
        assert!(!should_resume_game_display(
            false,
            Role::Stream,
            true,
            false,
            7,
            "device-2",
            Some((7, "device-1"))
        ));
        assert!(!should_resume_game_display(
            false,
            Role::Stream,
            false,
            true,
            7,
            "device-2",
            Some((7, "device-1"))
        ));
        assert!(!should_resume_game_display(
            false,
            Role::RemoteMonitor,
            false,
            false,
            7,
            "device-2",
            Some((7, "device-1"))
        ));
    }

    #[test]
    fn joining_running_game_shares_display_while_non_guest_desktop_gets_own_display() {
        let resumes = should_resume_game_display(
            false,
            Role::Stream,
            false,
            false,
            7,
            "device-2",
            Some((7, "device-1")),
        );
        assert!(resumes);
        let ask = JoinAsk {
            client: "device-2",
            role: SessionRole::Stream,
            resumes,
            launched: Some(7),
            virtual_mode: true,
            display_mode: "per_client",
            identity: "device-2",
            claim_live: false,
            second_screen: false,
            guest: false,
        };
        let running_game = JoinedGame {
            id: 7,
            display: Some("device-1"),
            background: false,
            desktop: false,
        };
        let running_desktop = JoinedGame {
            desktop: true,
            ..running_game
        };
        // Joining a running game mirrors the game's display (nightjar#292).
        assert_eq!(
            joined_display(&ask, Some(running_game)).as_deref(),
            Some("device-1")
        );
        // Another paired device streaming Desktop under per_client gets its own virtual display (#297).
        assert_eq!(joined_display(&ask, Some(running_desktop)), None);
        // An admitted guest joining Desktop still mirrors the owner's virtual display.
        let guest_ask = JoinAsk { guest: true, ..ask };
        assert_eq!(
            joined_display(&guest_ask, Some(running_desktop)).as_deref(),
            Some("device-1")
        );
    }

    #[test]
    fn access_ends_mid_launch_reports_the_proven_devices_deadline() {
        let f = crate::state::test_support::Fixture::new();
        let mut launch = f.client(u32::MAX);
        let mut ended = launch.clone();
        ended.extra.insert(
            butterpollo_session::state::access::WINDOW.into(),
            serde_json::Value::Null,
        );
        let error = recheck_launch_client(&[ended], &mut launch, VIEW).unwrap_err();
        assert_eq!(error.to_string(), CLIENT_ACCESS_ENDED);
    }

    #[test]
    fn invited_view_client_cannot_bypass_launch_permission_after_toctou() {
        // Invited view-only client without LAUNCH_APPS must be rejected with 401 once the
        // launch lock is held if it has no guest slot and the requested app is no longer running.
        assert!(view_only_launch_refused(
            false, true, false, false, 42, None
        ));
        assert!(view_only_launch_refused(
            false,
            true,
            false,
            false,
            42,
            Some(99)
        ));
        assert!(view_only_launch_refused(
            false,
            true,
            false,
            false,
            0,
            Some(0)
        ));
        // If the requested app is still running, or the client holds a guest slot or LAUNCH_APPS,
        // the post-lock guard admits it (and `effective_resume` keeps `invited_view` on resume).
        assert!(!view_only_launch_refused(
            false,
            true,
            false,
            false,
            42,
            Some(42)
        ));
        assert!(!view_only_launch_refused(
            false, true, false, true, 42, None
        ));
        assert!(!view_only_launch_refused(
            false, true, true, false, 42, None
        ));
        // `guest_view_only` without a guest slot remains rejected even if an app is running.
        assert!(view_only_launch_refused(
            true,
            false,
            false,
            false,
            42,
            Some(42)
        ));
        // `invited_view` forces `resume = true` so it can never cold-launch an app.
        assert!(effective_resume(
            false,
            true,
            None,
            remote::Owner::None,
            false
        ));
        assert!(!effective_resume(
            false,
            false,
            None,
            remote::Owner::None,
            false
        ));
    }

    #[test]
    fn launch_size_validates_all_mode_fields_and_bounds() {
        let cfg = Config::default();
        let size = |mode: &str| {
            let args = LaunchRequest {
                mode: Some(mode.into()),
                ..Default::default()
            };
            launch_size(&args, &cfg)
        };
        assert_eq!(size("1920x1080x60").unwrap(), (1920, 1080));
        assert_eq!(size("2557x1179x59.94").unwrap(), (2556, 1178));
        for bad in [
            "0x0x60",
            "1x1x60",
            "62x1080x60",
            "1920x16386x60",
            "1920x1080",
            "1920x1080x60x1",
            "1920x1080xabc",
        ] {
            assert!(size(bad).is_err(), "expected error for mode {bad:?}");
        }
    }

    #[test]
    fn a_game_that_opens_its_own_windows_session_lets_other_devices_go_on() {
        use crate::{state::test_support::Fixture, workstation::games::BackgroundGames};
        use butterpollo_session::workstation::game::Game;
        use std::sync::{Arc, Mutex};

        /// Opens a session for ever, unless its device gives up.
        #[derive(Default)]
        struct Opening(Mutex<Option<String>>);
        impl BackgroundGames for Opening {
            fn check(&self, _: &Client, _: &Game) -> std::result::Result<(), &'static str> {
                Ok(())
            }
            fn start(
                &self,
                h: &Shared,
                launch: Launch,
                _: Game,
                _: (u32, u32),
                begun: &mut dyn FnMut(),
            ) -> Result<Launch> {
                assert!(h.launch_transition.try_lock().is_err());
                *self.0.lock().unwrap() = Some(launch.client.uuid);
                begun();
                // Another device takes its turn, and only its own launch is its to stop.
                let other = Turn {
                    _transition: h.launch_transition.try_lock().expect("still held"),
                    _started: h.launch_started("phone"),
                };
                assert!(!h.launch_stopped());
                drop(other);
                assert!(!h.stop_launch(|device| device == "phone"));
                assert!(self.0.lock().unwrap().is_some());
                assert!(h.stop_launch(|device| device == "parity-device"));
                assert!(self.0.lock().unwrap().is_none());
                // No later launch is told that it was stopped.
                assert!(!h.launch_stopped());
                bail!("given up")
            }
            fn stop_start(&self, may: &dyn Fn(&str) -> bool) -> bool {
                let mut starting = self.0.lock().unwrap();
                let stopped = starting.as_deref().is_some_and(may);
                if stopped {
                    *starting = None;
                }
                stopped
            }
        }

        let f = Fixture::new();
        let h = &f.host;
        let games: Arc<dyn BackgroundGames> = Arc::new(Opening::default());
        assert!(h.background_games.set(games).is_ok());
        let client = f.client(u32::MAX);
        let app = {
            let mut apps = h.apps.write().unwrap();
            apps[0].cmd = r"C:\Games\Duck\Duck.exe".into();
            apps[0].clone()
        };
        let mut launch = f.launch(client, Role::Stream);
        launch.background = Some(true);
        let args = LaunchRequest {
            mode: Some("1280x720x60".into()),
            ..Default::default()
        };
        let mut turn = Some(Turn {
            _transition: h.launch_transition.lock().unwrap(),
            _started: h.launch_started(&launch.client.uuid),
        });
        let error = launch_back_half(
            h,
            &args,
            launch,
            Some(app),
            None,
            false,
            remote::Owner::None,
            Some(1 << 26),
            &mut turn,
            |_, _, _| {},
        )
        .err()
        .expect("the fake opens nothing");
        assert_eq!(error.to_string(), "given up");
        assert!(turn.is_none() && h.launch_transition.try_lock().is_ok());
    }

    /// A desktop in another device's browser is asked for like one in its app, and keeps its stream
    /// while the player decides. The device's own browser stream ends without a question.
    #[test]
    fn a_desktop_in_another_devices_browser_is_asked_for_before_its_stream_ends() {
        use crate::state::test_support::Fixture;
        use butterpollo_session::session::Transport;

        for (uuid, asks) in [("another", true), ("parity-device", false)] {
            let f = Fixture::new();
            let h = &f.host;
            let client = f.client(u32::MAX);
            let desktop = App::desktop();
            let mut running =
                crate::process::RunningApp::with_environment(&desktop, Default::default()).unwrap();
            running.owner = uuid.into();
            assert!(running.is_only_desktop());
            *h.current_app.lock().unwrap() = Some(running);
            let mut shows = client.clone();
            shows.uuid = uuid.into();
            let mut browser = f.launch(shows, Role::Stream);
            browser.transport = Transport::WebRtc;
            browser.app_id = desktop.id();
            let browser = f.stream(browser);
            let game = {
                let mut apps = h.apps.write().unwrap();
                apps[0].name = "Duck".into();
                apps[0].cmd = r"C:\Games\Duck\Duck.exe".into();
                apps[0].clone()
            };
            let mut launch = f.launch(client, Role::Stream);
            launch.app_id = desktop.id() + 1;
            launch.options.confirm_replace = Some(false);
            let args = LaunchRequest {
                mode: Some("1280x720x60".into()),
                ..Default::default()
            };
            let error = launch_back_half(
                h,
                &args,
                launch,
                Some(game),
                None,
                false,
                remote::Owner::None,
                Some(1 << 26),
                &mut None,
                |_, _, _| {},
            )
            .err()
            .expect("nobody ends the browser's stream here");
            assert_eq!(
                error.to_string().contains("already running"),
                asks,
                "{error}"
            );
            assert_eq!(browser.stopping(), !asks);
            assert!(h.current_app.lock().unwrap().is_some());
        }
    }
}
