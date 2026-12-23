//! `GET` and `POST /session/frame-generation`: frames Lossless Scaling generates for the game the
//! caller streams (`butterpollo_stream::frame_generation`). A request says on or off and a base
//! frame rate; what runs on the PC for it is the PC's own setting.
use super::{Failure, Reply, caller, json, read_body, require, require_view_or_launch};
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_media_policy::lossless::Choice;
use butterpollo_session::{
    native::{LAUNCH, host_control},
    state::Client,
};
use butterpollo_stream::{
    frame_generation::{self, Refused, State as Generated, Status},
    lossless::Cause,
    pc_access,
    state::Shared,
    tls::Connection,
};
use rubylight_native_api::{
    error::ErrorCode,
    frame_generation::{
        BASE_FPS, FrameGenerationReason, FrameGenerationRequest, FrameGenerationState,
        FrameGenerationStatus,
    },
};

/// It starts and closes a program on the PC and changes a game's settings there, so it takes
/// more than the stream alone.
fn require_change(client: &Client) -> Result<(), Failure> {
    require(client, LAUNCH, "Launch apps")?;
    super::require_host_control(client)
}

fn to_wire(status: Status, can_change: bool) -> FrameGenerationStatus {
    let (state, reason) = match status.state {
        Generated::Off => (FrameGenerationState::Off, None),
        Generated::Starting => (FrameGenerationState::Starting, None),
        Generated::On => (FrameGenerationState::On, None),
        Generated::NextStart => (FrameGenerationState::NextStart, None),
        Generated::Failed(cause) => (FrameGenerationState::Failed, Some(reason_of(cause))),
    };
    FrameGenerationStatus {
        state,
        enabled: status.choice.enabled,
        base_fps: status.choice.base_fps,
        target_fps: status.target_fps,
        holds_base: status.holds_base,
        replaces_game_frames: status.replaces_game_frames,
        can_change,
        reason,
        app: status.app,
    }
}

fn reason_of(cause: Cause) -> FrameGenerationReason {
    match cause {
        Cause::NeverOpened => FrameGenerationReason::NeverOpened,
        Cause::NoHotkey => FrameGenerationReason::NoHotkey,
        Cause::Closed => FrameGenerationReason::Closed,
        Cause::NotInFront => FrameGenerationReason::NotInFront,
        Cause::NotStarted => FrameGenerationReason::NotStarted,
    }
}

/// `GET /session/frame-generation`. A caller with nothing to switch reads `unavailable`.
pub async fn read(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    require_view_or_launch(&client)?;
    let can_change = client.allows(LAUNCH) && host_control(&client);
    let status = tokio::task::spawn_blocking(move || frame_generation::status(&h, &client.uuid))
        .await
        .map_err(|_| stopped())?;
    let status = match status {
        Ok(status) => to_wire(status, can_change),
        Err(Refused::Failed(error)) => return Err(failed(&error).into()),
        Err(_) => FrameGenerationStatus {
            state: FrameGenerationState::Unavailable,
            enabled: false,
            base_fps: None,
            target_fps: 0,
            holds_base: false,
            replaces_game_frames: false,
            can_change: false,
            reason: None,
            app: String::new(),
        },
    };
    Ok(json(StatusCode::OK, &status))
}

/// `POST /session/frame-generation` with `{"enabled": true, "base_fps": 60}`.
pub async fn change(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    require_change(&caller(&h, &c)?)?;
    let bytes = read_body(request).await?;
    let request: FrameGenerationRequest = serde_json::from_slice(&bytes).map_err(|error| {
        Failure::new(
            ErrorCode::InvalidRequest,
            format!("The body is not a frame generation request: {error}."),
        )
    })?;
    if request.base_fps.is_some_and(|fps| !BASE_FPS.contains(&fps)) {
        return Err(Failure::new(
            ErrorCode::InvalidValue,
            format!(
                "base_fps must be {} to {}, or null for half the generated frame rate.",
                BASE_FPS.start(),
                BASE_FPS.end()
            ),
        )
        .into());
    }
    let choice = Choice {
        enabled: request.enabled,
        base_fps: request.base_fps,
    };
    // Asked again once the body is here: a device that lost its permission while it was sending
    // changes nothing.
    let status = tokio::task::spawn_blocking(move || -> Result<Status, Failure> {
        let client = caller(&h, &c)?;
        require_change(&client)?;
        frame_generation::set(&h, &client.uuid, choice).map_err(refused)
    })
    .await
    .map_err(|_| stopped())??;
    Ok(json(StatusCode::OK, &to_wire(status, true)))
}

fn refused(refused: Refused) -> Failure {
    match refused {
        Refused::Access(pc_access::Refused::NoStream) => Failure::new(
            ErrorCode::NoSession,
            "Generated frames are switched by the device that streams the game.",
        ),
        Refused::Access(pc_access::Refused::Apart) => Failure::new(
            ErrorCode::NotWritable,
            "This stream shares the PC with the person sitting at it, so Lossless Scaling stays as it is.",
        ),
        Refused::NoGame => Failure::new(
            ErrorCode::NotWritable,
            "No game runs that Lossless Scaling could generate frames for.",
        ),
        Refused::NotInstalled => Failure::new(
            ErrorCode::NotWritable,
            "Lossless Scaling was not found on this PC.",
        ),
        Refused::Failed(error) => failed(&error),
    }
}
fn failed(error: &anyhow::Error) -> Failure {
    tracing::warn!(error = %format!("{error:#}"), "native API: generated frames could not be read or changed");
    Failure::new(
        ErrorCode::Internal,
        "The game's settings could not be read or saved on the PC.",
    )
}
fn stopped() -> Failure {
    Failure::new(ErrorCode::Internal, "The change ended before it was done.")
}
