//! What this host offers of the 3.0 protocol extensions
//! (`butterpollo_media_policy::extensions`), one function per offer so each
//! workstream turns on only its own. An offer adds serverinfo fields and
//! DESCRIBE lines that stock clients ignore, and the messages behind it go
//! only to a client that asks; an ANNOUNCE that picks an extension that is
//! not offered is refused.
use butterpollo_config::config::Config;
use butterpollo_media_policy::extensions::Offered;
use rubylight_native_api::feature;

use crate::state::{Launch, Shared};

/// The serverinfo offer for one client, `config` being the host's
/// configuration. Its AC3 and E-AC3 bits are FFmpeg's stereo probes as last
/// run: [`probe_serverinfo_audio`] runs them first.
pub fn offered(h: &Shared, config: &Config) -> Offered {
    if cfg!(target_os = "macos") {
        return Offered {
            bandwidth_probe: bandwidth_probe(h, config),
            pake_pairing: config.boolean("enable_pairing", true),
            stream_dvr: true,
            access_notice: true,
            guests_changed: true,
            quick_suspend: quick_suspend(config),
            text_input: text_input(h, config),
            // `rlDisplayScale` is read on every virtual display launch here too.
            display_scale: true,
            ..Offered::default()
        };
    }
    let dolby = std::env::current_exe()
        .ok()
        .and_then(|exe| crate::stream::audio_encoder::dolby_codecs_probed(exe.parent()?, 2));
    offer(h, config, dolby.unwrap_or_default())
}

/// Runs the FFmpeg probes serverinfo's [`offered`] reads, off the async task,
/// when none is kept or a failure's retry is due.
pub async fn probe_serverinfo_audio(_config: &Config) -> anyhow::Result<()> {
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    let directory = crate::stream::audio_encoder::ffmpeg_directory()?;
    if crate::stream::audio_encoder::dolby_codecs_probed(&directory, 2).is_none() {
        tokio::task::spawn_blocking(move || {
            crate::stream::audio_encoder::dolby_codecs(&directory, 2)
        })
        .await?;
    }
    Ok(())
}

/// The offer for a stream's DESCRIBE and ANNOUNCE, `config` being its
/// effective configuration, `dolby` the AC3 and E-AC3 bits FFmpeg opens
/// for the launch's channels (`audio_encoder::dolby_codecs`) and `launch` the
/// launch, whose parameters ask for the per-stream offers.
pub fn stream_offered(h: &Shared, config: &Config, dolby: u8, launch: &Launch) -> Offered {
    let offered = any_stream_offered(h, config, dolby, launch);
    if cfg!(target_os = "macos") {
        what_a_mac_has(offered)
    } else {
        offered
    }
}

/// Without what only the Windows and Linux hosts can do: a device that was offered it and took it
/// would lose the stream at its start, or wait for something that never comes. Serverinfo's
/// [`offered`] lists none of it on a Mac either.
fn what_a_mac_has(offered: Offered) -> Offered {
    Offered {
        // HDR10 needs no offer, and VideoToolbox writes no other format.
        hdr_formats: 0,
        packed_hdr10_plus: false,
        usb: false,
        // Stereo Opus. `hires_pcm` stays: it also offers repeated packets on a bad connection.
        audio_codecs: 0,
        surround_714: false,
        party_audio: false,
        party_audio_stream: false,
        keyboard_layout: false,
        pen_barrel_roll: false,
        cursor_shape: false,
        frame_warp: false,
        motion_cover: false,
        motion_cover_stream: false,
        nvidia_enhancements: 0,
        hdr_calibration: false,
        gamepad_override: false,
        launch_curtain: false,
        launch_curtain_stream: false,
        ..offered
    }
}

fn any_stream_offered(h: &Shared, config: &Config, dolby: u8, launch: &Launch) -> Offered {
    // Its own statement: inside the literal the lock would last until `offer` takes it again.
    let backend = *h.probed_encoder.lock().unwrap();
    let offered = Offered {
        max_video_packet: max_video_packet(launch.peer),
        rate_change: rate_change(launch.options.rate_change),
        clipboard_sync: clipboard_sync(config, launch),
        launch_curtain_stream: launch_curtain_stream(config, launch),
        packed_hdr10_plus: butterpollo_media_policy::extensions::packed_hdr10_plus(
            config,
            launch.options.hdr_dynamic,
            h.packed_modes.load(std::sync::atomic::Ordering::Acquire),
            butterpollo_media_policy::encoder_policy::writes_dolby_vision(backend),
        ),
        party_audio_stream: party_audio_stream(launch),
        motion_cover_stream: motion_cover_stream(launch),
        input_repeat_stream: input_repeat_stream(launch),
        access_notice_stream: access_notice_stream(launch),
        guests_changed_stream: guests_changed_stream(launch),
        running_game_stream: running_game_stream(config, launch),
        screen_change_stream: crate::display_session::launch_offers_screens(h, launch, config),
        cursor_shape: cursor_shape_for_launch(h, config, launch),
        ..offer(h, config, dolby)
    };
    if launch.isolated {
        only_the_games_own(offered)
    } else {
        offered
    }
}

/// What a game in a Windows session of its own is offered: nothing about the PC's desktop,
/// clipboard, devices or running game. Its control stream drops those messages
/// (`stream::control::isolated::admits`), so a device that was offered them would wait, and
/// would read its own clipboard for nothing. Its worker writes standard HDR and Opus only: a
/// device that was offered more and took it would lose the stream at the first picture or sound.
fn only_the_games_own(offered: Offered) -> Offered {
    Offered {
        usb: false,
        clipboard_sync: false,
        text_input: false,
        rate_change: false,
        pipeline_rates: false,
        keyboard_layout: false,
        pen_barrel_roll: false,
        cursor_shape: false,
        cursor_position: false,
        frame_warp: false,
        motion_cover_stream: false,
        transport_feedback: false,
        launch_curtain_stream: false,
        stream_dvr: false,
        quick_suspend: false,
        party_audio_stream: false,
        screen_change_stream: false,
        guests_changed_stream: false,
        running_game_stream: false,
        hdr_formats: offered.hdr_formats & rubylight_protocol::hdr::PQ,
        audio_codecs: 0,
        ..offered
    }
}

/// Couch Party Audio control channel (`0x554C`): offered in DESCRIBE only when the client opts in
/// with `rlPartyAudio=1` on a Stream launch so stock Moonlight clients never see `0x554C`.
pub fn party_audio_stream(launch: &Launch) -> bool {
    launch.options.extensions.party_audio
        && launch.role == butterpollo_session::session::Role::Stream
}

/// Motion cover (`0x5559`): for a launch that asked with `rlMotionCover=1`, so that no other client
/// sees the id.
pub fn motion_cover_stream(launch: &Launch) -> bool {
    launch.options.extensions.motion_cover
        && launch.role == butterpollo_session::session::Role::Stream
}

/// This device's own deadline also applies to a background stream.
pub fn access_notice_stream(launch: &Launch) -> bool {
    launch.role == butterpollo_session::session::Role::Stream
        && launch.options.extensions.access_notice
}

/// Only a full, interactive stream that negotiated the notification can receive it.
pub fn guests_changed_stream(launch: &Launch) -> bool {
    !launch.isolated
        && launch.role == butterpollo_session::session::Role::Stream
        && launch.options.extensions.guests_changed
}

/// The running Steam game (`0x555D`): for a launch that asked with `rlRunningGame=1`, on the
/// stream of the device that plays at the PC. A guest, a co-op player, a background stream and a
/// game in a session of its own hear nothing of what runs on the PC beside them.
pub fn running_game_stream(config: &Config, launch: &Launch) -> bool {
    launch.options.extensions.running_game
        && launch.role == butterpollo_session::session::Role::Stream
        && launch.guest().is_none()
        && launch.background != Some(true)
        && !crate::pc_access::leaves_pc_alone(launch, config)
}

/// Numbered input (`0x5554`): for a launch that asked with `rlInputRepeat=1`.
pub fn input_repeat_stream(launch: &Launch) -> bool {
    launch.options.extensions.input_repeat
}

/// Video: the largest video packet this stream's path carries (`MaxVideoPacket`'s
/// per-stream `a=x-rl-max-packet-size`): the MTU of the interface Windows routes to the
/// client through, less the datagram overhead, rounded down to 16. 0, and so no jumbo
/// offer, on a path of 1500 bytes or less: 1424 would save little and turn on
/// fragmentation refusal below 1488. A lookup that fails falls back to a 1500-byte
/// path, which offers nothing, and says so.
fn max_video_packet(peer: std::net::IpAddr) -> u16 {
    if peer.to_canonical().is_loopback() || crate::network::reach(peer) > crate::network::Reach::Lan
    {
        tracing::debug!(%peer, "loopback or non-LAN peer; offering no jumbo packets");
        return 0;
    }
    let address = std::net::SocketAddr::new(peer, 0);
    if !butterpollo_win_io::net::routed_same_link(address) {
        tracing::debug!(%peer, "the client is behind a gateway; offering no jumbo packets");
        return 0;
    }
    let mtu = match butterpollo_win_io::net::routed_mtu(address) {
        Some(mtu) => mtu,
        None => {
            tracing::warn!(
                %peer,
                "the route's MTU is unknown; offering no jumbo packets"
            );
            1500
        }
    };
    let packet = rubylight_protocol::video_packet::for_mtu(mtu);
    if packet != 0 {
        tracing::info!(%peer, mtu, packet, "jumbo video packets offered");
    } else {
        tracing::debug!(%peer, mtu, "stock video packet size only");
    }
    packet
}

/// Clipboard sync (0x5508), Moonlight V+'s message: for a launch that asked
/// with `rlClipboardSync=1`, from a device that may view and read or write the
/// clipboard, on a stream that is not playing in the background, as the
/// `/actions/clipboard` routes require. Never in serverinfo.
fn clipboard_sync(config: &Config, launch: &Launch) -> bool {
    launch.options.extensions.clipboard_sync
        && crate::stream::clipboard_sync::allowed(config, launch).any()
}

/// The launch curtain's state (0x5548): for a launch that asked with `rlLaunchCurtain=1`, while
/// `launch_curtain` is on, on the stream of the device that starts the game (a guest's or a
/// co-op player's joins a game already up, and a background stream shows no PC screen).
pub fn launch_curtain_stream(config: &Config, launch: &Launch) -> bool {
    !cfg!(target_os = "macos")
        && config.launch_curtain()
        && launch.options.extensions.launch_curtain
        && launch.role == butterpollo_session::session::Role::Stream
        && launch.guest().is_none()
        && launch.nucleus.is_none()
        && launch.background != Some(true)
        // A device's second screen (Dual screen) shows the same start: the curtain is its main
        // screen's alone.
        && butterpollo_session::state::device_uuid(&launch.client.uuid) == launch.client.uuid
}

fn offer(h: &Shared, config: &Config, dolby: u8) -> Offered {
    Offered {
        hdr_formats: hdr_formats(h, config),
        client_fec: client_fec(h, config),
        bandwidth_probe: bandwidth_probe(h, config),
        usb: usb(h, config),
        audio_codecs: audio_codecs(h, config, dolby),
        surround_714: surround_714(h, config),
        text_input: text_input(h, config),
        keyboard_layout: keyboard_layout(h, config),
        pen_barrel_roll: pen_barrel_roll(config),
        cursor_shape: cursor_shape(h, config, None),
        cursor_position: cursor_position(config),
        pipeline_rates: pipeline_rates(h, config),
        // `rlDisplayScale` is read on every virtual display launch.
        display_scale: true,
        scroll_points: scroll_points(config),
        // `rlSecondScreen` is read on every launch.
        second_screen: true,
        frame_warp: frame_warp(config),
        // Per launch: `stream_offered`. Any capture and encoder has it.
        motion_cover: true,
        motion_cover_stream: false,
        // The host reads controller identities and the C button whenever
        // controllers are on; a client sends them only to a host that says so.
        controller_identity: config.boolean("controller", true),
        // Per launch: `stream_offered`.
        rate_change: false,
        clipboard_sync: false,
        transport_feedback: transport_feedback(config),
        quick_suspend: quick_suspend(config),
        launch_curtain: config.launch_curtain(),
        launch_curtain_stream: false,
        // Every host with Stream DVR offers it; `dvr_enabled` travels in its answers, so
        // turning it on needs no reconnect.
        stream_dvr: true,
        // Probed with the NVIDIA component installed (`nvidia_enhance`).
        nvidia_enhancements: h
            .nvidia_enhancements
            .load(std::sync::atomic::Ordering::Acquire),
        // The most this host accepts at all; `stream_offered` has the path's own.
        max_video_packet: rubylight_protocol::video_packet::MAX_VIDEO_PACKET,
        // `rlHdrDynamic` is read on every launch.
        hdr_dynamic_control: true,
        // Per launch, in `stream_offered`.
        packed_hdr10_plus: false,
        away_wake_relay: crate::wake_relay::offered(config),
        party_audio: true,
        party_audio_stream: false,
        fec_gf16: h.offers_gf16.load(std::sync::atomic::Ordering::Acquire),
        // The capture paths guarantee 48 kHz. Keep 24-bit samples and the
        // existing format attribute, which also advertises packet redundancy.
        hires_pcm: Some(rubylight_protocol::audio_ext::PcmFormat {
            rate_hz: 48_000,
            bits: 24,
        }),
        pake_pairing: config.boolean("enable_pairing", true),
        session_ciphers: session_ciphers(config),
        ltr_ack: true,
        input_repeat: true,
        input_repeat_stream: false,
        access_notice: true,
        guests_changed: true,
        access_notice_stream: false,
        guests_changed_stream: false,
        running_game_stream: false,
        hdr_calibration: true,
        gamepad_override: true,
        wifi_keepawake: true,
        screen_change: h
            .vdisplay_second_size
            .load(std::sync::atomic::Ordering::Acquire),
        screen_change_stream: false,
    }
}

/// Session cipher capabilities (`SessionCiphers` / `a=x-rl-cipher`): ChaCha20-Poly1305 (gated by
/// the host `chacha20` toggle, default true) and authenticated AEAD audio/microphone packets.
fn session_ciphers(config: &Config) -> u8 {
    let chacha_enabled = butterpollo_crypto::aead_media::parse_chacha20_toggle(
        config
            .values
            .get(butterpollo_crypto::aead_media::CHACHA20_SETTING_KEY)
            .map(String::as_str),
    )
    .unwrap_or(butterpollo_crypto::aead_media::CHACHA20_DEFAULT);
    butterpollo_crypto::aead_media::offered_cipher_mask(chacha_enabled, true)
}

/// AMF signals transfer 18 (`amf::transfer_characteristic`) and the colour
/// shader encodes HLG (`hdr == 2`) for HLG and Dolby Vision 8.4 streams. Turning
/// this off stops offering both, so no client can pick them.
const ENCODER_WRITES_HLG: bool = true;

/// The PC's probe, narrowed by the device and, during a launch, the game.
pub fn offered_codecs(h: &Shared, config: &Config) -> u32 {
    butterpollo_media_policy::codec_support::allowed(
        h.codecs.load(std::sync::atomic::Ordering::Acquire),
        config,
    )
}

/// Any of `codecs` is a 10-bit one.
pub fn supports_hdr(codecs: u32) -> bool {
    codecs & (0x200 | 0x20000 | 0x2000000 | 0x4000000) != 0
}

/// HDR (A): the `rubylight_protocol::hdr` formats this host can encode now:
/// HLG on HEVC or AV1 Main10 while `hdr_hlg` is on, and Dolby Vision 8.1 (8.4
/// with HLG) on HEVC Main10 and 10.1 on AV1 Main10, beside PQ, while
/// `hdr_dolby_vision` is on (`extensions::hdr_offer`). `h.codecs` holds the
/// PyroWave probe's bits too, so PyroWave Main10 adds HLG with the offer flag
/// `hdr::PYROWAVE_HLG`; its conversion takes the same HLG curve from
/// `gpu_color::constants`.
fn hdr_formats(h: &Shared, config: &Config) -> u8 {
    let backend = *h.probed_encoder.lock().unwrap();
    butterpollo_media_policy::extensions::hdr_offer(
        offered_codecs(h, config),
        ENCODER_WRITES_HLG,
        butterpollo_media_policy::encoder_policy::writes_dolby_vision(backend),
    )
}

/// Network (B): client-chosen and statistical FEC (`rlFecPercentage` and
/// 0x5539 reports). Always offered: a client that sends neither keeps the
/// host's fixed `fec_percentage`, and the host caps what a client may ask
/// for at `FEC_MAX_PERCENTAGE`.
fn client_fec(_h: &Shared, _config: &Config) -> bool {
    true
}

/// Network (B): `GET /bandwidth-probe` is always offered.
pub fn bandwidth_probe(_h: &Shared, _config: &Config) -> bool {
    true
}

/// USB forwarding (C): the 0x553A channel, while `usb_forwarding` is on and the USB/IP driver
/// is ready.
fn usb(h: &Shared, config: &Config) -> bool {
    config.usb_forwarding() && h.usb.ready()
}

/// Audio (E): `audio_ext::CODEC_*` bits besides Opus: PCM,
/// and the AC3 and E-AC3 bits `dolby` whose FFmpeg encoder opens.
fn audio_codecs(_h: &Shared, _config: &Config, dolby: u8) -> u8 {
    use rubylight_protocol::audio_ext::{CODEC_AC3, CODEC_EAC3, CODEC_PCM};
    CODEC_PCM | dolby & (CODEC_AC3 | CODEC_EAC3)
}

/// Audio (E): 7.1.4 Opus is always offered. The capture
/// takes a 7.1.4 endpoint's heights, and leaves them silent on any other.
fn surround_714(_h: &Shared, _config: &Config) -> bool {
    true
}

/// Input (F): the device's keyboard follows the host's text fields, while the
/// keyboard and `keyboard_follows_focus` are on.
fn text_input(_h: &Shared, config: &Config) -> bool {
    config.boolean("keyboard", true) && config.keyboard_follows_focus()
}

/// Input (F): the client's keyboard layout, while the keyboard is on and
/// `keyboard_layout` leaves the layout to the device.
fn keyboard_layout(_h: &Shared, config: &Config) -> bool {
    config.boolean("keyboard", true)
        && config.keyboard_layout() == butterpollo_config::config::KeyboardLayoutSetting::Client
}

/// Input (F): pen barrel roll (0x5500000B), while `pen_barrel_roll` and native pen
/// input are on.
fn pen_barrel_roll(config: &Config) -> bool {
    config.pen_barrel_roll()
        && config.boolean("mouse", true)
        && config.boolean("native_pen_touch", true)
}

/// Input (F): cursor shapes for a client-drawn cursor (0x5540), while `client_cursor` is
/// on and the stream uses a capture that can supply the pointer apart from the desktop:
/// Desktop Duplication (`ddx`/`dxgi`), or Rubylight virtual display driver push
/// (`idd-push`, or `auto` on a virtual display) when the installed `rubylight-vdisplay`
/// driver advertises `CAP_HARDWARE_CURSOR`.
pub fn cursor_shape_for_launch(h: &Shared, config: &Config, launch: &Launch) -> bool {
    cursor_shape(h, config, Some(launch))
}

/// Input (F): where the pointer is (0x5542), for a stream that keeps it in the video: on macOS,
/// where the capture cannot supply it apart from the desktop. Like the click it is for, it needs
/// the mouse.
pub fn cursor_position(config: &Config) -> bool {
    cfg!(target_os = "macos") && config.boolean("mouse", true)
}

/// How far one wheel notch scrolls here, in points: known on macOS, where the host posts the
/// scroll itself in pixels. Whole lines (`high_resolution_scrolling` off) follow no finger.
fn scroll_points(config: &Config) -> u16 {
    #[cfg(target_os = "macos")]
    if config.boolean("high_resolution_scrolling", true) {
        return butterpollo_win_io::input::PIXELS_PER_NOTCH as u16;
    }
    let _ = config;
    0
}

fn cursor_shape(h: &Shared, config: &Config, launch: Option<&Launch>) -> bool {
    // ScreenCaptureKit draws the pointer into the picture, whatever `capture` says.
    if cfg!(target_os = "macos") {
        return false;
    }
    let driver_hw_cursor = h
        .vdisplay_hardware_cursor
        .load(std::sync::atomic::Ordering::Acquire);
    let windows_11 = butterpollo_win_display::display::virtual_display_os();
    let app = launch.and_then(|l| crate::stream::launch_app(h, l));
    cursor_shape_with(config, driver_hw_cursor, windows_11, launch, app.as_ref())
}

fn is_window_target(output: &str) -> bool {
    !matches!(
        butterpollo_win_graphics::capture::WindowTarget::parse(output.trim()),
        Ok(None)
    )
}

fn virtual_display_active(
    config: &Config,
    windows_11: bool,
    launch: Option<&Launch>,
    app: Option<&butterpollo_session::state::App>,
) -> bool {
    let configured_output = config.get("output_name", "");
    if is_window_target(configured_output) {
        return false;
    }
    let background = butterpollo_session::background::enabled(config);
    if let Some(launch) = launch {
        if launch.runs_apart() || crate::gamescope::held(launch) {
            return false;
        }
        let output_override = app
            .and_then(|a| a.extra.get("display-output"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                launch
                    .client
                    .extra
                    .get("output_name_override")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
            });
        if output_override.is_some_and(is_window_target) {
            return false;
        }
        let mode =
            crate::display_session::virtual_display_mode(config, &launch.client, app, windows_11);
        let client_display = crate::display_session::client_display(launch);
        let client_virtual = launch.options.display.virtual_display;
        return butterpollo_media_policy::display_policy::VirtualDisplayRequest {
            client_requested: client_virtual == Some(true)
                || matches!(
                    client_display,
                    Some(butterpollo_media_policy::display_policy::HostDisplay::Virtual(_))
                ),
            client_physical: client_display
                == Some(butterpollo_media_policy::display_policy::HostDisplay::Physical)
                && !background,
            client_forced: background
                || launch
                    .client
                    .extra
                    .get("always_use_virtual_display")
                    .is_some_and(|v| v == true || v == "true"),
            app_requested: app.is_some_and(|a| {
                crate::process::app_bool(a, "virtual-display", false)
                    || crate::process::app_bool(a, "virtual-screen", false)
            }),
            configured: mode != "disabled",
            output_override,
            configured_output,
            headless: false,
        }
        .requested();
    }
    default_virtual_display(config, windows_11, None)
}

/// Before an app or a launch override is known, what this PC would give this device.
pub fn default_virtual_display(
    config: &Config,
    windows_11: bool,
    client: Option<&butterpollo_session::state::Client>,
) -> bool {
    let configured_output = config.get("output_name", "");
    let output_override = client
        .and_then(|client| client.extra.get("output_name_override"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty());
    if is_window_target(configured_output) || output_override.is_some_and(is_window_target) {
        return false;
    }
    let mode = client.map_or_else(
        || config.virtual_display_mode(windows_11),
        |client| crate::display_session::virtual_display_mode(config, client, None, windows_11),
    );
    butterpollo_media_policy::display_policy::VirtualDisplayRequest {
        client_forced: butterpollo_session::background::enabled(config)
            || client
                .and_then(|client| client.extra.get("always_use_virtual_display"))
                .is_some_and(|v| v == true || v == "true"),
        configured: mode != "disabled",
        output_override,
        configured_output,
        ..Default::default()
    }
    .requested()
}

fn cursor_shape_with(
    config: &Config,
    driver_hw_cursor: bool,
    windows_11: bool,
    launch: Option<&Launch>,
    app: Option<&butterpollo_session::state::App>,
) -> bool {
    if !config.client_cursor() {
        return false;
    }
    match config
        .get("capture", "auto")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "ddx" | "dxgi" => true,
        "idd-push" | "idd_push" => driver_hw_cursor,
        "" | "auto" => driver_hw_cursor && virtual_display_active(config, windows_11, launch, app),
        _ => false,
    }
}

/// Video: Frame Warp 2 (0x5543-0x5546 and the meta 0x5549) is always offered.
/// The host does nothing for it until a client asks, and then only for
/// that stream; every capture and encoder takes it, since the GPU passes read
/// the captured image. An older Nightjar's Frame Warp 1 is not offered.
fn frame_warp(_config: &Config) -> bool {
    true
}

/// Network: per-packet arrival feedback (0x5547), while congestion control runs
/// (`congestion_control`, or its measure-only A/B run). The host keeps no send
/// records until a client's first report comes.
fn transport_feedback(config: &Config) -> bool {
    crate::stream::congestion_mode(config).0
}

/// Diagnostics (B): pipeline frame rates. Every stream counts them, off the
/// hot path, and reports only to a client that asks.
fn pipeline_rates(_h: &Shared, _config: &Config) -> bool {
    true
}

/// Network (B): mid-stream bitrate and rate changes (0x553C), for a stream whose client
/// asked with `rlRateChange=1`, which /launch and /resume checked. Serverinfo has no
/// element: a stock client's serverinfo and DESCRIBE stay as they were.
fn rate_change(choice: butterpollo_media_policy::extensions::LaunchSwitch) -> bool {
    matches!(
        butterpollo_media_policy::rate_change::launch_choice(choice),
        Ok(true)
    )
}

/// The native API features of the 3.0 extensions, appended to
/// `GET /capabilities`. The caller holds the host configuration's read lock:
/// don't take `h.config` again.
pub fn native_features(h: &Shared, config: &Config) -> Vec<&'static str> {
    if cfg!(target_os = "macos") {
        let mut features = folders_features(h, config);
        features.push(feature::STREAM_DVR);
        if quick_suspend(config) {
            features.extend([feature::QUICK_SUSPEND, feature::PAUSE_AND_PLAY]);
        }
        return features;
    }
    [
        usb_feature(h, config),
        clipboard_image_feature(h, config),
        folders_features(h, config),
        quick_suspend(config)
            .then_some(vec![feature::QUICK_SUSPEND, feature::PAUSE_AND_PLAY])
            .unwrap_or_default(),
        config
            .launch_curtain()
            .then_some(vec![feature::LAUNCH_CURTAIN])
            .unwrap_or_default(),
        // Stream DVR's routes answer with its state whether or not it is on.
        vec![
            rubylight_native_api::feature::STREAM_DVR,
            feature::AUDIO_PARTY,
        ],
        wake_relay_feature(config),
    ]
    .concat()
}

/// Quick Suspend (0x554B, `QuickSuspendVersion` and `session.quick_suspend`),
/// while `quick_suspend` is on (off by default).
pub fn quick_suspend(config: &Config) -> bool {
    config.quick_suspend() == butterpollo_config::config::QuickSuspendMode::Manual
}

/// The away wake relay: `wake.relay`, while the setting and Play over the internet are on.
/// Reading a device's keys needs Launch apps, enrolling as a relay Host control.
fn wake_relay_feature(config: &Config) -> Vec<&'static str> {
    if crate::wake_relay::offered(config) {
        vec![feature::WAKE_RELAY]
    } else {
        Vec::new()
    }
}

/// USB forwarding (C): `usb`, while `usb_forwarding` is on and the USB/IP
/// driver is ready.
fn usb_feature(h: &Shared, config: &Config) -> Vec<&'static str> {
    if usb(h, config) {
        vec![rubylight_native_api::feature::USB]
    } else {
        Vec::new()
    }
}

/// Features (G): `clipboard.image`, while `clipboard_image` is on. The
/// clipboard's own permission bits still decide each request.
fn clipboard_image_feature(_h: &Shared, config: &Config) -> Vec<&'static str> {
    if config.clipboard_image() {
        vec![feature::CLIPBOARD_IMAGE]
    } else {
        Vec::new()
    }
}

/// Features (G): `folders`, while the host shares at least one folder. Each
/// device's grants still decide what it sees. `folders.mount` (WebDAV) is
/// not served yet.
fn folders_features(_h: &Shared, config: &Config) -> Vec<&'static str> {
    if config.shared_folders().is_empty() {
        Vec::new()
    } else {
        vec![feature::FOLDERS]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_replay_is_discoverable_and_pause_needs_consent() {
        let f = crate::state::test_support::Fixture::new();
        for (mode, enabled) in [("off", false), ("manual", true)] {
            let config = Config::parse(&format!("quick_suspend = {mode}\n")).unwrap();
            let offer = offered(&f.host, &config);
            assert!(offer.stream_dvr);
            assert_eq!(offer.quick_suspend, enabled);
            let features = native_features(&f.host, &config);
            assert!(features.contains(&feature::STREAM_DVR));
            assert_eq!(features.contains(&feature::QUICK_SUSPEND), enabled);
            assert_eq!(features.contains(&feature::PAUSE_AND_PLAY), enabled);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_offers_its_text_fields_while_the_keyboard_and_the_setting_are_on() {
        let f = crate::state::test_support::Fixture::new();
        for (config, offers) in [
            ("", true),
            ("keyboard_follows_focus = disabled\n", false),
            ("keyboard = disabled\n", false),
        ] {
            let config = Config::parse(config).unwrap();
            assert_eq!(offered(&f.host, &config).text_input, offers);
        }
    }

    /// Everything turned on and asked for, on an encoder with 10-bit HEVC.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_stream_is_offered_nothing_that_serverinfo_leaves_out() {
        use rubylight_protocol::{audio_ext, hdr};
        let f = crate::state::test_support::Fixture::new();
        f.host
            .codecs
            .store(0x301, std::sync::atomic::Ordering::Release);
        let config = Config::parse("capture = ddx\n").unwrap();
        let mut launch = f.launch(
            f.client(u32::MAX),
            butterpollo_session::session::Role::Stream,
        );
        launch.options.extensions.party_audio = true;
        launch.options.extensions.motion_cover = true;
        launch.options.extensions.clipboard_sync = true;
        let listed = offered(&f.host, &config);
        let dolby = audio_ext::CODEC_AC3 | audio_ext::CODEC_EAC3;
        assert_ne!(offer(&f.host, &config, dolby).hdr_formats & hdr::HLG, 0);
        let stream = stream_offered(&f.host, &config, dolby, &launch);
        let features = |o: &Offered| {
            let (hdr, sound, nvidia) = (o.hdr_formats, o.audio_codecs, o.nvidia_enhancements);
            let input = [o.text_input, o.keyboard_layout, o.pen_barrel_roll, o.usb];
            let picture = [o.cursor_shape, o.frame_warp, o.motion_cover];
            let party = [o.surround_714, o.party_audio, o.party_audio_stream];
            (hdr, sound, nvidia, input, picture, party)
        };
        assert_eq!(features(&stream), features(&listed));
        let lines = stream.describe_lines();
        for attribute in [
            hdr::DESCRIBE_ATTRIBUTE,
            audio_ext::CODECS_DESCRIBE_ATTRIBUTE,
            rubylight_protocol::pen::DESCRIBE_ATTRIBUTE,
        ] {
            assert!(!lines.contains(attribute), "{lines}");
        }
        assert!(stream.clipboard_sync && stream.hires_pcm.is_some());
        assert!(!listed.launch_curtain && !stream.launch_curtain && !stream.launch_curtain_stream);
        // Where the pointer is, but not its shape: it stays in the video.
        let ids = stream.control_ids();
        assert!(ids.contains(&0x5542) && !ids.contains(&0x5540), "{ids:x?}");
        assert!(!cursor_position(&Config::parse("mouse = false\n").unwrap()));
        // Refused with its reason before the encoder starts.
        let mut wanted = butterpollo_media_policy::rtsp::Negotiated {
            codec: 1,
            hdr: true,
            ..Default::default()
        };
        assert!(stream.check_announce(&wanted).is_ok());
        wanted.hdr_format = hdr::HLG;
        assert!(stream.check_announce(&wanted).is_err());
        wanted.hdr_format = 0;
        wanted.audio_channels = audio_ext::CHANNELS_714;
        assert!(stream.check_announce(&wanted).is_err());
    }

    /// Pen barrel roll is offered while the setting and native pen input are on.
    #[test]
    fn pen_barrel_roll_follows_its_setting_and_native_pen_input() {
        for (text, offered) in [
            ("", true),
            ("pen_barrel_roll = false\n", false),
            ("native_pen_touch = false\n", false),
            ("mouse = false\n", false),
        ] {
            let config = Config::parse(text).unwrap();
            assert_eq!(pen_barrel_roll(&config), offered, "{text}");
        }
    }

    /// The client-drawn cursor is offered with Desktop Duplication capture, or with
    /// Rubylight virtual display driver push (`idd-push` / `auto` virtual display) when the
    /// installed driver advertises `CAP_HARDWARE_CURSOR`, while `client_cursor` is on.
    #[test]
    fn cursor_shapes_need_desktop_duplication_or_vdisplay_hardware_cursor() {
        // Without a hardware-cursor virtual display driver: Desktop Duplication only.
        for (text, offered) in [
            ("", false),
            ("capture = auto\n", false),
            ("capture = wgc\n", false),
            ("capture = idd-push\n", false),
            ("capture = ddx\n", true),
            ("capture = DXGI\n", true),
            ("capture = ddx\nclient_cursor = false\n", false),
        ] {
            let config = Config::parse(text).unwrap();
            assert_eq!(
                cursor_shape_with(&config, false, true, None, None),
                offered,
                "no driver hw cursor: {text}"
            );
        }

        // With `CAP_HARDWARE_CURSOR` advertised by `rubylight-vdisplay`:
        for (text, windows_11, offered) in [
            ("", true, true),
            ("capture = auto\n", true, true),
            (
                "capture = auto\nvirtual_display_mode = disabled\n",
                true,
                false,
            ),
            (
                "capture = auto\nvirtual_display_mode = disabled\ndd_activate_virtual_display = true\n",
                true,
                true,
            ),
            ("capture = auto\n", false, false),
            (
                "capture = auto\nvirtual_display_mode = per_client\n",
                false,
                true,
            ),
            (
                "capture = auto\nvirtual_display_mode = disabled\noutput_name = sunshine:virtual_display\n",
                true,
                true,
            ),
            (
                "capture = auto\noutput_name = window:1234/5678@DISPLAY1\n",
                true,
                false,
            ),
            ("capture = idd-push\n", false, true),
            ("capture = idd-push\nclient_cursor = false\n", true, false),
            ("capture = wgc\n", true, false),
            ("capture = ddx\n", true, true),
            ("capture = auto\nclient_cursor = false\n", true, false),
        ] {
            let config = Config::parse(text).unwrap();
            assert_eq!(
                cursor_shape_with(&config, true, windows_11, None, None),
                offered,
                "driver hw cursor (win11={windows_11}): {text}"
            );
        }
    }

    /// Launch, client, and app overrides match `VirtualDisplayRequest::requested` so
    /// `cursor_shape` is offered only when the stream actually takes a virtual display.
    #[test]
    fn cursor_shape_follows_launch_client_and_app_virtual_display_overrides() {
        use butterpollo_media_policy::display_policy::HostDisplay;
        use butterpollo_session::session::Role;

        let f = crate::state::test_support::Fixture::new();
        let disabled = Config::parse("capture = auto\nvirtual_display_mode = disabled\n").unwrap();
        let enabled = Config::parse("capture = auto\nvirtual_display_mode = per_client\n").unwrap();

        // Client requested virtual display via `virtualDisplay=1` overrides disabled host config.
        let mut req_vdd = f.launch(f.client(u32::MAX), Role::Stream);
        req_vdd.options.display.virtual_display = Some(true);
        assert!(cursor_shape_with(
            &disabled,
            true,
            true,
            Some(&req_vdd),
            None
        ));

        // Client requested physical display via `hostDisplay=physical` disables cursor offer.
        let mut req_phys = f.launch(f.client(u32::MAX), Role::Stream);
        req_phys.options.display.host =
            Some(HostDisplay::parse("physical").ok_or_else(|| "physical".to_owned()));
        assert!(!cursor_shape_with(
            &enabled,
            true,
            true,
            Some(&req_phys),
            None
        ));

        // Per-client `always_use_virtual_display` forces virtual display even when disabled.
        let mut forced_client = f.client(u32::MAX);
        forced_client
            .extra
            .insert("always_use_virtual_display".into(), serde_json::json!(true));
        let forced_launch = f.launch(forced_client, Role::Stream);
        assert!(cursor_shape_with(
            &disabled,
            true,
            true,
            Some(&forced_launch),
            None
        ));

        // Per-client physical `output_name_override` disables virtual display unless forced.
        let mut phys_override_client = f.client(u32::MAX);
        phys_override_client.extra.insert(
            "output_name_override".into(),
            serde_json::json!(r"\\.\DISPLAY1"),
        );
        let phys_override_launch = f.launch(phys_override_client, Role::Stream);
        assert!(!cursor_shape_with(
            &enabled,
            true,
            true,
            Some(&phys_override_launch),
            None
        ));

        // Per-app `virtual-display` and `virtual-screen` enable virtual display when host is disabled.
        let plain_launch = f.launch(f.client(u32::MAX), Role::Stream);
        let app_vdd: butterpollo_session::state::App =
            serde_json::from_value(serde_json::json!({"name": "Game", "virtual-display": true}))
                .unwrap();
        assert!(cursor_shape_with(
            &disabled,
            true,
            true,
            Some(&plain_launch),
            Some(&app_vdd)
        ));
        let app_vscreen: butterpollo_session::state::App =
            serde_json::from_value(serde_json::json!({"name": "Game", "virtual-screen": true}))
                .unwrap();
        assert!(cursor_shape_with(
            &disabled,
            true,
            true,
            Some(&plain_launch),
            Some(&app_vscreen)
        ));

        // Per-app physical `display-output` disables virtual display unless forced.
        let app_phys: butterpollo_session::state::App = serde_json::from_value(
            serde_json::json!({"name": "Game", "display-output": r"\\.\DISPLAY2"}),
        )
        .unwrap();
        assert!(!cursor_shape_with(
            &enabled,
            true,
            true,
            Some(&plain_launch),
            Some(&app_phys)
        ));

        // Per-app `display-output` targeting a window disables cursor offer.
        let app_win: butterpollo_session::state::App = serde_json::from_value(
            serde_json::json!({"name": "Game", "display-output": "window:100/200@DISPLAY1"}),
        )
        .unwrap();
        assert!(!cursor_shape_with(
            &enabled,
            true,
            true,
            Some(&plain_launch),
            Some(&app_win)
        ));
    }

    /// Frame Warp is offered while its setting is on, with any capture.
    #[test]
    fn frame_warp_follows_its_setting() {
        for text in ["", "capture = wgc\n", "capture = ddx\n"] {
            let config = Config::parse(text).unwrap();
            assert!(frame_warp(&config), "{text}");
        }
    }

    /// Arrival feedback is offered only while congestion control is explicitly
    /// on (`delay`; it applies nothing until a valid report arrives). The
    /// default unset adaptive-bitrate setting does NOT arm it, pending the
    /// A/B recorded in `docs/status.md`; an explicit `on` keeps it off, and a
    /// saved `host_adaptive_bitrate`, which is retired, changes nothing.
    #[test]
    fn transport_feedback_follows_congestion_control() {
        for (text, offered) in [
            ("", false),
            ("congestion_control = true\n", true),
            (
                "congestion_control = true\nhost_adaptive_bitrate = true\n",
                true,
            ),
            ("congestion_control = false\n", false),
            ("bitrate_adaptation = delay\n", true),
            ("bitrate_adaptation = on\n", false),
            (
                "bitrate_adaptation = off\ncongestion_control = true\n",
                false,
            ),
        ] {
            let config = Config::parse(text).unwrap();
            assert_eq!(transport_feedback(&config), offered, "{text}");
        }
    }

    /// The wired-LAN FEC default needs a measured wired hint: an unmeasured
    /// client (no link hint, no wireless flag — stock Moonlight, or a tunnel
    /// address that looks local) is unknown, not wired, and keeps the
    /// configured share, as do wireless, PyroWave and explicitly configured
    /// streams.
    #[test]
    fn wired_lan_fec_default_needs_a_measured_wired_hint() {
        for ((codec, link_mbps, wireless, explicit), expected) in [
            ((1, 1000, false, false), true),
            ((0, 1000, false, false), true),
            ((2, 1000, false, false), true),
            ((1, 0, false, false), false),
            ((1, 1000, true, false), false),
            ((1, 1000, false, true), false),
            ((3, 1000, false, false), false),
        ] {
            assert_eq!(
                crate::stream::wired_lan_fec_default(
                    codec,
                    link_mbps,
                    wireless,
                    explicit,
                    "192.168.1.9".parse().unwrap(),
                    |_| true,
                ),
                expected,
                "codec {codec}, link_mbps {link_mbps}, wireless {wireless}, explicit {explicit}"
            );
        }
    }

    #[test]
    fn wired_client_speed_cannot_lower_fec_across_wan_tunnel_or_gateway() {
        for addr in [
            "127.77.1.2",
            "::1",
            "::ffff:127.78.3.4",
            "203.0.113.5",
            "2001:db8::5",
            "100.64.1.1",
        ] {
            assert!(
                !crate::stream::wired_lan_fec_default(
                    1,
                    1000,
                    false,
                    false,
                    addr.parse().unwrap(),
                    |_| panic!("unexpected route lookup"),
                ),
                "{addr}"
            );
        }
        for addr in ["192.168.1.5", "fd01::5", "::ffff:10.1.1.3"] {
            for direct in [true, false] {
                assert_eq!(
                    crate::stream::wired_lan_fec_default(
                        1,
                        1000,
                        false,
                        false,
                        addr.parse().unwrap(),
                        |_| direct,
                    ),
                    direct,
                    "{addr}",
                );
            }
        }
    }

    #[test]
    fn loopback_tunnel_and_wan_peers_never_offer_jumbo_packets() {
        for peer in [
            "127.0.0.1",
            "127.77.1.2",
            "127.78.3.4",
            "::1",
            "::ffff:127.77.1.2",
            "203.0.113.5",
            "2001:db8::5",
        ] {
            let ip: std::net::IpAddr = peer.parse().unwrap();
            assert_eq!(max_video_packet(ip), 0, "peer {peer}");
        }
    }
}
