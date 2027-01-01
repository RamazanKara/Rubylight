//! Dolby Vision, HLG HDR Vivid and multi-slice AMF dynamic metadata tests.

use super::*;

fn dolby_vision(t35: bool) -> Wanted {
    Wanted {
        codec: Codec::Hevc,
        t35,
        dolby_vision: true,
        hlg: false,
        full_range: false,
        packed: None,
    }
}

/// The RPU a frame ends with: its NAL unit from the last start code on.
fn ending_rpu(bytes: &[u8]) -> &[u8] {
    let at = bytes
        .windows(6)
        .rposition(|window| window[..4] == [0, 0, 0, 1] && window[4] == 62 << 1)
        .expect("no RPU");
    &bytes[at..]
}

#[test]
fn dolby_vision_is_wanted_for_hevc_streams_that_picked_it() {
    let on = butterpollo_config::config::Config::default();
    let off = butterpollo_config::config::Config::parse("hdr_dynamic_metadata = false\n").unwrap();
    let config = |codec, hdr_format| butterpollo_media_policy::rtsp::Negotiated {
        codec,
        hdr: true,
        hdr_format,
        ..Default::default()
    };
    assert_eq!(wanted(&config(1, 4), &on), Some(dolby_vision(true)));
    // Its RPUs do not need HDR10+.
    assert_eq!(wanted(&config(1, 4), &off), Some(dolby_vision(false)));
    // A stock pick (none), PQ, profile 8 on AV1 and 10.1 on HEVC carry
    // none.
    assert_eq!(wanted(&config(1, 0), &off), None);
    assert_eq!(wanted(&config(1, 1), &off), None);
    assert_eq!(wanted(&config(2, 4), &off), None);
    assert_eq!(wanted(&config(1, 16), &off), None);
    // AV1 that picked 10.1 omits redundant HDR10+ T.35 (0x003C) even when
    // `hdr_dynamic_metadata` is on (nightjar#249); non-DV AV1 HDR keeps HDR10+.
    assert_eq!(wanted(&config(2, 16), &on), Some(av1_dolby_vision(false)));
    assert_eq!(wanted(&config(2, 16), &off), Some(av1_dolby_vision(false)));
    assert_eq!(wanted(&config(2, 1), &on), Some(Wanted::t35(Codec::Av1)));
    let (writer, rpus) = av1_dolby_vision(false).writers(1000);
    assert!(!writer.hlg());
    assert_eq!(writer.codec(), Codec::Av1);
    assert_eq!(rpus.unwrap().profile(), dovi::Profile::P101);
}

/// `rlHdrDynamic=0`: a Dolby Vision stream keeps its statistics pass for the RPUs and writes no
/// HDR10+; without either, nothing is wanted, so no statistics pass runs.
#[test]
fn a_stream_without_hdr10_plus_measures_only_for_dolby_vision() {
    let choice = butterpollo_media_policy::extensions::LaunchSwitch::Off;
    let mut stream = butterpollo_config::config::Config::default();
    butterpollo_media_policy::extensions::apply_hdr_dynamic(&mut stream, choice).unwrap();
    let config = |hdr_format| butterpollo_media_policy::rtsp::Negotiated {
        codec: 1,
        hdr: true,
        hdr_format,
        ..Default::default()
    };
    assert_eq!(wanted(&config(4), &stream), Some(dolby_vision(false)));
    assert_eq!(wanted(&config(0), &stream), None);
}

fn av1_dolby_vision(t35: bool) -> Wanted {
    Wanted {
        codec: Codec::Av1,
        ..dolby_vision(t35)
    }
}

/// An AV1 temporal unit as AMF writes it: a temporal delimiter, a
/// sequence header and one frame OBU, each with a size field.
fn av1_frame(tile: u8) -> Vec<u8> {
    [
        vec![0x12, 0x00],
        vec![0x0A, 0x01, 0x00],
        vec![0x32, 0x01, tile],
    ]
    .concat()
}

/// ITU-T T.35 country US (0xB5) + provider codes inside AV1 metadata OBUs.
const T35_DOLBY_VISION: [u8; 3] = [0xB5, 0x00, 0x3B];
const T35_HDR10_PLUS: [u8; 3] = [0xB5, 0x00, 0x3C];

#[test]
fn an_av1_dolby_vision_frame_omits_hdr10_plus_and_keeps_only_its_rpu_obu() {
    let warnings = butterpollo_media_policy::RecordedWarnings::default();
    let mut stats = FakeStats {
        readout: Some(readout(6, 100, 700)),
        ..Default::default()
    };
    // Even if `Wanted::t35` is set manually alongside AV1 Dolby Vision, the
    // redundant HDR10+ T.35 OBU (0x003C) must never be prepended ahead of the
    // Dolby Vision RPU T.35 OBU (0x003B).
    let mut slot = start(av1_dolby_vision(true), Some(&mut stats), &warnings);
    sample(&mut slot, Some(&mut stats), &warnings);
    let dynamic = slot.as_deref_mut().unwrap();
    let measured = readout(6, 100, 700).frame_stats().unwrap();
    let mut rpus = dovi::Writer::new(1000).with_profile(dovi::Profile::P101);
    rpus.sample(
        &hdr_dynamic::StatsSmoother::default()
            .update(&measured)
            .unwrap(),
    );
    let frame = av1_frame(0x10);
    let at = insert_offset(Codec::Av1, &frame).unwrap();
    assert_eq!(at, 5, "after the temporal delimiter and sequence header");
    // Owned path (`output`): only the Dolby Vision RPU OBU (0x003B), no 0x003C.
    let rpu = rpus.frame(true).obu();
    let (bytes, cap) = output(
        Some(&mut *dynamic),
        Unit::Whole,
        frame.clone(),
        Some(5000),
        true,
    );
    assert_eq!(bytes, [&frame[..at], &rpu, &frame[at..]].concat());
    assert_eq!(cap, Some(5000 + rpu.len() as u64));
    assert!(bytes.windows(3).any(|w| w == T35_DOLBY_VISION));
    assert!(!bytes.windows(3).any(|w| w == T35_HDR10_PLUS));
    // Borrowed path (`output_cow`): same invariant, no 0x003C ahead of 0x003B.
    let rpu_borrowed = rpus.frame(false).obu();
    let (borrowed_bytes, borrowed_cap) = output_cow(
        Some(&mut *dynamic),
        Unit::Whole,
        std::borrow::Cow::Borrowed(&frame),
        Some(5000),
        false,
    );
    assert_eq!(
        borrowed_bytes,
        [&frame[..at], &rpu_borrowed, &frame[at..]].concat()
    );
    assert_eq!(borrowed_cap, Some(5000 + rpu_borrowed.len() as u64));
    assert!(borrowed_bytes.windows(3).any(|w| w == T35_DOLBY_VISION));
    assert!(!borrowed_bytes.windows(3).any(|w| w == T35_HDR10_PLUS));
    // Tiles streamed as units: the first takes only the RPU OBU, the last nothing.
    let rpu = rpus.frame(false).obu();
    let grown = Some(5000 + rpu.len() as u64);
    let mut sequencer = crate::amf::units::Sequencer::default();
    let tiles = vec![(1, av1_frame(0x21)), (2, vec![0x22, 0x01, 0x22])];
    let sent = deliver(&mut sequencer, Some(&mut *dynamic), 2, STREAMED, &tiles);
    let first = av1_frame(0x21);
    assert_eq!(
        sent,
        [
            (
                Unit::Slice { index: 0 },
                [&first[..at], &rpu, &first[at..]].concat(),
                grown
            ),
            (Unit::Last { index: 1 }, vec![0x22, 0x01, 0x22], grown),
        ]
    );
    assert_eq!(
        (dynamic.report.rpus, dynamic.report.unmeasured_rpus),
        (3, 0)
    );
    assert!(warnings.snapshot().is_empty());

    // Non-DV AV1 HDR10+ continues to splice the 0x003C HDR10+ T.35 OBU cleanly.
    let mut hdr10_plus = Dynamic::new(Codec::Av1);
    hdr10_plus.take(Ok(Some(readout(6, 100, 700))), Instant::now());
    let units = frame_units(Codec::Av1, &measured).unwrap();
    let (plain_bytes, plain_cap) = output(
        Some(&mut hdr10_plus),
        Unit::Whole,
        frame.clone(),
        Some(5000),
        true,
    );
    assert_eq!(plain_bytes, [&frame[..at], &units, &frame[at..]].concat());
    assert_eq!(plain_cap, Some(5000 + units.len() as u64));
    assert!(plain_bytes.windows(3).any(|w| w == T35_HDR10_PLUS));
    assert!(!plain_bytes.windows(3).any(|w| w == T35_DOLBY_VISION));
}

#[test]
fn an_av1_dolby_vision_frame_without_hdr10_plus_or_a_place_says_so() {
    // HDR10+ off: the RPU alone before the frame.
    let mut dynamic = Dynamic::with(av1_dolby_vision(false), false);
    let mut rpus = dovi::Writer::new(1000).with_profile(dovi::Profile::P101);
    let frame = av1_frame(0x10);
    let rpu = rpus.frame(false).obu();
    let (bytes, cap) = output(
        Some(&mut dynamic),
        Unit::Whole,
        frame.clone(),
        Some(5000),
        false,
    );
    assert_eq!(bytes, [&frame[..5], &rpu, &frame[5..]].concat());
    assert_eq!(cap, Some(5000 + rpu.len() as u64));
    assert_eq!((dynamic.report.spliced, dynamic.report.stand_in), (1, 0));
    // A temporal unit with no frame OBU has no place: it goes out as AMF
    // wrote it, counted, and the RPU is not appended after it.
    let bare = frame[..5].to_vec();
    let (bytes, cap) = output(
        Some(&mut dynamic),
        Unit::Whole,
        bare.clone(),
        Some(5000),
        false,
    );
    assert_eq!((bytes, cap), (bare, Some(5000)));
    assert_eq!(dynamic.report.no_insertion, 1);
    assert!(dynamic.rpu.is_empty());
}

#[test]
fn hlg_streams_want_hdr_vivid_on_hevc_and_dolby_vision_8_4() {
    let on = butterpollo_config::config::Config::default();
    let off = butterpollo_config::config::Config::parse("hdr_dynamic_metadata = false\n").unwrap();
    let config = |codec, hdr_format| butterpollo_media_policy::rtsp::Negotiated {
        codec,
        hdr: true,
        hdr_format,
        ..Default::default()
    };
    let hlg = |t35, dolby_vision| Wanted {
        codec: Codec::Hevc,
        t35,
        dolby_vision,
        hlg: true,
        full_range: false,
        packed: None,
    };
    assert_eq!(wanted(&config(1, 2), &on), Some(hlg(true, false)));
    assert_eq!(wanted(&config(1, 2), &off), None);
    assert_eq!(wanted(&config(1, 8), &on), Some(hlg(true, true)));
    assert_eq!(wanted(&config(1, 8), &off), Some(hlg(false, true)));
    // AV1 HLG: HDR Vivid has no AV1 carriage and HDR10+ is PQ only.
    assert_eq!(wanted(&config(2, 2), &on), None);
    // The writers follow: HLG units and 8.4 RPUs.
    let (writer, rpus) = hlg(true, true).writers(1000);
    assert!(writer.hlg());
    assert_eq!(rpus.unwrap().profile(), dovi::Profile::P84);
    let (writer, rpus) = dolby_vision(true).writers(1000);
    assert!(!writer.hlg());
    assert_eq!(rpus.unwrap().profile(), dovi::Profile::P81);
}

#[test]
fn a_dolby_vision_8_4_frame_carries_hdr_vivid_for_hlg_and_an_8_4_rpu() {
    let warnings = butterpollo_media_policy::RecordedWarnings::default();
    let mut stats = FakeStats {
        readout: Some(readout(6, 100, 700)),
        ..Default::default()
    };
    let wanted = Wanted {
        hlg: true,
        full_range: false,
        ..dolby_vision(true)
    };
    let mut slot = start(wanted, Some(&mut stats), &warnings);
    sample(&mut slot, Some(&mut stats), &warnings);
    let dynamic = slot.as_deref_mut().unwrap();
    let measured = readout(6, 100, 700).frame_stats().unwrap();
    let units = hdr_dynamic::hlg_frame_units(Codec::Hevc, &measured).unwrap();
    let mut rpus = dovi::Writer::new(1000).with_profile(dovi::Profile::P84);
    rpus.sample(
        &hdr_dynamic::StatsSmoother::default()
            .update(&measured)
            .unwrap(),
    );
    let rpu = rpus.frame(false).nal();
    let frame = keyframe();
    let at = insert_offset(Codec::Hevc, &frame).unwrap();
    let (bytes, cap) = output(Some(dynamic), Unit::Whole, frame.clone(), Some(5000), false);
    assert_eq!(bytes, [&frame[..at], &units, &frame[at..], &rpu].concat());
    assert_eq!(cap, Some(5000 + (units.len() + rpu.len()) as u64));
    assert!(warnings.snapshot().is_empty());
}

#[test]
fn every_dolby_vision_frame_ends_with_an_rpu_counted_in_its_cap() {
    let mut dynamic = Dynamic::with(dolby_vision(false), false);
    let mut metadata = butterpollo_media_policy::hdr::Metadata::display(1000., 0.005, 400.);
    metadata.max_fall = 150;
    dynamic.set_metadata(metadata);
    dynamic.set_target(600);
    let mut rpus = dovi::Writer::new(600);
    rpus.set_metadata(metadata);
    // A keyframe, whole: the RPU after its last slice.
    let frame = keyframe();
    let expected = rpus.frame(true).nal();
    let (bytes, cap) = output(
        Some(&mut dynamic),
        Unit::Whole,
        frame.clone(),
        Some(5000),
        true,
    );
    assert_eq!(bytes, [frame.clone(), expected.clone()].concat());
    assert_eq!(cap, Some(5000 + expected.len() as u64));
    // A streamed frame in slices: the first and middle units go out as
    // they are, the last takes the RPU, and all count it.
    let expected = rpus.frame(false).nal();
    let grown = Some(5000 + expected.len() as u64);
    let mut sequencer = crate::amf::units::Sequencer::default();
    let [streamed, ..] = frames();
    let sent = deliver(
        &mut sequencer,
        Some(&mut dynamic),
        1,
        streamed.0,
        &streamed.1,
    );
    assert_eq!(
        sent,
        [
            (
                Unit::Slice { index: 0 },
                [aud(), nal(1, &[0xA1])].concat(),
                grown
            ),
            (Unit::Slice { index: 1 }, nal(1, &[0xA2]), grown),
            (
                Unit::Last { index: 2 },
                [nal(1, &[0xA3]), expected].concat(),
                grown
            ),
        ]
    );
    // Static metadata only: the stream's light levels as L1.
    let parsed = ending_rpu(&sent[2].1);
    assert_eq!(parsed, &rpus.frame(false).nal()[..]);
    assert_eq!(dynamic.report.unmeasured_rpus, 2);
    // An empty output gets no RPU.
    assert_eq!(
        output(
            Some(&mut dynamic),
            Unit::Whole,
            Vec::new(),
            Some(5000),
            false
        ),
        (Vec::<u8>::new(), Some(5000))
    );
}

#[test]
fn dolby_vision_takes_each_sample_and_hdr10_plus_goes_first() {
    let warnings = butterpollo_media_policy::RecordedWarnings::default();
    let mut stats = FakeStats {
        readout: Some(readout(6, 100, 700)),
        ..Default::default()
    };
    let mut slot = start(dolby_vision(true), Some(&mut stats), &warnings);
    sample(&mut slot, Some(&mut stats), &warnings);
    let dynamic = slot.as_deref_mut().unwrap();
    let measured = readout(6, 100, 700).frame_stats().unwrap();
    let units = frame_units(Codec::Hevc, &measured).unwrap();
    let mut rpus = dovi::Writer::new(1000);
    rpus.sample(
        &hdr_dynamic::StatsSmoother::default()
            .update(&measured)
            .unwrap(),
    );
    let rpu = rpus.frame(false).nal();
    let frame = keyframe();
    let at = insert_offset(Codec::Hevc, &frame).unwrap();
    let (bytes, cap) = output(Some(dynamic), Unit::Whole, frame.clone(), Some(5000), false);
    assert_eq!(bytes, [&frame[..at], &units, &frame[at..], &rpu].concat());
    assert_eq!(cap, Some(5000 + (units.len() + rpu.len()) as u64));
    assert_eq!(dynamic.report.unmeasured_rpus, 0);
    assert!(warnings.snapshot().is_empty());
}

#[test]
fn dolby_vision_without_statistics_goes_on_from_the_static_metadata_and_says_so() {
    // An input without the statistics pass: HDR10+ off, RPUs from the
    // static values.
    let warnings = butterpollo_media_policy::RecordedWarnings::default();
    let mut slot = start(dolby_vision(true), None::<&mut FakeStats>, &warnings);
    let dynamic = slot.as_deref_mut().expect("Dolby Vision went off");
    assert!(!dynamic.measuring && !dynamic.wanted.t35);
    let mut codes: Vec<_> = warnings.snapshot().into_iter().map(|w| w.code).collect();
    codes.sort();
    assert_eq!(codes, ["hdr_dolby_vision", "hdr_dynamic_metadata"]);
    let frame = keyframe();
    let (bytes, _) = output(Some(dynamic), Unit::Whole, frame.clone(), None, false);
    assert_eq!(&bytes[..frame.len()], &frame[..], "HDR10+ went in");

    // A pass that fails mid-stream: the RPUs go back to the static values.
    let warnings = butterpollo_media_policy::RecordedWarnings::default();
    let mut stats = FakeStats {
        fail_at: Some(2),
        readout: Some(readout(5, 200, 600)),
        ..Default::default()
    };
    let mut slot = start(dolby_vision(true), Some(&mut stats), &warnings);
    sample(&mut slot, Some(&mut stats), &warnings);
    assert!(slot.as_ref().unwrap().dovi.as_ref().unwrap().measured());
    sample(&mut slot, Some(&mut stats), &warnings);
    let dynamic = slot.as_deref_mut().expect("Dolby Vision went off");
    assert!(stats.stopped && !dynamic.measuring && !dynamic.wanted.t35);
    assert!(!dynamic.dovi.as_ref().unwrap().measured());
    let shown = warnings.snapshot();
    assert_eq!(shown.len(), 2);
    assert!(
        shown
            .iter()
            .all(|w| w.message.contains("the rest of this stream")),
        "{shown:?}"
    );
    let (bytes, _) = output(Some(dynamic), Unit::Whole, frame.clone(), None, false);
    assert_eq!(&bytes[..frame.len()], &frame[..]);
    let mut rpus = dovi::Writer::new(1000);
    assert_eq!(ending_rpu(&bytes), &rpus.frame(false).nal()[..]);
    sample(&mut slot, Some(&mut stats), &warnings);
    assert_eq!(stats.submits, 2, "a pass after the failure");
}

#[test]
fn packed_444_never_carries_dolby_vision() {
    for (t35, packed, hdr10_plus) in [
        (false, Packed::Static, false),
        (true, Packed::Static, false),
        (false, Packed::Hdr10Plus, false),
        (true, Packed::Hdr10Plus, true),
    ] {
        let mut stats = FakeStats::default();
        let warnings = butterpollo_media_policy::RecordedWarnings::default();
        let wanted = Wanted {
            packed: Some(packed),
            ..dolby_vision(t35)
        };
        let slot = start(wanted, Some(&mut stats), &warnings);
        assert_eq!(slot.is_some(), hdr10_plus);
        assert!(slot.is_none_or(|dynamic| dynamic.dovi.is_none()));
        assert_eq!(stats.enables, u32::from(hdr10_plus));
        let shown = warnings.snapshot();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].code, "hdr_dolby_vision");
        assert!(shown[0].message.contains("packed 4:4:4"));
    }
}

/// What the sender gets for one frame AMF returned as `units`
/// (`OutputBufferType`, bytes), as `Encoder::poll_once` hands them on.
fn deliver(
    sequencer: &mut crate::amf::units::Sequencer,
    mut dynamic: Option<&mut Dynamic>,
    pts: i64,
    meta: crate::amf::units::Meta,
    units: &[(i64, Vec<u8>)],
) -> Vec<(Unit, Vec<u8>, Option<u64>)> {
    use crate::amf::units::Step;
    let mut sent = vec![];
    for (kind, bytes) in units {
        let (unit, bytes) = match sequencer.push(pts, Some(*kind), bytes, || meta).step {
            Step::Hold => continue,
            Step::Unit(unit, bytes) => (unit, bytes),
            Step::Whole(bytes) => (Unit::Whole, bytes),
        };
        let (bytes, cap) = output(dynamic.as_deref_mut(), unit, bytes, Some(5000), meta.idr);
        sent.push((unit, bytes, cap));
    }
    sent
}
const STREAMED: crate::amf::units::Meta = crate::amf::units::Meta {
    streamed: true,
    idr: false,
};
const KEYFRAME: crate::amf::units::Meta = crate::amf::units::Meta {
    streamed: false,
    idr: true,
};
fn aud() -> Vec<u8> {
    nal(35, &[0x50])
}
/// A frame's metadata and its `(pts, bytes)` slices.
type Frame = (crate::amf::units::Meta, Vec<(i64, Vec<u8>)>);
/// A streamed frame in three slices, the first behind an AUD; a
/// one-slice frame; and a keyframe in three slices, joined.
fn frames() -> [Frame; 3] {
    [
        (
            STREAMED,
            vec![
                (1, [aud(), nal(1, &[0xA1])].concat()),
                (1, nal(1, &[0xA2])),
                (2, nal(1, &[0xA3])),
            ],
        ),
        (STREAMED, vec![(2, [aud(), nal(1, &[0xB1])].concat())]),
        (
            KEYFRAME,
            vec![
                (
                    1,
                    [
                        aud(),
                        nal(32, &[0x0C]),
                        nal(33, &[0x01]),
                        nal(34, &[0xC1]),
                        nal(19, &[0xC2]),
                    ]
                    .concat(),
                ),
                (1, nal(19, &[0xC3])),
                (2, nal(19, &[0xC4])),
            ],
        ),
    ]
}

#[test]
fn slice_output_carries_dynamic_metadata_on_each_frames_first_unit() {
    let mut dynamic = Dynamic::new(Codec::Hevc);
    let sample = readout(2, 150, 650);
    let units = frame_units(Codec::Hevc, &sample.frame_stats().unwrap()).unwrap();
    dynamic.take(Ok(Some(sample)), Instant::now());
    let grown = Some(5000 + units.len() as u64);
    let mut sequencer = crate::amf::units::Sequencer::default();
    let [streamed, single, keyframe] = frames();
    // Slice 0 alone gets the units, after its AUD; the frame's every
    // unit gets the cap it gained.
    assert_eq!(
        deliver(
            &mut sequencer,
            Some(&mut dynamic),
            1,
            streamed.0,
            &streamed.1
        ),
        [
            (
                Unit::Slice { index: 0 },
                [aud(), units.clone(), nal(1, &[0xA1])].concat(),
                grown
            ),
            (Unit::Slice { index: 1 }, nal(1, &[0xA2]), grown),
            (Unit::Last { index: 2 }, nal(1, &[0xA3]), grown),
        ]
    );
    assert_eq!(
        deliver(&mut sequencer, Some(&mut dynamic), 2, single.0, &single.1),
        [(
            Unit::Last { index: 0 },
            [aud(), units.clone(), nal(1, &[0xB1])].concat(),
            grown
        )]
    );
    // A keyframe is joined: the units go after its AUD and parameter
    // sets, before its first IDR slice.
    assert_eq!(
        deliver(
            &mut sequencer,
            Some(&mut dynamic),
            3,
            keyframe.0,
            &keyframe.1
        ),
        [(
            Unit::Whole,
            [
                aud(),
                nal(32, &[0x0C]),
                nal(33, &[0x01]),
                nal(34, &[0xC1]),
                units.clone(),
                nal(19, &[0xC2]),
                nal(19, &[0xC3]),
                nal(19, &[0xC4]),
            ]
            .concat(),
            grown
        )]
    );
    // A first slice with no place for the units: none of its frame's
    // units count any.
    let bare = [(1, aud()), (2, nal(1, &[0xD1]))];
    assert_eq!(
        deliver(&mut sequencer, Some(&mut dynamic), 4, STREAMED, &bare),
        [
            (Unit::Slice { index: 0 }, aud(), Some(5000)),
            (Unit::Last { index: 1 }, nal(1, &[0xD1]), Some(5000)),
        ]
    );
}

#[test]
fn without_dynamic_metadata_every_output_byte_is_amfs() {
    let off = butterpollo_config::config::Config::parse("hdr_dynamic_metadata = false\n").unwrap();
    let config = butterpollo_media_policy::rtsp::Negotiated {
        codec: 1,
        hdr: true,
        ..Default::default()
    };
    assert_eq!(wanted(&config, &off), None, "the setting is off");
    // Off: what AMF wrote, unspliced.
    let mut sequencer = crate::amf::units::Sequencer::default();
    for (pts, (meta, units)) in frames().into_iter().enumerate() {
        let sent = deliver(&mut sequencer, None, pts as i64, meta, &units);
        let input: Vec<u8> = units.iter().flat_map(|(_, bytes)| bytes.clone()).collect();
        let bytes: Vec<u8> = sent
            .iter()
            .flat_map(|(_, bytes, _)| bytes.clone())
            .collect();
        assert_eq!(bytes, input);
        assert!(sent.iter().all(|&(_, _, cap)| cap == Some(5000)));
    }
    assert_eq!(
        output(None, Unit::Whole, keyframe(), None, true),
        (keyframe(), None)
    );
}

#[test]
fn the_receivers_display_peak_leaves_the_units() {
    let mut dynamic = Dynamic::new(Codec::Hevc);
    let sample = readout(1, 300, 700);
    let stats: FrameStats = sample.frame_stats().unwrap();
    dynamic.take(Ok(Some(sample)), Instant::now());
    dynamic.set_target(2600);
    assert_eq!(dynamic.display_peak, 2600);
    let frame = keyframe();
    let at = insert_offset(Codec::Hevc, &frame).unwrap();
    let units = frame_units(Codec::Hevc, &stats).unwrap();
    assert_eq!(
        dynamic.first_unit(frame.clone()),
        [&frame[..at], &units, &frame[at..]].concat()
    );
}

#[test]
fn a_full_range_stream_gets_full_range_rpus() {
    let off = butterpollo_config::config::Config::default();
    let mut stream = butterpollo_media_policy::rtsp::Negotiated {
        codec: 1,
        hdr: true,
        hdr_format: 4,
        ..Default::default()
    };
    assert!(!wanted(&stream, &off).unwrap().full_range);
    stream.csc_mode |= 1;
    let wanted = wanted(&stream, &off).unwrap();
    assert!(wanted.full_range);
    let (_, rpus) = wanted.writers(600);
    assert!(rpus.unwrap().frame(true).full_range);
}
