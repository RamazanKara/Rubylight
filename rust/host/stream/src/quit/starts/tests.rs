//! Replay delayed Cancel at every later boundary of a two-device history.

use super::*;

const DEVICES: [&str; 2] = ["first", "second"];
const KINDS: [Kind; 6] = [
    Kind::Desktop,
    Kind::Coop(1),
    Kind::Background(2),
    Kind::Screen,
    Kind::Isolated,
    Kind::Work(3),
];

/// Independent oracle: each object remembers its most recent start time.
/// The latest remaining object wins, regardless of type or whether away.
#[derive(Clone, Debug)]
struct Object {
    when: usize,
    id: String,
    gone: bool,
}
type World = [[Option<Object>; KINDS.len()]; DEVICES.len()];

fn newest(world: &World, who: usize) -> Option<(usize, &Object)> {
    world[who]
        .iter()
        .enumerate()
        .filter_map(|(slot, item)| Some((slot, item.as_ref()?)))
        .max_by_key(|(_, item)| item.when)
}

fn check(starts: &Starts, world: &World, who: usize, slot: usize, when: usize, receipt: &Ticket) {
    // Every delayed execution gets its own copy, leaving the history intact
    // for the next delay. Compare the entire surviving set on both devices.
    let copy = Starts(Mutex::new(starts.lock().clone()));
    let device = DEVICES[who];
    let newest = newest(world, who);
    let changed = newest.is_some_and(|(_, item)| item.when > when);
    let stop = newest.is_some_and(|(_, item)| item.when == when && !item.gone);
    match copy.claim(device, receipt, false) {
        Claim::Changed => assert!(changed),
        Claim::Gone => assert!(!changed && !stop),
        Claim::Stop(actual) => {
            assert!(stop);
            assert_eq!(actual, *receipt);
            copy.finished(device, &actual.id);
        }
        Claim::Busy => panic!("no other launch holds the turn"),
    }
    let book = copy.lock();
    for (d, slots) in world.iter().enumerate() {
        let list = book
            .devices
            .get(DEVICES[d])
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut living = 0;
        for (i, object) in slots.iter().enumerate() {
            if let Some(item) = object
                && !item.gone
                && !(d == who && slot == i && stop)
            {
                living += 1;
                assert!(
                    list.iter()
                        .any(|s| s.ticket.id == item.id && s.ended().is_none())
                );
            }
        }
        assert_eq!(list.iter().filter(|s| s.ended().is_none()).count(), living);
    }
}

#[test]
fn cancel_after_every_delay_in_two_devices_random_histories() {
    let mut random = 516u64;
    let mut draw = |bound| {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        (random >> 32) as usize % bound
    };
    for _ in 0..24 {
        let starts = Arc::new(Starts::default());
        let mut world = World::default();
        let mut waiting = Vec::new();
        for when in 0..48 {
            let who = draw(DEVICES.len());
            let device = DEVICES[who];
            let slot = draw(KINDS.len());
            let kind = KINDS[slot];
            let object = &mut world[who][slot];
            match (draw(7), object.as_ref()) {
                (0, _) | (_, None) | (1, _) => {
                    // Start or resume (a desktop keeps its generation).
                    let id = object
                        .as_ref()
                        .filter(|o| !o.gone && kind == Kind::Desktop)
                        .map_or_else(|| format!("{device}-{when}"), |o| o.id.clone());
                    let opening = starts.begin(device, None);
                    assert!(opening.publish(kind, &id));
                    *object = Some(Object {
                        when,
                        id,
                        gone: false,
                    });
                }
                (2, Some(o)) => starts.left(device, &o.id),
                (3 | 4, Some(o)) => {
                    // Kicked or expired past the remembered interval.
                    starts.remove(device, &o.id);
                    *object = None;
                }
                (5, Some(o)) => {
                    starts.finished(device, &o.id);
                    if matches!(kind, Kind::Coop(_)) {
                        object.as_mut().unwrap().gone = true;
                    } else {
                        *object = None;
                    }
                }
                _ => drop(starts.begin(device, None)), // failed start
            }
            for (who, device) in DEVICES.iter().enumerate() {
                let ticket = starts.latest(device);
                let Some((slot, o)) = newest(&world, who) else {
                    assert!(ticket.is_none());
                    continue;
                };
                let ticket = ticket.unwrap();
                assert_eq!(ticket.id, o.id);
                assert_eq!(ticket.kind, KINDS[slot]);
                waiting.push((who, slot, o.when, ticket));
            }
            for (who, slot, then, ticket) in &waiting {
                check(&starts, &world, *who, *slot, *then, ticket);
            }
        }
    }
}
