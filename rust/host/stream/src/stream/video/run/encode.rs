//! Per-frame encoder preparation (luminance, overlay, HDR metadata, invalidation, client
//! cursor, focus), submission, and encode-failure handling for the video session loop.

use super::super::*;
use super::inline_send::InlineSender;
use super::rebuild::{apply_frame_cap, rollback_mode_switch};
use super::timings::{TimingsWindow, emit_claim_trace};
use crate::stream::capture::Consumer;
use crate::stream::capture_worker::CursorPolicy;

/// Result of submitting one captured picture to the active encoder.
pub(super) enum EncodeStep {
    Encoded {
        output: Vec<butterpollo_win_graphics::encoder::Encoded>,
        begin: Instant,
        fresh: bool,
        recovering: bool,
        presented_captured: Instant,
        last_submitted: Option<Instant>,
    },
    /// Recoverable error handled (device loss, mode rollback, or rebuild scheduled).
    Continue,
}

/// Keeps `s.output` and `timings`'s display name aligned with the live capture source,
/// including guest streams following an owner monitor switch.
pub(super) fn sync_stream_output(
    s: &Session,
    prepared: &crate::display_session::Ready,
    latest: &Source,
    output: &mut String,
) {
    let live = if s.launch.guest().is_some() {
        let live = latest.output();
        if *output != live {
            *output = live.clone();
        }
        live
    } else {
        let display_target = prepared.display_target().0;
        if *output != display_target {
            *output = display_target;
        }
        prepared.output()
    };
    if s.output.read().unwrap().as_str() != live {
        *s.output.write().unwrap() = live;
    }
}

/// Computes this stream's desired capture cursor policy (`idd_hardware_cursor` separation
/// and `wgc_cursor_capture` compositing) from its live client-cursor (`0x5540`), Frame Warp
/// (`0x5543`), and config state (`#262` / `#216`).
pub(super) fn desired_cursor_policy(s: &Session, config: &Config) -> CursorPolicy {
    let client_cursor_active = s.client_cursor.active();
    let frame_warp_active = s.frame_warp.enabled();
    let idd_hardware_cursor =
        butterpollo_media_policy::capture_policy::idd_hardware_cursor_for_stream(
            config::idd_hardware_cursor(config),
            client_cursor_active,
            frame_warp_active,
        );
    // Trackpad mode (`client_cursor == false`) must keep the OS cursor composited in WGC
    // even if `wgc_cursor_capture = false`, unless Nucleus explicitly owns cursor hiding.
    let wgc_cursor_capture =
        (!client_cursor_active && s.launch.nucleus.is_none()) || config::wgc_cursor_capture(config);
    CursorPolicy {
        idd_hardware_cursor,
        wgc_cursor_capture,
    }
}

/// Pushes any transition in this stream's desired cursor policy to the shared capture source.
pub(super) fn sync_cursor_policy(
    latest: &Source,
    consumer: &Arc<Consumer>,
    s: &Session,
    config: &Config,
    last_policy: &mut Option<CursorPolicy>,
) {
    let desired = desired_cursor_policy(s, config);
    if *last_policy != Some(desired) {
        latest.update_cursor_policy(consumer, desired);
        *last_policy = Some(desired);
    }
}

/// Configures per-frame encoder state and encodes `image`.
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_frame(
    thread: &SessionThread<'_>,
    c: &Config,
    runtime_config: &Config,
    prepared: &Arc<crate::display_session::Ready>,
    progress: &crate::stall_watch::Progress,
    latest: &Source,
    capture_wake: &Arc<Consumer>,
    last_cursor_policy: &mut Option<CursorPolicy>,
    active: &mut Encoder,
    stream: &mut butterpollo_media_policy::rtsp::Negotiated,
    resolution_cap: Option<(u32, u32)>,
    switching: &mut Option<(butterpollo_media_policy::reconfigure::Mode, Instant)>,
    rebuild_encoder: &mut bool,
    applied_luminance: &mut Option<(f32, f32)>,
    metadata_due: &mut Instant,
    confirm_keyframe: &mut Option<Instant>,
    menu: &mut crate::couch_menu::VideoOverlay,
    enhancer: &crate::nvidia_enhance::Enhancer,
    focus: &mut crate::stream_focus::Focus,
    focus_verify: Option<u32>,
    pointer_left_out: &mut bool,
    pointer_warned: &mut bool,
    backend: &str,
    inline_sender: &InlineSender,
    recovery: &mut EncoderRecovery,
    counted_failures: &mut CountedFailures,
    recovery_packetizer: &mut VideoPacketizer,
    fec_whole: &mut ((usize, usize, bool), usize),
    fec_whole_due: &mut Instant,
    checks: &mut crate::video_send::link_watch::CheckTimes,
    mut frame_checks: Duration,
    timings: &mut TimingsWindow,
    admission_trace: &mut Option<AdmissionTrace>,
    trace_attempt: &mut u64,
    trace_send: bool,
    start: Instant,
    first_seen: Option<(usize, Instant, Option<Duration>, Option<Instant>)>,
    raw_image: &Arc<GpuImage>,
    image: &Arc<GpuImage>,
    last_image: &Option<std::sync::Weak<GpuImage>>,
    pacing: &capture::PacingSnapshot,
    admission_recovering: bool,
    encoding: usize,
    sending: usize,
    encoding_limit: usize,
    rebuilt: bool,
    peer: SocketAddr,
    period: Duration,
) -> Result<EncodeStep> {
    let SessionThread { m, s, .. } = *thread;
    // RTX HDR uses its own SDR white and scale; otherwise follow Windows' SDR brightness for HDR
    // and an HDR desktop (FP16, or PQ that an SDR stream tone-maps). Keep whole-frame
    // `sdrWhiteScale` steady on `image.gpu.sdr_white_nits()` rather than overriding it from a
    // transient pointer snapshot, since `sdrWhiteScale` also scales SDR-of-FP16 desktops and
    // the Couch Menu overlay and would flash when the cursor hides or shows.
    let wanted_luminance = enhancer.luminance().or_else(|| {
        (stream.hdr || image.pixel != butterpollo_win_graphics::capture::Pixel::Bgra8)
            .then(|| (image.gpu.sdr_white_nits(), 1.0))
    });
    if let Some((white, scale)) = wanted_luminance
        && (rebuilt || *applied_luminance != Some((white, scale)))
    {
        active.set_luminance(white, scale);
        *applied_luminance = Some((white, scale));
    }
    if menu.dirty || (rebuilt && menu.has_overlay()) {
        active.set_overlay(menu.for_encoder([stream.width, stream.height]));
    }
    // Frames of a stream that left slice delivery return whole.
    inline_sender.delivery.sync(&s.stats);
    if inline_sender.delivery.joins() {
        active.join_slices();
    }
    if rebuilt {
        active.set_next_frame(match inline_sender.video_sender.get() {
            Some(sender) => sender.next_wire_frame()?,
            None => inline_sender.next_wire_frame.get(),
        });
    }
    let begin = Instant::now();
    let fresh = last_image
        .as_ref()
        .is_none_or(|previous| !std::ptr::eq(previous.as_ptr(), Arc::as_ptr(raw_image)));
    if let Some(admission) = admission_trace.as_mut() {
        emit_claim_trace(
            admission,
            trace_attempt,
            start,
            first_seen,
            raw_image,
            image,
            begin,
            pacing.picture_interval,
            latest,
            recovery,
            s,
            fresh,
            admission_recovering,
            encoding,
            sending,
            encoding_limit,
            rebuilt,
        );
    }
    timings.record_claim_age(fresh, image, begin);
    if rebuilt || Instant::now() >= *metadata_due {
        let checks_started = Instant::now();
        let mut display_metadata = image.gpu.hdr_metadata();
        if let Some(peak) = enhancer.hdr_peak(runtime_config) {
            // RTX HDR generated this picture at its own peak; the
            // SDR monitor's peak does not describe it.
            display_metadata = display_metadata.generated(peak);
        }
        frame_checks += checks_started.elapsed();
        let metadata = m.set_display_hdr_metadata(s, display_metadata);
        active.set_hdr_metadata(metadata);
        // A receiver's report (0x5531) arrives after the stream starts.
        active.set_hdr_target(s.hdr_target_nits());
        *metadata_due = Instant::now() + Duration::from_secs(1);
    }
    let invalidation = s.invalidation.lock().unwrap().take();
    if let Some((first, last)) = invalidation {
        if !active.invalidate_ref_frames(first, last) {
            s.request_recovery_keyframe();
        } else if active.needs_recovery_confirmation() {
            // A decoder that cannot follow the long-term
            // reference stays frozen, and Moonlight does not
            // ask again: a keyframe a second later bounds that.
            confirm_keyframe.get_or_insert(Instant::now() + RFI_CONFIRM_KEYFRAME);
        }
    }
    if confirm_keyframe.is_some_and(|at| Instant::now() >= at) {
        s.request_confirming_keyframe();
    }
    let idr = s.idr.swap(false, Ordering::AcqRel);
    if idr {
        *confirm_keyframe = None;
    }
    let recovering = idr || invalidation.is_some();
    // Stream DVR's keyframe is the host's own: no recovery, nothing skipped or re-sent.
    // Taken either way: a recovery keyframe also serves Stream DVR.
    let dvr_keyframe = s.dvr.take_keyframe();
    let keyframe = idr || dvr_keyframe;
    // A client-chosen FEC share moves the encoder's part of the
    // budget at a fence (an IDR or a new encoder) or after a
    // statistical FEC report; a new rate needs no keyframe.
    let bitrate = s.encoder_bitrate(idr || rebuilt);
    apply_frame_cap(
        s,
        c,
        active,
        peer,
        period,
        bitrate,
        &inline_sender.link_watch,
        recovery_packetizer,
        fec_whole,
        fec_whole_due,
        &mut frame_checks,
    );
    checks.record(frame_checks);
    // The device draws the pointer: Desktop Duplication and cursor-separated `idd-push`
    // supply the pointer apart from the desktop; otherwise DWM already composited the OS
    // pointer into the video, so the pointer stays in the video and the device hides its own.
    let leave_pointer_out = s.client_cursor.active()
        && {
            let separated = can_leave_pointer_out(backend, image.cursor_separated());
            let raw_pointer = image.pointer().filter(|_| separated);
            let picture = if image.width > 0 && image.height > 0 {
                (stream.width, stream.height)
            } else {
                (0, 0)
            };
            let hotspot_pos = raw_pointer.as_ref().map(|p| {
                let (x, y) = butterpollo_win_graphics::encoder::scale_cursor_hotspot(
                    p.position,
                    p.hotspot,
                    (p.width, p.height),
                    (image.width, image.height),
                    picture,
                );
                [x, y]
            });
            let pointer = raw_pointer.map(|p| butterpollo_input_policy::client_cursor::Pointer {
                width: p.width,
                height: p.height,
                hotspot: p.hotspot,
                logic: p.logic,
                pixels: p.pixels,
            });
            // A cursor state session also hears whether the pointer was separated: while it
            // is not, the cursor is in the video and its state comes from Windows. Reused frames
            // (`!fresh`) pass `None` so re-encoding a pre-input image cannot mark cursor motion
            // fresh and trigger a backwards warp.
            if s.client_cursor.note_frame(
                pointer,
                &image.gpu.display.display_name,
                hotspot_pos,
                picture,
                separated,
                fresh.then_some(raw_image.acquired),
            ) {
                let _ = m.control_wake.send(&[1]);
            }
            if separated {
                *pointer_warned = false;
            } else if !std::mem::replace(pointer_warned, true) {
                if backend == "idd-push" {
                    tracing::warn!(
                        capture = backend,
                        "the Rubylight virtual display hardware cursor is unavailable or inactive; the OS pointer stays in the video"
                    );
                } else {
                    tracing::warn!(
                        capture = backend,
                        "the device-drawn cursor needs Desktop Duplication or Rubylight virtual display hardware cursor capture; the pointer stays in the video"
                    );
                }
            }
            separated
        };
    let pointer_toggled = leave_pointer_out != *pointer_left_out;
    *pointer_left_out = leave_pointer_out;
    sync_cursor_policy(latest, capture_wake, s, runtime_config, last_cursor_policy);
    // A repeat with a new panel, or with the pointer put in or left out, is a new picture;
    // conversely, a cursor-only static-desktop capture (`!desktop_updated`) whose pointer is
    // left out of the video is identical to the previous encoded picture.
    active.set_repeat(is_repeat_picture(
        fresh,
        raw_image.desktop_updated,
        leave_pointer_out,
        pointer_toggled,
        menu.dirty,
    ));
    menu.dirty = false;
    // A map that failed on a frame turned focus off in
    // the encoder; keep it off for the stream, loudly.
    if let Some(error) = active.take_focus_failure() {
        focus.failed(&error, &s.encoder_focus_state, &s.launch.warnings);
    }
    focus.update(&s.encoder_focus, &s.encoder_focus_state, &s.launch.warnings);
    let wanted = focus.settings(|| {
        butterpollo_win_graphics::encoder::focus_cursor(image, (stream.width, stream.height))
    });
    if let Err(error) = focus.apply(wanted, |settings| {
        active.set_focus_verify(focus_verify);
        active.set_focus(settings)
    }) {
        focus.failed(&error, &s.encoder_focus_state, &s.launch.warnings);
        active.set_focus(None)?;
    }
    let mut modified_image = None;
    let presented_image = if !fresh || leave_pointer_out {
        let copy = modified_image
            .insert(image.clone_for_encode((!fresh).then(Instant::now), !leave_pointer_out));
        &*copy
    } else {
        image.as_ref()
    };
    progress.mark(crate::stall_watch::Phase::Encode);
    let encode_trace_started = trace_send.then(Instant::now);
    let encoded = (|| -> Result<Vec<butterpollo_win_graphics::encoder::Encoded>> {
        #[cfg(debug_assertions)]
        crate::soak_fault::check("encoder failure")?;
        #[cfg(debug_assertions)]
        crate::soak_fault::check("DXGI_ERROR_DEVICE_REMOVED")?;
        active.encode_gpu(presented_image, keyframe, bitrate)
    })();
    if let Some(at) = encode_trace_started {
        tracing::trace!(
            target: "pacing",
            stream_id = %s.launch.id,
            attempt = *trace_attempt,
            host_acquired = ?image.acquired,
            submitted_presentation = ?presented_image.captured,
            encode_call_us = at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
            submitted = active
                .last_submitted()
                .filter(|submitted| *submitted >= at)
                .map_or(0, |submitted| submitted.saturating_duration_since(start).as_micros() as u64),
            outputs = encoded.as_ref().map_or(0, Vec::len),
            ok = encoded.is_ok(),
            idr,
            fresh,
            "encode returned"
        );
    }
    match encoded {
        Ok(output) => Ok(EncodeStep::Encoded {
            output: recovery.output(output, Instant::now)?,
            begin,
            fresh,
            recovering,
            presented_captured: presented_image.captured,
            last_submitted: active.last_submitted(),
        }),
        Err(error) => {
            if let Some(loss) = active
                .device_removed()
                .or_else(|| DeviceLost::d3d11(&image.gpu.device))
                .or_else(|| DeviceLost::from_error(&error))
            {
                recovery.device_loss = Some(loss);
                recovery.record_failure(Instant::now());
                counted_failures.device_loss(recovery.failure_epoch);
                return Ok(EncodeStep::Continue);
            }
            // The first frame at a size the client asked for failed:
            // go back to the mode the stream had, as when the encoder
            // cannot be created at it.
            if let Some((from, _)) = switching.take() {
                rollback_mode_switch(
                    thread,
                    c,
                    prepared,
                    stream,
                    resolution_cap,
                    from,
                    &error,
                    "reconfigure refused: the encoder failed at this mode; keeping the previous one",
                );
                *rebuild_encoder = true;
                return Ok(EncodeStep::Continue);
            }
            // A stalled or reset GPU costs these frames and a
            // keyframe; the rebuild requests it. Only failures
            // that keep coming end the session.
            let since = recovery.record_failure(Instant::now());
            if since.elapsed() >= ENCODER_RECOVERY {
                return Err(error.context(EncoderFailure("the encoder kept failing")));
            }
            s.launch.warnings.set("encoder_recovery", format!("Encoding failed ({error:#}); recreating the same encoder while the picture freezes. Lower game GPU load or update the graphics driver if this repeats."));
            active.log_stall();
            *rebuild_encoder = true;
            Ok(EncodeStep::Continue)
        }
    }
}

/// Whether `encode_frame` may omit the pointer from the encoded video and hand its shape to
/// the client-drawn cursor. Only Desktop Duplication and `idd-push` frames whose virtual
/// display driver actively separated the OS cursor qualify; any other frame already has the
/// OS cursor composited by DWM.
fn can_leave_pointer_out(backend: &str, cursor_separated: bool) -> bool {
    backend == "ddx" || (backend == "idd-push" && cursor_separated)
}

/// Whether the picture going to the encoder carries the same pixels as the previous frame so
/// the encoder's repeat cache can skip GPU colour conversion.
const fn is_repeat_picture(
    fresh: bool,
    desktop_updated: bool,
    leave_pointer_out: bool,
    pointer_toggled: bool,
    menu_dirty: bool,
) -> bool {
    let unchanged_cursor_only = !desktop_updated && leave_pointer_out;
    (!fresh || unchanged_cursor_only) && !menu_dirty && !pointer_toggled
}

#[cfg(test)]
mod tests {
    use super::{can_leave_pointer_out, is_repeat_picture};

    #[test]
    fn leave_pointer_out_requires_ddx_or_active_idd_push_separation() {
        assert!(can_leave_pointer_out("ddx", true));
        assert!(can_leave_pointer_out("ddx", false));
        assert!(can_leave_pointer_out("idd-push", true));
        // Critical safety invariant: if `rubylight-vdisplay` lacks `CAP_HARDWARE_CURSOR` or
        // setup failed/deactivated, `idd-push` keeps the OS cursor in video.
        assert!(!can_leave_pointer_out("idd-push", false));
        assert!(!can_leave_pointer_out("wgc", true));
        assert!(!can_leave_pointer_out("wgc", false));
        assert!(!can_leave_pointer_out("amd", true));
    }

    #[test]
    fn static_desktop_cursor_update_is_repeat_only_when_pointer_is_left_out() {
        // Cursor-only update with client-drawn cursor active: video pixels did not change.
        assert!(is_repeat_picture(true, false, true, false, false));
        // Cursor-only update with host-drawn cursor: cursor moved in video, must re-convert.
        assert!(!is_repeat_picture(true, false, false, false, false));
        // Real desktop update: must re-convert even when pointer is left out.
        assert!(!is_repeat_picture(true, true, true, false, false));
        // Toggling client cursor or updating Couch Menu always forces a fresh picture.
        assert!(!is_repeat_picture(true, false, true, true, false));
        assert!(!is_repeat_picture(true, false, true, false, true));
    }
}
