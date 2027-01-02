//! Recordings from an Intel chip (UHD Graphics, Gen 9.5), each slice cut after its header.
use super::super::PictureOrder;
use super::super::rbsp::units;
use super::*;

/// Three slots: picture 0, then two that are renewed in turn every four pictures.
pub(in super::super) const HEVC: &[u8] = include_bytes!("../fixtures/intel-hevc-repair.bin");
/// Asked at picture 31 to use picture 0, which it had dropped, it used the lost picture 30 and
/// said nothing.
const IGNORED: &[u8] = include_bytes!("../fixtures/intel-hevc-ignored.bin");

/// The first picture not decoded, the repair, and the picture it is asked to use.
pub(in super::super) type Loss = (u64, u64, u64);
pub(in super::super) const LOSSES: [Loss; 5] = [
    (27, 31, 24),
    (33, 35, 32),
    (41, 42, 40),
    (45, 47, 44),
    (45, 51, 44),
];

fn pictures(stream: &[u8]) -> Vec<&[u8]> {
    let mut cuts = Vec::new();
    let mut open = false;
    for (start, _) in units(stream) {
        let slice = (stream[start] >> 1) & 63 < 32;
        // A picture begins with the first unit after the slices of the one before.
        if cuts.is_empty() || (open && (!slice || stream[start + 2] >> 7 == 1)) {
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
pub(in super::super) fn play(stream: &[u8], losses: &[Loss]) -> Played {
    let mut view = ClientView::default();
    let mut order = PictureOrder::default();
    let mut missed = std::collections::BTreeSet::new();
    let mut all = Vec::new();
    for (number, encoded) in (0..).zip(pictures(stream)) {
        let loss = losses.iter().find(|(_, repair, _)| *repair == number);
        if let Some(&(first, repair, _)) = loss {
            missed.extend(first..repair);
            assert!(view.missed(first + 1), "{first} is remembered");
        }
        order.leave_out(view.lost_orders());
        let sent = order.rewrite(encoded).unwrap();
        let sent = sent.unwrap_or_else(|| encoded.to_vec());
        let named = loss.map(|(.., named)| named + 1);
        view.picture(number + 1, encoded, &sent, named)
            .map_err(|error| (number, error.to_string()))?;
        all.push((number, sent));
    }
    all.retain(|(number, _)| !missed.contains(number));
    Ok(all.into_iter().map(|(_, sent)| sent).collect())
}

fn count(played: Played) -> std::result::Result<usize, (u64, String)> {
    played.map(|pictures| pictures.len())
}

#[test]
fn a_chips_repairs_are_decodable_by_the_standard() {
    assert_eq!(count(play(HEVC, &LOSSES)), Ok(47));
    assert_eq!(count(play(HEVC, &[])), Ok(60), "without a loss");
}

#[test]
fn an_independent_picture_does_not_confirm_a_repair_from_a_named_reference() {
    let pictures = pictures(HEVC);
    let mut view = ClientView::default();
    assert!(!view.picture(1, pictures[0], pictures[0], Some(1)).unwrap());
    assert!(view.picture(2, pictures[1], pictures[1], None).unwrap());
}

#[test]
fn a_repair_from_another_picture_is_refused() {
    let asked = "predicted from another picture than asked for";
    assert_eq!(
        count(play(IGNORED, &[])),
        Ok(60),
        "right while nothing is lost"
    );
    assert_eq!(play(IGNORED, &[(27, 31, 0)]), Err((31, asked.into())));
    assert_eq!(play(HEVC, &[(27, 31, 0)]), Err((31, asked.into())));
}

#[test]
fn a_picture_from_what_the_client_lost_is_refused() {
    // The recording goes on from lost pictures here: nobody asked it for a repair.
    let mut view = ClientView::default();
    let mut order = PictureOrder::default();
    for (number, encoded) in (0..23).zip(pictures(HEVC)) {
        if number == 22 {
            assert!(view.missed(20));
        }
        order.leave_out(view.lost_orders());
        let sent = order.rewrite(encoded).unwrap();
        let sent = sent.as_deref().unwrap_or(encoded);
        assert_eq!(
            view.picture(number + 1, encoded, sent, None).is_ok(),
            number < 22,
            "picture {number}"
        );
    }
}

#[test]
fn a_keyframe_makes_everything_right_again() {
    let pictures = pictures(HEVC);
    let mut view = ClientView::default();
    for (number, encoded) in (1..).zip(&pictures[..9]) {
        view.picture(number, encoded, encoded, None).unwrap();
    }
    // Itself, the one before, and of the kept ones those that are not replaced.
    let kept: Vec<_> = (1..=10).filter(|frame| view.kept(*frame)).collect();
    assert_eq!(kept, [1, 5, 8, 9]);
    // Picture 12 cannot follow picture 8.
    assert!(view.picture(10, pictures[12], pictures[12], None).is_err());
    view.picture(10, pictures[0], pictures[0], None).unwrap();
    assert!(view.kept(10) && !view.kept(9));
    view.picture(11, pictures[1], pictures[1], None).unwrap();
    assert!(!view.missed(1), "before anything the client got");
}

#[test]
fn a_cut_or_foreign_header_is_an_error_and_never_a_panic() {
    let pictures = pictures(HEVC);
    for number in [0, 1, 4, 5] {
        for end in 0..pictures[number].len() {
            let mut view = ClientView::default();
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
}

/// `RUBYLIGHT_TEST_INTEL_RECORDINGS`: lines of `<file>,<first>-<repair>-<named>;...`, whole
/// recordings from a chip with the losses they were made for. What the client gets of each is
/// written next to the list, for a decoder to try.
#[test]
#[ignore = "needs recordings"]
fn every_recording_is_accepted() {
    let list = std::env::var("RUBYLIGHT_TEST_INTEL_RECORDINGS").unwrap();
    let list = std::path::Path::new(&list);
    let mut failed = Vec::new();
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut fields = line.splitn(2, ',');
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
        let result = play(&std::fs::read(file).unwrap(), &losses);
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
