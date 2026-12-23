use super::*;

fn stream(slots: usize) -> References {
    let mut references = References::new(slots, Counter::Explicit).filling_first();
    references.repair_whatever_it_costs();
    references
}

fn send(references: &mut References, frame: u64, idr: bool) -> Plan {
    let plan = references.plan(frame, idr);
    references.accepted(frame, &plan);
    plan
}

#[test]
fn every_slot_is_filled_right_after_a_keyframe_and_then_in_turn() {
    for (slots, wanted) in [
        (3, vec![(6, 0), (7, 1), (8, 2), (12, 1), (16, 2), (20, 1)]),
        (2, vec![(6, 0), (7, 1), (8, 1), (12, 1), (16, 1), (20, 1)]),
    ] {
        let mut references = stream(slots);
        let marks: Vec<_> = (6..=20)
            .filter_map(|frame| Some((frame, send(&mut references, frame, frame == 6).mark?)))
            .collect();
        assert_eq!(marks, wanted);
    }
    // As before for everybody else.
    let mut references = References::new(3, Counter::Explicit);
    let marks: Vec<_> = (6..=13)
        .filter_map(|frame| Some((frame, send(&mut references, frame, frame == 6).mark?)))
        .collect();
    assert_eq!(marks, [(6, 0), (8, 1), (12, 2)]);
}

#[test]
fn a_loss_before_the_slots_are_filled_gets_a_keyframe() {
    for (first, repaired) in [(5, false), (6, false), (7, false), (8, true)] {
        let mut references = stream(3);
        for frame in 5..=9 {
            send(&mut references, frame, frame == 5);
        }
        assert_eq!(references.invalidate(first, first), repaired, "{first}");
        assert_eq!(references.repairing_from(), repaired.then_some(first));
    }
}

#[test]
fn a_frame_the_encoder_dropped_repairs_nothing() {
    let mut references = stream(3);
    for frame in 1..=13 {
        send(&mut references, frame, frame == 1);
    }
    // Slots: 1, 12, 8.
    assert!(!references.keep(|_| true));
    assert!(references.keep(|frame| frame != 8));
    assert!(references.invalidate(10, 10));
    assert_eq!(references.plan(14, false).reference, Some(0));
    assert!(references.keep(|_| false));
    assert!(!references.invalidate(10, 10));
    assert_eq!(references.repairing_from(), None);
}
