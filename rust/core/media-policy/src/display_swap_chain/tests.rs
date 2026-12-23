//! Tests for the choice between D3D11 and the D3D12 copy queue, and for the way back.
use super::*;

const W11_24H2: u32 = 26100;

fn capable() -> Pc {
    Pc {
        build: Some(W11_24H2),
        driver: true,
    }
}
fn choice(text: &str) -> Choice {
    Choice::of(&Config::parse(text).unwrap())
}

#[test]
fn it_is_off_until_a_person_turns_it_on() {
    assert_eq!(choice(""), Choice::Off);
    for (value, expected) in [
        ("true", Choice::On),
        ("on", Choice::On),
        ("1", Choice::On),
        ("enabled", Choice::On),
        ("false", Choice::Off),
        ("off", Choice::Off),
        ("0", Choice::Off),
        ("disabled", Choice::Off),
    ] {
        assert_eq!(
            choice(&format!("{SETTING} = {value}\n")),
            expected,
            "{value}"
        );
    }
}

#[test]
fn on_is_on_wherever_the_pc_can_honour_it() {
    let on = decide(Choice::On, capable(), None);
    assert_eq!((on.d3d12, on.why), (true, Why::SetOn));
    let off = decide(Choice::Off, capable(), None);
    assert_eq!((off.d3d12, off.why), (false, Why::SetOff));
    // On cannot conjure up a swap chain the PC does not have, and says so.
    let no_driver = Pc {
        driver: false,
        ..capable()
    };
    let old = Pc {
        build: Some(26099),
        ..no_driver
    };
    for (pc, why) in [(no_driver, Why::Driver), (old, Why::OldWindows)] {
        let decision = decide(Choice::On, pc, None);
        assert_eq!((decision.d3d12, decision.why), (false, why));
    }
    // The build could not be read, but the driver asked Windows itself.
    let unread = Pc {
        build: None,
        ..capable()
    };
    assert!(decide(Choice::On, unread, None).d3d12);
}

#[test]
fn a_failed_display_stays_on_d3d11_although_set_to_on() {
    let on = decide(Choice::On, capable(), Some(Trouble::NoPicture));
    assert!(!on.d3d12);
    assert_eq!(on.trouble(), Some(Trouble::NoPicture));
    let off = decide(Choice::Off, capable(), Some(Trouble::NoPicture));
    assert_eq!(off.trouble(), None, "Off needs no warning");
}

/// Watches a display on the copy queue through `sights`, each with its time in milliseconds.
fn watch(sights: &[(u64, Sight)]) -> Vec<Option<Trouble>> {
    let decision = decide(Choice::On, capable(), None);
    let mut watch = FirstPicture::new(&decision);
    let start = Instant::now();
    sights
        .iter()
        .map(|&(ms, sight)| {
            let now = start + Duration::from_millis(ms);
            watch.see(sight, now)
        })
        .collect()
}
/// Windows draws on the display, and the driver took no picture yet.
fn drawn() -> Sight {
    Sight {
        drawn: true,
        ..Sight::default()
    }
}
/// The display had a swap chain and is switched off now.
fn dark() -> Sight {
    Sight {
        drawn: false,
        ..drawn()
    }
}

#[test]
fn a_drawn_display_without_a_picture_for_three_seconds_goes_back() {
    let sights = [0, 2_999, 3_000, 9_000].map(|ms| (ms, drawn()));
    assert_eq!(
        watch(&sights),
        [None, None, Some(Trouble::NoPicture), None],
        "after three seconds, and said once"
    );
    // Refused, and Windows did not come back with another swap chain.
    let refused = Sight {
        refused: true,
        ..dark()
    };
    assert_eq!(
        watch(&[(0, refused), (3_000, refused)]),
        [None, Some(Trouble::NoPicture)]
    );
    // Refused, and the next swap chain's picture came: the usual start of every second display.
    let picture = Sight {
        pictures: 1,
        refused: true,
        ..drawn()
    };
    assert_eq!(watch(&[(0, refused), (3_000, picture)]), [None, None]);

    // A display on D3D11 is not watched.
    let d3d11 = decide(Choice::Off, capable(), None);
    assert!(!FirstPicture::new(&d3d11).waiting());
}

#[test]
fn a_desktop_on_which_nothing_moves_is_no_failure() {
    // Windows draws a new swap chain once. Nothing follows for an hour.
    let still = Sight {
        pictures: 1,
        ..drawn()
    };
    assert_eq!(
        watch(&[(0, drawn()), (1_000, still), (3_600_000, still)]),
        [None; 3]
    );
}

#[test]
fn a_display_that_is_switched_off_is_no_failure() {
    // Off before its first picture, for a minute, then on again: the three seconds start anew.
    assert_eq!(
        watch(&[
            (0, drawn()),
            (2_000, dark()),
            (60_000, dark()),
            (61_000, drawn()),
            (63_999, drawn()),
        ]),
        [None; 5]
    );
}

#[test]
fn a_stream_that_starts_at_the_lock_screen_is_no_failure() {
    // The screen of a locked PC is off, and Windows gave the display no swap chain (issue #117).
    // The host wakes it, and the lock screen is drawn.
    let locked = Sight::default();
    let shown = Sight {
        pictures: 1,
        ..drawn()
    };
    assert_eq!(
        watch(&[
            (0, locked),
            (60_000, locked),
            (61_000, drawn()),
            (62_000, shown)
        ]),
        [None; 4]
    );
}

#[test]
fn the_second_lost_device_or_one_hung_copy_sends_the_display_back() {
    let start = Instant::now();
    let after = |s| start + Duration::from_secs(s);
    let mut ledger = Ledger::new();
    ledger.created(1, 10, true);
    ledger.report(10, Event::DeviceLost, start);
    // The driver and the host report the same loss.
    ledger.report(10, Event::DeviceLost, after(1));
    assert_eq!(ledger.trouble(1), None);
    ledger.report(10, Event::DeviceLost, after(60));
    assert_eq!(ledger.leaves(1), Some(Trouble::DeviceLost));

    ledger.created(2, 20, true);
    ledger.report(20, Event::CopyTimeout, start);
    assert_eq!(ledger.leaves(2), Some(Trouble::CopyTimeout));
}

#[test]
fn trouble_is_remembered_for_its_display_only() {
    let now = Instant::now();
    let mut ledger = Ledger::new();
    ledger.created(1, 10, true);
    ledger.created(2, 20, true);
    ledger.failed(1, Trouble::NoPicture);
    assert_eq!(
        (ledger.leaves(1), ledger.leaves(2)),
        (Some(Trouble::NoPicture), None)
    );

    // Created again on D3D11: it stays there, and nothing more has to be done.
    ledger.created(1, 11, false);
    assert_eq!(ledger.leaves(1), None);
    assert_eq!(ledger.trouble(1), Some(Trouble::NoPicture));

    // Neither a D3D11 display's trouble nor an earlier display's says anything.
    ledger.created(3, 30, false);
    ledger.report(30, Event::CopyTimeout, now);
    ledger.failed(3, Trouble::NoPicture);
    ledger.report(20, Event::DeviceLost, now);
    ledger.created(2, 21, true);
    ledger.report(20, Event::CopyTimeout, now);
    assert_eq!((ledger.trouble(2), ledger.trouble(3)), (None, None));
}

#[test]
fn the_console_names_the_active_swap_chain_and_the_reason() {
    let says = |pc, trouble| decide(Choice::On, pc, trouble).sentence();
    let on = says(capable(), None);
    assert!(on.contains("uses the D3D12 copy queue"), "{on}");
    let old = Pc {
        build: Some(22631),
        driver: false,
    };
    let old = says(old, None);
    assert!(old.contains("uses D3D11") && old.contains("24H2"), "{old}");
    let failed = says(capable(), Some(Trouble::CopyTimeout));
    assert!(
        failed.contains("until Rubylight restarts") && failed.contains("D3D11"),
        "{failed}"
    );
}
