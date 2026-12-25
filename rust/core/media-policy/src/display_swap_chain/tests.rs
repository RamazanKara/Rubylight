//! Tests for the choice between D3D11 and D3D12, and for the way back.
use super::*;
use crate::encoder_gpu::{AMD_VENDOR, INTEL_VENDOR, NVIDIA_VENDOR};

const W11_24H2: u32 = 26100;

fn card(name: &str, vendor: u32, luid: u32) -> Card {
    Card {
        name: name.into(),
        vendor,
        luid: (luid, 0),
    }
}
fn rx9070() -> Card {
    card("AMD Radeon RX 9070 XT", AMD_VENDOR, 8)
}
fn rx7900() -> Card {
    card("AMD Radeon RX 7900 XT", AMD_VENDOR, 7)
}
const CAPABLE: Pc = Pc {
    build: Some(W11_24H2),
    driver: true,
    compute: true,
    card: true,
};
/// A display on D3D12 or on D3D11, copied at normal priority.
fn on(d3d12: bool) -> Decision {
    let choice = if d3d12 { Choice::On } else { Choice::Off };
    decide(choice, CAPABLE, None)
}
fn choice(text: &str) -> Choice {
    Choice::of(&Config::parse(text).unwrap())
}

#[test]
fn a_saved_switch_keeps_its_meaning_and_nothing_saved_is_automatic() {
    assert_eq!(choice(""), Choice::Automatic);
    for (value, expected) in [
        ("auto", Choice::Automatic),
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
fn automatic_is_d3d12_on_every_card_with_a_compute_queue() {
    let automatic = |pc| decide(Choice::Automatic, pc, None);
    let decision = automatic(CAPABLE);
    assert_eq!((decision.d3d12, &decision.why), (true, &Why::Automatic));
    assert!(decision.sentence().contains("every graphics card"));
    // D3D11 where Windows or the driver is too old, or no card is known.
    for build in [Some(26099), Some(22631), None] {
        let pc = Pc { build, ..CAPABLE };
        assert_eq!(automatic(pc).why, Why::OldWindows, "{build:?}");
    }
    let no_driver = Pc {
        driver: false,
        ..CAPABLE
    };
    let no_card = Pc {
        card: false,
        ..CAPABLE
    };
    for (pc, why) in [
        (no_driver, Why::Driver),
        (COPY_ENGINE, Why::OldDriver),
        (no_card, Why::NoCard),
    ] {
        let decision = automatic(pc);
        assert_eq!((decision.d3d12, decision.why), (false, why));
    }
}

/// A driver before 8.1.4 copies on the card's copy engine: 28 to 59 ms for a 4K HDR picture on a
/// Radeon RX 9000 (issues #256 and #370). Only On uses it.
const COPY_ENGINE: Pc = Pc {
    compute: false,
    ..CAPABLE
};

#[test]
fn a_persons_choice_wins_wherever_the_pc_can_honour_it() {
    let no_card = Pc {
        card: false,
        ..CAPABLE
    };
    for pc in [CAPABLE, COPY_ENGINE, no_card] {
        let on = decide(Choice::On, pc, None);
        assert_eq!((on.d3d12, on.why), (true, Why::SetOn));
        let off = decide(Choice::Off, pc, None);
        assert_eq!((off.d3d12, off.why), (false, Why::SetOff));
    }
    // On cannot conjure up a swap chain the PC does not have, and says so.
    let no_driver = Pc {
        driver: false,
        ..CAPABLE
    };
    assert_eq!(decide(Choice::On, no_driver, None).why, Why::Driver);
    // The build could not be read, but the driver asked Windows itself.
    let unread = Pc {
        build: None,
        ..CAPABLE
    };
    assert!(decide(Choice::On, unread, None).d3d12);
}

#[test]
fn a_failed_display_stays_on_d3d11_also_when_set_to_on() {
    for choice in [Choice::Automatic, Choice::On] {
        let decision = decide(choice, CAPABLE, Some(Trouble::NoPicture));
        assert!(!decision.d3d12);
        assert_eq!(decision.trouble(), Some(Trouble::NoPicture));
    }
    let off = decide(Choice::Off, CAPABLE, Some(Trouble::NoPicture));
    assert_eq!(off.trouble(), None, "Off needs no warning");
}

#[test]
fn the_rendering_card_is_the_only_one_or_the_one_the_driver_took() {
    let [big, small] = [rx7900(), card("Radeon Graphics", AMD_VENDOR, 8)];
    let both = [small.clone(), big.clone()];
    assert_eq!(rendering(&both, Some(big.luid)), Some(&big));
    assert_eq!(rendering(&both, Some(small.luid)), Some(&small));
    assert_eq!(rendering(&both, None), None, "Windows picks one of two");
    assert_eq!(rendering(&both, Some((99, 0))), None);
    assert_eq!(rendering(std::slice::from_ref(&big), None), Some(&big));
    assert_eq!(rendering(&[], Some(big.luid)), None);
}

/// Watches a display on D3D12 through `sights`, each with its time in milliseconds.
fn watch(sights: &[(u64, Sight)]) -> Vec<Option<Trouble>> {
    let mut watch = FirstPicture::new(&on(true));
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
        renders: rx7900().luid,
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
    // Refused, another swap chain came, and the display was switched off before its first picture.
    let next = Sight {
        refused: true,
        ..drawn()
    };
    let off = [
        (0, refused),
        (500, next),
        (1_000, refused),
        (9_000, refused),
    ];
    assert_eq!(watch(&off), [None; 4]);
    // Switched on again and drawn without a picture, it has failed all the same.
    let again = [(0, next), (1_000, refused), (2_000, next), (5_000, next)];
    assert_eq!(watch(&again), [None, None, None, Some(Trouble::NoPicture)]);

    // A display on D3D11 is not watched.
    let d3d11 = on(false);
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
fn a_display_that_fails_on_d3d12_goes_back_and_says_why() {
    let start = Instant::now();
    let after = |s| start + Duration::from_secs(s);
    let decision = decide(Choice::Automatic, CAPABLE, None);
    let black = |ledger: &mut Ledger| {
        let mut first = FirstPicture::new(&decision);
        let mut see = |now| first.see(drawn(), now);
        assert_eq!(see(start), None);
        ledger.failed(1, see(start + FIRST_PICTURE).unwrap());
    };
    let stopped = |ledger: &mut Ledger| ledger.report(10, Event::CopyTimeout, start);
    let reset_twice = |ledger: &mut Ledger| {
        ledger.report(10, Event::DeviceLost, start);
        assert_eq!(ledger.leaves(1), None, "one reset can have any cause");
        ledger.report(10, Event::DeviceLost, after(60));
    };
    type Fail<'a> = &'a dyn Fn(&mut Ledger);
    let ways: [(Fail<'_>, Trouble); 3] = [
        (&black, Trouble::NoPicture),
        (&stopped, Trouble::CopyTimeout),
        (&reset_twice, Trouble::DeviceLost),
    ];
    for (fail, trouble) in ways {
        let mut ledger = Ledger::new();
        ledger.created(1, 10, &decision, start);
        fail(&mut ledger);
        assert_eq!(ledger.leaves(1), Some(trouble));
        let next = decide(Choice::Automatic, CAPABLE, ledger.trouble(1, None));
        assert_eq!((next.d3d12, next.trouble()), (false, Some(trouble)));
        assert_eq!(next.sentence(), trouble.warning());
    }
}

#[test]
fn a_card_that_is_reset_every_few_seconds_leaves_d3d12() {
    let start = Instant::now();
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &on(true), start);
    for (seconds, trouble) in [(0, None), (5, None), (10, Some(Trouble::DeviceLost))] {
        ledger.report(10, Event::DeviceLost, start + Duration::from_secs(seconds));
        assert_eq!(ledger.leaves(1), trouble, "after {seconds} s");
    }
}

#[test]
fn the_second_lost_device_or_one_hung_copy_sends_the_display_back() {
    let start = Instant::now();
    let after = |s| start + Duration::from_secs(s);
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &on(true), Instant::now());
    ledger.report(10, Event::DeviceLost, start);
    // The capture and the encoders report the same loss, one of them late.
    for late in [0, 1, 9] {
        ledger.report(10, Event::DeviceLost, after(late));
    }
    ledger.report(10, Event::EncoderStopped, after(9));
    assert_eq!(ledger.trouble(1, None), None);
    ledger.report(10, Event::DeviceLost, after(60));
    assert_eq!(ledger.leaves(1), Some(Trouble::DeviceLost));

    ledger.created(2, 20, &on(true), Instant::now());
    ledger.report(20, Event::CopyTimeout, start);
    assert_eq!(ledger.leaves(2), Some(Trouble::CopyTimeout));
}

#[test]
fn the_log_names_the_swap_chain_of_the_display_as_it_is_now() {
    let mut ledger = Ledger::new();
    ledger.created(7, 1, &on(true), Instant::now());
    ledger.created(8, 2, &on(false), Instant::now());
    assert!(ledger.on_d3d12(1));
    assert!(!ledger.on_d3d12(2) && !ledger.on_d3d12(3));
    // Created again with D3D11: the earlier registration is gone.
    ledger.created(7, 4, &on(false), Instant::now());
    assert!(!ledger.on_d3d12(1) && !ledger.on_d3d12(4));
}

#[test]
fn trouble_is_remembered_for_its_display_only() {
    let now = Instant::now();
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &on(true), Instant::now());
    ledger.created(2, 20, &on(true), Instant::now());
    ledger.failed(1, Trouble::NoPicture);
    assert_eq!(
        (ledger.leaves(1), ledger.leaves(2)),
        (Some(Trouble::NoPicture), None)
    );

    // Created again on D3D11: it stays there, and nothing more has to be done.
    ledger.created(1, 11, &on(false), Instant::now());
    assert_eq!(ledger.leaves(1), None);
    assert_eq!(ledger.trouble(1, None), Some(Trouble::NoPicture));

    // Neither a D3D11 display's trouble nor an earlier display's says anything.
    ledger.created(3, 30, &on(false), Instant::now());
    ledger.report(30, Event::CopyTimeout, now);
    ledger.failed(3, Trouble::NoPicture);
    ledger.report(20, Event::DeviceLost, now);
    ledger.created(2, 21, &on(true), Instant::now());
    ledger.report(20, Event::CopyTimeout, now);
    assert_eq!(
        (ledger.trouble(2, None), ledger.trouble(3, None)),
        (None, None)
    );
}

#[test]
fn a_card_that_copies_too_slowly_keeps_all_its_next_displays_on_d3d11() {
    let now = Instant::now();
    let (slow, other) = (rx9070(), rx7900());
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &on(true), now);
    ledger.created(2, 20, &on(false), now);
    // A display on D3D11 says nothing about D3D12.
    ledger.report(20, Event::SlowCopies(slow.luid), now);
    assert_eq!(ledger.trouble(3, Some(slow.luid)), None);

    ledger.report(10, Event::SlowCopies(slow.luid), now);
    assert_eq!(ledger.leaves(1), Some(Trouble::SlowCopies));
    // Also once that display is gone, for a display it never had, and for a person's On.
    ledger.removed(10);
    for (id, card, trouble) in [
        (1, None, Some(Trouble::SlowCopies)),
        (3, Some(slow.luid), Some(Trouble::SlowCopies)),
        (3, Some(other.luid), None),
        // Windows picks the card, and it may be the slow one again.
        (3, None, Some(Trouble::SlowCopies)),
    ] {
        assert_eq!(ledger.trouble(id, card), trouble, "{id} {card:?}");
    }
    let next = decide(Choice::On, CAPABLE, ledger.trouble(3, Some(slow.luid)));
    assert_eq!(
        (next.d3d12, next.trouble()),
        (false, Some(Trouble::SlowCopies))
    );
    assert!(next.sentence().contains("too slowly"));
}

#[test]
fn the_console_names_the_active_swap_chain_and_the_reason() {
    let says = |choice, trouble| decide(choice, CAPABLE, trouble).sentence();
    assert!(says(Choice::Automatic, None).contains("uses D3D12"));
    assert!(says(Choice::Off, None).contains("uses D3D11"));
    let failed = says(Choice::On, Some(Trouble::CopyTimeout));
    assert!(
        failed.contains("until Rubylight restarts") && failed.contains("D3D11"),
        "{failed}"
    );
}

fn nvidia() -> Card {
    card("NVIDIA GeForce RTX 4070", NVIDIA_VENDOR, 1)
}

#[test]
fn only_a_card_that_can_be_nvidia_is_copied_first_for_the_setting() {
    let intel = card("Intel(R) UHD Graphics 770", INTEL_VENDOR, 2);
    let nvidia = nvidia();
    let both = [nvidia.clone(), intel.clone()];
    let choose = CopyPriority::choose;
    let highest = CopyPriority::Highest;
    assert_eq!(choose(true, true, Some(&nvidia), &both, None), highest);
    // Windows picks among several, one of them NVIDIA: the driver decides by the card it gets.
    assert_eq!(choose(true, true, None, &both, None), highest);
    // The setting is off, or the driver would refuse the display for the flag it doesn't know.
    for (wanted, driver) in [(false, true), (true, false)] {
        let priority = choose(wanted, driver, Some(&nvidia), &both, None);
        assert_eq!(priority, CopyPriority::Normal);
    }
    // After a reset the driver offers it no longer: the stream still says what happened.
    let lowered = Some(Lowered::CardReset);
    for driver in [true, false] {
        let priority = choose(true, driver, Some(&nvidia), &both, lowered);
        assert_eq!(priority, CopyPriority::Lowered(Lowered::CardReset));
        let off = choose(false, driver, Some(&nvidia), &both, lowered);
        assert_eq!(off, CopyPriority::Normal);
    }
    // AMD is copied first by the driver itself, Intel never: neither is asked for or warned about.
    for other in [rx7900(), intel] {
        let priority = choose(true, true, Some(&other), &both, lowered);
        assert_eq!(priority, CopyPriority::Normal);
    }
    assert_eq!(choose(true, true, None, &[], None), CopyPriority::Normal);
}

#[test]
fn the_setting_turns_the_highest_copy_priority_off() {
    let wanted = |text: &str| CopyPriority::wanted(&Config::parse(text).unwrap());
    assert!(wanted(""));
    assert!(!wanted("capture_gpu_priority = false\n"));
    // The host's own realtime class on NVIDIA is another setting.
    assert!(wanted("nvenc_realtime_hags = false\n"));
}

/// A display copied at the highest priority.
fn raised(d3d12: bool) -> Decision {
    Decision {
        priority: CopyPriority::Highest,
        ..on(d3d12)
    }
}

#[test]
fn one_reset_under_the_highest_copy_priority_ends_it_for_every_display() {
    let now = Instant::now();
    // A reset under a display at normal priority says nothing about the highest.
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &on(false), now);
    ledger.created(2, 20, &raised(false), now);
    ledger.report(10, Event::DeviceLost, now);
    ledger.report(20, Event::CopyTimeout, now);
    ledger.report(99, Event::DeviceLost, now);
    assert_eq!(ledger.lowered(), None);
    ledger.report(20, Event::DeviceLost, now);
    assert_eq!(ledger.lowered(), Some(Lowered::CardReset));
    // A display on D3D11 has nowhere to go back to and stays as it is.
    assert_eq!((ledger.trouble(2, None), ledger.leaves(2)), (None, None));
    let priority = CopyPriority::choose(true, true, Some(&nvidia()), &[], ledger.lowered());
    assert_eq!(priority, CopyPriority::Lowered(Lowered::CardReset));
    assert!(
        priority
            .warning()
            .is_some_and(|text| text.contains("reset"))
    );
    // The next display runs at normal priority, and nothing raises it again.
    let next = Decision {
        priority,
        ..on(false)
    };
    ledger.created(2, 21, &next, now);
    ledger.report(21, Event::DeviceLost, now);
    ledger.report(21, Event::EncoderStopped, now);
    assert_eq!(ledger.lowered(), Some(Lowered::CardReset));

    // On D3D12 the first reset lowers the priority, the second leaves D3D12.
    let mut ledger = Ledger::new();
    ledger.created(3, 30, &raised(true), now);
    ledger.report(30, Event::DeviceLost, now);
    assert_eq!(ledger.lowered(), Some(Lowered::CardReset));
    assert_eq!(ledger.trouble(3, None), None);
    ledger.report(30, Event::DeviceLost, now + Duration::from_secs(60));
    assert_eq!(ledger.trouble(3, None), Some(Trouble::DeviceLost));
}

#[test]
fn an_encoder_counts_only_against_the_display_it_shows_while_that_exists() {
    let now = Instant::now();
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &raised(false), now);
    ledger.created(2, 20, &on(false), now);
    // Another display at normal priority, a display that is gone, and none of ours.
    for other in [20, 9, 0] {
        ledger.report(other, Event::EncoderStopped, now);
    }
    ledger.removed(10);
    ledger.report(10, Event::EncoderStopped, now);
    ledger.report(0, Event::EncoderStopped, now);
    ledger.report(10, Event::DeviceLost, now);
    assert_eq!(ledger.lowered(), None);
    // Created again under its id: the removal of the earlier one, which can come later, is not its.
    ledger.created(1, 11, &raised(false), now);
    ledger.removed(10);
    ledger.report(11, Event::EncoderStopped, now);
    assert_eq!(ledger.lowered(), Some(Lowered::EncoderStopped));
}

#[test]
fn a_removed_display_is_forgotten_but_not_what_went_wrong_with_it() {
    let start = Instant::now();
    let mut ledger = Ledger::new();
    ledger.created(1, 10, &on(true), start);
    ledger.created(2, 20, &on(true), start);
    ledger.created(3, 30, &on(true), start);
    ledger.failed(1, Trouble::NoPicture);
    ledger.report(20, Event::DeviceLost, start);
    for registration in [10, 20, 30] {
        ledger.removed(registration);
        assert!(!ledger.on_d3d12(registration));
    }
    assert_eq!(ledger.displays.keys().copied().collect::<Vec<_>>(), [1, 2]);
    assert_eq!(ledger.trouble(1, None), Some(Trouble::NoPicture));
    assert_eq!(ledger.leaves(1), None, "nothing is left to create again");
    // The second reset counts together with the one before the removal.
    ledger.created(2, 21, &on(true), start);
    ledger.report(21, Event::DeviceLost, start + Duration::from_secs(60));
    assert_eq!(ledger.trouble(2, None), Some(Trouble::DeviceLost));
}

#[test]
fn an_encoder_that_stops_soon_after_the_raise_ends_it() {
    let start = Instant::now();
    let stops = |decision: &Decision, after| {
        let mut ledger = Ledger::new();
        ledger.created(1, 10, decision, start);
        ledger.report(10, Event::EncoderStopped, start + after);
        ledger.lowered()
    };
    let stopped = Some(Lowered::EncoderStopped);
    for d3d12 in [false, true] {
        assert_eq!(stops(&raised(d3d12), Duration::from_secs(5)), stopped);
        assert_eq!(stops(&raised(d3d12), SOON), None, "hours of good pictures");
        assert_eq!(stops(&on(d3d12), Duration::from_secs(5)), None);
    }
    let priority = CopyPriority::choose(true, true, Some(&nvidia()), &[], stopped);
    let warning = priority.warning().unwrap();
    assert!(warning.contains("encoder") && warning.contains("until Rubylight restarts"));
}
