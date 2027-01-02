//! A launch answer owns exactly one play connection. The app passes a local
//! ticket from launch to Session::start (across JNI on Android). Never put it
//! on an RTSP socket, including after cancellation or an expired handoff.
use super::*;
use crate::{
    http::{AppRole, HostDisplay, LaunchWarning, SessionTicket, launch_warning},
    session::{HostInfo, Stage, StartError, error},
    stream_settings::*,
};
use nightjar_native::play::{Failure, Play};
use rubylight_native_api::stream::{Display, Launch, Options, Picture, PictureSource, Plan, Sound};
use rubylight_protocol::{
    audio_ext as audio,
    fec_report::FecChoice,
    hdr,
    native::picture::{chroma, codec},
};
use std::{
    sync::{Mutex, mpsc},
    time::Duration,
};

const TICKET: &str = "nightjar:play";
#[derive(Debug, PartialEq, Eq)]
struct Unsupported {
    road: &'static str,
    reason: &'static str,
}

const SCREENS: Unsupported = Unsupported {
    road: "Moonlight (second screen)",
    reason: "A second screen needs Moonlight.",
};
const USB: Unsupported = Unsupported {
    road: "Moonlight (USB devices)",
    reason: "Sharing USB devices needs Moonlight.",
};
const GUEST: Unsupported = Unsupported {
    road: "Moonlight (shared session)",
    reason: "Joining as a guest needs Moonlight.",
};
const ROLE: Unsupported = Unsupported {
    road: "Moonlight (special session)",
    reason: "This session type needs Moonlight.",
};
const DISPLAY: Unsupported = Unsupported {
    road: "Moonlight (display settings)",
    reason: "Extending or scaling the display needs Moonlight.",
};
const RESUME: Unsupported = Unsupported {
    road: "Moonlight (no game identity for Continue here)",
    reason: "The PC did not identify which game to continue on the native connection.",
};

fn needs_classic(
    req: &LaunchRequest,
    caps: &HostCapabilities,
    listing: Option<&NativeCapabilities>,
    o: Offer,
) -> Option<Unsupported> {
    let speakers_only = req.speakers_only
        && !req.mic_only
        && req.role == AppRole::InputOnly
        && !req.small_stream_input_only
        && !o.resume
        && caps.has(crate::http::Feature::SpeakersOnly)
        && listing
            .is_some_and(|l| l.has_feature(rubylight_native_api::feature::NATIVE_SPEAKERS_ONLY));
    if !req.mic_only
        && !speakers_only
        && (req.role != AppRole::Stream || req.small_stream_input_only || req.speakers_only)
    {
        return Some(ROLE);
    }
    if req.other_screen.is_some() {
        return Some(SCREENS);
    }
    if o.usb || req.usb_start.is_some() {
        return Some(USB);
    }
    if o.guest {
        return Some(GUEST);
    }
    if req.mic_only || speakers_only {
        return None;
    }
    if (matches!(
        req.host_display,
        HostDisplay::ExtendedPrimary
            | HostDisplay::ExtendedPrimaryIsolated
            | HostDisplay::ExtendedIsolated
    ) && !listing
        .is_some_and(|l| l.has_feature(rubylight_native_api::feature::NATIVE_EXTENDED_DISPLAYS)))
        || (req.wants_virtual_display(caps)
            && req.virtual_display_scale != 100
            && !listing
                .is_some_and(|l| l.has_feature(rubylight_native_api::feature::NATIVE_RENDER_SCALE)))
    {
        return Some(DISPLAY);
    }
    if o.resume
        && !caps.runs_desktop()
        && caps.quit_target().is_none()
        && !listing.is_some_and(|l| l.has_feature(rubylight_native_api::feature::NATIVE_RESUME))
    {
        return Some(RESUME);
    }
    None
}

fn picture(req: &LaunchRequest, caps: &HostCapabilities, o: Offer) -> Option<Picture> {
    let host = if o.server_formats == 0 {
        SCM_H264
    } else {
        o.server_formats
    };
    let (format, _, codec) = [
        (
            VIDEO_FORMAT_PYROWAVE_MAIN10_444,
            SCM_PYROWAVE_MAIN10_444,
            codec::PYROWAVE,
        ),
        (
            VIDEO_FORMAT_PYROWAVE_MAIN10,
            SCM_PYROWAVE_MAIN10,
            codec::PYROWAVE,
        ),
        (VIDEO_FORMAT_PYROWAVE_444, SCM_PYROWAVE_444, codec::PYROWAVE),
        (VIDEO_FORMAT_PYROWAVE, SCM_PYROWAVE, codec::PYROWAVE),
        (VIDEO_FORMAT_AV1_HIGH10_444, SCM_AV1_HIGH10_444, codec::AV1),
        (VIDEO_FORMAT_AV1_MAIN10, SCM_AV1_MAIN10, codec::AV1),
        (VIDEO_FORMAT_AV1_HIGH8_444, SCM_AV1_HIGH8_444, codec::AV1),
        (VIDEO_FORMAT_AV1_MAIN8, SCM_AV1_MAIN8, codec::AV1),
        (
            VIDEO_FORMAT_H265_REXT10_444,
            SCM_HEVC_REXT10_444,
            codec::HEVC,
        ),
        (VIDEO_FORMAT_H265_MAIN10, SCM_HEVC_MAIN10, codec::HEVC),
        (VIDEO_FORMAT_H265_REXT8_444, SCM_HEVC_REXT8_444, codec::HEVC),
        (VIDEO_FORMAT_H265, SCM_HEVC, codec::HEVC),
        (VIDEO_FORMAT_H264_HIGH8_444, SCM_H264_HIGH8_444, codec::H264),
        (VIDEO_FORMAT_H264, SCM_H264, codec::H264),
    ]
    .into_iter()
    .find(|&(format, scm, _)| {
        format & o.formats != 0
            && scm & host != 0
            && (!(req.hdr || req.ten_bit_sdr) || format & VIDEO_FORMAT_MASK_10BIT != 0)
            && (!o.packed
                || format & (VIDEO_FORMAT_MASK_H265 | VIDEO_FORMAT_MASK_AV1) != 0
                    && format & VIDEO_FORMAT_MASK_YUV444 == 0)
    })?;
    let display = match req.host_display {
        HostDisplay::Physical => Some(Display::Physical),
        HostDisplay::Exclusive => Some(Display::Exclusive),
        HostDisplay::Extended => Some(Display::Extended),
        HostDisplay::ExtendedPrimary => Some(Display::ExtendedPrimary),
        HostDisplay::ExtendedPrimaryIsolated => Some(Display::ExtendedPrimaryIsolated),
        HostDisplay::ExtendedIsolated => Some(Display::ExtendedIsolated),
        _ if req.wants_virtual_display(caps) => Some(Display::Extended),
        _ => None,
    };
    let source = PictureSource::Display {
        monitor: req.launch_monitor.clone(),
        display,
        scale_percent: if req.virtual_display_dpi != 0 {
            Some(req.virtual_display_dpi.try_into().ok()?)
        } else {
            None
        },
        render_scale_percent: if req.wants_virtual_display(caps) && req.virtual_display_scale != 100
        {
            Some(req.virtual_display_scale.try_into().ok()?)
        } else {
            None
        },
    };
    let fps = if req.launch_refresh_rate_x100 != 0 {
        req.launch_refresh_rate_x100
    } else if req.client_refresh_rate_x100.saturating_add(50) / 100 == req.fps {
        req.client_refresh_rate_x100
    } else {
        req.fps.checked_mul(100)?
    };
    Some(Picture {
        id: 1,
        source,
        width: req.width.try_into().ok()?,
        height: req.height.try_into().ok()?,
        rate_millihz: fps.checked_mul(10)?,
        bitrate_kbps: o.bitrate_kbps,
        codec,
        bits: if format & VIDEO_FORMAT_MASK_10BIT != 0 {
            10
        } else {
            8
        },
        chroma: if o.packed {
            chroma::PACKED444
        } else if format & VIDEO_FORMAT_MASK_YUV444 != 0 {
            chroma::YUV444
        } else {
            chroma::YUV420
        },
        hdr: if req.hdr {
            (o.hdr_format & hdr::ALL).max(hdr::PQ)
        } else {
            0
        },
        fec_percent: match req.fec {
            Some(FecChoice::Fixed(n)) => Some(n),
            _ => None,
        },
        vrr: req.vrr,
        full_range: o.full_range,
        invalidation: codec != codec::PYROWAVE
            && nightjar_engine::stream_settings::decoder_supports_rfi(format, o.video_capabilities),
    })
}

fn build(req: &LaunchRequest, caps: &HostCapabilities, o: Offer) -> Option<Launch> {
    let access_notice = req.role == AppRole::Stream && caps.takes_access_notice_query();
    if req.mic_only {
        return Some(Launch {
            app_id: 0,
            plan: Plan {
                microphone: true,
                ..Default::default()
            },
            options: Options {
                access_notice,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let channels = req.audio.channel_count;
    let offered = caps
        .evidence()
        .and_then(|e| u8::try_from(e.audio_codecs).ok())
        .unwrap_or_default();
    let codec = crate::audio::passthrough::pick_codec(o.audio_passthrough, offered, channels)
        .max(audio::CODEC_OPUS);
    let packet_ms = crate::audio::passthrough::packet_ms(codec, channels, 5)
        .try_into()
        .ok()?;
    let sound = Sound {
        id: 2,
        channels,
        codec,
        packet_ms,
        ..Default::default()
    };
    if req.speakers_only {
        return Some(Launch {
            app_id: 0,
            plan: Plan {
                sounds: vec![sound],
                ..Default::default()
            },
            options: Options {
                host_audio: req.play_local_audio,
                wireless: o.wireless,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let p = picture(req, caps, o)?;
    let ask = req.asks(caps);
    let running = if o.resume && !caps.runs_desktop() {
        caps.quit_target()
    } else {
        None
    };
    let resume = o.resume && !caps.runs_desktop() && running.is_none();
    Some(Launch {
        app_id: u32::try_from(req.app_id).unwrap_or_default(),
        app_uuid: (!req.app_uuid.is_empty()).then(|| req.app_uuid.clone()),
        resume,
        running,
        plan: Plan {
            pictures: vec![p],
            sounds: vec![sound],
            microphone: o.microphone,
            ..Default::default()
        },
        options: Options {
            host_audio: req.play_local_audio,
            pause_and_play: req.pause_and_play.clone(),
            confirm_replace: req.confirm_replace.then_some(true),
            controllers: (!req.prepared_controllers.is_empty())
                .then(|| req.prepared_controllers.clone()),
            clipboard_sync: ask.clipboard_sync,
            launch_curtain: ask.launch_curtain,
            launch_curtain_progress: ask.launch_curtain && caps.curtain_progress(),
            motion_cover: req.motion_cover,
            session_switch: req.session_switch
                && req.role == AppRole::Stream
                && caps.takes_session_switch_query(),
            access_notice,
            running_game: req.running_game && req.role == AppRole::Stream,
            guests_changed: req.role == AppRole::Stream
                && caps.has(crate::http::Feature::GuestsChanged),
            rate_change: req.rate_change.then_some(true),
            wireless: o.wireless,
            ..Default::default()
        },
    })
}

fn failed(why: Failure) -> Error {
    match why {
        Failure::Refused(status, body) => Error::Status {
            code: i32::from(status),
            message: body.message,
        },
        Failure::Connection(reason) => Error::InvalidArgument(reason.message().into()),
        Failure::Unknown => crate::http::page::unknown_outcome(),
        Failure::Stale => Error::InvalidArgument("The stream has moved or ended.".into()),
        Failure::Offline => {
            Error::InvalidArgument("The PC did not answer on the native connection.".into())
        }
        Failure::Invalid => Error::InvalidArgument(
            "The PC and this device could not agree on the native stream.".into(),
        ),
    }
}

fn fallback(
    classic: impl FnOnce() -> Result<Option<Launched>, Error>,
    reason: &'static str,
    key: &[u8; 16],
) -> Result<Option<Launched>, Error> {
    let launch = classic()?;
    if launch.is_some() {
        let mut reasons = REASONS.lock().unwrap();
        if reasons.len() == 4 {
            reasons.pop_front();
        }
        reasons.push_back((id(key), reason));
    }
    Ok(launch)
}

pub(super) fn launch(
    pc: &HostClient,
    req: &LaunchRequest,
    caps: &HostCapabilities,
    listing: Option<&NativeCapabilities>,
    o: Offer,
    classic: impl FnOnce() -> Result<Option<Launched>, Error>,
) -> Result<Option<Launched>, Error> {
    if o.mode == Mode::Moonlight {
        return classic();
    }
    if !caps.evidence().is_some_and(|e| e.paired) {
        return if o.mode == Mode::Native || o.recover_native {
            Err(Error::NotPaired)
        } else {
            classic()
        };
    }
    // A cached listing may predate a PC restart. A failed read is not an
    // answer from an older PC and cannot authorize a different protocol.
    let read;
    let listing = if listing.is_none() && caps.has(crate::http::Feature::NativeApi) {
        read = pc.native_capabilities_with_files()?;
        Some(&read)
    } else {
        listing
    };
    if !o.mode.use_native(caps, listing) {
        if o.mode == Mode::Native {
            return Err(failed(Failure::Invalid));
        }
        if o.recover_native {
            return fallback(classic, OLDER_PC, &req.ri_key);
        }
        return classic();
    }
    if let Some(feature) = needs_classic(req, caps, listing, o)
        .or_else(|| pc.page_peer().is_some_and(|p| p.second).then_some(SCREENS))
    {
        if o.mode == Mode::Native || o.recover_native {
            return Err(Error::InvalidArgument(feature.reason.into()));
        }
        return fallback(classic, feature.road, &req.ri_key);
    }
    let launch = build(req, caps, o).ok_or_else(|| failed(Failure::Invalid))?;
    complete(o, Play::start(pc, launch), &req.ri_key, classic)
}

fn complete(
    offer: Offer,
    started: Result<Play, Failure>,
    key: &[u8; 16],
    classic: impl FnOnce() -> Result<Option<Launched>, Error>,
) -> Result<Option<Launched>, Error> {
    let play = match started {
        Ok(play) => play,
        Err(Failure::Offline) if offer.recover_native => {
            // Let the app spend its recovery budget on this same transport.
            return Err(Error::Io(std::io::ErrorKind::TimedOut.into()));
        }
        Err(Failure::Offline) if offer.mode == Mode::Automatic => {
            return fallback(classic, TIMEOUT, key);
        }
        Err(error) => return Err(failed(error)),
    };
    let answer = play.answer();
    let address = play.remote_address().ip().to_string();
    let warning = answer.warnings.first().and_then(|w| {
        Some(LaunchWarning {
            code: launch_warning::code(&w.code)?,
            message: launch_warning::message(&w.message),
        })
    });
    park(play, key)?;
    Ok(Some(Launched {
        game_target: answer.game,
        targeted_quit: true,
        desktop: answer.desktop,
        controllers_only: answer.controllers_only,
        stream_address: Some(address),
        ticket: SessionTicket::GameStream {
            rtsp_session_url: Some(TICKET.into()),
        },
        warning,
    }))
}

// The ticket text identifies the road only. A matching per-attempt key is
// required to acquire its connection. One pending launch, for up to 15 s.
// A replacement drops the previous sender and releases that attachment now.
struct Pending {
    id: ring::digest::Digest,
    claim: mpsc::SyncSender<mpsc::SyncSender<Play>>,
}
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
// Store only the explanation and a digest until the matching session starts.
// A second display can be starting beside the main one.
static REASONS: Mutex<std::collections::VecDeque<(ring::digest::Digest, &'static str)>> =
    Mutex::new(std::collections::VecDeque::new());

pub(crate) fn classic_road(key: &[u8; 16]) -> &'static str {
    let digest = id(key);
    let mut pending = REASONS.lock().unwrap();
    pending
        .iter()
        .rposition(|(k, _)| k.as_ref() == digest.as_ref())
        .and_then(|i| pending.remove(i))
        .map_or("Moonlight", |(_, reason)| reason)
}

fn id(key: &[u8; 16]) -> ring::digest::Digest {
    ring::digest::digest(&ring::digest::SHA256, key)
}
fn park(play: Play, key: &[u8; 16]) -> Result<(), Error> {
    let (claim, wait) = mpsc::sync_channel::<mpsc::SyncSender<Play>>(1);
    std::thread::Builder::new()
        .name("PlayHandoff".into())
        .spawn(move || {
            if let Ok(sender) = wait.recv_timeout(Duration::from_secs(15)) {
                let _ = sender.send(play);
            }
        })
        .map_err(Error::Io)?;
    *PENDING.lock().unwrap() = Some(Pending { id: id(key), claim });
    Ok(())
}

pub(crate) fn unavailable() -> StartError {
    StartError {
        stage: Stage::ControlStreamStart,
        code: error::UNUSABLE_ANSWER,
        message: "The native launch has expired.".into(),
        video_abandoned: false,
    }
}

pub(crate) fn take(host: &HostInfo, config: &StreamConfig) -> Option<Result<Play, StartError>> {
    if host.rtsp_session_url.as_deref() != Some(TICKET) {
        return None;
    }
    let pending = PENDING
        .lock()
        .unwrap()
        .take_if(|p| p.id.as_ref() == id(&config.remote_input_aes_key).as_ref());
    let (tx, rx) = mpsc::sync_channel(1);
    Some(
        pending
            .and_then(|p| p.claim.send(tx).ok())
            .and_then(|_| rx.recv().ok())
            .filter(|p| !p.ended())
            .ok_or_else(unavailable),
    )
}

#[cfg(test)]
mod tests;
