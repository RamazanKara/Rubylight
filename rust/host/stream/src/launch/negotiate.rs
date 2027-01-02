//! The stream's offer, checks and start after admission.
use super::bitrate::{note_codec_refusal, note_pyrowave_minimum};
use crate::state::{Launch, Shared};
use anyhow::{Context, Result};
use butterpollo_config::config::Config;
use butterpollo_media_policy::stream_settings::Negotiated;
use std::net::SocketAddr;
use std::sync::Arc;

/// The encoder packs PyroWave records on shard boundaries. Give it the same
/// tunnel limit as the sender, or those boundaries and their parity are lost.
/// Resolve the route at PLAY, before locking the session table.
pub fn cap_pyrowave_packets(config: &mut Negotiated, peer: std::net::IpAddr) {
    if config.codec == 3 {
        config.packet_size = crate::video_send::tunnel_capped_packet_size(
            config.packet_size,
            config.encryption & 2 != 0,
            peer,
        );
    }
}
/// The folder FFmpeg's libraries load from, or the reconnect matrix's failure to find it.
fn ffmpeg_directory(h: &Shared) -> Result<std::path::PathBuf> {
    #[cfg(any(test, feature = "test-support"))]
    if h.reconnect_fixture()
        .is_some_and(|f| f.ffmpeg_directory_unknown())
    {
        anyhow::bail!("the test host's folder is unknown");
    }
    let _ = h;
    crate::stream::audio_encoder::ffmpeg_directory()
}
pub fn offers_invalidation_for(
    flags: u32,
    backend: &str,
    config: &Config,
    launch: &Launch,
    stream: &Negotiated,
) -> bool {
    if flags & 0x40000000 == 0 || stream.codec == 3 {
        return false;
    }
    #[cfg(target_os = "macos")]
    if backend == "videotoolbox" {
        if flags & 0x100 == 0 || launch.isolated || launch.sound_only() {
            return false;
        }
        return butterpollo_win_graphics::encoder::offers_invalidation(stream, config);
    }
    let _ = (launch, stream);
    backend == "nvenc"
        || (cfg!(target_os = "linux") && backend == "software")
        || (matches!(backend, "amf" | "qsv")
            && butterpollo_media_policy::encoder_policy::amf_offers_invalidation(config))
}

pub fn offers_invalidation(flags: u32, backend: &str, config: &Config, launch: &Launch) -> bool {
    if flags & 0x40000000 == 0 {
        return false;
    }
    #[cfg(target_os = "macos")]
    if backend == "videotoolbox" {
        // DESCRIBE precedes the final profile and bitrate in ANNOUNCE.
        // Offer only with eight-bit HEVC. The encoder rechecks the final session.
        let (width, height, rate_millihz) = match launch.requested_size {
            Some((width, height)) => (width, height, launch.requested_rate),
            None => {
                let mode = config.get("fallback_mode", "1920x1080x60");
                let Ok((width, height, rate)) = super::parse_launch_mode(mode) else {
                    return false;
                };
                (width, height, rate.0)
            }
        };
        let stream = Negotiated {
            width,
            height,
            rate_millihz,
            codec: 1,
            bitrate_kbps: 1,
            hdr: launch.options.hdr == Some(true),
            ..Default::default()
        };
        return offers_invalidation_for(flags, backend, config, launch, &stream);
    }
    offers_invalidation_for(flags, backend, config, launch, &Negotiated::default())
}

/// Whether the host takes client microphones on this stream.
pub fn takes_mic(
    config: &butterpollo_config::config::Config,
    media: &crate::stream::Media,
) -> bool {
    config.boolean("stream_mic", true) && media.mic.is_some()
}
/// Why a stream that must be encrypted was refused, as the device shows it: the words of the
/// same refusal at launch, for a device that asked for encryption there but not at ANNOUNCE.
fn encryption_refusal(peer: SocketAddr) -> String {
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
pub fn is_superseded(h: &Shared, launch: &Launch) -> bool {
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

pub type AudioProbe = Result<(u8, u8, Option<Result<()>>)>;

/// Native play already carries an announcement and rejects isolated games.
/// Keep FFmpeg library loading and codec checks outside the shared launch turn.
pub async fn probe_play_audio(
    h: &Shared,
    request: &super::LaunchRequest,
    stream: Negotiated,
) -> AudioProbe {
    let surround = request
        .surround_audio_info
        .as_deref()
        .and_then(crate::stream::audio_encoder::surround_audio_info);
    probe_audio_for(h, surround, false, Some(stream), None).await
}

/// Probe off the async worker. The chosen codec's check is consumed only after
/// the stream and its extensions pass validation.
pub async fn probe_audio(
    h: &Shared,
    launch: &Launch,
    announcement: impl FnOnce() -> Option<Negotiated>,
    host_header: Option<&str>,
) -> AudioProbe {
    probe_audio_for(
        h,
        launch.options.surround_audio_info,
        launch.isolated,
        announcement(),
        host_header,
    )
    .await
}

async fn probe_audio_for(
    h: &Shared,
    surround: Option<u32>,
    isolated: bool,
    announced: Option<Negotiated>,
    host_header: Option<&str>,
) -> AudioProbe {
    use crate::stream::audio_encoder::{check_announce, dolby_codecs, launch_channels};
    let directory = ffmpeg_directory(h);
    let channels = launch_channels(surround);
    let host_header = host_header.map(str::to_owned);
    #[cfg(any(test, feature = "test-support"))]
    let panics = h
        .reconnect_fixture()
        .is_some_and(|fixture| fixture.ffmpeg_probe_panics());
    tokio::task::spawn_blocking(move || -> Result<_> {
        #[cfg(any(test, feature = "test-support"))]
        if panics {
            panic!("the test's FFmpeg probe panics");
        }
        let directory = directory?;
        // A background game's sound is Opus.
        let dolby = if isolated {
            0
        } else {
            dolby_codecs(&directory, channels)
        };
        let check = announced.map(|mut n| {
            butterpollo_media_policy::audio_passthrough::apply_announce_audio(
                &mut n,
                dolby,
                channels,
                host_header.as_deref(),
            );
            check_announce(&directory, &n)
        });
        Ok((dolby, channels, check))
    })
    .await
    .context("FFmpeg's passthrough audio probe did not finish")
    .and_then(|probed| probed)
}

pub struct Offer {
    pub config: Config,
    pub flags: u32,
    pub encryption_mode: u32,
    pub input_capabilities: u32,
    pub mic: bool,
}

pub fn offer(
    h: &Shared,
    launch: &Launch,
    peer: SocketAddr,
    media: &crate::stream::Media,
) -> Result<Offer> {
    let config = crate::stream::effective_config(h, launch)?;
    // HEVC or AV1 turned off for this device or game is not offered, so the
    // client takes the next codec it knows.
    let flags = crate::extensions::offered_codecs(h, &config);
    let encryption_mode = crate::network::encryption_mode(&config, peer);
    let input_capabilities = butterpollo_win_io::input::capabilities(&config);
    #[cfg(windows)]
    if config.boolean("mouse", true)
        && config.boolean("native_pen_touch", true)
        && input_capabilities & 1 == 0
    {
        launch.warnings.set("input_touch_pen", "Touch and pen reach games as a mouse on this stream, because this Windows lacks the input they need. Update Windows, or turn off native pen and touch in Settings, Sound & controls on the PC.");
    }
    // The console says so for Game Mode, whose every stream is like that.
    #[cfg(target_os = "linux")]
    if config.boolean("mouse", true)
        && !butterpollo_win_io::game_mode::active()
        && ((config.boolean("native_pen_touch", true) && input_capabilities & 1 == 0)
            || (config.boolean("native_touchpad", true) && input_capabilities & 0x30 == 0))
    {
        launch.warnings.set(
            "input_touch_pen",
            butterpollo_win_io::input::pointing_fallback(),
        );
    } else {
        launch.warnings.clear("input_touch_pen");
    }
    let mic = !launch.speakers_only() && takes_mic(&config, media);
    Ok(Offer {
        config,
        flags,
        encryption_mode,
        input_capabilities,
        mic,
    })
}

/// Transport-independent decisions for an otherwise valid stream request.
pub enum Refusal {
    Encryption,
    Codec,
    #[cfg(windows)]
    Display,
    Packed,
}

/// Apply stream policy in admission order. Consult microphone ownership only
/// after validating the settings, and refresh a claim after a blocking probe.
pub async fn check(
    h: &Shared,
    launch: &Launch,
    peer: SocketAddr,
    negotiated: &mut Negotiated,
    dolby: u8,
    audio_check: Option<Result<()>>,
    mic_requested: impl FnOnce() -> bool,
) -> Result<Option<Refusal>> {
    let config = crate::stream::effective_config(h, launch)?;
    // A host-wide cap (`max_stream_resolution`) codes a smaller
    // picture than the client asked for; the stream's display
    // keeps the size it asked for. The device and console say why.
    crate::stream::cap_stream_resolution(negotiated, &config, &launch.warnings);
    // The client's own picks, before host policy turns HDR off.
    crate::extensions::stream_offered(h, &config, dolby, launch).check_announce(negotiated)?;
    audio_check.context("the ANNOUNCE's audio codec was not checked")??;
    let encryption_mode = crate::network::encryption_mode(&config, peer);
    let required_encryption = encryption_mode == 2;
    // The FEC and audio share of the client's bitrate is expected;
    // only a host cap is worth a warning.
    let uncapped = butterpollo_media_policy::stream_policy::uncapped_bitrate_kbps(
        negotiated,
        launch.requested_rate,
        &config,
    );
    butterpollo_media_policy::stream_policy::apply(negotiated, launch.requested_rate, &config);
    butterpollo_media_policy::stream_policy::report_bitrate(
        &launch.warnings,
        uncapped,
        negotiated.bitrate_kbps,
        &format!(
            "Maximum bitrate (max_bitrate) is {} Kbps",
            config.integer("max_bitrate", 0)
        ),
    );
    butterpollo_media_policy::stream_policy::report_packet_size(&launch.warnings, &config);
    // A ten-bit format with `hdrMode=0` is ten-bit SDR, packed 4:4:4
    // included: its encoder codes SDR ten-bit either way and its
    // startup probe asks for `sdr_10bit`.
    if butterpollo_media_policy::stream_policy::infer_sdr_10bit(
        negotiated,
        launch.ten_bit_sdr_requested(),
    ) {
        tracing::info!(
            client = %launch.client.name,
            codec = negotiated.codec,
            packed = negotiated.chroma_packing != 0,
            "ten-bit format requested with hdrMode=0; streaming ten-bit SDR"
        );
    }
    if negotiated.chroma_packing == 0 {
        butterpollo_media_policy::stream_policy::apply_color(negotiated, &config);
    }
    butterpollo_media_policy::stream_policy::packed_drops_dolby_vision(
        negotiated,
        &launch.warnings,
    );
    butterpollo_media_policy::stream_policy::packed_drops_hlg(negotiated, &launch.warnings);
    if let Err(err) = negotiated.validate() {
        if negotiated.chroma_packing != 0
            && format!("{err:#}").to_ascii_lowercase().contains("packed")
        {
            let detail = format!("{err:#}");
            tracing::warn!(
                client = %launch.client.name,
                %detail,
                "refusing stream: packed 4:4:4 unavailable"
            );
            h.record_launch_failure(&launch.client.uuid, &detail);
            return Ok(Some(Refusal::Packed));
        }
        return Err(err);
    }
    negotiated.mic = mic_requested();
    if negotiated.mic && negotiated.encryption & butterpollo_session::mic::ENCRYPTION == 0 {
        // As in Apollo: a microphone is never taken in the clear.
        negotiated.mic = false;
        launch.warnings.set("microphone", "Microphone off: the client sent it unencrypted. Update the client to one that encrypts its microphone.");
    }
    if !negotiated.mic {
        negotiated.mic_single_pkcs7 = false;
    }
    negotiated.vrr_low_latency |= launch.vrr_requested;
    let flags = h.codecs.load(std::sync::atomic::Ordering::Acquire);
    if let Some(message) = butterpollo_media_policy::stream_settings::codec_warning(
        config.get("encoder", "auto"),
        negotiated.codec,
        flags & 0x0780_0000 != 0,
    ) {
        launch.warnings.set("pyrowave_negotiation", message);
    } else {
        launch.warnings.clear("pyrowave_negotiation");
    }
    if negotiated.codec == 3 && !negotiated.pyrowave_records {
        launch.warnings.set("pyrowave_fec", "PyroWave adaptive FEC was not negotiated by the client; recovery protection is reduced. Use a compatible Nonary Moonlight client, or HEVC/AV1 on a lossy network.");
    }
    let bit = match (negotiated.codec, negotiated.ten_bit()) {
        (0, false) if negotiated.yuv444 => 0x40000,
        (1, false) if negotiated.yuv444 => 0x80000,
        (1, true) if negotiated.yuv444 => 0x100000,
        (2, false) if negotiated.yuv444 => 0x200000,
        (2, true) if negotiated.yuv444 => 0x400000,
        (0, false) => 1,
        (1, false) => 0x100,
        (1, true) => 0x200,
        (2, false) => 0x10000,
        (2, true) => 0x20000,
        (3, false) if negotiated.yuv444 => 0x1000000,
        (3, true) if negotiated.yuv444 => 0x4000000,
        (3, true) => 0x2000000,
        (3, false) => 0x800000,
        _ => 0,
    };
    match crate::network::unencrypted_internet_warning(encryption_mode, peer, negotiated.encryption)
    {
        Some(message) => launch.warnings.set("stream_unencrypted", message),
        None => launch.warnings.clear("stream_unencrypted"),
    }
    // Remote Input never opens an encoder. Moonlight's first video
    // packet comes from a stored 4:2:0 keyframe if it pings for one.
    let stored_frame = launch.role == butterpollo_session::session::Role::InputOnly
        && !negotiated.yuv444
        && negotiated.chroma_packing == 0
        && crate::stream::black_idr(negotiated.codec, negotiated.ten_bit()).is_some();
    let available = flags & bit != 0 || stored_frame;
    if required_encryption && (!launch.rtsp_encrypted || negotiated.encryption & 7 != 7) {
        h.record_launch_failure(&launch.client.uuid, &encryption_refusal(peer));
        return Ok(Some(Refusal::Encryption));
    }
    if (negotiated.ten_bit() && negotiated.codec == 0)
        || !available
        || butterpollo_media_policy::codec_support::turned_off(&config, negotiated.codec)
    {
        let detail = if available && negotiated.codec != 0 {
            butterpollo_media_policy::codec_support::turned_off_reason(negotiated.codec)
        } else {
            butterpollo_media_policy::codec_support::refusal_for(
                &h.codec_missing.lock().unwrap(),
                negotiated.codec,
                negotiated.ten_bit(),
                negotiated.yuv444,
            )
        };
        tracing::warn!(codec = negotiated.codec, ten_bit = negotiated.ten_bit(), %detail, "refusing stream: requested codec is unavailable");
        h.record_launch_failure(&launch.client.uuid, &detail);
        note_codec_refusal(&launch.warnings, Some(detail));
        if negotiated.codec == 3 {
            h.stream_asks_pyrowave();
        }
        return Ok(Some(Refusal::Codec));
    }
    #[cfg(windows)]
    if let Some(detail) = h.display_codec_refusal(launch, &config, negotiated).await? {
        tracing::warn!(%detail, "refusing stream on a different graphics card");
        h.record_launch_failure(&launch.client.uuid, &detail);
        note_codec_refusal(&launch.warnings, Some(detail));
        return Ok(Some(Refusal::Display));
    }
    let mut packed_refusal: Option<String> = None;
    if negotiated.chroma_packing != 0 {
        let mode = rubylight_protocol::packed444::mode_bit(negotiated.codec, negotiated.ten_bit());
        if h.packed_modes.load(std::sync::atomic::Ordering::Acquire) & mode == 0 {
            packed_refusal = Some(
                "requested packed codec or bit depth failed the host hardware probe".to_owned(),
            );
        } else {
            // Initialize the requested coded geometry and rate before starting,
            // serialized against optional probes and active video streams.
            let probe_host = h.clone();
            let probe_config = config.clone();
            let probe_negotiated = negotiated.clone();
            let native = launch.transport == super::Transport::Native;
            #[cfg(windows)]
            let prepared = crate::state::display_codec::prepared_output(launch);
            match tokio::task::spawn_blocking(move || {
                #[cfg(windows)]
                let probe_config = {
                    let mut selected = crate::win_bridge::probe_config(
                        &probe_config,
                        prepared.as_ref().map(|p| p.0),
                    )
                    .into_owned();
                    if let Some((_, output)) = prepared {
                        selected.values.insert("output_name".into(), output);
                    }
                    selected
                };
                probe_host.probe_packed_for_announce(
                    &probe_config,
                    &probe_negotiated,
                    native,
                    |cfg, neg, cancel| {
                        butterpollo_win_graphics::codec_probe::packed_with(
                            cfg,
                            neg,
                            cancel,
                            &crate::win_bridge::HostUserLauncher,
                        )
                    },
                )
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    packed_refusal = Some(format!(
                        "packed 4:4:4 probe failed for {}x{} at {} fps, {}-bit {}: {error:#}",
                        negotiated.width,
                        negotiated.height,
                        negotiated.fps,
                        if negotiated.ten_bit() { 10 } else { 8 },
                        if negotiated.codec == 2 { "AV1" } else { "HEVC" },
                    ));
                }
                Err(error) => {
                    packed_refusal = Some(format!("packed 4:4:4 probe did not finish: {error}"));
                }
            }
        }
    }
    if let Some(detail) = packed_refusal {
        tracing::warn!(
            client = %launch.client.name,
            %detail,
            "refusing stream: packed 4:4:4 unavailable"
        );
        if !is_superseded(h, launch) {
            h.record_launch_failure(&launch.client.uuid, &detail);
        }
        return Ok(Some(Refusal::Packed));
    }
    // A blocking packed 4:4:4 probe can take seconds: refresh the
    // lease for startup and reject if the launch was superseded
    // or canceled while probing.
    if negotiated.chroma_packing != 0 {
        h.sessions.lock().unwrap().claim(&launch.id)?;
    }
    // A retry that asks for an available codec drops the
    // refusal the earlier attempt left on this launch.
    note_codec_refusal(&launch.warnings, None);
    note_pyrowave_minimum(&launch.warnings, negotiated);
    h.clear_failure(&launch.client.uuid);
    Ok(None)
}

/// Final gate for PLAY and for returning to an existing native session.
/// The desktop, device permissions and audio policy can change while away.
pub fn check_attachment(h: &Shared, launch: &Launch, phase: &'static str) -> Result<()> {
    super::check_streaming_session(h, phase)?;
    crate::session_return::allowed(h, launch)?;
    if launch.speakers_only() {
        let mut client = launch.client.clone();
        super::recheck_launch_client(
            &h.paired.read().unwrap().clients,
            &mut client,
            super::SPEAKERS_PERMISSION,
        )?;
        crate::stream::check_speakers(&crate::stream::effective_config(h, launch)?)?;
    }
    Ok(())
}

/// Release the microphone reservation after the last session check. On
/// cancellation, release the pending preparation off the worker and outside locks.
pub async fn start(
    h: &Shared,
    launch: &Launch,
    media: &Arc<crate::stream::Media>,
    mut config: Negotiated,
    phase: &'static str,
    release_mic: impl FnOnce(),
) -> Result<()> {
    let check = {
        let h = h.clone();
        let launch = launch.clone();
        tokio::task::spawn_blocking(move || check_attachment(&h, &launch, phase))
            .await
            .context("streaming session check task failed")?
    };
    if let Err(error) = check {
        let canceled = h.sessions.lock().unwrap().pending.remove(&launch.id);
        release_mic();
        // Release only this pending attempt, outside session
        // locks and off the async worker. The app accepted by
        // HTTP remains resumable; other streams and app-scoped
        // leases keep ownership.
        if let Some(canceled) = canceled {
            tokio::task::spawn_blocking(move || drop(canceled));
        }
        return Err(error);
    }
    release_mic();
    cap_pyrowave_packets(&mut config, launch.peer);
    let session = h.sessions.lock().unwrap().start(launch.clone(), config)?;
    media.start(h.clone(), session);
    Ok(())
}

#[cfg(test)]
mod invalidation_tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    #[test]
    fn offers_invalidation_for_checks_driver_flag_codec_and_backend() {
        let f = Fixture::new();
        let launch = f.launch(f.client(u32::MAX), Role::Stream);
        let config = Config::default();
        let hevc = Negotiated {
            width: 1920,
            height: 1080,
            rate_millihz: 60_000,
            codec: 1,
            bitrate_kbps: 20_000,
            ..Default::default()
        };
        let pyrowave = Negotiated {
            codec: 3,
            ..hevc.clone()
        };
        // Driver flag 0x40000000 is required on every backend.
        assert!(!offers_invalidation_for(
            0x101, "nvenc", &config, &launch, &hevc
        ));
        assert!(offers_invalidation_for(
            0x4000_0101,
            "nvenc",
            &config,
            &launch,
            &hevc
        ));
        // PyroWave never negotiates codec reference-frame invalidation.
        assert!(!offers_invalidation_for(
            0x4000_0101,
            "nvenc",
            &config,
            &launch,
            &pyrowave
        ));
        #[cfg(target_os = "macos")]
        {
            assert!(offers_invalidation_for(
                0x4000_0101,
                "videotoolbox",
                &config,
                &launch,
                &hevc
            ));
            let h264 = Negotiated {
                codec: 0,
                ..hevc.clone()
            };
            assert!(!offers_invalidation_for(
                0x4000_0101,
                "videotoolbox",
                &config,
                &launch,
                &h264
            ));
            let hdr = Negotiated {
                hdr: true,
                ..hevc.clone()
            };
            assert!(!offers_invalidation_for(
                0x4000_0101,
                "videotoolbox",
                &config,
                &launch,
                &hdr
            ));
            assert!(!offers_invalidation_for(
                0x4000_0001,
                "videotoolbox",
                &config,
                &launch,
                &hevc
            ));
        }
    }
}
