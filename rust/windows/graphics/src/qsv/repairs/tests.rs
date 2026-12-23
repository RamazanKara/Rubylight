//! The whole encoder against a stand-in runtime that keeps and uses references as an Intel chip
//! does, or goes wrong in one way or another. What the client can decode is judged by what the
//! stand-in really did, not by what the host read.

use super::super::{
    Encoder,
    card_tests::{intel, logged, picture},
    config::Memory,
    session::tests::{
        Mode,
        card::{Api, behave, open, opened},
        stream::made,
    },
};
use super::*;
use crate::capture::{ComGuard, Device};
use anyhow::Result;
use std::collections::BTreeMap;

fn stream(codec: u8, references: u32) -> Negotiated {
    Negotiated {
        width: 326,
        height: 180,
        fps: 60,
        codec,
        bitrate_kbps: 10_000,
        references,
        ..Default::default()
    }
}

/// The first frame that is lost, and the one before whose encoding the host learns of it. The
/// client decodes nothing in between.
type Loss = (u64, u64);

#[derive(Debug, Default, PartialEq)]
struct Run {
    keyframes: Vec<u64>,
    repairs: Vec<u64>,
    /// Frames that were encoded twice.
    twice: Vec<u64>,
    warnings: usize,
    opened: usize,
}

struct Case<'a> {
    mode: Mode,
    frames: u64,
    losses: &'a [Loss],
    /// From this frame on at half the rate.
    halved: Option<u64>,
}

impl Case<'_> {
    fn run(&self, gpu: &Device, name: &str) -> Result<Run> {
        let gpu = intel(gpu, &format!("{name} {:?}", self.mode));
        behave(self.mode, Api::Vpl);
        let mut run = Run::default();
        let log = logged(|| self.play(&gpu, &mut run))?;
        run.warnings = log
            .iter()
            .filter(|line| line.contains("WARN") && !line.contains("colour conversion"))
            .count();
        run.opened = opened().len();
        assert!(
            opened().iter().all(|memory| *memory == Memory::Card),
            "a repair is no reason to leave the card"
        );
        Ok(run)
    }

    fn play(&self, gpu: &Device, run: &mut Run) -> Result<()> {
        let config = Config::default();
        let mut encoder = Encoder::with_runtime(&stream(HEVC, 0), gpu.clone(), &config, open)?;
        encoder.set_next_frame(1);
        // Which wire frame each of the encoder's pictures was sent as, and those the client has.
        let mut frames = BTreeMap::new();
        let mut client = Vec::new();
        for frame in 1..=self.frames {
            let mut keyframe = false;
            for (first, _) in self.losses.iter().filter(|(_, told)| *told == frame) {
                keyframe |= !encoder.invalidate_ref_frames(*first, frame - 1);
            }
            if self.halved == Some(frame) {
                encoder.session.change_bitrate(5_000)?;
            }
            let rate = match self.halved {
                Some(from) if frame >= from => 5_000,
                _ => 10_000,
            };
            let image = picture(gpu, frame as u32)?;
            let encoded = encoder.encode_gpu(&image, keyframe, rate)?.remove(0);
            let made = made();
            let sent = *made.last().unwrap();
            assert!(!encoder.invalidation_pending());
            if made.len() > 1 {
                assert!(encoded.idr);
                run.twice.push(frame);
            }
            if encoded.idr {
                run.keyframes.push(frame);
                client.clear();
            }
            if encoded.after_invalidation {
                run.repairs.push(frame);
            }
            if sent.order == 0 {
                frames.clear();
            }
            frames.insert(sent.order, frame);
            let lost = |(first, told): &Loss| (*first..*told).contains(&frame);
            if self.losses.iter().any(lost) {
                continue;
            }
            // The one rule: a client is never sent what it cannot decode.
            if let Some(from) = sent.from {
                let from = frames[&from];
                assert!(
                    client.contains(&from),
                    "{:?}: frame {frame} from {from}, which the client lost",
                    self.mode
                );
            }
            client.push(frame);
        }
        Ok(())
    }
}

fn losses_are_repaired(gpu: &Device, name: &str) -> Result<()> {
    let run = Case {
        mode: Mode::Plain,
        frames: 60,
        // One frame, several, two losses close together, and a repair that is lost as well.
        losses: &[(10, 12), (20, 22), (30, 31), (33, 35), (41, 43), (41, 48)],
        halved: None,
    }
    .run(gpu, name)?;
    let expected = Run {
        keyframes: vec![1],
        repairs: vec![12, 22, 31, 35, 43, 48],
        opened: 1,
        ..Default::default()
    };
    assert_eq!(run, expected);
    Ok(())
}

#[test]
fn a_loss_is_repaired_without_a_keyframe() -> Result<()> {
    losses_are_repaired(&Device::warp_for_test()?, "repaired")
}

#[test]
#[ignore = "requires a GPU with NV12 and P010 UAVs; no display or encoder changes"]
fn gpu_a_loss_is_repaired_without_a_keyframe() -> Result<()> {
    let _com = ComGuard::new()?;
    losses_are_repaired(&Device::new("")?, "gpu repaired")
}

/// The keyframe stays kept until another picture has repaired a loss. From then on two later ones
/// take turns, so a loss that is reported late can outlast both. A keyframe answers it, as it
/// answers every loss without repairs.
#[test]
fn a_loss_that_outlasts_the_kept_pictures_gets_a_keyframe() -> Result<()> {
    let warp = Device::warp_for_test()?;
    for (losses, keyframes, repairs) in [
        ([(10, 30), (40, 46)], vec![1], vec![30, 46]),
        ([(10, 12), (20, 26)], vec![1, 26], vec![12]),
    ] {
        let run = Case {
            mode: Mode::Plain,
            frames: 60,
            losses: &losses,
            halved: None,
        }
        .run(&warp, "late")?;
        let expected = Run {
            keyframes,
            repairs,
            opened: 1,
            ..Default::default()
        };
        assert_eq!(run, expected, "{losses:?}");
    }
    Ok(())
}

/// Whatever the driver does wrong, a keyframe comes at once and the stream goes on. After the
/// second time no repair is tried.
#[test]
fn a_driver_that_does_not_do_as_asked_costs_a_keyframe_each_time() -> Result<()> {
    let warp = Device::warp_for_test()?;
    let losses = [(10, 12), (20, 26), (40, 42)];
    for (mode, keyframes, repairs, twice, warnings, encoders) in [
        // The third loss gets a keyframe without another try.
        (
            Mode::IgnoresReference,
            vec![1, 12, 26, 42],
            vec![],
            vec![12, 26],
            2,
            1,
        ),
        (
            Mode::UnreadableRepair,
            vec![1, 12, 26, 42],
            vec![],
            vec![12, 26],
            2,
            1,
        ),
        (
            Mode::IgnoresReferenceOnce,
            vec![1, 12],
            vec![26, 42],
            vec![12],
            1,
            1,
        ),
        // Seen with the first picture that is not a keyframe.
        (
            Mode::Unreadable,
            vec![1, 2, 12, 26, 42],
            vec![],
            vec![2],
            1,
            1,
        ),
        // Another encoder without any list. A picture that failed was not made.
        (Mode::RepairFails, vec![1, 12, 26, 42], vec![], vec![], 1, 2),
    ] {
        let run = Case {
            mode,
            frames: 50,
            losses: &losses,
            halved: None,
        }
        .run(&warp, "wrong")?;
        let expected = Run {
            keyframes,
            repairs,
            twice,
            warnings,
            opened: encoders,
        };
        assert_eq!(run, expected, "{mode:?}");
    }
    // It forgets the others with a repair, as the host does: nothing is wrong with that.
    let run = Case {
        mode: Mode::OtherCommand,
        frames: 50,
        losses: &[(10, 12), (20, 22), (40, 42)],
        halved: None,
    }
    .run(&warp, "wrong")?;
    let expected = Run {
        keyframes: vec![1],
        repairs: vec![12, 22, 42],
        opened: 1,
        ..Default::default()
    };
    assert_eq!(run, expected);
    Ok(())
}

/// An encoder that fails over older pictures is not asked for them again by the next stream, whose
/// start would stumble in the same way. One that used the wrong picture may do better next time.
#[test]
fn the_next_stream_does_not_stumble_over_the_same_failure() -> Result<()> {
    let warp = Device::warp_for_test()?;
    let run = |mode, name| {
        Case {
            mode,
            frames: 20,
            losses: &[(10, 12)],
            halved: None,
        }
        .run(&warp, name)
    };
    let keyframes = |warnings, opened| Run {
        keyframes: vec![1, 12],
        warnings,
        opened,
        ..Default::default()
    };
    assert_eq!(run(Mode::RepairFails, "remembered")?, keyframes(1, 2));
    assert_eq!(run(Mode::RepairFails, "remembered")?, keyframes(0, 1));
    assert_eq!(
        run(Mode::RepairFails, "another card")?,
        keyframes(1, 2),
        "only there"
    );
    for _ in 0..2 {
        let expected = Run {
            twice: vec![12],
            ..keyframes(1, 1)
        };
        assert_eq!(run(Mode::IgnoresReference, "remembered")?, expected);
    }
    Ok(())
}

/// The encoder failed with older pictures and without, and works through main memory: later streams
/// there get their repairs.
#[test]
fn a_failure_of_the_card_is_not_blamed_on_the_repairs() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "the card");
    let (card, main) = (Memory::Card, Memory::Main);
    for (ways, repairs) in [
        (&[card, card, main][..], false),
        (&[card, card, main], false),
        (&[main], true),
    ] {
        behave(Mode::CardAtPicture, Api::Vpl);
        let config = Config::default();
        let mut encoder = Encoder::with_runtime(&stream(HEVC, 0), gpu.clone(), &config, open)?;
        assert!(encoder.supports_invalidation());
        encoder.set_next_frame(1);
        let encoded = encoder.encode_gpu(&picture(&gpu, 1)?, true, 10_000)?;
        assert!(encoded[0].idr);
        assert_eq!(opened(), ways);
        assert_eq!(encoder.supports_invalidation(), repairs);
    }
    Ok(())
}

#[test]
fn a_driver_that_keeps_no_picture_gets_no_repair_to_make() -> Result<()> {
    let warp = Device::warp_for_test()?;
    let run = Case {
        mode: Mode::IgnoresMark,
        frames: 40,
        losses: &[(10, 17), (25, 32)],
        halved: None,
    }
    .run(&warp, "no mark")?;
    assert_eq!(run.keyframes, [1, 17, 32]);
    assert!(run.repairs.is_empty() && run.twice.is_empty());
    assert_eq!(run.warnings, 1, "said once");
    Ok(())
}

#[test]
fn a_loss_right_after_a_keyframe_gets_another() -> Result<()> {
    let warp = Device::warp_for_test()?;
    for (first, repaired) in [(1, false), (2, false), (3, false), (4, true)] {
        let run = Case {
            mode: Mode::Plain,
            frames: 20,
            losses: &[(first, 6)],
            halved: None,
        }
        .run(&warp, "early")?;
        let keyframes = if repaired { vec![1] } else { vec![1, 6] };
        assert_eq!(run.keyframes, keyframes, "frame {first}");
        assert_eq!(run.warnings, 0);
    }
    Ok(())
}

#[test]
fn repairs_go_on_after_a_new_rate() -> Result<()> {
    let warp = Device::warp_for_test()?;
    // Once in place and once with an encoder that opens again.
    for mode in [Mode::Plain, Mode::NoResetOption] {
        let run = Case {
            mode,
            frames: 40,
            // The last one spans the change, whose keyframe is its repair.
            losses: &[(10, 12), (30, 32), (17, 20)],
            halved: Some(20),
        }
        .run(&warp, "rate")?;
        assert_eq!(run.keyframes, [1, 20], "{mode:?}");
        assert_eq!(run.repairs, [12, 32], "{mode:?}");
    }
    Ok(())
}

/// Clients that ask for keyframes, H.264, AV1, the setting, and drivers without the function: one
/// reference and no list, as before there were repairs.
#[test]
fn for_everybody_else_nothing_changes() -> Result<()> {
    let warp = Device::warp_for_test()?;
    let off = Config::parse("amd_ltr_frames = 0\n")?;
    let plain = Config::default();
    for (number, (codec, references, config, mode)) in [
        (0, 0, &plain, Mode::Plain),
        (1, 1, &plain, Mode::Plain),
        (1, 0, &off, Mode::Plain),
        (2, 0, &plain, Mode::Plain),
        (1, 0, &plain, Mode::OneReference),
        (1, 0, &plain, Mode::NoLists),
    ]
    .into_iter()
    .enumerate()
    {
        let gpu = intel(&warp, &format!("nothing changes {number}"));
        behave(mode, Api::Vpl);
        let mut encoder =
            Encoder::with_runtime(&stream(codec, references), gpu.clone(), config, open)?;
        assert!(!encoder.supports_invalidation(), "{number}");
        for frame in 1..=6 {
            let encoded = encoder.encode_gpu(&picture(&gpu, frame)?, false, 10_000)?;
            assert_eq!(encoded[0].idr, frame == 1, "{number}");
            assert!(!encoded[0].ltr_marked && !encoded[0].after_invalidation);
        }
        assert!(!encoder.invalidate_ref_frames(4, 5) && !encoder.invalidation_pending());
        let made = made();
        assert_eq!(made.len(), 6);
        assert!(
            made.iter().all(|made| !made.listed && made.references == 1),
            "{number}"
        );
        assert_eq!(opened(), [Memory::Card], "{number}");
    }
    Ok(())
}

#[test]
fn a_failure_of_the_card_itself_still_ends_in_main_memory() -> Result<()> {
    let gpu = intel(&Device::warp_for_test()?, "both");
    behave(Mode::CardLater, Api::Vpl);
    let mut encoder = Encoder::with_runtime(&stream(1, 0), gpu.clone(), &Config::default(), open)?;
    let mut keyframes = Vec::new();
    for frame in 1..=8 {
        if encoder.encode_gpu(&picture(&gpu, frame)?, false, 10_000)?[0].idr {
            keyframes.push(frame);
        }
    }
    // Every encoder on the card fails with its third picture: once with lists, once without.
    assert_eq!(keyframes, [1, 3, 5]);
    assert_eq!(opened(), [Memory::Card, Memory::Card, Memory::Main]);
    Ok(())
}

#[test]
fn what_is_asked_of_a_driver() {
    let mut repairs = Repairs::new(4);
    let mut asked = Vec::new();
    for frame in 1..=9u32 {
        let (ask, wishes) = repairs.ask(frame == 1, frame - 1).unwrap();
        asked.push((wishes.from, wishes.forget, wishes.keep));
        let way = repairs.way.as_mut().unwrap();
        let raw = RawFrame {
            bytes: vec![0],
            idr: frame == 1,
            started: std::time::Instant::now(),
            presentation: std::time::Instant::now(),
            ready_at: std::time::Instant::now(),
        };
        let plan = ask.plan.clone();
        way.accept(frame.into(), &plan, ask, &raw);
        repairs.next_frame += 1;
    }
    assert_eq!(
        asked,
        [
            (None, None, Some((0, 0))),
            (Some(0), None, Some((1, 1))),
            (Some(1), None, Some((2, 2))),
            (Some(2), Some(1), Some((3, 1))),
            (Some(3), None, None),
            (Some(4), None, None),
            (Some(5), None, None),
            (Some(6), Some(2), Some((7, 2))),
            (Some(7), None, None),
        ]
    );
    // One slot that is due again at once would forget the picture this one is predicted from.
    let mut repairs = Repairs::new(3);
    repairs.set_next_frame(4);
    let way = repairs.way.as_mut().unwrap();
    way.slots[1] = Some(Kept { frame: 3, order: 6 });
    way.references.accepted(2, &way.references.plan(2, true));
    way.references.accepted(3, &way.references.plan(3, false));
    let (ask, wishes) = repairs.ask(false, 7).unwrap();
    assert_eq!(
        (wishes.from, wishes.forget, wishes.keep),
        (Some(6), None, None)
    );
    assert_eq!(ask.plan.mark, None);
}

#[test]
fn the_references_follow_the_client_and_the_setting() -> Result<()> {
    let of = |codec, references, config: &str| -> Result<_> {
        Ok(super::references(
            &stream(codec, references),
            &Config::parse(config)?,
        ))
    };
    assert_eq!(of(HEVC, 0, "")?, Some(4));
    assert_eq!(of(HEVC, 16, "")?, Some(4));
    assert_eq!(of(HEVC, 3, "")?, Some(3));
    assert_eq!(of(HEVC, 2, "")?, None);
    assert_eq!(of(HEVC, 1, "")?, None);
    assert_eq!(of(HEVC, 0, "amd_ltr_frames = 0\n")?, None);
    assert_eq!(of(HEVC, 0, "amd_ltr_frames = 2\n")?, Some(3));
    for codec in [0, 2] {
        assert_eq!(of(codec, 0, "")?, None);
    }
    Ok(())
}
