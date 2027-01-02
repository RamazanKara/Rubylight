use super::*;

#[test]
fn controller_audio_separates_speaker_and_haptics_and_gates_microphone() {
    let mut pad = DualSense::new(0, 2);
    assert_eq!(pad.input_report()[54], 0x18);
    pad.capabilities(haptics::CAPABILITY);
    pad.audio(controller_audio::CONTROL, &[1, 1, 2, 0, 7, 0, 0, 0]);
    assert_eq!(pad.input_report()[54], 0x19);
    let data = [1, 2, 3, 4, 5, 6, 7, 8].repeat(48);
    // Drain as of before the frames were made: a loaded test machine must
    // not age them past the queues' 20 ms limit.
    let start = Instant::now();
    for _ in 0..5 {
        pad.iso(1, false, &data, data.len()).unwrap();
    }
    let speaker: Vec<_> = pad.speaker.drain(start).collect();
    let pcm: Vec<_> = pad.pcm.drain(start).collect();
    assert_eq!(speaker[0].samples, [1, 2, 3, 4].repeat(240));
    assert_eq!(pcm[0].samples, [5, 6, 7, 8].repeat(240));
    let mic = haptics::Frame {
        id: 2,
        sequence: 1,
        created: Instant::now(),
        samples: vec![9; 192],
    }
    .payload()
    .unwrap();
    pad.audio(controller_audio::MICROPHONE, &mic);
    assert_eq!(pad.iso(2, true, &[], 196), Some(vec![9; 192]));
    pad.audio(controller_audio::CONTROL, &[1, 1, 2, 0, 15, 0, 0, 0]);
    pad.audio(controller_audio::MICROPHONE, &mic);
    assert_eq!(pad.iso(2, true, &[], 196), Some(vec![0; 192]));
    pad.suspend_audio();
    assert_eq!(pad.input_report()[54], 0x18);
    pad.audio(controller_audio::MICROPHONE, &mic);
    assert_eq!(pad.iso(2, true, &[], 196), Some(vec![0; 192]));
}

#[test]
fn reconnect_replays_persistent_effects_and_audio_controls() {
    let mut pad = DualSense::new(0, 0);
    let mut report = [0; 48];
    report[0] = 2;
    report[1] = 0x28;
    report[6] = 61;
    report[22] = 1;
    pad.output(3, &report);
    pad.take_feedback();
    pad.suspend_audio();
    pad.capabilities(haptics::CAPABILITY);
    pad.audio(controller_audio::CONTROL, &[1, 1, 0, 0, 1, 0, 0, 0]);
    let feedback = pad.take_feedback();
    assert!(
        feedback
            .iter()
            .any(|(kind, p)| *kind == 0x5503 && p[..2] == [8, 1])
    );
    assert!(
        feedback
            .iter()
            .any(|(kind, p)| *kind == controller_audio::CONTROL && p[7] == 61)
    );
}

fn request(ty: u8, request: u8, value: u16, index: u16, length: u16) -> Setup {
    Setup {
        request_type: ty,
        request,
        value,
        index,
        length,
    }
}
#[test]
fn composite_enumeration_exposes_native_usb_features_and_fixed_audio() {
    let mut pad = DualSense::new(3, 1);
    assert_eq!(pad.describe().speed, 3);
    let config = pad.control(&request(0x80, 6, 0x0200, 0, 255), &[]).unwrap();
    assert_eq!(
        config.len(),
        u16::from_le_bytes([config[2], config[3]]) as usize
    );
    assert_eq!(config[4], 4);
    let mut at = 0;
    let mut endpoints = vec![];
    while at < config.len() {
        if config[at + 1] == 5 {
            endpoints.push((config[at + 2], config[at + 6]));
        }
        at += usize::from(config[at]);
    }
    assert_eq!(endpoints, [(1, 4), (0x82, 4), (0x84, 6), (3, 6)]);
    assert_eq!(
        pad.control(&request(0xa1, 1, 0x0385, 3, 3), &[]),
        Some(vec![0x85, 0, 0])
    );
    let firmware = pad.control(&request(0xa1, 1, 0x0320, 3, 64), &[]).unwrap();
    assert_eq!(u16::from_le_bytes([firmware[22], firmware[23]]), 0x0004);
    assert_eq!(
        u32::from_le_bytes([firmware[24], firmware[25], firmware[26], firmware[27]]),
        0x0000_1310
    );
    assert_eq!(
        u32::from_le_bytes([firmware[28], firmware[29], firmware[30], firmware[31]]),
        0x0110_002a
    );
    assert!(u16::from_le_bytes([firmware[44], firmware[45]]) >= 0x0630);
    assert_eq!(&firmware[60..64], &[0; 4]);
    for &(id, expected_len) in &[
        (0x08u8, 48usize),
        (0x0a, 27),
        (0x21, 5),
        (0x22, 64),
        (0x80, 64),
        (0x81, 64),
        (0x82, 10),
        (0x83, 64),
        (0x84, 64),
        (0x85, 3),
        (0xa0, 2),
        (0xe0, 64),
        (0xf0, 64),
        (0xf1, 64),
        (0xf2, 16),
        (0xf4, 64),
        (0xf5, 4),
    ] {
        let reply = pad
            .control(
                &request(0xa1, 1, 0x0300 | u16::from(id), 3, expected_len as u16),
                &[],
            )
            .unwrap();
        assert_eq!(reply.len(), expected_len, "feature {id:#x}");
        assert_eq!(reply[0], id, "feature {id:#x}");
        assert!(reply[1..].iter().all(|&b| b == 0), "feature {id:#x}");
    }
    assert!(pad.control(&request(0xa1, 1, 0x03fe, 3, 64), &[]).is_none());
    assert!(
        pad.control(&request(0x21, 9, 0x0308, 3, 48), &[0x08; 48])
            .is_some()
    );
    assert!(
        pad.control(&request(0x21, 9, 0x03f0, 3, 64), &[0xf0; 64])
            .is_none()
    );
    let pairing = pad.control(&request(0xa1, 1, 0x0309, 3, 20), &[]).unwrap();
    assert_eq!(&pairing[7..10], &[8, 0x25, 0]);
    assert_ne!(pairing, DualSense::new(4, 1).feature(9).unwrap());
    let serial_desc = pad
        .control(&request(0x80, 6, 0x0303, 0x0409, 64), &[])
        .unwrap();
    let serial: String = serial_desc[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| char::from(u16::from_le_bytes(b) as u8))
        .collect();
    let expected_mac: String = pairing[1..7]
        .iter()
        .rev()
        .map(|b| format!("{b:02X}"))
        .collect();
    assert_eq!(serial, "025942555203");
    assert_eq!(serial, expected_mac);
    assert_eq!(DualSense::new(0, 0).usb_serial(), "025942555200");
    assert_eq!(DualSense::new(15, 0).usb_serial(), "02594255520F");
    assert_eq!(
        pad.control(&request(0xa2, 0x81, 0x100, 1, 3), &[]),
        Some(vec![0x80, 0xbb, 0])
    );
    assert!(
        pad.control(&request(0x22, 1, 0x100, 1, 3), &[0x44, 0xac, 0])
            .is_none()
    );
    assert!(
        pad.control(&request(0x21, 1, 0x200, 0x200, 2), &[0, 0])
            .is_some()
    );
    assert_eq!(
        pad.control(&request(0xa1, 0x81, 0x200, 0x200, 2), &[]),
        Some(vec![0, 0])
    );
}

#[test]
fn full_scale_actuator_samples_and_ordinary_feedback_pass_through_unchanged() {
    let mut pad = DualSense::new(0, 2);
    pad.capabilities(haptics::CAPABILITY);
    let data = [0, 0, 0, 0, 0xff, 0x7f, 0x00, 0x80].repeat(48);
    let start = Instant::now();
    for _ in 0..5 {
        pad.iso(1, false, &data, data.len()).unwrap();
    }
    let frame = pad.pcm.drain(start).next().unwrap();
    assert_eq!(frame.samples, [0xff, 0x7f, 0x00, 0x80].repeat(240));

    let mut report = [0; 48];
    report[0] = 2;
    report[1] = 0x09;
    report[3] = 120;
    report[4] = 240;
    report[22] = 1;
    pad.output(3, &report);
    let feedback = pad.take_feedback();
    assert!(
        feedback
            .iter()
            .any(|(kind, p)| *kind == 0x010b && p == &[0, 240, 0, 120])
    );
    assert!(
        feedback
            .iter()
            .any(|(kind, p)| *kind == 0x5503 && p[1] == 1)
    );
}

#[test]
fn usb_audio_preserves_actuator_samples_only_and_obeys_capability_and_altsetting() {
    let mut pad = DualSense::new(0, 2);
    let data: Vec<_> = (0..48)
        .flat_map(|n| [0x11, 0x22, 0x33, 0x44, n, 0x80, 255 - n, 0x7f])
        .collect();
    for _ in 0..5 {
        assert!(pad.iso(1, false, &data, data.len()).is_some());
    }
    assert!(pad.take_pcm().is_empty());
    pad.capabilities(haptics::CAPABILITY);
    for _ in 0..5 {
        pad.iso(1, false, &data, data.len()).unwrap();
    }
    let frames = pad.take_pcm();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].id, 2);
    let expected: Vec<_> = (0..5)
        .flat_map(|_| (0..48).flat_map(|n| [n, 0x80, 255 - n, 0x7f]))
        .collect();
    assert_eq!(frames[0].samples, expected);
    assert_eq!(pad.iso(2, true, &[], 196), Some(vec![0; 192]));
    assert!(pad.iso(1, false, &[0; 385], 385).is_none());
    pad.control(&request(1, 11, 0, 1, 0), &[]).unwrap();
    assert!(pad.iso(1, false, &data, data.len()).is_none());
    pad.control(&request(1, 11, 1, 1, 0), &[]).unwrap();
    assert!(pad.iso(1, false, &data, data.len()).is_some());
    pad.control(&request(0x23, 3, 4, 1, 0), &[]).unwrap();
    assert!(pad.take_pcm().is_empty());
}

#[test]
fn hid_input_presses_guide_touchpad_click_and_mute_from_the_extended_flags() {
    let mut pad = DualSense::new(0, 0);
    for (buttons, byte) in [
        (0x400, 1),
        (0x10_0000, 2),
        (0x20_0000, 4),
        (0x30_0400, 7),
        (0, 0),
    ] {
        pad.apply(&Input::Controller {
            id: 0,
            active: 1,
            buttons,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4],
        });
        assert_eq!(pad.input_report()[10], byte, "buttons {buttons:#x}");
    }
}

#[test]
fn touch_tracking_wrap_skips_the_other_held_contact() {
    let mut pad = DualSense::new(0, 0);
    let touch = |pointer, event| Input::ControllerTouch {
        id: 0,
        touchpad: 0,
        event,
        pointer,
        x: 0.5,
        y: 0.5,
        pressure: 1.,
    };
    pad.apply(&touch(0, 1));
    let held = pad.input_report()[33];
    for _ in 0..128 {
        pad.apply(&touch(1, 1));
        let report = pad.input_report();
        assert_eq!(report[33], held);
        assert_eq!(report[37] & 0x80, 0);
        assert_ne!(report[37], held);
        pad.apply(&touch(1, 2));
    }
}

#[test]
fn hid_input_keeps_center_motion_and_both_touch_contacts() {
    let mut pad = DualSense::new(0, 0);
    pad.apply(&Input::Controller {
        id: 0,
        active: 1,
        buttons: 0x1009,
        left_trigger: 1,
        right_trigger: 0,
        sticks: [0, 0, i16::MIN, i16::MAX],
    });
    let report = pad.input_report();
    assert_eq!(&report[1..7], &[128, 128, 0, 0, 1, 0]);
    assert_eq!(report[8], 0x21);
    assert_eq!(report[9], 4);
    pad.apply(&Input::Motion {
        id: 0,
        kind: 2,
        xyz: [1., -2., 3.],
    });
    assert_eq!(&pad.input_report()[16..22], &[16, 0, 224, 255, 48, 0]);
    for pointer in [9, 10] {
        pad.apply(&Input::ControllerTouch {
            id: 0,
            touchpad: 0,
            event: 1,
            pointer,
            x: 1.,
            y: 1.,
            pressure: 1.,
        });
    }
    assert_eq!(&pad.input_report()[34..37], &[0x7f, 0x77, 0x43]);
    assert_eq!(pad.input_report()[37] & 0x80, 0);
    pad.apply(&Input::ControllerTouch {
        id: 0,
        touchpad: 1,
        event: 7,
        pointer: 9,
        x: 0.,
        y: 0.,
        pressure: 0.,
    });
    assert_eq!(
        pad.input_report()[33] & 0x80,
        0,
        "unannounced second touchpad must not cancel the first"
    );
    pad.apply(&Input::Battery {
        id: 0,
        state: 5,
        percent: 100,
    });
    assert_eq!(pad.input_report()[53], 0x2a);
}

#[test]
fn partial_hid_output_retains_other_effects_and_explicit_off_is_forwarded() {
    let mut pad = DualSense::new(0, 0);
    let mut report = [0; 48];
    report[0] = 2;
    report[1] = 12;
    report[11] = 2;
    report[12] = 17;
    report[22] = 1;
    report[23] = 42;
    assert!(pad.output(3, &report));
    let first = pad.take_feedback();
    assert_eq!(first.len(), 1);
    assert_eq!(&first[0].1[..4], &[12, 1, 2, 42]);
    report.fill(0);
    report[0] = 2;
    report[1] = 4;
    pad.output(3, &report);
    let off = pad.take_feedback();
    assert_eq!(&off[0].1[..4], &[4, 1, 0, 42]);
    report[1] = 0;
    report[2] = 4;
    report[45..].copy_from_slice(&[10, 20, 30]);
    pad.output(3, &report);
    assert_eq!(pad.take_feedback(), [(0x5502, vec![10, 20, 30])]);
    report[2] = 0;
    report[39] = 4;
    report[3] = 7;
    report[4] = 9;
    pad.output(3, &report);
    assert_eq!(pad.take_feedback(), [(0x010b, vec![0, 9, 0, 7])]);
    pad.output(3, &report);
    assert!(pad.take_feedback().is_empty());
}

#[test]
fn steam_identify_rumble_stops_with_an_unflagged_zero_motor_report() {
    // Steam Input's Identify Controller, as SDL writes it: rumble with the
    // compatible-vibration flag (flag2 0x04 on newer firmware, flag0 0x01
    // otherwise) plus "disable audio haptics", then a report with no flags.
    for (flag_at, flag) in [(39, 4), (1, 1)] {
        let mut pad = DualSense::new(0, 0);
        let mut report = [0; 48];
        report[0] = 2;
        report[1] = 2;
        report[flag_at] |= flag;
        report[3] = 0x40;
        report[4] = 0x80;
        assert!(pad.output(3, &report));
        assert_eq!(pad.take_feedback(), [(0x010b, vec![0, 0x80, 0, 0x40])]);
        // A lightbar update without rumble flags leaves the motors running.
        let mut lights = [0; 48];
        lights[0] = 2;
        lights[2] = 4;
        lights[45..].copy_from_slice(&[1, 2, 3]);
        assert!(pad.output(3, &lights));
        assert_eq!(pad.take_feedback(), [(0x5502, vec![1, 2, 3])]);
        let mut stop = [0; 48];
        stop[0] = 2;
        assert!(pad.output(3, &stop));
        assert_eq!(pad.take_feedback(), [(0x010b, vec![0; 4])]);
        // Repeats, and unflagged reports before any rumble, send nothing.
        assert!(pad.output(3, &stop));
        assert!(pad.take_feedback().is_empty());
        let mut idle = DualSense::new(1, 1);
        assert!(idle.output(3, &stop));
        assert!(idle.take_feedback().is_empty());
    }
}

#[test]
fn set_interface_alt_zero_flushes_tail_and_preserves_queued_speaker_frames() {
    let mut pad = DualSense::new(0, 2);
    pad.audio(controller_audio::CONTROL, &[1, 1, 2, 0, 7, 0, 0, 0]);
    let speaker_sample = [12000i16.to_le_bytes(), (-12000i16).to_le_bytes()].concat();
    let frame_8b = [speaker_sample.as_slice(), &[0, 0, 0, 0]].concat();
    let packet = frame_8b.repeat(48);
    let start = Instant::now();
    // 7 ms = 336 frames: 1 full 240-frame packet + 96-frame partial tail.
    for _ in 0..7 {
        pad.iso(1, false, &packet, packet.len()).unwrap();
    }
    // Closing alt-setting 1 -> 0 must flush the 96-frame tail AND keep the full packet.
    pad.control(&request(1, 11, 0, 1, 0), &[]).unwrap();
    let frames = pad.take_speaker_at(start);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].samples, speaker_sample.repeat(240));
    assert_eq!(frames[1].samples.len(), haptics::FRAMES * 4);
    assert_eq!(&frames[1].samples[..48 * 4], speaker_sample.repeat(48));
    assert_eq!(&frames[1].samples[95 * 4..96 * 4], &[0; 4]);
    assert!(frames[1].samples[96 * 4..].iter().all(|&b| b == 0));
}

#[test]
fn idle_speaker_tail_flushes_after_idle_threshold() {
    let mut pad = DualSense::new(0, 2);
    pad.audio(controller_audio::CONTROL, &[1, 1, 2, 0, 7, 0, 0, 0]);
    let packet = [0x00, 0x20, 0x00, 0xe0, 0, 0, 0, 0].repeat(48);
    // 2 ms = 96 frames (< 240): remains partial until idle threshold passes.
    for _ in 0..2 {
        pad.iso(1, false, &packet, packet.len()).unwrap();
    }
    let after = Instant::now();
    assert!(pad.take_speaker_at(after).is_empty());
    let flushed = pad.take_speaker_at(after + TAIL_IDLE);
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].samples.len(), haptics::FRAMES * 4);
    assert_eq!(&flushed[0].samples[..4], &[0x00, 0x20, 0x00, 0xe0]);
    assert!(flushed[0].samples[96 * 4..].iter().all(|&b| b == 0));
    assert!(pad.take_speaker_at(after + TAIL_IDLE).is_empty());
}

#[test]
fn audio_wake_fires_when_speaker_or_haptics_frames_are_produced() {
    let mut pad = DualSense::new(0, 2);
    pad.capabilities(haptics::CAPABILITY);
    pad.audio(controller_audio::CONTROL, &[1, 1, 2, 0, 7, 0, 0, 0]);
    let wakes = Arc::new(AtomicU32::new(0));
    let wakes_cb = Arc::clone(&wakes);
    pad.set_audio_wake(Arc::new(move || {
        wakes_cb.fetch_add(1, Ordering::AcqRel);
    }));
    let ready = pad.audio_ready_flag();
    assert!(!ready.load(Ordering::Acquire));

    let packet = [1, 2, 3, 4, 5, 6, 7, 8].repeat(48);
    let start = Instant::now();
    for _ in 0..5 {
        pad.iso(1, false, &packet, packet.len()).unwrap();
    }
    assert!(ready.load(Ordering::Acquire));
    assert!(wakes.load(Ordering::Acquire) >= 2);
    assert_eq!(pad.take_speaker_at(start).len(), 1);
    assert!(ready.load(Ordering::Acquire), "pcm still queued");
    assert_eq!(pad.take_pcm_at(start).len(), 1);
    assert!(!ready.load(Ordering::Acquire));
}

#[test]
fn repeated_identical_audio_output_reports_are_deduplicated() {
    let mut pad = DualSense::new(0, 2);
    pad.capabilities(haptics::CAPABILITY);
    pad.audio(controller_audio::CONTROL, &[1, 1, 2, 0, 7, 0, 0, 0]);
    // Drain initial capability replay.
    let _ = pad.take_feedback();

    // DualSense SDK / SDL3 style full 0x02 report with all audio validity bits set.
    let mut report = [0u8; 48];
    report[0] = 2;
    report[1] = 0xF0;
    report[2] = 0x03;
    report[5] = 10;
    report[6] = 20;
    report[7] = 30;
    report[8] = 40;
    report[9] = 50;
    report[10] = 60;

    // First report emits one 0x5533 control message.
    assert!(pad.output(3, &report));
    let first = pad.take_feedback();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, controller_audio::CONTROL);
    assert_eq!(&first[0].1[4..], &[0xF0, 0x03, 10, 20, 30, 40, 50, 60]);

    // 250 identical reports emit zero messages.
    for _ in 0..250 {
        assert!(pad.output(3, &report));
        assert!(pad.take_feedback().is_empty());
    }

    // Coalesce multiple audio changes before one take_feedback, then deduplicate again.
    report[7] = 31;
    assert!(pad.output(3, &report));
    report[10] = 61;
    assert!(pad.output(3, &report));
    let changed = pad.take_feedback();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].0, controller_audio::CONTROL);
    assert_eq!(&changed[0].1[4..], &[0xF0, 0x03, 10, 20, 31, 40, 50, 61]);
    assert!(pad.output(3, &report));
    assert!(pad.take_feedback().is_empty());
}

#[test]
fn uac_volume_cache_and_chunked_iso_zero_alloc_paths_preserve_samples() {
    let mut pad = DualSense::new(0, 3);
    pad.capabilities(crate::haptics::CAPABILITY);

    // Build 384 frames (8 * 48-frame 1 ms ISO packets) so Packetizer emits at least one full packet.
    let mut iso_buf = Vec::with_capacity(384 * 8);
    for i in 0..384i16 {
        let spk = (i + 1) * 50;
        let hap = (i + 1) * 25;
        iso_buf.extend_from_slice(&spk.to_le_bytes());
        iso_buf.extend_from_slice(&(-spk).to_le_bytes());
        iso_buf.extend_from_slice(&hap.to_le_bytes());
        iso_buf.extend_from_slice(&(-hap).to_le_bytes());
    }
    // Enable speaker playback and waveform haptics, and set left speaker gain to -6 dB.
    pad.audio_flags = controller_audio::PLAYBACK;
    pad.waveform = true;
    let minus_6db = (-6i16 * 256).to_le_bytes();
    assert_eq!(
        pad.control(
            &crate::usbip::Setup {
                request_type: 0x21,
                request: 0x01,
                value: 0x0201,
                index: 0x0200,
                length: 2,
            },
            &minus_6db,
        ),
        Some(vec![])
    );

    // Send 48-frame (384-byte) ISO packets (within DualSense's <=392-byte HS ISO packet limit).
    for chunk in iso_buf.chunks(384) {
        assert_eq!(pad.iso(1, false, chunk, chunk.len()), Some(vec![]));
    }
    let spk = pad.take_speaker();
    assert!(
        !spk.is_empty(),
        "384 speaker frames must emit at least one speaker packet"
    );
    let spk_pkt = &spk[0].samples;
    let first_left = i16::from_le_bytes([spk_pkt[0], spk_pkt[1]]);
    let first_right = i16::from_le_bytes([spk_pkt[2], spk_pkt[3]]);
    assert!(
        (first_left - 25).abs() <= 1,
        "left speaker expected ~25 after -6 dB attenuation, got {first_left}"
    );
    assert_eq!(first_right, -50, "right speaker untouched at 0 dB");

    let pcm = pad.take_pcm();
    assert!(
        !pcm.is_empty(),
        "waveform haptics must emit at least one packet"
    );
    assert_eq!(
        i16::from_le_bytes([pcm[0].samples[0], pcm[0].samples[1]]),
        25
    );
    assert_eq!(
        i16::from_le_bytes([pcm[0].samples[2], pcm[0].samples[3]]),
        -25
    );

    // Master mute control zeros speaker output cleanly.
    let mute = [1u8];
    assert_eq!(
        pad.control(
            &crate::usbip::Setup {
                request_type: 0x21,
                request: 0x01,
                value: 0x0100,
                index: 0x0200,
                length: 1,
            },
            &mute,
        ),
        Some(vec![])
    );
    // Push 2 full packets (480 frames) after mute so the second packet comes solely from post-mute samples
    // even with 144 unmuted frames carried over in `speaker_packetizer.pending`.
    for chunk in iso_buf.chunks(384) {
        assert_eq!(pad.iso(1, false, chunk, chunk.len()), Some(vec![]));
    }
    for chunk in iso_buf[..240 * 8].chunks(384) {
        assert_eq!(pad.iso(1, false, chunk, chunk.len()), Some(vec![]));
    }
    let muted_spk = pad.take_speaker();
    assert!(muted_spk.len() >= 2);
    assert!(muted_spk.last().unwrap().samples.iter().all(|&b| b == 0));
}

#[test]
fn sensor_and_device_timestamps_advance() {
    let mut pad = DualSense::new(0, 0);
    let r1 = pad.input_report();
    let t1 = u32::from_le_bytes(r1[28..32].try_into().unwrap());
    let d1 = u32::from_le_bytes(r1[49..53].try_into().unwrap());
    let before = Instant::now();
    std::thread::sleep(Duration::from_millis(10));
    let elapsed_us = before.elapsed().as_micros();
    let r2 = pad.input_report();
    let t2 = u32::from_le_bytes(r2[28..32].try_into().unwrap());
    let d2 = u32::from_le_bytes(r2[49..53].try_into().unwrap());
    let delta_ticks = t2.wrapping_sub(t1);
    let delta_us = d2.wrapping_sub(d1);
    // At 3 MHz (3 ticks/us), >= 10 ms produces >= 30_000 ticks (previously /3 gave ~3_333).
    assert!(
        u128::from(delta_ticks) >= elapsed_us * 2,
        "expected ~3 ticks/us ({} us elapsed), got {delta_ticks} ticks",
        elapsed_us
    );
    assert!(
        u128::from(delta_us) >= elapsed_us / 2,
        "expected ~1 us/tick ({} us elapsed), got {delta_us} us",
        elapsed_us
    );
}

#[test]
fn hid_only_is_one_low_power_interface_without_audio() {
    let mut pad = DualSense::new(0, 0);
    pad.hid_only();
    assert_eq!(pad.describe().interfaces, [(3, 0, 0)]);
    for kind in [2, 7] {
        let config = pad
            .control(&request(0x80, 6, kind << 8, 0, 255), &[])
            .unwrap();
        assert_eq!(config.len(), 41);
        assert_eq!(config[..9], [9, kind as u8, 41, 0, 1, 1, 0, 0xc0, 50]);
        // Interface 0 is HID with both interrupt endpoints.
        assert_eq!(config[9..18], [9, 4, 0, 0, 2, 3, 0, 0, 0]);
        assert_eq!((config[29], config[36]), (0x84, 0x03));
    }
    assert!(!pad.enumerated());
    let report = pad.control(&request(0x81, 6, 0x2200, 0, 273), &[]);
    assert_eq!(report.unwrap().len(), 273);
    assert!(pad.enumerated());
    assert_eq!(
        pad.control(&request(0xa1, 1, 0x0309, 0, 20), &[])
            .unwrap()
            .len(),
        20
    );
    // Nothing answers for the audio interfaces, their units or their endpoints.
    assert_eq!(pad.control(&request(0x81, 6, 0x2200, 3, 273), &[]), None);
    assert_eq!(
        pad.control(&request(0xa1, 0x81, 0x0100, 0x0200, 1), &[]),
        None
    );
    assert_eq!(pad.control(&request(0xa2, 0x81, 0x0100, 1, 3), &[]), None);
    assert_eq!(pad.control(&request(1, 11, 1, 1, 0), &[]), None);
    // Rumble still arrives on the interrupt OUT endpoint.
    let mut out = [0u8; 48];
    out[0] = 2;
    out[1] = 3;
    out[3] = 9;
    out[4] = 7;
    assert!(pad.output(3, &out));
    assert!(pad.take_feedback().iter().any(|(kind, _)| *kind == 0x010b));
}

fn actuator_packet(ms: usize, hz: f32, amplitude: f32, sides: [i16; 2]) -> Vec<u8> {
    (ms * 48..(ms + 1) * 48)
        .flat_map(|i| {
            let phase = i as f32 * std::f32::consts::TAU * hz / 48_000.;
            let s = (amplitude * phase.sin()) as i16;
            [i16::MAX, i16::MIN, sides[0] * s, sides[1] * s]
                .into_iter()
                .flat_map(i16::to_le_bytes)
        })
        .collect()
}

#[test]
fn actuator_hit_reaches_an_ordinary_pad_as_rumble() {
    let mut pad = DualSense::new(0, 0);
    pad.capabilities(2);
    for ms in 0..8 {
        let data = actuator_packet(ms, 60., 17000., [1, -1]);
        pad.iso(1, false, &data, data.len()).unwrap();
    }
    assert!(pad.take_pcm().is_empty());
    let feedback = pad.take_feedback();
    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].0, 0x010b);
    assert!(feedback[0].1[1] > 80);
}

#[test]
fn actuator_shots_hold_then_stop_between_rounds() {
    let start = Instant::now();
    for sides in [[1, 0], [0, 1], [1, -1]] {
        let mut pad = DualSense::new(0, 0);
        let mut running = false;
        let mut changes = vec![];
        for ms in 0..400 {
            let at = start + Duration::from_millis(ms);
            let gain = if ms % 100 < 30 { 23000. } else { 0. };
            pad.fallback
                .push(&actuator_packet(ms as usize, 320., gain, sides), at);
            if ms % 8 == 7 {
                for (kind, data) in pad.feedback_at(at, true, true) {
                    assert_eq!(kind, 0x010b);
                    let on = data != [0; 4];
                    if on != running {
                        if on {
                            assert!(data[3] > 100 && data[3] > data[1]);
                        }
                        changes.push(ms);
                        running = on;
                    }
                }
            }
        }
        assert_eq!(changes.len(), 8, "{changes:?}");
        for (i, pair) in changes.as_chunks::<2>().0.iter().enumerate() {
            assert!(pair[0] - i as u64 * 100 < 8);
            assert!((40..=60).contains(&(pair[1] - pair[0])));
        }
    }
}

#[test]
fn actuator_noise_speaker_only_and_silence_do_not_start_the_motors() {
    let mut pad = DualSense::new(0, 0);
    let now = Instant::now();
    for ms in 0..80 {
        let mut data = actuator_packet(ms, 60., 0., [0, 0]);
        if ms < 40 {
            for (i, frame) in data.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let noise = ((ms * 371 + i * 1789) % 211) as i16 - 105;
                frame[4..6].copy_from_slice(&noise.to_le_bytes());
            }
        }
        pad.fallback.push(&data, now);
        assert!(pad.feedback_at(now, true, true).is_empty());
    }
}

#[test]
fn actuator_engine_stays_low_and_expires_even_without_more_usb_data() {
    let mut pad = DualSense::new(0, 0);
    let start = Instant::now();
    let mut motors = vec![0; 4];
    for ms in 0..200 {
        let at = start + Duration::from_millis(ms);
        pad.fallback
            .push(&actuator_packet(ms as usize, 60., 12000., [1, 1]), at);
        if ms % 8 == 7 {
            for (_, data) in pad.feedback_at(at, true, true) {
                motors = data;
            }
            assert!(motors[1] > 55 && motors[1] > motors[3], "{motors:?}");
        }
    }
    assert_eq!(
        pad.feedback_at(start + Duration::from_millis(248), true, true),
        [(0x010b, vec![0; 4])]
    );
}

#[test]
fn actuator_conversion_yields_to_hid_and_stops_on_policy_or_pad_change() {
    let now = Instant::now();
    let hit = actuator_packet(0, 400., 28000., [1, 0]);
    let mut pad = DualSense::new(0, 0);
    let mut report = [0; 48];
    report[..5].copy_from_slice(&[2, 1, 0, 9, 7]);
    pad.output(3, &report);
    pad.fallback.push(&hit, now);
    assert_eq!(
        pad.feedback_at(now, true, true),
        [(0x010b, vec![0, 7, 0, 9])]
    );
    pad.fallback.push(&hit, now);
    assert!(pad.feedback_at(now, true, true).is_empty());
    report[3..5].fill(0);
    pad.output(3, &report);
    assert_eq!(pad.feedback_at(now, true, true), [(0x010b, vec![0; 4])]);
    for mode in 0..4 {
        let mut pad = DualSense::new(0, 0);
        pad.fallback.push(&hit, now);
        assert_ne!(pad.feedback_at(now, true, true)[0].1, [0; 4]);
        match mode {
            0 => pad.suspend_audio(),
            1 => pad.capabilities(haptics::CAPABILITY),
            _ => pad.fallback.push(&hit, now),
        }
        assert_eq!(
            pad.feedback_at(now, mode != 2, mode != 3),
            [(0x010b, vec![0; 4])]
        );
        pad.capabilities(2);
        assert!(pad.feedback_at(now, true, true).is_empty());
    }
}

#[test]
fn waveform_pad_gets_original_actuator_bytes_and_no_converted_rumble() {
    let mut pad = DualSense::new(0, 0);
    pad.capabilities(haptics::CAPABILITY);
    let mut expected: Vec<u8> = vec![];
    let start = Instant::now();
    for ms in 0..5 {
        let data = actuator_packet(ms, 300., 20000., [1, -1]);
        expected.extend(data.as_chunks::<8>().0.iter().flat_map(|frame| &frame[4..]));
        pad.iso(1, false, &data, data.len()).unwrap();
    }
    assert_eq!(pad.take_pcm_at(start)[0].samples, expected);
    assert!(pad.take_feedback().is_empty());
}

fn motors_from(data: &[u8]) -> [u16; 2] {
    [
        u16::from_le_bytes([data[0], data[1]]),
        u16::from_le_bytes([data[2], data[3]]),
    ]
}

#[test]
fn actuator_ramp_and_mixed_effects_stay_bounded() {
    let start = Instant::now();
    // 500 ms modulated ramp polled every 4 ms.
    let mut pad = DualSense::new(0, 0);
    let mut ramp_sent: Vec<(u64, [u16; 2])> = vec![];
    for ms in 0..500u64 {
        let at = start + Duration::from_millis(ms);
        let amp = 2500. + 25_500. * (ms as f32 / 500.);
        pad.fallback
            .push(&actuator_packet(ms as usize, 60., amp, [1, 1]), at);
        if ms % 4 == 3 {
            for (kind, data) in pad.feedback_at(at, true, true) {
                assert_eq!(kind, 0x010b);
                let motors = motors_from(&data);
                assert_eq!(motors[0] & 0x0fff, 0, "low step must be 0x1000: {motors:?}");
                assert_eq!(
                    motors[1] & 0x0fff,
                    0,
                    "high step must be 0x1000: {motors:?}"
                );
                if let Some(&(prev_ms, prev)) = ramp_sent.last()
                    && prev != [0, 0]
                    && motors != [0, 0]
                    && ms - prev_ms < 32
                {
                    let louder = (0..2).any(|i| {
                        motors[i] != 0 && (prev[i] == 0 || motors[i] >= prev[i].saturating_mul(2))
                    });
                    assert!(
                        louder,
                        "non-zero update {} ms after previous without doubling: {prev:?} -> {motors:?}",
                        ms - prev_ms
                    );
                }
                ramp_sent.push((ms, motors));
            }
        }
    }
    assert!(
        ramp_sent.len() <= 18,
        "500 ms ramp sent too many messages ({}): {ramp_sent:?}",
        ramp_sent.len()
    );
    assert!(
        ramp_sent.len() >= 2,
        "500 ms ramp should send updates: {ramp_sent:?}"
    );

    // 10 s mixed effect (swells, bursts, spikes, silences) polled every 4 ms.
    let mut pad = DualSense::new(0, 0);
    let mut mixed_sent: Vec<(u64, [u16; 2])> = vec![];
    for ms in 0..10_000u64 {
        let at = start + Duration::from_millis(ms);
        let phase = ms % 1000;
        let (hz, amp) = if phase < 250 {
            (60., 3000. + 24_000. * (phase as f32 / 250.))
        } else if phase < 500 {
            if phase % 60 < 20 {
                (300., 24_000.)
            } else {
                (300., 0.)
            }
        } else if phase < 750 {
            (180., 4000. + 22_000. * ((phase % 80) as f32 / 80.))
        } else {
            (60., 0.)
        };
        pad.fallback
            .push(&actuator_packet(ms as usize, hz, amp, [1, -1]), at);
        if ms % 4 == 3 {
            for (kind, data) in pad.feedback_at(at, true, true) {
                assert_eq!(kind, 0x010b);
                let motors = motors_from(&data);
                assert_eq!(motors[0] & 0x0fff, 0, "low step must be 0x1000: {motors:?}");
                assert_eq!(
                    motors[1] & 0x0fff,
                    0,
                    "high step must be 0x1000: {motors:?}"
                );
                mixed_sent.push((ms, motors));
            }
        }
    }
    assert!(mixed_sent.len() >= 20, "mixed effect should produce rumble");
    for (i, &(t, _)) in mixed_sent.iter().enumerate() {
        let in_window = mixed_sent[i..]
            .iter()
            .take_while(|&&(t2, _)| t2 < t + 1000)
            .count();
        assert!(
            in_window <= 30,
            "1 s window at {t} ms exceeded 30 reliable messages ({in_window})"
        );
    }
}

#[test]
fn actuator_rejects_dc_quiet_hum_high_tones_and_single_spike() {
    let start = Instant::now();
    // Constant DC +350 on both actuator channels must stay silent.
    let mut pad = DualSense::new(0, 0);
    let dc_packet: Vec<u8> = (0..48)
        .flat_map(|_| [0i16, 0, 350, 350].into_iter().flat_map(i16::to_le_bytes))
        .collect();
    for ms in 0..80u64 {
        let at = start + Duration::from_millis(ms);
        pad.fallback.push(&dc_packet, at);
        if ms % 8 == 7 {
            assert!(
                pad.feedback_at(at, true, true).is_empty(),
                "DC +350 triggered rumble at {ms} ms"
            );
        }
    }

    // Steady -39 dBFS hum (amplitude 368 on both channels) at 60 Hz and 300 Hz.
    for hz in [60., 300.] {
        let mut pad = DualSense::new(0, 0);
        for ms in 0..80u64 {
            let at = start + Duration::from_millis(ms);
            pad.fallback
                .push(&actuator_packet(ms as usize, hz, 368., [1, 1]), at);
            if ms % 8 == 7 {
                assert!(
                    pad.feedback_at(at, true, true).is_empty(),
                    "-39 dBFS {hz} Hz hum triggered rumble at {ms} ms"
                );
            }
        }
    }

    // Voice/music tones at 2–4 kHz on both channels must stay silent.
    for hz in [2000., 3000., 4000.] {
        let mut pad = DualSense::new(0, 0);
        for ms in 0..80u64 {
            let at = start + Duration::from_millis(ms);
            pad.fallback
                .push(&actuator_packet(ms as usize, hz, 20_000., [1, 1]), at);
            if ms % 8 == 7 {
                assert!(
                    pad.feedback_at(at, true, true).is_empty(),
                    "{hz} Hz tone triggered rumble at {ms} ms"
                );
            }
        }
    }

    // A single loud sample alone starts nothing.
    let mut pad = DualSense::new(0, 0);
    let mut spike = vec![0u8; 48 * 8];
    spike[10 * 8 + 4..10 * 8 + 6].copy_from_slice(&i16::MAX.to_le_bytes());
    spike[10 * 8 + 6..10 * 8 + 8].copy_from_slice(&i16::MAX.to_le_bytes());
    pad.fallback.push(&spike, start);
    assert!(
        pad.feedback_at(start, true, true).is_empty(),
        "single-sample spike triggered rumble"
    );

    // Steady level must not double over peak.
    let mut pad = DualSense::new(0, 0);
    let mut max_low = 0u16;
    for ms in 0..48u64 {
        let at = start + Duration::from_millis(ms);
        pad.fallback
            .push(&actuator_packet(ms as usize, 60., 10_000., [1, 1]), at);
        if ms % 8 == 7 {
            for (_, data) in pad.feedback_at(at, true, true) {
                max_low = max_low.max(motors_from(&data)[0]);
            }
        }
    }
    assert!(
        max_low > 0 && max_low <= 25_000,
        "steady 10000 peak must not double over peak*2.5 (got {max_low})"
    );
}

#[test]
fn louder_actuator_strike_extends_the_hold() {
    let start = Instant::now();
    let mut pad = DualSense::new(0, 0);
    let mut stopped_at = None;
    let mut loud_seen = false;
    for ms in 0..104u64 {
        let at = start + Duration::from_millis(ms);
        let packet = if ms < 8 {
            actuator_packet(ms as usize, 60., 3_000., [1, 1])
        } else if (32..40).contains(&ms) {
            actuator_packet(ms as usize, 300., 22_000., [1, 1])
        } else {
            actuator_packet(ms as usize, 60., 0., [0, 0])
        };
        pad.fallback.push(&packet, at);
        if ms % 8 == 7 {
            for (_, data) in pad.feedback_at(at, true, true) {
                let motors = motors_from(&data);
                if ms >= 39 && motors[1] >= 0x8000 {
                    loud_seen = true;
                }
                if loud_seen && motors == [0, 0] {
                    stopped_at = Some(ms);
                }
            }
        }
    }
    assert!(loud_seen, "strong late hit must register immediately");
    let stop = stopped_at.expect("strong hit must eventually stop");
    assert!(
        stop >= 80,
        "strong hit at t=39 ms was cut off early at t={stop} ms"
    );
}

#[test]
fn actuator_diagnostic_logs_every_action_change() {
    use std::sync::{Arc, Mutex};
    use tracing::{Event, Metadata, Subscriber, field::Visit, span};

    #[derive(Default)]
    struct ActionCollector(Arc<Mutex<Vec<String>>>);
    struct ActionVisitor {
        message: String,
        action: Option<String>,
    }
    impl Visit for ActionVisitor {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "action" {
                self.action = Some(value.to_string());
            } else if field.name() == "message" {
                self.message = value.to_string();
            }
        }
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.message = format!("{value:?}");
            }
        }
    }
    impl Subscriber for ActionCollector {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut visitor = ActionVisitor {
                message: String::new(),
                action: None,
            };
            event.record(&mut visitor);
            if visitor.message.contains("DualSense actuator audio")
                && let Some(action) = visitor.action
            {
                self.0.lock().unwrap().push(action);
            }
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    let logged = Arc::new(Mutex::new(Vec::new()));
    let collector = ActionCollector(logged.clone());
    tracing::subscriber::with_default(collector, || {
        let now = Instant::now();
        let hit = actuator_packet(0, 300., 22_000., [1, 1]);
        let mut pad = DualSense::new(0, 0);
        let mut report = [0; 48];
        report[..5].copy_from_slice(&[2, 1, 0, 9, 7]);
        pad.output(3, &report);

        // First effect while HID rumble runs: logged once, not repeated.
        pad.fallback.push(&hit, now);
        let _ = pad.feedback_at(now, true, true);
        pad.fallback.push(&hit, now);
        let _ = pad.feedback_at(now, true, true);

        // HID stops -> conversion runs: logs transition.
        report[3..5].fill(0);
        pad.output(3, &report);
        pad.fallback.push(&hit, now);
        let _ = pad.feedback_at(now, true, true);

        // Conversion disabled -> logs transition.
        pad.fallback.push(&hit, now);
        let _ = pad.feedback_at(now, true, false);

        // Vibration disabled -> logs transition.
        pad.fallback.push(&hit, now);
        let _ = pad.feedback_at(now, false, true);

        // Back to converting -> logs transition again.
        pad.fallback.push(&hit, now);
        let _ = pad.feedback_at(now, true, true);
    });
    assert_eq!(
        *logged.lock().unwrap(),
        [
            "dropped (game rumble active)",
            "turned into rumble",
            "dropped (DualSense conversion off)",
            "dropped (controller vibration off)",
            "turned into rumble",
        ]
    );
}

#[test]
fn actuator_filters_flush_tiny_tails_to_zero() {
    let start = Instant::now();
    let mut pad = DualSense::new(0, 0);
    for ms in 0..8u64 {
        let at = start + Duration::from_millis(ms);
        pad.fallback
            .push(&actuator_packet(ms as usize, 60., 22_000., [1, 1]), at);
    }
    let silent = vec![0u8; 48 * 8];
    for ms in 8..2000u64 {
        let at = start + Duration::from_millis(ms);
        pad.fallback.push(&silent, at);
    }
    assert!(
        !pad.fallback.filter_nonzero(),
        "filter states must flush to exact zero during continuous silence"
    );
}

#[test]
fn hid_output_echoes_host_timestamp_into_input_report() {
    let mut pad = DualSense::new(0, 0);
    let mut report = [0u8; 48];
    report[0] = 2;
    report[33..37].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    assert!(pad.output(3, &report));
    assert_eq!(&pad.input_report()[44..48], &0x1234_5678u32.to_le_bytes());
}

#[test]
fn output_and_feature_diagnostics_record_mode_counts_peaks_and_stalls() {
    use std::sync::{Arc, Mutex};
    use tracing::{Event, Metadata, Subscriber, field::Visit, span};

    #[derive(Default)]
    struct Collector(Arc<Mutex<Vec<String>>>);
    #[derive(Default)]
    struct LineVisitor(Vec<String>);
    impl Visit for LineVisitor {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.0.push(format!("{}={value}", field.name()));
        }
        fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
            self.0.push(format!("{}={value}", field.name()));
        }
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push(format!("{}={value:?}", field.name()));
        }
    }
    impl Subscriber for Collector {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut v = LineVisitor::default();
            event.record(&mut v);
            let line = v.0.join(" ");
            if line.contains("DualSense HID output and audio summary")
                || line.contains("DualSense HID feature get")
                || line.contains("DualSense HID feature set")
            {
                self.0.lock().unwrap().push(line);
            }
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    let lines = Arc::new(Mutex::new(Vec::new()));
    tracing::subscriber::with_default(Collector(lines.clone()), || {
        let start = Instant::now();
        let mut pad = DualSense::new(0, 1);

        // Non-core declared GET_FEATURE logs once per ID as stubbed; undeclared stalls once.
        assert_eq!(
            pad.control(&request(0xa1, 1, 0x0380, 3, 64), &[])
                .map(|v| v.len()),
            Some(64)
        );
        assert_eq!(
            pad.control(&request(0xa1, 1, 0x0380, 3, 64), &[])
                .map(|v| v.len()),
            Some(64)
        );
        assert!(pad.control(&request(0xa1, 1, 0x03fe, 3, 64), &[]).is_none());
        assert!(pad.control(&request(0xa1, 1, 0x03fe, 3, 64), &[]).is_none());

        // SET_FEATURE logs once per ID, refusing firmware-update IDs.
        assert!(
            pad.control(&request(0x21, 9, 0x0380, 3, 64), &[0x80; 64])
                .is_some()
        );
        assert!(
            pad.control(&request(0x21, 9, 0x03f0, 3, 64), &[0xf0; 64])
                .is_none()
        );

        // First output report logs immediately (compatible rumble mode).
        let mut out = [0u8; 48];
        out[0] = 2;
        out[1] = 0x03;
        out[2] = 0x80;
        out[3] = 40;
        out[4] = 90;
        out[38] = 0x05;
        assert!(pad.hid_output_at(&out, start));

        // Identical mode within the rate-limit interval is batched, not spammed.
        out[3] = 55;
        assert!(pad.hid_output_at(&out, start + Duration::from_millis(20)));
        assert!(pad.hid_output_at(&out, start + Duration::from_millis(40)));

        // Feed 1 ms of ISO OUT audio (speaker peak 1200, actuator peak 8500).
        let frame = [
            1200i16.to_le_bytes(),
            (-600i16).to_le_bytes(),
            (-8500i16).to_le_bytes(),
            4000i16.to_le_bytes(),
        ]
        .concat();
        let packet = frame.repeat(48);
        pad.diag.record_iso(
            pad.client,
            packet.as_chunks::<8>().0,
            start + Duration::from_millis(50),
        );

        // Mode transition (switch to audio haptics: flag0=0x00) logs immediately with batched counts & peaks.
        out[1] = 0x00;
        out[2] = 0x00;
        out[3] = 0;
        out[4] = 0;
        out[8] = 0x20; // Ignored because flag0 bit 7 (AllowAudioControl) is clear.
        assert!(pad.hid_output_at(&out, start + Duration::from_millis(60)));

        // Rapid alternating mode flips stay bounded within one interval.
        for step in 0..40u64 {
            out[1] = if step % 2 == 0 { 0x03 } else { 0x00 };
            assert!(pad.hid_output_at(&out, start + Duration::from_millis(70 + step)));
        }
    });

    let logged = lines.lock().unwrap();
    assert!(
        logged.len() <= 14,
        "rapid mode flips must stay bounded, got {} lines",
        logged.len()
    );
    assert!(logged[0].contains("DualSense HID feature get"));
    assert!(logged[0].contains("report=0x80"));
    assert!(logged[0].contains("outcome=stubbed"));
    assert!(logged[1].contains("DualSense HID feature get"));
    assert!(logged[1].contains("report=0xfe"));
    assert!(logged[1].contains("outcome=stalled"));
    assert!(logged[2].contains("DualSense HID feature set"));
    assert!(logged[2].contains("report=0x80"));
    assert!(logged[2].contains("outcome=accepted"));
    assert!(logged[3].contains("DualSense HID feature set"));
    assert!(logged[3].contains("report=0xf0"));
    assert!(logged[3].contains("outcome=refused"));
    assert!(logged[4].contains("flag0=0x03"));
    assert!(logged[4].contains("audio_ctl2=0x05"));
    assert!(logged[4].contains("reports=1"));
    assert!(logged[4].contains("rumble_left_peak=90"));
    assert!(logged[5].contains("flag0=0x00"));
    assert!(logged[5].contains("audio_ctl=0x00"));
    assert!(logged[5].contains("reports=3"));
    assert!(logged[5].contains("rumble_right_peak=55"));
    assert!(logged[5].contains("iso_frames=48"));
    assert!(logged[5].contains("actuator_peak=8500"));
    assert!(logged[5].contains("speaker_peak=1200"));
}

struct PulseCase {
    press_amp: f32,
    press_ms: u64,
    pause_ms: u64,
    release_amp: f32,
    release_ms: u64,
    hz: f32,
    sides: [i16; 2],
    period_ms: u64,
    cycles: u64,
    poll_ms: u64,
    min_pause_want: u64,
}

struct PulseRun {
    pulses: Vec<(u64, u64, u16)>,
    pauses: Vec<u64>,
    events: Vec<(u64, [u16; 2])>,
}

fn simulate_press_release(case: &PulseCase) -> PulseRun {
    let start = Instant::now();
    let mut pad = DualSense::new(0, 0);
    let mut events: Vec<(u64, [u16; 2])> = vec![];
    let total_ms = case.period_ms * case.cycles + 200;
    let active_end = case.period_ms * case.cycles;
    let silent = actuator_packet(0, case.hz, 0., case.sides);
    for ms in 0..total_ms {
        let at = start + Duration::from_millis(ms);
        let phase = ms % case.period_ms;
        let packet = if ms >= active_end {
            None
        } else if phase < case.press_ms {
            Some(actuator_packet(
                ms as usize,
                case.hz,
                case.press_amp * 32_767.,
                case.sides,
            ))
        } else if phase >= case.press_ms + case.pause_ms
            && phase < case.press_ms + case.pause_ms + case.release_ms
        {
            Some(actuator_packet(
                ms as usize,
                case.hz,
                case.release_amp * 32_767.,
                case.sides,
            ))
        } else {
            None
        };
        pad.fallback.push(packet.as_deref().unwrap_or(&silent), at);
        if ms % case.poll_ms == case.poll_ms - 1 {
            for (kind, data) in pad.feedback_at(at, true, true) {
                assert_eq!(kind, 0x010b);
                events.push((ms, motors_from(&data)));
            }
        }
    }
    collect_pulses(events)
}

fn collect_pulses(events: Vec<(u64, [u16; 2])>) -> PulseRun {
    let mut pulses = vec![];
    let mut pauses = vec![];
    let mut current: Option<(u64, u16)> = None;
    let mut last_off: Option<u64> = None;
    for &(t, motors) in &events {
        let peak = motors[0].max(motors[1]);
        if peak != 0 {
            match &mut current {
                Some((_, best)) => *best = (*best).max(peak),
                None => {
                    if let Some(off) = last_off {
                        pauses.push(t - off);
                    }
                    current = Some((t, peak));
                }
            }
        } else if let Some((on, best)) = current.take() {
            pulses.push((on, t - on, best));
            last_off = Some(t);
        }
    }
    PulseRun {
        pulses,
        pauses,
        events,
    }
}

/// Test-only reference model of DeckPulse's converter shared by @otrivert under GPL-3.0
/// (https://github.com/RamazanKara/Rubylight/issues/580#issuecomment-8301674599).
struct DeckPulseRef {
    dc: [f64; 2],
    low: [f64; 2],
    dc_alpha: f64,
    split_alpha: f64,
    bass: f64,
    high: f64,
    frames: usize,
    window: usize,
    heavy: u8,
    light: u8,
    active: bool,
    previous: i64,
    last_sound: i64,
    last_lo: u8,
    last_hi: u8,
}

impl DeckPulseRef {
    fn new(rate: f64) -> Self {
        Self {
            dc: [0.; 2],
            low: [0.; 2],
            dc_alpha: 1. - (-std::f64::consts::TAU * 20. / rate).exp(),
            split_alpha: 1. - (-std::f64::consts::TAU * 150. / rate).exp(),
            bass: 0.,
            high: 0.,
            frames: 0,
            window: (rate / 200.).max(1.) as usize,
            heavy: 0,
            light: 0,
            active: false,
            previous: -100,
            last_sound: -100,
            last_lo: 0,
            last_hi: 0,
        }
    }

    fn level(energy: f64, frames: usize) -> u8 {
        let v = (energy / (2. * frames as f64)).sqrt();
        if v > 0.012 {
            (v.min(1.) * 255.).round() as u8
        } else {
            0
        }
    }

    fn push(&mut self, data: &[u8]) {
        for frame in data.as_chunks::<8>().0 {
            for ch in 0..2 {
                let raw = i16::from_le_bytes([frame[4 + ch * 2], frame[5 + ch * 2]]);
                let mut x = f64::from(raw) / 32_768.;
                self.dc[ch] += self.dc_alpha * (x - self.dc[ch]);
                x -= self.dc[ch];
                self.low[ch] += self.split_alpha * (x - self.low[ch]);
                self.bass += self.low[ch] * self.low[ch];
                let hp = x - self.low[ch];
                self.high += hp * hp;
            }
            self.frames += 1;
            if self.frames >= self.window {
                self.heavy = self.heavy.max(Self::level(self.bass, self.frames));
                self.light = self.light.max(Self::level(self.high, self.frames));
                self.frames = 0;
                self.bass = 0.;
                self.high = 0.;
            }
        }
    }

    fn poll(&mut self, now_ms: i64) -> Option<[u16; 2]> {
        let lo = self.heavy;
        let hi = self.light;
        self.heavy = 0;
        self.light = 0;
        if lo as u16 + hi as u16 > 0 {
            self.last_sound = now_ms;
            let delta = lo.abs_diff(self.last_lo) as u16 + hi.abs_diff(self.last_hi) as u16;
            if !self.active || delta > 3 || now_ms - self.previous >= 100 {
                self.active = true;
                self.last_lo = lo;
                self.last_hi = hi;
                self.previous = now_ms;
                return Some([u16::from(lo) * 257, u16::from(hi) * 257]);
            }
        } else if self.active && now_ms - self.last_sound >= 42 {
            self.active = false;
            self.last_lo = 0;
            self.last_hi = 0;
            return Some([0, 0]);
        }
        None
    }
}

#[test]
fn actuator_quiet_release_pulses_stay_separate_and_above_motor_floor() {
    let cases = [
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 90,
            hz: 60.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 90,
            hz: 60.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 20,
            poll_ms: 8,
            min_pause_want: 20,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 100,
            release_amp: 0.114,
            release_ms: 90,
            hz: 60.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 40,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 100,
            release_amp: 0.342,
            release_ms: 120,
            hz: 60.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 36,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 200,
            release_amp: 0.114,
            release_ms: 90,
            hz: 60.,
            sides: [1, 1],
            period_ms: 400,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 36,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 90,
            hz: 150.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 90,
            hz: 150.,
            sides: [1, 0],
            period_ms: 333,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 90,
            hz: 300.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 90,
            hz: 60.,
            sides: [1, 1],
            period_ms: 250,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 60,
            pause_ms: 40,
            release_amp: 0.342,
            release_ms: 120,
            hz: 150.,
            sides: [1, 0],
            period_ms: 250,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 16,
        },
        PulseCase {
            press_amp: 0.9,
            press_ms: 40,
            pause_ms: 40,
            release_amp: 0.114,
            release_ms: 60,
            hz: 60.,
            sides: [1, 1],
            period_ms: 166,
            cycles: 20,
            poll_ms: 4,
            min_pause_want: 20,
        },
        // 0.34 press / 0.11 release comparison waveforms (60 Hz and 200 Hz).
        PulseCase {
            press_amp: 0.34,
            press_ms: 90,
            pause_ms: 40,
            release_amp: 0.11,
            release_ms: 90,
            hz: 60.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 6,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.34,
            press_ms: 90,
            pause_ms: 40,
            release_amp: 0.11,
            release_ms: 90,
            hz: 200.,
            sides: [1, 1],
            period_ms: 333,
            cycles: 6,
            poll_ms: 4,
            min_pause_want: 24,
        },
        PulseCase {
            press_amp: 0.34,
            press_ms: 60,
            pause_ms: 30,
            release_amp: 0.11,
            release_ms: 60,
            hz: 60.,
            sides: [1, 1],
            period_ms: 200,
            cycles: 10,
            poll_ms: 4,
            min_pause_want: 20,
        },
        PulseCase {
            press_amp: 0.34,
            press_ms: 60,
            pause_ms: 30,
            release_amp: 0.11,
            release_ms: 60,
            hz: 200.,
            sides: [1, 1],
            period_ms: 200,
            cycles: 10,
            poll_ms: 4,
            min_pause_want: 20,
        },
    ];
    for case in &cases {
        let run = simulate_press_release(case);
        let expected = (case.cycles * 2) as usize;
        assert_eq!(
            run.pulses.len(),
            expected,
            "case ({}+{}+{}, amp={}/{}, {}Hz, sides={:?}, T={}ms, poll={}ms): got {} pulses: {:?}",
            case.press_ms,
            case.pause_ms,
            case.release_ms,
            case.press_amp,
            case.release_amp,
            case.hz,
            case.sides,
            case.period_ms,
            case.poll_ms,
            run.pulses.len(),
            &run.pulses[..run.pulses.len().min(8)]
        );
        for (idx, &(_, _, peak)) in run.pulses.iter().enumerate() {
            assert!(
                peak >= 0x4000,
                "pulse {idx} fell below 0x4000 motor floor (got {peak:#x})"
            );
            assert_eq!(peak & 0x0fff, 0, "step must stay 0x1000: {peak:#x}");
        }
        let min_pause = run.pauses.iter().copied().min().unwrap_or(0);
        assert!(
            min_pause >= case.min_pause_want,
            "case ({}+{}+{}, amp={}/{}, {}Hz, T={}ms): pause collapsed to {min_pause} ms (want >= {} ms)",
            case.press_ms,
            case.pause_ms,
            case.release_ms,
            case.press_amp,
            case.release_amp,
            case.hz,
            case.period_ms,
            case.min_pause_want
        );
        assert_eq!(
            run.events.last().map(|&(_, m)| m),
            Some([0, 0]),
            "must end in silence"
        );
        for (i, &(t, _)) in run.events.iter().enumerate() {
            let in_window = run.events[i..]
                .iter()
                .take_while(|&&(t2, _)| t2 < t + 1000)
                .count();
            assert!(
                in_window <= 30,
                "1 s window at {t} ms exceeded 30 reliable messages ({in_window})"
            );
        }
    }

    // 30 s of fast press/release pulses without drift, dropped pulses or runaway traffic.
    let long_run = simulate_press_release(&PulseCase {
        press_amp: 0.9,
        press_ms: 60,
        pause_ms: 40,
        release_amp: 0.114,
        release_ms: 90,
        hz: 60.,
        sides: [1, 1],
        period_ms: 250,
        cycles: 120,
        poll_ms: 4,
        min_pause_want: 24,
    });
    assert_eq!(long_run.pulses.len(), 240);
    assert!(long_run.pulses.iter().all(|&(_, _, peak)| peak >= 0x4000));
    assert!(long_run.pauses.iter().all(|&gap| gap >= 24));
    assert_eq!(long_run.events.last().map(|&(_, m)| m), Some([0, 0]));
    for (i, &(t, _)) in long_run.events.iter().enumerate() {
        let in_window = long_run.events[i..]
            .iter()
            .take_while(|&&(t2, _)| t2 < t + 1000)
            .count();
        assert!(
            in_window <= 30,
            "30 s run exceeded 30 messages/s at {t} ms ({in_window})"
        );
    }

    // Verify DeckPulse reference stays silent on noise and merges 3/s 40 ms pauses due to its 42 ms hold.
    let mut dp = DeckPulseRef::new(48_000.);
    let silent = actuator_packet(0, 60., 0., [1, 1]);
    let mut dp_events = vec![];
    for ms in 0..2200u64 {
        let phase = ms % 333;
        let packet = if ms >= 1998 {
            None
        } else if phase < 90 {
            Some(actuator_packet(ms as usize, 60., 0.34 * 32_767., [1, 1]))
        } else if (130..220).contains(&phase) {
            Some(actuator_packet(ms as usize, 60., 0.11 * 32_767., [1, 1]))
        } else {
            None
        };
        dp.push(packet.as_deref().unwrap_or(&silent));
        if ms % 16 == 15
            && let Some(m) = dp.poll(ms as i64)
        {
            dp_events.push((ms, m));
        }
    }
    let dp_run = collect_pulses(dp_events);
    assert_eq!(
        dp_run.pulses.len(),
        6,
        "DeckPulse 42 ms hold merges 40 ms pauses"
    );
}

fn simulate_texture(total_ms: u64, hz: f32, amp_at: impl Fn(u64) -> f32) -> Vec<(u64, [u16; 2])> {
    let start = Instant::now();
    let mut pad = DualSense::new(0, 0);
    let mut events = vec![];
    for ms in 0..total_ms {
        let at = start + Duration::from_millis(ms);
        let packet = actuator_packet(ms as usize, hz, amp_at(ms) * 32_767., [1, 1]);
        pad.fallback.push(&packet, at);
        if ms % 4 == 3 {
            for (kind, data) in pad.feedback_at(at, true, true) {
                assert_eq!(kind, 0x010b);
                events.push((ms, motors_from(&data)));
            }
        }
    }
    events
}

fn max_level_in(events: &[(u64, [u16; 2])], t0: u64, t1: u64) -> u16 {
    let mut current = 0;
    let mut peak = 0;
    for &(t, m) in events {
        let val = m[0].max(m[1]);
        if t < t0 {
            current = val;
        } else if t < t1 {
            peak = peak.max(val);
        }
    }
    peak.max(current)
}

#[test]
fn actuator_faint_textures_drop_after_lift_and_strikes_on_top_lift_again() {
    // (hz, amp, wobble, beta2_level, max_msgs)
    let textures = [
        (60., 0.06, 0.0, 0x1000, 3),
        (200., 0.06, 0.0, 0x0000, 0),
        (60., 0.10, 0.0, 0x1000, 3),
        (200., 0.10, 0.0, 0x1000, 3),
        (60., 0.06, 0.02, 0x1000, 18),
        (200., 0.06, 0.02, 0x1000, 7),
        (60., 0.10, 0.02, 0x2000, 20),
        (200., 0.10, 0.02, 0x1000, 8),
    ];
    for (hz, amp, wobble, want_level, max_msgs) in textures {
        let events = simulate_texture(3200, hz, |ms| {
            if ms >= 3000 {
                0.
            } else {
                amp + wobble * (ms as f32 * std::f32::consts::TAU / 1000.).sin()
            }
        });
        let after_lift = max_level_in(&events, 500, 2900);
        assert_eq!(
            after_lift, want_level,
            "texture ({hz}Hz, amp={amp}, wobble={wobble}): got {after_lift:#x}, want {want_level:#x}"
        );
        assert!(
            events.len() <= max_msgs,
            "texture ({hz}Hz, amp={amp}, wobble={wobble}): sent {} msgs (max {max_msgs})",
            events.len()
        );
        if want_level != 0 {
            assert_eq!(events.last().map(|&(_, m)| m), Some([0, 0]));
        }
    }

    // 0.11 strikes on top of a running 0.06 texture (additive 0.17 and replacing 0.11)
    // lift back to 0x4000 for each strike, then fall back to the texture level between them.
    for (hz, strike_amp, gap_want) in [
        (60., 0.17, 0x1000),
        (200., 0.17, 0x0000),
        (60., 0.11, 0x1000),
    ] {
        let events = simulate_texture(2600, hz, |ms| {
            if ms >= 2400 {
                0.
            } else if (200..280).contains(&(ms % 400)) {
                strike_amp
            } else {
                0.06
            }
        });
        for cycle in 0..6u64 {
            let peak = max_level_in(&events, cycle * 400 + 205, cycle * 400 + 275);
            assert!(
                peak >= 0x4000,
                "strike {cycle} ({hz}Hz, amp={strike_amp}) was not lifted: {peak:#x}"
            );
            if cycle < 5 {
                let gap = max_level_in(&events, cycle * 400 + 320, cycle * 400 + 395);
                assert_eq!(
                    gap, gap_want,
                    "gap {cycle} ({hz}Hz, amp={strike_amp}) stayed at {gap:#x}, want {gap_want:#x}"
                );
            }
        }
        assert_eq!(events.last().map(|&(_, m)| m), Some([0, 0]));
    }
}
