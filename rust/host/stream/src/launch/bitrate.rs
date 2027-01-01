//! Stream bitrate requests and the codec and PyroWave notices on the stream card.
use crate::state::Session;
use butterpollo_media_policy::rtsp::Negotiated;

/// Runs a client's bitrate request on its stream, as `/bitrate` does:
/// `applied` is `requested` capped by `max_bitrate` and the runtime cap
/// ([`runtime_bitrate_kbps`](butterpollo_media_policy::stream_policy::runtime_bitrate_kbps),
/// read before the sessions are locked). The stream's card says so, and the
/// client's bitrate takes over from the host's own controllers.
pub fn set_client_bitrate(s: &Session, requested: u32, applied: u32) {
    s.set_client_encoder_bitrate(applied);
    client_bitrate_set(s, requested, applied);
}
/// The stream card's notes once a client's bitrate is in force: `applied` is
/// `requested` after the caps (Stream Doctor's step-down passes the same twice).
pub fn client_bitrate_set(s: &Session, requested: u32, applied: u32) {
    let reason =
        butterpollo_media_policy::stream_policy::runtime_bitrate_cap_reason(s.config.codec);
    butterpollo_media_policy::stream_policy::report_bitrate(
        &s.launch.warnings,
        requested,
        applied,
        &reason,
    );
    // The card warns about a PyroWave stream below the level where the project's test
    // scenes kept detail at launch; a runtime change sets or clears it the same way.
    // `applied` is the client's new rate itself, not scaled down from a launch setting.
    let mut stream = s.config.clone();
    stream.bitrate_kbps = applied;
    stream.configured_bitrate_kbps = 0;
    note_pyrowave_minimum(&s.launch.warnings, &stream);
    let minimum = butterpollo_media_policy::link_rate::pyrowave_floor_kbps(&stream);
    let recommended = butterpollo_media_policy::link_rate::pyrowave_recommended_kbps(&stream);
    if s.config.codec == 3 && applied >= minimum && applied < recommended {
        tracing::warn!(
            bitrate_kbps = applied,
            minimum_kbps = minimum,
            recommended_kbps = recommended,
            "PyroWave bitrate is below recommended: text and textures may lose detail. Quality depends on the picture; raise the bitrate in Moonlight with network headroom, or use HEVC or AV1"
        );
    }
}

/// Show why a launch was refused for its codec, or drop that refusal once a
/// later attempt on the same launch asks for something the host has.
pub(crate) fn note_codec_refusal(
    warnings: &butterpollo_session::session::Warnings,
    refusal: Option<String>,
) {
    match refusal {
        Some(detail) => warnings.set("codec_unavailable", detail),
        None => warnings.clear("codec_unavailable"),
    }
}
/// Notes a PyroWave stream below the bitrate where the project's test scenes kept detail: the
/// console card and the log say so, and the stream still starts. The floor is the same function
/// link-rate adaptation stops at, so the two agree, and a client asking exactly the floor is not
/// below it just because the picture gives up a few Mbps to sound and control.
pub(crate) fn note_pyrowave_minimum(
    warnings: &butterpollo_session::session::Warnings,
    stream: &Negotiated,
) {
    if stream.codec != 3 {
        warnings.clear("pyrowave_minimum");
        return;
    }
    let floor = butterpollo_media_policy::link_rate::pyrowave_floor_kbps(stream);
    let bitrate = stream.bitrate_kbps;
    if bitrate >= floor {
        warnings.clear("pyrowave_minimum");
        return;
    }
    let minimum = butterpollo_media_policy::pyrowave::minimum_kbps(
        stream.width,
        stream.height,
        stream.fps.saturating_mul(1000),
    );
    let detail = format!(
        "PyroWave at {}x{} at {} fps is below the level where the project's test scenes kept detail: {} Mbps or more, and this stream gets {} Mbps. Text and textures may lose detail; raise the client bitrate with network headroom, lower the resolution or frame rate, or use HEVC or AV1.",
        stream.width,
        stream.height,
        stream.fps,
        minimum.div_ceil(1000),
        bitrate.div_ceil(1000)
    );
    tracing::warn!(
        bitrate_kbps = bitrate,
        floor_kbps = floor,
        minimum_kbps = minimum,
        "PyroWave bitrate is below the level where the project's test scenes kept detail"
    );
    warnings.set("pyrowave_minimum", detail);
}
