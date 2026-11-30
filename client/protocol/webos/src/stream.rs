//! Starting a stream: the shared launch flow (`nightjar_core::connect::launch`) on a worker
//! thread, then [`Session::start`] with the TV's decoder and audio output. Stages, the end of the
//! stream and what the host asks of controllers reach the UI thread as [`Event`]s.

use std::sync::mpsc::Sender;
use std::sync::Arc;

use nightjar_core::connect::launch::{
    ConfirmChoice, ConfirmReplace, HostClientLaunch, LaunchFlowError, LaunchFlowOptions,
    LaunchOutcome, LaunchTarget, execute_launch_or_resume,
};
use nightjar_core::control::{ConnectionStatus, ControlEvent};
use nightjar_core::http::{HostClient, LaunchRequest};
use nightjar_core::sdp::*;
use nightjar_core::session::{
    HostInfo, Interrupt, Listener, Location, Session, SessionConfig, Stage,
};
use nightjar_policy::http::{App, AppControl, AppRole, Feature, ServerInfo};

use crate::app::Event;
use crate::logf;
use crate::media::{self, MediaShared};
use crate::settings::{Codec, StreamOptions};

/// What a stream needs to start.
pub struct Request {
    pub uuid: String,
    pub address: String,
    pub app: App,
    pub options: StreamOptions,
    pub gamepad_mask: u16,
}

/// A running stream, owned by the UI thread.
pub struct Running {
    pub session: Session,
    pub uuid: String,
    pub app_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: &'static str,
    pub media: Arc<MediaShared>,
    /// The PC's HTTP client for requests during the stream (bitrate).
    pub client: HostClient,
    /// The PC changes the bitrate during a stream (`Feature::RuntimeBitrate`).
    pub runtime_bitrate: bool,
    pub bitrate_kbps: u32,
    /// The commands the PC offers to run (`Feature::ServerCommands`), and whether it takes their
    /// index as one byte (Rubylight) or four.
    pub server_commands: Vec<String>,
    pub one_byte_commands: bool,
}

struct AlwaysConfirm;

impl ConfirmReplace for AlwaysConfirm {
    // The person already chose to quit the running game before this launch was sent.
    fn confirm_replace(&self, _terminate_only: bool) -> ConfirmChoice {
        ConfirmChoice::Confirmed
    }
}

struct EventListener {
    events: Sender<Event>,
    media: Arc<MediaShared>,
}

impl Listener for EventListener {
    fn stage_starting(&self, stage: Stage) {
        let _ = self.events.send(Event::Stage(stage_words(stage)));
    }

    fn host_control_messages(&self, messages: &[u16]) {
        *self.media.control_messages.lock().unwrap_or_else(|p| p.into_inner()) = messages.to_vec();
    }

    fn stage_failed(&self, stage: Stage, error: i32) {
        logf!("stage {} failed: {error}", stage.name());
    }

    fn connection_terminated(&self, error: i32) {
        let _ = self.events.send(Event::StreamEnded {
            message: termination_text(error),
        });
    }

    fn control_event(&self, event: ControlEvent) {
        match event {
            ControlEvent::Rumble {
                controller,
                low_frequency,
                high_frequency,
            } => {
                let _ = self.events.send(Event::Rumble {
                    controller,
                    low: low_frequency,
                    high: high_frequency,
                });
            }
            ControlEvent::SetMotionEventState {
                controller,
                motion_type,
                report_rate_hz,
            } => {
                let _ = self.events.send(Event::Motion {
                    controller,
                    kind: motion_type,
                    rate_hz: report_rate_hz,
                });
            }
            ControlEvent::HdrMode { enabled, metadata } => {
                logf!("host HDR mode: {enabled}");
                self.media.set_hdr(enabled, metadata);
            }
            ControlEvent::LaunchCurtain(state) => {
                let _ = self.events.send(Event::Curtain(state));
            }
            ControlEvent::QuickSuspend(report) => {
                let _ = self.events.send(Event::Suspend(report));
            }
            ControlEvent::StreamDvrState(report) => {
                let _ = self.events.send(Event::ReplayState(report));
            }
            ControlEvent::StreamDvrClip(clip) => {
                let _ = self.events.send(Event::ReplayClip(clip));
            }
            ControlEvent::ConnectionStatus(status) => {
                let _ = self.events.send(Event::ConnectionPoor(status == ConnectionStatus::Poor));
            }
            _ => {}
        }
    }

    fn log(&self, message: &str) {
        logf!("{message}");
    }
}

fn stage_words(stage: Stage) -> String {
    match stage {
        Stage::RtspHandshake => "Negotiating the stream…",
        Stage::ControlStreamInit | Stage::ControlStreamStart => "Connecting to the PC…",
        Stage::VideoStreamInit | Stage::VideoStreamStart => "Starting video…",
        Stage::AudioStreamInit | Stage::AudioStreamStart => "Starting audio…",
        Stage::InputStreamInit | Stage::InputStreamStart => "Starting input…",
        _ => "Connecting…",
    }
    .to_owned()
}

pub fn termination_text(code: i32) -> String {
    use nightjar_core::session::error::*;
    match code {
        GRACEFUL => "The stream ended.".into(),
        HOST_GONE => "The PC went away: it shut down, or its host stopped.".into(),
        NO_VIDEO_TRAFFIC => "No video arrived from the PC. Check that the PC's firewall lets the stream's UDP ports (47998–48010) through.".into(),
        NO_VIDEO_FRAME => "Video arrived, but no complete picture. Try a lower bitrate or H.264.".into(),
        UNEXPECTED_EARLY => "The stream ended right after it started. The PC may not be able to encode this size or codec.".into(),
        PROTECTED_CONTENT => "The PC is showing protected content that cannot be streamed.".into(),
        other => format!("The connection to the PC was lost ({other})."),
    }
}

fn flow_error_text(e: LaunchFlowError) -> String {
    match e {
        LaunchFlowError::HostStatus { code, message } => {
            if message.is_empty() {
                format!("The PC refused to start the game ({code}).")
            } else {
                format!("The PC refused to start the game: {message} ({code})")
            }
        }
        LaunchFlowError::Http(e) => format!("The PC could not be reached: {e}"),
        LaunchFlowError::Declined { .. } => "The PC declined to start the game.".into(),
        LaunchFlowError::QuitFailed => "The running game could not be closed.".into(),
        LaunchFlowError::SessionOwnerDenied => {
            "Another device's session is running on the PC and only it can end it.".into()
        }
        LaunchFlowError::AppMinimized => "The game is minimized on the PC.".into(),
        LaunchFlowError::Local(kind) => kind.message().to_owned(),
        other => format!("The stream could not start ({other:?})."),
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut out);
    }
    out
}

/// The `VIDEO_FORMAT_*` this TV decodes for the settings, before the host's offer narrows them.
fn offered_formats(options: &StreamOptions) -> u32 {
    match options.codec {
        Codec::H264 => VIDEO_FORMAT_H264,
        Codec::Hevc => {
            VIDEO_FORMAT_H265 | if options.hdr { VIDEO_FORMAT_H265_MAIN10 } else { 0 }
        }
        Codec::Av1 => {
            VIDEO_FORMAT_AV1_MAIN8 | if options.hdr { VIDEO_FORMAT_AV1_MAIN10 } else { 0 }
        }
        Codec::Auto => {
            VIDEO_FORMAT_H264
                | VIDEO_FORMAT_H265
                | if options.hdr { VIDEO_FORMAT_H265_MAIN10 } else { 0 }
        }
    }
}

/// Starts `request` on a worker thread; the result arrives as `Event::StreamStarted` or
/// `Event::StreamFailed`.
pub fn start(client: Result<HostClient, String>, request: Request, events: Sender<Event>, interrupt: Interrupt) {
    std::thread::Builder::new()
        .name("connect".into())
        .spawn(move || {
            let result = connect(client, request, &events, &interrupt);
            let _ = events.send(match result {
                Ok(running) => Event::StreamStarted(Box::new(running)),
                Err(message) => Event::StreamFailed(message),
            });
        })
        .expect("connect thread");
}

fn connect(
    client: Result<HostClient, String>,
    request: Request,
    events: &Sender<Event>,
    interrupt: &Interrupt,
) -> Result<Running, String> {
    let client = client?;
    let settings = &request.options;
    let _ = events.send(Event::Stage("Contacting the PC…".into()));
    let info: ServerInfo = client.server_info_https().map_err(|e| format!("The PC could not be reached: {e}"))?;
    if !info.paired {
        return Err("This TV is no longer paired with the PC. Pair it again.".into());
    }
    let scm = info
        .capabilities
        .trusted_codec_mode_support(info.server_codec_mode_support);
    let hdr = settings.hdr
        && match settings.codec {
            Codec::H264 => false,
            Codec::Av1 => scm & SCM_AV1_MAIN10 != 0,
            Codec::Auto | Codec::Hevc => scm & SCM_HEVC_MAIN10 != 0,
        };
    if settings.hdr && !hdr {
        logf!("HDR is off for this stream: the PC does not offer a 10-bit format of this codec");
    }
    let (width, height, fps) = (settings.width, settings.height, settings.fps);
    let audio = if settings.surround {
        AudioConfiguration::SURROUND_51
    } else {
        AudioConfiguration::STEREO
    };
    let ri_key: [u8; 16] = random_bytes();
    let ri_key_id = i32::from_be_bytes(random_bytes()) & 0x7FFF_FFFF;
    let launch = LaunchRequest {
        app_id: request.app.id,
        app_uuid: request.app.uuid.clone(),
        role: AppRole::Stream,
        width,
        height,
        fps,
        client_refresh_rate_x100: fps * 100,
        hdr,
        audio,
        ri_key,
        ri_key_id,
        sops: settings.sops,
        play_local_audio: settings.play_audio_on_host,
        gamepad_mask: u32::from(request.gamepad_mask),
        persist_gamepads: false,
        // A host that follows a game's start keeps its desktop behind the curtain until then.
        launch_curtain: true,
        ..Default::default()
    };
    let target = LaunchTarget {
        app_id: request.app.id,
        app_uuid: request.app.uuid.clone(),
        app_name: request.app.name.clone(),
        control: AppControl::None,
        role: AppRole::Stream,
        monitor_resume: false,
        small_stream_input_only: false,
        mic_only: false,
    };
    let opts = LaunchFlowOptions {
        join_running: false,
        resume_only: false,
        allow_idle_session_end: false,
        never_replace: false,
        hdr,
    };
    let _ = events.send(Event::Stage("Starting the game…".into()));
    let transport = HostClientLaunch {
        client: &client,
        request: launch,
        info: &info,
    };
    let launched = match execute_launch_or_resume(&transport, &info, &target, opts, &AlwaysConfirm)
        .map_err(flow_error_text)?
    {
        LaunchOutcome::Started { launched, .. } => launched,
        LaunchOutcome::ActionCompleted(message) => {
            return Err(if message.is_empty() {
                "The PC finished that action.".into()
            } else {
                message
            });
        }
        LaunchOutcome::StoppedAutomaticStart => return Err("The game was not started.".into()),
    };
    if interrupt.is_interrupted() {
        return Err("Cancelled.".into());
    }

    let formats = offered_formats(settings);
    let mut iv = [0u8; 16];
    iv[..4].copy_from_slice(&ri_key_id.to_be_bytes());
    let stream = StreamConfig {
        width: width as i32,
        height: height as i32,
        fps: fps as i32,
        bitrate_kbps: settings.bitrate_kbps as i32,
        packet_size: 1392,
        audio,
        supported_video_formats: formats,
        client_refresh_rate_x100: (fps * 100) as i32,
        color_space: if hdr { COLORSPACE_REC_2020 } else { COLORSPACE_REC_709 },
        color_range: COLOR_RANGE_LIMITED,
        // Remote input is always encrypted; video stays in the clear as Moonlight's default, which
        // spares the TV's CPU from decrypting tens of megabits a second.
        encryption_flags: ENCFLG_AUDIO,
        remote_input_aes_key: ri_key,
        remote_input_aes_iv: iv,
        // HEVC and AV1 recover a lost frame with reference frame invalidation, not a key frame
        // (as Aurora does on the same NDL decoder); H.264 keeps key frames, as on the desktop.
        video_capabilities: CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC
            | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1,
        audio_capabilities: 0,
        ..Default::default()
    };
    let config = SessionConfig {
        stream,
        location: Location::Auto,
        network_grace: std::time::Duration::from_millis(3000),
        receive_coalescing: true,
        network_priority: true,
        ..Default::default()
    };
    let host = HostInfo {
        address: request.address.clone(),
        app_version: info
            .app_version
            .clone()
            .unwrap_or_else(|| "7.1.431.-1".into()),
        rtsp_session_url: launched.rtsp_session_url,
        server_codec_mode_support: if scm != 0 { scm } else { SCM_H264 },
    };
    let shared = MediaShared::new(audio, hdr);
    let listener = Arc::new(EventListener {
        events: events.clone(),
        media: shared.clone(),
    });
    logf!(
        "starting {}x{}@{} at {} kbps, formats 0x{formats:x}, hdr {hdr}, scm 0x{scm:x}",
        width,
        height,
        fps,
        settings.bitrate_kbps
    );
    let session = Session::start(
        &host,
        config,
        media::video_decoder(shared.clone()),
        media::audio_renderer(shared.clone()),
        listener,
        interrupt,
    )
    .map_err(|e| {
        let detail = shared.take_error();
        if detail.is_empty() {
            format!("The stream could not start: {e}")
        } else {
            format!("The stream could not start: {detail}")
        }
    })?;
    let codec = shared.codec_name();
    let server_commands = if info.capabilities.has(Feature::ServerCommands) {
        info.server_commands.clone()
    } else {
        Vec::new()
    };
    let runtime_bitrate = info.capabilities.has(Feature::RuntimeBitrate);
    let one_byte_commands = info.capabilities.family() == nightjar_core::http::Family::Rubylight;
    Ok(Running {
        session,
        uuid: request.uuid,
        app_name: request.app.name,
        width,
        height,
        fps,
        codec,
        media: shared,
        client,
        runtime_bitrate,
        bitrate_kbps: settings.bitrate_kbps,
        server_commands,
        one_byte_commands,
    })
}

/// Ends a stream; with `quit`, also closes the game on the PC.
pub fn stop(running: Running, quit: Option<HostClient>) {
    std::thread::spawn(move || {
        running.session.stop();
        running.media.unload();
        if let Some(client) = quit
            && let Err(e) = client.cancel()
        {
            logf!("quit after stream: {e}");
        }
    });
}

