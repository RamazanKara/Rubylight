//! RTSP message parsing and responses, and the stream parameters a client
//! negotiates in its `ANNOUNCE`/`SETUP` exchange.
use anyhow::{Result, bail};
use std::collections::BTreeMap;

pub use rubylight_wire::rtsp::{
    CONTROL_MESSAGES, CONTROL_MESSAGES_WITHOUT_LINK_NOTICE, CONTROL_MESSAGES_WITHOUT_PHASE_LOCK,
    CONTROL_MESSAGES_WITHOUT_PHASE_LOCK_AND_LINK_NOTICE, MAX_MESSAGE, MessageBuffer, Request,
    complete_length, describe, describe_with_link_notice, describe_with_options, response,
};

pub use crate::stream_settings::{
    FEC_STATUS_FEATURE, MAX_BITRATE_KBPS, Negotiated, PYROWAVE_MAX_BITRATE_KBPS,
    WEBRTC_DATAGRAM_BYTES, WEBRTC_PAYLOAD_BYTES, WebRtcCodec, codec_warning, max_bitrate_kbps_for,
    webrtc_audio_kbps,
};

/// The stream settings a client's `ANNOUNCE` asks for, from its SDP.
pub fn announced(b: &[u8]) -> Result<Negotiated> {
    let mut attrs = BTreeMap::new();
    for l in std::str::from_utf8(b)?.lines() {
        if let Some(a) = l.trim().strip_prefix("a=")
            && let Some((k, v)) = a.split_once(':')
        {
            attrs.insert(k.trim(), v.trim());
        }
    }
    let mut n = Negotiated::default();
    let get = |k: &str, d: u32| -> Result<u32> {
        Ok(match attrs.get(k) {
            Some(s) => s.parse()?,
            None => d,
        })
    };
    n.chroma_packing = u8::try_from(get(rubylight_protocol::packed444::REQUEST_ATTRIBUTE, 0)?)?;
    n.width = get("x-nv-video[0].clientViewportWd", n.width)?;
    n.height = get("x-nv-video[0].clientViewportHt", n.height)?;
    if n.chroma_packing == 0 {
        n.width &= !1;
        n.height &= !1;
    }
    let raw_fps = get("x-nv-video[0].maxFPS", n.fps)?;
    let explicit_millihz = raw_fps > 1000;
    if explicit_millihz {
        n.rate_millihz = raw_fps;
        n.fps = raw_fps.saturating_add(500) / 1000;
    } else {
        n.fps = raw_fps;
        n.rate_millihz = raw_fps.saturating_mul(1000);
    }
    let refresh_x100 = get("x-nv-video[0].clientRefreshRateX100", 0)?;
    if !explicit_millihz && refresh_x100 > 0 && refresh_x100.saturating_add(50) / 100 == n.fps {
        n.rate_millihz = refresh_x100
            .checked_mul(10)
            .ok_or_else(|| anyhow::anyhow!("refresh rate overflow"))?;
    }
    n.bitrate_kbps = get("x-nv-vqos[0].bw.maximumBitrateKbps", n.bitrate_kbps)?;
    n.configured_bitrate_kbps = get("x-ml-video.configuredBitrateKbps", 0)?;
    n.csc_mode = u8::try_from(get("x-nv-video[0].encoderCscMode", 0)?)?;
    n.codec = u8::try_from(get("x-nv-vqos[0].bitStreamFormat", 0)?)?;
    n.hdr = get("x-nv-video[0].dynamicRangeMode", 0)? != 0;
    n.yuv444 = get("x-ss-video[0].chromaSamplingType", 0)? != 0;
    // Stock moonlight-common-c sends an 8-bit slice count (1..=255); clamp above 16 so
    // clients advertising higher slice hints still stream instead of failing ANNOUNCE.
    n.slices = get("x-nv-video[0].videoEncoderSlicesPerFrame", 1)?;
    if (17..=255).contains(&n.slices) {
        n.slices = 16;
    }
    n.references = get("x-nv-video[0].maxNumReferenceFrames", 0)?;
    n.intra_refresh = get(
        "x-ss-video[0].intraRefresh",
        get("x-nv-video[0].enableIntraRefresh", 0)?,
    )? != 0;
    n.vrr_low_latency = get("x-ss-video[0].vrrLowLatency", 0)? != 0;
    n.capture_timing = attrs
        .get(rubylight_protocol::capture_latency::ANNOUNCE_ATTRIBUTE)
        .is_some_and(|v| *v == "1");
    n.pyrowave_records = attrs.contains_key("x-ss-video[0].pyrowaveAdaptiveFec")
        || get("x-ss-video[0].pyrowaveFeatures", 0)? & 1 != 0;
    n.pyrowave_client_link_mbps = get("x-ss-video[0].pyrowaveLinkMbps", 0)?;
    n.client_wireless = get("x-rl-video[0].clientWireless", 0)? == 1;
    n.client_recv_buf_kib = get(rubylight_protocol::video_packet::RECV_BUF_KIB_ATTRIBUTE, 0)?;
    n.screen_rate_millihz = get(
        rubylight_protocol::video_packet::SCREEN_RATE_X100_ATTRIBUTE,
        0,
    )?
    .saturating_mul(10);
    n.wifi_keepawake_ms = rubylight_protocol::wifi_keepawake::clamp_interval_ms(get(
        rubylight_protocol::wifi_keepawake::ANNOUNCE_ATTRIBUTE,
        0,
    )?);
    n.pyrowave_client_pace_mbps = get("x-ss-video[0].pyrowavePaceMbps", 0)?;
    // Read whether or not there is record framing, so a bad value fails either way.
    let row_order = get("x-ss-video[0].pyrowaveRowOrder", 0)?;
    n.pyrowave_row_order = n.pyrowave_records && row_order == 1;
    n.packet_size = get("x-nv-video[0].packetSize", 1024)? as usize;
    n.min_fec = get("x-nv-vqos[0].fec.minRequiredFecPackets", 0)? as usize;
    n.audio_channels = u8::try_from(get("x-nv-audio.surround.numChannels", 2)?)?;
    n.audio_packet_ms = u8::try_from(get("x-nv-aqos.packetDuration", 5)?)?;
    n.audio_quality = get("x-nv-audio.surround.AudioQuality", 0)? != 0;
    n.encryption = get("x-ss-general.encryptionEnabled", 0)?;
    if get("x-nv-general.featureFlags", 0)? & 0x20 != 0 {
        n.encryption |= 4;
    }
    n.reliable_control = get("x-nv-general.useReliableUdp", 13)?;
    n.moonlight_features = get("x-ml-general.featureFlags", 0)?;
    // Tagged unless the client says not to, as in Vibepollo.
    n.video_qos = get("x-nv-vqos[0].qosTrafficType", 5)? != 0;
    n.audio_qos = get("x-nv-aqos.qosTrafficType", 4)? != 0;

    // 3.0 extensions, sent only for what the host offered.
    n.hdr_format = u8::try_from(get(rubylight_protocol::hdr::ANNOUNCE_ATTRIBUTE, 0)?)?;
    n.dolby_vision_full_range =
        get(rubylight_protocol::hdr::FULL_RANGE_ANNOUNCE_ATTRIBUTE, 0)? != 0;
    n.packed_hdr10_plus = get(
        rubylight_protocol::packed444::HDR10_PLUS_ANNOUNCE_ATTRIBUTE,
        0,
    )? != 0;
    n.audio_codec = u8::try_from(get(
        rubylight_protocol::audio_ext::CODEC_ANNOUNCE_ATTRIBUTE,
        0,
    )?)?;
    n.ss_audio_codec_accept = attrs
        .get(crate::audio_passthrough::SS_ACCEPT_ATTRIBUTE)
        .map(|value| (*value).to_owned());
    let mic_framing = get(rubylight_protocol::mic::FRAMING_ATTRIBUTE, 0)?;
    if mic_framing > u32::from(rubylight_protocol::mic::FRAMING_SINGLE_PKCS7) {
        bail!("unsupported microphone framing mode {mic_framing}");
    }
    n.mic_single_pkcs7 = mic_framing == u32::from(rubylight_protocol::mic::FRAMING_SINGLE_PKCS7);
    // 7.4 parity extensions: strictly opt-in, validated here and against host offers in check_announce.
    if let Some(raw) = attrs.get(rubylight_protocol::fec_gf16::ANNOUNCE_ATTRIBUTE) {
        match raw.trim() {
            "0" => n.fec_gf16 = false,
            "1" => n.fec_gf16 = true,
            other => bail!(
                "invalid {} {other:?}",
                rubylight_protocol::fec_gf16::ANNOUNCE_ATTRIBUTE
            ),
        }
    }
    if let Some(raw) = attrs.get(rubylight_protocol::audio_ext::PCM_FORMAT_ANNOUNCE_ATTRIBUTE) {
        let Some(fmt) = rubylight_protocol::audio_ext::PcmFormat::parse(raw) else {
            bail!(
                "invalid {} {raw:?}",
                rubylight_protocol::audio_ext::PCM_FORMAT_ANNOUNCE_ATTRIBUTE
            );
        };
        n.audio_pcm_rate_hz = fmt.rate_hz;
        n.audio_pcm_bits = fmt.bits;
    }
    if let Some(raw) = attrs.get(rubylight_protocol::audio_ext::REDUNDANCY_ANNOUNCE_ATTRIBUTE) {
        match raw.trim() {
            "0" => n.audio_redundancy = false,
            "1" => n.audio_redundancy = true,
            other => bail!(
                "invalid {} {other:?}",
                rubylight_protocol::audio_ext::REDUNDANCY_ANNOUNCE_ATTRIBUTE
            ),
        }
    }
    if let Some(raw) = attrs.get(rubylight_protocol::session_cipher::CHOICE_ANNOUNCE_ATTRIBUTE) {
        let choice: u8 = raw.trim().parse().map_err(|_| {
            anyhow::anyhow!(
                "invalid {} {raw:?}",
                rubylight_protocol::session_cipher::CHOICE_ANNOUNCE_ATTRIBUTE
            )
        })?;
        if !matches!(
            choice,
            0 | rubylight_protocol::session_cipher::MASK_AES_128_GCM
                | rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305
        ) {
            bail!(
                "invalid {} {choice}",
                rubylight_protocol::session_cipher::CHOICE_ANNOUNCE_ATTRIBUTE
            );
        }
        n.cipher_choice = choice;
    }
    if let Some(raw) = attrs.get(rubylight_protocol::session_cipher::AUDIO_AEAD_ANNOUNCE_ATTRIBUTE)
    {
        match raw.trim() {
            "0" => n.audio_aead = false,
            "1" => n.audio_aead = true,
            other => bail!(
                "invalid {} {other:?}",
                rubylight_protocol::session_cipher::AUDIO_AEAD_ANNOUNCE_ATTRIBUTE
            ),
        }
    }
    n.validate()?;
    Ok(n)
}
impl Negotiated {
    /// [`announced`], by the name its callers use until this module has a crate of its own.
    pub fn from_sdp(b: &[u8]) -> Result<Self> {
        announced(b)
    }
}

#[cfg(test)]
mod tests;
