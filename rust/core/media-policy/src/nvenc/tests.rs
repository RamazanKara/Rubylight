use super::*;
#[test]
fn native_444_is_h264_and_hevc_as_the_sdk_defines_it() {
    assert_eq!(sdk_444_refusal(0), None);
    assert_eq!(sdk_444_refusal(1), None);
    let av1 = sdk_444_refusal(2).unwrap();
    assert!(av1.contains("AV1 in 4:2:0 only"), "{av1}");
    assert!(av1.contains("Choose HEVC"), "{av1}");
    assert!(sdk_444_refusal(3).is_some());
    // 8-bit is AYUV (D3D12 compute or D3D11); 10-bit goes through CUDA as
    // three 16-bit planes.
    assert_eq!(input_444(false), Input444::Ayuv);
    assert_eq!(input_444(true), Input444::Planar16);
    // D3D12 compute covers 4:2:0 (8-bit and 10-bit) and 8-bit native 4:4:4,
    // leaving 10-bit native 4:4:4 on D3D11 + CUDA.
    assert!(supports_d3d12_compute(false, false));
    assert!(supports_d3d12_compute(false, true));
    assert!(supports_d3d12_compute(true, false));
    assert!(!supports_d3d12_compute(true, true));
}
#[test]
fn reviewed_driver_negotiation_keeps_older_h264_hevc_and_av1_layouts() {
    assert_eq!(ApiVersion::from_driver(0xc1), ApiVersion(12, 1));
    assert_eq!(
        ApiVersion::candidates(1, ApiVersion(12, 1)).collect::<Vec<_>>(),
        vec![ApiVersion(12, 1), ApiVersion(12, 0), ApiVersion(11, 0)]
    );
    // AV1 needs API 12.0 (driver 522.25), not 12.1.
    assert_eq!(
        ApiVersion::candidates(2, ApiVersion(12, 0)).collect::<Vec<_>>(),
        vec![ApiVersion(12, 0)]
    );
    assert_eq!(ApiVersion::candidates(2, ApiVersion(11, 0)).count(), 0);
    assert_eq!(
        ApiVersion::candidates(2, ApiVersion(12, 2)).collect::<Vec<_>>(),
        vec![ApiVersion(12, 2), ApiVersion(12, 1), ApiVersion(12, 0)]
    );
    assert_eq!(
        ApiVersion(12, 0).config(),
        ApiVersion(12, 1).config() & !(1 << 24)
    );
    assert_eq!(
        ApiVersion(12, 0).picture(),
        ApiVersion(12, 1).picture() & !(1 << 24)
    );
    // SDK 12.2 already changed these revisions; using 12.1 silently breaks 10-bit input.
    assert_eq!(ApiVersion(12, 2).initialize(), 0xf007000c | 2 << 24);
    assert_eq!(ApiVersion(12, 2).config(), 0xf009000c | 2 << 24);
    assert_eq!(ApiVersion(12, 1).lock(), 0xf001000c | 1 << 24);
    assert_eq!(ApiVersion(12, 0).lock(), 0x7002000c);
    assert_eq!(ApiVersion(11, 0).picture(), 0xf004000b);
}
#[test]
fn loss_recovery_includes_dependent_frames_is_bounded_and_confirms_once() {
    let mut references = References::default();
    references.completed(16, false);
    assert_eq!(
        references.plan(14, 14, 5, true),
        Recovery::Invalidate {
            first: 14,
            last: 16
        }
    );
    assert_eq!(references.plan(12, 12, 5, true), Recovery::Idr);
    assert_eq!(references.plan(17, 18, 5, true), Recovery::Idr);
    assert_eq!(references.plan(15, 14, 5, true), Recovery::Idr);
    assert_eq!(references.plan(0, 1, 5, true), Recovery::Idr);
    references.applied(14, 16);
    assert_eq!(references.plan(14, 15, 5, true), Recovery::AlreadyApplied);
    assert!(references.confirmation(false));
    assert!(!references.confirmation(false));
    references.applied(14, 16);
    assert!(!references.confirmation(true));
    references.completed(17, true);
    assert_eq!(references.plan(14, 15, 5, true), Recovery::AlreadyApplied);
    assert_eq!(references.plan(17, 17, 5, true), Recovery::Idr);
    references.completed(19, false);
    assert_eq!(references.plan(16, 18, 5, true), Recovery::Idr);
    assert_eq!(
        references.plan(18, 18, 5, true),
        Recovery::Invalidate {
            first: 18,
            last: 19
        }
    );
    assert_eq!(references.plan(14, 15, 5, false), Recovery::Idr);
}
fn tuning(text: &str, codec: u8) -> Tuning {
    let stream = Negotiated {
        codec,
        ..Default::default()
    };
    Tuning::new(&Config::parse(text).unwrap(), &stream).unwrap()
}
#[test]
fn defaults_stay_latency_first_with_spatial_aq_and_the_budget_guard_on() {
    let default = tuning("", 1);
    assert_eq!(default.preset, 1);
    assert_eq!(default.multipass, 1);
    assert_eq!(default.split, 0);
    assert!(!default.split_driver_decides);
    assert_eq!(default.rate_control, RateControl::Cbr);
    assert!(default.spatial_aq);
    assert!(default.frame_budget_guard);
    assert!(!default.temporal_aq && !default.cavlc && !default.filler);
    assert_eq!(default.min_qp, None);
    assert_eq!(default.vbv_increase, 0);
}
#[test]
fn presets_and_nvenc_preset_clamp_cleanly() {
    let latency = tuning("stream_preset = lowest_latency\n", 1);
    assert_eq!(latency.split, 1);
    assert_eq!(latency.vbv_increase, 0);
    assert!(latency.lowest_latency);
    let reference = tuning("stream_preset = reference\n", 1);
    assert_eq!(reference.split, 0);
    assert_eq!(reference.vbv_increase, 400);
    assert!(!reference.lowest_latency);
    assert_eq!(tuning("nvenc_preset = 9\n", 1).preset, 7);
    assert_eq!(tuning("nvenc_preset = 0\n", 1).preset, 1);
    assert_eq!(RateControl::Cbr.max_bitrate(20_000_000), 20_000_000);
    let vbr_at = |target_quality, peak_percent| RateControl::Vbr {
        target_quality,
        peak_percent,
    };
    assert_eq!(vbr_at(0, 200).max_bitrate(20_000_000), 40_000_000);
    assert_eq!(vbr_at(0, 150).max_bitrate(20_000_000), 30_000_000);
    assert_eq!(vbr_at(0, 150).max_bitrate(u32::MAX), u32::MAX);
}
#[test]
fn slice_delivery_follows_the_amf_setting_with_a_slice_per_block() {
    assert_eq!(tuning("", 1).slice_blocks, 0, "auto is off at 1080p");
    let four_stream = Negotiated {
        codec: 0,
        width: 3840,
        height: 2160,
        ..Default::default()
    };
    let four = Tuning::new(&Config::default(), &four_stream).unwrap();
    assert_eq!(four.slice_blocks, 4);
    assert_eq!(four.subframe_slices(1), 4);
    assert_eq!(four.subframe_slices(8), 8);
    // AV1 returns tiles, which slice delivery does not stream.
    let av1_stream = Negotiated {
        codec: 2,
        width: 3840,
        height: 2160,
        ..Default::default()
    };
    assert_eq!(
        Tuning::new(&Config::default(), &av1_stream)
            .unwrap()
            .slice_blocks,
        0
    );
}
#[test]
fn a_fixed_slice_mode_is_set_only_where_it_cannot_block_split_encoding() {
    let auto = tuning("", 1);
    assert!(!auto.slice_mode(1, ApiVersion(13, 0), auto.split));
    assert!(auto.slice_mode(4, ApiVersion(13, 0), auto.split));
    // Older drivers have no split encoding to protect.
    assert!(auto.slice_mode(1, ApiVersion(12, 1), auto.split));
    let disabled = Tuning {
        split: SPLIT_DISABLED,
        ..auto.clone()
    };
    assert!(disabled.slice_mode(1, ApiVersion(13, 0), disabled.split));
    // A budget-forced auto session passes its effective mode 1.
    assert!(!auto.slice_mode(1, ApiVersion(13, 0), 1));
}
#[test]
fn split_frame_engages_only_where_the_driver_can_use_it() {
    let api = ApiVersion(13, 0);
    // Capability: HEVC/AV1, API 12.2+, two engines, no HEVC weighted prediction.
    assert!(split_capable(1, api, 2, false));
    assert!(split_capable(2, api, 2, false));
    assert!(!split_capable(0, api, 2, false));
    assert!(!split_capable(1, ApiVersion(12, 0), 2, false));
    assert!(!split_capable(1, ApiVersion(12, 1), 2, false));
    assert!(split_capable(1, ApiVersion(12, 2), 2, false));
    assert!(!split_capable(1, api, 1, false));
    assert!(!split_capable(1, api, 2, true));
    // Implicit mode: 2112 rows for HEVC, 2048 for AV1, P1-P4 only.
    assert!(split_implicit(1, 2160, 4));
    assert!(!split_implicit(1, 2160, 5));
    assert!(!split_implicit(1, 2111, 1));
    assert!(split_implicit(2, 2048, 1));
    assert!(!split_implicit(2, 2047, 1));
    // The effective decision: forced modes engage at every height and
    // preset; implicit mode inside its thresholds; never with subframe or
    // client slices.
    let context = |mode: u32, height: u32, subframe: bool, slices: u32| SplitContext {
        codec: 1,
        api,
        engines: 2,
        weighted: false,
        subframe,
        slices,
        mode,
        height,
    };
    assert!(context(1, 1440, false, 1).engages(5));
    assert!(context(2, 1440, false, 1).engages(7));
    assert!(!context(0, 1440, false, 1).engages(1));
    assert!(context(0, 2160, false, 1).engages(4));
    assert!(!context(0, 2160, false, 1).engages(5));
    assert!(!context(1, 2160, true, 1).engages(1));
    assert!(!context(1, 2160, false, 2).engages(1));
    assert!(!context(SPLIT_DISABLED, 2160, false, 1).engages(1));
}
/// Slice delivery gives way only to a split encode that happens: not to
/// `auto` below the implicit split height, HEVC weighted prediction, an old
/// API or client slices, which never split.
#[test]
fn slice_delivery_gives_way_only_to_a_split_that_engages() {
    let api = ApiVersion(13, 0);
    let context = |codec: u8, mode: u32, height: u32| SplitContext {
        codec,
        api,
        engines: 2,
        weighted: false,
        subframe: true,
        slices: 1,
        mode,
        height,
    };
    // Forced split engages at every preset.
    assert!(context(1, 1, 1080).excludes_subframe(7, false));
    // Implicit split at 2160 rows engages at P1-P4: at P5 only once the
    // guard may lower the preset.
    assert!(context(1, 0, 2160).excludes_subframe(4, false));
    assert!(!context(1, 0, 2160).excludes_subframe(5, false));
    assert!(context(1, 0, 2160).excludes_subframe(5, true));
    // Below the implicit height `auto` never splits.
    assert!(!context(1, 0, 1440).excludes_subframe(1, true));
    assert!(!context(1, SPLIT_DISABLED, 2160).excludes_subframe(1, true));
    // H.264 never splits; HEVC weighted prediction, one engine and client
    // slices keep the driver from splitting.
    assert!(!context(0, 1, 2160).excludes_subframe(1, true));
    let never = [
        SplitContext {
            weighted: true,
            ..context(1, 1, 2160)
        },
        SplitContext {
            engines: 1,
            ..context(1, 1, 2160)
        },
        SplitContext {
            slices: 4,
            ..context(1, 1, 2160)
        },
    ];
    for split in never {
        assert!(!split.excludes_subframe(1, true), "{split:?}");
    }
    // Before API 12.2 the session never writes `splitEncodeMode`, so the
    // driver's own default applies: slices stay off for every split setting
    // but disabled on several engines, as they always were there.
    for api in [ApiVersion(12, 1), ApiVersion(12, 0), ApiVersion(11, 1)] {
        let old = |mode: u32| SplitContext {
            api,
            ..context(1, mode, 1080)
        };
        assert!(old(0).excludes_subframe(7, false), "{api:?}");
        assert!(old(1).excludes_subframe(7, false), "{api:?}");
        assert!(!old(SPLIT_DISABLED).excludes_subframe(1, true), "{api:?}");
        assert!(
            !SplitContext {
                engines: 1,
                ..old(0)
            }
            .excludes_subframe(1, true)
        );
    }
}
#[test]
fn the_frame_budget_guard_lowers_slow_presets_only_when_they_miss_the_budget() {
    // 4K120 on one engine: 8.3 MPix in 5.4 ms leaves only P1, and even
    // P1 (5.8 ms) misses.
    let uhd = frame_budget(4, (3840, 2160), 120., |_| false, 1, true);
    assert_eq!((uhd.configured, uhd.effective), (4, 1));
    assert!(uhd.over_at_floor);
    assert!((uhd.budget_ms - 1000. / 120. * 0.65).abs() < 1e-9);
    // A forced split engages at every preset, so two engines make P5 fit,
    // not P7. This is the arithmetic of Foundation's calibration and the
    // 1.75x speedup, not a product claim: NVIDIA's application note suggests
    // P5-P7 may be slower.
    let split = frame_budget(7, (3840, 2160), 120., |_| true, 2, true);
    assert_eq!(split.effective, 5);
    assert!(!split.over_at_floor);
    assert!(split.split && split.engines == 2);
    assert!(split.estimated_ms <= split.budget_ms);
    // Implicit split at 4K applies only at P1-P4, so a driver-decides P5
    // keeps P4 with the driver's split, not falling to P1 on one engine.
    let implicit = frame_budget(
        5,
        (3840, 2160),
        120.,
        |p| split_implicit(1, 2160, p),
        2,
        true,
    );
    assert_eq!(implicit.effective, 4);
    assert!(implicit.split);
    // 1080p60 fits P7.
    let easy = frame_budget(7, (1920, 1080), 60., |_| false, 1, true);
    assert_eq!(easy.effective, 7);
    assert!(!easy.over_at_floor);
    // The guard off keeps the preset and still reports what it costs.
    let kept = frame_budget(4, (3840, 2160), 120., |_| false, 1, false);
    assert_eq!(kept.effective, 4);
    assert_eq!(kept.estimated_ms, kept.configured_ms);
    assert!(kept.estimated_ms > kept.budget_ms);
    // P1, the default, is never changed; unknown rates keep the preset.
    assert_eq!(
        frame_budget(1, (7680, 4320), 240., |_| false, 1, true).effective,
        1
    );
    assert_eq!(
        frame_budget(5, (1920, 1080), 0., |_| false, 1, true).effective,
        5
    );
    let unknown = frame_budget(5, (1920, 1080), f64::NAN, |_| false, 1, true);
    assert_eq!((unknown.effective, unknown.budget_ms), (5, 0.));
    assert_eq!(
        frame_budget(5, (1920, 1080), -60., |_| false, 1, true).effective,
        5
    );
    assert_eq!(
        frame_budget(0, (1920, 1080), 60., |_| false, 1, true).configured,
        1
    );
}
#[test]
fn the_d3d12_interface_and_block_statistics_follow_the_api() {
    assert!(!ApiVersion(11, 0).d3d12());
    assert!(ApiVersion(12, 0).d3d12() && ApiVersion(13, 0).d3d12());
    assert!(!ApiVersion(12, 0).block_stats());
    assert!(ApiVersion(12, 1).block_stats() && ApiVersion(13, 0).block_stats());
}
#[test]
fn the_focus_delta_map_moves_qp_between_blocks_around_the_mean() {
    let mut out = Vec::new();
    // H.264: a delta per macroblock, half a QP per importance step.
    focus_deltas(0, (32, 16), &[10, 0], (2, 1), &mut out).unwrap();
    assert_eq!(out, [-3, 3]);
    // A uniform map moves nothing.
    focus_deltas(0, (32, 16), &[7, 7], (2, 1), &mut out).unwrap();
    assert_eq!(out, [0, 0]);
    // HEVC's 32x32 CTBs each take the 64x64 block they lie in.
    focus_deltas(1, (128, 64), &[10, 0], (2, 1), &mut out).unwrap();
    assert_eq!(out, [-3, -3, 3, 3, -3, -3, 3, 3]);
    // A partial CTB at the edge takes the last block.
    focus_deltas(1, (100, 40), &[10, 0], (2, 1), &mut out).unwrap();
    assert_eq!(out.len(), 8);
    assert_eq!(out[3], 3);
    // AV1 is in q-index, four steps per QP.
    focus_deltas(2, (128, 64), &[10, 0], (2, 1), &mut out).unwrap();
    assert_eq!(out, [-10, 10]);
    // Values over 10 count as 10.
    focus_deltas(0, (32, 16), &[30, 0], (2, 1), &mut out).unwrap();
    assert_eq!(out, [-3, 3]);
    assert_eq!(delta_grid(1, 1920, 1080), (60, 34));
    assert_eq!(delta_grid(2, 1920, 1080), (30, 17));
    // A map of another size is refused.
    let error = focus_deltas(0, (32, 16), &[1, 2, 3], (3, 1), &mut out).unwrap_err();
    assert!(error.contains("3x1"), "{error}");
    assert!(focus_deltas(0, (32, 16), &[1], (2, 1), &mut out).is_err());
}
#[test]
fn d3d12_overlap_is_one_for_lowest_latency_and_two_by_default() {
    assert_eq!(d3d12_max_in_flight(true), 1);
    assert_eq!(d3d12_max_in_flight(false), 2);
    assert!((D3D12_MIN_IN_FLIGHT..=D3D12_MAX_IN_FLIGHT).contains(&d3d12_max_in_flight(true)));
    assert!((D3D12_MIN_IN_FLIGHT..=D3D12_MAX_IN_FLIGHT).contains(&d3d12_max_in_flight(false)));

    let balanced = tuning("", 1);
    assert!(!balanced.lowest_latency);
    assert_eq!(balanced.d3d12_max_in_flight(), 2);

    let lowest = tuning("stream_preset = lowest_latency\n", 1);
    assert!(lowest.lowest_latency);
    assert_eq!(lowest.d3d12_max_in_flight(), 1);

    let reference = tuning("stream_preset = reference\n", 1);
    assert!(!reference.lowest_latency);
    assert_eq!(reference.d3d12_max_in_flight(), 2);
}
#[test]
fn effective_multipass_downgrades_two_pass_only_when_guard_is_over_at_floor() {
    let over = frame_budget(4, (3840, 2160), 120., |_| false, 1, true);
    assert!(over.over_at_floor);
    assert_eq!(
        effective_multipass(MULTI_PASS_QUARTER_RES, true, over),
        MULTI_PASS_DISABLED
    );
    assert_eq!(
        effective_multipass(MULTI_PASS_FULL_RES, true, over),
        MULTI_PASS_DISABLED
    );
    assert_eq!(
        effective_multipass(MULTI_PASS_DISABLED, true, over),
        MULTI_PASS_DISABLED
    );
    // With the budget guard disabled, keep the user's configured multipass.
    assert_eq!(
        effective_multipass(MULTI_PASS_QUARTER_RES, false, over),
        MULTI_PASS_QUARTER_RES
    );
    assert_eq!(
        effective_multipass(MULTI_PASS_FULL_RES, false, over),
        MULTI_PASS_FULL_RES
    );
    // Within budget, keep quarter-res or full-res two-pass untouched.
    let fits = frame_budget(4, (1920, 1080), 60., |_| false, 1, true);
    assert!(!fits.over_at_floor);
    assert_eq!(
        effective_multipass(MULTI_PASS_QUARTER_RES, true, fits),
        MULTI_PASS_QUARTER_RES
    );
    assert_eq!(
        effective_multipass(MULTI_PASS_FULL_RES, true, fits),
        MULTI_PASS_FULL_RES
    );
}
#[test]
fn temporal_aq_is_strictly_gated_on_zero_lookahead_zero_b_frames_and_driver_cap() {
    assert!(temporal_aq_allowed(true, true, 0, 1));
    assert!(!temporal_aq_allowed(false, true, 0, 1));
    assert!(!temporal_aq_allowed(true, false, 0, 1));
    assert!(!temporal_aq_allowed(true, true, 1, 1));
    assert!(!temporal_aq_allowed(true, true, 0, 2));
    assert!(!temporal_aq_allowed(true, true, 0, 0));
}
#[test]
fn dpb_tracker_invalidates_only_retained_slots_and_avoids_unnecessary_idr_resets() {
    let mut refs = References::with_capacity(5);
    for frame in 1..=10 {
        refs.completed(frame, frame == 1);
    }
    assert_eq!(refs.dpb().valid_frames(), vec![6, 7, 8, 9, 10]);

    // First loss on frame 8 invalidates live retained frames [8, 9, 10], keeping anchors [6, 7].
    assert_eq!(
        refs.plan(8, 8, 5, true),
        Recovery::Invalidate { first: 8, last: 10 }
    );
    assert_eq!(refs.retained_in_range(8, 10), vec![8, 9, 10]);
    refs.applied(8, 10);
    assert_eq!(refs.dpb().valid_frames(), vec![6, 7]);

    // Subsequent frames 11 and 12 build on surviving anchor 7.
    refs.completed(11, false);
    refs.completed(12, false);
    assert_eq!(refs.dpb().valid_frames(), vec![6, 7, 11, 12]);

    // Overlapping feedback [8, 11]: arithmetic window (12 - 8 + 1 == 5 >= retained)
    // would force an unnecessary IDR, but DPB tracking sees anchors [6, 7] still live
    // and trims invalidation strictly to live DPB slots [11, 12].
    assert_eq!(
        refs.plan(8, 11, 5, true),
        Recovery::Invalidate {
            first: 11,
            last: 12
        }
    );
    assert_eq!(refs.retained_in_range(11, 12), vec![11, 12]);
    refs.applied(8, 12);
    assert_eq!(refs.dpb().valid_frames(), vec![6, 7]);

    // Frame 13 builds on anchor 7; delayed duplicate feedback [8, 11] stays AlreadyApplied.
    refs.completed(13, false);
    assert_eq!(refs.plan(8, 11, 5, true), Recovery::AlreadyApplied);

    // Losing frame 6 leaves zero valid anchors strictly older than 6 -> must request IDR.
    assert_eq!(refs.plan(6, 6, 5, true), Recovery::Idr);

    // A new IDR clears all prior GOP slots cleanly.
    refs.completed(14, true);
    assert_eq!(refs.dpb().valid_frames(), vec![14]);
    assert_eq!(refs.plan(12, 13, 5, true), Recovery::AlreadyApplied);
    assert_eq!(refs.plan(14, 14, 5, true), Recovery::Idr);
}
#[test]
fn dpb_tracker_ignores_stale_rfi_after_later_non_adjacent_invalidation_replaces_covered() {
    let mut refs = References::with_capacity(5);
    for frame in 1..=10 {
        refs.completed(frame, frame == 1);
    }
    // First invalidation removes [8, 9, 10]; anchors [6, 7] remain live.
    assert_eq!(
        refs.plan(8, 8, 5, true),
        Recovery::Invalidate { first: 8, last: 10 }
    );
    refs.applied(8, 10);

    // Frames 11..=13 build on surviving anchor 7.
    for frame in 11..=13 {
        refs.completed(frame, false);
    }
    // Non-adjacent invalidation on [12, 13] overwrites `covered` (was 8..=10, now 12..=13).
    assert_eq!(
        refs.plan(12, 12, 5, true),
        Recovery::Invalidate {
            first: 12,
            last: 13
        }
    );
    refs.applied(12, 13);
    refs.completed(14, false);
    assert_eq!(refs.dpb().valid_frames(), vec![6, 7, 11, 14]);

    // Stale duplicate RFI for already-invalidated [8, 10] must return AlreadyApplied
    // instead of invalidating healthy newer frames [11, 14].
    assert_eq!(refs.plan(8, 10, 5, true), Recovery::AlreadyApplied);
    assert_eq!(refs.plan(8, 8, 5, true), Recovery::AlreadyApplied);

    // Feedback that reaches a still-live frame (11) still invalidates from 11 onward.
    assert_eq!(
        refs.plan(8, 11, 5, true),
        Recovery::Invalidate {
            first: 11,
            last: 14
        }
    );
}
