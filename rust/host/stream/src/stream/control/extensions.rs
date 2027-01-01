//! Rubylight control extension handlers: Frame Warp, USB forwarding, display capabilities,
//! stream reconfigure, rate changes, and server commands.

use super::super::*;
use super::peer::ControlPeer;
use super::socket::ControlSocket;

pub(in crate::stream) fn server_command(
    h: &Shared,
    client: &butterpollo_session::state::Client,
    payload: &[u8],
    authenticated: bool,
    command_at: &mut Option<Instant>,
) -> Option<crate::process::MenuRun> {
    // Legacy plaintext control is not proof that the sender owns the stream key.
    if !authenticated || !client.allows(1 << 20) || payload.len() != 1 {
        return None;
    }
    if h.current_app
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|app| !app.allow_client_commands)
        || command_at.is_some_and(|last| last.elapsed() < Duration::from_secs(1))
    {
        return None;
    }
    *command_at = Some(Instant::now());
    crate::process::pc_command(h, payload[0] as usize, None)
}

fn session_server_command(
    h: &Shared,
    s: &Session,
    payload: &[u8],
    authenticated: bool,
    command_at: &mut Option<Instant>,
) -> Option<crate::process::MenuRun> {
    if h.device_guests.session_guest(h, s).is_some() {
        return None;
    }
    server_command(h, &s.launch.client, payload, authenticated, command_at)
}

/// Dispatches extension control packets (server commands, Frame Warp, USB, display caps,
/// reconfigure, rate change). Returns `true` if `kind` was handled.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_extension_packet(
    h: &Shared,
    control_wake: &Arc<UdpSocket>,
    commands: &std::sync::mpsc::SyncSender<(Arc<Session>, crate::process::MenuRun)>,
    p: &mut ControlPeer,
    s: &Arc<Session>,
    kind: u16,
    payload: &[u8],
    encrypted: bool,
) -> bool {
    match kind {
        0x3000 => {
            if let Some(run) = session_server_command(h, s, payload, encrypted, &mut p.command_at)
                && let Err(e) = commands.try_send((s.clone(), run))
            {
                tracing::warn!(error=%e, "configured server command failed");
            }
        }
        // Quick Suspend (0x554B): the work runs on a worker of its own.
        rubylight_protocol::quick_suspend::QUICK_SUSPEND_MESSAGE_TYPE => {
            super::quick_suspend::request(h, control_wake, p, s, payload, encrypted);
        }
        // Frame Warp (0x5543): while offered, the host learns the game's
        // camera response and tags every frame for a client that asked;
        // the pass below sends the model, mask, tags and metas. The host runs
        // Frame Warp 2 only: an older Nightjar's version 1 request is ignored
        // and gets nothing back.
        butterpollo_media_policy::frame_warp::FRAME_WARP_REQUEST_MESSAGE_TYPE => {
            let Ok(config) = p.config(h, s) else {
                return true;
            };
            if !crate::extensions::offered(h, &config).frame_warp {
                tracing::debug!(len = payload.len(), "unoffered frame warp request");
                return true;
            }
            let was = s.frame_warp.enabled();
            let wake = control_wake.clone();
            s.frame_warp.set_wake(Arc::new(move || {
                let _ = wake.send(&[1]);
            }));
            match s.frame_warp.on_request(payload) {
                Some(enabled) => {
                    if enabled != was {
                        tracing::info!(
                            client = %s.launch.client.name,
                            enabled,
                            "frame warp"
                        );
                    }
                    let _ = control_wake.send(&[1]);
                }
                None if s.frame_warp.first_ignored() => tracing::info!(
                    client = %s.launch.client.name,
                    len = payload.len(),
                    version = payload.first().copied(),
                    "frame warp request ignored: not Frame Warp 2 (an older Nightjar?)"
                ),
                None => tracing::debug!(len = payload.len(), "invalid frame warp request"),
            }
        }
        // Motion cover (0x5559): how each picture moved, for a client that keeps its last
        // whole one moving while pictures are missing. Measured with Frame Warp's passes.
        rubylight_protocol::motion_cover::MOTION_COVER_MESSAGE_TYPE => {
            if !crate::extensions::motion_cover_stream(&s.launch) {
                tracing::debug!(len = payload.len(), "unoffered motion cover request");
                return true;
            }
            let was = s.frame_warp.cover_enabled();
            let wake = control_wake.clone();
            s.frame_warp.set_wake(Arc::new(move || {
                let _ = wake.send(&[1]);
            }));
            match s.frame_warp.on_cover_request(payload) {
                Some(enabled) if enabled != was => tracing::info!(
                    client = %s.launch.client.name,
                    enabled,
                    "motion cover"
                ),
                Some(_) => {}
                None => tracing::debug!(len = payload.len(), "invalid motion cover request"),
            }
        }
        // The registry checks the rules and queues the answer, which the pass below sends.
        rubylight_protocol::usb::USB_MESSAGE_TYPE if encrypted => {
            match rubylight_protocol::usb::UsbMessage::decode(payload) {
                Some(message) => {
                    let rules = crate::usb_forward::Rules::now(h, h.device_guests.usb_allowed(s));
                    let version = rubylight_protocol::usb::UsbMessage::version(payload);
                    h.usb
                        .on_message(&p.id, &s.launch.client, version, rules, message);
                }
                None => {
                    tracing::debug!(len = payload.len(), "invalid USB message")
                }
            }
        }
        butterpollo_media_policy::display_caps::DISPLAY_CAPS_MESSAGE_TYPE => {
            match s.record_display_caps(payload) {
                Some(update) if update.changed => {
                    tracing::info!(
                        client = %s.launch.client.name,
                        hdr = update.caps.hdr,
                        peak_nits = update.caps.max_nits().unwrap_or(0),
                        average_nits = update.caps.max_average_nits().unwrap_or(0),
                        black_decimillinits = update.caps.min_decimillinits,
                        applied = "diagnostic and HDR10+ target only; source HDR metadata retained",
                        "display caps"
                    );
                }
                Some(_) => tracing::debug!("display caps unchanged"),
                None => tracing::debug!(len = payload.len(), "invalid display caps"),
            }
        }
        // The session loop applies it once the client stops sending.
        butterpollo_media_policy::reconfigure::RECONFIGURE_MESSAGE_TYPE => {
            let outcome = {
                let mut reconfigure = s.reconfigure.lock().unwrap();
                let outcome = reconfigure.on_payload(Instant::now(), payload);
                s.rate_changes.on_reconfigure(outcome);
                outcome
            };
            tracing::debug!(?outcome, len = payload.len(), "reconfigure request");
        }
        // A bitrate applies now, without a keyframe; a rate switches
        // like a 0x5532 request and is answered once it runs.
        butterpollo_media_policy::rate_change::RATE_CHANGE_MESSAGE_TYPE => {
            handle_rate_change(h, p, s, payload);
        }
        // A foldable shows its other screen (0x555E). Only a stream that negotiated it takes
        // one; the display's worker carries it out and the pass below sends the answer.
        butterpollo_media_policy::screen_change::SCREEN_CHANGE_MESSAGE_TYPE => {
            if !encrypted || !s.screen_changes.on_payload(Instant::now(), payload) {
                tracing::debug!(len = payload.len(), "unexpected screen change request");
            }
        }
        // Stream DVR (0x554A): the worker answers through the pass below.
        rubylight_protocol::stream_dvr::DVR_STATE_MESSAGE_TYPE => {
            crate::stream::dvr::handle_control(h, control_wake, s, payload, encrypted);
        }
        // Couch Party Audio (0x554C): mix controls, per-guest overrides, and PC speaker mirror.
        rubylight_protocol::party_audio::PARTY_AUDIO_CONTROL_MESSAGE_TYPE => {
            crate::stream::party_audio::handle_control(h, control_wake, p, s, payload, encrypted);
        }
        _ => return false,
    }
    true
}

fn handle_rate_change(h: &Shared, p: &mut ControlPeer, s: &Arc<Session>, payload: &[u8]) {
    use butterpollo_media_policy::rate_change;
    if !matches!(rate_change::launch_choice(&s.launch.options), Ok(true)) {
        tracing::debug!("rate change not offered");
        return;
    }
    let Some(request) = rate_change::RateChangeRequest::decode(payload) else {
        tracing::warn!(len = payload.len(), "invalid rate change request");
        return;
    };
    let config = p.config(h, s);
    let own_kbps = request.is_query().then(|| s.own_bitrate());
    let mut reconfigure = s.reconfigure.lock().unwrap();
    let requested = reconfigure.requested();
    let current = reconfigure.current().fps_millihz;
    // In the client's unit, as its request is: the bitrate its
    // user set, where the launch carried one.
    let bitrate_kbps = s
        .rate_changes
        .client_bitrate_kbps(s.bitrate.load(Ordering::Acquire), &s.config);
    let mut decision = match config {
        Ok(config) => {
            let enabled = true;
            let mb_rate = h
                .encoder_mb_rates
                .get(usize::from(s.config.codec))
                .map_or(0, |rate| rate.load(Ordering::Acquire));
            let stream = rate_change::Stream {
                bitrate_kbps,
                launched: &s.config,
                fps_millihz: current,
                requested,
                fps_ceiling_millihz: rate_change::fps_ceiling_millihz(
                    mb_rate,
                    (requested.width, requested.height),
                    config.max_stream_resolution(),
                    current,
                    s.config.fps_millihz(),
                ),
                fps_refusal: butterpollo_media_policy::reconfigure::refusal(&s.config, enabled)
                    .map(|_| rate_change::refusal_reason(enabled)),
            };
            rate_change::decide(&request, &stream, &config)
        }
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), serial = request.serial, "rate change refused: the device's configuration did not load");
            rate_change::refuse(&request, bitrate_kbps, current, rate_change::Reason::Other)
        }
    };
    if let Some(own) = own_kbps {
        // Never below what it runs at, should a cut have ended in between.
        decision.result.own_kbps = s
            .rate_changes
            .client_bitrate_kbps(own, &s.config)
            .max(bitrate_kbps);
    }
    s.rate_changes
        .record(&decision, &mut reconfigure, Instant::now());
    drop(reconfigure);
    // Set before the answer goes out, later in this loop.
    if let Some(encoder_kbps) = decision.bitrate_kbps {
        // Asked and applied in the client's unit: the encoder's
        // share of it is no cap.
        let reason =
            butterpollo_media_policy::stream_policy::runtime_bitrate_cap_reason(s.config.codec);
        butterpollo_media_policy::stream_policy::report_bitrate(
            &s.launch.warnings,
            request.bitrate_kbps,
            decision.result.bitrate_kbps,
            &reason,
        );
        s.set_client_bitrate(encoder_kbps);
    }
    let result = decision.result;
    if request.is_query() {
        tracing::debug!(
            client = %s.launch.client.name,
            serial = request.serial,
            bitrate_kbps = result.bitrate_kbps,
            own_kbps = result.own_kbps,
            fps_millihz = result.fps_millihz,
            "rate query"
        );
    } else {
        tracing::info!(
            client = %s.launch.client.name,
            serial = request.serial,
            bitrate_kbps = request.bitrate_kbps,
            fps_millihz = request.fps_millihz,
            applied_kbps = result.bitrate_kbps,
            encoder_kbps = ?decision.bitrate_kbps,
            switch_to = ?decision.switch_to.map(|mode| mode.to_string()),
            bitrate = ?result.bitrate,
            fps = ?result.fps,
            "rate change"
        );
    }
}

/// Sends queued Frame Warp updates, rate-change answers, and USB forwarding messages for
/// `peer_id`.
pub(super) fn send_extension_updates(
    h: &Shared,
    control_wake: &Arc<UdpSocket>,
    host: &mut Host<ControlSocket>,
    peer_id: PeerID,
    p: &mut ControlPeer,
    s: &Arc<Session>,
) {
    // Frame Warp for a client that asked (0x5543): the model and the HUD
    // mask reliably, then the frames' tags unreliably, as each tags
    // message repeats the three frames before it, and each frame's meta
    // (0x5549) unreliably after its tags. Nothing here waits for the host.
    if s.frame_warp.measures() {
        let outgoing = s.frame_warp.take_outgoing();
        let reliable = [
            outgoing.model.map(|model| {
                (
                    butterpollo_media_policy::frame_warp::FRAME_WARP_MODEL_MESSAGE_TYPE,
                    model.to_vec(),
                )
            }),
            outgoing.mask.map(|mask| {
                (
                    butterpollo_media_policy::frame_warp::FRAME_WARP_MASK_MESSAGE_TYPE,
                    mask,
                )
            }),
        ];
        for (kind, payload) in reliable.into_iter().flatten() {
            if let Ok(message) = p.encrypt(s, kind, &payload) {
                let _ = host
                    .peer_mut(peer_id)
                    .send(0, &Packet::new(message, PacketKind::Reliable));
            }
        }
        for tags in outgoing.tags {
            if let Ok(message) = p.encrypt(
                s,
                butterpollo_media_policy::frame_warp::FRAME_WARP_TAGS_MESSAGE_TYPE,
                &tags,
            ) {
                let _ = host.peer_mut(peer_id).send(
                    0,
                    &Packet::new(message, PacketKind::AlwaysUnreliable { sequenced: false }),
                );
            }
        }
        for meta in outgoing.metas {
            if let Ok(message) = p.encrypt(
                s,
                butterpollo_media_policy::frame_warp::FRAME_WARP_V2_META_MESSAGE_TYPE,
                &meta,
            ) {
                let _ = host.peer_mut(peer_id).send(
                    0,
                    &Packet::new(message, PacketKind::AlwaysUnreliable { sequenced: false }),
                );
            }
        }
        // Motion cover for a client that asked (0x5559): each message repeats the moves of
        // the pictures before it.
        for moves in outgoing.covers {
            if let Ok(message) = p.encrypt(
                s,
                rubylight_protocol::motion_cover::MOTION_COVER_MESSAGE_TYPE,
                &moves,
            ) {
                let _ = host.peer_mut(peer_id).send(
                    0,
                    &Packet::new(message, PacketKind::AlwaysUnreliable { sequenced: false }),
                );
            }
        }
    }
    // Stream DVR state and clip results (0x554A), reliable and in order.
    crate::stream::dvr::send_outgoing(host, peer_id, p, s);
    // Couch Party Audio state syncs (0x554C), reliable and only to opted-in peers.
    crate::stream::party_audio::send_outgoing(h, control_wake, host, peer_id, p, s);
    // Rate change answers (0x553C), reliable and in order.
    if s.rate_changes.queued() {
        while let Some(result) = s.rate_changes.take() {
            match p.encrypt(
                s,
                butterpollo_media_policy::rate_change::RATE_CHANGE_MESSAGE_TYPE,
                &result.encode(),
            ) {
                Ok(message) => {
                    if let Err(e) = host
                        .peer_mut(peer_id)
                        .send(0, &Packet::new(message, PacketKind::Reliable))
                    {
                        tracing::warn!(error = %e, serial = result.serial, "rate change answer not sent");
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), serial = result.serial, "rate change answer not encrypted");
                }
            }
        }
    }
    // Screen change answers (0x555E), reliable and in order.
    if s.screen_changes.queued() {
        while let Some(result) = s.screen_changes.take() {
            tracing::info!(client = %s.launch.client.name, ?result, "screen change");
            let sent = p
                .encrypt(
                    s,
                    butterpollo_media_policy::screen_change::SCREEN_CHANGE_MESSAGE_TYPE,
                    &result.encode(),
                )
                .and_then(|message| {
                    host.peer_mut(peer_id)
                        .send(0, &Packet::new(message, PacketKind::Reliable))
                        .map_err(|e| anyhow::anyhow!("{e}"))
                });
            if let Err(e) = sent {
                tracing::warn!(error = %format!("{e:#}"), sequence = result.sequence, "screen change answer not sent");
            }
        }
    }
    // USB forwarding's answers and detaches (0x553A), reliable and in order.
    if h.usb.queued() {
        for usb in h.usb.take(&p.id, Instant::now()) {
            let sent = usb
                .encode()
                .context("the USB message does not encode")
                .and_then(|payload| {
                    p.encrypt(s, rubylight_protocol::usb::USB_MESSAGE_TYPE, &payload)
                })
                .and_then(|message| {
                    host.peer_mut(peer_id)
                        .send(0, &Packet::new(message, PacketKind::Reliable))
                        .map_err(|e| anyhow::anyhow!("{e}"))
                });
            if let Err(e) = sent {
                tracing::warn!(error = %format!("{e:#}"), ?usb, "USB message not sent");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_commands_are_refused_for_guest_sessions() {
        use crate::state::test_support::Fixture;
        use butterpollo_media_policy::rtsp::Negotiated;
        use butterpollo_session::{multiclient::LAUNCH_OPTION, session::Role};
        use serde_json::json;

        let f = Fixture::new();
        let client = f.client(u32::MAX);
        f.host.config.write().unwrap().values.insert(
            "server_cmd".into(),
            json!([{"name": "First", "cmd": "echo first"}]).to_string(),
        );

        let owner = f.session(client.clone(), Role::Stream);
        let mut at = None;
        let run = session_server_command(&f.host, &owner, &[0], true, &mut at);
        assert_eq!(run.map(|r| r.cmd), Some("echo first".into()));
        assert!(at.is_some());

        let monitor = f.session(client.clone(), Role::RemoteMonitor);
        let _other = f.guest_stream(client.clone().second_screen());
        assert!(session_server_command(&f.host, &monitor, &[0], true, &mut None).is_none());
        let mut guest_launch = f.launch(client, Role::Stream);
        guest_launch
            .options
            .insert(LAUNCH_OPTION.into(), "1".into());
        let guest = Session::new(guest_launch, Negotiated::default());
        let mut guest_at = None;
        assert_eq!(
            session_server_command(&f.host, &guest, &[0], true, &mut guest_at),
            None
        );
        assert!(guest_at.is_none());
    }

    /// A careful start lowers the stream without a word. A device that asks hears what it runs at
    /// and the stream's own bitrate, which a maximum set in the console is part of.
    #[test]
    fn the_answer_to_the_bitrate_question_names_the_streams_own_beside_a_careful_start() {
        use crate::state::test_support::Fixture;
        use butterpollo_media_policy::{
            rate_change::{LAUNCH_PARAMETER, RateChangeRequest},
            rtsp::Negotiated,
            stream_policy,
        };
        use butterpollo_session::session::Role;

        for (maximum, own) in [(0, 28_000), (20_000, 20_000)] {
            let f = Fixture::new();
            if maximum > 0 {
                (f.host.config.write().unwrap().values)
                    .insert("max_bitrate".into(), maximum.to_string());
            }
            let config = f.host.config.read().unwrap().clone();
            let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
            launch.options.insert(LAUNCH_PARAMETER.into(), "1".into());
            let mut stream = Negotiated {
                width: 1920,
                height: 1080,
                fps: 60,
                codec: 1,
                configured_bitrate_kbps: 28_000,
                ..Default::default()
            };
            stream.bitrate_kbps = stream_policy::runtime_encoder_kbps(&stream, 28_000, &config);
            let s = Session::new(launch, stream);
            s.configure_link_rate(true, maximum);
            let mut peer = ControlPeer::new(
                &f.host,
                &s.launch,
                PeerID(0),
                Some(s.clone()),
                &ControlSeqMemory::default(),
            );
            let mut ask = |request: RateChangeRequest| {
                handle_rate_change(&f.host, &mut peer, &s, &request.encode());
                s.rate_changes.take().expect("an answer")
            };
            let before = ask(RateChangeRequest::query(1));
            assert_eq!(before.own_kbps, own);
            assert_eq!(before.bitrate_kbps, own);

            s.start_measured(14_000);
            let started = ask(RateChangeRequest::query(2));
            assert!(started.bitrate_kbps < own, "{started:?}");
            assert_eq!(started.own_kbps, own);

            // The controller's own steps are the session's tests.
            let live = s.bitrate.load(Ordering::Acquire);
            s.bitrate.store(live + 1_000, Ordering::Release);
            let climbed = ask(RateChangeRequest::query(3));
            assert!(climbed.bitrate_kbps > started.bitrate_kbps);
            assert_eq!(climbed.own_kbps, own);

            // Only the question names it.
            let set = ask(RateChangeRequest {
                serial: 4,
                bitrate_kbps: 10_000,
                fps_millihz: 0,
            });
            assert_eq!((set.bitrate_kbps, set.own_kbps), (10_000, 0));
            let after = ask(RateChangeRequest::query(5));
            assert_eq!((after.bitrate_kbps, after.own_kbps), (10_000, 10_000));
        }
    }

    /// The host codes a 4K display at 1080p: the encoder has the rate for that picture, and the
    /// display's size held it at 60 fps.
    #[test]
    fn a_resolution_cap_leaves_the_encoder_the_rate_of_the_smaller_picture() {
        use crate::state::test_support::Fixture;
        use butterpollo_media_policy::{
            display_policy::MAX_STREAM_RESOLUTION,
            rate_change::{LAUNCH_PARAMETER, RateChangeRequest},
            reconfigure::Mode,
            rtsp::Negotiated,
        };
        use butterpollo_session::session::Role;

        for (cap, fps_millihz) in [("1920x1080", 120_000), ("native", 60_000)] {
            let f = Fixture::new();
            // 4K at exactly 60 fps, which is 1080p at more than 120.
            f.host.encoder_mb_rates[1].store(240 * 135 * 60, Ordering::Release);
            (f.host.config.write().unwrap().values)
                .insert(MAX_STREAM_RESOLUTION.into(), cap.into());
            let mut launch = f.launch(f.client(u32::MAX), Role::Stream);
            launch.options.insert(LAUNCH_PARAMETER.into(), "1".into());
            let session = Session::new(
                launch,
                Negotiated {
                    width: 1920,
                    height: 1080,
                    display_width: 3840,
                    display_height: 2160,
                    fps: 60,
                    codec: 1,
                    ..Default::default()
                },
            );
            let mut peer = ControlPeer::new(
                &f.host,
                &session.launch,
                PeerID(0),
                Some(session.clone()),
                &ControlSeqMemory::default(),
            );
            let request = RateChangeRequest {
                serial: 1,
                bitrate_kbps: 0,
                fps_millihz: 120_000,
            };
            handle_rate_change(&f.host, &mut peer, &session, &request.encode());
            let queued = session.reconfigure.lock().unwrap().requested();
            assert_eq!(
                queued,
                Mode {
                    width: 3840,
                    height: 2160,
                    fps_millihz
                },
                "{cap}"
            );
        }
    }
}
