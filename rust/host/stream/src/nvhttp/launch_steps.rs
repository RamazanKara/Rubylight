//! The steps of a launch: checking the device and its request, finding the app, building the session,
//! replacing a running game, and preparing the display and the app.

use super::*;
pub(crate) use crate::launch::steps::*;
use crate::session_return::OtherAccount;
use rubylight_protocol::session_switch;

pub fn validate_launch_client(
    h: &Shared,
    connection: &Connection,
    control: Option<Control>,
    resume: bool,
) -> Result<Client> {
    let permission = match control {
        Some(Control::Terminate) => 1 << 26,
        Some(Control::Resume | Control::RunningGame) => 1 << 25,
        _ if resume => 1 << 25,
        _ => 1 << 26,
    };
    if permission == 1 << 25 {
        authenticated_viewer(h, connection)
    } else {
        authenticated(h, connection, permission)
    }
}
pub fn validate_launch_request(
    h: &Shared,
    client: &Client,
    control: Option<Control>,
) -> ControlFlow<Response, remote::Owner> {
    if crate::updater::installing(h) {
        return ControlFlow::Break(xml(
            503,
            &[],
            Some("Rubylight is installing an update. Reconnect shortly.".into()),
        ));
    }
    match control {
        Some(Control::Terminate) => {
            let Some(game) = remote_game(h) else {
                return ControlFlow::Break(xml(
                    409,
                    &[("gamesession", "0".into())],
                    Some("No application is running".into()),
                ));
            };
            if !same_device(&game.owner, &client.uuid)
                && h.device_guests
                    .quit_restricted_in(&game.generation, &client.uuid)
            {
                return ControlFlow::Break(xml(
                    403,
                    &[("gamesession", "0".into())],
                    Some(QUIT_REFUSED.into()),
                ));
            }
            #[cfg(target_os = "linux")]
            if butterpollo_win_io::process::gamescope::reserved()
                && !same_device(&game.owner, &client.uuid)
            {
                return ControlFlow::Break(xml(
                    403,
                    &[("gamesession", "0".into())],
                    Some(QUIT_REFUSED.into()),
                ));
            }
            let guard = h
                .config
                .read()
                .unwrap()
                .remote_takeover_confirm()
                .confirms_quit()
                && !same_device(&game.owner, &client.uuid);
            let mut confirmations = h.confirmations.lock().unwrap();
            if guard
                && !confirmations.confirm(
                    &client.uuid,
                    remote::Confirmation::Terminate,
                    &game.generation,
                    game.app.id,
                    Instant::now(),
                )
            {
                return ControlFlow::Break(xml(410, &[("resume", "0".into()), ("gamesession", "0".into())], Some("This will close the active stream but leave Remote Monitor and Remote Input connected. Launch Terminate again within 60 seconds to confirm this was intentional.".into())));
            }
            confirmations.clear(&client.uuid, remote::Confirmation::Terminate);
            drop(confirmations);
            // While the stream a move waited for still runs: see `Host::stop_app`.
            h.settle_move();
            let canceled = h.sessions.lock().unwrap().stop_host_streams();
            drop(canceled);
            h.stop_app(AppStop::Terminate(&client.uuid));
            return ControlFlow::Break(xml(
                410,
                &[("gamesession", "0".into())],
                Some("Application terminated".into()),
            ));
        }
        Some(Control::DisconnectMonitor) => {
            crate::remote_display::disconnect(h, Some(&client.uuid));
            return ControlFlow::Break(xml(
                410,
                &[("gamesession", "0".into())],
                Some("Remote monitor disconnected".into()),
            ));
        }
        Some(Control::DisconnectInput) => {
            let canceled = h
                .sessions
                .lock()
                .unwrap()
                .stop_role(Role::InputOnly, Some(&client.uuid));
            drop(canceled);
            return ControlFlow::Break(xml(
                410,
                &[("gamesession", "0".into())],
                Some("Remote input disconnected".into()),
            ));
        }
        _ => {}
    }
    let owner = remote_owner(h, &client.uuid);
    if (control == Some(Control::Input) && owner != remote::Owner::None)
        || (control == Some(Control::Monitor) && owner == remote::Owner::Input)
    {
        return ControlFlow::Break(xml(
            409,
            &[("gamesession", "0".into())],
            Some("This device already has a Remote Input or Remote Monitor session. End it first, then try again.".into()),
        ));
    }
    ControlFlow::Continue(owner)
}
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
            let status = match error.downcast_ref::<LaunchFailure>() {
                Some(failure) => failure.0,
                None => error
                    .downcast_ref::<crate::nucleus::Refusal>()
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
    if error.is::<LaunchFailure>()
        || error.is::<crate::nucleus::Refusal>()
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
#[cfg(test)]
mod launch_failure_text_tests {
    use super::*;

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
            assert_eq!(launch_failure_text(&LaunchFailure(503, text).into()), text);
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
