//! `/launch` and `/resume`, and the launch of a WebRTC session: the order of a launch, the same for both
//! transports (`launch_back_half`). Its steps are in `launch_steps`.

use super::*;
pub(crate) use crate::launch::timed;
use crate::launch::{
    TimedLaunch, Turn, effective_resume, launch_back_half, no_encoder, view_only_launch_refused,
};
#[cfg(test)]
use std::sync::Arc;

// Launching prepares displays and audio and runs prep commands, for seconds
// to minutes: on the blocking pool, not on the workers that serve every
// other request.
pub(super) async fn launch(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    Query(args): Query<Args>,
) -> Response {
    // Older hosts have no such endpoint. A lost parameter, stale offer or
    // unrecognized route must never become an ordinary replacement launch.
    if (uri.path() == "/launch-paused") != args.contains_key("rlPauseAndPlay") {
        return xml(400, &[], Some(crate::quick_suspend::switch::REFUSED.into()));
    }
    dispatch(h, connection, args, false).await
}
pub(super) async fn resume(
    State(h): State<Shared>,
    Extension(connection): Extension<Connection>,
    Query(args): Query<Args>,
) -> Response {
    dispatch(h, connection, args, true).await
}

fn terminate_target(h: &Shared, args: &Args) -> Option<QuitTarget> {
    let requested = args
        .get("appid")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0);
    if remote::identify(requested, args.get("appuuid").map_or("", String::as_str))
        == Some(Control::Terminate)
    {
        QuitTarget::capture(h)
    } else {
        None
    }
}

async fn dispatch(h: Shared, connection: Connection, args: Args, resume: bool) -> Response {
    let target = terminate_target(&h, &args);
    blocking(move || start_received(h, connection, args, resume, target)).await
}
pub(super) async fn blocking(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    let asked = Instant::now();
    tokio::task::spawn_blocking(move || {
        let waited = asked.elapsed();
        if waited >= slow_list::SLOW {
            tracing::info!(
                waited_ms = waited.as_millis() as u64,
                "a launch or close request waited for a thread"
            );
        }
        work()
    })
    .await
    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
#[cfg(any(test, feature = "test-support"))]
pub fn start(h: Shared, connection: Connection, args: Args, resume: bool) -> Response {
    let target = terminate_target(&h, &args);
    start_received(h, connection, args, resume, target)
}

fn start_received(
    h: Shared,
    connection: Connection,
    args: Args,
    resume: bool,
    target: Option<QuitTarget>,
) -> Response {
    let began = Instant::now();
    let timing = TimedLaunch::since(began);
    // A game an earlier host run left running with its settings files swapped in is the running
    // app this launch joins, not one to start beside it (issue #187).
    crate::game_settings::adopt(&h);
    let requested = args
        .get("appid")
        .and_then(|id| id.parse::<u32>().ok())
        .unwrap_or(0);
    let active = remote_game(&h);
    let control = remote::identify(requested, args.get("appuuid").map_or("", String::as_str))
        .or_else(|| {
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
                game.app.id == launch_steps::launch_target(&h, &args, requested)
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
                    && !args.get("input_only").is_some_and(|v| v == "1")
                    && !args.get("remote_monitor").is_some_and(|v| v == "1")
                    && !crate::nvhttp::launch_steps::mic_only_requested(&args) =>
            {
                guest_view_only = true;
                Ok(client)
            }
            _ => Err(error),
        }
    });
    let refuse_guest = |refusal: butterpollo_session::multiclient::Refusal| {
        launch_response(
            Err(LaunchFailure(refusal.status(), refusal.message()).into()),
            requested,
            if resume { "resume" } else { "gamesession" },
            resume,
            false,
        )
    };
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
            return xml(401, &[], Some(error.to_string()));
        }
    };
    // The USB devices it brought ahead stay for as long as this takes.
    let usb_start = args.get(rubylight_native_api::usb::START_OPTION);
    let _usb = h.usb.launching(&client.uuid, usb_start.map(String::as_str));
    if let Some(generation) = args.get("rlPauseAndPlay")
        && (resume
            || control.is_some()
            || invited_view
            || guest_view_only
            || joins_running
            || requested == 0
            || args
                .get("rlConfirmReplace")
                .is_some_and(|answer| answer != "0")
            || !rubylight_native_api::quick_suspend::valid_generation(generation))
    {
        return xml(409, &[], Some(crate::quick_suspend::switch::REFUSED.into()));
    }
    // Terminate and disconnect tiles act before app resolution. A sound
    // session must never dispatch a stale action from the PC's app list.
    if control.is_some() {
        if launch_steps::speakers_only_requested(&args) {
            return xml(
                400,
                &[],
                Some(
                    "Speakers only needs a new session without a microphone or remote action"
                        .into(),
                ),
            );
        }
        if launch_steps::mic_only_requested(&args) {
            return xml(400, &[], Some("a microphone-only session is a launch, not a resume or a remote session action".into()));
        }
    }
    // A device joining another device's game becomes its guest when `guest_join` lets it
    // (`multiclient`), and may wait for the owner's answer: before the launch lock, so other
    // launches, the owner's among them, go on meanwhile. Otherwise it streams as it always did.
    let plain = matches!(control, None | Some(Control::Resume | Control::RunningGame))
        && !args.get("input_only").is_some_and(|v| v == "1")
        && !args.get("remote_monitor").is_some_and(|v| v == "1");
    let mut gate_attempts = 0u8;
    let (guest, transition) = loop {
        let active_now = remote_game(&h);
        let joins_game = resume
            || matches!(control, Some(Control::Resume | Control::RunningGame))
            || names_running(active_now.as_ref());
        // These two tiles only disconnect the caller's own peripheral session.
        let guest = if matches!(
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
        }
        let transition = h.launch_transition.lock().unwrap();
        let joins_now = resume
            || matches!(control, Some(Control::Resume | Control::RunningGame))
            || names_running(remote_game(&h).as_ref());
        if guest.is_none() && plain && joins_now && h.device_guests.requires_guest_gate(&h, &client)
        {
            drop(transition);
            gate_attempts += 1;
            if gate_attempts >= 3 {
                return launch_response(
                    Err(still_closing(&h)),
                    requested,
                    if resume { "resume" } else { "gamesession" },
                    resume,
                    false,
                );
            }
            continue;
        }
        break (guest, transition);
    };
    // If the running game exited (or changed) before the launch lock was acquired, a
    // View-streams-only client admitted for guest-join or an invite must not fall through
    // to launching an app.
    let running_app_id = remote_game(&h).map(|game| game.app.id);
    if view_only_launch_refused(
        guest_view_only,
        invited_view,
        client.allows(butterpollo_session::state::LAUNCH_APPS),
        guest.is_some(),
        launch_steps::launch_target(&h, &args, requested),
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
        return xml(
            401,
            &[],
            Some("There is no game to watch right now. To start one, this device needs Launch apps, in the Rubylight console under Devices.".into()),
        );
    }
    // A queued Terminate tile must never close a restored game, including
    // for the original owner who normally needs no second confirmation.
    if control == Some(Control::Terminate) && !target.is_some_and(|target| target.matches(&h)) {
        return xml(
            409,
            &[("gamesession", "0".into())],
            Some("The game changed before it could be closed.".into()),
        );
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
            && !args.get("input_only").is_some_and(|v| v == "1")
            && !args.get("remote_monitor").is_some_and(|v| v == "1"),
    );
    // A new stream: the last one's failure no longer describes it.
    h.clear_failure(&client.uuid);
    // The reply names the endpoint Moonlight called. Android and iOS read
    // <gamesession> from /launch and fail without it, also when the launch
    // joins the running game.
    let reply = if resume { "resume" } else { "gamesession" };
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
        return launch_response(Err(error), requested, reply, resume, false);
    }
    h.request_codec_probe();
    h.ask_pyrowave();
    let owner = match validate_launch_request(&h, &client, control) {
        ControlFlow::Continue(owner) => owner,
        ControlFlow::Break(response) => return response,
    };
    // A guest streams the running game, also when it named the game in a `/launch`.
    let required_permission = Some(
        if crate::nvhttp::launch_steps::speakers_only_requested(&args) {
            butterpollo_session::state::VIEW_STREAMS | butterpollo_session::state::LAUNCH_APPS
        } else if resume
            || invited_view
            || guest.is_some()
            || matches!(control, Some(Control::Resume | Control::RunningGame))
        {
            1 << 25
        } else {
            1 << 26
        },
    );
    let resume = effective_resume(resume, invited_view, control, owner, guest.is_some());
    // Stock clients can omit mode on /resume. The fallback (usually 1080p)
    // cannot acquire a still-live Mac virtual display of a different size.
    #[cfg(target_os = "macos")]
    let args = {
        let mut args = args;
        if resume && !args.contains_key("mode") {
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
                args.insert(
                    "mode".into(),
                    format!("{width}x{height}x{}.{:03}", mhz / 1000, mhz % 1000),
                );
            }
        }
        args
    };
    let result = (|| -> Result<Started> {
        if let Some(id) = guest
            && !h.device_guests.guest_live(&h, id)
        {
            let lost = h.device_guests.place_lost(id, &client);
            return Err(LaunchFailure(lost.status(), lost.message()).into());
        }
        let key: [u8; 16] = hex::decode(args.get("rikey").context("missing stream key")?)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid stream key length"))?;
        let key_id = stream_key_id(args.get("rikeyid").context("missing stream key ID")?)?;
        let (role, app, app_id, coop) = timed("app lookup", || {
            resolve_launch_app(&h, &args, &client, requested, control, owner, resume)
        })?;
        // A library reload inside resolve_launch_app can change the target
        // after admission. Never turn that change into an unapproved join.
        if guest.is_none()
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
        let mut launch =
            build_launch_session(&connection, &args, client, app_id, role, key, key_id);
        launch.timeline = timing.0.clone();
        crate::session_return::bind(&h, &mut launch)?;
        if let Some(id) = guest {
            launch.options.insert(
                butterpollo_session::multiclient::LAUNCH_OPTION.into(),
                id.to_string(),
            );
        }
        if launch.speakers_only() {
            crate::stream::check_speakers(&crate::stream::effective_config(&h, &launch)?)?;
        }
        // A refused `rlFecPercentage` fails the launch rather than streaming
        // with protection the client did not ask for.
        butterpollo_media_policy::extensions::fec_choice(&launch.options)?;
        // And a refused `rlHdrDynamic`.
        butterpollo_media_policy::extensions::hdr_dynamic_choice(&launch.options)?;
        // So does a refused `rlRateChange`, rather than a stream without 0x553C.
        butterpollo_media_policy::rate_change::launch_choice(&launch.options)?;
        // And a display scale Windows does not offer (`rlDisplayScale`).
        butterpollo_media_policy::display_policy::client_display_scale(&launch.options)?;
        // Co-op entries keep their dedicated path regardless of background settings.
        launch.background = Some(coop.is_none() && validate_background_launch(&h, &launch)?);
        // Beside another device's game a Moonlight stream never ends what that device streams,
        // whether it joins by `/resume` or by a `/launch` of the Resume or Running Game tile.
        if resume
            && launch.plain_stream()
            && !plays_game(&h, &launch.client.uuid)
            && h.sessions
                .lock()
                .unwrap()
                .plain_webrtc_held_by_other(&launch.client.uuid)
        {
            return Err(LaunchFailure(409, WEBRTC_HELD_BY_OTHER).into());
        }
        let rtsp_port = h.config.read().unwrap().ports()?.rtsp;
        if !launch.rtsp_encrypted
            && crate::network::encryption_mode(&h.config.read().unwrap(), connection.peer) == 2
        {
            let (network, setting) =
                if crate::network::peer_reach(connection.peer) <= crate::network::Reach::Lan {
                    ("the local network", "Local network encryption")
                } else {
                    ("the internet", "Internet encryption")
                };
            bail!(
                "this PC requires encrypted streams on {network} and this device cannot encrypt: update its Moonlight app, or set {setting} to Optional (when supported) in the Rubylight console"
            );
        }
        let scheme = if launch.rtsp_encrypted {
            "rtspenc"
        } else {
            "rtsp"
        };
        let launch = launch_back_half(
            &h,
            &args,
            launch,
            app,
            coop,
            resume,
            owner,
            required_permission,
            &mut turn,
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
            return Err(LaunchFailure(lost.status(), lost.message()).into());
        }
        let url = rtsp_url(scheme, connection.local.ip(), rtsp_port);
        let mut response = started(&h, &launch, control, reply, url);
        if !resume
            && control.is_none()
            && !joins_running
            && !connection.second_screen
            && !args.contains_key("rlPauseAndPlay")
        {
            response.auto_rate = crate::auto_rate::launch(&h, &connection, &launch, &args);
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
    let driver_ready =
        result.is_ok() && butterpollo_win_display::display::virtual_display_available();
    launch_response(result, requested, reply, resume, driver_ready)
}

#[cfg(test)]
mod order_tests;
