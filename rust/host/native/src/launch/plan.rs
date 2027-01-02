//! Translate a whole native request to the shared launch and encoder settings.
use super::{Failure, fail};
use butterpollo_media_policy::{
    display_policy::{Arrangement, DisplayScale, HostDisplay},
    extensions::{LaunchFec, LaunchSwitch},
    stream_settings::Negotiated,
};
use butterpollo_session::session::{DisplayRequest, LaunchExtensions};
use butterpollo_stream::launch::LaunchRequest;
use rubylight_native::wire::{
    datagram::kind,
    hello::{ClientHello, role, samples},
    picture::{chroma, codec},
};
use rubylight_native_api::stream::{
    Display, Launch, Picture, PictureSource, Plan, Reason, SoundSource,
};
use rubylight_protocol::{audio_ext, fec_report::FecChoice, packed444};

fn offered(hello: &ClientHello, p: &Picture) -> bool {
    let samples_needed = match p.chroma {
        chroma::YUV420 => 0,
        chroma::YUV444 => samples::YUV444,
        chroma::PACKED444 => samples::PACKED444,
        _ => return false,
    } | if p.bits == 10 { samples::BITS_10 } else { 0 };
    let rate = u64::from(p.width) * u64::from(p.height) * u64::from(p.rate_millihz);
    hello.codecs.iter().any(|offer| {
        offer.codec == p.codec
            && offer.samples & samples_needed == samples_needed
            && offer.hdr & p.hdr == p.hdr
            && p.width <= offer.width
            && p.height <= offer.height
            && rate <= u64::from(offer.rate) * 1_000_000
    })
}

pub(crate) fn check(hello: &ClientHello, plan: &Plan) -> Result<Negotiated, Failure> {
    let mic_only = plan.microphone && plan.pictures.is_empty() && plan.sounds.is_empty();
    if !plan.microphone && plan.pictures.is_empty() && plan.sounds.is_empty() {
        return Err(fail(
            Reason::Invalid,
            "The stream needs a display, sound or a microphone.",
        ));
    }
    if hello.role == role::MICROPHONE && !mic_only
        || plan.microphone
            && (hello.role == role::SPEAKERS || plan.pictures.is_empty() && !mic_only)
    {
        return Err(fail(
            Reason::UnsupportedSource,
            "Speakers and microphone-only sessions each carry one direction of sound.",
        ));
    }
    if plan.pictures.len() > hello.picture_tracks.into()
        || plan.sounds.len() > hello.sound_tracks.into()
    {
        return Err(fail(
            Reason::DecoderLimit,
            "This device cannot receive that many tracks.",
        ));
    }
    if plan.pictures.len() > 1 || plan.sounds.len() > 1 {
        return Err(fail(
            Reason::EncoderLimit,
            "This connection supports one display and one sound mix.",
        ));
    }
    let mut n = Negotiated {
        whole_frames: true,
        encryption: 7,
        packet_size: 1200,
        video_qos: false,
        audio_qos: false,
        ..Default::default()
    };
    if let Some(p) = plan.pictures.first() {
        if !matches!(p.source, PictureSource::Display { .. }) || hello.role != role::PLAY {
            return Err(fail(
                Reason::UnsupportedSource,
                "Choose a display to stream.",
            ));
        }
        if !(codec::H264..=codec::PYROWAVE).contains(&p.codec)
            || !matches!(p.bits, 8 | 10)
            || p.hdr.count_ones() > 1
            || p.hdr != 0 && p.bits != 10
            || p.rate_millihz > 4_000_000
        {
            return Err(fail(Reason::Invalid, "Invalid picture format."));
        }
        if !hello.kinds.contains(&kind::PICTURE)
            || !hello.kinds.contains(&kind::PARITY)
            || !offered(hello, p)
        {
            return Err(fail(
                Reason::DecoderLimit,
                "This device did not offer that picture format or rate.",
            ));
        }
        n.codec = p.codec - 1;
        n.width = p.width.into();
        n.height = p.height.into();
        n.fps = (p.rate_millihz + 500) / 1000;
        n.rate_millihz = p.rate_millihz;
        n.bitrate_kbps = p.bitrate_kbps;
        n.configured_bitrate_kbps = p.bitrate_kbps;
        n.hdr = p.hdr != 0;
        n.hdr_format = p.hdr;
        n.sdr_10bit = !n.hdr && p.bits == 10;
        n.yuv444 = p.chroma == chroma::YUV444;
        if p.chroma == chroma::PACKED444 {
            n.chroma_packing = packed444::VERSION;
        }
        n.csc_mode = 2 | u8::from(p.full_range);
        n.vrr_low_latency = p.vrr;
        n.references = if p.invalidation && p.codec != codec::PYROWAVE {
            0
        } else {
            1
        };
    }
    if let Some(sound) = plan.sounds.first() {
        if sound.source != SoundSource::Mix {
            return Err(fail(Reason::UnsupportedSource, "Choose the PC sound mix."));
        }
        if !hello.kinds.contains(&kind::SOUND)
            || sound.codec.count_ones() != 1
            || sound.codec & audio_ext::CODECS_ALL == 0
        {
            return Err(fail(Reason::DecoderLimit, "Unsupported sound format."));
        }
        if sound.codec == audio_ext::CODEC_PCM {
            let pcm = audio_ext::PcmFormat {
                rate_hz: sound.pcm_rate_hz,
                bits: sound.pcm_bits,
            };
            if (sound.pcm_rate_hz != 0 || sound.pcm_bits != 0) && !pcm.fits(sound.channels) {
                return Err(fail(
                    Reason::Invalid,
                    "Invalid PCM format for this channel count.",
                ));
            }
            if sound.packet_ms != 5
                && Some(sound.packet_ms) != audio_ext::pcm_packet_ms(sound.channels)
            {
                return Err(fail(Reason::Invalid, "Invalid PCM packet duration."));
            }
        } else if sound.pcm_rate_hz != 0 || sound.pcm_bits != 0 {
            return Err(fail(
                Reason::Invalid,
                "Only PCM accepts a sample rate and depth.",
            ));
        }
        n.audio_codec = sound.codec;
        n.audio_channels = sound.channels;
        // For PCM the worker derives the packet size from the layout (and
        // Hi-Res format when present). Negotiated carries only the Opus choice.
        n.audio_packet_ms = if sound.codec == audio_ext::CODEC_PCM {
            5
        } else {
            sound.packet_ms
        };
        n.audio_quality = sound.high_quality;
        n.audio_pcm_rate_hz = sound.pcm_rate_hz;
        n.audio_pcm_bits = sound.pcm_bits;
        n.audio_unchunked = matches!(sound.codec, audio_ext::CODEC_AC3 | audio_ext::CODEC_EAC3);
    }
    n.validate().map_err(|error| fail(Reason::Invalid, error))?;
    Ok(n)
}

pub(super) fn prepare(
    hello: &ClientHello,
    request: &Launch,
) -> Result<(LaunchRequest, Negotiated), Failure> {
    let plan = &request.plan;
    if plan.revision != 0 {
        return Err(fail(Reason::Stale, "A new launch starts at revision zero."));
    }
    let mut n = check(hello, plan)?;
    let opts = &request.options;
    n.client_wireless = opts.wireless;
    n.client_recv_buf_kib = opts.receive_kib[0];
    let mut r = LaunchRequest {
        app_id: request.app_id,
        app_uuid: request.app_uuid.clone(),
        nightjar: true,
        encrypted: true,
        input_only: plan.pictures.is_empty(),
        mic_only: plan.pictures.is_empty() && plan.microphone,
        speakers_only: plan.pictures.is_empty() && !plan.microphone,
        pause_and_play: opts.pause_and_play.clone(),
        confirm_replace: opts.confirm_replace,
        controllers: opts.controllers.clone(),
        host_audio: opts.host_audio,
        surround_audio_info: plan.sounds.first().map(|sound| sound.channels.to_string()),
        rate_change: match opts.rate_change {
            None => LaunchSwitch::Absent,
            Some(true) => LaunchSwitch::On,
            Some(false) => LaunchSwitch::Off,
        },
        extensions: LaunchExtensions {
            clipboard_sync: opts.clipboard_sync,
            launch_curtain: opts.launch_curtain,
            launch_curtain_progress: opts.launch_curtain && opts.launch_curtain_progress,
            motion_cover: opts.motion_cover,
            session_switch: opts.session_switch,
            access_notice: opts.access_notice,
            running_game: opts.running_game,
            guests_changed: opts.guests_changed,
            ..Default::default()
        },
        ..Default::default()
    };
    if let Some(p) = plan.pictures.first() {
        let PictureSource::Display {
            monitor,
            display,
            scale_percent,
            render_scale_percent,
        } = &p.source
        else {
            unreachable!()
        };
        r.display = DisplayRequest {
            monitor: monitor.clone(),
            host: display.map(|d| {
                Ok(match d {
                    Display::Physical => HostDisplay::Physical,
                    Display::Extended => HostDisplay::Virtual(Arrangement::Extended),
                    Display::Exclusive => HostDisplay::Virtual(Arrangement::Exclusive),
                    Display::ExtendedPrimary => HostDisplay::Virtual(Arrangement::Primary),
                    Display::ExtendedPrimaryIsolated => {
                        HostDisplay::Virtual(Arrangement::PrimaryIsolated)
                    }
                    Display::ExtendedIsolated => HostDisplay::Virtual(Arrangement::Isolated),
                })
            }),
            scale: scale_percent.map(|percent| DisplayScale::parse(percent.to_string())),
            render_scale: render_scale_percent.map(i64::from),
            ..Default::default()
        };
        r.scale_factor = render_scale_percent.map(|percent| percent.to_string());
        r.mode = Some(format!(
            "{}x{}x{}.{:03}",
            p.width,
            p.height,
            p.rate_millihz / 1000,
            p.rate_millihz % 1000
        ));
        r.hdr = Some(p.hdr != 0);
        r.vrr = p.vrr;
        if let Some(fec) = p.fec_percent {
            r.extensions.fec = LaunchFec::Chosen(FecChoice::Fixed(fec));
        }
    }
    Ok((r, n))
}

pub(crate) fn apply(plan: &mut Plan, n: &Negotiated) {
    if let Some(sound) = plan.sounds.first_mut()
        && sound.codec == audio_ext::CODEC_PCM
        && sound.pcm_rate_hz == 0
        && let Some(ms) = audio_ext::pcm_packet_ms(sound.channels)
    {
        sound.packet_ms = ms;
    }
    if let Some(p) = plan.pictures.first_mut() {
        p.width = n.width as u16;
        p.height = n.height as u16;
        p.rate_millihz = n.fps_millihz();
        p.codec = n.codec + 1;
        p.bits = if n.ten_bit() { 10 } else { 8 };
        p.hdr = if n.hdr { n.hdr_format } else { 0 };
        p.full_range = n.csc_mode & 1 != 0;
        p.chroma = if n.chroma_packing != 0 {
            chroma::PACKED444
        } else if n.yuv444 {
            chroma::YUV444
        } else {
            chroma::YUV420
        };
        p.bitrate_kbps = n.bitrate_kbps;
        p.invalidation = n.references != 1 && n.codec != 3;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_native::wire::hello::CodecOffer;
    use rubylight_native_api::stream::Sound;

    fn sample_hello() -> ClientHello {
        ClientHello {
            role: role::PLAY,
            picture_tracks: 1,
            sound_tracks: 1,
            kinds: vec![kind::PICTURE, kind::PARITY, kind::SOUND],
            codecs: vec![CodecOffer {
                codec: codec::H264,
                width: 1920,
                height: 1080,
                rate: 124_416,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn extended_display_modes_map_to_virtual_arrangements() {
        let hello = sample_hello();
        for (display, wire, expected) in [
            (
                Display::ExtendedPrimary,
                "\"extended_primary\"",
                Arrangement::Primary,
            ),
            (
                Display::ExtendedPrimaryIsolated,
                "\"extended_primary_isolated\"",
                Arrangement::PrimaryIsolated,
            ),
            (
                Display::ExtendedIsolated,
                "\"extended_isolated\"",
                Arrangement::Isolated,
            ),
        ] {
            assert_eq!(serde_json::to_string(&display).unwrap(), wire);
            assert_eq!(serde_json::from_str::<Display>(wire).unwrap(), display);
            let launch = Launch {
                app_id: 1,
                plan: Plan {
                    pictures: vec![Picture {
                        id: 1,
                        source: PictureSource::Display {
                            monitor: None,
                            display: Some(display),
                            scale_percent: None,
                            render_scale_percent: None,
                        },
                        width: 1280,
                        height: 720,
                        rate_millihz: 60_000,
                        bitrate_kbps: 10_000,
                        codec: codec::H264,
                        bits: 8,
                        chroma: chroma::YUV420,
                        ..Default::default()
                    }],
                    sounds: vec![Sound {
                        id: 2,
                        source: SoundSource::Mix,
                        codec: audio_ext::CODEC_OPUS,
                        channels: 2,
                        packet_ms: 5,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            };
            let (request, _) = prepare(&hello, &launch).ok().unwrap();
            assert_eq!(
                request.display.host,
                Some(Ok(HostDisplay::Virtual(expected)))
            );
        }
    }

    #[test]
    fn virtual_display_render_scale_sets_render_scale_beside_dpi() {
        let hello = sample_hello();
        let source = PictureSource::Display {
            monitor: None,
            display: Some(Display::Extended),
            scale_percent: Some(175),
            render_scale_percent: Some(150),
        };
        let wire = serde_json::to_string(&source).unwrap();
        assert!(wire.contains("\"scale_percent\":175"));
        assert!(wire.contains("\"render_scale_percent\":150"));
        assert_eq!(
            serde_json::from_str::<PictureSource>(&wire).unwrap(),
            source
        );

        let unscaled = serde_json::to_string(&PictureSource::default()).unwrap();
        assert!(!unscaled.contains("render_scale_percent"));

        let launch = Launch {
            app_id: 1,
            plan: Plan {
                pictures: vec![Picture {
                    id: 1,
                    source,
                    width: 1280,
                    height: 720,
                    rate_millihz: 60_000,
                    bitrate_kbps: 10_000,
                    codec: codec::H264,
                    bits: 8,
                    chroma: chroma::YUV420,
                    ..Default::default()
                }],
                sounds: vec![Sound {
                    id: 2,
                    source: SoundSource::Mix,
                    codec: audio_ext::CODEC_OPUS,
                    channels: 2,
                    packet_ms: 5,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let (request, _) = prepare(&hello, &launch).ok().unwrap();
        assert_eq!(request.display.render_scale, Some(150));
        assert_eq!(request.scale_factor.as_deref(), Some("150"));
        assert_eq!(
            request.display.scale,
            Some(DisplayScale::parse("175".into()))
        );
    }
}
