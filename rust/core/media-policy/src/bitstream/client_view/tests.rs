//! Recordings from an Intel chip (UHD Graphics, Gen 9.5), each slice cut after its header.
use super::super::rbsp::units;
use super::super::{RepairHeaders, repaired};
use super::*;

/// Three slots: picture 0, then two that are renewed in turn every four pictures.
const H264: &[u8] = include_bytes!("../fixtures/intel-h264-repair.bin");
pub(in super::super) const HEVC: &[u8] = include_bytes!("../fixtures/intel-hevc-repair.bin");
/// Asked at picture 31 to use picture 0, which it had dropped, it used the lost picture 30 and
/// said nothing.
const IGNORED: &[u8] = include_bytes!("../fixtures/intel-hevc-ignored.bin");
/// Pictures 17 to 19 rejected at picture 20, which H.264 writes as commands that count
/// `frame_num` back to pictures the client never had.
const REJECTED: &[u8] = include_bytes!("../fixtures/intel-h264-rejected.bin");

/// The first picture not decoded, the repair, and the picture it is asked to use.
pub(in super::super) type Loss = (u64, u64, u64);
pub(in super::super) const LOSSES: [Loss; 5] = [
    (27, 31, 24),
    (33, 35, 32),
    (41, 42, 40),
    (45, 47, 44),
    (45, 51, 44),
];

fn pictures(codec: u8, stream: &[u8]) -> Vec<&[u8]> {
    let mut cuts = Vec::new();
    let mut open = false;
    for (start, _) in units(stream) {
        let (slice, first) = if codec == 0 {
            (matches!(stream[start] & 31, 1 | 5), stream[start + 1] >> 7)
        } else {
            ((stream[start] >> 1) & 63 < 32, stream[start + 2] >> 7)
        };
        // A picture begins with the first unit after the slices of the one before.
        if cuts.is_empty() || (open && (!slice || first == 1)) {
            cuts.push(start - 3);
            open = false;
        }
        open |= slice;
    }
    cuts.push(stream.len());
    cuts.windows(2).map(|cut| &stream[cut[0]..cut[1]]).collect()
}

type Played = std::result::Result<Vec<Vec<u8>>, (u64, String)>;

/// Plays a recording as a host sends it, wire frames counted from 1: the pictures the client
/// decodes, or the first one that is not accepted.
pub(in super::super) fn play(codec: u8, stream: &[u8], losses: &[Loss]) -> Played {
    let mut view = ClientView::for_codec(codec).unwrap();
    let mut headers = RepairHeaders::for_codec(codec);
    let mut missed = std::collections::BTreeSet::new();
    let mut all = Vec::new();
    for (number, encoded) in (0..).zip(pictures(codec, stream)) {
        let loss = losses.iter().find(|(_, repair, _)| *repair == number);
        if let Some(&(first, repair, _)) = loss {
            missed.extend(first..repair);
            assert!(view.missed(first + 1), "{first} is remembered");
        }
        let skipped = missed.len() as u64;
        if let Some(RepairHeaders::Hevc(order)) = &mut headers {
            order.leave_out(view.lost_orders());
        }
        let sent = repaired(headers.as_mut(), encoded, skipped).unwrap();
        let named = loss.map(|(.., named)| named + 1);
        view.picture(number + 1, encoded, &sent, named)
            .map_err(|error| (number, error.to_string()))?;
        all.push((number, sent.into_owned()));
    }
    all.retain(|(number, _)| !missed.contains(number));
    Ok(all.into_iter().map(|(_, sent)| sent).collect())
}

fn count(played: Played) -> std::result::Result<usize, (u64, String)> {
    played.map(|pictures| pictures.len())
}

#[test]
fn a_chips_repairs_are_decodable_by_the_standard() {
    for (codec, stream) in [(0, H264), (1, HEVC)] {
        assert_eq!(count(play(codec, stream, &LOSSES)), Ok(47), "codec {codec}");
        assert_eq!(count(play(codec, stream, &[])), Ok(60), "without a loss");
    }
}

#[test]
fn a_repair_from_another_picture_is_refused() {
    let asked = "predicted from another picture than asked for";
    assert_eq!(
        count(play(1, IGNORED, &[])),
        Ok(60),
        "right while nothing is lost"
    );
    assert_eq!(play(1, IGNORED, &[(27, 31, 0)]), Err((31, asked.into())));
    for (codec, stream) in [(0, H264), (1, HEVC)] {
        assert_eq!(
            play(codec, stream, &[(27, 31, 0)]),
            Err((31, asked.into())),
            "codec {codec}"
        );
    }
}

#[test]
fn a_picture_from_what_the_client_lost_is_refused() {
    // The recording goes on from lost pictures here: nobody asked it for a repair.
    for (codec, stream) in [(0, H264), (1, HEVC)] {
        let mut view = ClientView::for_codec(codec).unwrap();
        let mut headers = RepairHeaders::for_codec(codec);
        for (number, encoded) in (0..23).zip(pictures(codec, stream)) {
            if number == 22 {
                assert!(view.missed(20));
            }
            let skipped = if number == 22 { 3 } else { 0 };
            let sent = repaired(headers.as_mut(), encoded, skipped).unwrap();
            assert_eq!(
                view.picture(number + 1, encoded, &sent, None).is_ok(),
                number < 22,
                "codec {codec} picture {number}"
            );
        }
    }
}

#[test]
fn commands_that_count_back_over_the_gap_are_refused() {
    assert!(play(0, REJECTED, &[]).is_ok());
    let (picture, error) = play(0, REJECTED, &[(17, 20, 16)]).unwrap_err();
    assert_eq!(picture, 20, "{error}");
    assert!(error.contains("not there"), "{error}");
}

#[test]
fn a_keyframe_makes_everything_right_again() {
    for (codec, stream) in [(0, H264), (1, HEVC)] {
        let pictures = pictures(codec, stream);
        let mut view = ClientView::for_codec(codec).unwrap();
        for (number, encoded) in (1..).zip(&pictures[..9]) {
            view.picture(number, encoded, encoded, None).unwrap();
        }
        assert!(view.kept(9) && view.kept(1) && !view.kept(8) && !view.kept(10));
        // Picture 12 cannot follow picture 8.
        assert!(view.picture(10, pictures[12], pictures[12], None).is_err());
        view.picture(10, pictures[0], pictures[0], None).unwrap();
        assert!(view.kept(10) && !view.kept(9));
        view.picture(11, pictures[1], pictures[1], None).unwrap();
        assert!(!view.missed(1), "before anything the client got");
    }
}

#[test]
fn a_cut_or_foreign_header_is_an_error_and_never_a_panic() {
    for (codec, stream) in [(0, H264), (1, HEVC)] {
        let pictures = pictures(codec, stream);
        for number in [0, 1, 4, 5] {
            for end in 0..pictures[number].len() {
                let mut view = ClientView::for_codec(codec).unwrap();
                for (frame, before) in (1..).zip(&pictures[..number]) {
                    view.picture(frame, before, before, None).unwrap();
                }
                let cut = &pictures[number][..end];
                let _ = view.picture(20, cut, cut, None);
                let mut changed = pictures[number].to_vec();
                changed[end] ^= 0x55;
                let _ = view.picture(20, &changed, &changed, None);
            }
        }
        let other = if codec == 0 { HEVC } else { H264 };
        let mut view = ClientView::for_codec(codec).unwrap();
        assert!(view.picture(1, other, other, None).is_err());
    }
}

/// `RUBYLIGHT_TEST_INTEL_RECORDINGS`: lines of `<codec>,<file>,<first>-<repair>-<named>;...`, whole
/// recordings from a chip with the losses they were made for. What the client gets of each is
/// written next to the list, for a decoder to try.
#[test]
#[ignore = "needs recordings"]
fn every_recording_is_accepted() {
    let list = std::env::var("RUBYLIGHT_TEST_INTEL_RECORDINGS").unwrap();
    let list = std::path::Path::new(&list);
    let mut failed = Vec::new();
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut fields = line.splitn(3, ',');
        let codec = fields.next().unwrap().parse().unwrap();
        let file = fields.next().unwrap();
        let losses: Vec<Loss> = fields
            .next()
            .unwrap()
            .split_terminator(';')
            .map(|loss| {
                let mut parts = loss.split('-').map(|part| part.parse().unwrap());
                let mut part = || parts.next().unwrap();
                (part(), part(), part())
            })
            .collect();
        let result = play(codec, &std::fs::read(file).unwrap(), &losses);
        match result {
            Ok(sent) => {
                let name = std::path::Path::new(file).file_name().unwrap();
                std::fs::write(list.with_file_name(name), sent.concat()).unwrap();
            }
            Err(error) => failed.push((file.to_owned(), error)),
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
