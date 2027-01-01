//! The stream's offer, checks and start after admission.
use crate::state::{Launch, Shared};
use anyhow::{Result, bail};
use butterpollo_media_policy::stream_settings::Negotiated;
use std::net::SocketAddr;

/// The encoder packs PyroWave records on shard boundaries. Give it the same
/// tunnel limit as the sender, or those boundaries and their parity are lost.
/// Resolve the route at PLAY, before locking the session table.
pub(crate) fn cap_pyrowave_packets(config: &mut Negotiated, peer: std::net::IpAddr) {
    if config.codec == 3 {
        config.packet_size = crate::video_send::tunnel_capped_packet_size(
            config.packet_size,
            config.encryption & 2 != 0,
            peer,
        );
    }
}
/// The folder FFmpeg's libraries load from, or the reconnect matrix's failure to find it.
pub(crate) fn ffmpeg_directory(h: &Shared) -> Result<std::path::PathBuf> {
    #[cfg(any(test, feature = "test-support"))]
    if h.reconnect_fixture()
        .is_some_and(|f| f.ffmpeg_directory_unknown())
    {
        bail!("the test host's folder is unknown");
    }
    let _ = h;
    crate::stream::audio_encoder::ffmpeg_directory()
}
pub(crate) fn offers_invalidation(
    flags: u32,
    backend: &str,
    config: &butterpollo_config::config::Config,
) -> bool {
    flags & 0x40000000 != 0
        && (backend == "nvenc"
            || (cfg!(target_os = "linux") && backend == "software")
            || (matches!(backend, "amf" | "qsv")
                && butterpollo_media_policy::encoder_policy::amf_offers_invalidation(config)))
}

/// Whether the host takes client microphones on this stream.
pub(crate) fn takes_mic(
    config: &butterpollo_config::config::Config,
    media: &crate::stream::Media,
) -> bool {
    config.boolean("stream_mic", true) && media.mic.is_some()
}
/// Why a stream that must be encrypted was refused, as the device shows it: the words of the
/// same refusal at launch, for a device that asked for encryption there but not at ANNOUNCE.
pub(crate) fn encryption_refusal(peer: SocketAddr) -> String {
    let (network, setting) = if crate::network::peer_reach(peer) <= crate::network::Reach::Lan {
        ("the local network", "Local network encryption")
    } else {
        ("the internet", "Internet encryption")
    };
    format!(
        "this PC requires encrypted streams on {network} and this device did not turn encryption on: update its Moonlight app, or set {setting} to Optional (when supported) in the Rubylight console"
    )
}
/// Whether `launch` was already replaced by a newer pending or live session of the same
/// client and role, so its late RTSP failure must not overwrite the newer launch's state.
pub(crate) fn is_superseded(h: &Shared, launch: &Launch) -> bool {
    let sessions = h.sessions.lock().unwrap();
    !sessions.pending.contains_key(&launch.id)
        && !sessions.active.contains_key(&launch.id)
        && (sessions
            .pending
            .values()
            .any(|p| p.client.uuid == launch.client.uuid && p.role == launch.role)
            || sessions.active.values().any(|s| {
                !s.stopping()
                    && s.launch.client.uuid == launch.client.uuid
                    && s.launch.role == launch.role
            }))
}
