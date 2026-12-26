//! Fake-driver tests for bitrates a codec has no level for, for refused
//! changes, and for a device that is lost during or right after one.

use super::*;
use crate::device_loss::DeviceLost;
use butterpollo_media_policy::RecordedWarnings;
use reconfigure::LimitNotice;
use std::sync::atomic::{AtomicBool, Ordering};

/// DXGI_ERROR_DRIVER_INTERNAL_ERROR.
const LOSS: DeviceLost = DeviceLost(0x887A_0020_u32 as i32);

fn hevc_hdr(bitrate_kbps: u32) -> Negotiated {
    Negotiated {
        codec: 1,
        hdr: true,
        bitrate_kbps,
        ..Default::default()
    }
}
/// The session learns of the removal as from `GetDeviceRemovedReason`.
fn watched(mut session: Session) -> Session {
    session.watch_device(Box::new(|| state(|d| d.removed).then_some(LOSS)));
    session
}
fn lost<T>(result: Result<T>) {
    let error = result.err().expect("the loss is reported");
    assert_eq!(DeviceLost::from_error(&error), Some(LOSS), "{error:#}");
}
/// Closing is quick, and all the driver is asked after the loss is to let go
/// of the inputs and the session.
fn assert_closes_without_new_work(mut session: Session) {
    let started = Instant::now();
    assert!(session.close());
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "closing took {:?}",
        started.elapsed()
    );
    drop(session);
    state(|d| {
        assert_eq!(d.after_removal.last(), Some(&"destroy session"));
        for call in &d.after_removal {
            assert!(
                [
                    "unmap input",
                    "unregister input",
                    "destroy output",
                    "destroy session"
                ]
                .contains(call),
                "{call} on a removed device: {:?}",
                d.after_removal
            );
        }
    });
}

#[test]
fn no_rate_above_the_codecs_highest_level_reaches_the_driver() -> Result<()> {
    for (codec, ten_bit, level, limit) in [
        (1, true, Some(186), 800_000),
        (1, false, Some(183), 480_000),
        // No usable answer: the codec's highest level.
        (1, true, None, 800_000),
        (0, false, Some(62), 1_000_000),
        (0, false, Some(52), 300_000),
        (2, true, Some(23), 1_600_000),
        (2, true, Some(19), 800_000),
    ] {
        for settings in ["", "nvenc_rate_control = vbr\n"] {
            reset();
            state(|d| d.level_max = level);
            let stream = Negotiated {
                hdr: ten_bit,
                codec,
                ..hevc_hdr(1_900_000)
            };
            let mut encoder = session_with(&stream, ApiVersion(13, 0), settings)?;
            let within = |config: NV_ENC_CONFIG, average: u32| {
                assert_eq!(config.rcParams.averageBitRate, average * 1000, "{codec}");
                assert!(config.rcParams.maxBitRate <= limit * 1000, "{codec}");
            };
            // At the start.
            within(initialized().1, limit);
            assert_eq!(encoder.stream.bitrate_kbps, limit);
            assert_eq!(encoder.raise_limit(), Some(limit));
            // For a change.
            encoder.bitrate(limit / 2)?;
            encoder.bitrate_changed_at = None;
            encoder.bitrate(limit + 1)?;
            within(state(|d| d.reconfigured.take().unwrap().1), limit);
            // More of the same changes nothing.
            encoder.bitrate(1_950_000)?;
            assert!(state(|d| d.reconfigured.is_none()));
            drop(encoder);
            assert_clean();
        }
    }
    Ok(())
}

#[test]
fn a_rate_above_the_limit_is_named_until_the_stream_asks_for_less() {
    let warnings = RecordedWarnings::default();
    let mut notice = LimitNotice::default();
    notice.update(500_000, 800_000, 1, &warnings);
    assert!(warnings.snapshot().is_empty());
    notice.update(1_598_988, 800_000, 1, &warnings);
    let shown = warnings.snapshot();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].code, "encoder_bitrate_ceiling");
    for part in ["800000 Kbps", "1598988 Kbps", "HEVC"] {
        assert!(shown[0].message.contains(part), "{}", shown[0].message);
    }
    notice.update(800_000, 800_000, 1, &warnings);
    assert!(warnings.snapshot().is_empty());
}

/// What the client hears of a bitrate is what the driver runs at, not what it was asked for.
#[test]
fn a_bitrate_the_codec_or_the_driver_does_not_allow_is_named_as_it_runs() -> Result<()> {
    reset();
    let mut encoder = session(&hevc_hdr(1_900_000), ApiVersion(13, 0))?;
    assert_eq!(encoder.settled(1_900_000), Some(Settled::Lowered(800_000)));
    encoder.bitrate(400_000)?;
    assert_eq!(encoder.settled(400_000), Some(Settled::AsAsked));
    // Not before the picture that carries it.
    assert_eq!(encoder.settled(1_200_000), None);
    encoder.bitrate(1_200_000)?;
    assert_eq!(encoder.settled(1_200_000), Some(Settled::Lowered(800_000)));

    state(|d| d.reject_reconfigure = true);
    encoder.bitrate(300_000)?;
    assert_eq!(encoder.settled(300_000), Some(Settled::Refused(800_000)));
    state(|d| d.reject_reconfigure = false);
    encoder.bitrate(200_000)?;
    assert_eq!(encoder.settled(200_000), Some(Settled::AsAsked));

    // A small rise waits for its turn, and a single picture's own bitrate is not the stream's.
    encoder.bitrate_changed_at = Some(Instant::now());
    encoder.bitrate(201_000)?;
    assert_eq!(encoder.settled(201_000), None);
    encoder.raised = true;
    encoder.bitrate(300_000)?;
    assert_eq!(encoder.settled(201_000), Some(Settled::AsAsked));
    drop(encoder);
    assert_clean();
    Ok(())
}

#[test]
fn a_rate_refused_with_a_reset_costs_no_second_reset() -> Result<()> {
    reset();
    let mut encoder = session(&Negotiated::default(), ApiVersion(13, 0))?;
    state(|d| d.reject_reconfigure = true);
    encoder.bitrate(40_000)?;
    assert_eq!(state(|d| d.reconfigure_count), 2, "in place, then a reset");
    // More than that is asked for in place only.
    encoder.bitrate(45_000)?;
    assert_eq!(state(|d| d.reconfigure_count), 3);
    // Less may still need nothing but the reset.
    encoder.bitrate(30_000)?;
    assert_eq!(state(|d| d.reconfigure_count), 5);
    // A driver that takes the rate again gets resets again.
    state(|d| d.reject_reconfigure = false);
    encoder.bitrate(50_000)?;
    assert_eq!(encoder.stream.bitrate_kbps, 50_000);
    state(|d| d.reject_in_place = true);
    encoder.bitrate_changed_at = None;
    encoder.bitrate(60_000)?;
    assert_eq!(encoder.stream.bitrate_kbps, 60_000);
    assert!(encoder.force_idr);
    drop(encoder);
    assert_clean();
    Ok(())
}

#[test]
fn a_d3d12_device_lost_to_a_refused_bitrate_gets_no_reset_and_no_end_of_stream() -> Result<()> {
    // The device goes with the refusal in place, a frame in flight, or with
    // the refused reset, once that has collected every frame.
    for with_reset in [false, true] {
        reset();
        let mut encoder = watched(d3d12_session(&hevc_hdr(500_000), ApiVersion(13, 0), "")?);
        let slot = d3d12_input(&mut encoder, 17)?;
        encoder.submit(slot, converted(1), true, Instant::now())?;
        assert_eq!(encoder.poll()?.len(), 1);
        state(|d| {
            d.hold_fence = !with_reset;
            d.reject_reconfigure = true;
            d.remove_on_refusal = Some(with_reset);
        });
        encoder.submit(slot, converted(2), false, Instant::now())?;
        lost(encoder.bitrate(700_000));
        assert_eq!(
            state(|d| d.reconfigure_count),
            1 + usize::from(with_reset),
            "nothing is asked of a lost device"
        );
        // Whatever the stream still tries fails at once with the loss.
        lost(encoder.submit(slot, converted(3), false, Instant::now()));
        lost(encoder.set_frame_cap(10_000));
        // The device's loss is not the D3D12 conversion's fault.
        let error = anyhow::anyhow!("the D3D12 device was removed while NVENC encoded");
        let warnings: Arc<dyn Warnings> = Arc::new(RecordedWarnings::default());
        assert!(!d3d12_async::safe_drain_and_demote(
            &mut encoder,
            &error,
            &warnings
        ));
        assert_closes_without_new_work(encoder);
        // The fake driver drops a D3D12 picture when it is unlocked.
        state(|d| d.outputs.clear());
        assert_clean();
    }
    Ok(())
}

#[test]
fn a_d3d11_device_lost_to_a_refused_bitrate_closes_past_waiting_frames() -> Result<()> {
    for output_thread in [false, true] {
        reset();
        state(|d| {
            d.asynchronous = true;
            d.hold_event = true;
            d.reject_reconfigure = true;
            d.remove_on_refusal = Some(false);
        });
        let mut encoder = watched(session(&hevc_hdr(500_000), ApiVersion(13, 0))?);
        if output_thread {
            assert!(encoder.start_output_thread()?);
        }
        // Two frames whose completion events never come.
        for key in [21, 22] {
            let slot = input(&mut encoder, key)?;
            encoder.submit(slot, None, key == 21, Instant::now())?;
        }
        lost(encoder.bitrate(700_000));
        assert_eq!(state(|d| d.reconfigure_count), 1);
        assert_eq!(encoder.pending.len(), 2);
        assert_closes_without_new_work(encoder);
        assert_clean();
    }
    Ok(())
}

#[test]
fn a_cuda_session_closes_on_a_lost_device() -> Result<()> {
    reset();
    cuda::tests::reset();
    state(|d| {
        d.reject_reconfigure = true;
        d.remove_on_refusal = Some(false);
    });
    let stream = Negotiated {
        yuv444: true,
        ..hevc_hdr(500_000)
    };
    let context = cuda::tests::fake_context(true);
    let mut encoder = watched(opt_tests::open_cuda(&stream, context.clone())?);
    let cuda_input = cuda::tests::fake_input(&context, 0x7777)?;
    let slot = encoder.slot(Input {
        key: 0x7777,
        raw: cuda_input.pointer as usize as *mut c_void,
        kind: _NV_ENC_INPUT_RESOURCE_TYPE_NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR,
        pitch: cuda_input.pitch,
        _texture: None,
        cuda: Some(cuda_input),
        d3d12: None,
    })?;
    encoder.submit(slot, None, true, Instant::now())?;
    lost(encoder.bitrate(700_000));
    assert_closes_without_new_work(encoder);
    drop(context);
    assert_clean();
    Ok(())
}

#[test]
fn a_drain_ends_with_the_device_instead_of_its_full_time() -> Result<()> {
    reset();
    state(|d| {
        d.asynchronous = true;
        d.hold_event = true;
        d.no_dynamic_bitrate = true;
    });
    let mut encoder = watched(session(&Negotiated::default(), ApiVersion(13, 0))?);
    let slot = input(&mut encoder, 17)?;
    encoder.submit(slot, None, true, Instant::now())?;
    let driver = current_driver();
    let removal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        driver.lock().unwrap().removed = true;
    });
    // The reset waits up to COMPLETION_TIMEOUT (3 s) for the frame.
    let started = Instant::now();
    let changed = encoder.bitrate(10_000);
    let waited = started.elapsed();
    removal.join().unwrap();
    lost(changed);
    assert!(waited < Duration::from_millis(1500), "{waited:?}");
    assert_eq!(state(|d| d.reconfigure_count), 0);
    assert_closes_without_new_work(encoder);
    assert_clean();
    Ok(())
}

#[test]
fn an_output_thread_stuck_in_the_driver_does_not_hold_up_the_close() -> Result<()> {
    stuck_close(Some(true))
}

#[test]
fn a_stuck_worker_before_device_removal_also_keeps_its_session() -> Result<()> {
    stuck_close(Some(false))
}

#[test]
fn a_stuck_worker_during_device_removal_also_keeps_its_session() -> Result<()> {
    stuck_close(None)
}

fn stuck_close(removed: Option<bool>) -> Result<()> {
    reset();
    let stuck = Arc::new(AtomicBool::new(true));
    state(|d| {
        d.asynchronous = true;
        d.stuck = Some(stuck.clone());
    });
    let mut encoder = watched(session(&Negotiated::default(), ApiVersion(13, 0))?);
    assert!(encoder.start_output_thread()?);
    let slot = input(&mut encoder, 17)?;
    encoder.submit(slot, None, true, Instant::now())?;
    // The lock that does not return holds the third `stuck` while it waits. A worker that was not in
    // it yet would see the stop and end on its own, and a busy PC may take a while to run it.
    let submitted = Instant::now();
    while Arc::strong_count(&stuck) < 3 {
        assert!(submitted.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    state(|d| d.removed = removed.unwrap_or(false));
    let removal = removed.is_none().then(|| {
        let driver = current_driver();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            driver.lock().unwrap().removed = true;
        })
    });
    let started = Instant::now();
    assert!(!encoder.close_with_wait(Duration::from_millis(50)));
    assert!(started.elapsed() < Duration::from_millis(1000));
    drop(encoder);
    if let Some(thread) = removal {
        thread.join().unwrap();
    }
    // The worker still uses the session: nothing of it was released.
    state(|d| {
        assert!(d.after_removal.is_empty(), "{:?}", d.after_removal);
        assert!(!d.active.is_empty());
    });
    stuck.store(false, Ordering::Release);
    Ok(())
}
