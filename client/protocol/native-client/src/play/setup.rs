//! Translate the admitted track description once, before a decoder is started.
use nightjar_engine::{
    session::{AudioSetup, VideoSetup},
    stream_settings::*,
};
use rubylight_native::wire::picture::{chroma, codec};
use rubylight_native_api::stream::{Picture, Plan, Sound};
use rubylight_protocol::audio_ext as audio;

fn video_format(p: &Picture) -> Option<u32> {
    let full = match p.chroma {
        chroma::YUV444 => true,
        chroma::YUV420 | chroma::PACKED444 => false,
        _ => return None,
    };
    Some(match (p.codec, p.bits, full) {
        (codec::H264, 8, false) => VIDEO_FORMAT_H264,
        (codec::H264, 8, true) => VIDEO_FORMAT_H264_HIGH8_444,
        (codec::HEVC, 8, false) => VIDEO_FORMAT_H265,
        (codec::HEVC, 10, false) => VIDEO_FORMAT_H265_MAIN10,
        (codec::HEVC, 8, true) => VIDEO_FORMAT_H265_REXT8_444,
        (codec::HEVC, 10, true) => VIDEO_FORMAT_H265_REXT10_444,
        (codec::AV1, 8, false) => VIDEO_FORMAT_AV1_MAIN8,
        (codec::AV1, 10, false) => VIDEO_FORMAT_AV1_MAIN10,
        (codec::AV1, 8, true) => VIDEO_FORMAT_AV1_HIGH8_444,
        (codec::AV1, 10, true) => VIDEO_FORMAT_AV1_HIGH10_444,
        (codec::PYROWAVE, 8, false) => VIDEO_FORMAT_PYROWAVE,
        (codec::PYROWAVE, 10, false) => VIDEO_FORMAT_PYROWAVE_MAIN10,
        (codec::PYROWAVE, 8, true) => VIDEO_FORMAT_PYROWAVE_444,
        (codec::PYROWAVE, 10, true) => VIDEO_FORMAT_PYROWAVE_MAIN10_444,
        _ => return None,
    })
}

fn sound(s: &Sound, config: &StreamConfig) -> Option<AudioSetup> {
    if config.audio.channel_count != s.channels || !audio::channels_fit(s.codec, s.channels) {
        return None;
    }
    let mut mapping = audio::LAYOUT_714.mapping;
    let coupled = match s.channels {
        2 => 1,
        6 => {
            mapping[..6].copy_from_slice(&[0, 1, 4, 5, 2, 3]);
            2
        }
        8 => {
            mapping[..8].copy_from_slice(&[0, 1, 6, 7, 2, 3, 4, 5]);
            3
        }
        12 => audio::LAYOUT_714.coupled,
        _ => return None,
    };
    let coupled_streams = if s.high_quality && s.channels > 2 {
        0
    } else {
        coupled
    };
    let opus = OpusConfig {
        sample_rate: 48_000,
        channel_count: s.channels,
        streams: s.channels - coupled_streams,
        coupled_streams,
        mapping,
    };
    let packet_duration_ms = u32::from(s.packet_ms);
    let pcm_format = (s.pcm_rate_hz != 0).then_some(audio::PcmFormat {
        rate_hz: s.pcm_rate_hz,
        bits: s.pcm_bits,
    });
    let samples_per_frame = if let Some(fmt) = pcm_format {
        if s.codec != audio::CODEC_PCM
            || !fmt.fits(s.channels)
            || config.audio_pcm_format != Some(fmt)
        {
            return None;
        }
        fmt.frames_per_packet(s.channels)? as u32
    } else {
        48 * packet_duration_ms
    };
    if samples_per_frame == 0 {
        return None;
    }
    Some(AudioSetup {
        configuration: config.audio,
        opus,
        codec: s.codec,
        packet_duration_ms,
        samples_per_frame,
        pcm_format,
    })
}

pub(super) fn setup(
    plan: &Plan,
    mut config: StreamConfig,
) -> Option<(NegotiatedStream, VideoSetup, AudioSetup)> {
    let ([p], [s]) = (&plan.pictures[..], &plan.sounds[..]) else {
        return None;
    };
    let format = video_format(p)?;
    if config.supported_video_formats & format == 0 {
        return None;
    }
    config.width = i32::from(p.width);
    config.height = i32::from(p.height);
    config.fps = i32::try_from(p.rate_millihz.div_ceil(1000)).ok()?;
    config.bitrate_kbps = i32::try_from(p.bitrate_kbps).ok()?;
    config.hdr_format = p.hdr;
    config.fec_gf16 = false;
    let audio = sound(s, &config)?;
    let packed = p.chroma == chroma::PACKED444;
    let (width, height) = if packed {
        rubylight_protocol::packed444::Geometry::new(u32::from(p.width), u32::from(p.height))?
            .coded_size()
    } else {
        (u32::from(p.width), u32::from(p.height))
    };
    let video = VideoSetup {
        format,
        width: width as i32,
        height: height as i32,
        fps: config.fps,
        chroma_packing: if packed { config.packed444_version } else { 0 },
        logical_width: config.width,
        logical_height: config.height,
        color_space: config.color_space,
        color_range: config.color_range,
    };
    let outcome = NegotiatedStream {
        config,
        negotiated_video_format: format,
        encryption_enabled: if plan.microphone { 15 } else { 7 },
        host_control_messages: vec![],
        host_roaming: false,
        host_direct_input: false,
        host_pen_barrel_roll: false,
        host_pen_touch: false,
        microphone: if plan.microphone {
            MicrophoneState::On
        } else {
            MicrophoneState::Off
        },
        audio_codec: s.codec,
        audio_unchunked: true,
        audio_pcm_format: audio.pcm_format,
        host_packed444_modes: 0,
        pyrowave_records_enabled: false,
        packed_hdr10_plus: false,
        capture_timing: true,
        fec_gf16: false,
        wifi_keepawake_ms: 0,
    };
    Some((outcome, video, audio))
}

pub(super) fn setup_speakers(
    plan: &Plan,
    mut config: StreamConfig,
) -> Option<(NegotiatedStream, AudioSetup)> {
    if !plan.pictures.is_empty() || plan.microphone {
        return None;
    }
    let [s] = &plan.sounds[..] else {
        return None;
    };
    config.fec_gf16 = false;
    let audio = sound(s, &config)?;
    let outcome = NegotiatedStream {
        config,
        negotiated_video_format: 0,
        encryption_enabled: 7,
        host_control_messages: vec![],
        host_roaming: true,
        host_direct_input: false,
        host_pen_barrel_roll: false,
        host_pen_touch: false,
        microphone: MicrophoneState::Off,
        audio_codec: s.codec,
        audio_unchunked: true,
        audio_pcm_format: audio.pcm_format,
        host_packed444_modes: 0,
        pyrowave_records_enabled: false,
        packed_hdr10_plus: false,
        capture_timing: true,
        fec_gf16: false,
        wifi_keepawake_ms: 0,
    };
    Some((outcome, audio))
}

#[test]
fn hevc_ten_bit_uses_the_main10_decoder() {
    assert_eq!(
        video_format(&Picture {
            codec: codec::HEVC,
            bits: 10,
            chroma: chroma::YUV420,
            ..Default::default()
        }),
        Some(VIDEO_FORMAT_H265_MAIN10)
    );
}
