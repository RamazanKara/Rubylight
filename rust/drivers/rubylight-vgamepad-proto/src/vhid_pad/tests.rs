// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT

//! Unit tests, static INF security lint, and deterministic fuzz test for [`super`].

extern crate std;

use std::{path::Path, string::String, vec::Vec};

use super::*;

#[test]
fn pad_kinds_and_hwids_match_three_v1_identities() {
    assert_eq!(PadKind::ALL.len(), 3);
    assert_eq!(PadKind::DualSense.vid_pid(), (0x054C, 0x0CE6));
    assert_eq!(PadKind::DualSenseEdge.vid_pid(), (0x054C, 0x0DF2));
    assert_eq!(PadKind::SteamDeck.vid_pid(), (0x28DE, 0x1205));
    assert_eq!(PadKind::SteamDeck.version(), 0x0300);
    assert_eq!(PadKind::SteamDeck.product(), "Steam Deck Controller");

    // Edge must resolve before plain DualSense despite prefix overlap.
    assert_eq!(
        pad_kind_from_hwids("RL_DUALSENSEEDGE\0USB\\VID_054C&PID_0DF2&MI_03\0"),
        Some(PadKind::DualSenseEdge)
    );
    assert_eq!(
        pad_kind_from_hwids("rl_dualsense\0USB\\VID_054C&PID_0CE6&MI_03\0"),
        Some(PadKind::DualSense)
    );
    assert_eq!(
        pad_kind_from_hwids("rl_steamdeck\0USB\\VID_28DE&PID_1205&MI_02\0"),
        Some(PadKind::SteamDeck)
    );
    assert_eq!(pad_kind_from_hwids("USB\\VID_045E&PID_0B13"), None);

    // Report descriptors are non-empty, end with End Collection (0xC0), and both PlayStation
    // descriptors declare feature 0x84 with 63 payload bytes (0x95, 0x3F).
    for kind in PadKind::ALL {
        let rdesc = kind.report_descriptor();
        assert!(!rdesc.is_empty());
        assert_eq!(*rdesc.last().unwrap(), 0xC0);
        let hdesc = kind.hid_descriptor();
        assert_eq!(
            u16::from_le_bytes([hdesc[7], hdesc[8]]) as usize,
            rdesc.len()
        );
        assert!(report_valid_for_kind(kind, kind.neutral_report()));
        if kind.is_dualsense_family() {
            assert!(
                rdesc
                    .windows(8)
                    .any(|w| w == [0x85, 0x84, 0x09, 0x2C, 0x95, 0x3F, 0xB1, 0x02]),
                "{kind:?} descriptor must declare 63-byte feature 0x84"
            );
        }
    }
}

#[test]
fn serials_and_container_ids_are_distinct_across_kinds_and_slots() {
    let mut seen_serials = Vec::new();
    let mut seen_containers = Vec::new();
    for kind in PadKind::ALL {
        for idx in 0..8u8 {
            let mut buf = [0u8; 16];
            let n = format_pad_serial(kind, idx, &mut buf);
            let s = core::str::from_utf8(&buf[..n]).unwrap();
            assert!(
                !s.starts_with("PF"),
                "Steam rejects PF-prefixed Deck serials"
            );
            assert!(!seen_serials.iter().any(|x| x == s), "duplicate serial {s}");
            seen_serials.push(String::from(s));

            let cid = kind.container_id(idx);
            assert_ne!(cid, 0x0000_0000_0000_0000_FFFF_FFFF_FFFF_FFFF);
            assert!(!seen_containers.contains(&cid));
            seen_containers.push(cid);
        }
    }
}

#[test]
fn random_mailbox_suffix_validation_and_formatting() {
    let raw = [
        0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32,
        0x10,
    ];
    let name = format_mailbox_name(&raw);
    let name_str = core::str::from_utf8(&name).unwrap();
    assert_eq!(
        name_str,
        "Global\\rlvhid-boot-0123456789abcdeffedcba9876543210"
    );

    let parsed = format_mailbox_name_from_hex("0123456789ABCDEFFEDCBA9876543210\0").unwrap();
    assert_eq!(parsed, name);

    assert!(format_mailbox_name_from_hex("0").is_none());
    assert!(format_mailbox_name_from_hex("../0123456789abcdef0123456789abc").is_none());
    assert!(format_mailbox_name_from_hex("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_none());
    assert!(format_mailbox_name_from_hex("0123456789abcdeffedcba98765432100").is_none());

    assert_eq!(parse_pad_index_location("RubylightVhidPad:0"), Some(0));
    assert_eq!(parse_pad_index_location("RubylightVhidPad:15"), Some(15));
    assert_eq!(parse_pad_index_location("RubylightVhidPad:16"), None);
    assert_eq!(parse_pad_index_location("WrongPrefix:0"), None);
}

/// Review C2 + Blocker #3: Reject non-SY-only owner/DACL BEFORE mapping, close handle ONLY on
/// adoption, and enforce one-shot adoption.
#[test]
fn mailbox_enforces_local_system_security_one_shot_and_close_policy() {
    let mut state = MailboxState::new(3, 4242);
    let mut boot = PadBootstrap::default();

    assert_eq!(state.evaluate(&boot), MailboxVerdict::WaitingForHost);

    boot.magic = BOOT_MAGIC;
    boot.host_proto = VHID_PROTO_VERSION + 1;
    assert_eq!(
        state.evaluate(&boot),
        MailboxVerdict::ProtoMismatch {
            host_proto: VHID_PROTO_VERSION + 1
        }
    );

    boot.host_proto = VHID_PROTO_VERSION;
    boot.data_handle = 0x100;
    boot.handle_pid = 9999;
    boot.handle_seq = 1;
    assert_eq!(state.evaluate(&boot), MailboxVerdict::NoNewDelivery);

    // Untrusted owner or permissive DACL is rejected BEFORE mapping and handle is NOT closed.
    boot.handle_pid = 4242;
    assert_eq!(
        state.evaluate(&boot),
        MailboxVerdict::InspectHandle {
            handle: 0x100,
            seq: 1
        }
    );
    let mut mapped_called = false;
    let res = state.verify_and_adopt(1, SectionSecurity::Untrusted, || {
        mapped_called = true;
        Some(SectionHeader {
            magic: PAD_MAGIC,
            pad_index: 3,
            mapped_len: PAD_SHM_SIZE,
        })
    });
    assert_eq!(res, AdoptResult::RejectedSecurity);
    assert!(
        !res.should_close_handle(),
        "must NEVER close rejected handles"
    );
    assert!(!mapped_called, "must NEVER map an untrusted section");
    assert!(!state.is_adopted());

    // Wrong pad_index inside a SY-only section is also rejected without closing handle.
    boot.handle_seq = 2;
    let res = state.verify_and_adopt(2, SectionSecurity::LocalSystemOnly, || {
        Some(SectionHeader {
            magic: PAD_MAGIC,
            pad_index: 7,
            mapped_len: PAD_SHM_SIZE,
        })
    });
    assert_eq!(res, AdoptResult::RejectedHeader);
    assert!(!res.should_close_handle());
    assert!(!state.is_adopted());

    // Legitimate SY-only delivery succeeds once and permits closing the duplicated handle.
    boot.handle_seq = 3;
    boot.data_handle = 0x200;
    assert_eq!(
        state.evaluate(&boot),
        MailboxVerdict::InspectHandle {
            handle: 0x200,
            seq: 3
        }
    );
    let res = state.verify_and_adopt(3, SectionSecurity::LocalSystemOnly, || {
        Some(SectionHeader {
            magic: PAD_MAGIC,
            pad_index: 3,
            mapped_len: PAD_SHM_SIZE,
        })
    });
    assert_eq!(res, AdoptResult::Adopted);
    assert!(res.should_close_handle());
    assert!(state.is_adopted());

    // One-shot invariant: a second delivery cannot overwrite CHANNEL.data or close any handle.
    boot.handle_seq = 4;
    boot.data_handle = 0x300;
    assert_eq!(state.evaluate(&boot), MailboxVerdict::AlreadyAdopted);
    let second = state.verify_and_adopt(4, SectionSecurity::LocalSystemOnly, || {
        panic!("must not re-map after adoption")
    });
    assert_eq!(second, AdoptResult::RejectedAlreadyAdopted);
    assert!(!second.should_close_handle());
}

/// Blocker #4 + Recheck #2 + Med #16: Caller-bound challenge-based ChannelProof (handles both
/// non-zero `WDFFILEOBJECT` isolation AND stripped `file_key == 0` fallback without DoS),
/// Steam Deck 65-byte SET_FEATURE handling, and `0xEB`-only forwarding.
#[test]
fn challenge_proof_binds_caller_handles_zero_fallback_and_ignores_game_features() {
    let mut state = FeatureState::new();
    let challenge = [
        0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6, 0x07, 0x18, 0x29, 0x3A, 0x4B, 0x5C, 0x6D, 0x7E, 0x8F,
        0x90,
    ];
    let wrong = [0xFFu8; 16];
    const HOST_FILE: usize = 0x1001;
    const OTHER_FILE: usize = 0x2002;

    // 1. DualSense / DualSense Edge with distinct non-zero WDFFILEOBJECT handles.
    for kind in [PadKind::DualSense, PadKind::DualSenseEdge] {
        assert_eq!(
            state.on_get_feature(
                HOST_FILE,
                false,
                kind,
                HID_FEATURE_REPORT_CHANNEL_PROOF,
                2,
                777
            ),
            GetFeatureAction::AccessDenied
        );
        let mut bad_set = [0u8; 64];
        bad_set[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
        bad_set[1..17].copy_from_slice(&wrong);
        assert_eq!(
            state.on_set_feature(OTHER_FILE, false, Some(challenge), kind, &bad_set),
            SetFeatureAction::DeniedProof
        );
        let mut zero_set = [0u8; 64];
        zero_set[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
        assert_eq!(
            state.on_set_feature(HOST_FILE, false, Some([0u8; 16]), kind, &zero_set),
            SetFeatureAction::DeniedProof
        );
        let mut ok_set = [0u8; 64];
        ok_set[0] = HID_FEATURE_REPORT_CHANNEL_PROOF;
        ok_set[1..17].copy_from_slice(&challenge);
        assert_eq!(
            state.on_set_feature(HOST_FILE, false, Some(challenge), kind, &ok_set),
            SetFeatureAction::ArmedProof { written: 64 }
        );
        // Another caller's GET_FEATURE(0x84) between SET and GET is refused WITHOUT spoiling host!
        assert_eq!(
            state.on_get_feature(
                OTHER_FILE,
                false,
                kind,
                HID_FEATURE_REPORT_CHANNEL_PROOF,
                2,
                777
            ),
            GetFeatureAction::AccessDenied
        );
        assert_eq!(
            state.on_set_feature(OTHER_FILE, false, Some(challenge), kind, &bad_set),
            SetFeatureAction::DeniedProof
        );
        match state.on_get_feature(
            HOST_FILE,
            false,
            kind,
            HID_FEATURE_REPORT_CHANNEL_PROOF,
            2,
            777,
        ) {
            GetFeatureAction::Reply { len: 64, reply } => {
                let proof = ChannelProof::from_ps_feature_report(&reply).unwrap();
                assert_eq!(proof.check(2), Ok(777));
            }
            other => panic!("unexpected DualSense proof action: {other:?}"),
        }
        // One-shot for bound handle.
        assert_eq!(
            state.on_get_feature(
                HOST_FILE,
                false,
                kind,
                HID_FEATURE_REPORT_CHANNEL_PROOF,
                2,
                777
            ),
            GetFeatureAction::AccessDenied
        );

        // When mshidumdf strips WDFFILEOBJECT (`0`), `0x84` stays armed until adoption so a
        // spinner cannot DoS the host, and turns off immediately once adopted.
        assert_eq!(
            state.on_set_feature(0, false, Some(challenge), kind, &ok_set),
            SetFeatureAction::ArmedProof { written: 64 }
        );
        for _ in 0..2 {
            match state.on_get_feature(0, false, kind, HID_FEATURE_REPORT_CHANNEL_PROOF, 2, 777) {
                GetFeatureAction::Reply { len: 64, reply } => {
                    assert_eq!(
                        ChannelProof::from_ps_feature_report(&reply)
                            .unwrap()
                            .check(2),
                        Ok(777)
                    );
                }
                other => panic!("spinner DoS broke 0x84 fallback: {other:?}"),
            }
        }
        // Once adopted, proof is permanently closed and GET_FEATURE(0x84) falls through to the
        // shared `ds5_profile` zeroed stub `[0x84, 0, ...]` (never RLCP), while SET_FEATURE(0x84)
        // stays permanently DeniedProof.
        match state.on_get_feature(0, true, kind, HID_FEATURE_REPORT_CHANNEL_PROOF, 2, 777) {
            GetFeatureAction::Reply { len: 64, reply } => {
                assert_eq!(reply[0], HID_FEATURE_REPORT_CHANNEL_PROOF);
                assert!(
                    reply[1..].iter().all(|&b| b == 0),
                    "post-adoption 0x84 must be zeroed"
                );
                assert!(
                    ChannelProof::from_ps_feature_report(&reply)
                        .unwrap()
                        .check(2)
                        .is_err()
                );
            }
            other => panic!("unexpected post-adoption 0x84 action: {other:?}"),
        }
        assert_eq!(
            state.on_set_feature(HOST_FILE, true, Some(challenge), kind, &ok_set),
            SetFeatureAction::DeniedProof
        );
    }

    // 2. Steam Deck: bound WDFFILEOBJECT keeps Steam completely isolated between SET and GET.
    let mut deck_proof = [0u8; 65];
    deck_proof[0] = 0x00;
    deck_proof[1..3].copy_from_slice(&DECK_PROOF_CMD);
    deck_proof[3..19].copy_from_slice(&challenge);
    assert_eq!(
        state.on_set_feature(
            HOST_FILE,
            false,
            Some(challenge),
            PadKind::SteamDeck,
            &deck_proof
        ),
        SetFeatureAction::ArmedProof { written: 65 }
    );

    // Interleaved 65-byte Steam command (0x83) and GET_FEATURE on OTHER_FILE must get normal
    // Steam attributes and MUST NOT steal or spoil HOST_FILE's armed proof!
    let mut attr_cmd = [0u8; 65];
    attr_cmd[1] = 0x83;
    attr_cmd[64] = 0x5A;
    assert_eq!(
        state.on_set_feature(
            OTHER_FILE,
            false,
            Some(challenge),
            PadKind::SteamDeck,
            &attr_cmd
        ),
        SetFeatureAction::Ack { written: 65 }
    );
    assert_eq!(
        state.last_steam_set[63], 0x5A,
        "64th payload byte preserved"
    );
    match state.on_get_feature(OTHER_FILE, false, PadKind::SteamDeck, 0, 5, 888) {
        GetFeatureAction::Reply { len: 64, reply } => {
            assert_eq!(reply[0], 0x83, "Steam gets its normal 0x83 reply");
            assert!(ChannelProof::from_deck_feature_reply(&reply).is_none());
        }
        other => panic!("unexpected Steam reply: {other:?}"),
    }

    for ignored_cmd in [0x8Fu8, 0xEAu8] {
        let cmd = [0x00, ignored_cmd, 0x04, 0x10, 0x20];
        assert_eq!(
            state.on_set_feature(OTHER_FILE, false, Some(challenge), PadKind::SteamDeck, &cmd),
            SetFeatureAction::Ack { written: 5 }
        );
    }

    let rumble_cmd = [0x00, 0xEB, 0x07, 0x00, 0x00, 0x00, 0x11, 0x22, 0x33, 0x44];
    assert!(matches!(
        state.on_set_feature(
            OTHER_FILE,
            false,
            Some(challenge),
            PadKind::SteamDeck,
            &rumble_cmd
        ),
        SetFeatureAction::ForwardToHost {
            written: 10,
            len: 64,
            ..
        }
    ));

    // Host GET_FEATURE on HOST_FILE still receives intact ChannelProof!
    match state.on_get_feature(HOST_FILE, false, PadKind::SteamDeck, 0, 5, 888) {
        GetFeatureAction::Reply { len: 64, reply } => {
            let proof = ChannelProof::from_deck_feature_reply(&reply).unwrap();
            assert_eq!(proof.check(5), Ok(888));
        }
        other => panic!("host Steam Deck proof was clobbered: {other:?}"),
    }
    match state.on_get_feature(HOST_FILE, false, PadKind::SteamDeck, 0, 5, 888) {
        GetFeatureAction::Reply { reply, .. } => {
            assert!(ChannelProof::from_deck_feature_reply(&reply).is_none());
        }
        other => panic!("unexpected follow-up reply: {other:?}"),
    }
    assert_eq!(
        state.on_set_feature(
            HOST_FILE,
            true,
            Some(challenge),
            PadKind::SteamDeck,
            &deck_proof
        ),
        SetFeatureAction::DeniedProof
    );
}

#[test]
fn heartbeat_monitor_ignores_sleep_gaps_but_catches_awake_hang() {
    let mut mon = HeartbeatMonitor::new(10);
    // Normal awake polls with advancing heartbeat stay alive.
    assert!(mon.observe(11, 8));
    assert!(mon.observe(12, 8));
    // PC sleeps for 30 seconds while WUDFHost is suspended: MUST NOT trip dead on wake!
    assert!(mon.observe(12, 30_000));
    assert!(mon.observe(12, 100));
    // Driver restarts tick_loop and bumps heartbeat.
    assert!(mon.observe(13, 16));
    // Driver actually wedges while awake (continuous 100 ms polls for > 1000 ms).
    for _ in 0..10 {
        assert!(mon.observe(13, 100));
    }
    assert!(!mon.observe(13, 100), "awake hang > 1 s must be detected");
}

/// Review C3: Clamped lengths + bounded per-window output rate limiting + coalesced stop flush.
#[test]
fn output_rate_limiter_clamps_lengths_and_bounds_floods() {
    assert_eq!(clamp_report_len(0), 0);
    assert_eq!(clamp_report_len(48), 48);
    assert_eq!(clamp_report_len(64), 64);
    assert_eq!(clamp_report_len(4096), 64);
    assert_eq!(clamp_feature_len(65), 65);
    assert_eq!(clamp_feature_len(4096), 65);

    let mut limiter = OutputRateLimiter::new();
    let mut published = 0u32;
    let oversized = [0x02u8; 256];

    for i in 0..500u32 {
        let mut pkt = oversized;
        pkt[3] = (i & 0xFF) as u8;
        match limiter.admit(1_000, &pkt) {
            OutputAdmit::PublishNow { len, .. } => {
                assert_eq!(len, 64, "oversized write must clamp to 64");
                published += 1;
            }
            OutputAdmit::Coalesced => {}
            OutputAdmit::Empty => panic!("non-empty packet"),
        }
    }
    assert_eq!(published, MAX_OUTPUT_REPORTS_PER_WINDOW);
    assert_eq!(
        limiter.suppressed_total,
        u64::from(500 - MAX_OUTPUT_REPORTS_PER_WINDOW)
    );

    let stop = [0x02, 0x01, 0x00, 0x00, 0x00];
    assert_eq!(limiter.admit(2_000, &stop), OutputAdmit::Coalesced);
    assert!(limiter.flush_due(3_500).is_none());
    let (flushed_len, flushed_buf) = limiter.flush_due(5_000).expect("coalesced stop must flush");
    assert_eq!(flushed_len, stop.len());
    assert_eq!(&flushed_buf[..flushed_len], &stop);
}

#[test]
fn pad_shm_seqlock_and_56_slot_ring_wrap_and_overflow() {
    let mut shm = PadShmBuffer::new();
    shm.stamp_host(PadKind::DualSenseEdge, 2);
    assert_eq!(shm.header().magic, PAD_MAGIC);
    assert_eq!(shm.header().pad_index, 2);
    assert_eq!(
        read_u32_le(&shm.bytes, offsets::SHM_OUT_RING_LEN),
        OUT_RING_LEN
    );

    let mut report = *PadKind::DualSenseEdge.neutral_report();
    report[10] = EDGE_BTN_BACK_RIGHT | EDGE_BTN_FN_LEFT;
    shm.publish_input(&report);
    assert_eq!(shm.read_input(), Some(report));

    write_u32_le(&mut shm.bytes, offsets::SHM_INPUT_GEN, 3);
    assert_eq!(shm.read_input(), None);
    write_u32_le(&mut shm.bytes, offsets::SHM_INPUT_GEN, 4);
    assert_eq!(shm.read_input(), Some(report));

    // Lossless 56-slot output ring round-trip (no legacy single-slot double delivery!).
    let mut cursor = OutputRingCursor::new();
    for i in 0..OUT_RING_LEN {
        shm.publish_output(&[0x02, 0x01, 0x00, i as u8, 0x00]);
    }
    let mut seen = Vec::new();
    let overflow = cursor.drain_slice(&shm.bytes, |r| seen.push(r[3]));
    assert!(!overflow);
    assert_eq!(seen.len(), OUT_RING_LEN_USIZE);
    assert_eq!(seen[0], 0);
    assert_eq!(seen[OUT_RING_LEN_USIZE - 1], (OUT_RING_LEN - 1) as u8);

    // Overflow past 56 slots sets overflow=true and keeps the newest 56 reports.
    for i in 0..(OUT_RING_LEN + 10) {
        shm.publish_output(&[0x02, 0x01, 0x00, (100 + i) as u8, 0x00]);
    }
    seen.clear();
    let overflow = cursor.drain_slice(&shm.bytes, |r| seen.push(r[3]));
    assert!(overflow);
    assert_eq!(seen.len(), OUT_RING_LEN_USIZE);
    assert_eq!(seen[0], 110);
    assert_eq!(seen[OUT_RING_LEN_USIZE - 1], 165);
}

#[test]
fn dualsense_uses_single_ds5_profile_table_and_refuses_firmware_update_sets() {
    let mut state = FeatureState::new();
    let ds5_expected = dualsense_feature_state(PadKind::DualSense, 3, true);

    // 273-byte RL#601 wired DualSense descriptor, exact match with ds5_profile.
    assert_eq!(PadKind::DualSense.report_descriptor().len(), 273);
    assert_eq!(
        PadKind::DualSense.report_descriptor(),
        ds5_profile::REPORT_DESCRIPTOR
    );

    // All 20 declared DualSense feature reports match ds5_profile::get_feature byte-for-byte.
    let declared_ids: [(u8, usize); 20] = [
        (0x05, 41),
        (0x08, 48),
        (0x09, 20),
        (0x0A, 27),
        (0x20, 64),
        (0x21, 5),
        (0x22, 64),
        (0x80, 64),
        (0x81, 64),
        (0x82, 10),
        (0x83, 64),
        (0x84, 64),
        (0x85, 3),
        (0xA0, 2),
        (0xE0, 64),
        (0xF0, 64),
        (0xF1, 64),
        (0xF2, 16),
        (0xF4, 64),
        (0xF5, 4),
    ];
    for (id, expected_len) in declared_ids {
        let mut expected_buf = [0u8; 64];
        let n = ds5_profile::get_feature(id, &mut expected_buf, &ds5_expected);
        assert_eq!(n, expected_len, "ds5_profile length mismatch for {id:#04x}");
        match state.on_get_feature(0x1001, true, PadKind::DualSense, id, 3, 777) {
            GetFeatureAction::Reply { len, reply } => {
                assert_eq!(len, expected_len, "vhid length mismatch for {id:#04x}");
                assert_eq!(
                    &reply[..len],
                    &expected_buf[..len],
                    "vhid payload diverged from ds5_profile for {id:#04x}"
                );
            }
            other => panic!("expected Reply for declared feature {id:#04x}, got {other:?}"),
        }
    }
    assert_eq!(
        state.on_get_feature(0x1001, true, PadKind::DualSense, 0xFE, 3, 777),
        GetFeatureAction::NotImplemented
    );

    // DualSense Edge reuses ds5_profile for shared IDs and preserves Edge 53-byte 0xF2 & 0x60..0x7B.
    match state.on_get_feature(0x1001, true, PadKind::DualSenseEdge, 0x20, 1, 777) {
        GetFeatureAction::Reply { len: 64, reply } => assert_eq!(reply, ds5_profile::FIRMWARE),
        other => panic!("unexpected Edge 0x20 reply: {other:?}"),
    }
    match state.on_get_feature(0x1001, true, PadKind::DualSenseEdge, 0xF2, 1, 777) {
        GetFeatureAction::Reply { len: 53, reply } => assert_eq!(reply[0], 0xF2),
        other => panic!("unexpected Edge 0xF2 reply: {other:?}"),
    }
    match state.on_get_feature(0x1001, true, PadKind::DualSenseEdge, 0x60, 1, 777) {
        GetFeatureAction::Reply { len: 64, reply } => assert_eq!(reply[0], 0x60),
        other => panic!("unexpected Edge 0x60 reply: {other:?}"),
    }

    // Firmware-update / manufacturing SET_FEATURE IDs are refused on both DualSense & Edge.
    for kind in [PadKind::DualSense, PadKind::DualSenseEdge] {
        for fw_id in [0xA0u8, 0xE0, 0xF0, 0xF1, 0xF2, 0xF4, 0xF5] {
            let mut req = [0u8; 64];
            req[0] = fw_id;
            assert_eq!(
                state.on_set_feature(0x1001, true, None, kind, &req),
                SetFeatureAction::Refused,
                "{kind:?} must refuse firmware-update SET_FEATURE {fw_id:#04x}"
            );
        }
        // Valid 0x08 control SET_FEATURE is accepted via ds5_profile::set_feature; bad 0x08 refused.
        let mut valid_08 = [0u8; 48];
        valid_08[0] = ds5_profile::FEATURE_CONTROL_ID;
        valid_08[1] = 2;
        assert_eq!(
            state.on_set_feature(0x1001, true, None, kind, &valid_08),
            SetFeatureAction::Ack { written: 48 }
        );
        let bad_08 = [ds5_profile::FEATURE_CONTROL_ID, 9, 0, 0];
        assert_eq!(
            state.on_set_feature(0x1001, true, None, kind, &bad_08),
            SetFeatureAction::Refused
        );
        // Undeclared ID refused.
        assert_eq!(
            state.on_set_feature(0x1001, true, None, kind, &[0xFE, 1, 2]),
            SetFeatureAction::Refused
        );
    }
}

#[test]
fn clock_stamping_and_deck_feature_replies() {
    let mut ds = *PadKind::DualSense.neutral_report();
    let mut out = [0u8; 48];
    out[0] = ds5_profile::OUTPUT_REPORT_ID;
    out[33..37].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    let host_ts = extract_dualsense_host_timestamp(PadKind::DualSense, &out).unwrap();
    assert_eq!(host_ts, 0x1234_5678);

    stamp_report_clock(PadKind::DualSense, &mut ds, 42, 10_000, host_ts);
    assert_eq!(ds[7], 42);
    assert_eq!(u32::from_le_bytes(ds[12..16].try_into().unwrap()), 42);
    assert_eq!(u32::from_le_bytes(ds[28..32].try_into().unwrap()), 30_000);
    assert_eq!(
        u32::from_le_bytes(ds[44..48].try_into().unwrap()),
        0x1234_5678
    );
    assert_eq!(u32::from_le_bytes(ds[49..53].try_into().unwrap()), 10_000);
    assert_eq!(ds[54], ds5_profile::USB_STATUS_PLUGGED);

    let mut deck = *PadKind::SteamDeck.neutral_report();
    stamp_report_clock(PadKind::SteamDeck, &mut deck, 99, 4_000, 0);
    assert_eq!(u32::from_le_bytes(deck[4..8].try_into().unwrap()), 99);

    let mut serial = [0u8; 16];
    let slen = format_pad_serial(PadKind::SteamDeck, 1, &mut serial);
    let attrs = deck_feature_reply(&[0x83], &serial[..slen]);
    assert_eq!(&attrs[..2], &[0x83, 0x2D]);
    let unit = deck_feature_reply(&[0xAE, 0x00, 0x01], &serial[..slen]);
    assert_eq!(&unit[..3], &[0xAE, 20, 0x01]);
    assert_eq!(&unit[3..3 + slen], &serial[..slen]);
}

/// Static security & declarative lint on `rubylight_vhid.inx` (Review C3, C4 & Blocker #12):
/// - Class=HIDClass, Win10 19041+ and Win11 22000+ sections, ProcessSharingDisabled
/// - Declarative `[RubylightVhid_Win10.NT.Filters]` (`AddFilter = WUDFRd`) — NO legacy `LowerFilters` AddReg!
/// - Ephemeral `rl_*` HWIDs only — ZERO `root\` devnode IDs.
#[test]
fn vhid_inf_satisfies_security_and_declarative_invariants() {
    let inf_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../rubylight-vgamepad/vhid/rubylight_vhid.inx");
    let inf = std::fs::read_to_string(&inf_path)
        .unwrap_or_else(|e| panic!("failed reading {}: {e}", inf_path.display()));
    let lower = inf.to_ascii_lowercase();

    assert!(inf.contains("Class       = HIDClass"), "must be HIDClass");
    assert!(
        inf.contains("NT$ARCH$.10.0...19041"),
        "must preserve Windows 10 19041+ support"
    );
    assert!(
        inf.contains("NT$ARCH$.10.0...22000"),
        "must include Windows 11 22000+ section"
    );
    assert!(
        inf.contains("[RubylightVhid_Win10.NT.Filters]"),
        "Win10 section must use declarative NT.Filters"
    );
    assert!(
        inf.contains("AddFilter = WUDFRd,,WUDFRd_LowerFilterPosition"),
        "Win10 section must register WUDFRd declaratively"
    );
    assert!(
        !lower.contains("lowerfilters"),
        "must NOT write legacy HKR,,\"LowerFilters\" registry keys"
    );
    assert!(
        inf.contains("UmdfHostProcessSharing     = ProcessSharingDisabled"),
        "each pad must isolate into its own WUDFHost"
    );
    assert!(inf.contains("PnpLockdown = 1"));
    for kind in PadKind::ALL {
        assert!(
            inf.contains(kind.hwid()),
            "INF missing hardware ID {}",
            kind.hwid()
        );
    }
    assert!(
        !lower.contains("root\\"),
        "INF must NEVER declare persistent root\\ devnode hardware IDs"
    );
}

/// Deterministic PRNG fuzz test exercising 50,000 arbitrary HID/mailbox/ring mutations on Linux.
#[test]
fn fuzz_vhid_protocol_and_state_machines() {
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let mut features = FeatureState::new();
    let mut limiter = OutputRateLimiter::new();
    let mut shm = PadShmBuffer::new();
    shm.stamp_host(PadKind::DualSense, 0);
    let mut cursor = OutputRingCursor::new();
    let mut mailbox = MailboxState::new(0, 1234);

    let secret_challenge = [
        0x42, 0x19, 0x88, 0x71, 0xDE, 0xAD, 0xBE, 0xEF, 0x13, 0x37, 0xC0, 0xDE, 0xFA, 0xCE, 0x55,
        0xAA,
    ];
    let mut now_us: u64 = 0;
    let mut scratch = [0u8; 256];

    for iter in 0..50_000u32 {
        let kind = PadKind::ALL[(next_u64() % 3) as usize];
        let is_adopted = (next_u64() & 15) == 0;
        let len = (next_u64() % 257) as usize;
        for b in &mut scratch[..len] {
            *b = (next_u64() & 0xFF) as u8;
        }
        let payload = &scratch[..len];

        // 1. SET_FEATURE + GET_FEATURE invariants (unauthenticated attacker never arms proof).
        let file_key = (next_u64() % 4) as usize;
        let set_act =
            features.on_set_feature(file_key, is_adopted, Some(secret_challenge), kind, payload);
        match set_act {
            SetFeatureAction::Ack { written } => {
                assert!(written <= MAX_SET_FEATURE_LEN);
            }
            SetFeatureAction::ArmedProof { .. } => {
                panic!("random payload forged 128-bit challenge (iter={iter})");
            }
            SetFeatureAction::DeniedProof | SetFeatureAction::Refused => {}
            SetFeatureAction::ForwardToHost {
                written,
                len: flen,
                report,
            } => {
                assert!(written <= MAX_SET_FEATURE_LEN);
                assert!(flen <= MAX_REPORT_LEN);
                if let OutputAdmit::PublishNow { len, report } =
                    limiter.admit(now_us, &report[..flen])
                {
                    assert!(len <= MAX_REPORT_LEN);
                    shm.publish_output(&report[..len]);
                }
            }
        }

        let report_id = (next_u64() & 0xFF) as u8;
        let get_act = features.on_get_feature(file_key, is_adopted, kind, report_id, 0, 1234);
        if let GetFeatureAction::Reply { reply, .. } = get_act {
            let ps_valid =
                ChannelProof::from_ps_feature_report(&reply).and_then(|p| p.check(0).ok());
            let deck_valid =
                ChannelProof::from_deck_feature_reply(&reply).and_then(|p| p.check(0).ok());
            assert!(
                ps_valid.is_none() && deck_valid.is_none(),
                "unauthenticated caller must NEVER observe a valid ChannelProof (iter={iter})"
            );
        }

        // 2. Output report clamping + bounded rate limiter.
        match limiter.admit(now_us, payload) {
            OutputAdmit::PublishNow { len, report } => {
                assert!(len > 0 && len <= MAX_REPORT_LEN);
                shm.publish_output(&report[..len]);
            }
            OutputAdmit::Empty => assert_eq!(len, 0),
            OutputAdmit::Coalesced => {}
        }
        if (iter & 31) == 0 {
            now_us = now_us.wrapping_add(REPORT_PERIOD_US);
            if let Some((flen, fbuf)) = limiter.flush_due(now_us) {
                assert!(flen <= MAX_REPORT_LEN);
                shm.publish_output(&fbuf[..flen]);
            }
            let _ = cursor.drain_slice(&shm.bytes, |r| {
                assert!(!r.is_empty() && r.len() <= MAX_REPORT_LEN);
            });
        }

        // 3. Mailbox security invariants.
        let boot = PadBootstrap {
            magic: if (next_u64() & 1) == 0 {
                BOOT_MAGIC
            } else {
                next_u64() as u32
            },
            host_proto: if (next_u64() & 1) == 0 {
                VHID_PROTO_VERSION
            } else {
                next_u64() as u32
            },
            data_handle: next_u64(),
            handle_pid: if (next_u64() & 1) == 0 {
                1234
            } else {
                next_u64() as u32
            },
            handle_seq: (next_u64() as u32).max(1),
            proof_challenge: secret_challenge,
            challenge_seq: 2,
            _reserved: 0,
        };
        let was_adopted = mailbox.is_adopted();
        if let MailboxVerdict::InspectHandle { seq, .. } = mailbox.evaluate(&boot) {
            assert!(
                !was_adopted,
                "evaluate must return AlreadyAdopted once adopted"
            );
            let sec = match next_u64() % 3 {
                0 => SectionSecurity::LocalSystemOnly,
                1 => SectionSecurity::Untrusted,
                _ => SectionSecurity::QueryFailed,
            };
            let res = mailbox.verify_and_adopt(seq, sec, || {
                assert_eq!(sec, SectionSecurity::LocalSystemOnly);
                Some(SectionHeader {
                    magic: if (next_u64() & 1) == 0 { PAD_MAGIC } else { 0 },
                    pad_index: (next_u64() % 2) as u32,
                    mapped_len: PAD_SHM_SIZE,
                })
            });
            if sec != SectionSecurity::LocalSystemOnly {
                assert_eq!(res, AdoptResult::RejectedSecurity);
                assert!(!res.should_close_handle());
            }
            assert_eq!(res.should_close_handle(), res == AdoptResult::Adopted);
        }
        if was_adopted {
            assert!(mailbox.is_adopted());
        }

        // 4. String & parser robustness.
        let mut sbuf = [0u8; 64];
        let _ = resolve_hid_string(kind, (next_u64() & 15) as u8, next_u64() as u16, &mut sbuf);
        if let Ok(text) = core::str::from_utf8(payload) {
            let _ = pad_kind_from_hwids(text);
            let _ = format_mailbox_name_from_hex(text);
            let _ = parse_pad_index_location(text);
        }
    }
}
