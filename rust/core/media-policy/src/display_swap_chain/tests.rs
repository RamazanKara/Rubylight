//! Tests for the choice between D3D11 and the D3D12 copy queue, and for the way back.
use super::*;

const W11_24H2: u32 = 26100;

fn card(name: &str, vendor: u32, device: u32, luid: u32) -> Card {
    Card {
        name: name.into(),
        vendor,
        device,
        luid: (luid, 0),
    }
}
fn rx7900() -> Card {
    card("AMD Radeon RX 7900 XT", AMD_VENDOR, 0x744c, 7)
}
fn capable(card: Option<&Card>) -> Pc<'_> {
    Pc {
        build: Some(W11_24H2),
        driver: true,
        card,
    }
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
fn automatic_is_on_for_known_rdna3_cards_only() {
    let on = |device| {
        let card = card("Radeon", AMD_VENDOR, device, 1);
        decide(Choice::Automatic, capable(Some(&card)), None).d3d12
    };
    for device in RDNA3 {
        assert!(on(device), "{device:#x}");
    }
    // RX 9070 XT, R9700 and RX 9060 XT (RDNA 4); 890M, Strix Halo, 860M (RDNA 3.5); the 780M
    // family; RX 6900 XT, 680M and the Ryzen 7000's and 9000's own graphics (RDNA 2); Navi 31's
    // USB and audio parts; the PRO V710, the Steam Machine and two RDNA 3 parts without a product
    // name; an ID nobody has seen.
    for device in [
        0x7550, 0x7551, 0x7590, 0x150e, 0x1586, 0x1114, 0x1902, 0x15bf, 0x15c8, 0x164f, 0x1900,
        0x1901, 0x73bf, 0x1681, 0x164e, 0x13c0, 0x7446, 0xab30, 0x7460, 0x7461, 0x7481, 0x7487,
        0x748b, 0x7fff,
    ] {
        assert!(!on(device), "{device:#x}");
    }
}

#[test]
fn a_card_counts_by_its_ids_and_not_by_its_name() {
    let named = card("AMD Radeon RX 7900 XTX", AMD_VENDOR, 0x7550, 1);
    let decision = decide(Choice::Automatic, capable(Some(&named)), None);
    assert_eq!(decision.why, Why::NotRdna3(named.name.clone()));
    // The same device number of another maker.
    for vendor in [0x10de, 0x8086] {
        let other = card("AMD Radeon RX 7900 XT", vendor, 0x744c, 1);
        assert!(!decide(Choice::Automatic, capable(Some(&other)), None).d3d12);
    }
    let renamed = card("Basic display", AMD_VENDOR, 0x744c, 1);
    assert!(decide(Choice::Automatic, capable(Some(&renamed)), None).d3d12);
}

#[test]
fn automatic_stays_on_d3d11_wherever_something_is_not_certain() {
    let gpu = rx7900();
    let automatic = |pc| decide(Choice::Automatic, pc, None);
    assert_eq!(automatic(capable(None)).why, Why::UnknownCard);
    for build in [Some(26099), Some(22631), None] {
        let pc = Pc {
            build,
            ..capable(Some(&gpu))
        };
        assert_eq!(automatic(pc).why, Why::OldWindows, "{build:?}");
    }
    let old_driver = Pc {
        driver: false,
        ..capable(Some(&gpu))
    };
    assert_eq!(automatic(old_driver).why, Why::Driver);
    for pc in [capable(None), old_driver] {
        assert!(!automatic(pc).d3d12);
    }
}

#[test]
fn a_persons_choice_wins_wherever_the_pc_can_honour_it() {
    let rdna4 = card("AMD Radeon RX 9070 XT", AMD_VENDOR, 0x7550, 1);
    let gpu = rx7900();
    for card in [Some(&rdna4), Some(&gpu), None] {
        let on = decide(Choice::On, capable(card), None);
        assert_eq!((on.d3d12, on.why), (true, Why::SetOn));
        let off = decide(Choice::Off, capable(card), None);
        assert_eq!((off.d3d12, off.why), (false, Why::SetOff));
    }
    // On cannot conjure up a swap chain the PC does not have, and says so.
    let no_driver = Pc {
        driver: false,
        ..capable(Some(&gpu))
    };
    assert_eq!(decide(Choice::On, no_driver, None).why, Why::Driver);
    // The build could not be read, but the driver asked Windows itself.
    let unread = Pc {
        build: None,
        ..capable(Some(&gpu))
    };
    assert!(decide(Choice::On, unread, None).d3d12);
}

#[test]
fn a_failed_display_stays_on_d3d11_also_when_set_to_on() {
    let gpu = rx7900();
    for choice in [Choice::Automatic, Choice::On] {
        let decision = decide(choice, capable(Some(&gpu)), Some(Trouble::NoPicture));
        assert!(!decision.d3d12);
        assert_eq!(decision.trouble(), Some(Trouble::NoPicture));
    }
    let off = decide(Choice::Off, capable(Some(&gpu)), Some(Trouble::NoPicture));
    assert_eq!(off.trouble(), None, "Off needs no warning");
}

#[test]
fn the_rendering_card_is_the_only_one_or_the_one_the_driver_took() {
    let [big, small] = [rx7900(), card("Radeon Graphics", AMD_VENDOR, 0x164e, 8)];
    let both = [small.clone(), big.clone()];
    assert_eq!(rendering(&both, Some(big.luid)), Some(&big));
    assert_eq!(rendering(&both, Some(small.luid)), Some(&small));
    assert_eq!(rendering(&both, None), None, "Windows picks one of two");
    assert_eq!(rendering(&both, Some((99, 0))), None);
    assert_eq!(rendering(std::slice::from_ref(&big), None), Some(&big));
    assert_eq!(rendering(&[], Some(big.luid)), None);
}

/// Watches a display on the copy queue through `sights`, each with its time in milliseconds.
fn watch(sights: &[(u64, Sight)]) -> Vec<Option<Trouble>> {
    let gpu = rx7900();
    let decision = decide(Choice::Automatic, capable(Some(&gpu)), None);
    let mut watch = FirstPicture::new(&decision);
    let start = Instant::now();
    sights
        .iter()
        .map(|&(ms, sight)| {
            let now = start + Duration::from_millis(ms);
            watch.see(&decision.why, sight, || vec![gpu.clone()], now)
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

    // A display on D3D11 is not watched.
    let d3d11 = decide(Choice::Off, capable(Some(&rx7900())), None);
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
fn automatic_goes_back_when_another_card_renders_the_display() {
    let gpu = rx7900();
    let intel = card("Intel UHD", 0x8086, 0x4680, 3);
    let both = || vec![rx7900(), card("Intel UHD", 0x8086, 0x4680, 3)];
    let now = Instant::now();
    let automatic = decide(Choice::Automatic, capable(Some(&gpu)), None);
    let see = |decision: &Decision, cards: Vec<Card>| {
        let sight = Sight {
            renders: intel.luid,
            pictures: 1,
            ..drawn()
        };
        FirstPicture::new(decision).see(&decision.why, sight, || cards, now)
    };
    assert_eq!(see(&automatic, both()), Some(Trouble::OtherCard));
    // The list could not be read: nothing speaks against the choice.
    assert_eq!(see(&automatic, Vec::new()), None);
    // On is the person's choice for whichever card it is.
    let on = decide(Choice::On, capable(None), None);
    assert_eq!(see(&on, both()), None);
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
fn the_log_names_the_swap_chain_of_the_display_as_it_is_now() {
    let mut ledger = Ledger::new();
    ledger.created(7, 1, true);
    ledger.created(8, 2, false);
    assert!(ledger.on_copy_queue(1));
    assert!(!ledger.on_copy_queue(2) && !ledger.on_copy_queue(3));
    // Created again with D3D11: the earlier registration is gone.
    ledger.created(7, 4, false);
    assert!(!ledger.on_copy_queue(1) && !ledger.on_copy_queue(4));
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
    let gpu = rx7900();
    let rdna4 = card("AMD Radeon RX 9070 XT", AMD_VENDOR, 0x7550, 1);
    let says = |choice, card, trouble| decide(choice, capable(card), trouble).sentence();
    let on = says(Choice::Automatic, Some(&gpu), None);
    assert!(
        on.contains("uses the D3D12 copy queue") && on.contains(&gpu.name),
        "{on}"
    );
    let off = says(Choice::Automatic, Some(&rdna4), None);
    assert!(
        off.contains("uses D3D11") && off.contains(&rdna4.name),
        "{off}"
    );
    let failed = says(Choice::On, Some(&gpu), Some(Trouble::CopyTimeout));
    assert!(
        failed.contains("until Rubylight restarts") && failed.contains("D3D11"),
        "{failed}"
    );
}
