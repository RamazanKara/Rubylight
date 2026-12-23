//! Lost pictures are not listed for a client that never had them.
use super::super::client_view::tests::{HEVC, LOSSES, play};
use super::*;

/// The pictures each header lists that are not among the ones decoded before.
fn listed_in_vain<'a>(pictures: impl IntoIterator<Item = &'a [u8]>) -> usize {
    let mut order = PictureOrder::default();
    let mut decoded = Vec::new();
    let mut in_vain = 0;
    for picture in pictures {
        // Without it a stream that is wide already is not followed.
        order.leave_out(Vec::new());
        order.plan_rewrite(picture).unwrap();
        let own = order.picture.as_ref().unwrap().poc;
        if own == 0 {
            decoded.clear();
        }
        decoded.push(own);
        let known = order.known.iter();
        in_vain += known.filter(|order| !decoded.contains(order)).count();
    }
    in_vain
}

#[test]
fn a_header_lists_only_what_the_client_has() {
    let sent = play(HEVC, &LOSSES).unwrap();
    assert_eq!(listed_in_vain(sent.iter().map(Vec::as_slice)), 0);
    // The encoder's own headers do list lost ones, or this test would show nothing.
    let mut whole = play(HEVC, &[]).unwrap();
    let mut number = 0;
    whole.retain(|_| {
        number += 1;
        !LOSSES
            .iter()
            .any(|(first, repair, _)| (*first..*repair).contains(&(number - 1)))
    });
    assert_eq!(whole.len(), sent.len());
    assert!(listed_in_vain(whole.iter().map(Vec::as_slice)) > 0);
}

#[test]
fn an_encoder_that_writes_a_wide_order_is_followed_from_the_start() {
    let wide = play(HEVC, &[]).unwrap().concat();
    let sent = play(&wide, &LOSSES).unwrap();
    assert_eq!(sent.len(), 47);
    assert_eq!(listed_in_vain(sent.iter().map(Vec::as_slice)), 0);
    // Without a loss it is the encoder's own.
    assert_eq!(play(&wide, &[]).unwrap().concat(), wide);
}

#[test]
fn a_picture_that_is_used_stays_listed_and_nothing_lost_changes_no_byte() {
    let pictures = play(HEVC, &[]).unwrap();
    let mut plain = PictureOrder::default();
    let mut order = PictureOrder::default();
    // Up to the recording's first repair each is predicted from the one before.
    for (number, picture) in (0i64..).zip(&pictures[..31]) {
        order.leave_out(vec![number - 1]);
        let changed = order.rewrite(picture).unwrap();
        let sent = changed.as_deref().unwrap_or(picture);
        plain.leave_out(Vec::new());
        plain.plan_rewrite(sent).unwrap();
        if number > 0 {
            assert!(plain.known.contains(&(number - 1)), "{number}");
        }
        assert_eq!(plain.rewrite(picture), Ok(None), "wide enough already");
    }
}
