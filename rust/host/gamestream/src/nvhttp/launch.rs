//! The Moonlight launch endpoints, incoming parameters and stream ticket.

use super::*;
use butterpollo_stream::launch::{DeviceOutcome, DeviceProtocol, LaunchRequest, start_stream};

/// The only translation of an HTTP launch into stream choices. Do not return an error
/// here. Admission, the session check and app lookup all have priority over some bad values.
pub(crate) fn request(args: &Args) -> LaunchRequest {
    use butterpollo_media_policy::extensions::LaunchSwitch;
    use rubylight_protocol::{
        clipboard_sync, fec_report, guests_changed, input_repeat, launch_curtain, motion_cover,
        party_audio, running_game, session_cipher,
    };
    let value = |key: &str| args.get(key).map(String::as_str);
    let get = |key: &str| args.get(key).cloned();
    let on = |key: &str| args.get(key).is_some_and(|s| s == "1");
    LaunchRequest {
        app_id: args.get("appid").and_then(|s| s.parse().ok()).unwrap_or(0),
        app_uuid: get("appuuid"),
        input_only: on("input_only"),
        remote_monitor: on("remote_monitor"),
        mic_only: on(butterpollo_session::mic::ONLY_OPTION),
        speakers_only: on("rlSpeakersOnly"),
        pause_and_play: get("rlPauseAndPlay"),
        replace_on_pause: args.get("rlConfirmReplace").is_some_and(|s| s != "0"),
        usb_start: get(rubylight_native_api::usb::START_OPTION),
        confirm_replace: args.get("rlConfirmReplace").map(|v| v == "1"),
        vrr: on("vrr") || on("client_vrr") || on("clientVrrRequested"),
        host_audio: on("localAudioPlayMode"),
        encrypted: args
            .get("corever")
            .is_some_and(|s| s.parse::<u32>().unwrap_or(0) >= 1),
        mode: get("mode"),
        display: butterpollo_session::session::DisplayRequest {
            host: get("hostDisplay")
                .map(|v| butterpollo_media_policy::display_policy::HostDisplay::parse(&v).ok_or(v)),
            virtual_display: args.get("virtualDisplay").map(|s| s != "0"),
            monitor: get(rubylight_native_api::launch_monitor::LAUNCH_OPTION),
            unique_id: get("uniqueid"),
            scale: get("rlDisplayScale")
                .map(butterpollo_media_policy::display_policy::DisplayScale::parse),
            render_scale: args.get("scaleFactor").and_then(|v| v.parse().ok()),
            screen_change: args.get("rlScreenChange").map(|v| v == "1"),
            other_screen: args
                .get("rlOtherScreen")
                .and_then(|v| butterpollo_media_policy::screen_change::parse_size(v)),
            calibration:
                butterpollo_media_policy::hdr_calibration::HdrCalibrationVolume::parse_launch(
                    |key| args.get(key).map(String::as_str),
                ),
        },
        hdr: match args.get("hdrMode").map(String::as_str) {
            Some("0") => Some(false),
            Some("1") => Some(true),
            _ => None,
        },
        hdr_dynamic: LaunchSwitch::parse(args.get("rlHdrDynamic").map(String::as_str)),
        enhancements: butterpollo_media_policy::nvidia_enhance::LaunchChoices {
            hdr: LaunchSwitch::parse(args.get("rlRtxHdr").map(|s| s.trim())),
            video: LaunchSwitch::parse(args.get("rlRtxVideo").map(|s| s.trim())),
        },
        extensions: butterpollo_session::session::LaunchExtensions {
            fec: butterpollo_media_policy::extensions::LaunchFec::parse(value(
                fec_report::LAUNCH_PARAMETER,
            )),
            party_audio: party_audio::requested(value(party_audio::LAUNCH_PARAMETER)),
            motion_cover: motion_cover::requested(value(motion_cover::LAUNCH_PARAMETER)),
            running_game: running_game::requested(value(running_game::LAUNCH_PARAMETER)),
            input_repeat: input_repeat::requested(value(input_repeat::LAUNCH_PARAMETER)),
            clipboard_sync: clipboard_sync::requested(value(clipboard_sync::LAUNCH_PARAMETER)),
            launch_curtain: launch_curtain::requested(value(launch_curtain::LAUNCH_PARAMETER)),
            launch_curtain_progress: launch_curtain::requested(value(
                launch_curtain::PROGRESS_PARAMETER,
            )),
            access_notice: on(rubylight_protocol::access::LAUNCH_PARAMETER),
            guests_changed: on(guests_changed::LAUNCH_PARAMETER),
            session_switch: on(butterpollo_session::session::SESSION_SWITCH_LAUNCH_PARAMETER),
            ltr_ack: session_cipher::ltr_ack_requested(value(
                session_cipher::LTR_ACK_LAUNCH_PARAMETER,
            )),
        },
        sops: on("sops"),
        audio: butterpollo_media_policy::audio_dsp::LaunchChoices {
            night_mode: args.get("audioNightMode").map(|v| v.as_str().into()),
            headphone_surround: args
                .get("audioHeadphoneSurround")
                .map(|v| v.as_str().into()),
        },
        surround_audio_info: get("surroundAudioInfo"),
        surround_params: get("surroundParams"),
        scale_factor: get("scaleFactor"),
        controllers: get("rlControllers"),
        gcmap: get("gcmap"),
        stock_controllers: butterpollo_stream::controller_sessions::stock_bitmap_spec(
            args.get("gcmap").map(String::as_str),
            args.get("remoteControllersBitmap").map(String::as_str),
            args.get("psmap").map(String::as_str),
        ),
        // The private game gate used the surviving launch keys. Even a future
        // rl* option identifies Nightjar, except for these stripped keys.
        nightjar: args.keys().any(|key| {
            key.starts_with("rl")
                && !matches!(
                    key.as_str(),
                    "rlAutoRateTicket"
                        | "rlGuest"
                        | "rlGuestRoom"
                        | "rlGuestRoomOutput"
                        | "rlReturnedFor"
                )
        }),
        gamepad: rubylight_protocol::gamepad_override::parse_gamepad_choice(
            args.get(rubylight_protocol::gamepad_override::GAMEPAD_PARAMETER)
                .map(String::as_str),
        ),
        psmap: get("psmap"),
        rate_change: LaunchSwitch::parse(value(rubylight_protocol::rate_change::LAUNCH_PARAMETER)),
        auto_rate: (|| {
            use butterpollo_stream::auto_rate::{LaunchCheck, Path};
            Some(LaunchCheck {
                wanted_kbps: value("rlAutoRateKbps")?.parse().ok()?,
                link_mbps: value("rlAutoRateLink")?.parse().ok()?,
                path: match value("rlAutoRatePath")? {
                    "local" => Path::Local,
                    "remote" => Path::Remote,
                    "mobile" => Path::Mobile,
                    _ => return None,
                },
                ticket: get("rlAutoRateTicket"),
            })
        })(),
    }
}

#[cfg(all(test, windows))]
use butterpollo_stream::launch::launch_back_half;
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
        return xml(
            400,
            &[],
            Some(butterpollo_stream::quick_suspend::switch::REFUSED.into()),
        );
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

fn terminate_target(h: &Shared, request: &LaunchRequest) -> Option<QuitTarget> {
    if remote::identify(request.app_id, request.app_uuid.as_deref().unwrap_or(""))
        == Some(Control::Terminate)
    {
        QuitTarget::capture(h)
    } else {
        None
    }
}

async fn dispatch(h: Shared, connection: Connection, args: Args, resume: bool) -> Response {
    let request = request(&args);
    let target = terminate_target(&h, &request);
    blocking(move || start_received(h, connection, args, request, resume, target)).await
}
pub(super) async fn blocking(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    let asked = Instant::now();
    tokio::task::spawn_blocking(move || {
        let waited = asked.elapsed();
        if waited >= butterpollo_stream::app_list::SLOW {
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
    let request = request(&args);
    let target = terminate_target(&h, &request);
    start_received(h, connection, args, request, resume, target)
}

pub(super) fn stream_key_id(value: &str) -> Result<u32> {
    // Android sends Java's signed random int; desktop clients can send the
    // same 32 bits as an unsigned decimal. Both forms describe the same IV.
    value
        .parse::<u32>()
        .or_else(|_| value.parse::<i32>().map(|id| id as u32))
        .context("stream key ID must be a signed or unsigned 32-bit decimal integer")
}

struct Moonlight {
    parameters: Args,
    key: Option<String>,
    key_id: Option<String>,
    connection: Connection,
    requested: u32,
    reply: &'static str,
}

fn start_received(
    h: Shared,
    connection: Connection,
    mut args: Args,
    request: LaunchRequest,
    resume: bool,
    target: Option<QuitTarget>,
) -> Response {
    args.remove("rlPauseAndPlay");
    // Spent by now, and the parameters that stay are for the log.
    args.remove("rlAutoRateTicket");
    let protocol = Moonlight {
        key: args.remove("rikey"),
        key_id: args.remove("rikeyid"),
        parameters: args,
        connection: connection.clone(),
        requested: request.app_id,
        reply: if resume { "resume" } else { "gamesession" },
    };
    start_stream(h, connection, request, resume, target, protocol)
}

impl DeviceProtocol for Moonlight {
    type Ticket = (&'static str, u16);
    type Started = Started;
    type Reply = Response;
    fn stream_key(&self) -> Result<([u8; 16], u32)> {
        let key: [u8; 16] = hex::decode(self.key.as_ref().context("missing stream key")?)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid stream key length"))?;
        let key_id = stream_key_id(self.key_id.as_ref().context("missing stream key ID")?)?;

        Ok((key, key_id))
    }
    fn prepare(&self, h: &Shared, launch: &Launch) -> Result<Self::Ticket> {
        let connection = &self.connection;
        let rtsp_port = h.config.read().unwrap().ports()?.rtsp;
        if !launch.rtsp_encrypted
            && butterpollo_stream::network::encryption_mode(
                &h.config.read().unwrap(),
                connection.peer,
            ) == 2
        {
            let (network, setting) = if butterpollo_stream::network::peer_reach(connection.peer)
                <= butterpollo_stream::network::Reach::Lan
            {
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

        Ok((scheme, rtsp_port))
    }
    fn started(
        &self,
        h: &Shared,
        launch: &Launch,
        control: Option<Control>,
        (scheme, port): Self::Ticket,
    ) -> anyhow::Result<Started> {
        let url = rtsp_url(scheme, self.connection.local.ip(), port);
        Ok(started(h, launch, control, self.reply, url))
    }
    fn log_parameters(&self, launch: &Launch, resume: bool, mode: &str) {
        let args = &self.parameters;
        let extra =
            (!args.contains_key("mode") && !mode.is_empty()).then(|| format!("mode={mode}"));
        let parameters = args
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .chain(extra)
            .collect::<Vec<_>>()
            .join("&");
        tracing::info!(client = %launch.client.name, resume, ?parameters, "Moonlight launch parameters");
    }
    fn reply(&self, outcome: DeviceOutcome<Started>) -> Response {
        match outcome {
            DeviceOutcome::Unauthorized(message) => xml(401, &[], Some(message)),
            DeviceOutcome::Refused(reason) => xml(
                launch_steps::status(&reason),
                &[],
                Some(reason.message().into()),
            ),
            DeviceOutcome::Action(action) => action_response(action),
            DeviceOutcome::Stream {
                mut result,
                resume,
                auto_rate,
            } => {
                if let Ok(started) = &mut result {
                    started.auto_rate = auto_rate;
                }
                let driver_ready =
                    result.is_ok() && butterpollo_win_display::display::virtual_display_available();
                launch_response(result, self.requested, self.reply, resume, driver_ready)
            }
        }
    }
}

#[cfg(test)]
mod order_tests;

#[cfg(test)]
mod reference_tests;
#[cfg(test)]
mod request_tests;
