use super::{ensure_live_dwm, repair_target, target_in, warn_once, windows_impl};
use std::{
    cell::Cell,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

thread_local! {
    /// How often this thread asked whom the drivers deliver to.
    pub(in crate::input) static ASKED: Cell<u32> = const { Cell::new(0) };
}

#[test]
fn a_dead_dwm_is_replaced_by_the_console_sessions() {
    // The id a closed session's dwm left behind (the "I forgot my PIN" session).
    assert_eq!(repair_target(Some(13252), &[(2720, 1)], 1), Some(2720));
}

#[test]
fn the_console_dwm_already_named_is_left_alone() {
    assert_eq!(repair_target(Some(2720), &[(2720, 1)], 1), None);
}

#[test]
fn a_state_nobody_wrote_stays_as_it_is() {
    // xinputhid then delivers to everyone; an id would shut the others out.
    assert_eq!(repair_target(None, &[(2720, 1)], 1), None);
}

#[test]
fn only_a_state_of_one_number_is_read_and_so_written() {
    assert_eq!(target_in(&2720_u32.to_le_bytes()), Some(2720));
    assert_eq!(target_in(&[]), None);
    // A later Windows might keep more there. Four bytes over it would drop the rest.
    assert_eq!(target_in(&[0xa0, 0x0a, 0, 0, 1, 0, 0, 0]), None);
    assert_eq!(target_in(&[0xa0, 0x0a]), None);
}

#[test]
fn a_cleared_state_is_filled() {
    // An input manager that is shut down in order writes 0, though the console's still runs.
    assert_eq!(repair_target(Some(0), &[(2720, 1)], 1), Some(2720));
}

#[test]
fn a_closing_sessions_dwm_gives_way_while_it_still_runs() {
    // Windows says the child session is gone a moment before its dwm has ended.
    assert_eq!(
        repair_target(Some(45704), &[(2684, 1), (45704, 3)], 1),
        Some(2684)
    );
}

#[test]
fn another_sessions_live_dwm_gives_way_to_the_consoles() {
    // A second user's session is still open, but the console (and its lock screen) is session 3.
    assert_eq!(
        repair_target(Some(2720), &[(2720, 1), (9000, 3)], 3),
        Some(9000)
    );
}

#[test]
fn nothing_is_written_without_a_console_dwm() {
    // Between sessions: no dwm in the console session yet.
    assert_eq!(repair_target(Some(13252), &[(2720, 1)], 2), None);
    assert_eq!(repair_target(Some(13252), &[], 1), None);
}

#[test]
fn only_the_first_failure_is_logged() {
    let warned = AtomicBool::new(false);
    assert!(!warn_once(Ok(()), &warned));
    assert!(warn_once(Err(anyhow::anyhow!("denied")), &warned));
    assert!(!warn_once(Err(anyhow::anyhow!("denied")), &warned));
    assert!(!warn_once(Ok(()), &warned));
}

/// For a real PC, before and after a child session: what the host runs, with the state read around
/// it and the time it takes. Writes nothing but the console dwm's own id. Needs the test binary
/// started as SYSTEM (a one-time task with the principal S-1-5-18), signed in at the console.
#[test]
#[ignore = "points Windows' Xbox pad drivers at the console's dwm; run as SYSTEM"]
fn the_drivers_deliver_to_the_consoles_dwm() {
    assert!(
        crate::process::is_system(),
        "only SYSTEM may read the state"
    );
    let console = crate::process::console_session();
    let dwms = windows_impl::dwms().unwrap();
    let before = windows_impl::read_target().unwrap();
    println!("console session {console}, dwms (pid, session) {dwms:?}");
    println!(
        "before: {before:?}, to write: {:?}",
        repair_target(before, &dwms, console)
    );
    let mut took: Vec<Duration> = (0..21)
        .map(|_| {
            let started = Instant::now();
            ensure_live_dwm();
            started.elapsed()
        })
        .collect();
    let first = took.remove(0);
    took.sort();
    let after = windows_impl::read_target().unwrap();
    println!(
        "after: {after:?}; the first call took {first:?}, the next 20 {:?} (median) to {:?}",
        took[10], took[19]
    );
    assert!(before.is_none() || dwms.contains(&(after.unwrap(), console)));
}
