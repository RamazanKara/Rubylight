use super::*;
use rubylight_vdisplay_proto::control::{
    CAP_COMPUTE_COPY, CAP_OWN_SIZES, MONITOR_D3D12, MONITOR_SWAP_CHAIN,
};

pub(super) fn conversion(hdr: bool) -> (Layout, DirectRgb) {
    let mode = u32::from(hdr);
    let mut values = [0; 20];
    values[..9].copy_from_slice(&[64, 64, 64, 64, mode, mode, 1 + mode, 0, mode]);
    values[9] = 1.25f32.to_bits();
    values[10] = 1f32.to_bits();
    values[19] = 10f32.to_bits();
    let direct = DirectRgb::new(values).unwrap();
    (
        Layout {
            kind: Kind::Fence,
            slot_count: 2,
            width: 64,
            height: 64,
            format: direct.source_format(),
            generation: 1,
        },
        direct,
    )
}

#[test]
fn automatic_and_direct_let_a_capable_driver_convert() {
    let offer = Offer {
        vendor: 0x1002,
        d3d12: true,
        driver: true,
        in_place: true,
    };
    for (word, chosen) in [
        ("", true),
        ("auto", true),
        ("enabled", false),
        ("true", false),
        ("disabled", false),
        ("enable", true),
        ("direct", true),
    ] {
        let text = if word.is_empty() {
            String::new()
        } else {
            format!("virtual_display_d3d12 = {word}\n")
        };
        let config = butterpollo_config::config::Config::parse(&text).unwrap();
        let state = State::at_start(Choice::of(&config).converts(), offer);
        assert_eq!(state == State::Ready && state.allows(), chosen, "{word:?}");
    }
}

#[test]
fn only_a_driver_that_delivers_the_last_picture_itself_may_skip_pictures() {
    // Issue #500: a driver up to 8.3.0 asks for a repaint of every window after a skipped picture,
    // beside a running game many times a second. Without the stream's rate it skips none.
    let before = CAP_DIRECT_RGB | CAP_COMPUTE_COPY | CAP_FENCE_RING | CAP_OWN_SIZES;
    let hint = transport::rate_hint;
    assert_eq!(hint(120_000, true, before), 0);
    assert_eq!(hint(120_000, true, before | CAP_LAST_PICTURE), 120_000);
    // Plain copies skip nothing, so the rate stays there for every driver.
    assert_eq!(hint(120_000, false, before), 120_000);
    assert_eq!(hint(0, true, before | CAP_LAST_PICTURE), 0);
}

#[test]
fn a_conversion_must_have_the_shape_of_the_ring() {
    for hdr in [false, true] {
        let (layout, direct) = conversion(hdr);
        assert!(direct::fits(layout, direct));
        assert!(!direct::fits(
            Layout {
                width: 128,
                ..layout
            },
            direct
        ));
        assert!(!direct::fits(
            Layout {
                height: 128,
                ..layout
            },
            direct
        ));
        assert!(!direct::fits(layout, conversion(!hdr).1));
    }
}

#[test]
fn direct_refusal_and_timeout_restore_rgb_without_masking_device_loss() {
    let (layout, _) = conversion(false);
    let same = (layout.width, layout.height, layout.format);
    for (status, expected) in [
        (ring::STATUS_DIRECT_UNAVAILABLE, Why::Refused),
        (ring::STATUS_OPEN_FAILED, Why::Refused),
        (ring::STATUS_SIZE_MISMATCH, Why::Changed),
        (ring::STATUS_FORMAT_MISMATCH, Why::Changed),
    ] {
        for started in [false, true] {
            assert_eq!(
                direct::refusal(status, same, layout, started, Duration::ZERO),
                Some(expected)
            );
        }
    }
    // Mid-stream resolution or SDR/HDR format changes report Why::Changed even if the
    // driver signaled STATUS_DIRECT_UNAVAILABLE, and pick the new valid RGB layout directly.
    let resized = (2560, 1440, layout.format);
    let hdr = (layout.width, layout.height, ring::FORMAT_RGBA16F);
    for changed in [resized, hdr] {
        assert_eq!(
            direct::refusal(
                ring::STATUS_DIRECT_UNAVAILABLE,
                changed,
                layout,
                true,
                Duration::ZERO
            ),
            Some(Why::Changed)
        );
        let next = direct::rgb_layout_after_refusal(layout, Why::Changed, changed);
        assert_eq!((next.width, next.height, next.format), changed);
    }
    assert_eq!(
        direct::refusal(
            ring::STATUS_DIRECT_UNAVAILABLE,
            (0, 0, 0),
            layout,
            true,
            Duration::ZERO
        ),
        Some(Why::Refused)
    );
    // Unsupported or zero surface shape falls back to the previous ring layout.
    assert_eq!(
        direct::rgb_layout_after_refusal(layout, Why::Changed, (2560, 1440, 24)),
        layout
    );
    assert_eq!(
        direct::rgb_layout_after_refusal(layout, Why::Refused, resized),
        layout
    );
    for status in [ring::STATUS_STREAMING, ring::STATUS_WAITING] {
        assert!(direct::refusal(status, same, layout, false, Duration::ZERO).is_none());
        assert_eq!(
            direct::refusal(status, same, layout, false, FENCE_HANDOFF_TIMEOUT),
            Some(Why::NoPicture)
        );
        assert!(direct::refusal(status, same, layout, true, FIRST_FRAME_TIMEOUT).is_none());
    }
    for status in [
        ring::STATUS_DEVICE_LOST,
        ring::STATUS_WRONG_ADAPTER,
        ring::STATUS_RENEW_REQUIRED,
    ] {
        assert!(direct::refusal(status, same, layout, false, FIRST_FRAME_TIMEOUT).is_none());
    }
}

#[test]
fn one_capture_per_monitor_registers_a_ring() {
    // Ids no real monitor of the test process has.
    let first = Exclusive::claim(u64::MAX - 1).expect("free");
    assert!(
        Exclusive::claim(u64::MAX - 1).is_none(),
        "a second ring would take the first capture's frames"
    );
    let other = Exclusive::claim(u64::MAX - 2).expect("another monitor is free");
    drop(first);
    assert!(Exclusive::claim(u64::MAX - 1).is_some(), "released on drop");
    drop(other);
}

#[test]
fn only_a_radeons_swap_chain_on_d3d12_and_compute_gets_textures_in_turns() {
    let old = CAP_FENCE_RING | CAP_SCOPED_CLEAR;
    let new = old | CAP_COMPUTE_COPY;
    let (d3d11, d3d12) = (MONITOR_SWAP_CHAIN, MONITOR_SWAP_CHAIN | MONITOR_D3D12);
    let (amd, nvidia, intel) = (0x1002, 0x10de, 0x8086);
    for (vendor, caps, flags, access) in [
        (amd, new, d3d12, Access::InTurns),
        // On D3D11, also because the card has no D3D12; no swap chain yet; an older driver.
        (amd, new, d3d11, Access::Simultaneous),
        (amd, new, 0, Access::Simultaneous),
        (amd, old, d3d12, Access::Simultaneous),
        // Cards on which D3D11 reads the whole picture.
        (nvidia, new, d3d12, Access::Simultaneous),
        (intel, new, d3d12, Access::Simultaneous),
    ] {
        assert_eq!(
            ring_access(vendor, caps, flags),
            access,
            "{vendor:#x} {caps:#x} {flags:#x}"
        );
    }
    // What the log calls the display.
    for (asked, caps, flags, is) in [
        (true, new, d3d12, true),
        (true, new, d3d11, false),
        (true, new, 0, true),
        (true, old, d3d11, true),
        (false, new, d3d11, false),
    ] {
        assert_eq!(
            on_d3d12(asked, caps, flags),
            is,
            "{asked} {caps:#x} {flags:#x}"
        );
    }
}

#[test]
fn a_card_that_refuses_textures_in_turns_shares_them_the_old_way() {
    let mut access = Access::InTurns;
    let mut tried = vec![];
    for _ in 0..2 {
        let shared = share_or_simultaneous(&mut access, |access| {
            tried.push(access);
            anyhow::ensure!(access == Access::Simultaneous, "refused");
            Ok(())
        });
        assert!(shared.is_ok());
    }
    use Access::{InTurns, Simultaneous};
    assert_eq!(tried, [InTurns, Simultaneous, Simultaneous]);
    // A failure of the usual kind stays one, and is not tried again.
    let mut tries = 0;
    let failed: Result<()> = share_or_simultaneous(&mut access, |_| {
        tries += 1;
        anyhow::bail!("no memory")
    });
    assert!(failed.is_err() && tries == 1);
}

#[test]
fn rings_that_keep_failing_before_a_frame_send_the_monitor_to_wgc() {
    let mut failures = Failures::default();
    let scope = FenceScope {
        session: 1,
        registration: 5,
        driver_pid: 40,
        adapter: (7, 0),
    };
    let start = Instant::now();
    for early in [false, true] {
        let mut rings = Failures::default();
        if early {
            rings.failed(scope, start, start + FENCE_HANDOFF_TIMEOUT);
        }
        let since = rings.since(
            scope,
            if early {
                start + Duration::from_secs(3)
            } else {
                start
            },
        );
        assert_eq!(since, start);
        let expired = since + FIRST_FRAME_TIMEOUT;
        rings.failed(scope, since, expired);
        assert!(rings.excluded(scope).is_some());
        assert!(expired + Duration::from_secs(2) < start + Duration::from_secs(10));
    }
    let other_gpu = FenceScope {
        adapter: (8, 0),
        ..scope
    };
    assert_eq!(failures.failed(scope, Instant::now(), Instant::now()), 1);
    assert_eq!(failures.excluded(scope), None, "the first failure retries");
    assert_eq!(
        failures.failed(scope, Instant::now(), Instant::now()),
        FAILURES_BEFORE_WGC
    );
    assert_eq!(failures.excluded(scope), Some(FAILURES_BEFORE_WGC));
    let other_monitor = FenceScope {
        session: 2,
        ..scope
    };
    assert_eq!(failures.excluded(other_monitor), None, "another monitor");
    assert_eq!(failures.excluded(other_gpu), None, "another GPU retries");
    // Failing on another GPU starts the count again.
    assert_eq!(
        failures.failed(other_gpu, Instant::now(), Instant::now()),
        1
    );
    assert_eq!(failures.excluded(scope), None);
    failures.failed(other_gpu, Instant::now(), Instant::now());
    assert!(failures.excluded(other_gpu).is_some());
    failures.delivered(1);
    assert_eq!(
        failures.excluded(other_gpu),
        None,
        "a delivered frame clears it"
    );
}

#[test]
fn a_recreated_display_or_restarted_driver_gets_its_frame_ring_back() {
    // A virtual display's session id is its client's, the same every time it is created.
    let mut failures = Failures::default();
    let scope = FenceScope {
        session: 1,
        registration: 5,
        driver_pid: 40,
        adapter: (7, 0),
    };
    for _ in 0..FAILURES_BEFORE_WGC {
        failures.failed(scope, Instant::now(), Instant::now());
    }
    assert!(failures.excluded(scope).is_some(), "reopening keeps WGC");
    for fresh in [
        FenceScope {
            registration: 6,
            ..scope
        },
        FenceScope {
            driver_pid: 41,
            ..scope
        },
    ] {
        assert_eq!(failures.excluded(fresh), None);
        // A failure there counts from one.
        let mut again = Failures(failures.0.clone());
        assert_eq!(again.failed(fresh, Instant::now(), Instant::now()), 1);
        assert_eq!(again.excluded(scope), None);
    }
}

#[test]
fn idd_push_runs_when_asked_or_on_the_hosts_own_display_in_auto() {
    assert!(wanted("idd-push", "wgc", false));
    assert!(wanted("wgc", "auto", true));
    assert!(wanted("wgc", "", true));
    // A physical display, or a display another program created.
    assert!(!wanted("wgc", "auto", false));
    // An explicit WGC or DDX choice is kept.
    assert!(!wanted("wgc", "wgc", true));
    assert!(!wanted("ddx", "ddx", true));
}

#[test]
fn the_ring_follows_the_composed_surface_once_known() {
    let mut status = MonitorStatus {
        width: 2560,
        height: 1440,
        refresh_mhz: 240_000,
        ..Default::default()
    };
    assert_eq!(ring_shape(&status, false), (2560, 1440, ring::FORMAT_BGRA8));
    assert_eq!(
        ring_shape(&status, true),
        (2560, 1440, ring::FORMAT_RGBA16F)
    );
    status.surface_width = 1920;
    status.surface_height = 1080;
    status.surface_format = ring::FORMAT_RGBA16F;
    assert_eq!(
        ring_shape(&status, false),
        (1920, 1080, ring::FORMAT_RGBA16F)
    );
    // A surface format the ring cannot carry falls back to the mode.
    status.surface_format = 24;
    assert_eq!(ring_shape(&status, false), (2560, 1440, ring::FORMAT_BGRA8));
}

#[test]
fn a_shape_change_rebuilds_before_the_first_frame_and_reopens_after() {
    let fp16 = (1920, 1080, ring::FORMAT_RGBA16F);
    assert_eq!(
        verdict((ring::STATUS_FORMAT_MISMATCH, 10), fp16, false),
        Verdict::Reshape(1920, 1080, ring::FORMAT_RGBA16F)
    );
    assert!(matches!(
        verdict((ring::STATUS_SIZE_MISMATCH, 0), fp16, true),
        Verdict::Fail(_)
    ));
    assert!(matches!(
        verdict((ring::STATUS_SIZE_MISMATCH, 0), (0, 0, 0), false),
        Verdict::Fail(_)
    ));
    assert_eq!(
        verdict((ring::STATUS_STREAMING, 0), fp16, true),
        Verdict::Fine
    );
    assert_eq!(
        verdict((ring::STATUS_WAITING, 0), (0, 0, 0), false),
        Verdict::Fine
    );
    assert_eq!(
        verdict((ring::STATUS_RENEW_REQUIRED, 0), fp16, true),
        Verdict::Renew
    );
    assert_eq!(
        verdict((ring::STATUS_DEVICE_LOST, 0), fp16, false),
        Verdict::DeviceLost,
        "a driver-reported device loss is typed, not a generic failure"
    );
    for status in [ring::STATUS_OPEN_FAILED, ring::STATUS_WRONG_ADAPTER, 99] {
        assert!(matches!(
            verdict((status, 0), fp16, false),
            Verdict::Fail(_)
        ));
    }
}

#[test]
fn ring_generations_are_new_nonzero_and_fit_the_token() {
    assert_eq!(next_generation(0), 1);
    assert_eq!(next_generation(4), 5);
    let last = ring::Token::GENERATION_MASK;
    assert_eq!(next_generation(last - 1), last);
    assert_eq!(next_generation(last), 1, "wraps past 24 bits, never to 0");
    assert_eq!(next_generation(u32::MAX), 1 + u32::MAX % last);
    for previous in [0, 1, last - 1, last, u32::MAX] {
        let next = next_generation(previous);
        assert!((1..=last).contains(&next), "{previous} -> {next}");
    }
}

#[test]
fn qpc_spans_are_zero_when_reversed_or_missing() {
    assert_eq!(qpc_micros(1_000, 1_500, 10_000_000), 50);
    assert_eq!(qpc_micros(1_500, 1_000, 10_000_000), 0);
    assert_eq!(qpc_micros(0, 1_000, 10_000_000), 0);
}

#[test]
fn a_quiet_drain_loop_counts_only_past_the_limit() {
    let frequency = 10_000_000;
    let limit = Duration::from_secs(3);
    assert!(!stalled(0, 50_000_000, frequency, limit), "never stamped");
    assert!(!stalled(40_000_000, 50_000_000, frequency, limit));
    assert!(stalled(10_000_000, 50_000_000, frequency, limit));
    // A stamp ahead of this process's clock read is not a stall.
    assert!(!stalled(60_000_000, 50_000_000, frequency, limit));
}

#[test]
fn fence_startup_failure_distinguishes_missing_pixels_from_failed_handoff() {
    let waiting = ring::STATUS_WAITING;
    let idle = Counters::default();
    let acquired = Counters {
        acquired: 1,
        ..idle
    };
    let check =
        |elapsed, counters| fence_failure_reason(waiting, false, elapsed, counters, false, false);
    assert_eq!(
        check(FENCE_HANDOFF_TIMEOUT, idle),
        None,
        "Windows may still be starting the display"
    );
    assert_eq!(
        check(FENCE_HANDOFF_TIMEOUT - Duration::from_millis(1), acquired),
        None
    );
    assert_eq!(
        check(FENCE_HANDOFF_TIMEOUT, acquired),
        Some("could not publish acquired frames")
    );
    // Copies that hang and a ring that does not open send the display back to D3D11. A display
    // that shows nothing says nothing about them.
    for reason in [
        "could not publish acquired frames",
        "could not open shared resources",
    ] {
        assert!(d3d11_may_help(reason), "{reason}");
    }
    for other in [
        "did not deliver a frame",
        "shared resources stopped opening",
    ] {
        assert!(!d3d11_may_help(other), "{other}");
    }
    assert_eq!(
        check(FIRST_FRAME_TIMEOUT, idle),
        Some("did not deliver a frame")
    );
    assert_eq!(
        check(
            FENCE_HANDOFF_TIMEOUT,
            Counters {
                pushed: 1,
                ..acquired
            }
        ),
        None,
        "give a newly published frame to the consumer"
    );
    assert_eq!(
        fence_failure_reason(
            ring::STATUS_SIZE_MISMATCH,
            false,
            FIRST_FRAME_TIMEOUT,
            acquired,
            false,
            false
        ),
        None,
        "shape/device recovery must not identify a fence incompatibility"
    );
}

#[test]
fn failed_fence_ordering_and_stalled_queues_report_failure() {
    for (ordering_failed, queue_stuck, reason) in [
        (true, false, "lost GPU ordering"),
        (false, true, "compute queue cannot be reused"),
    ] {
        assert!(d3d11_may_help(reason), "{reason}");
        assert_eq!(
            fence_failure_reason(
                ring::STATUS_STREAMING,
                true,
                Duration::ZERO,
                Counters::default(),
                ordering_failed,
                queue_stuck
            ),
            Some(reason),
            "even a healthy driver heartbeat/device cannot make a stuck queue reusable"
        );
    }
    assert_eq!(
        fence_failure_reason(
            ring::STATUS_OPEN_FAILED,
            false,
            Duration::ZERO,
            Counters::default(),
            false,
            false
        ),
        Some("could not open shared resources")
    );
    assert_eq!(
        fence_failure_reason(
            ring::STATUS_OPEN_FAILED,
            true,
            Duration::ZERO,
            Counters::default(),
            false,
            false
        ),
        Some("shared resources stopped opening")
    );
}

#[test]
fn latest_written_seq_tracks_latest_published_and_in_flight_writing_slots() {
    use rubylight_vdisplay_proto::ring::{HEADER_WORDS, SlotMeta, SlotState, Token};
    use std::sync::atomic::AtomicU64;

    let words: Vec<AtomicU64> = (0..HEADER_WORDS).map(|_| AtomicU64::new(0)).collect();
    let header = Header::new(&words).unwrap();
    header.init(Layout {
        kind: Kind::Fence,
        slot_count: 4,
        width: 1920,
        height: 1080,
        format: ring::FORMAT_BGRA8,
        generation: 1,
    });
    assert_eq!(fences::latest_written_seq_in(&header, 4), 0);

    // Slot 0 published at seq 7.
    header.write_slot(
        0,
        SlotMeta {
            seq: 7,
            ..Default::default()
        },
    );
    assert!(header.swap_state(
        0,
        SlotState::Free { release: 0 },
        SlotState::Published { seq: 7 },
    ));
    header.publish(Token {
        generation: 1,
        seq: 7,
        slot: 0,
    });
    assert_eq!(fences::latest_written_seq_in(&header, 4), 7);

    // Slot 1 currently being written by WUDFHost at seq 8 (before W_LATEST updates):
    // teardown must see 8 so `written` fence wait covers the in-flight copy (#148).
    assert!(header.swap_state(
        1,
        SlotState::Free { release: 0 },
        SlotState::Writing { seq: 8 },
    ));
    assert_eq!(fences::latest_written_seq_in(&header, 4), 8);
}

#[test]
fn a_kept_picture_is_told_from_one_windows_just_made() {
    let meta = |present_qpc, acquire_qpc| SlotMeta {
        present_qpc,
        acquire_qpc,
        ..Default::default()
    };
    assert!(super::restored(&meta(900, 900)));
    assert!(!super::restored(&meta(1_100, 900)), "shown after it came");
    assert!(!super::restored(&meta(850, 900)), "shown before");
    assert!(!super::restored(&meta(0, 0)), "no times at all");
}

#[test]
fn windows_draw_again_once_and_only_on_a_still_desktop() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut live = LivePicture::default();
    assert!(!live.overdue(at(1_000)), "nobody waits for one");
    // A new ring, and the kept picture that fills it: one wait, not two.
    live.expect(at(0));
    live.expect(at(20));
    assert!(
        !live.overdue(at(32)),
        "a running game would bring one by then"
    );
    assert!(live.overdue(at(33)));
    assert!(!live.overdue(at(34)) && !live.overdue(at(5_000)), "once");
}

#[test]
fn period_to_millihz_converts_stream_periods_and_clamps_bounds() {
    use butterpollo_media_policy::framegen::Rate;

    assert_eq!(transport::period_to_millihz(Duration::ZERO), 0);
    for rate in [59_940, 60_000, 90_000, 120_000, 144_000, 240_000] {
        assert_eq!(
            transport::period_to_millihz(Rate(rate).period()),
            rate,
            "{rate}"
        );
    }
    assert_eq!(
        transport::period_to_millihz(Duration::from_secs(10)),
        1_000,
        "very slow periods clamp to 1 Hz"
    );
    assert_eq!(
        transport::period_to_millihz(Duration::from_nanos(1)),
        1_000_000,
        "very fast periods clamp to 1000 Hz"
    );
}
