//! Zero-copy in-driver virtual display encoding loop (`rubylight-vdisplay` + `IOCTL_SET_ENCODE`).
//!
//! When [`butterpollo_media_policy::vdd_encode::eligibility`] approves a stream on a Rubylight
//! virtual display, [`SessionThread::try_open_vdd_direct`] opens a [`VddEncoderSession`] inside
//! `WUDFHost` and [`SessionThread::run_vdd_direct`] pumps compressed access units directly into
//! [`InlineSender`] (preserving Moonlight packetization, FEC, pacing, and Stream DVR).
//!
//! Whenever a host-only feature activates mid-stream (Couch Menu overlay, Frame Warp, Encoder
//! Focus, mode switch, guest join, config change, or driver wedge), the session closes the
//! driver encode handle cleanly and returns [`VddDirectExit::Fallback`] carrying the live
//! [`InlineSender`] so [`SessionThread::run`] continues the exact wire frame sequence without
//! dropping the client.

use super::super::setup::{Configured, Started, StreamDisplay};
use super::super::*;
use super::inline_send::{InlineSender, SendContext};
use super::timings::TimingsWindow;
use butterpollo_media_policy::vdd_encode::{Eligibility, Inputs, eligibility};
use butterpollo_win_graphics::vdd_encode::VddEncoderSession;

/// Media state passed into [`SessionThread::run`]: either fresh from [`SessionThread::start_media`]
/// or continued seamlessly after an in-driver VDD fallback.
pub(in super::super) enum RunMedia {
    Fresh(Box<Started>),
    Continued {
        start: Instant,
        claims: std::cell::RefCell<butterpollo_media_policy::performance::Claims>,
        inline_sender: Box<InlineSender>,
    },
}

/// Payload carried between [`SessionThread::run_vdd_direct`] and [`SessionThread::run`] on
/// mid-stream fallback or auto-return promotion.
pub(in super::super) struct FallbackState {
    pub(in super::super) config: Configured,
    pub(in super::super) display: StreamDisplay,
    pub(in super::super) media: RunMedia,
    /// True when the fallback was caused by a driver wedge or AU read failure (do not auto-return).
    pub(in super::super) permanent: bool,
}

impl FallbackState {
    pub(in super::super) fn next_wire_seq(&self) -> u32 {
        let next = match &self.media {
            RunMedia::Fresh(started) => started.next_wire_frame.get(),
            RunMedia::Continued { inline_sender, .. } => inline_sender
                .video_sender
                .get()
                .and_then(|sender| sender.next_wire_frame().ok())
                .unwrap_or_else(|| inline_sender.next_wire_frame.get()),
        };
        next as u32
    }
}

/// Checks whether a live host-fallback stream on a Rubylight virtual display is currently
/// eligible to promote back to in-driver encoding (for example after the Couch Menu closes).
///
/// Pure in-memory eligibility runs first using the cached `adapter_vendor` so streams held on
/// the host path by static settings (such as dynamic HDR metadata) never execute DXGI, CCD,
/// SetupAPI, or `WUDFHost` IOCTLs on the hot video loop.
pub(super) fn can_promote_to_vdd_direct(
    s: &Session,
    c: &Config,
    prepared: &crate::display_session::Ready,
    output: &str,
    stream: &butterpollo_media_policy::rtsp::Negotiated,
    adapter_vendor: Option<u32>,
) -> bool {
    let quick = eval_eligibility_parts(
        s,
        c,
        prepared,
        stream,
        stream.display_size(),
        true,
        true,
        adapter_vendor,
        false,
    );
    if !quick.is_in_driver() {
        return false;
    }
    let actual_size = display_mode_size(output, stream);
    if actual_size != stream.display_size() {
        let verified = eval_eligibility_parts(
            s,
            c,
            prepared,
            stream,
            actual_size,
            true,
            true,
            adapter_vendor,
            false,
        );
        if !verified.is_in_driver() {
            return false;
        }
    }
    if stream.hdr && !stream.sdr_10bit && display_hdr_enabled(output) == Some(false) {
        return false;
    }
    true
}

fn display_mode_size(
    output: &str,
    stream: &butterpollo_media_policy::rtsp::Negotiated,
) -> (u32, u32) {
    butterpollo_win_display::display::mode(output)
        .ok()
        .map(|m| (m.dmPelsWidth, m.dmPelsHeight))
        .unwrap_or_else(|| stream.display_size())
}

/// Outcome of running the in-driver virtual display encode loop.
pub(in super::super) enum VddDirectExit {
    /// The stream ended cleanly (client stopped or host shutting down).
    Stopped,
    /// Transition cleanly to host-side `idd-push` capture + host encoder while keeping the
    /// exact packetizer, IV, wire-frame counter, and optional `video_send` thread.
    Fallback(Box<FallbackState>),
}

#[allow(clippy::too_many_arguments)]
fn eval_eligibility(
    s: &Session,
    c: &Config,
    display: &StreamDisplay,
    stream: &butterpollo_media_policy::rtsp::Negotiated,
    is_rubylight_vdd: bool,
    driver_supports_encode: bool,
    adapter_vendor: Option<u32>,
    app_window_active: bool,
) -> Eligibility {
    eval_eligibility_parts(
        s,
        c,
        &display.prepared,
        stream,
        display_mode_size(&display.output, stream),
        is_rubylight_vdd,
        driver_supports_encode,
        adapter_vendor,
        app_window_active,
    )
}

#[allow(clippy::too_many_arguments)]
fn eval_eligibility_parts(
    s: &Session,
    c: &Config,
    prepared: &crate::display_session::Ready,
    stream: &butterpollo_media_policy::rtsp::Negotiated,
    display_size: (u32, u32),
    is_rubylight_vdd: bool,
    driver_supports_encode: bool,
    adapter_vendor: Option<u32>,
    app_window_active: bool,
) -> Eligibility {
    let single_owner_moonlight = s.launch.role == Role::Stream
        && s.launch.transport != butterpollo_session::session::Transport::WebRtc
        && s.launch.guest().is_none()
        && !s.launch.is_guest_room()
        && s.launch.nucleus.is_none()
        && !app_window_active
        && !prepared.is_game_window()
        && prepared.active_streams() <= 1;
    let couch_menu_overlay =
        butterpollo_input_policy::couch_menu::Shared::is_open(s.couch_menu.load());
    let frame_warp_active = s.frame_warp.enabled();
    let nvidia_enhancer_active = butterpollo_media_policy::nvidia_enhance::any_runs(c);
    let encoder_focus_active =
        s.encoder_focus.load(Ordering::Relaxed) != 0 || config::encoder_focus_enabled(c);
    let dynamic_hdr_active = stream.hdr
        && !stream.sdr_10bit
        && (config::hdr_dynamic_metadata(c)
            || butterpollo_media_policy::dovi::negotiated(stream).is_some());
    let subframe_delivery = stream.slices > 1 || config::explicit_subframe_delivery(c);

    eligibility(&Inputs {
        enabled: config::vdd_in_driver_encode(c),
        capture_setting: config::capture_setting(c),
        encoder_setting: config::encoder_setting(c),
        is_rubylight_vdd,
        driver_supports_encode,
        adapter_vendor,
        display_size,
        stream,
        scaled_output: stream.capped(),
        single_owner_moonlight,
        couch_menu_overlay,
        frame_warp_active,
        nvidia_enhancer_active,
        encoder_focus_active,
        dynamic_hdr_active,
        subframe_delivery,
    })
}

fn explicit_max_au_bytes(c: &Config, stream: &butterpollo_media_policy::rtsp::Negotiated) -> u32 {
    let Ok(limits) = butterpollo_media_policy::encoder_policy::amf_rate_control(c, stream) else {
        return 0;
    };
    let name = match stream.codec {
        0 => "MaxAUSize",
        1 => "HevcMaxAUSize",
        _ => "Av1MaxCompressedFrameSize",
    };
    limits
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| match p.value {
            butterpollo_media_policy::encoder_policy::Value::Integer(bits) if bits > 0 => {
                Some((bits / 8).min(i64::from(u32::MAX)) as u32)
            }
            _ => None,
        })
        .unwrap_or(0)
}

fn initial_max_au_bytes(
    s: &Session,
    c: &Config,
    stream: &butterpollo_media_policy::rtsp::Negotiated,
) -> u32 {
    if !butterpollo_media_policy::encoder_policy::amf_frame_cap_automatic(c) {
        return explicit_max_au_bytes(c, stream);
    }
    let fec_percent = usize::from(s.config.launch_fec).clamp(0, 100);
    let packetizer = VideoPacketizer {
        sequence: 0,
        iv_counter: 0,
        frame: 1,
        packet_size: s.config.packet_size,
        fec_percent,
        min_fec: s.config.min_fec,
        key: None,
    };
    let whole = packetizer.fec_whole_payload_limit();
    let rates =
        butterpollo_media_policy::reconfigure::Rates::new(stream, config::minimum_fps_target(c));
    let cap = butterpollo_media_policy::network_pacing::fec_whole_frame_cap(
        0,
        whole,
        stream.bitrate_kbps,
        rates.period,
    );
    cap.min(u64::from(u32::MAX)) as u32
}

#[allow(clippy::too_many_arguments)]
fn compute_live_max_au_bytes(
    s: &Session,
    c: &Config,
    peer: SocketAddr,
    period: Duration,
    bitrate: u32,
    link_watch: &crate::video_send::link_watch::LinkWatch,
    recovery_packetizer: &mut VideoPacketizer,
    fec_whole: &mut ((usize, usize, bool), usize),
    fec_whole_due: &mut Instant,
    frame_checks: &mut Duration,
) -> u32 {
    let now = Instant::now();
    let encode_route = link_watch.get(peer);
    *frame_checks += now.elapsed();
    recovery_packetizer.fec_percent = s.recovery_fec_percent();
    let pace = crate::video_send::recovery::preview_pace(
        s,
        c,
        recovery_packetizer,
        period,
        peer,
        encode_route,
    );
    let safe = butterpollo_media_policy::network_pacing::rate_bps(
        0,
        bitrate,
        encode_route.bps,
        true,
        pace.needed,
    );
    let recovery_bps = butterpollo_media_policy::network_pacing::recovery_pace_bps(
        pace.bps,
        safe,
        c.manual_pacing_kbps().unwrap_or(0),
        butterpollo_media_policy::network_pacing::route_is_wireless(
            encode_route.wireless,
            s.config.client_wireless,
        ),
    );
    let cap = butterpollo_media_policy::network_pacing::recovery_frame_cap(
        recovery_bps,
        bitrate,
        period,
        recovery_packetizer.fec_percent,
        recovery_packetizer.packet_size,
        peer.ip().to_canonical().is_ipv6(),
    );
    let statistical = s.statistical_fec();
    let key = (
        recovery_packetizer.fec_percent,
        recovery_packetizer.packet_size,
        statistical,
    );
    if fec_whole.0 != key || (statistical && now >= *fec_whole_due) {
        let whole = s
            .statistical_fec_whole_payload(now)
            .unwrap_or_else(|| recovery_packetizer.fec_whole_payload_limit());
        *fec_whole = (key, whole);
        *fec_whole_due = now + Duration::from_secs(1);
    }
    let cap = butterpollo_media_policy::network_pacing::fec_whole_frame_cap(
        cap,
        fec_whole.1,
        bitrate,
        period,
    );
    cap.min(u64::from(u32::MAX)) as u32
}

fn display_hdr_enabled(output: &str) -> Option<bool> {
    butterpollo_win_display::display::monitors()
        .ok()?
        .into_iter()
        .find(|m| m.matches(output))
        .map(|m| m.hdr_enabled)
}

fn summarize_ms(samples: &mut Vec<f64>) -> (f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let sum: f64 = samples.iter().sum();
    let mean = (sum / samples.len() as f64 * 100.0).round() / 100.0;
    samples.sort_by(|a, b| a.total_cmp(b));
    let idx = ((samples.len() - 1) as f64 * 0.95).round() as usize;
    let p95 = (samples[idx.min(samples.len() - 1)] * 100.0).round() / 100.0;
    samples.clear();
    (mean, p95)
}

impl SessionThread<'_> {
    /// Probes driver support and opens an in-driver virtual display encoder session when the
    /// stream is eligible. Returns `None` whenever the stream should use the host encoder path.
    pub(in super::super) fn try_open_vdd_direct(
        &self,
        c: &Config,
        display: &StreamDisplay,
        app_window: &Option<app_window::AppWindow>,
        wire_seq_base: u32,
    ) -> Option<VddEncoderSession> {
        let s = self.s;
        let stream = s.effective_config();
        let (is_rubylight_vdd, driver_supports_encode) =
            VddEncoderSession::probe_support(&display.output, &crate::win_bridge::HostVddBridge);
        let (adapter_vendor, _) = VddEncoderSession::probe_adapter_info(
            &display.output,
            &crate::win_bridge::HostVddBridge,
        );
        let decision = eval_eligibility(
            s,
            c,
            display,
            &stream,
            is_rubylight_vdd,
            driver_supports_encode,
            adapter_vendor,
            app_window.is_some(),
        );
        let (backend, allow_bypass) = match decision {
            Eligibility::InDriver {
                backend,
                allow_bypass,
            } => (backend, allow_bypass),
            Eligibility::HostFallback(reason) => {
                let output = &display.output;
                tracing::debug!(
                    client = %s.launch.client.name,
                    %output,
                    reason = reason.label(),
                    "in-driver virtual display encode not selected; using host pipeline"
                );
                return None;
            }
        };
        // If an HDR stream landed on a virtual display that Windows left in SDR, let the host
        // capture path perform its standard HDR-to-10-bit-SDR fallback cleanly.
        if stream.hdr && !stream.sdr_10bit && display_hdr_enabled(&display.output) == Some(false) {
            let output = &display.output;
            tracing::info!(
                client = %s.launch.client.name,
                %output,
                "virtual display is in SDR for an HDR stream; using host pipeline for HDR fallback"
            );
            return None;
        }
        let max_au_bytes = initial_max_au_bytes(s, c, &stream);
        match VddEncoderSession::open(
            &display.output,
            &stream,
            backend,
            allow_bypass,
            wire_seq_base,
            max_au_bytes,
            c,
            &crate::win_bridge::HostVddBridge,
        ) {
            Ok(session) => {
                *s.encoder.write().unwrap() = session.encoder_name().into();
                Some(session)
            }
            Err(error) => {
                let output = &display.output;
                tracing::info!(
                    client = %s.launch.client.name,
                    %output,
                    error = %format!("{error:#}"),
                    "in-driver virtual display encode unavailable; falling back to host pipeline"
                );
                None
            }
        }
    }

    /// Runs the zero-copy in-driver AU pump loop until the stream stops or a dynamic fallback
    /// trigger hands off seamlessly to the host capture + encode loop.
    pub(in super::super) fn run_vdd_direct(
        &self,
        mut vdd_enc: VddEncoderSession,
        workers: &Workers,
        mut config: Configured,
        display: StreamDisplay,
        media: RunMedia,
    ) -> Result<VddDirectExit> {
        let SessionThread { m, h, s } = *self;
        let Workers {
            pyrowave_sender,
            webrtc_sender,
            ..
        } = workers;
        let trace_send = tracing::enabled!(target: "pacing", tracing::Level::TRACE);
        let (start, claims, mut inline_sender) = match media {
            RunMedia::Fresh(started) => {
                let Started {
                    automatic_pacing,
                    packetizer,
                    next_wire_frame,
                    claims,
                    start,
                    present_stamper,
                } = *started;
                let mut inline_sender = InlineSender::new(
                    s,
                    &config.c,
                    &None,
                    workers,
                    automatic_pacing,
                    packetizer,
                    next_wire_frame,
                    start,
                    present_stamper,
                    trace_send,
                );
                inline_sender.update_slice_blocks(usize::from(vdd_enc.slice_blocks()));
                (start, claims, inline_sender)
            }
            RunMedia::Continued {
                start,
                claims,
                inline_sender,
            } => {
                let mut inline_sender = *inline_sender;
                inline_sender.update_slice_blocks(usize::from(vdd_enc.slice_blocks()));
                (start, claims, inline_sender)
            }
        };

        let stream = s.effective_config();
        let rates = butterpollo_media_policy::reconfigure::Rates::new(
            &stream,
            config::minimum_fps_target(&config.c),
        );
        let stream_period = rates.period;
        let progress = crate::stall_watch::register(
            "session-vdd-direct",
            &s.launch.id,
            Some(crate::stall_watch::GpuProbe::start(
                &display.output,
                &s.launch.id,
            )),
        );
        progress.set_period(stream_period);

        let (adapter_vendor, gpu_adapter) = VddEncoderSession::probe_adapter_info(
            &display.output,
            &crate::win_bridge::HostVddBridge,
        );
        let mut timings = TimingsWindow::new(s, stream_period, gpu_adapter);
        let mut checks = crate::video_send::link_watch::CheckTimes::default();
        let mut recovery_packetizer = inline_sender.packetizer.clone();
        let mut fec_whole = ((usize::MAX, 0, false), 0);
        let mut fec_whole_due = Instant::now();
        let dummy_focus_req = std::sync::atomic::AtomicU8::new(0);
        let dummy_focus_state = std::sync::Mutex::default();
        let dummy_focus_warnings = butterpollo_session::session::Warnings::default();
        let disabled_focus = crate::stream_focus::Focus::start(
            &Config::default(),
            butterpollo_media_policy::encoder_focus::Context {
                codec: stream.codec,
                ten_bit: stream.ten_bit(),
                pyrowave: false,
                packed_444: false,
                d3d12: false,
                preanalysis: false,
                support: h.focus_support(stream.codec, stream.ten_bit()),
            },
            &dummy_focus_req,
            &dummy_focus_state,
            &dummy_focus_warnings,
        );

        let mut video_qos = crate::stream::qos::Tagged::default();
        let mut live_at = Instant::now() + Duration::from_millis(250);
        let mut hdr_check_due = Instant::now() + Duration::from_secs(1);
        let mut metadata_due = Instant::now();
        let mut telemetry_due = Instant::now() + Duration::from_secs(5);
        let mut encode_ms_samples: Vec<f64> = Vec::with_capacity(1024);
        let mut age_ms_samples: Vec<f64> = Vec::with_capacity(1024);
        let mut pointer_warned = false;
        let mut hdr_sdr_since: Option<Instant> = None;
        let mut fallback_reason: Option<&'static str> = None;

        while !s.stopping() && !h.stop.load(Ordering::Acquire) {
            progress.mark(crate::stall_watch::Phase::Loop);
            if let Some(sender) = inline_sender.video_sender.get() {
                sender.backlog()?;
            }

            // Fast atomic fallback checks on every pass.
            if vdd_enc.is_wedged() {
                fallback_reason = Some("driver-wedged");
                break;
            }
            if butterpollo_input_policy::couch_menu::Shared::is_open(s.couch_menu.load()) {
                fallback_reason = Some("couch-menu-overlay");
                break;
            }
            if s.frame_warp.enabled() {
                fallback_reason = Some("frame-warp");
                break;
            }
            if s.encoder_focus.load(Ordering::Relaxed) != 0 {
                fallback_reason = Some("encoder-focus");
                break;
            }
            if display.prepared.active_streams() > 1 {
                fallback_reason = Some("shared-display");
                break;
            }
            let reconfig_pending = {
                let r = s.reconfigure.lock().unwrap();
                r.requested() != r.current()
            };
            if reconfig_pending {
                fallback_reason = Some("mode-reconfigure");
                break;
            }

            let now = Instant::now();
            if now >= live_at {
                live_at = now + Duration::from_millis(250);
                let version = h.config_version.load(Ordering::Acquire);
                if version != config.config_version {
                    config.c = effective_config(h, &s.launch)?;
                    config.config_version = version;
                    if let Eligibility::HostFallback(reason) = eval_eligibility(
                        s,
                        &config.c,
                        &display,
                        &stream,
                        true,
                        true,
                        adapter_vendor,
                        false,
                    ) {
                        fallback_reason = Some(reason.label());
                        break;
                    }
                    if !butterpollo_media_policy::encoder_policy::amf_frame_cap_automatic(&config.c)
                    {
                        let cap = explicit_max_au_bytes(&config.c, &stream);
                        let _ = vdd_enc.set_max_au_bytes(cap);
                    }
                }
                let live_target = display.prepared.display_target().0;
                if live_target != display.output {
                    fallback_reason = Some("display-changed");
                    break;
                }
                timings.live_tick(
                    h,
                    s,
                    &display.prepared,
                    &display.output,
                    &stream,
                    stream_period,
                    "vdd-direct",
                    &None,
                    &disabled_focus,
                    &mut checks,
                    &inline_sender.link_watch,
                    webrtc_sender,
                );
                if stream.hdr && !stream.sdr_10bit && now >= hdr_check_due {
                    if display_hdr_enabled(&display.output) == Some(false) {
                        let since = *hdr_sdr_since.get_or_insert(now);
                        if now.saturating_duration_since(since)
                            >= butterpollo_media_policy::hdr::HDR_FALLBACK_GRACE
                        {
                            fallback_reason = Some("display-hdr-dropped");
                            break;
                        }
                        hdr_check_due = now + Duration::from_millis(500);
                    } else {
                        hdr_sdr_since = None;
                        hdr_check_due = now + Duration::from_secs(1);
                    }
                }
            }

            let Some(peer) = m.peers.lock().unwrap().get(&s.launch.id, false) else {
                if s.media_wait_start(start).elapsed() > crate::network::ping_timeout(&config.c) {
                    anyhow::bail!("client video ping timed out");
                }
                config
                    .timer
                    .until(Instant::now() + Duration::from_millis(1));
                continue;
            };
            if s.config.video_qos {
                video_qos.follow(&m.video, peer, false);
            }

            // Wire hardware cursor separation (`CAP_HARDWARE_CURSOR`) so zero-copy in-driver
            // encoding and zero-latency client-side cursor work together without double or
            // invisible cursors.
            let client_cursor_active = s.client_cursor.active();
            let want_cursor = client_cursor_active
                && butterpollo_media_policy::capture_policy::idd_hardware_cursor(&config.c);
            let cursor_sync = vdd_enc.sync_hardware_cursor(want_cursor);
            if client_cursor_active {
                let picture = (stream.width, stream.height);
                if cursor_sync.active {
                    pointer_warned = false;
                    let raw_pointer = cursor_sync.pointer.as_ref();
                    let hotspot_pos = raw_pointer.map(|p| {
                        let (x, y) = butterpollo_win_graphics::encoder::scale_cursor_hotspot(
                            p.position,
                            p.hotspot,
                            (p.width, p.height),
                            picture,
                            picture,
                        );
                        [x, y]
                    });
                    let pointer =
                        raw_pointer.map(|p| butterpollo_input_policy::client_cursor::Pointer {
                            width: p.width,
                            height: p.height,
                            hotspot: p.hotspot,
                            logic: p.logic,
                            pixels: &p.pixels,
                        });
                    if s.client_cursor.note_with_position(
                        pointer,
                        &display.output,
                        hotspot_pos,
                        picture,
                    ) {
                        let _ = m.control_wake.send(&[1]);
                    }
                } else {
                    if s.client_cursor
                        .note_with_position(None, &display.output, None, picture)
                    {
                        let _ = m.control_wake.send(&[1]);
                    }
                    if !std::mem::replace(&mut pointer_warned, true) {
                        tracing::warn!(
                            "Rubylight virtual display hardware cursor is unavailable or inactive during in-driver encode; the OS pointer stays in the video"
                        );
                    }
                }
            } else {
                pointer_warned = false;
            }

            // Forward real display HDR10 static mastering metadata periodically.
            if stream.hdr && !stream.sdr_10bit && now >= metadata_due {
                metadata_due = now + Duration::from_secs(1);
                let display_metadata =
                    butterpollo_win_graphics::vdd_encode::display_hdr_metadata(&display.output);
                let metadata = m.set_display_hdr_metadata(s, display_metadata);
                if let Err(error) = vdd_enc.set_hdr_metadata_from(stream.codec, metadata) {
                    tracing::debug!(%error, "in-driver HDR metadata update failed");
                }
            }

            // Forward reference invalidation, IDR, DVR keyframe, adaptive bitrate, and FEC frame cap.
            if let Some((first, last)) = s.invalidation.lock().unwrap().take() {
                let ok = u32::try_from(first)
                    .ok()
                    .zip(u32::try_from(last).ok())
                    .is_some_and(|(f, l)| vdd_enc.invalidate_ref_frames(f, l).is_ok());
                if !ok {
                    tracing::debug!(
                        first,
                        last,
                        "in-driver reference invalidation failed; requesting IDR"
                    );
                    s.request_recovery_keyframe();
                }
            }
            let idr = s.idr.swap(false, Ordering::AcqRel);
            let dvr_keyframe = s.dvr.take_keyframe();
            if (idr || dvr_keyframe)
                && let Err(error) = vdd_enc.request_keyframe()
            {
                tracing::debug!(%error, "in-driver keyframe request failed");
            }
            let bitrate = s.encoder_bitrate(idr);
            if let Err(error) = vdd_enc.set_bitrate(bitrate) {
                tracing::debug!(%error, bitrate, "in-driver bitrate update failed");
            }
            if butterpollo_media_policy::encoder_policy::amf_frame_cap_automatic(&config.c) {
                let mut frame_checks = Duration::ZERO;
                let cap = compute_live_max_au_bytes(
                    s,
                    &config.c,
                    peer,
                    stream_period,
                    bitrate,
                    &inline_sender.link_watch,
                    &mut recovery_packetizer,
                    &mut fec_whole,
                    &mut fec_whole_due,
                    &mut frame_checks,
                );
                checks.record(frame_checks);
                if let Err(error) = vdd_enc.set_max_au_bytes(cap) {
                    tracing::debug!(%error, cap, "in-driver max AU byte cap update failed");
                }
            }

            // Wait briefly for the driver's AU ready event, then drain all published access units.
            let _ = vdd_enc.wait_ready(8);
            let polled_at = Instant::now();
            let output = match vdd_enc.poll_encoded() {
                Ok(frames) => frames,
                Err(error) => {
                    tracing::warn!(
                        client = %s.launch.client.name,
                        error = %format!("{error:#}"),
                        "in-driver AU reader error; falling back to host pipeline"
                    );
                    fallback_reason = Some("au-read-error");
                    break;
                }
            };
            if !output.is_empty() {
                for frame in &output {
                    if !matches!(
                        frame.unit,
                        butterpollo_win_graphics::encoder::Unit::Whole
                            | butterpollo_win_graphics::encoder::Unit::Last { .. }
                    ) {
                        continue;
                    }
                    if let Some(lat) = frame.latency {
                        encode_ms_samples.push(lat.as_secs_f64() * 1000.0);
                    }
                    if let Some(pres) = frame.presentation {
                        age_ms_samples
                            .push(polled_at.saturating_duration_since(pres).as_secs_f64() * 1000.0);
                    }
                }
                let ctx = SendContext {
                    m,
                    h,
                    s,
                    c: &config.c,
                    timer: &config.timer,
                    progress: &progress,
                    prepared: &display.prepared,
                    claims: &claims,
                    pyrowave_sender,
                    webrtc_sender,
                    stream_period,
                };
                inline_sender.send_vdd_frames(&ctx, output, peer, Duration::ZERO, polled_at)?;
            }

            if polled_at >= telemetry_due {
                telemetry_due = polled_at + Duration::from_secs(5);
                let stats = vdd_enc.telemetry();
                let output_name = &display.output;
                let wire_frame = inline_sender
                    .video_sender
                    .get()
                    .and_then(|sender| sender.next_wire_frame().ok())
                    .unwrap_or_else(|| inline_sender.next_wire_frame.get());
                let (encode_mean_ms, encode_p95_ms) = summarize_ms(&mut encode_ms_samples);
                let (present_to_host_mean_ms, present_to_host_p95_ms) =
                    summarize_ms(&mut age_ms_samples);
                tracing::info!(
                    client = %s.launch.client.name,
                    output = %output_name,
                    bypass_active = stats.bypass_active,
                    bypass_frames = stats.bypass_frames,
                    copy_frames = stats.copy_frames,
                    published_total = stats.published_total,
                    dropped_total = stats.dropped_total,
                    encode_mean_ms,
                    encode_p95_ms,
                    present_to_host_mean_ms,
                    present_to_host_p95_ms,
                    applied_bitrate_kbps = stats.applied_bitrate_kbps,
                    wire_frame,
                    "vdd in-driver encode timings"
                );
            }
        }

        let stats = vdd_enc.telemetry();
        // Close the driver-side encode session before returning so WUDFHost releases the
        // swap-chain bypass slot before any host `idd-push` capture opens.
        drop(vdd_enc);

        if let Some(reason) = fallback_reason
            && !s.stopping()
            && !h.stop.load(Ordering::Acquire)
        {
            let output_name = &display.output;
            tracing::info!(
                client = %s.launch.client.name,
                output = %output_name,
                reason,
                bypass_frames = stats.bypass_frames,
                copy_frames = stats.copy_frames,
                published_total = stats.published_total,
                "transitioning from in-driver virtual display encode to host pipeline"
            );
            return Ok(VddDirectExit::Fallback(Box::new(FallbackState {
                config,
                display,
                media: RunMedia::Continued {
                    start,
                    claims,
                    inline_sender: Box::new(inline_sender),
                },
                permanent: matches!(reason, "driver-wedged" | "au-read-error"),
            })));
        }

        let output_name = &display.output;
        tracing::info!(
            client = %s.launch.client.name,
            output = %output_name,
            bypass_frames = stats.bypass_frames,
            copy_frames = stats.copy_frames,
            published_total = stats.published_total,
            dropped_total = stats.dropped_total,
            "in-driver virtual display encode stopped"
        );
        Ok(VddDirectExit::Stopped)
    }
}
