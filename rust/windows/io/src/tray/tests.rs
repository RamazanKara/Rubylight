//! Tests for tray icon retry logging, console URLs, and launch error notices.
use super::*;

#[test]
fn a_refused_tray_icon_is_logged_once_and_again_when_it_keeps_failing() {
    let start = Instant::now();
    let mut log = AddLog::default();
    assert!(!log.is_added());
    assert_eq!(log.attempt(false, start), Some(AddReport::Refused));
    // The 3 s retries say nothing more until a minute has passed, then once.
    assert_eq!(log.attempt(false, start + Duration::from_secs(3)), None);
    assert_eq!(
        log.attempt(false, start + ADD_REFUSED_LONG),
        Some(AddReport::StillRefused)
    );
    log.note_still_refused(true);
    assert_eq!(log.attempt(false, start + Duration::from_secs(120)), None);
    assert_eq!(
        log.attempt(true, start + Duration::from_secs(123)),
        Some(AddReport::Added(Some(Duration::from_secs(123))))
    );
    assert!(log.is_added());
    // Explorer restarting adds it again: no line; a later refusal is new.
    assert_eq!(log.attempt(true, start + Duration::from_secs(200)), None);
    assert_eq!(
        log.attempt(false, start + Duration::from_secs(300)),
        Some(AddReport::Refused)
    );
    assert!(!log.is_added());
}

#[test]
fn taskbar_creation_restarts_retries_only_when_it_gave_up_without_a_taskbar() {
    let start = Instant::now();
    let mut log = AddLog::default();
    assert_eq!(log.attempt(false, start), Some(AddReport::Refused));
    assert_eq!(
        log.attempt(false, start + ADD_REFUSED_LONG),
        Some(AddReport::StillRefused)
    );
    log.note_still_refused(false);
    log.on_taskbar_created();
    assert_eq!(
        log.attempt(false, start + Duration::from_secs(120)),
        Some(AddReport::Refused)
    );
    assert_eq!(
        log.attempt(false, start + Duration::from_secs(180)),
        Some(AddReport::StillRefused)
    );
    // Once it gave up with the taskbar present, another TaskbarCreated does not warn again,
    // yet still resets the retry budget so the new taskbar gets fresh attempts instead of giving
    // up after a single try.
    log.note_still_refused(true);
    log.on_taskbar_created();
    assert_eq!(log.attempt(false, start + Duration::from_secs(240)), None);
    assert!(!log.gave_up(start + Duration::from_secs(240)));
    assert!(log.gave_up(start + Duration::from_secs(240) + ADD_REFUSED_LONG));
}

#[test]
fn the_first_tray_icon_added_is_logged() {
    let mut log = AddLog::default();
    assert_eq!(
        log.attempt(true, Instant::now()),
        Some(AddReport::Added(None))
    );
    assert_eq!(log.attempt(true, Instant::now()), None);
}

#[test]
fn the_pairing_pages_lead_to_the_devices_page() {
    assert_eq!(
        console_url(47990, PAGE_HOME, None),
        "https://localhost:47990/"
    );
    assert_eq!(
        console_url(47990, PAGE_ENTER_PIN, None),
        "https://localhost:47990/devices?pair=pin"
    );
    assert_eq!(
        console_url(47990, PAGE_PAIR_QR, None),
        "https://localhost:47990/devices?pair=qr"
    );
    assert_eq!(
        console_url(47990, PAGE_BACKUP, None),
        "https://localhost:47990/troubleshoot#backup"
    );
    assert_eq!(
        console_url(47990, PAGE_UPDATES, None),
        "https://localhost:47990/settings/pc#updates"
    );
    assert_eq!(
        console_url(47990, PAGE_HOME, Some("192.168.1.5".parse().unwrap())),
        "https://192.168.1.5:47990/"
    );
    assert_eq!(
        console_url(47990, PAGE_HOME, Some("fd00::5".parse().unwrap())),
        "https://[fd00::5]:47990/"
    );
    assert_eq!(
        console_url(47990, PAGE_HOME, Some("0.0.0.0".parse().unwrap())),
        "https://localhost:47990/"
    );
    assert!(open_web_page(47990, "//evil.example/", None).is_err());
}

#[test]
fn open_web_uses_player_rights_when_host_is_elevated_above_shell() {
    assert!(matches!(
        user_helper_target_with(true, || unreachable!()).unwrap(),
        Some(crate::process::Target::User { elevated: false })
    ));
    assert!(matches!(
        user_helper_target_with(false, || Ok(true)).unwrap(),
        Some(crate::process::Target::User { elevated: false })
    ));
    assert!(
        user_helper_target_with(false, || Ok(false))
            .unwrap()
            .is_none()
    );
    assert!(user_helper_target_with(false, || Err(anyhow::anyhow!("no shell"))).is_err());
    let tmp = tempfile::tempdir().unwrap();
    let start = tmp.path().join("Start Rubylight.exe");
    let host = tmp.path().join("butterpollo.exe");
    std::fs::write(&start, b"").unwrap();
    std::fs::write(&host, b"").unwrap();
    assert_eq!(open_web_exe(start), host);
}

#[test]
fn launch_error_says_what_happened_and_what_to_do_with_a_signed_exit_code() {
    assert_eq!(
        launch_error_notice("Game", 1),
        (
            "Launch failed",
            "Game closed right after it started (exit code 1). Open the tray menu to end the stream.".into()
        )
    );
    assert!(
        launch_error_notice("Game", 0xc0000005)
            .1
            .contains("(exit code -1073741819).")
    );
}

#[test]
fn a_launch_error_does_not_wait_for_windows_to_show_it() {
    // An Explorer that does not answer keeps the notification before this one in the call.
    let showing = notices::SHOWING.lock().unwrap();
    // No window has this handle, so nothing goes up once the call is let go.
    *SHOWN.lock().unwrap() = Some(0x7fff_fff0);
    let (done, returned) = std::sync::mpsc::channel();
    let caller = std::thread::spawn(move || {
        launch_error("Game", 1, Some(TEST_GAME));
        let _ = done.send(());
    });
    let in_time = returned.recv_timeout(Duration::from_secs(10)).is_ok();
    *SHOWN.lock().unwrap() = None;
    drop(showing);
    caller.join().unwrap();
    assert!(in_time, "the caller waited for the notification");
}

#[test]
fn fixed_menu_items_carry_mnemonics_and_app_names_escape() {
    assert_eq!(
        with_mnemonic("Open Rubylight", Action::Open),
        "&Open Rubylight"
    );
    assert_eq!(
        with_mnemonic("Quit Tom & Jerry", Action::QuitApp(Some(TEST_GAME))),
        "&Quit Tom && Jerry"
    );
    assert_eq!(
        with_mnemonic("Restart Rubylight", Action::Restart),
        "Res&tart Rubylight"
    );
    assert_eq!(
        with_mnemonic("Quit Rubylight", Action::Quit),
        "Q&uit Rubylight"
    );
    assert_eq!(
        with_mnemonic("50 Mbps", Action::SetBitrateKbps(50_000)),
        "50 Mbps"
    );

    // Every top-level menu entry across all host states must carry a unique mnemonic.
    let work = WorkStatus {
        controller: true,
        viewers: 1,
        shortcut: true,
        ..Default::default()
    };
    let items = status::menu_with_work(
        Status::Streaming,
        Some(("Portal 2", TEST_GAME)),
        false,
        Some(status::LiveBitrate {
            current_kbps: 50_000,
            ceiling_kbps: 100_000,
        }),
        Some(work),
    );
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        if let Item::Entry { action, label, .. } = item {
            let formatted = with_mnemonic(label, *action);
            let mut chars = formatted.chars().peekable();
            let mut mnemonic = None;
            while let Some(c) = chars.next() {
                if c == '&' {
                    if chars.peek() == Some(&'&') {
                        chars.next();
                    } else {
                        mnemonic = chars.next().map(|m| m.to_ascii_lowercase());
                        break;
                    }
                }
            }
            let key = mnemonic.unwrap_or_else(|| panic!("missing mnemonic for {label:?}"));
            assert!(
                seen.insert(key),
                "duplicate tray menu mnemonic '&{key}' on {label:?}"
            );
        }
    }
}

#[test]
fn a_newer_release_is_named_in_the_menu_and_at_rest_in_the_tooltip() {
    let updates = |state: &ShownState| -> Vec<(Action, String)> {
        state
            .menu(true)
            .into_iter()
            .filter_map(|item| match item {
                Item::Entry { action, label, .. }
                    if matches!(action, Action::CheckUpdates | Action::ShowUpdate) =>
                {
                    Some((action, label))
                }
                _ => None,
            })
            .collect()
    };
    let check = [(Action::CheckUpdates, "Check for updates".to_owned())];
    let mut state = ShownState::default();
    assert_eq!(updates(&state), check);
    assert!(state.set_update(Some("9.9.9")));
    assert!(!state.set_update(Some("9.9.9")), "unchanged");
    let named = [(
        Action::ShowUpdate,
        "New version: Rubylight 9.9.9...".to_owned(),
    )];
    assert_eq!(updates(&state), named);
    assert_eq!(
        with_mnemonic(&named[0].1, Action::ShowUpdate),
        "&New version: Rubylight 9.9.9..."
    );
    assert_eq!(
        state.tooltip(),
        "Rubylight — Ready · version 9.9.9 is available"
    );
    // While something streams the tooltip says only that; the menu still names it.
    state.set_app(
        Icon::Streaming,
        Some(("Game", TEST_GAME)),
        Some("Streaming Game"),
    );
    assert_eq!(state.tooltip(), "Rubylight — Streaming Game");
    assert_eq!(updates(&state), named);
    state.set_app(Icon::Idle, None, None);
    assert!(state.set_update(None));
    assert_eq!(updates(&state), check);
    assert_eq!(state.tooltip(), "Rubylight — Ready");
}

#[test]
fn a_problem_takes_the_place_of_ready_and_leads_to_its_page() {
    const FIREWALL: &str = "Needs a look: Windows Firewall blocks Rubylight";
    let mut state = ShownState::default();
    let quiet = state.menu(false);
    assert!(state.set_problem(Some(FIREWALL)));
    assert!(!state.set_problem(Some(FIREWALL)), "unchanged");
    assert_eq!(state.badge_status(), Status::Attention);
    assert_eq!(state.tooltip(), format!("Rubylight — {FIREWALL}"));
    let named = Item::Entry {
        action: Action::ShowProblem,
        label: format!("{FIREWALL}..."),
        enabled: true,
        checked: false,
    };
    // Also with the controls hidden: it only opens a page.
    for hide_controls in [false, true] {
        let items = state.menu(hide_controls);
        assert_eq!(items[0], named);
        assert_eq!(items[1], Item::Separator);
        assert!(!items.contains(&Item::Header("Ready".into())));
    }
    assert_eq!(state.menu(false)[1..], quiet[1..], "the rest is unchanged");
    for label in [FIREWALL, "Something needs a look", "2 things need a look"] {
        assert!(with_mnemonic(label, Action::ShowProblem).contains("&look"));
    }
    // It matters more than a newer release, which the menu still names.
    state.set_update(Some("9.9.9"));
    assert_eq!(state.tooltip(), format!("Rubylight — {FIREWALL}"));
    state.set_update(None);

    // What runs keeps its badge, its tooltip and the first line.
    state.set_app(
        Icon::Streaming,
        Some(("Game", TEST_GAME)),
        Some("Streaming Game"),
    );
    assert_eq!(state.badge_status(), Status::Streaming);
    assert_eq!(state.tooltip(), "Rubylight — Streaming Game");
    let items = state.menu(false);
    assert_eq!(items[0], Item::Header("Streaming Game".into()));
    assert_eq!(items[1], named);
    assert_eq!(items[2], Item::Separator);

    // Solved: as before.
    state.set_app(Icon::Idle, None, None);
    assert!(state.set_problem(None));
    assert_eq!(state.badge_status(), Status::Idle);
    assert_eq!(state.tooltip(), "Rubylight — Ready");
    assert_eq!(state.menu(false), quiet);
}

#[test]
fn quit_says_how_to_start_rubylight_again() {
    let installed = quit_question(true);
    assert!(
        installed.contains("Running streams will end"),
        "{installed}"
    );
    assert!(installed.ends_with("open Rubylight from the Start menu."));
    // A portable copy has no Start menu entry.
    assert!(quit_question(false).ends_with("open Start Rubylight.exe."));
}

#[test]
fn tray_small_icon_scales_cleanly_at_100_150_and_200_percent_dpi() {
    assert_eq!(icon::small_icon_size_for_dpi(96), (16, 16));
    assert_eq!(icon::small_icon_size_for_dpi(144), (24, 24));
    assert_eq!(icon::small_icon_size_for_dpi(192), (32, 32));
}

#[test]
fn idle_tooltip_says_ready_and_custom_summaries_win() {
    assert_eq!(tooltip_text(None, Status::Idle, None), "Rubylight — Ready");
    assert_eq!(
        tooltip_text(None, Status::Streaming, None),
        "Rubylight — Streaming Desktop"
    );
    assert_eq!(
        tooltip_text(None, Status::Streaming, Some("Skybound")),
        "Rubylight — Streaming Skybound"
    );
    assert_eq!(
        tooltip_text(
            Some("Skybound on Handheld"),
            Status::Streaming,
            Some("Skybound")
        ),
        "Rubylight — Skybound on Handheld"
    );
    enable_dark_menus(false);
}

/// Each status at 16/24/32/48 px through the real GDI path, on a light and a dark
/// taskbar strip, magnified 8x: `RUBYLIGHT_TRAY_DUMP_DIR=<folder>` turns it on.
#[test]
fn tray_badge_dump() {
    const SIZES: [usize; 4] = [16, 24, 32, 48];
    const TASKBAR_LIGHT: [u8; 3] = [0xf3, 0xf3, 0xf3];
    const TASKBAR_DARK: [u8; 3] = [0x1c, 0x1c, 0x1c];

    let Some(folder) = std::env::var_os("RUBYLIGHT_TRAY_DUMP_DIR") else {
        return;
    };
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let ico = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/butterpollo.ico");
    const SCALE: usize = 8;
    for (theme, background) in [("light", TASKBAR_LIGHT), ("dark", TASKBAR_DARK)] {
        for size in SIZES {
            let gap = size / 2;
            let (width, height) = (gap + Status::ALL.len() * (size + gap), size + 2 * gap);
            let mut strip: Vec<u8> = background
                .iter()
                .copied()
                .chain([0xff])
                .cycle()
                .take(width * height * 4)
                .collect();
            let icons = Icons::load_file(&ico, size as i32).expect("the brand icon");
            for (n, status) in Status::ALL.into_iter().enumerate() {
                let (w, h, bgra) = icons.pixels(status).expect("icon pixels");
                assert_eq!((w, h), (size, size), "{status:?} at {size}px");
                let left = gap + n * (size + gap);
                for y in 0..size {
                    for x in 0..size {
                        let p = &bgra[(y * size + x) * 4..][..4];
                        let a = u32::from(p[3]);
                        let at = ((gap + y) * width + left + x) * 4;
                        for (c, bgr) in [2usize, 1, 0].into_iter().enumerate() {
                            let under = u32::from(strip[at + c]);
                            strip[at + c] =
                                ((u32::from(p[bgr]) * a + under * (255 - a) + 127) / 255) as u8;
                        }
                    }
                }
            }
            let (big_w, big_h) = (width * SCALE, height * SCALE);
            let mut big = vec![0u8; big_w * big_h * 4];
            for y in 0..big_h {
                for x in 0..big_w {
                    let from = ((y / SCALE) * width + x / SCALE) * 4;
                    big[(y * big_w + x) * 4..][..4].copy_from_slice(&strip[from..from + 4]);
                }
            }
            let file =
                std::fs::File::create(folder.join(format!("tray-{theme}-{size}px.png"))).unwrap();
            let mut encoder =
                png::Encoder::new(std::io::BufWriter::new(file), big_w as u32, big_h as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&big)
                .unwrap();
        }
    }
}
