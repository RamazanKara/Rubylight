use super::*;
use alloc::vec::Vec;

/// An `ADD_FLAG_*` no version has.
const UNKNOWN_FLAG: u32 = 1 << 31;

#[test]
fn ioctl_codes_are_buffered_any_access_and_distinct() {
    assert_eq!(IOCTL_GET_INFO, 0x0022_2C00);
    for (i, a) in ALL_IOCTLS.iter().enumerate() {
        // METHOD_BUFFERED (0) and FILE_ANY_ACCESS (0) in the low and access bits.
        assert_eq!(a & 0b11, 0, "{a:#x}");
        assert_eq!((a >> 14) & 0b11, 0, "{a:#x}");
        assert_eq!(a >> 16, DEVICE_TYPE);
        for b in &ALL_IOCTLS[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // Outside both foreign drivers' 0x900 ranges.
    assert!(ALL_IOCTLS.iter().all(|c| function_of(*c) >= 0xB00));
}

#[test]
fn add_request_round_trips_at_fixed_offsets() {
    let request = AddRequest {
        session_id: 0x6000_1234_5678_9ABC,
        width: 3840,
        height: 2160,
        refresh_mhz: 239_760,
        preferred_monitor_id: 7,
        flags: ADD_FLAG_EXACT_ID,
        max_luminance_nits: 800,
        max_frame_avg_nits: 400,
        min_luminance_millinits: 50,
    };
    let bytes = request.encode();
    assert_eq!(bytes.len(), AddRequest::SIZE);
    assert_eq!(bytes[0..8], 0x6000_1234_5678_9ABCu64.to_le_bytes());
    assert_eq!(bytes[16..20], 239_760u32.to_le_bytes());
    assert_eq!(bytes[20..24], 7u32.to_le_bytes());
    assert_eq!(bytes[24..28], 1u32.to_le_bytes());
    assert_eq!(bytes[40..48], [0; 8]);
    assert_eq!(AddRequest::decode(&bytes), Ok(request));
}

#[test]
fn add_request_refuses_bad_sizes_and_fields() {
    let good = AddRequest {
        session_id: 1,
        width: 1920,
        height: 1080,
        refresh_mhz: 60_000,
        preferred_monitor_id: 0,
        flags: 0,
        max_luminance_nits: 0,
        max_frame_avg_nits: 0,
        min_luminance_millinits: 0,
    };
    let bytes = good.encode();
    assert_eq!(
        AddRequest::decode(&bytes[..40]),
        Err(WireError::Size {
            expected: 48,
            got: 40
        })
    );
    let mut longer = Vec::from(&bytes[..]);
    longer.push(0);
    assert!(AddRequest::decode(&longer).is_err());
    let mut reserved = bytes;
    reserved[44] = 1;
    assert_eq!(
        AddRequest::decode(&reserved),
        Err(WireError::Invalid("reserved"))
    );
    for (bad, field) in [
        (
            AddRequest {
                session_id: 0,
                ..good
            },
            "session id",
        ),
        (AddRequest { width: 0, ..good }, "mode"),
        (
            AddRequest {
                refresh_mhz: 999,
                ..good
            },
            "mode",
        ),
        (
            AddRequest {
                refresh_mhz: 1_000_001,
                ..good
            },
            "mode",
        ),
        (
            AddRequest {
                preferred_monitor_id: 16,
                ..good
            },
            "monitor id",
        ),
        (
            AddRequest {
                flags: UNKNOWN_FLAG,
                ..good
            },
            "flags",
        ),
    ] {
        assert_eq!(
            AddRequest::decode(&bad.encode()),
            Err(WireError::Invalid(field))
        );
    }
    // 480 Hz is a mode the driver serves.
    assert!(
        AddRequest {
            refresh_mhz: 480_000,
            ..good
        }
        .validate()
        .is_ok()
    );
    // Opting into the IddCx 1.11 D3D12 copy-queue swap chain round-trips cleanly.
    let d3d12 = AddRequest {
        flags: ADD_FLAG_EXACT_ID | ADD_FLAG_D3D12,
        ..good
    };
    assert_eq!(AddRequest::decode(&d3d12.encode()), Ok(d3d12));
    assert_eq!(CAP_D3D12_SWAP_CHAIN, 1 << 6);
    assert_eq!(
        CAP_D3D12_SWAP_CHAIN
            & (CAP_FRAME_RING
                | CAP_HDR
                | CAP_UPDATE_MODES
                | CAP_SCOPED_CLEAR
                | CAP_FENCE_RING
                | CAP_HARDWARE_CURSOR),
        0
    );
}

#[test]
fn only_a_driver_that_knows_the_copy_priority_is_asked_for_it() {
    let raised = AddRequest {
        flags: ADD_FLAG_EXACT_ID | ADD_FLAG_COPY_PRIORITY,
        ..fold_pair().add
    };
    assert_eq!(AddRequest::decode(&raised.encode()), Ok(raised));
    // Drivers up to 8.1.2 know the bits below and refuse a request with any other, so a host
    // looks for the capability first.
    let known_before = ADD_FLAG_EXACT_ID | ADD_FLAG_D3D12;
    assert_eq!(
        (
            ADD_FLAG_COPY_PRIORITY,
            ADD_FLAG_COPY_PRIORITY & known_before
        ),
        (1 << 2, 0)
    );
    let caps_before = CAP_ADD_PAIR | (CAP_ADD_PAIR - 1);
    assert_eq!(
        (CAP_COPY_PRIORITY, CAP_COPY_PRIORITY & caps_before),
        (1 << 8, 0)
    );
}

/// A foldable's cover screen first, its inner screen as the other one.
fn fold_pair() -> AddPairRequest {
    AddPairRequest {
        add: AddRequest {
            session_id: 0x6000_1234_5678_9ABC,
            width: 1972,
            height: 1248,
            refresh_mhz: 480_000,
            preferred_monitor_id: 7,
            flags: ADD_FLAG_EXACT_ID,
            max_luminance_nits: 800,
            max_frame_avg_nits: 320,
            min_luminance_millinits: 50,
        },
        other_width: 2448,
        other_height: 1848,
    }
}

#[test]
fn a_pair_request_is_the_plain_one_with_a_size_behind_it() {
    let pair = fold_pair();
    let bytes = pair.encode();
    assert_eq!(bytes.len(), 56);
    assert_eq!(bytes[..48], pair.add.encode());
    assert_eq!(bytes[48..], [0x90, 0x09, 0, 0, 0x38, 0x07, 0, 0]);
    assert_eq!(AddPairRequest::decode(&bytes), Ok(pair));
    // Neither verb takes the other's request.
    assert!(AddRequest::decode(&bytes).is_err());
    assert!(AddPairRequest::decode(&bytes[..48]).is_err());
}

#[test]
fn a_pair_request_refuses_what_the_plain_one_does_and_a_bad_other_size() {
    let good = fold_pair();
    let refused = |pair: AddPairRequest| match AddPairRequest::decode(&pair.encode()) {
        Err(WireError::Invalid(field)) => field,
        other => panic!("{other:?}"),
    };
    let plain = |add| AddPairRequest { add, ..good };
    let add = good.add;
    assert_eq!(
        refused(plain(AddRequest {
            flags: UNKNOWN_FLAG,
            ..add
        })),
        "flags"
    );
    assert_eq!(refused(plain(AddRequest { width: 0, ..add })), "mode");
    for (width, height) in [(0, 1848), (2448, 0), (16_385, 1848), (1972, 1248)] {
        let pair = AddPairRequest {
            other_width: width,
            other_height: height,
            ..good
        };
        assert_eq!(refused(pair), "other size", "{width}x{height}");
    }
    let mut reserved = good.encode();
    reserved[44] = 1;
    assert!(AddPairRequest::decode(&reserved).is_err());
}

#[test]
fn a_request_with_own_sizes_is_the_pair_request_with_a_list_behind_it() {
    use crate::own_sizes::{MAX_OWN_SIZES, OwnSize};
    assert_eq!(function_of(IOCTL_ADD_SIZES), 0xB11);
    let caps_before = CAP_DIRECT_RGB | (CAP_DIRECT_RGB - 1);
    assert_eq!((CAP_OWN_SIZES, CAP_OWN_SIZES & caps_before), (1 << 11, 0));
    let caps_before = CAP_OWN_SIZES | (CAP_OWN_SIZES - 1);
    assert_eq!(
        (CAP_LAST_PICTURE, CAP_LAST_PICTURE & caps_before),
        (1 << 12, 0)
    );
    let pair = fold_pair();
    let size = |width, height| OwnSize {
        width,
        height,
        refresh_mhz: 60_000,
    };
    let own = [size(1280, 1024), size(1281, 1024), size(640, 480)];
    let request = AddSizesRequest::new(pair.add, Some(pair.other()), &own);
    // An odd one never reaches the driver.
    assert_eq!(request.sizes(), [size(1280, 1024), size(640, 480)]);
    let bytes = request.encode();
    assert_eq!(bytes.len(), 156);
    assert_eq!(bytes[..56], pair.encode());
    assert_eq!(bytes[56..64], [2, 0, 0, 0, 0, 5, 0, 0]);
    assert_eq!(AddSizesRequest::decode(&bytes), Ok(request));
    let plain = AddSizesRequest::new(pair.add, None, &own);
    assert_eq!(plain.encode()[48..56], [0; 8]);
    assert_eq!(AddSizesRequest::decode(&plain.encode()), Ok(plain));
    let many = [size(1280, 1024); MAX_OWN_SIZES + 1];
    let full = AddSizesRequest::new(pair.add, None, &many);
    assert_eq!(full.sizes().len(), MAX_OWN_SIZES);

    let refused = |at: usize, value: u8| {
        let mut bytes = request.encode();
        bytes[at] = value;
        AddSizesRequest::decode(&bytes)
    };
    // More than there is room for, an odd width, and bytes behind the last size.
    for (at, value) in [(56, 9), (56, 1), (60, 1), (84, 1)] {
        assert_eq!(refused(at, value), Err(WireError::Invalid("own sizes")));
    }
    assert!(refused(44, 1).is_err(), "what the plain request refuses");
    assert!(AddRequest::decode(&bytes).is_err() && AddPairRequest::decode(&bytes).is_err());
}

#[test]
fn the_plain_create_request_keeps_its_bytes() {
    // What every installed driver and host exchange. The paired create must not move it.
    let mut expected = Vec::new();
    expected.extend(0x6000_1234_5678_9ABCu64.to_le_bytes());
    for field in [1972u32, 1248, 480_000, 7, 1, 800, 320, 50, 0, 0] {
        expected.extend(field.to_le_bytes());
    }
    assert_eq!(fold_pair().add.encode()[..], expected[..]);
    assert_eq!((IOCTL_ADD, IOCTL_ADD_PAIR), (0x0022_2C04, 0x0022_2C3C));
    let others = CAP_FRAME_RING
        | CAP_HDR
        | CAP_UPDATE_MODES
        | CAP_SCOPED_CLEAR
        | CAP_FENCE_RING
        | CAP_HARDWARE_CURSOR
        | CAP_D3D12_SWAP_CHAIN;
    assert_eq!((CAP_ADD_PAIR, CAP_ADD_PAIR & others), (1 << 7, 0));
}

#[test]
fn replies_round_trip() {
    let info = InfoReply {
        magic: INFO_MAGIC,
        protocol_version: crate::PROTOCOL_VERSION,
        watchdog_timeout_ms: 10_000,
        max_monitors: 16,
        max_ring_slots: ring::MAX_SLOTS as u32,
        caps: CAP_FRAME_RING | CAP_HDR | CAP_UPDATE_MODES,
        driver_version: 0x0001_0000,
    };
    let bytes = info.encode();
    assert_eq!(&bytes[..4], b"RLVD");
    assert_eq!(InfoReply::decode(&bytes), Ok(info));
    assert!(info.compatible());
    assert!(
        !InfoReply {
            protocol_version: 2,
            ..info
        }
        .compatible()
    );
    let mut foreign = bytes;
    foreign[0] = b'P';
    assert_eq!(
        InfoReply::decode(&foreign),
        Err(WireError::Invalid("driver magic"))
    );

    let add = AddReply {
        adapter_luid_low: 0x1234_5678,
        adapter_luid_high: -2,
        target_id: 262,
        monitor_id: 3,
        wudf_pid: 4242,
    };
    let bytes = add.encode();
    assert_eq!(bytes[4..8], (-2i32).to_le_bytes());
    assert_eq!(AddReply::decode(&bytes), Ok(add));
    assert!(
        AddReply::decode(
            &AddReply {
                target_id: 0,
                ..add
            }
            .encode()
        )
        .is_err()
    );

    let status = MonitorStatus {
        target_id: 262,
        monitor_id: 3,
        render_luid_low: 0xABCD,
        render_luid_high: 0,
        flags: MONITOR_ARRIVED
            | MONITOR_SWAP_CHAIN
            | MONITOR_RING
            | MONITOR_RING_OPEN
            | MONITOR_D3D12,
        surface_width: 2560,
        surface_height: 1440,
        surface_format: ring::FORMAT_RGBA16F,
        frames_acquired: 1 << 40,
        frames_pushed: 99,
        ring_generation: 4,
        width: 2560,
        height: 1440,
        refresh_mhz: 240_000,
    };
    let bytes = status.encode();
    assert_eq!(bytes[32..40], (1u64 << 40).to_le_bytes());
    assert_eq!(MonitorStatus::decode(&bytes), Ok(status));
}

#[test]
fn small_requests_round_trip_and_validate() {
    let session = SessionRequest { session_id: 9 };
    assert_eq!(SessionRequest::decode(&session.encode()), Ok(session));

    let clear = ClearFrameRingRequest {
        session_id: 9,
        generation: 4,
    };
    assert_eq!(ClearFrameRingRequest::decode(&clear.encode()), Ok(clear));
    let unnamed = ClearFrameRingRequest {
        generation: 0,
        ..clear
    };
    assert!(ClearFrameRingRequest::decode(&unnamed.encode()).is_err());

    let update = UpdateModesRequest {
        session_id: 9,
        width: 2560,
        height: 1409,
        refresh_mhz: 120_000,
    };
    assert_eq!(UpdateModesRequest::decode(&update.encode()), Ok(update));
    assert!(
        UpdateModesRequest::decode(
            &UpdateModesRequest {
                height: 0,
                ..update
            }
            .encode()
        )
        .is_err()
    );

    let pin = RenderAdapterRequest {
        luid_low: 0xD00D,
        luid_high: 1,
    };
    assert_eq!(RenderAdapterRequest::decode(&pin.encode()), Ok(pin));
    assert!(
        RenderAdapterRequest::decode(
            &RenderAdapterRequest {
                luid_low: 0,
                luid_high: 0
            }
            .encode()
        )
        .is_err()
    );
}

fn ring_request() -> SetFrameRingRequest {
    let mut textures = [0; ring::MAX_SLOTS];
    textures[..3].copy_from_slice(&[0x104, 0x108, 0x10C]);
    SetFrameRingRequest {
        session_id: 0x6000_0000_0000_0042,
        generation: 2,
        slot_count: 3,
        width: 1920,
        height: 1080,
        format: ring::FORMAT_BGRA8,
        header_bytes: ring::SECTION_BYTES as u32,
        adapter_luid_low: 0xC0FFEE,
        adapter_luid_high: 0,
        header_section: 0x200,
        event: 0x204,
        textures,
    }
}

#[test]
fn frame_ring_request_round_trips_at_fixed_offsets() {
    let request = ring_request();
    let bytes = request.encode();
    assert_eq!(bytes.len(), 128);
    assert_eq!(bytes[8..12], 2u32.to_le_bytes());
    assert_eq!(bytes[24..28], 87u32.to_le_bytes());
    assert_eq!(bytes[40..48], 0x200u64.to_le_bytes());
    assert_eq!(bytes[48..56], 0x204u64.to_le_bytes());
    assert_eq!(bytes[56..64], 0x104u64.to_le_bytes());
    assert_eq!(bytes[72..80], 0x10Cu64.to_le_bytes());
    assert_eq!(bytes[80..128], [0; 48]);
    assert_eq!(SetFrameRingRequest::decode(&bytes), Ok(request));
    let handles: Vec<u64> = request.handles().collect();
    assert_eq!(handles, [0x200, 0x204, 0x104, 0x108, 0x10C]);
}

#[test]
fn frame_ring_request_refuses_inconsistent_rings() {
    let good = ring_request();
    let mut gap = good;
    gap.textures[1] = 0;
    let mut extra = good;
    extra.textures[5] = 0x300;
    let cases = [
        (
            SetFrameRingRequest {
                generation: 0,
                ..good
            },
            "generation",
        ),
        (
            SetFrameRingRequest {
                generation: 1 << 24,
                ..good
            },
            "generation",
        ),
        (
            SetFrameRingRequest {
                slot_count: 1,
                ..good
            },
            "slot count",
        ),
        (
            SetFrameRingRequest {
                slot_count: 9,
                ..good
            },
            "slot count",
        ),
        (SetFrameRingRequest { width: 0, ..good }, "size"),
        (SetFrameRingRequest { format: 28, ..good }, "format"),
        (
            SetFrameRingRequest {
                header_bytes: 64,
                ..good
            },
            "header size",
        ),
        (SetFrameRingRequest { event: 0, ..good }, "handle"),
        (gap, "textures"),
        (extra, "textures"),
    ];
    for (bad, field) in cases {
        assert_eq!(
            SetFrameRingRequest::decode(&bad.encode()),
            Err(WireError::Invalid(field)),
            "{field}"
        );
    }
    // FP16 is the HDR desktop's format.
    assert!(
        SetFrameRingRequest {
            format: ring::FORMAT_RGBA16F,
            ..good
        }
        .validate()
        .is_ok()
    );
}

fn native_color(hdr: bool) -> [u32; 20] {
    let mut values = [0; 20];
    let mode = u32::from(hdr);
    values[..9].copy_from_slice(&[1920, 1080, 1920, 1080, mode, mode, 1 + mode, 0, mode]);
    values[9] = 1.25f32.to_bits();
    values[10] = 1f32.to_bits();
    values[19] = 10f32.to_bits();
    values
}

#[test]
fn direct_ring_is_explicit_and_backward_compatible() {
    assert_eq!(function_of(IOCTL_SET_DIRECT_RING), 0xB10);
    assert_eq!(CAP_DIRECT_RGB, 1 << 10);
    assert_eq!(ring::STATUS_DIRECT_UNAVAILABLE, 8);
    for (hdr, source, target) in [
        (false, ring::FORMAT_BGRA8, 103),
        (true, ring::FORMAT_RGBA16F, 104),
    ] {
        let conversion = DirectRgb::new(native_color(hdr)).unwrap();
        assert_eq!(conversion.target_format(), target);
        assert_eq!(conversion.source_format(), source);
        let fenced = SetFenceRingRequest {
            ring: SetFrameRingRequest {
                format: source,
                ..ring_request()
            },
            written_fence: 0x208,
            released_fence: 0x20c,
        };
        let mut request = SetDirectRingRequest { fenced, conversion };
        let bytes = request.encode();
        assert_eq!(bytes.len(), 232);
        assert_eq!(bytes[..152], fenced.encode());
        assert_eq!(bytes[152..156], 1920u32.to_le_bytes());
        assert!(request.handles().eq(fenced.handles()));
        assert_eq!(SetDirectRingRequest::decode(&bytes), Ok(request));
        assert!(SetFenceRingRequest::decode(&bytes).is_err());
        assert!(SetDirectRingRequest::decode(&fenced.encode()).is_err());
        request.fenced.ring.width += 2;
        assert!(request.validate().is_err());
        assert!(SetDirectRingRequest::decode(&request.encode()).is_err());
        request.fenced = fenced;
        request.fenced.ring.format = if hdr {
            ring::FORMAT_BGRA8
        } else {
            ring::FORMAT_RGBA16F
        };
        assert!(SetDirectRingRequest::decode(&request.encode()).is_err());
        request.fenced = fenced;
        request.fenced.released_fence = fenced.ring.textures[0];
        assert!(SetDirectRingRequest::decode(&request.encode()).is_err());
    }
}

#[test]
fn direct_rejects_non_native_color_and_unavailable_inputs() {
    for hdr in [false, true] {
        for index in 0..20 {
            let mut values = native_color(hdr);
            values[index] = match index {
                0..=3 => values[index] + 2,
                4 | 5 | 8 => 1 - values[index],
                6 => {
                    if hdr {
                        1
                    } else {
                        3
                    }
                }
                7 | 17 => 2,
                9 => f32::NAN.to_bits(),
                10 => 0,
                19 => f32::INFINITY.to_bits(),
                _ => 1,
            };
            assert!(DirectRgb::new(values).is_err(), "accepted word {index}");
        }
        for size in [0, 1, 1079, modes::MAX_DIMENSION + 2] {
            let mut values = native_color(hdr);
            values[0] = size;
            values[2] = size;
            assert!(DirectRgb::new(values).is_err());
        }
        let mut full = native_color(hdr);
        full[7] = 1;
        full[17] = 1;
        assert_eq!(DirectRgb::new(full).unwrap().values(), &full);
    }
}

#[test]
fn fence_ring_request_extends_the_ring_request() {
    let request = SetFenceRingRequest {
        ring: ring_request(),
        written_fence: 0x300,
        released_fence: 0x304,
    };
    let bytes = request.encode();
    assert_eq!(bytes.len(), 152);
    assert_eq!(bytes[..128], ring_request().encode());
    assert_eq!(bytes[128..136], 0x300u64.to_le_bytes());
    assert_eq!(bytes[136..144], 0x304u64.to_le_bytes());
    assert_eq!(bytes[144..152], [0; 8]);
    assert_eq!(SetFenceRingRequest::decode(&bytes), Ok(request));
    let handles: Vec<u64> = request.handles().collect();
    assert_eq!(handles, [0x200, 0x204, 0x104, 0x108, 0x10C, 0x300, 0x304]);
    // A keyed-mutex request is not a fence ring request, nor the other way round: an
    // older driver refuses the fence ring by its size, never misreads it.
    assert!(SetFenceRingRequest::decode(&ring_request().encode()).is_err());
    assert!(SetFrameRingRequest::decode(&bytes).is_err());
    let mut reserved = bytes;
    reserved[150] = 1;
    assert_eq!(
        SetFenceRingRequest::decode(&reserved),
        Err(WireError::Invalid("reserved"))
    );
    for (written_fence, released_fence) in [(0, 0x304), (0x300, 0), (0x300, 0x300)] {
        let bad = SetFenceRingRequest {
            written_fence,
            released_fence,
            ..request
        };
        assert_eq!(
            SetFenceRingRequest::decode(&bad.encode()),
            Err(WireError::Invalid("fences"))
        );
    }
    let mut ring = ring_request();
    let duplicate = SetFenceRingRequest {
        written_fence: ring.header_section,
        released_fence: 0x304,
        ring,
    };
    assert_eq!(
        duplicate.validate(),
        Err(WireError::Invalid("duplicate handles"))
    );
    ring.slot_count = 1;
    assert_eq!(
        SetFenceRingRequest::decode(&SetFenceRingRequest { ring, ..request }.encode()),
        Err(WireError::Invalid("slot count")),
        "the ring part is validated too"
    );
}

#[test]
fn hardware_cursor_requests_round_trip_and_validate() {
    let request = SetHardwareCursorRequest {
        session_id: 0x6000_0000_0000_0099,
        generation: 5,
        max_width: crate::cursor::MAX_DIM,
        max_height: crate::cursor::MAX_DIM,
        section_bytes: crate::cursor::SECTION_BYTES as u32,
        section: 0x400,
        event: 0x404,
    };
    let bytes = request.encode();
    assert_eq!(bytes.len(), SetHardwareCursorRequest::SIZE);
    assert_eq!(SetHardwareCursorRequest::decode(&bytes), Ok(request));
    let handles: Vec<u64> = request.handles().collect();
    assert_eq!(handles, [0x400, 0x404]);

    let mut reserved = bytes;
    reserved[47] = 1;
    assert_eq!(
        SetHardwareCursorRequest::decode(&reserved),
        Err(WireError::Invalid("reserved"))
    );
    for (bad, field) in [
        (
            SetHardwareCursorRequest {
                session_id: 0,
                ..request
            },
            "session id",
        ),
        (
            SetHardwareCursorRequest {
                generation: 0,
                ..request
            },
            "generation",
        ),
        (
            SetHardwareCursorRequest {
                max_width: 0,
                ..request
            },
            "cursor size",
        ),
        (
            SetHardwareCursorRequest {
                max_height: crate::cursor::MAX_DIM + 1,
                ..request
            },
            "cursor size",
        ),
        (
            SetHardwareCursorRequest {
                section_bytes: (crate::cursor::SECTION_BYTES - 1) as u32,
                ..request
            },
            "section size",
        ),
        (
            SetHardwareCursorRequest {
                section: 0,
                ..request
            },
            "handle",
        ),
        (
            SetHardwareCursorRequest {
                section: u64::MAX,
                ..request
            },
            "handle",
        ),
        (
            SetHardwareCursorRequest {
                event: u64::MAX,
                ..request
            },
            "handle",
        ),
        (
            SetHardwareCursorRequest {
                event: request.section,
                ..request
            },
            "duplicate handles",
        ),
    ] {
        assert_eq!(
            SetHardwareCursorRequest::decode(&bad.encode()),
            Err(WireError::Invalid(field)),
            "{field}"
        );
    }

    let clear_any = ClearHardwareCursorRequest {
        session_id: 0x6000_0000_0000_0099,
        generation: 0,
    };
    assert_eq!(
        ClearHardwareCursorRequest::decode(&clear_any.encode()),
        Ok(clear_any)
    );
    let clear_scoped = ClearHardwareCursorRequest {
        session_id: 0x6000_0000_0000_0099,
        generation: 5,
    };
    assert_eq!(
        ClearHardwareCursorRequest::decode(&clear_scoped.encode()),
        Ok(clear_scoped)
    );
    let bad_clear = ClearHardwareCursorRequest {
        session_id: 0,
        generation: 1,
    };
    assert_eq!(
        ClearHardwareCursorRequest::decode(&bad_clear.encode()),
        Err(WireError::Invalid("session id"))
    );
    let mut bad_reserved = clear_scoped.encode();
    bad_reserved[15] = 1;
    assert_eq!(
        ClearHardwareCursorRequest::decode(&bad_reserved),
        Err(WireError::Invalid("reserved"))
    );
}

#[test]
fn capabilities_are_distinct_bits() {
    let caps = [
        CAP_FRAME_RING,
        CAP_HDR,
        CAP_UPDATE_MODES,
        CAP_SCOPED_CLEAR,
        CAP_FENCE_RING,
        CAP_HARDWARE_CURSOR,
    ];
    for (i, a) in caps.iter().enumerate() {
        assert_eq!(a.count_ones(), 1);
        for b in &caps[i + 1..] {
            assert_eq!(a & b, 0);
        }
    }
}

#[test]
fn log_records_round_trip_one_line_each() {
    let mut buf = Vec::new();
    write_log_record(&mut buf, LOG_WARN, "ring open failed");
    write_log_record(&mut buf, LOG_INFO, "two\nlines");
    let got: Vec<_> = log_lines(&buf).collect();
    assert_eq!(
        got,
        [(LOG_WARN, "ring open failed"), (LOG_INFO, "two lines")]
    );
    assert_eq!(buf.iter().filter(|&&b| b == b'\n').count(), 2);
}
