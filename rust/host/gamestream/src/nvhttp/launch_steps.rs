//! Translate launch results and remote actions into Moonlight replies.

use super::*;
pub(crate) use butterpollo_stream::launch::steps::{Action, launch_warning};
#[cfg(test)]
pub(crate) use butterpollo_stream::launch::steps::{force_vsync, retain_launch_app};
use butterpollo_stream::session_return::OtherAccount;
use rubylight_protocol::session_switch;
#[cfg(any(test, feature = "test-support"))]
use {butterpollo_session::state::App, std::ops::ControlFlow};

pub(super) fn action_response(action: Action) -> Response {
    let (status, message) = match action {
        Action::GameChanged => (409, "The game changed before it could be closed."),
        Action::Installing => {
            return xml(
                503,
                &[],
                Some("Rubylight is installing an update. Reconnect shortly.".into()),
            );
        }
        Action::NothingRunning => (409, "No application is running"),
        Action::QuitRefused => (403, QUIT_REFUSED),
        Action::ConfirmTerminate => {
            return xml(410, &[("resume", "0".into()), ("gamesession", "0".into())], Some("This will close the active stream but leave Remote Monitor and Remote Input connected. Launch Terminate again within 60 seconds to confirm this was intentional.".into()));
        }
        Action::Terminated => (410, "Application terminated"),
        Action::MonitorDisconnected => (410, "Remote monitor disconnected"),
        Action::InputDisconnected => (410, "Remote input disconnected"),
        Action::RemoteSessionActive => (
            409,
            "This device already has a Remote Input or Remote Monitor session. End it first, then try again.",
        ),
    };
    xml(status, &[("gamesession", "0".into())], Some(message.into()))
}
#[cfg(any(test, feature = "test-support"))]
pub fn validate_launch_request(
    h: &Shared,
    client: &Client,
    control: Option<Control>,
) -> ControlFlow<Response, remote::Owner> {
    butterpollo_stream::launch::steps::validate_launch_request(h, client, control)
        .map_break(action_response)
}

#[cfg(any(test, feature = "test-support"))]
pub fn build_launch_session(
    connection: &Connection,
    args: &Args,
    client: Client,
    app_id: u32,
    role: Role,
    key: [u8; 16],
    key_id: u32,
) -> Launch {
    build_launch(
        connection.peer.ip(),
        args,
        client,
        app_id,
        role,
        key,
        key_id,
    )
}
/// A started session's reply key (`gamesession` or `resume`), RTSP URL and launch warning.
pub struct Started {
    key: String,
    url: String,
    pub(super) auto_rate: Option<String>,
    warning: Option<(String, String)>,
    target: Option<String>,
    /// The stream shows the PC's desktop: there is no game to quit.
    desktop: bool,
    controllers_only: bool,
}
/// The session URL a launch reply names, on the address the client reached.
pub(super) fn rtsp_url(scheme: &str, local: std::net::IpAddr, port: u16) -> String {
    match local {
        std::net::IpAddr::V4(ip) => format!("{scheme}://{ip}:{port}"),
        std::net::IpAddr::V6(ip) => format!("{scheme}://[{ip}]:{port}"),
    }
}
pub fn started(
    h: &Shared,
    launch: &Launch,
    control: Option<Control>,
    reply: &str,
    url: String,
) -> Started {
    let target = if launch.runs_apart() {
        Some(
            rubylight_native_api::session::GameTarget::for_stream(launch.app_id, &launch.id)
                .to_string(),
        )
    } else if !launch.plain_stream() {
        Some("separate".into())
    } else if launch.guest().is_none() {
        remote_game(h)
            .filter(|game| {
                same_device(&game.owner, &launch.client.uuid)
                    && names_game(h, launch.app_id, Some(game))
            })
            .map(|game| game_target(h, &game).to_string())
    } else {
        None
    };
    // For a guest too, who may not quit but still leaves a desktop rather than a game.
    let desktop = launch.plain_stream()
        && remote_game(h)
            .is_some_and(|game| game.app.desktop && names_game(h, launch.app_id, Some(&game)));
    Started {
        key: reply.into(),
        auto_rate: None,
        url,
        warning: launch_warning(launch, control),
        target,
        desktop,
        controllers_only: launch.nucleus.is_some(),
    }
}
pub fn launch_response(
    result: Result<Started>,
    requested: u32,
    reply: &str,
    resume: bool,
    driver_ready: bool,
) -> Response {
    match result {
        Ok(Started {
            key,
            url,
            warning,
            auto_rate,
            target,
            desktop,
            controllers_only,
        }) => {
            let mut fields = vec![
                (key.as_str(), "1".into()),
                ("sessionUrl0", url),
                ("VirtualDisplayDriverReady", driver_ready.to_string()),
            ];
            // Additive: clients that do not know these tags ignore them.
            if let Some(offer) = auto_rate {
                fields.push(("autoRateCheck", offer));
            }
            if let Some(game) = target {
                fields.push(("GameQuitTarget", game));
            }
            if desktop {
                fields.push((super::GAME_IS_DESKTOP, "1".into()));
            }
            // A co-op player's keyboard, mouse, touch and pen reach nothing
            // (`nucleus::Player::input`), so the client may leave them to its own device.
            if controllers_only {
                fields.push(("ControllersOnly", "1".into()));
            }
            if let Some((code, message)) = warning {
                fields.push(("clientWarning", code));
                fields.push(("clientWarningMessage", message));
            }
            xml(200, &fields, None)
        }
        Err(error) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                app_id = requested,
                resume,
                "Moonlight session launch failed"
            );
            let status = match error.downcast_ref::<LaunchRefusal>() {
                Some(failure) => status(failure),
                None => error
                    .downcast_ref::<butterpollo_stream::nucleus::Refusal>()
                    .map_or(503, |refusal| refusal.status),
            };
            let mut fields = vec![(reply, "0".into())];
            // Additive, like the warning above.
            if error.is::<OtherAccount>() {
                fields.push((
                    session_switch::REFUSAL,
                    session_switch::OTHER_ACCOUNT.into(),
                ));
            }
            xml(status, &fields, Some(launch_failure_text(&error)))
        }
    }
}
/// What the device shows for a failed launch: the error, after what it means and what to do about
/// it where Help & diagnostics knows it. The host's own refusals say both already.
fn launch_failure_text(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    if error.is::<LaunchRefusal>()
        || error.is::<butterpollo_stream::nucleus::Refusal>()
        || error.is::<OtherAccount>()
    {
        return text;
    }
    match butterpollo_session::error_catalog::for_detail(&text) {
        Some(butterpollo_session::error_catalog::Explanation {
            title,
            next_step: Some(next_step),
        }) => format!("{title}. {next_step} Details: {text}"),
        _ => text,
    }
}
pub(super) fn status(failure: &LaunchRefusal) -> u16 {
    match failure {
        LaunchRefusal::Invalid(_) => 400,
        LaunchRefusal::Unpaired => 401,
        LaunchRefusal::Forbidden(_) => 403,
        LaunchRefusal::ApplicationNotFound => 404,
        LaunchRefusal::Guest(reason) => reason.status(),
        LaunchRefusal::Conflict(_) => 409,
        LaunchRefusal::ConfirmReplacement => 410,
        LaunchRefusal::Unavailable(_) | LaunchRefusal::NoEncoder => 503,
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn resolve_launch_app(
    h: &Shared,
    args: &Args,
    client: &Client,
    requested: u32,
    control: Option<Control>,
    owner: remote::Owner,
    resume: bool,
) -> Result<(
    Role,
    Option<App>,
    u32,
    Option<butterpollo_stream::nucleus::CoopApp>,
)> {
    butterpollo_stream::launch::steps::resolve_launch_app(
        h,
        &super::launch::request(args),
        client,
        requested,
        control,
        owner,
        resume,
    )
}

pub fn build_launch(
    peer: std::net::IpAddr,
    args: &Args,
    client: Client,
    app_id: u32,
    role: Role,
    key: [u8; 16],
    key_id: u32,
) -> Launch {
    butterpollo_stream::launch::steps::build_launch(
        peer,
        &super::launch::request(args),
        client,
        app_id,
        role,
        key,
        key_id,
    )
}

#[cfg(test)]
mod launch_failure_text_tests {
    use super::*;
    use butterpollo_stream::launch::{
        CARD_HUNG, NOTHING_TO_RESUME, RESUME_GAME_CHANGED, STILL_CLOSING, WEBRTC_HELD_BY_OTHER,
    };

    /// Nightjar compares these word for word (`nightjar_policy::continue_here::resume_refusal`,
    /// `recovery::host_still_closing`), older versions included, so no help text may join them.
    #[test]
    fn the_refusals_clients_compare_stay_word_for_word() {
        for text in [
            NOTHING_TO_RESUME,
            RESUME_GAME_CHANGED,
            WEBRTC_HELD_BY_OTHER,
            STILL_CLOSING,
            CARD_HUNG,
        ] {
            assert_eq!(launch_failure_text(&anyhow::anyhow!(text)), text);
            assert_eq!(
                launch_failure_text(&LaunchRefusal::Unavailable(text).into()),
                text
            );
        }
        assert_eq!(
            NOTHING_TO_RESUME,
            "no application or remote monitor to resume"
        );
        assert_eq!(RESUME_GAME_CHANGED, "The game running on this PC changed");
        assert_eq!(
            WEBRTC_HELD_BY_OTHER,
            "Another device is streaming over WebRTC"
        );
        assert_eq!(
            STILL_CLOSING,
            "The previous stream is still closing. Try again in a few seconds."
        );
    }
}
